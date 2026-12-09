//! Wallet price limits derived from authenticated pool history.

use super::{
    cell_index::{BlockRef, Hash},
    concentrated_history::{ConcentratedHistory, ConcentratedQuote},
    concentrated_swaps::{Amount, Direction},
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

#[derive(Clone, Copy)]
pub struct ConcentratedExecution<'a> {
    pub execution: Execution<'a>,
    pub currencies: [Hash; 2],
    pub tick_root: Hash,
    pub amount: Amount,
}

#[derive(Debug, Eq, PartialEq)]
pub struct CheckedConcentratedPrice {
    pub reference: ConcentratedQuote,
    pub amount: Amount,
}

#[derive(Debug, Eq, PartialEq)]
pub enum ConsumerError {
    InvalidPolicy,
    InvalidAmount,
    WrongMarket,
    WrongPredecessor,
    WrongTickRoot,
    WindowExpired,
    History(PoolHistoryError),
    InsufficientSegments { actual: usize },
    InsufficientDepth { actual: u64 },
    OutputBelowFloor { minimum: u128, quoted: u128 },
    ArithmeticOverflow,
}

pub fn check_a_for_b(history: &PoolHistory, policy: ConsumerPolicy, execution: Execution<'_>) -> Result<CheckedPrice, ConsumerError> {
    validate(policy, execution)?;
    if execution.market != history.market() || execution.market.assets[0] == execution.market.assets[1] {
        return Err(ConsumerError::WrongMarket);
    }
    let reference = history.quote_window(execution.tip, window(policy, execution)?).map_err(ConsumerError::History)?;
    if !history.samples().back().is_some_and(|sample| &sample.state == execution.predecessor) {
        return Err(ConsumerError::WrongPredecessor);
    }
    check_coverage(policy, reference.segments, reference.mean_geometric_depth)?;
    let minimum_output = output_floor(policy, execution.input, reference.price_b_per_a_q32)?;
    check_output(execution.quoted_output, minimum_output)?;
    Ok(CheckedPrice { reference, minimum_output })
}

pub fn check_concentrated(
    history: &ConcentratedHistory,
    policy: ConsumerPolicy,
    trade: ConcentratedExecution<'_>,
) -> Result<CheckedConcentratedPrice, ConsumerError> {
    let execution = trade.execution;
    validate(policy, execution)?;
    let market = history.market();
    if execution.market != market || market.assets[0] == market.assets[1] {
        return Err(ConsumerError::WrongMarket);
    }
    let direction = match trade.currencies {
        pair if pair == market.assets => Direction::AToB,
        pair if pair == [market.assets[1], market.assets[0]] => Direction::BToA,
        _ => return Err(ConsumerError::WrongMarket),
    };
    let reference = history.quote_direction(execution.tip, window(policy, execution)?, direction).map_err(ConsumerError::History)?;
    let latest = history.samples().back().ok_or(ConsumerError::WrongPredecessor)?;
    if &latest.point != execution.predecessor {
        return Err(ConsumerError::WrongPredecessor);
    }
    if latest.tick_root != trade.tick_root {
        return Err(ConsumerError::WrongTickRoot);
    }
    let average = reference.average;
    check_coverage(policy, average.segments, average.active_liquidity)?;
    let floor = output_floor(policy, execution.input, average.price_q32)?;
    check_output(execution.quoted_output, floor)?;
    let amount = match trade.amount {
        Amount::ExactInput { gross, minimum_output }
            if execution.input <= u128::from(gross) && execution.quoted_output >= u128::from(minimum_output) =>
        {
            let floor = u64::try_from(floor).map_err(|_| ConsumerError::ArithmeticOverflow)?;
            Amount::ExactInput { gross, minimum_output: minimum_output.max(floor) }
        }
        Amount::ExactOutput { output, maximum_input }
            if execution.input <= u128::from(maximum_input) && execution.quoted_output == u128::from(output) =>
        {
            let cap = u128::from(output) * Q32 * BPS / discounted_rate(policy, average.price_q32);
            Amount::ExactOutput { output, maximum_input: cap.min(u128::from(maximum_input)) as u64 }
        }
        _ => return Err(ConsumerError::InvalidAmount),
    };
    Ok(CheckedConcentratedPrice { reference, amount })
}

fn validate(policy: ConsumerPolicy, execution: Execution<'_>) -> Result<(), ConsumerError> {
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
    Ok(())
}

fn window(policy: ConsumerPolicy, execution: Execution<'_>) -> Result<HistoryWindow, ConsumerError> {
    let clock_error = ConsumerError::History(PoolHistoryError::History(HistoryError::ClockOrder));
    let age = execution.now_millis.checked_sub(execution.window_end_millis).ok_or(clock_error)?;
    if age > policy.max_window_age_millis {
        return Err(ConsumerError::WindowExpired);
    }
    let start_millis = execution
        .window_end_millis
        .checked_sub(policy.lookback_millis)
        .ok_or(ConsumerError::History(PoolHistoryError::History(HistoryError::Window)))?;
    Ok(HistoryWindow {
        start_millis,
        end_millis: execution.window_end_millis,
        now_millis: execution.now_millis,
        max_tip_lag_millis: policy.max_tip_lag_millis,
        max_sample_gap_millis: Some(policy.max_sample_gap_millis),
    })
}

fn check_coverage(policy: ConsumerPolicy, segments: usize, depth: u64) -> Result<(), ConsumerError> {
    if segments < policy.min_segments {
        return Err(ConsumerError::InsufficientSegments { actual: segments });
    }
    if depth < policy.min_mean_depth {
        return Err(ConsumerError::InsufficientDepth { actual: depth });
    }
    Ok(())
}

fn discounted_rate(policy: ConsumerPolicy, price_q32: u64) -> u128 {
    u128::from(price_q32) * (BPS - u128::from(policy.max_discount_bps))
}

fn output_floor(policy: ConsumerPolicy, input: u128, price_q32: u64) -> Result<u128, ConsumerError> {
    let scaled = input.checked_mul(discounted_rate(policy, price_q32)).ok_or(ConsumerError::ArithmeticOverflow)?;
    Ok(scaled.div_ceil(Q32 * BPS))
}

fn check_output(quoted: u128, minimum: u128) -> Result<(), ConsumerError> {
    if quoted < minimum {
        return Err(ConsumerError::OutputBelowFloor { minimum, quoted });
    }
    Ok(())
}
