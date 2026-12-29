//! Exact-output quotes for a bounded set of disjoint Claim redemptions.

use crate::quote::{self, Direction, PoolState, SwapQuote};
use anyhow::{ensure, Result};
use ckb_types::packed::OutPoint;
use std::collections::HashSet;

pub const MAX_LEGS: usize = 2;

#[derive(Clone, PartialEq, Eq)]
pub struct ClaimSwapLeg {
    pub inputs: [OutPoint; 6],
    pub pool: [u8; 32],
    pub claim: [u8; 32],
    pub assets: [[u8; 32]; 2],
    pub collateral: [u8; 32],
    pub balance: u128,
    pub before: PoolState,
    pub direction: Direction,
    pub output: u128,
    pub maximum_input: u128,
}

#[derive(Debug)]
pub struct ClaimSwapQuote {
    pub swap: SwapQuote,
    pub maximum_input: u128,
    pub remaining_claim: u128,
}

/// The pool state, both reserves, capacity funding and wallet A/B Cells.
#[derive(Clone)]
pub struct WalletSwapLeg {
    pub inputs: [OutPoint; 6],
    pub pool: [u8; 32],
    pub balances: [u128; 2],
    pub before: PoolState,
    pub direction: Direction,
    pub output: u128,
    pub maximum_input: u128,
}

#[derive(Debug)]
pub struct WalletSwapQuote {
    pub swap: SwapQuote,
    pub balances: [u128; 2],
}

pub fn quote_mixed_swaps(claim: &ClaimSwapLeg, wallet: &WalletSwapLeg) -> Result<(ClaimSwapQuote, WalletSwapQuote)> {
    ensure!(claim.pool != wallet.pool, "mixed swaps require two distinct pools");
    let mut inputs = HashSet::new();
    ensure!(claim.inputs.iter().chain(&wallet.inputs).all(|point| inputs.insert(point)), "mixed swaps repeat an OutPoint");
    let claim = quote_claim_swap(claim)?;
    let [sold, bought] = if wallet.direction == Direction::AForB { [0, 1] } else { [1, 0] };
    ensure!(wallet.balances.into_iter().all(|balance| balance <= quote::MAX_AMOUNT), "wallet input exceeds the pool amount limit");
    ensure!(wallet.maximum_input <= wallet.balances[sold], "maximum input exceeds the live wallet balance");
    let swap = quote::swap_exact_out(wallet.before, wallet.direction, wallet.output, wallet.maximum_input)?;
    let mut balances = wallet.balances;
    balances[sold] -= swap.amount_in;
    balances[bought] = balances[bought].checked_add(swap.amount_out).ok_or(quote::QuoteError::ArithmeticOverflow("wallet payout"))?;
    ensure!(balances[bought] <= quote::MAX_AMOUNT, "wallet payout exceeds the pool amount limit");
    Ok((claim, WalletSwapQuote { swap, balances }))
}

/// Compose a token Claim purchase of native CKB with a wallet trade in
/// another native pool. The Claim prefix has a holder-owned payout storage
/// input and a holder funding input in addition to the ordinary six roles.
pub fn quote_mixed_native_swaps(
    claim: &ClaimSwapLeg,
    native_claim_inputs: &[OutPoint; 2],
    wallet: &WalletSwapLeg,
) -> Result<(ClaimSwapQuote, WalletSwapQuote)> {
    ensure!(
        claim.assets[0] == [0; 32] && claim.assets[1] != [0; 32] && claim.direction == Direction::BForA,
        "the native Claim prefix must purchase CKB with a token Claim"
    );
    let mut inputs = HashSet::new();
    ensure!(
        claim.inputs.iter().chain(native_claim_inputs).chain(&wallet.inputs).all(|point| inputs.insert(point)),
        "mixed native swaps repeat an OutPoint"
    );
    quote_mixed_swaps(claim, wallet)
}

/// Reverse-price a two-pool Claim -> native -> token route. The same
/// holder supplies the second leg's live CKB principal and receives exactly
/// that much principal back from the first. Occupied capacity is separate.
/// The first leg is a quote template. Its payout is determined here before
/// either leg is signed.
pub fn quote_claim_native_route(
    mut claim: ClaimSwapLeg,
    funding: &[OutPoint; 2],
    wallet: &WalletSwapLeg,
    owners: [[u8; 32]; 2],
    destination_token: [u8; 32],
) -> Result<(ClaimSwapLeg, ClaimSwapQuote, WalletSwapQuote)> {
    ensure!(owners[0] == owners[1], "route principal must return to its funder");
    ensure!(wallet.direction == Direction::AForB, "second hop must spend native CKB");
    ensure!(destination_token != [0; 32] && destination_token != claim.collateral, "route needs distinct token Types");
    claim.output = quote::swap_exact_out(wallet.before, wallet.direction, wallet.output, wallet.maximum_input)?.amount_in;
    let (sale, buy) = quote_mixed_native_swaps(&claim, funding, wallet)?;
    ensure!(sale.swap.amount_out == buy.swap.amount_in, "intermediate principal differs");
    Ok((claim, sale, buy))
}

/// Retain the funding and limits of a mixed native order while re-quoting
/// the wallet leg against a newly authenticated state of the same pool.
pub struct NativeMixedIntent {
    claim: ClaimSwapLeg,
    native_claim_inputs: [OutPoint; 2],
    wallet: WalletSwapLeg,
}

impl NativeMixedIntent {
    pub fn new(claim: ClaimSwapLeg, native_claim_inputs: [OutPoint; 2], wallet: WalletSwapLeg) -> Self {
        Self { claim, native_claim_inputs, wallet }
    }

    pub fn quote(
        &self,
        claim: &ClaimSwapLeg,
        native_claim_inputs: &[OutPoint; 2],
        wallet: &WalletSwapLeg,
    ) -> Result<(ClaimSwapQuote, WalletSwapQuote)> {
        ensure!(claim == &self.claim && native_claim_inputs == &self.native_claim_inputs, "Claim order or funding changed");
        let authorized = &self.wallet;
        ensure!(
            wallet.pool == authorized.pool
                && wallet.inputs[3..] == authorized.inputs[3..]
                && wallet.balances == authorized.balances
                && wallet.direction == authorized.direction
                && wallet.output == authorized.output
                && wallet.maximum_input == authorized.maximum_input
                && wallet.before.fee_bps == authorized.before.fee_bps,
            "wallet order, fee rate or funding changed"
        );
        quote_mixed_native_swaps(claim, native_claim_inputs, wallet)
    }
}

fn quote_claim_swap(leg: &ClaimSwapLeg) -> Result<ClaimSwapQuote> {
    let sold = if leg.direction == Direction::AForB { 0 } else { 1 };
    ensure!(leg.assets[sold] == leg.collateral, "claim does not fund the sold asset");
    ensure!(leg.maximum_input <= leg.balance, "maximum input exceeds the live claim balance");
    let swap = quote::swap_exact_out(leg.before, leg.direction, leg.output, leg.maximum_input)?;
    Ok(ClaimSwapQuote { remaining_claim: leg.balance - swap.amount_in, maximum_input: leg.maximum_input, swap })
}

pub fn quote_claim_swaps(legs: &[ClaimSwapLeg]) -> Result<Vec<ClaimSwapQuote>> {
    ensure!((1..=MAX_LEGS).contains(&legs.len()), "claim swap plan requires one or two legs");
    let mut pools = HashSet::new();
    let mut claims = HashSet::new();
    let mut inputs = HashSet::new();
    legs.iter()
        .map(|leg| {
            ensure!(pools.insert(leg.pool), "claim swap plan repeats a pool");
            ensure!(claims.insert(leg.claim), "claim swap plan repeats a claim type");
            ensure!(leg.inputs.iter().all(|point| inputs.insert(point)), "claim swap plan repeats an OutPoint");
            quote_claim_swap(leg)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leg(tag: u8, direction: Direction) -> ClaimSwapLeg {
        ClaimSwapLeg {
            inputs: std::array::from_fn(|index| OutPoint::new([tag; 32].into(), index as u32)),
            pool: [tag; 32],
            claim: [tag + 1; 32],
            assets: [[1; 32], [2; 32]],
            collateral: if direction == Direction::AForB { [1; 32] } else { [2; 32] },
            balance: 600,
            before: PoolState { reserve_a: 80_000, reserve_b: 120_000, total_lp: 97_979, fee_bps: 30 },
            direction,
            output: 200,
            maximum_input: 550,
        }
    }

    #[test]
    fn exact_output_plan_checks_both_caps_and_every_input() {
        assert!(quote_claim_swaps(&[]).is_err());
        let mut legs = [leg(3, Direction::AForB), leg(5, Direction::BForA)];
        let estimates = quote_claim_swaps(&legs).unwrap();
        for (leg, estimate) in legs.iter().zip(estimates) {
            let (sold, bought) = if leg.direction == Direction::AForB {
                (leg.before.reserve_a, leg.before.reserve_b)
            } else {
                (leg.before.reserve_b, leg.before.reserve_a)
            };
            // Search possible gross amounts independently of the exact-output formula.
            let cost = (1..=leg.maximum_input)
                .find(|gross| {
                    let net = gross * (10_000 - u128::from(leg.before.fee_bps));
                    net * bought / (10_000 * sold + net) >= leg.output
                })
                .unwrap();
            assert_eq!(estimate.swap.amount_in, cost);
            assert_eq!(estimate.remaining_claim, leg.balance - cost);
        }
        assert!(quote_claim_swaps(&[leg(3, Direction::AForB), leg(5, Direction::BForA), leg(7, Direction::AForB)]).is_err());
        let first = legs[0].inputs[0].clone();
        let original = std::mem::replace(&mut legs[1].inputs[5], first);
        assert!(quote_claim_swaps(&legs).unwrap_err().to_string().contains("repeats an OutPoint"));
        legs[1].inputs[5] = original;
        legs[1].maximum_input = 1;
        assert!(quote_claim_swaps(&legs).is_err());
    }

    #[test]
    fn mixed_plan_cannot_offset_other_owner_funding() {
        let claim = leg(3, Direction::AForB);
        let other = leg(5, Direction::BForA);
        let mut wallet = WalletSwapLeg {
            inputs: other.inputs,
            pool: other.pool,
            balances: [25, 600],
            before: other.before,
            direction: other.direction,
            output: other.output,
            maximum_input: other.maximum_input,
        };
        let (first, second) = quote_mixed_swaps(&claim, &wallet).unwrap();
        assert_eq!(first.remaining_claim + first.swap.amount_in, claim.balance);
        assert_eq!(second.balances, [25 + second.swap.amount_out, 600 - second.swap.amount_in]);
        wallet.balances[1] = second.swap.amount_in - 1;
        wallet.maximum_input = wallet.balances[1];
        assert!(quote_mixed_swaps(&claim, &wallet).is_err());
        wallet.balances[1] = 600;
        wallet.maximum_input = 550;
        wallet.inputs[5] = claim.inputs[0].clone();
        assert!(quote_mixed_swaps(&claim, &wallet).unwrap_err().to_string().contains("repeat an OutPoint"));
    }

    #[test]
    fn native_plan_checks_the_payout_storage_and_funding_outpoints() {
        let mut claim = leg(3, Direction::BForA);
        claim.assets[0] = [0; 32];
        let other = leg(5, Direction::AForB);
        let mut wallet = WalletSwapLeg {
            inputs: other.inputs,
            pool: other.pool,
            balances: [600, 25],
            before: other.before,
            direction: Direction::AForB,
            output: 200,
            maximum_input: 550,
        };
        let storage = [OutPoint::new([7; 32].into(), 0), OutPoint::new([7; 32].into(), 1)];
        assert!(quote_mixed_native_swaps(&claim, &storage, &wallet).is_ok());
        let original = std::mem::replace(&mut wallet.inputs[3], storage[0].clone());
        assert!(quote_mixed_native_swaps(&claim, &storage, &wallet).unwrap_err().to_string().contains("repeat an OutPoint"));
        wallet.inputs[3] = original;
        claim.assets[0] = [8; 32];
        assert!(quote_mixed_native_swaps(&claim, &storage, &wallet).is_err());
    }

    #[test]
    fn native_route_reverses_the_quote_and_preserves_both_caps() -> Result<()> {
        let mut claim = leg(3, Direction::BForA);
        claim.assets[0] = [0; 32];
        let other = leg(5, Direction::AForB);
        let mut wallet = WalletSwapLeg {
            inputs: other.inputs,
            pool: other.pool,
            balances: [600, 25],
            before: other.before,
            direction: Direction::AForB,
            output: 200,
            maximum_input: 550,
        };
        let funding = [OutPoint::new([7; 32].into(), 0), OutPoint::new([7; 32].into(), 1)];
        let owners = [[8; 32]; 2];
        let destination = [9; 32];
        let (plan, sale, buy) = quote_claim_native_route(claim.clone(), &funding, &wallet, owners, destination)?;
        assert_eq!(sale.swap.amount_out, buy.swap.amount_in);
        assert_eq!(plan.output, buy.swap.amount_in);
        assert_eq!(wallet.balances[0], buy.balances[0] + sale.swap.amount_out);
        assert_eq!(buy.swap.amount_out, 200);
        assert!(quote_claim_native_route(claim.clone(), &funding, &wallet, [[8; 32], [9; 32]], destination).is_err());
        assert!(quote_claim_native_route(claim.clone(), &funding, &wallet, owners, claim.collateral).is_err());
        wallet.maximum_input = buy.swap.amount_in - 1;
        assert!(quote_claim_native_route(claim.clone(), &funding, &wallet, owners, destination).is_err());
        wallet.maximum_input += 1;
        claim.maximum_input = sale.swap.amount_in - 1;
        assert!(quote_claim_native_route(claim.clone(), &funding, &wallet, owners, destination).is_err());
        claim.maximum_input += 1;
        quote_claim_native_route(claim.clone(), &funding, &wallet, owners, destination)?;
        wallet.inputs[3] = funding[0].clone();
        assert!(quote_claim_native_route(claim, &funding, &wallet, owners, destination).is_err());
        Ok(())
    }

    #[test]
    fn native_intent_can_reprice_the_same_pool_under_the_original_cap() -> Result<()> {
        let mut claim = leg(3, Direction::BForA);
        claim.assets[0] = [0; 32];
        let other = leg(5, Direction::AForB);
        let wallet = WalletSwapLeg {
            inputs: other.inputs,
            pool: other.pool,
            balances: [600, 25],
            before: other.before,
            direction: Direction::AForB,
            output: 200,
            maximum_input: 550,
        };
        let storage = [OutPoint::new([7; 32].into(), 0), OutPoint::new([7; 32].into(), 1)];
        let intent = NativeMixedIntent::new(claim.clone(), storage.clone(), wallet.clone());
        let (_, old) = intent.quote(&claim, &storage, &wallet)?;
        let mut next = wallet.clone();
        next.before = quote::swap_exact_in(wallet.before, Direction::AForB, 10_000, 1)?.next;
        for (index, point) in next.inputs[..3].iter_mut().enumerate() {
            *point = OutPoint::new([8; 32].into(), index as u32);
        }
        let (_, rebuilt) = intent.quote(&claim, &storage, &next)?;
        assert!(rebuilt.swap.amount_in > old.swap.amount_in);
        assert_eq!(rebuilt.swap.amount_out, old.swap.amount_out);
        let mut strict = wallet;
        strict.maximum_input = old.swap.amount_in;
        let strict = NativeMixedIntent::new(claim.clone(), storage.clone(), strict);
        next.maximum_input = old.swap.amount_in;
        assert!(strict.quote(&claim, &storage, &next).is_err());
        next.maximum_input = 550;
        next.inputs[4] = OutPoint::new([9; 32].into(), 0);
        assert!(intent.quote(&claim, &storage, &next).is_err());
        Ok(())
    }
}
