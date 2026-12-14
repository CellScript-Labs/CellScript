//! Bounded, advisory checks on a concrete assignment of existing ProtocolBundle roles.
//! Only a fresh independent admission may supply facts to this analysis.
use super::*;
mod identity;
mod producer;
mod witness;
use cellscript_artifact_checker::effect_facts::{ContextSource, EffectFacts};
pub use identity::{DerivedTypeId, TypeIdObservation};
pub use producer::{ProducedObservation, ResultParticipant};
pub use witness::{WitnessExpectation, WitnessRead};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Requirement {
    Alias {
        other: ProtocolPhysicalRoleRef,
    },
    Separate {
        other: ProtocolPhysicalRoleRef,
    },
    Position {
        location: ProtocolCellLocation,
        index: u32,
    },
    /// An exclusive half-open interval of output capacity, in shannons.
    Capacity {
        start: u64,
        amount: u64,
    },
    /// A reader's byte predicate. Shared reads need no common schema.
    Data {
        offset: u32,
        bytes: String,
        exact_size: Option<u32>,
    },
    /// Independent byte constraints on an existing read-only witness claim.
    WitnessRead(WitnessRead),
    /// Exact typed result of a separately executing, single-output Type group.
    Produced {
        closed_role: String,
        producer_handle_hash: String,
        reader_handle_hash: String,
        index: u32,
        data: String,
    },
    /// A concrete output identifier, derived independently of any external code claims.
    DerivedTypeId(Box<DerivedTypeId>),
    /// A predicate for which this fragment has no decision procedure.
    Opaque {},
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleRule {
    pub role: ProtocolPhysicalRoleRef,
    pub requirement: Requirement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    Compatible,
    Conflict,
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct Analysis {
    pub schema: &'static str,
    pub verdict: Verdict,
    pub rules_hash: String,
    pub produced: BTreeMap<String, ProducedObservation>,
    pub derived_type_ids: BTreeMap<String, TypeIdObservation>,
    pub bundle: ProtocolBundleReport,
    pub conflicts: Vec<ProtocolBundleConflict>,
    pub unknown: Vec<ProtocolBundleConflict>,
}

impl Analysis {
    /// Require every requested predicate, including any unresolved roles.
    /// This authorizes neither signing nor execution.
    pub fn require_compatible(&self) -> Result<()> {
        if let Some(issue) = self.conflicts.first().or_else(|| self.unknown.first()) {
            return Err(CompileError::without_span(format!("{} {}: {}", issue.code, issue.key, issue.detail)));
        }
        Ok(())
    }
}

/// External groups can leave execution unknown while a concrete byte
/// relation is established. All other unresolved facts block the result.
pub(super) fn result_blocker<'a>(
    conflicts: &'a [ProtocolBundleConflict],
    unknown: &'a [ProtocolBundleConflict],
) -> Option<&'a ProtocolBundleConflict> {
    conflicts.first().or_else(|| unknown.iter().find(|issue| issue.code != "RC302"))
}

impl ProtocolBundleVerifier {
    pub fn analyze_roles_file(&mut self, manifest: &Path, rules_path: &Path) -> Result<Analysis> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct NamedRule {
            name: String,
            role: ProtocolPhysicalRoleRef,
            requirement: Requirement,
        }
        let bytes = read_bounded_file(rules_path, MAX_MANIFEST_BYTES, "role rules")?;
        let list: Vec<NamedRule> = serde_json::from_slice(&bytes)?;
        bounded_count("composition rules", list.len(), MAX_ROLE_BINDINGS)?;
        let mut rules = BTreeMap::new();
        for NamedRule { name, role, requirement } in list {
            if rules.insert(name, RoleRule { role, requirement }).is_some() {
                return Err(CompileError::without_span("duplicate composition rule name"));
            }
        }
        let (input, base) = read_protocol_bundle_input(manifest)?;
        self.analyze_roles(&input, base, &rules)
    }

    /// Check the assignment in the supplied skeleton. Rules are application
    /// requirements, never a source of inferred facts or execution evidence.
    pub fn analyze_roles(&mut self, input: &ProtocolBundleInput, base: &Path, rules: &BTreeMap<String, RoleRule>) -> Result<Analysis> {
        bounded_count("composition rules", rules.len(), MAX_ROLE_BINDINGS)?;
        let mut unknown = Vec::new();
        let mut projections = BTreeMap::new();
        let report = check_protocol_bundle_inner(input, base, Some(&mut self.checked), |artifacts, metadata| {
            let handles = direct_handles(artifacts, metadata)?;
            for artifact in artifacts {
                let Some((effects, accesses)) = selected_facts(artifact, &metadata[&artifact.id]) else {
                    unresolved(&mut unknown, artifact, "entry has no direct group effect projection");
                    continue;
                };
                projections.insert(
                    artifact.id.clone(),
                    producer::Projection::from_entry(artifact, &metadata[&artifact.id], effects, accesses),
                );
                if !effects.process_ops().is_empty()
                    || effects.context_reads().iter().any(|read| matches!(read.source, ContextSource::Parameter { .. }))
                    || accesses.iter().any(|read| matches!(read.provenance.index.kind.as_str(), "dynamic" | "bounded-scan"))
                {
                    unresolved(&mut unknown, artifact, "process or dynamic selector requires independent resolution");
                }
            }
            Ok(handles)
        })?;
        let mut conflicts = report.conflicts.clone();
        let bundle = &report.bundle;
        assess_groups(bundle, &mut conflicts, &mut unknown);
        let mut observations = assess_rules(bundle, rules, &projections, &mut conflicts, &mut unknown)?;
        if result_blocker(&conflicts, &unknown).is_some() {
            observations = Observations::default();
        }
        conflicts.sort();
        conflicts.dedup();
        unknown.sort();
        unknown.dedup();
        let verdict = if !conflicts.is_empty() {
            Verdict::Conflict
        } else if !unknown.is_empty() {
            Verdict::Unknown
        } else {
            Verdict::Compatible
        };
        Ok(Analysis {
            schema: "cellscript-role-analysis-v3",
            produced: observations.produced,
            derived_type_ids: observations.derived_type_ids,
            verdict,
            rules_hash: protocol_json_commitment(rules)?,
            bundle: report,
            conflicts,
            unknown,
        })
    }
}

fn selected_facts<'a>(
    artifact: &ProtocolArtifactIdentity,
    metadata: &'a CompileMetadata,
) -> Option<(&'a EffectFacts, &'a [crate::CkbRuntimeAccessMetadata])> {
    match artifact.entry.kind {
        ProtocolEntryKind::Action => {
            metadata.actions.iter().find(|a| a.name == artifact.entry.name).map(|a| (&a.effects, a.ckb_runtime_accesses.as_slice()))
        }
        ProtocolEntryKind::Lock => {
            metadata.locks.iter().find(|a| a.name == artifact.entry.name).map(|a| (&a.effects, a.ckb_runtime_accesses.as_slice()))
        }
        ProtocolEntryKind::Function => None,
    }
}

fn unresolved(issues: &mut Vec<ProtocolBundleConflict>, artifact: &ProtocolArtifactIdentity, reason: &str) {
    push_conflict(issues, "RC301", "unresolved", format!("artifact:{}", artifact.id), vec![artifact.id.clone()], reason);
}

fn assess_groups(
    bundle: &ResolvedProtocolBundle,
    conflicts: &mut Vec<ProtocolBundleConflict>,
    unknown: &mut Vec<ProtocolBundleConflict>,
) {
    let tx = &bundle.transaction;
    let mut groups = BTreeMap::new();
    let mut previous = BTreeMap::new();
    for (index, cell) in tx.inputs.iter().enumerate() {
        if let Some(point) = &cell.out_point {
            if let Some(first) = previous.insert(point, index) {
                push_conflict(
                    conflicts,
                    "RC211",
                    "out-point",
                    format!("input[{index}]"),
                    Vec::new(),
                    format!("same previous output as input[{first}]"),
                );
            }
        } else {
            push_conflict(
                unknown,
                "RC306",
                "out-point",
                format!("input[{index}]"),
                Vec::new(),
                "input has no concrete previous output",
            );
        }
        groups.entry((ProtocolScriptRole::Lock, &cell.lock)).or_insert_with(|| format!("input[{index}].lock"));
    }
    for (source, cells) in [("input", &tx.inputs), ("output", &tx.outputs)] {
        for (index, cell) in cells.iter().enumerate() {
            if let Some(script) = &cell.r#type {
                groups.entry((ProtocolScriptRole::Type, script)).or_insert_with(|| format!("{source}[{index}].type"));
            }
        }
    }
    for artifact in &bundle.artifacts {
        if artifact.script_role == ProtocolScriptRole::SpawnedVerifier {
            unresolved(unknown, artifact, "child execution is outside direct group analysis");
            continue;
        }
        let dep = &artifact.deployment.code_cell_dep;
        if tx.cell_deps.iter().filter(|actual| actual.out_point == dep.out_point).count() != 1 || !tx.cell_deps.contains(dep) {
            push_conflict(
                conflicts,
                "RC207",
                "deployment",
                format!("artifact:{}", artifact.id),
                vec![artifact.id.clone()],
                "the exact deployment CellDep must occur once",
            );
        }
        if groups.remove(&(artifact.script_role, &artifact.deployment.script)).is_none() {
            push_conflict(
                conflicts,
                "RC201",
                "group",
                format!("artifact:{}", artifact.id),
                vec![artifact.id.clone()],
                "missing or multiply attributed executing Script group",
            );
        }
    }
    for key in groups.into_values() {
        push_conflict(unknown, "RC302", "opaque-group", key, Vec::new(), "group is outside independent artifact admission");
    }
}

// Both operands have already passed canonical hex validation.
fn matches_bytes(data: &str, offset: u32, bytes: &str, exact_size: Option<u32>) -> bool {
    let raw = &data[2..];
    exact_size.is_none_or(|size| size as usize == raw.len() / 2)
        && (offset as usize).checked_mul(2).and_then(|index| raw.get(index..)).is_some_and(|rest| rest.starts_with(&bytes[2..]))
}

#[derive(Default)]
struct Observations {
    produced: BTreeMap<String, ProducedObservation>,
    derived_type_ids: BTreeMap<String, TypeIdObservation>,
}

fn assess_rules(
    bundle: &ResolvedProtocolBundle,
    rules: &BTreeMap<String, RoleRule>,
    projections: &BTreeMap<String, producer::Projection>,
    conflicts: &mut Vec<ProtocolBundleConflict>,
    unknown: &mut Vec<ProtocolBundleConflict>,
) -> Result<Observations> {
    let mut observed = Observations::default();
    let witnesses: BTreeMap<_, _> = bundle.witnesses.iter().map(|w| ((w.artifact.as_str(), w.name.as_str()), w)).collect();
    let roles: BTreeMap<_, _> = bundle.roles.iter().map(|r| ((r.artifact.as_str(), r.name.as_str()), r)).collect();
    let lookup = |role: &ProtocolPhysicalRoleRef| {
        roles
            .get(&(role.artifact.as_str(), role.claim.as_str()))
            .copied()
            .ok_or_else(|| CompileError::without_span(format!("unknown Cell role '{}:{}'", role.artifact, role.claim)))
    };
    let mut credits = BTreeMap::<u32, Vec<(u64, u64, &str, &str)>>::new();
    let mut pending = witness::PendingReads::default();
    for (name, rule) in rules {
        validate_name(name, "composition rule")?;
        if let Requirement::WitnessRead(read) = &rule.requirement {
            let key = (rule.role.artifact.as_str(), rule.role.claim.as_str());
            let claim = witnesses
                .get(&key)
                .ok_or_else(|| CompileError::without_span(format!("unknown witness role '{}:{}'", key.0, key.1)))?;
            read.assess(name, claim, &bundle.transaction.witnesses, conflicts, unknown, &mut pending)?;
            continue;
        }
        let role = lookup(&rule.role)?;
        let slot = (role.location, role.index);
        let key = format!("{name}:{}:{}@{:?}[{}]", role.artifact, role.name, role.location, role.index);
        let owner = vec![role.artifact.clone()];
        let cells = match role.location {
            ProtocolCellLocation::Input => &bundle.transaction.inputs,
            ProtocolCellLocation::Output => &bundle.transaction.outputs,
        };
        // PB211 already records an invalid coordinate.
        let Some(cell) = cells.get(role.index as usize) else { continue };
        match &rule.requirement {
            Requirement::Alias { other } | Requirement::Separate { other } => {
                let rhs = lookup(other)?;
                let same = slot == (rhs.location, rhs.index);
                if same != matches!(rule.requirement, Requirement::Alias { .. }) {
                    push_conflict(
                        conflicts,
                        "RC202",
                        "relation",
                        key,
                        claim_artifacts([role.artifact.as_str(), rhs.artifact.as_str()].into_iter()),
                        format!("required relation fails against {}:{} at {:?}[{}]", rhs.artifact, rhs.name, rhs.location, rhs.index),
                    );
                }
            }
            Requirement::Position { location, index } if slot != (*location, *index) => {
                push_conflict(conflicts, "RC203", "position", key, owner, format!("required {location:?}[{index}]"));
            }
            Requirement::Position { .. } => {}
            Requirement::Produced { producer_handle_hash, reader_handle_hash, data, closed_role, .. } => {
                validate_name(closed_role, "closed role")?;
                canonical_raw_hash32(producer_handle_hash, "producer handle hash")?;
                canonical_raw_hash32(reader_handle_hash, "reader handle hash")?;
                canonical_hex_bytes(data, "produced Cell data")?;
                match producer::check(bundle, projections, role, cell, &rule.requirement) {
                    Ok(observation) => {
                        observed.produced.insert(name.clone(), observation);
                    }
                    Err((code, detail)) => {
                        let destination = if code == "RC305" { &mut *unknown } else { &mut *conflicts };
                        push_conflict(destination, code, "output-result", key, owner, detail);
                    }
                }
            }
            Requirement::DerivedTypeId(request) => {
                request.validate()?;
                match request.check(bundle, projections, role, cell) {
                    Ok(observation) => {
                        observed.derived_type_ids.insert(name.clone(), observation);
                    }
                    Err((code, detail)) => {
                        let destination = if code == "RC305" { &mut *unknown } else { &mut *conflicts };
                        push_conflict(destination, code, "type-id", key, owner, detail);
                    }
                }
            }
            Requirement::Capacity { start, amount } => {
                if let Some(end) = start
                    .checked_add(*amount)
                    .filter(|end| *amount > 0 && role.location == ProtocolCellLocation::Output && *end <= cell.capacity)
                {
                    credits.entry(role.index).or_default().push((*start, end, name, &role.artifact));
                } else {
                    push_conflict(
                        conflicts,
                        "RC204",
                        "allocation",
                        key,
                        owner,
                        "capacity credit requires a positive, bounded output interval",
                    );
                }
            }
            Requirement::Data { offset, bytes, exact_size } => {
                canonical_hex_bytes(bytes, "required Cell data")?;
                let Some(data) = &cell.data else {
                    push_conflict(unknown, "RC303", "data", key, owner, "Cell data is unavailable");
                    continue;
                };
                if !matches_bytes(data, *offset, bytes, *exact_size) {
                    push_conflict(
                        conflicts,
                        "RC205",
                        "data",
                        key,
                        owner,
                        format!("byte predicate failed at offset {offset} for {} bytes of Cell data", data.len() / 2 - 1),
                    );
                }
            }
            Requirement::WitnessRead(_) => unreachable!("witness rules are dispatched before Cell lookup"),
            Requirement::Opaque {} => {
                push_conflict(unknown, "RC304", "predicate", key, owner, "application predicate is outside the supported fragment")
            }
        }
    }
    pending.check(conflicts);
    for (index, mut ranges) in credits {
        ranges.sort_unstable();
        for pair in ranges.windows(2) {
            let (a, b, first, lhs) = pair[0];
            let (c, d, second, rhs) = pair[1];
            if c < b {
                push_conflict(
                    conflicts,
                    "RC206",
                    "allocation",
                    format!("output[{index}].capacity"),
                    claim_artifacts([lhs, rhs].into_iter()),
                    format!("{first} [{a},{b}) overlaps {second} [{c},{d})"),
                );
            }
        }
    }
    Ok(observed)
}
