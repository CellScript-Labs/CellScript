//! Atomically settle a wallet-funded route across two existing pool models.

use super::*;
use crate::{
    backend::{CELL_CAPACITY, FEE},
    checked_operation_for_programs,
    concentrated_settlement::{prepare_swap, receipt_fields, receipt_script, swap_witnesses, SwapExecution, SwapWitness, STEPS},
    operations, pool_discovery, protocol,
    protocol::SwapAmount,
    quote::{self, SwapQuote},
    recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters},
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::{discover, Costs, IndexedPool, PoolModel, Route, RoutePlan, Search, Trade},
};
use cellscript_ckb_adapter::recovery::RecoverySubject;
use std::collections::{BTreeMap, BTreeSet};

const COST_LIMITS: Costs = Costs { fee_shannons: FEE, occupied_shannons: 500_000_000_000, witness_bytes: 4096, cycles: 12_000_000 };

struct Deployments<'a> {
    fixed: &'a protocol::Programs,
    range: &'a Programs,
}

impl Deployments<'_> {
    fn all(&self) -> Vec<&Program> {
        self.fixed.all().into_iter().chain(self.range.all().into_iter().skip(2)).collect()
    }

    fn select_route_dependencies(&self, node: &mut Backend) -> Result<()> {
        let scripts = [
            &self.fixed.asset,
            &self.fixed.reserve,
            &self.fixed.pool,
            self.range.state_lock.as_ref(),
            &self.range.pool,
            self.range.swap.as_ref(),
        ];
        let required = scripts
            .iter()
            .map(|program| node.code_points.get(&program.name).with_context(|| format!("{} code deployment missing", program.name)))
            .collect::<Result<BTreeSet<_>>>()?;
        let deployed = node.code_points.values().collect::<BTreeSet<_>>();
        // Retain the pinned bootstrap dependencies and the direct participants.
        node.deps.retain(|dep| !deployed.contains(&dep.out_point()) || required.contains(&dep.out_point()));
        Ok(())
    }
}

struct Pools {
    fixed: protocol::Pool,
    range: Pool,
}

#[derive(Clone)]
struct Holdings {
    scripts: [packed::Script; 3],
    points: [Vec<packed::OutPoint>; 3],
}

impl Holdings {
    fn slot(&self, identity: [u8; 32]) -> Result<usize> {
        self.scripts.iter().position(|asset| script_hash(asset) == identity).context("route asset is outside the wallet portfolio")
    }

    fn amount_at(&self, node: &mut Backend, key: u8, slot: usize, point: &packed::OutPoint) -> Result<u128> {
        let (cell, data) = node.refresh(point)?;
        ensure!(
            cell.lock() == node.owner(key) && cell.type_().to_opt().as_ref() == Some(&self.scripts[slot]) && data.len() == 16,
            "route funding differs from the holder's typed wallet Cell"
        );
        Ok(u128::from_le_bytes(data.as_ref().try_into()?))
    }

    fn values(&self, node: &mut Backend, key: u8) -> Result<[u128; 3]> {
        let mut amounts = [0u128; 3];
        for (slot, points) in self.points.iter().enumerate() {
            for point in points {
                let amount = self.amount_at(node, key, slot, point)?;
                amounts[slot] = amounts[slot].checked_add(amount).context("wallet asset balance exceeds u128")?;
            }
        }
        Ok(amounts)
    }
}

pub(crate) fn run(
    node: &mut Backend,
    root: &Path,
    cellc: &Path,
    code_hashes: &mut BTreeMap<String, String>,
    unified: bool,
) -> Result<()> {
    let fixed = protocol::Programs::compile(root, &node.run_dir, cellc, node, false)?;
    let range = Programs::compile_deployment(node, &node.run_dir.join("packages/finance"), cellc, unified, None, None)?;
    ensure!(
        fixed.asset.code() == range.asset.code() && fixed.reserve.code() == range.reserve.code(),
        "pool deployments require different asset or reserve executables"
    );
    let programs = Deployments { fixed: &fixed, range: &range };
    for program in programs.all() {
        code_hashes.insert(program.name.clone(), prefixed(&ckb_hash::blake2b_256(program.code())));
    }

    let [mut wallet, mut issuer_m, mut issuer_z] =
        deploy_and_fund(node, &fixed.all(), [(node.key_labels[0], 28), (node.key_labels[1], 1), (node.key_labels[2], 1)])?;
    deploy_code(node, &[&range.state_lock, &range.pool, &range.position], "mixed-route-pool-code")?;
    let receipts = [range.swap.as_ref()].into_iter().chain(range.funding.as_deref()).collect::<Vec<_>>();
    deploy_code(node, &receipts, "mixed-route-receipt-code")?;

    let [a, m] = protocol::issue_assets(&fixed, node, &mut wallet, &mut issuer_m)?;
    let (z, z_cell) = issue_asset(&fixed.asset, node, issuer_z.key, wallet.key, issuer_z.funding()?, "mixed-route-final-asset")?;
    let cp = operations::initialise_with_reserves(node, &fixed, &mut wallet, [a.clone(), m.clone()], 807, [20_000; 2])?;
    let mut ordered = [(m.clone(), wallet.b.clone()), (z.clone(), z_cell)];
    ordered.sort_by_key(|(asset, _)| script_hash(asset));
    let [(asset_a, point_a), (asset_b, point_b)] = ordered;
    let key = PoolKey {
        assets: [asset_a, asset_b],
        network: node.network_domain,
        deployment: range.settlement().committed,
        fee: 30,
        spacing: 60,
    };
    let range_pool = genesis_from_assets(node, &range, &mut wallet, 0, key, [point_a, point_b], "mixed-route-range-genesis")?;
    let seed = [
        range_pool.state.clone(),
        packed::OutPoint::new(range_pool.state.tx_hash(), 1),
        packed::OutPoint::new(range_pool.state.tx_hash(), 2),
        range_pool.assets[0].clone(),
        range_pool.assets[1].clone(),
    ];
    let layout = fixed_cell_contracts(&range.pool.metadata)?.remove("PoolState").context("missing concentrated PoolState layout")?;
    let live = open_position(node, &range, &range_pool, &mut wallet, &seed, &layout, "mixed-route-funded-range")?;
    programs.select_route_dependencies(node)?;
    let middle_slot = usize::from(range_pool.key.assets[1] == m);
    let mut book = Holdings {
        scripts: [a, m, z],
        points: [
            vec![wallet.a.clone()],
            vec![live.funding_cells[middle_slot].clone()],
            vec![live.funding_cells[1 - middle_slot].clone()],
        ],
    };
    let mut pools = Pools { fixed: cp, range: range_pool };

    for (endpoints, trade, label) in [
        ([0, 2], Trade::ExactInput { gross: 11, minimum_output: 2 }, "mixed-route-forward-exact-input"),
        ([0, 2], Trade::ExactOutput { output: 4, maximum_input: 20 }, "mixed-route-forward-exact-output"),
        ([2, 0], Trade::ExactInput { gross: 10, minimum_output: 3 }, "mixed-route-reverse-exact-input"),
        ([2, 0], Trade::ExactOutput { output: 3, maximum_input: 20 }, "mixed-route-reverse-exact-output"),
    ] {
        step(node, &programs, &mut pools, &mut wallet, &mut book, TradeCase { endpoints, trade, label })?;
    }
    for asset in &book.scripts {
        let supply = protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(asset)))?;
        ensure!(supply == 1_000_000, "routed asset supply differs from issuance");
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct TradeCase {
    endpoints: [usize; 2],
    trade: Trade,
    label: &'static str,
}

struct Quoted {
    route: Route,
    range_request: Request,
    range_execution: SwapExecution,
    fixed_direction: quote::Direction,
    fixed_amount: SwapAmount,
    fixed_quote: SwapQuote,
    range_input: usize,
    range_output: usize,
}

fn quote_route(
    node: &Backend,
    market: &pool_discovery::Market,
    pools: &Pools,
    history: TickSnapshot,
    currencies: [[u8; 32]; 3],
    case: TradeCase,
) -> Result<Quoted> {
    let pool = &pools.range;
    let prior = history.balances;
    let range_id = script_hash(&pool.identity);
    let limits = [MIN_PRICE, MAX_PRICE];
    let range = IndexedPool {
        identity: range_id,
        predecessor: history.state.clone(),
        currencies: pool.key.assets.each_ref().map(script_hash),
        model: PoolModel::Concentrated {
            state: Snapshot {
                price: prior.price,
                liquidity: prior.liquidity,
                principal: prior.principal,
                fee_inventory: prior.position_fees,
                growth: prior.growth,
            },
            ticks: &history.index,
            root: prior.root,
            limits,
            fee_bps: pool.key.fee,
            step_limit: STEPS,
        },
        costs: Costs { fee_shannons: 0, occupied_shannons: 170_000_000_000, witness_bytes: 3000, cycles: 6_000_000 },
    };
    let [currency_in, currency_out] = case.endpoints.map(|index| currencies[index]);
    let search = Search {
        currency_in,
        currency_out,
        trade: case.trade,
        maximum_hops: 2,
        maximum_examined: 16,
        costs: COST_LIMITS,
        fee_units_per_shannon: (0, 1),
    };
    let snapshots = [market.snapshots.first().context("missing constant-product snapshot")?.clone(), range];
    let result = node.measure_quote("mixed-pool-route", || {
        discover(market.origin, &snapshots, search).map_err(|error| anyhow::anyhow!("mixed route search {error:?}"))
    })?;
    let route = result.best.context("no mixed pool route satisfies the amounts")?;
    RoutePlan::from(&route)
        .validate([currency_in, currency_out], case.trade)
        .map_err(|error| anyhow::anyhow!("mixed route plan {error:?}"))?;
    let [first, second] = route.legs.as_slice() else {
        anyhow::bail!("mixed route requires two settled legs");
    };
    let (fixed_leg, range_leg) = if first.pool == range_id { (second, first) } else { (first, second) };
    ensure!(
        fixed_leg.pool == snapshots[0].identity
            && range_leg.pool == range_id
            && fixed_leg.predecessor == pools.fixed.points[0]
            && range_leg.predecessor == history.state
            && range_leg.tick_root == Some(prior.root),
        "mixed route changed a pool predecessor or tick root"
    );
    let exact_input = matches!(case.trade, Trade::ExactInput { .. });
    let [input, output] = fixed_leg.amounts.map(u128::from);
    let fixed_direction =
        if fixed_leg.currencies[0] == snapshots[0].currencies[0] { quote::Direction::AForB } else { quote::Direction::BForA };
    let (fixed_amount, fixed_quote) = if exact_input {
        (
            SwapAmount::ExactInput { gross: input, minimum_output: output },
            quote::swap_exact_in(pools.fixed.state, fixed_direction, input, output)?,
        )
    } else {
        (
            SwapAmount::ExactOutput { output, maximum_input: input },
            quote::swap_exact_out(pools.fixed.state, fixed_direction, output, input)?,
        )
    };
    ensure!([fixed_quote.amount_in, fixed_quote.amount_out] == [input, output], "constant-product quote changed during preparation");

    let [input, output] = range_leg.amounts;
    let slot = usize::from(range_leg.currencies[0] == snapshots[1].currencies[1]);
    let range_request = Request {
        direction: if slot == 0 { Direction::AToB } else { Direction::BToA },
        amount: if exact_input {
            Amount::ExactInput { gross: input, minimum_output: output }
        } else {
            Amount::ExactOutput { output, maximum_input: input }
        },
        price_limit: limits[slot],
        fee_bps: pool.key.fee,
        step_limit: STEPS,
    };
    let range_execution = prepare_swap(range_id, prior, history.index, range_request)
        .context("cannot construct the range swap proof for the quoted leg")?;
    ensure!([range_execution.input, range_execution.output] == [input, output], "concentrated quote changed during preparation");
    let [range_input, range_output] = range_leg
        .currencies
        .map(|currency| currencies.iter().position(|candidate| *candidate == currency).context("missing routed wallet asset"));
    Ok(Quoted {
        route,
        range_request,
        range_execution,
        fixed_direction,
        fixed_amount,
        fixed_quote,
        range_input: range_input?,
        range_output: range_output?,
    })
}

struct Candidate {
    transaction: TransactionView,
    expected_outputs: Vec<Cell>,
    closing: [u128; 3],
    wallet_start: usize,
    funding: packed::OutPoint,
    range_payment: packed::OutPoint,
    range_payment_amount: u128,
}

fn materialize(
    node: &mut Backend,
    programs: &Deployments<'_>,
    pools: &Pools,
    wallet: &Wallet,
    book: &Holdings,
    quote: &Quoted,
) -> Result<Candidate> {
    let owner = node.owner(wallet.key);
    let opening = book.values(node, wallet.key)?;
    let leg_output = quote.route.legs[0].amounts[1];
    ensure!(opening[1] >= u128::from(leg_output), "mixed route requires wallet funding of the intermediate asset");
    let [first, last] = [quote.route.legs.first().unwrap(), quote.route.legs.last().unwrap()];
    let sold = book.slot(first.currencies[0])?;
    let bought = book.slot(last.currencies[1])?;
    let mut closing = opening;
    closing[sold] = closing[sold].checked_sub(u128::from(quote.route.amounts[0])).context("wallet cannot fund the route input")?;
    closing[bought] = closing[bought].checked_add(u128::from(quote.route.amounts[1])).context("route credit exceeds u128")?;

    let ordinary = &pools.fixed;
    let range = &pools.range;
    let range_leg = quote.route.legs.iter().find(|leg| leg.tick_root.is_some()).context("missing range leg")?;
    let mut inputs = ordinary.points.clone();
    let range_input = inputs.len();
    inputs.extend(
        (0..3).map(|index| packed::OutPoint::new(range_leg.predecessor.tx_hash(), u32::from(range_leg.predecessor.index()) + index)),
    );
    let required = u128::from(quote.range_execution.input);
    let mut chosen = None;
    for point in &book.points[quote.range_input] {
        let amount = book.amount_at(node, wallet.key, quote.range_input, point)?;
        if amount >= required {
            chosen = Some((point, amount));
            break;
        }
    }
    let (payment, payment_amount) = chosen.context("concentrated leg requires one wallet-owned funding Cell for its gross input")?;
    inputs.push(payment.clone());
    inputs.extend(book.points.iter().flatten().filter(|point| *point != payment).cloned());
    let funding = wallet.funding.last().context("no route capacity funding")?.clone();
    inputs.push(funding.clone());
    ensure!(inputs.iter().collect::<BTreeSet<_>>().len() == inputs.len(), "mixed route repeats a live input");
    for point in &inputs {
        node.refresh(point)?;
    }

    let fixed_next = quote.fixed_quote.next;
    let mut outputs = vec![
        cell(
            ordinary.controller.clone(),
            Some(ordinary.identity.clone()),
            protocol::pool_data(programs.fixed, node, ordinary, fixed_next, ordinary.revision + 1)?,
        ),
        protocol::reserve(programs.fixed, ordinary, 0, fixed_next.reserve_a)?,
        protocol::reserve(programs.fixed, ordinary, 1, fixed_next.reserve_b)?,
    ];
    let range_output = outputs.len();
    outputs.extend(pool_cells(programs.range, range, quote.range_execution.successor)?);
    let range_hash = script_hash(&range.identity);
    let receipt = receipt_script(range_hash, &range_leg.predecessor, programs.range.swap.script(&[]).code_hash());
    let data = programs.range.swap.data("SwapReceipt", &receipt_fields(range_hash, script_hash(&owner), quote.range_request))?;
    outputs.push(cell(owner.clone(), Some(receipt), data));

    let wallet_start = outputs.len();
    let mut remaining = closing;
    for (slot, amount) in
        [(quote.range_output, u128::from(quote.range_execution.output)), (quote.range_input, payment_amount - required)]
    {
        if amount > 0 {
            outputs.push(token_cell(&programs.fixed.asset, node, &book.scripts[slot], wallet.key, amount)?);
            remaining[slot] =
                remaining[slot].checked_sub(amount).context("concentrated payout or refund exceeds the wallet settlement")?;
        }
    }
    for (slot, amount) in remaining.into_iter().enumerate().filter(|(_, amount)| *amount > 0) {
        outputs.push(token_cell(&programs.fixed.asset, node, &book.scripts[slot], wallet.key, amount)?);
    }

    let coordinates = [Arg::U64(range_input as u64), Arg::U64(range_output as u64)];
    let change = outputs.len();
    let mut witnesses = swap_witnesses(
        [SwapWitness {
            state_input: range_input,
            state_output: range_output,
            pool_entry: programs.range.pool.witness(&coordinates)?,
            receipt_entry: programs.range.swap.witness(&coordinates)?,
            range_entries: None,
            proof: &quote.range_execution.proof,
        }],
        inputs.len(),
        change + 1,
    )
    .map_err(|error| anyhow::anyhow!("mixed route witness layout {error:?}"))?;
    witnesses[0] = protocol::composed_swap_witness(programs.fixed, [0, 0], quote.fixed_direction, quote.fixed_amount)?;
    let mut witnessed = BTreeSet::new();
    for (assets, first) in [(&ordinary.assets, 1), (&range.key.assets, range_input + 1)] {
        for (offset, asset) in assets.iter().enumerate() {
            if witnessed.insert(script_hash(asset)) {
                witnesses[first + offset] = programs.fixed.asset.witness(&[])?;
            }
        }
    }
    let expected_outputs = outputs.clone();
    outputs.push(cell(owner, None, vec![]));
    let transaction = node.build(&inputs, outputs, change, witnesses)?;
    Ok(Candidate {
        transaction,
        expected_outputs,
        closing,
        wallet_start,
        funding,
        range_payment: payment.clone(),
        range_payment_amount: payment_amount,
    })
}

fn step(
    node: &mut Backend,
    programs: &Deployments<'_>,
    pools: &mut Pools,
    wallet: &mut Wallet,
    book: &mut Holdings,
    case: TradeCase,
) -> Result<()> {
    let market = pool_discovery::observe(node, programs.fixed, std::slice::from_mut(&mut pools.fixed))?;
    let reference = BlockRef { hash: market.origin.tip, height: market.origin.height };
    let observed = observe_ticks(node, programs.range, &pools.range, reference, TickRead::Cold)?;
    let quote = quote_route(node, &market, pools, observed, book.scripts.each_ref().map(script_hash), case)?;
    let opening = book.values(node, wallet.key)?;
    if case.label == "mixed-route-forward-exact-input" {
        let mut unfunded = book.clone();
        unfunded.points[1].clear();
        let error = materialize(node, programs, pools, wallet, &unfunded, &quote).err().context("unfunded route was materialized")?;
        ensure!(
            error.to_string().contains("requires wallet funding of the intermediate asset"),
            "unfunded route refused for a different reason {error:#}"
        );
        node.records.push(json!({"case":"mixed-route-missing-intermediate-funding","status":"builder-rejected","signed":false}));
    }
    let candidate = materialize(node, programs, pools, wallet, book, &quote)?;
    let all = programs.all();
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &all, node, &candidate.transaction)?;
    let freshness = observe_freshness(&node.rpc, quote.route.origin, &prepared.observed_inputs)?;
    ensure!(freshness == QuoteFreshness::Current, "mixed route changed before signing {freshness:?}");
    let [input, output] = case.endpoints;
    let (maximum, minimum) = match case.trade {
        Trade::ExactInput { gross, minimum_output } => (gross, minimum_output),
        Trade::ExactOutput { output, maximum_input } => (maximum_input, output),
    };
    let bound = |slot: usize, amount: u64| AssetAmountBound {
        asset: book.scripts[slot].clone(),
        encoding: AmountEncoding::U128Le,
        amount: u128::from(amount),
    };
    let owner = node.owner(wallet.key);
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: H256::from(ckb_hash::blake2b_256([case.label.as_bytes(), prepared.transaction.hash().as_slice()].concat())),
        operation: case.label.into(),
        owner: owner.clone(),
        recipient: owner,
        debits: (0..3).map(|slot| bound(slot, if slot == input { maximum } else { 0 })).collect(),
        credits: vec![bound(output, minimum)],
        subjects: vec![
            RecoverySubject::Type(pools.fixed.identity.clone()),
            RecoverySubject::Type(pools.range.identity.clone()),
            RecoverySubject::Lock(pools.fixed.controller.clone()),
        ],
        maximum_fee_shannons: FEE,
        maximum_capacity_debit_shannons: 3 * CELL_CAPACITY + FEE,
        maximum_occupied_capacity_shannons: COST_LIMITS.occupied_shannons,
    })?;
    let receipt = &candidate.expected_outputs[candidate.wallet_start - 1];
    let intent = intent.with_exact_owner_output(receipt.0.clone(), &receipt.1)?;
    let points = checked_operation_for_programs(
        node,
        &all,
        &prepared,
        intent,
        case.label,
        Some(CommitBudget {
            cycles: COST_LIMITS.cycles,
            transaction_bytes: 12_288,
            witness_bytes: COST_LIMITS.witness_bytes as usize,
        }),
    )?;
    ensure!(wallet.funding()? == candidate.funding, "mixed route spent a different capacity input");
    for (point, expected) in points.iter().zip(&candidate.expected_outputs) {
        ensure!(node.refresh(point)? == *expected, "confirmed mixed-route output differs from its bound projection");
    }
    let mut wallet_points = std::array::from_fn(|_| Vec::new());
    for (point, (output, _)) in points.iter().zip(&candidate.expected_outputs).skip(candidate.wallet_start) {
        let asset = output.type_().to_opt().context("missing routed wallet output type")?;
        wallet_points[book.slot(script_hash(&asset))?].push(point.clone());
    }
    book.points = wallet_points;
    ensure!(
        book.values(node, wallet.key)? == candidate.closing && candidate.closing[1] == opening[1],
        "committed route changed the middle balance or missed the quoted wallet settlement"
    );
    pools.fixed.points = points[..3].to_vec();
    pools.fixed.state = quote.fixed_quote.next;
    pools.fixed.revision += 1;
    let tip = current_tip(node)?;
    let after = observe_ticks(node, programs.range, &pools.range, tip, TickRead::Cold)?;
    ensure!(
        after.state == points[3] && after.balances == quote.range_execution.successor,
        "range replay differs from the quoted successor"
    );
    node.records.last_mut().context("missing mixed-route commitment")?["mixed_route"] = json!({
        "amounts":quote.route.amounts,"maximum_input":maximum,"minimum_output":minimum,
        "reference_block":{"hash":prefixed(&reference.hash),"height":reference.height},
        "legs":quote.route.legs.iter().map(|leg| json!({"pool":prefixed(&leg.pool),"predecessor":prefixed(leg.predecessor.as_slice()),
            "amounts":leg.amounts,"currencies":leg.currencies.map(|hash|prefixed(&hash)),"tick_root":leg.tick_root.map(|hash|prefixed(&hash))})).collect::<Vec<_>>(),
        "wallet_before":opening.map(|amount|amount.to_string()),"wallet_after":candidate.closing.map(|amount|amount.to_string()),
        "intermediate_required":quote.route.legs[0].amounts[1],"crossings":quote.range_execution.crossings,
        "range_funding":{"out_point":prefixed(candidate.range_payment.as_slice()),"asset":prefixed(&script_hash(&book.scripts[quote.range_input])),
            "value":candidate.range_payment_amount.to_string(),"gross_input":quote.range_execution.input},
        "constant_product_successor":{"reserves":[pools.fixed.state.reserve_a.to_string(),pools.fixed.state.reserve_b.to_string()],
            "lp_supply":pools.fixed.state.total_lp.to_string(),"fee_bps":pools.fixed.state.fee_bps,"revision":pools.fixed.revision},
        "concentrated_successor":{"price":after.balances.price.to_string(),"tick":after.balances.tick,"liquidity":after.balances.liquidity,
            "principal":after.balances.principal.map(|value|value.to_string()),"fee_inventory":after.balances.position_fees.map(|value|value.to_string()),
            "fee_growth":after.balances.growth.map(|value|value.to_string()),"surplus":after.balances.surplus.map(|value|value.to_string()),
            "revision":after.balances.revision},
        "tick_successor":prefixed(&after.balances.root),"fresh_input_count":prepared.observed_inputs.len(),
        "fee_shannons":FEE,
    });
    Ok(())
}
