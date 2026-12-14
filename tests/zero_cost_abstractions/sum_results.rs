use super::*;
use ckb_testtool::ckb_script::ScriptGroupType;
use ckb_vm::{CoreMachine, Memory};
use std::{cell::RefCell, rc::Rc};

#[allow(dead_code)]
#[path = "../support/cost_measurement.rs"]
mod cost_measurement;
#[allow(dead_code)]
#[path = "../support/cost_trace.rs"]
mod cost_trace;

fn observe_storage(result: &CompileResult, input: &Input, width: usize, present: bool, retained: bool) -> u64 {
    let record = result.verified_lowering_record.as_ref().unwrap();
    let calls = &record.entries.iter().find(|entry| entry.name == "verify").unwrap().fixed_result_calls;
    let mut buffers = Vec::new();
    for call in calls {
        assert_eq!(call.width_bytes as usize, width);
        buffers.push((call.receive_range.start, u64::from(call.buffer_offset)));
    }
    if retained || !calls.is_empty() {
        assert_eq!(buffers.len(), 2);
        assert!(buffers[0].1.abs_diff(buffers[1].1) >= width as u64);
    }
    let bytes = result.metadata.actions[0].entry_witness_args(&input.arguments).unwrap();
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(bytes)).pack()).build().as_bytes()];
    let observed = Rc::new(RefCell::new(Vec::new()));
    let log = observed.clone();
    let (execution, trace) = ckb_script_runner::execute_cellscript_script_with_observer(
        &result.artifact_bytes,
        &fixture,
        |tx, _| tx,
        |ctx, tx, script| {
            cost_trace::with_root_observer(
                Box::new(move |vm, pc| {
                    for &(receive, offset) in &buffers {
                        if pc == receive {
                            let address = vm.registers()[2].checked_add(offset).unwrap();
                            let bytes = vm.memory_mut().load_bytes(address, width as u64).unwrap();
                            log.borrow_mut().push(bytes.to_vec());
                        }
                    }
                }),
                || cost_trace::measure(ctx, tx, script, ScriptGroupType::Type, 100_000_000),
            )
        },
    );
    assert_eq!(execution.exit_code, 0);
    assert_eq!(trace.status, "measured", "{:?}", trace.unavailable_reason);
    assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
    assert_eq!(trace.vms.len(), 1);
    if retained || !calls.is_empty() {
        let empty = vec![0; width];
        let mut first = empty.clone();
        if present {
            first[0] = 1;
            first[1..].fill(b'x');
            first[width - 1] = b'z';
        }
        assert_eq!(*observed.borrow(), [first, empty]);
    }
    trace.vms[0].observed_stack_bytes
}

fn package(root: &std::path::Path, name: &str, dependencies: &str, source: &str) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        format!(
            r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2027"
cellscript_version = ">=0.33.0-alpha.2"
entry = "src/main.cell"
{dependencies}
"#
        ),
    )
    .unwrap();
    std::fs::write(root.join("src/main.cell"), source).unwrap();
}

// Resolve the three representations separately so a change to the return
// type cannot be hidden by a shared compilation or by local inlining.
fn linked(width: usize, shape: &str) -> Vec<Measurement> {
    let folder = tempfile::tempdir().unwrap();
    let app = folder.path().join("app");
    let size = width - 1;
    let payload = format!("b\"{}z\"", "x".repeat(size - 1));
    let zeros = format!("b\"{}\"", "\\x00".repeat(size));
    let (decl, ty, yes, no, value) = match shape {
        "flat" => (
            format!("pub struct Flat has fixed, serializable {{ accepted: bool, raw: [u8; {size}], }}"),
            "Flat",
            format!("new Flat {{ accepted: true, raw: {payload}, }}"),
            format!("new Flat {{ accepted: false, raw: {zeros}, }}"),
            format!("if saved.accepted {{ saved.raw[{}] as u64 }} else {{ 0 }}", size - 1),
        ),
        "direct" | "wrapped" => {
            let mut decl = format!("pub enum Quote has fixed, serializable {{ Rejected, Accepted([u8; {size}]), }}");
            let mut yes = format!("Quote::Accepted({payload})");
            let mut no = "Quote::Rejected".to_string();
            let (ty, selected) = if shape == "wrapped" {
                decl.push_str("\npub struct Wrapped has fixed, serializable { value: Quote, }");
                yes = format!("new Wrapped {{ value: {yes}, }}");
                no = format!("new Wrapped {{ value: {no}, }}");
                ("Wrapped", "saved.value")
            } else {
                ("Quote", "saved")
            };
            (
                decl,
                ty,
                yes,
                no,
                format!("match {selected} {{ Quote::Accepted(raw) => raw[{}] as u64, Quote::Rejected => 0, }}", size - 1),
            )
        }
        _ => unreachable!(),
    };
    let producer = format!(
        "module provider;
        {decl}
        pub fn quote(x: u64) -> {ty} {{
            if x == 0 {{ return {no}; }}
            return {yes};
        }}"
    );
    package(&folder.path().join("provider"), "provider", "", &producer);
    let imports = if shape == "flat" { "quote" } else { "{quote, Quote}" };
    let second = value.replace("saved", "other");
    let consumer = format!(
        "module consumer;
        use provider::{imports};
        pub action verify(witness x: u64, witness expected: u64) {{
            let saved = quote(x);
            let other = quote(0);
            let actual: u64 = {value};
            let rejected: u64 = {second};
            require rejected == 0;
            require actual == expected;
        }}"
    );
    package(&app, "consumer", "[dependencies]\nprovider = { path = \"../provider\" }", &consumer);
    let lock = std::process::Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(&app).args(["lock", "--json"]).output().unwrap();
    assert!(lock.status.success(), "{}", String::from_utf8_lossy(&lock.stdout));
    let inputs = [(0, 0, 0), (1, 122, 0), (1, 0, ASSERTION), (0, 122, ASSERTION)]
        .map(|(x, expected, exit_code)| Input { arguments: vec![Arg::U64(x), Arg::U64(expected)], exit_code });
    let mut costs = Vec::new();
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = cellscript::compile_path_with_executable_surface_policy(
            camino::Utf8Path::from_path(&app).unwrap(),
            CompileOptions { target: Some("riscv64-elf".into()), source_contracts: true, diagnostics, ..Default::default() },
            None,
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap_or_else(|e| panic!("{shape}/{width}/{diagnostics}: {e}"));
        result.validate().unwrap();
        if shape != "flat" {
            let layout = result.metadata.enum_layouts.iter().find(|layout| layout.name.ends_with("Quote")).unwrap();
            assert_eq!(layout.abi, "fixed-bytes-pointer-v1+caller-owned-return-v1");
            assert_eq!(layout.encoded_size_bytes, width);
        }
        let record = result.verified_lowering_record.as_ref().unwrap();
        let callee = record.entries.iter().find(|e| e.name.ends_with(".quote"));
        if diagnostics == CompilerDiagnostics::without_optimizations() || callee.is_some() {
            assert_eq!(callee.unwrap().fixed_result_abi.as_ref().unwrap().width_bytes as usize, width);
        }
        let measurement = observe(&result, &inputs, shape);
        let retained = diagnostics == CompilerDiagnostics::without_optimizations();
        let stack = [0, 1].map(|i| observe_storage(&result, &inputs[i], width, i == 1, retained));
        println!(
            "{shape}/{width}/{diagnostics} {} ELF bytes, {:?} cycles, {stack:?} stack bytes",
            result.artifact_bytes.len(),
            measurement.success_cycles
        );
        costs.push(measurement);
    }
    costs
}

#[test]
fn linked_sum_results_preserve_wide_payloads_and_caller_storage() {
    for width in [17, 33, 66] {
        let flat = linked(width, "flat");
        for shape in ["direct", "wrapped"] {
            let measured = linked(width, shape);
            for (expected, actual) in flat.iter().zip(measured) {
                assert_eq!(expected.exit_codes, actual.exit_codes);
            }
        }
    }
}
