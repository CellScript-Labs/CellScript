use super::*;
use crate::concentrated_settlement::{prepare_swap, receipt_fields, receipt_script, swap_witnesses, STEPS};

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
    let hash = script_hash(&pool.identity);
    let index = TickIndex::reconstruct(hash, live.balances.root, live.position.boundaries.into_iter().zip(live.ticks))
        .map_err(|error| anyhow::anyhow!("swap predecessor root: {error:?}"))?;
    let plan = prepare_swap(hash, live.balances, index, request).with_context(|| format!("{label} swap quote"))?;
    ensure!(plan.crossings == [live.position.boundaries[1]], "{label} did not cross the live upper tick");
    let source_asset = usize::from(request.direction == Direction::BToA);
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
    let mut inputs = live.cells[..3].to_vec();
    inputs.extend([wallet_input.clone(), wallet.funding()?]);
    let coordinates = [Arg::U64(0), Arg::U64(0)];
    let witnesses = swap_witnesses(
        programs.pool.witness(&coordinates)?,
        programs.swap.witness(&coordinates)?,
        &plan.proof,
        inputs.len(),
        outputs.len(),
    );
    let tx = node.build(&inputs, outputs, expected.len(), witnesses)?;
    let (signed, admission) = submit_with_limits(node, programs, &tx, 7500, 4608)?;
    let points = node.complete_submitted(&signed, label, admission)?;
    for (point, output) in points.iter().zip(&expected) {
        ensure!(node.refresh(point)? == *output, "{label} committed a different Cell than the SDK built");
    }
    live.cells[..3].clone_from_slice(&points[..3]);
    live.funding_cells[source_asset] = points[5].clone();
    live.balances = plan.successor;
    for (current, bound) in live.ticks.iter_mut().zip(live.position.boundaries) {
        *current = plan.index.boundary(bound, true).map_err(|error| anyhow::anyhow!("committed swap tick: {error:?}"))?.pivot.tick;
    }
    let receipt_capacity = expected[3].0.capacity();
    let mut refund = cell(owner, None, vec![]);
    refund.0 = refund.0.as_builder().capacity(receipt_capacity).build();
    let refund_point = wallet_action(node, &programs.swap, wallet, points[3].clone(), refund, &format!("{label}-refund"))?;
    Ok(json!({"case":label, "pay_in":plan.input, "receive":plan.output, "crossings":plan.crossings,
        "tick":live.balances.tick, "active_liquidity":live.balances.liquidity,
        "proof_bytes":plan.proof.len(), "tick_root":prefixed(&live.balances.root),
        "receipt_capacity_refund":prefixed(refund_point.as_slice())}))
}
