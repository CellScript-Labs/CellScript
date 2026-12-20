//! Behavioral and checked-call coverage for typed helper inlining.

use std::fmt::Write;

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
        if diagnostics.is_standard() {
            println!(
                "{} {} bytes {:?} cycles (handwritten {} bytes {:?} cycles)",
                case.name, observed.text_bytes, observed.success_cycles, plain.text_bytes, plain.success_cycles
            );
        }
        if verify_cost && diagnostics.is_standard() {
            assert!(
                observed.text_bytes <= plain.text_bytes,
                "{}: .text grew from {} to {}",
                case.name,
                plain.text_bytes,
                observed.text_bytes
            );
            assert!(
                observed.success_cycles.iter().zip(&plain.success_cycles).all(|(a, b)| a <= b),
                "{}: cycles grew from {:?} to {:?}",
                case.name,
                plain.success_cycles,
                observed.success_cycles
            );
        }
    }
}

#[test]
fn settlement_abstractions_generate_handwritten_elf() {
    let case = Case {
        name: "settlement_arithmetic",
        declarations: "private struct Settlement<T: fixed_value> { debit: T, remaining: T, }",
        parameters: "witness balance: u128, witness amount: u128, witness fee: u128,
                     witness minimum_remaining: u128, witness expected_debit: u128",
        helper: "private fn total(amount: u128, fee: u128) -> u128 { amount + fee }
                 private fn remainder(balance: u128, debit: u128) -> u128 { balance - debit }
                 private fn retain<T: fixed_value>(value: T) -> T { value }",
        inline: "let debit = amount + fee;
                 let settlement = new Settlement<u128> { debit: debit, remaining: balance - debit, };
                 require settlement.debit == expected_debit;
                 require settlement.remaining >= minimum_remaining;",
        abstraction: "let debit = total(amount: amount, fee: fee);
                      let settlement = retain::<Settlement<u128>>(new Settlement<u128> {
                          debit: debit, remaining: remainder(balance: balance, debit: debit),
                      });
                      require settlement.debit == expected_debit;
                      require settlement.remaining >= minimum_remaining;",
        inputs: [
            (100, 89, 1, 10, 90, 0),
            (100, 89, 1, 11, 90, ASSERTION),
            (100, 89, 1, 10, 89, ASSERTION),
            (1 << 80, (1 << 80) - 2, 1, 1, (1 << 80) - 1, 0),
            (89, 89, 1, 0, 90, OVERFLOW),
            (u128::MAX, u128::MAX, 1, 0, 0, OVERFLOW),
        ]
        .into_iter()
        .map(|(balance, amount, fee, minimum_remaining, expected_debit, exit_code)| Input {
            arguments: vec![
                Arg::U128(balance),
                Arg::U128(amount),
                Arg::U128(fee),
                Arg::U128(minimum_remaining),
                Arg::U128(expected_debit),
            ],
            exit_code,
        })
        .collect(),
    };
    let standard = CompilerDiagnostics::default();
    let abstracted = compile_case(&case, true, standard);
    let (specialization, _) = abstracted.ast.specializations.iter().find(|(_, origin)| origin.template.name == "retain").unwrap();
    for helper in ["total", "remainder", specialization] {
        assert_calls(&abstracted, helper, 0);
    }
    let direct = compile_case(&case, false, standard);
    assert!(abstracted.artifact_bytes == direct.artifact_bytes, "settlement ELF differs from the hand-written version");
    let direct = observe(&direct, &case.inputs, "hand-written settlement");
    let abstracted = observe(&abstracted, &case.inputs, "abstracted settlement");
    assert_eq!(abstracted.exit_codes, direct.exit_codes);
    assert_eq!(abstracted.success_cycles, direct.success_cycles);
    println!("{}", serde_json::json!({ "case": case.name, "inline": direct, "abstraction": abstracted }));
}

#[test]
fn checked_helper_chains_compile_like_handwritten_arithmetic() {
    let case = Case {
        name: "checked_helper_chain",
        declarations: "",
        parameters: "witness balance: u128, witness amount: u128, witness fee: u128, witness expected: u128",
        helper: "private fn charge(amount: u128, fee: u128) -> u128 { amount + fee }
                 private fn remaining(balance: u128, amount: u128, fee: u128) -> u128 {
                     let debit = charge(amount, fee);
                     balance - debit
                 }",
        inline: "let debit = amount + fee; let answer = balance - debit; require answer == expected;",
        abstraction: "let answer = remaining(balance: balance, amount: amount, fee: fee); require answer == expected;",
        inputs: [
            (100, 43, 7, 50, 0),
            (100, 43, 7, 51, ASSERTION),
            ((1 << 80) + 1, 1 << 80, 0, 1, 0),
            (43, 43, 1, 0, OVERFLOW),
            (u128::MAX, u128::MAX, 1, 0, OVERFLOW),
        ]
        .into_iter()
        .map(|(balance, amount, fee, expected, exit_code)| Input {
            arguments: vec![Arg::U128(balance), Arg::U128(amount), Arg::U128(fee), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "remaining", 0, 1, true);
    let lowered = compile_case(&case, true, CompilerDiagnostics::default());
    assert_calls(&lowered, "charge", 0);
}

#[test]
fn fixed_tuple_helpers_compile_like_handwritten_projections() {
    let case = Case {
        name: "fixed_tuple_abstraction",
        declarations: "",
        parameters: "witness value: u64, witness expected: u64",
        helper: "private fn select(pair: (u64, u64)) -> u64 { let (_, right) = pair; return right; }",
        inline: "let pair = (9, value); let (_, right) = pair; require right == expected;",
        abstraction: "require select((9, value)) == expected;",
        inputs: scalar_inputs(),
    };
    check_pair(&case, "select", 0, 1, true);
}

#[test]
fn fixed_array_and_enum_helpers_compile_like_handwritten_values() {
    let array = Case {
        name: "fixed_array_abstraction",
        declarations: "",
        parameters: "witness value: u64, witness expected: u64",
        helper: "private fn select(values: [u64; 2]) -> u64 { values[1] }",
        inline: "let values: [u64; 2] = [9, value]; require values[1] == expected;",
        abstraction: "require select([9, value]) == expected;",
        inputs: scalar_inputs(),
    };
    check_pair(&array, "select", 0, 1, true);

    let tagged = Case {
        name: "tagged_value_abstraction",
        declarations: "private enum Value { None, Number(u64), }",
        parameters: "witness value: u64, witness expected: u64",
        helper: "private fn wrap(value: u64) -> Value { Value::Number(value) }",
        inline: "let wrapped = Value::Number(value);
                 let observed = match wrapped { Value::Number(number) => number, Value::None => 0, };
                 require observed == expected;",
        abstraction: "let wrapped = wrap(value);
                      let observed = match wrapped { Value::Number(number) => number, Value::None => 0, };
                      require observed == expected;",
        inputs: scalar_inputs(),
    };
    check_pair(&tagged, "wrap", 0, 1, true);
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
fn checked_wide_literal_preserves_all_bits_of_both_limbs() {
    const DEBIT: u128 = 0xfedcba9876543210_89abcdef76543210;
    let accepted = u128::MAX - DEBIT;
    let case = Case {
        name: "checked_wide_literal",
        declarations: "",
        parameters: "witness value: u128, witness expected: u128",
        helper: "private fn debit(value: u128) -> u128 { value - 0xfedcba987654321089abcdef76543210 }",
        inline: "let result = value - 0xfedcba987654321089abcdef76543210; require result == expected;",
        abstraction: "require debit(value: value) == expected;",
        inputs: [(u128::MAX, accepted, 0), (DEBIT, 0, 0), (u128::MAX, accepted ^ (1 << 64), ASSERTION), (DEBIT - 1, 0, OVERFLOW)]
            .into_iter()
            .map(|(value, expected, exit_code)| Input { arguments: vec![Arg::U128(value), Arg::U128(expected)], exit_code })
            .collect(),
    };
    check_pair(&case, "debit", 0, 1, true);
}

#[test]
fn lexical_collection_borrows_keep_the_same_cost_as_direct_reads() {
    let case = Case {
        name: "lexical_collection_borrow",
        declarations: "collections Work { limits { bytes: 2048, allocations: 16 }, values: Vec<u64> { items: 8 }, }",
        parameters: "witness value: u64, witness index: u64, witness expected: u64",
        helper: "private fn read(view: &Work, index: u64) -> u64 {
                     borrow view as outer { borrow outer as inner { return inner.values[index]; } }
                 }",
        inline: "let mut work = Work::new(); work.values.push(value);
                 borrow work as outer { borrow outer as inner { require inner.values[index] == expected; } }
                 work.values.push(9); work.drop();",
        abstraction: "let mut work = Work::new(); work.values.push(value);
                      require read(&work, index) == expected;
                      work.values.push(9); work.drop();",
        inputs: [
            (7, 0, 7, 0),
            (u64::MAX, 0, u64::MAX, 0),
            (7, 0, 8, ASSERTION),
            (7, 1, 7, CellScriptRuntimeError::CollectionBoundsInvalid as i64),
        ]
        .into_iter()
        .map(|(value, index, expected, exit_code)| Input {
            arguments: vec![Arg::U64(value), Arg::U64(index), Arg::U64(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "read", 0, 1, true);
    let result = compile_case(&case, true, CompilerDiagnostics::default());
    let record = &result.verified_lowering_record.as_ref().unwrap().typed_semantics;
    let entry = record.entries.iter().find(|entry| entry.name == "verify").unwrap();
    assert_eq!(entry.borrows.len(), 2);
    assert!(entry.borrows.iter().all(|region| region.root == "work" && region.end_operation.is_some()));

    let shadowed_owner = Case {
        name: "lexical_collection_borrow_shadowed",
        inline: "if value == 7 { let mut work = Work::new(); work.values.push(42); work.drop(); }
                 let mut work = Work::new(); work.values.push(value);
                 borrow work as outer { borrow outer as inner { require inner.values[index] == expected; } }
                 work.drop();",
        abstraction: "if value == 7 { let mut work = Work::new(); work.values.push(42); work.drop(); }
                      let mut work = Work::new(); work.values.push(value);
                      require read(&work, index) == expected;
                      work.drop();",
        ..case
    };
    check_pair(&shadowed_owner, "read", 0, 1, true);
}

#[test]
fn conditional_collection_reads_match_direct_control_flow() {
    let case = Case {
        name: "conditional_collection_read",
        declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u64> { items: 4 }, }",
        parameters: "witness add_value: bool, witness expected: u64",
        helper: "private fn first(owner: &Work) -> u64 {
                     if owner.values.is_empty() { return 0; }
                     return owner.values[0];
                 }",
        inline: "let mut work = Work::new(); if add_value { work.values.push(7); }
                 let first: u64 = if work.values.is_empty() { 0 } else { work.values[0] };
                 work.drop(); require first == expected;",
        abstraction: "let mut work = Work::new(); if add_value { work.values.push(7); }
                      let actual = first(&work);
                      work.drop(); require actual == expected;",
        inputs: [(true, 7, 0), (false, 0, 0), (true, 0, ASSERTION), (false, 7, ASSERTION)]
            .into_iter()
            .map(|(add, result, exit_code)| Input { arguments: vec![Arg::Bool(add), Arg::U64(result)], exit_code })
            .collect(),
    };
    check_pair(&case, "first", 0, 1, true);

    let borrowed = Case {
        name: "conditional_lexical_collection_read",
        helper: "private fn first(owner: &Work) -> u64 {
                     borrow owner as outer { borrow outer as view {
                         if view.values.is_empty() { return 0; }
                         return view.values[0];
                     } }
                 }",
        ..case
    };
    check_pair(&borrowed, "first", 0, 1, true);
    let result = compile_case(&borrowed, true, CompilerDiagnostics::default());
    let record = &result.verified_lowering_record.as_ref().unwrap().typed_semantics;
    let entry = record.entries.iter().find(|entry| entry.name == "verify").unwrap();
    assert_eq!(entry.borrows.len(), 2);
    let end = entry.borrows[0].end_block.unwrap();
    assert!(entry.borrows.iter().all(|loan| loan.end_block == Some(end) && loan.end_operation == Some(0)));

    let relayed = Case {
        name: "conditional_collection_read_from_caller_loan",
        helper: "private fn first(owner: &Work) -> u64 { borrow owner as middle { return read(middle); } }
                 private fn read(owner: &Work) -> u64 { borrow owner as inner {
                     if inner.values.is_empty() { return 0; }
                     return inner.values[0];
                 } }",
        inline: "let mut work = Work::new(); if add_value { work.values.push(7); }
                 borrow work as view {
                     let actual: u64 = if view.values.is_empty() { 0 } else { view.values[0] };
                     require actual == expected;
                 }
                 work.drop();",
        abstraction: "let mut work = Work::new(); if add_value { work.values.push(7); }
                      borrow work as view { require first(view) == expected; }
                      work.drop();",
        ..borrowed
    };
    check_pair(&relayed, "first", 0, 1, true);
    let result = compile_case(&relayed, true, CompilerDiagnostics::default());
    assert_calls(&result, "read", 0);
    let record = &result.verified_lowering_record.as_ref().unwrap().typed_semantics;
    let entry = record.entries.iter().find(|entry| entry.name == "verify").unwrap();
    assert_eq!(entry.borrows.len(), 3);
    assert!(entry.borrows.iter().all(|loan| loan.root == "work"));
}

#[test]
fn inlined_loan_ends_on_early_return_and_lexical_fallthrough() {
    let case = Case {
        name: "collection_loan_return_and_fallthrough",
        declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u64> { items: 4 }, }",
        parameters: "witness fill: bool, witness early: bool, witness expected: u64",
        helper: "private fn select(owner: &Work, early: bool) -> u64 {
                     borrow owner as view {
                         if early { return view.values.len(); }
                         let _ = view.values[0];
                     }
                     borrow owner as view { return view.values[1]; }
                 }",
        inline: "let mut work = Work::new(); if fill { work.values.push(7); work.values.push(11); }
                 let selected: u64 = if early { work.values.len() } else { let _ = work.values[0]; work.values[1] };
                 work.values.push(13); work.drop(); require selected == expected;",
        abstraction: "let mut work = Work::new(); if fill { work.values.push(7); work.values.push(11); }
                      let selected = select(&work, early);
                      work.values.push(13); work.drop(); require selected == expected;",
        inputs: [
            (false, true, 0, 0),
            (true, true, 2, 0),
            (true, false, 11, 0),
            (true, false, 7, ASSERTION),
            (false, false, 0, CellScriptRuntimeError::CollectionBoundsInvalid as i64),
        ]
        .into_iter()
        .map(|(fill, early, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(fill), Arg::Bool(early), Arg::U64(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "select", 0, 1, true);
}

#[test]
fn empty_inlined_collection_loan_does_not_protect_the_next_operation() {
    let case = Case {
        name: "empty_collection_loan",
        declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u64> { items: 4 }, }",
        parameters: "witness expected: u64",
        helper: "private fn number(owner: &Work) -> u64 { borrow owner as view {} return 7; }",
        inline: "let mut work = Work::new(); require 7 == expected; work.values.push(7); work.drop();",
        abstraction: "let mut work = Work::new(); require number(&work) == expected;
                      work.values.push(7); work.drop();",
        inputs: [(7, 0), (1, ASSERTION)]
            .into_iter()
            .map(|(expected, exit_code)| Input { arguments: vec![Arg::U64(expected)], exit_code })
            .collect(),
    };
    check_pair(&case, "number", 0, 1, true);
}

#[test]
fn private_collection_arena_helpers_match_direct_storage() {
    let case = Case {
        name: "private_collection_arena",
        declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u64> { items: 4 }, }",
        parameters: "witness value: u64, witness index: u64, witness expected: u64",
        helper: "private fn observed(value: u64, index: u64) -> u64 {
                     let mut work = Work::new(); work.values.push(value);
                     let result = work.values[index]; work.drop(); return result;
                 }",
        inline: "let mut work = Work::new(); work.values.push(value);
                 let result = work.values[index]; work.drop(); require result == expected;",
        abstraction: "require observed(value, index) == expected;",
        inputs: [
            (7, 0, 7, 0),
            (91, 0, 91, 0),
            (7, 0, 8, ASSERTION),
            (7, 1, 7, CellScriptRuntimeError::CollectionBoundsInvalid as i64),
        ]
        .into_iter()
        .map(|(value, index, expected, exit_code)| Input {
            arguments: vec![Arg::U64(value), Arg::U64(index), Arg::U64(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "observed", 0, 1, true);

    let borrowed = Case {
        name: "private_collection_arena_with_loan",
        helper: "private fn observed(value: u64, index: u64) -> u64 {
                     let mut work = Work::new(); work.values.push(value);
                     let mut result: u64 = 0;
                     borrow work as view { result = view.values[index]; }
                     work.drop(); return result;
                 }",
        inline: "let mut work = Work::new(); work.values.push(value);
                 let mut result: u64 = 0; borrow work as view { result = view.values[index]; }
                 work.drop(); require result == expected;",
        ..case
    };
    check_pair(&borrowed, "observed", 0, 1, true);
}

#[test]
fn collection_iteration_helpers_match_direct_iteration() {
    let case = Case {
        name: "collection_read_iteration",
        declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u128> { items: 4 }, }",
        parameters: "witness add_values: bool, witness left: u128, witness right: u128, witness expected: u128",
        helper: "private fn sum(owner: &Work) -> u128 {
                     let mut total: u128 = 0; for item in owner.values { total += item; }
                     return total;
                 }",
        inline: "let mut work = Work::new(); if add_values { work.values.push(left); work.values.push(right); }
                 let mut total: u128 = 0; for item in work.values { total += item; }
                 work.drop(); require total == expected;",
        abstraction: "let mut work = Work::new(); if add_values { work.values.push(left); work.values.push(right); }
                      let total = sum(&work); work.drop(); require total == expected;",
        inputs: [(true, 7, 11, 18, 0), (false, 7, 11, 0, 0), (true, 7, 11, 0, ASSERTION), (true, u128::MAX, 1, 0, OVERFLOW)]
            .into_iter()
            .map(|(add, left, right, result, exit_code)| Input {
                arguments: vec![Arg::Bool(add), Arg::U128(left), Arg::U128(right), Arg::U128(result)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&case, "sum", 0, 1, true);

    let borrowed = Case {
        name: "lexical_collection_read_iteration",
        helper: "private fn sum(owner: &Work) -> u128 { borrow owner as view {
                     let mut total: u128 = 0; for item in view.values { total += item; }
                     return total;
                 } }",
        ..case
    };
    check_pair(&borrowed, "sum", 0, 1, true);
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
    check_pair(&ordered, "select_middle", 0, 1, true);

    for (name, abstraction) in [
        ("conditional_argument_trap", "let ok = skip || take(value, 42 / divisor) == expected; require ok;"),
        ("direct_conditional_argument_trap", "require skip || take(value, 42 / divisor) == expected;"),
        (
            "forwarded_conditional_argument_trap",
            "let mut resolved = skip || take(value, 42 / divisor) == expected; let ok = resolved; require ok;",
        ),
    ] {
        let short_circuit = Case {
            name,
            declarations: "",
            parameters: "witness skip: bool, witness value: u64, witness divisor: u64, witness expected: u64",
            helper: "private fn take(a: u64, b: u64) -> u64 { let _ = b; return a; }",
            inline: "if !skip { let _ = 42 / divisor; require value == expected; }",
            abstraction,
            inputs: [(true, 0, 18, 0), (false, 0, 17, DIVISION), (false, 2, 17, 0), (false, 2, 18, ASSERTION)]
                .into_iter()
                .map(|(skip, divisor, expected, exit_code)| Input {
                    arguments: vec![Arg::Bool(skip), Arg::U64(17), Arg::U64(divisor), Arg::U64(expected)],
                    exit_code,
                })
                .collect(),
        };
        check_pair(&short_circuit, "take", 0, 1, true);
    }
}

#[test]
fn short_circuit_values_feed_conditional_branches_without_materialization() {
    let case = Case {
        name: "branch_on_short_circuit_value",
        declarations: "",
        parameters: "witness enabled: bool, witness divisor: u64, witness expected: bool",
        helper: "private fn compare(divisor: u64) -> bool { 42 / divisor > 7 }",
        inline: "if enabled { if 42 / divisor > 7 { require expected; } else { require !expected; } }
                 else { require !expected; }",
        abstraction: "let above = enabled && compare(divisor);
                      if above { require expected; } else { require !expected; }",
        inputs: [
            (false, 0, false, 0),
            (false, 0, true, ASSERTION),
            (true, 0, false, DIVISION),
            (true, 2, true, 0),
            (true, 2, false, ASSERTION),
            (true, 8, false, 0),
        ]
        .into_iter()
        .map(|(enabled, divisor, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(enabled), Arg::U64(divisor), Arg::Bool(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "compare", 0, 1, true);
}

#[test]
fn nested_boolean_tail_returns_share_the_final_result_slot() {
    let case = Case {
        name: "nested_boolean_tail",
        declarations: "fn direct(enabled: bool, divisor: u64) -> bool {
                           if !enabled { return false; }
                           if divisor == 1 { return true; }
                           return 42 / divisor > 7;
                       }",
        parameters: "witness enabled: bool, witness divisor: u64, witness expected: bool",
        helper: "fn compare(divisor: u64) -> bool {
                     if divisor == 1 { return true; }
                     return 42 / divisor > 7;
                 }
                 fn guarded(enabled: bool, divisor: u64) -> bool {
                     if !enabled { return false; }
                     return compare(divisor);
                 }",
        inline: "require direct(enabled, divisor) == expected;",
        abstraction: "require guarded(enabled, divisor) == expected;",
        inputs: [
            (false, 0, false, 0),
            (false, 0, true, ASSERTION),
            (true, 0, false, DIVISION),
            (true, 1, true, 0),
            (true, 2, true, 0),
            (true, 2, false, ASSERTION),
            (true, 6, false, 0),
        ]
        .into_iter()
        .map(|(enabled, divisor, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(enabled), Arg::U64(divisor), Arg::Bool(expected)],
            exit_code,
        })
        .collect(),
    };
    let direct = compile_case(&case, false, CompilerDiagnostics::default());
    let nested = compile_case(&case, true, CompilerDiagnostics::default());
    assert!(nested.artifact_bytes == direct.artifact_bytes, "nested return allocated extra storage or code");
    check_pair(&case, "compare", 0, 1, true);
}

#[test]
fn chained_short_circuit_bindings_share_one_checked_decision_graph() {
    let case = Case {
        name: "chained_short_circuit_bindings",
        declarations: "",
        parameters: "witness skip: bool, witness divisor: u64, witness allowed: bool",
        helper: "private fn compare(divisor: u64) -> bool { 42 / divisor > 7 }",
        inline: "if !skip { require 42 / divisor > 7; } require allowed;",
        abstraction: "let above = skip || compare(divisor); let accepted = above && allowed; require accepted;",
        inputs: [
            (true, 0, true, 0),
            (true, 0, false, ASSERTION),
            (false, 0, false, DIVISION),
            (false, 2, true, 0),
            (false, 2, false, ASSERTION),
            (false, 8, true, ASSERTION),
        ]
        .into_iter()
        .map(|(skip, divisor, allowed, exit_code)| Input {
            arguments: vec![Arg::Bool(skip), Arg::U64(divisor), Arg::Bool(allowed)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "compare", 0, 1, true);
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
    check_pair(&scalar, "keep", 0, 1, true);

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
    check_pair(&wide, "keep", 0, 1, true);
}

#[test]
fn reusable_wide_helper_erases_both_calls() {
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
    check_pair(&case, "sum", 0, 2, true);
}

#[test]
fn repeated_checked_wide_calls_fuse_without_expanding_the_kernel() {
    const STEPS: u128 = 24;
    let addition_inputs =
        [(0, STEPS, 0), (u128::MAX - STEPS, u128::MAX, 0), (0, STEPS - 1, ASSERTION), (u128::MAX - STEPS + 1, 0, OVERFLOW)];
    for (name, sign, helper, leading_argument, inputs) in [
        ("shared_checked_additions", "+", "private fn adjust(value: u128) -> u128 { value + 1 }", "", addition_inputs),
        (
            "shared_checked_additions_with_literal_arguments",
            "+",
            "private fn adjust(amount: u128, value: u128) -> u128 { amount + value }",
            "1, ",
            addition_inputs,
        ),
        (
            "shared_checked_subtractions",
            "-",
            "private fn adjust(value: u128) -> u128 { value - 1 }",
            "",
            [(STEPS, 0, 0), (u128::MAX, u128::MAX - STEPS, 0), (STEPS, 1, ASSERTION), (STEPS - 1, 0, OVERFLOW)],
        ),
    ] {
        let body = |step: &dyn Fn(&str) -> String| {
            let mut source = String::new();
            let mut previous = "value".to_string();
            for index in 0..STEPS {
                let local = format!("n{index}");
                writeln!(source, "let {local} = {};", step(&previous)).unwrap();
                previous = local;
            }
            writeln!(source, "require {previous} == expected;").unwrap();
            source
        };
        let inline = body(&|value| format!("{value} {sign} 1"));
        let abstraction = body(&|value| format!("adjust({leading_argument}{value})"));
        let case = Case {
            name,
            declarations: "",
            parameters: "witness value: u128, witness expected: u128",
            helper,
            inline: &inline,
            abstraction: &abstraction,
            inputs: inputs
                .into_iter()
                .map(|(value, expected, exit_code)| Input { arguments: vec![Arg::U128(value), Arg::U128(expected)], exit_code })
                .collect(),
        };
        check_pair(&case, "adjust", 0, STEPS as usize, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        let typed = &compiled.verified_lowering_record.as_ref().unwrap().typed_semantics;
        let adjustments = typed
            .entries
            .iter()
            .flat_map(|entry| &entry.blocks)
            .flat_map(|block| &block.operations)
            .filter(|op| {
                matches!(&op.detail,
                cellscript_artifact_checker::TypedSemanticOperationDetail::BinaryOperator { operator }
                    if operator == "add" || operator == "sub")
            })
            .count();
        assert_eq!(adjustments, 1, "{name}");
    }
}

#[test]
fn repeated_checked_adjustments_by_one_dynamic_amount_match_handwritten_arithmetic() {
    const STEPS: u128 = 24;
    let amount = (1 << 80) + 3;
    let total = amount * STEPS;
    for (name, sign, helper, inputs) in [
        (
            "shared_dynamic_checked_additions",
            "+",
            "private fn adjust(amount: u128, value: u128) -> u128 { amount + value }",
            [
                (5, amount, total + 5, 0),
                (u128::MAX - total, amount, u128::MAX, 0),
                (u128::MAX, 0, u128::MAX, 0),
                (5, amount, total + 4, ASSERTION),
                (u128::MAX - total + 1, amount, 0, OVERFLOW),
                (0, u128::MAX / STEPS + 1, 0, OVERFLOW),
            ],
        ),
        (
            "shared_dynamic_checked_subtractions",
            "-",
            "private fn adjust(value: u128, amount: u128) -> u128 { value - amount }",
            [
                (total + 5, amount, 5, 0),
                (total, amount, 0, 0),
                (u128::MAX, 0, u128::MAX, 0),
                (total + 5, amount, 4, ASSERTION),
                (total - 1, amount, 0, OVERFLOW),
                (u128::MAX, u128::MAX / STEPS + 1, 0, OVERFLOW),
            ],
        ),
    ] {
        let body = |step: &dyn Fn(&str) -> String| {
            let mut source = "let mut start: u128 = value; let mut delta: u128 = amount;\n".to_string();
            let mut previous = "start".to_string();
            for index in 0..STEPS {
                let local = format!("n{index}");
                writeln!(source, "let {local} = {};", step(&previous)).unwrap();
                previous = local;
            }
            writeln!(source, "require {previous} == expected;").unwrap();
            source
        };
        let inline = body(&|value| format!("{value} {sign} delta"));
        let abstraction =
            body(&|value| if sign == "+" { format!("adjust(delta, {value})") } else { format!("adjust({value}, delta)") });
        let case = Case {
            name,
            declarations: "",
            parameters: "witness value: u128, witness amount: u128, witness expected: u128",
            helper,
            inline: &inline,
            abstraction: &abstraction,
            inputs: inputs
                .into_iter()
                .map(|(value, amount, expected, exit_code)| Input {
                    arguments: vec![Arg::U128(value), Arg::U128(amount), Arg::U128(expected)],
                    exit_code,
                })
                .collect(),
        };
        check_pair(&case, "adjust", 0, STEPS as usize, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        assert!(compiled.artifact_bytes == compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes, "{name}");
        let typed = &compiled.verified_lowering_record.as_ref().unwrap().typed_semantics;
        let operators = typed
            .entries
            .iter()
            .flat_map(|entry| &entry.blocks)
            .flat_map(|block| &block.operations)
            .filter_map(|op| match &op.detail {
                cellscript_artifact_checker::TypedSemanticOperationDetail::BinaryOperator { operator } => Some(operator.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(operators, ["mul", if sign == "+" { "add" } else { "sub" }, "eq"], "{name}");
    }
}

#[test]
fn repeated_checked_adjustments_with_multiple_amounts_match_handwritten_arithmetic() {
    const STEPS: usize = 24;
    let wide = (1 << 90) + 3;
    let larger = (1 << 91) + 5;
    let add_total = 12 * wide + 12 * larger;
    let sub_total = 12 * wide + 6 * larger + 6;
    for (name, sign, pattern, operations, inputs) in [
        (
            "balanced_dynamic_adjustments",
            "+",
            &["first", "second"][..],
            &["add", "mul", "add", "eq"][..],
            [
                (17, wide, larger, false),
                (u128::MAX - add_total, wide, larger, false),
                (17, wide, larger, true),
                (u128::MAX - add_total + 1, wide, larger, false),
                (0, u128::MAX, 1, false),
                (0, u128::MAX / 12 + 1, 0, false),
            ],
        ),
        (
            "uneven_dynamic_adjustments_with_literal",
            "-",
            &["first", "second", "first", "1"][..],
            &["mul", "mul", "add", "add", "sub", "eq"][..],
            [
                (u128::MAX, wide, larger, false),
                (sub_total, wide, larger, false),
                (sub_total + 17, wide, larger, true),
                (sub_total - 1, wide, larger, false),
                (u128::MAX, u128::MAX / 12, u128::MAX / 6, false),
                (u128::MAX, u128::MAX / 12 + 1, 0, false),
            ],
        ),
    ] {
        let helper = if sign == "+" {
            "private fn adjust(amount: u128, value: u128) -> u128 { amount + value }"
        } else {
            "private fn adjust(value: u128, amount: u128) -> u128 { value - amount }"
        };
        let body = |step: &dyn Fn(&str, &str) -> String| {
            let mut source = "let mut start: u128 = value; let mut first: u128 = delta1; let mut second: u128 = delta2;\n".to_string();
            let mut previous = "start".to_string();
            for (index, amount) in pattern.iter().cycle().take(STEPS).enumerate() {
                let local = format!("n{index}");
                writeln!(source, "let {local} = {};", step(&previous, amount)).unwrap();
                previous = local;
            }
            writeln!(source, "require {previous} == expected;").unwrap();
            source
        };
        let inline = body(&|value, amount| format!("{value} {sign} {amount}"));
        let abstraction = body(&|value, amount| {
            if sign == "+" {
                format!("adjust({amount}, {value})")
            } else {
                format!("adjust({value}, {amount})")
            }
        });
        let case = Case {
            name,
            declarations: "",
            parameters: "witness value: u128, witness delta1: u128, witness delta2: u128, witness expected: u128",
            helper,
            inline: &inline,
            abstraction: &abstraction,
            inputs: inputs
                .into_iter()
                .map(|(value, first, second, wrong)| {
                    let result = pattern.iter().cycle().take(STEPS).try_fold(value, |value, amount| {
                        let amount = match *amount {
                            "first" => first,
                            "second" => second,
                            "1" => 1,
                            _ => unreachable!("unknown test amount"),
                        };
                        if sign == "+" {
                            value.checked_add(amount)
                        } else {
                            value.checked_sub(amount)
                        }
                    });
                    let (expected, exit_code) = match result {
                        Some(value) if wrong => (value ^ 1, ASSERTION),
                        Some(value) => (value, 0),
                        None => (0, OVERFLOW),
                    };
                    Input { arguments: vec![Arg::U128(value), Arg::U128(first), Arg::U128(second), Arg::U128(expected)], exit_code }
                })
                .collect(),
        };
        check_pair(&case, "adjust", 0, STEPS, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        assert!(compiled.artifact_bytes == compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes, "{name}");
        let typed = &compiled.verified_lowering_record.as_ref().unwrap().typed_semantics;
        let operators = typed
            .entries
            .iter()
            .flat_map(|entry| &entry.blocks)
            .flat_map(|block| &block.operations)
            .filter_map(|op| match &op.detail {
                cellscript_artifact_checker::TypedSemanticOperationDetail::BinaryOperator { operator } => Some(operator.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(operators, operations, "{name}");
    }
}

#[test]
fn wide_helper_calls_with_independent_owned_operands_match_handwritten_arithmetic() {
    const STEPS: usize = 24;
    let amounts = (1..=STEPS).map(|index| (1 << 87) + index as u128).collect::<Vec<_>>();
    let total = amounts.iter().sum::<u128>();
    let mut parameters = "witness value: u128, witness expected: u128".to_string();
    for index in 1..=STEPS {
        write!(parameters, ", witness d{index}: u128").unwrap();
    }
    for (name, op, helper, inputs) in [
        (
            "independent_owned_wide_addends",
            "+",
            "private fn adjust(value: u128, amount: u128) -> u128 { value + amount }",
            [
                (17, total + 17, 0),
                (u128::MAX - total, u128::MAX, 0),
                (17, total + 18, ASSERTION),
                (u128::MAX - total + 1, 0, OVERFLOW),
            ],
        ),
        (
            "independent_owned_wide_subtrahends",
            "-",
            "private fn adjust(value: u128, amount: u128) -> u128 { value - amount }",
            [(total, 0, 0), (u128::MAX, u128::MAX - total, 0), (total, 1, ASSERTION), (total - 1, 0, OVERFLOW)],
        ),
    ] {
        let body = |step: &dyn Fn(&str, usize) -> String| {
            let mut source = "let mut start: u128 = value;\n".to_string();
            for index in 1..=STEPS {
                writeln!(source, "let mut amount{index}: u128 = d{index};").unwrap();
            }
            let mut previous = "start".to_string();
            for index in 1..=STEPS {
                let local = format!("n{index}");
                writeln!(source, "let {local} = {};", step(&previous, index)).unwrap();
                previous = local;
            }
            writeln!(source, "require {previous} == expected;").unwrap();
            source
        };
        let inline = body(&|value, index| format!("{value} {op} amount{index}"));
        let abstraction = body(&|value, index| format!("adjust({value}, amount{index})"));
        let case = Case {
            name,
            declarations: "",
            parameters: &parameters,
            helper,
            inline: &inline,
            abstraction: &abstraction,
            inputs: inputs
                .into_iter()
                .map(|(value, expected, exit_code)| Input {
                    arguments: [value, expected].into_iter().chain(amounts.iter().copied()).map(Arg::U128).collect(),
                    exit_code,
                })
                .collect(),
        };
        check_pair(&case, "adjust", 0, STEPS, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        assert!(compiled.artifact_bytes == compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes, "{name}");
    }
}

#[test]
fn wide_witness_helper_calls_match_handwritten_arithmetic_and_reject_bad_payloads() {
    const STEPS: usize = 24;
    let amounts = (1..=STEPS).map(|value| (1 << 91) + value as u128).collect::<Vec<_>>();
    let total = amounts.iter().sum::<u128>();
    let body = |step: &dyn Fn(&str, usize) -> String| {
        let mut source = String::new();
        let mut previous = "value".to_string();
        for index in 1..=STEPS {
            let local = format!("n{index}");
            writeln!(source, "let {local} = {};", step(&previous, index)).unwrap();
            previous = local;
        }
        writeln!(source, "require {previous} == expected;").unwrap();
        source
    };
    let inline = body(&|value, index| format!("{value} + d{index}"));
    let abstraction = body(&|value, index| format!("adjust({value}, d{index})"));
    for (name, prefix) in [("aligned_wide_witness_arguments", None), ("unaligned_wide_witness_arguments", Some(Arg::U8(7)))] {
        let mut parameters = if prefix.is_some() { "witness padding: u8, ".to_string() } else { String::new() };
        parameters.push_str("witness value: u128, witness expected: u128");
        for index in 1..=STEPS {
            write!(parameters, ", witness d{index}: u128").unwrap();
        }
        let case = Case {
            name,
            declarations: "",
            parameters: &parameters,
            helper: "private fn adjust(value: u128, amount: u128) -> u128 { value + amount }",
            inline: &inline,
            abstraction: &abstraction,
            inputs: [(17, total + 17, 0), (u128::MAX - total, u128::MAX, 0), (17, total + 16, ASSERTION), (u128::MAX, 0, OVERFLOW)]
                .into_iter()
                .map(|(value, expected, exit_code)| Input {
                    arguments: prefix
                        .iter()
                        .cloned()
                        .chain([value, expected].into_iter().chain(amounts.iter().copied()).map(Arg::U128))
                        .collect(),
                    exit_code,
                })
                .collect(),
        };
        check_pair(&case, "adjust", 0, STEPS, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        let direct = compile_case(&case, false, CompilerDiagnostics::default());
        assert!(compiled.artifact_bytes == direct.artifact_bytes, "{name}");
        let asm = compile_with_executable_surface_policy(
            &format!("module {name};\npub action verify({parameters}) {{ {inline} }}"),
            CompileOptions { target: Some("riscv64-asm".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        let assembly = std::str::from_utf8(&asm.artifact_bytes).unwrap();
        let body = assembly.split_once("\nverify:\n").unwrap().1;
        assert!(body.contains("ld t2, 0(t5)") && body.contains("ld t3, 8(t5)"), "u128 right load in {name}");
        assert!(!body.contains("lbu t6, 0(t5)"), "{name}");
        let payload = compiled.metadata.actions[0].entry_witness_args(&case.inputs[0].arguments).unwrap();
        let mut trailing = payload.clone();
        trailing.push(0);
        let mut bad_magic = payload.clone();
        bad_magic[0] ^= 1;
        for bytes in [payload[..payload.len() - 1].to_vec(), trailing, bad_magic] {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.witnesses =
                vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(bytes)).pack()).build().as_bytes()];
            let executed = ckb_script_runner::execute_cellscript_script(&compiled.artifact_bytes, &fixture);
            assert_eq!(executed.exit_code, CellScriptRuntimeError::EntryWitnessAbiInvalid as i64, "malformed payload in {name}");
        }
    }
}

#[test]
fn indexed_wide_witness_arrays_use_the_validated_word_span() {
    let values = [(1u128 << 126) | 0x1234, (1u128 << 105) | 0x57, (1u128 << 96) | (1u128 << 62) | 0xa1];
    let bytes = values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
    let key = (1u128 << 120) | 0x42;
    let body = "let selected = values[index]; require (key ^ selected) == expected;";
    for (name, prefix, tail, displacement) in [
        ("aligned_wide_array", false, false, Some(0)),
        ("packed_wide_array_with_following_word", true, true, Some(1)),
        ("packed_wide_array_at_payload_end", true, false, None),
    ] {
        let mut params = "witness index: u64, witness key: u128, witness expected: u128, ".to_string();
        if prefix {
            params.push_str("witness padding: u8, ");
        }
        params.push_str("witness values: [u128; 3]");
        if tail {
            params.push_str(", witness following: u64");
        }
        let args = |index: u64, expected: u128| {
            let mut args = vec![Arg::U64(index), Arg::U128(key), Arg::U128(expected)];
            if prefix {
                args.push(Arg::U8(0xf7));
            }
            args.push(Arg::Bytes(bytes.clone()));
            if tail {
                args.push(Arg::U64(0xfedc_ba98_7654_3210));
            }
            args
        };
        let mut inputs = values
            .iter()
            .enumerate()
            .map(|(index, value)| Input { arguments: args(index as u64, key ^ value), exit_code: 0 })
            .collect::<Vec<_>>();
        for index in [3, u64::MAX] {
            inputs.push(Input { arguments: args(index, 0), exit_code: CellScriptRuntimeError::BoundsCheckFailed as i64 });
        }
        let case = Case { name, declarations: "", parameters: &params, helper: "", inline: body, abstraction: body, inputs };
        let elf = compile_case(&case, false, CompilerDiagnostics::default());
        observe(&elf, &case.inputs, name);
        let asm = compile_with_executable_surface_policy(
            &format!("module {name}; pub action verify({params}) {{ {body} }}"),
            CompileOptions { target: Some("riscv64-asm".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        let asm = std::str::from_utf8(&asm.artifact_bytes).unwrap().split_once("\nverify:\n").unwrap().1;
        if let Some(displacement) = displacement {
            assert!(asm.contains(&format!("ld t2, {}(t5)", -displacement)), "{name}");
            assert!(!asm.contains("lbu t6, 0(t5)"), "{name}");
        } else {
            assert!(asm.contains("ld t2, 0(t5)") && asm.contains("ld t3, 8(t5)"), "{name}");
            assert!(!asm.contains("ld t6, 15(t5)"), "no following word at the payload end");
        }
        let mut truncated = elf.metadata.actions[0].entry_witness_args(&args(0, key ^ values[0])).unwrap();
        truncated.pop();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses =
            vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(truncated)).pack()).build().as_bytes()];
        let executed = ckb_script_runner::execute_cellscript_script(&elf.artifact_bytes, &fixture);
        assert_eq!(executed.exit_code, CellScriptRuntimeError::EntryWitnessAbiInvalid as i64, "{name}");
    }
}

#[test]
fn wide_witness_multiplication_helpers_match_independent_checked_products() {
    const STEPS: usize = 24;
    let factors = (1..=STEPS as u128).collect::<Vec<_>>();
    let product = factors.iter().product::<u128>();
    let mut parameters = "witness value: u128, witness expected: u128".to_string();
    let mut inline = String::new();
    let mut abstraction = String::new();
    let mut value = "value".to_string();
    for index in 1..=STEPS {
        write!(parameters, ", witness factor{index}: u128").unwrap();
        let next = format!("n{index}");
        writeln!(inline, "let {next} = {value} * factor{index};").unwrap();
        writeln!(abstraction, "let {next} = product({value}, factor{index});").unwrap();
        value = next;
    }
    writeln!(inline, "require {value} == expected;").unwrap();
    writeln!(abstraction, "require {value} == expected;").unwrap();
    let case = Case {
        name: "independent_witness_wide_products",
        declarations: "",
        parameters: &parameters,
        helper: "private fn product(value: u128, factor: u128) -> u128 { value * factor }",
        inline: &inline,
        abstraction: &abstraction,
        inputs: [(17, product * 17, 0), (0, 0, 0), (17, product * 17 + 1, ASSERTION), (u128::MAX, 0, OVERFLOW)]
            .into_iter()
            .map(|(value, expected, exit_code)| Input {
                arguments: [value, expected].into_iter().chain(factors.iter().copied()).map(Arg::U128).collect(),
                exit_code,
            })
            .collect(),
    };
    check_pair(&case, "product", 0, STEPS, true);
    let compiled = compile_case(&case, true, CompilerDiagnostics::default());
    assert!(compiled.artifact_bytes == compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes);
}

#[test]
fn shared_wide_division_and_remainder_preserve_checked_witness_calls() {
    const STEPS: usize = 24;
    for (name, op, prefix, checked) in [
        ("independent_witness_wide_quotients", "/", None, u128::checked_div as fn(u128, u128) -> Option<u128>),
        ("independent_unaligned_witness_wide_remainders", "%", Some(Arg::U8(7)), u128::checked_rem),
    ] {
        let mut parameters = if prefix.is_some() { "witness prefix: u8, ".to_string() } else { String::new() };
        parameters.push_str("witness value: u128, witness expected: u128");
        let mut inline = String::new();
        let mut abstraction = String::new();
        let mut value = "value".to_string();
        for index in 1..=STEPS {
            write!(parameters, ", witness divisor{index}: u128").unwrap();
            let next = format!("n{index}");
            writeln!(inline, "let {next} = {value} {op} divisor{index};").unwrap();
            writeln!(abstraction, "let {next} = calculate({value}, divisor{index});").unwrap();
            value = next;
        }
        writeln!(inline, "require {value} == expected;").unwrap();
        writeln!(abstraction, "require {value} == expected;").unwrap();
        let helper = format!("private fn calculate(value: u128, divisor: u128) -> u128 {{ value {op} divisor }}");
        let low = (1..=STEPS as u128).collect::<Vec<_>>();
        let high = (0..STEPS as u128).map(|index| (1 << 93) + 2 * (STEPS as u128 - index) + 1).collect::<Vec<_>>();
        let mut zero_first = low.clone();
        zero_first[0] = 0;
        let mut zero_last = high.clone();
        zero_last[STEPS - 1] = 0;
        let inputs = [
            (u128::MAX, &low, false),
            (u128::MAX, &high, false),
            (0, &high, false),
            (u128::MAX, &low, true),
            (u128::MAX, &zero_first, false),
            (0, &zero_last, false),
        ];
        let case = Case {
            name,
            declarations: "",
            parameters: &parameters,
            helper: &helper,
            inline: &inline,
            abstraction: &abstraction,
            inputs: inputs
                .into_iter()
                .map(|(value, divisors, wrong)| {
                    let (expected, exit_code) = match divisors.iter().copied().try_fold(value, checked) {
                        Some(expected) if wrong => (expected ^ 1, ASSERTION),
                        Some(expected) => (expected, 0),
                        None => (0, DIVISION),
                    };
                    Input {
                        arguments: prefix
                            .iter()
                            .cloned()
                            .chain([value, expected].into_iter().chain(divisors.iter().copied()).map(Arg::U128))
                            .collect(),
                        exit_code,
                    }
                })
                .collect(),
        };
        check_pair(&case, "calculate", 0, STEPS, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        assert!(compiled.artifact_bytes == compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes, "{name}");
        let record = compiled.verified_lowering_record.as_ref().unwrap();
        assert_eq!(record.entries.iter().filter(|entry| entry.id == "runtime:__cellscript_u128_div_rem").count(), 1);
    }
}

#[test]
fn wide_bitwise_helpers_match_handwritten_operations_on_both_limbs() {
    const SITES: usize = 24;
    let mut parameters = "witness value: u128, witness expected: u128".to_string();
    for index in 1..=SITES {
        write!(parameters, ", witness mask{index}: u128").unwrap();
    }
    for (name, operator, apply) in [
        ("wide_bitwise_and", "&", (|left, right| left & right) as fn(u128, u128) -> u128),
        ("wide_bitwise_or", "|", |left, right| left | right),
        ("wide_bitwise_xor", "^", |left, right| left ^ right),
    ] {
        let mut inline = String::new();
        let mut abstraction = String::new();
        let mut value = "value".to_string();
        for index in 1..=SITES {
            let next = format!("n{index}");
            writeln!(inline, "let {next} = {value} {operator} mask{index};").unwrap();
            writeln!(abstraction, "let {next} = apply({value}, mask{index});").unwrap();
            value = next;
        }
        writeln!(inline, "require {value} == expected;").unwrap();
        writeln!(abstraction, "require {value} == expected;").unwrap();
        let helper = format!("private fn apply(value: u128, mask: u128) -> u128 {{ value {operator} mask }}");
        let masks = (1..=SITES)
            .map(|index| {
                let bits = (1u128 << index) | (1u128 << (index + 64));
                if operator == "&" {
                    !bits
                } else {
                    bits
                }
            })
            .collect::<Vec<_>>();
        let wide = (1 << 119) | (1 << 75) | 17;
        let case = Case {
            name,
            declarations: "",
            parameters: &parameters,
            helper: &helper,
            inline: &inline,
            abstraction: &abstraction,
            inputs: [(wide, false), (u128::MAX, false), (0, false), (wide, true)]
                .into_iter()
                .map(|(value, wrong)| {
                    let expected = masks.iter().copied().fold(value, apply) ^ u128::from(wrong);
                    Input {
                        arguments: [value, expected].into_iter().chain(masks.iter().copied()).map(Arg::U128).collect(),
                        exit_code: if wrong { ASSERTION } else { 0 },
                    }
                })
                .collect(),
        };
        check_pair(&case, "apply", 0, SITES, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        assert!(compiled.artifact_bytes == compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes, "{name}");
    }
}

#[test]
fn repeated_wide_programs_match_handwritten_values_and_trap_order() {
    const SITES: usize = 24;
    let mut parameters = "witness value: u128, witness expected: u128".to_string();
    for index in 1..=SITES {
        write!(parameters, ", witness mask{index}: u128").unwrap();
    }
    let body = |expression: &dyn Fn(&str, &str) -> String| {
        let mut body = String::new();
        let mut previous = "value".to_string();
        for index in 1..=SITES {
            let next = format!("n{index}");
            writeln!(body, "let {next} = {};", expression(&previous, &format!("mask{index}"))).unwrap();
            previous = next;
        }
        writeln!(body, "require {previous} == expected;").unwrap();
        body
    };
    let masks = (1..=SITES).map(|index| (1u128 << index) | (1u128 << (index + 64))).collect::<Vec<_>>();
    let wide = (1 << 119) | (1 << 75) | 17;
    let abstraction = body(&|value, mask| format!("apply({value}, {mask})"));
    let inputs = |cases: Vec<(u128, Vec<u128>, u128, i64)>| {
        cases
            .into_iter()
            .map(|(value, masks, expected, exit_code)| Input {
                arguments: [value, expected].into_iter().chain(masks).map(Arg::U128).collect(),
                exit_code,
            })
            .collect()
    };

    let incremented = masks.iter().fold(wide, |value, mask| (value ^ mask) + 1);
    let increment = Case {
        name: "wide_xor_then_increment",
        declarations: "",
        parameters: &parameters,
        helper: "private fn apply(value: u128, mask: u128) -> u128 { let toggled = value ^ mask; toggled + 1 }",
        inline: &body(&|value, mask| format!("({value} ^ {mask}) + 1")),
        abstraction: &abstraction,
        inputs: inputs(vec![
            (wide, masks.clone(), incremented, 0),
            (wide, masks.clone(), incremented ^ 1, ASSERTION),
            (u128::MAX ^ masks[0], masks.clone(), 0, OVERFLOW),
        ]),
    };
    check_pair(&increment, "apply", 0, SITES, true);

    // If both operations can fail, the checked add still traps before the division.
    let divisors = vec![2; SITES];
    let mut zero_last = divisors.clone();
    zero_last[SITES - 1] = 0;
    let zero_first = [0].into_iter().chain(std::iter::repeat_n(2, SITES - 1)).collect::<Vec<_>>();
    let quotient = divisors.iter().fold(wide, |value, divisor| (value + 1) / divisor);
    let divide = Case {
        name: "wide_increment_then_divide",
        declarations: "",
        parameters: &parameters,
        helper: "private fn apply(value: u128, divisor: u128) -> u128 { (value + 1) / divisor }",
        inline: &body(&|value, divisor| format!("({value} + 1) / {divisor}")),
        abstraction: &abstraction,
        inputs: inputs(vec![
            (wide, divisors, quotient, 0),
            (u128::MAX, zero_first.clone(), 0, OVERFLOW),
            (wide, zero_first, 0, DIVISION),
            (wide, zero_last, 0, DIVISION),
        ]),
    };
    check_pair(&divide, "apply", 0, SITES, true);
}

#[test]
fn repeated_wide_predicates_replay_narrow_inputs_and_keep_range_checks() {
    const SITES: usize = 24;
    let mut parameters = "witness value: u128, witness expected: u128".to_string();
    let mut inline = String::new();
    let mut abstraction = String::new();
    for index in 1..=SITES {
        write!(parameters, ", witness count{index}: u64").unwrap();
        writeln!(inline, "require (value >> (count{index} ^ 1)) == expected;").unwrap();
        writeln!(abstraction, "require matches_after_shift(value, count{index}, expected);").unwrap();
    }
    let wide = (1u128 << 126) | (1u128 << 100) | 17;
    let case = Case {
        name: "repeated_wide_predicate_with_narrow_count",
        declarations: "",
        parameters: &parameters,
        helper: "private fn matches_after_shift(value: u128, count: u64, expected: u128) -> bool {
                     let amount = count ^ 1;
                     (value >> amount) == expected
                 }",
        inline: &inline,
        abstraction: &abstraction,
        inputs: [
            (1, wide, 0),
            (65, wide >> 64, 0),
            (65, (wide >> 64) ^ 1, ASSERTION),
            (129, 0, CellScriptRuntimeError::ShiftAmountInvalid as i64),
        ]
        .into_iter()
        .map(|(count, expected, exit_code)| Input {
            arguments: [Arg::U128(wide), Arg::U128(expected)].into_iter().chain(std::iter::repeat_n(Arg::U64(count), SITES)).collect(),
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "matches_after_shift", 0, SITES, true);
}

#[test]
fn repeated_scalar_branches_match_handwritten_control_flow() {
    const SITES: usize = 24;
    let mut parameters = "witness value: u128, witness expected: u128".to_string();
    let mut inline = String::new();
    let mut abstraction = String::new();
    let mut previous = "value".to_string();
    for index in 1..=SITES {
        let mask = format!("mask{index}");
        let next = format!("n{index}");
        write!(parameters, ", witness {mask}: u128").unwrap();
        writeln!(inline, "let {next} = if {previous} < {mask} {{ {previous} ^ {mask} }} else {{ ({previous} | {mask}) + 1 }};")
            .unwrap();
        writeln!(abstraction, "let {next} = adjust({previous}, {mask});").unwrap();
        previous = next;
    }
    writeln!(inline, "require {previous} == expected;").unwrap();
    writeln!(abstraction, "require {previous} == expected;").unwrap();
    let masks = (0..SITES).map(|index| (1u128 << (72 + index)) | index as u128).collect::<Vec<_>>();
    let mixed = masks
        .iter()
        .enumerate()
        .map(|(index, &mask)| if index % 4 == 0 { mask | (1u128 << (120 + index / 4)) } else { mask })
        .collect::<Vec<_>>();
    let wide = (1u128 << 119) | 17;
    let helper = "private fn adjust(value: u128, mask: u128) -> u128 {
                      if value < mask { value ^ mask } else { (value | mask) + 1 }
                  }";
    let case = Case {
        name: "shared_wide_branch",
        declarations: "",
        parameters: &parameters,
        helper,
        inline: &inline,
        abstraction: &abstraction,
        inputs: [(wide, masks, false), (wide, mixed.clone(), false), (wide, mixed.clone(), true), (u128::MAX, mixed, false)]
            .into_iter()
            .map(|(value, masks, wrong)| {
                let result =
                    masks.iter().try_fold(
                        value,
                        |value, &mask| {
                            if value < mask {
                                Some(value ^ mask)
                            } else {
                                (value | mask).checked_add(1)
                            }
                        },
                    );
                let (expected, exit_code) = match result {
                    Some(expected) if !wrong => (expected, 0),
                    Some(expected) => (expected ^ 1, ASSERTION),
                    None => (0, OVERFLOW),
                };
                Input { arguments: [value, expected].into_iter().chain(masks).map(Arg::U128).collect(), exit_code }
            })
            .collect(),
    };
    check_pair(&case, "adjust", 0, SITES, true);
    let compiled = compile_case(&case, true, CompilerDiagnostics::default());
    assert!(compiled.artifact_bytes == compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes);

    let guarded_body = abstraction.replacen("adjust(value, mask1)", "relay(first, mask1)", 1);
    let inline_body = inline.replacen(
        "if value < mask1 { value ^ mask1 } else { (value | mask1) + 1 }",
        "if first < mask1 { first ^ mask1 } else { (first | mask1) + 1 }",
        1,
    );
    let prefix = "let first = if value == expected { value } else { value ^ 0 };";
    let guarded = Case {
        name: "shared_wide_branch_with_ordinary_parameter",
        helper: &format!("{helper} private fn relay(value: u128, mask: u128) -> u128 {{ adjust(value, mask) }}"),
        inline: &format!("{prefix} {inline_body}"),
        abstraction: &format!("{prefix} {guarded_body}"),
        ..case
    };
    check_pair(&guarded, "adjust", 0, SITES, true);
    assert_calls(&compile_case(&guarded, true, CompilerDiagnostics::default()), "relay", 0);

    // The two paths initialize the same local with distinct high and low limbs.
    let prefix = "let first = if choose { value } else { alternate };";
    let distinct = Case {
        name: "shared_wide_branch_with_distinct_incoming_values",
        parameters: &format!("{parameters}, witness choose: bool, witness alternate: u128"),
        inline: &format!("{prefix} {inline_body}"),
        abstraction: &format!("{prefix} {guarded_body}"),
        inputs: guarded
            .inputs
            .iter()
            .flat_map(|input| {
                [false, true].map(|choose| {
                    let mut arguments = input.arguments.clone();
                    let Arg::U128(selected) = arguments[0] else { unreachable!() };
                    let other = selected ^ ((1 << 113) | 3);
                    let alternate = if choose {
                        other
                    } else {
                        arguments[0] = Arg::U128(other);
                        selected
                    };
                    arguments.extend([Arg::Bool(choose), Arg::U128(alternate)]);
                    Input { arguments, exit_code: input.exit_code }
                })
            })
            .collect(),
        ..guarded
    };
    check_pair(&distinct, "adjust", 0, SITES, true);

    // Only the selected edge evaluates the checked initializer.
    let prefix = "let first = if choose { value } else { alternate + 1 };";
    let successful = &guarded.inputs[0];
    let mut success = successful.arguments.clone();
    success.extend([Arg::Bool(true), Arg::U128(u128::MAX)]);
    let mut rejected = success.clone();
    rejected[SITES + 2] = Arg::Bool(false);
    let checked_choice = Case {
        name: "shared_wide_branch_with_checked_initializer",
        inline: &format!("{prefix} {inline_body}"),
        abstraction: &format!("{prefix} {guarded_body}"),
        inputs: vec![Input { arguments: success, exit_code: 0 }, Input { arguments: rejected, exit_code: OVERFLOW }],
        ..distinct
    };
    check_pair(&checked_choice, "adjust", 0, SITES, true);
}

#[test]
fn wide_result_coalescing_preserves_reborrow_and_the_first_failure() {
    let body = "let mut state = seed;
                let mut work = Work::new();
                work.values.push(seed);
                borrow work as outer {
                    borrow outer as view {
                        if advance { state = (state ^ mask) + step; }
                        require view.values[index] == seed;
                    }
                }
                work.drop();
                require state == expected;";
    let bounds = CellScriptRuntimeError::CollectionBoundsInvalid as i64;
    let seed = (1u128 << 102) | 19;
    let mask = (1u128 << 92) | 3;
    let expected = (seed ^ mask) + 7;
    let case = Case {
        name: "wide_result_under_reborrow",
        declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u128> { items: 2 } }",
        parameters: "witness advance: bool, witness index: u64, witness seed: u128,
                     witness mask: u128, witness step: u128, witness expected: u128",
        helper: "",
        inline: body,
        abstraction: body,
        inputs: [
            (true, 0, seed, mask, 7, expected, 0),
            (true, 0, seed, mask, 7, expected ^ 1, ASSERTION),
            (false, 0, seed, mask, 7, seed, 0),
            (true, 1, seed, mask, 7, expected, bounds),
            (true, 1, u128::MAX, 0, 1, 0, OVERFLOW),
            (false, 1, u128::MAX, 0, 1, 0, bounds),
        ]
        .into_iter()
        .map(|(advance, index, seed, mask, step, expected, exit_code)| Input {
            arguments: vec![
                Arg::Bool(advance),
                Arg::U64(index),
                Arg::U128(seed),
                Arg::U128(mask),
                Arg::U128(step),
                Arg::U128(expected),
            ],
            exit_code,
        })
        .collect(),
    };
    for (diagnostics, coalesced) in
        [(CompilerDiagnostics::default(), true), (CompilerDiagnostics::default().without(OptimizationPass::DeadCode), false)]
    {
        let result = compile_case(&case, false, diagnostics);
        observe(&result, &case.inputs, case.name);
        let entries = &result.verified_lowering_record.as_ref().unwrap().typed_semantics.entries;
        let entry = entries.iter().find(|entry| entry.name == "verify").unwrap();
        let state = entry.locals.iter().find(|local| local.name == "state").unwrap().id;
        let writes_state_directly =
            entry.blocks.iter().flat_map(|block| &block.operations).any(|op| op.opcode == "binary" && op.destinations == [state]);
        assert_eq!(writes_state_directly, coalesced);
    }
}

#[test]
fn repeated_wide_helpers_share_regular_witness_array_reads() {
    let masks = [
        7u128,
        (1 << 95) | 3,
        (1 << 117) | 1,
        (1 << 94) | 5,
        (1 << 116) | 7,
        (1 << 93) | 9,
        0,
        11,
        (1 << 110) | 13,
        15,
        (1 << 87) | 17,
        19,
        (1 << 96) | 21,
        23,
        (1 << 99) | 25,
        27,
    ];
    for (name, order, length, shares_loop) in [
        ("contiguous_wide_masks", [1, 2, 3, 4, 5, 6], 8, true),
        ("contiguous_wide_masks_to_array_end", [2, 3, 4, 5, 6, 7], 8, true),
        ("strided_wide_masks", [1, 3, 5, 7, 9, 11], 16, true),
        ("strided_wide_masks_to_array_end", [0, 3, 6, 9, 12, 15], 16, true),
        ("same_wide_mask", [7; 6], 8, false),
        ("reordered_wide_masks_with_regular_run", [1, 3, 2, 4, 6, 5], 8, true),
        ("reordered_wide_masks", [1, 3, 2, 6, 4, 5], 8, false),
    ] {
        let bytes = masks[..length].iter().flat_map(|mask| mask.to_le_bytes()).collect::<Vec<_>>();
        let mut inline = String::new();
        let mut abstraction = String::new();
        let mut current = "seed".to_owned();
        for (site, index) in order.into_iter().enumerate() {
            let next = format!("v{site}");
            writeln!(inline, "let mask{site} = masks[{index}];").unwrap();
            writeln!(
                inline,
                "let {next} = if {current} < mask{site} {{ {current} ^ mask{site} }} else {{ ({current} | mask{site}) + 1 }};"
            )
            .unwrap();
            writeln!(abstraction, "let {next} = adjust({current}, masks[{index}]);").unwrap();
            current = next;
        }
        writeln!(inline, "require {current} == expected;").unwrap();
        writeln!(abstraction, "require {current} == expected;").unwrap();
        let mut inputs = [((1 << 109) | 17, false), ((1 << 109) | 17, true), (u128::MAX, false), (0, false)]
            .into_iter()
            .map(|(seed, wrong)| {
                let result = order.into_iter().try_fold(seed, |value, index| {
                    let mask = masks[index];
                    if value < mask {
                        Some(value ^ mask)
                    } else {
                        (value | mask).checked_add(1)
                    }
                });
                let (expected, exit_code) = match result {
                    Some(value) if wrong => (value ^ 1, ASSERTION),
                    Some(value) => (value, 0),
                    None => (0, OVERFLOW),
                };
                Input { arguments: vec![Arg::U128(seed), Arg::U128(expected), Arg::Bytes(bytes.clone())], exit_code }
            })
            .collect::<Vec<_>>();
        inputs.push(Input {
            arguments: vec![Arg::U128(u128::MAX - 3), Arg::U128(0), Arg::Bytes(vec![0; bytes.len()])],
            exit_code: OVERFLOW,
        });
        let case = Case {
            name,
            declarations: "",
            parameters: &format!("witness seed: u128, witness expected: u128, witness masks: [u128; {length}]"),
            helper: "private fn adjust(value: u128, mask: u128) -> u128 {
                         if value < mask { value ^ mask } else { (value | mask) + 1 }
                     }",
            inline: &inline,
            abstraction: &abstraction,
            inputs,
        };
        check_pair(&case, "adjust", 0, 6, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        let record = compiled.verified_lowering_record.as_ref().unwrap();
        let shared = record.typed_semantics.entries.iter().flat_map(|entry| &entry.locals).any(|local| local.name == "argument_index");
        assert_eq!(shared, shares_loop, "{name}");
        assert_eq!(
            record
                .blocks
                .iter()
                .any(|block| block.allocated_lifecycle_labels.iter().any(|label| label.starts_with(".Lchecked_array_range_"))),
            shares_loop,
            "{name} in-range machine projection"
        );
        if order.iter().all(|index| *index == order[0]) {
            let entry = record.typed_semantics.entries.iter().find(|entry| entry.name == "verify").unwrap();
            assert!(entry.locals.iter().any(|local| local.name == "remaining_calls"));
            let projection_blocks = entry
                .blocks
                .iter()
                .flat_map(|block| block.operations.iter().filter(|op| op.opcode == "index").map(|_| block.id))
                .collect::<Vec<_>>();
            assert_eq!(projection_blocks, [entry.entry_block], "{name} projects the witness operand once before the loop");
        }
        let frame_bytes = record.entries.iter().map(|entry| entry.frame_size_bytes).max().unwrap();
        println!("{name} {frame_bytes} frame bytes, {} lowering bytes", serde_json::to_vec(record).unwrap().len());
    }
}

#[test]
fn repeated_wide_helpers_share_multiple_witness_projections() {
    let masks = [7u128, 11, 1 << 109, 9, 17, 1 << 115, 19, 23, 27];
    let salts = [1u128, 1 << 88, 3, 5, 1 << 107, 13, 15, 21];
    let mask_bytes = masks.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
    let salt_bytes = salts.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
    let runs: &[(_, &[usize], &[usize], _)] = &[
        ("common_witness_cursor", &[2, 3, 4, 5, 6, 7], &[2, 3, 4, 5, 6, 7], Some((2, 0))),
        ("fixed_and_changing_witness_projections", &[0, 1, 2, 3, 4, 5], &[7; 6], Some((1, 0))),
        ("fixed_witness_projections", &[8; 6], &[7; 6], Some((0, 0))),
        ("different_witness_cursors", &[2, 3, 4, 5, 6, 7], &[0, 1, 2, 3, 4, 5], Some((1, 1))),
        ("earlier_second_witness_cursor", &[0, 1, 2, 3, 4, 5], &[2, 3, 4, 5, 6, 7], Some((1, 1))),
        ("offset_strided_witness_cursors", &[2, 4, 6, 8], &[1, 3, 5, 7], Some((1, 1))),
        ("different_witness_strides", &[0, 2, 4, 6], &[0, 1, 2, 3], None),
    ];
    for &(name, mask_order, salt_order, loop_reads) in runs {
        let sites = mask_order.len();
        let mut inline = String::new();
        let mut abstraction = String::new();
        let mut current = "seed".to_owned();
        for (site, (&mask, &salt)) in mask_order.iter().zip(salt_order).enumerate() {
            let next = format!("value{site}");
            writeln!(inline, "let salt{site} = salts[{salt}]; let mask{site} = masks[{mask}];").unwrap();
            writeln!(inline, "let mixed{site} = {current} ^ salt{site};").unwrap();
            writeln!(
                inline,
                "let {next} = if mixed{site} < mask{site} {{ mixed{site} ^ mask{site} }} else {{ (mixed{site} | mask{site}) + 1 }};"
            )
            .unwrap();
            writeln!(abstraction, "let {next} = adjust({current}, salts[{salt}], masks[{mask}]);").unwrap();
            current = next;
        }
        writeln!(inline, "require {current} == expected;").unwrap();
        writeln!(abstraction, "require {current} == expected;").unwrap();
        let mut inputs = [(0, false), ((1 << 108) | 5, false), ((1 << 110) | 7, true)]
            .into_iter()
            .map(|(seed, wrong)| {
                let expected = mask_order.iter().zip(salt_order).fold(seed, |value, (&mask, &salt)| {
                    let mixed = value ^ salts[salt];
                    if mixed < masks[mask] {
                        mixed ^ masks[mask]
                    } else {
                        (mixed | masks[mask]).checked_add(1).unwrap()
                    }
                });
                Input {
                    arguments: vec![
                        Arg::U128(seed),
                        Arg::U128(expected ^ u128::from(wrong)),
                        Arg::Bytes(salt_bytes.clone()),
                        Arg::Bytes(mask_bytes.clone()),
                    ],
                    exit_code: if wrong { ASSERTION } else { 0 },
                }
            })
            .collect::<Vec<_>>();
        inputs.push(Input {
            arguments: vec![
                Arg::U128(u128::MAX - (sites as u128 - 1)),
                Arg::U128(0),
                Arg::Bytes(vec![0; salt_bytes.len()]),
                Arg::Bytes(vec![0; mask_bytes.len()]),
            ],
            exit_code: OVERFLOW,
        });
        let case = Case {
            name,
            declarations: "",
            parameters: "witness seed: u128, witness expected: u128, witness salts: [u128; 8], witness masks: [u128; 9]",
            helper: "private fn adjust(value: u128, salt: u128, mask: u128) -> u128 {
                         let mixed = value ^ salt;
                         if mixed < mask { mixed ^ mask } else { (mixed | mask) + 1 }
                     }",
            inline: &inline,
            abstraction: &abstraction,
            inputs,
        };
        check_pair(&case, "adjust", 0, sites, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        let record = compiled.verified_lowering_record.as_ref().unwrap();
        let entry = record.typed_semantics.entries.iter().find(|entry| entry.name == "verify").unwrap();
        let projections = entry
            .blocks
            .iter()
            .flat_map(|block| block.operations.iter().filter(|op| op.opcode == "index").map(|op| (block.id, &op.operands[1])));
        let cursor = entry.locals.iter().find(|local| local.name == "argument_index");
        let countdown = entry.locals.iter().any(|local| local.name == "remaining_calls");
        if let Some((direct_reads, shifted_reads)) = loop_reads {
            let loop_reads = direct_reads + shifted_reads;
            assert_eq!(countdown, loop_reads == 0, "{name}");
            assert_eq!(cursor.is_some(), loop_reads != 0, "{name}");
            let (before_loop, in_loop): (Vec<_>, Vec<_>) = projections.partition(|(block, _)| *block == entry.entry_block);
            assert_eq!(before_loop.len(), 2 - loop_reads, "{name}");
            assert!(before_loop.iter().all(|(_, index)| index.local.is_none()), "{name}");
            let (direct, shifted): (Vec<_>, Vec<_>) =
                in_loop.into_iter().partition(|(_, index)| index.local == cursor.map(|local| local.id));
            assert_eq!(direct.len(), direct_reads, "{name}");
            assert_eq!(shifted.len(), shifted_reads, "{name}");
            for (block, index) in shifted {
                assert!(
                    entry.blocks.iter().filter(|candidate| candidate.id == block).flat_map(|block| &block.operations).any(|op| {
                        op.opcode == "binary"
                            && op.destinations.first().copied() == index.local
                            && op.operands.first().and_then(|operand| operand.local) == cursor.map(|local| local.id)
                    }),
                    "{name} projects using a cursor-relative index"
                );
            }

            let mut malformed = compiled.metadata.actions[0].entry_witness_args(&case.inputs.last().unwrap().arguments).unwrap();
            malformed.pop();
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.witnesses =
                vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(malformed)).pack()).build().as_bytes()];
            let execution = ckb_script_runner::execute_cellscript_script(&compiled.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, CellScriptRuntimeError::EntryWitnessAbiInvalid as i64, "{name}");
        } else {
            assert!(cursor.is_none() && !countdown, "{name}");
            assert_eq!(projections.count(), 2 * sites, "{name}");
        }
        println!("{name} {} lowering bytes", serde_json::to_vec(record).unwrap().len());
    }
}

#[test]
fn repeated_wide_helpers_replay_after_collection_reads_under_reborrow() {
    let setup = "let quotient = input / divisor;
                 let mut work = Work::new();
                 work.values.push(input);
                 let mut first = 0 as u128;
                 borrow work as view {
                     borrow view as nested {";
    let finish = "work.values.set(0, mask);
                  work.drop();";
    let choice = |value: &str| format!("if {value} < mask {{ {value} ^ mask }} else {{ ({value} | mask) + 1 }}");
    let mut inline = format!("{setup} let read_value = nested.values[index]; first = {}; }} }} {finish}", choice("read_value"));
    let mut tail = String::new();
    for (name, dest) in [("first", "second"), ("second", "third"), ("third", "last")] {
        writeln!(inline, "let {dest}: u128 = {};", choice(name)).unwrap();
        writeln!(tail, "let {dest}: u128 = adjust({name}, mask);").unwrap();
    }
    let claim = "require (last ^ quotient) == expected;";
    inline.push_str(claim);
    tail.push_str(claim);
    for (name, read) in
        [("wide_helper_after_allocated_read", "nested.values[index]"), ("wide_helper_after_borrowed_call", "read(nested, index)")]
    {
        let abstraction = format!("{setup} first = adjust({read}, mask); }} }} {finish} {tail}");
        let helper = format!(
            "private fn adjust(value: u128, mask: u128) -> u128 {{ {} }}
             private fn read(view: &Work, index: u64) -> u128 {{ view.values[index] }}",
            choice("value")
        );
        let wide = (1u128 << 111) | 17;
        let mask = (1u128 << 112) | 5;
        let expected = (0..4).fold(wide, |value, _| if value < mask { value ^ mask } else { (value | mask) + 1 }) ^ (wide / 3);
        let case = Case {
            name,
            declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u128> { items: 2 }, }",
            parameters: "witness input: u128, witness mask: u128, witness divisor: u128, witness index: u64, witness expected: u128",
            helper: &helper,
            inline: &inline,
            abstraction: &abstraction,
            inputs: [
                (wide, mask, 3, 0, expected, 0),
                (wide, mask, 3, 0, expected ^ 1, ASSERTION),
                (wide, mask, 3, 1, 0, CellScriptRuntimeError::CollectionBoundsInvalid as i64),
                (wide, mask, 0, 1, 0, DIVISION),
                (u128::MAX, mask, 3, 0, 0, OVERFLOW),
                (u128::MAX - 3, 0, 3, 0, 0, OVERFLOW),
            ]
            .into_iter()
            .map(|(input, mask, divisor, index, expected, exit_code)| Input {
                arguments: vec![Arg::U128(input), Arg::U128(mask), Arg::U128(divisor), Arg::U64(index), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
        };
        check_pair(&case, "adjust", 0, 4, true);
        let has_loop = |case: &Case<'_>| {
            let compiled = compile_case(case, true, CompilerDiagnostics::default());
            let record = compiled.verified_lowering_record.as_ref().unwrap();
            record.typed_semantics.entries.iter().flat_map(|entry| &entry.locals).any(|local| local.name == "remaining_calls")
        };
        assert!(has_loop(&case), "the calls after the reborrow should share one loop body");

        if name == "wide_helper_after_borrowed_call" {
            let retained = (wide | mask) + 1;
            let assertion = format!(" require second == {retained};");
            let inline = format!("{inline}{assertion}");
            let abstraction = format!("{abstraction}{assertion}");
            let keep_snapshot = Case { inline: &inline, abstraction: &abstraction, ..case };
            assert!(!has_loop(&keep_snapshot), "the intermediate snapshot is still used after the chain");
            check_pair(&keep_snapshot, "adjust", 0, 4, true);
        }
    }
}

#[test]
fn repeated_scalar_loops_keep_independent_state_and_checked_results() {
    const SITES: usize = 24;
    let mut parameters = "witness value: u128, witness count: u64, witness expected: u128".to_string();
    let mut inline = String::new();
    let mut abstraction = String::new();
    let mut previous = "value".to_string();
    for index in 1..=SITES {
        let mask = format!("mask{index}");
        let next = format!("n{index}");
        write!(parameters, ", witness {mask}: u128").unwrap();
        writeln!(
            inline,
            "let {next} = {{
            let mut state = {previous}; let mut rounds = count;
            while rounds != 0 {{ state = (state ^ {mask}) + 1; rounds = rounds - 1; }}
            state
        }};"
        )
        .unwrap();
        writeln!(abstraction, "let {next} = adjust({previous}, {mask}, count);").unwrap();
        previous = next;
    }
    writeln!(inline, "require {previous} == expected;").unwrap();
    writeln!(abstraction, "require {previous} == expected;").unwrap();
    let masks = [0].into_iter().chain((1..SITES).map(|index| (1u128 << (72 + index)) | index as u128)).collect::<Vec<_>>();
    let wide = (1u128 << 119) | 17;
    let case = Case {
        name: "shared_wide_loop",
        declarations: "",
        parameters: &parameters,
        helper: "private fn adjust(value: u128, mask: u128, count: u64) -> u128 {
                     let mut state = value; let mut rounds = count;
                     while rounds != 0 { state = (state ^ mask) + 1; rounds = rounds - 1; }
                     state
                 }",
        inline: &inline,
        abstraction: &abstraction,
        inputs: [(wide, 0, false), (wide, 1, false), (wide, 3, false), (wide, 3, true), (u128::MAX, 0, false), (u128::MAX, 1, false)]
            .into_iter()
            .map(|(value, count, wrong)| {
                let result =
                    masks.iter().try_fold(value, |value, &mask| (0..count).try_fold(value, |state, _| (state ^ mask).checked_add(1)));
                let (expected, exit_code) = match result {
                    Some(expected) if !wrong => (expected, 0),
                    Some(expected) => (expected ^ 1, ASSERTION),
                    None => (0, OVERFLOW),
                };
                Input {
                    arguments: [Arg::U128(value), Arg::U64(count), Arg::U128(expected)]
                        .into_iter()
                        .chain(masks.iter().copied().map(Arg::U128))
                        .collect(),
                    exit_code,
                }
            })
            .collect(),
    };
    check_pair(&case, "adjust", 0, SITES, true);

    let nested = Case {
        name: "shared_wide_loop_with_nested_scalar_helper",
        helper: "private fn twist(value: u128, mask: u128) -> u128 { (value ^ mask) + 1 }
                 private fn adjust(value: u128, mask: u128, count: u64) -> u128 {
                     let mut state = value; let mut rounds = count;
                     while rounds != 0 { state = twist(state, mask); rounds = rounds - 1; }
                     state
                 }",
        ..case
    };
    check_pair(&nested, "adjust", 0, SITES, true);
    assert_calls(&compile_case(&nested, true, CompilerDiagnostics::default()), "twist", 0);

    let mut forwarded_body = nested.helper.replace("state = twist", "state = forward0");
    for index in 0..12 {
        let target = if index == 11 { "twist".to_string() } else { format!("forward{}", index + 1) };
        writeln!(forwarded_body, "private fn forward{index}(value: u128, mask: u128) -> u128 {{ {target}(value, mask) }}").unwrap();
    }
    let forwarded = Case { name: "shared_wide_loop_with_tail_forwarding_chain", helper: &forwarded_body, ..nested };
    check_pair(&forwarded, "adjust", 0, SITES, true);
    let compiled = compile_case(&forwarded, true, CompilerDiagnostics::default());
    assert_calls(&compiled, "forward0", 0);
    assert_calls(&compiled, "twist", 0);
}

#[test]
fn repeated_native_scalar_programs_match_handwritten_arithmetic() {
    const SITES: usize = 24;
    let mut parameters = "witness value: u64, witness divisor: u64, witness expected: u64".to_string();
    let mut inline = String::new();
    let mut abstraction = String::new();
    let mut previous = "value".to_string();
    for index in 1..=SITES {
        let mask = format!("mask{index}");
        let next = format!("n{index}");
        write!(parameters, ", witness {mask}: u64").unwrap();
        writeln!(inline, "let {next} = (({previous} ^ {mask}) / divisor) + 1;").unwrap();
        writeln!(abstraction, "let {next} = adjust({previous}, {mask}, divisor);").unwrap();
        previous = next;
    }
    writeln!(inline, "require {previous} == expected;").unwrap();
    writeln!(abstraction, "require {previous} == expected;").unwrap();
    let masks = (1..=SITES).map(|index| (1u64 << index) | index as u64).collect::<Vec<_>>();
    let case = Case {
        name: "shared_native_scalar_program",
        declarations: "",
        parameters: &parameters,
        helper: "private fn adjust(value: u64, mask: u64, divisor: u64) -> u64 {
                     let mixed = value ^ mask; (mixed / divisor) + 1
                 }",
        inline: &inline,
        abstraction: &abstraction,
        inputs: [(u64::MAX, 1, false), (42, 2, false), (42, 2, true), (42, 0, false)]
            .into_iter()
            .map(|(value, divisor, wrong)| {
                let result = masks
                    .iter()
                    .try_fold(value, |value, &mask| (value ^ mask).checked_div(divisor).map(|quotient| quotient.wrapping_add(1)));
                let (expected, exit_code) = match result {
                    Some(expected) if !wrong => (expected, 0),
                    Some(expected) => (expected ^ 1, ASSERTION),
                    None => (0, DIVISION),
                };
                Input {
                    arguments: [value, divisor, expected].into_iter().chain(masks.iter().copied()).map(Arg::U64).collect(),
                    exit_code,
                }
            })
            .collect(),
    };
    check_pair(&case, "adjust", 0, SITES, true);
}

#[test]
fn wide_comparison_helpers_match_handwritten_unsigned_ordering() {
    const SITES: usize = 24;
    let mut parameters = "witness value: u128".to_string();
    for index in 1..=SITES {
        write!(parameters, ", witness other{index}: u128").unwrap();
    }
    parameters.push_str(", witness expected: bool");
    let same_high = 1 << 111;
    for (name, operator, compare) in [
        ("wide_eq", "==", (|left, right| left == right) as fn(u128, u128) -> bool),
        ("wide_ne", "!=", |left, right| left != right),
        ("wide_lt", "<", |left, right| left < right),
        ("wide_le", "<=", |left, right| left <= right),
        ("wide_gt", ">", |left, right| left > right),
        ("wide_ge", ">=", |left, right| left >= right),
    ] {
        let mut inline = String::new();
        let mut abstraction = String::new();
        for index in 1..=SITES {
            writeln!(inline, "require (value {operator} other{index}) == expected;").unwrap();
            writeln!(abstraction, "require compare(value, other{index}) == expected;").unwrap();
        }
        let helper = format!("private fn compare(value: u128, other: u128) -> bool {{ value {operator} other }}");
        let case = Case {
            name,
            declarations: "",
            parameters: &parameters,
            helper: &helper,
            inline: &inline,
            abstraction: &abstraction,
            inputs: [
                (u128::MAX, same_high, false),
                (same_high, u128::MAX, false),
                (1 << 64, u128::from(u64::MAX), false),
                (u128::from(u64::MAX), 1 << 64, false),
                (same_high + 7, same_high + 9, false),
                (same_high + 9, same_high + 7, false),
                (same_high + 7, same_high + 7, false),
                (same_high + 7, same_high + 9, true),
            ]
            .into_iter()
            .map(|(value, other, wrong)| Input {
                arguments: std::iter::once(Arg::U128(value))
                    .chain(std::iter::repeat_n(Arg::U128(other), SITES))
                    .chain([Arg::Bool(compare(value, other) ^ wrong)])
                    .collect(),
                exit_code: if wrong { ASSERTION } else { 0 },
            })
            .collect(),
        };
        check_pair(&case, "compare", 0, SITES, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        assert!(compiled.artifact_bytes == compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes, "{name}");
    }
}

#[test]
fn shared_fixed_record_projections_match_handwritten_scalar_values() {
    const SITES: usize = 24;
    let mut parameters = "witness value: u128, witness expected: u128".to_string();
    let mut fields = String::new();
    let mut calls = String::new();
    let mut flat = String::new();
    let mut previous = "value".to_string();
    for index in 1..=SITES {
        let mask = format!("mask{index}");
        let record = format!("record{index}");
        let result = format!("n{index}");
        write!(parameters, ", witness {mask}: u128").unwrap();
        let construct = format!("let {record} = new Quote {{ value: {previous}, delta: {mask}, }};");
        writeln!(fields, "{construct} let {result} = ({record}.value ^ {record}.delta) + 1;").unwrap();
        writeln!(calls, "{construct} let {result} = adjust(&{record});").unwrap();
        writeln!(flat, "let {result} = ({previous} ^ {mask}) + 1;").unwrap();
        previous = result;
    }
    for body in [&mut fields, &mut calls, &mut flat] {
        writeln!(body, "require {previous} == expected;").unwrap();
    }
    let masks = (1..=SITES).map(|index| (1u128 << (72 + index)) | index as u128).collect::<Vec<_>>();
    let wide = (1u128 << 119) | 17;
    let case = Case {
        name: "shared_fixed_record_projection",
        declarations: "private struct Quote { value: u128, delta: u128, }",
        parameters: &parameters,
        helper: "private fn adjust(record: &Quote) -> u128 { (record.value ^ record.delta) + 1 }",
        inline: &fields,
        abstraction: &calls,
        inputs: [(wide, false), (0, false), (wide, true), (u128::MAX ^ masks[0], false)]
            .into_iter()
            .map(|(value, wrong)| {
                let result = masks.iter().try_fold(value, |value, &mask| (value ^ mask).checked_add(1));
                let (expected, exit_code) = match result {
                    Some(expected) if !wrong => (expected, 0),
                    Some(expected) => (expected ^ 1, ASSERTION),
                    None => (0, OVERFLOW),
                };
                Input { arguments: [value, expected].into_iter().chain(masks.iter().copied()).map(Arg::U128).collect(), exit_code }
            })
            .collect(),
    };
    check_pair(&case, "adjust", 0, SITES, true);
    let standard = compile_case(&case, true, CompilerDiagnostics::default());
    let handwritten = compile_case(&case, false, CompilerDiagnostics::default());
    assert!(standard.artifact_bytes == handwritten.artifact_bytes);

    let by_value = Case {
        name: "shared_fixed_record_by_value_projection",
        helper: "private fn adjust(record: Quote) -> u128 { (record.value ^ record.delta) + 1 }",
        abstraction: &calls.replace("adjust(&", "adjust("),
        ..case
    };
    check_pair(&by_value, "adjust", 0, SITES, true);
    let flat_case = Case { name: "shared_projection_flattened", declarations: "", inline: &flat, ..by_value };
    let baseline = measure(&flat_case, false, CompilerDiagnostics::default());
    let observed = observe(&standard, &flat_case.inputs, "fixed record projections against scalar expressions");
    assert_eq!(observed.exit_codes, baseline.exit_codes);
    assert_eq!(observed.text_bytes, baseline.text_bytes);
    assert_eq!(observed.success_cycles, baseline.success_cycles);

    let flattened = compile_case(&flat_case, false, CompilerDiagnostics::default());
    let nested = Case {
        name: "shared_record_with_unused_nested_storage",
        declarations: "private struct Tag { raw: [u8; 8], stamp: u64, }
                       private struct Quote { value: u128, delta: u128, tag: Tag, }",
        helper: "private fn adjust(record: &Quote) -> u128 { (record.value ^ record.delta) + 1 }",
        inline: &fields.replace(", };", ", tag: new Tag { raw: b\"abcdefgh\", stamp: 7, }, };"),
        abstraction: &calls.replace(", };", ", tag: new Tag { raw: b\"abcdefgh\", stamp: 7, }, };"),
        ..flat_case
    };
    check_pair(&nested, "adjust", 0, SITES, true);
    let standard = compile_case(&nested, true, CompilerDiagnostics::default());
    assert!(standard.artifact_bytes == flattened.artifact_bytes);

    let tagged = Case {
        name: "shared_record_with_unused_enum_storage",
        declarations: "private enum Tag { Empty, Stamp(u64), }
                       private struct Quote { value: u128, delta: u128, tag: Tag, }",
        inline: &fields.replace(", };", ", tag: Tag::Stamp(7), };"),
        abstraction: &calls.replace(", };", ", tag: Tag::Stamp(7), };"),
        ..nested
    };
    check_pair(&tagged, "adjust", 0, SITES, true);
    let standard = compile_case(&tagged, true, CompilerDiagnostics::default());
    assert!(standard.artifact_bytes == flattened.artifact_bytes);
}

#[test]
fn shared_record_match_keeps_enum_tags_and_payloads() {
    let case = Case {
        name: "shared_record_match",
        declarations: "private enum Tag { Empty, Stamp(u128), }
                       private struct Quote { tag: Tag, }",
        parameters: "witness stamped: bool, witness value: u128, witness expected: u128",
        helper: "private fn select(record: &Quote) -> u128 {
                     match record.tag { Tag::Stamp(number) => number, Tag::Empty => 0 as u128, }
                 }",
        inline: "let tag = if stamped { Tag::Stamp(value) } else { Tag::Empty };
                 let left = new Quote { tag: tag, }; let right = new Quote { tag: Tag::Stamp(9), };
                 let first = match left.tag { Tag::Stamp(number) => number, Tag::Empty => 0 as u128, };
                 let second = match right.tag { Tag::Stamp(number) => number, Tag::Empty => 0 as u128, };
                 require first + second == expected;",
        abstraction: "let tag = if stamped { Tag::Stamp(value) } else { Tag::Empty };
                      let left = new Quote { tag: tag, }; let right = new Quote { tag: Tag::Stamp(9), };
                      require select(&left) + select(&right) == expected;",
        inputs: [
            (true, 1 << 109, (1 << 109) + 9, 0),
            (false, u128::MAX, 9, 0),
            (false, 5, 14, ASSERTION),
            (true, u128::MAX, 0, OVERFLOW),
        ]
        .into_iter()
        .map(|(stamped, value, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(stamped), Arg::U128(value), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "select", 0, 2, true);
}

#[test]
fn constructor_dispatch_matches_handwritten_wide_branches() {
    const SITES: usize = 24;
    let mut parameters = "witness value: u128, witness expected: u128".to_owned();
    let mut branching = String::new();
    let mut tagged = String::new();
    let mut previous = String::from("value");
    for index in 1..=SITES {
        let mask = format!("mask{index}");
        let result = format!("n{index}");
        write!(parameters, ", witness {mask}: u128").unwrap();
        writeln!(branching, "let {result} = if ({mask} & 1) == 0 {{ {previous} + {mask} }} else {{ ({previous} ^ {mask}) + 1 }};")
            .unwrap();
        writeln!(
            tagged,
            "let plan{index} = if ({mask} & 1) == 0 {{ Plan::Add({previous}) }} else {{ Plan::Xor({previous}) }};
             let {result} = match plan{index} {{ Plan::Add(amount) => amount + {mask}, Plan::Xor(amount) => (amount ^ {mask}) + 1, }};"
        )
        .unwrap();
        previous = result;
    }
    for body in [&mut branching, &mut tagged] {
        writeln!(body, "require {previous} == expected;").unwrap();
    }
    let inputs = [(1 << 115, 1, false), (0, 0, false), (9, 2, true), (u128::MAX, 4, false)]
        .into_iter()
        .map(|(value, salt, wrong)| {
            let masks = (0..SITES).map(|index| (1u128 << (75 + index)) | ((index + salt) % 2) as u128).collect::<Vec<_>>();
            let result =
                masks.iter().try_fold(
                    value,
                    |value, &mask| {
                        if mask % 2 == 0 {
                            value.checked_add(mask)
                        } else {
                            (value ^ mask).checked_add(1)
                        }
                    },
                );
            let (expected, exit_code) = match result {
                Some(expected) if wrong => (expected ^ 1, ASSERTION),
                Some(expected) => (expected, 0),
                None => (0, OVERFLOW),
            };
            Input { arguments: [value, expected].into_iter().chain(masks).map(Arg::U128).collect(), exit_code }
        })
        .collect();
    let case = Case {
        name: "constructor_dispatch",
        declarations: "private enum Plan { Add(u128), Xor(u128), }",
        parameters: &parameters,
        helper: "",
        inline: &branching,
        abstraction: &tagged,
        inputs,
    };
    let direct = measure(&case, false, CompilerDiagnostics::default());
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    assert_eq!(enum_constructor_count(&fused), 0);
    assert_eq!(enum_constructor_count(&ordinary), 2 * SITES);
    let optimized = observe(&fused, &case.inputs, "fused constructor dispatch");
    let ordinary = observe(&ordinary, &case.inputs, "constructor dispatch with materialization");
    assert_eq!(optimized.exit_codes, direct.exit_codes);
    assert_eq!(ordinary.exit_codes, direct.exit_codes);
    assert!(optimized.text_bytes <= direct.text_bytes);
    assert!(optimized.success_cycles.iter().zip(&direct.success_cycles).all(|(fused, direct)| fused <= direct));
}

#[test]
fn constructor_dispatch_keeps_initializer_failures_and_payload_patterns() {
    let simple_body = "let plan = if divide { Plan::Divide(value / divisor) } else { Plan::Keep(value) };
                       let result = match plan { Plan::Divide(amount) => amount, Plan::Keep(amount) => amount, };
                       require result == expected;";
    let case = Case {
        name: "constructor_dispatch_initializer",
        declarations: "private enum Plan { Divide(u128), Keep(u128), }",
        parameters: "witness divide: bool, witness value: u128, witness divisor: u128, witness expected: u128",
        helper: "",
        inline: "let result = if divide { value / divisor } else { value }; require result == expected;",
        abstraction: simple_body,
        inputs: [(true, 0, 2, 0, 0), (true, 20, 2, 10, 0), (false, 20, 0, 20, 0), (true, 20, 0, 0, DIVISION)]
            .into_iter()
            .map(|(divide, value, divisor, expected, exit_code)| Input {
                arguments: vec![Arg::Bool(divide), Arg::U128(value), Arg::U128(divisor), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 0);
    let baseline = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(observe(&fused, &case.inputs, "constructor initializer").exit_codes, baseline.exit_codes);

    let nested = Case {
        name: "constructor_dispatch_nested_pattern",
        declarations: "private enum Amount { Empty, Fixed(u128), }
                       private enum Plan { Quote(Amount), Keep(u128), }",
        parameters: "witness quote: bool, witness present: bool, witness value: u128, witness expected: u128",
        helper: "",
        inline: "let result = if quote { if present { value + 1 } else { 0 as u128 } } else { value };
                 require result == expected;",
        abstraction: "let plan = if quote {
                           Plan::Quote(if present { Amount::Fixed(value) } else { Amount::Empty })
                       } else { Plan::Keep(value) };
                       let result = match plan {
                           Plan::Quote(Amount::Fixed(amount)) => amount + 1,
                           Plan::Quote(Amount::Empty) => 0 as u128,
                           Plan::Keep(amount) => amount,
                       };
                       require result == expected;",
        inputs: [(true, true, 18, 19, 0), (true, false, 18, 0, 0), (false, false, 18, 18, 0), (true, true, u128::MAX, 0, OVERFLOW)]
            .into_iter()
            .map(|(quote, present, value, expected, exit_code)| Input {
                arguments: vec![Arg::Bool(quote), Arg::Bool(present), Arg::U128(value), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    let ordinary = compile_case(&nested, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    assert_eq!(enum_constructor_count(&ordinary), 4);
    let compiled = compile_case(&nested, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&compiled), 0);
    let direct = measure(&nested, false, CompilerDiagnostics::default());
    let fused = observe(&compiled, &nested.inputs, "constructor match with a nested payload pattern");
    assert_eq!(fused.exit_codes, direct.exit_codes);
    assert!(fused.text_bytes <= direct.text_bytes);
    assert!(fused.success_cycles.iter().zip(&direct.success_cycles).all(|(fused, direct)| fused <= direct));

    let nested = Case {
        name: "constructor_dispatch_nested_constructor_paths",
        abstraction: &nested.abstraction.replace(
            "Plan::Quote(if present { Amount::Fixed(value) } else { Amount::Empty })",
            "if present { Plan::Quote(Amount::Fixed(value)) } else { Plan::Quote(Amount::Empty) }",
        ),
        ..nested
    };
    let compiled = compile_case(&nested, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&compiled), 0);
    let fused = observe(&compiled, &nested.inputs, "nested constructor paths forwarded through a join");
    assert_eq!(fused.exit_codes, direct.exit_codes);
    assert!(fused.text_bytes <= direct.text_bytes);
    assert!(fused.success_cycles.iter().zip(&direct.success_cycles).all(|(fused, direct)| fused <= direct));
}

fn enum_constructor_count(compiled: &CompileResult) -> usize {
    compiled
        .verified_lowering_record
        .as_ref()
        .unwrap()
        .typed_semantics
        .entries
        .iter()
        .flat_map(|entry| &entry.blocks)
        .flat_map(|block| &block.operations)
        .filter(|operation| operation.opcode == "enum-construct")
        .count()
}

#[test]
fn constructor_dispatch_preserves_order_and_snapshots_across_independent_choices() {
    let case = Case {
        name: "constructor_dispatch_independent_payloads",
        declarations: "private enum Side { A(u128), B(u128), }
                       private enum Plan { Pair(Side, Side), Keep(u128), }",
        parameters: "witness build: bool, witness left: bool, witness right: bool, witness initial: u128,
                     witness divisor: u128, witness replacement: u128, witness expected: u128, witness final_base: u128",
        helper: "",
        inline: "let mut base = initial;
                 let result = if build {
                     let x = if left { base / divisor } else { base };
                     base = replacement;
                     let y = if right { replacement + 1 } else { replacement };
                     if left { if right { x + y } else { (x ^ y) + 1 } } else { if right { x ^ y } else { x + 1 } }
                 } else { base };
                 require result == expected; require base == final_base;",
        abstraction: "let mut base = initial;
                      let plan = if build {
                          Plan::Pair(
                              if left { Side::A(base / divisor) } else { Side::B(base) },
                              if right { base = replacement; Side::A(replacement + 1) }
                              else { base = replacement; Side::B(replacement) },
                          )
                      } else { Plan::Keep(base) };
                      let result = match plan {
                          Plan::Pair(Side::A(x), Side::A(y)) => x + y,
                          Plan::Pair(Side::A(x), Side::B(y)) => (x ^ y) + 1,
                          Plan::Pair(Side::B(x), Side::A(y)) => x ^ y,
                          Plan::Pair(Side::B(x), Side::B(_)) => x + 1,
                          Plan::Keep(x) => x,
                      };
                      require result == expected; require base == final_base;",
        inputs: [
            (false, true, true, 40, 0, u128::MAX, 40, 40, 0),
            (true, true, true, 40, 2, 6, 27, 6, 0),
            (true, true, false, 40, 2, 6, 19, 6, 0),
            (true, false, true, 40, 0, 6, 47, 6, 0),
            (true, false, false, 40, 0, 6, 41, 6, 0),
            (true, true, true, 40, 0, u128::MAX, 0, 0, DIVISION),
            (true, true, true, 40, 2, u128::MAX, 0, 0, OVERFLOW),
            (false, false, false, 7, 0, 0, 8, 7, ASSERTION),
        ]
        .into_iter()
        .map(|(build, left, right, initial, divisor, replacement, expected, final_base, exit_code)| Input {
            arguments: vec![
                Arg::Bool(build),
                Arg::Bool(left),
                Arg::Bool(right),
                Arg::U128(initial),
                Arg::U128(divisor),
                Arg::U128(replacement),
                Arg::U128(expected),
                Arg::U128(final_base),
            ],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    assert_eq!(enum_constructor_count(&ordinary), 6);
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized independent enum payloads");
    let after = observe(&fused, &case.inputs, "fused independent enum payloads");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert_eq!(after.exit_codes, before.exit_codes);
    assert!(after.text_bytes < before.text_bytes);
    assert!(after.success_cycles.iter().zip(&before.success_cycles).all(|(fused, ordinary)| fused < ordinary));
}

#[test]
fn constructor_dispatch_preserves_retained_scalar_calls_and_wide_results() {
    let case = Case {
        name: "constructor_dispatch_retained_scalar_call",
        declarations: "private enum Side { A(u128), B(u128), }
                       private enum Plan { Pair(Side, Side), Keep(u128), }
                       private fn prepare(value: u128, divisor: u128, rounds: u64) -> u128 {
                           let mut result = value / divisor;
                           let mut index: u64 = 0;
                           while index < rounds {
                               if (index & 1) == 0 { result = result + 1; } else { result = result ^ 1; }
                               if (index & 2) == 0 { result = result ^ 3; } else { result = result + 1; }
                               index = index + 1;
                           }
                           result
                       }",
        parameters: "witness build: bool, witness left: bool, witness right: bool, witness initial: u128,
                     witness left_divisor: u128, witness right_divisor: u128, witness replacement: u128,
                     witness rounds: u64, witness expected: u128, witness final_base: u128",
        helper: "",
        inline: "let mut base = initial;
                 let result = if build {
                     let x = if left { base / left_divisor } else { base };
                     base = replacement;
                     let y = if right { prepare(replacement, right_divisor, rounds) }
                             else { prepare(initial, right_divisor, rounds) };
                     if left { if right { x + y } else { (x ^ y) + 1 } } else { if right { x ^ y } else { x + 1 } }
                 } else { base };
                 require result == expected; require base == final_base;",
        abstraction: "let mut base = initial;
                      let plan = if build {
                          Plan::Pair(
                              if left { Side::A(base / left_divisor) } else { Side::B(base) },
                              if right { base = replacement; Side::A(prepare(replacement, right_divisor, rounds)) }
                              else { base = replacement; Side::B(prepare(initial, right_divisor, rounds)) },
                          )
                      } else { Plan::Keep(base) };
                      let result = match plan {
                          Plan::Pair(Side::A(x), Side::A(y)) => x + y,
                          Plan::Pair(Side::A(x), Side::B(y)) => (x ^ y) + 1,
                          Plan::Pair(Side::B(x), Side::A(y)) => x ^ y,
                          Plan::Pair(Side::B(x), Side::B(_)) => x + 1,
                          Plan::Keep(x) => x,
                      };
                      require result == expected; require base == final_base;",
        inputs: [
            (false, true, true, 40, 0, 0, u128::MAX, 1, 40, 40, 0),
            (true, true, true, 40, 2, 2, 6, 0, 23, 6, 0),
            (true, true, true, 40, 2, 2, 6, 1, 27, 6, 0),
            (true, true, false, 40, 2, 2, 6, 0, 1, 6, 0),
            (true, false, true, 40, 0, 2, 6, 0, 43, 6, 0),
            (true, false, false, 40, 0, 2, 6, 0, 41, 6, 0),
            (true, true, true, 40, 0, 1, u128::MAX, 1, 0, 0, DIVISION),
            (true, true, true, 40, 2, 1, u128::MAX, 1, 0, 0, OVERFLOW),
            (true, false, false, 40, 0, 0, 6, 0, 0, 0, DIVISION),
        ]
        .into_iter()
        .map(|(build, left, right, initial, left_divisor, right_divisor, replacement, rounds, expected, final_base, exit_code)| {
            Input {
                arguments: vec![
                    Arg::Bool(build),
                    Arg::Bool(left),
                    Arg::Bool(right),
                    Arg::U128(initial),
                    Arg::U128(left_divisor),
                    Arg::U128(right_divisor),
                    Arg::U128(replacement),
                    Arg::U64(rounds),
                    Arg::U128(expected),
                    Arg::U128(final_base),
                ],
                exit_code,
            }
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    assert_eq!(enum_constructor_count(&ordinary), 6);
    assert_calls(&ordinary, "prepare", 2);
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 0);
    assert_calls(&fused, "prepare", 4);

    let semantics = &fused.verified_lowering_record.as_ref().unwrap().typed_semantics;
    let entry = semantics.entries.iter().find(|entry| entry.name == "verify").unwrap();
    let mut pending = vec![(entry.entry_block, 0)];
    let mut visited = std::collections::HashSet::new();
    let mut terminal_counts = std::collections::BTreeSet::new();
    while let Some((id, calls)) = pending.pop() {
        if !visited.insert((id, calls)) {
            continue;
        }
        let block = entry.blocks.iter().find(|block| block.id == id).unwrap();
        let calls = calls + block.operations.iter().filter(|op| op.call.as_ref().is_some_and(|call| call.target == "prepare")).count();
        assert!(calls <= 1);
        if block.successors.is_empty() {
            terminal_counts.insert(calls);
        }
        pending.extend(block.successors.iter().map(|successor| (*successor, calls)));
    }
    assert_eq!(terminal_counts.into_iter().collect::<Vec<_>>(), [0, 1]);

    let before = observe(&ordinary, &case.inputs, "materialized enum with scalar calls");
    let after = observe(&fused, &case.inputs, "fused enum with scalar calls");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert_eq!(after.exit_codes, before.exit_codes);
    assert!(after.text_bytes < before.text_bytes);
    assert!(after.success_cycles.iter().zip(&before.success_cycles).all(|(fused, ordinary)| fused < ordinary));
    let pack_arguments = |body: &str| {
        let mut packaged = body.to_owned();
        for value in ["replacement", "initial"] {
            packaged = packaged.replace(
                &format!("prepare({value}, right_divisor, rounds)"),
                &format!("prepare(new Setup {{ value: {value}, divisor: right_divisor, rounds: rounds, }})"),
            );
        }
        packaged
    };
    let owned = Case {
        name: "constructor_dispatch_retained_owned_call",
        declarations: &case.declarations.replace(
            "private fn prepare(value: u128, divisor: u128, rounds: u64) -> u128 {",
            "private struct Setup { value: u128, divisor: u128, rounds: u64, }
             private fn prepare(setup: Setup) -> u128 {
                 let value = setup.value; let divisor = setup.divisor; let rounds = setup.rounds;",
        ),
        inline: &pack_arguments(case.inline),
        abstraction: &pack_arguments(case.abstraction),
        ..case
    };
    let fused = compile_case(&owned, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 0);
    assert_calls(&fused, "prepare", 4);
    let optimized = observe(&fused, &owned.inputs, "fused enum with retained owned argument calls");
    let direct = measure(&owned, false, CompilerDiagnostics::default());
    assert_eq!(optimized.exit_codes, direct.exit_codes);

    let borrow_arguments = |body: &str| {
        let body = body
            .replace("prepare(new Setup { value: initial, divisor: right_divisor, rounds: rounds, })", "prepare(&initial_setup)")
            .replace(
                "prepare(new Setup { value: replacement, divisor: right_divisor, rounds: rounds, })",
                "prepare(&replacement_setup)",
            );
        format!(
            "let initial_setup = new Setup {{ value: initial, divisor: right_divisor, rounds: rounds, }};
             let replacement_setup = new Setup {{ value: replacement, divisor: right_divisor, rounds: rounds, }};
             let mut work = Work::new(); work.values.push(rounds);
             borrow work as outer {{ borrow outer as inner {{
                 require inner.values[0] == rounds;
                 {body}
             }} }}
             work.drop();"
        )
    };
    let borrowed = Case {
        name: "constructor_dispatch_retained_shared_call",
        declarations: &format!(
            "collections Work {{ limits {{ bytes: 512, allocations: 4 }}, values: Vec<u64> {{ items: 4 }}, }}\n{}",
            owned.declarations.replace("prepare(setup: Setup)", "prepare(setup: &Setup)")
        ),
        inline: &borrow_arguments(owned.inline),
        abstraction: &borrow_arguments(owned.abstraction),
        ..owned
    };
    let ordinary = compile_case(&borrowed, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    assert_eq!(enum_constructor_count(&ordinary), 6);
    let fused = compile_case(&borrowed, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 0);
    assert_calls(&fused, "prepare", 4);
    let borrowed_regions = |compiled: &CompileResult| {
        compiled
            .verified_lowering_record
            .as_ref()
            .unwrap()
            .typed_semantics
            .entries
            .iter()
            .find(|entry| entry.name == "verify")
            .unwrap()
            .borrows
            .clone()
    };
    assert_eq!(borrowed_regions(&ordinary).len(), 2);
    assert_eq!(borrowed_regions(&fused), borrowed_regions(&ordinary));
    let optimized = observe(&fused, &borrowed.inputs, "fused enum inside lexical borrows");
    let direct = measure(&borrowed, false, CompilerDiagnostics::default());
    assert_eq!(optimized.exit_codes, direct.exit_codes);
}

#[test]
fn constructor_dispatch_relocates_closed_lexical_borrows() {
    use cellscript_artifact_checker::{allocated_values::Operation, TypedSemanticOperationDetail};

    for (name, read, single_block, mutates, retires) in [
        ("constructor_dispatch_one_block_loan", "selected = view.values[0] == 1;", true, false, false),
        ("constructor_dispatch_multi_block_loan", "selected = (view.values[0] == 1) && right;", false, false, false),
        (
            "constructor_dispatch_write_after_loan",
            "selected = (view.values[0] == 1) && (view.values.len() == 1) && right;",
            false,
            true,
            false,
        ),
        ("constructor_dispatch_drop_after_loan", "selected = (view.values[0] == 1) && right;", false, false, true),
    ] {
        let prefix = "let mut work = Work::new();
                      if populated { if right { work.values.push(1); } else { work.values.push(0); } }
                      if full { work.values.push(3); }";
        let borrow = format!("let mut selected = false; borrow work as view {{ {read} }}");
        let write = if mutates { "work.values.push(7); work.values.set(1, 9);" } else { "" };
        let (drop_in_choice, drop_after_match) = if retires { ("work.drop();", "") } else { ("", "work.drop();") };
        let check = if mutates {
            "if build { require work.values.len() == 2; require work.values[1] == 9; }
             else { require work.values.len() == 0; }"
        } else {
            ""
        };
        let case = Case {
            name,
            declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u64> { items: 2 }, }
                           private enum Side { A(u128), B(u128), }
                           private enum Plan { Pair(Side, Side), Keep(u128), }",
            parameters: "witness build: bool, witness left: bool, witness right: bool, witness populated: bool,
                         witness full: bool, witness initial: u128, witness divisor: u128, witness amount: u128, witness expected: u128",
            helper: "",
            inline: &format!(
                "{prefix}
                 let result = if build {{
                     let a = if left {{ initial / divisor }} else {{ initial }};
                     {borrow}
                     {write}
                     {drop_in_choice}
                     if left {{ if selected {{ a + amount }} else {{ (a ^ amount) + 1 }} }}
                     else {{ if selected {{ a ^ amount }} else {{ a + 1 }} }}
                 }} else {{ {drop_in_choice} initial }};
                 {check}
                 {drop_after_match} require result == expected;"
            ),
            abstraction: &format!(
                "{prefix}
                 let plan = if build {{
                     Plan::Pair(
                         if left {{ Side::A(initial / divisor) }} else {{ Side::B(initial) }},
                         {{ {borrow} {write} {drop_in_choice} if selected {{ Side::A(amount) }} else {{ Side::B(amount) }} }},
                     )
                 }} else {{ {drop_in_choice} Plan::Keep(initial) }};
                 let result = match plan {{
                     Plan::Pair(Side::A(a), Side::A(b)) => a + b,
                     Plan::Pair(Side::A(a), Side::B(b)) => (a ^ b) + 1,
                     Plan::Pair(Side::B(a), Side::A(b)) => a ^ b,
                     Plan::Pair(Side::B(a), Side::B(_)) => a + 1,
                     Plan::Keep(a) => a,
                 }};
                 {check}
                 {drop_after_match} require result == expected;"
            ),
            inputs: [
                (true, true, true, true, 2, 26, 0),
                (true, true, false, true, 2, 19, 0),
                (true, false, true, true, 0, 46, 0),
                (true, false, false, true, 0, 41, 0),
                (false, true, true, false, 0, 40, 0),
                (true, true, true, false, 0, 0, DIVISION),
                (true, false, true, false, 0, 0, CellScriptRuntimeError::CollectionBoundsInvalid as i64),
            ]
            .map(|(build, left, right, populated, divisor, expected, exit_code)| {
                (build, left, right, populated, false, divisor, expected, exit_code)
            })
            .into_iter()
            .chain(mutates.then_some((true, false, true, true, true, 0, 0, CellScriptRuntimeError::CollectionBoundsInvalid as i64)))
            .map(|(build, left, right, populated, full, divisor, expected, exit_code)| Input {
                arguments: vec![
                    Arg::Bool(build),
                    Arg::Bool(left),
                    Arg::Bool(right),
                    Arg::Bool(populated),
                    Arg::Bool(full),
                    Arg::U128(40),
                    Arg::U128(divisor),
                    Arg::U128(6),
                    Arg::U128(expected),
                ],
                exit_code,
            })
            .collect(),
        };
        let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
        assert_eq!(enum_constructor_count(&ordinary), 6);
        let fused = compile_case(&case, true, CompilerDiagnostics::default());
        assert_eq!(enum_constructor_count(&fused), 0);
        let d = &fused.verified_lowering_record.as_ref().unwrap().typed_semantics;
        let entry = d.entries.iter().find(|entry| entry.name == "verify").unwrap();
        assert_eq!(entry.borrows.len(), 2);
        assert_ne!(entry.borrows[0].start_block, entry.borrows[1].start_block);
        assert!(entry.borrows.iter().all(|borrow| (borrow.end_block == Some(borrow.start_block)) == single_block));
        if retires {
            let allocation_count = |operation| {
                entry
                    .blocks
                    .iter()
                    .flat_map(|block| &block.operations)
                    .filter(|op| matches!(op.detail, TypedSemanticOperationDetail::AllocatedValue { operation: actual, .. } if operation == actual))
                    .count()
            };
            assert_eq!(allocation_count(Operation::New), 1);
            assert_eq!(allocation_count(Operation::Drop), 3);
            assert_eq!(entry.borrows[0].root, entry.borrows[1].root);
        }
        let before = observe(&ordinary, &case.inputs, "materialized enum with lexical borrow");
        let after = observe(&fused, &case.inputs, "fused enum with lexical borrow");
        let direct = measure(&case, false, CompilerDiagnostics::default());
        assert_eq!(after.exit_codes, before.exit_codes);
        assert_eq!(after.exit_codes, direct.exit_codes);
        assert!(after.text_bytes < before.text_bytes);
        assert!(after.success_cycles.iter().zip(&before.success_cycles).all(|(after, before)| after < before));
    }
}

#[test]
fn constructor_dispatch_erases_known_local_packs_without_extra_scalar_moves() {
    const SITES: usize = 6;
    for (name, wrapper, packs) in [("known_local_enum", false, SITES), ("known_local_nested_enum", true, 2 * SITES)] {
        let declarations = if wrapper {
            "private enum Plan { Add(u128), Replace(u128), }
             private enum Boxed { Use(Plan), Reset(u128), }"
        } else {
            "private enum Plan { Add(u128), Replace(u128), }"
        };
        let mut tagged = String::new();
        let mut direct = String::new();
        let mut previous = String::from("value");
        for index in 1..=SITES {
            let next = format!("n{index}");
            writeln!(direct, "let {next} = {previous} / step + step;").unwrap();
            if wrapper {
                writeln!(
                    tagged,
                    "let {next} = match Boxed::Use(Plan::Add({previous} / step)) {{
                         Boxed::Use(Plan::Add(payload)) => payload + step,
                         Boxed::Use(Plan::Replace(payload)) => payload,
                         Boxed::Reset(payload) => if step == 0 {{ payload }} else {{ payload + 1 }},
                     }};"
                )
                .unwrap();
            } else {
                writeln!(
                    tagged,
                    "let {next} = match Plan::Add({previous} / step) {{
                         Plan::Add(payload) => payload + step,
                         Plan::Replace(payload) => payload,
                     }};"
                )
                .unwrap();
            }
            previous = next;
        }
        for body in [&mut direct, &mut tagged] {
            writeln!(body, "require {previous} == expected;").unwrap();
        }
        let case = Case {
            name,
            declarations,
            parameters: "witness value: u128, witness step: u128, witness expected: u128",
            helper: "",
            inline: &direct,
            abstraction: &tagged,
            inputs: [(40, 4, 5, 0), (0, 4, 5, 0), (40, 0, 0, DIVISION), (u128::MAX, 1, 0, OVERFLOW), (40, 4, 4, ASSERTION)]
                .into_iter()
                .map(|(value, step, expected, exit_code)| Input {
                    arguments: vec![Arg::U128(value), Arg::U128(step), Arg::U128(expected)],
                    exit_code,
                })
                .collect(),
        };
        let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
        let fused = compile_case(&case, true, CompilerDiagnostics::default());
        assert_eq!(enum_constructor_count(&ordinary), packs);
        assert_eq!(enum_constructor_count(&fused), 0);
        let before = observe(&ordinary, &case.inputs, "ordinary known enum");
        let after = observe(&fused, &case.inputs, "fused known enum");
        let direct = measure(&case, false, CompilerDiagnostics::default());
        assert_eq!(after.exit_codes, before.exit_codes);
        assert_eq!(after.exit_codes, direct.exit_codes);
        assert_eq!(after.text_bytes, direct.text_bytes);
        assert_eq!(after.success_cycles, direct.success_cycles);
        println!(
            "{name} {} -> {} bytes, {:?} -> {:?} cycles",
            before.text_bytes, after.text_bytes, before.success_cycles, after.success_cycles
        );
    }
}

#[test]
fn constructor_dispatch_traces_one_dynamic_field_of_a_direct_wrapper() {
    let case = Case {
        name: "direct_wrapper_with_one_dynamic_field",
        declarations: "private enum Plan { Add(u128), Replace(u128), }
                       private enum Boxed { Use(Plan, u128), }",
        parameters: "witness value: u128, witness step: u128, witness expected: u128",
        helper: "",
        inline: "let n = if (step & 1) == 0 { value + step } else { value ^ step }; require n == expected;",
        abstraction: "let n = match Boxed::Use(
                           if (step & 1) == 0 { Plan::Add(value) } else { Plan::Replace(value) },
                           step,
                       ) {
                           Boxed::Use(Plan::Add(payload), offset) => payload + offset,
                           Boxed::Use(Plan::Replace(payload), offset) => payload ^ offset,
                       };
                       require n == expected;",
        inputs: [(40, 6, 46, 0), (40, 3, 43, 0), (u128::MAX, 2, 0, OVERFLOW), (40, 3, 42, ASSERTION)]
            .into_iter()
            .map(|(value, step, expected, exit_code)| Input {
                arguments: vec![Arg::U128(value), Arg::U128(step), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 3);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "ordinary direct wrapper");
    let after = observe(&fused, &case.inputs, "fused direct wrapper");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert_eq!(after.text_bytes, direct.text_bytes);
    assert_eq!(after.success_cycles, direct.success_cycles);
}

#[test]
fn constructor_dispatch_combines_dynamic_and_locally_packed_fields() {
    let case = Case {
        name: "direct_wrapper_with_mixed_fields",
        declarations: "private enum Side { Add(u128), Xor(u128), }
                       private enum Knob { Value(u128), }
                       private enum Plan { Pair(Side, Knob), }",
        parameters: "witness value: u128, witness step: u128, witness expected: u128",
        helper: "",
        inline: "let n = if (value & 1) == 0 { value + ((value + 1) / step) } else { value ^ ((value + 1) / step) };
                 require n == expected;",
        abstraction: "let n = match Plan::Pair(
                           if (value & 1) == 0 { Side::Add(value) } else { Side::Xor(value) },
                           Knob::Value((value + 1) / step),
                       ) {
                           Plan::Pair(Side::Add(payload), Knob::Value(offset)) => payload + offset,
                           Plan::Pair(Side::Xor(payload), Knob::Value(offset)) => payload ^ offset,
                       };
                       require n == expected;",
        inputs: [(40, 3, 53, 0), (41, 3, 39, 0), (40, 0, 0, DIVISION), (u128::MAX, 0, 0, OVERFLOW), (41, 3, 38, ASSERTION)]
            .into_iter()
            .map(|(value, step, expected, exit_code)| Input {
                arguments: vec![Arg::U128(value), Arg::U128(step), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 4);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized mixed enum fields");
    let after = observe(&fused, &case.inputs, "fused mixed enum fields");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes);
    assert!(after.success_cycles.iter().zip(&direct.success_cycles).all(|(a, b)| a <= b));
}

#[test]
fn constructor_dispatch_shares_one_local_enum_across_match_fields() {
    let case = Case {
        name: "shared_local_pack",
        declarations: "private enum Side { Add(u128), Xor(u128), }
                       private enum Knob { Value(u128), }
                       private enum Plan { Pair(Side, Knob, Knob), }",
        parameters: "witness value: u128, witness step: u128, witness expected: u128",
        helper: "",
        inline: "let n = if (value & 1) == 0 { value + step + step } else { value ^ step ^ step };
                 require n == expected;",
        abstraction: "let side = if (value & 1) == 0 { Side::Add(value) } else { Side::Xor(value) };
                      let knob = Knob::Value(step);
                      let n = match Plan::Pair(side, knob, knob) {
                          Plan::Pair(Side::Add(payload), Knob::Value(first), Knob::Value(second)) => payload + first + second,
                          Plan::Pair(Side::Xor(payload), Knob::Value(first), Knob::Value(second)) => payload ^ first ^ second,
                      };
                      require n == expected;",
        inputs: [(40, 3, 46, 0), (41, 3, 41, 0), (u128::MAX - 1, 1, 0, OVERFLOW), (41, 3, 42, ASSERTION)]
            .into_iter()
            .map(|(value, step, expected, exit_code)| Input {
                arguments: vec![Arg::U128(value), Arg::U128(step), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 4);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized shared local enum");
    let after = observe(&fused, &case.inputs, "fused shared local enum");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes);
    assert!(after.success_cycles.iter().zip(&direct.success_cycles).all(|(a, b)| a <= b));
}

#[test]
fn constructor_dispatch_shares_the_original_snapshot_across_matches() {
    let mut case = Case {
        name: "shared_across_matches",
        declarations: "private enum Plan { Add(u128), Keep(u128), }",
        parameters: "witness value: u128, witness step: u128, witness expected: u128, witness final_base: u128",
        helper: "",
        inline: "let mut base = value;
                 let saved = base;
                 let first = saved + step;
                 base = value + step;
                 let second = saved ^ step;
                 require (first ^ second) == expected;
                 require base == final_base;",
        abstraction: "let mut base = value;
                      let pack = Plan::Add(base);
                      let first = match pack { Plan::Add(x) => x + step, Plan::Keep(x) => x, };
                      base = value + step;
                      let second = match pack { Plan::Add(x) => x ^ step, Plan::Keep(x) => x, };
                      require (first ^ second) == expected;
                      require base == final_base;",
        inputs: [(42, 3, 4, 45, 0), (40, 3, 0, 43, 0), (u128::MAX, 1, 0, 0, OVERFLOW), (42, 3, 5, 45, ASSERTION)]
            .into_iter()
            .map(|(value, step, expected, final_base, exit_code)| Input {
                arguments: vec![Arg::U128(value), Arg::U128(step), Arg::U128(expected), Arg::U128(final_base)],
                exit_code,
            })
            .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    assert_eq!(enum_constructor_count(&ordinary), 1);
    let before = observe(&ordinary, &case.inputs, "materialized shared enum");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    let with_copy = case.abstraction.replace("let second = match pack", "let copy = pack; let second = match copy");
    for abstraction in [case.abstraction, &with_copy] {
        case.abstraction = abstraction;
        let fused = compile_case(&case, true, CompilerDiagnostics::default());
        assert_eq!(enum_constructor_count(&fused), 0);
        let after = observe(&fused, &case.inputs, "shared enum scalar capture");
        assert_eq!(after.exit_codes, before.exit_codes);
        assert_eq!(after.exit_codes, direct.exit_codes);
        assert!(after.text_bytes <= direct.text_bytes);
        assert!(after.success_cycles.iter().zip(&direct.success_cycles).all(|(a, b)| a <= b));
    }
}

#[test]
fn constructor_dispatch_shares_a_dominating_constructor_across_branches() {
    let case = Case {
        name: "shared_across_branches",
        declarations: "private enum Plan { Add(u128), Keep(u128), }",
        parameters: "witness select: bool, witness value: u128, witness step: u128, witness expected: u128",
        helper: "",
        inline: "let selected = if select { value + step } else { value ^ step };
                 require selected == expected;",
        abstraction: "let pack = Plan::Add(value);
                      let selected = if select {
                          match pack { Plan::Add(x) => x + step, Plan::Keep(x) => x, }
                      } else {
                          match pack { Plan::Add(x) => x ^ step, Plan::Keep(x) => x, }
                      };
                      require selected == expected;",
        inputs: [(true, 42, 3, 45, 0), (false, 42, 3, 41, 0), (true, u128::MAX, 1, 0, OVERFLOW), (false, 42, 3, 43, ASSERTION)]
            .into_iter()
            .map(|(select, value, step, expected, exit_code)| Input {
                arguments: vec![Arg::Bool(select), Arg::U128(value), Arg::U128(step), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 1);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized enum before a fork");
    let after = observe(&fused, &case.inputs, "shared enum across a fork");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes);
    assert!(after.success_cycles.iter().zip(&direct.success_cycles).all(|(a, b)| a <= b));
}

#[test]
fn constructor_dispatch_shares_a_runtime_choice_and_captured_payload_across_matches() {
    let case = Case {
        name: "runtime_choice_across_matches",
        declarations: "private enum Plan { Add(u128), Keep(u128), }",
        parameters: "witness select: bool, witness value: u128, witness step: u128, witness expected: u128, witness final_base: u128",
        helper: "",
        inline: "let mut base = value;
                 let saved = base;
                 let first = if select { saved + step } else { saved };
                 base = value + step;
                 let second = if select { saved ^ step } else { saved };
                 require (first ^ second) == expected;
                 require base == final_base;",
        abstraction: "let mut base = value;
                      let pack = if select { Plan::Add(base) } else { Plan::Keep(base) };
                      let first = match pack { Plan::Add(x) => x + step, Plan::Keep(x) => x, };
                      base = value + step;
                      let second = match pack { Plan::Add(x) => x ^ step, Plan::Keep(x) => x, };
                      require (first ^ second) == expected;
                      require base == final_base;",
        inputs: [
            (true, 42, 3, 4, 45, 0),
            (false, 42, 3, 0, 45, 0),
            (true, u128::MAX, 1, 0, 0, OVERFLOW),
            (false, u128::MAX, 1, 0, 0, OVERFLOW),
            (true, 42, 3, 5, 45, ASSERTION),
        ]
        .into_iter()
        .map(|(select, value, step, expected, final_base, exit_code)| Input {
            arguments: vec![Arg::Bool(select), Arg::U128(value), Arg::U128(step), Arg::U128(expected), Arg::U128(final_base)],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 2);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized runtime choice");
    let after = observe(&fused, &case.inputs, "shared runtime choice");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes);
    assert!(after.success_cycles.iter().zip(&direct.success_cycles).all(|(a, b)| a <= b));
}

#[test]
fn constructor_dispatch_reuses_independent_field_choices_across_matches() {
    let case = Case {
        name: "independent_field_choices_across_matches",
        declarations: "private enum Mode { Add(u128), Xor(u128), }
                       private enum Offset { Use(u128), Keep(u128), }
                       private enum Plan { Pair(Mode, Offset), }",
        parameters: "witness add: bool, witness use_offset: bool, witness value: u128, witness step: u128,
                     witness expected: u128, witness final_base: u128",
        helper: "",
        inline: "let mut base = value;
                 let saved = base;
                 let first = if use_offset { if add { saved + step } else { saved ^ step } } else { saved };
                 base = value + step;
                 let second = if use_offset { if add { saved ^ step } else { saved + step } } else { saved };
                 require (first ^ second) == expected;
                 require base == final_base;",
        abstraction: "let mut base = value;
                      let plan = Plan::Pair(
                          if add { Mode::Add(base) } else { Mode::Xor(base) },
                          if use_offset { Offset::Use(step) } else { Offset::Keep(step) },
                      );
                      let first = match plan {
                          Plan::Pair(Mode::Add(x), Offset::Use(n)) => x + n,
                          Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x ^ n,
                          Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                          Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                      };
                      base = value + step;
                      let alias = plan;
                      let second = match alias {
                          Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                          Plan::Pair(Mode::Add(x), Offset::Use(n)) => x ^ n,
                          Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x + n,
                          Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                      };
                      require (first ^ second) == expected;
                      require base == final_base;",
        inputs: [
            (false, false, 42, 3, 0, 45, 0),
            (false, true, 42, 3, 4, 45, 0),
            (true, false, 42, 3, 0, 45, 0),
            (true, true, 42, 3, 4, 45, 0),
            (false, true, u128::MAX, 1, 0, 0, OVERFLOW),
            (true, true, u128::MAX, 1, 0, 0, OVERFLOW),
            (false, false, 42, 3, 0, 46, ASSERTION),
        ]
        .into_iter()
        .map(|(add, use_offset, value, step, expected, base, exit_code)| Input {
            arguments: vec![
                Arg::Bool(add),
                Arg::Bool(use_offset),
                Arg::U128(value),
                Arg::U128(step),
                Arg::U128(expected),
                Arg::U128(base),
            ],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 5);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized independent choices");
    let after = observe(&fused, &case.inputs, "shared independent choices");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes, "{} > {}", after.text_bytes, direct.text_bytes);
    assert!(
        after.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, reference)| actual <= reference),
        "{:?} > {:?}",
        after.success_cycles,
        direct.success_cycles
    );
}

#[test]
fn constructor_dispatch_shares_conditionally_evaluated_products() {
    let wide = (1u128 << 119) | 42;
    let inputs = (0..8)
        .map(|bits| {
            let enabled = bits & 4 != 0;
            let add = bits & 2 != 0;
            let use_offset = bits & 1 != 0;
            (enabled, add, use_offset, wide, if enabled && use_offset { 4 } else { 0 }, wide + 3, 0)
        })
        .chain([
            (false, true, true, u128::MAX, 0, 0, OVERFLOW),
            (true, true, true, u128::MAX, 0, 0, OVERFLOW),
            (true, false, true, wide, 5, wide + 3, ASSERTION),
            (false, false, false, wide, 0, wide + 4, ASSERTION),
        ])
        .map(|(enabled, add, use_offset, value, expected, final_base, exit_code)| Input {
            arguments: vec![
                Arg::Bool(enabled),
                Arg::Bool(add),
                Arg::Bool(use_offset),
                Arg::U128(value),
                Arg::U128(3),
                Arg::U128(expected),
                Arg::U128(final_base),
            ],
            exit_code,
        })
        .collect();
    let case = Case {
        name: "conditionally_evaluated_independent_choices",
        declarations: "private enum Mode { Add(u128), Xor(u128), }
                       private enum Offset { Use(u128), Keep(u128), }
                       private enum Plan { Pair(Mode, Offset), Bypass(u128), }",
        parameters: "witness enabled: bool, witness add: bool, witness use_offset: bool, witness value: u128,
                     witness step: u128, witness expected: u128, witness final_base: u128",
        helper: "",
        inline: "let mut base = value;
                     let saved = base;
                     let first = if enabled && use_offset { if add { saved + step } else { saved ^ step } } else { saved };
                     base = value + step;
                     let second = if enabled && use_offset { if add { saved ^ step } else { saved + step } } else { saved };
                     require (first ^ second) == expected;
                     require base == final_base;",
        abstraction: "let mut base = value;
                     let plan = if enabled { Plan::Pair(
                         if add { Mode::Add(base) } else { Mode::Xor(base) },
                         if use_offset { Offset::Use(step) } else { Offset::Keep(step) },
                     ) } else { Plan::Bypass(base) };
                     let first = match plan {
                         Plan::Pair(Mode::Add(x), Offset::Use(n)) => x + n,
                         Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x ^ n,
                         Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                         Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                         Plan::Bypass(x) => x,
                     };
                     base = value + step;
                     let alias = plan;
                     let second = match alias {
                         Plan::Pair(Mode::Add(x), Offset::Use(n)) => x ^ n,
                         Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x + n,
                         Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                         Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                         Plan::Bypass(x) => x,
                     };
                     require (first ^ second) == expected;
                     require base == final_base;",
        inputs,
    };
    let check_product = |case: &Case<'_>| {
        let ordinary = compile_case(case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
        let fused = compile_case(case, true, CompilerDiagnostics::default());
        assert_eq!(enum_constructor_count(&ordinary), 6);
        assert_eq!(enum_constructor_count(&fused), 0);
        let original = observe(&ordinary, &case.inputs, "conditioned product storage");
        let optimized = observe(&fused, &case.inputs, "conditioned product replay");
        let direct = measure(case, false, CompilerDiagnostics::default());
        assert_eq!(optimized.exit_codes, original.exit_codes);
        assert_eq!(optimized.exit_codes, direct.exit_codes);
        println!(
            "{} {} bytes {:?} cycles (handwritten {} bytes {:?} cycles)",
            case.name, optimized.text_bytes, optimized.success_cycles, direct.text_bytes, direct.success_cycles
        );
        assert!(optimized.text_bytes <= direct.text_bytes, "{} > {}", optimized.text_bytes, direct.text_bytes);
        assert!(
            optimized.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, explicit)| actual <= explicit),
            "{:?} > {:?}",
            optimized.success_cycles,
            direct.success_cycles
        );
    };
    check_product(&case);

    let changed_payload = Case {
        name: "mutable_payload_between_constructor_fields",
        inline: &case
            .inline
            .replace("let first =", "let offset = if enabled { base = base + step; base } else { base }; let first =")
            .replace("saved + step", "saved + offset")
            .replace("saved ^ step", "saved ^ offset"),
        abstraction: &case.abstraction.replace(
            "if use_offset { Offset::Use(step) } else { Offset::Keep(step) }",
            "{ base = base + step; if use_offset { Offset::Use(base) } else { Offset::Keep(step) } }",
        ),
        inputs: case
            .inputs
            .iter()
            .enumerate()
            .map(|(index, input)| {
                let mut arguments = input.arguments.clone();
                if matches!(index, 5 | 7) {
                    arguments[5] = Arg::U128((1 << 120) | 80);
                }
                Input { arguments, exit_code: input.exit_code }
            })
            .collect(),
        ..case
    };
    check_product(&changed_payload);

    let checked = Case {
        name: "conditionally_evaluated_checked_initializer",
        parameters: &format!("{}, witness divisor: u128", case.parameters),
        inline: &case.inline.replace("let saved = base;", "let saved = if enabled && add { base / divisor } else { base };"),
        abstraction: &case.abstraction.replace("Mode::Add(base)", "Mode::Add(base / divisor)"),
        inputs: (0..8)
            .map(|bits| {
                let (enabled, add, use_offset) = (bits & 4 != 0, bits & 2 != 0, bits & 1 != 0);
                let expected = if enabled && use_offset {
                    if add {
                        14
                    } else {
                        4
                    }
                } else {
                    0
                };
                (enabled, add, use_offset, 42, if enabled && add { 2 } else { 0 }, expected, 45, 0)
            })
            .chain([
                (true, true, false, 42, 0, 0, 45, DIVISION),
                (false, true, true, u128::MAX, 0, 0, 0, OVERFLOW),
                (true, true, true, u128::MAX, 0, 0, 0, DIVISION),
            ])
            .map(|(enabled, add, use_offset, value, divisor, expected, final_base, exit_code)| Input {
                arguments: vec![
                    Arg::Bool(enabled),
                    Arg::Bool(add),
                    Arg::Bool(use_offset),
                    Arg::U128(value),
                    Arg::U128(3),
                    Arg::U128(expected),
                    Arg::U128(final_base),
                    Arg::U128(divisor),
                ],
                exit_code,
            })
            .collect(),
        ..case
    };
    check_product(&checked);

    let exclusive = Case {
        name: "conditionally_evaluated_exclusive_initializers",
        inline: &checked.inline.replace(
            "if enabled && add { base / divisor } else { base }",
            "if enabled { if add { base / divisor } else { base + step } } else { base }",
        ),
        abstraction: &checked.abstraction.replace("Mode::Xor(base)", "Mode::Xor(base + step)"),
        inputs: checked.inputs[..8]
            .iter()
            .enumerate()
            .map(|(bits, input)| {
                let mut arguments = input.arguments.clone();
                if bits == 5 {
                    arguments[5] = Arg::U128(30);
                }
                Input { arguments, exit_code: input.exit_code }
            })
            .collect(),
        ..checked
    };
    check_product(&exclusive);

    let separate = Case {
        name: "conditionally_evaluated_separate_initializers",
        parameters: &format!("{}, witness second_divisor: u128", checked.parameters),
        inline: &checked
            .inline
            .replace("let first =", "let offset = if enabled && use_offset { base / second_divisor } else { step }; let first =")
            .replace("saved + step", "saved + offset")
            .replace("saved ^ step", "saved ^ offset"),
        abstraction: &checked.abstraction.replace("Offset::Use(step)", "Offset::Use(base / second_divisor)"),
        inputs: [(4, 0, 0, 0), (5, 3, 28, 0), (7, 3, 56, 0), (7, 0, 0, DIVISION)]
            .into_iter()
            .map(|(bits, divisor, expected, exit_code)| {
                let mut arguments = checked.inputs[bits].arguments.clone();
                arguments[5] = Arg::U128(expected);
                arguments.push(Arg::U128(divisor));
                Input { arguments, exit_code }
            })
            .collect(),
        ..checked
    };
    check_product(&separate);

    let ordered = Case {
        name: "conditionally_evaluated_initializer_error_order",
        inline: &separate.inline.replace("base / second_divisor", "base + step"),
        abstraction: &separate.abstraction.replace("base / second_divisor", "base + step"),
        inputs: [(5, 42, 80, 0), (7, 42, 122, 0), (5, u128::MAX, 0, OVERFLOW), (7, u128::MAX, 0, DIVISION)]
            .into_iter()
            .map(|(bits, value, expected, exit_code)| {
                let mut arguments = checked.inputs[bits].arguments.clone();
                arguments[3] = Arg::U128(value);
                arguments[5] = Arg::U128(expected);
                if exit_code != 0 {
                    arguments[7] = Arg::U128(0);
                }
                arguments.push(Arg::U128(0));
                Input { arguments, exit_code }
            })
            .collect(),
        ..separate
    };
    check_product(&ordered);
}

#[test]
fn constructor_dispatch_captures_mutable_selectors_at_each_decision() {
    let check = |case: &Case<'_>| {
        let original = compile_case(case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
        let fused = compile_case(case, true, CompilerDiagnostics::default());
        assert_eq!(enum_constructor_count(&original), 6);
        assert_eq!(enum_constructor_count(&fused), 0, "{}", case.name);
        let original = observe(&original, &case.inputs, "materialized mutable selector");
        let fused = observe(&fused, &case.inputs, case.name);
        let direct = measure(case, false, CompilerDiagnostics::default());
        assert_eq!(original.exit_codes, direct.exit_codes);
        assert_eq!(fused.exit_codes, direct.exit_codes);
        println!(
            "{} {} bytes {:?} cycles (handwritten {} bytes {:?} cycles)",
            case.name, fused.text_bytes, fused.success_cycles, direct.text_bytes, direct.success_cycles,
        );
        assert!(fused.text_bytes <= direct.text_bytes, "{} > {}", fused.text_bytes, direct.text_bytes);
        assert!(
            fused.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, explicit)| actual <= explicit),
            "{:?} > {:?}",
            fused.success_cycles,
            direct.success_cycles
        );
    };
    let inputs = |expected_value: fn(bool, bool, bool) -> u128| {
        (0..8)
            .map(|bits| {
                let (enabled, add, use_offset) = (bits & 4 != 0, bits & 2 != 0, bits & 1 != 0);
                (enabled, add, use_offset, 42, 2, expected_value(enabled, add, use_offset), 45, 0)
            })
            .chain([
                (false, true, true, 42, 0, 0, 45, 0),
                (true, true, true, u128::MAX, 0, 0, 0, DIVISION),
                (false, true, true, u128::MAX, 0, 0, 0, OVERFLOW),
            ])
            .map(|(enabled, add, use_offset, value, divisor, expected, final_base, exit_code)| Input {
                arguments: vec![
                    Arg::Bool(enabled),
                    Arg::Bool(add),
                    Arg::Bool(use_offset),
                    Arg::U128(value),
                    Arg::U128(3),
                    Arg::U128(expected),
                    Arg::U128(final_base),
                    Arg::U128(divisor),
                ],
                exit_code,
            })
            .collect()
    };
    let case = Case {
        name: "mutable_selector_between_constructor_fields",
        declarations: "private enum Mode { Add(u128), Xor(u128), }
                       private enum Offset { Use(u128), Keep(u128), }
                       private enum Plan { Pair(Mode, Offset), Bypass(u128), }",
        parameters: "witness enabled: bool, witness add: bool, witness use_offset: bool, witness value: u128,
                     witness step: u128, witness expected: u128, witness final_base: u128, witness divisor: u128",
        helper: "",
        inline: "let mut base = value;
                         let mut apply_offset = use_offset;
                         let saved = if enabled && add { apply_offset = !apply_offset; base / divisor } else { base };
                         let first = if enabled && apply_offset { if add { saved + step } else { saved ^ step } } else { saved };
                         base = value + step;
                         let second = if enabled && apply_offset { if add { saved ^ step } else { saved + step } } else { saved };
                         require (first ^ second) == expected;
                         require base == final_base;
                         let expected_offset = if enabled && add { !use_offset } else { use_offset };
                         require apply_offset == expected_offset;",
        abstraction: "let mut base = value;
                         let mut apply_offset = use_offset;
                         let plan = if enabled { Plan::Pair(
                             if add { Mode::Add({ apply_offset = !apply_offset; base / divisor }) } else { Mode::Xor(base) },
                             if apply_offset { Offset::Use(step) } else { Offset::Keep(step) },
                         ) } else { Plan::Bypass(base) };
                         let first = match plan {
                             Plan::Pair(Mode::Add(x), Offset::Use(n)) => x + n,
                             Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x ^ n,
                             Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                             Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                             Plan::Bypass(x) => x,
                         };
                         base = value + step;
                         let second = match plan {
                             Plan::Pair(Mode::Add(x), Offset::Use(n)) => x ^ n,
                             Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x + n,
                             Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                             Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                             Plan::Bypass(x) => x,
                         };
                         require (first ^ second) == expected;
                         require base == final_base;
                         let expected_offset = if enabled && add { !use_offset } else { use_offset };
                         require apply_offset == expected_offset;",
        inputs: inputs(|enabled, add, use_offset| match (enabled, add, use_offset) {
            (true, true, false) => 14,
            (true, false, true) => 4,
            _ => 0,
        }),
    };
    check(&case);

    let after_first = |body: &str| {
        body.replace("base = value + step;", "base = value + step; apply_offset = !apply_offset;")
            .replace("require apply_offset == expected_offset;", "require apply_offset != expected_offset;")
    };
    let changed_between_matches = Case {
        name: "mutable_selector_between_matches",
        inline: &after_first(case.inline)
            .replace("enabled && apply_offset", "enabled && selected_offset")
            .replace("let first =", "let selected_offset = apply_offset; let first ="),
        abstraction: &after_first(case.abstraction),
        ..case
    };
    check(&changed_between_matches);

    let reused_selector = Case {
        name: "one_selector_read_before_and_after_mutation",
        inline: &case
            .inline
            .replace("let saved =", "let selected_mode = apply_offset; let saved =")
            .replace("enabled && add {", "enabled && use_offset {")
            .replace("if add {", "if selected_mode {")
            .replace("apply_offset = !apply_offset;", "apply_offset = add;")
            .replace("{ !use_offset } else", "{ add } else"),
        abstraction: &case
            .abstraction
            .replace("if add {", "if apply_offset {")
            .replace("apply_offset = !apply_offset;", "apply_offset = add;")
            .replace("enabled && add { !use_offset }", "enabled && use_offset { add }"),
        inputs: inputs(|enabled, other, first| if enabled && other && first { 14 } else { 0 }),
        ..case
    };
    check(&reused_selector);
}

#[test]
fn constructor_dispatch_folds_scalar_comparisons_until_a_join_changes_the_value() {
    let value = (1u128 << 100) | 43;
    for mutation in ["", "if changed { current = current ^ 1; }"] {
        let mut inputs = [(false, false), (false, true), (true, false), (true, true)]
            .into_iter()
            .map(|(enabled, changed)| Input {
                arguments: vec![
                    Arg::Bool(enabled),
                    Arg::Bool(changed),
                    Arg::U128(value),
                    Arg::U128(3),
                    Arg::U128(if enabled { value + 3 } else { value }),
                    Arg::U128(if enabled && (!changed || mutation.is_empty()) { value ^ 3 } else { value }),
                ],
                exit_code: 0,
            })
            .collect::<Vec<_>>();
        inputs.push(Input {
            arguments: vec![Arg::Bool(true), Arg::Bool(true), Arg::U128(u128::MAX), Arg::U128(1), Arg::U128(0), Arg::U128(0)],
            exit_code: OVERFLOW,
        });
        let case = Case {
            name: "compare_captured_scalar_at_join",
            declarations: "private enum Plan { Read(u128), Skip(u128), }",
            parameters: "witness enabled: bool, witness changed: bool, witness value: u128,
                         witness step: u128, witness expected_first: u128, witness expected_second: u128",
            helper: "",
            inline: &format!(
                "let first = if enabled {{ value + step }} else {{ value }};
                 let mut current = value;
                 {mutation}
                 let second = if enabled && value <= current {{ value ^ step }} else {{ value }};
                 require first == expected_first;
                 require second == expected_second;"
            ),
            abstraction: &format!(
                "let mut current = value;
                 let plan = if enabled {{ Plan::Read(current) }} else {{ Plan::Skip(value) }};
                 let first = match plan {{
                     Plan::Read(original) => if original <= current {{ value + step }} else {{ original }},
                     Plan::Skip(original) => original,
                 }};
                 {mutation}
                 let second = match plan {{
                     Plan::Read(original) => if original > current {{ original }} else {{ value ^ step }},
                     Plan::Skip(original) => original,
                 }};
                 require first == expected_first;
                 require second == expected_second;"
            ),
            inputs,
        };
        let standard = CompilerDiagnostics::default();
        let fused = compile_case(&case, true, standard);
        assert_eq!(enum_constructor_count(&fused), 0);
        let record = fused.verified_lowering_record.as_ref().unwrap();
        let entry = record.typed_semantics.entries.iter().find(|entry| entry.name == "verify").unwrap();
        let comparisons = |name: &str| {
            entry
                .blocks
                .iter()
                .flat_map(|block| &block.operations)
                .filter(|op| matches!(&op.detail, cellscript_artifact_checker::TypedSemanticOperationDetail::BinaryOperator { operator } if operator == name))
                .count()
        };
        assert_eq!(comparisons("le"), 0, "the captured value agrees before the join");
        assert_eq!(comparisons("gt"), usize::from(!mutation.is_empty()), "one predecessor changes the current value");
        let optimized = observe(&fused, &case.inputs, case.name);
        let direct = measure(&case, false, standard);
        assert_eq!(optimized.exit_codes, direct.exit_codes);
    }
}

#[test]
fn constructor_dispatch_shares_stable_payloads_with_distinct_mutable_reads() {
    let wide = (1u128 << 100) | 42;
    let inputs = (0..8)
        .map(|bits| {
            let (enabled, left, right) = (bits & 4 != 0, bits & 2 != 0, bits & 1 != 0);
            let value = if enabled && left {
                if right {
                    wide / 2
                } else {
                    wide ^ 3
                }
            } else {
                wide
            };
            let (first, second) = match (enabled && right, left) {
                (true, true) => (value + (value + 3), value ^ (value + 3)),
                (true, false) => (value ^ (value + 3), value + (value + 3)),
                (false, _) => (value, value),
            };
            (enabled, left, right, wide, first, second, 2, 0)
        })
        .chain([(true, true, true, u128::MAX, 0, 0, 0, DIVISION), (true, false, true, u128::MAX, 0, 0, 0, OVERFLOW)])
        .map(|(enabled, left, right, value, first, second, divisor, exit_code)| Input {
            arguments: vec![
                Arg::Bool(enabled),
                Arg::Bool(left),
                Arg::Bool(right),
                Arg::U128(value),
                Arg::U128(3),
                Arg::U128(first),
                Arg::U128(second),
                Arg::U128(divisor),
            ],
            exit_code,
        })
        .collect();
    let case = Case {
        name: "mutable_payload_read_sites",
        declarations: "private enum Mode { Add(u128), Xor(u128), }
                       private enum Offset { Use(u128), Keep(u128), }
                       private enum Plan { Pair(Mode, Offset), Bypass(u128), }",
        parameters: "witness enabled: bool, witness left: bool, witness right: bool, witness value: u128,
                     witness step: u128, witness expected_first: u128, witness expected_second: u128, witness divisor: u128",
        helper: "",
        inline: "let first_value = if enabled && left { if right { value / divisor } else { value ^ step } } else { value };
                 let second_value = if enabled && right { first_value + step } else { step };
                 let first = if enabled && right { if left { first_value + second_value } else { first_value ^ second_value } }
                             else { first_value };
                 let second = if enabled && right { if left { first_value ^ second_value } else { first_value + second_value } }
                              else { first_value };
                 require first == expected_first;
                 require second == expected_second;",
        abstraction: "let plan = if enabled {
                          let mut payload = value;
                          Plan::Pair(
                              if left {
                                  if right { payload = value / divisor; } else { payload = value ^ step; }
                                  Mode::Add(payload)
                              } else { Mode::Xor(value) },
                              if right { payload = payload + step; Offset::Use(payload) } else { Offset::Keep(step) },
                          )
                      } else { Plan::Bypass(value) };
                      let first = match plan {
                          Plan::Pair(Mode::Add(x), Offset::Use(n)) => x + n,
                          Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x ^ n,
                          Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                          Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                          Plan::Bypass(x) => x,
                      };
                      let second = match plan {
                          Plan::Pair(Mode::Add(x), Offset::Use(n)) => x ^ n,
                          Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x + n,
                          Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                          Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                          Plan::Bypass(x) => x,
                      };
                      require first == expected_first;
                      require second == expected_second;",
        inputs,
    };
    let standard = CompilerDiagnostics::default();
    let fused = compile_case(&case, true, standard);
    assert_eq!(enum_constructor_count(&fused), 0);
    let record = fused.verified_lowering_record.as_ref().unwrap();
    let entry = record.typed_semantics.entries.iter().find(|entry| entry.name == "verify").unwrap();
    let start = entry.blocks.iter().find(|block| block.id == entry.entry_block).unwrap();
    let value = entry.params.iter().find(|parameter| parameter.name == "value").unwrap();
    let payload = entry.locals.iter().find(|local| local.name == "payload").unwrap();
    for operation in ["div", "bit-xor"] {
        assert!(
            entry.blocks.iter().flat_map(|block| &block.operations).any(|op| {
                op.destinations == [payload.id]
                    && matches!(&op.detail, cellscript_artifact_checker::TypedSemanticOperationDetail::BinaryOperator { operator }
                        if operator == operation)
            }),
            "{operation} writes into payload without a temporary result copy"
        );
    }
    let capture = start
        .operations
        .iter()
        .find(|op| op.opcode == "move" && op.operands[0].local == Some(value.binding_id))
        .expect("stable witness value initializes the shared capture");
    assert!(
        entry
            .blocks
            .iter()
            .filter(|block| block.id != start.id)
            .flat_map(|block| &block.operations)
            .any(|op| { op.opcode == "move" && op.destinations == capture.destinations && op.operands[0].local == Some(payload.id) }),
        "the path-specific constructor read updates the shared capture"
    );
    let enabled = entry.params.iter().find(|parameter| parameter.name == "enabled").unwrap().binding_id;
    let tests_of_enabled = entry
        .blocks
        .iter()
        .flat_map(|block| &block.operations)
        .filter(|op| op.opcode == "branch-condition" && op.operands[0].local == Some(enabled))
        .count();
    assert_eq!(tests_of_enabled, 1, "the constructor's decision also routes both match consumers");
    let optimized = observe(&fused, &case.inputs, "shared stable payload and mutable reads");
    let direct = measure(&case, false, standard);
    assert_eq!(optimized.exit_codes, direct.exit_codes);
    assert!(optimized.text_bytes <= direct.text_bytes);
    assert!(optimized.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, reference)| actual <= reference));

    let carry_values = |body: &str| {
        let (kernel, _) = body.split_once("require first == expected_first;").unwrap();
        let kernel = kernel.replace(" value", " current").replace("(value)", "(current)");
        format!(
            "let mut current = value;
             let mut previous = value;
             let mut checksum = 0 as u128;
             for iteration in 0..rounds {{
                 if iteration == skip {{ continue; }}
                 let saved = current;
                 current = current + step;
                 {kernel}
                 checksum = checksum ^ (current ^ previous) ^ first ^ second;
                 previous = saved;
                 if iteration == stop {{ break; }}
             }}
             require checksum == expected_first;
             require current == expected_second;"
        )
    };
    let carried = Case {
        name: "mutable_payloads_carried_across_loop",
        parameters: &format!("{}, witness rounds: u64, witness skip: u64, witness stop: u64", case.parameters),
        inline: &carry_values(case.inline),
        abstraction: &carry_values(case.abstraction),
        inputs: [
            (wide, 0, 0, 99, 99, 0),
            (wide, 2, 1, 99, 99, 0),
            (wide, 2, 3, 99, 99, 0),
            (wide, 2, 4, 1, 99, 0),
            (wide, 2, 4, 99, 1, 0),
            (wide, 2, 4, 1, 99, ASSERTION),
            (wide, 0, 3, 0, 99, DIVISION),
            (u128::MAX, 0, 3, 0, 99, OVERFLOW),
        ]
        .into_iter()
        .map(|(value, divisor, rounds, skip, stop, exit_code)| {
            let mut current = value;
            let mut previous = value;
            let mut checksum = 0;
            if matches!(exit_code, 0 | ASSERTION) {
                for iteration in 0..rounds {
                    if iteration == skip {
                        continue;
                    }
                    let saved = current;
                    current += 3;
                    let base = current / divisor;
                    let offset = base + 3;
                    checksum ^= (current ^ previous) ^ (base + offset) ^ (base ^ offset);
                    previous = saved;
                    if iteration == stop {
                        break;
                    }
                }
                if exit_code == ASSERTION {
                    checksum ^= 1 << 92;
                }
            }
            Input {
                arguments: vec![
                    Arg::Bool(true),
                    Arg::Bool(true),
                    Arg::Bool(true),
                    Arg::U128(value),
                    Arg::U128(3),
                    Arg::U128(checksum),
                    Arg::U128(current),
                    Arg::U128(divisor),
                    Arg::U64(rounds),
                    Arg::U64(skip),
                    Arg::U64(stop),
                ],
                exit_code,
            }
        })
        .collect(),
        ..case
    };
    let fused = compile_case(&carried, true, standard);
    assert_eq!(enum_constructor_count(&fused), 0);
    let optimized = observe(&fused, &carried.inputs, "distinct mutable payloads across iterations");
    let direct = measure(&carried, false, standard);
    assert_eq!(optimized.exit_codes, direct.exit_codes);
    assert!(optimized.text_bytes <= direct.text_bytes, "{} > {}", optimized.text_bytes, direct.text_bytes);
    assert!(
        optimized.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, reference)| actual <= reference),
        "{:?} > {:?}",
        optimized.success_cycles,
        direct.success_cycles
    );
}

#[test]
fn constructor_dispatch_preserves_conditional_collection_lifetimes_across_matches() {
    use cellscript_artifact_checker::{allocated_values::Operation, TypedSemanticOperationDetail};

    enum Preparation {
        Plain,
        Branch,
        Narrowing,
        GuardBeforeRead,
        GuardBeforePack,
        Loop,
        GuardedLoop,
    }

    for (name, adjustment, borrows, preparation) in [
        ("conditional_owned_collection", "let adjustment = temp.values[index];", 0, Preparation::Plain),
        (
            "conditional_borrowed_collection",
            "let mut adjustment = 0 as u64; borrow temp as view { adjustment = view.values[index]; }",
            1,
            Preparation::Plain,
        ),
        (
            "conditional_collection_with_branch_in_loan",
            "let mut adjustment = 0 as u64;
             borrow temp as view {
                 if use_offset { adjustment = view.values[index]; } else { adjustment = view.values[0]; }
             }",
            1,
            Preparation::Branch,
        ),
        (
            "conditional_collection_with_failing_preparation_edge",
            "let mut adjustment = 0 as u64;
             borrow temp as view {
                 if use_offset {
                     let narrow = index as u8;
                     adjustment = view.values[narrow as u64];
                 } else {
                     adjustment = view.values[0];
                 }
             }",
            1,
            Preparation::Narrowing,
        ),
        (
            "conditional_collection_with_require_in_loan",
            "let mut adjustment = 0 as u64;
             borrow temp as view {
                 if use_offset { require index < 2; adjustment = view.values[index]; } else { adjustment = view.values[0]; }
             }",
            1,
            Preparation::GuardBeforeRead,
        ),
        (
            "conditional_collection_with_require_before_pack",
            "let mut adjustment = 0 as u64;
             borrow temp as view {
                 if use_offset { adjustment = view.values[index]; } else { adjustment = view.values[0]; }
             }",
            1,
            Preparation::GuardBeforePack,
        ),
        (
            "conditional_collection_with_loop_in_loan",
            "let mut adjustment = 0 as u64;
             borrow temp as view {
                 let mut cursor = 0 as u64;
                 while cursor < index {
                     adjustment = view.values[cursor];
                     cursor = cursor + 1;
                 }
             }",
            1,
            Preparation::Loop,
        ),
        (
            "conditional_collection_with_guarded_loop_in_loan",
            "let mut adjustment = 0 as u64;
             borrow temp as view {
                 let mut cursor = 0 as u64;
                 while cursor < index {
                     require cursor < 3;
                     if use_offset { adjustment = view.values[cursor]; } else { adjustment = view.values[0]; }
                     cursor = cursor + 1;
                 }
             }",
            1,
            Preparation::GuardedLoop,
        ),
    ] {
        let read_guard = matches!(preparation, Preparation::GuardBeforeRead);
        let pack_guard = matches!(preparation, Preparation::GuardBeforePack);
        let narrowing = matches!(preparation, Preparation::Narrowing);
        let guarded_loop = matches!(preparation, Preparation::GuardedLoop);
        let looping = matches!(preparation, Preparation::Loop | Preparation::GuardedLoop);
        let branching = !matches!(preparation, Preparation::Plain | Preparation::Loop);
        let before_pack = if pack_guard { "require index < 2;" } else { "" };
        let second_element = if looping { "temp.values.push(3);" } else { "" };
        let initializer = format!(
            "let quotient = base / divisor;
             let mut temp = Work::new();
             temp.values.push(1);
             {second_element}
             {adjustment}
             temp.drop();
             {before_pack}
             quotient + (adjustment as u128)"
        );
        let bounds = CellScriptRuntimeError::CollectionBoundsInvalid as i64;
        let inputs = if looping {
            vec![
                (false, true, true, 0, 4, 0, 0),
                (true, false, true, 0, 4, 4, 0),
                (true, true, true, 2, 0, 14, 0),
                (true, true, true, 2, 1, 12, 0),
                (true, true, true, 2, 2, 0, 0),
                (true, true, true, 0, 4, 0, DIVISION),
                (true, true, true, 2, 4, 0, bounds),
                (true, true, false, 2, 3, 0, if guarded_loop { 0 } else { bounds }),
                (true, true, false, 2, 4, 0, if guarded_loop { ASSERTION } else { bounds }),
                (true, true, true, 2, 2, 14, ASSERTION),
            ]
        } else {
            vec![
                (false, true, true, 0, 1, 0, 0),
                (true, false, true, 0, 1, 4, 0),
                (true, true, true, 2, 0, 12, 0),
                (true, true, false, 2, 0, 0, 0),
                (true, true, true, 0, 1, 0, DIVISION),
                (true, true, true, 0, 256, 0, DIVISION),
                (true, true, true, 2, 1, 0, bounds),
                (
                    true,
                    true,
                    true,
                    2,
                    256,
                    0,
                    if narrowing {
                        CellScriptRuntimeError::NumericOrDiscriminantInvalid as i64
                    } else if read_guard {
                        ASSERTION
                    } else {
                        bounds
                    },
                ),
                (true, true, false, 2, 1, 0, if branching { 0 } else { bounds }),
                (
                    true,
                    true,
                    false,
                    2,
                    256,
                    0,
                    if pack_guard {
                        ASSERTION
                    } else if branching {
                        0
                    } else {
                        bounds
                    },
                ),
                (true, true, true, 2, 0, 13, ASSERTION),
            ]
        };
        let case = Case {
            name,
            declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u64> { items: 2 }, }
                           private enum Mode { Add(u128), Xor(u128), }
                           private enum Offset { Use(u128), Keep(u128), }
                           private enum Plan { Pair(Mode, Offset), Bypass(u128), }",
            parameters: "witness enabled: bool, witness add: bool, witness use_offset: bool, witness value: u128,
                         witness step: u128, witness expected: u128, witness final_base: u128, witness divisor: u128,
                         witness index: u64",
            helper: "",
            inline: &format!(
                "let mut base = value;
                 let saved = if enabled && add {{ {initializer} }} else {{ base }};
                 let first = if enabled && use_offset {{ if add {{ saved + step }} else {{ saved ^ step }} }} else {{ saved }};
                 base = value + step;
                 let second = if enabled && use_offset {{ if add {{ saved ^ step }} else {{ saved + step }} }} else {{ saved }};
                 require (first ^ second) == expected;
                 require base == final_base;"
            ),
            abstraction: &format!(
                "let mut base = value;
                 let plan = if enabled {{ Plan::Pair(
                     if add {{ Mode::Add({{ {initializer} }}) }} else {{ Mode::Xor(base) }},
                     if use_offset {{ Offset::Use(step) }} else {{ Offset::Keep(step) }},
                 ) }} else {{ Plan::Bypass(base) }};
                 let first = match plan {{
                     Plan::Pair(Mode::Add(x), Offset::Use(n)) => x + n,
                     Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x ^ n,
                     Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                     Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                     Plan::Bypass(x) => x,
                 }};
                 base = value + step;
                 let alias = plan;
                 let second = match alias {{
                     Plan::Pair(Mode::Add(x), Offset::Use(n)) => x ^ n,
                     Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x + n,
                     Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                     Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                     Plan::Bypass(x) => x,
                 }};
                 require (first ^ second) == expected;
                 require base == final_base;"
            ),
            inputs: inputs
                .into_iter()
                .map(|(enabled, add, use_offset, divisor, index, expected, exit_code)| Input {
                    arguments: vec![
                        Arg::Bool(enabled),
                        Arg::Bool(add),
                        Arg::Bool(use_offset),
                        Arg::U128(42),
                        Arg::U128(3),
                        Arg::U128(expected),
                        Arg::U128(45),
                        Arg::U128(divisor),
                        Arg::U64(index),
                    ],
                    exit_code,
                })
                .collect(),
        };
        let original = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
        let fused = compile_case(&case, true, CompilerDiagnostics::default());
        assert_eq!(enum_constructor_count(&original), 6);
        assert_eq!(enum_constructor_count(&fused), 0, "{name}");
        if read_guard || pack_guard || guarded_loop {
            let statement = if guarded_loop { "require cursor < 3" } else { "require index < 2" };
            let original_claims = &original.verified_lowering_record.as_ref().unwrap().typed_semantics.foundation.claims;
            let fused_claims = &fused.verified_lowering_record.as_ref().unwrap().typed_semantics.foundation.claims;
            let original_guard = original_claims.iter().find(|claim| claim.statement == statement).unwrap();
            let fused_guard = fused_claims.iter().find(|claim| claim.statement == statement).unwrap();
            assert_eq!(original_guard, fused_guard, "{name} claim binding");
        }
        if looping {
            let [original_entry, fused_entry] = [&original, &fused].map(|result| {
                result
                    .verified_lowering_record
                    .as_ref()
                    .unwrap()
                    .typed_semantics
                    .entries
                    .iter()
                    .find(|entry| entry.name == "verify")
                    .unwrap()
            });
            assert_eq!(original_entry.borrows, fused_entry.borrows, "{name} loan positions");
            let [loan] = original_entry.borrows.as_slice() else { panic!("{name} expected one loan") };
            let mut visited = std::collections::HashSet::new();
            let mut pending = vec![loan.start_block];
            while let Some(id) = pending.pop() {
                if Some(id) == loan.end_block || !visited.insert(id) {
                    continue;
                }
                let before = original_entry.blocks.iter().find(|block| block.id == id).unwrap();
                let after = fused_entry.blocks.iter().find(|block| block.id == id).unwrap();
                assert_eq!(before.successors, after.successors, "{name} loan edges in block {id}");
                assert_eq!(before.terminator, after.terminator, "{name} terminator in block {id}");
                assert_eq!(before.runtime_error, after.runtime_error, "{name} runtime exit in block {id}");
                let mut retained = after.operations.iter().peekable();
                for op in &before.operations {
                    if retained.next_if(|next| next.opcode == op.opcode && next.detail == op.detail).is_none() {
                        assert!(
                            op.opcode == "move"
                                && matches!(op.operands.as_slice(), [source] if source.local.is_some()
                                    && matches!(source.ty.as_str(), "bool" | "u8" | "u16" | "u32" | "i32" | "u64" | "u128")),
                            "{name} removes {} in loan block {id}",
                            op.opcode
                        );
                    }
                }
                assert!(retained.next().is_none(), "{name} adds operations in loan block {id}");
                pending.extend(&before.successors);
            }
        }
        for result in [&original, &fused] {
            let entries = &result.verified_lowering_record.as_ref().unwrap().typed_semantics.entries;
            let entry = entries.iter().find(|entry| entry.name == "verify").unwrap();
            assert_eq!(entry.borrows.len(), borrows);
            let mut operations = entry
                .blocks
                .iter()
                .flat_map(|block| &block.operations)
                .filter_map(|operation| {
                    if let TypedSemanticOperationDetail::AllocatedValue { operation, .. } = &operation.detail {
                        Some(*operation)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            let mut expected = vec![Operation::New, Operation::Push];
            if looping {
                expected.push(Operation::Push);
            }
            expected.push(Operation::Get);
            if branching {
                expected.push(Operation::Get);
            }
            expected.push(Operation::Drop);
            if looping {
                // Layout can place the loan exit before its body blocks.
                operations.sort_by_key(|op| *op as u8);
                expected.sort_by_key(|op| *op as u8);
            }
            assert_eq!(operations, expected);
        }

        let original = observe(&original, &case.inputs, "materialized conditional collection");
        let fused = observe(&fused, &case.inputs, name);
        let direct = measure(&case, false, CompilerDiagnostics::default());
        assert_eq!(original.exit_codes, direct.exit_codes);
        assert_eq!(fused.exit_codes, direct.exit_codes);
        println!(
            "{name} {} bytes {:?} cycles (handwritten {} bytes {:?} cycles)",
            fused.text_bytes, fused.success_cycles, direct.text_bytes, direct.success_cycles
        );
        assert!(fused.text_bytes <= direct.text_bytes, "{name}");
        assert!(fused.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, explicit)| actual <= explicit), "{name}");
    }
}

#[test]
fn constructor_dispatch_keeps_ordinary_calls_in_converging_initializers() {
    let high = 1_u128 << 99;
    let bounds = CellScriptRuntimeError::CollectionBoundsInvalid as i64;
    for (name, argument_type, argument, first_result, result, result_type, projection, setup) in [
        ("converging_scalar_calls", "value: u128, divisor: u128", "base, divisor", "value / divisor", "result", "u128", "", ""),
        (
            "converging_borrowed_record_calls",
            "setup: &Setup",
            "&setup",
            "setup.value / setup.divisor",
            "result",
            "u128",
            "",
            "let setup = new Setup { value: base, divisor: divisor };",
        ),
        (
            "converging_owned_record_calls",
            "setup: Setup",
            "new Setup { value: base, divisor: divisor }",
            "setup.value / setup.divisor",
            "result",
            "u128",
            "",
            "",
        ),
        (
            "converging_record_results",
            "value: u128, divisor: u128",
            "base, divisor",
            "value / divisor",
            "new Setup { value: result, divisor: divisor }",
            "Setup",
            ".value",
            "",
        ),
    ] {
        let initializer = format!(
            "if index == 5 {{ return; }}
             let quotient = if use_offset {{ prepare({argument}, index){projection} }} else {{ prepare({argument}, 0){projection} }};
             let mut temp = Work::new();
             temp.values.push(1);
             temp.values.push(2);
             let mut adjustment = 0 as u64;
             borrow temp as view {{
                 let mut cursor = 0 as u64;
                 while cursor < index {{ adjustment = view.values[cursor]; cursor = cursor + 1; }}
             }}
             temp.drop();
             quotient + (adjustment as u128)"
        );
        let case = Case {
            name,
            declarations: &format!(
                "collections Work {{ limits {{ bytes: 512, allocations: 4 }}, values: Vec<u64> {{ items: 2 }}, }}
                           private struct Setup {{ value: u128, divisor: u128, }}
                           private enum Mode {{ Add(u128), Xor(u128), }}
                           private enum Offset {{ Use(u128), Keep(u128), }}
                           private enum Plan {{ Pair(Mode, Offset), Bypass(u128), }}
                 private fn prepare({argument_type}, rounds: u64) -> {result_type} {{
                     let mut result = {first_result};
                     let mut i = 0 as u64;
                     while i < rounds {{
                         if (i & 1) == 0 {{ result = result + 1; }} else {{ result = result ^ 1; }}
                         if (i & 2) == 0 {{ result = result ^ 3; }} else {{ result = result + 1; }}
                         i = i + 1;
                     }}
                     {result}
                 }}"
            ),
            parameters: "witness enabled: bool, witness add: bool, witness use_offset: bool, witness value: u128, witness step: u128,
                         witness expected_first: u128, witness expected_delta: u128, witness final_base: u128, witness divisor: u128,
                         witness index: u64",
            helper: "",
            inline: &format!(
                "let mut base = value;
                 {setup}
                 let saved = if enabled && add {{ {initializer} }} else {{ base }};
                 let first = if enabled && use_offset {{ if add {{ saved + step }} else {{ saved ^ step }} }} else {{ saved }};
                 base = value + step;
                 let second = if enabled && use_offset {{ if add {{ saved ^ step }} else {{ saved + step }} }} else {{ saved }};
                 require first == expected_first;
                 require (first ^ second) == expected_delta;
                 require base == final_base;"
            ),
            abstraction: &format!(
                "let mut base = value;
                 {setup}
                 let plan = if enabled {{ Plan::Pair(
                     if add {{ Mode::Add({{ {initializer} }}) }} else {{ Mode::Xor(base) }},
                     if use_offset {{ Offset::Use(step) }} else {{ Offset::Keep(step) }},
                 ) }} else {{ Plan::Bypass(base) }};
                 let first = match plan {{
                     Plan::Pair(Mode::Add(x), Offset::Use(n)) => x + n,
                     Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x ^ n,
                     Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                     Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                     Plan::Bypass(x) => x,
                 }};
                 base = value + step;
                 let second = match plan {{
                     Plan::Pair(Mode::Add(x), Offset::Use(n)) => x ^ n,
                     Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x + n,
                     Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                     Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                     Plan::Bypass(x) => x,
                 }};
                 require first == expected_first;
                 require (first ^ second) == expected_delta;
                 require base == final_base;"
            ),
            inputs: [
                (false, true, true, 42, 0, 4, 42, 0, 0),
                (true, false, true, 42, 0, 4, 41, 4, 0),
                (true, true, true, 42, 2, 0, 24, 14, 0),
                (true, true, true, 42, 2, 1, 25, 12, 0),
                (true, true, true, 42, 2, 2, 28, 6, 0),
                (true, true, false, 42, 2, 2, 23, 0, 0),
                (true, true, true, 2 * high + 42, 2, 1, high + 25, 12, 0),
                (true, true, true, 42, 0, 5, 0, 0, 0),
                (true, true, true, 42, 0, 4, 0, 0, DIVISION),
                (true, true, true, 42, 2, 4, 0, 0, bounds),
                (true, true, true, 42, 2, 1, 0, 12, ASSERTION),
            ]
            .into_iter()
            .map(|(enabled, add, use_offset, value, divisor, index, first, delta, exit_code)| Input {
                arguments: vec![
                    Arg::Bool(enabled),
                    Arg::Bool(add),
                    Arg::Bool(use_offset),
                    Arg::U128(value),
                    Arg::U128(3),
                    Arg::U128(first),
                    Arg::U128(delta),
                    Arg::U128(value + 3),
                    Arg::U128(divisor),
                    Arg::U64(index),
                ],
                exit_code,
            })
            .collect(),
        };
        let original = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
        let fused = compile_case(&case, true, CompilerDiagnostics::default());
        assert_eq!(enum_constructor_count(&original), 6, "{name}");
        assert_eq!(enum_constructor_count(&fused), 0, "{name}");
        let [before_entry, after_entry] = [&original, &fused].map(|artifact| {
            artifact
                .verified_lowering_record
                .as_ref()
                .unwrap()
                .typed_semantics
                .entries
                .iter()
                .find(|entry| entry.name == "verify")
                .unwrap()
        });
        let call_sites = |entry: &cellscript_artifact_checker::TypedSemanticEntry| {
            entry
                .blocks
                .iter()
                .flat_map(|block| {
                    block
                        .operations
                        .iter()
                        .enumerate()
                        .filter(|(_, op)| op.call.as_ref().is_some_and(|call| call.target == "prepare"))
                        .map(|(index, _)| {
                            // A dead copy can change the operation index. Keep
                            // the call in its block with the same checked and
                            // aggregate preparation in the same order.
                            let preparation = block.operations[..index]
                                .iter()
                                .filter(|prior| prior.opcode != "move")
                                .map(|prior| (prior.opcode.clone(), prior.detail.clone()))
                                .collect::<Vec<_>>();
                            (block.id, preparation)
                        })
                })
                .collect::<Vec<_>>()
        };
        let original_sites = call_sites(before_entry);
        assert_eq!(original_sites.len(), 2, "{name}");
        assert_eq!(original_sites, call_sites(after_entry), "{name}");
        assert_eq!(before_entry.borrows, after_entry.borrows, "{name}");
        let original = observe(&original, &case.inputs, "materialized enum with converging calls");
        let fused = observe(&fused, &case.inputs, name);
        let explicit = measure(&case, false, CompilerDiagnostics::default());
        assert_eq!(fused.exit_codes, original.exit_codes, "{name}");
        assert_eq!(fused.exit_codes, explicit.exit_codes, "{name}");
        println!(
            "{name} {} bytes {:?} cycles (handwritten {} bytes {:?} cycles)",
            fused.text_bytes, fused.success_cycles, explicit.text_bytes, explicit.success_cycles
        );
        assert!(fused.text_bytes <= explicit.text_bytes, "{name}");
        assert!(fused.success_cycles.iter().zip(&explicit.success_cycles).all(|(actual, direct)| actual <= direct), "{name}");
    }
}

#[test]
fn constructor_dispatch_retains_borrowed_collection_arguments() {
    let bounds = CellScriptRuntimeError::CollectionBoundsInvalid as i64;
    for (name, enter, leave, left, right, calculation) in [
        (
            "converging_lexical_collection_calls",
            "borrow left as left_view { borrow right as right_view {",
            "} }",
            "left_view",
            "right_view",
            "result + ((work.values[0] as u128) ^ 1)",
        ),
        (
            "converging_implicit_collection_calls",
            "",
            "",
            "&left",
            "&right",
            "borrow work as forwarded { return result + ((forwarded.values[0] as u128) ^ 1); }",
        ),
    ] {
        let read_owner = if enter.is_empty() { "left" } else { "left_view" };
        let initializer = format!(
            "if index == 5 {{ return; }}
             let mut left = Work::new();
             left.values.push(1);
             left.values.push(2);
             let mut right = Work::new();
             right.values.push(4);
             let mut saved = 0 as u128;
             {enter}
             let mut cursor = 0 as u64;
             while cursor < index {{
                 let selected = if use_offset {{ prepare({left}, value, divisor, cursor) }} else {{ prepare({right}, value, divisor, 0) }};
                 saved = selected + ({read_owner}.values[cursor] as u128);
                 cursor = cursor + 1;
             }}
             {leave}
             left.values.set(0, 7);
             require left.values[0] == 7;
             right.drop();
             left.drop();
             saved"
        );
        let case = Case {
            name,
            declarations: &format!(
                "collections Work {{ limits {{ bytes: 512, allocations: 4 }}, values: Vec<u64> {{ items: 2 }}, }}
                 private enum Mode {{ Add(u128), Xor(u128), }}
                 private enum Offset {{ Use(u128), Keep(u128), }}
                 private enum Plan {{ Pair(Mode, Offset), Bypass(u128), }}
                 private fn prepare(work: &Work, value: u128, divisor: u128, rounds: u64) -> u128 {{
                     let mut result = value / divisor;
                     let mut i = 0 as u64;
                     while i < rounds {{
                         if (i & 1) == 0 {{ result = result + 1; }} else {{ result = result ^ 1; }}
                         if (i & 2) == 0 {{ result = result ^ 3; }} else {{ result = result + 1; }}
                         i = i + 1;
                     }}
                     {calculation}
                 }}"
            ),
            parameters: "witness enabled: bool, witness add: bool, witness use_offset: bool, witness value: u128,
                         witness first_expected: u128, witness delta: u128, witness final_base: u128, witness divisor: u128, witness index: u64",
            helper: "",
            inline: &format!(
                "let mut base = value;
                 let saved = if enabled && add {{ {initializer} }} else {{ base }};
                 let first = if enabled && use_offset {{ if add {{ saved + 3 }} else {{ saved ^ 3 }} }} else {{ saved }};
                 base = value + 3;
                 let second = if enabled && use_offset {{ if add {{ saved ^ 3 }} else {{ saved + 3 }} }} else {{ saved }};
                 require first == first_expected;
                 require (first ^ second) == delta;
                 require base == final_base;"
            ),
            abstraction: &format!(
                "let mut base = value;
                 let plan = if enabled {{ Plan::Pair(
                     if add {{ Mode::Add({{ {initializer} }}) }} else {{ Mode::Xor(base) }},
                     if use_offset {{ Offset::Use(3) }} else {{ Offset::Keep(3) }},
                 ) }} else {{ Plan::Bypass(base) }};
                 let first = match plan {{
                     Plan::Pair(Mode::Add(x), Offset::Use(n)) => x + n,
                     Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x ^ n,
                     Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                     Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                     Plan::Bypass(x) => x,
                 }};
                 base = value + 3;
                 let second = match plan {{
                     Plan::Pair(Mode::Add(x), Offset::Use(n)) => x ^ n,
                     Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x + n,
                     Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                     Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                     Plan::Bypass(x) => x,
                 }};
                 require first == first_expected;
                 require (first ^ second) == delta;
                 require base == final_base;"
            ),
            inputs: [
                (false, true, true, 0, 4, 42, 0, 0),
                (true, false, true, 0, 4, 41, 4, 0),
                (true, true, true, 0, 0, 3, 0, 0),
                (true, true, true, 2, 1, 25, 12, 0),
                (true, true, true, 2, 2, 26, 14, 0),
                (true, true, false, 2, 1, 27, 0, 0),
                (true, true, false, 2, 2, 28, 0, 0),
                (true, true, true, 0, 5, 99, 99, 0),
                (true, true, true, 0, 4, 0, 0, DIVISION),
                (true, true, false, 2, 4, 0, 0, bounds),
                (true, true, false, 2, 2, 23, 0, ASSERTION),
            ]
            .into_iter()
            .map(|(enabled, add, use_offset, divisor, index, first, delta, exit_code)| Input {
                arguments: vec![
                    Arg::Bool(enabled), Arg::Bool(add), Arg::Bool(use_offset), Arg::U128(42), Arg::U128(first),
                    Arg::U128(delta), Arg::U128(45), Arg::U128(divisor), Arg::U64(index),
                ],
                exit_code,
            })
            .collect(),
        };
        let original = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
        let fused = compile_case(&case, true, CompilerDiagnostics::default());
        assert_eq!(enum_constructor_count(&original), 6, "{name}");
        assert_eq!(enum_constructor_count(&fused), 0, "{name}");
        assert_calls(&original, "prepare", 2);
        assert_calls(&fused, "prepare", 2);
        let [before, after] = [&original, &fused].map(|artifact| &artifact.verified_lowering_record.as_ref().unwrap().typed_semantics);
        for entry in &before.entries {
            let fused_entry = after.entries.iter().find(|other| other.name == entry.name).unwrap();
            assert_eq!(entry.borrows, fused_entry.borrows, "{name} {}", entry.name);
        }
        let before = observe(&original, &case.inputs, "materialized collection view calls");
        let after = observe(&fused, &case.inputs, name);
        let direct = measure(&case, false, CompilerDiagnostics::default());
        assert_eq!(before.exit_codes, after.exit_codes);
        assert_eq!(after.exit_codes, direct.exit_codes);
        println!(
            "{name} {} bytes {:?} cycles (handwritten {} bytes {:?} cycles)",
            after.text_bytes, after.success_cycles, direct.text_bytes, direct.success_cycles
        );
        assert!(after.text_bytes <= direct.text_bytes, "{name}");
        assert!(after.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, explicit)| actual <= explicit), "{name}");
    }
}

#[test]
fn constructor_dispatch_preserves_early_returns_and_their_effects() {
    use cellscript_artifact_checker::{allocated_values::Operation, TypedSemanticOperationDetail};

    let bounds = CellScriptRuntimeError::CollectionBoundsInvalid as i64;
    for (name, terminal, divides, inspects) in [
        ("conditional_early_return", "return;", false, false),
        ("conditional_early_return_after_division", "let _ = value / divisor; return;", true, false),
        (
            "conditional_early_return_after_borrow",
            "let _ = value / divisor;
             if inspect {
                 let mut audit = Work::new();
                 audit.values.push(7);
                 borrow audit as view { let _ = view.values[index]; }
                 audit.drop();
             }
             require allowed;
             return;",
            true,
            true,
        ),
    ] {
        let initializer = format!("if stop {{ {terminal} }} value / divisor");
        let case = Case {
            name,
            declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u64> { items: 2 }, }
                           private enum Mode { Add(u128), Xor(u128), }
                           private enum Offset { Use(u128), Keep(u128), }
                           private enum Plan { Pair(Mode, Offset), Bypass(u128), }",
            parameters:
                "witness enabled: bool, witness add: bool, witness use_offset: bool, witness stop: bool, witness inspect: bool,
                         witness allowed: bool, witness value: u128, witness step: u128, witness expected: u128, witness divisor: u128,
                         witness index: u64",
            helper: "",
            inline: &format!(
                "let saved = if enabled && add {{ {initializer} }} else {{ value }};
                 let first = if enabled && use_offset {{ if add {{ saved + step }} else {{ saved ^ step }} }} else {{ saved }};
                 let second = if enabled && use_offset {{ if add {{ saved ^ step }} else {{ saved + step }} }} else {{ saved }};
                 require (first ^ second) == expected;"
            ),
            abstraction: &format!(
                "let plan = if enabled {{ Plan::Pair(
                     if add {{ Mode::Add({{ {initializer} }}) }} else {{ Mode::Xor(value) }},
                     if use_offset {{ Offset::Use(step) }} else {{ Offset::Keep(step) }},
                 ) }} else {{ Plan::Bypass(value) }};
                 let first = match plan {{
                     Plan::Pair(Mode::Add(x), Offset::Use(n)) => x + n,
                     Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x ^ n,
                     Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                     Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                     Plan::Bypass(x) => x,
                 }};
                 let second = match plan {{
                     Plan::Pair(Mode::Add(x), Offset::Use(n)) => x ^ n,
                     Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x + n,
                     Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                     Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                     Plan::Bypass(x) => x,
                 }};
                 require (first ^ second) == expected;"
            ),
            inputs: [
                (false, true, true, true, false, 0, 1, 0, 0),
                (true, false, true, true, false, 0, 1, 4, 0),
                (true, true, false, true, false, 2, 1, 14, 0),
                (true, true, false, true, false, 0, 1, 14, DIVISION),
                (true, true, false, true, false, 2, 1, 15, ASSERTION),
                (true, true, true, true, true, 2, 0, 99, 0),
                (true, true, true, false, true, 2, 1, 99, 0),
                (true, true, true, true, false, 0, 1, 99, if divides { DIVISION } else { 0 }),
                (true, true, true, true, false, 2, 1, 99, if inspects { bounds } else { 0 }),
                (true, true, true, true, false, 2, 0, 99, if inspects { ASSERTION } else { 0 }),
            ]
            .into_iter()
            .map(|(enabled, add, stop, inspect, allowed, divisor, index, expected, exit_code)| Input {
                arguments: vec![
                    Arg::Bool(enabled),
                    Arg::Bool(add),
                    Arg::Bool(true),
                    Arg::Bool(stop),
                    Arg::Bool(inspect),
                    Arg::Bool(allowed),
                    Arg::U128(42),
                    Arg::U128(3),
                    Arg::U128(expected),
                    Arg::U128(divisor),
                    Arg::U64(index),
                ],
                exit_code,
            })
            .collect(),
        };
        let before = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
        let fused = compile_case(&case, true, CompilerDiagnostics::default());
        assert_eq!(enum_constructor_count(&before), 6);
        assert_eq!(enum_constructor_count(&fused), 0, "{name}");

        if inspects {
            let [original, optimized] =
                [&before, &fused].map(|result| &result.verified_lowering_record.as_ref().unwrap().typed_semantics);
            let [before_claim, after_claim] = [original, optimized]
                .map(|semantics| semantics.foundation.claims.iter().find(|claim| claim.statement == "require allowed").unwrap());
            assert_eq!(before_claim, after_claim);
            let [before_entry, after_entry] =
                [original, optimized].map(|semantics| semantics.entries.iter().find(|entry| entry.name == "verify").unwrap());
            assert_eq!(before_entry.borrows.len(), 1);
            assert_eq!(before_entry.borrows, after_entry.borrows);
            let allocated_sites = |entry: &cellscript_artifact_checker::TypedSemanticEntry| {
                entry
                    .blocks
                    .iter()
                    .flat_map(|block| {
                        block.operations.iter().filter_map(|op| {
                            let TypedSemanticOperationDetail::AllocatedValue { operation, .. } = op.detail else { return None };
                            Some((block.id, op.index, operation))
                        })
                    })
                    .collect::<Vec<_>>()
            };
            let before_allocations = allocated_sites(before_entry);
            assert_eq!(
                before_allocations.iter().map(|entry| entry.2).collect::<Vec<_>>(),
                [Operation::New, Operation::Push, Operation::Get, Operation::Drop],
            );
            assert_eq!(before_allocations, allocated_sites(after_entry));
        }

        let original = observe(&before, &case.inputs, "materialized early return");
        let fused = observe(&fused, &case.inputs, name);
        let direct = measure(&case, false, CompilerDiagnostics::default());
        assert_eq!(fused.exit_codes, original.exit_codes, "{name}");
        assert_eq!(fused.exit_codes, direct.exit_codes, "{name}");
        println!(
            "{name} {} bytes {:?} cycles (handwritten {} bytes {:?} cycles)",
            fused.text_bytes, fused.success_cycles, direct.text_bytes, direct.success_cycles
        );
        assert!(fused.text_bytes <= direct.text_bytes, "{name}");
        assert!(fused.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, explicit)| actual <= explicit), "{name}");
    }
}

#[test]
fn constructor_dispatch_preserves_empty_loop_cycle_limit() {
    let case = Case {
        name: "conditional_scalar_loop",
        declarations: "private enum Mode { Add(u64), Xor(u64), } private enum Plan { Route(Mode), Bypass(u64), }",
        parameters: "witness enabled: bool, witness add: bool, witness wait: bool, witness value: u64, witness expected: u64",
        helper: "",
        inline: "if enabled && add { while wait {} }
                 let first = if enabled { if add { value + 3 } else { value ^ 3 } } else { value };
                 let second = if enabled { if add { value ^ 3 } else { value + 3 } } else { value };
                 require (first ^ second) == expected;",
        abstraction: "let plan = if enabled {
                          Plan::Route(if add { Mode::Add({ while wait {} value }) } else { Mode::Xor(value) })
                      } else { Plan::Bypass(value) };
                      let first = match plan {
                          Plan::Route(Mode::Add(x)) => x + 3,
                          Plan::Route(Mode::Xor(x)) => x ^ 3,
                          Plan::Bypass(x) => x,
                      };
                      let second = match plan {
                          Plan::Route(Mode::Add(x)) => x ^ 3,
                          Plan::Route(Mode::Xor(x)) => x + 3,
                          Plan::Bypass(x) => x,
                      };
                      require (first ^ second) == expected;",
        inputs: [(true, true, false), (false, true, true), (true, false, true)]
            .into_iter()
            .map(|(enabled, add, wait)| Input {
                arguments: vec![
                    Arg::Bool(enabled),
                    Arg::Bool(add),
                    Arg::Bool(wait),
                    Arg::U64(42),
                    Arg::U64(if enabled { 4 } else { 0 }),
                ],
                exit_code: 0,
            })
            .collect(),
    };
    let materialized = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    let explicit = compile_case(&case, false, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&materialized), 4);
    assert_eq!(enum_constructor_count(&fused), 0);
    for artifact in [&materialized, &fused, &explicit] {
        observe(artifact, &case.inputs, case.name);
        let arguments = [Arg::Bool(true), Arg::Bool(true), Arg::Bool(true), Arg::U64(42), Arg::U64(4)];
        let payload = artifact.metadata.actions[0].entry_witness_args(&arguments).unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
        let execution = ckb_script_runner::execute_cellscript_script_with_cycle_limit(&artifact.artifact_bytes, &fixture, 100_000);
        assert_eq!(execution.exit_code, ckb_script_runner::NO_SCRIPT_EXIT, "{execution:?}");
        assert!(execution.captured_debug.iter().any(|message| message.contains("ExceededMaximumCycles")), "{execution:?}");
    }
}

#[test]
fn constructor_dispatch_correlates_only_the_same_captured_selector() {
    let abstracted = "let mut mode = add;
                      let choice = if mode { Mode::Add(value) } else { Mode::Xor(value) };
                      SELECTOR_WRITE
                      let offset = if mode { Offset::Use(step) } else { Offset::Keep(step) };
                      let pack = Plan::Pair(choice, offset);
                      let first = match pack {
                          Plan::Pair(Mode::Add(x), Offset::Use(n)) => x + n,
                          Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x ^ n,
                          Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                          Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                      };
                      let second = match pack {
                          Plan::Pair(Mode::Add(x), Offset::Use(n)) => x ^ n,
                          Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x + n,
                          Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                          Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                      };
                      require (first ^ second) == expected;";
    for reassigned in [false, true] {
        let source = abstracted.replace("SELECTOR_WRITE", if reassigned { "mode = !add;" } else { "" });
        let case = Case {
            name: "shared_captured_selector",
            declarations: "private enum Mode { Add(u128), Xor(u128), }
                           private enum Offset { Use(u128), Keep(u128), }
                           private enum Plan { Pair(Mode, Offset), }",
            parameters: "witness add: bool, witness value: u128, witness step: u128, witness expected: u128",
            helper: "",
            inline: if reassigned {
                "let first = if add { value } else { value ^ step };
                 let second = if add { value } else { value + step };
                 require (first ^ second) == expected;"
            } else {
                "let first = if add { value + step } else { value };
                 let second = if add { value ^ step } else { value };
                 require (first ^ second) == expected;"
            },
            abstraction: &source,
            inputs: [false, true]
                .into_iter()
                .map(|add| Input {
                    arguments: vec![Arg::Bool(add), Arg::U128(42), Arg::U128(3), Arg::U128(if add != reassigned { 4 } else { 0 })],
                    exit_code: 0,
                })
                .collect(),
        };
        let fused = compile_case(&case, true, CompilerDiagnostics::default());
        let after = observe(&fused, &case.inputs, "multiple fields using a captured selector");
        let direct = measure(&case, false, CompilerDiagnostics::default());
        assert_eq!(enum_constructor_count(&fused), 0);
        assert_eq!(after.exit_codes, direct.exit_codes);
        if !reassigned {
            assert!(after.text_bytes <= direct.text_bytes, "{} > {}", after.text_bytes, direct.text_bytes);
            assert!(
                after.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, reference)| actual <= reference),
                "{:?} > {:?}",
                after.success_cycles,
                direct.success_cycles
            );
        }
    }
}

#[test]
fn constructor_dispatch_preserves_independent_field_initializers_and_selector_writes() {
    let case = Case {
        name: "independent_field_initializers_across_matches",
        declarations: "private enum Mode { Add(u128), Xor(u128), }
                       private enum Offset { Use(u128), Keep(u128), }
                       private enum Plan { Pair(Mode, Offset), }",
        parameters: "witness add: bool, witness use_offset: bool, witness value: u128,
                     witness first_divisor: u128, witness second_divisor: u128, witness expected: u128",
        helper: "",
        inline: "let mut mode = add;
                 let mut base = value;
                 let saved_mode = mode;
                 let saved = if saved_mode { base / first_divisor } else { base };
                 base = base + 1;
                 let offset = if use_offset { base / second_divisor } else { 0 as u128 };
                 let first = if use_offset { if saved_mode { saved + offset } else { saved ^ offset } } else { saved };
                 mode = !add;
                 let second = if use_offset { if saved_mode { saved ^ offset } else { saved + offset } } else { saved };
                 require (first ^ second) == expected;
                 require mode != add;",
        abstraction: "let mut mode = add;
                      let mut base = value;
                      let chosen = if mode { Mode::Add(base / first_divisor) } else { Mode::Xor(base) };
                      base = base + 1;
                      let offset = if use_offset { Offset::Use(base / second_divisor) } else { Offset::Keep(0) };
                      let plan = Plan::Pair(chosen, offset);
                      let first = match plan {
                          Plan::Pair(Mode::Add(x), Offset::Use(n)) => x + n,
                          Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x ^ n,
                          Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                          Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                      };
                      mode = !add;
                      let second = match plan {
                          Plan::Pair(Mode::Add(x), Offset::Use(n)) => x ^ n,
                          Plan::Pair(Mode::Xor(x), Offset::Use(n)) => x + n,
                          Plan::Pair(Mode::Add(x), Offset::Keep(_)) => x,
                          Plan::Pair(Mode::Xor(x), Offset::Keep(_)) => x,
                      };
                      require (first ^ second) == expected;
                      require mode != add;",
        inputs: [
            (true, true, 42, 2, 14, 14, 0),
            (false, true, 42, 0, 14, 4, 0),
            (true, false, 42, 2, 0, 0, 0),
            (false, false, 42, 0, 0, 0, 0),
            (true, true, u128::MAX, 0, 0, 0, DIVISION),
            (false, true, u128::MAX, 0, 0, 0, OVERFLOW),
            (true, true, 42, 2, 0, 0, DIVISION),
            (true, true, 42, 2, 14, 15, ASSERTION),
        ]
        .into_iter()
        .map(|(add, use_offset, value, first_divisor, second_divisor, expected, exit_code)| Input {
            arguments: vec![
                Arg::Bool(add),
                Arg::Bool(use_offset),
                Arg::U128(value),
                Arg::U128(first_divisor),
                Arg::U128(second_divisor),
                Arg::U128(expected),
            ],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 5);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized independent initializers");
    let after = observe(&fused, &case.inputs, "shared independent initializers");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes, "{} > {}", after.text_bytes, direct.text_bytes);
    assert!(
        after.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, reference)| actual <= reference),
        "{:?} > {:?}",
        after.success_cycles,
        direct.success_cycles
    );
}

#[test]
fn constructor_dispatch_shares_a_nested_runtime_choice_across_matches() {
    let case = Case {
        name: "nested_runtime_choice_across_matches",
        declarations: "private enum Plan { Add(u128), Flip(u128), Keep(u128), }",
        parameters: "witness primary: bool, witness secondary: bool, witness value: u128, witness step: u128,
                     witness expected: u128, witness final_base: u128",
        helper: "",
        inline: "let mut base = value;
                 let saved = base;
                 let first = if primary { saved + step } else { if secondary { saved ^ step } else { saved } };
                 base = value + step;
                 let second = if primary { saved ^ step } else { if secondary { saved + step } else { saved } };
                 require (first ^ second) == expected;
                 require base == final_base;",
        abstraction: "let mut base = value;
                      let pack = if primary { Plan::Add(base) } else {
                          if secondary { Plan::Flip(base) } else { Plan::Keep(base) }
                      };
                      let first = match pack {
                          Plan::Add(x) => x + step, Plan::Flip(x) => x ^ step, Plan::Keep(x) => x,
                      };
                      base = value + step;
                      let second = match pack {
                          Plan::Keep(x) => x, Plan::Add(x) => x ^ step, Plan::Flip(x) => x + step,
                      };
                      require (first ^ second) == expected;
                      require base == final_base;",
        inputs: [
            (true, false, 42, 3, 4, 45, 0),
            (true, true, 42, 3, 4, 45, 0),
            (false, true, 42, 3, 4, 45, 0),
            (false, false, 42, 3, 0, 45, 0),
            (true, false, u128::MAX, 1, 0, 0, OVERFLOW),
            (false, true, u128::MAX, 1, 0, 0, OVERFLOW),
            (false, false, 42, 3, 1, 45, ASSERTION),
        ]
        .into_iter()
        .map(|(primary, secondary, value, step, expected, final_base, exit_code)| Input {
            arguments: vec![
                Arg::Bool(primary),
                Arg::Bool(secondary),
                Arg::U128(value),
                Arg::U128(step),
                Arg::U128(expected),
                Arg::U128(final_base),
            ],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 3);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized three-way choice");
    let after = observe(&fused, &case.inputs, "shared three-way choice");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes, "{} > {}", after.text_bytes, direct.text_bytes);
    assert!(
        after.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, reference)| actual <= reference),
        "{:?} > {:?}",
        after.success_cycles,
        direct.success_cycles
    );
}

#[test]
fn constructor_dispatch_reuses_checked_nested_decisions_after_a_selector_write() {
    let case = Case {
        name: "checked_nested_runtime_choice",
        declarations: "private enum Plan { Add(u128), Flip(u128), Step(u128), Keep(u128), }",
        parameters: "witness primary: bool, witness alternate: bool, witness value: u128, witness step: u128,
                     witness divisor: u128, witness expected: u128",
        helper: "",
        inline: "let mut mode = alternate;
                 let saved = mode;
                 let small = if primary { (value / divisor) == 0 } else { false };
                 let first = if primary { if small { value + step } else { value ^ step } } else {
                     if saved { value + step } else { value }
                 };
                 mode = !alternate;
                 let second = if primary { if small { value ^ step } else { value } } else { value };
                 require (first ^ second) == expected;
                 require mode != alternate;",
        abstraction: "let mut mode = alternate;
                      let pack = if primary {
                          if (value / divisor) == 0 { Plan::Add(value) } else { Plan::Flip(value) }
                      } else {
                          if mode { Plan::Step(value) } else { Plan::Keep(value) }
                      };
                      let first = match pack {
                          Plan::Add(x) => x + step, Plan::Flip(x) => x ^ step,
                          Plan::Step(x) => x + step, Plan::Keep(x) => x,
                      };
                      mode = !alternate;
                      let alias = pack;
                      let second = match alias {
                          Plan::Add(x) => x ^ step, Plan::Flip(x) => x, Plan::Step(x) => x, Plan::Keep(x) => x,
                      };
                      require (first ^ second) == expected;
                      require mode != alternate;",
        inputs: [
            (true, false, 42, 3, 99, 4, 0),
            (true, true, 42, 3, 3, 3, 0),
            (false, true, 42, 3, 0, 7, 0),
            (false, false, 42, 3, 0, 0, 0),
            (true, true, u128::MAX, 1, 0, 0, DIVISION),
            (false, true, u128::MAX, 1, 0, 0, OVERFLOW),
            (false, false, 42, 3, 0, 1, ASSERTION),
        ]
        .into_iter()
        .map(|(primary, alternate, value, step, divisor, expected, exit_code)| Input {
            arguments: vec![
                Arg::Bool(primary),
                Arg::Bool(alternate),
                Arg::U128(value),
                Arg::U128(step),
                Arg::U128(divisor),
                Arg::U128(expected),
            ],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 4);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized checked nested choice");
    let after = observe(&fused, &case.inputs, "shared checked nested choice");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes, "{} > {}", after.text_bytes, direct.text_bytes);
    assert!(
        after.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, reference)| actual <= reference),
        "{:?} > {:?}",
        after.success_cycles,
        direct.success_cycles
    );
}

#[test]
fn constructor_dispatch_keeps_the_original_choice_with_distinct_payload_layouts() {
    let case = Case {
        name: "runtime_choice_distinct_payloads",
        declarations: "private enum Plan { Add(u128, u128), Keep(u64), }",
        parameters: "witness select: bool, witness value: u128, witness step: u128, witness kept: u64, witness expected: u128",
        helper: "",
        inline: "let mut add = select;
                 let saved = add;
                 let first = if saved { value + step } else { kept as u128 };
                 add = !select;
                 let second = if saved { value ^ step } else { kept as u128 };
                 require (first ^ second) == expected;
                 require add != select;",
        abstraction: "let mut add = select;
                      let pack = if add { Plan::Add(value, step) } else { Plan::Keep(kept) };
                      let first = match pack { Plan::Add(x, n) => x + n, Plan::Keep(x) => x as u128, };
                      add = !select;
                      let copy = pack;
                      let second = match copy { Plan::Keep(x) => x as u128, Plan::Add(x, n) => x ^ n, };
                      require (first ^ second) == expected;
                      require add != select;",
        inputs: [
            (true, 42, 3, 99, 4, 0),
            (false, 42, 3, 99, 0, 0),
            (true, u128::MAX, 1, 0, 0, OVERFLOW),
            (false, 42, 3, 99, 4, ASSERTION),
        ]
        .into_iter()
        .map(|(select, value, step, kept, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(select), Arg::U128(value), Arg::U128(step), Arg::U64(kept), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 2);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized distinct payloads");
    let after = observe(&fused, &case.inputs, "shared choice with distinct payloads");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes, "{} > {}", after.text_bytes, direct.text_bytes);
    assert!(
        after.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, reference)| actual <= reference),
        "{:?} > {:?}",
        after.success_cycles,
        direct.success_cycles
    );
}

#[test]
fn constructor_dispatch_flows_checked_initializers_into_shared_runtime_matches() {
    let case = Case {
        name: "runtime_choice_checked_payloads",
        declarations: "private enum Plan { Add(u128), Keep(u128), }",
        parameters: "witness select: bool, witness value: u128, witness step: u128,
                     witness left: u128, witness right: u128, witness expected: u128",
        helper: "",
        inline: "let capture = if select { value / left } else { value / right };
                 let first = if select { capture + step } else { capture };
                 let second = if select { capture ^ step } else { capture };
                 require (first ^ second) == expected;",
        abstraction: "let pack = if select { Plan::Add(value / left) } else { Plan::Keep(value / right) };
                      let first = match pack { Plan::Add(x) => x + step, Plan::Keep(x) => x, };
                      let second = match pack { Plan::Add(x) => x ^ step, Plan::Keep(x) => x, };
                      require (first ^ second) == expected;",
        inputs: [
            (true, 42, 3, 2, 0, 14, 0),
            (false, 42, 3, 0, 3, 0, 0),
            (true, u128::MAX, 1, 0, 3, 0, DIVISION),
            (false, u128::MAX, 1, 2, 0, 0, DIVISION),
            (true, u128::MAX, 1, 1, 0, 0, OVERFLOW),
            (true, 42, 3, 2, 0, 15, ASSERTION),
        ]
        .into_iter()
        .map(|(select, value, step, left, right, expected, exit_code)| Input {
            arguments: vec![
                Arg::Bool(select),
                Arg::U128(value),
                Arg::U128(step),
                Arg::U128(left),
                Arg::U128(right),
                Arg::U128(expected),
            ],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 2);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized checked choice");
    let after = observe(&fused, &case.inputs, "shared choice with checked initializers");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes, "{} > {}", after.text_bytes, direct.text_bytes);
    assert!(
        after.success_cycles.iter().zip(&direct.success_cycles).all(|(actual, reference)| actual <= reference),
        "{:?} > {:?}",
        after.success_cycles,
        direct.success_cycles
    );
}

#[test]
fn constructor_dispatch_preserves_a_tag_written_between_matches() {
    let case = Case {
        name: "enum_reassigned_between_matches",
        declarations: "private enum Plan { Add(u128), Keep(u128), }",
        parameters: "witness change: bool, witness value: u128, witness step: u128, witness expected: u128",
        helper: "",
        inline: "let first = value + step;
                 let second = if change { step } else { value ^ step };
                 require (first ^ second) == expected;",
        abstraction: "let mut pack = Plan::Add(value);
                      let first = match pack { Plan::Add(x) => x + step, Plan::Keep(x) => x, };
                      if change { pack = Plan::Keep(step); }
                      let second = match pack { Plan::Add(x) => x ^ step, Plan::Keep(x) => x, };
                      require (first ^ second) == expected;",
        inputs: [(true, 42, 3, 46, 0), (false, 42, 3, 4, 0), (true, u128::MAX, 1, 0, OVERFLOW), (true, 42, 3, 4, ASSERTION)]
            .into_iter()
            .map(|(change, value, step, expected, exit_code)| Input {
                arguments: vec![Arg::Bool(change), Arg::U128(value), Arg::U128(step), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let compiled = compile_case(&case, true, CompilerDiagnostics::default());
    let before = observe(&ordinary, &case.inputs, "materialized reassigned enum");
    let after = observe(&compiled, &case.inputs, "reassigned enum");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
}

#[test]
fn constructor_dispatch_preserves_shared_local_and_incoming_captures_through_writes() {
    let case = Case {
        name: "shared_pack_captures_before_mutation",
        declarations: "private enum Side { Add(u128), Xor(u128), }
                       private enum Bundle { Hold(Side, u128), }
                       private enum Plan { Pair(Bundle, Bundle), }",
        parameters: "witness left: bool, witness initial: u128, witness step: u128,
                     witness divisor: u128, witness expected: u128, witness final_base: u128",
        helper: "",
        inline: "let mut base = initial;
                 let captured = if left { base / divisor } else { base };
                 let saved = base;
                 base = base + step;
                 let n = if left { captured + captured + saved + saved } else { (captured ^ saved) + captured + saved };
                 require n == expected; require base == final_base;",
        abstraction: "let mut base = initial;
                      let captured = if left { Side::Add(base / divisor) } else { Side::Xor(base) };
                      let bundle = Bundle::Hold(captured, base);
                      base = base + step;
                      let n = match Plan::Pair(bundle, bundle) {
                          Plan::Pair(Bundle::Hold(Side::Add(x), a), Bundle::Hold(Side::Add(y), b)) => x + y + a + b,
                          Plan::Pair(Bundle::Hold(Side::Xor(x), a), Bundle::Hold(Side::Xor(y), b)) => (x ^ a) + y + b,
                          _ => initial,
                      };
                      require n == expected; require base == final_base;",
        inputs: [
            (true, 42, 6, 2, 126, 48, 0),
            (false, 42, 6, 0, 84, 48, 0),
            (true, u128::MAX, 1, 0, 0, 0, DIVISION),
            (false, u128::MAX, 1, 0, 0, 0, OVERFLOW),
            (false, 42, 6, 0, 84, 42, ASSERTION),
        ]
        .into_iter()
        .map(|(left, initial, step, divisor, expected, final_base, exit_code)| Input {
            arguments: vec![
                Arg::Bool(left),
                Arg::U128(initial),
                Arg::U128(step),
                Arg::U128(divisor),
                Arg::U128(expected),
                Arg::U128(final_base),
            ],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 4);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized shared captures");
    let after = observe(&fused, &case.inputs, "fused shared captures");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
}

#[test]
fn constructor_dispatch_replays_mixed_field_initializers_after_earlier_snapshots() {
    let case = Case {
        name: "mixed_nested_fields_with_later_mutation",
        declarations: "private enum Side { A(u128), B(u128), }
                       private enum Envelope { Hold(Side, u128), }
                       private enum Knob { Value(u128), }
                       private enum Plan { Join(Envelope, Side, Knob), }",
        parameters: "witness left: bool, witness right: bool, witness initial: u128, witness step: u128,
                     witness early_divisor: u128, witness late_divisor: u128, witness expected: u128, witness final_base: u128",
        helper: "",
        inline: "let mut base = initial;
                 let earlier = if left { base / early_divisor } else { base };
                 let saved = base;
                 base = base + step;
                 let offset = base / late_divisor;
                 let result = (if right { earlier + step } else { earlier ^ step }) + offset + saved;
                 require result == expected; require base == final_base;",
        abstraction: "let mut base = initial;
                      let first = if left { Side::A(base / early_divisor) } else { Side::B(base) };
                      let second = if right { Side::A(step) } else { Side::B(step) };
                      let result = match Plan::Join(
                          Envelope::Hold(first, base),
                          second,
                          { base = base + step; Knob::Value(base / late_divisor) },
                      ) {
                          Plan::Join(Envelope::Hold(Side::A(x), saved), Side::A(y), Knob::Value(z)) => (x + y) + z + saved,
                          Plan::Join(Envelope::Hold(Side::A(x), saved), Side::B(y), Knob::Value(z)) => (x ^ y) + z + saved,
                          Plan::Join(Envelope::Hold(Side::B(x), saved), Side::A(y), Knob::Value(z)) => (x + y) + z + saved,
                          Plan::Join(Envelope::Hold(Side::B(x), saved), Side::B(y), Knob::Value(z)) => (x ^ y) + z + saved,
                      };
                      require result == expected; require base == final_base;",
        inputs: [
            (true, true, 42, 6, 2, 2, 93, 48, 0),
            (true, false, 42, 6, 2, 2, 85, 48, 0),
            (false, true, 42, 6, 0, 2, 114, 48, 0),
            (false, false, 42, 6, 0, 2, 110, 48, 0),
            (true, true, u128::MAX, 1, 0, 2, 0, 0, DIVISION),
            (false, true, u128::MAX, 1, 0, 0, 0, 0, OVERFLOW),
            (false, false, 42, 6, 0, 0, 0, 0, DIVISION),
        ]
        .into_iter()
        .map(|(left, right, initial, step, early_divisor, late_divisor, expected, final_base, exit_code)| Input {
            arguments: vec![
                Arg::Bool(left),
                Arg::Bool(right),
                Arg::U128(initial),
                Arg::U128(step),
                Arg::U128(early_divisor),
                Arg::U128(late_divisor),
                Arg::U128(expected),
                Arg::U128(final_base),
            ],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&ordinary), 7);
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized nested enum with later mutation");
    let after = observe(&fused, &case.inputs, "fused nested enum with later mutation");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
}

#[test]
fn constructor_dispatch_keeps_an_unselected_arm_with_context_effects() {
    let case = Case {
        name: "known_enum_with_context_effect",
        declarations: "private enum Plan { Add(u64), Replace(u64), }",
        parameters: "witness value: u64, witness expected: u64",
        helper: "",
        inline: "require value == expected;",
        abstraction: "let n = match Plan::Add(value) {
                           Plan::Add(payload) => payload,
                           Plan::Replace(payload) => payload + witness::count(),
                       };
                       require n == expected;",
        inputs: vec![Input { arguments: vec![Arg::U64(40), Arg::U64(40)], exit_code: 0 }],
    };
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 1);
    observe(&fused, &case.inputs, "known enum with a context effect contract");
}

#[test]
fn constructor_dispatch_fuses_direct_products_with_outer_arenas() {
    let setup = "let mut work = Work::new(); if populated { work.values.push(1); }";
    let loan = |selected: &str, view: &str| {
        format!(
            "let mut {selected} = false;
             borrow work as {view} {{ {selected} = ({view}.values[0] == 1) && right; }}
             work.drop();"
        )
    };
    let right_loan = loan("right_selected", "right_view");
    let loan = loan("selected", "view");
    let case = Case {
        name: "constructor_dispatch_direct_product",
        declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u64> { items: 2 }, }
                       private enum Side { A(u128), B(u128), }
                       private enum Plan { Pair(Side, Side), }",
        parameters: "witness left: bool, witness right: bool, witness populated: bool,
                     witness initial: u128, witness amount: u128, witness expected: u128",
        helper: "",
        inline: &format!(
            "{setup}
             let result = if left {{
                 {loan}
                 if selected {{ initial + amount }} else {{ (initial ^ amount) + 1 }}
             }} else {{
                 {right_loan}
                 if right_selected {{ initial ^ amount }} else {{ initial + 1 }}
             }};
             require result == expected;"
        ),
        abstraction: &format!(
            "{setup}
             let plan = Plan::Pair(
                 if left {{ Side::A(initial) }} else {{ Side::B(initial) }},
                 {{ {loan} if selected {{ Side::A(amount) }} else {{ Side::B(amount) }} }},
             );
             let result = match plan {{
                 Plan::Pair(Side::A(a), Side::A(b)) => a + b,
                 Plan::Pair(Side::A(a), Side::B(b)) => (a ^ b) + 1,
                 Plan::Pair(Side::B(a), Side::A(b)) => a ^ b,
                 Plan::Pair(Side::B(a), Side::B(_)) => a + 1,
             }};
             require result == expected;"
        ),
        inputs: [
            (true, true, true, 46, 0),
            (true, false, true, 47, 0),
            (false, true, true, 46, 0),
            (false, false, true, 41, 0),
            (true, true, false, 0, CellScriptRuntimeError::CollectionBoundsInvalid as i64),
            (false, false, false, 0, CellScriptRuntimeError::CollectionBoundsInvalid as i64),
        ]
        .into_iter()
        .map(|(left, right, populated, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(left), Arg::Bool(right), Arg::Bool(populated), Arg::U128(40), Arg::U128(6), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    assert_eq!(enum_constructor_count(&ordinary), 5);
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized direct enum");
    let after = observe(&fused, &case.inputs, "fused direct enum");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes);
    assert!(after.success_cycles.iter().zip(&direct.success_cycles).all(|(after, direct)| after <= direct));
}

#[test]
fn constructor_dispatch_replays_scoped_collection_lifetimes() {
    use cellscript_artifact_checker::{allocated_values::Operation, TypedSemanticOperationDetail};

    let temporary = |owner: &str, view: &str| {
        format!(
            "let mut {owner} = Work::new();
             if populated {{ {owner}.values.push(1); }}
             let mut selected = false;
             borrow {owner} as {view} {{ selected = ({view}.values[0] == 1) && right; }}"
        )
    };
    let left = temporary("left_work", "left_view");
    let right = temporary("right_work", "right_view");
    let scoped = temporary("scratch", "view");
    let case = Case {
        name: "constructor_dispatch_scoped_collection_lifetimes",
        declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u64> { items: 2 }, }
                       private enum Side { A(u128), B(u128), }
                       private enum Plan { Pair(Side, Side), Keep(u128), }",
        parameters: "witness build: bool, witness left: bool, witness right: bool, witness populated: bool,
                     witness initial: u128, witness divisor: u128, witness amount: u128, witness expected: u128",
        helper: "",
        inline: &format!(
            "let result = if build {{
                 if left {{
                     let a = initial / divisor;
                     {left}
                     if selected {{ left_work.drop(); a + amount }} else {{ left_work.drop(); (a ^ amount) + 1 }}
                 }} else {{
                     {right}
                     if selected {{ right_work.drop(); initial ^ amount }} else {{ right_work.drop(); initial + 1 }}
                 }}
             }} else {{ initial }};
             require result == expected;"
        ),
        abstraction: &format!(
            "let plan = if build {{
                 Plan::Pair(
                     if left {{ Side::A(initial / divisor) }} else {{ Side::B(initial) }},
                     {{ {scoped}
                        if selected {{ scratch.drop(); Side::A(amount) }} else {{ scratch.drop(); Side::B(amount) }}
                     }},
                 )
             }} else {{ Plan::Keep(initial) }};
             let result = match plan {{
                 Plan::Pair(Side::A(a), Side::A(b)) => a + b,
                 Plan::Pair(Side::A(a), Side::B(b)) => (a ^ b) + 1,
                 Plan::Pair(Side::B(a), Side::A(b)) => a ^ b,
                 Plan::Pair(Side::B(a), Side::B(_)) => a + 1,
                 Plan::Keep(a) => a,
             }};
             require result == expected;"
        ),
        inputs: [
            (true, true, true, true, 2, 26, 0),
            (true, true, false, true, 2, 19, 0),
            (true, false, true, true, 0, 46, 0),
            (true, false, false, true, 0, 41, 0),
            (false, true, true, false, 0, 40, 0),
            (true, true, true, false, 0, 0, DIVISION),
            (true, true, true, false, 2, 0, CellScriptRuntimeError::CollectionBoundsInvalid as i64),
            (true, false, true, false, 0, 0, CellScriptRuntimeError::CollectionBoundsInvalid as i64),
        ]
        .into_iter()
        .map(|(build, left, right, populated, divisor, expected, exit_code)| Input {
            arguments: vec![
                Arg::Bool(build),
                Arg::Bool(left),
                Arg::Bool(right),
                Arg::Bool(populated),
                Arg::U128(40),
                Arg::U128(divisor),
                Arg::U128(6),
                Arg::U128(expected),
            ],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    assert_eq!(enum_constructor_count(&ordinary), 6);
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 0);
    let d = &fused.verified_lowering_record.as_ref().unwrap().typed_semantics;
    let entry = d.entries.iter().find(|entry| entry.name == "verify").unwrap();
    let operations = || entry.blocks.iter().flat_map(|block| &block.operations);
    let constructors = operations()
        .filter(|op| matches!(op.detail, TypedSemanticOperationDetail::AllocatedValue { operation: Operation::New, .. }))
        .map(|op| op.destinations[0])
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(constructors.len(), 2);
    assert_eq!(
        operations()
            .filter(|op| matches!(op.detail, TypedSemanticOperationDetail::AllocatedValue { operation: Operation::Drop, .. }))
            .count(),
        4
    );
    assert_eq!(entry.borrows.len(), 2);
    assert_ne!(entry.borrows[0].root, entry.borrows[1].root);
    assert_ne!(entry.borrows[0].binding, entry.borrows[1].binding);

    let before = observe(&ordinary, &case.inputs, "materialized enum with scoped collection");
    let after = observe(&fused, &case.inputs, "fused enum with scoped collection");
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(after.exit_codes, before.exit_codes);
    assert_eq!(after.exit_codes, direct.exit_codes);
    assert!(after.text_bytes <= direct.text_bytes);
    assert!(after.success_cycles.iter().zip(&direct.success_cycles).all(|(after, direct)| after <= direct));
    println!(
        "scoped collection: enum {} bytes {:?} cycles, materialized {} bytes {:?} cycles, handwritten {} bytes {:?} cycles",
        after.text_bytes, after.success_cycles, before.text_bytes, before.success_cycles, direct.text_bytes, direct.success_cycles,
    );
}

#[test]
fn repeated_constructor_dispatch_with_borrows_fits_the_serialized_checker_budget() {
    const SITES: u128 = 24;
    let mut parameters = String::from("witness value: u128");
    let prefix = "let mut work = Work::new(); work.values.push(1); let n0 = value;";
    let mut abstraction = prefix.to_owned();
    let mut inline = prefix.to_owned();
    for site in 1..=SITES {
        write!(parameters, ", witness d{site}: u128").unwrap();
        let previous = format!("n{}", site - 1);
        let setup = format!("let settings = new Settings {{ value: d{site} & 255, rounds: d{site} & 3, }};");
        let selector = "{ let mut ready = false; borrow work as view {
                              let reading = view.values[0];
                              ready = ((prepare(&settings) & 2) == 0) && (reading == 1);
                          } ready }";
        write!(
            abstraction,
            "let n{site} = {{ {setup}
                let choice = if (d{site} & 4) == 0 {{
                    Plan::Pair(if (d{site} & 1) == 0 {{ Side::A({previous}) }} else {{ Side::B({previous}) }},
                               if {selector} {{ Side::A(d{site}) }} else {{ Side::B(d{site}) }})
                }} else {{ Plan::Keep({previous}) }};
                match choice {{
                    Plan::Pair(Side::A(x), Side::A(y)) => x + y,
                    Plan::Pair(Side::A(x), Side::B(y)) => (x ^ y) + 1,
                    Plan::Pair(Side::B(x), Side::A(y)) => x ^ y,
                    Plan::Pair(Side::B(x), Side::B(_)) => x + 1,
                    Plan::Keep(x) => x,
                }}
            }};"
        )
        .unwrap();
        write!(
            inline,
            "let n{site} = {{ {setup}
                if (d{site} & 4) != 0 {{ {previous} }} else if (d{site} & 1) == 0 {{
                    if {selector} {{ {previous} + d{site} }} else {{ ({previous} ^ d{site}) + 1 }}
                }} else {{
                    if {selector} {{ {previous} ^ d{site} }} else {{ {previous} + 1 }}
                }}
            }};"
        )
        .unwrap();
    }
    parameters.push_str(", witness expected: u128");
    for body in [&mut abstraction, &mut inline] {
        write!(body, "require n{SITES} == expected; work.drop();").unwrap();
    }

    let initial = (1 << 105) + 17;
    let inputs = [(0, 0), (11, 0), (0, ASSERTION)]
        .into_iter()
        .map(|(shift, exit_code)| {
            let amounts = (1..=SITES).map(|index| index + shift);
            let expected = amounts.clone().fold(initial, |total, amount| {
                if amount & 4 != 0 {
                    return total;
                }
                let value = amount & 255;
                let answer = (0..(amount & 3)).fold(value, |answer, index| {
                    let bias = (index ^ value) & 7;
                    let answer = if index & 1 == 0 { (answer + bias) ^ 5 } else { (answer ^ bias) + 1 };
                    let answer = (answer ^ 3) + 2;
                    if index & 2 == 0 {
                        answer ^ 7
                    } else {
                        answer + 1
                    }
                });
                match (amount & 1, answer & 2) {
                    (0, 0) => total + amount,
                    (0, _) => (total ^ amount) + 1,
                    (_, 0) => total ^ amount,
                    _ => total + 1,
                }
            });
            let arguments = std::iter::once(Arg::U128(initial))
                .chain(amounts.map(Arg::U128))
                .chain([Arg::U128(expected + u128::from(exit_code != 0))])
                .collect();
            Input { arguments, exit_code }
        })
        .collect();
    let case = Case {
        name: "repeated_constructor_dispatch_with_borrows",
        declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u64> { items: 4 }, }
                       private enum Side { A(u128), B(u128), }
                       private enum Plan { Pair(Side, Side), Keep(u128), }
                       private struct Settings { value: u128, rounds: u128, }
                       private fn prepare(settings: &Settings) -> u128 {
                           let value = settings.value; let rounds = settings.rounds;
                           let mut answer = value;
                           let mut index: u128 = 0;
                           while index < rounds {
                               let bias = (index ^ value) & 7;
                               if (index & 1) == 0 { answer = (answer + bias) ^ 5; } else { answer = (answer ^ bias) + 1; }
                               answer = (answer ^ 3) + 2;
                               if (index & 2) == 0 { answer = answer ^ 7; } else { answer = answer + 1; }
                               index = index + 1;
                           }
                           answer
                       }",
        parameters: &parameters,
        helper: "",
        inline: &inline,
        abstraction: &abstraction,
        inputs,
    };
    let compile = |abstracted| {
        let result = compile_case(&case, abstracted, CompilerDiagnostics::default());
        let record = result.verified_lowering_record.as_ref().unwrap();
        let entry = record.entries.iter().find(|entry| entry.name == "verify").unwrap();
        assert_eq!(entry.proof_ids.len() as u128, 2 * SITES);
        cellscript_artifact_checker::check_bundle(
            &result.artifact_bytes,
            &serde_json::to_vec(&result.metadata).unwrap(),
            &serde_json::to_vec(record).unwrap(),
            &serde_json::to_vec(result.source_artifact_map.as_ref().unwrap()).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        result
    };
    let fused = compile(true);
    assert_eq!(enum_constructor_count(&fused), 0);
    let optimized = observe(&fused, &case.inputs, "repeated fused enum matches with borrows");
    let direct = observe(&compile(false), &case.inputs, "repeated explicit scalar branches with borrows");
    assert!(optimized.text_bytes <= direct.text_bytes);
    assert!(optimized.success_cycles.iter().zip(&direct.success_cycles).all(|(optimized, direct)| optimized <= direct));
}

#[test]
fn constructor_dispatch_threads_a_later_choice_with_three_variants() {
    let case = Case {
        name: "constructor_dispatch_three_later_variants",
        declarations: "private enum First { A(u128), B(u128), }
                       private enum Second { A(u128), B(u128), C(u128), }
                       private enum Plan { Pair(First, Second), Keep(u128), }",
        parameters: "witness build: bool, witness first: bool, witness second: u64,
                     witness x: u128, witness y: u128, witness expected: u128",
        helper: "",
        inline: "let result = if build {
                     if first {
                         if second == 0 { x + y } else if second == 1 { x ^ y } else { x + 1 }
                     } else {
                         if second == 0 { y - x } else if second == 1 { (x ^ y) + 1 } else { y + 1 }
                     }
                 } else { x };
                 require result == expected;",
        abstraction: "let plan = if build {
                          Plan::Pair(
                              if first { First::A(x) } else { First::B(x) },
                              if second == 0 { Second::A(y) } else if second == 1 { Second::B(y) } else { Second::C(y) },
                          )
                      } else { Plan::Keep(x) };
                      let result = match plan {
                          Plan::Pair(First::A(a), Second::A(b)) => a + b,
                          Plan::Pair(First::A(a), Second::B(b)) => a ^ b,
                          Plan::Pair(First::A(a), Second::C(_)) => a + 1,
                          Plan::Pair(First::B(a), Second::A(b)) => b - a,
                          Plan::Pair(First::B(a), Second::B(b)) => (a ^ b) + 1,
                          Plan::Pair(First::B(_), Second::C(b)) => b + 1,
                          Plan::Keep(a) => a,
                      };
                      require result == expected;",
        inputs: [
            (true, true, 0, 13, 19, 32, 0),
            (true, true, 1, 13, 19, 30, 0),
            (true, true, 2, 13, 19, 14, 0),
            (true, false, 0, 13, 19, 6, 0),
            (true, false, 1, 13, 19, 31, 0),
            (true, false, 2, 13, 19, 20, 0),
            (false, false, 2, 13, 19, 13, 0),
            (true, false, 2, 13, u128::MAX, 0, OVERFLOW),
        ]
        .into_iter()
        .map(|(build, first, second, x, y, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(build), Arg::Bool(first), Arg::U64(second), Arg::U128(x), Arg::U128(y), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    assert_eq!(enum_constructor_count(&ordinary), 7);
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 0);
    let direct = measure(&case, false, CompilerDiagnostics::default());
    let optimized = observe(&fused, &case.inputs, "fused three-way payload choice");
    assert_eq!(optimized.exit_codes, direct.exit_codes);
    assert!(optimized.text_bytes <= direct.text_bytes);
    assert!(optimized.success_cycles.iter().zip(&direct.success_cycles).all(|(fused, direct)| fused <= direct));
}

#[test]
fn constructor_dispatch_merges_scalar_payloads_from_several_producers() {
    let case = Case {
        name: "constructor_dispatch_shared_arm",
        declarations: "private enum Plan { Value(u128), }",
        parameters: "witness first: bool, witness left: u128, witness right: u128, witness amount: u128, witness expected: u128",
        helper: "",
        inline: "let value = if first { left } else { right }; require value + amount == expected;",
        abstraction: "let plan = if first { Plan::Value(left) } else { Plan::Value(right) };
                      let value = match plan { Plan::Value(value) => value, };
                      require value + amount == expected;",
        inputs: [
            (true, 17, u128::MAX, 3, 20, 0),
            (false, 17, 1 << 96, 2, (1 << 96) + 2, 0),
            (false, 0, u128::MAX, 1, 0, OVERFLOW),
            (true, 3, 5, 7, 12, ASSERTION),
        ]
        .into_iter()
        .map(|(first, left, right, amount, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(first), Arg::U128(left), Arg::U128(right), Arg::U128(amount), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::BranchFusion));
    assert_eq!(enum_constructor_count(&ordinary), 2);
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 0);
    let before = observe(&ordinary, &case.inputs, "materialized enum feeding one arm");
    let after = observe(&fused, &case.inputs, "scalar payloads feeding one arm");
    assert_eq!(after.exit_codes, before.exit_codes);
    assert!(after.text_bytes < before.text_bytes);
    assert!(after.success_cycles.iter().zip(&before.success_cycles).all(|(fused, ordinary)| fused < ordinary));
}

#[test]
fn constructor_dispatch_preserves_payload_snapshot_when_an_arm_writes_the_source() {
    let case = Case {
        name: "constructor_dispatch_snapshot",
        declarations: "private enum Update { Replace(u128), Increment(u128), }",
        parameters: "witness replace: bool, witness value: u128, witness next: u128, witness expected: u128",
        helper: "",
        inline: "let mut current = value; let snapshot = current;
                 if replace { current = next; } else { current = next + 1; }
                 require snapshot == value; require current == expected;",
        abstraction: "let mut current = value;
                      let update = if replace { Update::Replace(current) } else { Update::Increment(current) };
                      let snapshot = match update {
                          Update::Replace(before) => { current = next; before },
                          Update::Increment(before) => { current = next + 1; before },
                      };
                      require snapshot == value; require current == expected;",
        inputs: [
            (true, 1 << 99, 19, 19, 0),
            (false, 1 << 105, 19, 20, 0),
            (false, 42, u128::MAX, 0, OVERFLOW),
            (true, 4, 13, 12, ASSERTION),
        ]
        .into_iter()
        .map(|(replace, value, next, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(replace), Arg::U128(value), Arg::U128(next), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    let fused = compile_case(&case, true, CompilerDiagnostics::default());
    assert_eq!(enum_constructor_count(&fused), 0);
    let direct = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(observe(&fused, &case.inputs, "fused constructor snapshot").exit_codes, direct.exit_codes);
}

#[test]
fn shared_record_index_keeps_bounds_checks() {
    let case = Case {
        name: "shared_record_index",
        declarations: "private struct Quote { tag: [u8; 8], }",
        parameters: "witness first: u64, witness last: u64, witness expected: u64",
        helper: "private fn select(record: &Quote, index: u64) -> u64 { record.tag[index] as u64 }",
        inline: "let left = new Quote { tag: b\"abcdefgh\", }; let right = new Quote { tag: b\"ihgfedcb\", };
                 require (left.tag[first] as u64) + (right.tag[last] as u64) == expected;",
        abstraction: "let left = new Quote { tag: b\"abcdefgh\", }; let right = new Quote { tag: b\"ihgfedcb\", };
                      require select(&left, first) + select(&right, last) == expected;",
        inputs: [
            (0, 7, 195, 0),
            (7, 0, 209, 0),
            (1, 5, 197, ASSERTION),
            (8, 0, 0, CellScriptRuntimeError::BoundsCheckFailed as i64),
            (0, u64::MAX, 0, CellScriptRuntimeError::BoundsCheckFailed as i64),
        ]
        .into_iter()
        .map(|(first, last, expected, exit_code)| Input {
            arguments: vec![Arg::U64(first), Arg::U64(last), Arg::U64(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "select", 0, 2, true);
}

#[test]
fn removed_record_storage_preserves_initializer_failures_and_scalar_snapshots() {
    let case = Case {
        name: "record_projection_preserves_initializer_failure",
        declarations: "private enum Tag { Empty, Stamp(u128), }
                       private struct Details { data: Tag, }
                       private struct Quote { value: u128, details: Details, }",
        parameters: "witness value: u128, witness changed: u128, witness divisor: u128",
        helper: "",
        inline: "let projected = new Quote { value: value, details: new Details { data: Tag::Stamp(value / divisor), }, };
                 let mut current = value;
                 let snapshot = new Quote { value: current, details: new Details { data: Tag::Stamp(value), }, };
                 current = changed;
                 require projected.value == snapshot.value;
                 require current == changed;",
        abstraction: "",
        inputs: [((1 << 119) | 17, 19, 2, 0), (17, 19, 0, DIVISION)]
            .into_iter()
            .map(|(value, changed, divisor, exit_code)| Input {
                arguments: vec![Arg::U128(value), Arg::U128(changed), Arg::U128(divisor)],
                exit_code,
            })
            .collect(),
    };
    let plain = measure(&case, false, CompilerDiagnostics::without_optimizations());
    let optimized = measure(&case, false, CompilerDiagnostics::default());
    assert_eq!(optimized.exit_codes, plain.exit_codes);
    assert!(optimized.text_bytes < plain.text_bytes);
}

#[test]
fn wide_shift_helpers_match_handwritten_mixed_width_operations() {
    const SITES: usize = 24;
    let wide = (1u128 << 126) | (1u128 << 100) | 17;
    for (name, operator, ty, argument, shift) in [
        (
            "wide_left_shift_u8",
            "<<",
            "u8",
            (|value| Arg::U8(value as u8)) as fn(u64) -> Arg,
            u128::checked_shl as fn(u128, u32) -> Option<u128>,
        ),
        ("wide_right_shift_u16", ">>", "u16", |value| Arg::U16(value as u16), u128::checked_shr),
        ("wide_left_shift_u32", "<<", "u32", |value| Arg::U32(value as u32), u128::checked_shl),
        ("wide_right_shift_u64", ">>", "u64", Arg::U64, u128::checked_shr),
    ] {
        let mut parameters = "witness value: u128, witness expected: u128".to_string();
        let mut inline = String::new();
        let mut abstraction = String::new();
        let mut previous = "value".to_string();
        for index in 1..=SITES {
            write!(parameters, ", witness count{index}: {ty}").unwrap();
            let next = format!("n{index}");
            writeln!(inline, "let {next} = {previous} {operator} count{index};").unwrap();
            writeln!(abstraction, "let {next} = shift({previous}, count{index});").unwrap();
            previous = next;
        }
        writeln!(inline, "require {previous} == expected;").unwrap();
        writeln!(abstraction, "require {previous} == expected;").unwrap();
        let helper = format!("private fn shift(value: u128, count: {ty}) -> u128 {{ value {operator} count }}");
        let boundary = |amount| [amount].into_iter().chain(std::iter::repeat_n(0, SITES - 1)).collect::<Vec<_>>();
        let varied = [1, 2, 0].into_iter().cycle().take(SITES).collect::<Vec<_>>();
        let mut invalid_last = varied.clone();
        invalid_last[SITES - 1] = if ty == "u64" { u64::MAX } else { 128 };
        let case = Case {
            name,
            declarations: "",
            parameters: &parameters,
            helper: &helper,
            inline: &inline,
            abstraction: &abstraction,
            inputs: [
                (varied.clone(), false),
                (boundary(63), false),
                (boundary(64), false),
                (boundary(127), false),
                (varied, true),
                (boundary(128), false),
                (invalid_last, false),
            ]
            .into_iter()
            .map(|(amounts, wrong)| {
                let result = amounts.iter().copied().try_fold(wide, |value, amount| shift(value, u32::try_from(amount).ok()?));
                let (expected, exit_code) = match result {
                    Some(expected) if wrong => (expected ^ 1, ASSERTION),
                    Some(expected) => (expected, 0),
                    None => (0, CellScriptRuntimeError::ShiftAmountInvalid as i64),
                };
                Input {
                    arguments: [Arg::U128(wide), Arg::U128(expected)].into_iter().chain(amounts.into_iter().map(argument)).collect(),
                    exit_code,
                }
            })
            .collect(),
        };
        check_pair(&case, "shift", 0, SITES, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        assert!(compiled.artifact_bytes == compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes, "{name}");
    }
}

#[test]
fn repeated_dynamic_adjustments_keep_parameter_loads_and_distinct_amounts() {
    for (name, setup, left, first, second) in [
        ("dynamic_adjustments_from_witnesses", "", "value", "amount", "amount"),
        (
            "dynamic_adjustments_with_distinct_amounts",
            "let mut start: u128 = value; let mut delta: u128 = amount; let mut other: u128 = amount + 1;",
            "start",
            "delta",
            "other",
        ),
    ] {
        let body = |step: &dyn Fn(&str, &str) -> String| {
            let mut source = setup.to_string();
            let mut previous = left.to_string();
            for (index, amount) in [first, second, first, second].into_iter().enumerate() {
                let local = format!("n{index}");
                writeln!(source, "let {local} = {};", step(&previous, amount)).unwrap();
                previous = local;
            }
            writeln!(source, "require {previous} == expected;").unwrap();
            source
        };
        let inline = body(&|value, amount| format!("{value} + {amount}"));
        let abstraction = body(&|value, amount| format!("adjust({value}, {amount})"));
        let offset = if first == second { 0 } else { 2 };
        let case = Case {
            name,
            declarations: "",
            parameters: "witness value: u128, witness amount: u128, witness expected: u128",
            helper: "private fn adjust(value: u128, amount: u128) -> u128 { value + amount }",
            inline: &inline,
            abstraction: &abstraction,
            inputs: [(5, 7, 33 + offset, 0), (5, 7, 32 + offset, ASSERTION), (u128::MAX, 7, 0, OVERFLOW)]
                .into_iter()
                .map(|(value, amount, expected, exit_code)| Input {
                    arguments: vec![Arg::U128(value), Arg::U128(amount), Arg::U128(expected)],
                    exit_code,
                })
                .collect(),
        };
        check_pair(&case, "adjust", 0, 4, true);
        let compiled = compile_case(&case, true, CompilerDiagnostics::default());
        let typed = &compiled.verified_lowering_record.as_ref().unwrap().typed_semantics;
        assert!(
            !typed.entries.iter().flat_map(|entry| &entry.blocks).flat_map(|block| &block.operations).any(|op| {
                matches!(&op.detail, cellscript_artifact_checker::TypedSemanticOperationDetail::BinaryOperator { operator }
                    if operator == "mul")
            }),
            "{name}"
        );
    }
}

#[test]
fn checked_adjustment_fusion_keeps_observed_values_and_intermediate_failures() {
    let case = Case {
        name: "checked_adjustment_observations",
        declarations: "",
        parameters: "witness value: u128, witness observed: u128, witness expected: u128",
        helper: "private fn increase(amount: u128, value: u128) -> u128 { amount + value }
                 private fn decrease(value: u128) -> u128 { value - 4 }",
        inline: "let first = value + 4; let second = first + 1; let third = second - 4;
                 require first == observed; require third == expected;",
        abstraction: "let first = increase(4, value); let second = increase(1, first);
                      let third = decrease(second); require first == observed; require third == expected;",
        inputs: [(3, 7, 4, 0), (3, 8, 4, ASSERTION), (u128::MAX - 4, 0, 0, OVERFLOW), (u128::MAX, 0, 0, OVERFLOW)]
            .into_iter()
            .map(|(value, observed, expected, exit_code)| Input {
                arguments: vec![Arg::U128(value), Arg::U128(observed), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&case, "increase", 0, 2, true);
    let compiled = compile_case(&case, true, CompilerDiagnostics::default());
    let typed = &compiled.verified_lowering_record.as_ref().unwrap().typed_semantics;
    let adjustments = typed
        .entries
        .iter()
        .flat_map(|entry| &entry.blocks)
        .flat_map(|block| &block.operations)
        .filter(|op| {
            matches!(&op.detail,
            cellscript_artifact_checker::TypedSemanticOperationDetail::BinaryOperator { operator }
                if operator == "add" || operator == "sub")
        })
        .count();
    assert_eq!(adjustments, 3);

    let overflowing_literals = Case {
        name: "checked_adjustments_with_unrepresentable_total",
        inline: "let first = value + 0xffffffffffffffffffffffffffffffff;
                 let second = first + 1; require second == expected;",
        abstraction: "let first = increase(0xffffffffffffffffffffffffffffffff, value);
                      let second = increase(1, first); require second == expected;",
        inputs: [0, 1, u128::MAX]
            .into_iter()
            .map(|value| Input { arguments: vec![Arg::U128(value), Arg::U128(0), Arg::U128(0)], exit_code: OVERFLOW })
            .collect(),
        ..case
    };
    check_pair(&overflowing_literals, "increase", 0, 2, true);
}

#[test]
fn checked_adjustment_fusion_remaps_the_end_of_a_lexical_loan() {
    let case = Case {
        name: "checked_adjustments_during_collection_borrow",
        declarations: "collections Work { limits { bytes: 512, allocations: 4 }, values: Vec<u128> { items: 4 }, }",
        parameters: "witness value: u128, witness expected: u128",
        helper: "private fn increase(value: u128) -> u128 { value + 1 }",
        inline: "let mut work = Work::new(); work.values.push(value);
                 let mut result: u128 = 0;
                 borrow work as view { let fetched = view.values[0]; let step = fetched + 1; result = step + 1; }
                 work.values.push(result); work.drop(); require result == expected;",
        abstraction: "let mut work = Work::new(); work.values.push(value);
                      let mut result: u128 = 0;
                      borrow work as view { let fetched = view.values[0]; result = increase(increase(fetched)); }
                      work.values.push(result); work.drop(); require result == expected;",
        inputs: [(0, 2, 0), (u128::MAX - 2, u128::MAX, 0), (0, 3, ASSERTION), (u128::MAX - 1, 0, OVERFLOW)]
            .into_iter()
            .map(|(value, expected, exit_code)| Input { arguments: vec![Arg::U128(value), Arg::U128(expected)], exit_code })
            .collect(),
    };
    check_pair(&case, "increase", 0, 2, true);
}

#[test]
fn ordinary_helper_visibility_does_not_add_a_machine_call() {
    for (name, helper) in [
        ("public_helper", "pub fn keep(x: u64) -> u64 { let saved = x; return saved; }"),
        ("package_helper", "pub(package) fn keep(x: u64) -> u64 { let saved = x; return saved; }"),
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
        check_pair(&case, "keep", 0, 1, true);
        let standard = compile_case(&case, true, CompilerDiagnostics::default());
        let ordinary = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::Inlining));
        assert_eq!(standard.metadata.interface_hash, ordinary.metadata.interface_hash);
    }
}

#[test]
fn checked_branches_and_loop_helpers_compile_like_handwritten_control_flow() {
    let branch = Case {
        name: "helper_branch",
        declarations: "",
        parameters: "witness take_left: bool, witness left: u128, witness right: u128, witness expected: u128",
        helper: "private fn choose(take_left: bool, left: u128, right: u128) -> u128 {
                     if take_left { left + 1 } else { right + 2 }
                 }
                 private fn check(take_left: bool, left: u128, right: u128, expected: u128) -> bool {
                     choose(take_left, left, right) == expected
                 }",
        inline: "let value = if take_left { left + 1 } else { right + 2 }; require value == expected;",
        abstraction: "require check(take_left, left, right, expected);",
        inputs: [
            (true, 1 << 80, u128::MAX, (1 << 80) + 1, 0),
            (false, u128::MAX, 1 << 81, (1 << 81) + 2, 0),
            (true, u128::MAX, 2, 0, OVERFLOW),
            (false, 1, u128::MAX, 0, OVERFLOW),
            (false, 1, 3, 4, ASSERTION),
        ]
        .into_iter()
        .map(|(take_left, left, right, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(take_left), Arg::U128(left), Arg::U128(right), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&branch, "check", 0, 1, true);
    assert_calls(&compile_case(&branch, true, CompilerDiagnostics::default()), "choose", 0);

    let loop_case = Case {
        name: "helper_loop",
        declarations: "",
        parameters: "witness seed: u64, witness count: u64, witness expected: u64",
        helper: "private fn accumulate(seed: u64, count: u64) -> u64 {
                     let mut index: u64 = 0;
                     let mut total = seed;
                     while index < count { total = total + index; index = index + 1; }
                     total
                 }",
        inline: "let mut index: u64 = 0; let mut total = seed;
                 while index < count { total = total + index; index = index + 1; }
                 require total == expected;",
        abstraction: "let value = accumulate(seed, count); require value == expected;",
        inputs: [(u64::MAX, 0, u64::MAX, 0), (17, 4, 23, 0), (17, 4, 22, ASSERTION), (u64::MAX, 2, 0, 0)]
            .into_iter()
            .map(|(seed, count, expected, exit_code)| Input {
                arguments: vec![Arg::U64(seed), Arg::U64(count), Arg::U64(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&loop_case, "accumulate", 0, 1, true);
}

#[test]
fn helper_frames_disappear_across_validated_loop_arguments() {
    let total = "private fn total(seed: u128, count: u64) -> u128 {
                     let mut index = 0;
                     let mut sum = seed;
                     while index < count { sum = sum + (index as u128); index = index + 1; }
                     sum
                 }";
    for branched in [false, true] {
        let (name, body) = if branched {
            ("validated_shared_loop_branch", "if enabled { total(seed, count) + 3 } else { 17 as u128 }")
        } else {
            ("validated_shared_loop_value", "total(seed, count) + 3")
        };
        let extra = if branched { "enabled: bool, " } else { "" };
        let enabled = if branched { "enabled, " } else { "" };
        let witness_enabled = if branched { "witness enabled: bool, " } else { "" };
        let shared_checks = "let right = total(9, count); require right == expected_right; require left == expected_left;";
        let case = Case {
            name,
            declarations: total,
            parameters: &format!(
                "{witness_enabled}witness seed: u128, witness count: u64, witness expected_left: u128, witness expected_right: u128"
            ),
            helper: &format!(
                "private fn wrapped({extra}seed: u128, count: u64) -> u128 {{ {body} }}
                 private fn quoted({extra}seed: u128, count: u64) -> u128 {{ wrapped({enabled}seed, count) }}"
            ),
            inline: &format!("let left = {body}; {shared_checks}"),
            abstraction: &format!("let left = quoted({enabled}seed, count); {shared_checks}"),
            inputs: [
                (true, 7, 0, 10, 9, 0),
                (true, 7, 3, 13, 12, 0),
                (true, 7, 3, 13, 13, ASSERTION),
                (true, u128::MAX, 2, 0, 0, OVERFLOW),
                (true, u128::MAX, 0, 0, 0, OVERFLOW),
                (false, u128::MAX, 2, 17, 10, if branched { 0 } else { OVERFLOW }),
            ]
            .into_iter()
            .map(|(enabled, seed, count, expected_left, expected_right, exit_code)| Input {
                arguments: branched
                    .then_some(Arg::Bool(enabled))
                    .into_iter()
                    .chain([Arg::U128(seed), Arg::U64(count), Arg::U128(expected_left), Arg::U128(expected_right)])
                    .collect(),
                exit_code,
            })
            .collect(),
        };
        check_pair(&case, "quoted", 0, 1, true);
        let standard = compile_case(&case, true, CompilerDiagnostics::default());
        assert_calls(&standard, "wrapped", 0);
        assert_calls(&standard, "total", 0);
    }
}

#[test]
fn inlined_wrappers_preserve_validated_and_retained_reference_arguments() {
    let case = Case {
        name: "shared_borrowed_loop",
        declarations: "private struct Seed { value: u128, }
                       private fn total(seed: &Seed, count: u64) -> u128 {
                           let mut index = 0;
                           let mut sum = seed.value;
                           while index < count { sum = sum + (index as u128); index = index + 1; }
                           sum
                       }",
        parameters: "witness enabled: bool, witness value: u128, witness count: u64, witness expected: u128",
        helper: "private fn wrapped(enabled: bool, seed: &Seed, count: u64) -> u128 {
                     if enabled { total(seed, count) + 3 } else { 17 as u128 }
                 }
                 private fn quoted(count: u64, enabled: bool, seed: &Seed) -> u128 { wrapped(enabled, seed, count) }",
        inline: "let seed = new Seed { value: value, }; let fixed = new Seed { value: 9, };
                 let left = if enabled { total(&seed, count) + 3 } else { 17 as u128 };
                 require left + total(&fixed, count) == expected;",
        abstraction: "let seed = new Seed { value: value, }; let fixed = new Seed { value: 9, };
                      let left = quoted(count: count, enabled: enabled, seed: &seed);
                      require left + total(&fixed, count) == expected;",
        inputs: [
            (true, 7, 0, 19, 0),
            (true, 7, 3, 25, 0),
            (false, u128::MAX, 2, 27, 0),
            (true, 7, 3, 26, ASSERTION),
            (true, u128::MAX, 2, 0, OVERFLOW),
        ]
        .into_iter()
        .map(|(enabled, value, count, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(enabled), Arg::U128(value), Arg::U64(count), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "quoted", 0, 1, true);
    let standard = compile_case(&case, true, CompilerDiagnostics::default());
    assert_calls(&standard, "wrapped", 0);
    assert_calls(&standard, "total", 0);

    let retained = Case {
        name: "retained_borrowed_call",
        declarations: &case.declarations.replace(
            "let mut index = 0;",
            "if count == 101 { return 101; } if count == 102 { return 102; }
             if count == 103 { return 103; } if count == 104 { return 104; }
             if count == 105 { return 105; } if count == 106 { return 106; }
             let mut index = 0;",
        ),
        ..case
    };
    check_pair(&retained, "quoted", 0, 1, true);
    let standard = compile_case(&retained, true, CompilerDiagnostics::default());
    assert_calls(&standard, "wrapped", 0);
    assert_calls(&standard, "total", 2);
}

#[test]
fn inlined_wrappers_preserve_fixed_record_results_of_retained_calls() {
    let case = Case {
        name: "retained_record_result",
        declarations: "private struct Settlement { debit: u128, balance: u128, }
                       private fn settle(available: u128, fee: u128, count: u64) -> Settlement {
                           let mut index: u64 = 0;
                           let mut debit: u128 = 0;
                           while index < count { debit = debit + fee; index = index + 1; }
                           new Settlement { debit: debit, balance: available - debit, }
                       }",
        parameters: "witness available: u128, witness fee: u128, witness count: u64, witness expected: u128",
        helper: "private fn quote(available: u128, fee: u128, count: u64) -> Settlement { settle(available, fee, count) }",
        inline: "let settlement = settle(available, fee, count);
                 let other = settle(100, 2, count);
                 require settlement.balance == expected;
                 require settlement.debit + settlement.balance == available;
                 require other.debit + other.balance == 100;",
        abstraction: "let settlement = quote(available, fee, count);
                      let other = settle(100, 2, count);
                      require settlement.balance == expected;
                      require settlement.debit + settlement.balance == available;
                      require other.debit + other.balance == 100;",
        inputs: [(100, 8, 3, 76, 0), (u128::MAX, 1 << 80, 0, u128::MAX, 0), (100, 8, 3, 75, ASSERTION), (3, 2, 2, 0, OVERFLOW)]
            .into_iter()
            .map(|(available, fee, count, expected, exit_code)| Input {
                arguments: vec![Arg::U128(available), Arg::U128(fee), Arg::U64(count), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&case, "quote", 0, 1, true);
    assert_calls(&compile_case(&case, true, CompilerDiagnostics::default()), "settle", 2);
}

#[test]
fn mutable_record_parameters_match_caller_owned_values() {
    let case = Case {
        name: "mutable_record_parameter",
        declarations: "private struct Balance { left: u64, right: u64, }",
        parameters: "witness original: u64, witness fee: u64, witness expected: u64",
        helper: "private fn adjust(mut balance: Balance, amount: u64) -> Balance {
                     balance.left += amount;
                     balance
                 }",
        inline: "let initial = new Balance { left: original, right: 9, };
                 let mut changed = initial; changed.left += fee;
                 require changed.left == expected; require changed.right == 9;
                 require initial.left == original;",
        abstraction: "let initial = new Balance { left: original, right: 9, };
                      let changed = adjust(initial, fee);
                      require changed.left == expected; require changed.right == 9;
                      require initial.left == original;",
        inputs: [(11, 3, 14, 0), (0, u64::MAX, u64::MAX, 0), (11, 3, 15, ASSERTION), (u64::MAX, 1, 0, 0)]
            .into_iter()
            .map(|(original, fee, expected, exit_code)| Input {
                arguments: vec![Arg::U64(original), Arg::U64(fee), Arg::U64(expected)],
                exit_code,
            })
            .collect(),
    };
    let baseline = measure(&case, true, CompilerDiagnostics::default().without(OptimizationPass::Inlining));
    println!("{} retained call {} bytes {:?} cycles", case.name, baseline.text_bytes, baseline.success_cycles);
    check_pair(&case, "adjust", 0, 1, true);
}

#[test]
fn mutable_record_arguments_capture_before_later_reassignment() {
    let case = Case {
        name: "mutable_record_argument_order",
        declarations: "private struct Balance<T: fixed_value> { left: T, right: [u64; 2], }",
        parameters:
            "witness original: u128, witness overwritten: u128, witness fee: u128, witness apply: bool, witness expected: u128",
        helper: "private fn adjust(mut balance: Balance<u128>, amount: u128, apply: bool) -> Balance<u128> {
                     if apply { balance.left += amount; balance.right[1] += 1; }
                     balance
                 }",
        inline: "let mut initial = new Balance<u128> { left: original, right: [8, 9], };
                 let mut changed = initial;
                 initial.left = overwritten;
                 if apply { changed.left += fee; changed.right[1] += 1; }
                 let right = if apply { 10 } else { 9 };
                 require changed.left == expected; require changed.right[0] == 8; require changed.right[1] == right;
                 require initial.left == overwritten; require initial.right[1] == 9;",
        abstraction: "let mut initial = new Balance<u128> { left: original, right: [8, 9], };
                      let changed = adjust(initial, { initial.left = overwritten; fee }, apply);
                      let right = if apply { 10 } else { 9 };
                      require changed.left == expected; require changed.right[0] == 8; require changed.right[1] == right;
                      require initial.left == overwritten; require initial.right[1] == 9;",
        inputs: [
            (11, 17, 3, true, 14, 0),
            (u128::MAX, 7, 1, false, u128::MAX, 0),
            (11, 17, 3, true, 15, ASSERTION),
            (u128::MAX, 7, 1, true, 0, OVERFLOW),
        ]
        .into_iter()
        .map(|(original, overwritten, fee, apply, expected, exit_code)| Input {
            arguments: vec![Arg::U128(original), Arg::U128(overwritten), Arg::U128(fee), Arg::Bool(apply), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "adjust", 0, 1, true);
}

#[test]
fn mutable_array_and_tuple_parameters_match_local_updates() {
    let case = Case {
        name: "mutable_array_and_tuple_parameters",
        declarations: "",
        parameters: "witness value: u64, witness step: u64, witness expected: u64",
        helper: "private fn adjust(mut numbers: [u64; 2], mut pair: (u64, u64), step: u64) -> u64 {
                     numbers[0] += step;
                     pair.1 += step;
                     numbers[0] + pair.1
                 }",
        inline: "let original: [u64; 2] = [value, 11]; let pair = (value, 7);
                 let mut numbers = original; let mut adjusted = pair;
                 numbers[0] += step; adjusted.1 += step;
                 require numbers[0] + adjusted.1 == expected;
                 require original[0] == value; require original[1] == 11;
                 require pair.0 == value; require pair.1 == 7;",
        abstraction: "let original: [u64; 2] = [value, 11]; let pair = (value, 7);
                      require adjust(original, pair, step) == expected;
                      require original[0] == value; require original[1] == 11;
                      require pair.0 == value; require pair.1 == 7;",
        inputs: [(15, 2, 26, 0), (4, 0, 11, 0), (15, 2, 27, ASSERTION)]
            .into_iter()
            .map(|(value, step, expected, exit_code)| Input {
                arguments: vec![Arg::U64(value), Arg::U64(step), Arg::U64(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&case, "adjust", 0, 1, true);
}

#[test]
fn runtime_indexed_assignment_preserves_value_snapshots_and_bounds() {
    let update = "let mut amount = delta;
                  let mut visits = 0;
                  records[{ visits += 1; amount = 0; index }].units += amount;";
    let checks = "and {
                     visits == 1, amount == 0, records[1 - index].units == other,
                     records[index].tag == 9, records[index].units == expected,
                 }";
    let helper = format!(
        "private fn update(mut records: [Row; 2], index: u64, delta: u128, other: u128, expected: u128) -> bool {{
             {update}
             return {checks};
         }}"
    );
    let init = "let original = [new Row { units: 11 as u128, tag: 9 }, new Row { units: 21 as u128, tag: 9 }];
                let other = if index == 0 { 21 as u128 } else { 11 as u128 };";
    let tiny = "let mut flags = [new Flag { tag: 1 }, new Flag { tag: 1 }];
                flags[index].tag = 7;
                require flags[index].tag == 7 && flags[1 - index].tag == 1;";
    let inline = format!("{init} let mut records = original; {update} require {checks}; require original[0].units == 11; {tiny}");
    let abstraction =
        format!("{init} require update(original, index, delta, other, expected); require original[0].units == 11; {tiny}");
    let bounds = CellScriptRuntimeError::BoundsCheckFailed as i64;
    let case = Case {
        name: "runtime_indexed_assignment",
        declarations: "private struct Row has fixed { units: u128, tag: u64, }
                       private struct Flag has fixed { tag: u8, }",
        parameters: "witness index: u64, witness delta: u128, witness expected: u128",
        helper: &helper,
        inline: &inline,
        abstraction: &abstraction,
        inputs: [(0, 7, 18, 0), (1, 1 << 80, (1 << 80) + 21, 0), (0, 7, 19, ASSERTION), (2, 7, 0, bounds), (u64::MAX, 1, 0, bounds)]
            .into_iter()
            .map(|(index, delta, expected, exit_code)| Input {
                arguments: vec![Arg::U64(index), Arg::U128(delta), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    for abstraction in [false, true] {
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let result = compile_case(&case, abstraction, diagnostics);
            observe(&result, &case.inputs, case.name);
        }
    }
}

#[test]
fn fixed_array_read_accepts_a_computed_index_and_checks_its_bounds() {
    let body = "let values = [11 as u128, 12 as u128, 21 as u128, 22 as u128];
                require values[index * 2] == expected;";
    let case = Case {
        name: "fixed_array_computed_index",
        declarations: "",
        parameters: "witness index: u64, witness expected: u128",
        helper: "",
        inline: body,
        abstraction: body,
        inputs: [(0, 11, 0), (1, 21, 0), (1, 22, ASSERTION), (2, 0, CellScriptRuntimeError::BoundsCheckFailed as i64)]
            .into_iter()
            .map(|(index, expected, exit_code)| Input { arguments: vec![Arg::U64(index), Arg::U128(expected)], exit_code })
            .collect(),
    };
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = compile_case(&case, false, diagnostics);
        observe(&result, &case.inputs, case.name);
    }
}

#[test]
fn inlined_wrappers_preserve_wide_tuple_results_of_retained_calls() {
    let result = "(u128, u128, u64, u64, u64, u64, u64, u64, u64)";
    let checks = "let other = settle(100, 2, count);
                  require settlement.1 == expected;
                  require settlement.0 + settlement.1 == available;
                  require settlement.8 == 9;
                  require other.0 + other.1 == 100;";
    let case = Case {
        name: "retained_tuple_result",
        declarations: &format!(
            "private fn settle(available: u128, fee: u128, count: u64) -> {result} {{
                 let mut index: u64 = 0;
                 let mut debit: u128 = 0;
                 while index < count {{ debit = debit + fee; index = index + 1; }}
                 (debit, available - debit, 3, 4, 5, 6, 7, 8, 9)
             }}"
        ),
        parameters: "witness available: u128, witness fee: u128, witness count: u64, witness expected: u128",
        helper: &format!("private fn quote(available: u128, fee: u128, count: u64) -> {result} {{ settle(available, fee, count) }}"),
        inline: &format!("let settlement = settle(available, fee, count); {checks}"),
        abstraction: &format!("let settlement = quote(available, fee, count); {checks}"),
        inputs: [(100, 8, 3, 76, 0), (u128::MAX, 1 << 80, 0, u128::MAX, 0), (100, 8, 3, 75, ASSERTION), (3, 2, 2, 0, OVERFLOW)]
            .into_iter()
            .map(|(available, fee, count, expected, exit_code)| Input {
                arguments: vec![Arg::U128(available), Arg::U128(fee), Arg::U64(count), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&case, "quote", 0, 1, true);
    assert_calls(&compile_case(&case, true, CompilerDiagnostics::default()), "settle", 2);
}

#[test]
fn deep_forwarding_chains_compose_checked_calls_and_argument_permutations() {
    let mut helpers = String::from("private fn layer0(left: u128, right: u128) -> u128 { left - right }\n");
    for level in 1..=161 {
        writeln!(
            helpers,
            "private fn layer{level}(left: u128, right: u128) -> u128 {{ layer{}(left: right, right: left) }}",
            level - 1
        )
        .unwrap();
    }
    let case = Case {
        name: "deep_forwarding_chain",
        declarations: "",
        parameters: "witness left: u128, witness right: u128, witness expected: u128",
        helper: &helpers,
        inline: "require right - left == expected;",
        abstraction: "require layer161(left: left, right: right) == expected;",
        inputs: [(10, 15, 5, 0), (0, u128::MAX, u128::MAX, 0), (10, 15, 6, ASSERTION), (1, 0, 0, OVERFLOW)]
            .into_iter()
            .map(|(left, right, expected, exit_code)| Input {
                arguments: vec![Arg::U128(left), Arg::U128(right), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&case, "layer0", 0, 1, true);
    let standard = compile_case(&case, true, CompilerDiagnostics::default());
    assert!(standard.verified_lowering_record.as_ref().unwrap().typed_semantics.entries.iter().all(|entry| entry.kind != "helper"));
    assert_eq!(standard.artifact_bytes, compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes);
}

#[test]
fn deep_arithmetic_and_control_flow_replay_without_an_ordinary_call() {
    const LAYERS: usize = 161;
    for (name, ty, conditional) in [
        ("deep_scalar_arithmetic", "u64", false),
        ("deep_checked_arithmetic", "u128", false),
        ("deep_conditional_arithmetic", "u64", true),
    ] {
        let guard = if conditional { ", advance: bool" } else { "" };
        let guard_argument = if conditional { ", advance" } else { "" };
        let step = |value: &str| {
            if conditional {
                format!("if advance {{ {value} + 1 }} else {{ {value} }}")
            } else {
                format!("{value} + 1")
            }
        };
        let mut helpers = format!("private fn layer0(value: {ty}{guard}) -> {ty} {{ let next = {}; next }}\n", step("value"));
        let mut direct = format!("let step0 = {};\n", step("value"));
        for index in 1..LAYERS {
            let previous = index - 1;
            writeln!(
                helpers,
                "private fn layer{index}(value: {ty}{guard}) -> {ty} {{ let prior = layer{previous}(value{guard_argument}); let next = {}; next }}",
                step("prior"),
            )
            .unwrap();
            writeln!(direct, "let step{index} = {};", step(&format!("step{previous}"))).unwrap();
        }
        let last = LAYERS - 1;
        writeln!(direct, "require step{last} == expected;").unwrap();
        let witness_guard = if conditional { ", witness advance: bool" } else { "" };
        let wide = ty == "u128";
        let arg = |value: u128| if wide { Arg::U128(value) } else { Arg::U64(u64::try_from(value).unwrap()) };
        let mut inputs = vec![(7, 7 + LAYERS as u128, true, 0), (7, 1, true, ASSERTION)];
        if wide {
            inputs.push((u128::MAX - LAYERS as u128, u128::MAX, true, 0));
            inputs.push((u128::MAX, 0, true, OVERFLOW));
        } else if conditional {
            inputs.push((u64::MAX as u128, u64::MAX as u128, false, 0));
        }
        let case = Case {
            name,
            declarations: "",
            parameters: &format!("witness value: {ty}, witness expected: {ty}{witness_guard}"),
            helper: &helpers,
            inline: &direct,
            abstraction: &format!("require layer{last}(value{guard_argument}) == expected;"),
            inputs: inputs
                .into_iter()
                .map(|(value, expected, advance, exit_code)| Input {
                    arguments: [arg(value), arg(expected)].into_iter().chain(conditional.then_some(Arg::Bool(advance))).collect(),
                    exit_code,
                })
                .collect(),
        };
        check_pair(&case, "layer0", 0, 1, true);
        let artifact = compile_case(&case, true, CompilerDiagnostics::default());
        assert!(artifact
            .verified_lowering_record
            .as_ref()
            .unwrap()
            .typed_semantics
            .entries
            .iter()
            .all(|entry| entry.kind != "helper"));
    }
}

#[test]
fn helpers_without_a_declared_result_keep_checks_without_a_machine_call() {
    for (name, declarations, helper, inline, abstraction) in [
        (
            "unit_division_check",
            "",
            "private fn validate(value: u64) { let _ = 42 / value; }",
            "let _ = 42 / value;",
            "validate(value);",
        ),
        (
            "unit_borrowed_division_check",
            "private struct Settings { divisor: u64, }",
            "private fn validate(settings: &Settings) { let _ = 42 / settings.divisor; }",
            "let settings = new Settings { divisor: value, }; let _ = 42 / settings.divisor;",
            "let settings = new Settings { divisor: value, }; validate(&settings);",
        ),
    ] {
        let case = Case {
            name,
            declarations,
            parameters: "witness value: u64, witness expected: u64",
            helper,
            inline: &format!("{inline} require value + 161 == expected;"),
            abstraction: &format!("{abstraction} require value + 161 == expected;"),
            inputs: [(7, 168, 0), (42, 203, 0), (0, 161, DIVISION), (7, 169, ASSERTION)]
                .into_iter()
                .map(|(value, expected, exit_code)| Input { arguments: vec![Arg::U64(value), Arg::U64(expected)], exit_code })
                .collect(),
        };
        check_pair(&case, "validate", 0, 1, true);
    }
}

#[test]
fn nested_unit_calls_keep_branch_selection_and_argument_evaluation_order() {
    let case = Case {
        name: "nested_unit_calls",
        declarations: "",
        parameters: "witness value: u64, witness replacement: u64, witness second: u64, witness unused: u64, witness advance: bool",
        helper: "private fn check(divisor: u64) { let _ = 42 / divisor; }
                 private fn inspect(first: u64, second: u64, advance: bool) {
                     if advance { check(first); }
                     check(second);
                 }
                 private fn validate(first: u64, second: u64, advance: bool, ignored: u64) { inspect(first, second, advance); }",
        inline: "let mut focus = value; let snapshot = focus;
                 let divisor = { focus = replacement; second };
                 let _ = 12 / unused;
                 if advance { let _ = 42 / snapshot; }
                 let _ = 42 / divisor;
                 require focus == replacement;",
        abstraction: "let mut focus = value;
                      validate(focus, { focus = replacement; second }, advance, 12 / unused);
                      require focus == replacement;",
        inputs: [
            (7, 4, 4, 1, true, 0),
            (0, 4, 4, 1, false, 0),
            (0, 4, 4, 1, true, DIVISION),
            (7, 0, 10, 1, true, 0),
            (7, 0, 0, 1, false, DIVISION),
            (7, 0, 10, 0, false, DIVISION),
        ]
        .into_iter()
        .map(|(value, replacement, second, unused, advance, exit_code)| Input {
            arguments: vec![Arg::U64(value), Arg::U64(replacement), Arg::U64(second), Arg::U64(unused), Arg::Bool(advance)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "validate", 0, 1, true);
    let standard = compile_case(&case, true, CompilerDiagnostics::default());
    assert_calls(&standard, "check", 0);
    assert_calls(&standard, "inspect", 0);
}

#[test]
fn shared_unit_wrappers_remove_the_frame_around_a_discarded_runtime_read() {
    const SITES: usize = 24;
    let check = "require expected == 7;";
    let case = Case {
        name: "shared_unit_runtime_forwarding",
        declarations: "",
        parameters: "witness expected: u64",
        helper: "private fn observe() { let _ = witness::count(); }
                 private fn validate() { observe(); }",
        inline: &format!("{}{check}", "let _ = witness::count();".repeat(SITES)),
        abstraction: &format!("{}{check}", "validate();".repeat(SITES)),
        inputs: vec![
            Input { arguments: vec![Arg::U64(7)], exit_code: 0 },
            Input { arguments: vec![Arg::U64(8)], exit_code: ASSERTION },
        ],
    };
    check_pair(&case, "validate", 0, SITES, true);
    let standard = compile_case(&case, true, CompilerDiagnostics::default());
    assert_calls(&standard, "observe", 0);
    assert_eq!(
        standard.metadata.actions[0].effects,
        compile_case(&case, false, CompilerDiagnostics::default()).metadata.actions[0].effects
    );
}

#[test]
fn shared_unit_forwarders_keep_the_ordinary_no_result_abi() {
    const SITES: usize = 24;
    let case = Case {
        name: "shared_unit_ordinary_call",
        declarations: "private fn check(divisor: u64) { let _ = 42 / divisor; }",
        parameters: "witness divisor: u64, witness expected: u64",
        helper: "private fn validate(divisor: u64) { check(divisor); }",
        inline: &format!("{}require expected == 7;", "check(divisor);".repeat(SITES)),
        abstraction: &format!("{}require expected == 7;", "validate(divisor);".repeat(SITES)),
        inputs: [(7, 7, 0), (0, 7, DIVISION), (7, 8, ASSERTION)]
            .into_iter()
            .map(|(divisor, expected, exit_code)| Input { arguments: vec![Arg::U64(divisor), Arg::U64(expected)], exit_code })
            .collect(),
    };
    check_pair(&case, "validate", 0, SITES, true);
    let standard = compile_case(&case, true, CompilerDiagnostics::default());
    assert_calls(&standard, "check", SITES);
    for op in standard
        .verified_lowering_record
        .unwrap()
        .typed_semantics
        .entries
        .iter()
        .flat_map(|entry| &entry.blocks)
        .flat_map(|block| &block.operations)
        .filter(|op| op.call.as_ref().is_some_and(|call| call.target == "check"))
    {
        assert!(op.destinations.is_empty(), "the ordinary call has no result slot");
    }
}

#[test]
fn shared_native_scalar_kernels_replace_the_call_sequence_at_every_site() {
    const SITES: usize = 161;
    for (name, declarations, helper, ty, expression, inputs) in [
        (
            "shared_scalar_increment",
            "",
            "private fn operation(value: u64) -> u64 { let result = value + 1; result }",
            "u64",
            "VALUE + 1",
            vec![
                Input { arguments: vec![Arg::U64(7), Arg::U64(168)], exit_code: 0 },
                Input { arguments: vec![Arg::U64(u64::MAX), Arg::U64(160)], exit_code: 0 },
                Input { arguments: vec![Arg::U64(7), Arg::U64(169)], exit_code: ASSERTION },
            ],
        ),
        (
            "shared_forwarding_scalar_kernel",
            "private fn mask(value: u64, key: u64) -> u64 { value ^ key }",
            "private fn operation(value: u64) -> u64 { let result = mask(value: value, key: 1); result }",
            "u64",
            "VALUE ^ 1",
            vec![
                Input { arguments: vec![Arg::U64(12), Arg::U64(13)], exit_code: 0 },
                Input { arguments: vec![Arg::U64(u64::MAX), Arg::U64(u64::MAX - 1)], exit_code: 0 },
                Input { arguments: vec![Arg::U64(12), Arg::U64(12)], exit_code: ASSERTION },
            ],
        ),
        (
            "shared_scalar_negation",
            "",
            "private fn operation(value: bool) -> bool { let result = !value; result }",
            "bool",
            "!VALUE",
            vec![
                Input { arguments: vec![Arg::Bool(false), Arg::Bool(true)], exit_code: 0 },
                Input { arguments: vec![Arg::Bool(true), Arg::Bool(false)], exit_code: 0 },
                Input { arguments: vec![Arg::Bool(true), Arg::Bool(true)], exit_code: ASSERTION },
            ],
        ),
    ] {
        let mut inline = String::new();
        let mut abstraction = String::new();
        let mut previous = "value".to_string();
        for index in 0..SITES {
            let direct = expression.replace("VALUE", &previous);
            writeln!(inline, "let step{index} = {direct};").unwrap();
            writeln!(abstraction, "let step{index} = operation({previous});").unwrap();
            previous = format!("step{index}");
        }
        let check = format!("require {previous} == expected;");
        inline.push_str(&check);
        abstraction.push_str(&check);
        let case = Case {
            name,
            declarations,
            parameters: &format!("witness value: {ty}, witness expected: {ty}"),
            helper,
            inline: &inline,
            abstraction: &abstraction,
            inputs,
        };
        check_pair(&case, "operation", 0, SITES, true);
        let standard = compile_case(&case, true, CompilerDiagnostics::default());
        assert!(standard
            .verified_lowering_record
            .as_ref()
            .unwrap()
            .typed_semantics
            .entries
            .iter()
            .all(|entry| entry.kind != "helper"));
        assert_eq!(standard.artifact_bytes, compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes);
    }
}

#[test]
fn shared_wrappers_forward_directly_to_checked_runtime_operations() {
    const SITES: usize = 24;
    let inline = "require witness::count() == expected;".repeat(SITES);
    let abstraction = "require count() == expected;".repeat(SITES);
    let case = Case {
        name: "shared_runtime_forwarding",
        declarations: "",
        parameters: "witness expected: u64",
        helper: "private fn observed() -> u64 { witness::count() }
                 private fn count() -> u64 { observed() }",
        inline: &inline,
        abstraction: &abstraction,
        inputs: vec![
            Input { arguments: vec![Arg::U64(1)], exit_code: 0 },
            Input { arguments: vec![Arg::U64(2)], exit_code: ASSERTION },
        ],
    };
    check_pair(&case, "count", 0, SITES, true);
    let standard = compile_case(&case, true, CompilerDiagnostics::default());
    assert_calls(&standard, "observed", 0);
    let direct = compile_case(&case, false, CompilerDiagnostics::default());
    assert_eq!(standard.metadata.actions[0].effects, direct.metadata.actions[0].effects);
}

#[test]
fn heavily_shared_forwarders_inline_their_checked_witness_callee() {
    const SITES: usize = 24;
    let inline = "require compute(value, 3) == expected;".repeat(SITES);
    let abstraction = "require quote(value) == expected;".repeat(SITES);
    let case = Case {
        name: "shared_forwarding_sites",
        declarations: "private fn compute(value: u128, extra: u128) -> u128 { value + extra }",
        parameters: "witness value: u128, witness expected: u128",
        helper: "private fn add_fee(value: u128) -> u128 { compute(value, 3) }
                 private fn quote(value: u128) -> u128 { add_fee(value) }",
        inline: &inline,
        abstraction: &abstraction,
        inputs: [(8, 11, 0), (0, 3, 0), (8, 12, ASSERTION), (u128::MAX, 0, OVERFLOW)]
            .into_iter()
            .map(|(value, expected, exit_code)| Input { arguments: vec![Arg::U128(value), Arg::U128(expected)], exit_code })
            .collect(),
    };
    check_pair(&case, "quote", 0, SITES, true);
    let standard = compile_case(&case, true, CompilerDiagnostics::default());
    assert_calls(&standard, "add_fee", 0);
    assert_calls(&standard, "compute", 0);
    assert!(standard.artifact_bytes == compile_case(&case, false, CompilerDiagnostics::default()).artifact_bytes);
}

#[test]
fn forwarding_does_not_transfer_a_snapshot_shared_between_parameters() {
    let case = Case {
        name: "shared_forwarded_snapshot",
        declarations: "private struct Balance { left: u64, right: u64, }",
        parameters: "witness original: u64, witness changed: u64, witness amount: u64, witness divisor: u64, witness expected: u64",
        helper: "private fn settle(mut update: Balance, saved: Balance, amount: u64) -> u64 {
                     update.left += amount;
                     update.left + saved.left
                 }
                 private fn relay(value: Balance, unused: u64, amount: u64) -> u64 { settle(value, value, amount) }
                 private fn quote(unused: u64, saved: Balance, amount: u64) -> u64 { relay(saved, unused, amount) }",
        inline: "let mut input = new Balance { left: original, right: 9, };
                 let _ = 42 / divisor;
                 let saved = input;
                 input.left = changed;
                 let mut update = saved;
                 update.left += amount;
                 require update.left + saved.left == expected;
                 require input.left == changed;
                 require input.right == 9;",
        abstraction: "let mut input = new Balance { left: original, right: 9, };
                      let actual = quote(42 / divisor, input, { input.left = changed; amount });
                      require actual == expected;
                      require input.left == changed;
                      require input.right == 9;",
        inputs: [(11, 7, 3, 2, 25, 0), (11, 7, 3, 0, 25, DIVISION), (11, 7, 3, 2, 28, ASSERTION)]
            .into_iter()
            .map(|(original, changed, amount, divisor, expected, exit_code)| Input {
                arguments: vec![Arg::U64(original), Arg::U64(changed), Arg::U64(amount), Arg::U64(divisor), Arg::U64(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&case, "quote", 0, 1, true);
    assert_calls(&compile_case(&case, true, CompilerDiagnostics::default()), "settle", 0);
}

#[test]
fn single_use_helpers_match_handwritten_large_bodies() {
    const TERMS: u128 = 144;
    let statements = (1..=TERMS).map(|index| format!("let sum_{index} = sum_{} + amount;\n", index - 1)).collect::<String>();
    for branched in [false, true] {
        let body = format!("let sum_0 = seed;\n{statements}");
        let (result, name) = if branched {
            (format!("if enabled {{ {body} sum_{TERMS} }} else {{ seed }}"), "large_single_use_branch")
        } else {
            (format!("{{ {body} sum_{TERMS} }}"), "large_single_use_value")
        };
        let used_parameters = if branched { "enabled: bool, " } else { "" };
        let used_arguments = if branched { "enabled, " } else { "" };
        let witness_enabled = if branched { "witness enabled: bool, " } else { "" };
        let case = Case {
            name,
            declarations: "",
            parameters: &format!("{witness_enabled}witness seed: u128, witness amount: u128, witness expected: u128"),
            helper: &format!("private fn total({used_parameters}seed: u128, amount: u128) -> u128 {{ {result} }}"),
            inline: &format!("let answer = {result}; require answer == expected;"),
            abstraction: &format!("let answer = total({used_arguments}seed, amount); require answer == expected;"),
            inputs: [
                (true, 7, 3, 7 + TERMS * 3, 0),
                (true, 7, 3, 7 + TERMS * 3 + 1, ASSERTION),
                (true, u128::MAX - 40, 1, 0, OVERFLOW),
                (false, u128::MAX, 1, u128::MAX, if branched { 0 } else { OVERFLOW }),
            ]
            .into_iter()
            .map(|(enabled, seed, amount, expected, exit_code)| Input {
                arguments: branched
                    .then_some(Arg::Bool(enabled))
                    .into_iter()
                    .chain([Arg::U128(seed), Arg::U128(amount), Arg::U128(expected)])
                    .collect(),
                exit_code,
            })
            .collect(),
        };
        check_pair(&case, "total", 0, 1, true);
    }
}

#[test]
fn inlined_early_returns_skip_unselected_checked_arithmetic() {
    let case = Case {
        name: "helper_early_returns",
        declarations: "",
        parameters: "witness allowed: bool, witness first: bool, witness value: u128, witness expected: u128",
        helper: "private fn choose(allowed: bool, first: bool, value: u128) -> u128 {
                     if !allowed { return 0; }
                     if first { return value + 1; }
                     return value;
                 }",
        inline: "let chosen = if !allowed { 0 as u128 } else { if first { value + 1 } else { value } }; require chosen == expected;",
        abstraction: "let chosen = choose(allowed, first, value); require chosen == expected;",
        inputs: [
            (true, false, u128::MAX, u128::MAX, 0),
            (true, true, 2, 3, 0),
            (true, true, u128::MAX, 0, OVERFLOW),
            (false, true, u128::MAX, 0, 0),
            (true, false, 2, 3, ASSERTION),
        ]
        .into_iter()
        .map(|(allowed, first, value, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(allowed), Arg::Bool(first), Arg::U128(value), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "choose", 0, 1, true);
}

#[test]
fn mutable_scalar_parameters_are_local_to_the_inlined_body() {
    let mutable_parameter = Case {
        name: "mutable_parameter",
        declarations: "",
        parameters: "witness value: u128, witness increment: u128, witness expected: u128",
        helper: "private fn advance(mut x: u128, amount: u128) -> u128 { x = x + amount; return x; }",
        inline: "let mut original = value; let answer = { let mut local = original; local = local + increment; local };
                 require answer == expected; require original == value; original = increment; require answer == expected;",
        abstraction: "let mut original = value; let answer = advance(original, increment);
                      require answer == expected; require original == value; original = increment; require answer == expected;",
        inputs: [((1 << 80), 5, (1 << 80) + 5, 0), (17, 4, 22, ASSERTION), (u128::MAX, 1, 0, OVERFLOW)]
            .into_iter()
            .map(|(value, increment, expected, exit_code)| Input {
                arguments: vec![Arg::U128(value), Arg::U128(increment), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&mutable_parameter, "advance", 0, 1, true);
}

#[test]
fn predicates_context_reads_and_mutable_value_results_erase_their_calls() {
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
    check_pair(&guard, "guarded", 0, 1, true);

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
    check_pair(&observation, "guarded", 0, 1, true);

    let mutable_record = Case {
        name: "mutable_record_snapshot",
        declarations: "private struct Pair<T: fixed_value> { left: T, right: T, }",
        parameters: "witness value: u64, witness changed: u64",
        helper: "private fn keep(x: Pair<u64>) -> Pair<u64> { let saved = x; return saved; }",
        inline: "let mut pair = new Pair<u64> { left: 1, right: value, }; let saved = pair;
                 pair.right = changed; require saved.right == value; require pair.right == changed;",
        abstraction: "let mut pair = new Pair<u64> { left: 1, right: value, }; let saved = keep(pair);
                      pair.right = changed; require saved.right == value; require pair.right == changed;",
        inputs: vec![Input { arguments: vec![Arg::U64(17), Arg::U64(65)], exit_code: 0 }],
    };
    check_pair(&mutable_record, "keep", 0, 1, true);
}

#[test]
fn inlined_context_reads_keep_their_typed_effect_and_checked_failure() {
    let case = Case {
        name: "conditional_witness_size",
        declarations: "",
        parameters: "witness inspect: bool, witness index: u64, witness expected: bool",
        helper: "pub fn present(inspect: bool, index: u64) -> bool {
                     if inspect { witness::size(source::input(index)) > 0 } else { false }
                 }",
        inline: "let actual = if inspect { witness::size(source::input(index)) > 0 } else { false };
                 require actual == expected;",
        abstraction: "let actual = present(inspect, index); require actual == expected;",
        inputs: [
            (false, 1, false, 0),
            (true, 0, true, 0),
            (true, 0, false, ASSERTION),
            (true, 1, true, CellScriptRuntimeError::SyscallFailed as i64),
        ]
        .into_iter()
        .map(|(inspect, index, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(inspect), Arg::U64(index), Arg::Bool(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "present", 0, 1, true);
    let erased = compile_case(&case, true, CompilerDiagnostics::default());
    let called = compile_case(&case, true, CompilerDiagnostics::default().without(OptimizationPass::Inlining));
    let plain = compile_case(&case, false, CompilerDiagnostics::default());
    let effects = &erased.metadata.actions[0].effects;
    assert!(!effects.is_empty());
    assert_eq!(effects, &called.metadata.actions[0].effects);
    assert_eq!(effects, &plain.metadata.actions[0].effects);
    assert_eq!(erased.metadata.interface_hash, called.metadata.interface_hash);
}

#[test]
fn typed_context_views_preserve_provenance_without_a_helper_frame() {
    let input_view = Case {
        name: "typed_input_view_abstraction",
        declarations: "resource Coin has store { amount: u64, }",
        parameters: "witness index: u64, witness expected: u64",
        helper: "private fn capacity(view: InputView<Coin>) -> u64 { view.capacity }",
        inline: "let view = ckb::input::<Coin>(index); require view.capacity == expected;",
        abstraction: "let view = ckb::input::<Coin>(index); require capacity(view) == expected;",
        inputs: [(0, 100_000_000_000, 0), (0, 0, ASSERTION), (1, 0, CellScriptRuntimeError::CkbSourceViewInvalid as i64)]
            .into_iter()
            .map(|(index, expected, exit_code)| Input { arguments: vec![Arg::U64(index), Arg::U64(expected)], exit_code })
            .collect(),
    };
    check_pair(&input_view, "capacity", 0, 1, true);
    let standard = compile_case(&input_view, true, CompilerDiagnostics::default());
    let ordinary = compile_case(&input_view, true, CompilerDiagnostics::default().without(OptimizationPass::Inlining));
    assert_eq!(standard.metadata.actions[0].effects, ordinary.metadata.actions[0].effects);
    assert_eq!(standard.metadata.interface_hash, ordinary.metadata.interface_hash);
}

#[test]
fn bounded_witness_view_parameters_preserve_provenance_without_a_helper_frame() {
    let witness = Case {
        name: "bounded_witness_view_abstraction",
        declarations: "",
        parameters: "witness expected: bool",
        helper: "private fn present(view: WitnessBytesView<entry, 64>) -> bool { view.size > 0 }",
        inline: "let view = witness::bounded_entry(source::input(0), 64); require (view.size > 0) == expected;",
        abstraction: "let view = witness::bounded_entry(source::input(0), 64); require present(view) == expected;",
        inputs: [(true, 0), (false, ASSERTION)]
            .into_iter()
            .map(|(expected, exit_code)| Input { arguments: vec![Arg::Bool(expected)], exit_code })
            .collect(),
    };
    check_pair(&witness, "present", 0, 1, true);
    let standard = compile_case(&witness, true, CompilerDiagnostics::default());
    let ordinary = compile_case(&witness, true, CompilerDiagnostics::default().without(OptimizationPass::Inlining));
    assert_eq!(standard.metadata.actions[0].effects, ordinary.metadata.actions[0].effects);
    assert_eq!(standard.metadata.interface_hash, ordinary.metadata.interface_hash);

    let forwarded = Case {
        name: "forwarded_witness_view_abstraction",
        declarations: "",
        parameters: "witness offset: u64",
        helper: "private fn read(view: WitnessBytesView<entry, 64>, offset: u64) -> u64 {
                     let alias = view; witness::u64_le(alias, offset)
                 }
                 private fn inspect(view: WitnessBytesView<entry, 64>, offset: u64) -> u64 { read(view, offset) }",
        inline: "let view = witness::bounded_entry(source::input(0), 64); let _ = witness::u64_le(view, offset);",
        abstraction: "let view = witness::bounded_entry(source::input(0), 64); let _ = inspect(view, offset);",
        inputs: [(0, 0), (u64::MAX, CellScriptRuntimeError::BoundsCheckFailed as i64)]
            .into_iter()
            .map(|(offset, exit_code)| Input { arguments: vec![Arg::U64(offset)], exit_code })
            .collect(),
    };
    check_pair(&forwarded, "inspect", 0, 1, true);
    assert_calls(&compile_case(&forwarded, true, CompilerDiagnostics::default()), "read", 0);
}

#[test]
fn borrowed_reads_and_boolean_record_forwarding_erase_their_calls() {
    let borrowed = Case {
        name: "borrowed_argument",
        declarations: "struct Value { number: u64, }",
        parameters: "witness value: u64, witness expected: u64",
        helper: "private fn keep(record: &Value, marker: u64) -> u64 { let _ = marker; return record.number; }",
        inline: "let record = new Value { number: value, }; require record.number == expected;",
        abstraction: "let record = new Value { number: value, }; require keep(&record, 0) == expected;",
        inputs: scalar_inputs(),
    };
    check_pair(&borrowed, "keep", 0, 1, true);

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
    check_pair(&other_record, "keep", 0, 1, true);
}

#[test]
fn borrowed_projections_compose_with_wide_checked_arithmetic_and_independent_arguments() {
    let case = Case {
        name: "borrowed_wide_projection",
        declarations: "private struct Value<T: fixed_value> { payload: T, }",
        parameters: "witness before: u128, witness after: u128, witness divisor: u128, witness expected: u128",
        helper: "private fn payload(value: &Value<u128>) -> u128 { value.payload }
                 private fn ratio(value: &Value<u128>, divisor: u128) -> u128 { payload(value) / divisor }",
        inline: "let mut current = before; let value = new Value<u128> { payload: current, };
                 current = after; let computed = value.payload / divisor;
                 require current == after; require computed == expected;",
        abstraction: "let mut current = before; let value = new Value<u128> { payload: current, };
                      let computed = ratio(&value, { current = after; divisor });
                      require current == after; require computed == expected;",
        inputs: [(1 << 80, 0, 2, 1 << 79, 0), (1 << 80, u128::MAX, 2, 1 << 80, ASSERTION), (1 << 80, u128::MAX, 0, 0, DIVISION)]
            .into_iter()
            .map(|(before, after, divisor, expected, exit_code)| Input {
                arguments: vec![Arg::U128(before), Arg::U128(after), Arg::U128(divisor), Arg::U128(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&case, "ratio", 0, 1, true);
    assert_calls(&compile_case(&case, true, CompilerDiagnostics::default()), "payload", 0);
}

#[test]
fn reference_locals_and_scalar_dereferences_erase_their_calls() {
    let local = Case {
        name: "borrowed_local",
        declarations: "private struct Value { payload: u64, }",
        parameters: "witness value: u64, witness expected: u64",
        helper: "private fn read(record: &Value) -> u64 { record.payload }",
        inline: "let data = new Value { payload: value, }; let reference = &data; require reference.payload == expected;",
        abstraction: "let data = new Value { payload: value, }; let reference = &data; require read(reference) == expected;",
        inputs: scalar_inputs(),
    };
    check_pair(&local, "read", 0, 1, true);

    let scalar = Case {
        name: "borrowed_scalar_deref",
        declarations: "",
        parameters: "witness value: u64, witness expected: u64",
        helper: "private fn read(value: &u64) -> u64 { *value }",
        inline: "require value == expected;",
        abstraction: "require read(&value) == expected;",
        inputs: scalar_inputs(),
    };
    check_pair(&scalar, "read", 0, 1, true);

    let mutable = Case {
        name: "borrowed_mutable_owner",
        declarations: "private struct Value { payload: u64, }",
        parameters: "witness value: u64, witness changed: u64",
        helper: "private fn read(record: &Value, marker: u64) -> u64 { let _ = marker; return record.payload; }",
        inline: "let mut data = new Value { payload: value, }; let saved = data.payload;
                 data.payload = changed; require saved == value; require data.payload == changed;",
        abstraction: "let mut data = new Value { payload: value, }; let saved = read(&data, 0);
                      data.payload = changed; require saved == value; require data.payload == changed;",
        inputs: vec![Input { arguments: vec![Arg::U64(17), Arg::U64(65)], exit_code: 0 }],
    };
    check_pair(&mutable, "read", 0, 1, true);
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
fn package_resolution_erases_distinct_imported_and_private_helpers() {
    let package = tempfile::tempdir().unwrap();
    let root = package.path().join("app");
    let dependency = package.path().join("arithmetic");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(dependency.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        "[package]\nname = \"inline_modules\"\nversion = \"0.1.0\"\nedition = \"2027\"\ncellscript_version = \">=0.40.0-alpha.1\"\nentry = \"src/main.cell\"\n[dependencies]\narithmetic = { path = \"../arithmetic\" }\n",
    )
    .unwrap();
    std::fs::write(
        dependency.join("Cell.toml"),
        "[package]\nname = \"arithmetic\"\nversion = \"0.1.0\"\nedition = \"2027\"\ncellscript_version = \">=0.40.0-alpha.1\"\nentry = \"src/main.cell\"\n",
    )
    .unwrap();
    std::fs::write(
        dependency.join("src/main.cell"),
        "module wide_arithmetic;
         private fn increment(value: u128) -> u128 { value + 1 }
         pub fn normalize(value: u128) -> u128 { let next = increment(value); next - 1 }",
    )
    .unwrap();
    std::fs::write(
        root.join("src/library.cell"),
        "module library;
         pub fn keep(a: u128, b: u64) -> u128 { let _ = b; return a; }
         pub fn identity<T: fixed_value>(value: T) -> T { let saved = value; return saved; }",
    )
    .unwrap();
    std::fs::write(
        root.join("src/main.cell"),
        "module caller;
         use library::keep as imported;
         use wide_arithmetic::normalize;
         private fn keep(a: u128) -> u128 { let saved = a; return saved; }
         action verify(witness original: u128, witness changed: u128, witness expected: u128) {
             let local = caller::keep(a: original);
             let mut x = original;
             let remote = imported(x, { x = changed; 0 });
             let generic = library::identity::<u128>(remote);
             require local == expected;
             require normalize(generic) == expected;
             require x == changed;
         }",
    )
    .unwrap();
    let lock = std::process::Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(&root).args(["lock", "--json"]).output().unwrap();
    assert!(lock.status.success(), "{}", String::from_utf8_lossy(&lock.stdout));
    let path = camino::Utf8Path::from_path(&root).unwrap();
    let compile = |diagnostics| {
        let result = cellscript::compile_path_with_executable_surface_policy(
            path,
            CompileOptions { target: Some("riscv64-elf".into()), source_contracts: true, diagnostics, ..Default::default() },
            None,
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        result
    };
    let standard = compile(CompilerDiagnostics::default());
    let ordinary = compile(CompilerDiagnostics::default().without(OptimizationPass::Inlining));
    assert_eq!(standard.metadata.interface_hash, ordinary.metadata.interface_hash);
    let callables = &ordinary.verified_lowering_record.as_ref().unwrap().typed_semantics.entries;
    let owner = format!("__cellscript.ext.{}.", hex::encode("library"));
    let generic = callables.iter().find(|entry| entry.name.starts_with(&format!("{owner}identity"))).unwrap();
    let arithmetic = format!("__cellscript.ext.{}.", hex::encode("wide_arithmetic"));
    for target in
        ["keep", &format!("{owner}keep"), &generic.name, &format!("{arithmetic}normalize"), &format!("{arithmetic}increment")]
    {
        assert_calls(&standard, target, 0);
        assert_calls(&ordinary, target, 1);
    }
    let inputs = [
        Input { arguments: vec![Arg::U128(1 << 80), Arg::U128(65), Arg::U128(1 << 80)], exit_code: 0 },
        Input { arguments: vec![Arg::U128(1 << 80), Arg::U128(65), Arg::U128(65)], exit_code: ASSERTION },
        Input { arguments: vec![Arg::U128(u128::MAX), Arg::U128(65), Arg::U128(u128::MAX)], exit_code: OVERFLOW },
    ];
    let plain = compile_with_executable_surface_policy(
        "module caller;
         action verify(witness original: u128, witness changed: u128, witness expected: u128) {
             let local = original;
             let mut x = original;
             let remote = x;
             x = changed;
             require local == expected;
             let next = remote + 1;
             require next - 1 == expected;
             require x == changed;
         }",
        CompileOptions { target: Some("riscv64-elf".into()), source_contracts: true, ..Default::default() },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    plain.validate().unwrap();
    let optimized = observe(&standard, &inputs, "package imports");
    let called = observe(&ordinary, &inputs, "package imports with calls");
    let plain = observe(&plain, &inputs, "handwritten package");
    assert!(optimized.text_bytes < called.text_bytes);
    assert!(optimized.success_cycles[0] < called.success_cycles[0]);
    assert!(optimized.text_bytes <= plain.text_bytes);
    assert!(optimized.success_cycles[0] <= plain.success_cycles[0]);
    println!(
        "linked_package {} bytes {:?} cycles (handwritten {} bytes {:?} cycles)",
        optimized.text_bytes, optimized.success_cycles, plain.text_bytes, plain.success_cycles
    );
}

#[test]
fn nested_control_flow_helpers_use_the_callers_frame() {
    let case = Case {
        name: "loop_with_checked_branch_helper",
        declarations: "",
        parameters: "witness increase: bool, witness count: u64, witness initial: u128, witness step: u128, witness expected: u128",
        helper: "private fn adjust(increase: bool, value: u128, step: u128) -> u128 {
                     if increase { value + step } else { value - step }
                 }
                 private fn apply(increase: bool, count: u64, initial: u128, step: u128) -> u128 {
                     let mut rounds = count; let mut total = initial;
                     while rounds != 0 { total = adjust(increase, total, step); rounds = rounds - 1; }
                     total
                 }",
        inline: "let mut rounds = count; let mut total = initial;
                 while rounds != 0 {
                     total = if increase { total + step } else { total - step };
                     rounds = rounds - 1;
                 }
                 require total == expected;",
        abstraction: "require apply(increase, count, initial, step) == expected;",
        inputs: [
            (true, 0, u128::MAX, 1, u128::MAX, 0),
            (true, 3, 1 << 80, 2, (1 << 80) + 6, 0),
            (false, 3, 1 << 81, 2, (1 << 81) - 6, 0),
            (true, 2, u128::MAX - 1, 1, 0, OVERFLOW),
            (false, 3, 5, 2, 0, OVERFLOW),
            (true, 3, 17, 1, 19, ASSERTION),
        ]
        .into_iter()
        .map(|(increase, count, initial, step, expected, exit_code)| Input {
            arguments: vec![Arg::Bool(increase), Arg::U64(count), Arg::U128(initial), Arg::U128(step), Arg::U128(expected)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&case, "apply", 0, 1, true);
    let result = compile_case(&case, true, CompilerDiagnostics::default());
    assert_calls(&result, "adjust", 0);

    let snapshots = Case {
        name: "nested_loop_keeps_value_snapshots",
        declarations: "",
        parameters: "witness initial: u64, witness step: u64, witness count: u64, witness expected: u64",
        helper: "private fn save(value: u64) -> u64 { value }
                 private fn accumulate(initial: u64, step: u64, count: u64) -> u64 {
                     let mut current = initial; let mut sum: u64 = 0; let mut left = count;
                     while left != 0 {
                         let before = save(current); current = current + step;
                         sum = sum + before; left = left - 1;
                     }
                     sum
                 }",
        inline: "let mut current = initial; let mut sum: u64 = 0; let mut left = count;
                 while left != 0 {
                     let before = current; current = current + step;
                     sum = sum + before; left = left - 1;
                 }
                 require sum == expected;",
        abstraction: "require accumulate(initial, step, count) == expected;",
        inputs: [(17, 5, 0, 0, 0), (17, 5, 2, 39, 0), (17, 5, 2, 49, ASSERTION)]
            .into_iter()
            .map(|(initial, step, count, expected, exit_code)| Input {
                arguments: vec![Arg::U64(initial), Arg::U64(step), Arg::U64(count), Arg::U64(expected)],
                exit_code,
            })
            .collect(),
    };
    check_pair(&snapshots, "accumulate", 0, 1, true);
}

#[test]
fn replayed_short_circuit_preserves_fallible_reads_and_literal_bounds() {
    let guarded = Case {
        name: "replayed_short_circuit",
        declarations: "error Invalid { Size = 43, }",
        parameters: "witness enabled: bool, witness divisor: u64",
        helper: "fn valid(enabled: bool, divisor: u64, width: u64) -> bool {
            return enabled && width <= 4294967275 && 42 / divisor == 20 + width;
        }",
        inline: "require enabled else Invalid::Size; require 42 / divisor == 21 else Invalid::Size;",
        abstraction: "require valid(enabled, divisor, 1) else Invalid::Size;",
        inputs: [(false, 0, 43), (true, 0, DIVISION), (true, 2, 0), (true, 3, 43)]
            .into_iter()
            .map(|(enabled, divisor, exit_code)| Input { arguments: vec![Arg::Bool(enabled), Arg::U64(divisor)], exit_code })
            .collect(),
    };
    check_pair(&guarded, "valid", 0, 1, true);
    let dynamic = Case {
        name: "replayed_dynamic_width",
        parameters: "witness enabled: bool, witness divisor: u64, witness width: u64",
        inline: "require enabled && width <= 4294967275 && 42 / divisor == 20 + width else Invalid::Size;",
        abstraction: "require valid(enabled, divisor, width) else Invalid::Size;",
        inputs: [(true, 0, u64::MAX, 43), (false, 0, 1, 43), (true, 0, 1, DIVISION), (true, 2, 1, 0), (true, 2, 2, 43)]
            .into_iter()
            .map(|(enabled, divisor, width, exit_code)| Input {
                arguments: vec![Arg::Bool(enabled), Arg::U64(divisor), Arg::U64(width)],
                exit_code,
            })
            .collect(),
        ..guarded
    };
    check_pair(&dynamic, "valid", 0, 1, true);
}

#[test]
fn leading_literal_guard_keeps_the_prelude_and_short_circuit_order() {
    let fixed = Case {
        name: "leading_literal_guard",
        declarations: "error Invalid { Size = 43, Disabled = 44, }",
        parameters: "witness enabled: bool, witness divisor: u64, witness remaining: u64",
        helper: "fn invalid(size: u64, width: u64, rest: u64) -> bool {
            return width > 4294967275 || size < 20 + width || 42 / rest == 0;
        }",
        inline: "require enabled else Invalid::Disabled;
                 let size = 42 / divisor;
                 if size < 21 || 42 / remaining == 0 { require false else Invalid::Size; }",
        abstraction: "require enabled else Invalid::Disabled;
                      let size = 42 / divisor;
                      if invalid(size, 1, remaining) { require false else Invalid::Size; }",
        inputs: [
            (false, 0, 0, 44),
            (true, 0, 1, DIVISION),
            (true, 3, 0, 43),
            (true, 2, 0, DIVISION),
            (true, 2, 1, 0),
            (true, 1, 43, 43),
        ]
        .into_iter()
        .map(|(enabled, divisor, remaining, exit_code)| Input {
            arguments: vec![Arg::Bool(enabled), Arg::U64(divisor), Arg::U64(remaining)],
            exit_code,
        })
        .collect(),
    };
    check_pair(&fixed, "invalid", 0, 1, true);
    let dynamic = Case {
        name: "leading_dynamic_width",
        parameters: "witness width: u64, witness divisor: u64, witness remaining: u64",
        inline: "let size = 42 / divisor;
                 if width > 4294967275 || size < 20 + width || 42 / remaining == 0 { require false else Invalid::Size; }",
        abstraction: "let size = 42 / divisor;
                      if invalid(size, width, remaining) { require false else Invalid::Size; }",
        inputs: [(u64::MAX, 0, 0, DIVISION), (u64::MAX, 1, 0, 43), (2, 2, 0, 43), (1, 2, 0, DIVISION), (1, 2, 1, 0)]
            .into_iter()
            .map(|(width, divisor, rest, exit_code)| Input {
                arguments: vec![Arg::U64(width), Arg::U64(divisor), Arg::U64(rest)],
                exit_code,
            })
            .collect(),
        ..fixed
    };
    check_pair(&dynamic, "invalid", 0, 1, true);
    let chain = Case {
        name: "literal_bound_followed_by_ordered_guards",
        helper: "fn invalid(size: u64, width: u64, rest: u64) -> bool {
            return width > 4294967275 || size < 20 + width || size != 21 || 42 / rest == 0;
        }",
        inline: "let size = 42 / divisor;
                 if size < 21 || size != 21 || 42 / remaining == 0 { require false else Invalid::Size; }",
        abstraction: "let size = 42 / divisor;
                      if invalid(size, 1, remaining) { require false else Invalid::Size; }",
        inputs: [(0, 0, DIVISION), (3, 0, 43), (1, 0, 43), (2, 0, DIVISION), (2, 1, 0), (2, 43, 43)]
            .into_iter()
            .map(|(divisor, rest, exit_code)| Input { arguments: vec![Arg::Bool(true), Arg::U64(divisor), Arg::U64(rest)], exit_code })
            .collect(),
        ..fixed
    };
    check_pair(&chain, "invalid", 0, 1, true);
    let rejected = Case {
        name: "leading_excess_width",
        inline: "let size = 42 / divisor; require false else Invalid::Size;",
        abstraction: "let size = 42 / divisor;
                      if invalid(size, 18446744073709551615, remaining) { require false else Invalid::Size; }",
        inputs: [(0, DIVISION), (1, 43)]
            .into_iter()
            .map(|(divisor, exit_code)| Input { arguments: vec![Arg::Bool(true), Arg::U64(divisor), Arg::U64(0)], exit_code })
            .collect(),
        ..fixed
    };
    check_pair(&rejected, "invalid", 0, 1, false);
}

#[test]
fn inlined_extent_guards_preserve_the_failure_path_and_the_single_read() {
    let exact = Case {
        name: "literal_script_extent",
        declarations: "error Invalid { Empty = 19, Width = 13, }",
        parameters: "witness total: u64, witness divisor: u64",
        helper: "fn exact(n: u64, width: u64) -> bool {
            return width <= 4294967242 && n == 53 + width;
        }",
        inline: "let n = total / divisor;
                 require n > 53 else Invalid::Empty;
                 require n == 85 else Invalid::Width;",
        abstraction: "let n = total / divisor;
                      require n > 53 else Invalid::Empty;
                      require exact(n, 32) else Invalid::Width;",
        inputs: [(85, 1, 0), (170, 2, 0), (53, 1, 19), (84, 1, 13), (86, 1, 13), (53, 0, DIVISION)]
            .into_iter()
            .map(|(total, divisor, exit_code)| Input { arguments: vec![Arg::U64(total), Arg::U64(divisor)], exit_code })
            .collect(),
    };
    check_pair(&exact, "exact", 0, 1, true);
    let comparison = Case {
        name: "literal_width_range",
        helper: "fn invalid(n: u64, width: u64) -> bool {
            return width > 32 || width == 0 || n != 53 + width;
        }",
        inline: "let n = total / divisor;
                 if n != 73 { require false else Invalid::Width; }",
        abstraction: "let n = total / divisor;
                      if invalid(n, 20) { require false else Invalid::Width; }",
        inputs: [(73, 1, 0), (146, 2, 0), (0, 0, DIVISION), (72, 1, 13), (74, 1, 13)]
            .into_iter()
            .map(|(total, divisor, exit_code)| Input { arguments: vec![Arg::U64(total), Arg::U64(divisor)], exit_code })
            .collect(),
        ..exact
    };
    check_pair(&comparison, "invalid", 0, 1, true);
    for (name, body) in [
        ("zero_width", "if invalid(total / divisor, 0) { require false else Invalid::Width; }"),
        ("wide_width", "if invalid(total / divisor, 33) { require false else Invalid::Width; }"),
    ] {
        let rejected = Case {
            name,
            abstraction: body,
            inline: "let n = total / divisor; require false else Invalid::Width;",
            inputs: [(0, 0, DIVISION), (53, 1, 13), (86, 1, 13)]
                .into_iter()
                .map(|(total, divisor, exit_code)| Input { arguments: vec![Arg::U64(total), Arg::U64(divisor)], exit_code })
                .collect(),
            ..comparison
        };
        check_pair(&rejected, "invalid", 0, 1, false);
    }
}

#[test]
fn literal_byte_words_cost_the_same_as_packed_integers_and_preserve_failure_order() {
    let case = Case {
        name: "literal_words",
        declarations: "",
        parameters: "witness tag: u64",
        helper: r#"private fn word(bytes: [u8; 4]) -> u64 {
            return bytes[0] as u64 + (bytes[1] as u64) * 256 +
                   (bytes[2] as u64) * 65536 + (bytes[3] as u64) * 16777216;
        }"#,
        inline: "require tag == 0x6c707061;",
        abstraction: r#"require tag == word(b"appl");"#,
        inputs: vec![
            Input { arguments: vec![Arg::U64(0x6c707061)], exit_code: 0 },
            Input { arguments: vec![Arg::U64(0x6170706c)], exit_code: ASSERTION },
        ],
    };
    let standard = CompilerDiagnostics::default();
    let packed = measure(&case, false, standard);
    let folded = measure(&case, true, standard);
    assert_eq!(packed.text_bytes, folded.text_bytes);
    assert_eq!(packed.success_cycles, folded.success_cycles);
    let partial = Case {
        helper: r#"private fn quotient(bytes: [u8; 2]) -> u64 {
            return (bytes[0] as u64) / (bytes[1] as u64);
        }
        private fn advance(bytes: [u8; 1]) -> u64 {
            return (bytes[0] as u64) + 18446744073709551615;
        }"#,
        abstraction: r#"require tag != 0;
            require advance(b"\x01") == 0;
            if tag == 1 { require quotient(b"A\x00") > 0; }"#,
        inputs: [ASSERTION, DIVISION, 0]
            .into_iter()
            .enumerate()
            .map(|(tag, exit_code)| Input { arguments: vec![Arg::U64(tag as u64)], exit_code })
            .collect(),
        ..case
    };
    for diagnostics in [standard, standard.without(OptimizationPass::ConstantFolding), CompilerDiagnostics::without_optimizations()] {
        measure(&partial, true, diagnostics);
    }
}
