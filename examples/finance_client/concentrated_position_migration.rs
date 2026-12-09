//! Quote a cross-deployment Position migration from two authenticated tick indexes.

use super::{
    concentrated_pool::{script_hash, Digest, PoolBalances, PoolKey},
    concentrated_positions::{FundingChange, MAX_AMOUNT, MAX_PRICE, MIN_PRICE},
    concentrated_range_settlement::{encode_range_tape, prepare_funding, range_receipt_fields, FundingExecution, PositionFunding},
    concentrated_settlement::{order_words, prepare_swap, settle_balance, STEPS},
    concentrated_swaps::{Amount, Direction, Request},
    concentrated_tick_index::TickIndex,
};
use ckb_types::{packed, prelude::*};

const MAGIC: [u8; 8] = *b"CSPR-V01";
const PERMIT_MAGIC: [u8; 8] = *b"CSPP-V01";
const MAX_CELL_DEPS: u64 = 32;
const HASH_COUNT: usize = 7;
const WORD_COUNT: usize = 13;
pub const ORDER_BYTES: usize = MAGIC.len() + HASH_COUNT * 32 + WORD_COUNT * 8 + 16;
pub const PERMIT_BYTES: usize = PERMIT_MAGIC.len() + 5 * 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rebalance {
    pub direction: Direction,
    pub amount: Amount,
    pub price_limit: u128,
    pub step_limit: usize,
}

impl Rebalance {
    fn request(self, fee_bps: u64) -> Request {
        Request { direction: self.direction, amount: self.amount, price_limit: self.price_limit, fee_bps, step_limit: self.step_limit }
    }

    fn valid(self) -> bool {
        let (_, specified, limit) = order_words(self.request(0));
        (1..=MAX_AMOUNT).contains(&specified)
            && limit <= MAX_AMOUNT
            && (1..=STEPS).contains(&self.step_limit)
            && (MIN_PRICE..=MAX_PRICE).contains(&self.price_limit)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Order {
    pub genesis: Digest,
    /// Source then destination. Both entries are full Script hashes.
    pub pools: [Digest; 2],
    pub positions: [Digest; 2],
    pub owner: Digest,
    pub policy_type: Digest,
    pub policy_dep_index: u64,
    pub withdraw: u64,
    pub deposit: u64,
    /// Both pools use the same canonical asset order.
    pub minimum_withdrawal: [u64; 2],
    pub maximum_deposit: [u64; 2],
    pub maximum_fee: u64,
    pub maximum_capacity_debit: u64,
    pub rebalance: Option<Rebalance>,
}

impl Order {
    fn identities(self) -> [Digest; HASH_COUNT] {
        let [source_pool, destination_pool] = self.pools;
        let [source_position, destination_position] = self.positions;
        [self.genesis, source_pool, destination_pool, source_position, destination_position, self.owner, self.policy_type]
    }

    fn valid(self) -> bool {
        self.identities().into_iter().all(|hash| hash != [0; 32])
            && self.pools[0] != self.pools[1]
            && self.positions[0] != self.positions[1]
            && self.policy_dep_index < MAX_CELL_DEPS
            && (1..=MAX_AMOUNT).contains(&self.withdraw)
            && (1..=MAX_AMOUNT).contains(&self.deposit)
            && self.minimum_withdrawal.into_iter().chain(self.maximum_deposit).all(|amount| amount <= MAX_AMOUNT)
            && self.rebalance.is_none_or(Rebalance::valid)
    }

    pub fn encode(self) -> Option<[u8; ORDER_BYTES]> {
        if !self.valid() {
            return None;
        }
        let mut result = [0; ORDER_BYTES];
        let (header, rest) = result.split_at_mut(MAGIC.len());
        let (identities, rest) = rest.split_at_mut(HASH_COUNT * 32);
        let (words, price_limit) = rest.split_at_mut(WORD_COUNT * 8);
        header.copy_from_slice(&MAGIC);
        for (target, hash) in identities.chunks_exact_mut(32).zip(self.identities()) {
            target.copy_from_slice(&hash);
        }
        let (mode, specified, limit, steps, price) = self.rebalance.map_or((0, 0, 0, 0, 0), |swap| {
            let (mode, specified, limit) = order_words(swap.request(0));
            (mode + 1, specified, limit, swap.step_limit as u64, swap.price_limit)
        });
        let [minimum_a, minimum_b] = self.minimum_withdrawal;
        let [maximum_a, maximum_b] = self.maximum_deposit;
        for (target, word) in words.chunks_exact_mut(8).zip([
            self.policy_dep_index,
            self.withdraw,
            self.deposit,
            minimum_a,
            minimum_b,
            maximum_a,
            maximum_b,
            self.maximum_fee,
            self.maximum_capacity_debit,
            mode,
            specified,
            limit,
            steps,
        ]) {
            target.copy_from_slice(&word.to_le_bytes());
        }
        price_limit.copy_from_slice(&price.to_le_bytes());
        Some(result)
    }

    pub fn permit_bytes(self) -> [u8; PERMIT_BYTES] {
        let mut bytes = [0; PERMIT_BYTES];
        let (header, bindings) = bytes.split_at_mut(PERMIT_MAGIC.len());
        header.copy_from_slice(&PERMIT_MAGIC);
        for (target, hash) in bindings.chunks_exact_mut(32).zip(self.identities()) {
            target.copy_from_slice(&hash);
        }
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; ORDER_BYTES] = bytes.try_into().ok()?;
        let (header, rest) = bytes.split_at(MAGIC.len());
        if header != MAGIC {
            return None;
        }
        let (identities, rest) = rest.split_at(HASH_COUNT * 32);
        let (words, price) = rest.split_at(WORD_COUNT * 8);
        let hashes: [Digest; HASH_COUNT] = std::array::from_fn(|index| identities[index * 32..][..32].try_into().unwrap());
        let [genesis, source_pool, destination_pool, source_position, destination_position, owner, policy_type] = hashes;
        let words: [u64; WORD_COUNT] = std::array::from_fn(|index| u64::from_le_bytes(words[index * 8..][..8].try_into().unwrap()));
        let [policy_dep_index, withdraw, deposit, min_a, min_b, max_a, max_b, maximum_fee, maximum_capacity_debit, mode, specified, limit, steps] =
            words;
        let price_limit = u128::from_le_bytes(price.try_into().ok()?);
        let rebalance = match mode {
            0 if [specified, limit, steps] == [0; 3] && price_limit == 0 => None,
            1..=4 => {
                let direction = if mode.is_multiple_of(2) { Direction::BToA } else { Direction::AToB };
                let amount = if mode <= 2 {
                    Amount::ExactInput { gross: specified, minimum_output: limit }
                } else {
                    Amount::ExactOutput { output: specified, maximum_input: limit }
                };
                Some(Rebalance { direction, amount, price_limit, step_limit: usize::try_from(steps).ok()? })
            }
            _ => return None,
        };
        let order = Self {
            genesis,
            pools: [source_pool, destination_pool],
            positions: [source_position, destination_position],
            owner,
            policy_type,
            policy_dep_index,
            withdraw,
            deposit,
            minimum_withdrawal: [min_a, min_b],
            maximum_deposit: [max_a, max_b],
            maximum_fee,
            maximum_capacity_debit,
            rebalance,
        };
        order.valid().then_some(order)
    }
}

/// State obtained from a live-cell resolver and complete tick history.
/// The quote checks the specified identities and roots before applying either
/// transition. Transaction assembly still resolves the concrete Cells.
pub struct Snapshot<'a> {
    pub key: &'a PoolKey,
    pub pool: &'a packed::Script,
    pub position: &'a packed::Script,
    /// Pool followed by its Position. Both coordinates are live inputs.
    pub predecessors: [packed::OutPoint; 2],
    pub funding: PositionFunding,
    pub balances: PoolBalances,
    pub ticks: TickIndex,
}

pub struct RebalanceExecution {
    pub balances: PoolBalances,
    pub amounts: [u64; 2],
    pub proof: Vec<u8>,
}

pub struct Quote {
    pub predecessors: [[packed::OutPoint; 2]; 2],
    pub withdrawal: FundingExecution,
    pub rebalance: Option<RebalanceExecution>,
    pub deposit: FundingExecution,
    pub tick_successors: [TickIndex; 2],
    pub refund: [u128; 2],
}

impl Quote {
    pub fn destination_tape(&self, order: Order, fee_bps: u64) -> Option<Vec<u8>> {
        let swap = order.rebalance?.request(fee_bps);
        let rebalance = self.rebalance.as_ref()?;
        Some(encode_range_tape(
            swap,
            self.withdrawal.principal,
            order.deposit,
            rebalance.balances,
            (0, None),
            &self.deposit,
            &rebalance.proof,
        ))
    }
}

pub fn migration_receipt_fields(
    order: Order,
    fee_bps: u64,
    funding_base: Digest,
    swap_code: Digest,
) -> Option<[(&'static str, Vec<u8>); 5]> {
    let swap = order.rebalance?.request(fee_bps);
    let mut fields = range_receipt_fields(order.pools[1], order.owner, swap, funding_base, swap_code);
    fields[2].1 = (20 + order_words(swap).0).to_le_bytes().to_vec();
    Some(fields)
}

#[derive(Debug, Eq, PartialEq)]
pub enum QuoteError {
    InvalidOrder,
    WrongIdentity,
    RepeatedPredecessor,
    SameDeployment,
    DifferentAssets,
    StaleTicks,
    Withdrawal,
    MinimumWithdrawal,
    Rebalance,
    Deposit,
    MaximumDeposit,
    InsufficientProceeds,
    RevisionOverflow,
}

pub fn quote(order: Order, [source, target]: [Snapshot<'_>; 2]) -> Result<Quote, QuoteError> {
    if !order.valid() {
        return Err(QuoteError::InvalidOrder);
    }
    for (index, snapshot) in [&source, &target].into_iter().enumerate() {
        let opening = snapshot.funding.opening;
        if snapshot.key.network != order.genesis
            || u8::from(snapshot.pool.hash_type()) != 4
            || u8::from(snapshot.position.hash_type()) != 4
            || script_hash(snapshot.pool) != order.pools[index]
            || script_hash(snapshot.position) != order.positions[index]
            || opening.pool != order.pools[index]
            || opening.owner != order.owner
        {
            return Err(QuoteError::WrongIdentity);
        }
        if !snapshot.ticks.matches(opening.pool, snapshot.balances.root) {
            return Err(QuoteError::StaleTicks);
        }
    }
    let predecessors = [source.predecessors, target.predecessors];
    let [[source_pool, source_position], [target_pool, target_position]] = &predecessors;
    let mut inputs = [source_pool, source_position, target_pool, target_position];
    inputs.sort_unstable_by(|left, right| left.as_slice().cmp(right.as_slice()));
    if inputs.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(QuoteError::RepeatedPredecessor);
    }
    if source.key.deployment == target.key.deployment {
        return Err(QuoteError::SameDeployment);
    }
    if source.key.assets != target.key.assets || script_hash(&source.key.assets[0]) >= script_hash(&source.key.assets[1]) {
        return Err(QuoteError::DifferentAssets);
    }
    let source_revision = source.balances.revision.checked_add(1).ok_or(QuoteError::RevisionOverflow)?;
    let destination_revision = target.balances.revision.checked_add(1).ok_or(QuoteError::RevisionOverflow)?;

    let mut withdrawal =
        prepare_funding(source.key.spacing, source.balances, &source.ticks, source.funding, FundingChange::Remove, order.withdraw)
            .ok_or(QuoteError::Withdrawal)?;
    if withdrawal.principal.into_iter().zip(order.minimum_withdrawal).any(|(actual, limit)| actual < u128::from(limit)) {
        return Err(QuoteError::MinimumWithdrawal);
    }
    withdrawal.balances.revision = source_revision;
    let source_ticks = source.ticks.apply_range_update(&withdrawal.update).ok_or(QuoteError::Withdrawal)?;

    let mut available = withdrawal.principal;
    let request = order.rebalance.map(|swap| swap.request(target.key.fee));
    let (rebalance, deposit_balances, deposit_ticks) = match request {
        Some(request) => {
            let swap = prepare_swap(order.pools[1], target.balances, target.ticks, request).ok_or(QuoteError::Rebalance)?;
            available = settle_balance(available, request, &swap).ok_or(QuoteError::InsufficientProceeds)?;
            let execution = RebalanceExecution { balances: swap.successor, amounts: [swap.input, swap.output], proof: swap.proof };
            (Some(execution), swap.successor, swap.index)
        }
        None => (None, target.balances, target.ticks),
    };
    let mut deposit =
        prepare_funding(target.key.spacing, deposit_balances, &deposit_ticks, target.funding, FundingChange::Add, order.deposit)
            .ok_or(QuoteError::Deposit)?;
    let destination_ticks = deposit_ticks.apply_range_update(&deposit.update).ok_or(QuoteError::Deposit)?;
    if deposit.principal.into_iter().zip(order.maximum_deposit).any(|(actual, limit)| actual > u128::from(limit)) {
        return Err(QuoteError::MaximumDeposit);
    }
    let [a, b] = std::array::from_fn(|asset| available[asset].checked_sub(deposit.principal[asset]));
    let refund = [a.ok_or(QuoteError::InsufficientProceeds)?, b.ok_or(QuoteError::InsufficientProceeds)?];
    deposit.balances.revision = destination_revision;
    Ok(Quote { predecessors, withdrawal, rebalance, deposit, tick_successors: [source_ticks, destination_ticks], refund })
}
