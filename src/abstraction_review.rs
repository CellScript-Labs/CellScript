//! Read-only views of a resolved program. This module cannot select a lowering,
//! satisfy admission, or infer a VM observation from a compiler estimate.

use std::collections::{BTreeMap, BTreeSet};

use cellscript_artifact_checker::TypedSemanticEntry;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{CompileError, Result};
use crate::{CkbRuntimeAccessMetadata, CompileResult, ProofPlanMetadata, COMPILATION_POLICY};

pub const REVIEW_SCHEMA: &str = "cellscript-abstraction-review-v1";
#[cfg(feature = "cli")]
pub(crate) mod growth;
pub mod observations;
mod profitability;
#[cfg(feature = "profile-vm")]
pub(crate) mod vm;
mod stack {
    use crate::{strip_vm_abi_trailer, CompileResult};
    include!("abstraction_review/vm/cost_stack.rs");
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct InputScan<'a> {
    pub source: &'a str,
    pub element: &'a str,
    pub element_bytes: Option<u64>,
    pub maximum_elements: Option<u64>,
    pub maximum_data_probes: Option<u64>,
}

/// The index is inclusive. A successful full scan still observes a missing
/// element at N. Other field loads must not add extra iterations here.
pub fn input_scans(accesses: &[CkbRuntimeAccessMetadata]) -> Vec<InputScan<'_>> {
    accesses
        .iter()
        .filter(|access| {
            access.operation == "bounded-type-group-input-data"
                && access.source == "GroupInput"
                && access.provenance.source.origin == "bounded-scan"
                && access.provenance.source.resolved_source == access.source
        })
        .map(|access| {
            let maximum_elements = access.provenance.index.max_inclusive;
            InputScan {
                source: &access.source,
                element: &access.binding,
                element_bytes: access.provenance.range.length.value,
                maximum_elements,
                maximum_data_probes: maximum_elements.and_then(|n| n.checked_add(1)),
            }
        })
        .collect()
}

pub fn source_summary(estimate: Option<u64>, accesses: &[CkbRuntimeAccessMetadata]) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    if let Some(cycles) = estimate {
        let _ = write!(text, "Entry estimate of {cycles} cycles (IR heuristic). ");
    }
    for scan in input_scans(accesses) {
        if let (Some(n), Some(probes)) = (scan.maximum_elements, scan.maximum_data_probes) {
            let _=write!(text,"{} scan of {} admits up to {n} Cells and makes at most {probes} logical data probes including termination or excess detection. ",scan.source,scan.element);
        }
    }
    text.push_str("Source analysis has no measured VM cycles, validated cycle upper bound or deployment evidence.");
    text
}

#[derive(Serialize)]
struct CallSite<'a> {
    block: u32,
    operation: u32,
    target: &'a str,
    contract: &'a str,
    return_type: &'a str,
    arguments: &'a [String],
}

fn sites(entry: &TypedSemanticEntry) -> Vec<CallSite<'_>> {
    entry
        .blocks
        .iter()
        .flat_map(|block| {
            block.operations.iter().filter_map(move |op| {
                let call = op.call.as_ref()?;
                Some(CallSite {
                    block: block.id,
                    operation: op.index,
                    target: &call.target,
                    contract: &call.contract,
                    arguments: &call.params,
                    return_type: &call.return_type,
                })
            })
        })
        .collect()
}

fn entries(result: &CompileResult) -> impl Iterator<Item = &TypedSemanticEntry> {
    result.metadata.typed_semantics.entries.iter()
}

// Compare multiplicities for resolved callees. Optimisation may duplicate,
// move or delete a site. Block numbers are local to one compilation.
fn call_changes(current: &TypedSemanticEntry, reference: Option<&TypedSemanticEntry>) -> Vec<Value> {
    let mut counts = BTreeMap::new();
    for (side, entry) in [Some(current), reference].into_iter().enumerate() {
        if let Some(entry) = entry {
            for site in sites(entry) {
                counts.entry((site.contract, site.target, site.arguments, site.return_type)).or_insert([0u64; 2])[side] += 1;
            }
        }
    }
    counts
        .into_iter()
        .map(|((contract, target, args, ty), [retained, control])| {
            let reason = match (reference.is_some(), retained, control) {
                (false, _, _) => "control-unavailable",
                (true, 0, _) => "absent-after-inlining",
                (true, _, 0) => "introduced-at-caller",
                (true, n, m) if n < m => "fewer-retained-sites",
                (true, n, m) if n > m => "more-retained-sites",
                _ => "retained",
            };
            json!({"target":target,"contract":contract,"argument_types":args,"return_type":ty,"reason":reason,
            "retained_sites":retained,"control_sites":reference.map(|_|control)})
        })
        .collect()
}

fn obligations(entry: &TypedSemanticEntry, plans: &[ProofPlanMetadata]) -> Result<Vec<Value>> {
    if plans.len() != entry.obligations.len() {
        return Err(CompileError::without_span(format!("inconsistent proof inventory for {}", entry.id)));
    }
    Ok(entry
        .obligations
        .iter()
        .zip(plans)
        .enumerate()
        .map(|(ordinal, (id, plan))| {
            json!({"id":id,"ordinal":ordinal,"feature":plan.feature,"origin":plan.origin,"source_span":plan.source_span,
            "trigger":plan.trigger,"scope":plan.scope,"coverage":plan.coverage,"reads":plan.reads,
            "on_chain_checked":plan.on_chain_checked,"on_chain_checks":plan.on_chain_checked_obligations,
            "builder_assumptions":plan.builder_assumptions,"coverage_status":plan.codegen_coverage_status,
            "status":plan.status,"evidence_tier":plan.evidence_tier})
        })
        .collect())
}

fn machine_view(result: &CompileResult, selected: &BTreeSet<&str>) -> Option<Value> {
    let record = result.verified_lowering_record.as_ref()?;
    let map = result.source_artifact_map.as_ref()?;
    let frames = record
        .entries
        .iter()
        .filter(|e| selected.contains(e.id.as_str()))
        .map(|e| {
            json!({"id":e.id,"frame_bytes":e.frame_size_bytes,"outgoing_argument_bytes":e.outgoing_argument_bytes,
            "return_abi":e.fixed_result_abi,"result_calls":e.fixed_result_calls,"result_frame":e.fixed_result_frame,
            "typed_blocks":e.typed_blocks})
        })
        .collect::<Vec<_>>();
    // Preserve the original interval-to-proof mapping without
    // copying its machine range into each individual obligation.
    let ranges = map.intervals.iter().filter(|range| selected.contains(range.entry_id.as_str())).collect::<Vec<_>>();
    let checks = record.proof_records.iter().filter(|p| selected.contains(p.entry_id.as_str())).collect::<Vec<_>>();
    Some(json!({"text_bytes":record.text_range.end.checked_sub(record.text_range.start),"proof_records":checks,
        "frames":frames,"intervals":ranges,"coverage":map.coverage_claim,"source_mappings":map.semantic_mappings}))
}

/// Compare with an internal inlining-isolation build of the same source.
/// The CLI never exposes a pass mask. A missing control is an explicit gap.
pub fn report(result: &CompileResult, control: Option<&CompileResult>, entry: Option<&str>) -> Result<Value> {
    result.validate()?;
    let meta = &result.metadata;
    let control = control.filter(|other| {
        meta.source_content_hash.is_some()
            && meta.source_content_hash == other.metadata.source_content_hash
            && meta.source_units == other.metadata.source_units
            && meta.target_profile.name == other.metadata.target_profile.name
            && meta.compiler_version == other.metadata.compiler_version
            && meta.artifact_format == other.metadata.artifact_format
            && meta.edition == other.metadata.edition
            && other.validate().is_ok()
    });
    let refs = control.into_iter().flat_map(entries).map(|e| (e.id.as_str(), e)).collect::<BTreeMap<_, _>>();
    let mut views = Vec::new();
    let mut selected = BTreeSet::new();
    for e in entries(result) {
        if entry.is_some_and(|name| name != e.name && name != e.id) {
            continue;
        }
        let (estimate, plans, accesses, requirements) = match e.kind.as_str() {
            "action" => meta.actions.iter().find(|a| a.name == e.name).map(|a| {
                (Some(a.estimated_cycles), &a.proof_plan, &a.ckb_runtime_accesses, &a.transaction_runtime_input_requirements)
            }),
            "lock" => meta
                .locks
                .iter()
                .find(|a| a.name == e.name)
                .map(|a| (None, &a.proof_plan, &a.ckb_runtime_accesses, &a.transaction_runtime_input_requirements)),
            "helper" | "function" => meta
                .functions
                .iter()
                .find(|f| f.name == e.name)
                .map(|f| (None, &f.proof_plan, &f.ckb_runtime_accesses, &f.transaction_runtime_input_requirements)),
            _ => None,
        }
        .ok_or_else(|| CompileError::without_span(format!("missing executable metadata for {}", e.id)))?;
        selected.insert(e.id.as_str());
        let calls = sites(e);
        let errors =
            e.blocks.iter().filter_map(|b| b.runtime_error.as_ref().map(|err| json!({"block":b.id,"error":err}))).collect::<Vec<_>>();
        views.push(json!({"id":e.id,"kind":e.kind,"name":e.name,"cell_bindings":e.cell_bindings,"effects":e.effects,
            "typed_blocks":e.blocks,"locals":e.locals,"ownership":e.ownership,"borrows":e.borrows,"obligations":obligations(e,plans)?,
            "builder_requirements":requirements,"runtime_accesses":accesses,"input_scans":input_scans(accesses),
            "cycle_estimate":estimate.map(|value|json!({"value":value,"unit":"cycles","kind":"ir-heuristic","scope":"entry"})),
            "cycle_upper_bound":{"status":"unavailable","reason":"no-validated-derivation"},
            "runtime_failures":errors,"calls":calls,"call_changes":call_changes(e,refs.get(e.id.as_str()).copied())}));
    }
    if views.is_empty() {
        return Err(CompileError::without_span("profile requires an existing resolved callable"));
    }
    let machine = machine_view(result, &selected);
    let text = |r: &CompileResult| {
        let range = r.verified_lowering_record.as_ref()?.text_range;
        range.end.checked_sub(range.start)
    };
    let text_delta = control.and_then(|other| Some(i128::from(text(result)?) - i128::from(text(other)?)));
    let report = json!({"schema":REVIEW_SCHEMA,"status":"ok",
        "subject":{"module":meta.module,"edition":meta.edition,"compiler":meta.compiler_version,
            "source_hash":meta.source_hash,"compatibility_profile":meta.compatibility_profile,
            "policy":COMPILATION_POLICY,"target":meta.target_profile.name,"artifact_format":meta.artifact_format,
            "source_content_hash":meta.source_content_hash,"source_units":meta.source_units,
            "interface_hash":meta.interface_hash,"typed_semantics_hash":meta.typed_semantics_hash,
            "artifact_hash":meta.artifact_hash,"artifact_sha256":hex::encode(Sha256::digest(&result.artifact_bytes)),
            "artifact_bytes":result.artifact_bytes.len(),"assurance":meta.verified_artifact},
        "optimization":{"scope":"whole-artifact-local-sites","method":"strict-pareto","model":"rv64-ckb-vm-site-bounds",
            "delta_order":["instruction_cycles","text_bytes","scratch_registers","branches"],
            "budgets":"per-coordinate-original-site","site_invariants":["stack","memory-accesses","syscalls","entry-abi"],
            "decisions":result.optimization_decisions},
        "entries":views,"machine":machine,"static_stack":stack::measure(result),"inlining_estimates":profitability::remarks(control,&selected),
        "comparison":{"scope":"whole-artifact","control":"internal-inlining-isolation","available":control.is_some(),
            "control_artifact_hash":control.and_then(|c|c.metadata.artifact_hash.as_ref()),
            "physical_text_delta_bytes":text_delta},
        "observations":{"status":"unavailable","reason":"no-matching-execution"},
        "deployment":{"status":"unavailable","reason":"no-deployment-evidence"}});
    Ok(report)
}

pub fn summary(report: &Value) -> Vec<String> {
    let mut text = vec![format!("{}  {}  {}", REVIEW_SCHEMA, report["subject"]["module"].as_str().unwrap_or("?"), COMPILATION_POLICY)];
    for entry in report["entries"].as_array().into_iter().flatten() {
        let id = entry["id"].as_str().unwrap_or("?");
        text.push(format!("{id}    {} obligations", entry["obligations"].as_array().map_or(0, Vec::len)));
        if let Some(n) = entry["cycle_estimate"]["value"].as_u64() {
            text.push(format!("  Entry estimate    {n} cycles (IR heuristic)"));
        }
        for scan in entry["input_scans"].as_array().into_iter().flatten() {
            text.push(format!(
                "  GroupInput    up to {} Cells, {} logical probes including termination or excess",
                scan["maximum_elements"], scan["maximum_data_probes"]
            ));
        }
        for call in entry["call_changes"].as_array().into_iter().flatten() {
            text.push(format!(
                "  {}    {}    {} retained",
                call["target"].as_str().unwrap_or("?"),
                call["reason"].as_str().unwrap_or("?"),
                call["retained_sites"]
            ));
        }
    }
    if let Some(d) = report["optimization"]["decisions"].as_object() {
        text.push(format!(
            "Compiler Pareto selection    {} selected, {} retained, {} omitted from detail",
            d["selected"], d["retained"], d["omitted"]
        ));
        for site in d["sites"].as_array().into_iter().flatten() {
            if site["candidates"].as_array().is_some_and(Vec::is_empty) {
                text.push(format!(
                    "  {}    {} {}    retained    no eligible rewrite",
                    site["owner"].as_str().unwrap_or("?"),
                    site["operator"].as_str().unwrap_or("?"),
                    site["literal"]
                ));
            }
            for trial in site["candidates"].as_array().into_iter().flatten() {
                text.push(format!(
                    "  {}    {} {}    {}    {}    modeled deltas {} (cycles, text bytes, registers, branches)",
                    site["owner"].as_str().unwrap_or("?"),
                    site["operator"].as_str().unwrap_or("?"),
                    site["literal"],
                    trial["plan"]["kind"].as_str().unwrap_or("?"),
                    trial["reason"].as_str().unwrap_or("?"),
                    trial["delta"]
                ));
            }
        }
    }
    let replay = &report["optimization"]["replay"];
    if let Some(outcome) = replay["outcome"].as_str() {
        text.push(format!(
            "Measured against the isolated compiler control    {outcome}    text {} bytes    static stack {} bytes",
            replay["text_delta_bytes"], replay["static_stack_delta_bytes"]
        ));
        for case in replay["cases"].as_array().into_iter().flatten() {
            text.push(format!(
                "  {}    group delta {} cycles    ELF delta {} bytes    peak stack delta {} bytes",
                case["case"].as_str().unwrap_or("?"),
                case["delta"]["group_cycles"],
                case["delta"]["elf_bytes"],
                case["delta"]["peak_stack_bytes"]
            ));
        }
    }
    match report["observations"]["rows"].as_array() {
        None => text.push("No matching execution observation".into()),
        Some(rows) => {
            if report["observations"]["status"] == "measured" {
                text.push("Measured locally on CKB-VM with verifier and scheduler replay".into());
            } else {
                text.push("Supplied local observations, no independent replay by this command".into());
            }
            for row in rows {
                if let (Some(axis), Some(n)) = (row["axis"].as_str(), row["size"].as_u64()) {
                    text.push(format!(
                        "  {axis} = {n}    observed stack {} B    guest pages {} B    transaction {} B    witnesses {} B",
                        row["peak_stack_bytes"], row["touched_guest_page_bytes"], row["transaction_bytes"], row["witness_bytes"]
                    ));
                }
                let total = row["transaction_cycles"].as_u64().map_or_else(|| "unavailable".to_string(), |n| n.to_string());
                text.push(format!(
                    "  {}    group {} cycles    transaction {total}    exit {}",
                    row["case"].as_str().unwrap_or("?"),
                    row["group_cycles"],
                    row["exit"]
                ));
            }
        }
    }
    for group in report["growth"]["series"].as_array().into_iter().flatten() {
        let metric = &group["metrics"]["group_cycles"];
        let rate = &metric["rate"];
        let slope =
            if rate.is_object() { format!("    {} cycles per {} unit(s)", rate["delta"], rate["units"]) } else { String::new() };
        text.push(format!(
            "  Observed {}    {} {}    exit {}    {}{slope}",
            group["series"].as_str().unwrap_or("?"),
            group["axis"].as_str().unwrap_or("?"),
            group["sizes"],
            group["exit"],
            metric["shape"].as_str().unwrap_or("?")
        ));
    }
    if let Some(stack) = report["static_stack"]["static_call_chain_stack_bound_bytes"].as_u64() {
        text.push(format!("Static single-VM stack bound    {stack} bytes"));
    }
    text.push("Cycle upper bound and deployment evidence unavailable".into());
    text
}
