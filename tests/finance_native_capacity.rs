#![cfg(all(feature = "cli", not(feature = "wasm")))]

#[path = "support/finance_ledger.rs"]
#[allow(dead_code)]
mod ledger;
#[path = "../examples/finance_client/native_capacity.rs"]
mod native_capacity;
#[path = "../examples/finance_client/quote.rs"]
#[allow(dead_code)]
mod quote;

use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};
use ledger::{cell, owner_lock, Ledger, FEE};
use native_capacity::{
    capacity_report, measure, quote_change, quote_native_swap, AmountMode, CapacityError, NativeReserve, ReserveCommitments,
};
use quote::Direction;

const CKB: u64 = 100_000_000;

fn with_capacity(output: &packed::CellOutput, capacity: u64) -> packed::CellOutput {
    output.clone().as_builder().capacity(capacity).build()
}

#[test]
fn signed_native_transaction_reconciles_fragmented_inputs_storage_change_and_fee() {
    let mut ledger = Ledger::new(&[], &[0x41, 0x42]);
    let sources = [ledger.seed_funding(0x41, 1), ledger.seed_funding(0x41, 2)];
    let observations = sources
        .iter()
        .map(|point| {
            let (output, data) = &ledger.live[point];
            ProtocolBundleLiveCellObservation { out_point: point.clone(), output: output.clone(), data: data.clone() }
        })
        .collect::<Vec<_>>();
    let total = observations.iter().map(|entry| u64::from(entry.output.capacity())).sum::<u64>();
    let destination = owner_lock(0x42);
    let payment = cell(destination.clone(), None, vec![0; 17]);
    let change = cell(owner_lock(0x41), None, vec![]);
    assert_eq!(measure(&payment.0, payment.1.len()).unwrap().occupied, 78 * CKB);
    let quoted = quote_change(total, [(payment.0.clone(), payment.1.len())], FEE, &change.0, 0).unwrap().unwrap();
    let tx = ledger.build(&sources, vec![payment, change], 1, vec![]);
    let report = capacity_report(&tx, &observations).unwrap();
    ledger.commit(&tx, "native-capacity-and-fee-accounting");
    assert_eq!(u64::from(tx.outputs().get(1).unwrap().capacity()), quoted);
    assert_eq!(report.inputs.total, total);
    assert_eq!(report.inputs.occupied, 122 * CKB);
    assert_eq!(report.outputs.occupied, 139 * CKB);
    assert_eq!(report.fee, FEE);
    let received: [u8; 32] = destination.calc_script_hash().unpack();
    assert_eq!(report.by_lock[&received].outputs.available, (1000 - 78) * CKB);
    assert_eq!(report.inputs.total, report.outputs.total + report.fee);
    assert_eq!(report.inputs.available - report.outputs.available, FEE + 17 * CKB);
}

#[test]
fn storage_expansion_and_contraction_have_exact_separate_budgets() {
    let reserve_shape = cell(owner_lock(0x41), None, vec![0; 8]).0;
    let storage = 69 * CKB;
    let commitments = ReserveCommitments { storage_deposit: storage, claims: 37, fees: 29 };
    let starting = with_capacity(&reserve_shape, storage + 66 + 12_345);
    let before = NativeReserve::from_cell(&starting, 8, commitments).unwrap();
    assert_eq!(before.tradable(), 12_345);
    let larger_storage = 93 * CKB;
    assert_eq!(
        before.storage_budget(&reserve_shape, 32, storage),
        Err(CapacityError::StorageBelowOccupied { storage, occupied: larger_storage })
    );
    let expanded = before.storage_budget(&reserve_shape, 32, larger_storage).unwrap();
    assert_eq!(expanded.physical().total - before.physical().total, 24 * CKB);
    assert_eq!(expanded.tradable(), before.tradable());
    assert_eq!(expanded.commitments().claims, 37);
    assert_eq!(expanded.commitments().fees, 29);

    let contracted = expanded.storage_budget(&reserve_shape, 0, 61 * CKB).unwrap();
    assert_eq!(expanded.physical().total - contracted.physical().total, 32 * CKB);
    assert_eq!(contracted.tradable(), 12_345);
    assert_eq!(contracted.physical().occupied, 61 * CKB);
}

#[test]
fn mixed_native_pairs_quote_both_directions_and_amount_modes_using_only_principal() {
    let shape = cell(owner_lock(0x41), None, vec![]).0;
    let commitments = ReserveCommitments { storage_deposit: 61 * CKB, claims: 1000, fees: 501 };
    let capacity = commitments.storage_deposit + commitments.claims + commitments.fees + 100_000;
    let native = NativeReserve::from_cell(&with_capacity(&shape, capacity), 0, commitments).unwrap();
    let token_inventory = 200_000;
    let total_lp = 140_000;

    for (direction, mode, expected_native) in [
        (Direction::AForB, AmountMode::ExactInput { input: 1000, minimum_output: 1900 }, 101_000),
        (Direction::BForA, AmountMode::ExactInput { input: 1000, minimum_output: 400 }, 99_504),
        (Direction::AForB, AmountMode::ExactOutput { output: 1000, maximum_input: 550 }, 100_505),
        (Direction::BForA, AmountMode::ExactOutput { output: 1000, maximum_input: 2100 }, 99_000),
    ] {
        let quote = quote_native_swap(native, token_inventory, total_lp, 30, direction, mode).unwrap();
        assert_eq!(quote.reserve.tradable(), expected_native);
        assert_eq!(quote.reserve.commitments(), commitments);
        assert_eq!(quote.reserve.physical().total, capacity - 100_000 + expected_native);
    }
    let request = AmountMode::ExactOutput { output: 100_000, maximum_input: 300_000 };
    assert!(quote_native_swap(native, token_inventory, total_lp, 30, Direction::BForA, request).is_err());
}

#[test]
fn exact_occupied_capacity_depends_on_lock_type_and_data_shapes() {
    let lock = owner_lock(0x41);
    let type_script =
        packed::Script::new_builder().code_hash([1u8; 32].pack()).hash_type(4u8).args(Bytes::from(vec![0; 32]).pack()).build();
    let output = cell(lock, Some(type_script), vec![]).0;
    let exact = with_capacity(&output, 130 * CKB);
    assert_eq!(measure(&exact, 4).unwrap().available, 0);
    assert_eq!(measure(&exact, 5), Err(CapacityError::BelowOccupied { total: 130 * CKB, occupied: 131 * CKB }));

    let plain = cell(owner_lock(0x41), None, vec![]).0;
    assert_eq!(
        quote_change(FEE + 61 * CKB - 1, [], FEE, &plain, 0),
        Err(CapacityError::BelowOccupied { total: 61 * CKB - 1, occupied: 61 * CKB })
    );
    assert_eq!(quote_change(FEE, [], FEE, &plain, 0), Ok(None));

    let too_pledged = ReserveCommitments { storage_deposit: 130 * CKB, claims: 1, fees: 0 };
    assert_eq!(NativeReserve::from_cell(&exact, 4, too_pledged), Err(CapacityError::ReserveCommitments));
}

#[test]
fn native_liquidity_changes_preserve_storage_and_other_reserve_commitments() {
    use native_capacity::{quote_native_liquidity, LiquidityChange, LiquidityQuote};
    let shape = cell(owner_lock(0x41), None, vec![]).0;
    let commitments = ReserveCommitments { storage_deposit: 61 * CKB, claims: 1000, fees: 501 };
    let capacity = commitments.storage_deposit + commitments.claims + commitments.fees + 100_000;
    let native = NativeReserve::from_cell(&with_capacity(&shape, capacity), 0, commitments).unwrap();
    let change = LiquidityChange::Deposit { offered: [1000, 2500], minimum_shares: 1000 };
    let (added, funded) = quote_native_liquidity(native, 200_000, 140_000, 30, change).unwrap();
    let LiquidityQuote::Deposit(added) = added else { panic!("expected deposit quote") };
    assert_eq!((added.used_a, added.used_b, added.minted, added.refund_b), (1000, 2000, 1400, 500));
    assert_eq!(funded.physical().total, capacity + 1000);
    let change = LiquidityChange::Withdraw { shares: added.minted, minimum: [1000, 2000] };
    let (removed, restored) = quote_native_liquidity(funded, added.next.reserve_b, added.next.total_lp, 30, change).unwrap();
    let LiquidityQuote::Withdraw(removed) = removed else { panic!("expected withdrawal quote") };
    assert_eq!((removed.paid_a, removed.paid_b), (1000, 2000));
    assert_eq!(restored, native);
}

#[test]
fn typed_token_payment_and_native_change_match_a_signed_mixed_transaction() {
    const PROVIDER: u8 = 0x41;
    const BUYER: u8 = 0x42;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/finance");
    let pinned = tempfile::tempdir().unwrap();
    for package in ["asset", "layouts"] {
        ledger::copy_package(&root.join(package), &pinned.path().join(package));
    }
    let asset = ledger::Program::compile(&pinned.path().join("asset"), "native-settlement-token", true);
    let mut ledger = Ledger::new(&[&asset], &[PROVIDER, BUYER]);

    let provider = owner_lock(PROVIDER);
    let buyer = owner_lock(BUYER);
    let token = asset.script(provider.calc_script_hash().as_slice());
    let initial_tokens = 200_000u128;
    let starting_inventory = ledger.seed_funding(PROVIDER, 1);
    let commitments = ReserveCommitments { storage_deposit: 61 * CKB, claims: 1000, fees: 501 };
    let reserve_capacity = commitments.storage_deposit + commitments.claims + commitments.fees + 100_000;
    let mut reserve = cell(provider.clone(), None, vec![]);
    reserve.0 = with_capacity(&reserve.0, reserve_capacity);
    let inventory_data = asset.data("AssetData", &[("amount", initial_tokens.to_le_bytes().to_vec())]);
    let stock = cell(provider.clone(), Some(token.clone()), inventory_data);
    let change = cell(provider.clone(), None, vec![]);
    let initial = ledger.build(&[starting_inventory], vec![reserve.clone(), stock, change], 2, vec![asset.witness(&[])]);
    let points = ledger.commit(&initial, "issue-for-mixed-native-token-case");

    let native = NativeReserve::from_cell(&reserve.0, 0, commitments).unwrap();
    let quote = quote_native_swap(
        native,
        initial_tokens,
        140_000,
        30,
        Direction::AForB,
        AmountMode::ExactOutput { output: 1000, maximum_input: 550 },
    )
    .unwrap();
    let buyer_source = ledger.seed_funding(BUYER, 1);
    let sources = [points[0].clone(), points[1].clone(), buyer_source.clone()];
    let next_reserve = (with_capacity(&reserve.0, quote.reserve.physical().total), Bytes::new());
    let next_stock =
        cell(provider, Some(token.clone()), asset.data("AssetData", &[("amount", quote.swap.next.reserve_b.to_le_bytes().to_vec())]));
    let mut received =
        cell(buyer.clone(), Some(token), asset.data("AssetData", &[("amount", quote.swap.amount_out.to_le_bytes().to_vec())]));
    let paid_storage = measure(&received.0, received.1.len()).unwrap().occupied;
    received.0 = with_capacity(&received.0, paid_storage);
    let tx = ledger.build(
        &sources,
        vec![next_reserve, next_stock, received, cell(buyer.clone(), None, vec![])],
        3,
        vec![Bytes::new().pack(), asset.witness(&[])],
    );
    let observations = sources
        .iter()
        .map(|out_point| {
            let (output, data) = &ledger.live[out_point];
            ProtocolBundleLiveCellObservation { out_point: out_point.clone(), output: output.clone(), data: data.clone() }
        })
        .collect::<Vec<_>>();
    let report = capacity_report(&tx, &observations).unwrap();
    let buyer_hash: [u8; 32] = buyer.calc_script_hash().unpack();
    let buyer_totals = report.by_lock[&buyer_hash];
    let quoted_native = u64::try_from(quote.swap.amount_in).unwrap();
    assert_eq!(buyer_totals.inputs.total - buyer_totals.outputs.total, quoted_native + FEE);
    let buyer_change = tx.outputs().get(3).unwrap();
    assert_eq!(u64::from(buyer_change.capacity()), buyer_totals.inputs.total - quoted_native - FEE - paid_storage);
    let settled = ledger.commit(&tx, "signed-native-token-settlement");
    assert_eq!(NativeReserve::from_cell(&ledger.live[&settled[0]].0, 0, commitments).unwrap(), quote.reserve);
    assert_eq!(u128::from_le_bytes(ledger.live[&settled[2]].1.as_ref().try_into().unwrap()), 1000);
}
