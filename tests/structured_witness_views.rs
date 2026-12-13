//! Annotated and inferred bounded witness views retain the same owner, maximum,
//! typed wire spelling and machine behavior without IR string reparsing.
use cellscript::{CellScriptEdition, CompileOptions, CompilerDiagnostics, ExecutableSurfacePolicy};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

#[test]
fn structured_witness_owners_preserve_inferred_bytes_and_execute_explicit_annotations() {
    let payload = Bytes::from(42_u64.to_le_bytes().to_vec());
    let witness = packed::WitnessArgs::new_builder()
        .lock(Some(payload.clone()).pack())
        .input_type(Some(payload.clone()).pack())
        .output_type(Some(payload).pack())
        .build()
        .as_bytes();
    for owner in ["raw", "lock", "entry", "output_type"] {
        let (length, expected) =
            if owner == "raw" { (witness.len(), u64::from_le_bytes(witness[..8].try_into().unwrap())) } else { (8, 42) };
        {
            let edition = CellScriptEdition::Edition2027;
            for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
                let mut baseline = None;
                for (annotation, limit) in [
                    (String::new(), "64"),
                    (format!(": WitnessBytesView<{owner}, 64>"), "64"),
                    (format!(": WitnessBytesView<{owner}, LIMIT>"), "LIMIT"),
                ] {
                    let source = format!(
                        "module structured_witness;\nprivate const WIDTH: u64 = 64;\nprivate const LIMIT: u64 = WIDTH;\n\
                         action verify() -> u64 {{ \n\
                         let args = witness::args(0);\nlet view{annotation} = witness::bounded_{owner}(args, {limit});\n\
                         require view.size == {length};\nrequire witness::u64_le(view, 0) == {expected};\nreturn 0;\n}}"
                    );
                    let result = cellscript::compile_with_executable_surface_policy(
                        &source,
                        CompileOptions { edition, diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
                        ExecutableSurfacePolicy::DenyFailClosed,
                    )
                    .unwrap_or_else(|error| panic!("{edition}/{diagnostics}/{owner}: {error:?}"));
                    result.validate().unwrap();
                    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
                    fixture.witnesses = vec![witness.clone()];
                    let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
                    assert_eq!(execution.exit_code, 0, "{edition}/{diagnostics}/{owner}: {execution:?}");
                    if let Some(baseline) = &baseline {
                        assert_eq!(&result.artifact_bytes, baseline);
                    } else {
                        baseline = Some(result.artifact_bytes);
                    }
                }
            }
        }
    }
}

#[test]
fn witness_bound_constants_resolve_in_their_defining_module() {
    let root = tempfile::tempdir().unwrap();
    let library = root.path().join("library.cell");
    let entry = root.path().join("main.cell");
    let library_source = "module library; private const WIDTH: u64 = 64; public const LIMIT: u64 = WIDTH;";
    std::fs::write(&library, library_source).unwrap();
    let entry_source = |bound: &str| {
        format!(
            "module consumer;
         use library::LIMIT as IMPORTED;
         const WIDTH: u64 = 3;
         action inspect() {{
             let field = witness::bounded_output_type(source::input(0), {bound});
             require field.size == 8;
             require field.size < {bound};
         }}"
        )
    };
    let options = CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() };
    let compile = |source: &str| {
        std::fs::write(&entry, source).unwrap();
        cellscript::compile_file(entry.to_str().unwrap(), options.clone())
    };
    let literal = compile(&entry_source("64")).unwrap();
    for bound in ["IMPORTED", "library::LIMIT"] {
        let named = compile(&entry_source(bound)).unwrap();
        named.validate().unwrap();
        assert_eq!(named.artifact_bytes, literal.artifact_bytes, "{bound}");
    }
    let shadowed = entry_source("IMPORTED").replace("action inspect()", "action inspect(witness IMPORTED: u64)");
    for (source, message) in [
        (entry_source("library::WIDTH"), "maximum_bytes: u64"),
        (shadowed, "maximum_bytes must be an integer literal or a u64 module constant"),
    ] {
        let sources = [
            cellscript::InMemorySource { path: "library.cell".into(), source: library_source.into(), role: None },
            cellscript::InMemorySource { path: "main.cell".into(), source, role: None },
        ];
        let report =
            cellscript::compile_sources_metadata_with_diagnostics(&sources, "main.cell", CellScriptEdition::Edition2027, None);
        assert!(report.metadata.is_none());
        assert!(report.diagnostics.iter().any(|error| error.message.contains(message)), "{:?}", report.diagnostics);
    }
}

#[test]
fn bounded_witness_helper_preserves_absolute_and_group_coordinates() {
    let source = "module helper_witness_coordinates;
        private fn first_byte(view: WitnessBytesView<raw, 64>) -> u64 { witness::byte(view, 0) }
        action inspect() {
            let absolute = witness::bounded_raw(source::input(0), 64);
            let grouped = witness::bounded_raw(source::group_input(0), 64);
            require first_byte(absolute) == 42;
            require first_byte(grouped) == 91;
        }";
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
    fixture.current_type_script_input_indices = vec![1];
    fixture.witnesses = vec![Bytes::from_static(&[42]), Bytes::from_static(&[91])];
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = cellscript::compile_with_executable_surface_policy(
            source,
            CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
        assert_eq!(execution.exit_code, 0, "{diagnostics}: {execution:?}");
    }
}

#[test]
fn bounded_witness_joins_match_handwritten_cost_and_failures() {
    use cellscript::runtime_errors::CellScriptRuntimeError;
    use cellscript::{EntryWitnessArg, OptimizationPass};

    let read_inside_helper = "private fn join_views(left: WitnessBytesView<output_type, 64>, right: WitnessBytesView<output_type, 64>,
                                  left_branch: bool, offset: u64) -> u64 {
        let selected = if left_branch { left } else { right };
        witness::byte(selected, offset)
    }";
    let return_the_view = "private fn join_views(left: WitnessBytesView<output_type, 64>, right: WitnessBytesView<output_type, 64>,
                                                 left_branch: bool) -> WitnessBytesView<output_type, 64> {
        if left_branch { left } else { right }
    }";
    for right_source in ["source::group_input(0)", "source::input(1)"] {
        let compile = |declaration: &str, read: &str, diagnostics| {
            let source = format!(
                "module witness_coordinate_join;
                 {declaration}
                 public action inspect(witness left_branch: bool, witness offset: u64, witness expected: u64) {{
                     let left = witness::bounded_output_type(source::input(0), 64);
                     let right = witness::bounded_output_type({right_source}, 64);
                     {read}
                     require byte == expected;
                 }}"
            );
            let result = cellscript::compile_with_executable_surface_policy(
                &source,
                CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap_or_else(|error| panic!("{right_source}/{diagnostics}/{read}: {error}"));
            result.validate().unwrap();
            result
        };
        let execute = |result: &cellscript::CompileResult| {
            let size = cellscript_artifact_checker::parse_elf(&result.artifact_bytes, 1_000_000).unwrap().text.size;
            let mut cycles = Vec::new();
            for (left, offset, expected, exit) in [
                (true, 0, 42, 0),
                (false, 0, 91, 0),
                (true, 0, 91, CellScriptRuntimeError::AssertionFailed as i64),
                (false, 0, 42, CellScriptRuntimeError::AssertionFailed as i64),
                (false, 1, 0, CellScriptRuntimeError::BoundsCheckFailed as i64),
            ] {
                let payload = result.metadata.actions[0]
                    .entry_witness_args(&[EntryWitnessArg::Bool(left), EntryWitnessArg::U64(offset), EntryWitnessArg::U64(expected)])
                    .unwrap();
                let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
                fixture.current_type_script_input_indices = vec![1];
                fixture.witnesses = [42, 91]
                    .into_iter()
                    .map(|byte| {
                        packed::WitnessArgs::new_builder()
                            .input_type(Some(Bytes::copy_from_slice(&payload)).pack())
                            .output_type(Some(Bytes::from(vec![byte])).pack())
                            .build()
                            .as_bytes()
                    })
                    .collect();
                let result = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
                assert_eq!(result.exit_code, exit, "{right_source}: {left}/{offset}/{expected}: {result:?}");
                if exit == 0 {
                    cycles.push(result.cycles);
                }
            }
            (size, cycles)
        };
        let handwritten = compile(
            "",
            "let selected = if left_branch { left } else { right }; let byte = witness::byte(selected, offset);",
            CompilerDiagnostics::default(),
        );
        let (expected_size, expected_cycles) = execute(&handwritten);
        for (helper, read) in [
            (read_inside_helper, "let byte = join_views(left, right, left_branch, offset);"),
            (return_the_view, "let selected = join_views(left, right, left_branch); let byte = witness::byte(selected, offset);"),
        ] {
            for diagnostics in [
                CompilerDiagnostics::default(),
                CompilerDiagnostics::default().without(OptimizationPass::Inlining),
                CompilerDiagnostics::default().without(OptimizationPass::DeadCode),
                CompilerDiagnostics::without_optimizations(),
            ] {
                let abstracted = compile(helper, read, diagnostics);
                let has_call_frame = abstracted.metadata.functions.iter().any(|function| function.name == "join_views");
                assert_eq!(has_call_frame, !diagnostics.is_standard(), "{read}/{diagnostics}");
                let access = abstracted
                    .metadata
                    .runtime
                    .ckb_runtime_accesses
                    .iter()
                    .find(|access| access.operation == "witness-bounded-output_type-u8")
                    .unwrap();
                assert_eq!(access.provenance.source.resolved_source, "SourceView");
                assert_eq!(access.provenance.index.kind, "dynamic");
                let (size, cycles) = execute(&abstracted);
                if diagnostics.is_standard() {
                    println!("{right_source}/{read}: {size} bytes and {cycles:?} cycles (handwritten {expected_size} bytes and {expected_cycles:?} cycles)");
                    assert!(size <= expected_size);
                    assert!(cycles.iter().zip(&expected_cycles).all(|(actual, expected)| actual <= expected));
                }
            }
        }
    }
}

#[test]
fn structured_witness_arguments_reject_wrong_roles_extents_and_owner_conversion() {
    for ty in [
        "WitnessBytesView<u64, 64>",
        "WitnessBytesView<entry, u64>",
        "WitnessBytesView<entry, 65537>",
        "WitnessBytesView<entry, 340282366920938463463374607431768211455>",
        "WitnessBytesView<entry>",
        "WitnessBytesView<entry, 64, 1>",
        "WitnessBytesView<lock, 64>",
    ] {
        let source = format!(
            "module wrong_witness;\naction verify() -> u64 {{ \n\
             let view: {ty} = witness::bounded_entry(witness::args(0), 64);\nreturn 0;\n}}"
        );
        {
            let edition = CellScriptEdition::Edition2027;
            for target in [None, Some("riscv64-elf".into())] {
                assert!(cellscript::compile(&source, CompileOptions { edition, target, ..Default::default() }).is_err(), "{source}");
            }
        }
    }
}

#[test]
fn source_helpers_bind_every_reached_edge_and_reject_plain_numbers() {
    let source = "module selectors;
private fn read(loc: u64) -> u64 { return ckb::cell_data_u8(loc, 0); }
private fn pass(loc: u64) -> u64 { return read(loc); }
public action verify() { require pass(source::group_input(0)) == pass(source::group_output(0)); }";
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let options = CompileOptions { target: Some("riscv64-elf".into()), diagnostics, ..Default::default() };
        let result = cellscript::compile(source, options.clone()).unwrap();
        result.validate().unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.current_type_script_input_indices = vec![0];
        fixture.inputs[0].data = Bytes::from_static(&[7]);
        for byte in [7, 8] {
            fixture.outputs[0].data = Bytes::from(vec![byte]);
            let result = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(result.exit_code == 0, byte == 7);
        }
        for bad in ["1", "source::input(0) + 1"] {
            let error = cellscript::compile(&source.replace("source::group_output(0)", bad), options.clone()).unwrap_err();
            assert!(error.message.contains("source evidence") && error.span.line > 0, "{error:?}");
        }
        let forged = "module bad; action verify(witness loc: SourceView) { require ckb::cell_data_size(loc) == 1; }";
        assert!(cellscript::compile(forged, options).unwrap_err().message.contains("SourceView"));
    }
}

#[test]
fn checked_fields_distinguish_presence_length_and_malformed_neighbors() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("checked.cell"), include_str!("../examples/checked-bytes/checked.cell")).unwrap();
    let entry = root.path().join("main.cell");
    std::fs::write(
        &entry,
        r#"module inspect;
error Layout { Missing = 11, Empty = 12, Length = 13, Encoding = 14, Mismatch = 15, }
use cellscript::checked_bytes::{ByteStatus, CheckedWord, lock_at, data_word, type_args_equal};
action verify() {
    let status = lock_at(0, 2);
    require status != ByteStatus::Absent else Layout::Missing;
    require status != ByteStatus::Empty else Layout::Empty;
    require status != ByteStatus::WrongLength else Layout::Length;
    require status == ByteStatus::Ready else Layout::Encoding;
    let cell = source::group_output_view(0);
    let digest = Hash::from_bytes(b"abcdefghijklmnopqrstuvwx12345678");
    require type_args_equal(cell, digest.0, 20) else Layout::Mismatch;
    let little = match data_word(cell, 1, 4, false) { CheckedWord::Value(word) => word, _ => 0, };
    let big = match data_word(cell, 1, 4, true) { CheckedWord::Value(word) => word, _ => 0, };
    let outside = match data_word(cell, 18446744073709551615, 1, true) { CheckedWord::WrongLength => true, _ => false, };
    require little == 0x04030201 && big == 0x01020304 && outside;
}"#,
    )
    .unwrap();
    let options = CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() };
    let result = cellscript::compile_file(entry.to_str().unwrap(), options).unwrap();
    result.validate().unwrap();
    let witness = |lock: Option<Bytes>| {
        packed::WitnessArgs::new_builder().lock(lock.pack()).input_type(Some(Bytes::from_static(b"test")).pack()).build().as_bytes()
    };
    let good = witness(Some(Bytes::from_static(b"ok")));
    let mut broken = good.to_vec();
    broken[22] = 10;
    let mut reversed = good.to_vec();
    reversed[12] = 17;
    for (raw, exit) in [
        (Bytes::from_static(b"x"), 14),
        (witness(None), 11),
        (witness(Some(Bytes::new())), 12),
        (witness(Some(Bytes::from_static(b"x"))), 13),
        (broken.into(), 14),
        (reversed.into(), 14),
        (good, 0),
    ] {
        for (args, mismatch) in
            [(&b"abcdefghijklmnopqrst"[..], 0), (&b"abcdefghijklmnopqrs!"[..], 15), (&b"abcdefghijklmnopqrs"[..], 15)]
        {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::copy_from_slice(args), 1, 1);
            fixture.witnesses = vec![raw.clone()];
            fixture.outputs[0].data = Bytes::from_static(&[0, 1, 2, 3, 4]);
            let observed = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(observed.exit_code, if exit == 0 { mismatch } else { exit }, "{raw:?}: {observed:?}");
        }
    }
}
