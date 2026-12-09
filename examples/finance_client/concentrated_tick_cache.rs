//! Select a local tick checkpoint and verify it against a confirmed node tip.

use super::{
    read_at_node, read_ticks_paginated, require_live_snapshot, require_tip, script_hash, BlockRef, Digest, NodeHistoryError,
    PoolHistoryError, PoolKey, PoolSource, ReplayLimits, TickCheckpoint, TickContracts, TickSnapshot,
};
use anyhow::{ensure, Context, Result};
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::H256;
use serde::Serialize;
use std::{
    cmp::Reverse,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const RETAINED_CHECKPOINTS: usize = 8;
const MAX_DIRECTORY_ENTRIES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TickCheckpointRejection {
    FutureTip,
    NonCanonicalTip,
    Unreadable,
    CoordinateMismatch,
    ReplayBudget,
    InvalidState,
    InactiveState,
    InconsistentLineage,
}

#[derive(Debug, Default, Serialize)]
pub struct TickCacheRecovery {
    pub resumed_from: Option<BlockRef>,
    pub rejected: Vec<(BlockRef, TickCheckpointRejection)>,
    pub cache_errors: Vec<String>,
}

#[derive(Debug)]
pub struct CachedTickSnapshot {
    pub snapshot: TickSnapshot,
    pub recovery: TickCacheRecovery,
}

/// Recover at the caller's exact current tip. Files are replay hints, and
/// every returned snapshot passes the same confirmed liveness check.
pub fn read_ticks_cached(
    source: &PoolSource,
    key: &PoolKey,
    contracts: &TickContracts<'_>,
    tip: BlockRef,
    limits: ReplayLimits,
    cache_root: &Path,
    client: &CkbRpcClient,
) -> Result<CachedTickSnapshot, NodeHistoryError> {
    if client.get_block_hash(0u64.into())? != Some(H256::from(source.network)) {
        return Err(NodeHistoryError::WrongNetwork);
    }
    require_tip(client, tip)?;
    let directory = scope(cache_root, source.network, script_hash(&source.pool_type));
    let mut recovery = TickCacheRecovery::default();
    let candidates = match list(&directory) {
        Ok(candidates) => candidates,
        Err(error) => {
            recovery.cache_errors.push(format!("list tick checkpoints: {error:#}"));
            Vec::new()
        }
    };
    for (coordinate, path) in candidates.into_iter().take(RETAINED_CHECKPOINTS) {
        match recover(source, key, contracts, tip, limits, (coordinate, &path), client)? {
            Ok(snapshot) => {
                recovery.resumed_from = Some(coordinate);
                return Ok(complete(cache_root, snapshot, recovery));
            }
            Err(reason) => recovery.rejected.push((coordinate, reason)),
        }
    }

    let snapshot = read_ticks_paginated(source, key, contracts, tip, limits, client)?;
    Ok(complete(cache_root, snapshot, recovery))
}

fn complete(cache_root: &Path, snapshot: TickSnapshot, mut recovery: TickCacheRecovery) -> CachedTickSnapshot {
    if recovery.resumed_from != Some(snapshot.tip)
        && let Err(error) = store_tick_checkpoint(cache_root, &snapshot)
    {
        recovery.cache_errors.push(format!("persist tick checkpoint: {error:#}"));
    }
    CachedTickSnapshot { snapshot, recovery }
}

fn recover(
    source: &PoolSource,
    key: &PoolKey,
    contracts: &TickContracts<'_>,
    tip: BlockRef,
    limits: ReplayLimits,
    (coordinate, path): (BlockRef, &Path),
    client: &CkbRpcClient,
) -> Result<Result<TickSnapshot, TickCheckpointRejection>, NodeHistoryError> {
    use TickCheckpointRejection::{
        CoordinateMismatch, FutureTip, InactiveState, InconsistentLineage, InvalidState, NonCanonicalTip, ReplayBudget, Unreadable,
    };
    if coordinate.height > tip.height {
        return Ok(Err(FutureTip));
    }
    if client.get_block_hash(coordinate.height.into())? != Some(H256::from(coordinate.hash)) {
        return Ok(Err(NonCanonicalTip));
    }
    if limits.window_count(coordinate, tip).is_err() {
        return Ok(Err(ReplayBudget));
    }
    let Ok(checkpoint) = TickCheckpoint::load(path) else {
        return Ok(Err(Unreadable));
    };
    if checkpoint.tip != coordinate {
        return Ok(Err(CoordinateMismatch));
    }
    let resumed = read_at_node(source, tip, client, |fetch| {
        TickSnapshot::resume_paginated(source, key, contracts, tip, checkpoint, limits, fetch)
    })
    .and_then(|snapshot| {
        require_live_snapshot(source, &snapshot, client)?;
        Ok(snapshot)
    });
    match resumed {
        Ok(snapshot) => Ok(Ok(snapshot)),
        Err(NodeHistoryError::InvalidHistory(PoolHistoryError::TickCheckpoint)) => Ok(Err(InvalidState)),
        Err(NodeHistoryError::InvalidHistory(PoolHistoryError::InactiveCheckpointState)) => Ok(Err(InactiveState)),
        Err(NodeHistoryError::InvalidHistory(PoolHistoryError::Lineage)) => Ok(Err(InconsistentLineage)),
        Err(error) => Err(error),
    }
}

/// Persist a verified observation for the automatic reader's exact chain
/// and pool scope. Every future read reauthenticates the saved state.
pub fn store_tick_checkpoint(cache_root: &Path, snapshot: &TickSnapshot) -> Result<PathBuf> {
    let directory = scope(cache_root, snapshot.network, snapshot.pool);
    fs::create_dir_all(&directory)?;
    let name = format!("{:016x}-{}.bin", snapshot.tip.height, hex::encode(snapshot.tip.hash));
    let path = directory.join(name);
    snapshot.save_checkpoint(&path)?;

    // Always keep this validated tip, including when replacing a higher
    // cached tip after a rollback. Only evict entries named by this cache.
    for (_, obsolete) in list(&directory)?.into_iter().filter(|(tip, _)| *tip != snapshot.tip).skip(RETAINED_CHECKPOINTS - 1) {
        if let Err(error) = fs::remove_file(&obsolete)
            && error.kind() != ErrorKind::NotFound
        {
            return Err(error).context("evict an old tick checkpoint");
        }
    }
    Ok(path)
}

fn scope(root: &Path, network: Digest, pool: Digest) -> PathBuf {
    root.join(hex::encode(network)).join(hex::encode(pool))
}

fn list(directory: &Path) -> Result<Vec<(BlockRef, PathBuf)>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut candidates = Vec::new();
    for (index, entry) in entries.enumerate() {
        ensure!(index < MAX_DIRECTORY_ENTRIES, "tick checkpoint directory exceeds its entry limit");
        let entry = entry?;
        if let Some(coordinate) = entry.file_name().to_str().and_then(parse_name)
            && entry.file_type()?.is_file()
        {
            candidates.push((coordinate, entry.path()));
        }
    }
    candidates.sort_unstable_by_key(|(tip, _)| (Reverse(tip.height), tip.hash));
    Ok(candidates)
}

fn parse_name(name: &str) -> Option<BlockRef> {
    let (height, hash) = name.strip_suffix(".bin")?.split_once('-')?;
    if height.len() != 16
        || hash.len() != 64
        || !height.bytes().chain(hash.bytes()).all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return None;
    }
    let height = u64::from_str_radix(height, 16).ok()?;
    let mut digest = [0; 32];
    hex::decode_to_slice(hash, &mut digest).ok()?;
    Some(BlockRef { height, hash: digest })
}
