//! Behavioral and checked-call coverage for typed helper inlining.

use super::*;

fn assert_calls(result: &CompileResult, target: &str, count: usize) {
    let entries = &result.verified_lowering_record.as_ref().unwrap().typed_semantics.entries;
    let actual = entries
        .iter()
        .flat_map(|entry| &entry.blocks)
        .flat_map(|block| &block.operations)
        .filter_map(|op| op.call.as_ref())
        .filter(|call| call.target == target)
        .count();
    assert_eq!(actual, count, "{} calls to {target}", result.ast.name);
    assert_eq!(entries.iter().any(|entry| entry.name == target), count > 0, "{} retains {target}", result.ast.name);
}

fn check_pair(case: &Case<'_>, target: &str, standard_calls: usize, ordinary_calls: usize, verify_cost: bool) {
    let plain = measure(case, false, CompilerDiagnostics::default());
    for (diagnostics, calls) in [
        (CompilerDiagnostics::default(), standard_calls),
        (CompilerDiagnostics::default().without(OptimizationPass::Inlining), ordinary_calls),
        (CompilerDiagnostics::default().without(OptimizationPass::DeadCode), ordinary_calls),
        (CompilerDiagnostics::without_optimizations(), ordinary_calls),
    ] {
        let result = compile_case(case, true, diagnostics);
        assert_calls(&result, target, calls);
        let observed = observe(&result, &case.inputs, &format!("{} ({diagnostics})", case.name));
        assert_eq!(observed.exit_codes, plain.exit_codes, "{} ({diagnostics})", case.name);
        if verify_cost && diagnostics.is_standard() {
            assert!(observed.text_bytes <= plain.text_bytes, "{}: .text grew", case.name);
            assert!(observed.success_cycles.iter().zip(&plain.success_cycles).all(|(a, b)| a <= b), "{}: cycles grew", case.name);
        }
    }
}

#[test]
fn every_checked_wide_operator_matches_rust_and_handwritten_cellscript() {
    type Operation = fn(u128, u128) -> Option<u128>;
    let operations: [(&str, &str, Operation, i64); 5] = [
        ("add", "+", u128::checked_add, OVERFLOW),
        ("subtract", "-", u128::checked_sub, OVERFLOW),
        ("multiply", "*", u128::checked_mul, OVERFLOW),
        ("divide", "/", u128::checked_div, DIVISION),
        ("remainder", "%", u128::checked_rem, DIVISION),
    ];
    let limb = 1u128 << 64;
    let pairs = [
        (0, 0),
        (0, 7),
        (7, 0),
        (17, 3),
        (3, 17),
        (limb - 1, 1),
        (limb, 1),
        (limb - 1, limb - 1),
        (limb, limb),
        (limb + 23, (1 << 125) + 7),
        (u128::MAX, 1),
        (u128::MAX, 2),
        (u128::MAX, 1 << 127),
        (u128::MAX, u128::MAX),
    ];
    let input = |left, right, expected, exit_code| Input {
        arguments: vec![Arg::U128(left), Arg::U128(right), Arg::U128(expected)],
        exit_code,
    };
    for (name, op, rust_checked, failure_code) in operations {
        let mut inputs = Vec::new();
        for (left, right) in pairs {
            if let Some(expected) = rust_checked(left, right) {
                inputs.push(input(left, right, expected, 0));
                inputs.push(input(left, right, expected ^ 1, ASSERTION));
            } else {
                inputs.push(input(left, right, 0, failure_code));
            }
        }
        let case = Case {
            name: &format!("wide_{name}"),
            declarations: "",
            parameters: "witness left: u128, witness right: u128, witness expected: u128",
            helper: &format!("private fn calculate(a: u128, b: u128) -> u128 {{ a {op} b }}"),
            inline: &format!("let result = left {op} right; require result == expected;"),
            abstraction: "let result = calculate(a: left, b: right); require result == expected;",
            inputs,
        };
        check_pair(&case, "calculate", 0, 1, true);

        let discard = Case {
            inline: &format!("let _ = left {op} right;"),
            abstraction: "let _ = calculate(left, right);",
            inputs: pairs
                .into_iter()
                .map(|(left, right)| input(left, right, 0, if rust_checked(left, right).is_some() { 0 } else { failure_code }))
                .collect(),
            ..case
        };
        check_pair(&discard, "calculate", 0, 1, true);
    }
}

#[test]
fn forwarding_preserves_nested_argument_order_and_short_circuit() {
    let ordered = Case {
        name: "nested_argument_order",
        declarations: "",
        parameters: "witness value: u64, witness changed: u64, witness replace: bool",
        helper: "private fn select_middle(a: u64, b: u64, c: u64) -> u64 { let _ = a; let _ = c; return b; }",
        inline: "let mut x = value;
                 x = if replace { changed } else { value };
                 let saved = x;
                 x = 42;
                 let expected = if replace { changed } else { value };
                 require saved == expected;
                 require x == 42;",
        abstraction: "let mut x = value;
                      let saved = select_middle(a: { x = if replace { changed } else { value }; x }, b: x, c: { x = 42; x });
                      let expected = if replace { changed } else { value };
                      require saved == expected;
                      require x == 42;",
        inputs: [false, true]
            .into_iter()
            .map(|replace| Input { arguments: vec![Arg::U64(7), Arg::U64(17), Arg::Bool(replace)], exit_code: 0 })
            .collect(),
    };
    check_pair(&ordered, "select_middle", 0, 1, false);

    let short_circuit = Case {
        name: "conditional_argument_trap",
        declarations: "",
        parameters: "witness skip: bool, witness value: u64, witness divisor: u64, witness expected: u64",
        helper: "private fn take(a: u64, b: u64) -> u64 { let _ = b; return a; }",
        inline: "if !skip { let _ = 42 / divisor; require value == expected; }",
        abstraction: "let ok = skip || take(value, 42 / divisor) == expected; require ok;",
        inputs: [(true, 0, 18, 0), (false, 0, 17, DIVISION), (false, 2, 17, 0), (false, 2, 18, ASSERTION)]
            .into_iter()
            .map(|(skip, divisor, expected, exit_code)| Input {
                arguments: vec![Arg::Bool(skip), Arg::U64(17), Arg::U64(divisor), Arg::U64(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&short_circuit, "take", 0, 1, false);
}

#[test]
fn mutable_binary_operands_inside_and_outside_calls_use_the_original_value() {
    let scalar = Case {
        name: "nested_scalar_snapshot",
        declarations: "",
        parameters: "witness value: u64, witness changed: u64, witness expected: u64",
        helper: "private fn keep(value: u64) -> u64 { let saved = value; return saved; }",
        inline: "let mut x = value; let old = x; x = changed;
                 let sum = old + 1; require sum == expected; require x == changed;
                 let before = x; x = value; require before == changed; require x == value;",
        abstraction: "let mut x = value;
                      let sum = keep(value: x + { x = changed; 1 });
                      require sum == expected; require x == changed;
                      let same = x == (0 + { x = value; changed });
                      require same; require x == value;",
        inputs: [(18, 0), (66, ASSERTION)]
            .into_iter()
            .map(|(expected, exit_code)| Input { arguments: vec![Arg::U64(17), Arg::U64(65), Arg::U64(expected)], exit_code })
            .collect(),
    };
    check_pair(&scalar, "keep", 0, 1, false);

    let wide = Case {
        name: "nested_wide_snapshot",
        declarations: "",
        parameters: "witness value: u128, witness changed: u128, witness expected: u128",
        helper: "private fn keep(value: u128) -> u128 { let saved = value; return saved; }",
        inline: "let mut x = value; let old = x; x = changed;
                 let sum = old + value; require sum == expected; require x == changed;",
        abstraction: "let mut x = value;
                      let sum = keep(x + { x = changed; value });
                      require sum == expected; require x == changed;",
        inputs: [((1 << 80) - 1, 65, (1 << 81) - 2, 0), (u128::MAX, 0, u128::MAX, OVERFLOW)]
            .into_iter()
            .map(|(value, changed, expected, exit_code)| Input {
                arguments: vec![Arg::U128(value), Arg::U128(changed), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&wide, "keep", 0, 1, false);
}

#[test]
fn reusable_wide_helper_keeps_both_calls() {
    let case = Case {
        name: "shared_wide_helper",
        declarations: "",
        parameters: "witness left: u128, witness middle: u128, witness right: u128, witness expected: u128",
        helper: "private fn sum(a: u128, b: u128) -> u128 { a + b }",
        inline: "let first = left + middle; let answer = first + right; require answer == expected;",
        abstraction: "let answer = sum(sum(left, middle), right); require answer == expected;",
        inputs: [
            (1 << 80, 2, 3, (1 << 80) + 5, 0),
            (1 << 80, 2, 3, (1 << 80) + 2, ASSERTION),
            (u128::MAX, 1, 0, 0, OVERFLOW),
            (u128::MAX - 1, 1, 1, 0, OVERFLOW),
        ]
        .into_iter()
        .map(|(left, middle, right, expected, exit_code)| Input {
            arguments: vec![Arg::U128(left), Arg::U128(middle), Arg::U128(right), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "sum", 2, 2, false);
}

#[test]
fn ineligible_helpers_keep_calls_and_observable_checks() {
    for (name, helper) in [
        ("public_helper", "public fn keep(x: u64) -> u64 { let saved = x; return saved; }"),
        ("package_helper", "public(package) fn keep(x: u64) -> u64 { let saved = x; return saved; }"),
        ("mutable_parameter", "private fn keep(mut x: u64) -> u64 { let saved = x; return saved; }"),
        ("branched_body", "private fn keep(x: u64) -> u64 { if x == 0 { let saved = x; return saved; } return x; }"),
    ] {
        let case = Case {
            name,
            declarations: "",
            parameters: "witness value: u64, witness expected: u64",
            helper,
            inline: "require value == expected;",
            abstraction: "require keep(value) == expected;",
            inputs: scalar_inputs(),
        };
        check_pair(&case, "keep", 1, 1, false);
    }

    let guard = Case {
        name: "helper_with_predicate",
        declarations: "",
        parameters: "witness value: u64, witness expected: u64",
        helper: "private fn guarded(x: u64) -> bool { let nonzero = x > 0; return nonzero; }",
        inline: "require value > 0; require value == expected;",
        abstraction: "require guarded(value); require value == expected;",
        inputs: [(17, 17, 0), (17, 18, ASSERTION), (0, 0, ASSERTION)]
            .into_iter()
            .map(|(value, expected, exit_code)| Input { arguments: vec![Arg::U64(value), Arg::U64(expected)], exit_code })
            .collect(),
    };
    check_pair(&guard, "guarded", 1, 1, false);

    let observation = Case {
        name: "helper_with_context_read",
        declarations: "",
        parameters: "witness value: u64, witness expected_count: u64",
        helper: "private fn guarded(count: u64) -> bool { let actual = witness::count(); return actual == count; }",
        inline: "require witness::count() == expected_count; require value == 17;",
        abstraction: "require guarded(expected_count); require value == 17;",
        inputs: [(17, 1, 0), (17, 0, ASSERTION)]
            .into_iter()
            .map(|(value, count, exit_code)| Input { arguments: vec![Arg::U64(value), Arg::U64(count)], exit_code })
            .collect(),
    };
    check_pair(&observation, "guarded", 1, 1, false);

    let mutable_record = Case {
        name: "mutable_record_fallback",
        declarations: "private struct Pair<T: fixed_value> { left: T, right: T, }",
        parameters: "witness value: u64, witness changed: u64",
        helper: "private fn keep(x: Pair<u64>) -> Pair<u64> { let saved = x; return saved; }",
        inline: "let mut pair = new Pair<u64> { left: 1, right: value, }; let saved = pair;
                 pair.right = changed; require saved.right == value; require pair.right == changed;",
        abstraction: "let mut pair = new Pair<u64> { left: 1, right: value, }; let saved = keep(pair);
                      pair.right = changed; require saved.right == value; require pair.right == changed;",
        inputs: vec![Input { arguments: vec![Arg::U64(17), Arg::U64(65)], exit_code: 0 }],
    };
    check_pair(&mutable_record, "keep", 1, 1, false);
}

#[test]
fn borrowed_and_non_admitted_fixed_values_keep_their_existing_call_transport() {
    let borrowed = Case {
        name: "borrowed_argument",
        declarations: "struct Value { number: u64, }",
        parameters: "witness value: u64, witness expected: u64",
        helper: "private fn keep(record: &Value, marker: u64) -> u64 { let _ = marker; return record.number; }",
        inline: "let record = new Value { number: value, }; require record.number == expected;",
        abstraction: "let record = new Value { number: value, }; require keep(&record, 0) == expected;",
        inputs: scalar_inputs(),
    };
    check_pair(&borrowed, "keep", 1, 1, false);

    let other_record = Case {
        name: "record_with_boolean_field",
        declarations: "private struct Flag<T: fixed_value> { value: T, }",
        parameters: "witness value: bool, witness expected: bool",
        helper: "private fn keep(record: Flag<bool>) -> Flag<bool> { let saved = record; return saved; }",
        inline: "let flag = new Flag<bool> { value: value, }; require flag.value == expected;",
        abstraction: "let flag = keep(new Flag<bool> { value: value, }); require flag.value == expected;",
        inputs: [(false, false, 0), (true, true, 0), (true, false, ASSERTION)]
            .into_iter()
            .map(|(value, expected, exit_code)| Input { arguments: vec![Arg::Bool(value), Arg::Bool(expected)], exit_code })
            .collect(),
    };
    check_pair(&other_record, "keep", 1, 1, false);
}

#[test]
fn fixed_record_specialization_forwards_narrow_and_wide_fields_through_branches() {
    let case = Case {
        name: "mixed_fixed_record",
        declarations: "private struct Value<T: fixed_value> { payload: T, marker: u64, }",
        parameters: "witness wide: u128, witness marker: u64, witness first: bool, witness expected: u128",
        helper: "private fn forward<T: fixed_value>(value: T) -> T { let saved = value; return saved; }",
        inline: "let value = if first { new Value<u128> { payload: wide, marker: marker, } }
                           else { new Value<u128> { payload: 0, marker: marker, } };
                 require value.payload == expected; require value.marker == marker;",
        abstraction: "let value = if first { forward::<Value<u128>>(new Value<u128> { payload: wide, marker: marker, }) }
                                else { forward::<Value<u128>>(new Value<u128> { payload: 0, marker: marker, }) };
                      require value.payload == expected; require value.marker == marker;",
        inputs: [(true, u128::MAX, 0), (false, 0, 0), (true, 0, ASSERTION), (false, u128::MAX, ASSERTION)]
            .into_iter()
            .map(|(first, expected, exit_code)| Input {
                arguments: vec![Arg::U128(u128::MAX), Arg::U64(u64::MAX), Arg::Bool(first), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    let standard = CompilerDiagnostics::default();
    let handwritten = measure(&case, false, standard);
    for (diagnostics, calls) in [(standard, 0), (standard.without(OptimizationPass::Inlining), 2)] {
        let result = compile_case(&case, true, diagnostics);
        let (name, _) = result.ast.specializations.iter().find(|(_, origin)| origin.template.name == "forward").unwrap();
        assert_calls(&result, name, calls);
        let run = observe(&result, &case.inputs, case.name);
        assert_eq!(run.exit_codes, handwritten.exit_codes);
        if diagnostics.is_standard() {
            assert_eq!(run.elf_hash, handwritten.elf_hash);
        }
    }
}

#[test]
fn optimization_cannot_erase_source_errors_in_unused_helpers() {
    let source = "module invalid_source;
                  private fn unused(value: u64) -> u64 { let wrong: bool = value; return value; }
                  action verify() {}";
    let error = |diagnostics| {
        compile_with_executable_surface_policy(
            source,
            CompileOptions { target: Some("riscv64-elf".into()), diagnostics, ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap_err()
    };
    let standard = error(CompilerDiagnostics::default());
    let ordinary = error(CompilerDiagnostics::without_optimizations());
    assert_eq!(standard.code, ordinary.code);
    assert_eq!(standard.message, ordinary.message);
    assert!(standard.message.contains("type mismatch"), "{standard}");
}

#[test]
fn package_resolution_keeps_imported_calls_distinct_from_private_helpers() {
    let package = tempfile::tempdir().unwrap();
    let root = package.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        "[package]\nname = \"inline_modules\"\nversion = \"0.1.0\"\nedition = \"2027\"\ncellscript_version = \">=0.33.0-alpha.2\"\nentry = \"src/main.cell\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/library.cell"),
        "module library;
         public fn keep(a: u128, b: u64) -> u128 { let _ = b; return a; }
         public fn identity<T: fixed_value>(value: T) -> T { let saved = value; return saved; }",
    )
    .unwrap();
    std::fs::write(
        root.join("src/main.cell"),
        "module caller;
         use library::keep as imported;
         private fn keep(a: u128) -> u128 { let saved = a; return saved; }
         action verify(witness original: u128, witness changed: u128, witness expected: u128) {
             let local = caller::keep(a: original);
             let mut x = original;
             let remote = imported(x, { x = changed; 0 });
             let generic = library::identity::<u128>(remote);
             require local == expected;
             require generic == expected;
             require x == changed;
         }",
    )
    .unwrap();
    let lock = std::process::Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).args(["lock", "--json"]).output().unwrap();
    assert!(lock.status.success(), "{}", String::from_utf8_lossy(&lock.stdout));
    let path = camino::Utf8Path::from_path(root).unwrap();
    let result = cellscript::compile_path_with_executable_surface_policy(
        path,
        CompileOptions { target: Some("riscv64-elf".into()), source_contracts: true, ..Default::default() },
        None,
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    result.validate().unwrap();
    assert_calls(&result, "keep", 0);
    let callables = &result.verified_lowering_record.as_ref().unwrap().typed_semantics.entries;
    let owner = format!("__cellscript.ext.{}.", hex::encode("library"));
    assert_calls(&result, &format!("{owner}keep"), 1);
    let generic = callables.iter().find(|entry| entry.name.starts_with(&format!("{owner}identity"))).unwrap();
    assert_calls(&result, &generic.name, 1);
    let inputs = [
        Input { arguments: vec![Arg::U128(1 << 80), Arg::U128(65), Arg::U128(1 << 80)], exit_code: 0 },
        Input { arguments: vec![Arg::U128(1 << 80), Arg::U128(65), Arg::U128(65)], exit_code: ASSERTION },
    ];
    observe(&result, &inputs, "package imports");
}
