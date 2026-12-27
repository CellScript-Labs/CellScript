//! One CKB-VM observation per fixture, tied to the exact packed transaction.
//! The ordinary verifier, scheduler replay and stepped observer must agree.
use super::ckb_script_runner::{execute_cellscript_script_with_observer, CkbVmFixture};
use cellscript::{
    abstraction_review::observations::{Execution, ReturnCopy, Sample, SampleSet, SAMPLE_SCHEMA},
    ckb_abi::{source, syscall},
    strip_vm_abi_trailer, CompileResult, COMPILATION_POLICY,
};
use ckb_testtool::{
    ckb_script::ScriptGroupType,
    ckb_types::{core::Capacity, prelude::*},
};
use ckb_vm::{
    registers::{A3, A4, A7, SP},
    CoreMachine, SupportMachine,
};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeSet, path::Path, rc::Rc};
#[path = "cost_measurement.rs"]
#[allow(dead_code)] // This owner uses group replay only.
mod cost_measurement;
#[path = "cost_provenance.rs"]
#[allow(dead_code)] // No Rust reference ELF in this companion report.
mod cost_provenance;
#[path = "cost_stack.rs"]
mod cost_stack;
#[path = "cost_trace.rs"]
mod cost_trace;

const LIMIT: u64 = 10_000_000;
const INVENTORY: &[u8] = include_bytes!("../fixtures/cost_corpus/abstractions.json");

pub fn publish(family: &str, rows: Vec<Sample>) -> SampleSet {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::var_os("CELLSCRIPT_ABSTRACTION_REPORT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.join("target/cellscript-cost/abstractions"));
    std::fs::create_dir_all(&dir).unwrap();
    let source = cost_provenance::capture_source(root);
    let mut samples = SampleSet {
        schema: SAMPLE_SCHEMA.into(),
        inventory_sha256: cost_provenance::sha256(INVENTORY),
        source_commit: source["source_commit"].as_str().unwrap().into(),
        source_dirty: source["source_dirty"].as_bool().unwrap(),
        tracked_diff_sha256: source["tracked_diff_sha256"].as_str().unwrap().into(),
        untracked_source_sha256: source["untracked_source_sha256"].as_str().unwrap().into(),
        rust_toolchain: source["rust_toolchain"].as_str().unwrap().into(),
        compiler_version: source["compiler_version"].as_str().unwrap().into(),
        cargo_lock_sha256: source["cargo_lock_sha256"].as_str().unwrap().into(),
        vm_configuration: cost_provenance::vm_configuration(),
        rows,
        observations_sha256: String::new(),
    };
    samples.observations_sha256 = samples.digest();
    samples.validate().expect("valid sample set");
    let path = dir.join(format!("{family}.json"));
    std::fs::write(&path, serde_json::to_vec_pretty(&samples).unwrap()).unwrap();
    assert_eq!(SampleSet::load(&path).unwrap().rows, samples.rows);
    samples
}

pub fn measure(case: &str, result: &CompileResult, fixture: &CkbVmFixture, expected: i64, standard: bool) -> Sample {
    let record = result.verified_lowering_record.as_ref().unwrap();
    let action = &result.metadata.actions[0];
    let entry = record.entries.iter().find(|e| e.name == action.name).unwrap();
    let receives = entry.fixed_result_calls.clone();
    let caller_frame = entry.frame_size_bytes;
    let ranges = record
        .entries
        .iter()
        .flat_map(|e| e.fixed_result_abi.iter().flat_map(|abi| abi.copy_ranges.iter().copied()))
        .collect::<Vec<_>>();
    let sites = record.syscall_sites.iter().map(|s| s.address).collect::<BTreeSet<_>>();
    let reads = Rc::new(RefCell::new(Vec::new()));
    let copies = Rc::new(RefCell::new(Vec::new()));
    let probes = reads.clone();
    let observed = copies.clone();
    let elf = strip_vm_abi_trailer(&result.artifact_bytes);
    let mut spent = 0;
    let mut prior = None;
    let mut instructions = 0;
    let mut start = None;
    let (run, (trace, tx, inputs, outputs, script_hash, resolved_hash, code, input, output)) = execute_cellscript_script_with_observer(
        elf,
        fixture,
        |tx, _| tx,
        |ctx, tx, script| {
            let resolved = cost_measurement::resolve_transaction(ctx, tx).unwrap();
            let mut hash = Sha256::new();
            let mut code = None;
            let occupied = |c: &ckb_testtool::ckb_types::packed::CellOutput, n: usize| {
                c.occupied_capacity(Capacity::bytes(n).unwrap()).unwrap().as_u64()
            };
            let mut inputs = Vec::new();
            let mut input = 0;
            for (i, c) in resolved.resolved_inputs.iter().enumerate() {
                if c.cell_output.type_().to_opt().as_ref() == Some(script) {
                    inputs.push(i)
                }
                input += occupied(&c.cell_output, c.data_bytes as usize);
            }
            let mut outputs = Vec::new();
            let mut output = 0;
            for (i, (c, data)) in tx.outputs_with_data_iter().enumerate() {
                if c.type_().to_opt().as_ref() == Some(script) {
                    outputs.push(i)
                }
                output += occupied(&c, data.len());
            }
            for c in resolved.resolved_inputs.iter().chain(&resolved.resolved_cell_deps) {
                let data = c.mem_cell_data.as_ref().unwrap();
                hash.update(c.out_point.as_slice());
                hash.update(c.cell_output.as_slice());
                hash.update(Sha256::digest(data));
                if data.as_ref() == elf {
                    code = Some(occupied(&c.cell_output, data.len()));
                }
            }
            let trace = cost_trace::with_root_observer(
                Box::new(move |vm, pc| {
                    let initial = *start.get_or_insert(vm.cycles());
                    if sites.contains(&pc)
                        && vm.registers()[A7] == syscall::LOAD_CELL_DATA
                        && vm.registers()[A4] == source::GROUP_INPUT
                    {
                        probes.borrow_mut().push((vm.registers()[A3], vm.cycles() - initial));
                    }
                    if let Some(start) = prior.take() {
                        spent += vm.cycles() - start;
                    }
                    if ranges.iter().any(|range| range.start <= pc && pc < range.end) {
                        prior = Some(vm.cycles());
                        instructions += 1;
                    }
                    for call in &receives {
                        if call.receive_range.start == pc {
                            let address = vm.registers()[SP].checked_add(call.buffer_offset.into()).unwrap();
                            let bytes = vm.memory_mut().inspect_bytes(address, call.width_bytes.into()).unwrap();
                            let first_live_bytes_at_receive = observed.borrow().first().map(|first: &ReturnCopy| {
                                let address = vm.registers()[SP].checked_add(first.offset.into()).unwrap();
                                hex::encode(vm.memory_mut().inspect_bytes(address, first.width.into()).unwrap())
                            });
                            observed.borrow_mut().push(ReturnCopy {
                                callee: call.callee.clone(),
                                offset: call.buffer_offset,
                                width: call.width_bytes,
                                caller_frame,
                                pointer_slot: call.pointer_slot_offset,
                                outgoing_bytes: call.outgoing_stack_bytes,
                                setup_pc: call.setup_range.start,
                                receive_pc: call.receive_range.start,
                                first_live_bytes_at_receive,
                                bytes: hex::encode(bytes),
                                instructions,
                                instruction_cycles: spent,
                            });
                            instructions = 0;
                            spent = 0;
                        }
                    }
                }),
                || cost_trace::measure(ctx, tx, script, ScriptGroupType::Type, LIMIT),
            );
            (
                trace,
                hex::encode(tx.data().as_slice()),
                inputs,
                outputs,
                hex::encode(script.calc_script_hash().as_slice()),
                hex::encode(hash.finalize()),
                code.expect("deployed code Cell"),
                input,
                output,
            )
        },
    );
    assert_eq!(run.exit_code, expected, "{case}: {run:?}");
    assert_eq!(trace.status, "measured", "{case}: {:?}", trace.unavailable_reason);
    assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
    assert_eq!(trace.exit_code.map(i64::from), Some(run.exit_code));
    assert_eq!(trace.vms.len(), 1);
    let vm = &trace.vms[0];
    assert_eq!(vm.program_sha256, cost_provenance::sha256(elf));
    let meta = &result.metadata;
    let (group_data_indices, probe_cycle_offsets) = reads.take().into_iter().unzip();
    let mut execution = std::collections::BTreeMap::<String, Execution>::new();
    for (&pc, cost) in &vm.pcs {
        let contains = |r: &cellscript_artifact_checker::MachineRange| r.start <= pc && pc < r.end;
        let bucket = if record
            .entries
            .iter()
            .flat_map(|e| &e.fixed_result_calls)
            .any(|c| contains(&c.setup_range) || contains(&c.receive_range))
        {
            "return-setup-or-receive"
        } else if record.entries.iter().filter_map(|e| e.fixed_result_abi.as_ref()).any(|abi| abi.copy_ranges.iter().any(contains)) {
            "return-copy"
        } else {
            record.blocks.iter().find(|b| contains(&b.range)).map_or("unmapped", |b| b.owner_entry.as_str())
        };
        let e = execution.entry(bucket.to_string()).or_default();
        e.instructions += cost.attempts;
        e.instruction_cycles += cost.instruction_cycles;
        e.syscall_cycles += cost.synchronous_syscall_cycles;
    }
    let sample = Sample {
        case: case.into(),
        entry: entry.id.clone(),
        policy: if standard { COMPILATION_POLICY } else { "diagnostic-no-optimizations" }.into(),
        source_content_hash: record.source_content_hash.clone(),
        typed_semantics_hash: meta.typed_semantics_hash.clone(),
        elf_sha256: vm.program_sha256.clone(),
        interface_hash: meta.interface_hash.clone(),
        entry_contract_id: meta.verified_artifact.entry_contract_id.clone().unwrap(),
        elf_bytes: elf.len() as u64,
        text_bytes: record.text_range.end - record.text_range.start,
        frame_bytes: record.entries.iter().map(|e| e.frame_size_bytes).max().unwrap(),
        static_stack_bytes: match cost_stack::measure(result) {
            cost_stack::StaticStackBound::Bounded { static_call_chain_stack_bound_bytes } => Some(static_call_chain_stack_bound_bytes),
            cost_stack::StaticStackBound::Unknown { .. } => None,
        },
        peak_stack_bytes: vm.observed_stack_bytes,
        touched_guest_page_bytes: vm.touched_guest_page_bytes,
        vm_version: vm.vm_version,
        isa: vm.isa,
        exit: trace.exit_code.unwrap(),
        group_cycles: trace.authoritative_cycles.unwrap(),
        transaction_cycles: (run.exit_code == 0).then_some(run.cycles),
        instructions: vm.instructions.values().sum(),
        instruction_counts: vm.instructions.clone(),
        syscall_counts: vm.syscalls.clone(),
        execution,
        scheduler_and_loading_cycles: trace.scheduler_and_loading_cycles.unwrap(),
        group_data_indices,
        probe_cycle_offsets,
        group_script_hash: script_hash,
        group_inputs: inputs,
        group_outputs: outputs,
        packed_transaction: tx,
        serialized_transaction_hash: run.serialized_transaction_hash,
        resolved_cells_sha256: resolved_hash,
        transaction_bytes: run.transaction_bytes as u64,
        witness_bytes: run.witness_bytes as u64,
        code_occupied_shannons: code,
        input_occupied_shannons: input,
        output_occupied_shannons: output,
        return_copies: copies.take(),
    };
    eprintln!(
        "{} exit={} group={} tx={:?} reads={:?}",
        sample.case, sample.exit, sample.group_cycles, sample.transaction_cycles, sample.group_data_indices
    );
    sample
}
