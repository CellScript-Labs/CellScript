//! Route quotes backed by the governed swap settlement planner.

use super::{ChainSnapshot, Costs, Identity, IndexedPool, PoolModel, Trade, Unavailable};
use crate::{
    concentrated_pool::PoolBalances,
    concentrated_settlement::prepare_treasury_swap,
    concentrated_swaps::{Amount, Direction, Request},
    concentrated_tick_index::TickIndex,
};
use ckb_types::packed::OutPoint;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FeeCustody {
    PositionFees,
    InPoolTreasury,
    IndependentTreasury,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeePolicyBinding {
    pub state: OutPoint,
    pub executable: OutPoint,
    pub revision: u64,
    pub share_bps: u64,
    pub custody: FeeCustody,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GovernedPricing {
    pub policy: FeePolicyBinding,
    pub request: Request,
    pub amounts: [u64; 2],
    pub successor: PoolBalances,
    pub protocol_fee: u128,
}

#[derive(Debug)]
pub struct GovernedBook<'a> {
    pub(crate) origin: ChainSnapshot,
    pub(crate) pool: Identity,
    pub(crate) predecessor: OutPoint,
    pub(crate) currencies: [Identity; 2],
    pub(crate) balances: PoolBalances,
    pub(crate) ticks: &'a TickIndex,
    pub(crate) rates: [u64; 2],
    pub(crate) limits: [u128; 2],
    pub(crate) step_limit: usize,
    pub(crate) policy: FeePolicyBinding,
}

impl GovernedBook<'_> {
    pub fn indexed_pool(&self, costs: Costs) -> IndexedPool<'_> {
        IndexedPool {
            identity: self.pool,
            predecessor: self.predecessor.clone(),
            currencies: self.currencies,
            model: PoolModel::Governed(self),
            costs,
        }
    }

    pub(super) fn unavailable(&self, origin: ChainSnapshot, pool: &IndexedPool<'_>) -> Option<Unavailable> {
        if !self.ticks.matches(pool.identity, self.balances.root) {
            return Some(Unavailable::IncompleteTickState);
        }
        (!origin.confirmed
            || self.origin != origin
            || self.pool != pool.identity
            || self.predecessor != pool.predecessor
            || self.currencies != pool.currencies)
            .then_some(Unavailable::IncompleteFeePolicyState)
    }

    pub(super) fn quote(&self, asset: Identity, trade: Trade) -> Option<GovernedPricing> {
        let side = self.currencies.iter().position(|currency| *currency == asset)?;
        let (amount, rate) = match trade {
            Trade::ExactInput { gross, minimum_output } => (Amount::ExactInput { gross, minimum_output }, self.rates[0]),
            Trade::ExactOutput { output, maximum_input } => (Amount::ExactOutput { output, maximum_input }, self.rates[1]),
        };
        let request = Request {
            direction: if side == 0 { Direction::AToB } else { Direction::BToA },
            amount,
            price_limit: self.limits[side],
            fee_bps: rate,
            step_limit: self.step_limit,
        };
        let plan = prepare_treasury_swap(
            self.pool,
            self.balances,
            self.ticks.clone(),
            request,
            self.policy.share_bps,
            self.policy.custody == FeeCustody::IndependentTreasury,
        )?;
        Some(GovernedPricing {
            policy: self.policy.clone(),
            request,
            amounts: [plan.input, plan.output],
            successor: plan.successor,
            protocol_fee: plan.protocol_fee,
        })
    }
}
