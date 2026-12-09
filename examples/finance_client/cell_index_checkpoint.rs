//! Local persistence for the read-only index. Resume by selecting a fresh
//! node tip, then use the existing bounded sync or rebuild from the node.

use super::cell_index::{BlockRef, CellIndex, Filter, Hash, IndexedCell, Journal, PointKey, Undo};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::ckb_blake2b256;
use ckb_types::{
    packed::{CellOutput, OutPoint},
    prelude::*,
};
use ring::hmac;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    path::Path,
};

const FORMAT: &[u8] = b"cellscript-cell-index-v1\n";
const SEALED_FORMAT: &[u8] = b"cellscript-sealed-cell-index-v1\n";
const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedIndex {
    genesis: Hash,
    filters: Vec<Filter>,
    max_depth: usize,
    floor: Option<BlockRef>,
    live: Vec<SavedCell>,
    journal: Vec<SavedBlock>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedCell {
    point: PointKey,
    output: String,
    data: String,
    created_in: BlockRef,
}

impl SavedCell {
    fn from_cell(point: PointKey, cell: &IndexedCell) -> Self {
        Self { point, output: hex::encode(cell.output.as_slice()), data: hex::encode(&cell.data), created_in: cell.created_in }
    }

    fn into_cell(self) -> Result<(PointKey, IndexedCell)> {
        let output =
            CellOutput::from_slice(&hex::decode(self.output)?).map_err(|error| anyhow!("invalid checkpoint CellOutput: {error}"))?;
        let out_point = OutPoint::new(self.point.0.pack(), self.point.1);
        let cell = IndexedCell { out_point, output, data: hex::decode(self.data)?.into(), created_in: self.created_in };
        Ok((self.point, cell))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedBlock {
    block: BlockRef,
    undo: Vec<SavedUndo>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum SavedUndo {
    Remove(PointKey),
    Restore(SavedCell),
}

impl CellIndex {
    /// Atomically replace the previous cache file. The directory must already
    /// exist and the caller owns sequencing of index updates and writes.
    pub fn save_checkpoint(&self, path: &Path) -> Result<()> {
        let payload = self.checkpoint_payload()?;
        write_checkpoint(path, FORMAT, &ckb_blake2b256(&payload), &payload)
    }

    pub(super) fn seal_checkpoint(&self, path: &Path, key: &hmac::Key) -> Result<()> {
        let payload = self.checkpoint_payload()?;
        write_checkpoint(path, SEALED_FORMAT, hmac::sign(key, &payload).as_ref(), &payload)
    }

    fn checkpoint_payload(&self) -> Result<Vec<u8>> {
        let saved = SavedIndex {
            genesis: self.genesis,
            filters: self.filters.clone(),
            max_depth: self.max_depth,
            floor: self.floor,
            live: self.live.iter().map(|(&point, cell)| SavedCell::from_cell(point, cell)).collect(),
            journal: self
                .journal
                .iter()
                .map(|entry| SavedBlock {
                    block: entry.block,
                    undo: entry
                        .undo
                        .iter()
                        .map(|undo| match undo {
                            Undo::Remove(point) => SavedUndo::Remove(*point),
                            Undo::Restore(point, cell) => SavedUndo::Restore(SavedCell::from_cell(*point, cell)),
                        })
                        .collect(),
                })
                .collect(),
        };
        Ok(serde_json::to_vec(&saved)?)
    }

    /// Recover a locally written snapshot for the exact expected scope.
    /// The checksum detects corrupt bytes. Current liveness comes from the node.
    pub fn load_checkpoint(path: &Path, genesis: Hash, filters: Vec<Filter>, max_depth: usize) -> Result<Self> {
        let index = Self::new(genesis, filters, max_depth).map_err(|error| anyhow!("Cell index checkpoint scope: {error:?}"))?;
        let bytes = read_checkpoint(path)?;
        let (digest, payload) = split_checkpoint(&bytes, FORMAT)?;
        ensure!(digest == ckb_blake2b256(payload), "Cell index checkpoint checksum mismatch");
        index.decode_checkpoint(payload)
    }

    pub(super) fn open_sealed_checkpoint(&self, path: &Path, key: &hmac::Key) -> Result<Self> {
        ensure!(path.symlink_metadata()?.is_file(), "sealed checkpoint must be a regular file");
        let bytes = read_checkpoint(path)?;
        let (digest, payload) = split_checkpoint(&bytes, SEALED_FORMAT)?;
        hmac::verify(key, payload, digest).map_err(|_| anyhow!("Cell index checkpoint authentication failed"))?;
        Self::new(self.genesis, self.filters.clone(), self.max_depth)
            .map_err(|error| anyhow!("Cell index checkpoint scope: {error:?}"))?
            .decode_checkpoint(payload)
    }

    fn decode_checkpoint(mut self, payload: &[u8]) -> Result<Self> {
        let saved: SavedIndex = serde_json::from_slice(payload).context("invalid Cell index checkpoint payload")?;
        ensure!(
            saved.genesis == self.genesis && saved.filters == self.filters && saved.max_depth == self.max_depth,
            "Cell index checkpoint scope mismatch"
        );
        ensure!(saved.journal.len() <= self.max_depth, "Cell index checkpoint journal exceeds rollback depth");
        self.floor = saved.floor;
        for record in saved.journal {
            let undo = record
                .undo
                .into_iter()
                .map(|change| match change {
                    SavedUndo::Remove(point) => Ok(Undo::Remove(point)),
                    SavedUndo::Restore(cell) => cell.into_cell().map(|(point, cell)| Undo::Restore(point, cell)),
                })
                .collect::<Result<_>>()?;
            self.journal.push_back(Journal { block: record.block, undo });
        }
        for cell in saved.live {
            let (point, cell) = cell.into_cell()?;
            ensure!(self.live.insert(point, cell).is_none(), "duplicate live OutPoint in Cell index checkpoint");
        }
        validate(&self)?;
        Ok(self)
    }
}

pub(super) fn write_checkpoint(path: &Path, format: &[u8], digest: &[u8], payload: &[u8]) -> Result<()> {
    ensure!(format.len() + digest.len() + payload.len() <= MAX_BYTES, "Cell index checkpoint exceeds its byte limit");
    let directory = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(format)?;
    file.write_all(digest)?;
    file.write_all(payload)?;
    file.as_file().sync_all()?;
    file.persist(path).context("atomically replace Cell index checkpoint")?;
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    Ok(())
}

pub(super) fn read_checkpoint(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_BYTES, "Cell index checkpoint exceeds its byte limit");
    Ok(bytes)
}

pub(super) fn split_checkpoint<'a>(bytes: &'a [u8], format: &[u8]) -> Result<(&'a [u8], &'a [u8])> {
    bytes.strip_prefix(format).and_then(|bytes| bytes.split_at_checked(32)).context("unknown or truncated Cell index checkpoint")
}

fn validate(index: &CellIndex) -> Result<()> {
    let mut previous = index.floor;
    let mut heights = BTreeMap::new();
    let mut hashes = BTreeSet::new();
    if let Some(floor) = index.floor {
        heights.insert(floor.height, floor.hash);
        hashes.insert(floor.hash);
    }
    for entry in &index.journal {
        let block = entry.block;
        let expected = previous.map_or(Some(0), |prior| prior.height.checked_add(1));
        ensure!(expected == Some(block.height) && hashes.insert(block.hash), "noncontiguous or duplicate Cell index checkpoint block");
        heights.insert(block.height, block.hash);
        previous = Some(block);
    }
    ensure!(heights.get(&0).is_none_or(|hash| hash == &index.genesis), "wrong genesis coordinate in Cell index checkpoint");

    let validate_cell = |cell: &IndexedCell, max: Option<BlockRef>| {
        let block = cell.created_in;
        ensure!(max.is_some_and(|max| block.height <= max.height), "future Cell in checkpoint");
        ensure!(heights.get(&block.height).is_none_or(|hash| hash == &block.hash), "wrong Cell creation block in checkpoint");
        ensure!(block.height != 0 || block.hash == index.genesis, "wrong genesis Cell in checkpoint");
        ensure!(index.filters.iter().any(|filter| filter.accepts(&cell.output)), "out-of-scope Cell in checkpoint");
        Ok(())
    };
    for cell in index.live.values() {
        validate_cell(cell, previous)?;
    }
    // Check the same undo order that a future fork will use, including Cells
    // created and spent in different transactions of the same block.
    let mut live: BTreeMap<_, _> = index.live.iter().map(|(&point, cell)| (point, cell)).collect();
    for entry in index.journal.iter().rev() {
        for change in entry.undo.iter().rev() {
            match change {
                Undo::Remove(point) => {
                    ensure!(
                        live.remove(point).is_some_and(|cell| cell.created_in == entry.block),
                        "missing or mismatched Cell in checkpoint undo"
                    );
                }
                Undo::Restore(point, cell) => {
                    validate_cell(cell, Some(entry.block))?;
                    ensure!(live.insert(*point, cell).is_none(), "duplicate restored Cell in checkpoint undo");
                }
            }
        }
    }
    ensure!(
        live.values().all(|cell| index.floor.is_some_and(|floor| cell.created_in.height <= floor.height)),
        "checkpoint undo did not reach its floor"
    );
    Ok(())
}
