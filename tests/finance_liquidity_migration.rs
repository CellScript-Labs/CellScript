#[path = "../examples/finance_client/liquidity_migration.rs"]
#[allow(dead_code)] // The node and finance protocol tests exercise the same-pool entry.
mod liquidity_migration;
#[path = "../examples/finance_client/quote.rs"]
#[allow(dead_code)]
mod quote;
#[path = "../examples/finance_client/settlement_batch.rs"]
#[allow(dead_code)]
mod settlement_batch;

use ckb_types::{packed::OutPoint, prelude::*};
use liquidity_migration::{
    quote_funded_migration, quote_migration, quote_target_migration, MigrationError, MigrationLimits, PoolSnapshot, Rebalance, Request,
};
use quote::PoolState;
use settlement_batch::{Action, BatchError, Holding, Market};

const A: [u8; 32] = [1; 32];
const B: [u8; 32] = [2; 32];
const OWNER: [u8; 32] = [3; 32];
const OLD_LP: [u8; 32] = [10; 32];
const NEW_LP: [u8; 32] = [11; 32];

fn pools() -> (PoolSnapshot, PoolSnapshot) {
    (
        PoolSnapshot {
            predecessor: OutPoint::new([4; 32].pack(), 0),
            market: Market {
                pool: [5; 32],
                assets: [A, B],
                lp_asset: OLD_LP,
                state: PoolState { reserve_a: 100_000, reserve_b: 200_000, total_lp: 100_000, fee_bps: 0 },
            },
        },
        PoolSnapshot {
            predecessor: OutPoint::new([6; 32].pack(), 0),
            market: Market {
                pool: [7; 32],
                assets: [B, A],
                lp_asset: NEW_LP,
                state: PoolState { reserve_a: 400_000, reserve_b: 100_000, total_lp: 150_000, fee_bps: 0 },
            },
        },
    )
}

fn request() -> Request {
    Request { owner: OWNER, shares_to_burn: 1000, minimum_withdrawal: [1000, 2000], minimum_new_shares: 750, rebalance: None }
}

#[test]
fn quotes_liquidity_migration_between_reversed_pairs_without_extra_funding() {
    let (source, destination) = pools();
    let result = quote_migration(&source, &destination, request()).unwrap();
    assert_eq!(result.predecessors, [source.predecessor, destination.predecessor]);
    assert_eq!(result.returned, [0, 500]);
    assert_eq!(result.new_shares, 750);
    assert_eq!(result.candidates.steps.len(), 2);
    assert_eq!(result.candidates.steps[0].after.total_lp, 99_000);
    assert_eq!(result.candidates.steps[1].after.total_lp, 150_750);
    assert_eq!(result.candidates.steps[1].after.reserve_a, 402_000);
    assert_eq!(
        result.candidates.holdings().collect::<Vec<_>>(),
        [Holding { owner: OWNER, asset: A, amount: 500 }, Holding { owner: OWNER, asset: NEW_LP, amount: 750 }]
    );
}

#[test]
fn optional_rebalance_updates_destination_before_quoting_new_shares() {
    let (source, destination) = pools();
    let request = Request {
        minimum_new_shares: 950,
        rebalance: Some(Rebalance { currency_in: A, amount_in: 200, minimum_output: 700 }),
        ..request()
    };
    let result = quote_migration(&source, &destination, request).unwrap();
    assert_eq!(result.candidates.steps.len(), 3);
    assert!(matches!(result.candidates.steps[1].operation.action, Action::SwapExactInput { .. }));
    assert_eq!(result.candidates.steps[2].before, result.candidates.steps[1].after);
    assert_eq!(result.new_shares, 1051);
    assert_eq!(result.returned, [0, 97]);
    let initial = [
        source.market.state.reserve_a + destination.market.state.reserve_b,
        source.market.state.reserve_b + destination.market.state.reserve_a,
    ];
    let source_after = result.candidates.steps[0].after;
    let target_after = result.candidates.steps[2].after;
    let closing = [
        source_after.reserve_a + target_after.reserve_b + result.returned[1],
        source_after.reserve_b + target_after.reserve_a + result.returned[0],
    ];
    assert_eq!(closing, initial);
}

#[test]
fn target_migration_encodes_destination_direction_and_authenticates_explicit_skip() {
    let (source, target) = pools();
    let limits = MigrationLimits { maximum_fee: 1_000_000, maximum_capacity_debit: 3_000_000 };
    let with_swap = Request {
        minimum_new_shares: 950,
        rebalance: Some(Rebalance { currency_in: A, amount_in: 200, minimum_output: 700 }),
        ..request()
    };
    let migration = quote_target_migration(&source, &target, with_swap, limits).unwrap();
    assert_eq!(migration.plan, quote_migration(&source, &target, with_swap).unwrap());
    assert_eq!(&migration.witness[..8], b"CSXMG-V1");
    let words =
        |witness: &[u8]| witness[8..].chunks_exact(8).map(|slot| u64::from_le_bytes(slot.try_into().unwrap())).collect::<Vec<_>>();
    assert_eq!(words(&migration.witness), [2, 1000, 1000, 2000, 200, 700, 950, 1_000_000, 3_000_000]);
    let skipped = quote_target_migration(&source, &target, request(), limits).unwrap();
    assert_eq!(words(&skipped.witness), [0, 1000, 1000, 2000, 0, 0, 750, 1_000_000, 3_000_000]);
    assert_eq!(skipped.plan.candidates.steps.len(), 2);
    let invalid = Request { rebalance: Some(Rebalance { currency_in: A, amount_in: 200, minimum_output: 1000 }), ..with_swap };
    assert!(matches!(quote_target_migration(&source, &target, invalid, limits), Err(MigrationError::Rebalance(_))));
}

#[test]
fn authorized_migration_binds_the_ordered_policies_and_dependency_index() {
    use liquidity_migration::{quote_authorized_migration, MigrationPolicy};

    let (source, target) = pools();
    let binding = MigrationPolicy {
        genesis: [9; 32],
        source_pool: source.market.pool,
        destination_pool: target.market.pool,
        source_code: [20; 32],
        destination_code: [21; 32],
    }
    .encode();
    assert_eq!(&binding[..8], b"CSPOL-V1");
    assert_eq!(
        binding[8..].chunks_exact(32).collect::<Vec<_>>(),
        [&[9; 32], &source.market.pool, &target.market.pool, &[20; 32], &[21; 32],]
    );
    let limits = MigrationLimits { maximum_fee: 1_000_000, maximum_capacity_debit: 3_000_000 };
    let (plan, proof) = quote_authorized_migration(&source, &target, request(), limits, 31).unwrap();
    let unauthenticated = quote_target_migration(&source, &target, request(), limits).unwrap();
    assert_eq!(plan, unauthenticated.plan);
    assert_eq!(&proof[..8], b"CSXPL-V1");
    assert_eq!(proof[8..80], unauthenticated.witness[8..]);
    assert_eq!(proof[80..], 31u64.to_le_bytes());
    assert_eq!(quote_authorized_migration(&source, &target, request(), limits, 32), Err(MigrationError::PolicyDependencyOutOfRange));
}

#[test]
fn migration_limits_and_snapshot_conflicts_are_explicit() {
    let (source, mut destination) = pools();
    let expensive = Request { rebalance: Some(Rebalance { currency_in: A, amount_in: 1001, minimum_output: 0 }), ..request() };
    assert_eq!(quote_migration(&source, &destination, expensive), Err(MigrationError::InsufficientProceeds));
    let too_few_shares = Request { minimum_new_shares: 751, ..request() };
    assert!(matches!(
        quote_migration(&source, &destination, too_few_shares),
        Err(MigrationError::Batch(BatchError::Quote { step: 1, .. }))
    ));
    destination.predecessor = source.predecessor.clone();
    assert_eq!(quote_migration(&source, &destination, request()), Err(MigrationError::RepeatedPool));
    let (_, mut different) = pools();
    different.market.assets[0] = [18; 32];
    assert_eq!(quote_migration(&source, &different, request()), Err(MigrationError::DifferentCurrencies));
}

#[test]
fn atomic_migration_requires_the_full_deposit_maxima_in_existing_cells() {
    let (source, target) = pools();
    let funded = quote_funded_migration(&source, &target, None, request(), [2000, 1000]).unwrap();
    assert_eq!(funded.prefunding, [2000, 1000]);
    assert_eq!(funded.plan, quote_migration(&source, &target, request()).unwrap());
    assert_eq!(funded.rebalance_predecessor, None);
    assert_eq!(
        quote_funded_migration(&source, &target, None, request(), [2000, 999]),
        Err(MigrationError::InsufficientPrefunding { currency: A, required: 1000, supplied: 999 })
    );
}

#[test]
fn funded_rebalance_uses_a_third_predecessor_and_counts_its_input_once() {
    let (source, target) = pools();
    let market = PoolSnapshot {
        predecessor: OutPoint::new([12; 32].pack(), 0),
        market: Market { pool: [13; 32], lp_asset: [14; 32], ..source.market },
    };
    let request = Request { rebalance: Some(Rebalance { currency_in: A, amount_in: 200, minimum_output: 300 }), ..request() };
    let funded = quote_funded_migration(&source, &target, Some(&market), request, [2399, 1000]).unwrap();
    assert_eq!(funded.rebalance_predecessor, Some(market.predecessor.clone()));
    assert_eq!(funded.prefunding, [2399, 1000]);
    assert_eq!(funded.plan.new_shares, 899);
    assert_eq!(funded.plan.returned, [1, 200]);
    assert_eq!(funded.plan.candidates.steps[1].after.reserve_a, 100_200);
    assert_eq!(funded.plan.candidates.steps[1].after.reserve_b, 199_601);
    assert_eq!(funded.plan.candidates.steps[2].before, target.market.state);
    assert_eq!(
        quote_funded_migration(&source, &target, Some(&market), request, [2399, 999]),
        Err(MigrationError::InsufficientPrefunding { currency: A, required: 1000, supplied: 999 })
    );
    assert_eq!(quote_funded_migration(&source, &target, Some(&target), request, [2399, 1000]), Err(MigrationError::RepeatedPool));
    assert_eq!(quote_funded_migration(&source, &target, None, request, [2399, 1000]), Err(MigrationError::MissingRebalanceMarket));
}
