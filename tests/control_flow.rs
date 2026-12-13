use cellscript::{compile, CompileOptions};

#[cfg(not(feature = "wasm"))]
#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

#[test]
fn loop_control_requires_an_enclosing_loop() {
    for keyword in ["break", "continue"] {
        let source = format!(
            r#"
module invalid_loop_control;

pub fn invalid() {{
    {keyword};
}}
"#
        );
        let error = compile(&source, CompileOptions::default()).expect_err("loop control outside a loop must fail");
        assert!(error.message.contains("only valid inside a loop"), "{}", error.message);
    }
}

#[test]
fn labeled_loop_control_requires_a_visible_label() {
    let source = r#"
module invalid_loop_label;

pub fn invalid() -> u64 {
    while true {
        break missing;
    }
    return 0;
}
"#;
    let error = compile(source, CompileOptions::default()).expect_err("unknown loop label must fail");
    assert!(error.message.contains("unknown loop label 'missing'"), "{}", error.message);
}

#[test]
fn labeled_loop_control_compiles_to_riscv_elf() {
    let source = r#"
module valid_loop_control;

pub action verify() -> u64 {

        let mut total: u64 = 0;
        label outer: for i in 0..4 {
            for j in 0..4 {
                if j == 0 {
                    continue;
                }
                if i == 2 {
                    break outer;
                }
                total += 1;
            }
        }
        require total == 6;
        return 0;
}

"#;
    compile(
        source,
        CompileOptions { target: Some("riscv64-elf".to_string()), target_profile: Some("ckb".to_string()), ..Default::default() },
    )
    .expect("labeled loop control should compile to ELF");
}

#[cfg(not(feature = "wasm"))]
#[test]
fn field_read_after_for_loop_survives_skipped_projections() {
    use cellscript::{strip_vm_abi_trailer, CompilerDiagnostics, EntryWitnessArg};
    use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

    for (prelude, iterable) in [("", "0..2"), ("let values: [u64; 2] = [1, 2];", "values"), ("", "items")] {
        let source = format!(
            r#"module loop_fields;
pub struct Terms has fixed, serializable {{ value: u64 }}
pub action verify(witness terms: Terms, witness items: [u64; 2], witness stop: bool, witness expected: u64) -> u64 {{
    {prelude}
    let mut seen: u64 = 0;
    for _ in {iterable} {{
        if stop {{ break; }}
        seen = seen + terms.value;
    }}
    require terms.value + seen == expected;
    return 0;
}}"#
        );
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let compiled = compile(
                &source,
                CompileOptions {
                    target: Some("riscv64-elf".into()),
                    target_profile: Some("ckb".into()),
                    diagnostics,
                    ..CompileOptions::default()
                },
            )
            .unwrap_or_else(|error| panic!("{iterable}/{diagnostics}: {error}"));
            compiled.validate().unwrap();
            for (stop, expected, exit_code) in [(true, 5, 0), (false, 15, 0), (true, 15, 5)] {
                let payload = compiled.metadata.actions[0]
                    .entry_witness_args(&[
                        EntryWitnessArg::Bytes(5u64.to_le_bytes().to_vec()),
                        EntryWitnessArg::Bytes([1u64.to_le_bytes(), 2u64.to_le_bytes()].concat()),
                        EntryWitnessArg::Bool(stop),
                        EntryWitnessArg::U64(expected),
                    ])
                    .unwrap();
                let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
                let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
                fixture.witnesses = vec![witness.as_bytes()];
                let result = ckb_script_runner::execute_cellscript_script(strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture);
                assert_eq!(result.exit_code, exit_code, "{iterable}/{diagnostics}/{stop}/{expected}");
            }
        }
    }
}
