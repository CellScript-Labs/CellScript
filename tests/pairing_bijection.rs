//! MetaPoint and order-master pairings are one-to-one: no two base cells claim the same related cell.
use cellscript::{
    compile_with_executable_surface_policy, runtime_errors::CellScriptRuntimeError, strip_vm_abi_trailer, CellScriptEdition,
    CompileOptions, CompilerDiagnostics, ExecutableSurfacePolicy,
};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

/// Which cells carry the script under test as their only script. Every other
/// cell keeps the always-success Lock; `type_input` names the input that
/// carries the script as its Type Script.
struct Placement {
    lock_inputs: Vec<usize>,
    lock_outputs: Vec<usize>,
    type_input: Option<usize>,
    type_outputs: Vec<usize>,
}

const ORDER_SOURCE: &str = r#"
module master_pairs;
pub action check() -> u64 {
    ckb::require_lock_match_master_out_point_pairs_from_data(source::input(0), source::output(0), 16, 20, 52);
    return 0;
}
"#;

const METAPOINT_SOURCE: &str = r#"
module metapoint_pairs;
pub action check() -> u64 {
    ckb::require_lock_type_metapoint_pairs_from_i32_data(source::output(0), 0);
    return 0;
}
"#;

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
    .unwrap_or_else(|error| panic!("pairing artifact must compile: {error}"))
}

fn execute(compiled: &cellscript::CompileResult, input_data: &[Vec<u8>], output_data: &[Vec<u8>], placement: &Placement) -> i64 {
    let payload = compiled.metadata.actions[0].entry_witness_args(&[]).expect("witness payload");
    let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), input_data.len(), output_data.len());
    for (index, data) in input_data.iter().enumerate() {
        fixture.inputs[index].data = data.clone().into();
    }
    for (index, data) in output_data.iter().enumerate() {
        fixture.outputs[index].data = data.clone().into();
    }
    if let Some(index) = placement.type_input {
        fixture.current_type_script_input_indices = vec![index];
    }
    // Every Script group reads the entry witness of its own first input.
    fixture.witnesses = (0..input_data.len()).map(|_| witness.as_bytes()).collect();

    let lock_outputs = placement.lock_outputs.clone();
    let type_outputs = placement.type_outputs.clone();
    let lock_inputs = placement.lock_inputs.clone();
    let input_data = input_data.to_vec();
    // Only the 2050-output stress case doubles the scan length. Keep the
    // ordinary verifier limit for both sides of the old index boundary.
    let limit = if output_data.len() == 2050 { 2 * ckb_script_runner::MAX_CYCLES } else { ckb_script_runner::MAX_CYCLES };
    let (execution, ()) = ckb_script_runner::execute_with_limit(
        strip_vm_abi_trailer(&compiled.artifact_bytes),
        &fixture,
        limit,
        move |tx, under_test| {
            let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
            for (index, output) in outputs.iter_mut().enumerate() {
                if !type_outputs.contains(&index) {
                    *output = output.clone().as_builder().type_(packed::ScriptOpt::from(None)).build();
                }
            }
            for index in lock_outputs {
                outputs[index] = outputs[index].clone().as_builder().lock(under_test.clone()).build();
            }
            tx.as_advanced_builder().set_outputs(outputs).build()
        },
        move |context, tx, under_test| {
            for index in lock_inputs {
                let out_point = tx.inputs().get(index).expect("fixture input").previous_output();
                let output = packed::CellOutput::new_builder()
                    .capacity::<packed::Uint64>(100_000_000_000u64.pack())
                    .lock(under_test.clone())
                    .build();
                context.create_cell_with_out_point(out_point, output, Bytes::from(input_data[index].clone()));
            }
        },
        |_, _, _| (),
    );
    assert_ne!(execution.exit_code, ckb_script_runner::NO_SCRIPT_EXIT, "{:?}", execution.captured_debug);
    eprintln!("pairing outputs={} cycles={}", output_data.len(), execution.cycles);
    execution.exit_code
}

/// One iCKB Limit Order record: a `Match` action followed by the master OutPoint.
fn order(master: [u8; 32]) -> Vec<u8> {
    let mut data = vec![0u8; 89];
    data[16..20].copy_from_slice(&1u32.to_le_bytes());
    data[20..52].copy_from_slice(&master);
    data
}

fn distance(distance: i32) -> Vec<u8> {
    distance.to_le_bytes().to_vec()
}

fn order_placement() -> Placement {
    // Every order cell is Lock-only, so the script runs once for the Lock group of Input 0.
    Placement { lock_inputs: vec![0, 1], lock_outputs: vec![0, 1], type_input: None, type_outputs: vec![] }
}

fn metapoint_placement() -> Placement {
    // Output 0 and Output 1 are the bases; Output 2 and Output 3 stay Type-only.
    Placement { lock_inputs: vec![0], lock_outputs: vec![0, 1], type_input: Some(1), type_outputs: vec![2, 3] }
}

#[test]
fn sparse_pairs_are_independent_of_absolute_output_indexes() {
    let mismatch = CellScriptRuntimeError::MetaPointCardinalityMismatch.code() as i64;
    let orders = compile(ORDER_SOURCE, CompilerDiagnostics::default());
    let points = compile(METAPOINT_SOURCE, CompilerDiagnostics::default());
    for last in [1023, 1024, 2049] {
        let placement = Placement { lock_outputs: vec![0, last], ..order_placement() };
        let mut outputs = vec![Vec::new(); last + 1];
        outputs[0] = order(A);
        outputs[last] = order(B);
        assert_eq!(execute(&orders, &[order(B), order(A)], &outputs, &placement), 0, "order {last}");
        assert_eq!(execute(&orders, &[order(B), order(B)], &outputs, &placement), mismatch, "shared order {last}");

        let placement = Placement { type_outputs: vec![last - 1, last], ..metapoint_placement() };
        let inputs = [Vec::new(), Vec::new()];
        outputs[last].clear();
        outputs[0] = distance(last as i32);
        outputs[1] = distance(last as i32 - 2);
        assert_eq!(execute(&points, &inputs, &outputs, &placement), 0, "point {last}");
        outputs[1] = distance(last as i32 - 1);
        assert_eq!(execute(&points, &inputs, &outputs, &placement), mismatch, "shared point {last}");
    }
}

#[test]
fn order_master_pairs_do_not_share_an_output() {
    let mismatch = CellScriptRuntimeError::MetaPointCardinalityMismatch.code() as i64;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(ORDER_SOURCE, diagnostics);
        for (name, inputs, outputs, expected) in [
            ("distinct masters pair with distinct outputs", vec![A, B], vec![B, A], 0),
            ("two inputs may not claim one output", vec![A, A], vec![A, B], mismatch),
            ("an input without an output is rejected", vec![A, B], vec![A, A], mismatch),
        ] {
            let inputs = inputs.into_iter().map(order).collect::<Vec<_>>();
            let outputs = outputs.into_iter().map(order).collect::<Vec<_>>();
            let exit = execute(&compiled, &inputs, &outputs, &order_placement());
            assert_eq!(exit, expected, "{diagnostics}: {name}");
        }
    }
}

const A: [u8; 32] = [0x11; 32];
const B: [u8; 32] = [0x22; 32];

#[test]
fn metapoint_pairs_do_not_share_a_related_cell() {
    let mismatch = CellScriptRuntimeError::MetaPointCardinalityMismatch.code() as i64;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(METAPOINT_SOURCE, diagnostics);
        for (name, distances, expected) in [
            ("Output 0 reaches Output 2 and Output 1 reaches Output 3", [2, 2], 0),
            ("two bases may not resolve to one related cell", [2, 1], mismatch),
        ] {
            let outputs = distances.iter().map(|value| distance(*value)).chain([Vec::new(), Vec::new()]).collect::<Vec<_>>();
            let inputs = vec![Vec::new(), Vec::new()];
            let exit = execute(&compiled, &inputs, &outputs, &metapoint_placement());
            assert_eq!(exit, expected, "{diagnostics}: {name}");
        }
    }
}
