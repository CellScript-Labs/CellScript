//! Wallet-signed routing through the existing constant-product pool entries.

use super::{
    backend::{cell, prefixed, Backend, Cell, CELL_CAPACITY, FEE},
    bundle, checked_operation_for_programs, operations, pool_discovery,
    pool_discovery::Market,
    protocol,
    protocol::{Pool, Programs, SwapAmount, Wallet},
    quote::{self, Direction, SwapQuote},
    recipe_builder::{group_entry, Candidate as RecipeCandidate, RecipeBuilder},
    recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters},
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::{
        discover, discover_split, ChainSnapshot, Costs, IndexedPool, Leg, RoutePlan, Search, SplitQuote, SplitResult, SplitSearch,
        Trade,
    },
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::Input,
};
use cellscript_ckb_adapter::{recovery::RecoverySubject, CkbSdkAcceptance, ProtocolBundleLiveCellObservation};
use ckb_types::{
    core::{Capacity, TransactionView},
    packed,
    prelude::*,
    H256,
};
use serde_json::json;
use std::collections::BTreeSet;

const SHARED_COSTS: Costs = Costs { fee_shannons: FEE, occupied_shannons: 40_000_000_000, witness_bytes: 256, cycles: 2_000_000 };
const DIRECT_LIMITS: Costs = Costs { fee_shannons: FEE, occupied_shannons: 240_000_000_000, witness_bytes: 768, cycles: 10_000_000 };
const HOP_LIMITS: Costs = Costs { fee_shannons: FEE, occupied_shannons: 340_000_000_000, witness_bytes: 1024, cycles: 14_000_000 };
const TWO_HOP_BRANCH_LIMITS: Costs =
    Costs { fee_shannons: FEE, occupied_shannons: 440_000_000_000, witness_bytes: 1280, cycles: 18_000_000 };
const ROUTE: &str = "constant-product-route";
const WALLET: &str = "wallet";
const STATE: &str = "state";
const PROCEEDS: &str = "proceeds";
const RESERVES: [&str; 2] = ["reserve-a", "reserve-b"];

pub(super) struct Execution {
    pub(super) trade: Trade,
    pub(super) hops: usize,
    pub(super) label: &'static str,
}

pub fn run(
    node: &mut Backend,
    programs: &Programs,
    trader: &mut Wallet,
    second: &mut Wallet,
    assets: [packed::Script; 2],
) -> Result<()> {
    operations::split_wallets(node, programs, trader, second, &assets)?;
    let mut direct = [
        operations::initialise(node, programs, trader, assets.clone(), 801)?,
        operations::initialise(node, programs, second, assets.clone(), 802)?,
    ];
    for (trade, label) in [
        (Trade::ExactInput { gross: 3000, minimum_output: 12_900 }, "atomic-split-exact-input"),
        (Trade::ExactOutput { output: 5000, maximum_input: 1600 }, "atomic-split-exact-output"),
    ] {
        execute(node, programs, &mut direct, trader, &assets, Execution { trade, hops: 1, label })?;
    }
    let key = node.key_labels[2];
    let funding = (0..2).map(|_| trader.funding()).collect::<Result<Vec<_>>>()?;
    let mut issuer_payment = cell(node.owner(key), None, vec![]);
    issuer_payment.0 = issuer_payment.0.as_builder().capacity(10 * CELL_CAPACITY).build();
    let funding_tx = node.build(&funding, vec![issuer_payment, cell(node.owner(trader.key), None, vec![])], 1, vec![])?;
    let issuer_points = node.commit(&node.sign(&funding_tx)?, "split-fund-intermediate-issuer")?;
    let (middle, intermediate) =
        protocol::issue_asset(&programs.asset, node, key, trader.key, issuer_points[0].clone(), "split-issue-intermediate-asset")?;
    let mut provider =
        Wallet { key: trader.key, funding: std::mem::take(&mut trader.funding), a: trader.a.clone(), b: intermediate, lp: None };
    let left = operations::initialise_with_reserves(
        node,
        programs,
        &mut provider,
        [assets[0].clone(), middle.clone()],
        803,
        [10_000, 30_000],
    )?;
    trader.a = provider.a;
    provider.a = provider.b;
    provider.b = trader.b.clone();
    let right = operations::initialise_with_reserves(
        node,
        programs,
        &mut provider,
        [middle.clone(), assets[1].clone()],
        804,
        [30_000, 35_000],
    )?;
    trader.b = provider.b;
    trader.funding = provider.funding;
    let middle_change = provider.a;
    let held_middle = protocol::sum_amounts(
        node.live
            .values()
            .filter(|(output, _)| output.lock() == node.owner(trader.key) && output.type_().to_opt().as_ref() == Some(&middle)),
    )?;
    let [one, other] = direct;
    let mut mixed = [one, left, right];
    for (trade, label) in [
        (Trade::ExactInput { gross: 2500, minimum_output: 7000 }, "atomic-multihop-split-exact-input"),
        (Trade::ExactOutput { output: 5000, maximum_input: 2400 }, "atomic-multihop-split-exact-output"),
    ] {
        execute(node, programs, &mut mixed, trader, &assets, Execution { trade, hops: 2, label })?;
    }
    let middle_total =
        protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(&middle)))?;
    ensure!(middle_total == 1_000_000, "intermediate asset supply changed");
    let still_held = protocol::sum_amounts(
        node.live
            .values()
            .filter(|(output, _)| output.lock() == node.owner(trader.key) && output.type_().to_opt().as_ref() == Some(&middle)),
    )?;
    ensure!(still_held == held_middle, "wallet intermediate balance changed");
    node.records.push(json!({"case":"split-intermediate-asset-accounting","status":"matched",
        "total":middle_total.to_string(),"wallet_before":held_middle.to_string(),"wallet_after":still_held.to_string()}));
    let [one, left, right] = mixed;
    stale_and_rebuild(node, programs, &mut [one, other], trader, second, &assets)?;
    let mut provider =
        Wallet { key: trader.key, funding: std::mem::take(&mut trader.funding), a: trader.a.clone(), b: middle_change, lp: None };
    let second_left = operations::initialise_with_reserves(
        node,
        programs,
        &mut provider,
        [assets[0].clone(), middle.clone()],
        805,
        [12_000, 29_000],
    )?;
    trader.a = provider.a;
    provider.a = trader.b.clone();
    let second_right = operations::initialise_with_reserves(
        node,
        programs,
        &mut provider,
        [assets[1].clone(), middle.clone()],
        806,
        [35_000, 26_000],
    )?;
    trader.b = provider.a;
    trader.funding = provider.funding;
    let wallet_middle = provider.b;
    let opening = protocol::value(node, &wallet_middle)?;
    let mut pairs = [left, right, second_left, second_right];
    run_two_hop_paths(node, programs, &mut pairs, trader, &assets)?;
    node.refresh(&wallet_middle)?;
    let total = protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(&middle)))?;
    ensure!(
        protocol::value(node, &wallet_middle)? == opening && total == 1_000_000,
        "multi-pool routes changed wallet intermediate funds or supply"
    );
    node.records.push(json!({"case":"multi-pool-intermediate-asset-accounting","status":"matched", "total":total.to_string(),
        "unchanged_wallet_out_point":prefixed(wallet_middle.as_slice()),"wallet_balance":opening.to_string()}));
    Ok(())
}

fn run_two_hop_paths(
    node: &mut Backend,
    programs: &Programs,
    pools: &mut [Pool],
    trader: &mut Wallet,
    assets: &[packed::Script; 2],
) -> Result<()> {
    for (trade, label) in [
        (Trade::ExactInput { gross: 2500, minimum_output: 3000 }, "atomic-two-branch-two-hop-exact-input"),
        (Trade::ExactOutput { output: 5000, maximum_input: 4000 }, "atomic-two-branch-two-hop-exact-output"),
    ] {
        let market = pool_discovery::observe(node, programs, pools)?;
        let search = SplitSearch { costs: TWO_HOP_BRANCH_LIMITS, ..search_for(assets, trade, 2) };
        let result = find_split(node, &market, search, 2)?;
        let split = result.best.as_ref().context("no two-hop split meets the requested limits")?;
        ensure!(split.paths.each_ref().map(Vec::len) == [2; 2], "expected two complete two-hop paths");
        let alternate = preflight_single_path(node, programs, pools, trader, assets, &market, search)?;
        let plan = RoutePlan::from(split);
        let quote = BuildQuote { plan, inputs: &market.inputs(plan)?, trade };
        let record = settle(node, programs, pools, trader, assets, Settlement { quote, label, maximum_bytes: 16_384 })?;
        record_split(node, record, alternate, &result)?;
    }

    let trade = Trade::ExactOutput { output: 1000, maximum_input: 1000 };
    let market = pool_discovery::observe(node, programs, pools)?;
    let [currency_in, currency_out] = assets.each_ref().map(|asset| asset.calc_script_hash().unpack());
    let search = Search {
        currency_in,
        currency_out,
        trade,
        maximum_hops: 4,
        maximum_examined: 256,
        costs: HOP_LIMITS,
        fee_units_per_shannon: (0, 1),
    };
    let result = node.measure_quote("wallet-signed-route", || {
        discover(market.origin, &market.snapshots, search).map_err(|error| anyhow::anyhow!("route search {error:?}"))
    })?;
    let route = result.best.context("no single multi-hop route meets the requested limits")?;
    ensure!(route.legs.len() == 2, "expected a two-hop route");
    let costs = SHARED_COSTS.accumulate(route.costs, HOP_LIMITS).context("single route and wallet costs exceed limits")?;
    let plan = RoutePlan { costs, ..RoutePlan::from(&route) };
    let quote = BuildQuote { plan, inputs: &market.inputs(plan)?, trade };
    let mut record = settle(
        node,
        programs,
        pools,
        trader,
        assets,
        Settlement { quote, label: "atomic-single-two-hop-exact-output", maximum_bytes: 8192 },
    )?;
    record["candidate_evaluations"] = json!(result.examined);
    record["path_discovery_truncated"] = json!(result.truncated);
    node.records.last_mut().context("missing single two-hop commitment")?["route"] = record;
    Ok(())
}

pub(super) fn execute(
    node: &mut Backend,
    programs: &Programs,
    pools: &mut [Pool],
    trader: &mut Wallet,
    assets: &[packed::Script; 2],
    execution: Execution,
) -> Result<()> {
    let Execution { trade, hops, label } = execution;
    let market = pool_discovery::observe(node, programs, pools)?;
    let search = search_for(assets, trade, hops);
    let result = find_split(node, &market, search, hops)?;
    let plan = result.best.as_ref().context("no split meets the requested limits")?;
    ensure!(plan.paths.iter().map(Vec::len).sum::<usize>() == hops + 1, "expected a direct leg and the requested second path");
    let single = compare_single_route(market.origin, &market.snapshots, search, plan, hops)?;
    let plan = RoutePlan::from(plan);
    let quote = BuildQuote { plan, inputs: &market.inputs(plan)?, trade };
    let mut record = settle(
        node,
        programs,
        pools,
        trader,
        assets,
        Settlement { quote, label, maximum_bytes: if hops == 1 { 8192 } else { 12288 } },
    )?;
    record["cell_index_recovery"] = json!(market.index_recovery);
    record_split(node, record, single, &result)
}

fn record_split(node: &mut Backend, mut record: serde_json::Value, single: serde_json::Value, result: &SplitResult) -> Result<()> {
    record["best_single_path"] = single;
    record["candidate_evaluations"] = json!(result.examined);
    record["sampled_partitions"] = json!(result.sampled_partitions);
    record["budget_exhausted"] = json!(result.budget_exhausted);
    record["path_discovery_truncated"] = json!(result.path_discovery_truncated);
    node.records.last_mut().context("missing split-route commitment")?["split_route"] = record;
    Ok(())
}

#[derive(Clone, Copy)]
struct Settlement<'a> {
    quote: BuildQuote<'a>,
    label: &'static str,
    maximum_bytes: usize,
}

impl Settlement<'_> {
    fn budget(self) -> CommitBudget {
        CommitBudget {
            cycles: self.quote.plan.costs.cycles,
            transaction_bytes: self.maximum_bytes,
            witness_bytes: self.quote.plan.costs.witness_bytes as usize,
        }
    }
}

fn trade_limits(trade: Trade) -> (&'static str, u128, u128) {
    match trade {
        Trade::ExactInput { gross, minimum_output } => ("exact-input", u128::from(gross), u128::from(minimum_output)),
        Trade::ExactOutput { output, maximum_input } => ("exact-output", u128::from(maximum_input), u128::from(output)),
    }
}

fn prepare_route(
    node: &mut Backend,
    programs: &Programs,
    pools: &[Pool],
    trader: &Wallet,
    assets: &[packed::Script; 2],
    settlement: Settlement<'_>,
) -> Result<(Candidate, bundle::Prepared, FinanceIntent)> {
    let Settlement { quote, label, .. } = settlement;
    let ready = build(node, programs, pools, trader, assets, quote)?;
    let prepared = ready.recipe.prepare(node, &programs.all(), &ready.reference)?;
    let (_, debit, credit) = trade_limits(quote.trade);
    let owner = node.owner(trader.key);
    let scope = ready.legs.iter().flat_map(|(index, _)| pools[*index].identity.as_slice()).copied().collect::<Vec<_>>();
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: H256::from(ckb_hash::blake2b_256(
            [b"wallet-signed-split-v1".as_slice(), label.as_bytes(), &debit.to_le_bytes(), &credit.to_le_bytes(), &scope].concat(),
        )),
        operation: label.to_owned(),
        owner: owner.clone(),
        recipient: owner,
        debits: vec![bound(&assets[0], debit), bound(&assets[1], 0)],
        credits: vec![bound(&assets[1], credit)],
        subjects: ready
            .legs
            .iter()
            .flat_map(|(index, _)| {
                [RecoverySubject::Type(pools[*index].identity.clone()), RecoverySubject::Lock(pools[*index].controller.clone())]
            })
            .collect(),
        maximum_fee_shannons: quote.plan.costs.fee_shannons,
        maximum_capacity_debit_shannons: FEE,
        maximum_occupied_capacity_shannons: quote.plan.costs.occupied_shannons,
    })?;
    require_current(node, quote.plan.origin, &prepared.observed_inputs)?;
    Ok((ready, prepared, intent))
}

fn preflight_single_path(
    node: &mut Backend,
    programs: &Programs,
    pools: &[Pool],
    trader: &Wallet,
    assets: &[packed::Script; 2],
    market: &Market,
    split: SplitSearch,
) -> Result<serde_json::Value> {
    let [currency_in, currency_out] = split.currencies;
    let result = discover(
        market.origin,
        &market.snapshots,
        Search {
            currency_in,
            currency_out,
            trade: split.trade,
            maximum_hops: 2,
            maximum_examined: 256,
            costs: split.costs,
            fee_units_per_shannon: split.fee_units_per_shannon,
        },
    )
    .map_err(|error| anyhow::anyhow!("single-path search {error:?}"))?;
    let route = result.best.context("no single path meets the same limits as the split")?;
    let costs = SHARED_COSTS.accumulate(route.costs, split.costs).context("single route and wallet costs exceed limits")?;
    let plan = RoutePlan { costs, ..RoutePlan::from(&route) };
    let quote = BuildQuote { plan, inputs: &market.inputs(plan)?, trade: split.trade };
    let settlement = Settlement { quote, label: "single-path-matched-preflight", maximum_bytes: 16_384 };
    let (ready, prepared, intent) = prepare_route(node, programs, pools, trader, assets, settlement)?;
    intent.verify_candidate(&prepared.transaction, &prepared.observed_inputs)?;
    let (signed, signing) = RecipeCandidate::sign_compared(node, &programs.all(), &prepared, &ready.reference)?;
    let acceptance = CkbSdkAcceptance::new(&node.rpc);
    let dry = acceptance.dry_run_signed_protocol_bundle(&signed, &prepared.materialization, &signing)?;
    settlement.budget().check(&signed, dry.aggregate_cycles)?;
    let pool = acceptance.test_signed_protocol_bundle(&signed, &prepared.materialization, &signing, &dry)?;
    ensure!(pool.tx_pool_cycles <= settlement.budget().cycles, "single-path alternative exceeded its cycle bound");
    let [input, output] = plan.amounts;
    let signed_hash = json!(prefixed(&ckb_hash::blake2b_256(signed.data().as_slice())));
    Ok(json!({"input":input.to_string(),"output":output.to_string(),"mode":trade_limits(split.trade).0,
        "paths":route_paths(plan),"cycles":pool.tx_pool_cycles,
        "fee_shannons":pool.fee_shannons,"occupied_shannons":ready.occupied_shannons,
        "transaction":prefixed(signed.data().as_slice()),"transaction_bytes":signed.data().as_slice().len(),
        "witness_bytes":signed.witnesses().into_iter().map(|value| value.raw_data().len()).sum::<usize>(),
        "raw_transaction_hash":prefixed(signed.hash().as_slice()),"formal_bundle":prepared.report,"signed_dry_run":dry,
        "inputs":prepared.observed_inputs.iter().map(|cell|json!({"out_point":prefixed(cell.out_point.as_slice()),
            "output":prefixed(cell.output.as_slice()),"data":prefixed(&cell.data)})).collect::<Vec<_>>(),
        "serialized_transaction_hash":signed_hash,
        "recipe":ready.recipe.evidence(&prepared.report["offline_report"]["bundle_hash"], &signed_hash),
        "pool_admission":pool,"submitted":false}))
}

fn settle(
    node: &mut Backend,
    programs: &Programs,
    pools: &mut [Pool],
    trader: &mut Wallet,
    assets: &[packed::Script; 2],
    settlement: Settlement<'_>,
) -> Result<serde_json::Value> {
    let Settlement { quote, label, .. } = settlement;
    let BuildQuote { plan, trade, .. } = quote;
    let [spent, received] = plan.amounts.map(u128::from);
    let before = [protocol::value(node, &trader.a)?, protocol::value(node, &trader.b)?];
    let (ready, prepared, intent) = prepare_route(node, programs, pools, trader, assets, settlement)?;
    let (mode, debit, credit) = trade_limits(trade);
    let unused_input = debit - spent;
    let points = checked_operation_for_programs(
        node,
        &programs.all(),
        &prepared,
        intent,
        label,
        Some(settlement.budget()),
        Some(&ready.reference),
    )?;
    ready.recipe.record_settlement(node, prepared.report["offline_report"]["bundle_hash"].clone())?;
    ensure!(trader.funding()? == ready.funding, "split committed with a different funding Cell");
    let wallet_base = ready.legs.len() * 3;
    for (slot, (index, leg)) in ready.legs.into_iter().enumerate() {
        let pool = &mut pools[index];
        let start = slot * 3;
        pool.points = points[start..start + 3].to_vec();
        pool.state = leg.next;
        pool.revision += 1;
        let (state, bytes) = node.refresh(&pool.points[0])?;
        ensure!(
            state.type_().to_opt().as_ref() == Some(&pool.identity) && state.lock() == pool.controller,
            "wrong continuing pool identity"
        );
        ensure!(
            bytes == protocol::pool_data(programs, node, pool, pool.state, pool.revision)?,
            "actual pool state differs from quote"
        );
        for (point, amount) in pool.points[1..].iter().zip([pool.state.reserve_a, pool.state.reserve_b]) {
            node.refresh(point)?;
            ensure!(protocol::value(node, point)? == amount, "actual reserve differs from quote");
        }
    }
    trader.a = points[wallet_base].clone();
    trader.b = points[wallet_base + 1].clone();
    node.refresh(&trader.a)?;
    node.refresh(&trader.b)?;
    ensure!(
        protocol::value(node, &trader.a)? == before[0] - spent && protocol::value(node, &trader.b)? == before[1] + received,
        "wallet settlement differs from quote"
    );
    ensure!(
        matches!(observe_freshness(&node.rpc, plan.origin, &[])?, QuoteFreshness::TipChanged(_)),
        "quote still has the original tip after commitment"
    );
    for leg in plan.paths.iter().flatten() {
        ensure!(pools[pool_index(pools, leg)?].points[0] != leg.predecessor, "split reused a spent predecessor");
    }
    Ok(json!({
        "mode":mode,
        "reference_block":{"hash":prefixed(&plan.origin.tip),"height":plan.origin.height,"confirmed":plan.origin.confirmed},
        "paths":route_paths(plan),
        "input_cap":debit.to_string(),"output_floor":credit.to_string(),
        "actual_input":spent.to_string(),"actual_output":received.to_string(),"unspent_input_cap":unused_input.to_string(),
        "fee_shannons":plan.costs.fee_shannons,"planned_occupied_shannons":plan.costs.occupied_shannons,
        "actual_occupied_shannons":ready.occupied_shannons,"previous_quote_stale":true,
        "live_inputs_checked_before_signing":prepared.observed_inputs.len(),
    }))
}

fn route_paths(plan: RoutePlan<'_>) -> Vec<Vec<serde_json::Value>> {
    plan.paths
        .iter()
        .map(|path| {
            path.iter()
                .map(|leg| {
                    json!({
                        "pool":prefixed(&leg.pool),"predecessor":prefixed(leg.predecessor.as_slice()),
                        "currencies":leg.currencies.each_ref().map(|id| prefixed(id)),
                        "input":leg.amounts[0],"output":leg.amounts[1],
                    })
                })
                .collect()
        })
        .collect()
}

fn stale_and_rebuild(
    node: &mut Backend,
    programs: &Programs,
    pools: &mut [Pool; 2],
    trader: &mut Wallet,
    competitor: &mut Wallet,
    assets: &[packed::Script; 2],
) -> Result<()> {
    const OUTPUT: u64 = 10_000;
    const MAXIMUM: u64 = 4500;
    let trade = Trade::ExactOutput { output: OUTPUT, maximum_input: MAXIMUM };
    let market = pool_discovery::observe(node, programs, pools)?;
    let initial = find_split(node, &market, search_for(assets, trade, 1), 1)?.best.context("missing original race quote")?;
    let plan = RoutePlan::from(&initial);
    let inputs = market.inputs(plan)?;
    let bound = BuildQuote { plan, inputs: &inputs, trade };
    let funding_count = trader.funding.len();
    let abandoned = build(node, programs, pools, trader, assets, bound)?;
    let prepared = abandoned.recipe.prepare(node, &programs.all(), &abandoned.reference)?;
    require_current(node, initial.origin, &prepared.observed_inputs)?;

    let predecessor = pools[1].points[0].clone();
    let funding = competitor.funding()?;
    let (unsigned, _, _) = protocol::swap(programs, node, &pools[1], competitor, funding, 300, Direction::AForB)?;
    let signed = node.sign(&unsigned)?;
    let acceptance = CkbSdkAcceptance::new(&node.rpc);
    let estimate = acceptance.estimate_cycles(&signed)?;
    let pool = acceptance.test_tx_pool_accept(&signed)?;
    let hash = acceptance.send_transaction(&signed)?;
    ensure!(hash.as_bytes() == signed.hash().as_slice(), "node returned a different competing hash");

    let same_tip = observe_freshness(&node.rpc, initial.origin, &prepared.observed_inputs)?;
    ensure!(
        same_tip == QuoteFreshness::InputUnavailable(predecessor.clone()),
        "expected a pool input conflict at the same tip: {same_tip:?}"
    );
    let rejected = build(node, programs, pools, trader, assets, bound).err().context("stale quote reached materialization")?;
    ensure!(
        rejected.to_string().contains("InputUnavailable") && trader.funding.len() == funding_count,
        "stale quote changed wallet funding or missed the pool conflict"
    );

    let points = node.complete_submitted(
        &signed,
        "split-competing-swap-committed",
        json!({"competing_hash":hash,"estimate_cycles":estimate,"tx_pool":pool}),
    )?;
    competitor.a = points[3].clone();
    competitor.b = points[4].clone();
    let mined = observe_freshness(&node.rpc, initial.origin, &inputs)?;
    ensure!(matches!(mined, QuoteFreshness::TipChanged(_)), "committed successor should invalidate the original quote tip");
    ensure!(pools[1].points[0] == predecessor, "rebuild should begin with the cached predecessor");
    let label = "atomic-split-requoted-exact-output";
    execute(node, programs, pools, trader, assets, Execution { trade, hops: 1, label })?;
    let original_hash = prefixed(abandoned.reference.hash().as_slice());
    let original_status = node.node.rpc("get_transaction", vec![json!(original_hash)])?;
    ensure!(
        original_status.is_null() || original_status["tx_status"]["status"] == "unknown",
        "abandoned transaction reached the node"
    );
    let replacement = prefixed(points[0].as_slice());
    let rebuilt = node.records.last_mut().context("missing rebuilt split receipt")?;
    let split = &rebuilt["split_route"];
    let recovery = serde_json::from_value::<super::cell_index_recovery::Recovery>(split["cell_index_recovery"].clone())?;
    ensure!(
        recovery.resumed_from == Some(market.index_recovery.selected)
            && recovery.selected != market.index_recovery.selected
            && recovery.fetched_blocks > 0
            && recovery.fetched_blocks as u64 <= recovery.selected.height
            && recovery.checkpoint_written,
        "requote did not resume the prior pool index: {recovery:?}"
    );
    ensure!(
        split["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|path| path.as_array())
            .flatten()
            .any(|leg| leg["predecessor"] == replacement),
        "rebuilt route did not spend the observed replacement"
    );
    ensure!(
        split["input_cap"].as_str().and_then(|amount| amount.parse().ok()) == Some(MAXIMUM)
            && split["output_floor"].as_str().and_then(|amount| amount.parse().ok()) == Some(OUTPUT),
        "rebuild changed the requested amount bounds"
    );
    rebuilt["quote_rebuild"] = json!({
        "first_quote_height":initial.origin.height,
        "first_quote_block":prefixed(&initial.origin.tip),
        "first_quote_input":initial.amounts[0].to_string(),
        "stale_predecessor":prefixed(predecessor.as_slice()),
        "observed_replacement":replacement,
        "original_unsigned_hash":original_hash,"original_node_status":original_status,
        "original_signed":false,"original_submitted":false,
        "before_competing_commit":"input-unavailable-at-same-tip","after_competing_commit":"tip-changed",
        "initial_cell_index_recovery":market.index_recovery,
    });
    Ok(())
}

fn search_for(assets: &[packed::Script; 2], trade: Trade, hops: usize) -> SplitSearch {
    SplitSearch {
        currencies: assets.each_ref().map(|asset| asset.calc_script_hash().unpack()),
        trade,
        maximum_partitions: 127,
        maximum_examined: 1024,
        shared_costs: SHARED_COSTS,
        costs: if hops == 1 { DIRECT_LIMITS } else { HOP_LIMITS },
        fee_units_per_shannon: (0, 1),
    }
}

fn find_split(node: &Backend, market: &Market, search: SplitSearch, hops: usize) -> Result<SplitResult> {
    node.measure_quote("wallet-signed-split", || {
        discover_split(market.origin, &market.snapshots, hops, 256, search).map_err(|error| anyhow::anyhow!("split search: {error:?}"))
    })
}

fn compare_single_route(
    origin: ChainSnapshot,
    snapshots: &[IndexedPool<'_>],
    search: SplitSearch,
    quote: &SplitQuote,
    hops: usize,
) -> Result<serde_json::Value> {
    let trade = match search.trade {
        Trade::ExactInput { gross, .. } => Trade::ExactInput { gross, minimum_output: 1 },
        Trade::ExactOutput { output, .. } => Trade::ExactOutput { output, maximum_input: quote::MAX_AMOUNT as u64 },
    };
    let single = discover(
        origin,
        snapshots,
        Search {
            currency_in: search.currencies[0],
            currency_out: search.currencies[1],
            trade,
            maximum_hops: hops,
            maximum_examined: 256,
            costs: search.costs,
            fee_units_per_shannon: search.fee_units_per_shannon,
        },
    )
    .map_err(|error| anyhow::anyhow!("single-path search: {error:?}"))?
    .best
    .context("no single-path comparison")?;
    match trade {
        Trade::ExactInput { .. } => {
            ensure!(quote.amounts[1] > single.amounts[1], "split did not improve single-path output");
            Ok(json!({"output":single.amounts[1].to_string()}))
        }
        Trade::ExactOutput { .. } => {
            ensure!(quote.amounts[0] < single.amounts[0], "split did not reduce single-path input");
            Ok(json!({"input":single.amounts[0].to_string()}))
        }
    }
}

fn pool_index(pools: &[Pool], leg: &Leg) -> Result<usize> {
    pools
        .iter()
        .position(|pool| pool.identity.calc_script_hash().as_slice() == leg.pool)
        .context("quoted pool is missing from the builder")
}

fn require_current(node: &Backend, origin: ChainSnapshot, inputs: &[ProtocolBundleLiveCellObservation]) -> Result<()> {
    let status = observe_freshness(&node.rpc, origin, inputs)?;
    ensure!(status == QuoteFreshness::Current, "split quote is stale: {status:?}");
    Ok(())
}

struct Candidate {
    reference: TransactionView,
    recipe: RecipeCandidate,
    legs: Vec<(usize, SwapQuote)>,
    occupied_shannons: u64,
    funding: packed::OutPoint,
}

#[derive(Clone, Copy)]
struct BuildQuote<'a> {
    plan: RoutePlan<'a>,
    inputs: &'a [ProtocolBundleLiveCellObservation],
    trade: Trade,
}

fn leg_name(path: usize, leg: usize) -> String {
    format!("path-{path}-leg-{leg}")
}

fn build(
    node: &mut Backend,
    programs: &Programs,
    pools: &[Pool],
    trader: &Wallet,
    assets: &[packed::Script; 2],
    quote: BuildQuote<'_>,
) -> Result<Candidate> {
    let BuildQuote { plan, inputs: observed, trade } = quote;
    require_current(node, plan.origin, observed)?;
    let endpoints: [[u8; 32]; 2] = assets.each_ref().map(|asset| asset.calc_script_hash().unpack());
    plan.validate(endpoints, trade).map_err(|error| anyhow::anyhow!("invalid route settlement plan {error:?}"))?;
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut witnesses = Vec::new();
    let mut quotes = Vec::new();
    let mut witnessed_assets = BTreeSet::new();
    let mut recipe = RecipeBuilder::default();
    let legs = plan
        .paths
        .iter()
        .enumerate()
        .flat_map(|(path, legs)| legs.iter().enumerate().map(move |(position, leg)| (path, position, leg)));
    for (path, position, leg) in legs {
        let index = pool_index(pools, leg)?;
        let pool = &pools[index];
        ensure!(pool.points.first() == Some(&leg.predecessor) && leg.tick_root.is_none(), "route leg differs from its observed pool");
        let currencies: [[u8; 32]; 2] = pool.assets.each_ref().map(|asset| asset.calc_script_hash().unpack());
        let reverse = leg.currencies[0] == currencies[1];
        ensure!(leg.currencies == if reverse { [currencies[1], currencies[0]] } else { currencies }, "split leg asset mismatch");
        let direction = if reverse { Direction::BForA } else { Direction::AForB };
        let [input, output] = leg.amounts.map(u128::from);
        let exact_output = matches!(trade, Trade::ExactOutput { .. });
        let (amount, quoted) = if exact_output {
            (SwapAmount::ExactOutput { output, maximum_input: input }, quote::swap_exact_out(pool.state, direction, output, input)?)
        } else {
            (
                SwapAmount::ExactInput { gross: input, minimum_output: output },
                quote::swap_exact_in(pool.state, direction, input, output)?,
            )
        };
        ensure!((quoted.amount_in, quoted.amount_out) == (input, output), "leg amounts changed before materialization");
        let base = inputs.len() as u64;
        inputs.extend_from_slice(&pool.points);
        let successors = [
            cell(
                pool.controller.clone(),
                Some(pool.identity.clone()),
                protocol::pool_data(programs, node, pool, quoted.next, pool.revision + 1)?,
            ),
            protocol::reserve(programs, pool, 0, quoted.next.reserve_a)?,
            protocol::reserve(programs, pool, 1, quoted.next.reserve_b)?,
        ];
        let name = leg_name(path, position);
        let ports = [STATE, RESERVES[0], RESERVES[1]].map(str::to_owned);
        recipe.action(
            &name,
            RecipeAction {
                inputs: ports.clone().into(),
                outputs: ports.into(),
                results: vec![PROCEEDS.into()],
                requires: position.checked_sub(1).map(|prior| RecipeRole::new(leg_name(path, prior), PROCEEDS)).into_iter().collect(),
                entry: Some(group_entry(&programs.pool, Input, STATE, &pool.controller)?),
                ..Default::default()
            },
            pool.points.iter().cloned(),
            successors.iter().cloned(),
        )?;
        outputs.extend(successors);
        witnesses.push(protocol::composed_swap_witness(programs, [base, base], direction, amount)?);
        let [first, second] = pool.assets.each_ref().map(|asset| -> Result<_> {
            let hash: [u8; 32] = asset.calc_script_hash().unpack();
            Ok(if witnessed_assets.insert(hash) { programs.asset.witness(&[])? } else { packed::WitnessArgs::default() })
        });
        let [first, second] = [first?, second?];
        witnesses.extend([first.clone(), second.clone()]);
        let slots = [STATE, RESERVES[0], RESERVES[1]].map(|port| RecipeRole::new(&name, port));
        recipe.witnesses(slots, move |_, layout| {
            let input = layout.input_index(&name, STATE)?;
            let output = layout.output_index(&name, STATE)?;
            Ok([protocol::composed_swap_witness(programs, [input.try_into()?, output.try_into()?], direction, amount)?, first, second])
        });
        quotes.push((index, quoted));
    }
    ensure!(inputs.iter().eq(observed.iter().map(|cell| &cell.out_point)), "builder pool inputs differ from the quote observation");
    for cell in observed {
        node.live.insert(cell.out_point.clone(), (cell.output.clone(), cell.data.clone()));
    }
    let funding = trader.funding.last().context("no remaining real funding Cell")?.clone();
    inputs.extend([trader.a.clone(), trader.b.clone(), funding.clone()]);
    let owner = node.owner(trader.key);
    for (point, asset) in [&trader.a, &trader.b].into_iter().zip(assets) {
        let (output, _) = node.refresh(point)?;
        ensure!(
            output.lock() == owner && output.type_().to_opt().as_ref() == Some(asset),
            "route wallet Cell has a different owner or asset"
        );
    }
    let (payment, data) = node.refresh(&funding)?;
    ensure!(
        payment.lock() == owner && payment.type_().to_opt().is_none() && data.is_empty(),
        "route capacity funding differs from the wallet funding Cell"
    );
    let remainder = protocol::value(node, &trader.a)?.checked_sub(u128::from(plan.amounts[0])).context("insufficient wallet input")?;
    let proceeds =
        protocol::value(node, &trader.b)?.checked_add(u128::from(plan.amounts[1])).context("wallet output amount overflow")?;
    let wallet = [
        protocol::token(programs, node, &assets[0], trader.key, remainder)?,
        protocol::token(programs, node, &assets[1], trader.key, proceeds)?,
        cell(owner, None, vec![]),
    ];
    let mut children = Vec::new();
    let mut required_paths = Vec::new();
    for (index, path) in plan.paths.iter().enumerate() {
        let name = format!("path-{index}");
        let terminal = path.len().checked_sub(1).context("route Recipe requires a leg in each path")?;
        recipe.action(
            &name,
            RecipeAction {
                results: vec![PROCEEDS.into()],
                children: (0..path.len()).map(|leg| leg_name(index, leg)).collect(),
                requires: vec![RecipeRole::new(leg_name(index, terminal), PROCEEDS)],
                ..Default::default()
            },
            [],
            [],
        )?;
        required_paths.push(RecipeRole::new(&name, PROCEEDS));
        children.push(name);
    }
    recipe.action(
        WALLET,
        RecipeAction {
            inputs: ["asset-in", "asset-out", "funding"].map(str::to_owned).into(),
            outputs: ["asset-in", "asset-out", "change"].map(str::to_owned).into(),
            requires: required_paths,
            ..Default::default()
        },
        [trader.a.clone(), trader.b.clone(), funding.clone()],
        wallet.iter().cloned(),
    )?;
    children.push(WALLET.into());
    let change = RecipeRole::new(WALLET, "change");
    recipe.action(ROUTE, RecipeAction { children, requires: vec![change.clone()], ..Default::default() }, [], [])?;
    let recipe = recipe.materialize(node, ROUTE, change, |_, _, _| Ok(Vec::new()))?;

    // Keep the original positional construction as the byte reference.
    let change = outputs.len() + 2;
    outputs.extend(wallet);
    let occupied_shannons =
        outputs.iter().try_fold(0u64, |sum, cell| sum.checked_add(occupied(cell)?).context("route occupied capacity overflow"))?;
    ensure!(occupied_shannons <= plan.costs.occupied_shannons, "output occupied capacity exceeds split quote");
    let reference = node.build(&inputs, outputs, change, witnesses)?;
    Ok(Candidate { reference, recipe, legs: quotes, occupied_shannons, funding })
}

fn occupied(cell: &Cell) -> Result<u64> {
    Ok(cell.0.occupied_capacity(Capacity::bytes(cell.1.len())?)?.as_u64())
}

fn bound(asset: &packed::Script, amount: u128) -> AssetAmountBound {
    AssetAmountBound { asset: asset.clone(), encoding: AmountEncoding::U128Le, amount }
}
