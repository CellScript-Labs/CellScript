use super::*;

fn input(ty: &str, value: u64) -> cellscript::EntryWitnessArg {
    use cellscript::EntryWitnessArg as A;
    match ty {
        "u8" => A::U8(value as u8),
        "u16" => A::U16(value as u16),
        "u32" => A::U32(value as u32),
        "i32" => A::I32(value as i32),
        "u64" => A::U64(value),
        _ => unreachable!(),
    }
}

#[test]
fn allocated_scalar_definitions_execute_against_integer_models_and_guards() {
    for (ty, bits) in [("u8", 8), ("u16", 16), ("u32", 32), ("i32", 32), ("u64", 64)] {
        let source = allocated_scalar_definitions::source(ty);
        let mask = u64::MAX >> (64 - bits);
        for opt in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
            let compiled = compile_checked(&source, opt);
            for (raw, shift) in [(17u64, 0), (mask, bits - 1), (1u64 << (bits - 1), 1)] {
                let a = if ty == "i32" { raw as i32 as i64 as u64 } else { raw };
                let b = 3;
                let quotient = if ty == "i32" { (a as i64 / b as i64) as u64 } else { a / b };
                let remainder = if ty == "i32" { (a as i64 % b as i64) as u64 } else { a % b };
                let right = if ty == "i32" { ((a as i64) >> shift) as u64 } else { a >> shift };
                let expected = [
                    a,
                    b,
                    a.wrapping_add(b),
                    a.wrapping_sub(b),
                    a.wrapping_mul(b),
                    quotient,
                    remainder,
                    a & b,
                    a | b,
                    a ^ b,
                    a.wrapping_shl(shift),
                    right,
                    a.wrapping_neg(),
                ];
                let bytes =
                    expected.into_iter().flat_map(|value| (value & mask).to_le_bytes()[..bits as usize / 8].to_vec()).collect();
                let args = [
                    input(ty, a),
                    input(ty, b),
                    cellscript::EntryWitnessArg::Bool(shift == 0),
                    cellscript::EntryWitnessArg::U64(u64::from(shift)),
                    cellscript::EntryWitnessArg::Bytes(bytes),
                ];
                let result = execute_compiled(&compiled, &args);
                assert_eq!(result.exit_code, 0, "{ty}/O{opt}/a={a}/shift={shift}: {result:?}");
                for (divisor, shift, code) in [(0, 0, 20), (b, bits, 65), (b, u32::MAX, 65)] {
                    let mut invalid = args.clone();
                    invalid[1] = input(ty, divisor);
                    invalid[3] = cellscript::EntryWitnessArg::U64(u64::from(shift));
                    let result = execute_compiled(&compiled, &invalid);
                    assert_eq!(result.exit_code, code, "{ty}/O{opt}/divisor={divisor}/shift={shift}: {result:?}");
                }
            }
        }
    }
}

#[test]
fn allocated_signed_literals_and_array_indices_keep_their_type() {
    let source = r#"module signed_literal_transport;
const SEVEN: i32 = 7;
collections Work { limits { bytes: 512, allocations: 4 },
    values: Vec<i32> { items: 4 }
}

fn divide(value: i32) -> i32 { return value / SEVEN; }
action inspect(witness input: [i32; 2], witness index: u64) -> u64 {
    let mut work = Work::new();
    let mut operation: Vec<i32> = Vec::new();
    let mut literal: i32 = 7;
    let cast = 7 as i32;
    literal = -cast;
    operation.push(input[0]);
    operation.push(input[1]);
    work.values.push(input[0]);
    work.values.push(input[index]);
    if literal >= 0 { return 61; }
    if (cast != SEVEN) { return 62; }
    if operation[0] >= 0 { return 63; }
    if operation[index] >= 0 { return 64; }
    if work.values.get(0) >= 0 { return 65; }
    if work.values.get(1) >= 0 { return 66; }
    if divide(input[0]) != -(1 as i32) { return 67; }
    return 0;
}"#;
    for opt in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_checked(source, opt);
        for index in [0, 1] {
            let result = execute_compiled(
                &compiled,
                &[
                    cellscript::EntryWitnessArg::Bytes([(-7i32).to_le_bytes(), i32::MIN.to_le_bytes()].concat()),
                    cellscript::EntryWitnessArg::U64(index),
                ],
            );
            assert_eq!(result.exit_code, 0, "O{opt}/index={index}: {result:?}");
        }
    }
}

#[test]
fn contextual_i32_literals_keep_their_signed_value_through_elf_and_calls() {
    use cellscript::EntryWitnessArg as Arg;
    let source = r#"module signed_bounds;
private const LOWER: i32 = -4096;
private const MINIMUM: i32 = -2147483648;

private fn relay(value: i32) -> i32 { return value; }
private fn minimum() -> i32 { return -2147483648; }

public action inspect(witness tick: i32) -> u64 {
    let lower: i32 = -4096;
    let zero: i32 = -0;
    let shifted: i32 = -4096 + 1;
    let limits: [i32; 2] = [-4096, -2147483648];
    let cast = (-4096) as i32;
    if lower != LOWER || cast != LOWER || relay(-4096) != LOWER { return 61; }
    if minimum() != MINIMUM || limits[1] != MINIMUM || limits[0] != LOWER { return 62; }
    if zero != 0 || shifted <= LOWER || MINIMUM >= LOWER { return 63; }
    if tick < lower { return 64; }
    return 0;
}"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_checked(source, diagnostics);
        for tick in [i32::MIN, -4097, -4096, -4095, -1, 0, i32::MAX] {
            let outcome = execute_compiled(&compiled, &[Arg::I32(tick)]);
            assert_eq!(outcome.exit_code, if tick < -4096 { 64 } else { 0 }, "{diagnostics}/tick={tick}: {outcome:?}");
        }
    }
}

#[test]
fn allocated_scalar_comparisons_match_signed_unsigned_and_boolean_models() {
    use cellscript::EntryWitnessArg as A;
    for (ty, bits) in [("u8", 8), ("u16", 16), ("u32", 32), ("i32", 32), ("u64", 64), ("bool", 1)] {
        let source = allocated_scalar_definitions::comparison_source(ty);
        let max = u64::MAX >> (64 - bits);
        let high = 1u64 << (bits - 1);
        for opt in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
            let compiled = compile_checked(&source, opt);
            for (a, b) in [(0, 0), (0, 1), (1, 0), (max, max), (max, 0), (0, max), (high, high - 1), (high - 1, high)] {
                let ordering = if ty == "i32" { (a as i32).cmp(&(b as i32)) } else { a.cmp(&b) };
                let predicates =
                    [ordering.is_eq(), !ordering.is_eq(), ordering.is_lt(), ordering.is_le(), ordering.is_gt(), ordering.is_ge()];
                let count = if ty == "bool" { 2 } else { 6 };
                let expected = predicates[..count].iter().enumerate().fold(0, |mask, (bit, value)| mask | (u64::from(*value) << bit));
                let args = if ty == "bool" {
                    [A::Bool(a != 0), A::Bool(b != 0), A::U64(expected)]
                } else {
                    [input(ty, a), input(ty, b), A::U64(expected)]
                };
                let result = execute_compiled(&compiled, &args);
                assert_eq!(result.exit_code, 0, "{ty}/O{opt}/{a}/{b}: {result:?}");
            }
        }
    }
}

#[test]
fn checked_wide_narrowing_matches_rust_and_the_simulator() {
    use cellscript::simulate::{SimValue, SimulateError, SimulateInterpreter};
    use cellscript::EntryWitnessArg as Arg;
    for (target, limit) in [
        ("u8", u128::from(u8::MAX)),
        ("u16", u128::from(u16::MAX)),
        ("u32", u128::from(u32::MAX)),
        ("u64", u128::from(u64::MAX)),
        ("usize", u128::from(u64::MAX)),
    ] {
        let source = format!(
            "module wide_cast;\nprivate fn convert(value: u128) -> {target} {{ return value as {target}; }}\n\
             public action inspect(witness value: u128, witness expected: u128) -> u64 {{\n\
                 let narrow = convert(value);\n\
                 if (narrow as u128) != expected {{ return 61; }}\n\
                 return 0;\n\
             }}"
        );
        let module = cellscript::parser::parse(&cellscript::lexer::lex(&source).unwrap()).unwrap();
        for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
            let compiled = compile_checked(&source, diagnostics);
            for value in [0, 1, limit - 1, limit, limit + 1, 1 << 64, (1 << 64) + 19, 1 << 127, u128::MAX] {
                let expected = if value <= limit { 0 } else { 20 };
                let outcome = execute_compiled(&compiled, &[Arg::U128(value), Arg::U128(value)]);
                assert_eq!(outcome.exit_code, expected, "{target}/{diagnostics}/{value}: {outcome:?}");
                let simulated = SimulateInterpreter::new(&module, 1000)
                    .simulate_action("inspect", &[SimValue::Integer(value), SimValue::Integer(value)]);
                match expected {
                    0 => assert_eq!(simulated.unwrap().return_value, SimValue::Integer(0)),
                    _ => assert!(matches!(simulated, Err(SimulateError::RuntimeError { code: 20, .. }))),
                }
            }
        }
    }
}

#[test]
fn checked_wide_narrowing_accepts_a_copied_collection_value_and_evaluates_it_once() {
    use cellscript::EntryWitnessArg as Arg;
    let source = r#"module copied_wide_cast;
collections Work { limits { bytes: 64, allocations: 2 },
    values: Vec<u128> { items: 2 }
}
public action inspect(witness value: u128, witness expected: u64) -> u64 {
    let mut work = Work::new();
    work.values.push(value);
    let mut evaluations: u64 = 0;
    let narrowed = {
        evaluations += 1;
        work.values.get(0)
    } as u64;
    require evaluations == 1;
    require narrowed == expected;
    return 0;
}"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_checked(source, diagnostics);
        for (value, expected, code) in [(98, 98, 0), (u128::from(u64::MAX), u64::MAX, 0), ((1u128 << 64) + 98, 98, 20)] {
            let outcome = execute_compiled(&compiled, &[Arg::U128(value), Arg::U64(expected)]);
            assert_eq!(outcome.exit_code, code, "{diagnostics}/{value}: {outcome:?}");
        }
    }
}

#[test]
fn checked_wide_narrowing_keeps_the_runtime_error_for_a_constant_overflow() {
    let source = r#"module constant_wide_cast;
public action inspect() -> u64 {
    let amount: u128 = 18446744073709551616;
    return amount as u64;
}"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_checked(source, diagnostics);
        let outcome = execute_compiled(&compiled, &[]);
        assert_eq!(outcome.exit_code, 20, "{diagnostics}: {outcome:?}");
    }
}
