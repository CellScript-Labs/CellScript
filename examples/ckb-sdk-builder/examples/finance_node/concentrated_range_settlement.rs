use super::*;
use crate::concentrated_range_settlement::{
    funding_receipt_fields, prepare_range_swap, range_receipt_fields, RangeSwapExecution, RangeSwapPlan,
};
use crate::concentrated_settlement::{receipt_script, swap_witnesses, RangeSwapWitness, SwapWitness, STEPS};

pub(super) struct RangeSettlementOutputs {
    pub(super) pool_and_reserves: [packed::OutPoint; 3],
    pub(super) wallet: [packed::OutPoint; 2],
}

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    wallet: &mut Wallet,
    live: &LivePosition,
    custody: [packed::OutPoint; 3],
    funding_a: packed::OutPoint,
) -> Result<(Value, RangeSettlementOutputs)> {
    let mut custody = [custody[0].clone(), custody[1].clone(), custody[2].clone(), live.cells[3].clone()];
    let mut position = PositionFunding { opening: live.position, account: live.account };
    let owner = node.owner(wallet.key);
    let owner_hash = script_hash(&owner);
    let pool_hash = script_hash(&pool.identity);
    let mut cases = Vec::new();
    let mut final_outputs = None;
    for withdraw in [false, true] {
        let observed = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
        ensure!(observed.state == custody[0], "range settlement has a stale pool input");
        let opening = [if withdraw { 0 } else { value(node, &funding_a)? }, 0];
        let funding = [if withdraw { wallet.funding()? } else { funding_a.clone() }, wallet.funding()?];
        let target_tick = position.opening.boundaries[usize::from(withdraw)];
        let price_limit = range::price_at_tick(target_tick).context("range reinvestment price limit")?;
        let plan = RangeSwapPlan {
            position,
            owner: owner_hash,
            opening_wallet: opening,
            withdraw: if withdraw { position.opening.liquidity / 4 } else { 0 },
            swap: Request {
                amount: Amount::ExactOutput { output: if withdraw { 3 } else { 4 }, maximum_input: 10 },
                direction: if withdraw { Direction::BToA } else { Direction::AToB },
                price_limit,
                fee_bps: pool.key.fee,
                step_limit: STEPS,
            },
            deposit: 256,
        };
        let execution =
            prepare_range_swap(pool_hash, pool.key.spacing, observed.balances, observed.index, plan).with_context(|| {
                format!("quote ordered range settlement at tick {} with withdrawal {}", observed.balances.tick, plan.withdraw)
            })?;
        if withdraw {
            let released = execution.withdrawal.as_ref().context("no withdrawn principal")?;
            ensure!(released.principal[1] >= u128::from(execution.swap_amounts[0]), "withdrawal must fund the swap");
        } else {
            ensure!(execution.deposit.principal[1] > 0, "the deposit must use B acquired by the swap");
        }
        let closing = execution.deposit.balances;
        position = execution.deposit.position;
        let label = if withdraw { "concentrated-withdraw-swap-reinvest" } else { "concentrated-swap-reinvest" };
        let spend = RangeSpend { custody: &custody, funding, script: &live.script, plan, execution: &execution };
        let (points, wallet_index) = commit(
            node,
            programs,
            pool,
            wallet,
            spend,
            label,
            CommitBudget { cycles: 5_000_000, transaction_bytes: 12_288, witness_bytes: 8_192 },
        )?;
        let restored = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
        ensure!(
            restored.state == points[0]
                && restored.balances == closing
                && restored.index.initialized().eq(execution.index.initialized()),
            "confirmed range settlement replay disagrees with the quote"
        );
        custody = [&points[0], &points[1], &points[2], &points[3]].map(Clone::clone);
        cases.push(json!({"case":label,"opening_wallet":opening,"closing_wallet":execution.closing_wallet,
            "amounts":execution.swap_amounts,"withdrawn_liquidity":plan.withdraw,"added_liquidity":plan.deposit,
            "pool_out_point":prefixed(points[0].as_slice()),"position_out_point":prefixed(points[3].as_slice()),
            "tick_root":prefixed(&closing.root),"revision":closing.revision}));
        final_outputs = Some(RangeSettlementOutputs {
            pool_and_reserves: std::array::from_fn(|index| points[index].clone()),
            wallet: std::array::from_fn(|index| points[wallet_index + index].clone()),
        });
    }
    Ok((json!(cases), final_outputs.context("no ordered range outputs")?))
}

pub(super) struct RangeSpend<'a> {
    pub custody: &'a [packed::OutPoint; 4],
    pub funding: [packed::OutPoint; 2],
    pub script: &'a packed::Script,
    pub plan: RangeSwapPlan,
    pub execution: &'a RangeSwapExecution,
}

pub(super) fn commit(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    wallet: &mut Wallet,
    spend: RangeSpend<'_>,
    label: &str,
    budget: CommitBudget,
) -> Result<(Vec<packed::OutPoint>, usize)> {
    let RangeSpend { custody, funding, script, plan, execution } = spend;
    let owner = node.owner(wallet.key);
    let owner_hash = script_hash(&owner);
    let pool_hash = script_hash(&pool.identity);
    let deployment = programs.settlement();
    let swap_code = programs.swap.script(&[]).code_hash();
    let closing = execution.deposit.balances;
    let mut outputs = pool_cells(programs, pool, closing)?;
    let position = execution.deposit.position;
    outputs.push(cell(
        owner.clone(),
        Some(script.clone()),
        programs.position.data("PositionState", &position.opening.fields_with_fees(position.account))?,
    ));
    let receipt = |code| Some(receipt_script(pool_hash, &custody[0], code));
    outputs.push(cell(
        owner.clone(),
        receipt(swap_code.clone()),
        programs.swap.data(
            "RangeSwapReceipt",
            &range_receipt_fields(pool_hash, owner_hash, plan.swap, deployment.funding, swap_code.unpack()),
        )?,
    ));
    if let Some(funding) = &programs.funding {
        outputs.push(cell(
            owner.clone(),
            receipt(funding.script(&[]).code_hash()),
            funding.data("RangeFundingReceipt", &funding_receipt_fields(pool_hash, owner_hash, deployment.base))?,
        ));
    }
    let wallet_index = outputs.len();
    for (asset, quantity) in execution.closing_wallet.into_iter().enumerate() {
        outputs.push(if quantity == 0 {
            cell(owner.clone(), None, vec![])
        } else {
            token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, quantity)?
        });
    }
    let expected = outputs.clone();
    outputs.push(cell(owner.clone(), None, vec![]));
    let inputs = custody.iter().cloned().chain(funding).chain([wallet.funding()?]).collect::<Vec<_>>();
    let tape = execution.tape(plan);
    let witnesses = |[state_input, state_output]: [usize; 2], inputs, outputs| {
        let coordinates = [Arg::U64(state_input.try_into()?), Arg::U64(state_output.try_into()?)];
        let witness = SwapWitness {
            state_input,
            state_output,
            pool_entry: programs.pool.witness(&coordinates)?,
            receipt_entry: programs.swap.witness(&coordinates)?,
            range_entries: Some(RangeSwapWitness {
                position: programs.position.witness(&coordinates)?,
                funding: programs.funding.as_ref().map(|program| program.witness(&coordinates)).transpose()?,
            }),
            proof: &tape,
        };
        swap_witnesses([witness], inputs, outputs).map_err(|error| anyhow::anyhow!("range witness layout: {error:?}"))
    };
    let candidate = range_recipe::mixed_settlement(
        node,
        programs,
        wallet.key,
        execution.withdrawal.is_some(),
        &inputs,
        &expected,
        |layout, inputs, outputs| witnesses(range_recipe::pool_coordinates(layout)?, inputs, outputs),
    )?;
    let planned_wallet = range_recipe::wallet_output(&candidate.layout)?;
    ensure!(planned_wallet == wallet_index, "range Recipe moved the wallet outputs");
    let reference_witnesses = witnesses([0, 0], inputs.len(), outputs.len())?;
    let reference = node.build(&inputs, outputs, expected.len(), reference_witnesses)?;
    let points = range_recipe::submit(node, programs, candidate, &reference, label, budget)?;
    for (point, expected) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == expected, "committed range settlement output differs from the quote");
    }
    Ok((points, planned_wallet))
}
