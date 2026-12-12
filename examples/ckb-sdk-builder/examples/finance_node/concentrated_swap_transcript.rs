use super::*;
use crate::concentrated_settlement::{
    pair_receipt_fields, prepare_swap_pair, receipt_script, swap_witnesses, PairProof, SwapWitness, STEPS,
};

pub(super) fn fund_adjacent_range(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    wallet: &Wallet,
    inputs: [packed::OutPoint; 6],
    lower: u64,
    label: &str,
) -> Result<Vec<packed::OutPoint>> {
    let observed = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(observed.state == inputs[0], "adjacent range has a stale pool predecessor");
    let prior = observed.balances;
    let upper = lower.checked_add(pool.key.spacing).context("adjacent range upper tick")?;
    let bounds = TickRange::new(lower, upper, pool.key.spacing).context("adjacent range bounds")?;
    let liquidity = 4_000;
    let update = observed
        .index
        .range_liquidity_update(RangeLiquidityChange {
            range: bounds,
            current: prior.tick,
            amount: liquidity,
            funding: FundingChange::Add,
            active_before: prior.liquidity,
            growth: prior.growth,
        })
        .context("adjacent range tick update")?;
    let prices =
        [range::price_at_tick(lower).context("adjacent lower price")?, range::price_at_tick(upper).context("adjacent upper price")?];
    let principal =
        quote_principal(prices, prior.price, liquidity, FundingChange::Add).context("adjacent range principal")?.map(u128::from);
    let successor = PoolBalances {
        liquidity: update.active_after,
        root: update.next_root,
        principal: std::array::from_fn(|asset| prior.principal[asset] + principal[asset]),
        revision: prior.revision + 1,
        ..prior
    };
    let checkpoint = bounds
        .inside_growth(prior.tick, prior.growth, update.lower.after.growth_outside, update.upper.after.growth_outside)
        .context("adjacent range fee checkpoint")?;
    let owner = node.owner(wallet.key);
    let opening =
        PositionOpening { pool: script_hash(&pool.identity), owner: script_hash(&owner), boundaries: [lower, upper], liquidity };
    let position = opening.script(programs.position.script(&[]).code_hash(), &inputs[0]);
    let fees = FeeAccount { checkpoint, ..FeeAccount::default() };
    let mut outputs = pool_cells(programs, pool, successor)?;
    outputs.push(cell(owner, Some(position), programs.position.data("PositionState", &opening.fields_with_fees(fees))?));
    for (asset, point) in inputs[3..5].iter().enumerate() {
        let change = value(node, point)?.checked_sub(principal[asset]).context("adjacent range funding")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, change)?);
    }
    multiple_positions::position_transaction(
        node,
        programs,
        wallet,
        &inputs,
        outputs,
        &update.position_funding_proof(),
        (range_recipe::PositionOperation::Open, label, 4_608, 1_536),
    )
}

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    wallet: &Wallet,
    custody: [packed::OutPoint; 3],
    funding: [packed::OutPoint; 2],
    bounds: [u64; 2],
) -> Result<(Value, Vec<packed::OutPoint>)> {
    let observed = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(observed.state == custody[0], "ordered settlement has a stale pool predecessor");
    let funding_cell = node.refresh(&funding[0])?;
    ensure!(funding_cell.0.type_().is_none() && funding_cell.1.is_empty(), "ordered settlement must start without A");
    let initial = observed.balances;
    let orders = [
        Request {
            direction: Direction::BToA,
            amount: Amount::ExactInput { gross: 200, minimum_output: 1 },
            price_limit: range::price_at_tick(bounds[1] + 1).context("first order limit")?,
            fee_bps: pool.key.fee,
            step_limit: STEPS,
        },
        Request {
            direction: Direction::AToB,
            amount: Amount::ExactOutput { output: 4, maximum_input: 20 },
            price_limit: range::price_at_tick(bounds[0] + 1).context("second order limit")?,
            fee_bps: pool.key.fee,
            step_limit: STEPS,
        },
    ];
    let identity = script_hash(&pool.identity);
    let opening = [0, value(node, &funding[1])?];
    let donations = [[0u64, 7], [3, 0], [1, 2]];
    let donate = |mut state: Snapshot, amounts: [u64; 2]| -> Result<Snapshot> {
        ensure!(state.liquidity > 0, "ordered donation requires active liquidity");
        for (asset, amount) in amounts.map(u128::from).into_iter().enumerate() {
            state.fee_inventory[asset] += amount;
            state.growth[asset] += (amount << 64) / u128::from(state.liquidity);
        }
        Ok(state)
    };
    let mut ticks = observed.index.swap_ticks().to_vec();
    let before = Snapshot {
        price: initial.price,
        liquidity: initial.liquidity,
        principal: initial.principal,
        fee_inventory: initial.position_fees,
        growth: initial.growth,
    };
    let first = range::quote_swap(donate(before, donations[0])?, &ticks, orders[0]).context("independent first order quote")?;
    for crossed in &first.crossings {
        let tick = ticks.iter_mut().find(|tick| tick.index == crossed.index).context("crossed tick missing from observed index")?;
        *tick = *crossed;
    }
    let second = range::quote_swap(donate(first.state, donations[1])?, &ticks, orders[1]).context("independent second order quote")?;
    let expected_accounting = donate(second.state, donations[2])?;
    ensure!(!first.crossings.is_empty() && !second.crossings.is_empty(), "both node orders must cross a tick");
    ensure!(second.gross_input != 0 && second.gross_input <= first.output, "second order must use first order credit");
    let amounts = [[first.gross_input, first.output], [second.gross_input, second.output]];
    let donated: [u128; 2] = [0, 1].map(|asset| donations.iter().map(|entry| u128::from(entry[asset])).sum());
    let closing = [
        u128::from(first.output - second.gross_input).checked_sub(donated[0]).context("asset A donation funding")?,
        (opening[1].checked_sub(u128::from(first.gross_input)).context("first order funding")? + u128::from(second.output))
            .checked_sub(donated[1])
            .context("asset B donation funding")?,
    ];
    let plan =
        prepare_swap_pair(identity, initial, observed.index, opening, orders, donations).context("same-pool transaction proof")?;
    ensure!(
        plan.amounts == amounts
            && plan.closing == closing
            && plan.successor.position_fees == expected_accounting.fee_inventory
            && plan.successor.growth == expected_accounting.growth,
        "ordered proof differs from the independent quotes"
    );
    let tape = PairProof::parse(&plan.proof, pool.key.fee).context("ordered tape layout")?;
    ensure!(tape.first_tick >= bounds[1] && tape.donations == donations, "ordered tape differs from the quoted sequence");

    let owner = node.owner(wallet.key);
    let receipt = receipt_script(identity, &custody[0], programs.swap.script(&[]).code_hash());
    let data = programs.swap.data("SwapReceipt", &pair_receipt_fields(identity, script_hash(&owner), orders[0], donations))?;
    let mut outputs = pool_cells(programs, pool, plan.successor)?;
    outputs.push(cell(owner.clone(), Some(receipt), data));
    for (asset, quantity) in closing.into_iter().enumerate() {
        let payout = if quantity == 0 {
            cell(owner.clone(), None, vec![])
        } else {
            token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, quantity)?
        };
        outputs.push(payout);
    }
    let expected = outputs.clone();
    outputs.push(cell(owner, None, vec![]));
    let inputs = [custody.as_slice(), funding.as_slice()].concat();
    let coordinates = [Arg::U64(0), Arg::U64(0)];
    let witness = SwapWitness {
        state_input: 0,
        state_output: 0,
        pool_entry: programs.pool.witness(&coordinates)?,
        receipt_entry: programs.swap.witness(&coordinates)?,
        range_entries: None,
        proof: &plan.proof,
    };
    let witnesses = swap_witnesses([witness], inputs.len(), outputs.len())
        .map_err(|error| anyhow::anyhow!("ordered witness layout: {error:?}"))?;
    let tx = node.build(&inputs, outputs, expected.len(), witnesses)?;
    let operations = ["donate", "swap", "donate", "swap", "donate"];
    let candidate = wallet_recipe::settle(node, programs, &operations, wallet_recipe::WalletFunding::SelfFunded, tx)?;
    let budget = CommitBudget { cycles: 5_000_000, transaction_bytes: 12_288, witness_bytes: 8_192 };
    let points = range_recipe::submit(
        node,
        programs,
        candidate.recipe,
        &candidate.reference,
        "concentrated-same-pool-swaps-and-donations",
        budget,
    )?;
    for (point, output) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == output, "committed ordered swap Cells differ from the quote");
    }
    let reconstructed = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(
        reconstructed.state == points[0]
            && reconstructed.balances == plan.successor
            && reconstructed.index.initialized().eq(plan.index.initialized()),
        "confirmed replay recovered a different ordered successor"
    );
    Ok((
        json!({"pool":prefixed(&identity),"amounts":amounts,"opening_wallet":opening,"closing_wallet":closing,"donations":donations,
        "pool_out_point":prefixed(points[0].as_slice()),"intermediate_tick":tape.first_tick,
        "intermediate_credit_a":first.output,"second_input_a":second.gross_input,
        "revision":reconstructed.balances.revision,"replayed_root":prefixed(&reconstructed.balances.root)}),
        points,
    ))
}
