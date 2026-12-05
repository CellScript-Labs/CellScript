use super::*;
use crate::concentrated_settlement::{
    pair_receipt_fields, prepare_swap_pair, receipt_script, swap_witnesses, PairProof, SwapWitness, STEPS,
};

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    wallet: &Wallet,
    custody: [packed::OutPoint; 3],
    funding: [packed::OutPoint; 2],
    bounds: [u64; 2],
) -> Result<Value> {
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
    let mut ticks = observed.index.swap_ticks().to_vec();
    let before = Snapshot {
        price: initial.price,
        liquidity: initial.liquidity,
        principal: initial.principal,
        fee_inventory: initial.position_fees,
        growth: initial.growth,
    };
    let first = range::quote_swap(before, &ticks, orders[0]).context("independent first order quote")?;
    for crossed in &first.crossings {
        let tick = ticks.iter_mut().find(|tick| tick.index == crossed.index).context("crossed tick missing from observed index")?;
        *tick = *crossed;
    }
    let second = range::quote_swap(first.state, &ticks, orders[1]).context("independent second order quote")?;
    ensure!(!first.crossings.is_empty() && !second.crossings.is_empty(), "both node orders must cross a tick");
    ensure!(second.gross_input != 0 && second.gross_input <= first.output, "second order must use first order credit");
    let amounts = [[first.gross_input, first.output], [second.gross_input, second.output]];
    let closing = [
        u128::from(first.output - second.gross_input),
        opening[1].checked_sub(u128::from(first.gross_input)).context("first order funding")? + u128::from(second.output),
    ];
    let plan = prepare_swap_pair(identity, initial, observed.index, opening, orders).context("same-pool transaction proof")?;
    ensure!(plan.amounts == amounts && plan.closing == closing, "ordered proof differs from the independent quotes");
    let tape = PairProof::parse(&plan.proof, pool.key.fee).context("ordered tape layout")?;
    ensure!(tape.first_tick == bounds[1], "first order ended at a different tick");

    let owner = node.owner(wallet.key);
    let receipt = receipt_script(identity, &custody[0], programs.swap.script(&[]).code_hash());
    let data = programs.swap.data("SwapReceipt", &pair_receipt_fields(identity, script_hash(&owner), orders[0]))?;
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
        proof: &plan.proof,
    };
    let witnesses = swap_witnesses([witness], inputs.len(), outputs.len())
        .map_err(|error| anyhow::anyhow!("ordered witness layout: {error:?}"))?;
    let tx = node.build(&inputs, outputs, expected.len(), witnesses)?;
    let (signed, admission) = submit_with_limits(node, programs, &tx, 12_288, 8_192)?;
    let points = node.complete_submitted(&signed, "concentrated-same-pool-two-orders", admission)?;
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
    Ok(json!({"pool":prefixed(&identity),"amounts":amounts,"opening_wallet":opening,"closing_wallet":closing,
        "pool_out_point":prefixed(points[0].as_slice()),"intermediate_tick":tape.first_tick,
        "intermediate_credit_a":first.output,"second_input_a":second.gross_input,
        "revision":reconstructed.balances.revision,"replayed_root":prefixed(&reconstructed.balances.root)}))
}
