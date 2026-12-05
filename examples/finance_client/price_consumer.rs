//! Wallet policy for an exact-input A-for-B swap using a reconstructed TWAP.

use super::{
    cell_index::BlockRef,
    pool_history::{HistoryWindow, Market, PoolHistory, PoolHistoryError, PoolPriceQuote},
    price_history::HistoryError,
};
use ckb_types::packed::OutPoint;

const BPS: u128 = 10_000;
const Q32: u128 = 1 << 32;

#[derive(Clone, Copy, Debug)]
pub struct ConsumerPolicy {
    pub lookback_millis: u64,
    pub max_window_age_millis: u64,
    pub max_tip_lag_millis: u64,
    pub max_sample_gap_millis: u64,
    pub min_segments: usize,
    pub min_mean_depth: u64,
    pub max_discount_bps: u16,
}

#[derive(Clone, Copy)]
pub struct Execution<'a> {
    pub market: Market,
    pub predecessor: &'a OutPoint,
    pub tip: BlockRef,
    pub now_millis: u64,
    pub window_end_millis: u64,
    pub input: u128,
    pub quoted_output: u128,
}

#[derive(Debug, Eq, PartialEq)]
pub struct CheckedPrice {
    pub reference: PoolPriceQuote,
    pub minimum_output: u128,
}

#[derive(Debug, Eq, PartialEq)]
pub enum ConsumerError {
    InvalidPolicy,
    InvalidAmount,
    WrongMarket,
    WrongPredecessor,
    WindowExpired,
    History(PoolHistoryError),
    InsufficientSegments { actual: usize },
    InsufficientDepth { actual: u64 },
    OutputBelowFloor { minimum: u128, quoted: u128 },
    ArithmeticOverflow,
}

pub fn check_a_for_b(history: &PoolHistory, policy: ConsumerPolicy, execution: Execution<'_>) -> Result<CheckedPrice, ConsumerError> {
    if policy.lookback_millis == 0
        || policy.max_sample_gap_millis == 0
        || policy.min_segments == 0
        || policy.min_mean_depth == 0
        || u128::from(policy.max_discount_bps) >= BPS
    {
        return Err(ConsumerError::InvalidPolicy);
    }
    if execution.input == 0 || execution.quoted_output == 0 {
        return Err(ConsumerError::InvalidAmount);
    }
    if execution.market != history.market() || execution.market.assets[0] == execution.market.assets[1] {
        return Err(ConsumerError::WrongMarket);
    }
    let clock_error = ConsumerError::History(PoolHistoryError::History(HistoryError::ClockOrder));
    let age = execution.now_millis.checked_sub(execution.window_end_millis).ok_or(clock_error)?;
    if age > policy.max_window_age_millis {
        return Err(ConsumerError::WindowExpired);
    }
    let start_millis = execution
        .window_end_millis
        .checked_sub(policy.lookback_millis)
        .ok_or(ConsumerError::History(PoolHistoryError::History(HistoryError::Window)))?;
    let reference = history
        .quote_window(
            execution.tip,
            HistoryWindow {
                start_millis,
                end_millis: execution.window_end_millis,
                now_millis: execution.now_millis,
                max_tip_lag_millis: policy.max_tip_lag_millis,
                max_sample_gap_millis: Some(policy.max_sample_gap_millis),
            },
        )
        .map_err(ConsumerError::History)?;
    if !history.samples().back().is_some_and(|sample| &sample.state == execution.predecessor) {
        return Err(ConsumerError::WrongPredecessor);
    }
    if reference.segments < policy.min_segments {
        return Err(ConsumerError::InsufficientSegments { actual: reference.segments });
    }
    if reference.mean_geometric_depth < policy.min_mean_depth {
        return Err(ConsumerError::InsufficientDepth { actual: reference.mean_geometric_depth });
    }
    let scaled = execution
        .input
        .checked_mul(u128::from(reference.price_b_per_a_q32))
        .and_then(|value| value.checked_mul(BPS - u128::from(policy.max_discount_bps)))
        .ok_or(ConsumerError::ArithmeticOverflow)?;
    let minimum_output = scaled.div_ceil(Q32 * BPS);
    if execution.quoted_output < minimum_output {
        return Err(ConsumerError::OutputBelowFloor { minimum: minimum_output, quoted: execution.quoted_output });
    }
    Ok(CheckedPrice { reference, minimum_output })
}
