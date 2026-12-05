#[path = "../examples/finance_client/concentrated_positions.rs"]
#[allow(dead_code)]
mod concentrated_positions;
#[path = "../examples/finance_client/concentrated_swaps.rs"]
#[allow(dead_code)]
mod concentrated_swaps;
#[path = "../examples/finance_client/quote.rs"]
#[allow(dead_code)]
mod quote;
#[path = "../examples/finance_client/route_search.rs"]
mod route_search;

use ckb_types::{packed, prelude::*};
use quote::{Direction, PoolState};
use route_search::{discover, ChainSnapshot, Costs, IndexedPool, PoolModel, Search, SearchError, Trade, Unavailable};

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
    let ticks = [
        concentrated_swaps::Tick { index: 4036, net: 100_000, growth_outside: [0; 2] },
        concentrated_swaps::Tick { index: 4156, net: -100_000, growth_outside: [0; 2] },
    ];
    let model = PoolModel::Concentrated {
        state,
        ticks: &ticks,
        root: [19; 32],
        limits: [4_218_353_309, 4_372_972_750],
        fee_bps: 30,
        step_limit: 4,
    };
    let pool = IndexedPool { model, ..fixed_pool(20, [A, C], 200_000, 10) };
    let wanted = request(Trade::ExactInput { gross: 5000, minimum_output: 4000 });
    let quote = discover(CHAIN, std::slice::from_ref(&pool), wanted).unwrap().best.unwrap();
    assert_eq!(quote.legs[0].tick_root, Some([19; 32]));
    assert_eq!(quote.legs[0].predecessor, out_point(20));
    assert_eq!(quote.amounts, [4249, 4165]);

    let wanted = request(Trade::ExactOutput { output: 4200, maximum_input: 5000 });
    let result = discover(CHAIN, std::slice::from_ref(&pool), wanted).unwrap();
    assert!(result.best.is_none());

    let range_pool = IndexedPool { currencies: [B, C], ..pool };
    let portfolios = [fixed_pool(10, [A, B], 100_000, 1), range_pool];
    let wanted = request(Trade::ExactOutput { output: 1200, maximum_input: 2000 });
    let mixed = discover(CHAIN, &portfolios, wanted).unwrap().best.unwrap();
    assert_eq!(mixed.legs.len(), 2);
    assert_eq!(mixed.legs[0].amounts[1], mixed.legs[1].amounts[0]);
    assert_eq!(mixed.legs[1].tick_root, Some([19; 32]));
    let oversized = request(Trade::ExactInput { gross: 8000, minimum_output: 1 });
    assert!(discover(CHAIN, &portfolios, oversized).unwrap().best.is_none(), "second leg must consume the entire intermediate amount");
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
