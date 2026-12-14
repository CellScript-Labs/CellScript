//! Annotated and inferred bounded witness views retain the same owner, maximum,
//! typed wire spelling and machine behavior without IR string reparsing.
use cellscript::{CellScriptEdition, CompileOptions, CompilerDiagnostics, ExecutableSurfacePolicy};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/checked_word_reads.rs"]
mod checked_word_reads;
#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;
#[path = "support/cost_measurement.rs"]
#[allow(dead_code)]
mod cost_measurement;
#[path = "support/cost_trace.rs"]
#[allow(dead_code)]
mod cost_trace;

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
    let library_source = "module library; private const WIDTH: u64 = 64; pub const LIMIT: u64 = WIDTH;";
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
                 pub action inspect(witness left_branch: bool, witness offset: u64, witness expected: u64) {{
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
fn retained_source_coordinates_keep_one_word_across_the_register_boundary() {
    let typed = r#"module selectors;
fn weighted(first: SourceView, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, last: SourceView, h: u64) -> u64 {
    return ckb::cell_data_u8(first, a) + b + c + d + e + f + g + ckb::cell_data_u8(last, h);
}
pub action verify() {
    require weighted(source::group_input_view(0), 1, 2, 3, 4, 5, 6, 7, source::group_output_view(0), 2) == 42;
}"#;
    let branded = typed.replace("SourceView", "u64").replace("_view(", "(");
    for diagnostics in [CompilerDiagnostics::without_optimizations(), CompilerDiagnostics::default()] {
        let options = CompileOptions { target: Some("riscv64-elf".into()), diagnostics, ..Default::default() };
        let baseline = cellscript::compile(&branded, options.clone()).unwrap();
        let candidate = cellscript::compile(typed, options).unwrap();
        candidate.validate().unwrap();
        baseline.validate().unwrap();
        let arguments =
            candidate.metadata.functions.iter().flat_map(|f| &f.params).filter(|p| p.ty == "SourceView").collect::<Vec<_>>();
        if diagnostics == CompilerDiagnostics::without_optimizations() {
            assert_eq!(arguments.len(), 2);
        }
        for parameter in arguments {
            assert!(!parameter.schema_pointer_abi && !parameter.schema_length_abi);
            assert!(!parameter.cell_bound_abi && !parameter.fixed_byte_pointer_abi);
        }
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.current_type_script_input_indices = vec![0];
        fixture.inputs[0].data = Bytes::from_static(&[3, 7, 4]);
        for byte in [8, 9] {
            fixture.outputs[0].data = Bytes::from(vec![5, 6, byte]);
            let left = ckb_script_runner::execute_cellscript_script(&baseline.artifact_bytes, &fixture);
            let right = ckb_script_runner::execute_cellscript_script(&candidate.artifact_bytes, &fixture);
            assert_eq!(right.exit_code == 0, byte == 8, "{right:?}");
            assert_eq!(left.exit_code, right.exit_code);
            assert_eq!(left.cycles, right.cycles);
        }
        assert_eq!(candidate.artifact_bytes.len(), baseline.artifact_bytes.len());
    }
}

#[test]
fn unresolved_cell_sources_point_to_the_reader_or_parameter() {
    let source = "module selectors;
pub action inspect(witness index: u64) -> u64 {
    let size = ckb::cell_data_size(source::output(0));
    return size + ckb::cell_type_u8(
        SELECTOR,
        0);
}";
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let options = CompileOptions { target: Some("riscv64-elf".into()), diagnostics, ..Default::default() };
        for (selector, line) in [("42", 5), ("index + 1", 5), ("source::input(0) + 1", 5), ("index", 2)] {
            let bad = source.replace("SELECTOR", selector);
            let error = cellscript::compile(&bad, options.clone()).unwrap_err();
            assert_eq!(error.code.as_deref(), Some("E1016"), "{selector}: {error:?}");
            assert_eq!(error.span.line, line, "{selector}: {error:?}");
            if line == 5 {
                assert_eq!(&bad[error.span.start..error.span.end], selector);
            }
            assert!(error.message.contains("source::group_input(index)"), "{error:?}");
        }
        for owner in ["input", "output", "group_input", "group_output"] {
            let valid = source.replace("SELECTOR", &format!("source::{owner}(index)"));
            cellscript::compile(&valid, options.clone()).unwrap().validate().unwrap();
        }
    }
}

#[test]
fn source_helpers_bind_every_reached_edge_and_reject_plain_numbers() {
    let source = "module selectors;
private fn read(loc: u64) -> u64 { return ckb::cell_data_u8(loc, 0); }
private fn pass(loc: u64) -> u64 { return read(loc); }
pub action verify() { require pass(source::group_input(0)) == pass(source::group_output(0)); }";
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
        let forged = "module bad; pub action verify(witness loc: SourceView) { require ckb::cell_data_size(loc) == 1; }";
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
use cellscript::checked_bytes::{ByteStatus, Number, Window, Region, ByteField, lock_at, read_word, type_args_equal};
pub action verify() {
    let status = lock_at(0, 2);
    require status != ByteStatus::Absent else Layout::Missing;
    require status != ByteStatus::Empty else Layout::Empty;
    require status != ByteStatus::WrongLength else Layout::Length;
    require status == ByteStatus::Ready else Layout::Encoding;
    let cell = source::group_output_view(0);
    let digest = Hash::from_bytes(b"abcdefghijklmnopqrstuvwx12345678");
    require type_args_equal(cell, digest.0, 20) else Layout::Mismatch;
    let sub = new Window { region: Region::From(1), length: 4, };
    let little = read_word(cell, ByteField::Data, sub, 0, 4, false);
    let big = read_word(cell, ByteField::Data, sub, 0, 4, true);
    let outside = read_word(cell, ByteField::Data, sub, 18446744073709551615, 1, true);
    let le = match little.result { Number::Value(word) => word == 0x04030201, _ => false, };
    let be = match big.result { Number::Value(word) => word == 0x01020304, _ => false, };
    let bounds = match outside.result { Number::Error(reason) => reason == ByteStatus::OutOfBounds, _ => false, };
    require le && be && bounds;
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

#[test]
fn checked_windows_preserve_nested_layout_coordinates_and_wide_results() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("checked.cell"), include_str!("../examples/checked-bytes/checked.cell")).unwrap();
    let entry = root.path().join("main.cell");
    std::fs::write(
        &entry,
        r#"module windows;
error Failure { Present = 11, Absent = 12, Extent = 13, Prefix = 14, Subrange = 15,
    Big = 16, Little = 17, Wide = 18, Coordinate = 19, Length = 20, Bounds = 21, Wrong = 22, }
use cellscript::checked_bytes::{ByteStatus, Number, Window, Region, ByteField, read_word, compare, inspect, lock_present, lock_covers};
pub action verify() {
    let raw = b"abcdefghijklmnopqrstuvwx12345678";
    let group = source::group_input_view(0);
    let absolute = source::input_view(0);
    let whole = new Window { region: Region::Complete, length: 32, };
    let first = new Window { region: Region::Prefix, length: 20, };
    let short = new Window { region: Region::Complete, length: 20, };
    let sub = new Window { region: Region::From(1), length: 16, };
    require lock_present(0) else Failure::Present;
    require lock_covers(group, 3) && !lock_covers(group, 4) else Failure::Coordinate;
    require !lock_covers(group, 18446744073709551615) else Failure::Bounds;
    require lock_covers(absolute, 0) && !lock_covers(absolute, 1) else Failure::Present;
    require inspect(absolute, ByteField::TypeArgs, whole) == ByteStatus::Absent else Failure::Absent;
    require inspect(absolute, ByteField::LockArgs, whole) == ByteStatus::Empty else Failure::Absent;
    require short.region == Region::Complete else Failure::Wrong;
    let shape = compare(group, ByteField::TypeArgs, short, raw);
    require shape == ByteStatus::WrongLength else Failure::Extent;
    require inspect(group, ByteField::TypeArgs, short) == ByteStatus::WrongLength else Failure::Length;
    require compare(group, ByteField::TypeArgs, first, raw) == ByteStatus::Ready else Failure::Prefix;
    require compare(group, ByteField::TypeArgs, whole, raw) == ByteStatus::Ready else Failure::Wrong;
    let high = read_word(group, ByteField::Data, sub, 0, 16, true);
    let correct = match high.result { Number::Value(value) => value == 0x800102030405060708090a0b0c0d0eff, _ => false, };
    require correct else Failure::Big;
    let low = read_word(group, ByteField::Data, sub, 0, 16, false);
    let reversed = match low.result { Number::Value(value) => value == 0xff0e0d0c0b0a09080706050403020180, _ => false, };
    require reversed else Failure::Little;
    let full = read_word(absolute, ByteField::InputType, sub, 0, 16, true);
    let max = match full.result { Number::Value(word) => word == 0xffffffffffffffffffffffffffffffff, _ => false, };
    require max else Failure::Wide;
    let output = read_word(absolute, ByteField::OutputType, sub, 0, 2, true);
    let missing = match output.result { Number::Error(status) => status == ByteStatus::Absent, _ => false, };
    require missing else Failure::Coordinate;
    let last = read_word(group, ByteField::TypeArgs, first, 18, 2, true);
    let letters = match last.result { Number::Value(value) => value == 0x7374, _ => false, };
    require letters else Failure::Subrange;
    let outside = read_word(group, ByteField::TypeArgs, first, 19, 2, true);
    let crosses = match outside.result { Number::Error(status) => status == ByteStatus::OutOfBounds, _ => false, };
    require crosses else Failure::Bounds;
    let invalid = read_word(group, ByteField::TypeArgs, first, 0, 17, true);
    let too_wide = match invalid.result { Number::Error(status) => status == ByteStatus::WrongLength, _ => false, };
    require too_wide else Failure::Length;
    let huge = new Window { region: Region::From(18446744073709551615), length: 1, };
    require inspect(group, ByteField::Data, huge) == ByteStatus::OutOfBounds else Failure::Bounds;
}"#,
    )
    .unwrap();
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let options = CompileOptions { target: Some("riscv64-elf".into()), diagnostics, ..Default::default() };
        let result = cellscript::compile_file(entry.to_str().unwrap(), options).unwrap();
        result.validate().unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::from_static(b"abcdefghijklmnopqrstuvwx12345678"), 2, 1);
        fixture.current_type_script_input_indices = vec![1];
        fixture.inputs[1].data = Bytes::from_static(&[0, 128, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 255]);
        let witness = packed::WitnessArgs::new_builder()
            .lock(Some(Bytes::new()).pack())
            .input_type(Some(Bytes::from(vec![255; 17])).pack())
            .build()
            .as_bytes();
        let grouped = packed::WitnessArgs::new_builder().lock(Some(Bytes::from_static(b"abc")).pack()).build().as_bytes();
        fixture.witnesses = vec![witness.clone(), grouped];
        let run = |fixture: &ckb_script_runner::CkbVmFixture, expected| {
            let result = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, fixture);
            assert_eq!(result.exit_code, expected, "{result:?}");
        };
        run(&fixture, 0);
        let mut broken = fixture.clone();
        let mut invalid = broken.witnesses[1].to_vec();
        invalid[16] = 2;
        broken.witnesses[1] = invalid.into();
        run(&broken, 19);
        fixture.inputs[1].data = Bytes::from(vec![0; 17]);
        run(&fixture, 16);
        fixture.script_args = Bytes::from_static(b"abcdefghijklmnopqrstuvwx12345679");
        run(&fixture, 22);
        fixture.script_args = Bytes::from_static(b"abcdefghijklmnopqrst");
        run(&fixture, 13);
        let mut malformed = witness.to_vec();
        malformed[20] = 255;
        fixture.witnesses = vec![malformed.into()];
        run(&fixture, 11);
        fixture.witnesses.clear();
        run(&fixture, 11);
    }
}

#[test]
fn payload_equality_survives_repeated_calls_with_different_active_widths() {
    let source = r#"module padding;
enum Status { Missing, Invalid, }
enum Item { Missing, Error(Status), Bytes([u8; 32]), Large([u8; 288]), }
struct Record { item: Item, }
fn make(choice: u64) -> Record {
    if choice == 0 { return new Record { item: Item::Bytes(b"abcdefghijklmnopqrstuvwx12345678"), }; }
    if choice == 1 { return new Record { item: Item::Error(Status::Invalid), }; }
    return new Record { item: Item::Missing, };
}
pub action verify() {
    for i in 0..3 {
        let current = make(i);
        if i == 0 {
            require current.item == Item::Bytes(b"abcdefghijklmnopqrstuvwx12345678");
            require current.item != Item::Bytes(b"abcdefghijklmnopqrstuvwx12345679");
        }
        if i == 1 {
            require current.item == Item::Error(Status::Invalid);
            require current.item != Item::Error(Status::Missing);
            let rejected = match current.item { Item::Error(reason) => reason == Status::Invalid, _ => false, };
            require rejected;
        }
        if i == 2 {
            require current.item == Item::Missing;
            require current.item != Item::Error(Status::Missing);
        }
    }
}"#;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let options = CompileOptions { target: Some("riscv64-elf".into()), diagnostics, ..Default::default() };
        let result = cellscript::compile(source, options).unwrap();
        result.validate().unwrap();
        let fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        let observed = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
        assert_eq!(observed.exit_code, 0, "{observed:?}");
    }
}

#[test]
fn declared_lock_extent_maps_only_the_original_preflight_failures() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("checked.cell"), include_str!("../examples/checked-bytes/checked.cell")).unwrap();
    let entry = root.path().join("main.cell");
    let compile = |guard: &str| {
        let source = format!(
            r#"module envelope;
error Policy {{ Length = 43, }}
use cellscript::checked_bytes::{{lock_end_matches}};
pub action verify() {{
    let slot = source::input_view(0);
    {guard}
    let lock_bytes = witness::bounded_lock(slot, 2);
    require lock_bytes.size == 2 else Policy::Length;
    require witness::byte(lock_bytes, 0) == 97;
}}"#
        );
        std::fs::write(&entry, source).unwrap();
        let options = CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() };
        let result = cellscript::compile_file(entry.to_str().unwrap(), options).unwrap();
        result.validate().unwrap();
        result.artifact_bytes
    };
    let control =
        compile("require witness::size(slot) >= 16 else Policy::Length; require witness::u32_le(slot, 8) == 22 else Policy::Length;");
    let candidate = compile("require lock_end_matches(slot, 2) else Policy::Length;");
    let run = |elf: &[u8], witnesses: &[Bytes]| {
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = witnesses.to_owned();
        ckb_script_runner::execute_cellscript_script(elf, &fixture).exit_code
    };
    let make = |lock: &'static [u8]| packed::WitnessArgs::new_builder().lock(Some(Bytes::from_static(lock)).pack()).build().as_bytes();
    let mut bad_count = make(b"ab").to_vec();
    bad_count[16] = 4;
    for (witnesses, expected) in [
        (vec![], Some(43)),
        (vec![Bytes::from_static(b"x")], Some(43)),
        (vec![make(b"")], Some(43)),
        (vec![make(b"a")], Some(43)),
        (vec![make(b"abc")], Some(43)),
        (vec![bad_count.into()], None),
        (vec![make(b"ab")], Some(0)),
    ] {
        let exit = run(&control, &witnesses);
        assert_eq!(exit, run(&candidate, &witnesses), "{witnesses:?}");
        if let Some(expected) = expected {
            assert_eq!(exit, expected, "{witnesses:?}");
        } else {
            assert!(![0, 43].contains(&exit), "{witnesses:?} {exit}");
        }
    }
}

#[test]
fn projected_lock_flag_preserves_declared_extent_and_terminal_decoder_failures() {
    use cellscript::{ckb_abi::syscall, runtime_errors::CellScriptRuntimeError as Runtime};
    use ckb_testtool::ckb_script::ScriptGroupType;

    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("checked.cell"), include_str!("../examples/checked-bytes/checked.cell")).unwrap();
    let entry = root.path().join("main.cell");
    let compile = |projected: bool, length: i8, diagnostics| {
        let (reader, read) = if projected {
            (
                r#"
const KEY_BYTES: u64 = 1952;
const SIGNATURE_BYTES: u64 = 3309;
struct SignedWire has fixed, serializable {
    flag: u8,
    public_key: [u8; KEY_BYTES],
    signature: [u8; SIGNATURE_BYTES],
}

const SIGNED_BYTES: u64 = encoded_size::<SignedWire>();
enum FlagRead { WrongLength, Value(u64), }

fn read_flag(input: SourceView) -> FlagRead {
    if !lock_end_matches(input, SIGNED_BYTES) { return FlagRead::WrongLength; }
    let bytes = witness::bounded_lock(input, SIGNED_BYTES);
    let flag = witness::view_at::<SignedWire>(bytes, 0).flag as u64;
    return FlagRead::Value(flag);
}
"#,
                "require let FlagRead::Value(flag) = read_flag(input) else Policy::Length;",
            )
        } else {
            (
                "",
                r#"
    require witness::size(input) >= 16 else Policy::Length;
    require witness::u32_le(input, 8) == 5282 else Policy::Length;
    let bytes = witness::bounded_lock(input, 5262);
    require bytes.size == 5262 else Policy::Length;
    let flag = witness::byte(bytes, 0);
"#,
            )
        };
        let source = format!(
            r#"module signed_wire;
error Policy {{ Length = {length}, Parameter = 40, }}
use cellscript::checked_bytes::{{lock_end_matches}};
{reader}
pub action verify() {{
    let input = source::group_input_view(0);
    {read}
    require (flag & 1) == 1 else Policy::Length;
    require flag == 123 else Policy::Parameter;
}}"#
        );
        std::fs::write(&entry, source).unwrap();
        let result = cellscript::compile_path_with_executable_surface_policy(
            entry.to_str().unwrap(),
            CompileOptions {
                diagnostics,
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                ..Default::default()
            },
            None,
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        cellscript_artifact_checker::interface::inspect_bundle(
            &result.artifact_bytes,
            &serde_json::to_vec(&result.metadata).unwrap(),
            &serde_json::to_vec(result.verified_lowering_record.as_ref().unwrap()).unwrap(),
            &serde_json::to_vec(result.source_artifact_map.as_ref().unwrap()).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        result.artifact_bytes
    };

    let lock = |size, flag| {
        let mut bytes = vec![0; size];
        if size > 0 {
            bytes[0] = flag;
        }
        packed::WitnessArgs::new_builder()
            .lock(Some(Bytes::from(bytes)).pack())
            .input_type(Some(Bytes::from_static(b"following bytes")).pack())
            .build()
            .as_bytes()
    };
    let change = |at: usize, value: u32| {
        let mut row = lock(5262, 123).to_vec();
        row[at..at + 4].copy_from_slice(&value.to_le_bytes());
        Bytes::from(row)
    };
    let run = |elf: &[u8], raw: Option<Bytes>, expected: i8| {
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
        fixture.current_type_script_input_indices = vec![1];
        // An accidental absolute read at coordinate zero would always accept.
        fixture.witnesses = vec![lock(5262, 123)];
        fixture.witnesses.extend(raw);
        let (execution, trace) = ckb_script_runner::execute_cellscript_script_with_observer(
            elf,
            &fixture,
            |tx, _| tx,
            |ctx, tx, script| cost_trace::measure(ctx, tx, script, ScriptGroupType::Type, 100_000_000),
        );
        assert_eq!(execution.exit_code, i64::from(expected));
        assert_eq!(trace.status, "measured", "{:?}", trace.unavailable_reason);
        assert_eq!(trace.exit_code, Some(expected));
        assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
        let [vm] = trace.vms.as_slice() else { panic!("expected one Type VM") };
        vm.syscalls.get(&syscall::LOAD_WITNESS).copied().unwrap_or_default()
    };
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        // 43 is also the runtime exit for truncation. Changing only the policy
        // assignment distinguishes identical numeric exits from equal origins.
        for length in [43, 111] {
            let manual = compile(false, length, diagnostics);
            let projected = compile(true, length, diagnostics);
            let malformed = Runtime::WitnessMalformed.code() as i8;
            let truncated = Runtime::WitnessFieldTruncated.code() as i8;
            for (raw, expected) in [
                (None, Runtime::SyscallFailed.code() as i8),
                (Some(Bytes::new()), length),
                (Some(packed::WitnessArgs::default().as_bytes()), length),
                (Some(lock(0, 0)), length),
                (Some(lock(5261, 123)), length),
                (Some(lock(5263, 123)), length),
                (Some(change(0, 16)), malformed),
                (Some(change(4, 17)), malformed),
                (Some(change(12, 5281)), malformed),
                (Some(change(12, u32::MAX)), truncated),
                (Some(change(16, 5261)), malformed),
                (Some(lock(5262, 122)), length),
                (Some(lock(5262, 125)), 40),
                (Some(lock(5262, 123)), 0),
            ] {
                let before = run(&manual, raw.clone(), expected);
                let after = run(&projected, raw, expected);
                assert!(after <= before, "{diagnostics} {expected}: {after} vs {before}");
                if expected == 0 {
                    assert!(after < before, "repeated WitnessArgs decode: {diagnostics}");
                }
            }
        }
    }
}

#[test]
fn checked_script_extents_preserve_absence_and_validate_dynamic_widths() {
    use cellscript::runtime_errors::CellScriptRuntimeError;

    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("checked.cell"), include_str!("../examples/checked-bytes/checked.cell")).unwrap();
    let entry = root.path().join("main.cell");
    std::fs::write(
        &entry,
        r#"module inspect;
error Layout { Absent = 11, Empty = 12, Length = 13, Mismatch = 14, }
use cellscript::checked_bytes::{ByteStatus, type_args, type_args_equal, present_type_args_equal, script_args_nonempty, script_args_exact};
pub action verify() {
    let missing = source::input_view(0);
    let cell = source::group_output_view(0);
    let width = ckb::cell_data_size(cell);
    let digest = Hash::from_bytes(b"abcdefghijklmnopqrstuvwx12345678");
    require type_args(missing, width) == ByteStatus::Absent else Layout::Absent;
    require !type_args_equal(missing, digest.0, width) else Layout::Absent;
    require script_args_exact(53, 0) && !script_args_nonempty(53);
    require !script_args_exact(52, 18446744073709551615);
    require script_args_exact(4294967295, 4294967242);
    require !script_args_exact(4294967296, 4294967243);
    if width == 34 {
        require present_type_args_equal(missing, digest.0, 20) else Layout::Mismatch;
    }
    let total = ckb::cell_type_size(cell);
    require script_args_nonempty(total) else Layout::Empty;
    require script_args_exact(total, width) else Layout::Length;
    require present_type_args_equal(cell, digest.0, width) else Layout::Mismatch;
}"#,
    )
    .unwrap();
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let options = CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() };
        let result = cellscript::compile_file(entry.to_str().unwrap(), options).unwrap();
        result.validate().unwrap();
        let bytes = b"abcdefghijklmnopqrstuvwx12345678!";
        for (args, width, expected) in [
            (&bytes[..0], 0, 12),
            (&bytes[..1], 0, 13),
            (&bytes[..1], 1, 0),
            (&bytes[..19], 20, 13),
            (&bytes[..20], 20, 0),
            (&bytes[..21], 20, 13),
            (&bytes[1..21], 20, 14),
            (&bytes[..32], 32, 0),
            (&bytes[..33], 33, 14),
            (&bytes[..20], 34, CellScriptRuntimeError::CellLoadFailed as i64),
        ] {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::copy_from_slice(args), 1, 1);
            fixture.outputs[0].data = Bytes::from(vec![0; width]);
            let observed = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(observed.exit_code, expected, "args={args:?}, width={width}: {observed:?}");
        }
    }
}

#[test]
fn widened_wire_words_reuse_exact_readers_without_removing_other_checks() {
    use cellscript::runtime_errors::CellScriptRuntimeError;

    let source = |body: &str| {
        format!(
            r#"module packed_words;
struct Fields has fixed, serializable {{ tag: u8, half: u16, count: u32, amount: u128, }}
struct Header has fixed, serializable {{ fields: Fields, }}
pub action verify() {{
    let tape = source::input_view(0);
    let base: u64 = 1;
    {body}
}}"#
        )
    };
    let projected = source(
        "require (witness::view_at::<Header>(tape, base).fields.tag as u64) == 255;
         require (witness::view_at::<Header>(tape, base).fields.half as u64) == 65535;
         require (witness::view_at::<Header>(tape, base).fields.count as u64) == 4294967295;",
    );
    let manual = source(
        "require witness::byte(tape, base) == 255;
         require witness::byte(tape, base + 1) + witness::byte(tape, base + 2) * 256 == 65535;
         require witness::u32_le(tape, base + 3) == 4294967295;",
    );
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compile = |text: &str| {
            let program = cellscript::compile_with_executable_surface_policy(
                text,
                CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            program.validate().unwrap();
            program
        };
        let actual = compile(&projected);
        let expected = compile(&manual);
        assert_eq!(actual.artifact_bytes, expected.artifact_bytes);
        let run = |program: &cellscript::CompileResult, bytes: Vec<u8>| {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.witnesses = vec![Bytes::from(bytes)];
            ckb_script_runner::execute_cellscript_script(&program.artifact_bytes, &fixture).exit_code
        };
        assert_eq!(run(&actual, vec![255; 8]), 0);
        for n in 1..8 {
            assert_eq!(run(&actual, vec![255; n]), CellScriptRuntimeError::SyscallFailed as i64);
        }
        let wide = compile(&source("require (witness::view_at::<Header>(tape, base).fields.amount as u64) == 0;"));
        let mut row = vec![0; 24];
        assert_eq!(run(&wide, row.clone()), 0);
        row[16] = 1;
        assert_eq!(run(&wide, row), CellScriptRuntimeError::NumericOrDiscriminantInvalid as i64);
        let narrow = compile(&source("require ((witness::view_at::<Header>(tape, base).fields.count as u8) as u64) == 255;"));
        assert_eq!(run(&narrow, vec![255; 8]), CellScriptRuntimeError::NumericOrDiscriminantInvalid as i64);
    }
}

#[test]
fn imported_type_prefix_matches_a_fixed_extent_reader() {
    use ckb_testtool::ckb_script::ScriptGroupType;

    // Keep the reference independent of the library's encoded size calculation.
    let control = r#"module cellscript::checked_bytes;
pub fn present_type_args_prefix32(cell: SourceView, expected: [u8; 32]) -> bool {
    let total = ckb::cell_type_size(cell);
    if total < 85 { return false; }
    if total == 85 {
        return Hash::from_bytes(ckb::cell_type_args32(cell)) == Hash::from_bytes(expected);
    }
    for i in 0..32 {
        if ckb::cell_type_u8(cell, 53 + i) != expected[i] as u64 { return false; }
    }
    return true;
}"#;
    let compile = |library: &str| {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("checked.cell"), library).unwrap();
        let entry = root.path().join("main.cell");
        std::fs::write(
            &entry,
            r#"module prefix;
error Layout { Prefix = 11, }
use cellscript::checked_bytes::{present_type_args_prefix32};
pub action verify() {
    let id = Hash::from_bytes(b"abcdefghijklmnopqrstuvwx12345678");
    require present_type_args_prefix32(source::group_output_view(0), id.0) else Layout::Prefix;
}"#,
        )
        .unwrap();
        let result = cellscript::compile_path_with_executable_surface_policy(
            entry.to_str().unwrap(),
            CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() },
            None,
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        result.artifact_bytes
    };
    let manual = compile(control);
    let checked = compile(include_str!("../examples/checked-bytes/checked.cell"));
    for (width, mismatch, expected) in [(31, false, 11), (32, false, 0), (32, true, 11), (33, false, 0), (33, true, 11)] {
        let mut id = b"abcdefghijklmnopqrstuvwx12345678".to_vec();
        id.resize(width, 0xa5);
        if mismatch {
            id[31] ^= 1;
        }
        let fixture = ckb_script_runner::build_simple_fixture(Bytes::from(id), 1, 1);
        let measure = |elf: &[u8]| {
            let (execution, trace) = ckb_script_runner::execute_cellscript_script_with_observer(
                elf,
                &fixture,
                |tx, _| tx,
                |ctx, tx, script| cost_trace::measure(ctx, tx, script, ScriptGroupType::Type, 10_000_000),
            );
            assert_eq!(execution.exit_code, i64::from(expected));
            assert_eq!(trace.status, "measured", "{:?}", trace.unavailable_reason);
            assert_eq!(trace.exit_code, Some(expected));
            assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
            let [vm] = trace.vms.as_slice() else { panic!("expected one Type VM") };
            (trace.authoritative_cycles.unwrap(), vm.instructions.values().sum::<u64>(), vm.observed_stack_bytes, vm.syscalls.clone())
        };
        let base = measure(&manual);
        let actual = measure(&checked);
        println!("type prefix {width} mismatch={mismatch} checked {actual:?} control {base:?}");
        assert!(actual.0 <= base.0 && actual.1 <= base.1 && actual.2 <= base.2);
        assert_eq!(actual.3, base.3);
    }
    assert!(checked.len() <= manual.len());
}

#[test]
fn known_type_prefix_and_exact_extent_keep_distinct_suffix_rules() {
    use cellscript::runtime_errors::CellScriptRuntimeError;

    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("checked.cell"), include_str!("../examples/checked-bytes/checked.cell")).unwrap();
    let entry = root.path().join("main.cell");
    std::fs::write(
        &entry,
        r#"module prefix;
error Layout { Prefix = 11, Exact = 12, }
use cellscript::checked_bytes::{present_type_args_prefix32, present_type_args_equal};
fn matches(cell: SourceView, expected: [u8; 32]) -> bool {
    return present_type_args_prefix32(cell, expected);
}
pub action verify() {
    let cell = source::group_output_view(0);
    let mode = ckb::cell_data_size(cell);
    let id = Hash::from_bytes(b"abcdefghijklmnopqrstuvwx12345678");
    if mode == 2 {
        require matches(source::input_view(0), id.0) else Layout::Prefix;
    }
    require matches(cell, id.0) else Layout::Prefix;
    if mode == 1 {
        require present_type_args_equal(cell, id.0, 32) else Layout::Exact;
    }
}"#,
    )
    .unwrap();
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = cellscript::compile_path_with_executable_surface_policy(
            entry.to_str().unwrap(),
            CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            None,
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        let run = |args: Vec<u8>, mode: usize| {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::from(args), 1, 1);
            fixture.outputs[0].data = Bytes::from(vec![0; mode]);
            ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture).exit_code
        };
        let id = b"abcdefghijklmnopqrstuvwx12345678";
        assert_eq!(run(id.to_vec(), 2), CellScriptRuntimeError::CellLoadFailed as i64);
        for n in [0, 20, 31, 32, 33, 37, 203, 204, 4096] {
            let mut bytes = id.to_vec();
            bytes.resize(n, 0xaa);
            assert_eq!(run(bytes.clone(), 0), if n >= 32 { 0 } else { 11 });
            assert_eq!(
                run(bytes.clone(), 1),
                match n {
                    0..32 => 11,
                    32 => 0,
                    _ => 12,
                }
            );
            if n >= 32 {
                for i in [0, 31] {
                    bytes[i] ^= 1;
                    assert_eq!(run(bytes.clone(), 0), 11);
                    bytes[i] ^= 1;
                }
            }
        }
    }
}

#[test]
fn type_argument_comparisons_keep_group_and_absolute_coordinates_distinct() {
    use ckb_testtool::{
        builtin::ALWAYS_SUCCESS,
        ckb_types::core::{ScriptHashType, TransactionBuilder},
        context::Context,
    };

    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("checked.cell"), include_str!("../examples/checked-bytes/checked.cell")).unwrap();
    let entry = root.path().join("main.cell");
    std::fs::write(
        &entry,
        r#"module inspect;
use cellscript::checked_bytes::{same_present_type_args, present_type_args_out_point, present_type_args_match_input, script_args_exact};
fn current(slot: SourceView) -> bool {
    return ckb::cell_type_hash(slot) == ckb::current_script_hash()
        && ckb::cell_lock_hash(slot) == ckb::cell_lock_hash(source::input(0));
}
pub action verify() -> u64 {
    let own = source::group_output_view(0);
    let first = source::output_view(0);
    if !current(own) || current(first) { return 10; }
    if !same_present_type_args(first, own) { return 11; }
    if !script_args_exact(ckb::cell_type_size(own), 36) {
        // There is no input 1. Even binding its hash before the length
        // guard would turn this ordinary mismatch into a runtime failure.
        if present_type_args_match_input(own, 1) { return 13; }
    }
    if ckb::cell_type_args_empty(own) { return 0; }
    let input = source::input(0);
    let hash = ckb::input_out_point_tx_hash(input);
    let matched = present_type_args_match_input(own, 0);
    if matched != present_type_args_out_point(own, hash.0, ckb::input_out_point_index(input)) { return 14; }
    if !matched { return 12; }
    return 0;
}"#,
    )
    .unwrap();
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let options = CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() };
        let result = cellscript::compile_file(entry.to_str().unwrap(), options).unwrap();
        result.validate().unwrap();
        let mut context = Context::new_with_deterministic_rng();
        let code = context.deploy_cell(Bytes::copy_from_slice(&result.artifact_bytes));
        let success = context.deploy_cell(ALWAYS_SUCCESS.clone());
        let lock = context.build_script(&success, Bytes::new()).unwrap();
        let cell = packed::CellOutput::new_builder().capacity(100_000_000_000u64).lock(lock).build();
        let point = packed::OutPoint::new([0x37; 32].pack(), 0x8765_4321);
        context.create_cell_with_out_point(point.clone(), cell.clone(), Bytes::new());
        let mut run = |first: Bytes, own: Bytes, expected: i8| {
            let other = context.build_script(&success, first).unwrap();
            let script = context.build_script_with_hash_type(&code, ScriptHashType::Data2, own).unwrap();
            let tx = TransactionBuilder::default()
                .input(packed::CellInput::new_builder().previous_output(point.clone()).build())
                .outputs([other, script].map(|ty| cell.clone().as_builder().type_(Some(ty).pack()).build()))
                .outputs_data([Bytes::new().pack(), Bytes::new().pack()])
                .build();
            let tx = context.complete_tx(tx);
            let verified = context.verify_tx(&tx, 10_000_000);
            if expected == 0 {
                verified.unwrap();
            } else {
                let err = format!("{:?}", verified.unwrap_err());
                assert!(err.contains(&format!("error code {expected}")) || err.contains(&format!("error code: {expected}")), "{err}");
            }
        };
        let packed = point.as_bytes();
        run(Bytes::new(), Bytes::new(), 0);
        run(packed.clone(), packed.clone(), 0);
        for offset in [0, 31, 32, 33, 34, 35] {
            let mut changed = packed.to_vec();
            changed[offset] ^= 1;
            let changed = Bytes::from(changed);
            run(changed.clone(), packed.clone(), 11);
            run(changed.clone(), changed, 12);
        }
        for width in [1, 35, 37] {
            let mut changed = packed.to_vec();
            changed.resize(width, 0);
            let changed = Bytes::from(changed);
            run(packed.clone(), changed.clone(), 11);
            run(changed.clone(), changed, 12);
        }
    }
}

fn compile_exact32(body: &str, diagnostics: CompilerDiagnostics) -> cellscript::CompileResult {
    let source = format!(
        r#"module exact;
error Field {{ Absent = 111, Empty = 112, Length = 113, Encoding = 114, Value = 115, }}
error FundsError {{ NoArgs = 19, TotalSizeNotMatch = 13, }}
use cellscript::checked_bytes::{{ByteField, ByteStatus, FixedBytes32, read_exact32, read_lock_args32}};
pub action verify() {{
    {body}
}}"#
    );
    compile_checked_bytes(&source, diagnostics)
}

fn compile_checked_bytes(source: &str, diagnostics: CompilerDiagnostics) -> cellscript::CompileResult {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("checked.cell"), include_str!("../examples/checked-bytes/checked.cell")).unwrap();
    let entry = root.path().join("main.cell");
    std::fs::write(&entry, source).unwrap();
    let result = cellscript::compile_path_with_executable_surface_policy(
        entry.to_str().unwrap(),
        CompileOptions { diagnostics, target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
        None,
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    result.validate().unwrap();
    cellscript_artifact_checker::interface::inspect_bundle(
        &result.artifact_bytes,
        &serde_json::to_vec(&result.metadata).unwrap(),
        &serde_json::to_vec(result.verified_lowering_record.as_ref().unwrap()).unwrap(),
        &serde_json::to_vec(result.source_artifact_map.as_ref().unwrap()).unwrap(),
        &cellscript_artifact_checker::CheckerBudgets::default(),
    )
    .unwrap();
    result
}

#[test]
fn checked_exact32_returns_only_complete_values_and_preserves_first_failure() {
    let payload = Bytes::from_static(b"abcdefghijklmnopqrstuvwx12345678");
    let witness = |value: Option<Bytes>| {
        packed::WitnessArgs::new_builder()
            .lock(value.pack())
            .input_type(Some(payload.clone()).pack())
            .output_type(Some(payload.clone()).pack())
            .build()
            .as_bytes()
    };
    let mut malformed = witness(None).to_vec();
    malformed[16] = 31; // malformed input_type takes priority over absent lock
    let mut changed = payload.to_vec();
    changed[31] ^= 1;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = compile_exact32(
            r#"
            let absolute = source::input_view(0);
            let group = source::group_input_view(0);
            let expected = b"abcdefghijklmnopqrstuvwx12345678";
            let item = read_exact32(group, ByteField::Lock);
            require item.result != FixedBytes32::Error(ByteStatus::Absent) else Field::Absent;
            require item.result != FixedBytes32::Error(ByteStatus::Empty) else Field::Empty;
            require item.result != FixedBytes32::Error(ByteStatus::WrongLength) else Field::Length;
            require let FixedBytes32::Value(bytes) = item.result else Field::Encoding;
            require bytes == expected else Field::Value;
            let a = read_exact32(group, ByteField::InputType);
            let b = read_exact32(group, ByteField::OutputType);
            let c = read_exact32(absolute, ByteField::RawWitness);
            let d = read_exact32(group, ByteField::Data);
            let e = read_exact32(group, ByteField::TypeArgs);
            let missing = read_exact32(absolute, ByteField::TypeArgs);
            require a.result == FixedBytes32::Value(expected);
            require b.result == FixedBytes32::Value(expected);
            require c.result == FixedBytes32::Value(expected);
            require d.result == FixedBytes32::Value(expected);
            require e.result == FixedBytes32::Value(expected);
            require missing.result == FixedBytes32::Error(ByteStatus::Absent);
        "#,
            diagnostics,
        );
        let mut fixture = ckb_script_runner::build_simple_fixture(payload.clone(), 2, 1);
        fixture.current_type_script_input_indices = vec![1];
        fixture.inputs[1].data = payload.clone();
        for (raw, expected) in [
            (witness(None), 111),
            (witness(Some(Bytes::new())), 112),
            (witness(Some(payload.slice(..31))), 113),
            (witness(Some(Bytes::from(vec![1; 33]))), 113),
            (Bytes::from(malformed.clone()), 114),
            (witness(Some(Bytes::from(changed.clone()))), 115),
            (witness(Some(payload.clone())), 0),
        ] {
            fixture.witnesses = vec![payload.clone(), raw];
            let observed = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(observed.exit_code, expected, "{diagnostics}: {observed:?}");
        }
    }
}

// A different owner, byte offset, tag order and error pair from the
// Lock Script reader. The first two predicates overlap on short input.
const GUARDED_WITNESS: &str = r#"module guarded;
error Decode { Header = 101, Width = 102, Payload = 103, }
enum Status { WrongWidth, NoHeader, }
enum Packet { Content([u8; 32]), Failed(Status), }

fn decode(slot: SourceView) -> Packet {
    let total = witness::size(slot);
    if total < 2 { return Packet::Failed(Status::NoHeader); }
    if total != 34 { return Packet::Failed(Status::WrongWidth); }
    return Packet::Content(witness::bytes32(slot, 2));
}

pub action verify() {
    let field = decode(source::input_view(1));
    require field != Packet::Failed(Status::NoHeader) else Decode::Header;
    require let Packet::Content(raw) = field else Decode::Width;
    require raw == b"abcdefghijklmnopqrstuvwx12345678" else Decode::Payload;
}"#;

const DIRECT_WITNESS: &str = r#"module guarded;
error Decode { Header = 101, Width = 102, Payload = 103, }
pub action verify() {
    let slot = source::input_view(1);
    let total = witness::size(slot);
    require total >= 2 else Decode::Header;
    require total == 34 else Decode::Width;
    let raw = witness::bytes32(slot, 2);
    require raw == b"abcdefghijklmnopqrstuvwx12345678" else Decode::Payload;
}"#;

fn packet_exit(result: &cellscript::CompileResult, raw: &[u8]) -> i64 {
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
    fixture.witnesses = vec![Bytes::new(), Bytes::copy_from_slice(raw)];
    ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture).exit_code
}

fn packs_result(result: &cellscript::CompileResult) -> bool {
    result
        .verified_lowering_record
        .as_ref()
        .unwrap()
        .typed_semantics
        .entries
        .iter()
        .flat_map(|entry| &entry.blocks)
        .flat_map(|block| &block.operations)
        .any(|op| op.opcode == "enum-construct")
}

#[test]
fn ordered_result_guards_preserve_the_direct_elf_and_terminal_read_failure() {
    let input = b"XXabcdefghijklmnopqrstuvwx12345678";
    let direct = compile_checked_bytes(DIRECT_WITNESS, CompilerDiagnostics::default());
    let mut last_changed = *input;
    last_changed[33] ^= 1;
    let truncated = |source: &str| source.replace("bytes32(slot, 2)", "bytes32(slot, 3)");
    let reference = compile_checked_bytes(&truncated(DIRECT_WITNESS), CompilerDiagnostics::default());
    let terminal = packet_exit(&reference, input);
    assert!(!matches!(terminal, 0 | 101..=103));
    for diagnostics in [
        CompilerDiagnostics::default(),
        CompilerDiagnostics::default().without(cellscript::OptimizationPass::BranchFusion),
        CompilerDiagnostics::without_optimizations(),
    ] {
        let result = compile_checked_bytes(GUARDED_WITNESS, diagnostics);
        assert_eq!(packs_result(&result), !diagnostics.is_standard(), "{diagnostics}");
        if diagnostics.is_standard() {
            assert_eq!(result.artifact_bytes, direct.artifact_bytes);
        }
        for (raw, expected) in
            [(&input[..1], 101), (&input[..33], 102), (&[1; 35][..], 102), (&input[..], 0), (&last_changed[..], 103)]
        {
            assert_eq!(packet_exit(&result, raw), expected, "{diagnostics}");
        }
        let failed = compile_checked_bytes(&truncated(GUARDED_WITNESS), diagnostics);
        assert_eq!(packet_exit(&failed, input), terminal, "{diagnostics}");
        assert_eq!(packet_exit(&failed, &input[..1]), 101);
        assert_eq!(packet_exit(&failed, &input[..33]), 102);
    }
}

#[test]
fn result_guards_keep_independent_uses_and_distinct_failure_mappings() {
    let same = GUARDED_WITNESS.replace("return Packet::Failed(Status::WrongWidth)", "return Packet::Failed(Status::NoHeader)");
    let reversed = GUARDED_WITNESS.replace("field != Packet::Failed(Status::NoHeader)", "field != Packet::Failed(Status::WrongWidth)");
    let reused = GUARDED_WITNESS.replace("require raw ==", "require field == Packet::Content(raw); require raw ==");
    let input = b"XXabcdefghijklmnopqrstuvwx12345678";
    for (source, short, wrong) in [(same, 101, 101), (reversed, 102, 101), (reused, 101, 102)] {
        let result = compile_checked_bytes(&source, CompilerDiagnostics::default());
        assert!(packs_result(&result));
        assert_eq!(packet_exit(&result, &input[..1]), short);
        assert_eq!(packet_exit(&result, &input[..33]), wrong);
        assert_eq!(packet_exit(&result, input), 0);
    }
}

#[test]
fn exact_lock_args_keep_the_two_perun_guards_and_full_payload() {
    use ckb_testtool::{
        builtin::ALWAYS_SUCCESS,
        ckb_types::core::{ScriptHashType, TransactionBuilder},
        context::Context,
    };
    let bytes = b"abcdefghijklmnopqrstuvwx12345678!";
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let manual = compile_exact32(
            r#"
            let cell = source::input_view(0);
            let size = ckb::cell_lock_size(cell);
            require size > 53 else FundsError::NoArgs;
            require size == 85 else FundsError::TotalSizeNotMatch;
            let raw = ckb::cell_lock_args32(cell);
            require raw == b"abcdefghijklmnopqrstuvwx12345678" else Field::Value;
        "#,
            diagnostics,
        );
        let typed = compile_exact32(
            r#"
            let field = read_exact32(source::input_view(0), ByteField::LockArgs);
            require field.result != FixedBytes32::Error(ByteStatus::Empty) else FundsError::NoArgs;
            require let FixedBytes32::Value(raw) = field.result else FundsError::TotalSizeNotMatch;
            require raw == b"abcdefghijklmnopqrstuvwx12345678" else Field::Value;
        "#,
            diagnostics,
        );
        let lock = compile_exact32(
            r#"
            let field = read_lock_args32(source::input_view(0));
            require field.result != FixedBytes32::Error(ByteStatus::Empty) else FundsError::NoArgs;
            require let FixedBytes32::Value(raw) = field.result else FundsError::TotalSizeNotMatch;
            require raw == b"abcdefghijklmnopqrstuvwx12345678" else Field::Value;
        "#,
            diagnostics,
        );
        for (args, expected) in [(&bytes[..0], 19), (&bytes[..31], 13), (&bytes[..32], 0), (&bytes[1..], 115), (&bytes[..], 13)] {
            let mut control = None;
            for (reader, result) in [("manual", &manual), ("typed", &typed), ("lock", &lock)] {
                let mut context = Context::new_with_deterministic_rng();
                let code = context.deploy_cell(Bytes::copy_from_slice(&result.artifact_bytes));
                let success = context.deploy_cell(ALWAYS_SUCCESS.clone());
                let lock = context.build_script(&success, Bytes::copy_from_slice(args)).unwrap();
                let script = context.build_script_with_hash_type(&code, ScriptHashType::Data2, Bytes::new()).unwrap();
                let cell = packed::CellOutput::new_builder().capacity(100_000_000_000u64).lock(lock).build();
                let point = context.create_cell(cell.clone(), Bytes::new());
                let tx = TransactionBuilder::default()
                    .input(packed::CellInput::new_builder().previous_output(point).build())
                    .output(cell.as_builder().type_(Some(script.clone()).pack()).build())
                    .output_data(Bytes::new().pack())
                    .build();
                let tx = context.complete_tx(tx);
                let trace = cost_trace::measure(&context, &tx, &script, ckb_testtool::ckb_script::ScriptGroupType::Type, 10_000_000);
                assert_eq!(trace.status, "measured", "{:?}", trace.unavailable_reason);
                assert_eq!(trace.exit_code, Some(expected));
                assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
                let [vm] = trace.vms.as_slice() else { panic!("unexpected extra VMs") };
                let expected_calls = control.get_or_insert_with(|| vm.syscalls.clone());
                assert_eq!(vm.syscalls, *expected_calls, "{reader} {diagnostics}");
                eprintln!(
                    "lock args {reader} {diagnostics} width {} exit {expected} cycles {} instructions {} syscalls {} ELF {} stack {}",
                    args.len(),
                    trace.authoritative_cycles.unwrap(),
                    vm.instructions.values().sum::<u64>(),
                    vm.syscalls.values().sum::<u64>(),
                    result.artifact_bytes.len(),
                    vm.observed_stack_bytes,
                );
            }
        }
    }
}
