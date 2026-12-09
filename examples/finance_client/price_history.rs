//! Time-weighted estimates from ordered price observations supplied by a caller.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const MAX_OBSERVATIONS: usize = 256;
const MAX_TICK: i32 = 4096;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub sequence: u64,
    pub time: u64,
    pub source: [u8; 32],
    pub price_q32: u64,
    pub tick: i32,
    pub active_liquidity: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Coverage {
    pub snapshot: [u8; 32],
    pub through: u64,
    pub now: u64,
    pub max_age: u64,
    pub max_sample_gap: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PriceQuote {
    pub pool: [u8; 32],
    pub snapshot: [u8; 32],
    pub covered_through: u64,
    pub start: u64,
    pub end: u64,
    pub price_q32: u64,
    pub tick: i32,
    pub active_liquidity: u64,
    pub first: Observation,
    pub last: Observation,
    pub segments: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryError {
    Capacity,
    InvalidObservation,
    Sequence,
    ClockOrder,
    Window,
    InsufficientHistory,
    BeyondCoverage,
    Stale,
    CadenceExceeded { sequence: u64 },
    NoLiquidity { sequence: u64 },
}

pub struct PriceHistory {
    pool: [u8; 32],
    capacity: usize,
    samples: VecDeque<Observation>,
}

impl PriceHistory {
    pub fn new(pool: [u8; 32], capacity: usize) -> Result<Self, HistoryError> {
        if !(1..=MAX_OBSERVATIONS).contains(&capacity) {
            return Err(HistoryError::Capacity);
        }
        Ok(Self { pool, capacity, samples: VecDeque::with_capacity(capacity) })
    }

    pub fn append(&mut self, observation: Observation) -> Result<(), HistoryError> {
        if observation.price_q32 == 0 || !(-MAX_TICK..=MAX_TICK).contains(&observation.tick) {
            return Err(HistoryError::InvalidObservation);
        }
        if let Some(last) = self.samples.back() {
            if last.sequence.checked_add(1) != Some(observation.sequence) {
                return Err(HistoryError::Sequence);
            }
            if observation.time < last.time {
                return Err(HistoryError::ClockOrder);
            }
        }
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(observation);
        Ok(())
    }

    /// Quotes use a half-open window. Only the last sample at a given time
    /// contributes to the interval that follows that time.
    pub fn quote(&self, start: u64, end: u64, coverage: Coverage) -> Result<PriceQuote, HistoryError> {
        self.quote_with_price(start, end, coverage, |sample| sample.price_q32)
    }

    pub(super) fn quote_with_price(
        &self,
        start: u64,
        end: u64,
        coverage: Coverage,
        price_at: impl Fn(Observation) -> u64,
    ) -> Result<PriceQuote, HistoryError> {
        if start >= end {
            return Err(HistoryError::Window);
        }
        let latest = self.samples.back().ok_or(HistoryError::InsufficientHistory)?;
        if coverage.through < latest.time || coverage.through > coverage.now {
            return Err(HistoryError::ClockOrder);
        }
        if end > coverage.through {
            return Err(HistoryError::BeyondCoverage);
        }
        if coverage.now - coverage.through > coverage.max_age {
            return Err(HistoryError::Stale);
        }
        let first_index =
            self.samples.partition_point(|sample| sample.time <= start).checked_sub(1).ok_or(HistoryError::InsufficientHistory)?;
        let first = self.samples[first_index];
        let mut last = first;
        let mut segments = 0;
        let mut price = 0u128;
        let mut tick = 0i128;
        let mut liquidity = 0u128;
        for index in first_index..self.samples.len() {
            let sample = self.samples[index];
            if sample.time >= end {
                break;
            }
            let following_time = self.samples.get(index + 1).map_or(coverage.through, |next| next.time);
            let until = end.min(following_time);
            if until <= sample.time.max(start) {
                continue;
            }
            if coverage.max_sample_gap.is_some_and(|gap| until - sample.time > gap) {
                return Err(HistoryError::CadenceExceeded { sequence: sample.sequence });
            }
            if sample.active_liquidity == 0 {
                return Err(HistoryError::NoLiquidity { sequence: sample.sequence });
            }
            let duration = until - sample.time.max(start);
            price += u128::from(price_at(sample)) * u128::from(duration);
            tick += i128::from(sample.tick) * i128::from(duration);
            liquidity += u128::from(sample.active_liquidity) * u128::from(duration);
            last = sample;
            segments += 1;
        }
        let length = end - start;
        Ok(PriceQuote {
            pool: self.pool,
            snapshot: coverage.snapshot,
            covered_through: coverage.through,
            start,
            end,
            price_q32: (price / u128::from(length)) as u64,
            tick: tick.div_euclid(i128::from(length)) as i32,
            active_liquidity: (liquidity / u128::from(length)) as u64,
            first,
            last,
            segments,
        })
    }
}
