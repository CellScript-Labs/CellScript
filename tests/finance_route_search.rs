#[path = "../examples/finance_client/concentrated_extension_pair.rs"]
#[allow(dead_code)]
mod concentrated_extension_pair;
#[path = "../examples/finance_client/concentrated_pool.rs"]
#[allow(dead_code)]
mod concentrated_pool;
#[path = "../examples/finance_client/concentrated_positions.rs"]
#[allow(dead_code)]
mod concentrated_positions;
#[path = "../examples/finance_client/concentrated_settlement.rs"]
#[allow(dead_code)]
mod concentrated_settlement;
#[path = "../examples/finance_client/concentrated_swaps.rs"]
#[allow(dead_code)]
mod concentrated_swaps;
#[path = "../examples/finance_client/concentrated_tick_index.rs"]
#[allow(dead_code)]
mod concentrated_tick_index;
#[path = "../examples/finance_client/inventory_curve.rs"]
#[allow(dead_code)]
mod inventory_curve;
#[path = "../examples/finance_client/quote.rs"]
#[allow(dead_code)]
mod quote;
#[path = "../examples/finance_client/route_search.rs"]
mod route_search;
#[path = "../examples/finance_client/swap_fees.rs"]
#[allow(dead_code)]
mod swap_fees;

use ckb_types::{packed, prelude::*};
use quote::{Direction, PoolState};
use route_search::governed::{ExtensionOffer, ExtensionVault, FeeCustody, FeePolicyBinding, GovernedBook, SettlementShape};
use route_search::{
    discover, discover_direct_split, discover_split, ChainSnapshot, Costs, IndexedPool, PoolModel, RoutePlan, RoutePlanError, Search,
    SearchError, SplitSearch, Trade, Unavailable,
};

const A: [u8; 32] = [1; 32];
const B: [u8; 32] = [2; 32];
const C: [u8; 32] = [3; 32];
const CHAIN: ChainSnapshot = ChainSnapshot { genesis: [4; 32], tip: [5; 32], height: 100, confirmed: true };

fn out_point(id: u8) -> packed::OutPoint {
    packed::OutPoint::new([id; 32].pack(), 2)
}

fn fixed_pool(id: u8, currencies: [[u8; 32]; 2], reserve_out: u128, fee_shannons: u64) -> IndexedPool<'static> {
    IndexedPool {
        identity: [id; 32],
        predecessor: out_point(id),
        currencies,
        costs: Costs { fee_shannons, occupied_shannons: 100, witness_bytes: 50, cycles: 100_000 },
        model: PoolModel::ConstantProduct(PoolState { reserve_a: 100_000, reserve_b: reserve_out, total_lp: 90_000, fee_bps: 30 }),
    }
}

fn request(trade: Trade) -> Search {
    Search {
        currency_in: A,
        currency_out: C,
        trade,
        maximum_hops: 4,
        maximum_examined: 128,
        costs: Costs { fee_shannons: 100, occupied_shannons: 1000, witness_bytes: 500, cycles: 1_000_000 },
        fee_units_per_shannon: (0, 1),
    }
}

fn split_request(trade: Trade) -> SplitSearch {
    SplitSearch {
        currencies: [A, C],
        trade,
        maximum_partitions: 256,
        maximum_examined: 1024,
        shared_costs: Costs { fee_shannons: 5, occupied_shannons: 50, witness_bytes: 10, cycles: 500 },
        costs: Costs { fee_shannons: 100, occupied_shannons: 1000, witness_bytes: 500, cycles: 1_000_000 },
        fee_units_per_shannon: (3, 2),
    }
}

#[test]
fn multi_pool_transaction_plan_rechecks_continuity_predecessors_and_amounts() {
    let market = [
        fixed_pool(10, [A, B], 400_000, 1),
        fixed_pool(11, [B, C], 300_000, 1),
        fixed_pool(12, [A, B], 405_000, 1),
        fixed_pool(13, [B, C], 302_000, 1),
    ];
    let trade = Trade::ExactOutput { output: 500, maximum_input: 1000 };
    let search = split_request(trade);
    let split = discover_split(CHAIN, &market, 2, 16, search).unwrap().best.unwrap();
    assert_eq!(split.paths.each_ref().map(Vec::len), [2, 2]);
    let plan = RoutePlan::from(&split);
    assert_eq!((plan.origin, plan.costs), (CHAIN, split.costs));
    assert_eq!(plan.validate([A, C], trade), Ok(()));
    let single = discover(CHAIN, &market, request(trade)).unwrap().best.unwrap();
    assert_eq!(single.legs.len(), 2);
    assert_eq!(RoutePlan::from(&single).validate([A, C], trade), Ok(()));

    let mut altered = split.clone();
    altered.paths[1][0].predecessor = split.paths[0][0].predecessor.clone();
    assert_eq!(RoutePlan::from(&altered).validate([A, C], trade), Err(RoutePlanError::RepeatedPredecessor));
    let mut altered = split.clone();
    altered.paths[1][0].pool = split.paths[0][0].pool;
    assert_eq!(RoutePlan::from(&altered).validate([A, C], trade), Err(RoutePlanError::RepeatedPool));
    let mut altered = split.clone();
    altered.paths[0][0].amounts[1] += 1;
    assert_eq!(RoutePlan::from(&altered).validate([A, C], trade), Err(RoutePlanError::DiscontinuousPath));
    let mut altered = split.clone();
    altered.amounts[1] -= 1;
    assert_eq!(RoutePlan::from(&altered).validate([A, C], trade), Err(RoutePlanError::AmountMismatch));
    let tighter = Trade::ExactOutput { output: 500, maximum_input: split.amounts[0] - 1 };
    assert_eq!(RoutePlan::from(&split).validate([A, C], tighter), Err(RoutePlanError::TradeLimit));
}

#[test]
fn direct_splits_match_independent_exhaustive_inputs_and_outputs() {
    let mut first = fixed_pool(10, [A, C], 5_000, 2);
    first.model = PoolModel::ConstantProduct(PoolState { reserve_a: 500, reserve_b: 5_000, total_lp: 1500, fee_bps: 30 });
    let mut reversed = fixed_pool(11, [C, A], 600, 3);
    reversed.model = PoolModel::ConstantProduct(PoolState { reserve_a: 5600, reserve_b: 600, total_lp: 1500, fee_bps: 95 });
    let market = [reversed, first];
    let price = |gross: u64, input_reserve: u64, output_reserve: u64, fee: u64| {
        let effective = gross * (10_000 - fee);
        output_reserve * effective / (input_reserve * 10_000 + effective)
    };
    let first_price = |input| price(input, 500, 5000, 30);
    let second_price = |input| price(input, 600, 5600, 95);
    let total = 161;
    let brute_output = (1..total).map(|part| first_price(part) + second_price(total - part)).max().unwrap();
    let wanted = split_request(Trade::ExactInput { gross: total, minimum_output: brute_output });
    let computed = discover_direct_split(CHAIN, &market, wanted).unwrap();
    assert_eq!(computed.examined, 160);
    assert!(!computed.budget_exhausted && !computed.sampled_partitions);
    let selected = computed.best.unwrap();
    assert_eq!(selected.amounts, [total, brute_output]);
    assert_eq!(selected.fees_in_ranking_units, 15);
    assert_eq!(selected.costs.fee_shannons, 10);
    assert_eq!(selected.paths.each_ref().map(|path| path[0].currencies), [[A, C]; 2]);
    assert_eq!(selected.paths.each_ref().map(|path| path[0].predecessor.clone()), [out_point(10), out_point(11)]);
    let exact_output = 213;
    let brute_input = (1..exact_output)
        .map(|part| {
            let left = (1..100).find(|input| first_price(*input) >= part).unwrap();
            let right = (1..100).find(|input| second_price(*input) >= exact_output - part).unwrap();
            left + right
        })
        .min()
        .unwrap();
    let exact = split_request(Trade::ExactOutput { output: exact_output, maximum_input: brute_input });
    let actual = discover_direct_split(CHAIN, &market, exact).unwrap().best.unwrap();
    assert_eq!(actual.amounts, [brute_input, exact_output]);
    let too_low = SplitSearch { trade: Trade::ExactOutput { output: exact_output, maximum_input: brute_input - 1 }, ..exact };
    assert!(discover_direct_split(CHAIN, &market, too_low).unwrap().best.is_none());
    let insufficient_costs = SplitSearch { costs: Costs { fee_shannons: 9, ..exact.costs }, ..exact };
    assert!(discover_direct_split(CHAIN, &market, insufficient_costs).unwrap().best.is_none());
}

#[test]
fn split_discovery_preserves_budget_and_reviewable_unavailable_outcomes() {
    let one = fixed_pool(10, [A, C], 100_000, 1);
    let two = fixed_pool(11, [A, C], 400_000, 2);
    let mut third = fixed_pool(12, [A, C], 500_000, 3);
    third.model = PoolModel::Unavailable(Unavailable::UnsupportedExtension);
    let search = SplitSearch {
        maximum_partitions: 4,
        maximum_examined: 2,
        ..split_request(Trade::ExactInput { gross: 1000, minimum_output: 1 })
    };
    let pools = [third, one, two];
    let result = discover_direct_split(CHAIN, &pools, search).unwrap();
    assert_eq!(result.examined, 2);
    assert!(result.budget_exhausted && result.sampled_partitions && result.best.is_some());
    assert_eq!(result.unavailable, [([12; 32], Unavailable::UnsupportedExtension)]);
    let reversed = pools.clone().into_iter().rev().collect::<Vec<_>>();
    assert_eq!(result, discover_direct_split(CHAIN, &reversed, search).unwrap());
    let mut aliased = pools;
    aliased[0].predecessor = aliased[1].predecessor.clone();
    assert_eq!(discover_direct_split(CHAIN, &aliased, search), Err(SearchError::AliasedPredecessor));
}

#[test]
fn split_ranking_counts_absolute_transaction_fees_once() {
    let first = fixed_pool(10, [A, C], 100_000, 1);
    let second = fixed_pool(11, [A, C], 100_000, 1);
    let expensive = fixed_pool(12, [A, C], 150_000, 80);
    let market = [first, expensive, second];
    let pure = SplitSearch { fee_units_per_shannon: (0, 1), ..split_request(Trade::ExactInput { gross: 101, minimum_output: 1 }) };
    let higher_output = discover_direct_split(CHAIN, &market, pure).unwrap().best.unwrap();
    assert!(higher_output.paths.iter().flatten().any(|leg| leg.pool == [12; 32]));
    let rated = SplitSearch { fee_units_per_shannon: (2, 1), ..pure };
    let better_net = discover_direct_split(CHAIN, &market, rated).unwrap().best.unwrap();
    assert_eq!(better_net.paths.each_ref().map(|path| path[0].pool), [[10; 32], [11; 32]]);
    assert_eq!(better_net.fees_in_ranking_units, 14);
    assert_eq!(better_net.costs.fee_shannons, pure.shared_costs.fee_shannons + 2);
    assert!(better_net.amounts[1] < higher_output.amounts[1]);
}

#[test]
fn mixed_paths_match_an_independent_integer_split_and_conserve_intermediate_units() {
    let catalog = [fixed_pool(10, [A, C], 220_000, 0), fixed_pool(11, [A, B], 100_000, 0), fixed_pool(12, [B, C], 218_000, 0)];
    let output = |gross: u64, reserve: u64| reserve * gross * 9970 / (1_000_000_000 + gross * 9970);
    let reference = (1..201).map(|portion| output(portion, 220_000) + output(output(201 - portion, 100_000), 218_000)).max().unwrap();
    let request = split_request(Trade::ExactInput { gross: 201, minimum_output: reference });
    let observed = discover_split(CHAIN, &catalog, 2, 16, request).unwrap();
    assert!(!observed.path_discovery_truncated);
    assert_eq!(observed.examined, 200);
    let selected = observed.best.unwrap();
    assert_eq!(selected.amounts, [201, reference]);
    let [direct, via] = selected.paths;
    assert_eq!(direct.len(), 1);
    assert_eq!(via.len(), 2);
    assert_eq!(via[0].amounts[1], via[1].amounts[0]);
    assert_eq!(via[0].currencies[1], B);
    let limited = discover_split(CHAIN, &catalog, 2, 2, request).unwrap();
    assert!(limited.path_discovery_truncated);
    assert!(limited.best.is_none());

    let wanted = 215;
    let min_input = |minimum, reserve| (1..300).find(|&input| output(input, reserve) >= minimum).unwrap();
    let reference = (1..wanted)
        .map(|portion| min_input(portion, 220_000) + min_input(min_input(wanted - portion, 218_000), 100_000))
        .min()
        .unwrap();
    let request = split_request(Trade::ExactOutput { output: wanted, maximum_input: reference });
    let exact = discover_split(CHAIN, &catalog, 2, 16, request).unwrap().best.unwrap();
    assert_eq!(exact.amounts, [reference, wanted]);
    assert_eq!(exact.paths[1][0].amounts[1], exact.paths[1][1].amounts[0]);
}

#[test]
fn rejects_split_paths_when_they_need_the_same_predecessor() {
    const D: [u8; 32] = [9; 32];
    let pools = [
        fixed_pool(10, [A, B], 200_000, 0),
        fixed_pool(11, [B, C], 200_000, 0),
        fixed_pool(12, [B, D], 200_000, 0),
        fixed_pool(13, [D, C], 200_000, 0),
    ];
    let trade = Trade::ExactInput { gross: 70, minimum_output: 1 };
    assert!(discover(CHAIN, &pools, request(trade)).unwrap().best.is_some());
    let observed = discover_split(CHAIN, &pools, 3, 24, split_request(trade)).unwrap();
    assert!(!observed.path_discovery_truncated);
    assert!(observed.best.is_none());
    assert_eq!(observed.examined, 0);
}

#[test]
fn ranks_by_fee_adjusted_output_and_preserves_live_pool_coordinates() {
    let ab = fixed_pool(10, [A, B], 100_000, 1);
    let bc = fixed_pool(11, [B, C], 200_000, 1);
    let ac = fixed_pool(12, [A, C], 200_000, 20);
    let mut hooked = fixed_pool(13, [A, C], 9_000_000, 0);
    hooked.model = PoolModel::Unavailable(Unavailable::UnsupportedExtension);
    let mut incomplete = fixed_pool(14, [A, C], 9_000_000, 0);
    incomplete.model = PoolModel::Unavailable(Unavailable::IncompleteTickState);
    let pools = [hooked, bc, incomplete, ac, ab];
    let wanted = request(Trade::ExactInput { gross: 1000, minimum_output: 1900 });
    let direct = discover(CHAIN, &pools, wanted).unwrap();
    assert_eq!(direct.unavailable, [([13; 32], Unavailable::UnsupportedExtension), ([14; 32], Unavailable::IncompleteTickState)]);
    let direct = direct.best.unwrap();
    assert_eq!(direct.legs.len(), 1);
    assert_eq!(direct.legs[0].predecessor, out_point(12));

    let priced = Search { fee_units_per_shannon: (2, 1), ..wanted };
    let route = discover(CHAIN, &pools, priced).unwrap().best.unwrap();
    assert_eq!(route.origin, CHAIN);
    assert_eq!(route.legs.iter().map(|leg| leg.pool).collect::<Vec<_>>(), [[10; 32], [11; 32]]);
    assert_eq!(route.legs[0].amounts[1], route.legs[1].amounts[0]);
    assert_eq!(route.fees_in_ranking_units, 4);
    assert!(direct.amounts[1] > route.amounts[1]);
    assert!(u128::from(direct.amounts[1]) - 40 < u128::from(route.amounts[1]) - route.fees_in_ranking_units);

    let over_capacity = Search { costs: Costs { occupied_shannons: 100, ..wanted.costs }, ..priced };
    assert_eq!(discover(CHAIN, &pools, over_capacity).unwrap().best.unwrap().legs.len(), 1);
    let reordered = pools.into_iter().rev().collect::<Vec<_>>();
    assert_eq!(discover(CHAIN, &reordered, priced).unwrap().best, Some(route));
}

#[test]
fn quotes_exact_output_backwards_and_rejects_partial_fills() {
    let portfolios = [fixed_pool(10, [A, B], 100_000, 1), fixed_pool(11, [B, C], 200_000, 1)];
    let wanted = request(Trade::ExactOutput { output: 1900, maximum_input: 1000 });
    let result = discover(CHAIN, &portfolios, wanted).unwrap().best.unwrap();
    let state_1 = match portfolios[0].model {
        PoolModel::ConstantProduct(state) => state,
        _ => unreachable!(),
    };
    let state_2 = match portfolios[1].model {
        PoolModel::ConstantProduct(state) => state,
        _ => unreachable!(),
    };
    let second = quote::swap_exact_out(state_2, Direction::AForB, 1900, 1000).unwrap();
    let first = quote::swap_exact_out(state_1, Direction::AForB, second.amount_in, 1000).unwrap();
    assert_eq!(result.amounts, [first.amount_in as u64, 1900]);
    assert_eq!(result.legs[0].amounts[1], result.legs[1].amounts[0]);
    let excessive = Search { trade: Trade::ExactOutput { output: 1900, maximum_input: result.amounts[0] - 1 }, ..wanted };
    assert!(discover(CHAIN, &portfolios, excessive).unwrap().best.is_none());
}

#[test]
fn supports_concentrated_estimates_with_root_coordinate_and_explicit_price_limit() {
    let state = concentrated_swaps::Snapshot {
        price: 1 << 32,
        liquidity: 300_000,
        principal: [1_000_000; 2],
        fee_inventory: [0; 2],
        growth: [0; 2],
    };
    let leaves = [
        (4036, concentrated_tick_index::Tick { gross: 100_000, net: 100_000, growth_outside: [0; 2] }),
        (4156, concentrated_tick_index::Tick { gross: 100_000, net: -100_000, growth_outside: [0; 2] }),
    ];
    let root = hex::decode("d4475c985f6b3e055d2300d495dca07c76f66fd318fb6928c654208999aa6d93").unwrap().try_into().unwrap();
    let ticks = concentrated_tick_index::TickIndex::reconstruct([20; 32], root, leaves).unwrap();
    let model =
        PoolModel::Concentrated { state, ticks: &ticks, root, limits: [4_218_353_309, 4_372_972_750], fee_bps: 30, step_limit: 4 };
    let pool = IndexedPool { model, ..fixed_pool(20, [A, C], 200_000, 10) };
    let wanted = request(Trade::ExactInput { gross: 5000, minimum_output: 4000 });
    let quote = discover(CHAIN, std::slice::from_ref(&pool), wanted).unwrap().best.unwrap();
    assert_eq!(quote.legs[0].tick_root, Some(root));
    assert_eq!(quote.legs[0].predecessor, out_point(20));
    assert_eq!(quote.amounts, [4249, 4165]);

    let wanted = request(Trade::ExactOutput { output: 4200, maximum_input: 5000 });
    let result = discover(CHAIN, std::slice::from_ref(&pool), wanted).unwrap();
    assert!(result.best.is_none());

    let stale = IndexedPool {
        model: PoolModel::Concentrated {
            state,
            ticks: &ticks,
            root: [19; 32],
            limits: [4_218_353_309, 4_372_972_750],
            fee_bps: 30,
            step_limit: 4,
        },
        ..pool.clone()
    };
    let wrong_pool = IndexedPool { identity: [21; 32], predecessor: out_point(21), ..pool.clone() };
    let bad = [stale, wrong_pool];
    let expected = [([20; 32], Unavailable::IncompleteTickState), ([21; 32], Unavailable::IncompleteTickState)];
    let skipped = discover(CHAIN, &bad, wanted).unwrap();
    assert!(skipped.best.is_none());
    assert_eq!(skipped.examined, 0);
    assert_eq!(skipped.unavailable, expected);
    let skipped = discover_direct_split(CHAIN, &bad, split_request(wanted.trade)).unwrap();
    assert_eq!(skipped.unavailable, expected);
    assert!(skipped.best.is_none());

    let range_first = IndexedPool { currencies: [A, B], ..pool.clone() };
    let portfolios = [range_first, fixed_pool(11, [B, C], 100_000, 1)];
    let oversized = request(Trade::ExactInput { gross: 5000, minimum_output: 1 });
    assert!(discover(CHAIN, &portfolios, oversized).unwrap().best.is_none(), "first leg must consume the whole routed order");

    let range_pool = IndexedPool { currencies: [B, C], ..pool };
    let portfolios = [fixed_pool(10, [A, B], 100_000, 1), range_pool];
    let wanted = request(Trade::ExactOutput { output: 1200, maximum_input: 2000 });
    let mixed = discover(CHAIN, &portfolios, wanted).unwrap().best.unwrap();
    assert_eq!(mixed.legs.len(), 2);
    assert_eq!(mixed.legs[0].amounts[1], mixed.legs[1].amounts[0]);
    assert_eq!(mixed.legs[1].tick_root, Some(root));
    let oversized = request(Trade::ExactInput { gross: 8000, minimum_output: 1 });
    assert!(discover(CHAIN, &portfolios, oversized).unwrap().best.is_none(), "second leg must consume the entire intermediate amount");
}

#[test]
fn governed_routes_bind_policy_and_preserve_price_limited_debits() {
    let leaves = [
        (4036, concentrated_tick_index::Tick { gross: 100_000, net: 100_000, growth_outside: [0; 2] }),
        (4156, concentrated_tick_index::Tick { gross: 100_000, net: -100_000, growth_outside: [0; 2] }),
    ];
    let root = hex::decode("d4475c985f6b3e055d2300d495dca07c76f66fd318fb6928c654208999aa6d93").unwrap().try_into().unwrap();
    let ticks = concentrated_tick_index::TickIndex::reconstruct([20; 32], root, leaves).unwrap();
    let balances = concentrated_pool::PoolBalances {
        price: 1 << 32,
        tick: 4096,
        liquidity: 300_000,
        root,
        principal: [1_000_000; 2],
        position_fees: [0; 2],
        protocol_fees: [0; 2],
        growth: [0; 2],
        surplus: [0; 2],
        revision: 0,
    };
    let costs = fixed_pool(20, [A, C], 100_000, 1).costs;
    let exact_input = Trade::ExactInput { gross: 5000, minimum_output: 4000 };
    let exact_output = Trade::ExactOutput { output: 1000, maximum_input: 2000 };
    for (custody, share_bps) in
        [(FeeCustody::PositionFees, 0), (FeeCustody::InPoolTreasury, 2500), (FeeCustody::IndependentTreasury, 2500)]
    {
        let book = GovernedBook {
            origin: CHAIN,
            pool: [20; 32],
            predecessor: out_point(20),
            currencies: [A, C],
            balances,
            ticks: &ticks,
            rates: [30, 900],
            limits: [4_218_353_309, 4_372_972_750],
            step_limit: 4,
            policy: FeePolicyBinding { state: out_point(21), executable: out_point(22), revision: 9, share_bps, custody },
            extension: None,
        };
        let pool = book.indexed_pool(costs);
        let market = [pool.clone(), fixed_pool(12, [A, C], 50_000, 1)];
        let mut route = discover(CHAIN, &market, request(exact_input)).unwrap().best.unwrap();
        assert_eq!(route.amounts, [4249, 4165]);
        assert_eq!(route.legs[0].tick_root, Some(root));
        assert_eq!(route.legs[0].predecessor, out_point(20));
        let exact_in = route.legs[0].governed.as_ref().unwrap();
        assert_eq!(exact_in.policy, book.policy);
        assert_eq!(exact_in.request.fee_bps, 30);
        assert_eq!(RoutePlan::from(&route).validate([A, C], exact_input), Ok(()));
        route.legs[0].governed.as_mut().unwrap().request.amount =
            concentrated_swaps::Amount::ExactInput { gross: 6000, minimum_output: 4000 };
        assert_eq!(RoutePlan::from(&route).validate([A, C], exact_input), Err(RoutePlanError::TradeLimit));

        let route = discover(CHAIN, &market, request(exact_output)).unwrap().best.unwrap();
        let exact_out = route.legs[0].governed.as_ref().unwrap();
        assert_eq!(RoutePlan::from(&route).validate([A, C], exact_output), Ok(()));
        assert_eq!(exact_out.request.fee_bps, 900);
        assert_eq!(exact_out.amounts[1], 1000);
        assert_eq!(exact_out.protocol_fee > 0, share_bps > 0);
        let retained = if custody == FeeCustody::InPoolTreasury { exact_out.protocol_fee } else { 0 };
        assert_eq!(exact_out.successor.protocol_fees, [retained, 0]);

        let after_update = ChainSnapshot { tip: [6; 32], height: CHAIN.height + 1, ..CHAIN };
        let stale = discover(after_update, std::slice::from_ref(&pool), request(exact_output)).unwrap();
        assert!(stale.best.is_none());
        assert_eq!(stale.unavailable, [([20; 32], Unavailable::IncompleteFeePolicyState)]);
        let split = discover_direct_split(CHAIN, &market, split_request(exact_output)).unwrap();
        assert!(split.best.is_none());
        assert_eq!(split.unavailable, [([20; 32], Unavailable::StandaloneSettlementRequired)]);
    }
}

#[test]
fn extension_routes_bind_separate_pool_and_wallet_caps_and_rank_funded_rebates() {
    use swap_fees::ExtensionAdjustment::{Charge, Rebate};

    let root = hex::decode("d4475c985f6b3e055d2300d495dca07c76f66fd318fb6928c654208999aa6d93").unwrap().try_into().unwrap();
    let ticks = concentrated_tick_index::TickIndex::reconstruct(
        [20; 32],
        root,
        [
            (4036, concentrated_tick_index::Tick { gross: 100_000, net: 100_000, growth_outside: [0; 2] }),
            (4156, concentrated_tick_index::Tick { gross: 100_000, net: -100_000, growth_outside: [0; 2] }),
        ],
    )
    .unwrap();
    let balances = concentrated_pool::PoolBalances {
        price: 1 << 32,
        tick: 4096,
        liquidity: 300_000,
        root,
        principal: [1_000_000; 2],
        position_fees: [0; 2],
        protocol_fees: [0; 2],
        growth: [0; 2],
        surplus: [0; 2],
        revision: 0,
    };
    let book = || GovernedBook {
        origin: CHAIN,
        pool: [20; 32],
        predecessor: out_point(20),
        currencies: [A, C],
        balances,
        ticks: &ticks,
        rates: [30, 900],
        limits: [4_218_353_309, 4_372_972_750],
        step_limit: 4,
        policy: FeePolicyBinding {
            state: out_point(21),
            executable: out_point(22),
            revision: 9,
            share_bps: 2500,
            custody: FeeCustody::InPoolTreasury,
        },
        extension: None,
    };
    let vault = ExtensionVault {
        shape: SettlementShape::Single,
        origin: CHAIN,
        pool: [20; 32],
        currencies: [A, C],
        cells: [out_point(23), out_point(24), out_point(25)],
        executable: out_point(26),
        child: Some(out_point(27)),
        authority: [28; 32],
        revision: 7,
        balances: [12, 0],
        maximum_charge: 10,
        maximum_rebate: 12,
    };
    let costs = fixed_pool(20, [A, C], 100_000, 1).costs;
    let original = discover(CHAIN, &[book().indexed_pool(costs)], request(Trade::ExactOutput { output: 1000, maximum_input: 2000 }))
        .unwrap()
        .best
        .unwrap()
        .amounts[0];
    let trade = Trade::ExactOutput { output: 1000, maximum_input: original };
    let charge = ExtensionOffer { payer: [29; 32], available: 2000, maximum_debit: u128::from(original) + 8, adjustment: Charge(8) };
    let quote = |offer| {
        let book = book().with_extension(&vault, offer).unwrap();
        discover(CHAIN, &[book.indexed_pool(costs)], request(trade)).unwrap().best
    };
    let charged = quote(charge).unwrap();
    let extension = charged.legs[0].governed.as_ref().unwrap().extension.as_ref().unwrap();
    assert_eq!(charged.amounts, [original + 8, 1000]);
    assert_eq!(extension.balances, [20, 0]);
    assert_eq!(extension.vault, vault);
    assert_eq!(RoutePlan::from(&charged).validate([A, C], trade), Ok(()));
    assert!(quote(ExtensionOffer { maximum_debit: u128::from(original) + 7, ..charge }).is_none());
    assert!(quote(ExtensionOffer { available: u128::from(original), ..charge }).is_none());
    assert!(quote(ExtensionOffer { adjustment: Charge(11), ..charge }).is_none());
    assert!(quote(ExtensionOffer { payer: vault.authority, ..charge }).is_none());
    assert!(quote(ExtensionOffer { adjustment: Rebate(13), ..charge }).is_none());

    let rebate = ExtensionOffer { adjustment: Rebate(12), ..charge };
    let booked = book().with_extension(&vault, rebate).unwrap();
    let competitor = (90_000..100_000)
        .find_map(|reserve| {
            let other = fixed_pool(12, [A, C], reserve, 1);
            let quoted = discover(CHAIN, std::slice::from_ref(&other), request(trade)).unwrap().best?;
            (quoted.amounts[0] == original - 6).then_some(other)
        })
        .unwrap();
    let market = [booked.indexed_pool(costs), competitor];
    let discounted = discover(CHAIN, &market, request(trade)).unwrap().best.unwrap();
    let extension = discounted.legs[0].governed.as_ref().unwrap().extension.as_ref().unwrap();
    assert_eq!(discounted.amounts, [original, 1000]);
    assert_eq!(extension.settlement.rebate, 12);
    assert_eq!(extension.balances, [0, 0]);

    let reversed = Search { currency_in: C, currency_out: A, ..request(Trade::ExactOutput { output: 1000, maximum_input: 2000 }) };
    assert!(discover(CHAIN, &market[..1], reversed).unwrap().best.is_none());
    for shape in [SettlementShape::WalletPair, SettlementShape::MixedPair] {
        let pair_vault = ExtensionVault { shape, ..vault.clone() };
        assert_eq!(book().with_extension(&pair_vault, rebate).unwrap_err(), Unavailable::IncompleteExtensionState);
    }
    let stale = ExtensionVault { origin: ChainSnapshot { tip: [7; 32], ..CHAIN }, ..vault.clone() };
    assert_eq!(book().with_extension(&stale, rebate).unwrap_err(), Unavailable::IncompleteExtensionState);
}

#[test]
fn ordered_extension_rebate_uses_only_custody_already_available() {
    use concentrated_extension_pair::{prepare, prepare_mixed, ClaimOrder, Order, Terms};
    use concentrated_swaps::{Amount, Direction, Request};
    use swap_fees::ExtensionAdjustment::{Charge, Rebate};

    let pool = [20; 32];
    let root = hex::decode("d4475c985f6b3e055d2300d495dca07c76f66fd318fb6928c654208999aa6d93").unwrap().try_into().unwrap();
    let ticks = concentrated_tick_index::TickIndex::reconstruct(
        pool,
        root,
        [
            (4036, concentrated_tick_index::Tick { gross: 100_000, net: 100_000, growth_outside: [0; 2] }),
            (4156, concentrated_tick_index::Tick { gross: 100_000, net: -100_000, growth_outside: [0; 2] }),
        ],
    )
    .unwrap();
    let initial = concentrated_pool::PoolBalances {
        price: 1 << 32,
        tick: 4096,
        liquidity: 300_000,
        root,
        principal: [1_000_000; 2],
        position_fees: [0; 2],
        protocol_fees: [0; 2],
        growth: [0; 2],
        surplus: [0; 2],
        revision: 0,
    };
    let order = |amount, adjustment| Order {
        request: Request { direction: Direction::AToB, amount, price_limit: 4_218_353_309, fee_bps: 30, step_limit: 4 },
        opening: [100, 0],
        maximum_debit: 100,
        adjustment,
    };
    let orders = [
        order(Amount::ExactInput { gross: 21, minimum_output: 1 }, Charge(5)),
        order(Amount::ExactOutput { output: 10, maximum_input: 20 }, Rebate(7)),
    ];
    let terms = Terms { revision: 1, share_bps: 2500, opening_vault: [2, 0], charge_cap: 10, rebate_cap: 12 };
    let plan = prepare(pool, initial, ticks.clone(), orders, terms).unwrap();
    assert_eq!(plan.vault_after_first, [7, 0]);
    assert_eq!(plan.vault, [0, 0]);

    let mut reversed = orders;
    reversed[0].adjustment = Rebate(7);
    reversed[1].adjustment = Charge(5);
    assert!(prepare(pool, initial, ticks.clone(), reversed, terms).is_none());

    for position in [ClaimOrder::First, ClaimOrder::Second] {
        let mixed = prepare_mixed(pool, initial, ticks.clone(), orders, terms, position, 110).unwrap();
        let closing = mixed.claim.unwrap();
        let order = position.index();
        assert_eq!(mixed.vault_after_first, [7, 0]);
        assert_eq!(mixed.vault, [0, 0]);
        assert_eq!(closing.ticket, 100 - mixed.adjustments[order].upfront_debit);
        assert_eq!(closing.backing, 110 - mixed.adjustments[order].upfront_debit);
        assert_eq!(closing.rebate, mixed.adjustments[order].rebate);
        assert!(prepare_mixed(pool, initial, ticks.clone(), reversed, terms, position, 110).is_none());
    }
}

#[test]
fn bounds_hold_and_equal_scores_are_deterministic() {
    let portfolios = [fixed_pool(12, [A, C], 100_000, 0), fixed_pool(10, [A, B], 100_000, 0), fixed_pool(11, [A, C], 100_000, 0)];
    let wanted = request(Trade::ExactInput { gross: 1000, minimum_output: 900 });
    assert_eq!(discover(CHAIN, &portfolios, wanted).unwrap().best.unwrap().legs[0].pool, [11; 32]);
    let late = Search { maximum_examined: 1, ..wanted };
    let result = discover(CHAIN, &portfolios, late).unwrap();
    assert!(result.truncated);
    assert_eq!(result.examined, 1);
    assert!(result.best.is_none());
    assert_eq!(discover(CHAIN, &[portfolios[0].clone(), portfolios[0].clone()], wanted), Err(SearchError::DuplicatePool([12; 32])));

    let unavailable = IndexedPool { model: PoolModel::Unavailable(Unavailable::IncompletePoolState), ..portfolios[0].clone() };
    assert_eq!(discover(CHAIN, &[unavailable], wanted).unwrap().unavailable, [([12; 32], Unavailable::IncompletePoolState)]);
}

#[test]
fn inventory_routes_bind_the_live_policy_and_rank_rebates_after_gross_caps() {
    use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;
    use ckb_types::bytes::Bytes;
    use route_search::inventory::{InventoryDeployment, InventoryEffects, InventoryProfile, InventorySnapshot};
    use swap_fees::ExtensionAdjustment;

    let controller = [31; 32];
    let asset = [32; 32];
    let custody = [33; 32];
    let signer = [34; 32];
    let script = |code: [u8; 32], args: [u8; 32]| {
        packed::Script::new_builder().code_hash(code.pack()).hash_type(4u8).args(Bytes::copy_from_slice(&args).pack()).build()
    };
    let book_type = script(controller, [1; 32]);
    let pool: [u8; 32] = book_type.calc_script_hash().unpack();
    let pool_lock = script(custody, pool);
    let signer_lock = |id| {
        packed::Script::new_builder().code_hash(signer.pack()).hash_type(4u8).args(Bytes::copy_from_slice(&[id; 20]).pack()).build()
    };
    let wallet = signer_lock(2);
    let authority = signer_lock(3);
    let assets = [script(asset, [1; 32]), script(asset, [2; 32])];
    let [a, b]: [[u8; 32]; 2] = assets.each_ref().map(|asset| asset.calc_script_hash().unpack());
    let cell = |slot: u32, lock: packed::Script, ty: Option<packed::Script>, data: Vec<u8>| ProtocolBundleLiveCellObservation {
        out_point: packed::OutPoint::new([40; 32].pack(), slot),
        output: packed::CellOutput::new_builder().capacity(100_000_000_000u64).lock(lock).type_(ty.pack()).build(),
        data: Bytes::from(data),
    };
    let book = [100u64, 2, 1, 10, 65, 90, 300, 2500, 0].into_iter().flat_map(u64::to_le_bytes).collect();
    let mut cells = vec![cell(0, pool_lock.clone(), Some(book_type), book)];
    for (pair, amounts) in [[65u128, 90], [1000, 1000], [0, 0], [0, 0], [5, 2]].into_iter().enumerate() {
        for (side, amount) in amounts.into_iter().enumerate() {
            let lock = if pair == 1 { wallet.clone() } else { pool_lock.clone() };
            cells.push(cell(cells.len() as u32, lock, Some(assets[side].clone()), amount.to_le_bytes().to_vec()));
        }
    }
    let mut config = [a, b].concat();
    config.extend_from_slice(authority.calc_script_hash().as_slice());
    config.extend([3u64, 8, 4].into_iter().flat_map(u64::to_le_bytes));
    cells.push(cell(11, pool_lock, None, config));
    cells.push(cell(12, authority, None, vec![]));
    cells.push(cell(13, wallet, None, vec![]));
    let cells: [ProtocolBundleLiveCellObservation; 14] = cells.try_into().unwrap();
    let layouts = r#"
        module inventory_quote_fixture;

        public resource InventoryBook has store {
            inventory: u64, first_price: u64, increment: u64, units_sold: u64, reserve_a: u64,
            inventory_b: u64, rate_bps: u64, protocol_share_bps: u64, revision: u64,
        }
        public resource InventoryConfig has store {
            asset_a: Hash, asset_b: Hash, authority: Hash, permissions: u64, maximum_charge: u64, maximum_rebate: u64,
        }
        "#;
    let mut metadata = cellscript::compile_metadata(layouts, cellscript::edition::CURRENT_EDITION, None).unwrap();
    let deployment = InventoryDeployment { controller, custody, asset, signer, callback: Some([35; 32]) };
    assert!(InventorySnapshot::inspect(CHAIN, &cells, deployment, &metadata)
        .unwrap_err()
        .to_string()
        .contains("different controller artifact"));
    metadata.artifact_hash = Some(hex::encode(controller));
    let observed = InventorySnapshot::inspect(CHAIN, &cells, deployment, &metadata).unwrap();
    let costs = Costs { fee_shannons: 1, occupied_shannons: 100, witness_bytes: 50, cycles: 100_000 };
    let inventory = observed.indexed_pool(ExtensionAdjustment::Rebate(4), costs);
    let cp = fixed_pool(14, [a, b], 8750, 1);
    let search = Search { currency_in: a, currency_out: b, ..request(Trade::ExactOutput { output: 2, maximum_input: 26 }) };
    let chosen = discover(CHAIN, &[cp.clone(), inventory.clone()], search).unwrap().best.unwrap();
    assert_eq!((chosen.legs[0].pool, chosen.amounts), (pool, [26, 2]));
    let pricing = chosen.legs[0].inventory.as_ref().unwrap();
    assert_eq!(pricing.quote.fees.wallet_delta().unwrap(), -22);
    assert_eq!(pricing.configuration, cells[11].out_point);
    assert_eq!(pricing.authority, cells[12].out_point);
    assert_eq!(pricing.extension_vault, cells[9].out_point);
    assert_eq!(pricing.callback, deployment.callback);
    assert_eq!(RoutePlan::from(&chosen).validate([a, b], search.trade), Ok(()));

    let capped = Search { trade: Trade::ExactOutput { output: 2, maximum_input: 25 }, ..search };
    let chosen = discover(CHAIN, &[cp.clone(), inventory.clone()], capped).unwrap().best.unwrap();
    assert_eq!((chosen.legs[0].pool, chosen.amounts), (cp.identity, [23, 2]));
    let exact_in = Search { trade: Trade::ExactInput { gross: 28, minimum_output: 2 }, ..search };
    let chosen = discover(CHAIN, &[observed.indexed_pool(ExtensionAdjustment::None, costs)], exact_in).unwrap().best.unwrap();
    assert_eq!(chosen.amounts, [26, 2]);
    assert_eq!(RoutePlan::from(&chosen).validate([a, b], exact_in.trade), Ok(()));
    assert!(discover(CHAIN, &[inventory.clone(), fixed_pool(15, [b, C], 400000, 1)], Search { currency_out: C, ..search })
        .unwrap()
        .best
        .is_none());
    let split = SplitSearch { currencies: [a, b], ..split_request(search.trade) };
    let unsupported = discover_direct_split(CHAIN, &[inventory.clone(), fixed_pool(16, [a, b], 8750, 1)], split).unwrap();
    assert!(unsupported.best.is_none());
    assert_eq!(unsupported.unavailable, [(pool, Unavailable::StandaloneSettlementRequired)]);

    let stale = ChainSnapshot { tip: [42; 32], ..CHAIN };
    assert_eq!(discover(stale, &[inventory], search).unwrap().unavailable, [(pool, Unavailable::IncompleteExtensionState)]);
    let mut wrong = cells.clone();
    wrong[11].out_point = packed::OutPoint::new([45; 32].pack(), 11);
    assert!(InventorySnapshot::inspect(CHAIN, &wrong, deployment, &metadata).unwrap_err().to_string().contains("sibling"));
    assert!(observed.quote(b, search.trade, ExtensionAdjustment::Rebate(3)).unwrap_err().to_string().contains("backing"));

    let effects = InventoryEffects { before: ExtensionAdjustment::Rebate(4), after: ExtensionAdjustment::Rebate(1) };
    let exact_out = Trade::ExactOutput { output: 3, maximum_input: 26 };
    assert!(observed.quote_with_effects(a, exact_out, effects).unwrap_err().to_string().contains("after-swap"));
    assert!(InventorySnapshot::inspect_profile(CHAIN, &cells, deployment, &metadata, InventoryProfile::ReturnDeltas)
        .unwrap_err()
        .to_string()
        .contains("swap entry"));
    let mut returns_metadata = cellscript::compile_metadata(
        &format!(
            "{layouts}
                public action verify(witness mode: u64, witness specified: u64, witness limit: u64,
                witness charge: u64, witness rebate: u64, witness after_charge: u64, witness after_rebate: u64,
                witness expected: Hash) -> u64 {{ return 0; }}"
        ),
        cellscript::edition::CURRENT_EDITION,
        None,
    )
    .unwrap();
    returns_metadata.artifact_hash = metadata.artifact_hash.clone();
    let with_permissions = |permissions: u64| {
        let mut modified = cells.clone();
        let mut config = modified[11].data.to_vec();
        config[96..104].copy_from_slice(&permissions.to_le_bytes());
        modified[11].data = Bytes::from(config);
        modified
    };
    let missing_after = with_permissions((1 << 6) | (1 << 7) | (1 << 10));
    let before_only =
        InventorySnapshot::inspect_profile(CHAIN, &missing_after, deployment, &returns_metadata, InventoryProfile::ReturnDeltas)
            .unwrap();
    assert!(before_only.quote_with_effects(a, exact_out, effects).unwrap_err().to_string().contains("after-swap"));
    let orphan_return = with_permissions(1 << 11);
    assert!(InventorySnapshot::inspect_profile(CHAIN, &orphan_return, deployment, &returns_metadata, InventoryProfile::ReturnDeltas)
        .unwrap_err()
        .to_string()
        .contains("adjustment policy"));
    let returns_cells = with_permissions((1 << 6) | (1 << 7) | (1 << 10) | (1 << 11));
    let returns =
        InventorySnapshot::inspect_profile(CHAIN, &returns_cells, deployment, &returns_metadata, InventoryProfile::ReturnDeltas)
            .unwrap();
    let search_with_returns = Search { trade: exact_out, ..search };
    let staged = returns.indexed_pool_with_effects(effects, costs);
    let selected = discover(CHAIN, &[cp, staged], search_with_returns).unwrap().best.unwrap();
    assert_eq!(selected.amounts, [26, 3]);
    let pricing = selected.legs[0].inventory.as_ref().unwrap();
    assert_eq!(pricing.after, effects.after);
    assert_eq!(pricing.extension_vault, returns_cells[9].out_point);
    assert_eq!(pricing.bought_extension_vault, returns_cells[10].out_point);
    assert_eq!(pricing.quote.fees.wallet_delta().unwrap(), -22);
    assert_eq!(RoutePlan::from(&selected).validate([a, b], exact_out), Ok(()));
    let tighter = Trade::ExactOutput { output: 3, maximum_input: 25 };
    assert!(returns.quote_with_effects(a, tighter, effects).unwrap_err().to_string().contains("GrossCap"));
    let unbacked = InventoryEffects { after: ExtensionAdjustment::Rebate(3), ..effects };
    assert!(returns.quote_with_effects(a, exact_out, unbacked).unwrap_err().to_string().contains("after-swap rebate exceeds"));
    let reverse = Trade::ExactInput { gross: 4, minimum_output: 32 };
    let result = returns
        .quote_with_effects(b, reverse, InventoryEffects { before: ExtensionAdjustment::None, after: ExtensionAdjustment::Rebate(2) })
        .unwrap();
    assert_eq!(result.bought_extension_vault, returns_cells[9].out_point);
    assert_eq!(result.quote.output, 32);

    let mut deferred_metadata = cellscript::compile_metadata(
        &format!(
            "{layouts}
                public action verify(witness mode: u64, witness specified: u64, witness limit: u64,
                witness charge: u64, witness rebate: u64, witness after_charge: u64, witness after_rebate: u64,
                witness deferred: u64, witness expected: Hash) -> u64 {{ return 0; }}"
        ),
        cellscript::edition::CURRENT_EDITION,
        None,
    )
    .unwrap();
    deferred_metadata.artifact_hash = metadata.artifact_hash;
    let inspect = |cells| InventorySnapshot::inspect_profile(CHAIN, cells, deployment, &deferred_metadata, InventoryProfile::Deferred);
    let deferred = inspect(&returns_cells).unwrap();
    assert!(deferred.check_deferred_rebate(a, ExtensionAdjustment::None, 2).is_ok());
    assert!(deferred
        .check_deferred_rebate(a, ExtensionAdjustment::None, 3)
        .unwrap_err()
        .to_string()
        .contains("live currency backing"));
    assert!(deferred.check_deferred_rebate(a, ExtensionAdjustment::Rebate(1), 1).is_err());
    assert!(inspect(&missing_after).unwrap().check_deferred_rebate(a, ExtensionAdjustment::None, 1).is_err());
    assert!(deferred.quote(b, reverse, ExtensionAdjustment::None).is_err(), "a future rebate cannot fund the immediate output floor");
}
