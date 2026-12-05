//! Ordered quotes for withdrawal, swap and reinvestment against one pool.

use super::{
    concentrated_pool::{Digest, PoolBalances, PositionOpening},
    concentrated_positions::{quote_principal, FeeAccount, FundingChange, TickRange, MAX_AMOUNT},
    concentrated_settlement::{prepare_swap, reserves_fit, settle_balance},
    concentrated_swaps::{price_at_tick, Request},
    concentrated_tick_index::{RangeLiquidityChange, RangeLiquidityUpdate, TickIndex},
};

#[derive(Clone, Copy)]
pub struct PositionFunding {
    pub opening: PositionOpening,
    pub account: FeeAccount,
}

pub struct FundingExecution {
    pub position: PositionFunding,
    pub balances: PoolBalances,
    pub principal: [u128; 2],
    pub update: RangeLiquidityUpdate,
}

/// Quote one funding operation at the current logical pool state. The caller
/// assigns the revision that belongs to the final real Cell succession.
pub fn prepare_funding(
    spacing: u64,
    balances: PoolBalances,
    index: &TickIndex,
    position: PositionFunding,
    direction: FundingChange,
    amount: u64,
) -> Option<FundingExecution> {
    let opening = position.opening;
    if !index.matches(opening.pool, balances.root) || opening.liquidity > MAX_AMOUNT || !reserves_fit(balances) {
        return None;
    }
    let [lower, upper] = opening.boundaries;
    let range = TickRange::new(lower, upper, spacing)?;
    let adding = direction == FundingChange::Add;
    let liquidity = if adding { opening.liquidity.checked_add(amount)? } else { opening.liquidity.checked_sub(amount)? };
    if liquidity > MAX_AMOUNT {
        return None;
    }
    let update = index.range_liquidity_update(RangeLiquidityChange {
        range,
        current: balances.tick,
        amount,
        funding: direction,
        active_before: balances.liquidity,
        growth: balances.growth,
    })?;
    let before = [&update.lower, &update.upper].map(|boundary| boundary.before.tick);
    let after = [update.lower.after, update.upper.after];
    if before.iter().any(|tick| tick.gross < u128::from(opening.liquidity))
        || after.iter().any(|tick| tick.gross < u128::from(liquidity))
    {
        return None;
    }
    let [lower_tick, upper_tick] = if opening.liquidity == 0 { after } else { before };
    let inside = range.inside_growth(balances.tick, balances.growth, lower_tick.growth_outside, upper_tick.growth_outside)?;
    let account = if opening.liquidity == 0 {
        FeeAccount { checkpoint: inside, ..position.account }
    } else {
        position.account.accrue(opening.liquidity, inside, balances.growth)?
    };
    let principal =
        quote_principal([price_at_tick(lower)?, price_at_tick(upper)?], balances.price, amount, direction)?.map(u128::from);
    let [a, b] = [0, 1].map(|asset| {
        if adding {
            balances.principal[asset].checked_add(principal[asset])
        } else {
            balances.principal[asset].checked_sub(principal[asset])
        }
    });
    let balances = PoolBalances { principal: [a?, b?], liquidity: update.active_after, root: update.next_root, ..balances };
    reserves_fit(balances).then_some(FundingExecution {
        position: PositionFunding { opening: PositionOpening { liquidity, ..opening }, account },
        balances,
        principal,
        update,
    })
}

#[derive(Clone, Copy)]
pub struct RangeSwapPlan {
    pub position: PositionFunding,
    pub owner: Digest,
    pub opening_wallet: [u128; 2],
    pub withdraw: u64,
    pub swap: Request,
    pub deposit: u64,
}

pub struct RangeSwapExecution {
    pub withdrawal: Option<FundingExecution>,
    pub swapped: PoolBalances,
    pub swap_amounts: [u64; 2],
    pub swap_tape: Vec<u8>,
    pub deposit: FundingExecution,
    pub closing_wallet: [u128; 2],
    pub index: TickIndex,
}

/// Materialize both `swap -> deposit` and `withdraw -> swap -> deposit`
/// against the same pool and an existing position owned by the funding wallet.
pub fn prepare_range_swap(
    pool: Digest,
    spacing: u64,
    opening: PoolBalances,
    mut index: TickIndex,
    plan: RangeSwapPlan,
) -> Option<RangeSwapExecution> {
    if plan.position.opening.pool != pool
        || plan.position.opening.owner != plan.owner
        || plan.opening_wallet.iter().any(|&quantity| quantity > u128::from(MAX_AMOUNT))
        || plan.deposit == 0
        || !reserves_fit(opening)
    {
        return None;
    }
    let mut wallet = plan.opening_wallet;
    let mut before_swap = opening;
    let mut position = plan.position;
    let withdrawal = if plan.withdraw == 0 {
        None
    } else {
        let step = prepare_funding(spacing, before_swap, &index, position, FundingChange::Remove, plan.withdraw)?;
        before_swap = step.balances;
        position = step.position;
        index = index.apply_range_update(&step.update)?;
        for (quantity, paid) in wallet.iter_mut().zip(step.principal) {
            *quantity = quantity.checked_add(paid)?;
        }
        Some(step)
    };
    let swap = prepare_swap(pool, before_swap, index, plan.swap)?;
    wallet = settle_balance(wallet, plan.swap, &swap)?;
    let deposit = prepare_funding(spacing, swap.successor, &swap.index, position, FundingChange::Add, plan.deposit)?;
    for (quantity, funded) in wallet.iter_mut().zip(deposit.principal) {
        *quantity = quantity.checked_sub(funded)?;
        if *quantity > u128::from(MAX_AMOUNT) {
            return None;
        }
    }
    let index = swap.index.apply_range_update(&deposit.update)?;
    Some(RangeSwapExecution {
        withdrawal,
        swapped: swap.successor,
        swap_amounts: [swap.input, swap.output],
        swap_tape: swap.proof,
        deposit,
        closing_wallet: wallet,
        index,
    })
}
