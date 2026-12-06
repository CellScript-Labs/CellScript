//! Quote a bounded withdrawal, optional swap and deposit.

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
    PolicyDependencyOutOfRange,
    DifferentCurrencies,
    RebalanceCurrency,
    InsufficientProceeds,
    MinimumNewShares,
    MissingRebalanceMarket,
    UnexpectedRebalanceMarket,
    InsufficientPrefunding { currency: ScriptHash, required: u128, supplied: u128 },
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

pub const MIGRATION_PLAN_BYTES: usize = 80;
pub const AUTHORIZED_PLAN_BYTES: usize = MIGRATION_PLAN_BYTES + 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationPolicy {
    pub genesis: ScriptHash,
    pub source_pool: ScriptHash,
    pub destination_pool: ScriptHash,
    pub source_code: ScriptHash,
    pub destination_code: ScriptHash,
}

impl MigrationPolicy {
    pub fn encode(self) -> [u8; 168] {
        let mut encoded = [0; 168];
        encoded[..8].copy_from_slice(b"CSPOL-V1");
        for (slot, hash) in encoded[8..].chunks_exact_mut(32).zip([
            self.genesis,
            self.source_pool,
            self.destination_pool,
            self.source_code,
            self.destination_code,
        ]) {
            slot.copy_from_slice(&hash);
        }
        encoded
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MigrationLimits {
    pub maximum_fee: u64,
    pub maximum_capacity_debit: u64,
}

#[derive(Debug, Clone)]
pub struct SamePoolPlan {
    pub predecessor: OutPoint,
    pub witness: [u8; MIGRATION_PLAN_BYTES],
    pub candidates: BatchQuote,
    pub returned: [u128; 2],
    pub minted: u128,
    pub closing_shares: u128,
}

pub fn quote_same_pool(
    snapshot: &PoolSnapshot,
    supplied_shares: u128,
    request: Request,
    limits: MigrationLimits,
) -> Result<SamePoolPlan, MigrationError> {
    let market = snapshot.market;
    let [minimum_a, minimum_b] = request.minimum_withdrawal;
    let withdrawn = quote::withdraw(market.state, request.shares_to_burn, minimum_a, minimum_b).map_err(MigrationError::Withdraw)?;
    let mut offered = [withdrawn.paid_a, withdrawn.paid_b];
    let operation = |action| Operation { owner: request.owner, pool: market.pool, action };
    let mut operations = vec![operation(Action::Withdraw { shares: request.shares_to_burn, minimum: request.minimum_withdrawal })];
    if let Some(rebalance) = request.rebalance {
        let sell = market.assets.iter().position(|asset| *asset == rebalance.currency_in).ok_or(MigrationError::RebalanceCurrency)?;
        let direction = if sell == 0 { Direction::AForB } else { Direction::BForA };
        if offered[sell] < rebalance.amount_in {
            return Err(MigrationError::InsufficientProceeds);
        }
        let quote = quote::swap_exact_in(withdrawn.next, direction, rebalance.amount_in, rebalance.minimum_output)
            .map_err(MigrationError::Rebalance)?;
        offered[sell] -= rebalance.amount_in;
        offered[1 - sell] = offered[1 - sell].checked_add(quote.amount_out).ok_or(MigrationError::Arithmetic)?;
        operations.push(operation(Action::SwapExactInput {
            direction,
            amount: rebalance.amount_in,
            minimum_output: rebalance.minimum_output,
        }));
    }
    let witness = encode_plan(*b"CSMIG-V1", market.assets, request, limits)?;
    operations.push(operation(Action::Deposit { offered, minimum_shares: request.minimum_new_shares }));
    let holdings = [Holding { owner: request.owner, asset: market.lp_asset, amount: supplied_shares }];
    let candidates = settlement_batch::quote_batch(&[market], &holdings, &operations).map_err(MigrationError::Batch)?;
    let deposit = candidates.steps.last().ok_or(MigrationError::Arithmetic)?;
    let minted = deposit.after.total_lp - deposit.before.total_lp;
    let amount = |asset| candidates.holdings().find(|holding| holding.asset == asset).map_or(0, |holding| holding.amount);
    let returned = market.assets.map(amount);
    let closing_shares = amount(market.lp_asset);
    Ok(SamePoolPlan { predecessor: snapshot.predecessor.clone(), witness, candidates, returned, minted, closing_shares })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetMigration {
    pub plan: MigrationPlan,
    pub witness: [u8; MIGRATION_PLAN_BYTES],
}

pub fn quote_target_migration(
    source: &PoolSnapshot,
    target: &PoolSnapshot,
    request: Request,
    limits: MigrationLimits,
) -> Result<TargetMigration, MigrationError> {
    let witness = encode_plan(*b"CSXMG-V1", target.market.assets, request, limits)?;
    let plan = quote_migration(source, target, request)?;
    Ok(TargetMigration { plan, witness })
}

pub fn quote_authorized_migration(
    source: &PoolSnapshot,
    target: &PoolSnapshot,
    request: Request,
    limits: MigrationLimits,
    policy_dependency_index: u64,
) -> Result<(MigrationPlan, [u8; AUTHORIZED_PLAN_BYTES]), MigrationError> {
    if policy_dependency_index >= 32 {
        return Err(MigrationError::PolicyDependencyOutOfRange);
    }
    let mut proof = [0; AUTHORIZED_PLAN_BYTES];
    proof[..MIGRATION_PLAN_BYTES].copy_from_slice(&encode_plan(*b"CSXPL-V1", target.market.assets, request, limits)?);
    proof[MIGRATION_PLAN_BYTES..].copy_from_slice(&policy_dependency_index.to_le_bytes());
    Ok((quote_migration(source, target, request)?, proof))
}

fn encode_plan(
    magic: [u8; 8],
    asset_order: [ScriptHash; 2],
    request: Request,
    limits: MigrationLimits,
) -> Result<[u8; MIGRATION_PLAN_BYTES], MigrationError> {
    if request.minimum_new_shares == 0 {
        return Err(MigrationError::MinimumNewShares);
    }
    let [minimum_a, minimum_b] = request.minimum_withdrawal;
    let swap = if let Some(rebalance) = request.rebalance {
        let sell = asset_order.iter().position(|asset| *asset == rebalance.currency_in).ok_or(MigrationError::RebalanceCurrency)?;
        [sell as u64 + 1, word(rebalance.amount_in)?, word(rebalance.minimum_output)?]
    } else {
        [0; 3]
    };
    let words = [
        u64::from_le_bytes(magic),
        swap[0],
        word(request.shares_to_burn)?,
        word(minimum_a)?,
        word(minimum_b)?,
        swap[1],
        swap[2],
        word(request.minimum_new_shares)?,
        limits.maximum_fee,
        limits.maximum_capacity_debit,
    ];
    let mut witness = [0; MIGRATION_PLAN_BYTES];
    for (slot, value) in witness.chunks_exact_mut(8).zip(words) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    Ok(witness)
}

fn word(value: u128) -> Result<u64, MigrationError> {
    u64::try_from(value).map_err(|_| MigrationError::Arithmetic)
}

pub fn quote_migration(source: &PoolSnapshot, target: &PoolSnapshot, request: Request) -> Result<MigrationPlan, MigrationError> {
    quote_plan(source, target, None, request)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FundedMigration {
    pub plan: MigrationPlan,
    pub rebalance_predecessor: Option<OutPoint>,
    /// Gross token amounts needed in existing wallet Cells, in destination currency order.
    pub prefunding: [u128; 2],
}

/// Compose existing pool entries in one transaction with distinct predecessors.
/// Every deposit maximum and any rebalance input must already exist in wallet
/// Cells. The returned withdrawals and swap proceeds settle to the same wallet.
pub fn quote_funded_migration(
    source: &PoolSnapshot,
    target: &PoolSnapshot,
    rebalance: Option<&PoolSnapshot>,
    request: Request,
    available: [u128; 2],
) -> Result<FundedMigration, MigrationError> {
    match (request.rebalance, rebalance) {
        (Some(_), None) => return Err(MigrationError::MissingRebalanceMarket),
        (None, Some(_)) => return Err(MigrationError::UnexpectedRebalanceMarket),
        _ => {}
    }
    let plan = quote_plan(source, target, rebalance, request)?;
    let offered = match plan.candidates.steps.last().map(|step| step.operation.action) {
        Some(Action::Deposit { offered, .. }) => offered,
        _ => return Err(MigrationError::Arithmetic),
    };
    let mut prefunding = offered;
    if let Some(swap) = request.rebalance {
        let input =
            target.market.assets.iter().position(|asset| *asset == swap.currency_in).ok_or(MigrationError::RebalanceCurrency)?;
        prefunding[input] = prefunding[input].checked_add(swap.amount_in).ok_or(MigrationError::Arithmetic)?;
    }
    for (index, (&required, supplied)) in prefunding.iter().zip(available).enumerate() {
        if required > supplied {
            return Err(MigrationError::InsufficientPrefunding { currency: target.market.assets[index], required, supplied });
        }
    }
    Ok(FundedMigration { plan, rebalance_predecessor: rebalance.map(|snapshot| snapshot.predecessor.clone()), prefunding })
}

fn quote_plan(
    source: &PoolSnapshot,
    target: &PoolSnapshot,
    rebalance: Option<&PoolSnapshot>,
    request: Request,
) -> Result<MigrationPlan, MigrationError> {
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
    let mut markets = vec![from, to];
    if let Some(snapshot) = rebalance {
        if [from.pool, to.pool].contains(&snapshot.market.pool)
            || snapshot.predecessor == source.predecessor
            || snapshot.predecessor == target.predecessor
        {
            return Err(MigrationError::RepeatedPool);
        }
        if snapshot.market.assets != shared && snapshot.market.assets != [shared[1], shared[0]] {
            return Err(MigrationError::DifferentCurrencies);
        }
        markets.push(snapshot.market);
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
        let venue = rebalance.map_or(to, |snapshot| snapshot.market);
        let direction = if venue.assets[0] == balance.currency_in { Direction::AForB } else { Direction::BForA };
        let swapped = quote::swap_exact_in(venue.state, direction, balance.amount_in, balance.minimum_output)
            .map_err(MigrationError::Rebalance)?;
        offered[input] -= swapped.amount_in;
        offered[1 - input] = offered[1 - input].checked_add(swapped.amount_out).ok_or(MigrationError::Arithmetic)?;
        plan.push(operation(
            venue.pool,
            Action::SwapExactInput { direction, amount: balance.amount_in, minimum_output: balance.minimum_output },
        ));
    }
    plan.push(operation(to.pool, Action::Deposit { offered, minimum_shares: request.minimum_new_shares }));
    let funded = [Holding { owner: request.owner, asset: from.lp_asset, amount: request.shares_to_burn }];
    let candidates = settlement_batch::quote_batch(&markets, &funded, &plan).map_err(MigrationError::Batch)?;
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
