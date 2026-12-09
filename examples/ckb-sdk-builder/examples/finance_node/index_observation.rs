//! Read-only pool index observations around the existing private-node reorg.

use super::{
    backend::{prefixed, Backend},
    cell_index::{BlockRef, CellIndex, Filter, IndexedCell},
    cell_index_recovery::Recovery,
    cell_index_rpc::sync_node_tip,
    pool_discovery::index_store,
    protocol::Pool,
};
use anyhow::{anyhow, ensure, Context, Result};
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::{packed::OutPoint, prelude::*};
use serde_json::{json, Value};
use std::{env, fs, path::PathBuf, process::Command};

const FETCH_BUDGET: usize = 4096;
const ROLLBACK_DEPTH: usize = 64;
const CHECKPOINT: &str = "finance-cell-index.checkpoint";

pub struct IndexObservation {
    filters: Vec<Filter>,
    predecessors: Vec<OutPoint>,
    initial: Vec<IndexedCell>,
    before: Recovery,
    included: Option<(OutPoint, BlockRef, Recovery)>,
    rollback: Option<Recovery>,
}

impl IndexObservation {
    pub fn start(node: &Backend, pool: &Pool) -> Result<Self> {
        ensure!(pool.points.len() == 3, "expected the pool state and two reserve Cells");
        let mut filters =
            vec![Filter::TypeHash(pool.identity.calc_script_hash().unpack()), Filter::TypeHash(pool.lp.calc_script_hash().unpack())];
        for point in &pool.points[1..] {
            let (output, _) = node.live.get(point).context("reserve predecessor missing from fixture")?;
            filters.push(Filter::LockHash(output.lock().calc_script_hash().unpack()));
        }
        let scope = CellIndex::new(node.network_domain, filters.clone(), ROLLBACK_DEPTH).map_err(|error| anyhow!("{error:?}"))?;
        let (index, before) = index_store(&node.run_dir)?.sync_node_tip(scope, &node.rpc, FETCH_BUDGET)?;
        ensure!(before.resumed_from.is_none() && before.checkpoint_written, "initial observation must save a clean replay");
        for point in &pool.points {
            ensure!(index.get(point).is_some(), "index missed a pool or reserve predecessor");
        }
        verify_live(node, &index, &filters)?;
        Ok(Self {
            filters,
            predecessors: pool.points.clone(),
            initial: index.cells().cloned().collect(),
            before,
            included: None,
            rollback: None,
        })
    }

    pub fn included(&mut self, node: &Backend, point: OutPoint, observed: &Value) -> Result<()> {
        let (index, recovery) = self.resume(node, self.before.selected)?;
        ensure!(recovery.fetched_blocks > 0, "first inclusion did not fetch a checkpoint suffix");
        for predecessor in &self.predecessors {
            ensure!(index.get(predecessor).is_none(), "index still contains a spent pool or reserve predecessor");
        }
        verify_live(node, &index, &self.filters)?;
        let created = confirmed_creation(&index, &point, observed)?;
        self.included = Some((point, created, recovery));
        Ok(())
    }

    pub fn rolled_back(&mut self, node: &Backend) -> Result<()> {
        let (point, _, first) = self.included.as_ref().context("first inclusion was not observed")?;
        let (index, recovery) = self.resume(node, first.selected)?;
        ensure!(index.get(point).is_none(), "index still contains the orphaned pool successor");
        ensure!(index.cells().eq(&self.initial), "rollback did not restore the pool, reserves and LP Cells exactly");
        ensure!(
            recovery.selected.height < first.selected.height && recovery.fetched_blocks == 0,
            "expected rollback using the retained journal"
        );
        // Exercise unattended selection of the older canonical snapshot after
        // the newest checkpoint is damaged, using the same process handoff.
        let path = index_store(&node.run_dir)?.checkpoint_path(&index, first.selected)?;
        fs::write(path, b"truncated Cell index checkpoint")?;
        self.rollback = Some(recovery);
        Ok(())
    }

    pub fn finish(self, node: &Backend, observed: &Value) -> Result<()> {
        let rollback = self.rollback.as_ref().context("rollback was not observed")?;
        let (index, after) = self.resume(node, rollback.selected)?;
        ensure!(after.rejected_checkpoints == 1 && after.fetched_blocks > 0, "restart did not skip its damaged newest snapshot");
        let (point, first, inclusion) = self.included.context("first inclusion was not observed")?;
        let second = confirmed_creation(&index, &point, observed)?;
        ensure!(first != second, "index recorded the same block after reinclusion");

        verify_live(node, &index, &self.filters)?;
        let mut clean =
            CellIndex::new(node.network_domain, self.filters.clone(), ROLLBACK_DEPTH).map_err(|error| anyhow!("{error:?}"))?;
        let rebuilt = observe(&node.rpc, &mut clean)?;
        ensure!(after.selected == rebuilt, "node tip moved during index replay comparison");
        ensure!(index.cells().eq(clean.cells()), "resumed index differs from a clean reconstruction");
        let legacy = node.run_dir.join(CHECKPOINT);
        index.save_checkpoint(&legacy)?;
        let exported = CellIndex::load_checkpoint(&legacy, node.network_domain, self.filters.clone(), ROLLBACK_DEPTH)?;
        ensure!(exported.cells().eq(index.cells()), "exported index differs from recovered checkpoint");
        let record = json!({
            "scope":"pinned-disposable-node-finance-pool-reserve-and-lp-observation",
            "genesis_hash":node.genesis,
            "predecessor": prefixed(self.predecessors[0].as_slice()),
            "successor": prefixed(point.as_slice()),
            "reserve_predecessors": self.predecessors[1..].iter().map(|point| prefixed(point.as_slice())).collect::<Vec<_>>(),
            "lp_live_cells":clean.cells().filter(|cell| self.filters[1].accepts(&cell.output)).count(),
            "filters":self.filters,
            "before": block_json(self.before.selected),
            "first_inclusion": block_json(first),
            "rollback": block_json(rollback.selected),
            "second_inclusion": block_json(second),
            "rebuilt_tip": block_json(rebuilt),
            "live_cells":clean.cells().count(),
            "clean_replay_matches":true,
            "checkpoint_resumed_processes":3,
            "checkpoint_bytes":fs::metadata(index_store(&node.run_dir)?.checkpoint_path(&index, after.selected)?)?.len(),
            "recovery":{"cold":self.before,"included":inclusion,"rollback":rollback,"reincluded":after},
        });
        fs::write(node.run_dir.join("finance-cell-index-reorg.json"), serde_json::to_vec_pretty(&record)?)?;
        Ok(())
    }

    fn resume(&self, node: &Backend, expected_previous: BlockRef) -> Result<(CellIndex, Recovery)> {
        let output = Command::new(env::current_exe()?)
            .arg("--index-observer")
            .arg(&node.node.rpc_url)
            .arg(&node.run_dir)
            .arg(hex::encode(node.network_domain))
            .arg(serde_json::to_string(&self.filters)?)
            .output()?;
        ensure!(output.status.success(), "Cell index observer: {}", String::from_utf8_lossy(&output.stderr));
        let recovery: Recovery = serde_json::from_slice(&output.stdout)?;
        ensure!(
            recovery.resumed_from == Some(expected_previous) && recovery.checkpoint_written,
            "observer did not persist the expected recovery"
        );
        let scope = CellIndex::new(node.network_domain, self.filters.clone(), ROLLBACK_DEPTH).map_err(|error| anyhow!("{error:?}"))?;
        let index = index_store(&node.run_dir)?.read_saved(&scope, recovery.selected)?;
        Ok((index, recovery))
    }
}

pub fn run_observer(mut args: impl Iterator<Item = String>) -> Result<()> {
    let rpc = args.next().context("missing observer RPC URL")?;
    let path = PathBuf::from(args.next().context("missing observer run directory")?);
    let genesis: [u8; 32] = decode_hash(args.next().context("missing observer genesis hash")?)?;
    let filters = serde_json::from_str(&args.next().context("missing observer filters")?)?;
    ensure!(args.next().is_none(), "unexpected observer argument");
    let client = CkbRpcClient::new(&rpc);
    let scope = CellIndex::new(genesis, filters, ROLLBACK_DEPTH).map_err(|error| anyhow!("{error:?}"))?;
    let (_, recovery) = index_store(&path)?.sync_node_tip(scope, &client, FETCH_BUDGET)?;
    println!("{}", serde_json::to_string(&recovery)?);
    Ok(())
}

fn decode_hash(text: String) -> Result<[u8; 32]> {
    hex::decode(text)?.try_into().map_err(|_| anyhow!("observer hash must be 32 bytes"))
}

fn verify_live(node: &Backend, index: &CellIndex, filters: &[Filter]) -> Result<()> {
    let mut expected = 0;
    for (point, (output, data)) in &node.live {
        if filters.iter().any(|filter| filter.accepts(output)) {
            let cell = index.get(point).context("index missed a matching fixture Cell")?;
            ensure!(cell.output == *output && cell.data == *data, "indexed Cell bytes differ from the committed fixture output");
            expected += 1;
        }
    }
    ensure!(index.cells().count() == expected, "index returned an unexpected live Cell");
    Ok(())
}

fn observe(client: &CkbRpcClient, index: &mut CellIndex) -> Result<BlockRef> {
    sync_node_tip(index, client, FETCH_BUDGET).map_err(|error| anyhow!("index RPC observation: {error:?}"))
}

fn confirmed_creation(index: &CellIndex, point: &OutPoint, observed: &Value) -> Result<BlockRef> {
    let created = index.get(point).context("index missed the pool successor")?.created_in;
    ensure!(
        observed["tx_status"]["block_hash"].as_str() == Some(&prefixed(&created.hash)),
        "indexed block differs from get_transaction inclusion"
    );
    Ok(created)
}

fn block_json(block: BlockRef) -> Value {
    json!({"hash":prefixed(&block.hash),"height":block.height})
}
