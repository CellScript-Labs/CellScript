//! Complete signed comparisons of the ten check-only lifecycle callbacks.

use super::finance_hook_comparison::{attach_genesis, attach_transition, change_state_data, hash_literal, hook_data, trusted};
use super::*;
use cellscript::package::PackageManager;
use ckb_testtool::ckb_types::core::Capacity;

fn configure_pool(programs: &mut Programs, children: Option<&[Program; 2]>, state: &Program, hold: &Program) {
    let root = programs._directory.path().join("finance/pool");
    let manifest_path = root.join("Cell.toml");
    let manifest = std::fs::read_to_string(&manifest_path).unwrap();
    let manifest =
        manifest.replacen("[dependencies]\n", "[dependencies]\nfinance_hook_lifecycle = { path = \"../hook-lifecycle\" }\n", 1);
    std::fs::write(&manifest_path, manifest).unwrap();
    let manager = PackageManager::new(&root);
    let mut manifest = manager.read_manifest().unwrap();
    let phases = if let Some(children) = children {
        let declarations = children.iter().zip(["before_lifecycle", "after_lifecycle"]).map(|(child, phase)| {
            let mut verifier = trusted(child, phase);
            verifier.name = phase.into();
            verifier.scope = "lock:verify_lifecycle".into();
            verifier.applicability = "check-only callback for the authenticated fixed-role Pool Lock operation".into();
            verifier.guarantees = vec![format!("returns the checked {phase} selector or zero")];
            verifier
        });
        let bindings = declarations.collect::<Vec<_>>();
        let calls = bindings
            .iter()
            .enumerate()
            .map(|(i, binding)| {
                let hash = hash_literal(&hex::decode(&binding.code_hash).unwrap());
                let after = i == 1;
                format!("require ckb::trusted_spawn_read_cell_dep_u64({}, {hash}) == lifecycle_selector(mode, {after});", 7 + i)
            })
            .collect::<Vec<_>>();
        manifest.deploy.ckb.get_or_insert_with(Default::default).trusted_external_verifiers = bindings;
        (calls[0].clone(), calls[1].clone())
    } else {
        (String::new(), String::new())
    };
    manager.write_manifest(&manifest).unwrap();
    let source = root.join("src/main.cell");
    let content = std::fs::read_to_string(&source)
        .unwrap()
        .replace("module finance_pool;", "module finance_pool;\nuse finance_hook_lifecycle::lifecycle_selector;");
    let entry = "    check_pool_lifecycle(mode, input_base, output_base, amounts, owner, true)\n}";
    let state_hash = hash_literal(&ckb_blake(state.code()));
    let hold_hash = hash_literal(hold.script(&[]).calc_script_hash().as_slice());
    let guarded = format!(
        "    require lifecycle_selector(mode, false) != 0;\n\
        let expected_base = if mode == 0 {{ 1 }} else {{ 0 }};\n\
        require (output_base == 0) && (input_base == expected_base);\n\
        let outputs = ckb::cell_count(source::output(0));\n\
        require outputs > 1;\n\
        let next = source::output(outputs - 1);\n\
        ckb::require_cell_type_script_hash_type(next, {state_hash}, 4);\n\
        ckb::require_cell_type_args32(next, ckb::cell_type_hash(source::output(0)).0);\n\
        if mode == 0 {{\n\
            ckb::require_cell_lock_hash(next, {hold_hash});\n\
        }} else {{\n\
            let inputs = ckb::cell_count(source::input(0));\n\
            require inputs > 1;\n\
            ckb::require_cell_type_hash(source::input(inputs - 1), ckb::cell_type_hash(next));\n\
        }}\n\
        {}\n\
        require check_pool_lifecycle(mode, input_base, output_base, amounts, owner, true);\n\
        {}\n\
        return true;\n}}",
        phases.0, phases.1
    );
    assert_eq!(content.matches(entry).count(), 1);
    std::fs::write(source, content.replace(entry, &guarded)).unwrap();
    programs.pool = Program::compile_entry(&root, "lifecycle-pool", false, "verify_lifecycle");
}

fn ckb_blake(bytes: &[u8]) -> [u8; 32] {
    cellscript_artifact_checker::ckb_blake2b256(bytes)
}

struct Operation {
    mode: u64,
    name: &'static str,
    selectors: [u64; 2],
}

fn approval(ledger: &Ledger, pool: &Pool, tx: &TransactionView, operation: &Operation, selectors: [u64; 2]) -> [u8; 32] {
    let prior = tx.inputs().get(usize::from(operation.mode == 0)).unwrap().previous_output();
    let initial = ckb_blake(&ledger.live[&prior].1);
    let successor = ckb_blake(&tx.outputs_data().get(0).unwrap().raw_data());
    ckb_blake(
        &[
            &[2],
            pool.identity.calc_script_hash().as_slice(),
            prior.as_slice(),
            &initial,
            &successor,
            &operation.mode.to_le_bytes(),
            &[1],
            &selectors[0].to_le_bytes(),
            &selectors[1].to_le_bytes(),
        ]
        .concat(),
    )
}

fn transition_digest(ledger: &Ledger, prior: &packed::OutPoint, approval: &[u8; 32]) -> [u8; 32] {
    ckb_blake(&[&[2], prior.as_slice(), &ckb_blake(&ledger.live[prior].1), approval.as_slice()].concat())
}

fn donate_candidate(programs: &Programs, ledger: &mut Ledger, pool: &Pool, wallet: &Wallet, step: &Value) -> TransactionView {
    let added = [number(step, "addedA"), number(step, "addedB")];
    let funding = ledger.seed_funding(wallet.key, 240);
    let mut inputs = pool.points.clone();
    inputs.extend([funding, wallet.a.clone(), wallet.b.clone()]);
    let mut outputs = state_outputs(programs, pool, step);
    outputs.extend([
        token(&programs.asset, &pool.assets[0], wallet.key, value(ledger, &wallet.a) - added[0]),
        token(&programs.asset, &pool.assets[1], wallet.key, value(ledger, &wallet.b) - added[1]),
        cell(owner_lock(wallet.key), None, vec![]),
    ]);
    ledger.build(
        &inputs,
        outputs,
        5,
        vec![
            witness(&programs.pool, 12, 0, added[0], added[1], 0, 0, 0, wallet.key),
            programs.asset.witness(&[]),
            programs.asset.witness(&[]),
        ],
    )
}

#[derive(Debug, PartialEq, Eq)]
struct Effects {
    pool: [u128; 3],
    wallet: [[u128; 2]; 2],
    state_capacity: u64,
    hook_calls: u64,
}

fn wallet_total(ledger: &Ledger, wallet: &Wallet, pool: &Pool) -> [u128; 2] {
    pool.assets.each_ref().map(|asset| {
        ledger
            .live
            .iter()
            .filter(|(_, (out, _))| out.lock() == owner_lock(wallet.key) && out.type_().to_opt().as_ref() == Some(asset))
            .map(|(point, _)| value(ledger, point))
            .sum()
    })
}

fn run(child: bool) -> Effects {
    let mut programs = Programs::compile();
    programs.evidence_namespace = if child { "lifecycle-child" } else { "lifecycle-type" };
    let root = programs._directory.path().join("finance");
    let children = child.then(|| {
        [
            Program::compile_entry(&root.join("hook-child"), "lifecycle-before", true, "before_lifecycle"),
            Program::compile_entry(&root.join("hook-child"), "lifecycle-after", true, "after_lifecycle"),
        ]
    });
    let entry = if child { "child_lifecycle" } else { "receipt_lifecycle" };
    let state = Program::compile_entry(&root.join("hook-state"), "lifecycle-state", true, entry);
    let hold = Program::compile_entry(&root.join("hook-state"), "lifecycle-hold", false, "hold");
    configure_pool(&mut programs, children.as_ref(), &state, &hold);
    let executables = programs.all().into_iter().chain([&state, &hold]).collect::<Vec<_>>();
    let mut ledger = Ledger::new(&programs.all(), &[0x61, 0x62, 0x71, 0x72]);
    assert_eq!(ledger.deps.len(), 7);
    for executable in children.iter().flatten().chain([&state, &hold]) {
        let point = ledger.context.deploy_cell(Bytes::copy_from_slice(executable.code()));
        ledger.deps.push(packed::CellDep::new_builder().out_point(point).build());
    }
    let (a, wa) = issue(&mut ledger, &programs.asset, 0x71);
    let (b, wb) = issue(&mut ledger, &programs.asset, 0x72);
    let mut first = Wallet { key: 0x61, a: wa[0].clone(), b: wb[0].clone(), lp: None };
    let mut second = Wallet { key: 0x62, a: wa[1].clone(), b: wb[1].clone(), lp: None };
    let ops = [
        Operation { mode: 0, name: "initialise", selectors: [1, 2] },
        Operation { mode: 3, name: "add-liquidity", selectors: [3, 4] },
        Operation { mode: 1, name: "swap-a-for-b", selectors: [7, 8] },
        Operation { mode: 2, name: "swap-b-for-a", selectors: [7, 8] },
        Operation { mode: 10, name: "swap-a-for-b-exact-out", selectors: [7, 8] },
        Operation { mode: 11, name: "swap-b-for-a-exact-out", selectors: [7, 8] },
        Operation { mode: 12, name: "donate", selectors: [9, 10] },
        Operation { mode: 4, name: "remove-liquidity", selectors: [5, 6] },
    ];
    let quotes = model(&[
        json!({"kind":"deposit","a":"10000","b":"50000"}),
        json!({"kind":"swap_a","amount":"2500"}),
        json!({"kind":"swap_b","amount":"2000"}),
        json!({"kind":"swap_a_out","amount":"800"}),
        json!({"kind":"swap_b_out","amount":"500"}),
        json!({"kind":"donate","a":"700","b":"900"}),
        json!({"kind":"withdraw","shares":"1000"}),
    ]);
    let (pool, unsigned) = initialise_candidate(&programs, &mut ledger, [a, b], &first, &quotes[0], [30, 1], 100);
    let digest = approval(&ledger, &pool, &unsigned, &ops[0], ops[0].selectors);
    let seed = hook_data(&state, &pool, 1, 0, digest);
    let pool_type = pool.identity.calc_script_hash();
    let (output, bytes) = cell(hold.script(&[]), Some(state.script(pool_type.as_slice())), seed);
    let capacity = output.occupied_capacity(Capacity::bytes(bytes.len()).unwrap()).unwrap().as_u64();
    ledger.reject(&unsigned, &["Inputs[1].Lock"], "lifecycle-initialise-requires-hook-cell");
    let initial = attach_genesis(&ledger, &unsigned, &(output.as_builder().capacity(capacity).build(), bytes));
    let wrong_phase = approval(&ledger, &pool, &initial, &ops[0], [2, 1]);
    let bad = hook_data(&state, &pool, 1, 0, wrong_phase);
    ledger.reject(&change_state_data(&initial, 8, &bad), &["Outputs[8].Type"], "initialise-rejects-reordered-phases");
    let mut hook = packed::OutPoint::new(initial.hash(), 8);
    let (mut pool, _) = finish_initialisation(programs.evidence_namespace, &executables, &mut ledger, &mut first, pool, &initial, 100);
    report(entry, &ledger, &initial, ops[0].name);
    for (index, operation) in ops.iter().enumerate().skip(1) {
        let step = &quotes[index];
        let candidate = match operation.mode {
            3 => deposit_candidate(&programs, &mut ledger, &pool, &second, step, [10_000, 50_000]),
            1 | 2 | 10 | 11 => swap_transaction(&programs, &mut ledger, &pool, &first, step, 220 + index as u32),
            12 => donate_candidate(&programs, &mut ledger, &pool, &first, step),
            4 => withdraw_candidate(&programs, &mut ledger, &pool, &second, step, 250).0,
            _ => unreachable!("the fixture uses an explicit lifecycle schedule"),
        };
        ledger.reject(&candidate, &["Inputs[0].Lock"], "lifecycle-callbacks-require-the-hook-state");
        let approval_hash = approval(&ledger, &pool, &candidate, operation, operation.selectors);
        let calls = index as u64 + 1;
        let revision = pool.revision + 1;
        let data = hook_data(&state, &pool, calls, revision, transition_digest(&ledger, &hook, &approval_hash));
        let tx = attach_transition(&ledger, &candidate, &hook, &data);
        let hook_index = tx.outputs().len() - 1;
        let state_group = format!("Inputs[{}].Type", tx.inputs().len() - 1);
        let wrong_approval = approval(&ledger, &pool, &candidate, operation, [operation.selectors[1], operation.selectors[0]]);
        let wrong = hook_data(&state, &pool, calls, revision, transition_digest(&ledger, &hook, &wrong_approval));
        ledger.reject(&change_state_data(&tx, hook_index, &wrong), &[&state_group], "lifecycle-rejects-reordered-phases");
        if operation.mode == 12 {
            // The donated amounts must come from the declared signed inputs.
            let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
            witnesses[0] = witness(&programs.pool, 12, 0, 701, 900, 0, 0, 0, first.key);
            let wrong = tx.as_advanced_builder().set_witnesses(witnesses).build();
            ledger.reject(&wrong, &["Inputs[0].Lock"], "donation-binds-the-signed-funder-amounts");
        }
        let points = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &tx, operation.name);
        report(entry, &ledger, &tx, operation.name);
        assert!(!ledger.live.contains_key(&hook));
        hook = points[hook_index].clone();
        assert_eq!(ledger.live[&hook].1.as_ref(), data);
        pool.points = points[..3].to_vec();
        pool.revision = revision;
        assert_eq!(value(&ledger, &pool.points[1]), number(step, "a"));
        assert_eq!(value(&ledger, &pool.points[2]), number(step, "b"));
        match operation.mode {
            3 => {
                second.a = points[3].clone();
                second.b = points[4].clone();
                second.lp = Some(points[5].clone());
            }
            1 | 2 | 10 | 11 | 12 => {
                first.a = points[3].clone();
                first.b = points[4].clone();
            }
            4 => second.lp = Some(points[5].clone()),
            _ => unreachable!(),
        }
    }
    let plan = quoted_state(&ledger, &pool);
    assert_model_state(plan, &quotes[ops.len() - 1]);
    let final_hook = &ledger.live[&hook];
    Effects {
        pool: [plan.reserve_a, plan.reserve_b, plan.total_lp],
        wallet: [&first, &second].map(|wallet| wallet_total(&ledger, wallet, &pool)),
        state_capacity: u64::from(final_hook.0.capacity()),
        hook_calls: u64::from_le_bytes(final_hook.1[32..40].try_into().unwrap()),
    }
}

fn report(entry: &str, ledger: &Ledger, tx: &TransactionView, operation: &str) {
    let cycles = ledger.records.last().unwrap()["transaction_cycles"].as_u64().unwrap();
    let bytes = tx.data().as_slice().len();
    let witnesses = tx.witnesses().into_iter().map(|item| item.raw_data().len()).sum::<usize>();
    assert!(cycles < 10_000_000 && bytes < 4096 && witnesses < 512);
    println!("{entry} {operation} {cycles} cycles, {bytes} transaction bytes, {witnesses} witness bytes");
}

#[test]
fn all_check_only_lifecycle_phases_execute_in_both_deployments() {
    let child = run(true);
    let receipt = run(false);
    assert_eq!(child, receipt);
    assert_eq!(child.hook_calls, 8);
    println!("{child:?}");
}
