use super::*;
use crate::native_pool::{wallet_output, wallet_principal, Pool as NativePool};
use native_claims::{fund_payment_storage, measured, set_capacity, NativeVault};
use quote::{Direction, PoolState, SwapQuote};

const CKB: u128 = 100_000_000;

pub(super) struct Swap<'a> {
    pub(super) input: SwapAmount,
    pub(super) quote: SwapQuote,
    pub(super) label: &'a str,
}

pub(super) struct Settlement {
    pub(super) ticket: packed::OutPoint,
    pub(super) payout: packed::OutPoint,
}

fn swap_plan(mut state: PoolState) -> Result<Vec<Swap<'static>>> {
    let operations = [
        (Direction::AForB, SwapAmount::ExactInput { gross: 20 * CKB, minimum_output: 1 }, "native-pool-native-claim-exact-input"),
        (Direction::BForA, SwapAmount::ExactInput { gross: 8_000, minimum_output: 1 }, "native-pool-token-claim-exact-input"),
        (Direction::AForB, SwapAmount::ExactOutput { output: 5_000, maximum_input: 8 * CKB }, "native-pool-native-claim-exact-output"),
        (
            Direction::BForA,
            SwapAmount::ExactOutput { output: 10 * CKB, maximum_input: 20_000 },
            "native-pool-token-claim-exact-output",
        ),
    ];
    let mut plan = Vec::new();
    for (direction, input, label) in operations {
        let quote = match input {
            SwapAmount::ExactInput { gross, minimum_output } => quote::swap_exact_in(state, direction, gross, minimum_output),
            SwapAmount::ExactOutput { output, maximum_input } => quote::swap_exact_out(state, direction, output, maximum_input),
        }?;
        state = quote.next;
        plan.push(Swap { input, quote, label });
    }
    Ok(plan)
}

pub(super) fn native_sale(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut NativePool,
    holder: &mut Wallet,
    vault: &mut NativeVault,
    claim: &packed::OutPoint,
    swap: &Swap<'_>,
) -> Result<Settlement> {
    let quote = swap.quote;
    let sold = u64::try_from(quote.amount_in)?;
    let next = vault.supply.checked_sub(sold).context("native vault principal")?;
    let amount = value(node, claim)?.checked_sub(quote.amount_in).context("native claim balance")?;
    let capacity = measured(&node.refresh(claim)?)?.total;
    let mut change =
        if amount == 0 { cell(node.owner(holder.key), None, vec![]) } else { vault.ticket(node, programs, holder.key, amount)? };
    set_capacity(&mut change, capacity);
    let released = [
        vault.state(programs, next, vault.revision + 1)?,
        token_cell(&programs.pool.asset, node, &pool.cells.token, holder.key, quote.amount_out)?,
        change,
    ];
    let revision = pool.revision + 1;
    let successor = pool.outputs(&programs.pool, quote.next, revision)?;
    let points = claim_pool::complete(
        node,
        programs,
        &[Leg {
            operation: ClaimOperation::SwapFunding(Backing::Native),
            inputs: &[vault.point.clone(), claim.clone()],
            outputs: &released,
        }],
        claim_pool::PoolCells { controller: &pool.cells.controller, inputs: &pool.points, outputs: &successor },
        claim_pool::Mode::Swap { direction: quote.direction, amount: swap.input },
        claim_pool::Funding { owner: holder.key, inputs: &[holder.funding()?] },
        swap.label,
    )?;
    vault.continue_at(node, &points[0], next)?;
    ensure!(value(node, &points[1])? == quote.amount_out, "token purchase amount differs");
    ensure!(measured(&node.refresh(&points[2])?)?.total == capacity, "native claim capacity differs");
    pool.observe(node, &points[3..], quote.next, revision)?;
    Ok(Settlement { ticket: points[2].clone(), payout: points[1].clone() })
}

pub(super) fn token_sale(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut NativePool,
    holder: &mut Wallet,
    vault: &mut Position,
    claim: &packed::OutPoint,
    swap: &Swap<'_>,
) -> Result<Settlement> {
    let quote = swap.quote;
    let payout = wallet_output(node, holder.key, quote.amount_out)?;
    let storage = fund_payment_storage(node, holder, measured(&payout)?.occupied)?;
    let [state, reserve, refund] = vault.debit_claim(node, programs, holder.key, claim, quote.amount_in)?;
    let revision = pool.revision + 1;
    let successor = pool.outputs(&programs.pool, quote.next, revision)?;
    let points = claim_pool::complete(
        node,
        programs,
        &[Leg {
            operation: ClaimOperation::SwapFunding(Backing::Token),
            inputs: &[vault.points[0].clone(), vault.points[1].clone(), claim.clone()],
            outputs: &[state, reserve, payout, refund],
        }],
        claim_pool::PoolCells { controller: &pool.cells.controller, inputs: &pool.points, outputs: &successor },
        claim_pool::Mode::Swap { direction: quote.direction, amount: swap.input },
        claim_pool::Funding { owner: holder.key, inputs: &[storage, holder.funding()?] },
        swap.label,
    )?;
    vault.continue_at(&points, vault.supply - quote.amount_in);
    observe_vault(node, vault)?;
    ensure!(wallet_principal(node, &points[2])? == quote.amount_out, "native purchase amount differs");
    pool.observe(node, &points[4..], quote.next, revision)?;
    Ok(Settlement { ticket: points[3].clone(), payout: points[2].clone() })
}

pub(crate) fn run(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut NativePool,
    holder: &mut Wallet,
    [native_funding, token_funding]: [packed::OutPoint; 2],
) -> Result<()> {
    let plan = swap_plan(pool.state)?;
    let starting_lp = pool.state.total_lp;
    let [native_debit, token_debit] = [Direction::AForB, Direction::BForA]
        .map(|direction| plan.iter().filter(|swap| swap.quote.direction == direction).map(|swap| swap.quote.amount_in).sum::<u128>());
    let (mut native, mut native_ticket) = native_claims::issue(node, programs, holder, native_funding, u64::try_from(native_debit)?)?;
    let (mut token, funding) = open(node, programs, pool.cells.token.clone(), holder, token_funding)?;
    let mut token_ticket = deposit(node, programs, &mut token, holder, funding, token_debit)?[2].clone();
    for swap in &plan {
        if swap.quote.direction == Direction::AForB {
            native_ticket = native_sale(node, programs, pool, holder, &mut native, &native_ticket, swap)?.ticket;
        } else {
            token_ticket = token_sale(node, programs, pool, holder, &mut token, &token_ticket, swap)?.ticket;
        }
    }
    ensure!(native.supply == 0 && token.supply == 0 && pool.state.total_lp == starting_lp, "native claim settlement supply differs");
    for ticket in [native_ticket, token_ticket] {
        let (cell, data) = node.refresh(&ticket)?;
        ensure!(cell.type_().is_none() && cell.lock() == node.owner(holder.key) && data.is_empty(), "claim refund differs");
    }
    node.records.push(json!({"case":"native-pool-claim-custody-reconciliation","status":"matched",
        "native_debit_shannons":native_debit,"token_debit":token_debit,"native_claim_supply":native.supply,
        "token_claim_supply":token.supply,"native_reserve":pool.state.reserve_a,"token_reserve":pool.state.reserve_b,
        "lp_supply":pool.state.total_lp}));
    Ok(())
}
