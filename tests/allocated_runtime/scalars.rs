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

fn simulator_exit(compiled: &cellscript::CompileResult, args: &[cellscript::simulate::SimValue]) -> u128 {
    use cellscript::simulate::{SimValue, SimulateError, SimulateInterpreter};
    match SimulateInterpreter::new(&compiled.ast, 1_000).simulate_action("inspect", args) {
        Ok(result) => match result.return_value {
            SimValue::Integer(code) => code,
            value => panic!("expected an exit code, got {value}"),
        },
        Err(SimulateError::RuntimeError { code, .. }) => u128::from(code),
        Err(error) => panic!("unexpected simulator error: {error}"),
    }
}

#[test]
fn allocated_scalar_definitions_execute_against_integer_models_and_guards() {
    for (ty, bits) in [("u8", 8), ("u16", 16), ("u32", 32), ("i32", 32), ("u64", 64)] {
        let source = allocated_scalar_definitions::source(ty);
        let mask = u64::MAX >> (64 - bits);
        let signed = ty == "i32";
        // Negation of an unsigned value is checked at every width: only zero
        // has a result, so any other input exits at `-a`, before the expected
        // values are compared.
        let inputs: Vec<(u64, u32)> = if signed {
            vec![(17, 0), (mask, bits - 1), (1 << (bits - 1), 1)]
        } else {
            vec![(0, 0), (17, 0), (mask, bits - 1), (1 << (bits - 1), 1)]
        };
        for opt in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
            let compiled = compile_checked(&source, opt);
            for (raw, shift) in inputs.iter().copied() {
                let a = if signed { raw as i32 as i64 as u64 } else { raw };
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
                let exit = if signed || a == 0 { 0 } else { 49 };
                assert_eq!(result.exit_code, exit, "{ty}/O{opt}/a={a}/shift={shift}: {result:?}");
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
pub const SEVEN: i32 = 7;
collections Work { limits { bytes: 512, allocations: 4 },
    values: Vec<i32> { items: 4 }
}

pub fn divide(value: i32) -> i32 { return value / SEVEN; }
pub action inspect(witness input: [i32; 2], witness index: u64) -> u64 {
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

pub action inspect(witness tick: i32) -> u64 {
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
             pub action inspect(witness value: u128, witness expected: u128) -> u64 {{\n\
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
pub action inspect(witness value: u128, witness expected: u64) -> u64 {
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
pub action inspect() -> u64 {
    let amount: u128 = 18446744073709551616;
    return amount as u64;
}"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_checked(source, diagnostics);
        let outcome = execute_compiled(&compiled, &[]);
        assert_eq!(outcome.exit_code, 20, "{diagnostics}: {outcome:?}");
    }
}

#[test]
fn checked_signed_casts_match_the_destination_integer_range() {
    use cellscript::simulate::SimValue as Sim;
    use cellscript::EntryWitnessArg as Arg;
    for (unsigned, maximum) in [
        ("u8", u128::from(u8::MAX)),
        ("u16", u128::from(u16::MAX)),
        ("u32", u128::from(u32::MAX)),
        ("u64", u128::from(u64::MAX)),
        ("usize", u128::from(u64::MAX)),
        ("u128", u128::MAX),
    ] {
        let mut from_signed =
            format!("module outgoing;\nprivate fn convert(value: i32) -> {unsigned} {{ return value as {unsigned}; }}\n");
        from_signed.push_str(
            "action inspect(witness value: i32, witness expected: u128) -> u64 { \
             if (convert(value) as u128) != expected { return 61; } return 0; }",
        );
        let source = if unsigned == "usize" { "u64" } else { unsigned };
        let to_signed = format!(
            "module incoming;\nprivate fn convert(value: {unsigned}) -> i32 {{ return value as i32; }}\n\
             action inspect(witness value: {source}, witness expected: i32) -> u64 {{ \
             if convert(value as {unsigned}) != expected {{ return 61; }} return 0; }}"
        );
        for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
            let outgoing = compile_checked(&from_signed, diagnostics);
            for value in [i32::MIN, -4096, -1, 0, 1, 255, 256, 65535, 65536, i32::MAX] {
                let magnitude = u128::try_from(value);
                let expected = if magnitude.is_ok_and(|value| value <= maximum) { 0 } else { 20 };
                let outcome = execute_compiled(&outgoing, &[Arg::I32(value), Arg::U128(magnitude.unwrap_or_default())]);
                assert_eq!(outcome.exit_code, expected, "i32 to {unsigned}/{diagnostics}/{value}: {outcome:?}");
                assert_eq!(
                    simulator_exit(&outgoing, &[Sim::I32(value), Sim::Integer(magnitude.unwrap_or_default())]),
                    expected as u128,
                    "simulator i32 to {unsigned}/{diagnostics}/{value}"
                );
            }
            let incoming = compile_checked(&to_signed, diagnostics);
            for value in [0, 127, 255, 65535, i32::MAX as u128, 1 << 31, (1 << 64) + 1, u128::MAX] {
                if value > maximum {
                    continue;
                }
                let signed = i32::try_from(value);
                let unsigned_arg = match source {
                    "u8" => Arg::U8(value as u8),
                    "u16" => Arg::U16(value as u16),
                    "u32" => Arg::U32(value as u32),
                    "u64" => Arg::U64(value as u64),
                    _ => Arg::U128(value),
                };
                let outcome = execute_compiled(&incoming, &[unsigned_arg, Arg::I32(signed.unwrap_or_default())]);
                let expected = if signed.is_ok() { 0 } else { 20 };
                assert_eq!(outcome.exit_code, expected, "{unsigned} to i32/{diagnostics}/{value}: {outcome:?}");
                assert_eq!(
                    simulator_exit(&incoming, &[Sim::Integer(value), Sim::I32(signed.unwrap_or_default())]),
                    expected as u128,
                    "simulator {unsigned} to i32/{diagnostics}/{value}"
                );
            }
        }
    }
}

#[test]
fn checked_signed_casts_keep_tick_offsets_and_computed_unsigned_operands() {
    use cellscript::simulate::SimValue as Sim;
    use cellscript::EntryWitnessArg as Arg;
    let source = r"
module ticks;

private const MIN_TICK: i32 = -4096;
private const MAX_TICK: i32 = 4096;

private fn normalize(tick: i32) -> i32 {
    let minimum: i32 = if tick == 0 { -4096 } else { MIN_TICK };
    let unsigned_base = { 4294967296 };
    let bias = (unsigned_base - 4294967296) as i32;
    return tick - minimum + bias;
}

action inspect(witness tick: i32, witness base: u128, witness input: u128, witness expected: u64) -> u64 {
    if tick > MAX_TICK { return 61; }
    let signed_offset = normalize(tick);
    let tick_index = signed_offset as u64;
    let adjusted = (input - base) as i32;
    if tick_index + (adjusted as u64) != expected { return 62; }
    return 0;
}
";
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_checked(source, diagnostics);
        let base = 1 << 96;
        for (tick, adjusted, expected, exit) in [
            (-4097, 0, 0, 20),
            (-4096, 0, 0, 0),
            (-1, 7, 4102, 0),
            (0, 1, 4097, 0),
            (4096, 3, 8195, 0),
            (4097, 0, 0, 61),
            (0, 1 << 31, 0, 20),
        ] {
            let outcome =
                execute_compiled(&compiled, &[Arg::I32(tick), Arg::U128(base), Arg::U128(base + adjusted), Arg::U64(expected)]);
            assert_eq!(outcome.exit_code, exit, "{diagnostics}/{tick}/{adjusted}: {outcome:?}");
            let args = [Sim::I32(tick), Sim::Integer(base), Sim::Integer(base + adjusted), Sim::Integer(u128::from(expected))];
            assert_eq!(simulator_exit(&compiled, &args), exit as u128, "simulator {diagnostics}/{tick}/{adjusted}");
        }
    }
}
