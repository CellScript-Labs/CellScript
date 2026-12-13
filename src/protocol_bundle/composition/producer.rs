//! Physical result checks. A static read site is a possible read, never
//! evidence of execution or of a particular control-flow path.
use super::*;
use cellscript_artifact_checker::effect_facts::{ContextAccess, LifecycleOperation};

#[derive(Default)]
pub(super) struct Projection {
    created: Option<(usize, String)>,
    reads: BTreeSet<(u64, u64)>,
    pub(super) type_hash_reads: BTreeSet<u64>,
    pub(super) type_args_reads: BTreeSet<u64>,
}

impl Projection {
    pub(super) fn from_entry(
        artifact: &ProtocolArtifactIdentity,
        metadata: &CompileMetadata,
        effects: &EffectFacts,
        accesses: &[crate::CkbRuntimeAccessMetadata],
    ) -> Self {
        let mut result = Self::default();
        let contract = &metadata.typed_semantics.foundation.entry_contract;
        let kind = match artifact.entry.kind {
            ProtocolEntryKind::Action => "action",
            ProtocolEntryKind::Lock => "lock",
            ProtocolEntryKind::Function => return result,
        };
        if contract.exact_entry != format!("{kind}:{}", artifact.entry.name)
            || !matches!(contract.dispatch, cellscript_artifact_checker::EntryDispatchContract::SingleEntry)
            || !effects.process_ops().is_empty()
        {
            return result;
        }
        if effects.context_reads().iter().any(|read| read.source == ContextSource::Output && read.access == ContextAccess::CellData) {
            for read in accesses {
                let site = &read.provenance;
                if read.syscall == "LOAD_CELL_DATA"
                    && site.source.resolved_source == "Output"
                    && site.index.kind == "static"
                    && site.range.offset.kind == "static"
                    && site.range.offset.value == Some(0)
                    && site.range.length.kind == "static"
                    && let (Some(index), Some(bytes)) = (site.index.value, site.range.length.value)
                {
                    result.reads.insert((index, bytes));
                }
            }
        }
        if effects.context_reads().iter().any(|read| read.source == ContextSource::Output && read.access == ContextAccess::TypeScript)
        {
            for access in accesses {
                let site = &access.provenance;
                if access.syscall == "LOAD_CELL_BY_FIELD"
                    && site.source.resolved_source == "Output"
                    && site.index.kind == "static"
                    && let Some(index) = site.index.value
                {
                    match access.operation.as_str() {
                        "cell-type-hash-read" if site.range.length.kind == "static" && site.range.length.value == Some(32) => {
                            result.type_hash_reads.insert(index);
                        }
                        "cell-type-script-args32-read" => {
                            result.type_args_reads.insert(index);
                        }
                        _ => {}
                    }
                }
            }
        }
        if artifact.script_role != ProtocolScriptRole::Type
            || artifact.entry.kind != ProtocolEntryKind::Action
            || effects.lifecycle_ops().len() != 1
            || !effects.lifecycle_ops().contains(&LifecycleOperation::Create)
        {
            return result;
        }
        let Some(action) = metadata.actions.iter().find(|a| a.name == artifact.entry.name) else {
            return result;
        };
        let [created] = action.create_set.as_slice() else {
            return result;
        };
        if let Some(bound) = &created.ckb_output_data
            && created.operation == "create"
            && bound.output_source == "Output"
            && bound.output_data_source == "outputs_data"
            && bound.relation == "same-index"
            && bound.output_index == bound.output_data_index
            && accesses.iter().any(|a| {
                a.operation == "create"
                    && a.binding == created.binding
                    && a.provenance.source.resolved_source == "Output"
                    && a.provenance.index.kind == "static"
                    && a.provenance.index.value == Some(bound.output_index as u64)
            })
        {
            result.created = Some((bound.output_index, created.ty.clone()));
        }
        result
    }
}

pub(super) fn check(
    bundle: &ResolvedProtocolBundle,
    projections: &BTreeMap<String, Projection>,
    reader: &ProtocolRoleBinding,
    cell: &ProtocolCellSlot,
    requirement: &Requirement,
) -> std::result::Result<(), (&'static str, &'static str)> {
    let Requirement::Produced { closed_role, producer_handle_hash, reader_handle_hash, index, data } = requirement else {
        return Err(("RC305", "unsupported producer requirement"));
    };
    let Some(closed) = bundle.closed_roles.iter().find(|c| c.role_id == *closed_role) else {
        return Err(("RC305", "no independently admitted typed producer"));
    };
    let provider = &closed.provider;
    let producer = &provider.deployment;
    if closed.source != (ProtocolClosedRoleSource::Cell { location: ProtocolCellLocation::Output, index: *index })
        || reader.location != ProtocolCellLocation::Output
        || reader.index != *index
        || reader.ownership != ProtocolRoleOwnership::SharedRead
        || provider.script_role != ProtocolScriptRole::Type
        || provider.artifact == reader.artifact
        || provider.exact_handle_hash != *producer_handle_hash
        || !closed
            .consumers
            .iter()
            .any(|c| c.artifact == reader.artifact && c.claim == reader.name && c.exact_handle_hash == *reader_handle_hash)
        || cell.r#type.as_ref() != Some(&producer.script)
        || !bundle.roles.iter().any(|r| {
            r.artifact == provider.artifact
                && r.name == provider.claim
                && r.location == ProtocolCellLocation::Output
                && r.index == *index
                && r.ownership == ProtocolRoleOwnership::Exclusive
        })
    {
        return Err(("RC208", "result requires the pinned producer and reader at one exact closed output"));
    }
    let tx = &bundle.transaction;
    let dep = &producer.code_cell_dep;
    if dep.dep_type != ProtocolDepType::Code || producer.script.hash_type == "type" {
        return Err(("RC305", "producer requires direct immutable code"));
    }
    if tx.inputs.iter().any(|c| c.r#type.as_ref() == Some(&producer.script))
        || tx.outputs.iter().filter(|c| c.r#type.as_ref() == Some(&producer.script)).count() != 1
        || tx.cell_deps.iter().filter(|d| d.out_point == dep.out_point).count() != 1
        || !tx.cell_deps.contains(dep)
        || !bundle.cell_deps.iter().any(|claim| claim.artifact == provider.artifact && claim.cell_dep == *dep)
    {
        return Err(("RC209", "producer requires a unique output-only group and a bound code dependency"));
    }
    let Some(actual) = &cell.data else {
        return Err(("RC305", "result bytes are unavailable"));
    };
    if actual != data {
        return Err(("RC210", "output data differs from the pinned result"));
    }
    let bytes = (actual.len() - 2) / 2;
    if bytes == 0 || !projections.get(&reader.artifact).is_some_and(|p| p.reads.contains(&(*index as u64, bytes as u64))) {
        return Err(("RC305", "reader lacks a static full-width output data read at the required coordinate"));
    }
    if !projections
        .get(&provider.artifact)
        .and_then(|p| p.created.as_ref())
        .is_some_and(|(i, ty)| *i == *index as usize && *ty == closed.schema_identity.type_name)
    {
        return Err(("RC305", "producer lacks a single create of the closed schema at the required coordinate"));
    }
    Ok(())
}
