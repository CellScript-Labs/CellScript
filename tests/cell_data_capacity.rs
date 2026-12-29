//! A Cell longer than the frame buffer it is loaded into is rejected before any field is decoded.
use cellscript::{
    compile_with_executable_surface_policy, runtime_errors::CellScriptRuntimeError, strip_vm_abi_trailer, CellScriptEdition,
    CompileOptions, CompilerDiagnostics, ExecutableSurfacePolicy,
};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

const SOURCE: &str = r#"
module table_capacity;
pub resource Ledger has store, create, consume, replace, burn {
    delta: i32,
    tags: Vec<u8>,
}
pub action guard(input ledger: Ledger) -> u64 {
    require ledger.delta >= 0;
    destroy_singleton_type(ledger);
    return 0;
}
"#;

fn compile(diagnostics: CompilerDiagnostics) -> cellscript::CompileResult {
    compile_with_executable_surface_policy(
        SOURCE,
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            diagnostics,
            target: Some("riscv64-elf".into()),
            target_profile: Some("ckb".into()),
            ..Default::default()
        },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_or_else(|error| panic!("table capacity artifact must compile: {error}"))
}

/// One canonical Molecule table `[total, delta_at, tags_at]`: the header ends
/// where the fields start, `delta` is four bytes, and the byte vector covers
/// every remaining byte.
fn table_data(fields_at: usize, total: usize) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&(total as u32).to_le_bytes());
    for offset in [fields_at, fields_at + 4] {
        data.extend_from_slice(&(offset as u32).to_le_bytes());
    }
    data.resize(fields_at, 0);
    data.extend_from_slice(&1i32.to_le_bytes());
    data.extend_from_slice(&((total - fields_at - 8) as u32).to_le_bytes());
    data.resize(total, 0x5a);
    data
}

#[test]
fn cells_longer_than_the_load_buffer_fail_before_field_decoding() {
    let too_long = CellScriptRuntimeError::DynamicFieldBoundsInvalid.code() as i64;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(diagnostics);
        let action = compiled.metadata.actions.iter().find(|action| action.name == "guard").expect("guard action");
        let payload = action.entry_witness_args(&[]).expect("witness payload");
        let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
        for (name, data, expected) in [
            ("exact table", table_data(12, 23), 0),
            ("padded to the buffer capacity", table_data(12, 512), 0),
            ("one byte past the buffer capacity", table_data(12, 513), too_long),
            ("twice the buffer capacity", table_data(12, 1024), too_long),
            ("fields past the buffer capacity", table_data(512, 600), too_long),
        ] {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 0);
            fixture.current_type_script_input_indices = vec![0];
            fixture.inputs[0].data = data.into();
            fixture.witnesses = vec![witness.as_bytes()];
            let execution = ckb_script_runner::execute_cellscript_script(strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture);
            assert_eq!(execution.exit_code, expected, "{diagnostics}: {name}: {execution:?}");
        }
    }
}

/// A two-field table header `[total, delta_at, tags_at]` with the offsets
/// given explicitly; the remaining bytes are whatever the spender supplies.
fn table_with_offsets(delta_at: u32, tags_at: u32, total: usize) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&(total as u32).to_le_bytes());
    for offset in [delta_at, tags_at] {
        data.extend_from_slice(&offset.to_le_bytes());
    }
    data.resize(total, 0x5a);
    data
}

#[test]
fn a_table_layout_is_checked_in_full_before_its_first_field_is_read() {
    // The header of two offsets ends at 12. Bytes between the header and the
    // first field are unchecked by any field access, and so is the order and
    // the end of the field a program never reads.
    let bounds = CellScriptRuntimeError::BoundsCheckFailed.code() as i64;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(diagnostics);
        let action = compiled.metadata.actions.iter().find(|action| action.name == "guard").expect("guard action");
        let payload = action.entry_witness_args(&[]).expect("witness payload");
        let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
        for (name, data, expected) in [
            ("the canonical layout", table_with_offsets(12, 16, 23), 0),
            ("a gap after the header", table_with_offsets(16, 20, 27), bounds),
            ("the first field inside the header", table_with_offsets(8, 12, 23), bounds),
            ("an unread field placed before its predecessor", table_with_offsets(12, 8, 23), bounds),
            ("an unread field past the end of the table", table_with_offsets(12, 28, 23), bounds),
        ] {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 0);
            fixture.current_type_script_input_indices = vec![0];
            fixture.inputs[0].data = data.into();
            fixture.witnesses = vec![witness.as_bytes()];
            let execution = ckb_script_runner::execute_cellscript_script(strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture);
            assert_eq!(execution.exit_code, expected, "{diagnostics}: {name}: {execution:?}");
        }
    }
}

fn assembly(source: &str, diagnostics: CompilerDiagnostics) -> String {
    String::from_utf8(
        compile_with_executable_surface_policy(
            source,
            CompileOptions {
                edition: CellScriptEdition::Edition2027,
                diagnostics,
                target: Some("riscv64-asm".into()),
                target_profile: Some("ckb".into()),
                ..Default::default()
            },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap_or_else(|error| panic!("table layout artifact must compile: {error}"))
        .artifact_bytes,
    )
    .unwrap()
}

const GUARD: &str = "__cellscript_require_table_layout";

/// Both fields are read from one load of the table, in one block.
const TWO_FIELD_SOURCE: &str = r#"
module table_layout;
pub resource Ledger has store, consume, burn {
    delta: i32,
    tags: Vec<u8>,
}
pub action guard(input ledger: Ledger) -> u64 {
    let delta = ledger.delta;
    let size = ledger.tags.len();
    require delta >= 0;
    require size < 1000;
    destroy_singleton_type(ledger);
    return 0;
}
"#;

#[test]
fn the_complete_layout_proof_is_one_shared_guard_call_per_loaded_table() {
    // The proof itself lives in one runtime helper instead of an unrolled
    // copy in every block that reads a table, and it is emitted only when
    // an artifact actually loads a table.
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        for (name, source, field_count) in [("one read field", SOURCE, 2), ("two read fields", TWO_FIELD_SOURCE, 2)] {
            let assembly = assembly(source, diagnostics);
            assert_eq!(assembly.matches(&format!(".global {GUARD}")).count(), 1, "{name}: the guard is not emitted exactly once");
            assert_eq!(
                assembly.matches(&format!("call {GUARD}")).count(),
                1,
                "{name}: one loaded table needs one complete layout proof:\n{}",
                assembly.lines().filter(|line| line.contains("molecule table") || line.contains(GUARD)).collect::<Vec<_>>().join("\n")
            );
            // The call names the number of offsets the guard must order.
            assert_eq!(assembly.matches(&format!("li a2, {field_count}\n    call {GUARD}")).count(), 1, "{name}");
        }
        let plain = assembly(
            "module plain;\npub action ok(witness value: u64) -> u64 {\n    require value < 7;\n    return 0;\n}\n",
            diagnostics,
        );
        assert!(!plain.contains(GUARD), "an artifact without a table load must not carry the guard:\n{plain}");
    }
}
