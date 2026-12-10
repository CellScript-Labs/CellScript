use super::*;
use cellscript::package::frozen_interface::EntrySelection;
use ledger::FEE;

#[path = "../../examples/finance_client/native_pool_storage.rs"]
mod client;
use client::{storage_change, StorageBinding, StorageOperation, StorageSnapshot};

fn with_pool(ledger: &mut Ledger, point: &packed::OutPoint) -> u64 {
    let index = ledger.deps.len() as u64;
    ledger.deps.push(packed::CellDep::new_builder().out_point(point.clone()).build());
    index
}

fn check_change(ledger: &Ledger, tx: &TransactionView, funding: &[packed::OutPoint], old: u64, new: u64, position: usize) {
    let fragments = funding.iter().map(|point| u64::from(ledger.live[point].0.capacity())).collect::<Vec<_>>();
    let change = storage_change(&fragments, old, new, FEE, owner_lock(TRADER)).unwrap();
    assert_eq!(u64::from(tx.outputs().get(position).unwrap().capacity()), change);
}

#[test]
fn native_pool_snapshot_page_grows_and_refunds_only_the_signed_storage_owner() {
    let programs = Programs::compile();
    let storage = Program::compile_selection(
        &programs._directory.path().join("finance/native-pool-storage"),
        "native-pool-storage",
        true,
        "verify",
        [0x11; 32],
        EntrySelection::Artifact("storage-page".into()),
    );
    let installed = [&programs.all()[..], &[&storage]].concat();
    let mut ledger = Ledger::new(&installed, &[PROVIDER, TRADER, 0x71]);
    let (token, token_points) = issue(&mut ledger, &programs.asset, 0x71);
    let [provider, native] = seed_wallets(&mut ledger);
    let mut trader = Wallet { key: TRADER, a: native, b: token_points[1].clone(), lp: None };
    let trade_amount = 20 * CKB;
    let trace = model_with_reserves([500 * CKB, 500_000], &[json!({"kind":"swap_a","amount":trade_amount.to_string()})]);
    let mut pool = initialise_native(&programs, &mut ledger, token, provider, token_points[0].clone(), &trace[0]);
    let binding = StorageBinding {
        owner: owner_lock(TRADER).calc_script_hash().unpack(),
        pool_type: pool.cells.identity.calc_script_hash().unpack(),
        pool_lock: pool.cells.controller.calc_script_hash().unpack(),
    };
    let record0 = StorageSnapshot::new(0, &ledger.live[&pool.points[0]].1);
    let original_dep = with_pool(&mut ledger, &pool.points[0]);
    let funding = [810, 811, 812, 813].map(|index| ledger.seed_funding(TRADER, index));
    let first = packed::CellInput::new_builder().previous_output(funding[0].clone()).build();
    let page_type = storage.script(&binding.origin(&first));
    let page = |records: &[StorageSnapshot]| binding.page(&storage.metadata, owner_lock(TRADER), page_type.clone(), records).unwrap();
    let small = page(&[record0]);
    let min_storage = occupied(&small);
    let wallet = || cell(owner_lock(TRADER), None, vec![]);
    let witness = |operation, dep, fee| vec![storage.witness(&binding.witness(operation, dep, fee))];

    let opened = ledger.build(&funding, vec![small.clone(), wallet()], 1, witness(StorageOperation::Open, original_dep, FEE));
    check_change(&ledger, &opened, &funding, 0, min_storage, 1);
    let wrong_origin = (small.0.clone().as_builder().type_(Some(storage.script(&[0x42; 32])).pack()).build(), small.1.clone());
    let wrong = ledger.build(&funding, vec![wrong_origin, wallet()], 1, witness(StorageOperation::Open, original_dep, FEE));
    ledger.reject(&wrong, &["Outputs[0].Type"], "storage-page-rejects-a-fabricated-origin");
    let mut overfunded = small.clone();
    overfunded.0 = overfunded.0.as_builder().capacity(min_storage + 1).build();
    let wrong = ledger.build(&funding, vec![overfunded, wallet()], 1, witness(StorageOperation::Open, original_dep, FEE));
    ledger.reject(&wrong, &["Outputs[0].Type"], "storage-page-rejects-one-shannon-of-unaccounted-principal");
    let mut fifth_fragment = funding.to_vec();
    fifth_fragment.push(ledger.seed_funding(TRADER, 814));
    let wrong = ledger.build(&fifth_fragment, vec![small, wallet()], 1, witness(StorageOperation::Open, original_dep, FEE));
    ledger.reject(&wrong, &["Outputs[0].Type"], "storage-page-rejects-over-limit-funding-fragments");
    let opened = ledger.commit(&opened, "storage-page-open-with-four-owned-funding-cells");

    let original = ledger.deps.pop().unwrap();
    trade(&programs, &mut ledger, &mut pool, &mut trader, &trace[1]);
    let current_dep = with_pool(&mut ledger, &pool.points[0]);
    let record1 = StorageSnapshot::new(1, &ledger.live[&pool.points[0]].1);
    let continued_pool = pool.points.iter().map(|point| ledger.live[point].clone()).collect::<Vec<_>>();
    let large = page(&[record0, record1]);
    let max_storage = occupied(&large);
    assert_eq!(max_storage - min_storage, 40 * CKB as u64);
    let inputs = [opened[0].clone(), opened[1].clone()];
    let grow = ledger.build(&inputs, vec![large.clone(), wallet()], 1, witness(StorageOperation::Expand, current_dep, FEE));
    check_change(&ledger, &grow, &inputs[1..], min_storage, max_storage, 1);
    let mut wrong_deps = ledger.deps.clone();
    *wrong_deps.last_mut().unwrap() = original;
    let wrong = grow.as_advanced_builder().set_cell_deps(wrong_deps).build();
    ledger.reject(&wrong, &["Inputs[0].Type"], "storage-page-rejects-a-snapshot-from-another-revision");
    let changed_history = page(&[StorageSnapshot { data_hash: [0x42; 32], ..record0 }, record1]);
    let wrong = ledger.build(&inputs, vec![changed_history, wallet()], 1, witness(StorageOperation::Expand, current_dep, FEE));
    ledger.reject(&wrong, &["Inputs[0].Type"], "storage-page-rejects-rewriting-the-preserved-snapshot");
    let foreign = ledger.seed_funding(0x71, 815);
    let wrong =
        ledger.build(&[opened[0].clone(), foreign], vec![large, wallet()], 1, witness(StorageOperation::Expand, current_dep, FEE));
    ledger.reject(&wrong, &["Inputs[0].Type"], "storage-page-rejects-a-separately-signed-foreign-fee-sponsor");
    let grown = ledger.commit(&grow, "storage-page-expands-with-wallet-funded-occupied-capacity");
    ledger.deps.pop().unwrap();

    let smaller = page(&[record1]);
    let shrink = ledger.build(&grown, vec![smaller, wallet()], 1, witness(StorageOperation::Contract, 0, FEE));
    check_change(&ledger, &shrink, &grown[1..], max_storage, min_storage, 1);
    let shrunk = ledger.commit(&shrink, "storage-page-contracts-and-returns-exact-capacity");
    let close = ledger.build(&shrunk, vec![wallet()], 0, witness(StorageOperation::Close, 0, FEE));
    check_change(&ledger, &close, &shrunk[1..], min_storage, 0, 0);
    let wrong = ledger.build(&shrunk, vec![cell(owner_lock(0x71), None, vec![])], 0, witness(StorageOperation::Close, 0, FEE));
    ledger.reject(&wrong, &["Inputs[0].Type"], "storage-page-close-rejects-a-redirected-refund");
    let wrong = ledger.build(&shrunk, vec![wallet()], 0, witness(StorageOperation::Close, 0, FEE - 1));
    ledger.reject(&wrong, &["Inputs[0].Type"], "storage-page-close-rejects-funding-the-fee-from-the-refund");
    ledger.commit(&close, "storage-page-closes-and-refunds-all-occupied-capacity");
    assert_eq!(pool.points.iter().map(|point| ledger.live[point].clone()).collect::<Vec<_>>(), continued_pool);
    assert_eq!(principal(&ledger, &pool.points[1]), number(&trace[1], "a"));
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/native-pool-storage");
    ledger.archive(&archive, &installed);
}
