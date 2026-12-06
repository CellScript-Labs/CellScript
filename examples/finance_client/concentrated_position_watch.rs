//! Poll one exact concentrated Position across selected block tips.

use super::{
    cell_index::{BlockRef, CellIndex, Filter, Hash, IndexError, IndexedCell, SyncError},
    concentrated_pool::{script_hash, PositionCell},
};
use cellscript::CompileMetadata;
use ckb_types::{core::BlockView, packed::Script};

#[derive(Debug, Eq, PartialEq)]
pub enum WatchError {
    InvalidPositionScript,
    Index(IndexError),
    NoTip,
    MultipleLiveCells,
    InvalidPosition,
}

#[derive(Debug, Eq, PartialEq)]
pub struct PositionUpdate {
    pub previous_tip: Option<BlockRef>,
    pub tip: BlockRef,
    pub previous_tip_retained: bool,
    pub previous: Option<IndexedCell>,
    pub current: Option<IndexedCell>,
}

pub struct PositionWatch {
    index: CellIndex,
    position: Script,
    pool: Hash,
    last: Option<(BlockRef, Option<IndexedCell>)>,
}

impl PositionWatch {
    pub fn new(network: Hash, position: Script, pool: Hash, rollback_depth: usize) -> Result<Self, WatchError> {
        if u8::from(position.hash_type()) != 4 || position.args().raw_data().len() != 32 {
            return Err(WatchError::InvalidPositionScript);
        }
        let filter = Filter::TypeHash(script_hash(&position));
        let index = CellIndex::new(network, vec![filter], rollback_depth).map_err(WatchError::Index)?;
        Ok(Self { index, position, pool, last: None })
    }

    pub fn sync_to<E>(
        &mut self,
        tip: BlockRef,
        fetch_limit: usize,
        fetch: impl FnMut(Hash) -> Result<Option<BlockView>, E>,
    ) -> Result<(), SyncError<E>> {
        self.index.sync_to(tip, fetch_limit, fetch)
    }

    /// Compare observed state at the selected and previously polled tips.
    /// A caller can compare the full records, including the creation block,
    /// when identical signed transaction bytes are re-included.
    pub fn update(&mut self, metadata: &CompileMetadata) -> Result<PositionUpdate, WatchError> {
        let tip = self.index.tip().ok_or(WatchError::NoTip)?;
        let mut live = self.index.cells();
        let current = live.next();
        if live.next().is_some() {
            return Err(WatchError::MultipleLiveCells);
        }
        if let Some(cell) = current
            && PositionCell::read(metadata, &cell.output, &cell.data, &self.position, self.pool).is_none()
        {
            return Err(WatchError::InvalidPosition);
        }
        let current = current.cloned();
        let previous_tip = self.last.as_ref().map(|(tip, _)| *tip);
        let previous_tip_retained = previous_tip.is_some_and(|tip| self.index.retains(tip));
        let previous = self.last.replace((tip, current.clone())).and_then(|(_, state)| state);
        Ok(PositionUpdate { previous_tip, tip, previous_tip_retained, previous, current })
    }
}
