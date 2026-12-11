//! Ordered quotes for withdrawal, swap and reinvestment against one pool.

use super::{
    concentrated_pool::{Digest, PoolBalances, PositionOpening},
    concentrated_positions::{quote_principal, FeeAccount, FundingChange, TickRange, MAX_AMOUNT},
    concentrated_settlement::{order_words, prepare_swap, request_from_order, reserves_fit, settle_balance, STEPS, STEP_BYTES},
    concentrated_swaps::{price_at_tick, Request},
    concentrated_tick_index::{RangeLiquidityChange, RangeLiquidityUpdate, TickIndex, FUNDING_PROOF_BYTES},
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

#[derive(Clone, Copy)]
pub struct InitialPositionOrder {
    pub tick: u64,
    pub boundaries: [u64; 2],
    pub liquidity: u64,
    pub maximum_principal: [u128; 2],
}

pub struct InitialPositionFunding {
    pub execution: FundingExecution,
    pub change: [u128; 2],
}

/// Quote initial provision from the all-empty logical state of the new pool.
/// The pool and owner are the complete Script hashes of the funded outputs.
pub fn prepare_initial_position(
    pool: Digest,
    owner: Digest,
    spacing: u64,
    available: [u128; 2],
    order: InitialPositionOrder,
) -> Option<InitialPositionFunding> {
    let balances = PoolBalances {
        price: price_at_tick(order.tick)?,
        tick: order.tick,
        liquidity: 0,
        root: [0; 32],
        principal: [0; 2],
        position_fees: [0; 2],
        protocol_fees: [0; 2],
        growth: [0; 2],
        surplus: [0; 2],
        revision: 0,
    };
    let position = PositionFunding {
        opening: PositionOpening { pool, owner, boundaries: order.boundaries, liquidity: 0 },
        account: FeeAccount::default(),
    };
    let index = TickIndex::reconstruct(pool, balances.root, []).ok()?;
    let execution = prepare_funding(spacing, balances, &index, position, FundingChange::Add, order.liquidity)?;
    if execution.principal.into_iter().zip(order.maximum_principal).any(|(actual, maximum)| actual > maximum) {
        return None;
    }
    let [a, b] = [0, 1].map(|side| available[side].checked_sub(execution.principal[side]));
    Some(InitialPositionFunding { execution, change: [a?, b?] })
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

pub fn range_receipt_fields(
    pool: Digest,
    owner: Digest,
    swap: Request,
    funding_base: Digest,
    swap_code: Digest,
) -> [(&'static str, Vec<u8>); 5] {
    [
        ("pool", pool.to_vec()),
        ("owner", owner.to_vec()),
        ("mode", (12 + order_words(swap).0).to_le_bytes().to_vec()),
        ("funding_base", funding_base.to_vec()),
        ("swap_code", swap_code.to_vec()),
    ]
}

pub fn funding_receipt_fields(pool: Digest, owner: Digest, deployment_base: Digest) -> [(&'static str, Vec<u8>); 4] {
    [
        ("pool", pool.to_vec()),
        ("owner", owner.to_vec()),
        ("mode", 16u64.to_le_bytes().to_vec()),
        ("deployment_base", deployment_base.to_vec()),
    ]
}

impl RangeSwapExecution {
    pub fn tape(&self, plan: RangeSwapPlan) -> Vec<u8> {
        encode_range_tape(
            plan.swap,
            plan.opening_wallet,
            plan.deposit,
            self.swapped,
            (plan.withdraw, self.withdrawal.as_ref()),
            &self.deposit,
            &self.swap_tape,
        )
    }
}

pub(super) fn encode_range_tape(
    swap: Request,
    proceeds: [u128; 2],
    added: u64,
    midpoint: PoolBalances,
    withdrawal: (u64, Option<&FundingExecution>),
    deposit: &FundingExecution,
    swaps: &[u8],
) -> Vec<u8> {
    let mut proof = Vec::new();
    let (_, specified, limit) = order_words(swap);
    proof.extend(specified.to_le_bytes());
    proof.extend(limit.to_le_bytes());
    proof.extend(swap.price_limit.to_le_bytes());
    proof.extend(proceeds.into_iter().flat_map(u128::to_le_bytes));
    proof.extend([withdrawal.0, added, midpoint.tick].into_iter().flat_map(u64::to_le_bytes));
    proof.extend(midpoint.price.to_le_bytes());
    proof.extend(u128::from(midpoint.liquidity).to_le_bytes());
    proof.extend(midpoint.root);
    proof.extend(midpoint.growth.into_iter().flat_map(u128::to_le_bytes));
    for record in withdrawal.1.into_iter().chain([deposit]) {
        append_funding_record(&mut proof, record);
    }
    proof.extend_from_slice(swaps);
    proof
}

pub(super) fn append_funding_record(proof: &mut Vec<u8>, record: &FundingExecution) {
    proof.extend(record.principal.into_iter().flat_map(u128::to_le_bytes));
    proof.extend(u128::from(record.balances.liquidity).to_le_bytes());
    proof.extend(record.balances.root);
    let fields = record.position.opening.fields_with_fees(record.position.account);
    for (_, bytes) in fields.into_iter().skip(4) {
        proof.extend(bytes);
    }
    proof.extend(record.update.position_funding_proof());
}

const RANGE_HEADER_BYTES: usize = 184;
const BALANCE_BYTES: usize = 96;
const PATH_OFFSET: usize = 80 + BALANCE_BYTES;
pub(super) const RANGE_RECORD_BYTES: usize = PATH_OFFSET + FUNDING_PROOF_BYTES;

pub struct RangeTape<'a> {
    pub request: Request,
    pub withdrawn: u64,
    pub added: u64,
    midpoint: &'a [u8],
    pub withdrawal: Option<&'a [u8]>,
    pub deposit: &'a [u8],
    pub swaps: &'a [u8],
}

impl<'a> RangeTape<'a> {
    pub fn parse(proof: &'a [u8], mode: u64, fee: u64) -> Option<Self> {
        let (header, records) = proof.split_at_checked(RANGE_HEADER_BYTES)?;
        let word = |offset| Some(u64::from_le_bytes(header.get(offset..offset + 8)?.try_into().ok()?));
        let price_limit = u128::from_le_bytes(header[16..32].try_into().ok()?);
        let direction_and_amount = match mode {
            12..=15 => mode - 12,
            20..=23 => mode - 20,
            _ => return None,
        };
        let request = request_from_order(direction_and_amount, word(0)?, word(8)?, price_limit, fee)?;
        let withdrawn = word(64)?;
        let added = word(72)?;
        if withdrawn > MAX_AMOUNT || (mode >= 20 && withdrawn != 0) || !(1..=MAX_AMOUNT).contains(&added) {
            return None;
        }
        let (withdrawal, records) = if withdrawn == 0 {
            (None, records)
        } else {
            let (withdrawal, records) = records.split_at_checked(RANGE_RECORD_BYTES)?;
            (Some(withdrawal), records)
        };
        let (deposit, swaps) = records.split_at_checked(RANGE_RECORD_BYTES)?;
        if swaps.is_empty() || swaps.len() > STEPS * STEP_BYTES || !swaps.len().is_multiple_of(STEP_BYTES) {
            return None;
        }
        Some(Self { request, withdrawn, added, midpoint: &header[80..], withdrawal, deposit, swaps })
    }

    pub fn matches_midpoint(&self, state: PoolBalances) -> bool {
        self.midpoint[..8] == state.tick.to_le_bytes()
            && self.midpoint[8..24] == state.price.to_le_bytes()
            && self.midpoint[24..40] == u128::from(state.liquidity).to_le_bytes()
            && self.midpoint[40..72] == state.root
            && self.midpoint[72..88] == state.growth[0].to_le_bytes()
            && self.midpoint[88..] == state.growth[1].to_le_bytes()
    }

    pub fn matches_position_balance(&self, bytes: &[u8]) -> bool {
        self.deposit[80..PATH_OFFSET] == *bytes
    }
}

/// Reconstruct the tick and principal changes committed by one funding record.
/// Position fee obligations are checked by the transaction's Funding Type.
pub fn replay_range_funding(
    balances: PoolBalances,
    index: TickIndex,
    range: TickRange,
    funding: FundingChange,
    amount: u64,
    record: &[u8],
) -> Option<(PoolBalances, TickIndex)> {
    let update = index.range_liquidity_update(RangeLiquidityChange {
        range,
        current: balances.tick,
        amount,
        funding,
        active_before: balances.liquidity,
        growth: balances.growth,
    })?;
    let [lower, upper] = range.bounds();
    let principal = quote_principal([price_at_tick(lower)?, price_at_tick(upper)?], balances.price, amount, funding)?;
    if record.len() != RANGE_RECORD_BYTES
        || record[..16] != u128::from(principal[0]).to_le_bytes()
        || record[16..32] != u128::from(principal[1]).to_le_bytes()
        || record[32..48] != u128::from(update.active_after).to_le_bytes()
        || record[48..80] != update.next_root
        || record[PATH_OFFSET..] != update.position_funding_proof()
    {
        return None;
    }
    let [a, b] = [0, 1].map(|asset| match funding {
        FundingChange::Add => balances.principal[asset].checked_add(u128::from(principal[asset])),
        FundingChange::Remove => balances.principal[asset].checked_sub(u128::from(principal[asset])),
    });
    let next = PoolBalances { principal: [a?, b?], root: update.next_root, liquidity: update.active_after, ..balances };
    reserves_fit(next).then_some((next, index.apply_range_update(&update)?))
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
