//! Matched check-only swap hooks over the ordinary signed pool transaction.

use super::*;
use cellscript::package::{CkbTrustedExternalVerifierConfig, PackageManager};
use ckb_testtool::ckb_types::core::Capacity;

enum Hook {
    Child { before: Box<Program>, after: Box<Program> },
    Receipt(Box<Program>),
}

fn trusted(program: &Program, phase: &str) -> CkbTrustedExternalVerifierConfig {
    CkbTrustedExternalVerifierConfig {
        proof_policy: None,
        schema: "cellscript-trusted-external-verifier-v1".into(),
        name: format!("swap-{phase}"),
        scope: "lock:verify".into(),
        operation: "spawn-wait".into(),
        adapter: "u64-output-v1".into(),
        code_hash: hex::encode(cellscript_artifact_checker::ckb_blake2b256(program.code())),
        hash_type: "data".into(),
        source_identity: format!("finance_hook_child::{phase}"),
        applicability: "fixed-role A-for-B swap with check-only permission".into(),
        trust_basis: "compiled frozen CellScript package and matched complete CKB transactions".into(),
        guarantees: vec![format!("returns the canonical {phase}-swap decision for the fixed transaction roles")],
    }
}

fn hash_literal(hash: &[u8]) -> String {
    let bytes = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
    format!("Hash::from_bytes(b\"{bytes}\")")
}

fn configure_pool(programs: &mut Programs, hook: &Hook) {
    let directory = programs._directory.path().join("finance/pool");
    let manager = PackageManager::new(&directory);
    let mut manifest = manager.read_manifest().unwrap();
    let mut source = std::fs::read_to_string(directory.join("src/main.cell")).unwrap();
    let (before, after) = match hook {
        Hook::Child { before, after } => {
            let bindings = [trusted(before, "before"), trusted(after, "after")];
            let invocation = |index, verifier: &CkbTrustedExternalVerifierConfig| {
                let literal = hash_literal(&hex::decode(&verifier.code_hash).unwrap());
                format!("require ckb::trusted_spawn_read_cell_dep_u64({index}, {literal}) == 1;")
            };
            let checks = (invocation(7, &bindings[0]), invocation(8, &bindings[1]));
            manifest.deploy.ckb.get_or_insert_with(Default::default).trusted_external_verifiers = bindings.into();
            checks
        }
        Hook::Receipt(receipt) => {
            let hash = hash_literal(&cellscript_artifact_checker::ckb_blake2b256(receipt.code()));
            source =
                source.replace("module finance_pool;", "module finance_pool;\nuse finance_hook_policy::approved_swap_receipt_hash;");
            let manifest_path = directory.join("Cell.toml");
            let contents = std::fs::read_to_string(&manifest_path).unwrap();
            std::fs::write(
                manifest_path,
                contents.replacen("[dependencies]\n", "[dependencies]\nfinance_hook_policy = { path = \"../hook-policy\" }\n", 1),
            )
            .unwrap();
            manifest = manager.read_manifest().unwrap();
            (
                String::new(),
                format!(
                    "let receipt = source::output(6);\nckb::require_cell_type_script_hash_type(receipt, {hash}, 4);\nckb::require_cell_type_args32(receipt, ckb::cell_type_hash(source::input(0)).0);\nckb::require_cell_data_hash(receipt, approved_swap_receipt_hash());"
                ),
            )
        }
    };
    manager.write_manifest(&manifest).unwrap();
    let entry = "    check_pool(mode, input_base, output_base, amounts, owner)\n}";
    assert_eq!(source.matches(entry).count(), 1);
    let replacement = format!(
        "    if mode == 1 {{\n        require ((input_base == 0) && (output_base == 0));\n        {before}\n    }}\n    require check_pool(mode, input_base, output_base, amounts, owner);\n    if mode == 1 {{\n        {after}\n    }}\n    return true;\n}}"
    );
    std::fs::write(directory.join("src/main.cell"), source.replace(entry, &replacement)).unwrap();
    programs.pool = Program::compile(&directory, "hooked-pool", false);
}

fn attach_receipt(ledger: &Ledger, tx: &TransactionView, pool: &Pool, wallet: &Wallet, program: &Program) -> TransactionView {
    let previous = tx.inputs().get(0).unwrap().previous_output();
    let consumed = packed::CellOutput::calc_data_hash(&ledger.live[&previous].1);
    let successor = packed::CellOutput::calc_data_hash(&tx.outputs_data().get(0).unwrap().raw_data());
    let pool_hash = pool.identity.calc_script_hash();
    let data = [
        pool_hash.as_slice(),
        previous.tx_hash().as_slice(),
        previous.index().as_slice(),
        consumed.as_slice(),
        successor.as_slice(),
        &[1, 1],
        &1u64.to_le_bytes(),
        &1u64.to_le_bytes(),
    ]
    .concat();
    let (output, data) = cell(owner_lock(wallet.key), Some(program.script(pool_hash.as_slice())), data);
    let occupied = output.occupied_capacity(Capacity::bytes(data.len()).unwrap()).unwrap();
    let output = output.as_builder().capacity(occupied.as_u64()).build();
    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    let change = u64::from(outputs[5].capacity()) - occupied.as_u64();
    outputs[5] = outputs[5].clone().as_builder().capacity(change).build();
    outputs.push(output);
    ledger.authorize(&tx.as_advanced_builder().set_outputs(outputs).output_data(data.pack()).build())
}

struct Settlement {
    reserves: [u128; 2],
    wallet: [u128; 2],
    cycles: u64,
    bytes: usize,
    witnesses: usize,
    receipt_capacity: u64,
}

fn run(child: bool) -> Settlement {
    let mut programs = Programs::compile();
    programs.evidence_namespace = if child { "hook-child" } else { "hook-receipt" };
    let root = programs._directory.path().join("finance");
    let hook = if child {
        Hook::Child {
            before: Box::new(Program::compile_entry(&root.join("hook-child"), "hook-before", true, "before")),
            after: Box::new(Program::compile_entry(&root.join("hook-child"), "hook-after", true, "after")),
        }
    } else {
        Hook::Receipt(Box::new(Program::compile(&root.join("hook-receipt"), "hook-receipt", true)))
    };
    configure_pool(&mut programs, &hook);
    let mut ledger = Ledger::new(&programs.all(), &[0x61, 0x71, 0x72]);
    let (a, wa) = issue(&mut ledger, &programs.asset, 0x71);
    let (b, wb) = issue(&mut ledger, &programs.asset, 0x72);
    let mut wallet = Wallet { key: 0x61, a: wa[0].clone(), b: wb[0].clone(), lp: None };
    let init = model(&[]);
    let (pool, _) = initialise(&programs, &mut ledger, [a, b], &mut wallet, &init[0]);

    let dependencies: Vec<&Program> = match &hook {
        Hook::Child { before, after } => vec![before, after],
        Hook::Receipt(receipt) => vec![receipt],
    };
    assert_eq!(ledger.deps.len(), 7);
    for program in dependencies {
        let point = ledger.context.deploy_cell(Bytes::copy_from_slice(program.code()));
        ledger.deps.push(packed::CellDep::new_builder().out_point(point).build());
    }

    let reserve_a = number(&init[0], "a");
    let mut accepted = None;
    for (index, amount) in [reserve_a / 20, reserve_a / 3, reserve_a / 5].into_iter().enumerate() {
        let quote = model(&[json!({"kind": "swap_a", "amount": amount.to_string()})]);
        let swap = swap_transaction(&programs, &mut ledger, &pool, &wallet, &quote[1], 130 + index as u32);
        let tx = match &hook {
            Hook::Child { .. } => swap.clone(),
            Hook::Receipt(program) => attach_receipt(&ledger, &swap, &pool, &wallet, program),
        };
        if index == 0 {
            let wrong = match &hook {
                Hook::Child { .. } => {
                    let mut deps = tx.cell_deps_iter().collect::<Vec<_>>();
                    deps.swap(7, 8);
                    ledger.authorize(&tx.as_advanced_builder().set_cell_deps(deps).build())
                }
                Hook::Receipt(_) => swap,
            };
            ledger.reject(&wrong, &["Inputs[0].Lock"], "mandatory-hook-evidence");
            if matches!(hook, Hook::Receipt(_)) {
                let mut data = tx.outputs_data().into_iter().map(|item| item.raw_data()).collect::<Vec<_>>();
                let mut wrong = data[6].to_vec();
                wrong[32] ^= 1; // Bind the receipt to this particular spent OutPoint.
                data[6] = Bytes::from(wrong);
                let stale = tx.as_advanced_builder().set_outputs_data(data.into_iter().map(|item| item.pack()).collect()).build();
                ledger.reject(&stale, &["Inputs[0].Lock"], "receipt-binds-the-pool-predecessor");
            }
            let cycles = ledger.accept_candidate(&tx, "matched-hook-swap");
            let receipt_capacity = tx.outputs().get(6).map_or(0, |cell| cell.capacity().into());
            let amount = |index, width| {
                let data = tx.outputs_data().get(index).unwrap().raw_data();
                assert_eq!(data.len(), width);
                u128::from_le_bytes(data[..16].try_into().unwrap())
            };
            let reserves = [amount(1, 112), amount(2, 112)];
            assert_eq!(reserves, [number(&quote[1], "a"), number(&quote[1], "b")]);
            accepted = Some(Settlement {
                reserves,
                wallet: [amount(3, 16), amount(4, 16)],
                cycles,
                bytes: tx.data().as_slice().len(),
                witnesses: tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum(),
                receipt_capacity,
            });
        } else {
            let failure_group = if child { "Inputs[0].Lock" } else { "Outputs[6].Type" };
            let label = if index == 1 { "before-hook-rejects-large-input" } else { "after-hook-rejects-reserve-depletion" };
            ledger.reject(&tx, &[failure_group], label);
        }
    }
    accepted.unwrap()
}

#[test]
fn exact_child_and_receipt_hooks_enforce_the_same_signed_pool_swap() {
    let child = run(true);
    let receipt = run(false);
    assert_eq!(child.reserves, receipt.reserves);
    assert_eq!(child.wallet, receipt.wallet);
    assert_eq!(child.receipt_capacity, 0);
    assert!(receipt.receipt_capacity > 0);
    for (route, result) in [("child", child), ("receipt", receipt)] {
        assert!(result.cycles < 10_000_000);
        println!(
            "{route}: {} cycles, {} transaction bytes, {} witness bytes, {} receipt shannons, reserves {:?}, wallet {:?}",
            result.cycles, result.bytes, result.witnesses, result.receipt_capacity, result.reserves, result.wallet
        );
    }
}
