//! Encode and replay the bounded signed transcript of a concentrated pool.

use super::{
    concentrated_pool::{Digest, PoolBalances},
    concentrated_positions::MAX_AMOUNT,
    concentrated_settlement::{
        apply_donation, order_words, prepare_swap, request_from_order, reserves_fit, settle_balance, STEP_BYTES,
    },
    concentrated_swaps::Request,
    concentrated_tick_index::TickIndex,
};

pub const MODE: u64 = 72;
const MAGIC: &[u8; 8] = b"CSBATCH1";
pub const MAX_OWNERS: usize = 4;
pub const MAX_OPERATIONS: usize = 8;
const MAX_STEPS: usize = 16;
pub const OPERATION_BYTES: usize = 96;

#[derive(Clone, Copy)]
pub enum AssetSide {
    A,
    B,
}

impl AssetSide {
    fn index(self) -> usize {
        match self {
            Self::A => 0,
            Self::B => 1,
        }
    }

    fn parse(word: u64) -> Option<Self> {
        match word {
            0 => Some(Self::A),
            1 => Some(Self::B),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Action {
    Swap(Request),
    Donate([u64; 2]),
    Pay { recipient: usize, asset: AssetSide, amount: u64 },
    Forfeit { asset: AssetSide, amount: u64 },
}

#[derive(Clone, Copy)]
pub struct Operation {
    pub owner: usize,
    pub action: Action,
}

pub struct Execution {
    pub closing: Vec<[u128; 2]>,
    pub successor: PoolBalances,
    pub index: TickIndex,
    pub tape: Vec<u8>,
    pub trades: Vec<[u64; 2]>,
}

pub fn receipt_fields(pool: Digest, sponsor: Digest, owners: usize, operations: usize) -> [(&'static str, Vec<u8>); 6] {
    [
        ("pool", pool.to_vec()),
        ("owner", sponsor.to_vec()),
        ("mode", MODE.to_le_bytes().to_vec()),
        ("specified", (owners as u64).to_le_bytes().to_vec()),
        ("limit", (operations as u64).to_le_bytes().to_vec()),
        ("price_limit", 0u128.to_le_bytes().to_vec()),
    ]
}

pub fn prepare(
    pool: Digest,
    mut state: PoolBalances,
    mut index: TickIndex,
    fixed_fee: u64,
    opening: &[[u128; 2]],
    operations: &[Operation],
) -> Option<Execution> {
    let maximum = u128::from(MAX_AMOUNT);
    if !(1..=MAX_OWNERS).contains(&opening.len())
        || !(1..=MAX_OPERATIONS).contains(&operations.len())
        || opening.iter().flatten().any(|amount| *amount > maximum)
        || !index.matches(pool, state.root)
        || !reserves_fit(state)
    {
        return None;
    }
    let mut tape = MAGIC.to_vec();
    for amount in opening.iter().flatten() {
        tape.extend(amount.to_le_bytes());
    }
    let mut closing = opening.to_vec();
    let mut steps = Vec::new();
    let mut trades = Vec::new();
    let mut uses_pool = false;
    let revision = state.revision;
    for &Operation { owner, action } in operations {
        let wallet = *closing.get(owner)?;
        let (kind, selector, recipient, amount, limit, price_limit, tick, count, filled) = match action {
            Action::Swap(request) => {
                if request.fee_bps != fixed_fee {
                    return None;
                }
                let quote = prepare_swap(pool, state, index, request)?;
                closing[owner] = settle_balance(wallet, request, &quote)?;
                state = PoolBalances { revision, ..quote.successor };
                index = quote.index;
                let count = quote.proof.len() / STEP_BYTES;
                steps.extend(quote.proof);
                trades.push([quote.input, quote.output]);
                uses_pool = true;
                let (selector, amount, limit) = order_words(request);
                (0, selector, 0, amount, limit, request.price_limit, state.tick, count, [quote.input, quote.output])
            }
            Action::Donate(amounts) => {
                if amounts == [0; 2] {
                    return None;
                }
                (state, closing[owner]) = apply_donation(state, wallet, amounts)?;
                uses_pool = true;
                (1, 0, 0, amounts[0], amounts[1], 0, 0, 0, [0; 2])
            }
            Action::Pay { recipient, asset, amount } => {
                let asset = asset.index();
                if recipient == owner || amount == 0 {
                    return None;
                }
                closing[owner][asset] = wallet[asset].checked_sub(u128::from(amount))?;
                let paid = closing.get_mut(recipient)?;
                paid[asset] = paid[asset].checked_add(u128::from(amount))?;
                if paid[asset] > maximum {
                    return None;
                }
                (2, asset as u64, recipient, amount, 0, 0, 0, 0, [0; 2])
            }
            Action::Forfeit { asset, amount } => {
                let asset = asset.index();
                let after = wallet[asset].checked_sub(u128::from(amount))?;
                if amount == 0 || after < opening[owner][asset] {
                    return None;
                }
                closing[owner][asset] = after;
                state.surplus[asset] = state.surplus[asset].checked_add(u128::from(amount))?;
                uses_pool = true;
                (3, asset as u64, 0, amount, 0, 0, 0, 0, [0; 2])
            }
        };
        if closing[owner].into_iter().any(|amount| amount > maximum) || !reserves_fit(state) {
            return None;
        }
        for word in [kind, owner as u64, selector, recipient as u64, amount, limit] {
            tape.extend(word.to_le_bytes());
        }
        tape.extend(price_limit.to_le_bytes());
        tape.extend(tick.to_le_bytes());
        tape.extend((count as u64).to_le_bytes());
        tape.extend(filled.into_iter().flat_map(u64::to_le_bytes));
    }
    if !uses_pool || steps.len() / STEP_BYTES > MAX_STEPS {
        return None;
    }
    tape.extend(steps);
    state.revision = revision.checked_add(1)?;
    Some(Execution { closing, successor: state, index, tape, trades })
}

/// Decode the exact signed headers and rederive the complete curve tape.
pub fn replay(
    pool: Digest,
    initial: PoolBalances,
    index: TickIndex,
    fixed_fee: u64,
    owners: usize,
    operations: usize,
    tape: &[u8],
) -> Option<Execution> {
    if !(1..=MAX_OWNERS).contains(&owners) || !(1..=MAX_OPERATIONS).contains(&operations) || tape.get(..8)? != MAGIC {
        return None;
    }
    let word = |offset| Some(u64::from_le_bytes(tape.get(offset..offset + 8)?.try_into().ok()?));
    let wide = |offset| Some(u128::from_le_bytes(tape.get(offset..offset + 16)?.try_into().ok()?));
    let opening = (0..owners).map(|index| Some([wide(8 + index * 32)?, wide(24 + index * 32)?])).collect::<Option<Vec<_>>>()?;
    let table = 8 + owners * 32;
    let operations = (0..operations)
        .map(|index| {
            let offset = table + index * OPERATION_BYTES;
            let owner = usize::try_from(word(offset + 8)?).ok()?;
            let selector = word(offset + 16)?;
            let recipient = usize::try_from(word(offset + 24)?).ok()?;
            let amount = word(offset + 32)?;
            let limit = word(offset + 40)?;
            let action = match word(offset)? {
                0 => Action::Swap(request_from_order(selector, amount, limit, wide(offset + 48)?, fixed_fee)?),
                1 => Action::Donate([amount, limit]),
                2 => Action::Pay { recipient, asset: AssetSide::parse(selector)?, amount },
                3 => Action::Forfeit { asset: AssetSide::parse(selector)?, amount },
                _ => return None,
            };
            Some(Operation { owner, action })
        })
        .collect::<Option<Vec<_>>>()?;
    let plan = prepare(pool, initial, index, fixed_fee, &opening, &operations)?;
    (plan.tape == tape).then_some(plan)
}
