//! Physical result checks. A static read site is a possible read, never
//! evidence of execution or of a particular control-flow path.
use super::*;
use cellscript_artifact_checker::effect_facts::{ContextAccess, LifecycleOperation};

/// A reference into one independently admitted entry and the concrete
/// transaction. Accesses are zero-based in that entry's ckb_runtime_accesses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResultParticipant {
    pub role: ProtocolPhysicalRoleRef,
    pub exact_handle_hash: String,
    pub script_hash: String,
    pub cell_dep_index: u32,
    pub access_index: usize,
}

/// One full output and the specific reader that requested it. Data is
/// committed once here and remains available in the accompanying bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProducedObservation {
    pub closed_role: String,
    pub schema_identity: ProtocolRoleSchemaIdentity,
    pub index: u32,
    pub data_bytes: usize,
    pub data_hash: String,
    pub producer: ResultParticipant,
    pub reader: ResultParticipant,
}

#[derive(Default)]
pub(super) struct Projection {
    created: Option<(usize, String, usize)>,
    reads: BTreeMap<(u64, u64), usize>,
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
            for (ordinal, read) in accesses.iter().enumerate() {
                let site = &read.provenance;
                if read.syscall == "LOAD_CELL_DATA"
                    && site.source.resolved_source == "Output"
                    && site.index.kind == "static"
                    && site.range.offset.kind == "static"
                    && site.range.offset.value == Some(0)
                    && site.range.length.kind == "static"
                    && let (Some(index), Some(bytes)) = (site.index.value, site.range.length.value)
                {
                    result.reads.entry((index, bytes)).or_insert(ordinal);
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
            && let Some(ordinal) = accesses.iter().position(|a| {
                a.operation == "create"
                    && a.binding == created.binding
                    && a.provenance.source.resolved_source == "Output"
                    && a.provenance.index.kind == "static"
                    && a.provenance.index.value == Some(bound.output_index as u64)
            })
        {
            result.created = Some((bound.output_index, created.ty.clone(), ordinal));
        }
        result
    }
}

type Decision<T> = std::result::Result<T, (&'static str, &'static str)>;

fn participant(
    bundle: &ResolvedProtocolBundle,
    party: &ProtocolClosedRoleParticipant,
    access_index: usize,
) -> Decision<ResultParticipant> {
    let dep = &party.deployment.code_cell_dep;
    let claim = bundle
        .cell_deps
        .iter()
        .find(|claim| {
            claim.artifact == party.artifact
                && claim.cell_dep == *dep
                && bundle.transaction.cell_deps.get(claim.index as usize) == Some(dep)
        })
        .ok_or(("RC209", "result participant requires its exact bound code dependency"))?;
    let script_hash = crate::script_handle::ckb_script_identity_hash(&party.deployment.script)
        .map_err(|_| ("RC305", "unsupported result participant Script"))?;
    Ok(ResultParticipant {
        role: ProtocolPhysicalRoleRef { artifact: party.artifact.clone(), claim: party.claim.clone() },
        exact_handle_hash: party.exact_handle_hash.clone(),
        script_hash,
        cell_dep_index: claim.index,
        access_index,
    })
}

pub(super) fn check(
    bundle: &ResolvedProtocolBundle,
    projections: &BTreeMap<String, Projection>,
    reader: &ProtocolRoleBinding,
    cell: &ProtocolCellSlot,
    requirement: &Requirement,
) -> Decision<ProducedObservation> {
    let Requirement::Produced { closed_role, producer_handle_hash, reader_handle_hash, index, data } = requirement else {
        return Err(("RC305", "unsupported producer requirement"));
    };
    let Some(closed) = bundle.closed_roles.iter().find(|c| c.role_id == *closed_role) else {
        return Err(("RC305", "no independently admitted typed producer"));
    };
    let provider = &closed.provider;
    let producer = &provider.deployment;
    let Some(consumer) = closed
        .consumers
        .iter()
        .find(|c| c.artifact == reader.artifact && c.claim == reader.name && c.exact_handle_hash == *reader_handle_hash)
    else {
        return Err(("RC208", "result requires the exact closed reader and claim"));
    };
    if closed.source != (ProtocolClosedRoleSource::Cell { location: ProtocolCellLocation::Output, index: *index })
        || reader.location != ProtocolCellLocation::Output
        || reader.index != *index
        || reader.ownership != ProtocolRoleOwnership::SharedRead
        || provider.script_role != ProtocolScriptRole::Type
        || provider.artifact == reader.artifact
        || provider.exact_handle_hash != *producer_handle_hash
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
    let Some(&read) =
        projections.get(&reader.artifact).and_then(|p| p.reads.get(&(*index as u64, bytes as u64))).filter(|_| bytes > 0)
    else {
        return Err(("RC305", "reader lacks a static full-width output data read at the required coordinate"));
    };
    let Some((_, _, create)) = projections
        .get(&provider.artifact)
        .and_then(|p| p.created.as_ref())
        .filter(|(i, ty, _)| *i == *index as usize && *ty == closed.schema_identity.type_name)
    else {
        return Err(("RC305", "producer lacks a single create of the closed schema at the required coordinate"));
    };
    let payload = hex::decode(&actual[2..]).map_err(|_| ("RC305", "invalid output data"))?;
    Ok(ProducedObservation {
        closed_role: closed.role_id.clone(),
        schema_identity: closed.schema_identity.clone(),
        index: *index,
        data_bytes: bytes,
        data_hash: format!("0x{}", hex_encode(&ckb_blake2b256(&payload))),
        producer: participant(bundle, provider, *create)?,
        reader: participant(bundle, consumer, read)?,
    })
}
