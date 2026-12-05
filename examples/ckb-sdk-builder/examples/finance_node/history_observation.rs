use super::{
    backend::{prefixed, Backend},
    cell_index::BlockRef,
    original_observation,
    pool_history::{read_node_history, PoolHistory, PoolHistoryError, PoolPriceQuote, PoolSample, PoolSource},
    price_history::MAX_OBSERVATIONS,
    protocol::Pool,
};
use anyhow::{bail, ensure, Context, Result};
use cellscript_ckb_adapter::recovery::RecoveryObservation;
use ckb_types::{packed, prelude::*, H256};
use serde_json::{json, Value};
use std::fs;

pub fn source(node: &Backend, pool: &Pool) -> Result<PoolSource> {
    let creation = pool.points.first().context("missing pool creation")?.clone();
    let committed = node.node.rpc("get_transaction", vec![json!(prefixed(creation.tx_hash().as_slice()))])?;
    let RecoveryObservation::Included(inclusion) = original_observation(&committed)? else {
        bail!("pool creation was not committed");
    };
    Ok(PoolSource {
        network: node.network_domain,
        pool_type: pool.identity.clone(),
        state_lock: pool.controller.clone(),
        creation,
        creation_block: BlockRef { hash: inclusion.block_hash.into(), height: inclusion.block_number },
    })
}

pub struct Observation {
    history: PoolHistory,
    tip: BlockRef,
}

impl Observation {
    pub fn read(node: &Backend, source: &PoolSource, expected_state: &packed::OutPoint) -> Result<Self> {
        let tip = node.rpc.get_tip_header()?;
        let tip = BlockRef { hash: tip.hash.into(), height: tip.inner.number.value() };
        let history = read_node_history(source, tip, MAX_OBSERVATIONS, &node.rpc)?;
        ensure!(history.samples().back().is_some_and(|sample| sample.state == *expected_state), "unexpected end of pool history");
        Ok(Self { history, tip })
    }

    pub fn confirm_orphaned(&self, node: &Backend) -> Result<()> {
        ensure!(node.rpc.get_block_median_time(H256::from(self.tip.hash))?.is_none(), "orphaned tip still has a canonical median");
        Ok(())
    }

    pub fn save(&self, node: &Backend, rollback: &Self, later: &Self) -> Result<()> {
        let first = self.quote()?;
        let second = later.quote()?;
        let original = self.history.samples().back().context("missing first inclusion sample")?;
        let reobserved = later.history.samples().back().context("missing second inclusion sample")?;
        ensure!(
            original.state == reobserved.state && original.block != reobserved.block,
            "same successor was not observed on a new block"
        );
        ensure!(self.history.samples().len() == later.history.samples().len(), "replacement branch has a different revision count");
        ensure!(
            self.history.samples().iter().take(self.history.samples().len() - 1).eq(rollback.history.samples())
                && later.history.samples().iter().take(later.history.samples().len() - 1).eq(rollback.history.samples()),
            "pool history before the replaced inclusion changed"
        );
        ensure!(
            self.history.quote(later.tip, first.start_millis, first.end_millis, first.end_millis, 0)
                == Err(PoolHistoryError::SnapshotChanged),
            "previous branch was accepted against the replacement tip"
        );
        let report = json!({
            "scope":"node-reconstructed-constant-product-history",
            "clock":"canonical-ckb-node-block-median-time-ms",
            "network":prefixed(&first.network),"pool_type_hash":prefixed(&first.pool_type_hash),
            "first_quote":quote_json(&first),"first_inclusion":sample_json(original),
            "rollback_tip":block_json(rollback.tip),
            "rollback_last_state":sample_json(rollback.history.samples().back().context("missing rollback sample")?),
            "second_quote":quote_json(&second),"second_inclusion":sample_json(reobserved),
            "samples":later.history.samples().iter().map(sample_json).collect::<Vec<_>>(),
            "old_snapshot_rejected":true,
            "node_median_unavailable_for_orphaned_tip":true,
            "independent_weighted_price_matches":true,
        });
        fs::write(node.run_dir.join("finance-pool-price-history.json"), serde_json::to_vec_pretty(&report)?)?;
        Ok(())
    }

    fn quote(&self) -> Result<PoolPriceQuote> {
        let samples = self.history.samples();
        let start = samples.front().context("missing creation sample")?.median_millis;
        let end = self.history.covered_millis();
        let quote =
            self.history.quote(self.tip, start, end, end, 0).map_err(|error| anyhow::anyhow!("node pool price history: {error:?}"))?;
        // Sum changes to the initial price, each weighted by time left in the window.
        let price = |sample: &PoolSample| -> i128 { (i128::from(sample.reserves[1]) << 32) / i128::from(sample.reserves[0]) };
        let mut previous = price(&samples[0]);
        let duration = i128::from(end - start);
        let mut reference = previous * duration;
        for sample in samples.iter().skip(1) {
            let current = price(sample);
            reference += (current - previous) * i128::from(end - sample.median_millis);
            previous = current;
        }
        ensure!(
            i128::from(quote.price_b_per_a_q32) == reference / duration && quote.segments >= 2,
            "node pool quote differs from the independent weighted reference"
        );
        Ok(quote)
    }
}

fn block_json(block: BlockRef) -> Value {
    json!({"hash":prefixed(&block.hash),"height":block.height})
}

fn sample_json(sample: &PoolSample) -> Value {
    json!({"state":prefixed(sample.state.as_slice()),"block":block_json(sample.block),"revision":sample.revision,
        "median_millis":sample.median_millis,"reserves":sample.reserves})
}

fn quote_json(quote: &PoolPriceQuote) -> Value {
    json!({"tip":block_json(quote.tip),"start_millis":quote.start_millis,"end_millis":quote.end_millis,
        "price_b_per_a_q32":quote.price_b_per_a_q32,"mean_geometric_depth":quote.mean_geometric_depth,
        "segments":quote.segments,"first":sample_json(&quote.first),"last":sample_json(&quote.last)})
}
