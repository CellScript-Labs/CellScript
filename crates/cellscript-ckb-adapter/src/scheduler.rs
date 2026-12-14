//! Resolve checked action templates against actual CKB transactions.
//!
//! The caller authenticates the plan, its selected entries and the transaction
//! against the deployed scripts. Each identity lookup must cover all logical
//! identities of that Cell under the same policy on both sides of a comparison.
//! Scheduling evidence never authorizes spending.
use cellscript_artifact_checker::effect_facts::{ContextSource, EffectFacts, LifecycleOperation};
use ckb_types::{
    core::{DepType, TransactionView},
    packed::OutPoint,
    prelude::*,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogicalIdentity {
    pub namespace: [u8; 32],
    pub id: Vec<u8>,
}

/// An explicit OutPoint-only decision is appropriate for Cells without
/// application-level aliases. Return None for missing evidence.
pub enum IdentityEvidence {
    OutPointOnly,
    Logical(Vec<LogicalIdentity>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    SerialRequired,
    Conflict,
    Disjoint,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Cell([u8; 36]),
    Logical(LogicalIdentity),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Mode {
    Read,
    Write,
}

#[derive(Default)]
struct AccessSet(BTreeMap<Key, Mode>);

impl AccessSet {
    fn insert(&mut self, key: Key, mode: Mode) {
        self.0.entry(key).and_modify(|current| *current = mode.max(*current)).or_insert(mode);
    }

    fn add_cell(&mut self, point: OutPoint, mode: Mode, lookup: &mut impl FnMut(&OutPoint) -> Option<IdentityEvidence>) -> Option<()> {
        if point.is_null() {
            return None;
        }
        self.insert(Key::Cell(point.as_slice().try_into().ok()?), mode);
        if let IdentityEvidence::Logical(keys) = lookup(&point)? {
            if keys.is_empty() {
                return None;
            }
            for key in keys {
                if key.namespace == [0; 32] || key.id.is_empty() {
                    return None;
                }
                self.insert(Key::Logical(key), mode);
            }
        }
        Some(())
    }
}

/// A sealed result for the transaction whose raw hash is returned by tx_hash.
pub struct Schedule {
    hash: [u8; 32],
    accesses: Option<AccessSet>,
}

impl Schedule {
    pub fn tx_hash(&self) -> [u8; 32] {
        self.hash
    }

    pub fn compare(&self, other: &Self) -> Decision {
        let (Some(left), Some(right)) = (&self.accesses, &other.accesses) else {
            return Decision::SerialRequired;
        };
        if self.hash == other.hash
            || left.0.iter().any(|(key, mode)| right.0.get(key).is_some_and(|other| *mode == Mode::Write || *other == Mode::Write))
        {
            Decision::Conflict
        } else {
            Decision::Disjoint
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Access {
    operation: String,
    syscall: String,
    source: String,
    binding: String,
    provenance: Provenance,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Provenance {
    contract: String,
    source: Source,
    index: Selector,
    range: CellRange,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    resolved_source: String,
    origin: String,
}

// Only implicit, whole-Cell roles are resolved here. The compiler emits
// explicit inapplicable scalars for both endpoints of a whole-Cell read.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CellRange {
    kind: String,
    offset: Endpoint,
    length: Endpoint,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    kind: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selector {
    kind: String,
    value: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Template {
    action: String,
    admission: String,
    effects: EffectFacts,
    accesses: Vec<Access>,
    scheduler_witness_abi: String,
    #[serde(rename = "estimated_cycles")]
    _estimated_cycles: u64,
}

impl Template {
    fn select(plan: &Value, name: &str) -> Option<Self> {
        let rows = plan.get("actions")?.as_array()?;
        if plan.get("policy")? != "cellscript-scheduler-plan-v2"
            || plan.get("target_profile")? != "ckb"
            || plan.get("status")? != "ok"
            || !plan.get("conflicts")?.is_null()
            || plan.get("action_count")?.as_u64()? != rows.len() as u64
        {
            return None;
        }
        // The producer lists barriers in action order. Check the complete
        // summary without applying an unselected action's barrier to this one.
        let mut barriers = plan.get("serial_required_actions")?.as_array()?.iter();
        let mut selected = None;
        for row in rows {
            let action = row.get("action")?.as_str()?;
            match row.get("admission")?.as_str()? {
                "serial-required" if barriers.next()? == action => {}
                "resolution-required" => {}
                _ => return None,
            }
            if action == name && selected.replace(row).is_some() {
                return None;
            }
        }
        if barriers.next().is_some() {
            return None;
        }
        Self::deserialize(selected?).ok()
    }

    fn matches(&self, tx: &TransactionView) -> bool {
        use LifecycleOperation as L;
        if self.action.is_empty()
            || self.admission != "resolution-required"
            || self.scheduler_witness_abi != "cellscript-scheduler-facts-molecule-v3"
            || !self.effects.process_ops().is_empty()
        {
            return false;
        }
        let mut input = false;
        let mut output = false;
        let mut dep = false;
        for row in &self.accesses {
            let p = &row.provenance;
            if row.syscall != "LOAD_CELL"
                || row.binding.trim().is_empty()
                || p.contract != "cellscript-ckb-runtime-access-provenance-v2"
                || p.source.resolved_source != row.source
                || p.source.origin != "implicit-lowering"
                || p.index.kind != "static"
                || p.range.kind != "whole-value"
                || p.range.offset.kind != "not-applicable"
                || p.range.length.kind != "not-applicable"
            {
                return false;
            }
            let count = match (row.source.as_str(), row.operation.as_str()) {
                ("Input", "input" | "consume" | "claim" | "destroy" | "transfer" | "settle" | "mutate-input") => {
                    input = true;
                    tx.inputs().len()
                }
                ("Output", "output" | "create" | "create_unique" | "replace_unique" | "mutate-output") => {
                    output = true;
                    tx.outputs().len()
                }
                ("CellDep", "read_ref") => {
                    dep = true;
                    tx.cell_deps().len()
                }
                _ => return false,
            };
            if p.index.value as usize >= count {
                return false;
            }
        }
        self.effects.lifecycle_ops().iter().all(|op| match op {
            L::Consume | L::Destroy => input,
            L::Create => output,
            L::Replace | L::Transfer | L::Claim | L::Settle => input && output,
        }) && self.effects.context_reads().iter().all(|read| match read.source {
            ContextSource::Input => input,
            ContextSource::Output => output,
            ContextSource::CellDep => dep,
            ContextSource::CurrentScript | ContextSource::Transaction | ContextSource::Witness | ContextSource::HeaderDep => true,
            _ => false,
        })
    }
}

/// Supply every executing action as a (checked scheduler-plan, action name)
/// pair. Missing bindings, unsupported selectors and unexpanded dep groups
/// require serial execution. Estimates never grant admission.
pub fn resolve(
    tx: &TransactionView,
    actions: &[(&Value, &str)],
    mut lookup: impl FnMut(&OutPoint) -> Option<IdentityEvidence>,
) -> Schedule {
    let accesses = resolve_all(tx, actions, &mut lookup);
    Schedule { hash: tx.hash().unpack(), accesses }
}

fn resolve_all(
    tx: &TransactionView,
    actions: &[(&Value, &str)],
    lookup: &mut impl FnMut(&OutPoint) -> Option<IdentityEvidence>,
) -> Option<AccessSet> {
    if actions.is_empty() || tx.inputs().is_empty() || tx.outputs().len() != tx.outputs_data().len() {
        return None;
    }
    for (plan, name) in actions {
        if !Template::select(plan, name)?.matches(tx) {
            return None;
        }
    }
    // Cover the whole transaction, including funding inputs, change outputs
    // and code dependencies absent from an individual action's template.
    let mut set = AccessSet::default();
    for point in tx.input_pts_iter().chain(tx.output_pts_iter()) {
        set.add_cell(point, Mode::Write, lookup)?;
    }
    for dep in tx.cell_deps_iter() {
        if dep.dep_type() != DepType::Code.into() {
            return None;
        }
        set.add_cell(dep.out_point(), Mode::Read, lookup)?;
    }
    Some(set)
}
