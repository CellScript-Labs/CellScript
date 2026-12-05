//! Canonical local storage for the leaves of a confirmed tick snapshot.

use super::{BlockRef, Digest, TickSnapshot};
use crate::{
    concentrated_positions::MAX_TICK,
    concentrated_tick_index::{Tick, TICK_BYTES},
};
use anyhow::{ensure, Context, Result};
use cellscript::ckb_blake2b256;
use ckb_types::{packed, prelude::*};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};

const FORMAT: &[u8] = b"cellscript-concentrated-ticks-v1\n";
const DIGEST_BYTES: usize = 32;
const BLOCK_BYTES: usize = DIGEST_BYTES + size_of::<u64>();
const POINT_BYTES: usize = DIGEST_BYTES + size_of::<u32>();
const LEAF_BYTES: usize = size_of::<u64>() + TICK_BYTES;
const HEADER_BYTES: usize = 2 * DIGEST_BYTES + 2 * BLOCK_BYTES + POINT_BYTES;
const MAX_BYTES: usize = FORMAT.len() + DIGEST_BYTES + HEADER_BYTES + (MAX_TICK as usize + 1) * LEAF_BYTES;

pub struct TickCheckpoint {
    pub(super) network: Digest,
    pub(super) pool: Digest,
    pub(super) tip: BlockRef,
    pub(super) state_block: BlockRef,
    pub(super) state: packed::OutPoint,
    pub(super) leaves: Vec<(u64, Tick)>,
}

impl TickCheckpoint {
    pub(super) fn save(snapshot: &TickSnapshot, path: &Path) -> Result<()> {
        let mut payload = Vec::with_capacity(HEADER_BYTES + snapshot.index.initialized().len() * LEAF_BYTES);
        payload.extend(snapshot.network);
        payload.extend(snapshot.pool);
        for block in [snapshot.tip, snapshot.state_block] {
            payload.extend(block.hash);
            payload.extend(block.height.to_le_bytes());
        }
        payload.extend(snapshot.state.as_slice());
        for (index, leaf) in snapshot.index.initialized() {
            payload.extend(index.to_le_bytes());
            payload.extend(leaf.packed_bytes());
        }
        let directory = path.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        temporary.write_all(FORMAT)?;
        temporary.write_all(&ckb_blake2b256(&payload))?;
        temporary.write_all(&payload)?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).context("atomically replace the tick checkpoint")?;
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        File::open(path)?.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= MAX_BYTES, "tick checkpoint exceeds its byte limit");
        let (checksum, payload) = bytes
            .strip_prefix(FORMAT)
            .and_then(|bytes| bytes.split_at_checked(DIGEST_BYTES))
            .context("unknown or truncated tick checkpoint")?;
        ensure!(checksum == ckb_blake2b256(payload), "tick checkpoint checksum mismatch");
        let (header, leaves) = payload.split_at_checked(HEADER_BYTES).context("truncated tick checkpoint header")?;
        ensure!(leaves.len().is_multiple_of(LEAF_BYTES), "truncated tick checkpoint leaf");
        let (scope, location) = header.split_at(2 * DIGEST_BYTES);
        let (tip, rest) = location.split_at(BLOCK_BYTES);
        let (state_block, state) = rest.split_at(BLOCK_BYTES);
        let mut decoded = Vec::with_capacity(leaves.len() / LEAF_BYTES);
        for leaf in leaves.chunks_exact(LEAF_BYTES) {
            let (index, leaf) = leaf.split_at(size_of::<u64>());
            let index = u64::from_le_bytes(index.try_into()?);
            ensure!(
                index <= MAX_TICK && decoded.last().is_none_or(|(previous, _)| *previous < index),
                "tick checkpoint leaves must use increasing admitted indices"
            );
            let magnitude = i64::try_from(u128::from_le_bytes(leaf[16..32].try_into()?))?;
            let net = match leaf[32] {
                0 => magnitude,
                1 if magnitude != 0 => -magnitude,
                _ => anyhow::bail!("noncanonical tick checkpoint sign"),
            };
            decoded.push((
                index,
                Tick {
                    gross: u128::from_le_bytes(leaf[..16].try_into()?),
                    net,
                    growth_outside: [u128::from_le_bytes(leaf[33..49].try_into()?), u128::from_le_bytes(leaf[49..].try_into()?)],
                },
            ));
        }
        Ok(Self {
            network: scope[..DIGEST_BYTES].try_into()?,
            pool: scope[DIGEST_BYTES..].try_into()?,
            tip: decode_block(tip)?,
            state_block: decode_block(state_block)?,
            state: packed::OutPoint::from_slice(state)?,
            leaves: decoded,
        })
    }
}

fn decode_block(bytes: &[u8]) -> Result<BlockRef> {
    let (hash, height) = bytes.split_at(DIGEST_BYTES);
    Ok(BlockRef { hash: hash.try_into()?, height: u64::from_le_bytes(height.try_into()?) })
}
