//! Read-only observations of concentrated pool Cells on a selected chain.

use super::{
    cell_index::{BlockRef, Hash},
    concentrated_pool::{script_hash, PoolKey},
    concentrated_positions::{CENTER_TICK, MAX_AMOUNT, MAX_PRICE, MAX_TICK, MIN_PRICE},
    concentrated_swaps::Direction,
    pool_history::{
        out_point_serde, read_at_node, replay_price_states, HistoryReplay, HistoryWindow, Market, NodeHistoryError, PoolHistoryError,
        PoolSource, PriceSnapshot, ReplayAnchor, TimedBlock, MAX_REPLAY_BLOCKS,
    },
    price_history::{Coverage, Observation, PriceHistory, PriceQuote},
};
use cellscript::fixed_cell_builder::FixedCellContract;
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::packed;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConcentratedSample {
    #[serde(with = "out_point_serde")]
    pub point: packed::OutPoint,
    pub block: BlockRef,
    pub tick_root: Hash,
    pub sqrt_price_q32: u128,
    pub fee_growth_q64: [u128; 2],
    pub observation: Observation,
}

#[derive(Debug, Eq, PartialEq)]
pub struct ConcentratedQuote {
    pub market: Market,
    pub tip: BlockRef,
    pub direction: Direction,
    pub average: PriceQuote,
    pub first: ConcentratedSample,
    pub last: ConcentratedSample,
}

pub struct ConcentratedHistory {
    market: Market,
    tip: BlockRef,
    through: u64,
    prices: PriceHistory,
    samples: VecDeque<ConcentratedSample>,
}

impl ConcentratedHistory {
    pub fn replay<E: From<PoolHistoryError>>(
        source: &PoolSource,
        key: &PoolKey,
        layout: &FixedCellContract,
        tip: BlockRef,
        retention: usize,
        fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        let request = HistoryReplay { tip, retention, fetch_limit: MAX_REPLAY_BLOCKS as u64 };
        Self::replay_bounded(source, key, layout, request, None, fetch)
    }

    pub(super) fn replay_bounded<E: From<PoolHistoryError>>(
        source: &PoolSource,
        key: &PoolKey,
        layout: &FixedCellContract,
        request: HistoryReplay,
        saved: Option<PriceSnapshot<ConcentratedSample>>,
        fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        let pool_type_hash = script_hash(&source.pool_type);
        let market = Market { network: source.network, pool_type_hash, assets: key.assets.each_ref().map(script_hash) };
        let HistoryReplay { tip, retention, .. } = request;
        let mut prices = PriceHistory::new(pool_type_hash, retention).map_err(PoolHistoryError::from)?;
        let mut samples = VecDeque::with_capacity(retention);
        let mut anchor = None;
        if let Some(saved) = saved {
            let latest = saved.samples.back().ok_or(PoolHistoryError::InvalidState)?;
            if saved.samples.len() > retention
                || saved.market != market
                || latest.block.height > saved.tip.height
                || latest.observation.time > saved.through
            {
                return Err(PoolHistoryError::InvalidState.into());
            }
            let last = ReplayAnchor { tip: saved.tip, state: latest.point.clone(), revision: latest.observation.sequence };
            anchor = Some((last, saved.through));
            for sample in saved.samples {
                if !(MIN_PRICE..=MAX_PRICE).contains(&sample.sqrt_price_q32) {
                    return Err(PoolHistoryError::InvalidState.into());
                }
                prices.append(sample.observation).map_err(PoolHistoryError::from)?;
                samples.push_back(sample);
            }
        }
        let lock_code = source.state_lock.code_hash();
        let through = replay_price_states(source, request, anchor, fetch, |state| {
            let live = key
                .inspect_candidate(source.network, &source.pool_type, &lock_code, &state.output, state.data)
                .ok_or(PoolHistoryError::InvalidState)?;
            if live.revision != state.revision {
                return Err(PoolHistoryError::Lineage);
            }
            let fields = layout.decode_fields(state.data).map_err(|_| PoolHistoryError::InvalidState)?;
            let sqrt_price_q32 = u128::from_le_bytes(field(&fields, "sqrt_price")?);
            let tick_index = u64::from_le_bytes(field(&fields, "tick_index")?);
            let active_liquidity = u128::from_le_bytes(field(&fields, "active_liquidity")?);
            if !(MIN_PRICE..=MAX_PRICE).contains(&sqrt_price_q32) || tick_index > MAX_TICK || active_liquidity > u128::from(MAX_AMOUNT)
            {
                return Err(PoolHistoryError::InvalidState);
            }
            let observation = Observation {
                sequence: state.revision,
                time: state.median_millis,
                source: state.block.hash,
                price_q32: ((sqrt_price_q32 * sqrt_price_q32) >> 32) as u64,
                tick: tick_index as i32 - CENTER_TICK as i32,
                active_liquidity: active_liquidity as u64,
            };
            let tick_root = field(&fields, "tick_root")?;
            prices.append(observation)?;
            if samples.len() == retention {
                samples.pop_front();
            }
            samples.push_back(ConcentratedSample {
                point: state.point,
                block: state.block,
                tick_root,
                sqrt_price_q32,
                fee_growth_q64: live.fee_growth_q64,
                observation,
            });
            Ok(())
        })?;
        Ok(Self { market, tip, through, prices, samples })
    }

    pub(super) fn snapshot(&self) -> PriceSnapshot<ConcentratedSample> {
        PriceSnapshot { market: self.market, tip: self.tip, through: self.through, samples: self.samples.clone() }
    }

    pub fn samples(&self) -> &VecDeque<ConcentratedSample> {
        &self.samples
    }

    pub fn covered_millis(&self) -> u64 {
        self.through
    }

    pub fn market(&self) -> Market {
        self.market
    }

    pub fn quote(&self, tip: BlockRef, window: HistoryWindow) -> Result<ConcentratedQuote, PoolHistoryError> {
        self.quote_direction(tip, window, Direction::AToB)
    }

    pub fn quote_direction(
        &self,
        tip: BlockRef,
        window: HistoryWindow,
        direction: Direction,
    ) -> Result<ConcentratedQuote, PoolHistoryError> {
        if tip != self.tip {
            return Err(PoolHistoryError::SnapshotChanged);
        }
        let first_sequence = self.samples.front().ok_or(super::price_history::HistoryError::InsufficientHistory)?.observation.sequence;
        let sample_at = |sample: Observation| &self.samples[(sample.sequence - first_sequence) as usize];
        let average = self.prices.quote_with_price(
            window.start_millis,
            window.end_millis,
            Coverage {
                snapshot: tip.hash,
                through: self.through,
                now: window.now_millis,
                max_age: window.max_tip_lag_millis,
                max_sample_gap: window.max_sample_gap_millis,
            },
            |sample| match direction {
                Direction::AToB => sample.price_q32,
                Direction::BToA => ((1u128 << 96) / sample_at(sample).sqrt_price_q32.pow(2)) as u64,
            },
        )?;
        let first = sample_at(average.first).clone();
        let last = sample_at(average.last).clone();
        Ok(ConcentratedQuote { market: self.market, tip, direction, average, first, last })
    }
}

pub fn read_concentrated_history(
    source: &PoolSource,
    key: &PoolKey,
    layout: &FixedCellContract,
    tip: BlockRef,
    retention: usize,
    client: &CkbRpcClient,
) -> Result<ConcentratedHistory, NodeHistoryError> {
    read_at_node(source, tip, client, |fetch| ConcentratedHistory::replay(source, key, layout, tip, retention, fetch))
}

fn field<const N: usize>(fields: &BTreeMap<&str, &[u8]>, name: &str) -> Result<[u8; N], PoolHistoryError> {
    fields.get(name).and_then(|value| (*value).try_into().ok()).ok_or(PoolHistoryError::InvalidState)
}
