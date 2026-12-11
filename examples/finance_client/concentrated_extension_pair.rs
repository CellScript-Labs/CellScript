//! Signed two-owner treasury swaps with independent extension custody.

use super::{
    concentrated_pool::{Digest, PoolBalances},
    concentrated_positions::MAX_AMOUNT,
    concentrated_settlement::{encode_pair_opening, order_words, prepare_treasury_swap, receipt_fields, PairProof},
    concentrated_swaps::{Direction, Request},
    concentrated_tick_index::TickIndex,
    swap_fees::{constant_product_extension_settlement, ExtensionAdjustment, ExtensionSettlement},
};

pub(super) const HEADER_BYTES: usize = 224;
const MAGIC: &[u8; 8] = b"CPAIR1\0\0";

#[derive(Clone, Copy)]
pub struct Terms {
    pub revision: u64,
    pub share_bps: u64,
    pub opening_vault: [u128; 2],
    pub charge_cap: u128,
    pub rebate_cap: u128,
}

#[derive(Clone, Copy)]
pub struct Order {
    pub request: Request,
    pub opening: [u128; 2],
    pub maximum_debit: u128,
    pub adjustment: ExtensionAdjustment,
}

#[derive(Clone, Copy)]
pub enum ClaimOrder {
    First,
    Second,
}

impl ClaimOrder {
    pub fn index(self) -> usize {
        match self {
            Self::First => 0,
            Self::Second => 1,
        }
    }
}

pub struct ClaimClosing {
    pub ticket: u128,
    pub backing: u128,
    pub rebate: u128,
}

pub struct Execution {
    pub successor: PoolBalances,
    pub wallets: [[u128; 2]; 2],
    pub vault: [u128; 2],
    pub vault_after_first: [u128; 2],
    pub amounts: [[u64; 2]; 2],
    pub protocol: [u128; 2],
    pub lp: [u128; 2],
    pub adjustments: [ExtensionSettlement; 2],
    pub claim: Option<ClaimClosing>,
    pub proof: Vec<u8>,
    pub index: TickIndex,
}

pub struct Proof<'a> {
    pub orders: PairProof<'a>,
    pub revision: u64,
    pub first_bps: u64,
    pub share_bps: u64,
    pub adjustments: [(ExtensionAdjustment, u128); 2],
    pub gross: [u64; 2],
}

impl<'a> Proof<'a> {
    pub fn parse(proof: &'a [u8]) -> Option<Self> {
        let word = |offset| Some(u64::from_le_bytes(proof.get(offset..offset + 8)?.try_into().ok()?));
        if proof.get(152..160)? != MAGIC {
            return None;
        }
        let adjustment = |offset| {
            let amount = u128::from(word(offset + 8)?);
            let kind = match word(offset)? {
                0 if amount == 0 => ExtensionAdjustment::None,
                1 if amount > 0 => ExtensionAdjustment::Charge(amount),
                2 if amount > 0 => ExtensionAdjustment::Rebate(amount),
                _ => return None,
            };
            Some((kind, u128::from(word(offset + 16)?)))
        };
        Some(Self {
            orders: PairProof::parse_with_header(proof, word(136)?, HEADER_BYTES, true)?,
            revision: word(120)?,
            first_bps: word(128)?,
            share_bps: word(144)?,
            adjustments: [adjustment(160)?, adjustment(192)?],
            gross: [word(184)?, word(216)?],
        })
    }

    /// The vault transition was admitted when the transaction committed.
    /// Reverse its signed adjustments to replay both orders from the
    /// predecessor balances, then check the complete regenerated proof.
    pub fn vault_opening(&self, mut closing: [u128; 2], first: Request) -> Option<[u128; 2]> {
        for (request, (adjustment, _)) in [first, self.orders.second].into_iter().zip(self.adjustments).rev() {
            let sold = usize::from(request.direction == Direction::BToA);
            closing[sold] = match adjustment {
                ExtensionAdjustment::None => closing[sold],
                ExtensionAdjustment::Charge(amount) => closing[sold].checked_sub(amount)?,
                ExtensionAdjustment::Rebate(amount) => closing[sold].checked_add(amount)?,
            };
        }
        Some(closing)
    }
}

pub fn fields(pool: Digest, owner: Digest, first: Request) -> [(&'static str, Vec<u8>); 6] {
    pair_fields(pool, owner, first, 60)
}

pub fn mixed_fields(pool: Digest, owner: Digest, first: Request, claim: ClaimOrder) -> [(&'static str, Vec<u8>); 6] {
    pair_fields(
        pool,
        owner,
        first,
        match claim {
            ClaimOrder::First => 68,
            ClaimOrder::Second => 64,
        },
    )
}

fn pair_fields(pool: Digest, owner: Digest, first: Request, base: u64) -> [(&'static str, Vec<u8>); 6] {
    let mut fields = receipt_fields(pool, owner, first);
    fields[2].1 = (order_words(first).0 + base).to_le_bytes().to_vec();
    fields
}

pub fn prepare(pool: Digest, initial: PoolBalances, index: TickIndex, orders: [Order; 2], terms: Terms) -> Option<Execution> {
    prepare_pair(pool, initial, index, orders, terms, None)
}

pub fn prepare_mixed(
    pool: Digest,
    initial: PoolBalances,
    index: TickIndex,
    orders: [Order; 2],
    terms: Terms,
    claim: ClaimOrder,
    backing: u128,
) -> Option<Execution> {
    prepare_pair(pool, initial, index, orders, terms, Some((claim, backing)))
}

fn prepare_pair(
    pool: Digest,
    initial: PoolBalances,
    index: TickIndex,
    orders: [Order; 2],
    terms: Terms,
    claim: Option<(ClaimOrder, u128)>,
) -> Option<Execution> {
    let [first, second] = orders;
    let [first_request, second_request] = orders.map(|order| order.request);
    let limit = u128::from(MAX_AMOUNT);
    if !(1..=10_000).contains(&terms.share_bps) || terms.opening_vault.into_iter().any(|value| value > limit) {
        return None;
    }
    let first_swap = prepare_treasury_swap(pool, initial, index, first_request, terms.share_bps, false)?;
    let intermediate = PoolBalances { revision: initial.revision, ..first_swap.successor };
    let second_swap = prepare_treasury_swap(pool, intermediate, first_swap.index, second_request, terms.share_bps, false)?;
    let mut vault = terms.opening_vault;
    let mut closing_claim = None;
    let mut settle = |position: usize, order: Order, gross: u64, payout: u64| {
        let sold = usize::from(order.request.direction == Direction::BToA);
        let settlement = constant_product_extension_settlement(u128::from(gross), order.maximum_debit, order.adjustment).ok()?;
        vault[sold] = match order.adjustment {
            ExtensionAdjustment::None => vault[sold],
            ExtensionAdjustment::Charge(amount) if amount <= terms.charge_cap => vault[sold].checked_add(amount)?,
            ExtensionAdjustment::Rebate(amount) if amount <= terms.rebate_cap => vault[sold].checked_sub(amount)?,
            _ => return None,
        };
        let mut wallet = order.opening;
        if wallet.into_iter().any(|value| value > limit) {
            return None;
        }
        let residual = wallet[sold].checked_sub(settlement.upfront_debit)?;
        if let Some((_, backing)) = claim.filter(|(claim, _)| claim.index() == position) {
            if wallet[1 - sold] != 0 || wallet[sold] > backing || backing > limit {
                return None;
            }
            closing_claim = Some(ClaimClosing {
                ticket: residual,
                backing: backing.checked_sub(settlement.upfront_debit)?,
                rebate: settlement.rebate,
            });
            wallet[sold] = 0;
        } else {
            wallet[sold] = residual.checked_add(settlement.rebate)?;
        }
        wallet[1 - sold] = wallet[1 - sold].checked_add(u128::from(payout))?;
        (vault[sold] <= limit && wallet.into_iter().all(|value| value <= limit)).then_some((wallet, settlement, vault))
    };
    let (first_wallet, first_adjustment, vault_after_first) = settle(0, first, first_swap.input, first_swap.output)?;
    let (second_wallet, second_adjustment, vault) = settle(1, second, second_swap.input, second_swap.output)?;
    let mut proof = Vec::with_capacity(HEADER_BYTES + first_swap.proof.len() + second_swap.proof.len());
    let (mode, specified, bound) = order_words(second_request);
    encode_pair_opening(
        &mut proof,
        (&first_swap.proof, intermediate.tick),
        (mode, specified, bound, second_request.price_limit),
        first.opening,
        Some(second.opening),
    );
    for value in [terms.revision, first_request.fee_bps, second_request.fee_bps, terms.share_bps] {
        proof.extend(value.to_le_bytes());
    }
    proof.extend(MAGIC);
    let gross = [first_swap.input, second_swap.input];
    for (input, adjustment) in gross.into_iter().zip([first_adjustment, second_adjustment]) {
        proof.extend(&adjustment.witness[8..]);
        proof.extend(input.to_le_bytes());
    }
    proof.extend(first_swap.proof);
    proof.extend(second_swap.proof);
    let first_side = usize::from(first_request.direction == Direction::BToA);
    let second_side = usize::from(second_request.direction == Direction::BToA);
    let lp = [
        first_swap.successor.position_fees[first_side].checked_sub(initial.position_fees[first_side])?,
        second_swap.successor.position_fees[second_side].checked_sub(intermediate.position_fees[second_side])?,
    ];
    Some(Execution {
        successor: second_swap.successor,
        wallets: [first_wallet, second_wallet],
        vault,
        vault_after_first,
        amounts: [[first_swap.input, first_swap.output], [second_swap.input, second_swap.output]],
        protocol: [first_swap.protocol_fee, second_swap.protocol_fee],
        lp,
        adjustments: [first_adjustment, second_adjustment],
        claim: closing_claim,
        proof,
        index: second_swap.index,
    })
}
