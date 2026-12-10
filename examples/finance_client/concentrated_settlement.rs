//! Authenticated witness construction for the bounded concentrated swap.

use super::{
    concentrated_pool::{Digest, PoolBalances},
    concentrated_positions::{MAX_AMOUNT, MAX_PRICE, MAX_TICK, MIN_PRICE, Q64},
    concentrated_swaps::{price_at_tick, quote_step, Amount, Direction, Request},
    concentrated_tick_index::{TickIndex, OPENING_BYTES},
};
use cellscript::ckb_blake2b256;
use ckb_types::{bytes::Bytes, packed, prelude::*};
use std::collections::BTreeSet;

pub const STEPS: usize = 8;
pub const STEP_BYTES: usize = size_of::<u64>() + 2 * OPENING_BYTES + 32;
const NO_TICK: u64 = MAX_TICK + 1;
pub const PAIR_HEADER_BYTES: usize = 88;
const TWO_OWNER_PAIR_HEADER_BYTES: usize = PAIR_HEADER_BYTES + 2 * size_of::<u128>();
const DELEGATED_PAIR_HEADER_BYTES: usize = TWO_OWNER_PAIR_HEADER_BYTES + size_of::<u64>();
const DONATING_PAIR_HEADER_BYTES: usize = PAIR_HEADER_BYTES + 6 * size_of::<u64>();
const FORFEIT_TERMS_VERSION: u64 = 1;
pub const FORFEIT_AMOUNTS_OFFSET: usize = TWO_OWNER_PAIR_HEADER_BYTES + size_of::<u64>();
const FORFEIT_PAIR_HEADER_BYTES: usize = FORFEIT_AMOUNTS_OFFSET + 2 * size_of::<u64>();

pub struct SwapExecution {
    pub successor: PoolBalances,
    pub input: u64,
    pub output: u64,
    pub protocol_fee: u128,
    pub crossings: Vec<u64>,
    pub proof: Vec<u8>,
    pub index: TickIndex,
}

fn tick_at_price(price: u128) -> Option<u64> {
    if !(MIN_PRICE..=MAX_PRICE).contains(&price) {
        return None;
    }
    let mut left = 0;
    let mut right = MAX_TICK;
    while left < right {
        let middle = (left + right).div_ceil(2);
        if price_at_tick(middle)? <= price {
            left = middle;
        } else {
            right = middle - 1;
        }
    }
    Some(left)
}

pub fn receipt_script(pool: Digest, predecessor: &packed::OutPoint, code: packed::Byte32) -> packed::Script {
    let bytes = [pool.as_slice(), predecessor.tx_hash().as_slice(), predecessor.index().as_slice()].concat();
    packed::Script::new_builder().hash_type(4u8).code_hash(code).args(Bytes::from(ckb_blake2b256(&bytes).to_vec()).pack()).build()
}

pub(super) fn order_words(request: Request) -> (u64, u64, u64) {
    let (exact_input, specified, limit) = match request.amount {
        Amount::ExactInput { gross, minimum_output } => (true, gross, minimum_output),
        Amount::ExactOutput { output, maximum_input } => (false, output, maximum_input),
    };
    (u64::from(request.direction == Direction::BToA) + 2 * u64::from(!exact_input), specified, limit)
}

pub fn receipt_fields(pool: Digest, owner: Digest, request: Request) -> [(&'static str, Vec<u8>); 6] {
    let (mode, specified, limit) = order_words(request);
    [
        ("pool", pool.to_vec()),
        ("owner", owner.to_vec()),
        ("mode", mode.to_le_bytes().to_vec()),
        ("specified", specified.to_le_bytes().to_vec()),
        ("limit", limit.to_le_bytes().to_vec()),
        ("price_limit", request.price_limit.to_le_bytes().to_vec()),
    ]
}

pub fn claim_funded_receipt_fields(pool: Digest, owner: Digest, request: Request) -> [(&'static str, Vec<u8>); 6] {
    let mut fields = receipt_fields(pool, owner, request);
    fields[2].1 = (order_words(request).0 + 32).to_le_bytes().to_vec();
    fields
}

pub fn governed_receipt_fields(pool: Digest, owner: Digest, request: Request) -> [(&'static str, Vec<u8>); 6] {
    let mut fields = receipt_fields(pool, owner, request);
    fields[2].1 = (order_words(request).0 + 36).to_le_bytes().to_vec();
    fields
}

pub fn treasury_receipt_fields(pool: Digest, owner: Digest, request: Request, external: bool) -> [(&'static str, Vec<u8>); 6] {
    let mut fields = receipt_fields(pool, owner, request);
    fields[2].1 = (order_words(request).0 + if external { 48 } else { 40 }).to_le_bytes().to_vec();
    fields
}

pub fn extension_receipt_fields(pool: Digest, owner: Digest, request: Request, claims: bool) -> [(&'static str, Vec<u8>); 6] {
    let mut fields = receipt_fields(pool, owner, request);
    fields[2].1 = (order_words(request).0 + if claims { 56 } else { 52 }).to_le_bytes().to_vec();
    fields
}

pub fn collection_receipt_fields(pool: Digest, owner: Digest, amounts: [u64; 2], claims: bool) -> [(&'static str, Vec<u8>); 6] {
    [
        ("pool", pool.to_vec()),
        ("owner", owner.to_vec()),
        ("mode", (44u64 + u64::from(claims)).to_le_bytes().to_vec()),
        ("specified", amounts[0].to_le_bytes().to_vec()),
        ("limit", amounts[1].to_le_bytes().to_vec()),
        ("price_limit", 0u128.to_le_bytes().to_vec()),
    ]
}

pub fn prepare_protocol_collection(mut balances: PoolBalances, amounts: [u64; 2]) -> Option<PoolBalances> {
    if amounts == [0; 2] {
        return None;
    }
    for (balance, amount) in balances.protocol_fees.iter_mut().zip(amounts) {
        *balance = balance.checked_sub(u128::from(amount))?;
    }
    balances.revision = balances.revision.checked_add(1)?;
    Some(balances)
}

pub fn governed_swap_proof(revision: u64, fee_bps: u64, tape: &[u8]) -> Vec<u8> {
    [revision.to_le_bytes().as_slice(), fee_bps.to_le_bytes().as_slice(), tape].concat()
}

pub fn treasury_swap_proof(revision: u64, fee_bps: u64, share_bps: u64, tape: &[u8]) -> Vec<u8> {
    [revision.to_le_bytes().as_slice(), fee_bps.to_le_bytes().as_slice(), share_bps.to_le_bytes().as_slice(), tape].concat()
}

pub fn extension_swap_proof(revision: u64, rate: u64, share: u64, adjustment: [u8; 32], gross: u64, tape: &[u8]) -> Vec<u8> {
    let mut header = treasury_swap_proof(revision, rate, share, &[]);
    header.extend_from_slice(&adjustment);
    header.extend_from_slice(&gross.to_le_bytes());
    header.extend_from_slice(tape);
    header
}

pub struct ClaimFundedOrder {
    pub inputs: [packed::OutPoint; 6],
    pub pool: Digest,
    pub assets: [Digest; 2],
    pub collateral: Digest,
    pub claim_balance: u128,
    pub vault_supply: u128,
    pub before: PoolBalances,
    pub index: TickIndex,
    pub request: Request,
}

pub struct ClaimFundedSwap {
    pub swap: SwapExecution,
    pub remaining_claim: u128,
    pub remaining_backing: u128,
}

pub fn prepare_claim_funded_batch([first, second]: [ClaimFundedOrder; 2]) -> Option<[ClaimFundedSwap; 2]> {
    let mut occupied = BTreeSet::new();
    if first.pool == second.pool || !first.inputs.iter().chain(&second.inputs).all(|point| occupied.insert(point)) {
        return None;
    }
    let prepare = |order: ClaimFundedOrder| {
        let sell = usize::from(order.request.direction == Direction::BToA);
        if order.assets[sell] != order.collateral || order.claim_balance > order.vault_supply {
            return None;
        }
        let swap = prepare_swap(order.pool, order.before, order.index, order.request)?;
        let gross = u128::from(swap.input);
        Some(ClaimFundedSwap {
            remaining_claim: order.claim_balance.checked_sub(gross)?,
            remaining_backing: order.vault_supply.checked_sub(gross)?,
            swap,
        })
    };
    Some([prepare(first)?, prepare(second)?])
}

pub fn pair_receipt_fields(pool: Digest, owner: Digest, first: Request, donations: [[u64; 2]; 3]) -> [(&'static str, Vec<u8>); 6] {
    let mode_offset = if donations == [[0; 2]; 3] { 4 } else { 8 };
    let mut fields = receipt_fields(pool, owner, first);
    fields[2].1 = (order_words(first).0 + mode_offset).to_le_bytes().to_vec();
    fields
}

pub fn two_owner_receipt_fields(pool: Digest, first_owner: Digest, first: Request) -> [(&'static str, Vec<u8>); 6] {
    let mut fields = receipt_fields(pool, first_owner, first);
    fields[2].1 = (order_words(first).0 + 16).to_le_bytes().to_vec();
    fields
}

pub fn delegated_pair_receipt_fields(pool: Digest, payer: Digest, first: Request) -> [(&'static str, Vec<u8>); 6] {
    let mut fields = receipt_fields(pool, payer, first);
    fields[2].1 = (order_words(first).0 + 24).to_le_bytes().to_vec();
    fields
}

pub fn forfeiture_receipt_fields(pool: Digest, first_owner: Digest, first: Request) -> [(&'static str, Vec<u8>); 6] {
    let mut fields = receipt_fields(pool, first_owner, first);
    fields[2].1 = (order_words(first).0 + 28).to_le_bytes().to_vec();
    fields
}

pub fn request_from_order(mode: u64, specified: u64, limit: u64, price_limit: u128, fee_bps: u64) -> Option<Request> {
    let amount = match mode {
        0 | 1 => Amount::ExactInput { gross: specified, minimum_output: limit },
        2 | 3 => Amount::ExactOutput { output: specified, maximum_input: limit },
        _ => return None,
    };
    let direction = if mode.is_multiple_of(2) { Direction::AToB } else { Direction::BToA };
    Some(Request { amount, direction, price_limit, fee_bps, step_limit: STEPS })
}

pub struct PairProof<'a> {
    pub first_tick: u64,
    pub second: Request,
    pub opening: [u128; 2],
    pub second_opening: Option<[u128; 2]>,
    pub payment: Option<u64>,
    pub forfeiture: Option<[u64; 2]>,
    pub donations: [[u64; 2]; 3],
    pub tapes: [&'a [u8]; 2],
}

impl<'a> PairProof<'a> {
    pub fn parse(proof: &'a [u8], fee_bps: u64) -> Option<Self> {
        let header_size = match proof.len() % STEP_BYTES {
            PAIR_HEADER_BYTES => PAIR_HEADER_BYTES,
            TWO_OWNER_PAIR_HEADER_BYTES => TWO_OWNER_PAIR_HEADER_BYTES,
            DELEGATED_PAIR_HEADER_BYTES => DELEGATED_PAIR_HEADER_BYTES,
            DONATING_PAIR_HEADER_BYTES => DONATING_PAIR_HEADER_BYTES,
            FORFEIT_PAIR_HEADER_BYTES => FORFEIT_PAIR_HEADER_BYTES,
            _ => return None,
        };
        Self::parse_with_header(
            proof,
            fee_bps,
            header_size,
            matches!(header_size, TWO_OWNER_PAIR_HEADER_BYTES | DELEGATED_PAIR_HEADER_BYTES | FORFEIT_PAIR_HEADER_BYTES),
        )
    }

    pub(super) fn parse_with_header(proof: &'a [u8], fee_bps: u64, header_size: usize, two_owners: bool) -> Option<Self> {
        let (header, steps) = proof.split_at_checked(header_size)?;
        let word = |offset| Some(u64::from_le_bytes(header.get(offset..offset + size_of::<u64>())?.try_into().ok()?));
        let wide = |offset| Some(u128::from_le_bytes(header.get(offset..offset + size_of::<u128>())?.try_into().ok()?));
        let first_steps = usize::try_from(word(0)?).ok()?;
        if !(1..=STEPS).contains(&first_steps) {
            return None;
        }
        let (first, second) = steps.split_at_checked(first_steps * STEP_BYTES)?;
        if second.is_empty() || second.len() > STEPS * STEP_BYTES || !second.len().is_multiple_of(STEP_BYTES) {
            return None;
        }
        let mut donations = [[0; 2]; 3];
        if header_size == DONATING_PAIR_HEADER_BYTES {
            for (index, amount) in donations.iter_mut().flatten().enumerate() {
                *amount = word(PAIR_HEADER_BYTES + index * size_of::<u64>())?;
            }
            if donations == [[0; 2]; 3] {
                return None;
            }
        }
        let payment = if header_size == DELEGATED_PAIR_HEADER_BYTES {
            let payment = word(TWO_OWNER_PAIR_HEADER_BYTES)?;
            if !(1..=MAX_AMOUNT).contains(&payment) {
                return None;
            }
            Some(payment)
        } else {
            None
        };
        let forfeiture = if header_size == FORFEIT_PAIR_HEADER_BYTES {
            let amounts = [word(FORFEIT_AMOUNTS_OFFSET)?, word(FORFEIT_AMOUNTS_OFFSET + size_of::<u64>())?];
            if word(TWO_OWNER_PAIR_HEADER_BYTES)? != FORFEIT_TERMS_VERSION
                || amounts == [0; 2]
                || amounts.into_iter().any(|amount| amount > MAX_AMOUNT)
            {
                return None;
            }
            Some(amounts)
        } else {
            None
        };
        Some(Self {
            first_tick: word(8)?,
            second: request_from_order(word(16)?, word(24)?, word(32)?, wide(40)?, fee_bps)?,
            opening: [wide(56)?, wide(72)?],
            second_opening: if two_owners {
                Some([wide(PAIR_HEADER_BYTES)?, wide(PAIR_HEADER_BYTES + size_of::<u128>())?])
            } else {
                None
            },
            payment,
            forfeiture,
            donations,
            tapes: [first, second],
        })
    }
}

pub struct PairExecution {
    pub successor: PoolBalances,
    /// The first wallet closes before the second order in a two-owner pair.
    pub first_closing: Option<[u128; 2]>,
    pub closing: [u128; 2],
    pub amounts: [[u64; 2]; 2],
    pub proof: Vec<u8>,
    pub index: TickIndex,
}

#[derive(Clone, Copy)]
enum SettlementTerms {
    Independent,
    Delegated(u64),
    Forfeiture([u64; 2]),
}

/// Donations apply before the first swap, between the swaps and after the second swap.
pub fn prepare_swap_pair(
    pool: Digest,
    initial: PoolBalances,
    index: TickIndex,
    opening: [u128; 2],
    orders: [Request; 2],
    donations: [[u64; 2]; 3],
) -> Option<PairExecution> {
    prepare_order_pair(pool, initial, index, opening, None, orders, donations, SettlementTerms::Independent)
}

/// Execute two orders against one pool while funding and returning each order
/// through its own wallet. The intermediate state belongs to the pool.
pub fn prepare_two_owner_swaps(
    pool: Digest,
    initial: PoolBalances,
    index: TickIndex,
    [first, second]: [[u128; 2]; 2],
    orders: [Request; 2],
) -> Option<PairExecution> {
    prepare_order_pair(pool, initial, index, first, Some(second), orders, [[0; 2]; 3], SettlementTerms::Independent)
}

/// Use a declared part of the first wallet's actual proceeds to pay the second
/// order. Both wallet Locks must sign the resulting transaction and its tape.
pub fn prepare_delegated_pair(
    pool: Digest,
    initial: PoolBalances,
    index: TickIndex,
    [first, second]: [[u128; 2]; 2],
    orders: [Request; 2],
    payment: u64,
) -> Option<PairExecution> {
    if !(1..=MAX_AMOUNT).contains(&payment) || orders[0].direction == orders[1].direction {
        return None;
    }
    prepare_order_pair(pool, initial, index, first, Some(second), orders, [[0; 2]; 3], SettlementTerms::Delegated(payment))
}

/// Each wallet may irrevocably leave part of its actual order output in
/// the same pool's idle surplus. Both wallet groups sign the terms.
pub fn prepare_forfeiture_pair(
    pool: Digest,
    initial: PoolBalances,
    index: TickIndex,
    [first, second]: [[u128; 2]; 2],
    orders: [Request; 2],
    amounts: [u64; 2],
) -> Option<PairExecution> {
    if amounts == [0; 2] {
        return None;
    }
    prepare_order_pair(pool, initial, index, first, Some(second), orders, [[0; 2]; 3], SettlementTerms::Forfeiture(amounts))
}

fn retain_credit(
    mut state: PoolBalances,
    mut wallet: [u128; 2],
    direction: Direction,
    payout: u64,
    retained: u64,
) -> Option<(PoolBalances, [u128; 2])> {
    if retained > payout {
        return None;
    }
    let asset = usize::from(direction == Direction::AToB);
    let retained = u128::from(retained);
    state.surplus[asset] = state.surplus[asset].checked_add(retained)?;
    wallet[asset] = wallet[asset].checked_sub(retained)?;
    reserves_fit(state).then_some((state, wallet))
}

fn prepare_order_pair(
    pool: Digest,
    initial: PoolBalances,
    index: TickIndex,
    opening: [u128; 2],
    second_opening: Option<[u128; 2]>,
    [first_request, second_request]: [Request; 2],
    donations: [[u64; 2]; 3],
    terms: SettlementTerms,
) -> Option<PairExecution> {
    let within_limit = |wallet: [u128; 2]| wallet.into_iter().all(|amount| amount <= u128::from(MAX_AMOUNT));
    if !within_limit(opening) || !second_opening.is_none_or(within_limit) || first_request.fee_bps != second_request.fee_bps {
        return None;
    }
    let (initial, prefunded) = apply_donation(initial, opening, donations[0])?;
    let first = prepare_swap(pool, initial, index, first_request)?;
    let intermediate = settle_balance(prefunded, first_request, &first)?;
    let first_state = PoolBalances { revision: initial.revision, ..first.successor };
    let (mut first_state, mut intermediate) = apply_donation(first_state, intermediate, donations[1])?;
    if let SettlementTerms::Forfeiture([retained, _]) = terms {
        (first_state, intermediate) = retain_credit(first_state, intermediate, first_request.direction, first.output, retained)?;
    }
    let second = prepare_swap(pool, first_state, first.index, second_request)?;
    let mut first_closing = second_opening.map(|_| intermediate);
    let mut second_funding = second_opening.unwrap_or(intermediate);
    if let SettlementTerms::Delegated(payment) = terms {
        if payment > first.output || payment > second.input {
            return None;
        }
        let asset = usize::from(second_request.direction == Direction::BToA);
        let amount = u128::from(payment);
        let payer = first_closing.as_mut()?;
        payer[asset] = payer[asset].checked_sub(amount)?;
        second_funding[asset] = second_funding[asset].checked_add(amount)?;
    }
    if !first_closing.is_none_or(within_limit) || (matches!(terms, SettlementTerms::Delegated(_)) && !within_limit(second_funding)) {
        return None;
    }
    let closing = settle_balance(second_funding, second_request, &second)?;
    let (mut successor, mut closing) = apply_donation(second.successor, closing, donations[2])?;
    if let SettlementTerms::Forfeiture([_, retained]) = terms {
        (successor, closing) = retain_credit(successor, closing, second_request.direction, second.output, retained)?;
    }
    if !within_limit(closing) {
        return None;
    }

    let (mode, specified, limit) = order_words(second_request);
    let header_size = match terms {
        SettlementTerms::Delegated(_) => DELEGATED_PAIR_HEADER_BYTES,
        SettlementTerms::Forfeiture(_) => FORFEIT_PAIR_HEADER_BYTES,
        SettlementTerms::Independent if second_opening.is_some() => TWO_OWNER_PAIR_HEADER_BYTES,
        SettlementTerms::Independent if donations != [[0; 2]; 3] => DONATING_PAIR_HEADER_BYTES,
        SettlementTerms::Independent => PAIR_HEADER_BYTES,
    };
    let mut proof = Vec::with_capacity(header_size + first.proof.len() + second.proof.len());
    encode_pair_opening(
        &mut proof,
        (&first.proof, first_state.tick),
        (mode, specified, limit, second_request.price_limit),
        opening,
        second_opening,
    );
    if second_opening.is_some() {
        match terms {
            SettlementTerms::Independent => {}
            SettlementTerms::Delegated(payment) => proof.extend(payment.to_le_bytes()),
            SettlementTerms::Forfeiture(amounts) => {
                proof.extend(FORFEIT_TERMS_VERSION.to_le_bytes());
                proof.extend(amounts.into_iter().flat_map(u64::to_le_bytes));
            }
        }
    } else if header_size == DONATING_PAIR_HEADER_BYTES {
        proof.extend(donations.into_iter().flatten().flat_map(u64::to_le_bytes));
    }
    proof.extend(first.proof);
    proof.extend(second.proof);
    Some(PairExecution {
        successor,
        first_closing,
        closing,
        amounts: [[first.input, first.output], [second.input, second.output]],
        proof,
        index: second.index,
    })
}

pub(super) fn encode_pair_opening(
    proof: &mut Vec<u8>,
    (first_steps, first_tick): (&[u8], u64),
    (mode, specified, limit, price): (u64, u64, u64, u128),
    opening: [u128; 2],
    second_opening: Option<[u128; 2]>,
) {
    proof.extend((first_steps.len() as u64 / STEP_BYTES as u64).to_le_bytes());
    proof.extend(first_tick.to_le_bytes());
    proof.extend(mode.to_le_bytes());
    proof.extend(specified.to_le_bytes());
    proof.extend(limit.to_le_bytes());
    proof.extend(price.to_le_bytes());
    proof.extend(opening.into_iter().flat_map(u128::to_le_bytes));
    if let Some(opening) = second_opening {
        proof.extend(opening.into_iter().flat_map(u128::to_le_bytes));
    }
}

pub(super) fn apply_donation(mut state: PoolBalances, mut wallet: [u128; 2], amounts: [u64; 2]) -> Option<(PoolBalances, [u128; 2])> {
    if amounts == [0; 2] {
        return Some((state, wallet));
    }
    if !(1..=MAX_AMOUNT).contains(&state.liquidity) || state.root == [0; 32] || amounts.iter().any(|&amount| amount > MAX_AMOUNT) {
        return None;
    }
    for (asset, amount) in amounts.map(u128::from).into_iter().enumerate() {
        wallet[asset] = wallet[asset].checked_sub(amount)?;
        state.position_fees[asset] = state.position_fees[asset].checked_add(amount)?;
        state.growth[asset] = state.growth[asset].checked_add(amount.checked_mul(Q64)? / u128::from(state.liquidity))?;
    }
    reserves_fit(state).then_some((state, wallet))
}

pub(super) fn settle_balance(mut opening: [u128; 2], request: Request, quote: &SwapExecution) -> Option<[u128; 2]> {
    let spent = usize::from(request.direction == Direction::BToA);
    opening[spent] = opening[spent].checked_sub(u128::from(quote.input))?;
    opening[1 - spent] = opening[1 - spent].checked_add(u128::from(quote.output))?;
    reserves_fit(quote.successor).then_some(opening)
}

pub(super) fn reserves_fit(state: PoolBalances) -> bool {
    (0..2).all(|asset| state.reserve_amount(asset).is_some_and(|reserve| reserve <= u128::from(MAX_AMOUNT)))
}

pub struct SwapWitness<'a> {
    pub state_input: usize,
    pub state_output: usize,
    pub pool_entry: packed::WitnessArgs,
    pub receipt_entry: packed::WitnessArgs,
    pub range_entries: Option<RangeSwapWitness>,
    pub proof: &'a [u8],
}

pub struct RangeSwapWitness {
    pub position: packed::WitnessArgs,
    pub funding: Option<packed::WitnessArgs>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum SwapWitnessError {
    MissingSwap,
    CellCount,
    InvalidCoordinates { input: usize, output: usize },
    ReusedSlot(usize),
}

/// Place each entry and its signed trailing tape at the coordinates used
/// by the corresponding pool and receipt groups.
pub fn swap_witnesses<'a>(
    swaps: impl IntoIterator<Item = SwapWitness<'a>>,
    input_count: usize,
    output_count: usize,
) -> Result<Vec<packed::WitnessArgs>, SwapWitnessError> {
    const MAX_CELLS: usize = 32;
    let entry_count = input_count.max(output_count);
    if entry_count > MAX_CELLS {
        return Err(SwapWitnessError::CellCount);
    }
    let mut witnesses = vec![None; entry_count];
    let mut has_swap = false;
    for swap in swaps {
        let input = swap.state_input;
        let output = swap.state_output;
        if input > 28 || output > 26 || input + 3 >= input_count || output + 4 >= output_count {
            return Err(SwapWitnessError::InvalidCoordinates { input, output });
        }
        let receipt_offset = if swap.range_entries.is_some() { 4 } else { 3 };
        if let Some(range) = &swap.range_entries {
            let last_wallet = output + 6 + usize::from(range.funding.is_some());
            if input + 5 >= input_count || last_wallet >= output_count {
                return Err(SwapWitnessError::InvalidCoordinates { input, output });
            }
        }
        let tape = packed::WitnessArgs::new_builder().output_type(Some(Bytes::copy_from_slice(swap.proof)).pack()).build();
        let tape_index = entry_count + output;
        witnesses.resize(witnesses.len().max(tape_index + 1), None);
        let slots = [(input, swap.pool_entry), (output + receipt_offset, swap.receipt_entry), (tape_index, tape)];
        let range_slots = swap
            .range_entries
            .into_iter()
            .flat_map(|range| std::iter::once((input + 3, range.position)).chain(range.funding.map(|funding| (output + 5, funding))));
        for (index, witness) in slots.into_iter().chain(range_slots) {
            if witnesses[index].replace(witness).is_some() {
                return Err(SwapWitnessError::ReusedSlot(index));
            }
        }
        has_swap = true;
    }
    if !has_swap {
        return Err(SwapWitnessError::MissingSwap);
    }
    Ok(witnesses.into_iter().map(Option::unwrap_or_default).collect())
}

pub fn prepare_swap(pool: Digest, initial: PoolBalances, index: TickIndex, request: Request) -> Option<SwapExecution> {
    prepare_swap_with_share(pool, initial, index, request, 0)
}

pub fn prepare_swap_with_share(
    pool: Digest,
    initial: PoolBalances,
    index: TickIndex,
    request: Request,
    share_bps: u64,
) -> Option<SwapExecution> {
    prepare_treasury_swap(pool, initial, index, request, share_bps, false)
}

pub fn prepare_treasury_swap(
    pool: Digest,
    initial: PoolBalances,
    mut index: TickIndex,
    request: Request,
    share_bps: u64,
    external: bool,
) -> Option<SwapExecution> {
    let (exact_input, specified, limit) = match request.amount {
        Amount::ExactInput { gross, minimum_output } => (true, gross, minimum_output),
        Amount::ExactOutput { output, maximum_input } => (false, output, maximum_input),
    };
    let leftward = request.direction == Direction::AToB;
    if !index.matches(pool, initial.root)
        || !(1..=STEPS).contains(&request.step_limit)
        || !(1..=MAX_AMOUNT).contains(&specified)
        || limit > MAX_AMOUNT
        || request.fee_bps > 1000
        || share_bps > 10_000
        || !(MIN_PRICE..=MAX_PRICE).contains(&request.price_limit)
        || (leftward && request.price_limit >= initial.price)
        || (!leftward && request.price_limit <= initial.price)
    {
        return None;
    }
    let asset = usize::from(!leftward);
    let mut next = initial;
    let mut remaining = specified;
    let mut gross = 0u64;
    let mut protocol_fee = 0u128;
    let mut output = 0u64;
    let mut crossings = Vec::new();
    let mut tape = Vec::with_capacity(request.step_limit * STEP_BYTES);
    let mut stopped = false;
    for _ in 0..request.step_limit {
        if stopped || remaining == 0 || next.price == request.price_limit {
            break;
        }
        let boundary = index.swap_boundary(next.tick, !leftward).ok()?;
        let candidate = boundary.next.as_ref();
        let candidate_price = candidate.and_then(|opening| price_at_tick(opening.index));
        let target = candidate_price.map_or(request.price_limit, |price| {
            if leftward {
                price.max(request.price_limit)
            } else {
                price.min(request.price_limit)
            }
        });
        if next.liquidity != 0 {
            let quote = quote_step(next.price, target, next.liquidity, remaining, request.fee_bps, request.direction, exact_input)?;
            let net = quote.gross_input.checked_sub(quote.fee)?;
            remaining = remaining.checked_sub(if exact_input { quote.gross_input } else { quote.output })?;
            gross = gross.checked_add(quote.gross_input)?;
            output = output.checked_add(quote.output)?;
            next.principal[asset] = next.principal[asset].checked_add(u128::from(net))?;
            next.principal[1 - asset] = next.principal[1 - asset].checked_sub(u128::from(quote.output))?;
            let fee = u128::from(quote.fee);
            let protocol = fee * u128::from(share_bps) / 10_000;
            let lp_fee = fee - protocol;
            protocol_fee = protocol_fee.checked_add(protocol)?;
            if !external {
                next.protocol_fees[asset] = next.protocol_fees[asset].checked_add(protocol)?;
            }
            next.position_fees[asset] = next.position_fees[asset].checked_add(lp_fee)?;
            next.growth[asset] = next.growth[asset].checked_add(lp_fee * Q64 / u128::from(next.liquidity))?;
            next.price = quote.price;
        } else if candidate_price != Some(next.price) {
            return None;
        }
        let mut crossing = None;
        if let Some(opening) = candidate.filter(|_| candidate_price == Some(next.price)) {
            let delta = if leftward { opening.tick.net.checked_neg()? } else { opening.tick.net };
            let after = next.liquidity.checked_add_signed(delta)?;
            if after > MAX_AMOUNT {
                return None;
            }
            let moves_left = leftward
                && remaining != 0
                && after != 0
                && next.price > request.price_limit
                && quote_step(next.price, next.price - 1, after, remaining, request.fee_bps, request.direction, exact_input)?.price
                    < next.price;
            if !leftward || moves_left {
                crossing = Some((opening, after));
            }
        }
        if let Some((opening, after)) = crossing {
            next.liquidity = after;
            let (_, updated) = index.cross(opening, next.growth)?;
            index = updated;
            next.root = index.root_hash();
            next.tick = if leftward { opening.index - 1 } else { opening.index };
            crossings.push(opening.index);
            stopped = next.liquidity == 0;
        } else {
            next.tick = tick_at_price(next.price)?;
            stopped = true;
        }
        tape.extend_from_slice(&candidate.map_or(NO_TICK, |opening| opening.index).to_le_bytes());
        tape.extend_from_slice(&boundary.pivot.packed_bytes());
        tape.extend_from_slice(&candidate.map(|opening| opening.packed_bytes()).unwrap_or([0; OPENING_BYTES]));
        tape.extend_from_slice(&next.root);
    }
    if !reserves_fit(next)
        || gross == 0
        || gross > MAX_AMOUNT
        || output == 0
        || output > MAX_AMOUNT
        || (!stopped && remaining != 0 && next.price != request.price_limit)
        || (exact_input && output < limit)
        || (!exact_input && (remaining != 0 || gross > limit))
    {
        return None;
    }
    next.revision = next.revision.checked_add(1)?;
    Some(SwapExecution { successor: next, input: gross, output, protocol_fee, crossings, proof: tape, index })
}
