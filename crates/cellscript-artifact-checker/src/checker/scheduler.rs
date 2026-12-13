//! Independent scheduler-template binding. Runtime provenance and typed
//! effects are checked before this pass. No compiler or transaction resolver
//! participates in reconstructing the current seven-field Molecule table.
use super::{ckb_blake2b256, hex_encode, metadata_binding_error, CheckerError, RuntimeAccess};
use crate::effect_facts::{ContextSource, EffectFacts, LifecycleOperation};
use serde_json::Value;

pub(super) fn validate(metadata: &Value) -> Result<(), CheckerError> {
    if metadata["types"].as_array().is_some_and(|types| types.iter().any(|ty| ty.get("shared_contention").is_some())) {
        return Err(metadata_binding_error("retired resource contention field"));
    }
    for action in metadata["actions"].as_array().ok_or_else(|| metadata_binding_error("missing actions"))? {
        if action.get("parallelizable").is_some()
            || action.get("touches_shared").is_some()
            || action["scheduler_witness_abi"] != "cellscript-scheduler-facts-molecule-v3"
            || expected_witness(action).is_none_or(|bytes| action["scheduler_witness_hex"] != hex_encode(&bytes))
        {
            return Err(metadata_binding_error("invalid current scheduler template"));
        }
    }
    Ok(())
}

fn operation_id(operation: &str) -> Option<u8> {
    const OPERATIONS: [&str; 17] = [
        "consume",
        "transfer",
        "destroy",
        "claim",
        "settle",
        "read_ref",
        "create",
        "mutate-input",
        "mutate-output",
        "input",
        "output",
        "create_unique",
        "replace_unique",
        "create_unique-identity-lock_hash",
        "create_unique-identity-type_hash",
        "replace_unique-identity-lock_hash",
        "replace_unique-identity-type_hash",
    ];
    OPERATIONS.iter().position(|op| *op == operation).map(|index| index as u8 + 1)
}

fn expected_witness(action: &Value) -> Option<Vec<u8>> {
    let effects: EffectFacts = serde_json::from_value(action["effects"].clone()).ok()?;
    let serial = action["serial_required"].as_bool()?;
    let estimate = action["estimated_cycles"].as_u64()?;
    let mut slots = Vec::new();
    let mut present = [false; 4];
    for value in action["ckb_runtime_accesses"].as_array()? {
        let row: RuntimeAccess = serde_json::from_value(value.clone()).ok()?;
        let source = match row.source.as_str() {
            "Input" => 1,
            "CellDep" => 2,
            "Output" => 3,
            "CurrentScript" | "Transaction" | "HeaderDep" | "Witness" => continue,
            _ if serial => continue,
            _ => return None,
        };
        let selector = &row.provenance.index;
        let index = selector.value.and_then(|index| u32::try_from(index).ok());
        let role = operation_id(&row.operation)
            .zip(index)
            .filter(|_| selector.kind == "static" && row.provenance.source.resolved_source == row.source);
        let Some((op, index)) = role else {
            if !serial {
                return None;
            }
            continue;
        };
        present[source] = true;
        slots.extend_from_slice(&[op, source as u8]);
        slots.extend_from_slice(&index.to_le_bytes());
        slots.extend_from_slice(&ckb_blake2b256(row.binding.as_bytes()));
    }
    if !serial && !covers_effects(&effects, present) {
        return None;
    }

    let facts = serde_json::to_vec(&effects).ok()?;
    let size = u32::try_from(facts.len()).ok()?;
    let count = u32::try_from(slots.len() / 38).ok()?;
    // Header 32, magic 2, version 1, fact count 4, barrier 1, estimate 8,
    // role count 4, role fixvec count 4. Both counts bind the same rows.
    let total = 56u32.checked_add(size)?.checked_add(u32::try_from(slots.len()).ok()?)?;
    let mut bytes = Vec::with_capacity(total as usize);
    for word in [total, 32, 34, 35, 39 + size, 40 + size, 48 + size, 52 + size] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(&[0x11, 0xce, 3]);
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend(facts);
    bytes.push(u8::from(serial));
    bytes.extend_from_slice(&estimate.to_le_bytes());
    bytes.extend_from_slice(&count.to_le_bytes());
    bytes.extend_from_slice(&count.to_le_bytes());
    bytes.extend(slots);
    Some(bytes)
}

fn covers_effects(effects: &EffectFacts, [_, input, dep, output]: [bool; 4]) -> bool {
    use LifecycleOperation as L;
    effects.process_ops().is_empty()
        && effects.lifecycle_ops().iter().all(|op| match op {
            L::Consume | L::Destroy => input,
            L::Create => output,
            L::Replace | L::Transfer | L::Claim | L::Settle => input && output,
        })
        && effects.context_reads().iter().all(|read| match read.source {
            ContextSource::Input => input,
            ContextSource::CellDep => dep,
            ContextSource::Output => output,
            ContextSource::Parameter { .. } | ContextSource::GroupInput | ContextSource::GroupOutput => false,
            _ => true,
        })
}
