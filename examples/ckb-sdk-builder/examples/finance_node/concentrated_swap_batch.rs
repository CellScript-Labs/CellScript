use super::*;
use crate::concentrated_settlement::{
    prepare_swap, receipt_fields, receipt_script, swap_witnesses, SwapExecution, SwapWitness, STEPS,
};

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    [wallet, second_owner, fee_payer]: [&mut Wallet; 3],
    [(first, first_live), (second, second_live)]: [(&Pool, &LivePosition); 2],
) -> Result<Value> {
    ensure!(
        first.identity != second.identity && first.key.assets == second.key.assets,
        "batch requires distinct pools for the same assets"
    );
    let upward = Request {
        direction: Direction::BToA,
        amount: Amount::ExactInput { gross: 100, minimum_output: 1 },
        price_limit: range::price_at_tick(first_live.position.boundaries[1] + 1).context("first batch price limit")?,
        fee_bps: first.key.fee,
        step_limit: STEPS,
    };
    let downward = Request {
        direction: Direction::AToB,
        amount: Amount::ExactOutput { output: 3, maximum_input: 20 },
        price_limit: range::price_at_tick(second_live.balances.tick - 20).context("second batch price limit")?,
        fee_bps: second.key.fee,
        step_limit: STEPS,
    };
    let (first_plan, first_quote) = quote(first, first_live, upward)?;
    let (second_plan, second_quote) = quote(second, second_live, downward)?;
    ensure!(!first_plan.crossings.is_empty(), "first batch operation should cross the live upper tick");

    let funding = &second_live.funding_cells;
    let opening = [value(node, &funding[0])?, value(node, &funding[1])?];
    let closing = [
        opening[0].checked_sub(u128::from(second_quote[0])).context("batch A funding")? + u128::from(first_quote[1]),
        opening[1].checked_sub(u128::from(first_quote[0])).context("batch B funding")? + u128::from(second_quote[1]),
    ];

    let owner = node.owner(wallet.key);
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut witness_legs = Vec::new();
    for ((pool, live, request, plan), asset) in
        [(first, first_live, upward, &first_plan), (second, second_live, downward, &second_plan)].into_iter().zip([1, 0])
    {
        let state_input = inputs.len();
        let state_output = outputs.len();
        inputs.extend_from_slice(&live.cells[..3]);
        inputs.push(funding[asset].clone());
        outputs.extend(pool_cells(programs, pool, plan.successor)?);
        let identity = script_hash(&pool.identity);
        let receipt = receipt_script(identity, &live.cells[0], programs.swap.script(&[]).code_hash());
        let data = programs.swap.data("SwapReceipt", &receipt_fields(identity, script_hash(&owner), request))?;
        outputs.push(cell(owner.clone(), Some(receipt), data));
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[1 - asset], wallet.key, u128::from(plan.output))?);
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, opening[asset] - u128::from(plan.input))?);
        let coordinates = [Arg::U64(state_input as u64), Arg::U64(state_output as u64)];
        witness_legs.push(SwapWitness {
            state_input,
            state_output,
            pool_entry: programs.pool.witness(&coordinates)?,
            receipt_entry: programs.swap.witness(&coordinates)?,
            range_entries: None,
            proof: &plan.proof,
        });
    }
    let expected = outputs.clone();
    inputs.push(wallet.funding()?);
    outputs.push(cell(owner, None, vec![]));
    let witnesses = swap_witnesses(witness_legs, inputs.len(), outputs.len())
        .map_err(|error| anyhow::anyhow!("concentrated batch witness layout: {error:?}"))?;
    let tx = node.build(&inputs, outputs, expected.len(), witnesses)?;
    let candidate = wallet_recipe::settle_two_pools(node, programs, tx)?;
    let budget = CommitBudget { cycles: 5_000_000, transaction_bytes: 12_288, witness_bytes: 6_144 };
    let points = range_recipe::submit(
        node,
        programs,
        candidate.recipe,
        &candidate.reference,
        "concentrated-same-wallet-two-pool-batch",
        budget,
    )?;
    for (point, output) in points.iter().zip(&expected) {
        ensure!(node.refresh(point)? == *output, "committed batch Cell differs from its quote");
    }
    let actual = [value(node, &points[4])? + value(node, &points[11])?, value(node, &points[5])? + value(node, &points[10])?];
    ensure!(actual == closing, "committed batch differs from the independent closing balances");
    let adjacent = swap_transcript::fund_adjacent_range(
        node,
        programs,
        second,
        wallet,
        [&points[6], &points[7], &points[8], &points[11], &points[5], &points[12]].map(Clone::clone),
        second_live.position.boundaries[1],
        "concentrated-fund-adjacent-range-for-donations",
    )?;
    let (same_pool, same_pool_cells) = swap_transcript::run(
        node,
        programs,
        second,
        wallet,
        [&adjacent[0], &adjacent[1], &adjacent[2]].map(Clone::clone),
        [adjacent[6].clone(), adjacent[5].clone()],
        second_live.position.boundaries,
    )?;
    let (range_settlements, final_outputs) = range_settlement::run(
        node,
        programs,
        second,
        wallet,
        second_live,
        [&same_pool_cells[0], &same_pool_cells[1], &same_pool_cells[2]].map(Clone::clone),
        same_pool_cells[4].clone(),
    )?;
    let separate_wallets = two_owner::run(node, programs, second, [wallet, second_owner, fee_payer], &final_outputs)?;
    Ok(json!({"pools":[prefixed(&script_hash(&first.identity)),prefixed(&script_hash(&second.identity))],
        "amounts":[first_quote,second_quote],"wallet_before":opening,"wallet_after":closing,
        "pool_out_points":[prefixed(points[0].as_slice()),prefixed(points[6].as_slice())],
        "crossings":[first_plan.crossings,second_plan.crossings],"same_pool":same_pool,"range_settlements":range_settlements,"separate_wallets":separate_wallets}))
}

fn quote(pool: &Pool, live: &LivePosition, request: Request) -> Result<(SwapExecution, [u64; 2])> {
    let identity = script_hash(&pool.identity);
    let prior = live.balances;
    let ticks = TickIndex::reconstruct(identity, prior.root, live.position.boundaries.into_iter().zip(live.ticks))
        .map_err(|error| anyhow::anyhow!("concentrated batch predecessor root: {error:?}"))?;
    let snapshot = Snapshot {
        price: prior.price,
        liquidity: prior.liquidity,
        principal: prior.principal,
        fee_inventory: prior.position_fees,
        growth: prior.growth,
    };
    let estimate = range::quote_swap(snapshot, ticks.swap_ticks(), request).context("independent concentrated batch quote")?;
    let plan = prepare_swap(identity, prior, ticks, request).context("authenticated concentrated batch quote")?;
    let amounts = [estimate.gross_input, estimate.output];
    ensure!([plan.input, plan.output] == amounts, "concentrated batch quote disagrees with its settlement proof");
    Ok((plan, amounts))
}
