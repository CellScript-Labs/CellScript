use super::{
    backend::{prefixed, Backend, CELL_CAPACITY, FEE},
    bundle,
    cell_index::BlockRef,
    checked_operation_with_budget, operations, original_observation,
    pool_history::{
        read_node_history, HistoryReplay, Market, PoolHistory, PoolHistoryError, PoolPriceQuote, PoolSample, PoolSource,
        MAX_REPLAY_BLOCKS,
    },
    price_consumer::{check_a_for_b, ConsumerError, ConsumerPolicy, Execution},
    price_history::{HistoryError, MAX_OBSERVATIONS},
    price_history_cache::{PriceHistoryRecovery, PriceHistoryStore},
    protocol::{self, Pool, Programs, Wallet},
    quote,
    recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters},
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::ChainSnapshot,
    CommitBudget,
};
use anyhow::{bail, ensure, Context, Result};
use cellscript_ckb_adapter::recovery::{RecoveryObservation, RecoverySubject};
use ckb_types::{packed, prelude::*, H256};
use serde_json::{json, Value};
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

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

pub fn consume(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut Pool,
    wallet: &mut Wallet,
    original: &Observation,
    current: &Observation,
) -> Result<()> {
    const INPUT: u128 = 100;
    const CASE: &str = "operations-twap-wallet-consumer";
    let before = [protocol::value(node, &wallet.a)?, protocol::value(node, &wallet.b)?];
    let spot = quote::swap_exact_in(pool.state, quote::Direction::AForB, INPUT, 1)?;
    let comparison = current.quote()?;
    let policy = ConsumerPolicy {
        lookback_millis: comparison.end_millis - comparison.start_millis,
        max_window_age_millis: 120_000,
        max_tip_lag_millis: 120_000,
        max_sample_gap_millis: 60_000,
        min_segments: 3,
        min_mean_depth: 20_000,
        max_discount_bps: 1500,
    };
    let now_millis = wallet_clock_millis()?;
    let market = Market {
        network: node.network_domain,
        pool_type_hash: pool.identity.calc_script_hash().unpack(),
        assets: pool.assets.each_ref().map(|asset| asset.calc_script_hash().unpack()),
    };
    let execution = Execution {
        market,
        predecessor: &pool.points[0],
        tip: current.tip,
        now_millis,
        window_end_millis: comparison.end_millis,
        input: INPUT,
        quoted_output: spot.amount_out,
    };
    let check = |history: &PoolHistory, policy, request| check_a_for_b(history, policy, request);
    let checked = check(&current.history, policy, execution).map_err(|error| anyhow::anyhow!("TWAP wallet policy: {error:?}"))?;
    ensure!(checked.reference == comparison, "consumer used a different price than the independently integrated window");
    ensure!(
        check(&original.history, policy, execution) == Err(ConsumerError::History(PoolHistoryError::SnapshotChanged)),
        "orphaned price was accepted"
    );
    let older = Execution { window_end_millis: now_millis - policy.max_window_age_millis - 1, ..execution };
    ensure!(check(&current.history, policy, older) == Err(ConsumerError::WindowExpired), "aged historical window was accepted");
    let delayed = Execution { now_millis: comparison.end_millis + policy.max_tip_lag_millis + 1, ..execution };
    ensure!(
        check(&current.history, ConsumerPolicy { max_window_age_millis: u64::MAX, ..policy }, delayed)
            == Err(ConsumerError::History(PoolHistoryError::History(HistoryError::Stale))),
        "lagging tip was accepted"
    );
    let too_long = ConsumerPolicy { lookback_millis: policy.lookback_millis + 1, ..policy };
    ensure!(
        check(&current.history, too_long, execution)
            == Err(ConsumerError::History(PoolHistoryError::History(HistoryError::InsufficientHistory))),
        "incomplete window was accepted"
    );
    let too_sparse = ConsumerPolicy { max_sample_gap_millis: 1, ..policy };
    ensure!(
        matches!(
            check(&current.history, too_sparse, execution),
            Err(ConsumerError::History(PoolHistoryError::History(HistoryError::CadenceExceeded { .. })))
        ),
        "sparse window was accepted"
    );
    let too_shallow = ConsumerPolicy { min_mean_depth: u64::MAX, ..policy };
    ensure!(
        matches!(check(&current.history, too_shallow, execution), Err(ConsumerError::InsufficientDepth { .. })),
        "shallow window was accepted"
    );
    ensure!(
        matches!(
            check(&current.history, policy, Execution { quoted_output: 1, ..execution }),
            Err(ConsumerError::OutputBelowFloor { .. })
        ),
        "execution below the TWAP floor was accepted"
    );
    let funding = wallet.funding.last().context("no remaining real funding Cell")?.clone();
    let (transaction, next, amount_out) =
        protocol::swap(programs, node, pool, wallet, funding.clone(), INPUT, quote::Direction::AForB)?;
    ensure!(amount_out == spot.amount_out, "trade changed after TWAP consumption");
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, &transaction)?;
    let owner = node.owner(wallet.key);
    let bound = |asset: &packed::Script, amount| AssetAmountBound { asset: asset.clone(), encoding: AmountEncoding::U128Le, amount };
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: H256::from(ckb_hash::blake2b_256([CASE.as_bytes(), pool.identity.as_slice(), &current.tip.hash].concat())),
        operation: CASE.into(),
        owner: owner.clone(),
        recipient: owner,
        debits: vec![bound(&pool.assets[0], INPUT), bound(&pool.assets[1], 0)],
        credits: vec![bound(&pool.assets[1], checked.minimum_output)],
        subjects: vec![RecoverySubject::Type(pool.identity.clone()), RecoverySubject::Lock(pool.controller.clone())],
        maximum_fee_shannons: FEE,
        maximum_capacity_debit_shannons: FEE,
        maximum_occupied_capacity_shannons: 100 * CELL_CAPACITY,
    })?;
    let snapshot = ChainSnapshot { genesis: node.network_domain, tip: current.tip.hash, height: current.tip.height, confirmed: false };
    ensure!(
        observe_freshness(&node.rpc, snapshot, &prepared.observed_inputs)? == QuoteFreshness::Current,
        "TWAP observation changed before signing"
    );
    let signing_clock_millis = wallet_clock_millis()?;
    let at_signing = check(&current.history, policy, Execution { now_millis: signing_clock_millis, ..execution })
        .map_err(|error| anyhow::anyhow!("TWAP wallet policy before signing: {error:?}"))?;
    ensure!(at_signing == checked, "TWAP reference changed before signing");
    let budget = CommitBudget { cycles: 6_000_000, transaction_bytes: 6144, witness_bytes: 768 };
    let points = checked_operation_with_budget(node, programs, &prepared, intent, CASE, Some(budget))?;
    ensure!(wallet.funding()? == funding, "TWAP trade used a different funding Cell");
    operations::apply_swap(pool, wallet, points, next);
    ensure!(
        protocol::value(node, &wallet.a)? == before[0] - INPUT && protocol::value(node, &wallet.b)? == before[1] + amount_out,
        "wallet amounts differ from the checked TWAP trade"
    );
    let record = node.records.last_mut().context("missing TWAP trade record")?;
    record["twap_consumer"] = json!({
        "observation":quote_json(&checked.reference), "assets":market.assets.each_ref().map(|asset| prefixed(asset)),
        "checked_at_wallet_millis":now_millis,"rechecked_before_signing_wallet_millis":signing_clock_millis,
        "policy":{"lookback_millis":policy.lookback_millis,"max_window_age_millis":policy.max_window_age_millis,
            "max_tip_lag_millis":policy.max_tip_lag_millis,"max_sample_gap_millis":policy.max_sample_gap_millis,
            "min_segments":policy.min_segments,"min_mean_depth":policy.min_mean_depth,"max_discount_bps":policy.max_discount_bps},
        "input":INPUT.to_string(), "minimum_output":checked.minimum_output.to_string(), "actual_output":amount_out.to_string(),
        "inputs_rechecked_before_signing":prepared.observed_inputs.len(),
        "rejected":["orphaned-snapshot","expired-window","lagging-tip","insufficient-history","cadence-exceeded","insufficient-depth","below-output-floor"],
    });
    Ok(())
}

fn wallet_clock_millis() -> Result<u64> {
    Ok(u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?)
}

pub struct Observation {
    history: PoolHistory,
    tip: BlockRef,
    recovery: PriceHistoryRecovery,
}

pub fn price_store(node: &Backend) -> Result<PriceHistoryStore> {
    PriceHistoryStore::open(&node.run_dir.join("price-history"), &node.run_dir.join("price-history.key"))
}

impl Observation {
    pub fn read(node: &Backend, source: &PoolSource, expected_state: &packed::OutPoint) -> Result<Self> {
        let tip = node.rpc.get_tip_header()?;
        let tip = BlockRef { hash: tip.hash.into(), height: tip.inner.number.value() };
        let request = HistoryReplay { tip, retention: MAX_OBSERVATIONS, fetch_limit: MAX_REPLAY_BLOCKS as u64 };
        let (history, recovery) = price_store(node)?.read_pool(source, request, &node.rpc)?;
        ensure!(history.samples().back().is_some_and(|sample| sample.state == *expected_state), "unexpected end of pool history");
        Ok(Self { history, tip, recovery })
    }

    pub fn confirm_orphaned(&self, node: &Backend) -> Result<()> {
        ensure!(node.rpc.get_block_median_time(H256::from(self.tip.hash))?.is_none(), "orphaned tip still has a canonical median");
        Ok(())
    }

    pub fn save(&self, node: &Backend, source: &PoolSource, rollback: &Self, later: &Self) -> Result<()> {
        let first = self.quote()?;
        let second = later.quote()?;
        let clean = read_node_history(source, later.tip, MAX_OBSERVATIONS, &node.rpc)?;
        ensure!(
            self.recovery.resumed_from == Some(rollback.tip)
                && rollback.recovery.resumed_from == Some(rollback.tip)
                && rollback.recovery.future_checkpoints == 1
                && later.recovery.resumed_from == Some(rollback.tip)
                && later.recovery.replaced_checkpoints == 1
                && later.history.samples() == clean.samples()
                && later.history.covered_millis() == clean.covered_millis(),
            "constant-product price restart differs from clean recovery after reinclusion"
        );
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
            "checkpoint_recovery":{"first":self.recovery,"rollback":rollback.recovery,"replacement":later.recovery,"clean_samples_match":true},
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
