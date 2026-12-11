//! Resolve Script replay from the pinned node's canonical block export.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{BufRead, BufReader},
    path::Path,
    sync::Arc,
};

use anyhow::{ensure, Context, Result};
use ckb_resource::Resource;
use ckb_testtool::{
    ckb_chain_spec::{consensus::Consensus, ChainSpec},
    ckb_hash::new_blake2b,
    ckb_jsonrpc_types,
    ckb_traits::{CellDataProvider, ExtensionProvider, HeaderProvider},
    ckb_types::{
        bytes::Bytes,
        core::{
            cell::{resolve_transaction, CellMetaBuilder, CellProvider, CellStatus, HeaderChecker, ResolvedTransaction},
            error::OutPointError,
            BlockView, HeaderView, TransactionInfo, TransactionView,
        },
        packed::{self, Byte32, OutPoint},
        prelude::*,
    },
};

struct ArchivedTransaction {
    tx: TransactionView,
    block: u64,
    index: usize,
}

pub(super) struct Chain {
    pub(super) consensus: Arc<Consensus>,
    pub(super) export_hash: String,
    pub(super) spec_hash: String,
    blocks: Vec<BlockView>,
    heights: BTreeMap<Byte32, u64>,
    transactions: BTreeMap<Byte32, ArchivedTransaction>,
}

impl Chain {
    pub(super) fn read(directory: &Path) -> Result<Self> {
        let spec_path = directory.join("ckb-node/specs/integration.toml").canonicalize()?;
        let spec = ChainSpec::load_from(&Resource::file_system(spec_path.clone())).map_err(|error| anyhow::anyhow!("{error}"))?;
        let consensus = Arc::new(spec.build_consensus().map_err(|error| anyhow::anyhow!("{error}"))?);
        let mut chain = Self {
            consensus,
            export_hash: String::new(),
            spec_hash: digest(&fs::read(&spec_path)?),
            blocks: Vec::new(),
            heights: BTreeMap::new(),
            transactions: BTreeMap::new(),
        };
        let archive = directory.join("chain-export.jsonl");
        let mut reader = BufReader::new(fs::File::open(&archive).with_context(|| format!("read {}", archive.display()))?);
        let mut hash = new_blake2b();
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line)? > 0 {
            hash.update(&line);
            let block: ckb_jsonrpc_types::BlockView = serde_json::from_slice(&line)?;
            let declared_hash: Byte32 = block.header.hash.clone().into();
            let block: BlockView = block.into();
            let number = u64::try_from(chain.blocks.len())?;
            ensure!(
                block.number() == number
                    && block.hash() == declared_hash
                    && block.transactions_root() == block.calc_transactions_root()
                    && block.proposals_hash() == block.calc_proposals_hash()
                    && block.header().extra_hash() == block.calc_extra_hash().extra_hash(),
                "block {number} differs from its exported header or body commitments"
            );
            if let Some(prior) = chain.blocks.last() {
                ensure!(block.parent_hash() == prior.hash(), "block {number} does not extend the exported parent");
            } else {
                ensure!(block.hash() == chain.consensus.genesis_hash(), "block export does not match the pinned chain specification");
            }
            ensure!(chain.heights.insert(block.hash(), number).is_none(), "repeated exported block hash");
            for (index, tx) in block.transactions().into_iter().enumerate() {
                let hash = tx.hash();
                let entry = ArchivedTransaction { tx, block: number, index };
                ensure!(chain.transactions.insert(hash, entry).is_none(), "duplicate canonical raw transaction hash");
            }
            chain.blocks.push(block);
            line.clear();
        }
        let mut bytes = [0; 32];
        hash.finalize(&mut bytes);
        chain.export_hash = prefixed(&bytes);
        ensure!(!chain.blocks.is_empty(), "empty canonical block export");
        Ok(chain)
    }

    pub(super) fn tip_number(&self) -> u64 {
        self.blocks.last().unwrap().number()
    }

    pub(super) fn check_committed(&self, tx: &TransactionView, number: u64, index: usize, block_hash: &[u8]) -> Result<()> {
        let archived = self.transactions.get(&tx.hash()).context("committed transaction hash absent from the canonical export")?;
        ensure!(
            archived.block == number
                && archived.index == index
                && self.blocks[number as usize].hash().as_slice() == block_hash
                && archived.tx.data().as_slice() == tx.data().as_slice(),
            "reported commitment differs from canonical block position or signed transaction bytes"
        );
        Ok(())
    }

    pub(super) fn check_uncommitted(&self, tx: &TransactionView) -> Result<()> {
        ensure!(
            !self.transactions.get(&tx.hash()).is_some_and(|entry| entry.tx.data().as_slice() == tx.data().as_slice()),
            "rejected signed bytes also appear in a committed block"
        );
        Ok(())
    }

    pub(super) fn at(self: &Arc<Self>, height: u64) -> Result<Snapshot> {
        let block = self.blocks.get(usize::try_from(height)?).context("replay tip is outside the canonical export")?;
        Ok(Snapshot { chain: self.clone(), tip: block.header() })
    }
}

#[derive(Clone)]
pub(super) struct Snapshot {
    chain: Arc<Chain>,
    pub(super) tip: HeaderView,
}

impl Snapshot {
    fn entry(&self, point: &OutPoint) -> Option<&ArchivedTransaction> {
        self.chain.transactions.get(&point.tx_hash()).filter(|entry| entry.block <= self.tip.number())
    }

    pub(super) fn resolve(&self, tx: TransactionView) -> Result<ResolvedTransaction> {
        // CKB's CyclesEstimator resolves stored Cells without checking whether
        // they remain live. The snapshot still excludes future introductions.
        resolve_transaction(tx, &mut HashSet::new(), self, self).map_err(Into::into)
    }
}

impl CellProvider for Snapshot {
    fn cell(&self, point: &OutPoint, eager_load: bool) -> CellStatus {
        let Some(entry) = self.entry(point) else { return CellStatus::Unknown };
        let index = u32::from(point.index()) as usize;
        let (Some(output), Some(data)) = (entry.tx.outputs().get(index), entry.tx.outputs_data().get(index)) else {
            return CellStatus::Unknown;
        };
        let header = self.chain.blocks[entry.block as usize].header();
        let mut cell = CellMetaBuilder::from_cell_output(output, data.raw_data())
            .out_point(point.clone())
            .transaction_info(TransactionInfo::new(header.number(), header.epoch(), header.hash(), entry.index))
            .build();
        if !eager_load {
            cell.mem_cell_data = None;
            cell.mem_cell_data_hash = None;
        }
        CellStatus::live_cell(cell)
    }
}

impl CellDataProvider for Snapshot {
    fn get_cell_data(&self, point: &OutPoint) -> Option<Bytes> {
        self.entry(point)?.tx.outputs_data().get(u32::from(point.index()) as usize).map(|data| data.raw_data())
    }

    fn get_cell_data_hash(&self, point: &OutPoint) -> Option<Byte32> {
        self.get_cell_data(point).map(|data| packed::CellOutput::calc_data_hash(&data))
    }
}

impl HeaderChecker for Snapshot {
    fn check_valid(&self, hash: &Byte32) -> Result<(), OutPointError> {
        self.get_header(hash).map(|_| ()).ok_or_else(|| OutPointError::InvalidHeader(hash.clone()))
    }
}

impl HeaderProvider for Snapshot {
    fn get_header(&self, hash: &Byte32) -> Option<HeaderView> {
        let height = *self.chain.heights.get(hash)?;
        (height <= self.tip.number()).then(|| self.chain.blocks[height as usize].header())
    }
}

impl ExtensionProvider for Snapshot {
    fn get_block_extension(&self, hash: &Byte32) -> Option<packed::Bytes> {
        let header = self.get_header(hash)?;
        self.chain.blocks[header.number() as usize].extension()
    }
}

pub(super) fn prefixed(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(bytes))
}

pub(super) fn digest(bytes: &[u8]) -> String {
    prefixed(&ckb_testtool::ckb_hash::blake2b_256(bytes))
}
