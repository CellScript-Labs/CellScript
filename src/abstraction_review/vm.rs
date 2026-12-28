//! Local execution shares the group verifier, scheduler replay, guest memory
//! observer and stack analysis with the independent cost corpus.
use super::*;
use crate::ckb_abi::{source, syscall};
use ckb_testtool::{
    builtin::ALWAYS_SUCCESS,
    ckb_script::{ScriptError, ScriptGroupType, TransactionScriptError},
    ckb_types::{
        bytes::Bytes,
        core::{Capacity, TransactionBuilder},
        packed,
        prelude::*,
    },
    context::Context,
};
use ckb_vm::{
    registers::{A3, A4, A7},
    CoreMachine, SupportMachine,
};
use fixtures::{decode, Axis, Case};
use std::{cell::RefCell, path::Path, rc::Rc};

mod comparison;
#[allow(dead_code)] // The corpus also consumes aggregate transaction records.
mod cost_measurement;
mod cost_trace;
pub(crate) use comparison::compare;
mod fixtures;

const LIMIT: u64 = 10_000_000;

fn invalid(message: impl std::fmt::Display) -> CompileError {
    CompileError::without_span(format!("profile measurement failed — {message}"))
}

pub(crate) fn collect(result: &CompileResult, path: Option<&Path>, requested: Option<&str>, sweep: Option<&str>) -> Result<Value> {
    let contract = &result.metadata.typed_semantics.foundation.entry_contract;
    let entry = &contract.exact_entry;
    let role = match contract.script_role.as_str() {
        "type" => ScriptGroupType::Type,
        "lock" => ScriptGroupType::Lock,
        _ => return Err(invalid("select a single Type or Lock entry")),
    };
    if requested.is_some_and(|name| entry != name && !entry.split_once(':').is_some_and(|(_, n)| n == name)) {
        return Err(invalid(format!("requested entry does not match the executable entry {entry}")));
    }
    if result.verified_lowering_record.is_none() || result.source_artifact_map.is_none() {
        return Err(invalid("requires independent riscv64-elf evidence"));
    }
    let cases = fixtures::inventory(result, path, role, sweep)?;
    let digest = hex::encode(Sha256::digest(serde_json::to_vec(&cases).map_err(invalid)?));
    let mut rows = Vec::new();
    let mut paths = Vec::new();
    for case in &cases {
        let (row, path) = run(result, case, role).map_err(|e| invalid(format!("{} — {}", case.case, e.message)))?;
        rows.push(row);
        paths.extend(path);
    }
    Ok(json!({"status":"measured","scope":"local-ckb-testtool","independently_replayed":true,
        "inputs":if path.is_some() {"fixture-file"} else {"generated-from-abi"},
        "entry":entry,"inventory_sha256":digest,"vm_configuration":{"consensus":"dev-default","tip":0,
        "cycle_limit":LIMIT,"group_role":contract.script_role,"oracle":"verify_tx","replay":"detailed_run+instruction-step",
        "other_lock_sha256":hex::encode(Sha256::digest(ALWAYS_SUCCESS.as_ref()))},
        "rows":rows,"scan_paths":paths}))
}

fn run(result: &CompileResult, case: &Case, role: ScriptGroupType) -> Result<(Value, Option<Value>)> {
    let record = result.verified_lowering_record.as_ref().ok_or_else(|| invalid("missing machine record"))?;
    let elf = crate::strip_vm_abi_trailer(&result.artifact_bytes);
    let mut context = Context::new_with_deterministic_rng();
    context.set_capture_debug(true);
    let lock_code = context.deploy_cell(ALWAYS_SUCCESS.clone());
    let code = context.deploy_cell(Bytes::copy_from_slice(elf));
    let args = decode(&case.script_args)?;
    let script = context.build_script(&code, args.clone()).ok_or_else(|| invalid("missing script"))?;
    let lock = context.build_script(&lock_code, Bytes::new()).ok_or_else(|| invalid("missing fixture lock"))?;
    let output = |c: &fixtures::Cell| {
        let script_lock = if role == ScriptGroupType::Lock && c.group { &script } else { &lock };
        let ty = (role == ScriptGroupType::Type && c.group).then(|| script.clone());
        packed::CellOutput::new_builder().capacity(c.capacity).lock(script_lock.clone()).type_(packed::ScriptOpt::from(ty)).build()
    };
    let mut tx = TransactionBuilder::default();
    let mut group_inputs = Vec::new();
    let mut group_outputs = Vec::new();
    let mut input_bytes = 0;
    let mut output_bytes = 0;
    for (index, c) in case.inputs.iter().enumerate() {
        if c.group {
            group_inputs.push(index);
        }
        let data = decode(&c.data)?;
        input_bytes += data.len();
        let point = packed::OutPoint::new_builder()
            .tx_hash(<[u8; 32]>::from(Sha256::digest(b"cellscript-profile-input-v1")).pack())
            .index(index as u32)
            .build();
        context.create_cell_with_out_point(point.clone(), output(c), data);
        tx = tx.input(packed::CellInput::new_builder().previous_output(point).build());
    }
    for (index, c) in case.outputs.iter().enumerate() {
        if c.group {
            group_outputs.push(index);
        }
        let data = decode(&c.data)?;
        output_bytes += data.len();
        tx = tx.output(output(c)).output_data(data.pack());
    }
    let mut witness_bytes = 0;
    for w in &case.witnesses {
        let data = decode(w)?;
        witness_bytes += data.len();
        tx = tx.witness(data.pack());
    }
    let tx = context.complete_tx(tx.build());
    let (exit, transaction_cycles) = match context.verify_tx(&tx, LIMIT) {
        Ok(n) => (0, Some(n)),
        Err(e) => match e.root_cause().downcast_ref::<TransactionScriptError>().map(|e| e.script_error()) {
            Some(ScriptError::ValidationFailure(_, code)) => (*code, None),
            _ => return Err(invalid(format!("no script verdict from transaction verification ({e})"))),
        },
    };
    if let Some(expected) = case.expected_exit
        && expected != exit
    {
        return Err(invalid(format!("expected exit {expected}, observed {exit}")));
    }

    let sites = record.syscall_sites.iter().map(|s| s.address).collect::<BTreeSet<_>>();
    let probes = Rc::new(RefCell::new(Vec::new()));
    let reads = probes.clone();
    let mut first = None;
    let trace = cost_trace::with_root_observer(
        Box::new(move |vm, pc| {
            let start = *first.get_or_insert(vm.cycles());
            if sites.contains(&pc) && vm.registers()[A7] == syscall::LOAD_CELL_DATA && vm.registers()[A4] == source::GROUP_INPUT {
                let mut reads = reads.borrow_mut();
                if reads.len() <= 4096 {
                    reads.push((vm.registers()[A3], vm.cycles() - start));
                }
            }
        }),
        || cost_trace::measure(&context, &tx, &script, role, LIMIT),
    );
    if trace.status != "measured" || trace.exit_code != Some(exit) || trace.authoritative_cycles != trace.stepped_cycles {
        return Err(invalid(trace.unavailable_reason.as_deref().unwrap_or("transaction/group/step disagreement")));
    }
    let cycles = trace.authoritative_cycles.ok_or_else(|| invalid("missing group cycles"))?;
    let [vm] = trace.vms.as_slice() else {
        return Err(invalid("multiple VM generations require a separate attribution report"));
    };
    if vm.program_sha256 != hex::encode(Sha256::digest(elf)) || transaction_cycles.is_some_and(|n| n < cycles) {
        return Err(invalid("executed program or cycle scope mismatch"));
    }
    let (indices, offsets): (Vec<_>, Vec<_>) = probes.take().into_iter().unzip();
    if indices.len() > 4096 {
        return Err(invalid("probe reporting budget exceeded"));
    }
    let mut execution = BTreeMap::<String, observations::Execution>::new();
    // Ignore loop repetition. Two failed checks can have the same numeric
    // exit even when they execute different instructions.
    let mut coverage = Sha256::new();
    let blocks = record.blocks.iter().map(|b| (b.range.start, b)).collect::<BTreeMap<_, _>>();
    let copies = record
        .entries
        .iter()
        .filter_map(|e| e.fixed_result_abi.as_ref())
        .flat_map(|abi| &abi.copy_ranges)
        .map(|b| (b.start, b.end))
        .collect::<BTreeMap<_, _>>();
    for (&pc, cost) in &vm.pcs {
        coverage.update(pc.to_le_bytes());
        let owner = if copies.range(..=pc).next_back().is_some_and(|(_, end)| pc < *end) {
            "return-copy"
        } else {
            blocks.range(..=pc).next_back().filter(|(_, b)| pc < b.range.end).map_or("unmapped", |(_, b)| b.owner_entry.as_str())
        };
        let bucket = execution.entry(owner.into()).or_default();
        bucket.instructions += cost.attempts;
        bucket.instruction_cycles += cost.instruction_cycles;
        bucket.syscall_cycles += cost.synchronous_syscall_cycles;
    }
    let (axis, size) = match case.axis {
        Axis::WitnessValue(n) => ("witness_value", n),
        Axis::GroupInputs => ("group_inputs", group_inputs.len() as u64),
        Axis::GroupOutputs => ("group_outputs", group_outputs.len() as u64),
        Axis::InputBytes => ("input_bytes", input_bytes as u64),
        Axis::OutputBytes => ("output_bytes", output_bytes as u64),
        Axis::ScriptArgsBytes => ("script_args_bytes", args.len() as u64),
        Axis::WitnessBytes => ("witness_bytes", witness_bytes as u64),
    };
    let resolved = cost_measurement::resolve_transaction(&context, &tx).map_err(invalid)?;
    let mut hash = Sha256::new();
    let occupied = |cell: &packed::CellOutput, n: usize| -> Result<u64> {
        Ok(cell.occupied_capacity(Capacity::bytes(n).map_err(invalid)?).map_err(invalid)?.as_u64())
    };
    let mut inputs = 0;
    let mut outputs = 0;
    let mut deployed = None;
    for cell in resolved.resolved_inputs.iter().chain(&resolved.resolved_cell_deps) {
        let data = cell.mem_cell_data.as_ref().ok_or_else(|| invalid("missing resolved data"))?;
        hash.update(cell.out_point.as_slice());
        hash.update(cell.cell_output.as_slice());
        hash.update(Sha256::digest(data));
        if cell.out_point == code {
            deployed = Some(occupied(&cell.cell_output, data.len())?);
        }
    }
    for cell in &resolved.resolved_inputs {
        inputs += occupied(&cell.cell_output, cell.data_bytes as usize)?;
    }
    for (c, data) in tx.outputs_with_data_iter() {
        outputs += occupied(&c, data.len())?;
    }
    let deployed = deployed.ok_or_else(|| invalid("missing deployed code Cell"))?;
    let path = result
        .metadata
        .actions
        .iter()
        .find(|a| result.metadata.typed_semantics.foundation.entry_contract.exact_entry.strip_prefix("action:") == Some(&a.name))
        .and_then(|a| {
            let scans = input_scans(&a.ckb_runtime_accesses);
            let [scan] = scans.as_slice() else { return None };
            observations::ProbePath {
                case: &case.case,
                actual_count: group_inputs.len(),
                indices: &indices,
                offsets: &offsets,
                group_cycles: cycles,
                exit,
                scheduler_and_loading_cycles: trace.scheduler_and_loading_cycles?,
            }
            .detail(scan.maximum_elements?)
        });
    Ok((
        json!({"case":case.case,"series":case.series,"axis":axis,"size":size,
        "entry":result.metadata.typed_semantics.foundation.entry_contract.exact_entry,
        "executed_pc_set_sha256":hex::encode(coverage.finalize()),
        "exit":exit,"expected_exit":case.expected_exit,"group_cycles":cycles,"transaction_cycles":transaction_cycles,
        "scheduler_and_loading_cycles":trace.scheduler_and_loading_cycles,"instructions":vm.instructions.values().sum::<u64>(),
        "instruction_counts":vm.instructions,"syscall_counts":vm.syscalls,"execution":execution,
        "peak_stack_bytes":vm.observed_stack_bytes,"touched_guest_page_bytes":vm.touched_guest_page_bytes,
        "vm_version":vm.vm_version,"isa":vm.isa,"elf_sha256":vm.program_sha256,"elf_bytes":elf.len(),
        "group_inputs":group_inputs,"group_outputs":group_outputs,"group_data_indices":indices,"probe_cycle_offsets":offsets,
        "group_script_hash":hex::encode(script.calc_script_hash().as_slice()),"resolved_cells_sha256":hex::encode(hash.finalize()),
        "packed_transaction_sha256":hex::encode(Sha256::digest(tx.data().as_slice())),
        "transaction_bytes":tx.data().serialized_size_in_block(),"witness_bytes":witness_bytes,
        "input_bytes":input_bytes,"output_bytes":output_bytes,"script_args_bytes":args.len(),
        "code_occupied_shannons":deployed,"input_occupied_shannons":inputs,"output_occupied_shannons":outputs}),
        path,
    ))
}
