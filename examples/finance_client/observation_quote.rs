//! Typed queries over the three-sample on-chain observation page.
use super::cell_index::{BlockRef, Hash, IndexedCell};
use cellscript::fixed_cell_builder::FixedCellContract;
use ckb_sdk::rpc::{CkbRpcClient, RpcError};
use ckb_types::{core::HeaderView, packed::OutPoint, prelude::*, H256};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub struct Terms {
    pub page_type: Hash,
    pub pool_type: Hash,
    pub state_lock: Hash,
    pub beneficiary: Hash,
    pub min_window_millis: u64,
    pub max_window_millis: u64,
    pub max_sample_gap_millis: u64,
    pub min_end_height: u64,
    pub max_pool_lag_millis: u64,
    pub min_mean_liquidity: u64,
    pub min_price_q32: u64,
    pub max_price_q32: u64,
    pub refund_height: u64,
}

impl Terms {
    pub fn packed(&self) -> Vec<u8> {
        let mut data = 1u64.to_le_bytes().to_vec();
        data.extend([self.page_type, self.pool_type, self.state_lock, self.beneficiary].into_iter().flatten());
        data.extend(
            [
                self.min_window_millis,
                self.max_window_millis,
                self.max_sample_gap_millis,
                self.min_end_height,
                self.max_pool_lag_millis,
                self.min_mean_liquidity,
                self.min_price_q32,
                self.max_price_q32,
                self.refund_height,
            ]
            .into_iter()
            .flat_map(u64::to_le_bytes),
        );
        data
    }

    fn valid(&self) -> bool {
        self.page_type != self.pool_type
            && self.min_window_millis > 0
            && self.min_window_millis <= self.max_window_millis
            && self.max_sample_gap_millis > 0
            && self.max_sample_gap_millis <= self.max_window_millis
            && self.min_mean_liquidity > 0
            && self.min_price_q32 > 0
            && self.min_price_q32 <= self.max_price_q32
            && (1..(1 << 56)).contains(&self.refund_height)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Quote {
    pub start_revision: u64,
    pub end_revision: u64,
    pub start_millis: u64,
    pub end_millis: u64,
    pub price_q32: u64,
    pub biased_tick: u64,
    pub mean_liquidity: u64,
}

impl Quote {
    pub fn packed(self) -> Vec<u8> {
        [
            self.start_revision,
            self.end_revision,
            self.start_millis,
            self.end_millis,
            self.price_q32,
            self.biased_tick,
            self.mean_liquidity,
        ]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect()
    }
}

pub struct Request<'a> {
    pub genesis: Hash,
    pub tip: BlockRef,
    pub page: &'a OutPoint,
    pub pool: &'a OutPoint,
    pub page_layout: &'a FixedCellContract,
    pub pool_layout: &'a FixedCellContract,
    pub max_tip_age_millis: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct VerifiedQuote {
    pub quote: Quote,
    pub page: OutPoint,
    pub pool: OutPoint,
    pub page_creation: BlockRef,
    pub head_header: BlockRef,
    pub pool_header: BlockRef,
    pub tip: BlockRef,
}

#[derive(Debug, PartialEq, Eq)]
pub enum QuoteError {
    InvalidTerms,
    WrongChain,
    TipChanged,
    PageUnavailable,
    PoolUnavailable,
    HistoricalHeaderUnavailable,
    WrongIdentity,
    WrongLayout,
    InsufficientSamples,
    DiscontinuousHistory,
    WindowOutsideTerms,
    NoActiveCoverage,
    LowLiquidity,
    PriceOutsideBand,
    StalePoolAnchor,
    StaleAtObservedTip,
    Rpc(String),
}

impl From<RpcError> for QuoteError {
    fn from(error: RpcError) -> Self {
        Self::Rpc(error.to_string())
    }
}

#[derive(Clone, Copy)]
struct Observation {
    revision: u64,
    height: u64,
    millis: u64,
    price_integral: u128,
    tick_integral: u128,
    liquidity_integral: u128,
    active_millis: u64,
}

impl Observation {
    fn decode(bytes: &[u8]) -> Self {
        let scalar = |offset| u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap());
        let wide = |offset| u128::from_le_bytes(bytes[offset..offset + 16].try_into().unwrap());
        Self {
            revision: scalar(0),
            height: scalar(8),
            millis: scalar(16),
            price_integral: wide(48),
            tick_integral: wide(64),
            liquidity_integral: wide(80),
            active_millis: scalar(96),
        }
    }
}

fn window(terms: &Terms, rows: &[Observation]) -> Result<Quote, QuoteError> {
    let [.., recent, head] = rows else { return Err(QuoteError::InsufficientSamples) };
    let interval = |previous: &Observation, next: &Observation| -> Result<u64, QuoteError> {
        if previous.revision.checked_add(1) != Some(next.revision) {
            return Err(QuoteError::DiscontinuousHistory);
        }
        let duration = next.millis.checked_sub(previous.millis).ok_or(QuoteError::DiscontinuousHistory)?;
        if duration > terms.max_sample_gap_millis {
            return Err(QuoteError::WindowOutsideTerms);
        }
        Ok(duration)
    };
    let last = interval(recent, head)?;
    let first = if last >= terms.min_window_millis {
        recent
    } else if let [older, _, _] = rows {
        interval(older, recent)?;
        older
    } else {
        return Err(QuoteError::InsufficientSamples);
    };
    let elapsed = head.millis - first.millis;
    if !(terms.min_window_millis..=terms.max_window_millis).contains(&elapsed) {
        return Err(QuoteError::WindowOutsideTerms);
    }
    if head.active_millis.checked_sub(first.active_millis) != Some(elapsed) {
        return Err(QuoteError::NoActiveCoverage);
    }
    let mean = |finish: u128, start: u128| {
        let delta = finish.checked_sub(start).ok_or(QuoteError::DiscontinuousHistory)?;
        u64::try_from(delta / u128::from(elapsed)).map_err(|_| QuoteError::DiscontinuousHistory)
    };
    let price = mean(head.price_integral, first.price_integral)?;
    if !(terms.min_price_q32..=terms.max_price_q32).contains(&price) {
        return Err(QuoteError::PriceOutsideBand);
    }
    let liquidity = mean(head.liquidity_integral, first.liquidity_integral)?;
    if liquidity < terms.min_mean_liquidity {
        return Err(QuoteError::LowLiquidity);
    }
    Ok(Quote {
        start_revision: first.revision,
        end_revision: head.revision,
        start_millis: first.millis,
        end_millis: head.millis,
        price_q32: price,
        biased_tick: mean(head.tick_integral, first.tick_integral)?,
        mean_liquidity: liquidity,
    })
}

fn field<const N: usize>(fields: &BTreeMap<&str, &[u8]>, name: &str) -> Result<[u8; N], QuoteError> {
    (*fields.get(name).ok_or(QuoteError::WrongLayout)?).try_into().map_err(|_| QuoteError::WrongLayout)
}

fn decode_page(layout: &FixedCellContract, bytes: &[u8], terms: &Terms) -> Result<(Hash, Vec<Observation>), QuoteError> {
    let fields = layout.decode_fields(bytes).map_err(|_| QuoteError::WrongLayout)?;
    if field::<32>(&fields, "pool")? != terms.pool_type || field::<32>(&fields, "state_lock")? != terms.state_lock {
        return Err(QuoteError::WrongIdentity);
    }
    let count = u64::from_le_bytes(field(&fields, "count")?);
    if !(1..=3).contains(&count) {
        return Err(QuoteError::WrongLayout);
    }
    let rows = field::<312>(&fields, "samples")?;
    let observations = rows.chunks_exact(104).skip(3 - count as usize).map(Observation::decode).collect();
    Ok((field(&fields, "head_header")?, observations))
}

fn block(header: &HeaderView) -> BlockRef {
    BlockRef { hash: header.hash().unpack(), height: header.number() }
}

fn live_cell(client: &CkbRpcClient, point: &OutPoint, missing: QuoteError) -> Result<IndexedCell, QuoteError> {
    let observed = client.get_live_cell(point.clone().into(), true)?;
    if observed.status != "live" {
        return Err(missing);
    }
    let cell = observed.cell.ok_or(QuoteError::WrongLayout)?;
    let status = client.get_transaction(point.tx_hash().unpack())?.ok_or(QuoteError::HistoricalHeaderUnavailable)?.tx_status;
    if status.status != ckb_jsonrpc_types::Status::Committed {
        return Err(QuoteError::HistoricalHeaderUnavailable);
    }
    let (Some(hash), Some(height)) = (status.block_hash, status.block_number) else {
        return Err(QuoteError::HistoricalHeaderUnavailable);
    };
    Ok(IndexedCell {
        out_point: point.clone(),
        output: cell.output.into(),
        data: cell.data.ok_or(QuoteError::WrongLayout)?.content.into_bytes(),
        created_in: BlockRef { hash: hash.into(), height: height.value() },
    })
}

fn canonical_header(client: &CkbRpcClient, hash: Hash, tip: BlockRef) -> Result<HeaderView, QuoteError> {
    let header: HeaderView = client.get_header(H256::from(hash))?.ok_or(QuoteError::HistoricalHeaderUnavailable)?.into();
    let observed = block(&header);
    if observed.hash != hash
        || observed.height > tip.height
        || client.get_block_hash(observed.height.into())? != Some(H256::from(hash))
    {
        return Err(QuoteError::HistoricalHeaderUnavailable);
    }
    Ok(header)
}

pub fn query(client: &CkbRpcClient, terms: &Terms, request: Request<'_>) -> Result<VerifiedQuote, QuoteError> {
    if !terms.valid() {
        return Err(QuoteError::InvalidTerms);
    }
    if client.get_block_hash(0u64.into())? != Some(H256::from(request.genesis)) {
        return Err(QuoteError::WrongChain);
    }
    let tip: HeaderView = client.get_tip_header()?.into();
    if block(&tip) != request.tip {
        return Err(QuoteError::TipChanged);
    }
    let page = live_cell(client, request.page, QuoteError::PageUnavailable)?;
    let pool = live_cell(client, request.pool, QuoteError::PoolUnavailable)?;
    let type_hash =
        |cell: &IndexedCell| -> Option<Hash> { cell.output.type_().to_opt().map(|script| script.calc_script_hash().unpack()) };
    let pool_lock: Hash = pool.output.lock().calc_script_hash().unpack();
    if type_hash(&page) != Some(terms.page_type) || type_hash(&pool) != Some(terms.pool_type) || pool_lock != terms.state_lock {
        return Err(QuoteError::WrongIdentity);
    }
    let (digest, rows) = decode_page(request.page_layout, &page.data, terms)?;
    let head = rows.last().ok_or(QuoteError::InsufficientSamples)?;
    let head_header = canonical_header(client, digest, request.tip)?;
    let pool_header = canonical_header(client, pool.created_in.hash, request.tip)?;
    let page_creation = canonical_header(client, page.created_in.hash, request.tip)?;
    if head.millis != head_header.timestamp()
        || head.height != head_header.number()
        || block(&pool_header) != pool.created_in
        || block(&page_creation) != page.created_in
        || head.height > page_creation.number()
    {
        return Err(QuoteError::HistoricalHeaderUnavailable);
    }
    let fields = request.pool_layout.decode_fields(&pool.data).map_err(|_| QuoteError::WrongLayout)?;
    if u64::from_le_bytes(field(&fields, "version")?) != 2 {
        return Err(QuoteError::WrongLayout);
    }
    let revision = u64::from_le_bytes(field(&fields, "revision")?);
    if head.height < terms.min_end_height
        || pool_header.number() < head.height
        || revision.checked_sub(head.revision).is_none_or(|lag| lag > 1)
        || pool_header.timestamp().checked_sub(head.millis).is_none_or(|lag| lag > terms.max_pool_lag_millis)
    {
        return Err(QuoteError::StalePoolAnchor);
    }
    if tip.timestamp().checked_sub(head.millis).is_none_or(|lag| lag > request.max_tip_age_millis) {
        return Err(QuoteError::StaleAtObservedTip);
    }
    let quote = window(terms, &rows)?;
    if block(&client.get_tip_header()?.into()) != request.tip {
        return Err(QuoteError::TipChanged);
    }
    Ok(VerifiedQuote {
        quote,
        page: page.out_point,
        pool: pool.out_point,
        page_creation: page.created_in,
        head_header: block(&head_header),
        pool_header: block(&pool_header),
        tip: request.tip,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms() -> Terms {
        Terms {
            page_type: [1; 32],
            pool_type: [2; 32],
            state_lock: [3; 32],
            beneficiary: [4; 32],
            min_window_millis: 11,
            max_window_millis: 11,
            max_sample_gap_millis: 8,
            min_end_height: 0,
            max_pool_lag_millis: 8,
            min_mean_liquidity: 1,
            min_price_q32: 1,
            max_price_q32: u64::MAX,
            refund_height: 1,
        }
    }

    #[test]
    fn observation_window_matches_direct_irregular_weighting_and_chooses_the_latest_admitted_start() {
        let older = Observation {
            revision: 7,
            height: 9,
            millis: 100,
            price_integral: 0,
            tick_integral: 0,
            liquidity_integral: 0,
            active_millis: 0,
        };
        let last = Observation {
            revision: 8,
            height: 10,
            millis: 103,
            price_integral: 21,
            tick_integral: 12285,
            liquidity_integral: 6000,
            active_millis: 3,
        };
        let head = Observation {
            revision: 9,
            height: 11,
            millis: 111,
            price_integral: 125,
            tick_integral: 45069,
            liquidity_integral: 38000,
            active_millis: 11,
        };
        let rows = [older, last, head];
        let bounds = terms();
        let quote = window(&bounds, &rows).unwrap();
        assert_eq!(quote.start_revision, 7);
        assert_eq!(quote.price_q32, (3 * 7 + 8 * 13) / 11);
        assert_eq!(quote.biased_tick, (3 * 4095 + 8 * 4098) / 11);
        assert_eq!(quote.mean_liquidity, (3 * 2000 + 8 * 4000) / 11);
        let short = Terms { min_window_millis: 8, ..bounds };
        let quote = window(&short, &rows).unwrap();
        assert_eq!((quote.start_revision, quote.price_q32), (8, 13));
        assert_eq!(window(&bounds, &rows[1..]), Err(QuoteError::InsufficientSamples));
        let narrow = Terms { max_window_millis: 8, ..bounds };
        assert_eq!(window(&narrow, &rows), Err(QuoteError::WindowOutsideTerms));
        let gap = Terms { max_sample_gap_millis: 7, ..bounds };
        assert_eq!(window(&gap, &rows), Err(QuoteError::WindowOutsideTerms));
        let empty = [older, last, Observation { active_millis: 3, ..head }];
        assert_eq!(window(&bounds, &empty), Err(QuoteError::NoActiveCoverage));
        let revised = [older, last, Observation { revision: 10, ..head }];
        assert_eq!(window(&bounds, &revised), Err(QuoteError::DiscontinuousHistory));
        let zero = [older, Observation { millis: 100, ..last }, Observation { millis: 100, ..head }];
        assert_eq!(window(&bounds, &zero), Err(QuoteError::WindowOutsideTerms));
        let band = Terms { min_price_q32: 12, ..bounds };
        assert_eq!(window(&band, &rows), Err(QuoteError::PriceOutsideBand));
        let thin = Terms { min_mean_liquidity: 3500, ..bounds };
        assert_eq!(window(&thin, &rows), Err(QuoteError::LowLiquidity));
    }
}
