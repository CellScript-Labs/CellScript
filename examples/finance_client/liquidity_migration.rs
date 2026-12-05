//! Preview a bounded withdrawal, optional swap and deposit across two pools.

use super::{
    quote::{self, Direction, QuoteError},
    settlement_batch::{self, Action, BatchError, BatchQuote, Holding, Market, Operation, ScriptHash},
};
use ckb_types::packed::OutPoint;

#[derive(Debug, Clone)]
pub struct PoolSnapshot {
    pub predecessor: OutPoint,
    pub market: Market,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rebalance {
    pub currency_in: ScriptHash,
    pub amount_in: u128,
    pub minimum_output: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub owner: ScriptHash,
    pub shares_to_burn: u128,
    pub minimum_withdrawal: [u128; 2],
    pub minimum_new_shares: u128,
    pub rebalance: Option<Rebalance>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationError {
    RepeatedPool,
    DifferentCurrencies,
    RebalanceCurrency,
    InsufficientProceeds,
    Arithmetic,
    Withdraw(QuoteError),
    Rebalance(QuoteError),
    Batch(BatchError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationPlan {
    pub predecessors: [OutPoint; 2],
    pub candidates: BatchQuote,
    /// Currency order follows the destination market.
    pub returned: [u128; 2],
    pub new_shares: u128,
}

pub fn quote_migration(source: &PoolSnapshot, target: &PoolSnapshot, request: Request) -> Result<MigrationPlan, MigrationError> {
    let from = source.market;
    let to = target.market;
    if from.pool == to.pool || source.predecessor == target.predecessor {
        return Err(MigrationError::RepeatedPool);
    }
    let reversed = from.assets[0] != to.assets[0];
    let shared = if reversed { [from.assets[1], from.assets[0]] } else { from.assets };
    if shared != to.assets || shared[0] == shared[1] {
        return Err(MigrationError::DifferentCurrencies);
    }
    let [minimum_a, minimum_b] = request.minimum_withdrawal;
    let removed = quote::withdraw(from.state, request.shares_to_burn, minimum_a, minimum_b).map_err(MigrationError::Withdraw)?;
    let mut offered = if reversed { [removed.paid_b, removed.paid_a] } else { [removed.paid_a, removed.paid_b] };
    let operation = |pool, action| Operation { owner: request.owner, pool, action };
    let mut plan =
        vec![operation(from.pool, Action::Withdraw { shares: request.shares_to_burn, minimum: request.minimum_withdrawal })];
    if let Some(balance) = request.rebalance {
        let input = to.assets.iter().position(|asset| *asset == balance.currency_in).ok_or(MigrationError::RebalanceCurrency)?;
        if balance.amount_in > offered[input] {
            return Err(MigrationError::InsufficientProceeds);
        }
        let direction = if input == 0 { Direction::AForB } else { Direction::BForA };
        let swapped =
            quote::swap_exact_in(to.state, direction, balance.amount_in, balance.minimum_output).map_err(MigrationError::Rebalance)?;
        offered[input] -= swapped.amount_in;
        offered[1 - input] = offered[1 - input].checked_add(swapped.amount_out).ok_or(MigrationError::Arithmetic)?;
        plan.push(operation(
            to.pool,
            Action::SwapExactInput { direction, amount: balance.amount_in, minimum_output: balance.minimum_output },
        ));
    }
    plan.push(operation(to.pool, Action::Deposit { offered, minimum_shares: request.minimum_new_shares }));
    let funded = [Holding { owner: request.owner, asset: from.lp_asset, amount: request.shares_to_burn }];
    let candidates = settlement_batch::quote_batch(&[from, to], &funded, &plan).map_err(MigrationError::Batch)?;
    let mut returned = [0; 2];
    let mut new_shares = 0;
    for holding in candidates.holdings() {
        if let Some(index) = to.assets.iter().position(|asset| *asset == holding.asset) {
            returned[index] = holding.amount;
        } else if holding.asset == to.lp_asset {
            new_shares = holding.amount;
        }
    }
    Ok(MigrationPlan { predecessors: [source.predecessor.clone(), target.predecessor.clone()], candidates, returned, new_shares })
}
