//! Rollback-capable SDK cache of matching Cells from supplied CKB blocks.

use ckb_types::{
    bytes::Bytes,
    core::BlockView,
    packed::{CellOutput, OutPoint, Script},
    prelude::*,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub type Hash = [u8; 32];
pub(super) type PointKey = (Hash, u32);
const MAX_ROLLBACK_DEPTH: usize = 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BlockRef {
    pub hash: Hash,
    pub height: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub enum Filter {
    LockHash(Hash),
    TypeHash(Hash),
    TypeCode { code_hash: Hash, hash_type: u8 },
}

impl Filter {
    pub(super) fn accepts(self, output: &CellOutput) -> bool {
        let script_hash = |script: Script| -> Hash { script.calc_script_hash().unpack() };
        match self {
            Self::LockHash(expected) => script_hash(output.lock()) == expected,
            Self::TypeHash(expected) => output.type_().to_opt().is_some_and(|script| script_hash(script) == expected),
            Self::TypeCode { code_hash, hash_type } => output
                .type_()
                .to_opt()
                .is_some_and(|script| script.code_hash().as_slice() == code_hash && u8::from(script.hash_type()) == hash_type),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IndexedCell {
    pub out_point: OutPoint,
    pub output: CellOutput,
    pub data: Bytes,
    pub created_in: BlockRef,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndexError {
    RollbackDepth,
    UnexpectedGenesis,
    BlockDoesNotExtendTip,
    BlockCommitment,
    UnknownAncestor,
    OutputDataCount,
    TooManyOutputs,
    DuplicateInput,
    DuplicateOutput,
}

#[derive(Clone, Debug)]
pub(super) enum Undo {
    Remove(PointKey),
    Restore(PointKey, IndexedCell),
}

#[derive(Clone, Debug)]
pub(super) struct Journal {
    pub(super) block: BlockRef,
    pub(super) undo: Vec<Undo>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum SyncError<E> {
    Fetch(E),
    FetchLimit,
    MissingBlock(BlockRef),
    UnexpectedBlock { expected: BlockRef, observed: BlockRef },
    Index(IndexError),
}

/// The caller selects the chain and supplies blocks in order.
#[derive(Clone)]
pub struct CellIndex {
    pub(super) genesis: Hash,
    pub(super) filters: Vec<Filter>,
    pub(super) max_depth: usize,
    pub(super) live: BTreeMap<PointKey, IndexedCell>,
    pub(super) journal: VecDeque<Journal>,
    pub(super) floor: Option<BlockRef>,
}

impl CellIndex {
    pub fn new(genesis: Hash, mut filters: Vec<Filter>, rollback_depth: usize) -> Result<Self, IndexError> {
        if !(1..=MAX_ROLLBACK_DEPTH).contains(&rollback_depth) {
            return Err(IndexError::RollbackDepth);
        }
        filters.sort_unstable();
        filters.dedup();
        Ok(Self { genesis, filters, max_depth: rollback_depth, live: BTreeMap::new(), journal: VecDeque::new(), floor: None })
    }

    pub fn genesis(&self) -> Hash {
        self.genesis
    }

    pub fn tip(&self) -> Option<BlockRef> {
        self.journal.back().map(|entry| entry.block).or(self.floor)
    }

    pub fn get(&self, point: &OutPoint) -> Option<&IndexedCell> {
        self.live.get(&point_key(point))
    }

    pub fn cells(&self) -> impl Iterator<Item = &IndexedCell> {
        self.live.values()
    }

    pub fn apply(&mut self, block: &BlockView) -> Result<BlockRef, IndexError> {
        let reference = block_ref(block);
        if let Some(tip) = self.tip() {
            if tip.height.checked_add(1) != Some(reference.height) || block.parent_hash().as_slice() != tip.hash {
                return Err(IndexError::BlockDoesNotExtendTip);
            }
        } else if reference.height != 0 || reference.hash != self.genesis {
            return Err(IndexError::UnexpectedGenesis);
        }
        if block.header().data().calc_header_hash() != block.hash() || block.calc_transactions_root() != block.transactions_root() {
            return Err(IndexError::BlockCommitment);
        }
        let mut undo = Vec::new();
        if let Err(error) = self.apply_transactions(block, reference, &mut undo) {
            self.undo(undo);
            return Err(error);
        }
        self.journal.push_back(Journal { block: reference, undo });
        if self.journal.len() > self.max_depth {
            self.floor = self.journal.pop_front().map(|entry| entry.block);
        }
        Ok(reference)
    }

    /// Fetch by hash from the selected tip, then apply the reconstructed
    /// branch only when every block is available and the replay succeeds.
    pub fn sync_to<E>(
        &mut self,
        target: BlockRef,
        fetch_limit: usize,
        fetch: impl FnMut(Hash) -> Result<Option<BlockView>, E>,
    ) -> Result<(), SyncError<E>> {
        if let Some((candidate, _)) = self.stage_sync(target, fetch_limit, fetch)? {
            *self = candidate;
        }
        Ok(())
    }

    /// Keep the actual branch point even when applying the new blocks prunes
    /// it from the candidate's bounded rollback journal.
    pub(super) fn stage_sync<E>(
        &self,
        target: BlockRef,
        fetch_limit: usize,
        mut fetch: impl FnMut(Hash) -> Result<Option<BlockView>, E>,
    ) -> Result<Option<(Self, Option<BlockRef>)>, SyncError<E>> {
        if self.tip() == Some(target) {
            return Ok(None);
        }
        let mut wanted = target;
        let mut branch = Vec::new();
        let ancestor = loop {
            if self.retains(wanted) {
                break Some(wanted);
            }
            if wanted.height == 0 && wanted.hash != self.genesis {
                return Err(SyncError::Index(IndexError::UnexpectedGenesis));
            }
            if self.floor.is_some_and(|floor| wanted.height <= floor.height) {
                return Err(SyncError::Index(IndexError::UnknownAncestor));
            }
            if branch.len() == fetch_limit {
                return Err(SyncError::FetchLimit);
            }
            let block = fetch(wanted.hash).map_err(SyncError::Fetch)?.ok_or(SyncError::MissingBlock(wanted))?;
            let observed = block_ref(&block);
            if observed != wanted {
                return Err(SyncError::UnexpectedBlock { expected: wanted, observed });
            }
            let parent = block.parent_hash().unpack();
            branch.push(block);
            let Some(height) = wanted.height.checked_sub(1) else { break None };
            wanted = BlockRef { hash: parent, height };
        };
        let mut candidate = self.clone();
        if let Some(ancestor) = ancestor {
            candidate.rollback_to(ancestor).map_err(SyncError::Index)?;
        }
        for block in branch.into_iter().rev() {
            candidate.apply(&block).map_err(SyncError::Index)?;
        }
        Ok(Some((candidate, ancestor)))
    }

    pub fn rollback_to(&mut self, ancestor: BlockRef) -> Result<(), IndexError> {
        if !self.retains(ancestor) {
            return Err(IndexError::UnknownAncestor);
        }
        while self.journal.back().is_some_and(|entry| entry.block != ancestor) {
            let removed = self.journal.pop_back().expect("journal tail checked");
            self.undo(removed.undo);
        }
        Ok(())
    }

    /// Test whether this branch still retains the supplied block coordinate.
    pub fn retains(&self, block: BlockRef) -> bool {
        self.retained_blocks().any(|retained| retained == block)
    }

    pub(super) fn retained_blocks(&self) -> impl DoubleEndedIterator<Item = BlockRef> + '_ {
        self.floor.into_iter().chain(self.journal.iter().map(|entry| entry.block))
    }

    fn apply_transactions(&mut self, block: &BlockView, reference: BlockRef, undo: &mut Vec<Undo>) -> Result<(), IndexError> {
        let mut consumed = BTreeSet::new();
        let mut transactions = BTreeSet::<Hash>::new();
        for tx in block.transactions() {
            if !transactions.insert(tx.hash().unpack()) {
                return Err(IndexError::DuplicateOutput);
            }
            let outputs = tx.outputs();
            let data = tx.outputs_data();
            if outputs.len() != data.len() {
                return Err(IndexError::OutputDataCount);
            }
            for input in tx.inputs() {
                let point = input.previous_output();
                if point.is_null() {
                    continue;
                }
                let key = point_key(&point);
                if !consumed.insert(key) {
                    return Err(IndexError::DuplicateInput);
                }
                if let Some(cell) = self.live.remove(&key) {
                    undo.push(Undo::Restore(key, cell));
                }
            }
            for (index, (output, data)) in outputs.into_iter().zip(data).enumerate() {
                if !self.filters.iter().any(|filter| filter.accepts(&output)) {
                    continue;
                }
                let index = u32::try_from(index).map_err(|_| IndexError::TooManyOutputs)?;
                let out_point = OutPoint::new(tx.hash(), index);
                let key = point_key(&out_point);
                if self.live.contains_key(&key) {
                    return Err(IndexError::DuplicateOutput);
                }
                let cell = IndexedCell { out_point, output, data: data.raw_data(), created_in: reference };
                self.live.insert(key, cell);
                undo.push(Undo::Remove(key));
            }
        }
        Ok(())
    }

    fn undo(&mut self, changes: Vec<Undo>) {
        for change in changes.into_iter().rev() {
            match change {
                Undo::Remove(key) => {
                    self.live.remove(&key);
                }
                Undo::Restore(key, cell) => {
                    self.live.insert(key, cell);
                }
            }
        }
    }
}

fn block_ref(block: &BlockView) -> BlockRef {
    BlockRef { hash: block.hash().unpack(), height: block.number() }
}

fn point_key(point: &OutPoint) -> PointKey {
    (point.tx_hash().unpack(), point.index().unpack())
}
