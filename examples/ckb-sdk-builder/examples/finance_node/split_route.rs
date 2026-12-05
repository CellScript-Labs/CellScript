//! Wallet-signed direct splits through two existing constant-product pools.

use super::{
    backend::{cell, prefixed, Backend, Cell, FEE},
    bundle,
    cell_index::{CellIndex, Filter},
    cell_index_rpc::sync_node_tip,
    checked_operation_with_budget, operations, protocol,
    protocol::{Pool, Programs, Wallet},
    quote::{self, Direction, SwapQuote},
    recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters},
    route_search::{discover_direct_split, ChainSnapshot, Costs, IndexedPool, PoolModel, SplitQuote, SplitSearch, Trade},
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::EntryWitnessArg as Arg;
use cellscript_ckb_adapter::recovery::RecoverySubject;
use ckb_types::{
    core::{Capacity, TransactionView},
    packed,
    prelude::*,
    H256,
};
use serde_json::json;

const MAX_TRANSACTION_BYTES: usize = 8192;
const SHARE_COSTS: Costs = Costs { fee_shannons: FEE, occupied_shannons: 40_000_000_000, witness_bytes: 256, cycles: 2_000_000 };
const LIMITS: Costs = Costs { fee_shannons: FEE, occupied_shannons: 240_000_000_000, witness_bytes: 768, cycles: 10_000_000 };

pub fn run(
    node: &mut Backend,
    programs: &Programs,
    trader: &mut Wallet,
    second: &mut Wallet,
    assets: [packed::Script; 2],
) -> Result<()> {
    operations::split_wallets(node, programs, trader, second, &assets)?;
    let mut pools = [
        operations::initialise(node, programs, trader, assets.clone(), 801)?,
        operations::initialise(node, programs, second, assets, 802)?,
    ];
    pools.sort_by_key(|pool| pool.identity.calc_script_hash());
    for trade in [Trade::ExactInput { gross: 3000, minimum_output: 12_900 }, Trade::ExactOutput { output: 5000, maximum_input: 1600 }]
    {
        execute(node, programs, &mut pools, trader, trade)?;
    }
    Ok(())
}

fn execute(node: &mut Backend, programs: &Programs, pools: &mut [Pool; 2], trader: &mut Wallet, trade: Trade) -> Result<()> {
    let currencies = pools[0].assets.each_ref().map(|asset| asset.calc_script_hash().unpack());
    let (origin, snapshots) = read_pools(node, programs, pools, currencies)?;
    let search = SplitSearch {
        currencies,
        trade,
        maximum_partitions: 127,
        maximum_examined: 1024,
        shared_costs: SHARE_COSTS,
        costs: LIMITS,
        fee_units_per_shannon: (0, 1),
    };
    let result = node.measure_quote("same-pair-direct-split", || {
        discover_direct_split(origin, &snapshots, search).map_err(|error| anyhow::anyhow!("split search: {error:?}"))
    })?;
    let plan = result.best.context("no split meets the requested limits")?;
    let [spent, received] = plan.amounts.map(u128::from);
    let single_pool = match trade {
        Trade::ExactInput { gross, .. } => {
            let [left, right] = pools.each_ref().map(|pool| quote::swap_exact_in(pool.state, Direction::AForB, u128::from(gross), 1));
            let best = left?.amount_out.max(right?.amount_out);
            ensure!(received > best, "split should improve the single-pool output");
            json!({"output":best.to_string()})
        }
        Trade::ExactOutput { output, .. } => {
            let [left, right] = pools
                .each_ref()
                .map(|pool| quote::swap_exact_out(pool.state, Direction::AForB, u128::from(output), quote::MAX_AMOUNT));
            let best = left?.amount_in.min(right?.amount_in);
            ensure!(spent < best, "split should reduce single-pool input");
            json!({"input":best.to_string()})
        }
    };
    let before = [protocol::value(node, &trader.a)?, protocol::value(node, &trader.b)?];
    let funding = trader.funding()?;
    let (unsigned, legs, occupied_shannons) = build(node, programs, pools, trader, &funding, &plan, trade)?;
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, &unsigned)?;
    let (label, debit, credit, unused_input) = match trade {
        Trade::ExactInput { gross, minimum_output } => ("exact-input", u128::from(gross), u128::from(minimum_output), 0),
        Trade::ExactOutput { output, maximum_input } => {
            ("exact-output", u128::from(maximum_input), u128::from(output), u128::from(maximum_input) - spent)
        }
    };
    let owner = node.owner(trader.key);
    let assets = &pools[0].assets;
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: H256::from(ckb_hash::blake2b_256(
            [
                b"same-pair-direct-split-v1".as_slice(),
                label.as_bytes(),
                &debit.to_le_bytes(),
                &credit.to_le_bytes(),
                pools[0].identity.as_slice(),
                pools[1].identity.as_slice(),
            ]
            .concat(),
        )),
        operation: format!("same-pair-direct-split-{label}"),
        owner: owner.clone(),
        recipient: owner,
        debits: vec![bound(&assets[0], debit), bound(&assets[1], 0)],
        credits: vec![bound(&assets[1], credit)],
        subjects: pools
            .iter()
            .flat_map(|pool| [RecoverySubject::Type(pool.identity.clone()), RecoverySubject::Lock(pool.controller.clone())])
            .collect(),
        maximum_fee_shannons: plan.costs.fee_shannons,
        maximum_capacity_debit_shannons: FEE,
        maximum_occupied_capacity_shannons: plan.costs.occupied_shannons,
    })?;
    let points = checked_operation_with_budget(
        node,
        programs,
        &prepared,
        intent,
        &format!("atomic-split-{label}"),
        Some(CommitBudget {
            cycles: plan.costs.cycles,
            transaction_bytes: MAX_TRANSACTION_BYTES,
            witness_bytes: plan.costs.witness_bytes as usize,
        }),
    )?;
    for (index, (pool, leg)) in pools.iter_mut().zip(legs).enumerate() {
        let start = index * 3;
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
    trader.a = points[6].clone();
    trader.b = points[7].clone();
    node.refresh(&trader.a)?;
    node.refresh(&trader.b)?;
    ensure!(
        protocol::value(node, &trader.a)? == before[0] - spent && protocol::value(node, &trader.b)? == before[1] + received,
        "wallet settlement differs from quote"
    );
    ensure!(!quote_is_current(node, pools, &plan)?, "previous quote still matches the consumed predecessors");
    ensure!(pools.iter().zip(&plan.legs).all(|(pool, leg)| pool.points[0] != leg.predecessor), "split reused a spent predecessor");
    let record = node.records.last_mut().context("missing split-route commitment")?;
    record["split_route"] = json!({
        "mode":label,
        "reference_block":{"hash":prefixed(&plan.origin.tip),"height":plan.origin.height,"confirmed":plan.origin.confirmed},
        "legs":plan.legs.iter().map(|leg| json!({"pool":prefixed(&leg.pool),"predecessor":prefixed(leg.predecessor.as_slice()),"input":leg.amounts[0],"output":leg.amounts[1]})).collect::<Vec<_>>(),
        "input_cap":debit.to_string(),"output_floor":credit.to_string(),
        "actual_input":spent.to_string(),"actual_output":received.to_string(),"unspent_input_cap":unused_input.to_string(),
        "fee_shannons":plan.costs.fee_shannons,"planned_occupied_shannons":plan.costs.occupied_shannons,
        "actual_occupied_shannons":occupied_shannons,"best_single_pool":single_pool,
        "candidate_evaluations":result.examined,"sampled_partitions":result.sampled_partitions,"budget_exhausted":result.budget_exhausted,
        "previous_quote_stale":true,
    });
    Ok(())
}

fn read_pools(
    node: &Backend,
    programs: &Programs,
    pools: &[Pool; 2],
    currencies: [[u8; 32]; 2],
) -> Result<(ChainSnapshot, [IndexedPool<'static>; 2])> {
    let identities = pools.each_ref().map(|pool| pool.identity.calc_script_hash().unpack());
    let mut index = CellIndex::new(node.network_domain, identities.map(Filter::TypeHash).to_vec(), 64)
        .map_err(|error| anyhow::anyhow!("pool index: {error:?}"))?;
    let tip = sync_node_tip(&mut index, &node.rpc, 4096).map_err(|error| anyhow::anyhow!("pool index: {error:?}"))?;
    let origin = ChainSnapshot { genesis: node.network_domain, tip: tip.hash, height: tip.height, confirmed: false };
    let snapshot = |pool: &Pool| -> Result<IndexedPool<'static>> {
        let predecessor = &pool.points[0];
        let state = index.get(predecessor).context("pool predecessor is missing from the selected branch")?;
        ensure!(
            state.output.type_().to_opt().as_ref() == Some(&pool.identity)
                && state.output.lock() == pool.controller
                && state.data == protocol::pool_data(programs, node, pool, pool.state, pool.revision)?,
            "indexed pool state differs from the builder predecessor"
        );
        let mut occupied_shannons = 0;
        for point in &pool.points {
            occupied_shannons += occupied(&node.live[point])?;
        }
        Ok(IndexedPool {
            identity: pool.identity.calc_script_hash().unpack(),
            predecessor: predecessor.clone(),
            currencies,
            model: PoolModel::ConstantProduct(pool.state),
            costs: Costs { fee_shannons: 0, occupied_shannons, witness_bytes: 256, cycles: 4_000_000 },
        })
    };
    Ok((origin, [snapshot(&pools[0])?, snapshot(&pools[1])?]))
}

fn quote_is_current(node: &Backend, pools: &[Pool; 2], plan: &SplitQuote) -> Result<bool> {
    let tip = node.rpc.get_tip_header()?;
    Ok(plan.origin.genesis == node.network_domain
        && tip.hash.as_bytes() == plan.origin.tip
        && pools.iter().zip(&plan.legs).all(|(pool, leg)| {
            pool.identity.calc_script_hash().as_slice() == leg.pool && pool.points.first() == Some(&leg.predecessor)
        }))
}

fn build(
    node: &mut Backend,
    programs: &Programs,
    pools: &[Pool; 2],
    trader: &Wallet,
    funding: &packed::OutPoint,
    plan: &SplitQuote,
    trade: Trade,
) -> Result<(TransactionView, [SwapQuote; 2], u64)> {
    ensure!(quote_is_current(node, pools, plan)?, "split quote is stale");
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut witnesses = vec![packed::WitnessArgs::default(); 6];
    let mut quotes = Vec::with_capacity(2);
    for (index, (pool, leg)) in pools.iter().zip(&plan.legs).enumerate() {
        let [input, output] = leg.amounts.map(u128::from);
        let (mode, quoted) = match trade {
            Trade::ExactInput { .. } => (5, quote::swap_exact_in(pool.state, Direction::AForB, input, output)?),
            Trade::ExactOutput { .. } => (7, quote::swap_exact_out(pool.state, Direction::AForB, output, input)?),
        };
        ensure!((quoted.amount_in, quoted.amount_out) == (input, output), "leg amounts changed before materialization");
        inputs.extend_from_slice(&pool.points);
        outputs.push(cell(
            pool.controller.clone(),
            Some(pool.identity.clone()),
            protocol::pool_data(programs, node, pool, quoted.next, pool.revision + 1)?,
        ));
        outputs.push(protocol::reserve(programs, pool, 0, quoted.next.reserve_a)?);
        outputs.push(protocol::reserve(programs, pool, 1, quoted.next.reserve_b)?);
        let base = (index * 3) as u64;
        witnesses[index * 3] = programs.pool.witness(&[
            Arg::U64(mode),
            Arg::U64(base),
            Arg::U64(base),
            Arg::U128(input),
            Arg::U128(if mode == 7 { output } else { 0 }),
            Arg::U128(0),
            Arg::U128(0),
            Arg::U128(if mode == 5 { output } else { 0 }),
            Arg::Hash([0; 32]),
        ])?;
        quotes.push(quoted);
    }
    witnesses[1] = programs.asset.witness(&[])?;
    witnesses[2] = programs.asset.witness(&[])?;
    inputs.extend([trader.a.clone(), trader.b.clone(), funding.clone()]);
    for point in &inputs {
        node.refresh(point)?;
    }
    let remainder = protocol::value(node, &trader.a)?.checked_sub(u128::from(plan.amounts[0])).context("insufficient wallet input")?;
    let proceeds =
        protocol::value(node, &trader.b)?.checked_add(u128::from(plan.amounts[1])).context("wallet output amount overflow")?;
    let assets = &pools[0].assets;
    outputs.push(protocol::token(programs, node, &assets[0], trader.key, remainder)?);
    outputs.push(protocol::token(programs, node, &assets[1], trader.key, proceeds)?);
    outputs.push(cell(node.owner(trader.key), None, vec![]));
    let used = outputs.iter().try_fold(0u64, |sum, cell| Ok::<_, anyhow::Error>(sum + occupied(cell)?))?;
    ensure!(used <= plan.costs.occupied_shannons, "output occupied capacity exceeds split quote");
    let tx = node.build(&inputs, outputs, 8, witnesses)?;
    Ok((tx, [quotes[0], quotes[1]], used))
}

fn occupied(cell: &Cell) -> Result<u64> {
    Ok(cell.0.occupied_capacity(Capacity::bytes(cell.1.len())?)?.as_u64())
}

fn bound(asset: &packed::Script, amount: u128) -> AssetAmountBound {
    AssetAmountBound { asset: asset.clone(), encoding: AmountEncoding::U128Le, amount }
}
