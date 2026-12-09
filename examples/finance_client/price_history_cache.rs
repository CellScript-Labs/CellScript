//! Resume confirmed pool price observations with a bounded packed-block scan.

use super::{
    cell_index::{BlockRef, Hash},
    cell_index_checkpoint::{read_checkpoint, split_checkpoint, write_checkpoint},
    cell_index_recovery::{candidates, file_name, load_writer_key, prune, RETAINED},
    concentrated_history::ConcentratedHistory,
    concentrated_pool::PoolKey,
    pool_history::{read_at_node, HistoryReplay, NodeHistoryError, PoolHistory, PoolSource, PriceSnapshot, TimedBlock},
};
use anyhow::{anyhow, ensure, Result};
use cellscript::{ckb_blake2b256, fixed_cell_builder::FixedCellContract};
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::prelude::Entity;
use ring::hmac;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

const FORMAT: &[u8] = b"cellscript-pool-price-history-v1\n";

pub struct PriceHistoryStore {
    directory: PathBuf,
    writer: hmac::Key,
}

#[derive(Debug, Default, Serialize)]
pub struct PriceHistoryRecovery {
    pub resumed_from: Option<BlockRef>,
    pub fetched_blocks: u64,
    pub future_checkpoints: usize,
    pub replaced_checkpoints: usize,
    pub invalid_checkpoints: usize,
    pub out_of_budget_checkpoints: usize,
    pub checkpoint_written: bool,
    pub cache_errors: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved<S> {
    scope: Hash,
    snapshot: PriceSnapshot<S>,
}

impl PriceHistoryStore {
    /// Reopening the same private writer key preserves the authenticated prefix.
    pub fn open(directory: &Path, writer_key: &Path) -> Result<Self> {
        Ok(Self { directory: directory.into(), writer: load_writer_key(writer_key)? })
    }

    pub fn read_pool(
        &self,
        source: &PoolSource,
        request: HistoryReplay,
        client: &CkbRpcClient,
    ) -> Result<(PoolHistory, PriceHistoryRecovery)> {
        let scope = scope(source, request.retention, "constant-product")?;
        self.read(
            source,
            request,
            scope,
            client,
            |prior, fetch| PoolHistory::replay_bounded(source, request, prior, fetch),
            PoolHistory::snapshot,
        )
    }

    pub fn read_concentrated(
        &self,
        source: &PoolSource,
        key: &PoolKey,
        layout: &FixedCellContract,
        request: HistoryReplay,
        client: &CkbRpcClient,
    ) -> Result<(ConcentratedHistory, PriceHistoryRecovery)> {
        let scope = scope(source, request.retention, ("concentrated", key.bytes().as_slice(), layout))?;
        self.read(
            source,
            request,
            scope,
            client,
            |prior, fetch| ConcentratedHistory::replay_bounded(source, key, layout, request, prior, fetch),
            ConcentratedHistory::snapshot,
        )
    }

    fn read<S: DeserializeOwned + Serialize, H>(
        &self,
        source: &PoolSource,
        request: HistoryReplay,
        scope: Hash,
        client: &CkbRpcClient,
        replay: impl FnOnce(
            Option<PriceSnapshot<S>>,
            &mut dyn FnMut(u64) -> Result<TimedBlock, NodeHistoryError>,
        ) -> Result<H, NodeHistoryError>,
        snapshot: impl FnOnce(&H) -> PriceSnapshot<S>,
    ) -> Result<(H, PriceHistoryRecovery)> {
        let mut recovery = PriceHistoryRecovery::default();
        let directory = self.directory.join(hex::encode(scope));
        let history = read_at_node(source, request.tip, client, |fetch| {
            let prior = self.select(&directory, request, scope, &mut recovery, |height| {
                Ok::<_, NodeHistoryError>(client.get_block_hash(height.into())?.map(|hash| hash.into()))
            })?;
            replay(prior, &mut |height| {
                recovery.fetched_blocks += 1;
                fetch(height)
            })
        })?;
        if recovery.resumed_from != Some(request.tip) {
            match self.persist(&directory, Saved { scope, snapshot: snapshot(&history) }) {
                Ok(()) => recovery.checkpoint_written = true,
                Err(error) => recovery.cache_errors.push(format!("persist price history: {error:#}")),
            }
        }
        Ok((history, recovery))
    }

    fn select<S: DeserializeOwned, E>(
        &self,
        directory: &Path,
        request: HistoryReplay,
        scope: Hash,
        recovery: &mut PriceHistoryRecovery,
        mut canonical: impl FnMut(u64) -> Result<Option<Hash>, E>,
    ) -> Result<Option<PriceSnapshot<S>>, E> {
        let paths = match candidates(directory) {
            Ok(paths) => paths,
            Err(error) => {
                recovery.cache_errors.push(format!("list price history: {error:#}"));
                return Ok(None);
            }
        };
        for path in paths.into_iter().rev().take(RETAINED) {
            let Ok(snapshot) = self.restore::<S>(&path, scope) else {
                recovery.invalid_checkpoints += 1;
                continue;
            };
            let anchor = snapshot.tip;
            let Some(span) = request.tip.height.checked_sub(anchor.height) else {
                recovery.future_checkpoints += 1;
                continue;
            };
            if canonical(anchor.height)? != Some(anchor.hash) {
                recovery.replaced_checkpoints += 1;
                continue;
            }
            if span >= request.fetch_limit {
                recovery.out_of_budget_checkpoints += 1;
                continue;
            }
            recovery.resumed_from = Some(anchor);
            return Ok(Some(snapshot));
        }
        Ok(None)
    }

    fn restore<S: DeserializeOwned>(&self, path: &Path, scope: Hash) -> Result<PriceSnapshot<S>> {
        ensure!(path.symlink_metadata()?.is_file(), "price checkpoint must be a regular file");
        let bytes = read_checkpoint(path)?;
        let (tag, payload) = split_checkpoint(&bytes, FORMAT)?;
        hmac::verify(&self.writer, payload, tag).map_err(|_| anyhow!("price checkpoint authentication failed"))?;
        let Saved { scope: stored_scope, snapshot } = serde_json::from_slice::<Saved<S>>(payload)?;
        ensure!(
            scope == stored_scope && path.file_name().is_some_and(|name| name == file_name(snapshot.tip).as_str()),
            "price checkpoint scope or coordinate differs"
        );
        Ok(snapshot)
    }

    fn persist<S: Serialize>(&self, directory: &Path, saved: Saved<S>) -> Result<()> {
        fs::create_dir_all(directory)?;
        let path = directory.join(file_name(saved.snapshot.tip));
        let payload = serde_json::to_vec(&saved)?;
        write_checkpoint(&path, FORMAT, hmac::sign(&self.writer, &payload).as_ref(), &payload)?;
        prune(directory, &path)
    }
}

fn scope(source: &PoolSource, retention: usize, model: impl Serialize) -> Result<Hash> {
    Ok(ckb_blake2b256(&serde_json::to_vec(&(
        FORMAT,
        source.network,
        source.pool_type.as_slice(),
        source.state_lock.as_slice(),
        source.creation.as_slice(),
        source.creation_block,
        retention,
        model,
    ))?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::concentrated_history::ConcentratedSample;
    use crate::{pool_history::Market, price_history::Observation};
    use ckb_types::{packed, prelude::*};
    use std::{collections::VecDeque, convert::Infallible};

    #[test]
    fn restarted_price_cache_rejects_future_replaced_modified_and_foreign_scope() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("history");
        let key = tmp.path().join("writer.key");
        let store = PriceHistoryStore::open(&root, &key).unwrap();
        let scope = [42; 32];
        let coordinate = |height, tag| BlockRef { height, hash: [tag; 32] };
        let directory = root.join(hex::encode(scope));
        let market = Market { network: [1; 32], pool_type_hash: [2; 32], assets: [[3; 32], [4; 32]] };
        let sample = ConcentratedSample {
            point: packed::OutPoint::new([12; 32].pack(), 0),
            block: coordinate(3, 3),
            tick_root: [5; 32],
            sqrt_price_q32: 1 << 32,
            fee_growth_q64: [u128::MAX, 1 << 104],
            observation: Observation { sequence: 7, time: 30, source: [3; 32], price_q32: 1 << 32, tick: 0, active_liquidity: 200 },
        };
        let saved = |stored_scope, tip| Saved {
            scope: stored_scope,
            snapshot: PriceSnapshot { market, tip, through: 40, samples: VecDeque::from([sample.clone()]) },
        };
        let anchor = coordinate(4, 4);
        store.persist(&directory, saved(scope, anchor)).unwrap();
        store.persist(&directory, saved(scope, coordinate(5, 99))).unwrap();
        store.persist(&directory, saved(scope, coordinate(7, 7))).unwrap();
        store.persist(&directory, saved([43; 32], coordinate(8, 8))).unwrap();
        let modified = coordinate(9, 9);
        store.persist(&directory, saved(scope, modified)).unwrap();
        let file = directory.join(file_name(modified));
        let mut bytes = fs::read(&file).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(file, bytes).unwrap();
        drop(store);

        let store = PriceHistoryStore::open(&root, &key).unwrap();
        let request = HistoryReplay { tip: coordinate(6, 6), retention: 2, fetch_limit: 3 };
        let mut recovery = PriceHistoryRecovery::default();
        let recovered = store
            .select::<ConcentratedSample, Infallible>(&directory, request, scope, &mut recovery, |height| Ok(Some([height as u8; 32])))
            .unwrap()
            .unwrap();
        assert_eq!(recovered.samples, [sample]);
        assert_eq!(recovery.resumed_from, Some(anchor));
        assert_eq!(recovery.invalid_checkpoints, 2);
        assert_eq!(recovery.future_checkpoints, 1);
        assert_eq!(recovery.replaced_checkpoints, 1);
        let foreign = PriceHistoryStore::open(&root, &tmp.path().join("different.key")).unwrap();
        assert!(foreign.restore::<ConcentratedSample>(&directory.join(file_name(anchor)), scope).is_err());
    }
}
