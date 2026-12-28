//! Replay the exact fixture inventory against the isolated compiler control.
//! Code deps, Script hashes and transaction identities may change. No row
//! contributes to a decision about an unobserved path.
use super::*;

#[derive(Default)]
struct Changes {
    improved: bool,
    regressed: bool,
    missing: bool,
}

impl Changes {
    fn delta(&mut self, old: Option<u64>, new: Option<u64>) -> Value {
        let Some((old, new)) = old.zip(new) else {
            self.missing = true;
            return Value::Null;
        };
        self.improved |= new < old;
        self.regressed |= new > old;
        growth::signed(i128::from(new) - i128::from(old))
    }
    fn outcome(&self) -> &'static str {
        match (self.missing, self.improved, self.regressed) {
            (true, _, _) => "incomplete",
            (_, true, true) => "trade-off",
            (_, false, true) => "regression",
            (_, true, false) => "dominates",
            _ => "tie",
        }
    }
}

pub(crate) fn compare(
    selected: &CompileResult,
    observed: &Value,
    control: &CompileResult,
    path: Option<&Path>,
    entry: Option<&str>,
    sweep: Option<&str>,
) -> Result<Value> {
    control.validate()?;
    let (a, b) = (&control.metadata, &selected.metadata);
    // The full entry ID commits to the private call graph. A proven replay
    // may erase a helper. Match the actual entry contract and observable
    // obligations, retaining both independent IDs in the report.
    let exact = &a.typed_semantics.foundation.entry_contract.exact_entry;
    let left = entries(control).find(|e| &e.id == exact).ok_or_else(|| invalid("control lacks exact entry"))?;
    let right = entries(selected).find(|e| &e.id == exact).ok_or_else(|| invalid("selected program lacks exact entry"))?;
    if a.source_content_hash.is_none()
        || a.source_content_hash != b.source_content_hash
        || a.source_units != b.source_units
        || a.interface_hash != b.interface_hash
        || a.target_profile.name != b.target_profile.name
        || a.verified_artifact.entry_contract_id.is_none()
        || b.verified_artifact.entry_contract_id.is_none()
        || a.typed_semantics.foundation.entry_contract != b.typed_semantics.foundation.entry_contract
        || left.effects != right.effects
        || left.params != right.params
        || left.return_type != right.return_type
        || left.cell_bindings != right.cell_bindings
        || left.obligations != right.obligations
    {
        return Err(invalid("control source, interface, target or entry contract mismatch"));
    }
    let original = collect(control, path, entry, sweep)?;
    let before = original["rows"].as_array().ok_or_else(|| invalid("missing control rows"))?;
    let after = observed["rows"].as_array().ok_or_else(|| invalid("missing selected rows"))?;
    if before.len() != after.len()
        || before.is_empty()
        || original["inventory_sha256"] != observed["inventory_sha256"]
        || original["vm_configuration"] != observed["vm_configuration"]
    {
        return Err(invalid("fixture inventory or execution configuration changed"));
    }
    let mut changes = Changes::default();
    let bounds = |r: &CompileResult| match stack::measure(r) {
        stack::StaticStackBound::Bounded { static_call_chain_stack_bound_bytes } => Some(static_call_chain_stack_bound_bytes),
        _ => None,
    };
    let text = |r: &CompileResult| r.verified_lowering_record.as_ref().map(|r| r.text_range.end - r.text_range.start);
    let frame = |r: &CompileResult| r.verified_lowering_record.as_ref()?.entries.iter().map(|e| u64::from(e.frame_size_bytes)).max();
    let mut deltas = Vec::new();
    for (old, new) in before.iter().zip(after) {
        for key in [
            "case",
            "series",
            "axis",
            "size",
            "exit",
            "entry",
            "group_inputs",
            "group_outputs",
            "group_data_indices",
            "vm_version",
            "isa",
        ] {
            if old[key] != new[key] {
                return Err(invalid(format!("{} control has a different {key}", old["case"])));
            }
        }
        let mut delta = serde_json::Map::new();
        for key in [
            "group_cycles",
            "transaction_cycles",
            "instructions",
            "peak_stack_bytes",
            "touched_guest_page_bytes",
            "elf_bytes",
            "code_occupied_shannons",
            "input_occupied_shannons",
            "output_occupied_shannons",
            "transaction_bytes",
            "witness_bytes",
        ] {
            let d = if key == "transaction_cycles" && new["exit"] != 0 && old[key].is_null() && new[key].is_null() {
                Value::Null
            } else {
                changes.delta(old[key].as_u64(), new[key].as_u64())
            };
            delta.insert(key.to_string(), d);
        }
        let mut calls = BTreeMap::new();
        let counts =
            |row: &Value| row["syscall_counts"].as_object().map(|m| m.keys().cloned().collect::<BTreeSet<_>>()).unwrap_or_default();
        for key in counts(old).union(&counts(new)) {
            let count = |row: &Value| Some(row["syscall_counts"][key].as_u64().unwrap_or_default());
            calls.insert(key.clone(), changes.delta(count(old), count(new)));
        }
        delta.insert("syscall_counts".into(), json!(calls));
        deltas.push(json!({"case":new["case"],"exit":new["exit"],"delta":delta}));
    }
    let stack_delta = changes.delta(bounds(control), bounds(selected));
    let text_delta = changes.delta(text(control), text(selected));
    let frame_delta = changes.delta(frame(control), frame(selected));
    let count = |r: &CompileResult| entries(r).flat_map(sites).filter(|s| s.contract == "typed-local").count();
    Ok(json!({"scope":"matched-local-fixtures","control":"internal-resource-selection-isolation",
        "direction":"selected-minus-control","outcome":changes.outcome(),"cases":deltas,
        "static_stack_delta_bytes":stack_delta,"text_delta_bytes":text_delta,"max_frame_delta_bytes":frame_delta,
        "control_entry_contract_id":a.verified_artifact.entry_contract_id,"selected_entry_contract_id":b.verified_artifact.entry_contract_id,
        "control_artifact_hash":a.artifact_hash,"control_typed_semantics_hash":a.typed_semantics_hash,
        "typed_local_calls":{"control":count(control),"selected":count(selected)},
        "control_observations":original}))
}
