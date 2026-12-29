//! RFC0017 `since` maturity is ordered by clock, epoch number and normalized fraction.
use cellscript::{
    compile_with_executable_surface_policy, runtime_errors::CellScriptRuntimeError, strip_vm_abi_trailer, CellScriptEdition,
    CompileOptions, CompilerDiagnostics, EntryWitnessArg, ExecutableSurfacePolicy,
};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

use ckb_script_runner::{build_simple_fixture, execute_cellscript_script_with_transaction_transform};

const RAW_SOURCE: &str = r#"
module raw_since_maturity;
pub resource Vault has store {
    amount: u64,
}
pub action raw_lower_bound(witness required: u64) -> u64 {
    let input = ckb::input::<Vault>(0);
    dao::require_input_since_at_least(input, required);
    return 0;
}
"#;

const TYPED_SOURCE: &str = r#"
module typed_since_maturity;
pub resource Vault has store {
    amount: u64,
}
pub action typed_epoch_lower_bound(witness number: u64, witness index: u64, witness length: u64) -> u64 {
    let input = ckb::input::<Vault>(0);
    let decoded = ckb::since_decode(input.since);
    let actual = ckb::since_as_absolute_epoch(decoded);
    let required = ckb::since_absolute_epoch(number, index, length);
    require actual >= required;
    return 0;
}
"#;

const EPOCH_FLAG: u64 = 0x2000_0000_0000_0000;
const TIMESTAMP_FLAG: u64 = 0x4000_0000_0000_0000;
const RELATIVE_FLAG: u64 = 0x8000_0000_0000_0000;
const RESERVED_FLAG: u64 = 0x0100_0000_0000_0000;
/// RFC0017 metric `11`: both metric bits name no clock and are never valid.
const INVALID_METRIC_FLAG: u64 = EPOCH_FLAG | TIMESTAMP_FLAG;

fn epoch(number: u64, index: u64, length: u64) -> u64 {
    EPOCH_FLAG | number | (index << 24) | (length << 40)
}

fn compile(source: &str, diagnostics: CompilerDiagnostics) -> cellscript::CompileResult {
    compile_with_executable_surface_policy(
        source,
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            diagnostics,
            target: Some("riscv64-elf".into()),
            target_profile: Some("ckb".into()),
            ..Default::default()
        },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_or_else(|error| panic!("since maturity artifact must compile: {error}"))
}

fn run(compiled: &cellscript::CompileResult, args: &[EntryWitnessArg], input_since: u64) -> i64 {
    let action = &compiled.metadata.actions[0];
    let payload = action.entry_witness_args(args).expect("witness payload");
    let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
    let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.witnesses = vec![witness.as_bytes()];
    let execution = execute_cellscript_script_with_transaction_transform(
        strip_vm_abi_trailer(&compiled.artifact_bytes),
        &fixture,
        move |transaction, _| {
            let mut inputs = transaction.inputs().into_iter().collect::<Vec<_>>();
            inputs[0] = inputs[0].clone().as_builder().since(input_since).build();
            transaction.as_advanced_builder().set_inputs(inputs).build()
        },
    );
    execution.exit_code
}

fn maturity() -> i64 {
    CellScriptRuntimeError::DaoMaturityViolation.code() as i64
}

fn malformed() -> i64 {
    CellScriptRuntimeError::DaoFieldMalformed.code() as i64
}

#[test]
fn raw_since_lower_bound_requires_one_clock_and_orders_epoch_fractions() {
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(RAW_SOURCE, diagnostics);
        let args = |required: u64| [EntryWitnessArg::U64(required)];
        let mut failures = Vec::new();
        for (name, input_since, required, expected) in [
            ("relative zero never satisfies an absolute block bound", RELATIVE_FLAG, 123, maturity()),
            ("timestamp never satisfies a block bound", TIMESTAMP_FLAG, 123, maturity()),
            ("absolute never satisfies a relative bound", 123, RELATIVE_FLAG | 123, maturity()),
            ("late fraction of an early epoch stays early", epoch(0, 0, 2000), epoch(100, 0, 1000), maturity()),
            ("reserved flag bits are rejected", 123 | RESERVED_FLAG, 123, malformed()),
            ("the invalid metric 11 is rejected in the input", 123 | INVALID_METRIC_FLAG, 123, malformed()),
            ("the invalid metric 11 is rejected in the requirement", 123, 123 | INVALID_METRIC_FLAG, malformed()),
            (
                "the invalid metric 11 is rejected when both sides carry it",
                124 | INVALID_METRIC_FLAG,
                120 | INVALID_METRIC_FLAG,
                malformed(),
            ),
            ("equal absolute blocks are mature", 123, 123, 0),
            ("later absolute blocks are mature", 124, 123, 0),
            ("earlier absolute blocks are immature", 122, 123, maturity()),
            ("equal relative blocks are mature", RELATIVE_FLAG | 9, RELATIVE_FLAG | 9, 0),
            ("earlier relative blocks are immature", RELATIVE_FLAG | 8, RELATIVE_FLAG | 9, maturity()),
            ("equal epoch fractions are mature", epoch(100, 500, 1000), epoch(100, 500, 1000), 0),
            ("an earlier epoch fraction is immature", epoch(100, 499, 1000), epoch(100, 500, 1000), maturity()),
            ("an earlier epoch is immature regardless of fraction", epoch(99, 999, 1000), epoch(100, 0, 0), maturity()),
            ("zero lengths compare as the epoch start", epoch(100, 0, 0), epoch(100, 0, 0), 0),
            ("epoch start precedes a positive fraction", epoch(100, 0, 0), epoch(100, 1, 1000), maturity()),
            ("positive fraction follows epoch start", epoch(100, 1, 1000), epoch(100, 0, 0), 0),
            ("nonzero index with no length is invalid", epoch(100, 1, 0), epoch(100, 0, 1), malformed()),
            ("invalid required fraction fails even after maturity", epoch(101, 0, 1), epoch(100, 1, 0), malformed()),
            ("an index at or above a nonzero length is malformed", epoch(100, 1000, 1000), epoch(100, 0, 0), malformed()),
        ] {
            let exit = run(&compiled, &args(required), input_since);
            if exit != expected {
                failures.push(format!("{name}: exit={exit} expected={expected}"));
            }
        }
        assert!(failures.is_empty(), "{diagnostics}: {}", failures.join("; "));
    }
}

#[test]
fn relative_epoch_lower_bound_uses_the_same_fraction_rules_on_both_sides() {
    let source = r#"
        module relative_since;
        pub action verify(witness index: u64, witness length: u64) -> u64 {
            dao::require_input_relative_epoch_since_at_least(source::input(0), 42, index, length);
            return 0;
        }
    "#;
    let malformed = CellScriptRuntimeError::CkbSinceMalformed.code() as i64;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(source, diagnostics);
        for (actual, required, expected) in [
            ((0, 0), (0, 1), 0),
            ((0, 1), (0, 0), 0),
            ((0, 0), (1, 3), maturity()),
            ((1, 3), (0, 0), 0),
            ((1, 0), (0, 1), malformed),
            ((0, 1), (1, 0), malformed),
        ] {
            let args = [EntryWitnessArg::U64(required.0), EntryWitnessArg::U64(required.1)];
            let since = RELATIVE_FLAG | epoch(42, actual.0, actual.1);
            assert_eq!(run(&compiled, &args, since), expected, "{diagnostics} actual={actual:?} required={required:?}");
        }
    }
}

#[test]
fn typed_epoch_comparison_normalizes_zero_lengths() {
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(TYPED_SOURCE, diagnostics);
        let mut failures = Vec::new();
        for (name, input_since, required, expected) in [
            ("epoch start is earlier than a late fraction of the same epoch", epoch(42, 0, 0), (42, 999, 1000), 5),
            ("epoch start is earlier than the first fraction of the same epoch", epoch(42, 0, 0), (42, 1, 1000), 5),
            ("a later fraction is not earlier", epoch(42, 500, 1000), (42, 499, 1000), 0),
            ("equal fractions compare equal", epoch(42, 500, 1000), (42, 500, 1000), 0),
            ("an earlier fraction of one epoch is earlier", epoch(42, 499, 1000), (42, 500, 1000), 5),
            ("a later epoch satisfies a late fraction of the previous one", epoch(43, 0, 0), (42, 999, 1000), 0),
            ("fractions compare across lengths", epoch(42, 1, 3), (42, 1, 2), 5),
            ("a larger fraction compares larger across lengths", epoch(42, 2, 3), (42, 1, 2), 0),
        ] {
            let args = [EntryWitnessArg::U64(required.0), EntryWitnessArg::U64(required.1), EntryWitnessArg::U64(required.2)];
            let exit = run(&compiled, &args, input_since);
            if exit != expected {
                failures.push(format!("{name}: exit={exit} expected={expected}"));
            }
        }
        assert!(failures.is_empty(), "{diagnostics}: {}", failures.join("; "));
    }
}
