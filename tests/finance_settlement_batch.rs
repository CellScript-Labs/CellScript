#[path = "../examples/finance_client/quote.rs"]
#[allow(dead_code)]
mod quote;
#[path = "../examples/finance_client/settlement_batch.rs"]
mod settlement_batch;

use quote::{Direction, PoolState};
use serde::Deserialize;
use serde_json::{json, Value};
use settlement_batch::{quote_batch, Action, BatchError, Holding, Market, NetAmount, Operation, WalletChange, MAX_OPERATIONS};
use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const A: u8 = 1;
const B: u8 = 2;
const C: u8 = 3;
const ALICE: u8 = 5;
const BOB: u8 = 6;
const AB: u8 = 7;
const BC: u8 = 8;
const LP_AB: u8 = 9;
const LP_BC: u8 = 10;

fn holding(owner: u8, asset: u8, amount: u128) -> Holding {
    Holding { owner: [owner; 32], asset: [asset; 32], amount }
}

fn operation(owner: u8, pool: u8, action: Action) -> Operation {
    Operation { owner: [owner; 32], pool: [pool; 32], action }
}

fn markets() -> [Market; 2] {
    [
        Market {
            pool: [AB; 32],
            assets: [[A; 32], [B; 32]],
            lp_asset: [LP_AB; 32],
            state: PoolState { reserve_a: 100_000, reserve_b: 100_000, total_lp: 100_000, fee_bps: 30 },
        },
        Market {
            pool: [BC; 32],
            assets: [[B; 32], [C; 32]],
            lp_asset: [LP_BC; 32],
            state: PoolState { reserve_a: 100_000, reserve_b: 200_000, total_lp: 120_000, fee_bps: 15 },
        },
    ]
}

#[derive(Deserialize)]
struct Oracle {
    edges: Vec<[[String; 3]; 2]>,
    holdings: Vec<(u8, u8, String)>,
}

fn oracle(markets: &[Market], holdings: &[Holding], operations: &[Operation]) -> Oracle {
    let markets = markets
        .iter()
        .map(|market| {
            json!([
                market.pool[0],
                market.assets.map(|asset| asset[0]),
                market.lp_asset[0],
                market.state.reserve_a.to_string(),
                market.state.reserve_b.to_string(),
                market.state.total_lp.to_string(),
                market.state.fee_bps,
            ])
        })
        .collect::<Vec<_>>();
    let holdings = holdings.iter().map(|h| json!([h.owner[0], h.asset[0], h.amount.to_string()])).collect::<Vec<_>>();
    let operations = operations
        .iter()
        .map(|&operation| {
            let (label, side, x, y) = match operation.action {
                Action::SwapExactInput { direction, amount, .. } => ("in", u8::from(direction == Direction::BForA), amount, 0),
                Action::SwapExactOutput { direction, output, .. } => ("out", u8::from(direction == Direction::BForA), output, 0),
                Action::Deposit { offered, .. } => ("add", 0, offered[0], offered[1]),
                Action::Withdraw { shares, .. } => ("remove", 0, shares, 0),
                Action::Donation { amounts } => ("donate", 0, amounts[0], amounts[1]),
            };
            json!([operation.owner[0], operation.pool[0], label, side, x.to_string(), y.to_string()])
        })
        .collect::<Vec<Value>>();
    let request = serde_json::to_vec(&json!({ "markets": markets, "holdings": holdings, "operations": operations })).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/finance_batch_model.mjs");
    let mut node = Command::new("node").arg(script).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    node.stdin.take().unwrap().write_all(&request).unwrap();
    let output = node.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn swap(owner: u8, pool: u8, direction: Direction, amount: u128) -> Operation {
    operation(owner, pool, Action::SwapExactInput { direction, amount, minimum_output: 1 })
}

fn supplies_by_asset(markets: &[Market], holdings: &[Holding]) -> BTreeMap<[u8; 32], u128> {
    let mut sum = BTreeMap::new();
    for market in markets {
        *sum.entry(market.assets[0]).or_insert(0) += market.state.reserve_a;
        *sum.entry(market.assets[1]).or_insert(0) += market.state.reserve_b;
    }
    for entry in holdings {
        *sum.entry(entry.asset).or_insert(0) += entry.amount;
    }
    sum
}

#[test]
fn batch_matches_independent_model_for_routes_and_repeated_pool_operations() {
    let initial_markets = markets();
    let initial_holdings = [holding(ALICE, A, 2_000), holding(ALICE, LP_AB, 9_000), holding(BOB, B, 100)];
    let ops = [
        swap(ALICE, AB, Direction::AForB, 1000),
        swap(ALICE, BC, Direction::AForB, 900),
        operation(ALICE, AB, Action::Deposit { offered: [50, 50], minimum_shares: 1 }),
        operation(ALICE, AB, Action::Withdraw { shares: 100, minimum: [1, 1] }),
        operation(ALICE, AB, Action::SwapExactOutput { direction: Direction::BForA, output: 30, maximum_input: 100 }),
        operation(ALICE, AB, Action::Deposit { offered: [40, 40], minimum_shares: 1 }),
        operation(BOB, BC, Action::Donation { amounts: [15, 0] }),
    ];
    let batch = quote_batch(&initial_markets, &initial_holdings, &ops).unwrap();
    let expected = oracle(&initial_markets, &initial_holdings, &ops);
    let amounts = |state: PoolState| [state.reserve_a, state.reserve_b, state.total_lp].map(|value| value.to_string());
    assert_eq!(batch.steps.iter().map(|entry| [amounts(entry.before), amounts(entry.after)]).collect::<Vec<_>>(), expected.edges);
    let expected_wallets =
        expected.holdings.into_iter().map(|(owner, asset, amount)| holding(owner, asset, amount.parse().unwrap())).collect::<Vec<_>>();
    let ending_markets = batch.markets().copied().collect::<Vec<_>>();
    batch.reconcile(&ending_markets, &expected_wallets).unwrap();
    assert_eq!(batch.steps[0].after, batch.steps[2].before);
    assert_eq!(batch.steps[1].after, batch.steps[6].before);
    assert_eq!(batch.steps[6].postings[0], WalletChange { owner: [BOB; 32], asset: [B; 32], net: NetAmount::Debit(15) });
    assert_eq!(batch.net_changes().iter().filter(|change| change.owner == [BOB; 32]).count(), 1);

    let closing = supplies_by_asset(&ending_markets, &expected_wallets);
    let opening = supplies_by_asset(&initial_markets, &initial_holdings);
    for asset in [A, B, C] {
        assert_eq!(opening.get(&[asset; 32]), closing.get(&[asset; 32]));
    }
    let issuer_supply_delta = 100_000 - ending_markets[0].state.total_lp;
    assert_eq!(opening[&[LP_AB; 32]] - closing[&[LP_AB; 32]], issuer_supply_delta);

    let mut altered = expected_wallets.clone();
    altered[0].amount += 1;
    assert_eq!(batch.reconcile(&ending_markets, &altered), Err(BatchError::WalletMismatch));
    let mut stale = ending_markets.clone();
    stale[0].state = initial_markets[0].state;
    assert_eq!(batch.reconcile(&stale, &expected_wallets), Err(BatchError::MarketMismatch));
}

#[test]
fn earlier_proceeds_are_owner_scoped_and_cannot_be_used_before_they_exist() {
    let initial = markets();
    let opening = [holding(ALICE, A, 2000), holding(BOB, B, 1000)];
    let first = swap(ALICE, AB, Direction::AForB, 1000);
    let second = swap(ALICE, BC, Direction::AForB, 900);
    let expected = BatchError::InsufficientWallet { step: 0, owner: [ALICE; 32], asset: [B; 32], available: 0, debit: 900 };
    assert_eq!(quote_batch(&initial, &opening, &[second, first]), Err(expected.clone()));
    assert_eq!(quote_batch(&initial, &opening, &[second]), Err(expected));
    let quote = quote_batch(&initial, &opening, &[first, second]).unwrap();
    assert_eq!(quote.steps.len(), 2);
    assert!(quote.net_changes().iter().all(|change| change.owner == [ALICE; 32]));
    assert!(quote.holdings().any(|entry| entry == opening[1]));
}

#[test]
fn batch_limits_and_duplicate_snapshot_coordinates_are_reported() {
    let initial = markets();
    let opening = [holding(ALICE, A, 100)];
    let op = operation(ALICE, AB, Action::Donation { amounts: [1, 0] });
    let full = vec![op; MAX_OPERATIONS];
    assert_eq!(quote_batch(&initial, &opening, &full).unwrap().steps.len(), MAX_OPERATIONS);
    assert_eq!(quote_batch(&initial, &opening, &[]), Err(BatchError::OperationCount(0)));
    assert_eq!(quote_batch(&initial, &opening, &[op; MAX_OPERATIONS + 1]), Err(BatchError::OperationCount(MAX_OPERATIONS + 1)));
    assert_eq!(
        quote_batch(&initial, &[opening[0], opening[0]], &[op]),
        Err(BatchError::DuplicateHolding { owner: [ALICE; 32], asset: [A; 32] })
    );
    assert_eq!(quote_batch(&[initial[0], initial[0]], &opening, &[op]), Err(BatchError::DuplicatePool([AB; 32])));
}
