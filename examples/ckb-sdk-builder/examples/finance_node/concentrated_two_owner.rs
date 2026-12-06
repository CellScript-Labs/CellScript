use super::range_settlement::RangeSettlementOutputs;
use super::*;
use crate::concentrated_settlement::{
    prepare_two_owner_swaps, receipt_script, swap_witnesses, two_owner_receipt_fields, SwapWitness, STEPS,
};

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    [first, second, sponsor]: [&mut Wallet; 3],
    final_outputs: &RangeSettlementOutputs,
) -> Result<Value> {
    let [state, reserve_a, reserve_b] = &final_outputs.pool_and_reserves;
    let [won_a, won_b] = &final_outputs.wallet;
    let [first_lock, second_lock, sponsor_lock] = [first.key, second.key, sponsor.key].map(|key| node.owner(key));
    let transfer = node.build(
        &[won_a.clone(), first.funding()?],
        vec![
            token_cell(&programs.asset, node, &pool.key.assets[0], second.key, value(node, won_a)?)?,
            cell(second_lock.clone(), None, vec![]),
            cell(sponsor_lock.clone(), None, vec![]),
            cell(first_lock.clone(), None, vec![]),
        ],
        3,
        vec![],
    )?;
    let funding = node.commit(&node.sign(&transfer)?, "concentrated-fund-second-wallet")?;
    let opening = [[0, value(node, won_b)?], [value(node, &funding[0])?, 0]];
    let observed = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(observed.state == *state, "two-wallet batch has a stale predecessor");
    let pool_hash = script_hash(&pool.identity);
    let request = |direction, output, maximum_input, tick| -> Result<Request> {
        Ok(Request {
            direction,
            amount: Amount::ExactOutput { output, maximum_input },
            price_limit: range::price_at_tick(tick).context("two-wallet limit tick")?,
            fee_bps: pool.key.fee,
            step_limit: STEPS,
        })
    };
    let orders = [request(Direction::BToA, 3, 8, 4216)?, request(Direction::AToB, 1, 4, 4096)?];
    let plan = prepare_two_owner_swaps(pool_hash, observed.balances, observed.index, opening, orders)
        .context("two independent wallet orders")?;
    let closing = [plan.first_closing.context("missing first wallet settlement")?, plan.closing];
    let mut outputs = pool_cells(programs, pool, plan.successor)?;
    outputs.push(cell(
        first_lock.clone(),
        Some(receipt_script(pool_hash, state, programs.swap.script(&[]).code_hash())),
        programs.swap.data("SwapReceipt", &two_owner_receipt_fields(pool_hash, script_hash(&first_lock), orders[0]))?,
    ));
    for ((key, lock), balances) in [(first.key, first_lock), (second.key, second_lock)].into_iter().zip(closing) {
        for (asset, amount) in balances.into_iter().enumerate() {
            outputs.push(if amount == 0 {
                cell(lock.clone(), None, vec![])
            } else {
                token_cell(&programs.asset, node, &pool.key.assets[asset], key, amount)?
            });
        }
    }
    let expected = outputs.clone();
    outputs.push(cell(sponsor_lock, None, vec![]));
    let inputs = [state, reserve_a, reserve_b, &funding[3], won_b, &funding[0], &funding[1], &funding[2]].map(Clone::clone);
    let coordinates = [Arg::U64(0), Arg::U64(0)];
    let witness = SwapWitness {
        state_input: 0,
        state_output: 0,
        pool_entry: programs.pool.witness(&coordinates)?,
        receipt_entry: programs.swap.witness(&coordinates)?,
        range_entries: None,
        proof: &plan.proof,
    };
    let witnesses =
        swap_witnesses([witness], inputs.len(), outputs.len()).map_err(|error| anyhow::anyhow!("two-wallet witnesses: {error:?}"))?;
    let tx = node.build(&inputs, outputs, expected.len(), witnesses)?;
    let budget = CommitBudget { cycles: 9_000_000, transaction_bytes: 12_288, witness_bytes: 8192 };
    let (signed, admission) = submit_with_budget(node, programs, &tx, budget)?;
    let points = node.complete_submitted(&signed, "concentrated-two-independent-wallets", admission)?;
    for (point, expected) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == expected, "committed wallet or pool output differs from the two-owner quote");
    }
    let replayed = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(
        replayed.state == points[0]
            && replayed.balances == plan.successor
            && replayed.index.initialized().eq(plan.index.initialized()),
        "confirmed two-owner state differs from its replay"
    );
    Ok(json!({"opening_wallets":opening,"closing_wallets":closing,"orders":plan.amounts,
        "pool_out_point":prefixed(points[0].as_slice()),"revision":replayed.balances.revision,"tick_root":prefixed(&replayed.balances.root)}))
}
