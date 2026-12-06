//! Matched check-only swap hooks over the ordinary signed pool transaction.

use super::*;
use cellscript::package::{CkbTrustedExternalVerifierConfig, PackageManager};
use ckb_testtool::ckb_types::core::Capacity;

enum Hook {
    Child { before: Box<Program>, after: Box<Program> },
    Receipt(Box<Program>),
    StateReceipt,
}

pub(super) fn trusted(program: &Program, phase: &str) -> CkbTrustedExternalVerifierConfig {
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

pub(super) fn hash_literal(hash: &[u8]) -> String {
    let bytes = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
    format!("Hash::from_bytes(b\"{bytes}\")")
}

fn configure_pool(programs: &mut Programs, hook: &Hook, state: Option<(&Program, &Program)>) {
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
        Hook::StateReceipt => (String::new(), String::new()),
    };
    let (genesis, state_checks) = if let Some((state, lock)) = state {
        let hash = hash_literal(&cellscript_artifact_checker::ckb_blake2b256(state.code()));
        let open = hash_literal(lock.script(&[]).calc_script_hash().as_slice());
        (
            format!(
                "if mode == 0 {{\nlet state = source::output(8);\nckb::require_cell_type_script_hash_type(state, {hash}, 4);\nckb::require_cell_type_args32(state, ckb::cell_type_hash(source::output(0)).0);\nckb::require_cell_lock_hash(state, {open});\n}}"
            ),
            format!(
                "let state_input = source::input(6);\nlet state_output = source::output(6);\nckb::require_cell_type_script_hash_type(state_input, {hash}, 4);\nckb::require_cell_type_args32(state_input, ckb::cell_type_hash(source::input(0)).0);\nckb::require_cell_type_hash(state_output, ckb::cell_type_hash(state_input));"
            ),
        )
    } else {
        (String::new(), String::new())
    };
    manager.write_manifest(&manifest).unwrap();
    let entry = "    check_pool(mode, input_base, output_base, amounts, owner)\n}";
    assert_eq!(source.matches(entry).count(), 1);
    let replacement = format!(
        "    {genesis}\n    if mode == 1 {{\n        require ((input_base == 0) && (output_base == 0));\n        {state_checks}\n        {before}\n    }}\n    require check_pool(mode, input_base, output_base, amounts, owner);\n    if mode == 1 {{\n        {after}\n    }}\n    return true;\n}}"
    );
    std::fs::write(directory.join("src/main.cell"), source.replace(entry, &replacement)).unwrap();
    programs.pool = Program::compile(&directory, "hooked-pool", false);
}

fn approval_record(ledger: &Ledger, tx: &TransactionView, pool: &Pool) -> Vec<u8> {
    let previous = tx.inputs().get(0).unwrap().previous_output();
    let consumed = packed::CellOutput::calc_data_hash(&ledger.live[&previous].1);
    let successor = packed::CellOutput::calc_data_hash(&tx.outputs_data().get(0).unwrap().raw_data());
    let pool_hash = pool.identity.calc_script_hash();
    [
        pool_hash.as_slice(),
        previous.tx_hash().as_slice(),
        previous.index().as_slice(),
        consumed.as_slice(),
        successor.as_slice(),
        &[1, 1],
        &1u64.to_le_bytes(),
        &1u64.to_le_bytes(),
    ]
    .concat()
}

fn attach_receipt(ledger: &Ledger, tx: &TransactionView, pool: &Pool, wallet: &Wallet, program: &Program) -> TransactionView {
    let data = approval_record(ledger, tx, pool);
    let pool_hash = pool.identity.calc_script_hash();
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
    configure_pool(&mut programs, &hook, None);
    let mut ledger = Ledger::new(&programs.all(), &[0x61, 0x71, 0x72]);
    let (a, wa) = issue(&mut ledger, &programs.asset, 0x71);
    let (b, wb) = issue(&mut ledger, &programs.asset, 0x72);
    let mut wallet = Wallet { key: 0x61, a: wa[0].clone(), b: wb[0].clone(), lp: None };
    let init = model(&[]);
    let (pool, _) = initialise(&programs, &mut ledger, [a, b], &mut wallet, &init[0]);

    let dependencies: Vec<&Program> = match &hook {
        Hook::Child { before, after } => vec![before, after],
        Hook::Receipt(receipt) => vec![receipt],
        Hook::StateReceipt => unreachable!("stateless test selects a stateless hook"),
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
            Hook::StateReceipt => unreachable!("stateless test selects a stateless hook"),
        };
        if index == 0 {
            let wrong = match &hook {
                Hook::Child { .. } => {
                    let mut deps = tx.cell_deps_iter().collect::<Vec<_>>();
                    deps.swap(7, 8);
                    ledger.authorize(&tx.as_advanced_builder().set_cell_deps(deps).build())
                }
                Hook::Receipt(_) => swap,
                Hook::StateReceipt => unreachable!("stateless test selects a stateless hook"),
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

pub(super) fn hook_data(program: &Program, pool: &Pool, calls: u64, revision: u64, transcript: [u8; 32]) -> Vec<u8> {
    program.data(
        "HookState",
        &[
            ("pool", pool.identity.calc_script_hash().as_slice().to_vec()),
            ("calls", calls.to_le_bytes().to_vec()),
            ("last_pool_revision", revision.to_le_bytes().to_vec()),
            ("transcript", transcript.to_vec()),
        ],
    )
}

pub(super) fn attach_genesis(ledger: &Ledger, tx: &TransactionView, state: &Cell) -> TransactionView {
    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    let change = u64::from(outputs[7].capacity()) - u64::from(state.0.capacity());
    outputs[7] = outputs[7].clone().as_builder().capacity(change).build();
    outputs.push(state.0.clone());
    ledger.authorize(&tx.as_advanced_builder().set_outputs(outputs).output_data(state.1.pack()).build())
}

pub(super) fn attach_transition(ledger: &Ledger, tx: &TransactionView, previous: &packed::OutPoint, data: &[u8]) -> TransactionView {
    let input = packed::CellInput::new_builder().previous_output(previous.clone()).build();
    ledger.authorize(
        &tx.as_advanced_builder()
            .input(input)
            .output(ledger.live[previous].0.clone())
            .output_data(Bytes::copy_from_slice(data).pack())
            .build(),
    )
}

fn state_successor(
    ledger: &Ledger,
    program: &Program,
    swap: &TransactionView,
    pool: &Pool,
    state: &packed::OutPoint,
    calls: u64,
) -> Vec<u8> {
    let previous_data = packed::CellOutput::calc_data_hash(&ledger.live[state].1);
    let result = cellscript_artifact_checker::ckb_blake2b256(&approval_record(ledger, swap, pool));
    let preimage = [[1].as_slice(), state.as_slice(), previous_data.as_slice(), &result].concat();
    hook_data(program, pool, calls, pool.revision + 1, cellscript_artifact_checker::ckb_blake2b256(&preimage))
}

pub(super) fn change_state_data(tx: &TransactionView, index: usize, bytes: &[u8]) -> TransactionView {
    let mut output = tx.outputs_data().into_iter().collect::<Vec<_>>();
    output[index] = Bytes::copy_from_slice(bytes).pack();
    tx.as_advanced_builder().set_outputs_data(output).build()
}

#[derive(Debug, PartialEq, Eq)]
struct StatefulBalances {
    reserves: [u128; 2],
    wallet: [u128; 2],
    state_capacity: u64,
    state_data_prefix: (u64, u64),
}

fn run_stateful(child: bool) -> StatefulBalances {
    let mut programs = Programs::compile();
    programs.evidence_namespace = if child { "hook-child-state" } else { "hook-receipt-state" };
    let root = programs._directory.path().join("finance");
    let hook = if child {
        Hook::Child {
            before: Box::new(Program::compile_entry(&root.join("hook-child"), "hook-before", true, "before")),
            after: Box::new(Program::compile_entry(&root.join("hook-child"), "hook-after", true, "after")),
        }
    } else {
        Hook::StateReceipt
    };
    let root = root.join("hook-state");
    let entry = if child { "child_owner" } else { "receipt_owner" };
    let state = Program::compile_entry(&root, "hook-state", true, entry);
    let hold = Program::compile_entry(&root, "hook-hold", false, "hold");
    configure_pool(&mut programs, &hook, Some((&state, &hold)));
    let executables = programs.all().into_iter().chain([&state, &hold]).collect::<Vec<_>>();
    let mut ledger = Ledger::new(&programs.all(), &[0x61, 0x71, 0x72]);
    if let Hook::Child { before, after } = &hook {
        assert_eq!(ledger.deps.len(), 7);
        for program in [before, after] {
            let point = ledger.context.deploy_cell(Bytes::copy_from_slice(program.code()));
            ledger.deps.push(packed::CellDep::new_builder().out_point(point).build());
        }
    }
    for program in [&state, &hold] {
        let point = ledger.context.deploy_cell(Bytes::copy_from_slice(program.code()));
        ledger.deps.push(packed::CellDep::new_builder().out_point(point).build());
    }
    let (a, wa) = issue(&mut ledger, &programs.asset, 0x71);
    let (b, wb) = issue(&mut ledger, &programs.asset, 0x72);
    let mut wallet = Wallet { key: 0x61, a: wa[0].clone(), b: wb[0].clone(), lp: None };
    let quotes = model(&[
        json!({"kind":"swap_a","amount":"5000"}),
        json!({"kind":"swap_b","amount":"1000"}),
        json!({"kind":"swap_a","amount":"5000"}),
    ]);
    let (pool, genesis) = initialise_candidate(&programs, &mut ledger, [a, b], &wallet, &quotes[0], [30, 1], 100);
    let pool_id = pool.identity.calc_script_hash();
    let (output, data) = cell(hold.script(&[]), Some(state.script(pool_id.as_slice())), hook_data(&state, &pool, 0, 0, [0; 32]));
    let occupied = output.occupied_capacity(Capacity::bytes(data.len()).unwrap()).unwrap().as_u64();
    let state_cell = (output.as_builder().capacity(occupied).build(), data);
    ledger.reject(&genesis, &["Inputs[1].Lock"], "configured-pool-genesis-requires-state-cell");
    let genesis = attach_genesis(&ledger, &genesis, &state_cell);
    let mut wrong = state_cell.1.to_vec();
    wrong[32] = 1;
    ledger.reject(&change_state_data(&genesis, 8, &wrong), &["Outputs[8].Type"], "hook-genesis-rejects-nonzero-state");
    let mut output = genesis.outputs().into_iter().collect::<Vec<_>>();
    let change = u64::from(output[7].capacity()) - occupied;
    output[7] = output[7].clone().as_builder().capacity(change).build();
    output.push(state_cell.0.clone());
    let duplicate = genesis.as_advanced_builder().set_outputs(output).output_data(state_cell.1.pack()).build();
    ledger.reject(&duplicate, &["Outputs[8].Type"], "hook-genesis-rejects-duplicate-type-group");
    let mut previous = packed::OutPoint::new(genesis.hash(), 8);
    let (mut pool, _) =
        finish_initialisation(programs.evidence_namespace, &executables, &mut ledger, &mut wallet, pool, &genesis, 100);
    let expiry = ledger.seed_funding(wallet.key, 500);
    let burn = ledger.build(&[previous.clone(), expiry], vec![cell(owner_lock(wallet.key), None, vec![])], 0, vec![]);
    ledger.reject(&burn, &["Inputs[0].Type"], "hook-state-cannot-be-destroyed-without-pool");
    for (index, amount) in [30_000, 20_000].into_iter().enumerate() {
        let bad = model(&[json!({"kind":"swap_a","amount":amount.to_string()})]);
        let swap = swap_transaction(&programs, &mut ledger, &pool, &wallet, &bad[1], 510 + index as u32);
        let data = state_successor(&ledger, &state, &swap, &pool, &previous, 1);
        let paired = attach_transition(&ledger, &swap, &previous, &data);
        let group = if child { "Inputs[0].Lock" } else { "Inputs[6].Type" };
        let label = if index == 0 { "stateful-before-hook-rejects-large-trade" } else { "stateful-after-hook-rejects-depletion" };
        ledger.reject(&paired, &[group], label);
    }

    let mut calls = 0;
    for index in 1..=3 {
        let swap = swap_transaction(&programs, &mut ledger, &pool, &wallet, &quotes[index], 130 + index as u32);
        let data = state_successor(&ledger, &state, &swap, &pool, &previous, calls + 1);
        let paired = attach_transition(&ledger, &swap, &previous, &data);
        let tx = if index == 2 {
            ledger.reject(&paired, &["Inputs[6].Type"], "unsubscribed-operation-cannot-advance-hook-state");
            swap
        } else {
            ledger.reject(&swap, &["Inputs[0].Lock"], "swap-cannot-omit-hook-predecessor-and-successor");
            if index == 1 {
                let mut outputs = paired.outputs().into_iter().collect::<Vec<_>>();
                let wrong_type = state.script(&[0x35; 32]);
                outputs[6] = outputs[6].clone().as_builder().type_(Some(wrong_type).pack()).build();
                let wrong = paired.as_advanced_builder().set_outputs(outputs).build();
                ledger.reject(&wrong, &["Inputs[0].Lock"], "hook-successor-cannot-change-pool-identity");

                let mut outputs = paired.outputs().into_iter().collect::<Vec<_>>();
                outputs.pop();
                let change = u64::from(outputs[5].capacity()) + occupied;
                outputs[5] = outputs[5].clone().as_builder().capacity(change).build();
                let data = paired.outputs_data().into_iter().take(6).collect();
                let missing = paired.as_advanced_builder().set_outputs(outputs).set_outputs_data(data).build();
                ledger.reject(&missing, &["Inputs[0].Lock"], "hook-successor-cannot-be-omitted");
            }
            let mut mutated = data.clone();
            mutated[32..40].copy_from_slice(&(calls + 2).to_le_bytes());
            ledger.reject(&change_state_data(&paired, 6, &mutated), &["Inputs[6].Type"], "hook-rejects-skipped-counter");
            mutated[32..40].copy_from_slice(&(calls + 1).to_le_bytes());
            mutated[48..].copy_from_slice(&ledger.live[&previous].1[48..]);
            ledger.reject(&change_state_data(&paired, 6, &mutated), &["Inputs[6].Type"], "hook-rejects-replayed-transcript");
            let mut outputs = paired.outputs().into_iter().collect::<Vec<_>>();
            let change = u64::from(outputs[5].capacity()) - 1;
            outputs[5] = outputs[5].clone().as_builder().capacity(change).build();
            outputs[6] = outputs[6].clone().as_builder().capacity(occupied + 1).build();
            let resized = paired.as_advanced_builder().set_outputs(outputs).build();
            ledger.reject(&resized, &["Inputs[6].Type"], "hook-rejects-capacity-change");
            calls += 1;
            paired
        };
        let label = if index == 2 { "unsubscribed-reverse-swap" } else { "stateful-hook-swap" };
        let points = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &tx, label);
        pool.points = points[..3].to_vec();
        pool.revision += 1;
        wallet.a = points[3].clone();
        wallet.b = points[4].clone();
        if index != 2 {
            assert!(!ledger.live.contains_key(&previous));
            previous = points[6].clone();
            assert_eq!(ledger.live[&previous].1.as_ref(), data);
            let cycles = ledger.records.last().unwrap()["transaction_cycles"].as_u64().unwrap();
            assert!(cycles < 10_000_000);
            println!("{entry} revision {}: {cycles} cycles, {} transaction bytes", pool.revision, tx.data().as_slice().len());
        }
    }
    let final_state = &ledger.live[&previous].1;
    let state_data_prefix =
        (u64::from_le_bytes(final_state[32..40].try_into().unwrap()), u64::from_le_bytes(final_state[40..48].try_into().unwrap()));
    let reserves = [value(&ledger, &pool.points[1]), value(&ledger, &pool.points[2])];
    assert_eq!(reserves, [number(&quotes[3], "a"), number(&quotes[3], "b")]);
    assert_eq!(state_data_prefix, (2, 3));
    StatefulBalances {
        reserves,
        wallet: [value(&ledger, &wallet.a), value(&ledger, &wallet.b)],
        state_capacity: u64::from(ledger.live[&previous].0.capacity()),
        state_data_prefix,
    }
}

#[test]
fn persistent_state_is_authentic_under_both_hook_execution_paths() {
    let child = run_stateful(true);
    let receipt = run_stateful(false);
    assert_eq!(child, receipt);
    println!("{child:?}");
}
