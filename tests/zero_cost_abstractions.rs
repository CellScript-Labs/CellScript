//! Paired checked ELF and CKB-VM measurements of authoring abstractions.

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

#[path = "zero_cost_abstractions/semantics.rs"]
mod semantics;

#[path = "zero_cost_abstractions/sum_results.rs"]
mod sum_results;

use cellscript::runtime_errors::CellScriptRuntimeError;
use cellscript::{
    compile_with_executable_surface_policy, CompileOptions, CompileResult, CompilerDiagnostics, EntryWitnessArg as Arg,
    ExecutableSurfacePolicy, OptimizationPass,
};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};
use serde::Serialize;

struct Input {
    arguments: Vec<Arg>,
    exit_code: i64,
}

const ASSERTION: i64 = CellScriptRuntimeError::AssertionFailed as i64;
const DIVISION: i64 = CellScriptRuntimeError::NumericOrDiscriminantInvalid as i64;
const OVERFLOW: i64 = CellScriptRuntimeError::AggregateAmountMismatch as i64;

struct Case<'a> {
    name: &'a str,
    declarations: &'a str,
    parameters: &'a str,
    helper: &'a str,
    inline: &'a str,
    abstraction: &'a str,
    inputs: Vec<Input>,
}

fn scalar_inputs() -> Vec<Input> {
    [(0, 0, 0), (17, 17, 0), (u64::MAX, u64::MAX, 0), (17, 22, ASSERTION)]
        .into_iter()
        .map(|(value, expected, exit_code)| Input { arguments: vec![Arg::U64(value), Arg::U64(expected)], exit_code })
        .collect()
}

fn cases() -> Vec<Case<'static>> {
    vec![
        Case {
            name: "argument_labels",
            declarations: "private fn select(value: u64, mask: u64) -> u64 { value & mask }",
            parameters: "witness value: u64, witness expected: u64",
            helper: "",
            inline: "require select(value, 255) == expected;",
            abstraction: "require select(value: value, mask: 255) == expected;",
            inputs: vec![
                Input { arguments: vec![Arg::U64(257), Arg::U64(1)], exit_code: 0 },
                Input { arguments: vec![Arg::U64(257), Arg::U64(2)], exit_code: ASSERTION },
            ],
        },
        Case {
            name: "named_array_bound",
            declarations: "const ITEMS: u32 = 2;",
            parameters: "witness value: u64, witness expected: u64",
            helper: "",
            inline: "let values: [u64; 2] = [0, value]; require values[1] == expected;",
            abstraction: "let values: [u64; ITEMS] = [0, value]; require values[1] == expected;",
            inputs: scalar_inputs(),
        },
        Case {
            name: "immutable_local_forwarding",
            declarations: "",
            parameters: "witness value: u64, witness expected: u64",
            helper: "private fn forward(value: u64) -> u64 { let local: u64 = value; return local; }",
            inline: "require value == expected;",
            abstraction: "require forward(value) == expected;",
            inputs: scalar_inputs(),
        },
        Case {
            name: "generic_wide_forwarding",
            declarations: "",
            parameters: "witness value: u128, witness expected: u128",
            helper: "private fn identity<T: fixed_value>(value: T) -> T { value }",
            inline: "require value == expected;",
            abstraction: "require identity::<u128>(value) == expected;",
            inputs: vec![
                Input { arguments: vec![Arg::U128(1 << 80), Arg::U128(1 << 80)], exit_code: 0 },
                Input { arguments: vec![Arg::U128(u128::MAX), Arg::U128(u128::MAX)], exit_code: 0 },
                Input { arguments: vec![Arg::U128(1 << 80), Arg::U128(0)], exit_code: ASSERTION },
            ],
        },
        Case {
            name: "generic_record_forwarding",
            declarations: "private struct Pair<T: fixed_value> { left: T, right: T, }",
            parameters: "witness value: u64, witness expected: u64",
            helper: "private fn identity<T: fixed_value>(value: T) -> T { value }",
            inline: "let pair = new Pair<u64> { left: 9, right: value, }; let Pair { right, .. } = pair; require right == expected;",
            abstraction: "let pair = new Pair<u64> { left: 9, right: value, }; let Pair { right, .. } = identity::<Pair<u64>>(pair); require right == expected;",
            inputs: scalar_inputs(),
        },
        Case {
            name: "checked_wide_arithmetic",
            declarations: "",
            parameters: "witness left: u128, witness right: u128, witness expected: u128",
            helper: "private fn sum(left: u128, right: u128) -> u128 { left + right }",
            inline: "let total = left + right; require total == expected;",
            abstraction: "let total = sum(left, right); require total == expected;",
            inputs: [(7, 9, 16, 0), (u128::MAX - 1, 1, u128::MAX, 0), (7, 9, 17, ASSERTION), (u128::MAX, 1, 0, OVERFLOW)]
                .into_iter()
                .map(|(left, right, expected, exit_code)| Input {
                    arguments: vec![Arg::U128(left), Arg::U128(right), Arg::U128(expected)],
                    exit_code,
                })
                .collect(),
        },
        Case {
            name: "argument_evaluation_order",
            declarations: "",
            parameters: "witness value: u64, witness expected: u64",
            helper: "private fn first(first: u64, second: u64) -> u64 { let _ = second; return first; }",
            inline: "let mut evaluations: u64 = 0;
                     let selected = { evaluations = 1; value };
                     let _ = { evaluations = evaluations * 10 + 2; 0 };
                     require evaluations == 12;
                     require selected == expected;",
            abstraction: "let mut evaluations: u64 = 0;
                          let selected = first({ evaluations = 1; value }, { evaluations = evaluations * 10 + 2; 0 });
                          require evaluations == 12;
                          require selected == expected;",
            inputs: scalar_inputs(),
        },
        Case {
            name: "unused_argument_failure",
            declarations: "",
            parameters: "witness value: u64, witness divisor: u64, witness expected: u64",
            helper: "private fn first(first: u64, second: u64) -> u64 { let _ = second; return first; }",
            inline: "let _ = 42 / divisor; require value == expected;",
            abstraction: "require first(value, 42 / divisor) == expected;",
            inputs: [(17, 1, 17, 0), (17, 1, 18, ASSERTION), (17, 0, 17, DIVISION)]
                .into_iter()
                .map(|(value, divisor, expected, exit_code)| Input {
                    arguments: vec![Arg::U64(value), Arg::U64(divisor), Arg::U64(expected)],
                    exit_code,
                })
                .collect(),
        },
        Case {
            name: "mutable_input_snapshot",
            declarations: "",
            parameters: "witness original: u64, witness changed: u64",
            helper: "private fn snapshot(value: u64) -> u64 { let copy: u64 = value; return copy; }",
            inline: "let mut local = original; let saved = local; local = changed; require saved == original; require local == changed;",
            abstraction: "let mut local = original; let saved = snapshot(local); local = changed; require saved == original; require local == changed;",
            inputs: vec![Input { arguments: vec![Arg::U64(17), Arg::U64(65)], exit_code: 0 }],
        },
    ]
}

#[derive(Serialize)]
struct Measurement {
    elf_hash: [u8; 32],
    text_bytes: u64,
    exit_codes: Vec<i64>,
    success_cycles: Vec<u64>,
}

fn compile_case(case: &Case<'_>, abstracted: bool, diagnostics: CompilerDiagnostics) -> CompileResult {
    let (helper, body) = if abstracted { (case.helper, case.abstraction) } else { ("", case.inline) };
    let source =
        format!("module {};\n{}\n{}\npub action verify({}) {{ {} }}", case.name, case.declarations, helper, case.parameters, body);
    let result = compile_with_executable_surface_policy(
        &source,
        CompileOptions { target: Some("riscv64-elf".into()), source_contracts: true, diagnostics, ..Default::default() },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_or_else(|error| panic!("{} abstracted={abstracted}: {error}", case.name));
    result.validate().unwrap();
    result
}

fn measure(case: &Case<'_>, abstracted: bool, diagnostics: CompilerDiagnostics) -> Measurement {
    let result = compile_case(case, abstracted, diagnostics);
    observe(&result, &case.inputs, case.name)
}

fn observe(result: &CompileResult, inputs: &[Input], name: &str) -> Measurement {
    let elf = cellscript_artifact_checker::parse_elf(&result.artifact_bytes, 1_000_000).unwrap();
    let mut measurement =
        Measurement { elf_hash: result.artifact_hash, text_bytes: elf.text.size, exit_codes: Vec::new(), success_cycles: Vec::new() };
    for input in inputs {
        let payload = result.metadata.actions[0].entry_witness_args(&input.arguments).unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
        let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
        assert_eq!(execution.exit_code, input.exit_code, "{name} {:?}", input.arguments);
        measurement.exit_codes.push(execution.exit_code);
        if input.exit_code == 0 {
            measurement.success_cycles.push(execution.cycles);
        }
    }
    measurement
}

#[test]
fn abstractions_match_handwritten_cost() {
    measure_pairs(true);
}

#[test]
#[ignore = "measurement only, including on the pre-inlining baseline"]
fn report_abstraction_measurements() {
    measure_pairs(false);
}

#[test]
fn by_value_arguments_capture_mutable_locals_before_later_arguments() {
    let samples = [
        Case {
            name: "scalar_argument_snapshot",
            declarations: "",
            parameters: "witness original: u64, witness changed: u64",
            helper: "private fn first(a: u64, b: u64) -> u64 { let _ = b; return a; }",
            inline: "let mut x = original; let got = x; x = changed; require got == original; require x == changed;",
            abstraction: "let mut x = original; let got = first(a: x, b: { x = changed; 0 }); require got == original; require x == changed;",
            inputs: vec![Input { arguments: vec![Arg::U64(17), Arg::U64(65)], exit_code: 0 }],
        },
        Case {
            name: "wide_argument_snapshot",
            declarations: "",
            parameters: "witness original: u128, witness changed: u128, witness expected: u128",
            helper: "private fn sum(a: u128, b: u128) -> u128 { a + b }",
            inline: "let mut x = original; let saved = x; x = changed; let got = saved + original; require got == expected; require x == changed;",
            abstraction:
                "let mut x = original; let got = sum(x, { x = changed; original }); require got == expected; require x == changed;",
            inputs: vec![
                Input { arguments: vec![Arg::U128(1 << 80), Arg::U128(65), Arg::U128(1 << 81)], exit_code: 0 },
                Input { arguments: vec![Arg::U128(u128::MAX), Arg::U128(0), Arg::U128(u128::MAX)], exit_code: OVERFLOW },
            ],
        },
        Case {
            name: "record_argument_snapshot",
            declarations: "private struct Pair<T: fixed_value> { left: T, right: T, }",
            parameters: "witness original: u64, witness changed: u64",
            helper: "private fn first(a: Pair<u64>, b: u64) -> Pair<u64> { let _ = b; return a; }",
            inline: "let mut pair = new Pair<u64> { left: 9, right: original, };
                     let got = pair; pair.right = changed; require got.right == original; require pair.right == changed;",
            abstraction: "let mut pair = new Pair<u64> { left: 9, right: original, };
                          let got = first(pair, { pair.right = changed; 0 });
                          require got.right == original; require pair.right == changed;",
            inputs: vec![Input { arguments: vec![Arg::U64(17), Arg::U64(65)], exit_code: 0 }],
        },
    ];
    for case in samples {
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::default().without(OptimizationPass::Inlining)] {
            let inline = measure(&case, false, diagnostics);
            let abstracted = measure(&case, true, diagnostics);
            assert_eq!(abstracted.exit_codes, inline.exit_codes, "{} {diagnostics}", case.name);
        }
    }
}

fn measure_pairs(check_cost: bool) {
    for case in cases() {
        let inline = measure(&case, false, CompilerDiagnostics::default());
        let abstraction = measure(&case, true, CompilerDiagnostics::default());
        println!("{}", serde_json::json!({ "case": case.name, "inline": inline, "abstraction": abstraction }));
        assert_eq!(abstraction.exit_codes, inline.exit_codes, "{}", case.name);
        if check_cost {
            assert!(abstraction.text_bytes <= inline.text_bytes, "{}: .text grew", case.name);
            assert!(
                abstraction.success_cycles.iter().zip(&inline.success_cycles).all(|(abstraction, inline)| abstraction <= inline),
                "{}: cycles grew",
                case.name
            );
            if matches!(case.name, "argument_labels" | "named_array_bound") {
                assert_eq!(abstraction.elf_hash, inline.elf_hash, "{}", case.name);
            }
        }
    }
}
