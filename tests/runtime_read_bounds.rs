//! Keep requested capacity, reported remaining length and published length separate.
use cellscript::{compile_with_executable_surface_policy, CellScriptEdition, CompileOptions, ExecutableSurfacePolicy};
use ckb_testtool::{
    ckb_hash::blake2b_256,
    ckb_types::{bytes::Bytes, packed, prelude::*},
};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

#[test]
fn amount_words_reject_partial_reads() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        for (method, minimum) in [("amount_low", 8), ("amount_high", 16)] {
            let source = format!("module amount_bounds;\npub action inspect() -> u64 {{ let amount = xudt::{method}(source::input(0)); require amount == amount; return 0; }}");
            let result = compile_with_executable_surface_policy(
                &source,
                CompileOptions {
                    edition: CellScriptEdition::Edition2027,
                    diagnostics,
                    target: Some("riscv64-elf".into()),
                    ..Default::default()
                },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            for length in [0, 1, 7, 8, 9, 15, 16, 17, 64] {
                let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
                fixture.inputs[0].data = vec![0x5a; length].into();
                let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
                assert_eq!(execution.exit_code == 0, length >= minimum, "{diagnostics}, {method}, length={length}: {execution:?}");
            }
        }
    }
}

#[test]
fn bounded_witness_fields_preserve_large_tables_and_enforce_the_declared_bound() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_with_executable_surface_policy(
            "module witness_bounds;\npub action inspect() -> u64 { let value = witness::bounded_lock(source::input(0), 600); require value.size <= 600; return 0; }",
            CompileOptions { edition: CellScriptEdition::Edition2027, diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed).unwrap();
        for payload in [492usize, 493, 600, 601] {
            let mut witness = Vec::new();
            for word in [20 + payload as u32, 16, 20 + payload as u32, 20 + payload as u32, payload as u32] {
                witness.extend_from_slice(&word.to_le_bytes());
            }
            witness.extend(vec![0x5a; payload]);
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.witnesses = vec![witness.into()];
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code == 0, payload <= 600, "{diagnostics}, payload={payload}: {execution:?}");
        }
    }
}

#[test]
fn fixed_cell_data_slice_requires_a_complete_slice_but_allows_a_suffix() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        for remaining in [0usize, 1, 16, 31, 32, 33, 512, 600] {
            let source = r#"module checked_slice;
pub action inspect() -> u64 {
    let value = ckb::cell_data_bytes32(source::input(0), 7);
    require value == b"ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ";
    return 0;
}"#;
            let result = compile_with_executable_surface_policy(
                source,
                CompileOptions {
                    edition: CellScriptEdition::Edition2027,
                    diagnostics,
                    target: Some("riscv64-elf".into()),
                    ..Default::default()
                },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            assert!(result
                .verified_lowering_record
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .any(|entry| entry.name == "__ckb_cell_data_bytes32"));
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.inputs[0].data = vec![0x5a; 7 + remaining].into();
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code == 0, remaining >= 32, "{diagnostics}, remaining={remaining}: {execution:?}");
            if remaining < 32 {
                assert_eq!(execution.exit_code, 1);
            }
        }
    }
}

fn data_hash_literal(data: &[u8]) -> String {
    packed::CellOutput::calc_data_hash(data).as_slice().iter().map(|byte| format!("\\x{byte:02x}")).collect()
}

#[test]
fn consensus_cell_data_hash_covers_empty_large_and_all_cell_sources() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        for length in [0usize, 1, 511, 512, 513, 600, 4096] {
            let input = vec![0x5a; length];
            let output = vec![0x6b; length];
            let dep = vec![0x7c; length];
            let mut source = String::from("module consensus_hash;\npub action inspect() -> u64 {\n");
            for (view, data) in [
                ("source::input(1)", &input),
                ("source::group_input(0)", &input),
                ("source::output(1)", &output),
                ("source::group_output(1)", &output),
                ("source::cell_dep(0)", &dep),
            ] {
                source.push_str(&format!(
                    "require ckb::cell_data_hash_field({view}) == Hash::from_bytes(b\"{}\");\n",
                    data_hash_literal(data),
                ));
            }
            source.push_str("return 0;\n}");
            let result = compile_read(&source, diagnostics);
            let entries = &result.verified_lowering_record.as_ref().unwrap().entries;
            assert_eq!(entries.iter().filter(|entry| entry.name == "__ckb_cell_data_hash_field").count(), 1);
            assert!(!entries.iter().any(|entry| matches!(
                entry.name.as_str(),
                "__ckb_cell_data_hash" | "__ckb_hash_blake2b_var" | "__ckb_hash_blake2b_compress"
            )));
            assert!(result
                .metadata
                .runtime
                .ckb_runtime_accesses
                .iter()
                .any(|access| access.operation == "cell-data-hash-field" && access.syscall == "LOAD_CELL_BY_FIELD"));
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 2);
            fixture.inputs[0].data = vec![0x11; 32].into();
            fixture.inputs[1].data = input.into();
            fixture.current_type_script_input_indices = vec![1];
            fixture.outputs[0].data = vec![0x22; 32].into();
            fixture.outputs[1].data = output.into();
            fixture.cell_deps.push(ckb_script_runner::FixtureCell { capacity: 100_000_000_000, type_script: None, data: dep.into() });
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, 0, "{diagnostics}, length={length}: {execution:?}");
        }
    }
}

fn compile_read(source: &str, diagnostics: cellscript::CompilerDiagnostics) -> cellscript::CompileResult {
    compile_with_executable_surface_policy(
        source,
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            diagnostics,
            target: Some("riscv64-elf".into()),
            ..Default::default()
        },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap()
}

#[test]
fn cell_data_exact_reads_roundtrip_formatting_and_reject_invalid_sources() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        {
            let (canonical, alias, arguments) = ("cell_data_bytes32", "cell_data_hash_at", "source::input(0), 0");
            let source = format!("module aliases;\npub action inspect() -> u64 {{ let value = ckb::{canonical}({arguments}); require value == value; return 0; }}");
            let first = compile_read(&source, diagnostics);
            let error = cellscript::compile(
                &source.replace(canonical, alias),
                CompileOptions { edition: CellScriptEdition::Edition2027, diagnostics, ..Default::default() },
            )
            .unwrap_err();
            assert!(error.to_string().contains("removed legacy byte-buffer API"), "{error}");
            let formatted = cellscript::fmt::Formatter::new(Default::default()).format_module(&first.ast).unwrap();
            assert_eq!(first.artifact_bytes, compile_read(&formatted, diagnostics).artifact_bytes);
        }
        // Unresolved raw selectors cannot supply source evidence. Typed views
        // still reach the VM, where missing coordinates fail explicitly.
        for view in ["0", "30064771072", "17179869184"] {
            for call in [format!("ckb::cell_data_hash_field({view})"), format!("ckb::cell_data_bytes32({view}, 0)")] {
                let source = format!(
                    "module bad_source;\npub action inspect() -> u64 {{ let value = {call}; require value == value; return 0; }}"
                );
                let error = cellscript::compile(
                    &source,
                    CompileOptions {
                        edition: CellScriptEdition::Edition2027,
                        diagnostics,
                        target: Some("riscv64-elf".into()),
                        ..Default::default()
                    },
                )
                .expect_err("unresolved raw sources must fail before emission");
                assert_eq!(error.code.as_deref(), Some("E1016"), "{call}: {error}");
                assert_eq!(error.span.line, 2, "{call}: {error}");
            }
        }
        for view in
            ["source::input(99)", "source::output(99)", "source::group_input(0)", "source::group_output(99)", "source::cell_dep(99)"]
        {
            for (call, expected) in
                [(format!("ckb::cell_data_hash_field({view})"), 44), (format!("ckb::cell_data_bytes32({view}, 0)"), 1)]
            {
                let source = format!(
                    "module bad_source;\npub action inspect() -> u64 {{ let value = {call}; require value == value; return 0; }}"
                );
                let result = compile_read(&source, diagnostics);
                let fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
                let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
                assert_eq!(execution.exit_code, expected, "{call}, {diagnostics}: {execution:?}");
            }
        }
        let source = "module wrong_view;\npub action inspect() -> u64 { let value = ckb::cell_data_hash_field(source::header_dep(0)); require value == value; return 0; }";
        assert!(cellscript::compile(
            source,
            CompileOptions { edition: CellScriptEdition::Edition2027, diagnostics, ..Default::default() }
        )
        .is_err());
    }
}

#[test]
fn checked_cell_reads_preserve_live_views_and_collection_copies() {
    let data = vec![0x5au8; 40];
    let hash = blake2b_256(&data).iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
    let source = format!(
        r#"module composed_cell_reads;
pub resource Token has store {{ amount: u64, }}
collections Work {{ limits {{ bytes: 256, allocations: 2 }},
    values: Vec<[u8; 32]> {{ items: 2 }}
}}
pub fn inspect(view: InputView<Token>, work: &Work) -> bool {{
    let saved = work.values.get(0);
    let slice = ckb::cell_data_bytes32(source::input(0), 8);
    let raw_witness = witness::bytes32(source::input(0), 20);
    let hash = ckb::cell_data_blake2b_span(source::input(0), 0, 40);
    return (view.capacity > 0) && (slice == b"ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ")
        && (raw_witness == slice) && (hash == Hash::from_bytes(b"{hash}")) && (saved == b"0123456789abcdef0123456789ABCDEF");
}}
pub action check() -> u64 {{
    let mut work = Work::new();
    work.values.push(b"0123456789abcdef0123456789ABCDEF");
    require inspect(ckb::input::<Token>(0), &work);
    return 0;
}}"#
    );
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_with_executable_surface_policy(
            &source,
            CompileOptions {
                edition: CellScriptEdition::Edition2027,
                diagnostics,
                target: Some("riscv64-elf".into()),
                ..Default::default()
            },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.inputs[0].data = data.clone().into();
        fixture.witnesses = vec![Bytes::from(vec![90; 600])];
        assert_eq!(ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture).exit_code, 0);
    }
}

#[test]
fn fallible_scalar_getters_never_turn_error_status_into_a_value() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        for (method, view) in [
            ("input_out_point_index", "source::input(99)"),
            ("input_out_point_tx_hash_low", "source::input(99)"),
            ("cell_lock_hash_low", "source::input(99)"),
            ("cell_type_hash_low", "source::input(0)"),
        ] {
            let source = format!("module scalar_status;\npub action inspect() -> u64 {{ let value = ckb::{method}({view}); require value == value; return 0; }}");
            let result = compile_read(&source, diagnostics);
            let fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, 44, "{method}, {diagnostics}: {execution:?}");
        }
    }
}

#[test]
fn scalar_getters_preserve_valid_values_including_the_error_code_as_an_index() {
    let mut preimage = b"cellscript-test-input-v1".to_vec();
    preimage.extend_from_slice(&44u64.to_le_bytes());
    let low_word = |hash: &[u8]| u64::from_le_bytes(hash[..8].try_into().unwrap());
    let tx_low = low_word(&blake2b_256(&preimage));
    let lock_low = low_word(&ckb_script_runner::deterministic_always_success_lock_hash());
    let script = ckb_script_runner::deterministic_always_success_script(Bytes::from_static(b"scalar-type"));
    let type_low = low_word(script.calc_script_hash().as_slice());
    let source = format!(
        r#"module valid_scalar_status;
collections Work {{ limits {{ bytes: 256, allocations: 2 }},
    values: Vec<[u8; 32]> {{ items: 2 }}
}}
pub fn inspect(work: &Work) -> bool {{
    let saved = work.values.get(0);
    let index = ckb::input_out_point_index(source::input(44));
    let tx_low = ckb::input_out_point_tx_hash_low(source::input(44));
    let lock_low = ckb::cell_lock_hash_low(source::input(44));
    let type_low = ckb::cell_type_hash_low(source::input(44));
    let fixed = ckb::cell_data_bytes32(source::input(44), 0);
    return (index == 44) && (tx_low == {tx_low}) && (lock_low == {lock_low}) && (type_low == {type_low})
        && (fixed == b"0123456789abcdef0123456789ABCDEF")
        && (saved == b"0123456789abcdef0123456789ABCDEF");
}}
pub action check() -> u64 {{
    let mut work = Work::new();
    work.values.push(b"0123456789abcdef0123456789ABCDEF");
    require inspect(&work);
    return 0;
}}"#
    );
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_read(&source, diagnostics);
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 45, 1);
        fixture.inputs[44].type_script = Some(script.clone());
        fixture.inputs[44].data = Bytes::from_static(b"0123456789abcdef0123456789ABCDEF");
        let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
        assert_eq!(execution.exit_code, 0, "{diagnostics}: {execution:?}");
    }
}

#[test]
fn streaming_and_consensus_data_hash_keep_distinct_empty_contracts_without_a_512_byte_limit() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        for length in [0usize, 1, 512, 513, 600] {
            let data = vec![0x5a; length];
            let legacy = blake2b_256(&data).iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
            let consensus = data_hash_literal(&data);
            let source = format!("module distinct_hashes;\npub action inspect() -> u64 {{ let legacy = ckb::cell_data_blake2b_span(source::input(0), 0, {length}); let consensus = ckb::cell_data_hash_field(source::input(0)); require legacy == Hash::from_bytes(b\"{legacy}\"); require consensus == Hash::from_bytes(b\"{consensus}\"); return 0; }}");
            let result = compile_read(&source, diagnostics);
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.inputs[0].data = data.into();
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, 0, "{diagnostics}, length={length}: {execution:?}");
            assert_eq!(legacy == consensus, length != 0);
        }
    }
}

#[test]
fn exact_scalar_reads_hold_at_every_alignment_on_ckb_vm() {
    // An 8-byte exact read lowers to one `ld` at the requested offset. This
    // pins on CKB-VM, instead of assuming, that the unaligned load returns the
    // little-endian bytes at that offset.
    let data: Vec<u8> = (0u8..64).collect();
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        for offset in 0..=40u64 {
            let wide = u64::from_le_bytes(data[offset as usize..offset as usize + 8].try_into().unwrap());
            let narrow = u32::from_le_bytes(data[offset as usize..offset as usize + 4].try_into().unwrap());
            let source = format!(
                "module unaligned;\npub action inspect() -> u64 {{ let wide = ckb::cell_data_u64_le(source::input(0), {offset}); require wide == {wide}; let narrow = ckb::cell_data_u32_le(source::input(0), {offset}); require narrow == {narrow}; return 0; }}"
            );
            let result = compile_read(&source, diagnostics);
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.inputs[0].data = data.clone().into();
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, 0, "{diagnostics}, offset={offset}: {execution:?}");
        }
        // A read that would cross the end of the data is refused, at any alignment.
        for offset in [57u64, 58, 63, 64, 100] {
            let source = format!(
                "module unaligned;\npub action inspect() -> u64 {{ let wide = ckb::cell_data_u64_le(source::input(0), {offset}); require wide == 0; return 0; }}"
            );
            let result = compile_read(&source, diagnostics);
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.inputs[0].data = data.clone().into();
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_ne!(execution.exit_code, 0, "{diagnostics}, offset={offset}: {execution:?}");
        }
    }
}
