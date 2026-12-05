//! Model parity for the ordinary concentrated-liquidity math package.
#![cfg(not(feature = "wasm"))]

use std::{collections::BTreeMap, fs, path::Path, process::Command};

use cellscript::{strip_vm_abi_trailer, ActionMetadata, CompileMetadata, CompileOptions, EntryWitnessArg};
use ckb_testtool::{
    ckb_script::ScriptGroupType,
    ckb_types::{bytes::Bytes, packed, prelude::*},
};
use serde::Deserialize;
use serde_json::Value;

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;
#[path = "support/cost_measurement.rs"]
#[allow(dead_code)]
mod cost_measurement;
#[path = "support/cost_trace.rs"]
mod cost_trace;

const MAX_CYCLES: u64 = 1_000_000;
const MAX_ELF_BYTES: usize = 32 * 1024;
const MAX_FRAME_SUM: u32 = 32 * 1024;

#[derive(Deserialize)]
struct Case {
    entry: String,
    id: String,
    args: Vec<Value>,
    exit: i64,
}

fn vectors(root: &Path) -> Vec<Case> {
    let output = Command::new("node")
        .arg(root.join("tests/support/finance_concentrated_math_model.mjs"))
        .output()
        .expect("run independent BigInt model");
    assert!(output.status.success(), "BigInt model: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("decode independent vectors")
}

fn encode(action: &ActionMetadata, args: &[Value]) -> Vec<u8> {
    assert_eq!(args.len(), action.params.len());
    let arguments = action
        .params
        .iter()
        .zip(args)
        .map(|(parameter, value)| {
            let integer = || value.as_u64().map(u128::from).unwrap_or_else(|| value.as_str().unwrap().parse().unwrap());
            match parameter.ty.as_str() {
                "u64" => EntryWitnessArg::U64(integer().try_into().unwrap()),
                "u128" => EntryWitnessArg::U128(integer()),
                "bool" => EntryWitnessArg::Bool(value.as_bool().unwrap()),
                ty => panic!("unexpected quote argument type {ty}"),
            }
        })
        .collect::<Vec<_>>();
    action.entry_witness_args(&arguments).expect("encode generated entry witness")
}

fn typescript_payloads(package: &Path, entry: &str, metadata: &CompileMetadata, cases: &[&Case]) -> Vec<String> {
    let metadata_path = package.join(format!("{entry}.metadata.json"));
    let sdk = package.join(format!("sdk-{entry}"));
    fs::write(&metadata_path, serde_json::to_vec(metadata).unwrap()).unwrap();
    let builder = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["gen-builder", "--target", "typescript", "--metadata"])
        .arg(&metadata_path)
        .arg("--output")
        .arg(&sdk)
        .output()
        .unwrap();
    assert!(builder.status.success(), "{entry} SDK generation: {}", String::from_utf8_lossy(&builder.stderr));
    let inputs = cases.iter().map(|case| &case.args).collect::<Vec<_>>();
    fs::write(sdk.join("quote-vectors.json"), serde_json::to_vec(&inputs).unwrap()).unwrap();
    let generated = Command::new("node")
        .args(["--experimental-strip-types", "--input-type=module", "--eval"])
        .arg(
            r#"import { readFileSync } from 'node:fs';
import { encodeEntryWitness } from './src/index.ts';
const cases = JSON.parse(readFileSync('quote-vectors.json', 'utf8'));
const payloads = cases.map(args => Buffer.from(encodeEntryWitness('action', process.argv[1], args)).toString('hex'));
process.stdout.write(JSON.stringify(payloads));"#,
        )
        .arg(entry)
        .current_dir(&sdk)
        .output()
        .unwrap();
    assert!(generated.status.success(), "{entry} SDK encoding: {}", String::from_utf8_lossy(&generated.stderr));
    let payloads = serde_json::from_slice::<Vec<String>>(&generated.stdout).unwrap();
    assert_eq!(payloads.len(), cases.len());
    payloads
}

fn fixture(payload: Vec<u8>) -> ckb_script_runner::CkbVmFixture {
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
    fixture.witnesses = vec![witness.as_bytes()];
    fixture
}

#[test]
fn concentrated_math_matches_exact_bigint_vectors_in_ckb_vm() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let directory = tempfile::tempdir().unwrap();
    let package = directory.path();
    fs::create_dir(package.join("src")).unwrap();
    fs::write(package.join("src/main.cell"), include_str!("fixtures/finance_concentrated_math.cell")).unwrap();
    let math = root.join("examples/finance/concentrated-math");
    fs::write(
        package.join("Cell.toml"),
        format!(
            "[package]\ncellscript_version = \">=0.33.0-alpha.2\"\nedition = \"2027\"\nname = \"finance_concentrated_math_vectors\"\nversion = \"0.1.0\"\n[dependencies]\nfinance_concentrated_math = {{ path = \"{}\" }}\n",
            math.display()
        ),
    )
    .unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(package).arg("lock").output().unwrap();
    assert!(lock.status.success(), "lock: {}", String::from_utf8_lossy(&lock.stderr));
    let frozen_lock = fs::read(package.join("Cell.lock")).unwrap();

    let cases = vectors(root);
    let mut by_entry = BTreeMap::<_, Vec<_>>::new();
    for case in &cases {
        by_entry.entry(case.entry.as_str()).or_default().push(case);
    }
    assert_eq!(by_entry.len(), 6);
    assert_eq!(by_entry["tick_price"].iter().filter(|case| case.exit == 0).count(), 8193);
    for (entry, vectors) in by_entry {
        let compiled = cellscript::compile_path_with_entry_action(
            camino::Utf8Path::from_path(package).unwrap(),
            CompileOptions { target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..CompileOptions::default() },
            entry,
        )
        .unwrap_or_else(|error| panic!("{entry}: {error}"));
        let lowering = compiled.verified_lowering_record.as_ref().unwrap();
        cellscript_artifact_checker::check_bundle_values(
            &compiled.artifact_bytes,
            &serde_json::to_value(&compiled.metadata).unwrap(),
            lowering,
            compiled.source_artifact_map.as_ref().unwrap(),
            &Default::default(),
        )
        .unwrap_or_else(|error| panic!("independent checker rejected {entry}: {error}"));
        let elf = strip_vm_abi_trailer(&compiled.artifact_bytes);
        let frame_sum = lowering.entries.iter().map(|entry| entry.frame_size_bytes + entry.outgoing_argument_bytes).sum::<u32>();
        assert!(elf.len() <= MAX_ELF_BYTES, "{entry} has {} ELF bytes", elf.len());
        assert!(frame_sum <= MAX_FRAME_SUM, "{entry} uses {frame_sum} declared frame and outgoing argument bytes");
        let action = compiled.metadata.actions.iter().find(|action| action.name == entry).unwrap();
        let payloads = typescript_payloads(package, entry, &compiled.metadata, &vectors);
        let mut peak_success_cycles = 0;
        let mut peak_case = None;
        for (vector, payload) in vectors.iter().zip(payloads) {
            let payload = hex::decode(payload).unwrap();
            assert_eq!(payload, encode(action, &vector.args), "{entry}/{} generated witness", vector.id);
            let result = ckb_script_runner::execute_cellscript_script_with_cycle_limit(elf, &fixture(payload), MAX_CYCLES);
            assert_eq!(result.exit_code, vector.exit, "{entry}/{} {:?}", vector.id, vector.args);
            if vector.exit == 0 {
                assert!(result.cycles > 0);
                if result.cycles > peak_success_cycles {
                    peak_success_cycles = result.cycles;
                    peak_case = Some(*vector);
                }
            }
        }
        let first_rejection = vectors.iter().find(|case| case.exit != 0).copied();
        for case in [peak_case, first_rejection].into_iter().flatten() {
            let (transaction, trace) = ckb_script_runner::execute_cellscript_script_with_observer(
                elf,
                &fixture(encode(action, &case.args)),
                |tx, _| tx,
                |context, tx, script| cost_trace::measure(context, tx, script, ScriptGroupType::Type, MAX_CYCLES),
            );
            assert_eq!(transaction.exit_code, case.exit);
            assert_eq!(trace.status, "measured", "{entry}/{} {:?}", case.id, trace.unavailable_reason);
            assert_eq!(trace.exit_code.map(i64::from), Some(case.exit));
            assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
            assert_eq!(trace.vms.len(), 1);
            let stack = trace.vms[0].observed_stack_bytes;
            assert!(stack > 0 && stack <= u64::from(MAX_FRAME_SUM), "{entry}/{} uses {stack} stack bytes", case.id);
            println!(
                "{entry}/{}: {stack} observed stack bytes, {} verified group cycles",
                case.id,
                trace.authoritative_cycles.unwrap()
            );
        }
        println!(
            "{entry}: {} vectors, {} ELF bytes, {frame_sum} declared frame and argument bytes, {peak_success_cycles} max success cycles",
            vectors.len(),
            elf.len(),
        );
    }
    assert_eq!(fs::read(package.join("Cell.lock")).unwrap(), frozen_lock);
}
