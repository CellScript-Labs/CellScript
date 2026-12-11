//! Exercise one nested Recipe against three executing Work Order Type groups.

use super::{
    backend::{cell, copy_package, prefixed, Backend, Program},
    bundle, protocol,
    recipe_builder::{group_entry, Candidate},
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::{
    package::frozen_interface::EntrySelection,
    protocol_bundle::{
        recipe::{Recipe, RecipeAction, RecipeRole, RecipeTypedResult, RecipeUnitAllocationOutcome, RecipeUnitRequest},
        ProtocolBundleInput, ProtocolCellLocation, ProtocolRoleBinding, ProtocolRoleOwnership, ProtocolRoleSchemaIdentity,
    },
};
use ckb_types::{bytes::Bytes, core::TransactionView, packed, prelude::*};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

const ORDER: u64 = 21;
const UNITS: u64 = 10;
const CEILING: u64 = 12;
const BUDGET: CommitBudget = CommitBudget { cycles: 5_000_000, transaction_bytes: 2_048, witness_bytes: 256 };
const SUMMARY: &str = "AssignmentSummary";

fn encode(program: &Program, schema: &str, values: &[(&str, u64)]) -> Result<Vec<u8>> {
    let fields = values.iter().map(|&(name, value)| (name, value.to_le_bytes().to_vec())).collect::<Vec<_>>();
    program.data(schema, &fields)
}

fn work_order(program: &Program, revision: u64, assigned: u64) -> Result<Vec<u8>> {
    encode(program, "WorkOrder", &[("id", ORDER), ("revision", revision), ("units", UNITS), ("assigned", assigned)])
}

fn definition(programs: [&Program; 3], scripts: [&packed::Script; 3]) -> Result<Recipe> {
    let [order, producer, assign] = programs;
    let [order_type, producer_type, assignment_type] = scripts;
    let schema = |program: &Program| {
        program
            .metadata
            .molecule_schema_manifest
            .entries
            .iter()
            .find(|entry| entry.type_name == SUMMARY)
            .map(|entry| entry.schema_hash.clone())
            .context("assignment summary schema missing")
    };
    let schema_hash = schema(producer)?;
    ensure!(schema(order)? == schema_hash && schema(assign)? == schema_hash, "assignment summary schemas differ");
    let summary = RecipeRole::new("summarize", "summary");
    use ProtocolCellLocation::{Input, Output};
    let actions = [
        ("split-work", RecipeAction { children: vec!["advance".into(), "allocate".into(), "fee".into()], ..Default::default() }),
        (
            "advance",
            RecipeAction {
                inputs: vec!["previous".into()],
                outputs: vec!["successor".into()],
                requires: vec![summary.clone()],
                entry: Some(group_entry(order, Input, "previous", order_type)?),
                ..Default::default()
            },
        ),
        ("allocate", RecipeAction { children: vec!["summarize".into(), "assign".into()], ..Default::default() }),
        (
            "summarize",
            RecipeAction {
                outputs: vec!["summary".into()],
                entry: Some(group_entry(producer, Output, "summary", producer_type)?),
                ..Default::default()
            },
        ),
        (
            "assign",
            RecipeAction {
                outputs: vec!["team-1".into(), "team-2".into()],
                requires: vec![summary.clone()],
                entry: Some(group_entry(assign, Output, "team-1", assignment_type)?),
                ..Default::default()
            },
        ),
        ("fee", RecipeAction { inputs: vec!["funding".into()], outputs: vec!["change".into()], ..Default::default() }),
    ];
    let result = RecipeTypedResult {
        output: summary,
        schema: ProtocolRoleSchemaIdentity { type_name: SUMMARY.into(), schema_hash },
        consumers: vec!["advance".into(), "assign".into()],
    };
    Ok(Recipe {
        roots: vec!["split-work".into()],
        actions: actions.into_iter().map(|(name, action)| (name.into(), action)).collect(),
        typed_results: BTreeMap::from([("assignment-summary".into(), result)]),
    })
}

fn output_claims(draft: &mut ProtocolBundleInput, programs: [&Program; 3], scripts: [&packed::Script; 3], index: u32) -> Result<()> {
    let expected_type = bundle::script_identity(scripts[1])?;
    let capacity = draft.transaction.outputs.get(index as usize).context("missing summary output")?.capacity;
    for (position, (program, script)) in programs.into_iter().zip(scripts).enumerate() {
        let identity = bundle::script_identity(script)?;
        let artifact = draft
            .artifacts
            .iter()
            .find(|artifact| artifact.entry.name == program.entry && artifact.deployment.script == identity)
            .context("missing Work Order group")?;
        draft.roles.push(ProtocolRoleBinding {
            artifact: artifact.id.clone(),
            name: "assignment-summary".into(),
            location: ProtocolCellLocation::Output,
            index,
            ownership: if position == 1 { ProtocolRoleOwnership::Exclusive } else { ProtocolRoleOwnership::SharedRead },
            expected_lock: None,
            expected_type: Some(expected_type.clone()),
            resource_identity: Some(SUMMARY.into()),
            cell_commitment: None,
            exact_capacity: Some(capacity),
            minimum_capacity: None,
        });
    }
    Ok(())
}

fn observed_cell(backend: &Backend, point: &packed::OutPoint) -> Result<(packed::CellOutput, Bytes)> {
    if let Some(cell) = backend.live.get(point) {
        return Ok(cell.clone());
    }
    let hash = prefixed(point.tx_hash().as_slice());
    let response = backend.node.rpc("get_transaction", vec![json!(hash)])?;
    ensure!(response["tx_status"]["status"] == "committed", "dependency transaction {hash} is not committed");
    let transaction = &response["transaction"];
    let index = u32::from(point.index()) as usize;
    let output: ckb_jsonrpc_types::CellOutput = serde_json::from_value(transaction["outputs"][index].clone())?;
    let data: ckb_jsonrpc_types::JsonBytes = serde_json::from_value(transaction["outputs_data"][index].clone())?;
    Ok((output.into(), data.into_bytes()))
}

fn vm_replay(backend: &Backend, signed: &TransactionView) -> Result<u64> {
    let mut context = ckb_testtool::context::Context::default();
    for point in signed.inputs().into_iter().map(|input| input.previous_output()) {
        let (output, data) = observed_cell(backend, &point)?;
        context.create_cell_with_out_point(point, output, data);
    }
    for dep in signed.cell_deps() {
        let point = dep.out_point();
        let (output, data) = observed_cell(backend, &point)?;
        if dep.dep_type().as_slice() == [1] {
            for member in packed::OutPointVec::from_slice(&data)? {
                let (output, data) = observed_cell(backend, &member)?;
                context.create_cell_with_out_point(member, output, data);
            }
        }
        context.create_cell_with_out_point(point, output, data);
    }
    let cycles = context.verify_tx(signed, BUDGET.cycles)?;
    BUDGET.check(signed, cycles)?;
    Ok(cycles)
}

fn rejection<T>(result: cellscript::error::Result<T>, expected: &str) -> Result<String> {
    let error = result.err().context("expected a Work Order planning conflict")?.message.clone();
    ensure!(error.contains(expected), "different Work Order planning conflict: {error}");
    Ok(error)
}

pub(super) fn run(backend: &mut Backend, root: &Path, cellc: &Path, hashes: &mut BTreeMap<String, String>) -> Result<()> {
    let package = backend.run_dir.join("packages/recipe-work-order");
    copy_package(&root.join("examples/recipe-work-order"), &package)?;
    let artifacts = backend.run_dir.join("artifacts");
    fs::create_dir_all(&artifacts)?;
    let compile =
        |entry: &str| Program::compile_entry(&package, entry, EntrySelection::Action(entry.into()), cellc, backend, &artifacts);
    let (order, producer, assign) = (compile("advance")?, compile("summarize")?, compile("assign")?);
    let programs = [&order, &producer, &assign];
    let code = programs.map(|program| (program.name.as_str(), program.code()));
    for (name, elf) in code {
        hashes.insert(name.into(), prefixed(&ckb_hash::blake2b_256(elf)));
    }
    let key = backend.key_labels[0];
    let [mut wallet] = protocol::deploy_code_and_fund(backend, &code, [(key, 2)], "deploy-work-order-programs")?;
    let owner = backend.owner(key);
    let summary_type = producer.script(&[]);
    let summary_hash = summary_type.calc_script_hash();
    let order_type = order.script(summary_hash.as_slice());
    let assignment_type = assign.script(summary_hash.as_slice());
    let scripts = [&order_type, &summary_type, &assignment_type];

    let genesis = backend.build(
        &[wallet.funding()?],
        vec![cell(owner.clone(), Some(order_type.clone()), work_order(&order, 0, 0)?), cell(owner.clone(), None, vec![])],
        1,
        vec![],
    )?;
    let genesis = backend.sign(&genesis)?;
    let previous = backend.commit(&genesis, "create-work-order")?[0].clone();
    let fee = wallet.funding()?;

    let definition = definition(programs, scripts)?;
    let layout = definition.plan()?;
    let summary_index = layout.output_index("summarize", "summary")?;
    let requests = [
        RecipeUnitRequest { output: RecipeRole::new("assign", "team-1"), exact_start: None, units: Some(4) },
        RecipeUnitRequest { output: RecipeRole::new("assign", "team-2"), exact_start: None, units: Some(6) },
    ];
    let allocation = layout.partition_units(UNITS, CEILING, &requests)?;
    let RecipeUnitAllocationOutcome::Compatible { allocations } = &allocation else { anyhow::bail!("unknown work assignment") };
    let [first, second] = allocations.as_slice() else { anyhow::bail!("expected two work assignments") };
    let summary = encode(&producer, SUMMARY, &[("order", ORDER), ("revision", 1), ("cut", first.end), ("units", UNITS)])?;
    let assignments = [first, second].into_iter().zip([1, 2]).map(|(allocation, team)| {
        encode(
            &assign,
            "Assignment",
            &[("order", ORDER), ("revision", 1), ("team", team), ("start", allocation.start), ("end", allocation.end)],
        )
    });
    let [team_one, team_two] =
        assignments.collect::<Result<Vec<_>>>()?.try_into().map_err(|_| anyhow::anyhow!("two teams required"))?;
    let outputs = [
        cell(owner.clone(), Some(order_type.clone()), work_order(&order, 1, UNITS)?),
        cell(owner.clone(), Some(summary_type.clone()), summary),
        cell(owner.clone(), Some(assignment_type.clone()), team_one),
        cell(owner.clone(), Some(assignment_type.clone()), team_two),
        cell(owner, None, vec![]),
    ];
    let reference = backend.build(&[previous.clone(), fee.clone()], outputs.to_vec(), 4, vec![])?;
    let named_outputs = [
        RecipeRole::new("advance", "successor"),
        RecipeRole::new("summarize", "summary"),
        first.output.clone(),
        second.output.clone(),
        RecipeRole::new("fee", "change"),
    ];
    let inputs = layout
        .bind_inputs(BTreeMap::from([(RecipeRole::new("advance", "previous"), previous), (RecipeRole::new("fee", "funding"), fee)]))?;
    let planned = layout.bind_outputs(named_outputs.into_iter().zip(outputs).collect())?;
    let transaction = backend.build(&inputs, planned, layout.output_index("fee", "change")?, vec![])?;
    let candidate = Candidate { transaction, definition, layout };
    let mut missing_child = candidate.definition.clone();
    missing_child.actions.remove("summarize");
    let missing_child = rejection(missing_child.plan(), "requires Action 'summarize'")?;
    let mut overlap = requests.clone();
    overlap[1].exact_start = Some(3);
    let overlap = rejection(candidate.layout.partition_units(UNITS, CEILING, &overlap), "overlaps prior units")?;
    let ceiling = rejection(candidate.layout.partition_units(UNITS, UNITS - 1, &requests), "ceiling")?;
    let mut opaque = requests;
    opaque[1].units = None;
    let opaque = candidate.layout.partition_units(UNITS, CEILING, &opaque)?;
    ensure!(matches!(opaque, RecipeUnitAllocationOutcome::Unknown { .. }), "opaque role produced a partition");

    let index = u32::try_from(summary_index)?;
    let contradictory = candidate.prepare_with_roles(backend, &programs, &reference, |draft| {
        output_claims(draft, programs, scripts, index)?;
        draft.roles.last_mut().context("missing claim")?.exact_capacity = Some(1);
        Ok(())
    });
    let contradictory = contradictory.err().context("contradictory exact role admitted")?.to_string();
    ensure!(contradictory.contains("PB206"), "different exact role result: {contradictory}");

    let prepared =
        candidate.prepare_with_roles(backend, &programs, &reference, |draft| output_claims(draft, programs, scripts, index))?;
    let bundle_hash = prepared.report["offline_report"]["bundle_hash"].clone();
    let (signed, signing) = Candidate::sign_compared(backend, &programs, &prepared, &reference)?;
    let vm_cycles = vm_replay(backend, &signed)?;
    let points = bundle::commit_prepared(backend, prepared, signed, signing, "split-work-order", &BUDGET)?;
    candidate.record_settlement(backend, bundle_hash)?;
    let live: Vec<Value> = points
        .iter()
        .take(4)
        .map(|point| {
            let (_, data) = backend.refresh(point)?;
            Ok(json!(prefixed(&data)))
        })
        .collect::<Result<_>>()?;
    backend.records.last_mut().context("missing work split commitment")?["work_order"] = json!({
        "allocation": allocation,
        "planning": {"missing_child": missing_child, "contradictory_exact_role": "PB206", "overlap": overlap, "ceiling": ceiling, "opaque": opaque},
        "vm_cycles": vm_cycles,
        "budget": {"cycles": BUDGET.cycles, "transaction_bytes": BUDGET.transaction_bytes, "witness_bytes": BUDGET.witness_bytes},
        "unit_ceiling": CEILING,
        "live_output_data": live,
    });
    Ok(())
}
