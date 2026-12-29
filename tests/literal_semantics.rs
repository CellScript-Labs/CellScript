//! Integer literals keep the semantics of their inferred type: a reserved
//! name cannot be produced by a cast, and folding before type inference must
//! not erase a narrow wrap, a signed wrap, or a shift bound.
use cellscript::{
    compile_with_executable_surface_policy, strip_vm_abi_trailer, CellScriptEdition, CompileOptions, CompilerDiagnostics,
    ExecutableSurfacePolicy,
};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

fn diagnostics() -> [CompilerDiagnostics; 2] {
    [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()]
}

fn compile(source: &str, diagnostics: CompilerDiagnostics) -> cellscript::error::Result<cellscript::CompileResult> {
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
}

#[test]
fn a_cast_cannot_produce_the_reserved_isize_type() {
    for body in ["let a = 0 as isize;", "let a = 1 as isize;", "let a: isize = 0;", "let a = (0 as u64) as isize;"] {
        for diagnostics in diagnostics() {
            let source = format!("module reserved;\npub action cast() -> u64 {{ {body} return 0; }}");
            let error = compile(&source, diagnostics).err().unwrap_or_else(|| panic!("`isize` must stay reserved: {body}"));
            assert!(error.to_string().contains("isize"), "{body}\n=> {error}");
        }
    }
}

/// Exit code of the single action of `source` in the CKB VM.
fn execute(source: &str, diagnostics: CompilerDiagnostics) -> i64 {
    let compiled = compile(source, diagnostics).unwrap_or_else(|error| panic!("artifact must compile: {error}"));
    let payload = compiled.metadata.actions[0].entry_witness_args(&[]).expect("witness payload");
    let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.witnesses = vec![witness.as_bytes()];
    ckb_script_runner::execute_cellscript_script(strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture).exit_code
}

#[test]
fn folding_keeps_narrow_wraps_signed_wraps_and_shift_bounds() {
    // A shift as wide as its context is rejected by typing; folding it to zero
    // used to hide that rejection from the optimized program only.
    for shift in ["1 >> 8", "1 << 8"] {
        for diagnostics in diagnostics() {
            let source = format!("module literal_semantics;\npub action audit() -> u64 {{\n let x: u8 = {shift};\n x\n}}");
            let error = compile(&source, diagnostics).err().unwrap_or_else(|| panic!("{shift} must be rejected"));
            assert!(error.to_string().contains("shift amount 8 is out of range"), "{shift}\n=> {error}");
        }
    }
    // The runner only reports success or failure, so each action states the
    // value its type must produce; asking for the value folding used to give
    // must fail.
    for (name, typed, expression, expected, folded) in [
        ("a signed wrap stays negative", "i32", "(2147483647 + 1) / 2", "-1073741824", "1073741824"),
        ("a narrow unsigned add wraps", "u8", "(200 + 100) >> 1", "22", "150"),
        ("an in-range expression keeps its value", "u64", "(200 + 100) >> 1", "150", "22"),
    ] {
        let source = |value: &str| {
            format!(
                "module literal_semantics;\npub action audit() -> u64 {{\n let x: {typed} = {expression};\n require x == ({value} as {typed});\n 0\n}}"
            )
        };
        let unoptimized = execute(&source(expected), CompilerDiagnostics::without_optimizations());
        assert_eq!(unoptimized, 0, "{name}: the unoptimized program is the reference");
        assert_eq!(execute(&source(expected), CompilerDiagnostics::default()), 0, "{name}: the value changed");
        assert_eq!(execute(&source(folded), CompilerDiagnostics::default()), 5, "{name}: the folded value was produced");
    }
}
