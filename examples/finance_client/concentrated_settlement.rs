//! Authenticated witness construction for the bounded concentrated swap.

use super::{
    concentrated_pool::{Digest, PoolBalances},
    concentrated_positions::{MAX_AMOUNT, MAX_PRICE, MAX_TICK, MIN_PRICE, Q64},
    concentrated_swaps::{price_at_tick, quote_step, Amount, Direction, Request},
    concentrated_tick_index::{TickIndex, OPENING_BYTES},
};
use cellscript::ckb_blake2b256;
use ckb_types::{bytes::Bytes, packed, prelude::*};

pub const STEPS: usize = 8;
pub const STEP_BYTES: usize = size_of::<u64>() + 2 * OPENING_BYTES + 32;
const NO_TICK: u64 = MAX_TICK + 1;

pub struct SwapExecution {
    pub successor: PoolBalances,
    pub input: u64,
    pub output: u64,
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

pub fn receipt_fields(pool: Digest, owner: Digest, request: Request) -> [(&'static str, Vec<u8>); 6] {
    let (exact_input, specified, limit) = match request.amount {
        Amount::ExactInput { gross, minimum_output } => (true, gross, minimum_output),
        Amount::ExactOutput { output, maximum_input } => (false, output, maximum_input),
    };
    [
        ("pool", pool.to_vec()),
        ("owner", owner.to_vec()),
        ("mode", (u64::from(request.direction == Direction::BToA) + 2 * u64::from(!exact_input)).to_le_bytes().to_vec()),
        ("specified", specified.to_le_bytes().to_vec()),
        ("limit", limit.to_le_bytes().to_vec()),
        ("price_limit", request.price_limit.to_le_bytes().to_vec()),
    ]
}

pub struct SwapWitness<'a> {
    pub state_input: usize,
    pub state_output: usize,
    pub pool_entry: packed::WitnessArgs,
    pub receipt_entry: packed::WitnessArgs,
    pub proof: &'a [u8],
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
        let tape = packed::WitnessArgs::new_builder().output_type(Some(Bytes::copy_from_slice(swap.proof)).pack()).build();
        let tape_index = entry_count + output;
        witnesses.resize(witnesses.len().max(tape_index + 1), None);
        for (index, witness) in [(input, swap.pool_entry), (output + 3, swap.receipt_entry), (tape_index, tape)] {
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

pub fn prepare_swap(pool: Digest, initial: PoolBalances, mut index: TickIndex, request: Request) -> Option<SwapExecution> {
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
            next.position_fees[asset] = next.position_fees[asset].checked_add(u128::from(quote.fee))?;
            next.growth[asset] = next.growth[asset].checked_add(u128::from(quote.fee) * Q64 / u128::from(next.liquidity))?;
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
    if gross == 0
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
    Some(SwapExecution { successor: next, input: gross, output, crossings, proof: tape, index })
}
