use super::*;
use ckb_testtool::ckb_script::ScriptGroupType;
use ckb_vm::{CoreMachine, Memory};
use std::{cell::RefCell, rc::Rc};

#[allow(dead_code)]
#[path = "../support/cost_measurement.rs"]
mod cost_measurement;
#[allow(dead_code)]
#[path = "../support/cost_trace.rs"]
mod cost_trace;

fn observe_storage(result: &CompileResult, input: &Input, width: usize, expected: &[Vec<u8>], retained: bool) -> u64 {
    let record = result.verified_lowering_record.as_ref().unwrap();
    let calls = &record.entries.iter().find(|entry| entry.name == "verify").unwrap().fixed_result_calls;
    let mut buffers = Vec::new();
    for call in calls {
        assert_eq!(call.width_bytes as usize, width);
        buffers.push((call.receive_range.start, u64::from(call.buffer_offset)));
    }
    if retained || !calls.is_empty() {
        assert_eq!(buffers.len(), expected.len());
        if let [first, second] = buffers.as_slice() {
            assert!(first.1.abs_diff(second.1) >= width as u64);
        }
    }
    let bytes = result.metadata.actions[0].entry_witness_args(&input.arguments).unwrap();
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(bytes)).pack()).build().as_bytes()];
    let observed = Rc::new(RefCell::new(Vec::new()));
    let log = observed.clone();
    let (execution, trace) = ckb_script_runner::execute_cellscript_script_with_observer(
        &result.artifact_bytes,
        &fixture,
        |tx, _| tx,
        |ctx, tx, script| {
            cost_trace::with_root_observer(
                Box::new(move |vm, pc| {
                    for &(receive, offset) in &buffers {
                        if pc == receive {
                            let address = vm.registers()[2].checked_add(offset).unwrap();
                            let bytes = vm.memory_mut().load_bytes(address, width as u64).unwrap();
                            log.borrow_mut().push(bytes.to_vec());
                        }
                    }
                }),
                || cost_trace::measure(ctx, tx, script, ScriptGroupType::Type, 100_000_000),
            )
        },
    );
    assert_eq!(execution.exit_code, 0);
    assert_eq!(trace.status, "measured", "{:?}", trace.unavailable_reason);
    assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
    assert_eq!(trace.vms.len(), 1);
    if retained || !calls.is_empty() {
        assert_eq!(observed.borrow().as_slice(), expected);
    }
    trace.vms[0].observed_stack_bytes
}

fn package(root: &std::path::Path, name: &str, dependencies: &str, source: &str) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        format!(
            r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2027"
cellscript_version = ">=0.33.0-alpha.2"
entry = "src/main.cell"
{dependencies}
"#
        ),
    )
    .unwrap();
    std::fs::write(root.join("src/main.cell"), source).unwrap();
}

// Resolve the three representations separately so a change to the return
// type cannot be hidden by a shared compilation or by local inlining.
fn linked(width: usize, shape: &str) -> Vec<Measurement> {
    let folder = tempfile::tempdir().unwrap();
    let app = folder.path().join("app");
    let size = width - 1;
    let payload = format!("b\"{}z\"", "x".repeat(size - 1));
    let zeros = format!("b\"{}\"", "\\x00".repeat(size));
    let (decl, ty, yes, no, value) = match shape {
        "flat" => (
            format!("pub struct Flat has fixed, serializable {{ accepted: bool, raw: [u8; {size}], }}"),
            "Flat",
            format!("new Flat {{ accepted: true, raw: {payload}, }}"),
            format!("new Flat {{ accepted: false, raw: {zeros}, }}"),
            format!("if saved.accepted {{ saved.raw[{}] as u64 }} else {{ 0 }}", size - 1),
        ),
        "direct" | "wrapped" => {
            let mut decl = format!("pub enum Quote has fixed, serializable {{ Rejected, Accepted([u8; {size}]), }}");
            let mut yes = format!("Quote::Accepted({payload})");
            let mut no = "Quote::Rejected".to_string();
            let (ty, selected) = if shape == "wrapped" {
                decl.push_str("\npub struct Wrapped has fixed, serializable { value: Quote, }");
                yes = format!("new Wrapped {{ value: {yes}, }}");
                no = format!("new Wrapped {{ value: {no}, }}");
                ("Wrapped", "saved.value")
            } else {
                ("Quote", "saved")
            };
            (
                decl,
                ty,
                yes,
                no,
                format!("match {selected} {{ Quote::Accepted(raw) => raw[{}] as u64, Quote::Rejected => 0, }}", size - 1),
            )
        }
        _ => unreachable!(),
    };
    let producer = format!(
        "module provider;
        {decl}
        pub fn quote(x: u64) -> {ty} {{
            if x == 0 {{ return {no}; }}
            return {yes};
        }}"
    );
    package(&folder.path().join("provider"), "provider", "", &producer);
    let imports = if shape == "flat" { "quote" } else { "{quote, Quote}" };
    let second = value.replace("saved", "other");
    let consumer = format!(
        "module consumer;
        use provider::{imports};
        pub action verify(witness x: u64, witness expected: u64) {{
            let saved = quote(x);
            let other = quote(0);
            let actual: u64 = {value};
            let rejected: u64 = {second};
            require rejected == 0;
            require actual == expected;
        }}"
    );
    package(&app, "consumer", "[dependencies]\nprovider = { path = \"../provider\" }", &consumer);
    let lock = std::process::Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(&app).args(["lock", "--json"]).output().unwrap();
    assert!(lock.status.success(), "{}", String::from_utf8_lossy(&lock.stdout));
    let inputs = [(0, 0, 0), (1, 122, 0), (1, 0, ASSERTION), (0, 122, ASSERTION)]
        .map(|(x, expected, exit_code)| Input { arguments: vec![Arg::U64(x), Arg::U64(expected)], exit_code });
    let mut costs = Vec::new();
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = cellscript::compile_path_with_executable_surface_policy(
            camino::Utf8Path::from_path(&app).unwrap(),
            CompileOptions { target: Some("riscv64-elf".into()), source_contracts: true, diagnostics, ..Default::default() },
            None,
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap_or_else(|e| panic!("{shape}/{width}/{diagnostics}: {e}"));
        result.validate().unwrap();
        if shape != "flat" {
            let layout = result.metadata.enum_layouts.iter().find(|layout| layout.name.ends_with("Quote")).unwrap();
            assert_eq!(layout.abi, "fixed-bytes-pointer-v1+caller-owned-return-v1");
            assert_eq!(layout.encoded_size_bytes, width);
        }
        let record = result.verified_lowering_record.as_ref().unwrap();
        let callee = record.entries.iter().find(|e| e.name.ends_with(".quote"));
        if diagnostics == CompilerDiagnostics::without_optimizations() || callee.is_some() {
            assert_eq!(callee.unwrap().fixed_result_abi.as_ref().unwrap().width_bytes as usize, width);
        }
        let measurement = observe(&result, &inputs, shape);
        let retained = diagnostics == CompilerDiagnostics::without_optimizations();
        let stack = [0, 1].map(|i| {
            let empty = vec![0; width];
            let mut first = empty.clone();
            if i == 1 {
                first[0] = 1;
                first[1..].fill(b'x');
                first[width - 1] = b'z';
            }
            observe_storage(&result, &inputs[i], width, &[first, empty], retained)
        });
        println!(
            "{shape}/{width}/{diagnostics} {} ELF bytes, {:?} cycles, {stack:?} stack bytes",
            result.artifact_bytes.len(),
            measurement.success_cycles
        );
        costs.push(measurement);
    }
    costs
}

#[test]
fn linked_sum_results_preserve_wide_payloads_and_caller_storage() {
    for width in [17, 33, 66] {
        let flat = linked(width, "flat");
        for shape in ["direct", "wrapped"] {
            let measured = linked(width, shape);
            for (expected, actual) in flat.iter().zip(measured) {
                assert_eq!(expected.exit_codes, actual.exit_codes);
            }
        }
    }
}

// Compile the same business calculations with both result representations.
// Only the local copy of the producer in the temporary package changes.
fn math_provider(tagged: bool) -> String {
    let source = include_str!("../../examples/finance/concentrated-math/src/lib.cell");
    if !tagged {
        return source.to_owned();
    }
    let mut provider = source
        .replace(
            "pub struct QuantityQuote has fixed, serializable {\n    accepted: bool,\n    value: u128,\n}",
            "pub enum QuantityQuote has fixed, serializable { Rejected, Accepted(u128), }",
        )
        .replace("new QuantityQuote {\n            accepted: false,\n            value: 0,\n        }", "QuantityQuote::Rejected");
    for value in ["price_at_admitted_tick(index)", "liquidity"] {
        provider = provider.replace(
            &format!("new QuantityQuote {{\n        accepted: true,\n        value: {value},\n    }}"),
            &format!("QuantityQuote::Accepted({value})"),
        );
    }
    assert_eq!(provider.matches("QuantityQuote::Accepted(").count(), 2);
    assert_eq!(provider.matches("QuantityQuote::Rejected").count(), 2);
    provider
}

#[test]
fn linked_quantity_quotes_distinguish_rejection_from_zero_liquidity() {
    let cases = [
        (0, 0, Some(2_851_554_886), Some(0)),
        (4096, 1, Some(4_294_967_296), Some(4)),
        (8192, 1_000_000_000_001, Some(6_469_012_454), None),
        (8193, 0, None, Some(0)),
        (u64::MAX, u128::MAX, None, None),
    ];
    let encoded = |amount: Option<u128>| {
        let mut bytes = vec![u8::from(amount.is_some())];
        bytes.extend(amount.unwrap_or_default().to_le_bytes());
        bytes
    };
    let mut inputs = Vec::new();
    for (tick, amount, price, liquidity) in cases {
        let arguments = vec![
            Arg::U64(tick),
            Arg::U128(amount),
            Arg::Bool(price.is_some()),
            Arg::U128(price.unwrap_or_default()),
            Arg::Bool(liquidity.is_some()),
            Arg::U128(liquidity.unwrap_or_default()),
        ];
        inputs.push(Input { arguments, exit_code: 0 });
    }
    for (slot, wrong) in [(2, Arg::Bool(false)), (3, Arg::U128(1 << 96)), (4, Arg::Bool(false)), (5, Arg::U128(1 << 96))] {
        let mut arguments = inputs[0].arguments.clone();
        arguments[slot] = wrong;
        inputs.push(Input { arguments, exit_code: ASSERTION });
    }
    let mut flat = None;
    for tagged in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let app = folder.path().join("app");
        package(&folder.path().join("finance_math"), "finance_math", "", include_str!("../../examples/finance_math/src/lib.cell"));
        package(
            &folder.path().join("quotes"),
            "finance_concentrated_math",
            "[dependencies]\nfinance_math = { path = \"../finance_math\" }",
            &math_provider(tagged),
        );
        let check = |name: &str| {
            if tagged {
                format!("match {name} {{ QuantityQuote::Accepted(value) => has_{name} && value == expected_{name}, QuantityQuote::Rejected => !has_{name}, }}")
            } else {
                format!("({name}.accepted == has_{name}) && (!has_{name} || {name}.value == expected_{name})")
            }
        };
        let consumer = format!(
            "module consumer;
            use finance_concentrated_math::{{sqrt_price_at_tick, range_liquidity, QuantityQuote}};
            pub action verify(witness tick: u64, witness amount: u128, witness has_price: bool, witness expected_price: u128,
                              witness has_liquidity: bool, witness expected_liquidity: u128) {{
                let price = sqrt_price_at_tick(tick);
                let liquidity = range_liquidity(3221225472, 5368709120, 4294967296, amount, amount);
                let price_ok: bool = {};
                let liquidity_ok: bool = {};
                require price_ok;
                require liquidity_ok;
            }}",
            check("price"),
            check("liquidity")
        );
        package(&app, "consumer", "[dependencies]\nfinance_concentrated_math = { path = \"../quotes\" }", &consumer);
        let lock =
            std::process::Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(&app).args(["lock", "--json"]).output().unwrap();
        assert!(lock.status.success(), "{}", String::from_utf8_lossy(&lock.stdout));
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let result = cellscript::compile_path_with_executable_surface_policy(
                camino::Utf8Path::from_path(&app).unwrap(),
                CompileOptions { target: Some("riscv64-elf".into()), source_contracts: true, diagnostics, ..Default::default() },
                None,
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap_or_else(|error| panic!("{tagged}/{diagnostics}: {error}"));
            result.validate().unwrap();
            let measured = observe(&result, &inputs, "quantity");
            let stack = cases
                .iter()
                .zip(&inputs)
                .map(|((_, _, price, liquidity), input)| {
                    observe_storage(
                        &result,
                        input,
                        17,
                        &[encoded(*price), encoded(*liquidity)],
                        diagnostics == CompilerDiagnostics::without_optimizations(),
                    )
                })
                .collect::<Vec<_>>();
            println!(
                "quantity tagged={tagged}/{diagnostics} {} ELF bytes, {:?} cycles, {stack:?} stack bytes",
                result.artifact_bytes.len(),
                measured.success_cycles
            );
            if diagnostics.is_standard() {
                if tagged {
                    let (cycles, peaks): (Vec<u64>, Vec<u64>) = flat.take().unwrap();
                    assert_eq!(measured.success_cycles.len(), cases.len());
                    for i in 0..cases.len() {
                        assert!(measured.success_cycles[i] <= cycles[i], "cycles at case {i}");
                        assert!(stack[i] <= peaks[i], "stack at case {i}");
                    }
                } else {
                    flat = Some((measured.success_cycles, stack));
                }
            }
        }
    }
}

#[test]
fn quantity_require_let_checks_the_entire_wide_value() {
    let mut flat = None;
    for (tagged, definition, binding) in [
        (
            false,
            "struct QuantityQuote has fixed, serializable { accepted: bool, value: u128, }
        fn quote(amount: u128, ok: bool) -> QuantityQuote {
            if !ok { return new QuantityQuote { accepted: false, value: 0, }; }
            return new QuantityQuote { accepted: true, value: amount, };
        }",
            "let result = quote(amount, ok);
         require result.accepted else QuoteError::Rejected;
         let price = result.value;",
        ),
        (
            true,
            "enum QuantityQuote has fixed, serializable { Rejected, Accepted(u128), }
        fn quote(amount: u128, ok: bool) -> QuantityQuote {
            if !ok { return QuantityQuote::Rejected; }
            return QuantityQuote::Accepted(amount);
        }",
            "require let QuantityQuote::Accepted(price) = quote(amount, ok) else QuoteError::Rejected;",
        ),
    ] {
        let source = format!(
            "module quote_check;
            error QuoteError {{ Rejected = 91, }}
            {definition}
            pub action verify(witness amount: u128, witness ok: bool, witness expected: u128) {{
                {binding}
                require price == expected;
            }}"
        );
        let inputs = [
            (0, true, 0, 0),
            (u128::MAX, true, u128::MAX, 0),
            (1 << 96, true, 0, ASSERTION),
            (0, false, 0, 91),
            (u128::MAX, false, 0, 91),
        ]
        .map(|(amount, ok, expected, exit_code)| Input {
            arguments: vec![Arg::U128(amount), Arg::Bool(ok), Arg::U128(expected)],
            exit_code,
        });
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let result = compile_with_executable_surface_policy(
                &source,
                CompileOptions { target: Some("riscv64-elf".into()), source_contracts: true, diagnostics, ..Default::default() },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            result.validate().unwrap();
            let measured = observe(&result, &inputs, "quantity binding");
            let record = result.verified_lowering_record.as_ref().unwrap();
            let caller = record.entries.iter().find(|e| e.name == "verify").unwrap();
            if diagnostics.is_standard() {
                assert!(caller.fixed_result_calls.is_empty());
                let peak = observe_storage(&result, &inputs[1], 17, &[], true);
                println!("binding tagged={tagged} observed peak {peak}");
                if tagged {
                    let (bytes, frame, cycles): (u64, _, Vec<u64>) = flat.take().unwrap();
                    assert!(peak <= bytes && caller.frame_size_bytes <= frame);
                    assert_eq!(cycles.len(), measured.success_cycles.len());
                    assert!(measured.success_cycles.iter().zip(cycles).all(|(&actual, control)| actual <= control));
                } else {
                    flat = Some((peak, caller.frame_size_bytes, measured.success_cycles.clone()));
                }
            } else {
                assert_eq!(caller.fixed_result_calls.len(), 1);
            }
            println!(
                "binding tagged={tagged}/{diagnostics} {} ELF bytes, {:?} cycles, {} frame bytes, {} calls",
                result.artifact_bytes.len(),
                measured.success_cycles,
                caller.frame_size_bytes,
                caller.fixed_result_calls.len()
            );
        }
    }
}

#[test]
fn selected_wide_arm_preserves_nested_conditions_and_ignores_unused_payloads() {
    let source = r#"
module nested_quote;
enum Outcome has fixed, serializable { Rejected, Accepted(u128, u8), }
fn quote(amount: u128, selector: u8) -> Outcome {
    if selector == 0 { return Outcome::Rejected; }
    return Outcome::Accepted(amount, selector);
}
pub action verify(witness amount: u128, witness selector: u8, witness expected: u128) {
    let observed: u128 = match quote(amount, selector) {
        Outcome::Accepted(price, 7) => price,
        Outcome::Accepted(_, _) => 1 as u128,
        Outcome::Rejected => 2 as u128,
    };
    require observed == expected;
}
"#;
    let wide = (1u128 << 123) + 97;
    let inputs = [(0, 2, 0), (7, wide, 0), (8, 1, 0), (7, 97, ASSERTION), (8, wide, ASSERTION), (0, 1, ASSERTION)].map(
        |(selector, expected, exit_code)| Input {
            arguments: vec![Arg::U128(wide), Arg::U8(selector), Arg::U128(expected)],
            exit_code,
        },
    );
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = compile_with_executable_surface_policy(
            source,
            CompileOptions { target: Some("riscv64-elf".into()), source_contracts: true, diagnostics, ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        observe(&result, &inputs, "nested wide result");
    }
}
