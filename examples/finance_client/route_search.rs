//! Bounded discovery and quotation over caller-supplied pool snapshots.

use super::{concentrated_swaps as range, concentrated_tick_index::TickIndex, quote, swap_fees::ExtensionAdjustment};
use ckb_types::packed::OutPoint;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, VecDeque},
};

#[path = "inventory_route.rs"]
pub mod inventory;
use inventory::{InventoryEffects, InventoryPricing, InventorySnapshot};
#[path = "governed_route.rs"]
pub mod governed;
use governed::{GovernedBook, GovernedPricing};

pub type Identity = [u8; 32];
const MAX_ROUTE_HOPS: usize = 4;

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
    pub(crate) fn accumulate(self, extra: Self, limit: Self) -> Option<Self> {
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
    IncompleteFeePolicyState,
    IncompleteExtensionState,
    UnsupportedExtension,
    StandaloneSettlementRequired,
}

#[derive(Clone, Copy, Debug)]
pub enum PoolModel<'a> {
    ConstantProduct(quote::PoolState),
    Concentrated { state: range::Snapshot, ticks: &'a TickIndex, root: Identity, limits: [u128; 2], fee_bps: u64, step_limit: usize },
    Governed(&'a GovernedBook<'a>),
    Inventory { snapshot: &'a InventorySnapshot, effects: InventoryEffects },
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

impl IndexedPool<'_> {
    fn unavailable(&self, origin: ChainSnapshot) -> Option<Unavailable> {
        match self.model {
            PoolModel::Unavailable(reason) => Some(reason),
            PoolModel::Concentrated { ticks, root, .. } if !ticks.matches(self.identity, root) => {
                Some(Unavailable::IncompleteTickState)
            }
            PoolModel::Governed(book) => book.unavailable(origin, self),
            PoolModel::Inventory { snapshot, .. } if !snapshot.matches(origin, self) => Some(Unavailable::IncompleteExtensionState),
            _ => None,
        }
    }

    fn standalone(&self) -> bool {
        matches!(self.model, PoolModel::Inventory { .. } | PoolModel::Governed(_))
    }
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
    pub inventory: Option<InventoryPricing>,
    pub governed: Option<GovernedPricing>,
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
    AliasedPredecessor,
}

#[derive(Clone, Copy, Debug)]
pub struct SplitSearch {
    pub currencies: [Identity; 2],
    pub trade: Trade,
    pub maximum_partitions: usize,
    pub maximum_examined: usize,
    pub shared_costs: Costs,
    pub costs: Costs,
    pub fee_units_per_shannon: (u64, u64),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SplitQuote {
    pub origin: ChainSnapshot,
    pub amounts: [u64; 2],
    pub fees_in_ranking_units: u128,
    pub costs: Costs,
    pub paths: [Vec<Leg>; 2],
}

/// Shared transaction plan view for a single route or disjoint split paths.
#[derive(Debug, Clone, Copy)]
pub struct RoutePlan<'a> {
    pub origin: ChainSnapshot,
    pub amounts: [u64; 2],
    pub costs: Costs,
    pub paths: &'a [Vec<Leg>],
}

#[derive(Debug, Eq, PartialEq)]
pub enum RoutePlanError {
    Bounds,
    WrongEndpoints,
    DiscontinuousPath,
    RepeatedCurrency,
    RepeatedPool,
    RepeatedPredecessor,
    AmountMismatch,
    TradeLimit,
}

impl<'a> From<&'a Route> for RoutePlan<'a> {
    fn from(route: &'a Route) -> Self {
        Self { origin: route.origin, amounts: route.amounts, costs: route.costs, paths: std::slice::from_ref(&route.legs) }
    }
}

impl<'a> From<&'a SplitQuote> for RoutePlan<'a> {
    fn from(quote: &'a SplitQuote) -> Self {
        Self { origin: quote.origin, amounts: quote.amounts, costs: quote.costs, paths: &quote.paths }
    }
}

impl RoutePlan<'_> {
    /// Validate caller-supplied path topology and the trader's amount bounds
    /// before a transaction builder resolves and re-quotes each leg.
    pub fn validate(&self, endpoints: [Identity; 2], trade: Trade) -> Result<(), RoutePlanError> {
        if endpoints[0] == endpoints[1] || !(1..=2).contains(&self.paths.len()) {
            return Err(RoutePlanError::Bounds);
        }
        let mut pools = BTreeSet::new();
        let mut predecessors = BTreeSet::new();
        let mut amounts = [0u64; 2];
        let mut inventory = None;
        let mut governed = None;
        for path in self.paths {
            if path.len() > MAX_ROUTE_HOPS {
                return Err(RoutePlanError::Bounds);
            }
            let (Some(first), Some(last)) = (path.first(), path.last()) else {
                return Err(RoutePlanError::Bounds);
            };
            if [first.currencies[0], last.currencies[1]] != endpoints {
                return Err(RoutePlanError::WrongEndpoints);
            }
            if path.windows(2).any(|pair| pair[0].currencies[1] != pair[1].currencies[0] || pair[0].amounts[1] != pair[1].amounts[0]) {
                return Err(RoutePlanError::DiscontinuousPath);
            }
            let mut currencies = BTreeSet::from([endpoints[0]]);
            for leg in path {
                if let Some(pricing) = &leg.inventory {
                    if self.paths.len() != 1 || path.len() != 1 || leg.tick_root.is_some() {
                        return Err(RoutePlanError::Bounds);
                    }
                    if [pricing.quote.fees.gross_debit, pricing.quote.output] != leg.amounts.map(u128::from) {
                        return Err(RoutePlanError::AmountMismatch);
                    }
                    inventory = Some(&pricing.quote.fees);
                }
                if let Some(pricing) = &leg.governed {
                    if self.paths.len() != 1 || path.len() != 1 || leg.tick_root.is_none() || leg.inventory.is_some() {
                        return Err(RoutePlanError::Bounds);
                    }
                    let ordered = match pricing.request.amount {
                        range::Amount::ExactInput { gross, minimum_output } => Trade::ExactInput { gross, minimum_output },
                        range::Amount::ExactOutput { output, maximum_input } => Trade::ExactOutput { output, maximum_input },
                    };
                    if ordered != trade {
                        return Err(RoutePlanError::TradeLimit);
                    }
                    if pricing.route_amounts() != Some(leg.amounts) {
                        return Err(RoutePlanError::AmountMismatch);
                    }
                    governed = Some(pricing);
                }
                if !currencies.insert(leg.currencies[1]) {
                    return Err(RoutePlanError::RepeatedCurrency);
                }
                if !pools.insert(leg.pool) {
                    return Err(RoutePlanError::RepeatedPool);
                }
                if !predecessors.insert(&leg.predecessor) {
                    return Err(RoutePlanError::RepeatedPredecessor);
                }
                if leg.amounts.contains(&0) {
                    return Err(RoutePlanError::AmountMismatch);
                }
            }
            amounts[0] = amounts[0].checked_add(first.amounts[0]).ok_or(RoutePlanError::AmountMismatch)?;
            amounts[1] = amounts[1].checked_add(last.amounts[1]).ok_or(RoutePlanError::AmountMismatch)?;
        }
        if amounts != self.amounts {
            return Err(RoutePlanError::AmountMismatch);
        }
        let pool_input = governed.map_or(amounts[0], |pricing| pricing.amounts[0]);
        let funded = |cap: u64| match inventory {
            Some(fees) => fees.gross_debit.checked_add(fees.unused_input) == Some(u128::from(cap)),
            None if governed.is_some() => pool_input <= cap,
            None => amounts[0] == cap,
        };
        let admitted = match trade {
            Trade::ExactInput { gross, minimum_output } => funded(gross) && amounts[1] >= minimum_output,
            Trade::ExactOutput { output, maximum_input } => {
                amounts[1] == output && pool_input <= maximum_input && (inventory.is_none() || funded(maximum_input))
            }
        };
        admitted.then_some(()).ok_or(RoutePlanError::TradeLimit)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct SplitResult {
    pub best: Option<SplitQuote>,
    pub examined: usize,
    pub path_discovery_truncated: bool,
    pub budget_exhausted: bool,
    pub sampled_partitions: bool,
    pub unavailable: Vec<(Identity, Unavailable)>,
}

fn oriented_quote(pool: &IndexedPool<'_>, asset_in: Identity, trade: Trade) -> Option<Leg> {
    let slot = usize::from(pool.currencies[1] == asset_in);
    let asset_out = pool.currencies[1 - slot];
    let (amount, exact_output) = match trade {
        Trade::ExactInput { gross, .. } => (gross, false),
        Trade::ExactOutput { output, .. } => (output, true),
    };
    let (input, output, root, inventory, governed) = match pool.model {
        PoolModel::ConstantProduct(state) => {
            let direction = if slot == 0 { quote::Direction::AForB } else { quote::Direction::BForA };
            let quoted = if exact_output {
                quote::swap_exact_out(state, direction, u128::from(amount), quote::MAX_AMOUNT)
            } else {
                quote::swap_exact_in(state, direction, u128::from(amount), 1)
            }
            .ok()?;
            (u64::try_from(quoted.amount_in).ok()?, u64::try_from(quoted.amount_out).ok()?, None, None, None)
        }
        PoolModel::Concentrated { state, ticks, root, limits, fee_bps, step_limit } => {
            let amount = if exact_output {
                range::Amount::ExactOutput { output: amount, maximum_input: quote::MAX_AMOUNT as u64 }
            } else {
                range::Amount::ExactInput { gross: amount, minimum_output: 1 }
            };
            let direction = if slot == 0 { range::Direction::AToB } else { range::Direction::BToA };
            let request = range::Request { direction, amount, price_limit: limits[slot], fee_bps, step_limit };
            let quoted = range::quote_swap(state, ticks.swap_ticks(), request)?;
            if !quoted.meets_amount(amount) {
                return None;
            }
            (quoted.gross_input, quoted.output, Some(root), None, None)
        }
        PoolModel::Governed(book) => {
            let priced = book.quote(asset_in, trade)?;
            let [input, output] = priced.route_amounts()?;
            (input, output, Some(book.balances.root), None, Some(priced))
        }
        PoolModel::Inventory { snapshot, effects } => {
            let priced = snapshot.quote_with_effects(asset_in, trade, effects).ok()?;
            (u64::try_from(priced.quote.fees.gross_debit).ok()?, u64::try_from(priced.quote.output).ok()?, None, Some(priced), None)
        }
        PoolModel::Unavailable(_) => return None,
    };
    Some(Leg {
        pool: pool.identity,
        predecessor: pool.predecessor.clone(),
        currencies: [asset_in, asset_out],
        amounts: [input, output],
        tick_root: root,
        inventory,
        governed,
    })
}

fn quote_path(
    origin: ChainSnapshot,
    pools: &BTreeMap<Identity, &IndexedPool<'_>>,
    path: &[(Identity, Identity)],
    search: Search,
) -> Option<Route> {
    let costs =
        path.iter().try_fold(Costs::default(), |costs, (identity, _)| costs.accumulate(pools[identity].costs, search.costs))?;
    let legs = quote_legs(pools, path, search.trade)?;
    let (fee_units, denominator) = search.fee_units_per_shannon;
    let fees_in_ranking_units = (u128::from(costs.fee_shannons) * u128::from(fee_units)).div_ceil(u128::from(denominator));
    Some(Route { origin, amounts: [legs.first()?.amounts[0], legs.last()?.amounts[1]], fees_in_ranking_units, costs, legs })
}

fn quote_legs(pools: &BTreeMap<Identity, &IndexedPool<'_>>, path: &[(Identity, Identity)], trade: Trade) -> Option<Vec<Leg>> {
    if let &[(identity, asset)] = path
        && pools[&identity].standalone()
    {
        return Some(vec![oriented_quote(pools[&identity], asset, trade)?]);
    }
    let mut legs = Vec::with_capacity(path.len());
    match trade {
        Trade::ExactInput { gross, minimum_output } => {
            let mut amount = gross;
            for (identity, asset_in) in path {
                let leg = oriented_quote(pools[identity], *asset_in, Trade::ExactInput { gross: amount, minimum_output: 1 })?;
                if path.len() > 1 && leg.amounts[0] != amount {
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
                let leg = oriented_quote(pools[identity], *asset_in, Trade::ExactOutput { output: amount, maximum_input })?;
                if leg.amounts[1] != amount {
                    return None;
                }
                amount = leg.amounts[0];
                legs.push(leg);
            }
            if amount > maximum_input {
                return None;
            }
            legs.reverse();
        }
    }
    Some(legs)
}

fn amount_rank(candidate: [u64; 2], candidate_fee: u128, current: [u64; 2], current_fee: u128, trade: Trade) -> Ordering {
    // Fee conversion multiplies two u64s. Adding one u64 token amount
    // to that product fits in u128.
    match trade {
        Trade::ExactInput { .. } => (u128::from(candidate[1]) + current_fee).cmp(&(u128::from(current[1]) + candidate_fee)),
        Trade::ExactOutput { .. } => (u128::from(current[0]) + current_fee).cmp(&(u128::from(candidate[0]) + candidate_fee)),
    }
}

fn compare(candidate: &Route, current: &Route, trade: Trade) -> Ordering {
    let rebate = |route: &Route| {
        let Some(leg) = route.legs.first() else { return 0 };
        if let Some(price) = leg.governed.as_ref().and_then(|pricing| pricing.extension.as_ref()) {
            return price.settlement.rebate;
        }
        match leg.inventory.as_ref().map(|priced| priced.quote.fees.extension) {
            Some(ExtensionAdjustment::Rebate(amount)) => amount,
            _ => 0,
        }
    };
    let spend = (u128::from(current.amounts[0]) + rebate(candidate)).cmp(&(u128::from(candidate.amounts[0]) + rebate(current)));
    let amount = match trade {
        Trade::ExactInput { .. } => {
            amount_rank(candidate.amounts, candidate.fees_in_ranking_units, current.amounts, current.fees_in_ranking_units, trade)
                .then(spend)
        }
        Trade::ExactOutput { .. } => (u128::from(current.amounts[0]) + current.fees_in_ranking_units + rebate(candidate))
            .cmp(&(u128::from(candidate.amounts[0]) + candidate.fees_in_ranking_units + rebate(current))),
    };
    amount
        .then_with(|| current.costs.occupied_shannons.cmp(&candidate.costs.occupied_shannons))
        .then_with(|| current.legs.len().cmp(&candidate.legs.len()))
        .then_with(|| current.legs.iter().map(|leg| leg.pool).cmp(candidate.legs.iter().map(|leg| leg.pool)))
}

/// Quote two direct legs over distinct pool states. Shared transaction costs
/// are charged once. A bounded partition grid may leave allocations unexamined.
pub fn discover_direct_split(
    origin: ChainSnapshot,
    supplied: &[IndexedPool<'_>],
    search: SplitSearch,
) -> Result<SplitResult, SearchError> {
    if supplied.len() > 256 {
        return Err(SearchError::Bounds);
    }
    let direct = supplied
        .iter()
        .filter(|pool| pool.currencies == search.currencies || pool.currencies == [search.currencies[1], search.currencies[0]])
        .cloned()
        .collect::<Vec<_>>();
    discover_split(origin, &direct, 1, 256, search)
}

/// Search two complete simple paths with disjoint pool predecessors.
pub fn discover_split(
    origin: ChainSnapshot,
    supplied: &[IndexedPool<'_>],
    maximum_hops: usize,
    maximum_discovered: usize,
    search: SplitSearch,
) -> Result<SplitResult, SearchError> {
    let amount = match search.trade {
        Trade::ExactInput { gross, .. } => gross,
        Trade::ExactOutput { output, .. } => output,
    };
    if search.currencies[0] == search.currencies[1]
        || !(2..=quote::MAX_AMOUNT as u64).contains(&amount)
        || !(1..=256).contains(&search.maximum_partitions)
        || !(1..=1024).contains(&search.maximum_examined)
        || !(1..=MAX_ROUTE_HOPS).contains(&maximum_hops)
        || !(1..=256).contains(&maximum_discovered)
        || search.fee_units_per_shannon.1 == 0
        || supplied.len() > 256
    {
        return Err(SearchError::Bounds);
    }
    let partitions = (amount - 1).min(search.maximum_partitions as u64);
    let mut market = catalog(origin, supplied)?;
    market.unavailable.extend(
        market
            .pools
            .values()
            .filter(|pool| pool.standalone() && pool.unavailable(origin).is_none())
            .map(|pool| (pool.identity, Unavailable::StandaloneSettlementRequired)),
    );
    market.unavailable.sort_by_key(|(pool, _)| *pool);
    let mut predecessors = std::collections::BTreeSet::new();
    if !market.pools.values().all(|pool| predecessors.insert(pool.predecessor.clone())) {
        return Err(SearchError::AliasedPredecessor);
    }
    let (paths, _, truncated) = find_paths(origin, &market.pools, search.currencies, maximum_hops, maximum_discovered, false);
    let mut result = SplitResult {
        best: None,
        examined: 0,
        path_discovery_truncated: truncated,
        budget_exhausted: false,
        sampled_partitions: partitions < amount - 1,
        unavailable: market.unavailable,
    };
    let mut pairs = Vec::new();
    for (index, left) in paths.iter().enumerate() {
        for right in &paths[index + 1..] {
            if left.legs.iter().any(|(id, _)| right.legs.iter().any(|(other, _)| id == other)) {
                continue;
            }
            let costs =
                left.legs.iter().chain(&right.legs).try_fold(search.shared_costs, |costs, (identity, _)| {
                    costs.accumulate(market.pools[identity].costs, search.costs)
                });
            if let Some(costs) = costs {
                pairs.push((&left.legs, &right.legs, costs));
            }
        }
    }
    let (fee_units, denominator) = search.fee_units_per_shannon;
    for step in 1..=partitions {
        let share = amount * step / (partitions + 1);
        for &(left, right, costs) in &pairs {
            if result.examined == search.maximum_examined {
                result.budget_exhausted = true;
                return Ok(result);
            }
            result.examined += 1;
            let branch_trade = |value| match search.trade {
                Trade::ExactInput { .. } => Trade::ExactInput { gross: value, minimum_output: 1 },
                Trade::ExactOutput { maximum_input, .. } => Trade::ExactOutput { output: value, maximum_input },
            };
            let Some(left) = quote_legs(&market.pools, left, branch_trade(share)) else { continue };
            let Some(right) = quote_legs(&market.pools, right, branch_trade(amount - share)) else { continue };
            let Some(input) = left[0].amounts[0].checked_add(right[0].amounts[0]) else { continue };
            let Some(output) = left.last().unwrap().amounts[1].checked_add(right.last().unwrap().amounts[1]) else { continue };
            let meets_amount = match search.trade {
                Trade::ExactInput { gross, minimum_output } => input == gross && output >= minimum_output,
                Trade::ExactOutput { output: desired, maximum_input } => output == desired && input <= maximum_input,
            };
            if !meets_amount {
                continue;
            }
            let fee = (u128::from(costs.fee_shannons) * u128::from(fee_units)).div_ceil(u128::from(denominator));
            let better = result.best.as_ref().is_none_or(|current| {
                amount_rank([input, output], fee, current.amounts, current.fees_in_ranking_units, search.trade)
                    .then_with(|| current.costs.occupied_shannons.cmp(&costs.occupied_shannons))
                    .is_gt()
            });
            if better {
                result.best =
                    Some(SplitQuote { origin, amounts: [input, output], fees_in_ranking_units: fee, costs, paths: [left, right] });
            }
        }
    }
    Ok(result)
}

struct Path {
    currencies: Vec<Identity>,
    legs: Vec<(Identity, Identity)>,
}

struct Market<'a, 'ticks> {
    pools: BTreeMap<Identity, &'a IndexedPool<'ticks>>,
    unavailable: Vec<(Identity, Unavailable)>,
}

fn catalog<'a, 'ticks>(origin: ChainSnapshot, supplied: &'a [IndexedPool<'ticks>]) -> Result<Market<'a, 'ticks>, SearchError> {
    let mut pools = BTreeMap::new();
    let mut unavailable = Vec::new();
    for pool in supplied {
        if pool.currencies[0] == pool.currencies[1] {
            return Err(SearchError::InvalidPoolPair(pool.identity));
        }
        if pools.insert(pool.identity, pool).is_some() {
            return Err(SearchError::DuplicatePool(pool.identity));
        }
        if let Some(reason) = pool.unavailable(origin) {
            unavailable.push((pool.identity, reason));
        }
    }
    unavailable.sort_by_key(|(pool, _)| *pool);
    Ok(Market { pools, unavailable })
}

fn find_paths(
    origin: ChainSnapshot,
    pools: &BTreeMap<Identity, &IndexedPool<'_>>,
    currencies: [Identity; 2],
    maximum_hops: usize,
    maximum_examined: usize,
    standalone: bool,
) -> (Vec<Path>, usize, bool) {
    let mut edges = BTreeMap::<Identity, Vec<(&IndexedPool<'_>, Identity)>>::new();
    for pool in pools.values().copied().filter(|pool| pool.unavailable(origin).is_none()) {
        let [a, b] = pool.currencies;
        edges.entry(a).or_default().push((pool, b));
        edges.entry(b).or_default().push((pool, a));
    }
    let mut paths = VecDeque::from([Path { currencies: vec![currencies[0]], legs: Vec::new() }]);
    let mut complete = Vec::new();
    let mut examined = 0;
    let mut truncated = false;
    while let Some(path) = paths.pop_front() {
        let last = *path.currencies.last().expect("path has a first currency");
        if last == currencies[1] {
            complete.push(path);
            continue;
        }
        if path.legs.len() == maximum_hops {
            continue;
        }
        for &(pool, next) in edges.get(&last).into_iter().flatten() {
            if path.currencies.contains(&next) {
                continue;
            }
            if pool.standalone() && (!standalone || !path.legs.is_empty() || next != currencies[1]) {
                continue;
            }
            if examined == maximum_examined {
                truncated = true;
                break;
            }
            examined += 1;
            let mut extended = Path { currencies: path.currencies.clone(), legs: path.legs.clone() };
            extended.currencies.push(next);
            extended.legs.push((pool.identity, last));
            paths.push_back(extended);
        }
    }
    (complete, examined, truncated)
}

pub fn discover(origin: ChainSnapshot, supplied: &[IndexedPool<'_>], search: Search) -> Result<SearchResult, SearchError> {
    if search.currency_in == search.currency_out
        || !(1..=MAX_ROUTE_HOPS).contains(&search.maximum_hops)
        || !(1..=1024).contains(&search.maximum_examined)
        || search.fee_units_per_shannon.1 == 0
        || supplied.len() > 256
    {
        return Err(SearchError::Bounds);
    }
    let market = catalog(origin, supplied)?;
    let (paths, examined, truncated) = find_paths(
        origin,
        &market.pools,
        [search.currency_in, search.currency_out],
        search.maximum_hops,
        search.maximum_examined,
        true,
    );
    let mut result = SearchResult { best: None, examined, truncated, unavailable: market.unavailable };
    for path in paths {
        if let Some(route) = quote_path(origin, &market.pools, &path.legs, search)
            && result.best.as_ref().is_none_or(|old| compare(&route, old, search.trade).is_gt())
        {
            result.best = Some(route);
        }
    }
    Ok(result)
}
