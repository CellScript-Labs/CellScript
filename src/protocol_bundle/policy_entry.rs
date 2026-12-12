//! Bind a tagged action claim to the witness of the actual Type Script group.

use super::*;
use crate::artifact::PolicyArtifactMetadata;
use cellscript_artifact_checker::{EntryDispatchContract, PolicyWitnessVariant};

fn declared_variant<'a>(
    input: &ProtocolArtifactInput,
    metadata: &'a CompileMetadata,
) -> Result<Option<(&'a PolicyArtifactMetadata, &'a PolicyWitnessVariant)>> {
    let entry = &metadata.typed_semantics.foundation.entry_contract;
    match (&entry.dispatch, &metadata.runtime.policy_artifact) {
        (EntryDispatchContract::PolicyWitnessV1(typed), Some(policy)) => {
            if input.script_role != ProtocolScriptRole::Type
                || input.entry.kind != ProtocolEntryKind::Action
                || entry.exact_entry != "wrapper:_cellscript_entry"
                || typed.artifact_name != policy.declaration.name
            {
                return Err(invalid(input, "expected the selected Type policy wrapper"));
            }
            let action = policy
                .declaration
                .action(&input.entry.name)
                .ok_or_else(|| invalid(input, "claimed action is not exported by the policy"))?;
            let entry_id = format!("action:{}", action.action);
            typed
                .variants
                .iter()
                .find(|variant| variant.tag == action.tag && variant.entry_id == entry_id)
                .map(|variant| Some((policy, variant)))
                .ok_or_else(|| invalid(input, "claimed action and tag differ from the checked dispatcher"))
        }
        (EntryDispatchContract::PolicyWitnessV1(_), None) | (_, Some(_)) => {
            Err(invalid(input, "policy metadata disagrees with the typed dispatcher"))
        }
        _ => Ok(None),
    }
}

pub(super) fn verify_selection(
    input: &ProtocolArtifactInput,
    metadata: &CompileMetadata,
    tx: &ProtocolTransactionSkeleton,
) -> Result<()> {
    let Some((policy, variant)) = declared_variant(input, metadata)? else { return Ok(()) };
    let script = &input.deployment.script;
    let group = |cells: &[ProtocolCellSlot]| {
        let mut indices = cells.iter().enumerate().filter(|(_, cell)| cell.r#type.as_ref() == Some(script));
        let first = indices.next().map(|(index, _)| index);
        (first, u32::from(first.is_some()) + indices.count() as u32)
    };
    let (first_input, inputs) = group(&tx.inputs);
    let (first_output, outputs) = group(&tx.outputs);
    let index = first_input.or(first_output).ok_or_else(|| invalid(input, "complete Type Script has no transaction group"))?;
    let witness = tx.witnesses.get(index).ok_or_else(|| invalid(input, "first Type group witness is absent"))?;
    let ProtocolWitnessSlot::WitnessArgs(witness) = witness else {
        return Err(invalid(input, "policy dispatch requires a WitnessArgs slot"));
    };
    let bytes = witness.input_type_bytes.as_deref().ok_or_else(|| invalid(input, "concrete input_type bytes are required"))?;
    if (witness.lock.is_some() && witness.lock_bytes.is_none())
        || (witness.output_type.is_some() && witness.output_type_bytes.is_none())
    {
        return Err(invalid(input, "all committed group WitnessArgs fields require concrete bytes"));
    }
    // A three-field WitnessArgs table takes 16 bytes and each present Bytes
    // field carries a four-byte length. The skeleton was already hex-checked.
    let length = 16
        + [witness.lock_bytes.as_deref(), Some(bytes), witness.output_type_bytes.as_deref()]
            .into_iter()
            .flatten()
            .map(|field| 4 + (field.len() - 2) / 2)
            .sum::<usize>();
    if length > policy.max_witness_bytes {
        return Err(invalid(input, "group WitnessArgs exceeds the policy byte limit"));
    }
    let script_hash = crate::script_handle::ckb_script_identity_hash(script)?;
    let script_hash = crate::hex_decode(&script_hash[2..]).expect("CKB Script hash has 32 bytes");
    let payload = hex::decode(&bytes[2..]).map_err(|error| invalid(input, error.to_string()))?;
    let selected = policy.select_type_action(&script_hash, &payload).map_err(|error| invalid(input, error.to_string()))?;
    if variant.tag != selected.tag {
        return Err(invalid(input, "claimed action differs from the tag in the actual Type group witness"));
    }
    if variant.input_count.is_some_and(|expected| expected != inputs)
        || variant.output_count.is_some_and(|expected| expected != outputs)
    {
        return Err(invalid(input, "Type group cardinality differs from the selected action contract"));
    }
    Ok(())
}

fn invalid(input: &ProtocolArtifactInput, message: impl std::fmt::Display) -> CompileError {
    CompileError::without_span(format!("ProtocolBundle artifact '{}' Type policy: {message}", input.id))
}
