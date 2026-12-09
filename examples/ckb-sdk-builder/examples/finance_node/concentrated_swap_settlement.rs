use super::*;
use crate::{
    backend::FEE,
    concentrated_settlement::{prepare_swap, receipt_fields, receipt_script, swap_witnesses, SwapWitness, STEPS},
    concentrated_tick_history::cache::{store_tick_checkpoint, TickCheckpointRejection},
    pool_history::NodeHistoryError,
    route_search::{discover, ChainSnapshot, Costs, IndexedPool, PoolModel, Search, Trade},
};

use ckb_types::core::Capacity;

const ROUTE_COSTS: Costs = Costs { fee_shannons: FEE, cycles: 5_000_000, witness_bytes: 4_608, occupied_shannons: 200_000_000_000 };

pub(super) fn observe(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    live: &mut LivePosition,
    wallet: &mut Wallet,
) -> Result<Value> {
    let mut settlements = Vec::new();
    let [lower, upper] = live.position.boundaries;
    for (direction, amount, limit_tick, label) in [
        (Direction::BToA, Amount::ExactInput { gross: 100, minimum_output: 1 }, upper + 1, "concentrated-swap-up-to-empty-range"),
        (Direction::AToB, Amount::ExactOutput { output: 4, maximum_input: 20 }, lower + 1, "concentrated-swap-down-from-empty-range"),
    ] {
        let request = Request {
            direction,
            amount,
            price_limit: range::price_at_tick(limit_tick).context("swap price limit")?,
            fee_bps: pool.key.fee,
            step_limit: STEPS,
        };
        settlements.push(settle(node, programs, pool, live, wallet, request, label)?);
    }
    Ok(json!(settlements))
}

fn settle(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    live: &mut LivePosition,
    wallet: &mut Wallet,
    request: Request,
    label: &str,
) -> Result<Value> {
    let tip = current_tip(node)?;
    let cold_windows = if request.direction == Direction::BToA {
        let windows =
            COLD_REPLAY.window_count(pool.creation_block, tip).map_err(|error| anyhow::anyhow!("cold tick window: {error:?}"))?;
        ensure!(windows > 1, "cold tick replay fixture should cross a window boundary");
        Some(windows)
    } else {
        None
    };
    let CachedTickSnapshot { snapshot: before, recovery } = observe_cached_ticks(node, programs, pool, tip)?;
    ensure!(
        recovery.resumed_from.is_none() == cold_windows.is_some() && recovery.cache_errors.is_empty(),
        "{label} recovered the quote by an unexpected path {recovery:?}"
    );
    ensure!(before.state == live.cells[0] && before.balances == live.balances, "{label} replayed a different pool predecessor");
    let hash = script_hash(&pool.identity);
    let source_asset = usize::from(request.direction == Direction::BToA);
    let quoted = quote_from_confirmed_index(pool, &before, request, source_asset)?;
    let plan = prepare_swap(hash, before.balances, before.index, request).with_context(|| format!("{label} swap quote"))?;
    ensure!([plan.input, plan.output] == quoted, "{label} route and settlement quotes differ");
    ensure!(plan.crossings == [live.position.boundaries[1]], "{label} did not cross the live upper tick");
    let wallet_input = &live.funding_cells[source_asset];
    let change = value(node, wallet_input)?.checked_sub(u128::from(plan.input)).context("swap funding")?;
    let owner = node.owner(wallet.key);
    let receipt_type = receipt_script(hash, &live.cells[0], programs.swap.script(&[]).code_hash());
    let receipt = programs.swap.data("SwapReceipt", &receipt_fields(hash, script_hash(&owner), request))?;
    let mut outputs = pool_cells(programs, pool, plan.successor)?;
    outputs.push(cell(owner.clone(), Some(receipt_type), receipt));
    outputs.push(token_cell(&programs.asset, node, &pool.key.assets[1 - source_asset], wallet.key, u128::from(plan.output))?);
    outputs.push(token_cell(&programs.asset, node, &pool.key.assets[source_asset], wallet.key, change)?);
    let expected = outputs.clone();
    outputs.push(cell(owner.clone(), None, vec![]));
    let occupied_shannons = outputs.iter().try_fold(0u64, |total, (output, data)| {
        let used = output.occupied_capacity(Capacity::bytes(data.len())?)?.as_u64();
        total.checked_add(used).context("sum of occupied route capacity")
    })?;
    ensure!(occupied_shannons <= ROUTE_COSTS.occupied_shannons, "{label} exceeds its route capacity estimate");
    let mut inputs = live.cells[..3].to_vec();
    inputs.extend([wallet_input.clone(), wallet.funding()?]);
    let coordinates = [Arg::U64(0), Arg::U64(0)];
    let leg = SwapWitness {
        state_input: 0,
        state_output: 0,
        pool_entry: programs.pool.witness(&coordinates)?,
        receipt_entry: programs.swap.witness(&coordinates)?,
        range_entries: None,
        proof: &plan.proof,
    };
    let witnesses = swap_witnesses([leg], inputs.len(), outputs.len())
        .map_err(|error| anyhow::anyhow!("concentrated swap witness layout: {error:?}"))?;
    let tx = node.build(&inputs, outputs, expected.len(), witnesses)?;
    let before_reorg = (request.direction == Direction::AToB).then(|| node.live.clone());
    let (signed, admission) = submit_with_limits(node, programs, &tx, 7500, ROUTE_COSTS.witness_bytes as usize)?;
    let points = node.complete_submitted(&signed, label, admission)?;
    for (point, output) in points.iter().zip(&expected) {
        ensure!(node.refresh(point)? == *output, "{label} committed a different Cell than the SDK built");
    }
    let CachedTickSnapshot { snapshot: mut after, recovery: successor_recovery } =
        observe_cached_ticks(node, programs, pool, current_tip(node)?)?;
    ensure!(successor_recovery.resumed_from == Some(before.tip), "{label} did not resume the validated quote checkpoint");
    ensure!(after.state == points[0] && after.balances == plan.successor, "{label} replayed a different successor");
    ensure!(after.index.swap_ticks() == plan.index.swap_ticks(), "{label} replayed different boundary changes");
    let mut reorganization = Value::Null;
    if let Some(saved_live) = before_reorg {
        let branch_checkpoint = node.run_dir.join("replaced-concentrated-ticks.bin");
        after.save_checkpoint(&branch_checkpoint)?;
        let invalid_checkpoint = node.run_dir.join("skipped-concentrated-successor.bin");
        let mut skipped_successor = observe_ticks(node, programs, pool, before.tip, TickRead::Historical)?;
        skipped_successor.tip = after.tip;
        skipped_successor.save_checkpoint(&invalid_checkpoint)?;
        let skipped = observe_ticks(node, programs, pool, after.tip, TickRead::Checkpoint(&invalid_checkpoint));
        ensure!(
            matches!(
                skipped.as_ref().err().and_then(|error| error.downcast_ref::<NodeHistoryError>()),
                Some(NodeHistoryError::InvalidHistory(PoolHistoryError::InactiveCheckpointState))
            ),
            "{label} accepted a checkpoint that skipped the committed swap"
        );
        store_tick_checkpoint(&tick_cache_root(node), &skipped_successor)?;
        let recovered = observe_cached_ticks(node, programs, pool, after.tip)?;
        ensure!(
            recovered.recovery.resumed_from == Some(before.tip)
                && recovered.recovery.rejected == [(after.tip, TickCheckpointRejection::InactiveState)]
                && recovered.snapshot.state == after.state
                && recovered.snapshot.index.swap_ticks() == after.index.swap_ticks(),
            "{label} failed to recover from a cached cursor that skipped a committed swap"
        );
        let cache_file = store_tick_checkpoint(&tick_cache_root(node), &recovered.snapshot)?;
        fs::write(cache_file, b"truncated checkpoint")?;
        let corrupted = observe_cached_ticks(node, programs, pool, after.tip)?;
        ensure!(
            corrupted.recovery.resumed_from == Some(before.tip)
                && corrupted.recovery.rejected == [(after.tip, TickCheckpointRejection::Unreadable)]
                && corrupted.snapshot.state == after.state,
            "{label} failed to recover from a corrupted newer checkpoint"
        );
        node.node.rpc("truncate", vec![json!(prefixed(&before.tip.hash))])?;
        let reverted_tip = current_tip(node)?;
        ensure!(reverted_tip == before.tip, "{label} rolled back to a different tip");
        let replaced = observe_ticks(node, programs, pool, reverted_tip, TickRead::Checkpoint(&branch_checkpoint));
        ensure!(
            matches!(
                replaced.as_ref().err().and_then(|error| error.downcast_ref::<NodeHistoryError>()),
                Some(NodeHistoryError::InvalidHistory(PoolHistoryError::TickCheckpoint))
            ),
            "{label} accepted the replaced checkpoint"
        );
        let CachedTickSnapshot { snapshot: reverted, recovery: rollback } = observe_cached_ticks(node, programs, pool, reverted_tip)?;
        ensure!(reverted.state == before.state && reverted.balances == before.balances, "{label} retained a reverted tick root");
        ensure!(
            rollback.resumed_from == Some(reverted_tip)
                && rollback.rejected.contains(&(after.tip, TickCheckpointRejection::FutureTip)),
            "{label} did not select the surviving checkpoint during rollback"
        );

        node.live = saved_live;
        node.node.rpc("generate_block", vec![])?;
        node.node.wait_tx_pool_tip("concentrated swap reinclusion")?;
        CkbSdkAcceptance::new(&node.rpc).send_transaction(&signed)?;
        let rebroadcast = json!({"test_driver_action":"rebroadcast identical signed swap bytes after a test-chain reorganization"});
        let repeated = node.complete_submitted(&signed, &format!("{label}-reincluded"), rebroadcast)?;
        let CachedTickSnapshot { snapshot: replacement, recovery: reinclusion } =
            observe_cached_ticks(node, programs, pool, current_tip(node)?)?;
        let abandoned = observe_ticks(node, programs, pool, replacement.tip, TickRead::Checkpoint(&branch_checkpoint));
        ensure!(
            matches!(
                abandoned.as_ref().err().and_then(|error| error.downcast_ref::<NodeHistoryError>()),
                Some(NodeHistoryError::InvalidHistory(PoolHistoryError::TickCheckpoint))
            ),
            "{label} accepted the old inclusion block under the replacement tip"
        );
        ensure!(
            repeated == points && replacement.state == after.state && replacement.tip != after.tip,
            "{label} reinclusion changed the transaction state or reused the replaced tip"
        );
        ensure!(
            replacement.balances == after.balances && replacement.index.swap_ticks() == after.index.swap_ticks(),
            "{label} reinclusion reconstructed a different tick index"
        );
        ensure!(
            reinclusion.resumed_from == Some(reverted_tip)
                && reinclusion.rejected.contains(&(after.tip, TickCheckpointRejection::NonCanonicalTip)),
            "{label} did not reject the cached checkpoint on the replaced branch"
        );
        reorganization = json!({
            "original_tip":prefixed(&after.tip.hash),
            "rollback_tip":prefixed(&reverted.tip.hash),
            "rollback_root":prefixed(&reverted.balances.root),
            "rejects_skipped_spend":true,
            "rejects_replaced_inclusion":true,
            "replacement_tip":prefixed(&replacement.tip.hash),
            "replacement_root":prefixed(&replacement.balances.root),
            "cache_skipped_state":recovered.recovery,
            "cache_corruption":corrupted.recovery,
            "cache_rollback":rollback,
            "cache_reinclusion":reinclusion,
        });
        after = replacement;
    }

    live.cells[..3].clone_from_slice(&points[..3]);
    live.funding_cells[source_asset] = points[5].clone();
    live.balances = plan.successor;
    for (current, bound) in live.ticks.iter_mut().zip(live.position.boundaries) {
        *current = after.index.boundary(bound, true).map_err(|error| anyhow::anyhow!("committed swap tick: {error:?}"))?.pivot.tick;
    }
    let receipt_capacity = expected[3].0.capacity();
    let mut refund = cell(owner, None, vec![]);
    refund.0 = refund.0.as_builder().capacity(receipt_capacity).build();
    let refund_point = wallet_action(node, &programs.swap, wallet, points[3].clone(), refund, &format!("{label}-refund"))?;
    Ok(json!({"case":label, "pay_in":plan.input, "receive":plan.output, "crossings":plan.crossings,
        "tick":live.balances.tick, "active_liquidity":live.balances.liquidity,
        "proof_bytes":plan.proof.len(), "tick_root":prefixed(&live.balances.root), "replay_tip":prefixed(&after.tip.hash),
        "replayed_state":prefixed(after.state.as_slice()), "initialized_ticks":after.index.swap_ticks().len(), "cold_replay_windows":cold_windows,
        "route_quote_amounts":quoted, "occupied_shannons":occupied_shannons,
        "checkpoint_recovery":recovery,"successor_checkpoint_recovery":successor_recovery,
        "reorganization":reorganization, "receipt_capacity_refund":prefixed(refund_point.as_slice())}))
}

fn quote_from_confirmed_index(pool: &Pool, observed: &TickSnapshot, request: Request, source_asset: usize) -> Result<[u64; 2]> {
    let identity = script_hash(&pool.identity);
    let currencies = pool.key.assets.each_ref().map(script_hash);
    let balances = observed.balances;
    let origin = ChainSnapshot { genesis: pool.key.network, tip: observed.tip.hash, height: observed.tip.height, confirmed: true };
    let trade = match request.amount {
        Amount::ExactInput { gross, minimum_output } => Trade::ExactInput { gross, minimum_output },
        Amount::ExactOutput { output, maximum_input } => Trade::ExactOutput { output, maximum_input },
    };
    let pool = IndexedPool {
        identity,
        predecessor: observed.state.clone(),
        currencies,
        model: PoolModel::Concentrated {
            state: Snapshot {
                price: balances.price,
                liquidity: balances.liquidity,
                principal: balances.principal,
                fee_inventory: balances.position_fees,
                growth: balances.growth,
            },
            ticks: &observed.index,
            root: balances.root,
            limits: [request.price_limit; 2],
            fee_bps: request.fee_bps,
            step_limit: request.step_limit,
        },
        costs: ROUTE_COSTS,
    };
    let query = Search {
        currency_in: currencies[source_asset],
        currency_out: currencies[1 - source_asset],
        trade,
        maximum_hops: 1,
        maximum_examined: 1,
        costs: ROUTE_COSTS,
        fee_units_per_shannon: (0, 1),
    };
    let route = discover(origin, &[pool], query)
        .map_err(|error| anyhow::anyhow!("concentrated route discovery: {error:?}"))?
        .best
        .context("confirmed pool is unquotable for this trade")?;
    let leg = route.legs.as_slice();
    ensure!(
        matches!(leg, [leg] if leg.predecessor == observed.state && leg.pool == identity && leg.tick_root == Some(balances.root)),
        "route quote did not retain its confirmed pool coordinates"
    );
    ensure!(route.origin == origin, "route quote did not retain its confirmed tip");
    Ok(route.amounts)
}
