//! Read-only pool index observations around the existing private-node reorg.

use super::{
    backend::{prefixed, Backend},
    cell_index::{BlockRef, CellIndex, Filter},
    cell_index_rpc::sync_node_tip,
    protocol::Pool,
};
use anyhow::{ensure, Context, Result};
use ckb_types::{packed::OutPoint, prelude::*};
use serde_json::{json, Value};
use std::fs;

const FETCH_BUDGET: usize = 4096;

pub struct IndexObservation {
    index: CellIndex,
    filter: Filter,
    predecessor: OutPoint,
    before: BlockRef,
    included: Option<(OutPoint, BlockRef)>,
    rollback: Option<BlockRef>,
}

impl IndexObservation {
    pub fn start(node: &Backend, pool: &Pool) -> Result<Self> {
        let filter = Filter::TypeHash(pool.identity.calc_script_hash().unpack());
        let mut index = CellIndex::new(node.network_domain, vec![filter], 64).map_err(|error| anyhow::anyhow!("{error:?}"))?;
        let before = observe(node, &mut index)?;
        let predecessor = pool.points[0].clone();
        ensure!(index.get(&predecessor).is_some(), "index missed the exact pool predecessor");
        Ok(Self { index, filter, predecessor, before, included: None, rollback: None })
    }

    pub fn included(&mut self, node: &Backend, point: OutPoint, observed: &Value) -> Result<()> {
        observe(node, &mut self.index)?;
        ensure!(self.index.get(&self.predecessor).is_none(), "index still contains the spent pool predecessor");
        let created = confirmed_creation(&self.index, &point, observed)?;
        self.included = Some((point, created));
        Ok(())
    }

    pub fn rolled_back(&mut self, node: &Backend) -> Result<()> {
        let rollback = observe(node, &mut self.index)?;
        let (point, _) = self.included.as_ref().context("first inclusion was not observed")?;
        ensure!(self.index.get(point).is_none(), "index still contains the orphaned pool successor");
        ensure!(self.index.get(&self.predecessor).is_some(), "index missed the restored pool predecessor");
        self.rollback = Some(rollback);
        Ok(())
    }

    pub fn finish(mut self, node: &Backend, observed: &Value) -> Result<()> {
        let after = observe(node, &mut self.index)?;
        let (point, first) = self.included.context("first inclusion was not observed")?;
        let second = confirmed_creation(&self.index, &point, observed)?;
        ensure!(first != second, "index recorded the same block after reinclusion");

        let mut clean = CellIndex::new(node.network_domain, vec![self.filter], 64).map_err(|error| anyhow::anyhow!("{error:?}"))?;
        let rebuilt = observe(node, &mut clean)?;
        ensure!(after == rebuilt, "node tip moved during index replay comparison");
        ensure!(self.index.cells().eq(clean.cells()), "incremental index differs from a clean reconstruction");
        let record = json!({
            "scope":"pinned-disposable-node-finance-pool-observation",
            "genesis_hash":node.genesis,
            "predecessor": prefixed(self.predecessor.as_slice()),
            "successor": prefixed(point.as_slice()),
            "before": block_json(self.before),
            "first_inclusion": block_json(first),
            "rollback": block_json(self.rollback.context("rollback was not observed")?),
            "second_inclusion": block_json(second),
            "rebuilt_tip": block_json(rebuilt),
            "live_cells":clean.cells().count(),
            "clean_replay_matches":true,
        });
        fs::write(node.run_dir.join("finance-cell-index-reorg.json"), serde_json::to_vec_pretty(&record)?)?;
        Ok(())
    }
}

fn observe(node: &Backend, index: &mut CellIndex) -> Result<BlockRef> {
    sync_node_tip(index, &node.rpc, FETCH_BUDGET).map_err(|error| anyhow::anyhow!("index RPC observation: {error:?}"))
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
