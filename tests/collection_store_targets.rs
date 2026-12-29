//! Element stores and bytewise comparisons keep their target and left operand across a value read.
use cellscript::{
    compile_with_executable_surface_policy, strip_vm_abi_trailer, CellScriptEdition, CompileOptions, CompilerDiagnostics,
    EntryWitnessArg, ExecutableSurfacePolicy,
};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

const SET_SOURCE: &str = r#"
module set_targets;
pub resource Ledger has store, create, consume, replace, burn {
    delta: i32,
    owner: [u8; 32],
    tags: Vec<u8>,
}
pub action update(input ledger: Ledger) -> u64 {
    let mut owners: Vec<[u8; 32]> = Vec::new();
    owners.push(b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
    owners.set(0, ledger.owner);
    require owners[0] == ledger.owner;
    destroy_singleton_type(ledger);
    return 0;
}
"#;

const COMPARE_SOURCE: &str = r#"
module compare_targets;
pub resource Card has store, create, consume, replace, burn {
    flag: [u8; 1],
    code: [u8; 4],
    notes: Vec<u8>,
}
pub action compare(input card: Card, witness flag: [u8; 1], witness code: [u8; 4]) -> u64 {
    require flag == card.flag;
    require code == card.code;
    destroy_singleton_type(card);
    return 0;
}
"#;

/// One canonical Molecule table carrying `fields` as fixed-width spans: the
/// header holds the total size and one offset per field, and the last field
/// runs to the end of the table.
fn table(fields: &[&[u8]]) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&0u32.to_le_bytes());
    let mut offset = 4 + 4 * fields.len();
    for field in fields {
        data.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += field.len();
    }
    for field in fields {
        data.extend_from_slice(field);
    }
    let total = data.len() as u32;
    data[..4].copy_from_slice(&total.to_le_bytes());
    data
}

fn compile(source: &str, diagnostics: CompilerDiagnostics) -> cellscript::CompileResult {
    compile_with_executable_surface_policy(
        source,
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            diagnostics,
            target: Some("riscv64-elf".into()),
            target_profile: Some("ckb".into()),
            ..Default::default()
        },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_or_else(|error| panic!("collection target artifact must compile: {error}"))
}

fn execute(compiled: &cellscript::CompileResult, data: &[u8], args: &[EntryWitnessArg]) -> i64 {
    let payload = compiled.metadata.actions[0].entry_witness_args(args).expect("witness payload");
    let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 0);
    fixture.current_type_script_input_indices = vec![0];
    fixture.inputs[0].data = Bytes::from(data.to_vec());
    fixture.witnesses = vec![witness.as_bytes()];
    ckb_script_runner::execute_cellscript_script(strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture).exit_code
}

#[test]
fn collection_set_stores_a_dynamic_table_field_into_the_element() {
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(SET_SOURCE, diagnostics);
        // The dynamic `tags` span keeps `owner` a Molecule table field; the
        // element written must be the first, not a frame slot the load reused.
        let owner: Vec<u8> = (0..32).map(|index| 0x40 + index as u8).collect();
        let data = table(&[&1i32.to_le_bytes(), &owner, &[3u8, 0x5a, 0x5a, 0x5a]]);
        assert_eq!(execute(&compiled, &data, &[]), 0, "{diagnostics}");
    }
}

#[test]
fn bytewise_comparison_reads_a_dynamic_table_field_on_either_side() {
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(COMPARE_SOURCE, diagnostics);
        for (name, flag, code, witness_flag, witness_code, expected) in [
            ("equal fields compare equal", [0u8], [7, 8, 9, 10], [0u8], [7, 8, 9, 10], 0),
            ("a zero field does not equal a nonzero needle", [0u8], [7, 8, 9, 10], [7u8], [7, 8, 9, 10], 5),
            ("a multi-byte field compares by value", [0u8], [7, 8, 9, 10], [0u8], [7, 8, 9, 11], 5),
        ] {
            let data = table(&[&flag, &code, &[3u8, 0x5a, 0x5a, 0x5a]]);
            let args = [EntryWitnessArg::Bytes(witness_flag.to_vec()), EntryWitnessArg::Bytes(witness_code.to_vec())];
            assert_eq!(execute(&compiled, &data, &args), expected, "{diagnostics}: {name}");
        }
    }
}
