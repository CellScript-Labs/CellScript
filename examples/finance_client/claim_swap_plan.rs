//! Exact-output quotes for a bounded set of disjoint Claim redemptions.

use crate::quote::{self, Direction, PoolState, SwapQuote};
use anyhow::{ensure, Result};
use ckb_types::packed::OutPoint;
use std::collections::HashSet;

pub const MAX_LEGS: usize = 2;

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
            let sold = if leg.direction == Direction::AForB { 0 } else { 1 };
            ensure!(leg.assets[sold] == leg.collateral, "claim does not fund the sold asset");
            ensure!(leg.maximum_input <= leg.balance, "maximum input exceeds the live claim balance");
            let swap = quote::swap_exact_out(leg.before, leg.direction, leg.output, leg.maximum_input)?;
            Ok(ClaimSwapQuote { remaining_claim: leg.balance - swap.amount_in, maximum_input: leg.maximum_input, swap })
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
}
