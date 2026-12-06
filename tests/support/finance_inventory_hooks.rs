//! Signed transaction fixtures for matched alternate-curve result delivery.

use super::*;
use cellscript::package::PackageManager;
use ckb_testtool::ckb_types::core::Capacity;
use finance_hook_comparison::{hash_literal, trusted};

const KEY: u8 = 0x61;
const RECEIPT_DATA_WIDTH: usize = 113;

fn compile_consumer(root: &Path, callback: &Program, child: bool) -> Program {
    let directory = root.join("inventory-hook-parent");
    std::fs::create_dir_all(directory.join("src")).unwrap();
    std::fs::write(
        directory.join("Cell.toml"),
        "[package]\ncellscript_version = \">=0.33.0-alpha.2\"\nedition = \"2027\"\nname = \"finance_inventory_hook_parent\"\nversion = \"0.1.0\"\nentry = \"src/main.cell\"\n\n[dependencies]\nfinance_inventory_hook = { path = \"../inventory-hook\" }\n\n[build]\ntarget = \"riscv64-elf\"\ntarget_profile = \"ckb\"\n",
    )
    .unwrap();
    let callback_hash = hash_literal(&cellscript_artifact_checker::ckb_blake2b256(callback.code()));
    let (imports, consumer) = if child {
        let manager = PackageManager::new(&directory);
        let mut manifest = manager.read_manifest().unwrap();
        let mut binding = trusted(callback, "inventory-quote");
        binding.scope = "action:verify".into();
        binding.adapter = "bytes-output-v1:81".into();
        binding.source_identity = "finance_inventory_hook::child".into();
        binding.applicability = "signed linear-inventory quote and successor book".into();
        binding.guarantees = vec!["returns the exact packed InventoryQuote evaluated for the spent book".into()];
        manifest.deploy.ckb.get_or_insert_with(Default::default).trusted_external_verifiers = vec![binding];
        manager.write_manifest(&manifest).unwrap();
        (
            "",
            format!(
                "let quote = ckb::trusted_spawn_read_cell_dep_bytes(1, {callback_hash}, 81);\n    require ckb::hash_data_packed(quote) == expected;"
            ),
        )
    } else {
        (
            "use finance_inventory_hook::inventory_operation_hash;",
            format!(
                "let receipt = source::output(1);\n    ckb::require_cell_type_script_hash_type(receipt, {callback_hash}, 4);\n    ckb::require_cell_type_args32(receipt, own.0);\n    require ckb::cell_data_size(receipt) == {RECEIPT_DATA_WIDTH};\n    require ckb::cell_data_blake2b_span(receipt, 0, 32) == ckb::hash_data_packed(inventory_operation_hash());\n    require ckb::cell_data_blake2b_span(receipt, 32, 81) == expected;"
            ),
        )
    };
    std::fs::write(
        directory.join("src/main.cell"),
        include_str!("finance_inventory_hook_parent.cell")
            .replace("// INVENTORY_IMPORTS", imports)
            .replace("require false; // INVENTORY_CONSUMER", &consumer),
    )
    .unwrap();
    Program::compile(&directory, "inventory-hook-parent", true)
}

fn book(program: &Program, sold: u64, revision: u64) -> Vec<u8> {
    book_for_rate(program, sold, revision, 30)
}

pub(super) fn book_for_rate(program: &Program, sold: u64, revision: u64, rate: u64) -> Vec<u8> {
    book_for_inventory(program, 100, sold, revision, rate)
}

pub(super) fn book_for_inventory(program: &Program, inventory: u64, sold: u64, revision: u64, rate: u64) -> Vec<u8> {
    let reserve_a = (0..sold).map(|unit| 2 + unit).sum::<u64>();
    program.data(
        "InventoryBook",
        &[
            ("inventory", inventory.to_le_bytes().to_vec()),
            ("first_price", 2u64.to_le_bytes().to_vec()),
            ("increment", 1u64.to_le_bytes().to_vec()),
            ("units_sold", sold.to_le_bytes().to_vec()),
            ("reserve_a", reserve_a.to_le_bytes().to_vec()),
            ("inventory_b", (inventory - sold).to_le_bytes().to_vec()),
            ("rate_bps", rate.to_le_bytes().to_vec()),
            ("protocol_share_bps", 2500u64.to_le_bytes().to_vec()),
            ("revision", revision.to_le_bytes().to_vec()),
        ],
    )
}

pub(super) fn quote_payload(fields: [u64; 10]) -> Vec<u8> {
    std::iter::once(1).chain(fields.into_iter().flat_map(u64::to_le_bytes)).collect()
}

pub(super) fn digest(bytes: &[u8]) -> [u8; 32] {
    cellscript_artifact_checker::ckb_blake2b256(bytes)
}

pub(super) fn receipt_payload(
    program: &Program,
    ledger: &Ledger,
    pool: &packed::Script,
    predecessor: &packed::OutPoint,
    successor: &[u8],
    witness: &packed::Bytes,
    quote: &[u8],
) -> Vec<u8> {
    let entry = packed::WitnessArgs::from_slice(&witness.raw_data()).unwrap().input_type().to_opt().unwrap().raw_data();
    let operation = [
        &[1],
        pool.calc_script_hash().as_slice(),
        predecessor.tx_hash().as_slice(),
        predecessor.index().as_slice(),
        &digest(&ledger.live[predecessor].1),
        &digest(successor),
        &digest(&entry),
    ]
    .concat();
    let payload = program.data("InventoryQuoteReceipt", &[("operation", digest(&operation).to_vec()), ("quote", quote.to_vec())]);
    assert_eq!(payload.len(), RECEIPT_DATA_WIDTH);
    payload
}

fn execute_quotes(child: bool) -> Vec<(u64, usize, usize, u64)> {
    let temporary = tempfile::tempdir().unwrap();
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let root = temporary.path().join("finance");
    copy_package(&repository.join("finance/inventory-hook"), &root.join("inventory-hook"));
    copy_package(&repository.join("finance/inventory-curve"), &root.join("inventory-curve"));
    copy_package(&repository.join("finance_math"), &temporary.path().join("finance_math"));
    let callback =
        Program::compile_entry(&root.join("inventory-hook"), "inventory-hook", true, if child { "child" } else { "receipt" });
    let parent = compile_consumer(&root, &callback, child);
    let mut ledger = Ledger::new(&[&parent, &callback], &[KEY]);
    let funding = ledger.seed_funding(KEY, 1);
    let first = packed::CellInput::new_builder().previous_output(funding.clone()).build();
    let pool = parent.script(&digest(&[first.as_slice(), &0u64.to_le_bytes()].concat()));
    let witness = |request: [u64; 5], hash| {
        let mut args = request.into_iter().map(Arg::U64).collect::<Vec<_>>();
        args.push(Arg::Hash(hash));
        parent.witness(&args)
    };
    let (lock, change) = (owner_lock(KEY), cell(owner_lock(KEY), None, vec![]));
    let genesis = ledger.build(
        &[funding],
        vec![cell(lock.clone(), Some(pool.clone()), book(&callback, 10, 0)), change.clone()],
        1,
        vec![witness([0; 5], [0; 32])],
    );
    let points = ledger.commit(&genesis, "initialize-signed-inventory-book");
    let mut metrics = Vec::new();
    let mut reclaimable = None;
    for (request, fields) in [
        ([1, 28, 2, 0, 0], [12, 90, 88, 25, 2, 26, 0, 1, 0, 2]),
        ([2, 4, 30, 0, 1], [7, 35, 93, 3, 30, 4, 1, 1, 0, 0]),
        ([10, 3, 49, 8, 0], [13, 104, 87, 39, 3, 48, 0, 1, 0, 1]),
        ([11, 30, 4, 0, 0], [7, 35, 93, 3, 30, 4, 0, 1, 0, 0]),
    ] {
        let payload = quote_payload(fields);
        let next = book(&callback, fields[0], 1);
        let build = |expected: &[u8], before: &packed::OutPoint, next: Vec<u8>, request| {
            let entry = witness(request, digest(expected));
            let mut outputs = vec![cell(lock.clone(), Some(pool.clone()), next.clone())];
            if !child {
                let (output, data) = cell(
                    lock.clone(),
                    Some(callback.script(pool.calc_script_hash().as_slice())),
                    receipt_payload(&callback, &ledger, &pool, before, &next, &entry, expected),
                );
                let occupied = output.occupied_capacity(Capacity::bytes(data.len()).unwrap()).unwrap();
                outputs.push((output.as_builder().capacity(occupied.as_u64()).build(), data));
            }
            outputs.push(change.clone());
            let change_index = outputs.len() - 1;
            ledger.build(&[before.clone(), points[1].clone()], outputs, change_index, vec![entry])
        };
        let tx = build(&payload, &points[0], next.clone(), request);
        let wrong_book = build(&payload, &points[0], book(&callback, fields[0] + 1, 1), request);
        let mut wrong_amount = payload.clone();
        wrong_amount[33] ^= 1;
        let wrong_quote = build(&wrong_amount, &points[0], next.clone(), request);
        let mut impossible = request;
        if matches!(request[0], 1 | 2) {
            impossible[2] += 1;
        } else {
            impossible[2] = 0;
        }
        let wrong_limit = build(&payload, &points[0], next, impossible);
        let wrong_fields = if request[0] == 1 {
            let offsets = std::iter::once(0).chain((0..10).map(|field| 1 + 8 * field)).filter(|&offset| offset != 33);
            offsets
                .map(|offset| {
                    let mut changed = payload.clone();
                    changed[offset] ^= 1;
                    build(&changed, &points[0], book(&callback, fields[0], 1), request)
                })
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        let cycles = ledger.accept_candidate(&tx, &format!("inventory-mode-{}", request[0]));
        let witnesses = tx.witnesses().into_iter().map(|value| value.raw_data().len()).sum();
        let receipt_capacity = if child { 0 } else { tx.outputs().get(1).unwrap().capacity().into() };
        metrics.push((cycles, tx.data().as_slice().len(), witnesses, receipt_capacity));
        let defect_groups = ["Inputs[0].Type", "Outputs[1].Type"];
        ledger.reject(&wrong_book, &defect_groups, "quote-rejects-a-different-successor");
        ledger.reject(&wrong_quote, &defect_groups, "quote-rejects-a-forged-output-amount");
        ledger.reject(&wrong_limit, &defect_groups, "quote-rejects-an-unmet-signed-limit");
        for wrong in wrong_fields {
            ledger.reject(&wrong, &defect_groups, "quote-rejects-a-changed-result-field");
        }
        if request[0] == 1 {
            let wrong_binding = if child {
                let mut deps = tx.cell_deps_iter().collect::<Vec<_>>();
                deps.swap(0, 1);
                tx.as_advanced_builder().set_cell_deps(deps).build()
            } else {
                let mut data = tx.outputs_data().into_iter().map(|value| value.raw_data().to_vec()).collect::<Vec<_>>();
                data[1][0] ^= 1;
                tx.as_advanced_builder().set_outputs_data(data.into_iter().map(|value| Bytes::from(value).pack()).collect()).build()
            };
            let wrong_binding = ledger.authorize(&wrong_binding);
            ledger.reject(&wrong_binding, &defect_groups, "quote-rejects-altered-dependency-or-receipt-context");
            if !child {
                reclaimable = Some(tx);
            }
        }
    }
    if let Some(transaction) = reclaimable {
        let points = ledger.commit(&transaction, "create-inventory-quote-receipt");
        let reclamation = ledger.build(&[points[1].clone()], vec![change], 0, vec![]);
        ledger.commit(&reclamation, "holder-reclaims-inventory-quote-receipt");
    }
    metrics
}

#[test]
fn child_and_receipt_admit_the_same_signed_inventory_quotes() {
    let child = execute_quotes(true);
    let receipt = execute_quotes(false);
    println!("linear inventory modes 1, 2, 10, 11 (cycles, transaction bytes, witness bytes, receipt shannons): child={child:?} receipt={receipt:?}");
}
