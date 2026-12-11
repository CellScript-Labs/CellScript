//! Read-only constant-product price history reconstructed from CKB states.

use super::{
    cell_index::{BlockRef, Hash},
    price_history::{Coverage, HistoryError, Observation, PriceHistory},
};
use cellscript::ckb_blake2b256;
use ckb_sdk::rpc::{CkbRpcClient, RpcError};
use ckb_types::{
    core::{BlockView, TransactionView},
    packed,
    prelude::*,
    H256,
};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, fmt};

pub const MAX_REPLAY_BLOCKS: usize = 4096;
const STATE_BYTES: usize = 264;
const CONFIGURATION_END: usize = 208;

#[derive(Clone)]
pub struct PoolSource {
    pub network: Hash,
    pub pool_type: packed::Script,
    pub state_lock: packed::Script,
    pub creation: packed::OutPoint,
    pub creation_block: BlockRef,
}

#[derive(Clone)]
pub struct TimedBlock {
    pub block: BlockView,
    pub median_millis: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PoolSample {
    #[serde(with = "out_point_serde")]
    pub state: packed::OutPoint,
    pub block: BlockRef,
    pub revision: u64,
    pub median_millis: u64,
    pub reserves: [u64; 2],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PoolPriceQuote {
    pub network: Hash,
    pub pool_type_hash: Hash,
    pub assets: [Hash; 2],
    pub tip: BlockRef,
    pub start_millis: u64,
    pub end_millis: u64,
    pub price_b_per_a_q32: u64,
    pub mean_geometric_depth: u64,
    pub first: PoolSample,
    pub last: PoolSample,
    pub segments: usize,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Market {
    pub network: Hash,
    pub pool_type_hash: Hash,
    pub assets: [Hash; 2],
}

#[derive(Clone, Copy, Debug)]
pub struct HistoryWindow {
    pub start_millis: u64,
    pub end_millis: u64,
    pub now_millis: u64,
    pub max_tip_lag_millis: u64,
    pub max_sample_gap_millis: Option<u64>,
}

#[derive(Clone, Copy)]
pub struct HistoryReplay {
    pub tip: BlockRef,
    pub retention: usize,
    pub fetch_limit: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PriceSnapshot<S> {
    pub market: Market,
    pub tip: BlockRef,
    pub through: u64,
    pub samples: VecDeque<S>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PoolHistoryError {
    BlockRange,
    BlockCommitment,
    ClockOrder,
    MissingCreation,
    InvalidState,
    TickDeployment,
    TickCheckpoint,
    InactiveCheckpointState,
    TickTransition { revision: u64 },
    Lineage,
    PriceOutOfRange,
    SnapshotChanged,
    History(HistoryError),
}

impl From<HistoryError> for PoolHistoryError {
    fn from(error: HistoryError) -> Self {
        Self::History(error)
    }
}

#[derive(Debug)]
pub enum NodeHistoryError {
    Rpc(RpcError),
    WrongNetwork,
    MissingBlock(u64),
    MissingMedianTime(BlockRef),
    InvalidHistory(PoolHistoryError),
}

impl From<RpcError> for NodeHistoryError {
    fn from(error: RpcError) -> Self {
        Self::Rpc(error)
    }
}

impl From<PoolHistoryError> for NodeHistoryError {
    fn from(error: PoolHistoryError) -> Self {
        Self::InvalidHistory(error)
    }
}

impl fmt::Display for NodeHistoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rpc(error) => write!(formatter, "history RPC failed: {error}"),
            Self::WrongNetwork => write!(formatter, "node genesis differs from pool network"),
            Self::MissingBlock(height) => write!(formatter, "history block at height {height} is unavailable"),
            Self::MissingMedianTime(block) => write!(formatter, "canonical median time for {block:?} is unavailable"),
            Self::InvalidHistory(error) => write!(formatter, "pool history is unavailable: {error:?}"),
        }
    }
}

impl std::error::Error for NodeHistoryError {}

pub struct PoolHistory {
    market: Market,
    tip: BlockRef,
    covered_millis: u64,
    prices: PriceHistory,
    samples: VecDeque<PoolSample>,
}

impl PoolHistory {
    pub fn replay<E: From<PoolHistoryError>>(
        source: &PoolSource,
        tip: BlockRef,
        capacity: usize,
        fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        let request = HistoryReplay { tip, retention: capacity, fetch_limit: MAX_REPLAY_BLOCKS as u64 };
        Self::replay_bounded(source, request, None, fetch)
    }

    pub(super) fn replay_bounded<E: From<PoolHistoryError>>(
        source: &PoolSource,
        request: HistoryReplay,
        saved: Option<PriceSnapshot<PoolSample>>,
        fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        let pool_type_hash = source.pool_type.calc_script_hash().unpack();
        let mut history = Self {
            market: Market { network: source.network, pool_type_hash, assets: [[0; 32]; 2] },
            tip: request.tip,
            covered_millis: 0,
            prices: PriceHistory::new(pool_type_hash, request.retention).map_err(PoolHistoryError::from)?,
            samples: VecDeque::with_capacity(request.retention),
        };
        let mut anchor = None;
        if let Some(saved) = saved {
            let latest = saved.samples.back().ok_or(PoolHistoryError::InvalidState)?;
            if saved.samples.len() > request.retention
                || saved.market.network != source.network
                || saved.market.pool_type_hash != pool_type_hash
                || latest.block.height > saved.tip.height
                || latest.median_millis > saved.through
            {
                return Err(PoolHistoryError::InvalidState.into());
            }
            let last = ReplayAnchor { tip: saved.tip, state: latest.state.clone(), revision: latest.revision };
            anchor = Some((last, saved.through));
            history.market = saved.market;
            for sample in saved.samples {
                history.append(sample, request.retention)?;
            }
        }
        history.covered_millis =
            replay_price_states(source, request, anchor, fetch, |state| history.record(source, state, request.retention))?;
        Ok(history)
    }

    pub(super) fn snapshot(&self) -> PriceSnapshot<PoolSample> {
        PriceSnapshot { market: self.market, tip: self.tip, through: self.covered_millis, samples: self.samples.clone() }
    }

    fn record(&mut self, source: &PoolSource, state: StateTransition<'_>, capacity: usize) -> Result<(), PoolHistoryError> {
        let data = state.data;
        if data.len() != STATE_BYTES
            || data[..32] != self.market.pool_type_hash
            || data[160..192] != source.network
            || ckb_blake2b256(&data[..CONFIGURATION_END]).as_slice() != source.state_lock.args().raw_data().as_ref()
        {
            return Err(PoolHistoryError::InvalidState);
        }
        self.market.assets = [
            data[32..64].try_into().expect("checked asset A hash width"),
            data[64..96].try_into().expect("checked asset B hash width"),
        ];
        let revision = u64::from_le_bytes(data[256..264].try_into().expect("checked state length"));
        if revision != state.revision {
            return Err(PoolHistoryError::Lineage);
        }
        self.append(
            PoolSample {
                state: state.point,
                block: state.block,
                revision,
                median_millis: state.median_millis,
                reserves: [reserve(&data[208..224])?, reserve(&data[224..240])?],
            },
            capacity,
        )
    }

    fn append(&mut self, sample: PoolSample, capacity: usize) -> Result<(), PoolHistoryError> {
        let [a, b] = sample.reserves;
        if a == 0 || b == 0 {
            return Err(PoolHistoryError::InvalidState);
        }
        let price = u64::try_from((u128::from(b) << 32) / u128::from(a)).map_err(|_| PoolHistoryError::PriceOutOfRange)?;
        if price == 0 {
            return Err(PoolHistoryError::PriceOutOfRange);
        }
        let depth = (u128::from(a) * u128::from(b)).isqrt() as u64;
        self.prices.append(Observation {
            sequence: sample.revision,
            time: sample.median_millis,
            source: sample.block.hash,
            price_q32: price,
            tick: 0,
            active_liquidity: depth,
        })?;
        if self.samples.len() == capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        Ok(())
    }

    pub fn covered_millis(&self) -> u64 {
        self.covered_millis
    }

    pub fn market(&self) -> Market {
        self.market
    }

    pub fn samples(&self) -> &VecDeque<PoolSample> {
        &self.samples
    }

    pub fn quote(
        &self,
        tip: BlockRef,
        start_millis: u64,
        end_millis: u64,
        now_millis: u64,
        max_age_millis: u64,
    ) -> Result<PoolPriceQuote, PoolHistoryError> {
        self.quote_window(
            tip,
            HistoryWindow { start_millis, end_millis, now_millis, max_tip_lag_millis: max_age_millis, max_sample_gap_millis: None },
        )
    }

    pub fn quote_window(&self, tip: BlockRef, window: HistoryWindow) -> Result<PoolPriceQuote, PoolHistoryError> {
        if tip != self.tip {
            return Err(PoolHistoryError::SnapshotChanged);
        }
        let quote = self.prices.quote(
            window.start_millis,
            window.end_millis,
            Coverage {
                snapshot: tip.hash,
                through: self.covered_millis,
                now: window.now_millis,
                max_age: window.max_tip_lag_millis,
                max_sample_gap: window.max_sample_gap_millis,
            },
        )?;
        let first_sequence = self.samples[0].revision;
        let first = self.samples[(quote.first.sequence - first_sequence) as usize].clone();
        let last = self.samples[(quote.last.sequence - first_sequence) as usize].clone();
        Ok(PoolPriceQuote {
            network: self.market.network,
            pool_type_hash: self.market.pool_type_hash,
            assets: self.market.assets,
            tip,
            start_millis: window.start_millis,
            end_millis: window.end_millis,
            price_b_per_a_q32: quote.price_q32,
            mean_geometric_depth: quote.active_liquidity,
            first,
            last,
            segments: quote.segments,
        })
    }
}

pub fn read_node_history(
    source: &PoolSource,
    tip: BlockRef,
    capacity: usize,
    client: &CkbRpcClient,
) -> Result<PoolHistory, NodeHistoryError> {
    read_at_node(source, tip, client, |fetch| PoolHistory::replay(source, tip, capacity, fetch))
}

pub(super) fn read_at_node<T>(
    source: &PoolSource,
    tip: BlockRef,
    client: &CkbRpcClient,
    replay: impl FnOnce(&mut dyn FnMut(u64) -> Result<TimedBlock, NodeHistoryError>) -> Result<T, NodeHistoryError>,
) -> Result<T, NodeHistoryError> {
    let genesis = client.get_block_hash(0u64.into())?;
    if genesis != Some(H256::from(source.network)) {
        return Err(NodeHistoryError::WrongNetwork);
    }
    let history = replay(&mut |height| {
        let bytes = client.get_packed_block_by_number(height.into())?.ok_or(NodeHistoryError::MissingBlock(height))?;
        let block = packed::Block::from_compatible_slice(bytes.as_bytes())
            .map_err(|_| PoolHistoryError::BlockCommitment)?
            .into_view_without_reset_header();
        let median_millis = client
            .get_block_median_time(H256::from(reference(&block).hash))?
            .ok_or_else(|| NodeHistoryError::MissingMedianTime(reference(&block)))?
            .value();
        Ok::<_, NodeHistoryError>(TimedBlock { block, median_millis })
    })?;
    if client.get_block_hash(tip.height.into())? != Some(H256::from(tip.hash)) {
        return Err(PoolHistoryError::SnapshotChanged.into());
    }
    Ok(history)
}

pub(super) struct StateTransition<'a> {
    pub point: packed::OutPoint,
    pub output: packed::CellOutput,
    pub data: &'a [u8],
    pub block: BlockRef,
    pub revision: u64,
    pub median_millis: u64,
    pub transaction: &'a TransactionView,
    pub input_index: Option<usize>,
}

pub(super) struct ReplayAnchor {
    pub tip: BlockRef,
    pub state: packed::OutPoint,
    pub revision: u64,
}

pub(super) fn replay_states_from<E: From<PoolHistoryError>>(
    source: &PoolSource,
    tip: BlockRef,
    anchor: Option<ReplayAnchor>,
    fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    record: impl FnMut(StateTransition<'_>) -> Result<(), PoolHistoryError>,
) -> Result<u64, E> {
    replay_states_bounded(source, tip, anchor, MAX_REPLAY_BLOCKS as u64, fetch, record)
}

pub(super) fn replay_price_states<E: From<PoolHistoryError>>(
    source: &PoolSource,
    request: HistoryReplay,
    saved: Option<(ReplayAnchor, u64)>,
    mut fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    record: impl FnMut(StateTransition<'_>) -> Result<(), PoolHistoryError>,
) -> Result<u64, E> {
    let coverage = saved.as_ref().map(|(anchor, through)| (anchor.tip.height, *through));
    replay_states_bounded(
        source,
        request.tip,
        saved.map(|(anchor, _)| anchor),
        request.fetch_limit,
        |height| {
            let block = fetch(height)?;
            if coverage.is_some_and(|(anchor, through)| anchor == height && block.median_millis != through) {
                return Err(PoolHistoryError::ClockOrder.into());
            }
            Ok(block)
        },
        record,
    )
}

fn replay_states_bounded<E: From<PoolHistoryError>>(
    source: &PoolSource,
    tip: BlockRef,
    anchor: Option<ReplayAnchor>,
    fetch_limit: u64,
    mut fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    mut record: impl FnMut(StateTransition<'_>) -> Result<(), PoolHistoryError>,
) -> Result<u64, E> {
    let first = anchor.as_ref().map_or(source.creation_block, |anchor| anchor.tip);
    let span = tip.height.checked_sub(first.height).ok_or(PoolHistoryError::BlockRange)?;
    if span >= fetch_limit {
        return Err(PoolHistoryError::BlockRange.into());
    }
    let seeded = anchor.is_some();
    let mut previous = None;
    let mut covered_millis = 0;
    let mut predecessor = anchor.map(|anchor| (anchor.state, anchor.revision));
    for height in first.height..=tip.height {
        let timed = fetch(height)?;
        let block = &timed.block;
        let current = checked_block(block)?;
        if current.height != height
            || previous.map_or(current != first, |parent: BlockRef| block.parent_hash().as_slice() != parent.hash)
            || (height == tip.height && current != tip)
        {
            return Err(PoolHistoryError::BlockRange.into());
        }
        if timed.median_millis < covered_millis {
            return Err(PoolHistoryError::ClockOrder.into());
        }
        if seeded && height == first.height {
            previous = Some(current);
            covered_millis = timed.median_millis;
            continue;
        }
        for tx in block.transactions() {
            let input_index = predecessor.as_ref().and_then(|(point, _)| tx.input_pts_iter().position(|input| input == *point));
            let mut matching =
                tx.outputs().into_iter().enumerate().filter(|(_, output)| output.type_().to_opt().as_ref() == Some(&source.pool_type));
            let Some((index, output)) = matching.next() else {
                if input_index.is_some() {
                    return Err(PoolHistoryError::Lineage.into());
                }
                continue;
            };
            if matching.next().is_some() || predecessor.is_some() != input_index.is_some() {
                return Err(PoolHistoryError::Lineage.into());
            }
            let point = packed::OutPoint::new(tx.hash(), u32::try_from(index).map_err(|_| PoolHistoryError::InvalidState)?);
            if predecessor.is_none() && point != source.creation {
                return Err(PoolHistoryError::MissingCreation.into());
            }
            if output.lock() != source.state_lock {
                return Err(PoolHistoryError::InvalidState.into());
            }
            let revision =
                predecessor.as_ref().map_or(Some(0), |(_, revision)| revision.checked_add(1)).ok_or(PoolHistoryError::Lineage)?;
            let data = tx.outputs_data().get(index).ok_or(PoolHistoryError::InvalidState)?.raw_data();
            record(StateTransition {
                point: point.clone(),
                output,
                data: &data,
                block: current,
                revision,
                median_millis: timed.median_millis,
                transaction: &tx,
                input_index,
            })?;
            predecessor = Some((point, revision));
        }
        if predecessor.is_none() {
            return Err(PoolHistoryError::MissingCreation.into());
        }
        covered_millis = timed.median_millis;
        previous = Some(current);
    }
    Ok(covered_millis)
}

pub(super) fn checked_block(block: &BlockView) -> Result<BlockRef, PoolHistoryError> {
    if block.header().data().calc_header_hash() != block.hash() || block.calc_transactions_root() != block.transactions_root() {
        return Err(PoolHistoryError::BlockCommitment);
    }
    Ok(reference(block))
}

fn reference(block: &BlockView) -> BlockRef {
    BlockRef { hash: block.hash().unpack(), height: block.number() }
}

fn reserve(bytes: &[u8]) -> Result<u64, PoolHistoryError> {
    let value = u128::from_le_bytes(bytes.try_into().expect("fixed reserve field width"));
    u64::try_from(value).ok().filter(|amount| *amount != 0).ok_or(PoolHistoryError::InvalidState)
}

pub(super) mod out_point_serde {
    use ckb_types::{packed, prelude::Entity};
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(point: &packed::OutPoint, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex::encode(point.as_slice()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<packed::OutPoint, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        let bytes = hex::decode(encoded).map_err(D::Error::custom)?;
        packed::OutPoint::from_slice(&bytes).map_err(D::Error::custom)
    }
}
