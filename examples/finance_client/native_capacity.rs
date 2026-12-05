//! Native CKB capacity budgets and quotes for a CKB/token reserve pair.

use super::quote::{self, Direction, PoolState, QuoteError, SwapQuote};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;
use ckb_types::{
    core::{Capacity, TransactionView},
    packed::CellOutput,
    prelude::*,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CapacityAmounts {
    pub total: u64,
    pub occupied: u64,
    pub available: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LockAmounts {
    pub inputs: CapacityAmounts,
    pub outputs: CapacityAmounts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapacityReport {
    pub inputs: CapacityAmounts,
    pub outputs: CapacityAmounts,
    pub fee: u64,
    pub by_lock: BTreeMap<[u8; 32], LockAmounts>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapacityError {
    OutputDataCount,
    InputCount,
    InputOutPoint { index: usize },
    DuplicateInput { index: usize },
    Arithmetic,
    BelowOccupied { total: u64, occupied: u64 },
    Budget,
    StorageBelowOccupied { storage: u64, occupied: u64 },
    ReserveCommitments,
}

fn occupied(output: &CellOutput, data_size: usize) -> Result<u64, CapacityError> {
    let data = Capacity::bytes(data_size).map_err(|_| CapacityError::Arithmetic)?;
    output.occupied_capacity(data).map(|value| value.as_u64()).map_err(|_| CapacityError::Arithmetic)
}

pub fn measure(output: &CellOutput, data_size: usize) -> Result<CapacityAmounts, CapacityError> {
    let total = u64::from(output.capacity());
    let occupied = occupied(output, data_size)?;
    let available = total.checked_sub(occupied).ok_or(CapacityError::BelowOccupied { total, occupied })?;
    Ok(CapacityAmounts { total, occupied, available })
}

impl CapacityAmounts {
    fn add(&mut self, value: Self) -> Result<(), CapacityError> {
        let sum = |left: u64, right: u64| left.checked_add(right).ok_or(CapacityError::Arithmetic);
        *self = Self {
            total: sum(self.total, value.total)?,
            occupied: sum(self.occupied, value.occupied)?,
            available: sum(self.available, value.available)?,
        };
        Ok(())
    }
}

/// Summarize the candidate bytes and matching input observations.
pub fn capacity_report(tx: &TransactionView, inputs: &[ProtocolBundleLiveCellObservation]) -> Result<CapacityReport, CapacityError> {
    if tx.inputs().len() != inputs.len() {
        return Err(CapacityError::InputCount);
    }
    if tx.outputs().len() != tx.outputs_data().len() {
        return Err(CapacityError::OutputDataCount);
    }
    let mut before = CapacityAmounts::default();
    let mut after = CapacityAmounts::default();
    let mut by_lock = BTreeMap::<[u8; 32], LockAmounts>::new();
    let mut seen = BTreeSet::new();
    for (index, (input, resolved)) in tx.inputs().into_iter().zip(inputs).enumerate() {
        if input.previous_output() != resolved.out_point {
            return Err(CapacityError::InputOutPoint { index });
        }
        if !seen.insert(resolved.out_point.as_slice().to_vec()) {
            return Err(CapacityError::DuplicateInput { index });
        }
        let amount = measure(&resolved.output, resolved.data.len())?;
        let owner = resolved.output.lock().calc_script_hash().unpack();
        before.add(amount)?;
        by_lock.entry(owner).or_default().inputs.add(amount)?;
    }
    for (output, data) in tx.outputs().into_iter().zip(tx.outputs_data()) {
        let amount = measure(&output, data.raw_data().len())?;
        let owner = output.lock().calc_script_hash().unpack();
        after.add(amount)?;
        by_lock.entry(owner).or_default().outputs.add(amount)?;
    }
    let fee = before.total.checked_sub(after.total).ok_or(CapacityError::Budget)?;
    Ok(CapacityReport { inputs: before, outputs: after, fee, by_lock })
}

/// Budget the change Cell after the declared payments and exact network fee.
pub fn quote_change(
    input_total: u64,
    outputs: impl IntoIterator<Item = (CellOutput, usize)>,
    fee: u64,
    change_shape: &CellOutput,
    change_data_size: usize,
) -> Result<Option<u64>, CapacityError> {
    let mut remaining = input_total.checked_sub(fee).ok_or(CapacityError::Budget)?;
    for (output, data_size) in outputs {
        remaining = remaining.checked_sub(measure(&output, data_size)?.total).ok_or(CapacityError::Budget)?;
    }
    if remaining == 0 {
        return Ok(None);
    }
    let occupied = occupied(change_shape, change_data_size)?;
    if remaining < occupied {
        return Err(CapacityError::BelowOccupied { total: remaining, occupied });
    }
    Ok(Some(remaining))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReserveCommitments {
    pub storage_deposit: u64,
    pub claims: u64,
    pub fees: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeReserve {
    physical: CapacityAmounts,
    commitments: ReserveCommitments,
    tradable: u64,
}

impl NativeReserve {
    pub fn from_cell(output: &CellOutput, data_size: usize, commitments: ReserveCommitments) -> Result<Self, CapacityError> {
        let physical = measure(output, data_size)?;
        let reserved = reserved(physical.occupied, commitments)?;
        let tradable = physical.total.checked_sub(reserved).ok_or(CapacityError::ReserveCommitments)?;
        Ok(Self { physical, commitments, tradable })
    }

    pub fn physical(self) -> CapacityAmounts {
        self.physical
    }

    pub fn commitments(self) -> ReserveCommitments {
        self.commitments
    }

    pub fn tradable(self) -> u64 {
        self.tradable
    }

    /// Quote the total Cell capacity for the same principal with a new shape and deposit.
    pub fn storage_budget(self, shape: &CellOutput, data_size: usize, storage_deposit: u64) -> Result<Self, CapacityError> {
        let occupied = occupied(shape, data_size)?;
        let commitments = ReserveCommitments { storage_deposit, ..self.commitments };
        Self::from_principal(self.tradable, occupied, commitments)
    }

    fn with_quoted_principal(self, principal: u128) -> Result<Self, NativeQuoteError> {
        let tradable = u64::try_from(principal).map_err(|_| NativeQuoteError::Capacity(CapacityError::Arithmetic))?;
        Self::from_principal(tradable, self.physical.occupied, self.commitments).map_err(NativeQuoteError::Capacity)
    }

    fn from_principal(tradable: u64, occupied: u64, commitments: ReserveCommitments) -> Result<Self, CapacityError> {
        let total = reserved(occupied, commitments)?.checked_add(tradable).ok_or(CapacityError::Arithmetic)?;
        let physical = CapacityAmounts { total, occupied, available: total - occupied };
        Ok(Self { physical, commitments, tradable })
    }
}

fn reserved(occupied: u64, commitments: ReserveCommitments) -> Result<u64, CapacityError> {
    if commitments.storage_deposit < occupied {
        return Err(CapacityError::StorageBelowOccupied { storage: commitments.storage_deposit, occupied });
    }
    commitments
        .storage_deposit
        .checked_add(commitments.claims)
        .and_then(|value| value.checked_add(commitments.fees))
        .ok_or(CapacityError::Arithmetic)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmountMode {
    ExactInput { input: u128, minimum_output: u128 },
    ExactOutput { output: u128, maximum_input: u128 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeQuote {
    pub swap: SwapQuote,
    pub reserve: NativeReserve,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeQuoteError {
    Quote(QuoteError),
    Capacity(CapacityError),
}

/// In this pair asset A is native CKB and asset B is the typed token.
pub fn quote_native_swap(
    native: NativeReserve,
    token_inventory: u128,
    total_lp: u128,
    fee_bps: u64,
    direction: Direction,
    mode: AmountMode,
) -> Result<NativeQuote, NativeQuoteError> {
    let pool = PoolState { reserve_a: u128::from(native.tradable), reserve_b: token_inventory, total_lp, fee_bps };
    let swap = match mode {
        AmountMode::ExactInput { input, minimum_output } => quote::swap_exact_in(pool, direction, input, minimum_output),
        AmountMode::ExactOutput { output, maximum_input } => quote::swap_exact_out(pool, direction, output, maximum_input),
    }
    .map_err(NativeQuoteError::Quote)?;
    Ok(NativeQuote { swap, reserve: native.with_quoted_principal(swap.next.reserve_a)? })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiquidityChange {
    Deposit { offered: [u128; 2], minimum_shares: u128 },
    Withdraw { shares: u128, minimum: [u128; 2] },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiquidityQuote {
    Deposit(quote::DepositQuote),
    Withdraw(quote::WithdrawQuote),
}

pub fn quote_native_liquidity(
    native: NativeReserve,
    token_inventory: u128,
    total_lp: u128,
    fee_bps: u64,
    change: LiquidityChange,
) -> Result<(LiquidityQuote, NativeReserve), NativeQuoteError> {
    let pool = PoolState { reserve_a: u128::from(native.tradable), reserve_b: token_inventory, total_lp, fee_bps };
    let (quote, next) = match change {
        LiquidityChange::Deposit { offered, minimum_shares } => {
            let fit = quote::deposit(pool, offered[0], offered[1], minimum_shares).map_err(NativeQuoteError::Quote)?;
            (LiquidityQuote::Deposit(fit), fit.next)
        }
        LiquidityChange::Withdraw { shares, minimum } => {
            let return_value = quote::withdraw(pool, shares, minimum[0], minimum[1]).map_err(NativeQuoteError::Quote)?;
            (LiquidityQuote::Withdraw(return_value), return_value.next)
        }
    };
    Ok((quote, native.with_quoted_principal(next.reserve_a)?))
}
