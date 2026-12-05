//! Wallet-signed splits through the existing constant-product pool entries.

use super::{
    backend::{cell, prefixed, Backend, Cell, CELL_CAPACITY, FEE},
    bundle, checked_operation_with_budget, operations, pool_discovery,
    pool_discovery::Market,
    protocol,
    protocol::{Pool, Programs, Wallet},
    quote::{self, Direction, SwapQuote},
    recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters},
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::{
        discover, discover_split, ChainSnapshot, Costs, IndexedPool, Leg, Search, SplitQuote, SplitResult, SplitSearch, Trade,
    },
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::EntryWitnessArg as Arg;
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

struct Execution {
    trade: Trade,
    hops: usize,
    label: &'static str,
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
    let [one, _, _] = mixed;
    stale_and_rebuild(node, programs, &mut [one, other], trader, second, &assets)
}

fn execute(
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
    let plan = result.best.context("no split meets the requested limits")?;
    ensure!(plan.paths.iter().map(Vec::len).sum::<usize>() == hops + 1, "expected a direct leg and the requested second path");
    let [spent, received] = plan.amounts.map(u128::from);
    let single = compare_single_route(market.origin, &market.snapshots, search, &plan, hops)?;
    let before = [protocol::value(node, &trader.a)?, protocol::value(node, &trader.b)?];
    let ready = build(node, programs, pools, trader, assets, BuildQuote { plan: &plan, inputs: &market.inputs(&plan)?, trade })?;
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, &ready.transaction)?;
    let (mode, debit, credit, unused_input) = match trade {
        Trade::ExactInput { gross, minimum_output } => ("exact-input", u128::from(gross), u128::from(minimum_output), 0),
        Trade::ExactOutput { output, maximum_input } => {
            ("exact-output", u128::from(maximum_input), u128::from(output), u128::from(maximum_input) - spent)
        }
    };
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
        maximum_fee_shannons: plan.costs.fee_shannons,
        maximum_capacity_debit_shannons: FEE,
        maximum_occupied_capacity_shannons: plan.costs.occupied_shannons,
    })?;
    require_current(node, plan.origin, &prepared.observed_inputs)?;
    let points = checked_operation_with_budget(
        node,
        programs,
        &prepared,
        intent,
        label,
        Some(CommitBudget {
            cycles: plan.costs.cycles,
            transaction_bytes: if hops == 1 { 8192 } else { 12288 },
            witness_bytes: plan.costs.witness_bytes as usize,
        }),
    )?;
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
    let record = node.records.last_mut().context("missing split-route commitment")?;
    record["split_route"] = json!({
        "mode":mode,
        "reference_block":{"hash":prefixed(&plan.origin.tip),"height":plan.origin.height,"confirmed":plan.origin.confirmed},
        "paths":plan.paths.iter().map(|path| path.iter().map(|leg| json!({
            "pool":prefixed(&leg.pool),"predecessor":prefixed(leg.predecessor.as_slice()),
            "currencies":leg.currencies.each_ref().map(|id| prefixed(id)),
            "input":leg.amounts[0],"output":leg.amounts[1],
        })).collect::<Vec<_>>()).collect::<Vec<_>>(),
        "input_cap":debit.to_string(),"output_floor":credit.to_string(),
        "actual_input":spent.to_string(),"actual_output":received.to_string(),"unspent_input_cap":unused_input.to_string(),
        "fee_shannons":plan.costs.fee_shannons,"planned_occupied_shannons":plan.costs.occupied_shannons,
        "actual_occupied_shannons":ready.occupied_shannons,"best_single_path":single,
        "candidate_evaluations":result.examined,"sampled_partitions":result.sampled_partitions,"budget_exhausted":result.budget_exhausted,
        "path_discovery_truncated":result.path_discovery_truncated,"previous_quote_stale":true,
        "live_inputs_checked_before_signing":prepared.observed_inputs.len(),
    });
    Ok(())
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
    let inputs = market.inputs(&initial)?;
    let bound = BuildQuote { plan: &initial, inputs: &inputs, trade };
    let funding_count = trader.funding.len();
    let abandoned = build(node, programs, pools, trader, assets, bound)?;
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, &abandoned.transaction)?;
    require_current(node, initial.origin, &prepared.observed_inputs)?;

    let predecessor = pools[1].points[0].clone();
    let funding = competitor.funding()?;
    let (unsigned, _, _) = protocol::swap(programs, node, &pools[1], competitor, funding, 300, Direction::AForB)?;
    let signed = node.sign(&unsigned)?;
    let hash = CkbSdkAcceptance::new(&node.rpc).send_transaction(&signed)?;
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

    let points = node.complete_submitted(&signed, "split-competing-swap-committed", json!({"competing_hash":hash}))?;
    competitor.a = points[3].clone();
    competitor.b = points[4].clone();
    let mined = observe_freshness(&node.rpc, initial.origin, &inputs)?;
    ensure!(matches!(mined, QuoteFreshness::TipChanged(_)), "committed successor should invalidate the original quote tip");
    ensure!(pools[1].points[0] == predecessor, "rebuild should begin with the cached predecessor");
    let label = "atomic-split-requoted-exact-output";
    execute(node, programs, pools, trader, assets, Execution { trade, hops: 1, label })?;
    let original_hash = prefixed(abandoned.transaction.hash().as_slice());
    let original_status = node.node.rpc("get_transaction", vec![json!(original_hash)])?;
    ensure!(
        original_status.is_null() || original_status["tx_status"]["status"] == "unknown",
        "abandoned transaction reached the node"
    );
    let replacement = prefixed(points[0].as_slice());
    let rebuilt = node.records.last_mut().context("missing rebuilt split receipt")?;
    let split = &rebuilt["split_route"];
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
    transaction: TransactionView,
    legs: Vec<(usize, SwapQuote)>,
    occupied_shannons: u64,
    funding: packed::OutPoint,
}

#[derive(Clone, Copy)]
struct BuildQuote<'a> {
    plan: &'a SplitQuote,
    inputs: &'a [ProtocolBundleLiveCellObservation],
    trade: Trade,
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
    for path in &plan.paths {
        ensure!(
            path.first().context("missing first split leg")?.currencies[0] == endpoints[0]
                && path.last().context("missing last split leg")?.currencies[1] == endpoints[1]
                && path
                    .windows(2)
                    .all(|pair| pair[0].currencies[1] == pair[1].currencies[0] && pair[0].amounts[1] == pair[1].amounts[0]),
            "discontinuous split path"
        );
    }
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut witnesses = Vec::new();
    let mut quotes = Vec::new();
    let mut witnessed_assets = BTreeSet::new();
    for leg in plan.paths.iter().flatten() {
        let index = pool_index(pools, leg)?;
        let pool = &pools[index];
        let currencies: [[u8; 32]; 2] = pool.assets.each_ref().map(|asset| asset.calc_script_hash().unpack());
        let reverse = leg.currencies[0] == currencies[1];
        ensure!(leg.currencies == if reverse { [currencies[1], currencies[0]] } else { currencies }, "split leg asset mismatch");
        let direction = if reverse { Direction::BForA } else { Direction::AForB };
        let [input, output] = leg.amounts.map(u128::from);
        let exact_output = matches!(trade, Trade::ExactOutput { .. });
        let (mode, quoted) = if exact_output {
            (7 + u64::from(reverse), quote::swap_exact_out(pool.state, direction, output, input)?)
        } else {
            (5 + u64::from(reverse), quote::swap_exact_in(pool.state, direction, input, output)?)
        };
        ensure!((quoted.amount_in, quoted.amount_out) == (input, output), "leg amounts changed before materialization");
        let base = inputs.len() as u64;
        inputs.extend_from_slice(&pool.points);
        outputs.push(cell(
            pool.controller.clone(),
            Some(pool.identity.clone()),
            protocol::pool_data(programs, node, pool, quoted.next, pool.revision + 1)?,
        ));
        outputs.push(protocol::reserve(programs, pool, 0, quoted.next.reserve_a)?);
        outputs.push(protocol::reserve(programs, pool, 1, quoted.next.reserve_b)?);
        let specified_output = if exact_output { output } else { 0 };
        let minimum_output = if exact_output { 0 } else { output };
        let ((a, b), (min_a, min_b)) =
            if reverse { ((specified_output, input), (minimum_output, 0)) } else { ((input, specified_output), (0, minimum_output)) };
        witnesses.push(programs.pool.witness(&[
            Arg::U64(mode),
            Arg::U64(base),
            Arg::U64(base),
            Arg::U128(a),
            Arg::U128(b),
            Arg::U128(0),
            Arg::U128(min_a),
            Arg::U128(min_b),
            Arg::Hash([0; 32]),
        ])?);
        for asset in &pool.assets {
            let hash: [u8; 32] = asset.calc_script_hash().unpack();
            let witness = if witnessed_assets.insert(hash) { programs.asset.witness(&[])? } else { packed::WitnessArgs::default() };
            witnesses.push(witness);
        }
        quotes.push((index, quoted));
    }
    ensure!(inputs.iter().eq(observed.iter().map(|cell| &cell.out_point)), "builder pool inputs differ from the quote observation");
    for cell in observed {
        node.live.insert(cell.out_point.clone(), (cell.output.clone(), cell.data.clone()));
    }
    let funding = trader.funding.last().context("no remaining real funding Cell")?.clone();
    inputs.extend([trader.a.clone(), trader.b.clone(), funding.clone()]);
    for point in &inputs[observed.len()..] {
        node.refresh(point)?;
    }
    let remainder = protocol::value(node, &trader.a)?.checked_sub(u128::from(plan.amounts[0])).context("insufficient wallet input")?;
    let proceeds =
        protocol::value(node, &trader.b)?.checked_add(u128::from(plan.amounts[1])).context("wallet output amount overflow")?;
    outputs.push(protocol::token(programs, node, &assets[0], trader.key, remainder)?);
    outputs.push(protocol::token(programs, node, &assets[1], trader.key, proceeds)?);
    let change = outputs.len();
    outputs.push(cell(node.owner(trader.key), None, vec![]));
    let occupied_shannons = outputs.iter().try_fold(0u64, |sum, cell| Ok::<_, anyhow::Error>(sum + occupied(cell)?))?;
    ensure!(occupied_shannons <= plan.costs.occupied_shannons, "output occupied capacity exceeds split quote");
    let transaction = node.build(&inputs, outputs, change, witnesses)?;
    Ok(Candidate { transaction, legs: quotes, occupied_shannons, funding })
}

fn occupied(cell: &Cell) -> Result<u64> {
    Ok(cell.0.occupied_capacity(Capacity::bytes(cell.1.len())?)?.as_u64())
}

fn bound(asset: &packed::Script, amount: u128) -> AssetAmountBound {
    AssetAmountBound { asset: asset.clone(), encoding: AmountEncoding::U128Le, amount }
}
