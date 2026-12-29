//! `i32` values loaded from Cell, output and collection bytes keep their sign in a 64-bit register.
use cellscript::{
    compile_with_executable_surface_policy, strip_vm_abi_trailer, CellScriptEdition, CompileOptions, CompilerDiagnostics,
    EntryWitnessArg, ExecutableSurfacePolicy,
};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

const TABLE_SOURCE: &str = r#"
module signed_table;
pub resource Ledger has create, store, consume, replace, burn {
    delta: i32,
    tags: Vec<u8>,
}
pub action guard(input ledger: Ledger) -> u64 {
    require ledger.delta >= 0;
    require ledger.tags.len() == 3;
    destroy_singleton_type(ledger);
    return 0;
}
"#;

const TRANSFER_SOURCE: &str = r#"
module signed_transfer;
pub resource Ledger has store, create, consume, replace {
    delta: i32,
    amount: u64,
}
pub action transfer(input ledger: Ledger, witness participant: Address, output next: Ledger) {
    std::lifecycle::transfer(ledger, next, participant) {
        delta,
        amount,
    };
}
"#;

const COLLECTION_SOURCE: &str = r#"
module signed_elements;
pub action inspect(witness needle: i32) -> u64 {
    let mut values: Vec<i32> = Vec::new();
    values.push(-1);
    values.push(needle);
    require values.contains(-2);
    let last = values.pop();
    require last < 0;
    require last == needle;
    return 0;
}
"#;

const OUTPUT_SOURCE: &str = r#"
module signed_output;
pub resource Ledger has store, create, consume, replace {
    delta: i32,
    amount: u64,
}
pub action open(witness owner: Address, witness amount: u64, output ledger: Ledger) {
    let minus_one: i32 = -1;
    create ledger = Ledger {
        delta: minus_one,
        amount,
    } with_lock(owner);
}
"#;

fn diagnostics() -> [CompilerDiagnostics; 2] {
    [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()]
}

fn compile(source: &str, diagnostics: CompilerDiagnostics, target: &str) -> cellscript::CompileResult {
    compile_with_executable_surface_policy(
        source,
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            diagnostics,
            target: Some(target.to_string()),
            target_profile: Some("ckb".to_string()),
            ..Default::default()
        },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_or_else(|error| panic!("signed scalar artifact must compile: {error}"))
}

/// One canonical Molecule table: `[total, offset..]` then the `i32` field
/// and a three-byte `Vec<u8>`. The header ends where the first field starts,
/// and the last field ends at `total`.
fn table_data(delta: i32) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&23u32.to_le_bytes());
    data.extend_from_slice(&12u32.to_le_bytes());
    data.extend_from_slice(&16u32.to_le_bytes());
    data.extend_from_slice(&delta.to_le_bytes());
    data.extend_from_slice(&3u32.to_le_bytes());
    data.extend_from_slice(&[0x5a; 3]);
    data
}

#[test]
fn negative_table_cell_fields_fail_signed_guards() {
    for diagnostics in diagnostics() {
        let compiled = compile(TABLE_SOURCE, diagnostics, "riscv64-elf");
        let action = compiled.metadata.actions.iter().find(|action| action.name == "guard").expect("guard action");
        let payload = action.entry_witness_args(&[]).expect("witness payload");
        let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
        for (delta, expected) in [(-1i32, 5), (i32::MIN, 5), (0, 0), (7, 0)] {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 0);
            fixture.current_type_script_input_indices = vec![0];
            fixture.inputs[0].data = table_data(delta).into();
            fixture.witnesses = vec![witness.as_bytes()];
            let execution = ckb_script_runner::execute_cellscript_script(strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture);
            assert_eq!(execution.exit_code, expected, "{diagnostics}, delta={delta}: {execution:?}");
        }
    }
}

#[test]
fn negative_collection_elements_match_and_compare_signed() {
    for diagnostics in diagnostics() {
        let compiled = compile(COLLECTION_SOURCE, diagnostics, "riscv64-elf");
        let action = compiled.metadata.actions.iter().find(|action| action.name == "inspect").expect("inspect action");
        for (needle, expected) in [(-2i32, 0), (1, 5)] {
            let payload = action.entry_witness_args(&[EntryWitnessArg::I32(needle)]).expect("witness payload");
            let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.witnesses = vec![witness.as_bytes()];
            let execution = ckb_script_runner::execute_cellscript_script(strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture);
            assert_eq!(execution.exit_code, expected, "{diagnostics}, needle={needle}: {execution:?}");
        }
    }
}

fn section_between<'a>(assembly: &'a str, start: &str, end: &str) -> &'a str {
    let start = assembly.find(start).unwrap_or_else(|| panic!("assembly lacks {start:?}"));
    let rest = &assembly[start..];
    let end = rest.find(end).unwrap_or_else(|| panic!("assembly lacks {end:?} after {start:?}"));
    &rest[..end]
}

#[test]
fn output_verification_sign_extends_loaded_i32_fields() {
    for diagnostics in diagnostics() {
        for (source, start, end) in [
            (OUTPUT_SOURCE, "# cellscript abi: verify output field Ledger.delta", "# cellscript abi: preserve output scalar"),
            (TRANSFER_SOURCE, "# cellscript abi: expected field Ledger.delta", "sub t2, t0, t1"),
        ] {
            let assembly = String::from_utf8(compile(source, diagnostics, "riscv64-asm").artifact_bytes).expect("assembly text");
            let section = section_between(&assembly, start, end);
            assert!(
                section.contains("sign-extend i32"),
                "{diagnostics}: {start:?} loads without restoring the i32 domain:\n{section}"
            );
        }
    }
}
