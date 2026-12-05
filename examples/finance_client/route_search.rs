//! Bounded discovery and quotation over caller-supplied pool snapshots.

use super::{concentrated_swaps as range, quote};
use ckb_types::packed::OutPoint;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, VecDeque},
};

pub type Identity = [u8; 32];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChainSnapshot {
    pub genesis: Identity,
    pub tip: Identity,
    pub height: u64,
    pub confirmed: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Costs {
    pub fee_shannons: u64,
    pub occupied_shannons: u64,
    pub witness_bytes: u64,
    pub cycles: u64,
}

impl Costs {
    fn accumulate(self, extra: Self, limit: Self) -> Option<Self> {
        let total = Self {
            fee_shannons: self.fee_shannons.checked_add(extra.fee_shannons)?,
            occupied_shannons: self.occupied_shannons.checked_add(extra.occupied_shannons)?,
            witness_bytes: self.witness_bytes.checked_add(extra.witness_bytes)?,
            cycles: self.cycles.checked_add(extra.cycles)?,
        };
        (total.fee_shannons <= limit.fee_shannons
            && total.occupied_shannons <= limit.occupied_shannons
            && total.witness_bytes <= limit.witness_bytes
            && total.cycles <= limit.cycles)
            .then_some(total)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unavailable {
    IncompletePoolState,
    IncompleteTickState,
    UnsupportedExtension,
}

#[derive(Clone, Copy, Debug)]
pub enum PoolModel<'a> {
    ConstantProduct(quote::PoolState),
    Concentrated {
        state: range::Snapshot,
        ticks: &'a [range::Tick],
        root: Identity,
        limits: [u128; 2],
        fee_bps: u64,
        step_limit: usize,
    },
    Unavailable(Unavailable),
}

#[derive(Debug, Clone)]
pub struct IndexedPool<'a> {
    pub identity: Identity,
    pub predecessor: OutPoint,
    pub currencies: [Identity; 2],
    pub model: PoolModel<'a>,
    pub costs: Costs,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trade {
    ExactInput { gross: u64, minimum_output: u64 },
    ExactOutput { output: u64, maximum_input: u64 },
}

#[derive(Clone, Copy, Debug)]
pub struct Search {
    pub currency_in: Identity,
    pub currency_out: Identity,
    pub trade: Trade,
    pub maximum_hops: usize,
    pub maximum_examined: usize,
    pub costs: Costs,
    /// Ranking converts estimated network fees into output units for exact
    /// input and input units for exact output, rounded up.
    pub fee_units_per_shannon: (u64, u64),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Leg {
    pub pool: Identity,
    pub predecessor: OutPoint,
    pub currencies: [Identity; 2],
    pub amounts: [u64; 2],
    pub tick_root: Option<Identity>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Route {
    pub origin: ChainSnapshot,
    pub amounts: [u64; 2],
    pub fees_in_ranking_units: u128,
    pub costs: Costs,
    pub legs: Vec<Leg>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct SearchResult {
    pub best: Option<Route>,
    pub examined: usize,
    pub truncated: bool,
    pub unavailable: Vec<(Identity, Unavailable)>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum SearchError {
    Bounds,
    DuplicatePool(Identity),
    InvalidPoolPair(Identity),
}

fn oriented_quote(pool: &IndexedPool<'_>, asset_in: Identity, amount: u64, exact_output: bool) -> Option<Leg> {
    let slot = usize::from(pool.currencies[1] == asset_in);
    let asset_out = pool.currencies[1 - slot];
    let (input, output, root) = match pool.model {
        PoolModel::ConstantProduct(state) => {
            let direction = if slot == 0 { quote::Direction::AForB } else { quote::Direction::BForA };
            let quoted = if exact_output {
                quote::swap_exact_out(state, direction, u128::from(amount), quote::MAX_AMOUNT)
            } else {
                quote::swap_exact_in(state, direction, u128::from(amount), 1)
            }
            .ok()?;
            (u64::try_from(quoted.amount_in).ok()?, u64::try_from(quoted.amount_out).ok()?, None)
        }
        PoolModel::Concentrated { state, ticks, root, limits, fee_bps, step_limit } => {
            let amount = if exact_output {
                range::Amount::ExactOutput { output: amount, maximum_input: quote::MAX_AMOUNT as u64 }
            } else {
                range::Amount::ExactInput { gross: amount, minimum_output: 1 }
            };
            let direction = if slot == 0 { range::Direction::AToB } else { range::Direction::BToA };
            let request = range::Request { direction, amount, price_limit: limits[slot], fee_bps, step_limit };
            let quoted = range::quote_swap(state, ticks, request)?;
            if !quoted.meets_amount(amount) {
                return None;
            }
            (quoted.gross_input, quoted.output, Some(root))
        }
        PoolModel::Unavailable(_) => return None,
    };
    Some(Leg {
        pool: pool.identity,
        predecessor: pool.predecessor.clone(),
        currencies: [asset_in, asset_out],
        amounts: [input, output],
        tick_root: root,
    })
}

fn quote_path(
    origin: ChainSnapshot,
    pools: &BTreeMap<Identity, &IndexedPool<'_>>,
    path: &[(Identity, Identity)],
    search: Search,
) -> Option<Route> {
    let mut costs = Costs::default();
    for (identity, _) in path {
        costs = costs.accumulate(pools[identity].costs, search.costs)?;
    }
    let mut legs = Vec::with_capacity(path.len());
    match search.trade {
        Trade::ExactInput { gross, minimum_output } => {
            let mut amount = gross;
            for (identity, asset_in) in path {
                let leg = oriented_quote(pools[identity], *asset_in, amount, false)?;
                if !legs.is_empty() && leg.amounts[0] != amount {
                    return None;
                }
                amount = leg.amounts[1];
                legs.push(leg);
            }
            if amount < minimum_output {
                return None;
            }
        }
        Trade::ExactOutput { output, maximum_input } => {
            let mut amount = output;
            for (identity, asset_in) in path.iter().rev() {
                let leg = oriented_quote(pools[identity], *asset_in, amount, true)?;
                amount = leg.amounts[0];
                legs.push(leg);
            }
            if amount > maximum_input {
                return None;
            }
            legs.reverse();
        }
    }
    let (fee_units, denominator) = search.fee_units_per_shannon;
    let fees_in_ranking_units = (u128::from(costs.fee_shannons) * u128::from(fee_units)).div_ceil(u128::from(denominator));
    Some(Route { origin, amounts: [legs.first()?.amounts[0], legs.last()?.amounts[1]], fees_in_ranking_units, costs, legs })
}

fn compare(candidate: &Route, current: &Route, trade: Trade) -> Ordering {
    // Fee conversion multiplies two u64s. Adding one u64 token amount
    // to that product fits in u128.
    let better = match trade {
        Trade::ExactInput { .. } => (u128::from(candidate.amounts[1]) + current.fees_in_ranking_units)
            .cmp(&(u128::from(current.amounts[1]) + candidate.fees_in_ranking_units)),
        Trade::ExactOutput { .. } => (u128::from(current.amounts[0]) + current.fees_in_ranking_units)
            .cmp(&(u128::from(candidate.amounts[0]) + candidate.fees_in_ranking_units)),
    };
    better
        .then_with(|| current.costs.occupied_shannons.cmp(&candidate.costs.occupied_shannons))
        .then_with(|| current.legs.len().cmp(&candidate.legs.len()))
        .then_with(|| current.legs.iter().map(|leg| leg.pool).cmp(candidate.legs.iter().map(|leg| leg.pool)))
}

struct Path {
    currencies: Vec<Identity>,
    legs: Vec<(Identity, Identity)>,
}

pub fn discover(origin: ChainSnapshot, supplied: &[IndexedPool<'_>], search: Search) -> Result<SearchResult, SearchError> {
    if search.currency_in == search.currency_out
        || !(1..=4).contains(&search.maximum_hops)
        || !(1..=1024).contains(&search.maximum_examined)
        || search.fee_units_per_shannon.1 == 0
        || supplied.len() > 256
    {
        return Err(SearchError::Bounds);
    }
    let mut pools = BTreeMap::new();
    let mut unavailable = Vec::new();
    for pool in supplied {
        if pool.currencies[0] == pool.currencies[1] {
            return Err(SearchError::InvalidPoolPair(pool.identity));
        }
        if pools.insert(pool.identity, pool).is_some() {
            return Err(SearchError::DuplicatePool(pool.identity));
        }
        if let PoolModel::Unavailable(reason) = pool.model {
            unavailable.push((pool.identity, reason));
        }
    }
    unavailable.sort_by_key(|(pool, _)| *pool);
    let mut edges = BTreeMap::<Identity, Vec<(&IndexedPool<'_>, Identity)>>::new();
    for pool in pools.values().copied().filter(|pool| !matches!(pool.model, PoolModel::Unavailable(_))) {
        let [a, b] = pool.currencies;
        edges.entry(a).or_default().push((pool, b));
        edges.entry(b).or_default().push((pool, a));
    }
    let mut paths = VecDeque::from([Path { currencies: vec![search.currency_in], legs: Vec::new() }]);
    let mut result = SearchResult { best: None, examined: 0, truncated: false, unavailable };
    while let Some(path) = paths.pop_front() {
        let last = *path.currencies.last().expect("path has a first currency");
        if last == search.currency_out {
            if let Some(route) = quote_path(origin, &pools, &path.legs, search)
                && result.best.as_ref().is_none_or(|old| compare(&route, old, search.trade).is_gt())
            {
                result.best = Some(route);
            }
            continue;
        }
        if path.legs.len() == search.maximum_hops {
            continue;
        }
        for &(pool, next) in edges.get(&last).into_iter().flatten() {
            if path.currencies.contains(&next) {
                continue;
            }
            if result.examined == search.maximum_examined {
                result.truncated = true;
                break;
            }
            result.examined += 1;
            let mut extended = Path { currencies: path.currencies.clone(), legs: path.legs.clone() };
            extended.currencies.push(next);
            extended.legs.push((pool.identity, last));
            paths.push_back(extended);
        }
    }
    Ok(result)
}
