//! Ordered settlement estimates over supplied constant-product pool snapshots.

use super::quote::{self, Direction, PoolState, QuoteError};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_OPERATIONS: usize = 32;
pub type ScriptHash = [u8; 32];
type WalletAsset = (ScriptHash, ScriptHash);
type Wallets = BTreeMap<WalletAsset, u128>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Market {
    pub pool: ScriptHash,
    pub assets: [ScriptHash; 2],
    pub lp_asset: ScriptHash,
    pub state: PoolState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holding {
    pub owner: ScriptHash,
    pub asset: ScriptHash,
    pub amount: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Operation {
    pub owner: ScriptHash,
    pub pool: ScriptHash,
    pub action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    SwapExactInput { direction: Direction, amount: u128, minimum_output: u128 },
    SwapExactOutput { direction: Direction, output: u128, maximum_input: u128 },
    Deposit { offered: [u128; 2], minimum_shares: u128 },
    Withdraw { shares: u128, minimum: [u128; 2] },
    Donation { amounts: [u128; 2] },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetAmount {
    Debit(u128),
    Credit(u128),
    Unchanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalletChange {
    pub owner: ScriptHash,
    pub asset: ScriptHash,
    pub net: NetAmount,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchError {
    OperationCount(usize),
    DuplicatePool(ScriptHash),
    InvalidMarketAssets(ScriptHash),
    DuplicateHolding { owner: ScriptHash, asset: ScriptHash },
    UnknownPool { step: usize, pool: ScriptHash },
    Quote { step: usize, cause: QuoteError },
    Arithmetic { step: usize },
    InsufficientWallet { step: usize, owner: ScriptHash, asset: ScriptHash, available: u128, debit: u128 },
    WalletMismatch,
    MarketMismatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchStep {
    pub operation: Operation,
    pub before: PoolState,
    pub after: PoolState,
    pub postings: [WalletChange; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchQuote {
    pub steps: Vec<BatchStep>,
    markets: BTreeMap<ScriptHash, Market>,
    wallets: Wallets,
    net: Vec<WalletChange>,
}

impl BatchQuote {
    pub fn net_changes(&self) -> &[WalletChange] {
        &self.net
    }

    pub fn markets(&self) -> impl Iterator<Item = &Market> {
        self.markets.values()
    }

    pub fn holdings(&self) -> impl Iterator<Item = Holding> + '_ {
        self.wallets.iter().map(|(&(owner, asset), &amount)| Holding { owner, asset, amount })
    }

    /// Compare an observed closing snapshot for the supplied batch scope.
    pub fn reconcile(&self, observed_markets: &[Market], observed_holdings: &[Holding]) -> Result<(), BatchError> {
        if market_index(observed_markets)? != self.markets {
            return Err(BatchError::MarketMismatch);
        }
        if wallet_index(observed_holdings)? != self.wallets {
            return Err(BatchError::WalletMismatch);
        }
        Ok(())
    }
}

fn market_index(markets: &[Market]) -> Result<BTreeMap<ScriptHash, Market>, BatchError> {
    let mut index = BTreeMap::new();
    let mut share_assets = BTreeSet::new();
    for &market in markets {
        if index.insert(market.pool, market).is_some() {
            return Err(BatchError::DuplicatePool(market.pool));
        }
        if market.assets[0] == market.assets[1] || market.assets.contains(&market.lp_asset) || !share_assets.insert(market.lp_asset) {
            return Err(BatchError::InvalidMarketAssets(market.pool));
        }
    }
    Ok(index)
}

fn wallet_index(holdings: &[Holding]) -> Result<Wallets, BatchError> {
    let mut wallets = Wallets::new();
    for &Holding { owner, asset, amount } in holdings {
        if wallets.insert((owner, asset), amount).is_some() {
            return Err(BatchError::DuplicateHolding { owner, asset });
        }
    }
    wallets.retain(|_, balance| *balance != 0);
    Ok(wallets)
}

fn difference(before: u128, after: u128) -> NetAmount {
    match before.cmp(&after) {
        std::cmp::Ordering::Less => NetAmount::Credit(after - before),
        std::cmp::Ordering::Equal => NetAmount::Unchanged,
        std::cmp::Ordering::Greater => NetAmount::Debit(before - after),
    }
}

fn quote_market(before: PoolState, action: Action) -> Result<PoolState, QuoteError> {
    match action {
        Action::SwapExactInput { direction, amount, minimum_output } => {
            Ok(quote::swap_exact_in(before, direction, amount, minimum_output)?.next)
        }
        Action::SwapExactOutput { direction, output, maximum_input } => {
            Ok(quote::swap_exact_out(before, direction, output, maximum_input)?.next)
        }
        Action::Deposit { offered, minimum_shares } => Ok(quote::deposit(before, offered[0], offered[1], minimum_shares)?.next),
        Action::Withdraw { shares, minimum } => Ok(quote::withdraw(before, shares, minimum[0], minimum[1])?.next),
        Action::Donation { amounts } => {
            before.validate()?;
            if amounts == [0; 2] {
                return Err(QuoteError::ZeroAmount("donation"));
            }
            PoolState {
                reserve_a: before.reserve_a.checked_add(amounts[0]).ok_or(QuoteError::ArithmeticOverflow("donation A"))?,
                reserve_b: before.reserve_b.checked_add(amounts[1]).ok_or(QuoteError::ArithmeticOverflow("donation B"))?,
                ..before
            }
            .validate()
        }
    }
}

fn post(wallets: &mut Wallets, posting: WalletChange, step: usize) -> Result<(), BatchError> {
    let WalletChange { owner, asset, net } = posting;
    let key = (owner, asset);
    let available = wallets.get(&key).copied().unwrap_or(0);
    let amount = match net {
        NetAmount::Debit(debit) => {
            available.checked_sub(debit).ok_or(BatchError::InsufficientWallet { step, owner, asset, available, debit })?
        }
        NetAmount::Credit(credit) => available.checked_add(credit).ok_or(BatchError::Arithmetic { step })?,
        NetAmount::Unchanged => return Ok(()),
    };
    if amount == 0 {
        wallets.remove(&key);
    } else {
        wallets.insert(key, amount);
    }
    Ok(())
}

/// Apply each quote to the latest logical snapshot in the caller's sequence.
pub fn quote_batch(markets: &[Market], holdings: &[Holding], operations: &[Operation]) -> Result<BatchQuote, BatchError> {
    if !(1..=MAX_OPERATIONS).contains(&operations.len()) {
        return Err(BatchError::OperationCount(operations.len()));
    }
    let mut markets = market_index(markets)?;
    let opening = wallet_index(holdings)?;
    let mut wallets = opening.clone();
    let mut steps = Vec::with_capacity(operations.len());
    for (step, &operation) in operations.iter().enumerate() {
        let market = markets.get_mut(&operation.pool).ok_or(BatchError::UnknownPool { step, pool: operation.pool })?;
        let before = market.state;
        let after = quote_market(before, operation.action).map_err(|cause| BatchError::Quote { step, cause })?;
        let posting = |asset, net| WalletChange { owner: operation.owner, asset, net };
        let postings = [
            posting(market.assets[0], difference(after.reserve_a, before.reserve_a)),
            posting(market.assets[1], difference(after.reserve_b, before.reserve_b)),
            posting(market.lp_asset, difference(before.total_lp, after.total_lp)),
        ];
        for change in postings {
            post(&mut wallets, change, step)?;
        }
        market.state = after;
        steps.push(BatchStep { operation, before, after, postings });
    }
    let keys = opening.keys().chain(wallets.keys()).copied().collect::<BTreeSet<_>>();
    let net = keys
        .into_iter()
        .filter_map(|(owner, asset)| {
            let key = (owner, asset);
            let amount = |balances: &Wallets| balances.get(&key).copied().unwrap_or(0);
            let net = difference(amount(&opening), amount(&wallets));
            (net != NetAmount::Unchanged).then_some(WalletChange { owner, asset, net })
        })
        .collect();
    Ok(BatchQuote { steps, markets, wallets, net })
}
