use super::range_settlement::RangeSettlementOutputs;
use super::*;
use crate::concentrated_settlement::{
    delegated_pair_receipt_fields, forfeiture_receipt_fields, prepare_delegated_pair, prepare_forfeiture_pair,
    prepare_two_owner_swaps, receipt_script, swap_witnesses, two_owner_receipt_fields, SwapWitness, FORFEIT_AMOUNTS_OFFSET,
    PAIR_HEADER_BYTES, STEPS,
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
    let delegated = programs.swap.entry == "verify_delegated";
    let forfeiture = (programs.swap.entry == "verify_forfeiture").then_some([2, 1]);
    let [first_lock, second_lock, sponsor_lock] = [first.key, second.key, sponsor.key].map(|key| node.owner(key));
    let mut funding_inputs = vec![first.funding()?];
    let second_asset = if delegated {
        cell(second_lock.clone(), None, vec![])
    } else {
        funding_inputs.insert(0, won_a.clone());
        token_cell(&programs.asset, node, &pool.key.assets[0], second.key, value(node, won_a)?)?
    };
    let transfer = node.build(
        &funding_inputs,
        vec![
            second_asset,
            cell(second_lock.clone(), None, vec![]),
            cell(sponsor_lock.clone(), None, vec![]),
            cell(first_lock.clone(), None, vec![]),
        ],
        3,
        vec![],
    )?;
    let funding = node.commit(&node.sign(&transfer)?, "concentrated-fund-second-wallet")?;
    let opening = [[0, value(node, won_b)?], [if delegated { 0 } else { value(node, &funding[0])? }, 0]];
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
    let payment = if delegated {
        let start = observed.balances;
        let snapshot = Snapshot {
            price: start.price,
            liquidity: start.liquidity,
            principal: start.principal,
            fee_inventory: start.position_fees,
            growth: start.growth,
        };
        let mut ticks = observed.index.swap_ticks().to_vec();
        let first = range::quote_swap(snapshot, &ticks, orders[0]).context("independent payer quote")?;
        for crossed in &first.crossings {
            *ticks.iter_mut().find(|tick| tick.index == crossed.index).context("payer tick missing")? = *crossed;
        }
        let second = range::quote_swap(first.state, &ticks, orders[1]).context("independent sponsored order quote")?;
        ensure!(second.gross_input > 0 && second.gross_input <= first.output, "payer proceeds cannot fund the sponsored order");
        Some(second.gross_input)
    } else {
        None
    };
    let plan = if let Some(payment) = payment {
        prepare_delegated_pair(pool_hash, observed.balances, observed.index, opening, orders, payment)
    } else if let Some(amounts) = forfeiture {
        prepare_forfeiture_pair(pool_hash, observed.balances, observed.index, opening, orders, amounts)
    } else {
        prepare_two_owner_swaps(pool_hash, observed.balances, observed.index, opening, orders)
    }
    .context("two independent wallet orders")?;
    let closing = [plan.first_closing.context("missing first wallet settlement")?, plan.closing];
    if let Some(payment) = payment {
        ensure!(
            plan.amounts[1][0] == payment
                && closing
                    == [
                        [u128::from(plan.amounts[0][1] - payment), opening[0][1] - u128::from(plan.amounts[0][0])],
                        [0, u128::from(plan.amounts[1][1])]
                    ],
            "ordered settlement debits a different owner or an unrelated asset"
        );
    }
    let mut outputs = pool_cells(programs, pool, plan.successor)?;
    let receipt_fields = if delegated {
        delegated_pair_receipt_fields(pool_hash, script_hash(&first_lock), orders[0])
    } else if forfeiture.is_some() {
        forfeiture_receipt_fields(pool_hash, script_hash(&first_lock), orders[0])
    } else {
        two_owner_receipt_fields(pool_hash, script_hash(&first_lock), orders[0])
    };
    outputs.push(cell(
        first_lock.clone(),
        Some(receipt_script(pool_hash, state, programs.swap.script(&[]).code_hash())),
        programs.swap.data("SwapReceipt", &receipt_fields)?,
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
    let witnesses = |proof: &[u8]| -> Result<Vec<packed::WitnessArgs>> {
        let witness = SwapWitness {
            state_input: 0,
            state_output: 0,
            pool_entry: programs.pool.witness(&coordinates)?,
            receipt_entry: programs.swap.witness(&coordinates)?,
            range_entries: None,
            proof,
        };
        swap_witnesses([witness], inputs.len(), outputs.len()).map_err(|error| anyhow::anyhow!("two-wallet witnesses: {error:?}"))
    };
    if let Some(payment) = payment {
        let mut unpaid = plan.proof.clone();
        let offset = PAIR_HEADER_BYTES + 2 * size_of::<u128>();
        unpaid[offset..offset + 8].copy_from_slice(&(payment - 1).to_le_bytes());
        let wrong = node.build(&inputs, outputs.clone(), expected.len(), witnesses(&unpaid)?)?;
        node.reject(
            &wrong,
            &programs.swap,
            "concentrated-delegated-payment-rejects-unpaid-balance",
            cellscript::runtime_errors::CellScriptRuntimeError::AssertionFailed as i64,
        )?;
    }
    if forfeiture.is_some() {
        let mut excessive = plan.proof.clone();
        excessive[FORFEIT_AMOUNTS_OFFSET..FORFEIT_AMOUNTS_OFFSET + size_of::<u64>()]
            .copy_from_slice(&(plan.amounts[0][1] + 1).to_le_bytes());
        let wrong = node.build(&inputs, outputs.clone(), expected.len(), witnesses(&excessive)?)?;
        node.reject(
            &wrong,
            &programs.swap,
            "concentrated-forfeiture-rejects-excess-credit",
            cellscript::runtime_errors::CellScriptRuntimeError::AssertionFailed as i64,
        )?;
    }
    let witnesses = witnesses(&plan.proof)?;
    let tx = node.build(&inputs, outputs, expected.len(), witnesses)?;
    let budget = CommitBudget { cycles: 9_000_000, transaction_bytes: 12_288, witness_bytes: 8192 };
    let (name, operations) = if delegated {
        ("concentrated-two-wallets-with-delegated-payment", &["swap", "pay", "swap"][..])
    } else if forfeiture.is_some() {
        ("concentrated-two-wallets-with-credit-forfeiture", &["swap", "forfeit", "swap", "forfeit"][..])
    } else {
        ("concentrated-two-independent-wallets", &["swap", "swap"][..])
    };
    let candidate = wallet_recipe::settle(node, programs, operations, wallet_recipe::WalletFunding::Sponsored(2), tx)?;
    let points = range_recipe::submit(node, programs, candidate.recipe, &candidate.reference, name, budget)?;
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
    if delegated {
        node.refresh(won_a)?;
    }
    let mut report = json!({"opening_wallets":opening,"closing_wallets":closing,"orders":plan.amounts,
        "delegated_payment_a":payment,"pool_out_point":prefixed(points[0].as_slice()),
        "revision":replayed.balances.revision,"tick_root":prefixed(&replayed.balances.root)});
    if let Some(amounts) = forfeiture {
        report["forfeited_credit"] = json!(amounts);
    }
    Ok(report)
}
