//! Plan named business Actions before materializing their physical transaction.

use super::{ProtocolCellLocation, ProtocolEntryIdentity, ProtocolScriptIdentity, ProtocolScriptRole, ResolvedProtocolBundle};
use crate::error::{CompileError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod allocation;
mod results;
pub use allocation::{RecipeUnitAllocation, RecipeUnitAllocationOutcome, RecipeUnitRequest};
pub use results::{RecipeResultContract, RecipeResultRequirement, RecipeTypedResult};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeRole {
    pub action: String,
    pub port: String,
}

impl RecipeRole {
    pub fn new(action: impl Into<String>, port: impl Into<String>) -> Self {
        Self { action: action.into(), port: port.into() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeEntry {
    pub location: ProtocolCellLocation,
    pub port: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_action: Option<String>,
    pub entry: ProtocolEntryIdentity,
    pub script_role: ProtocolScriptRole,
    pub script: ProtocolScriptIdentity,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeAction {
    #[serde(default)]
    pub children: Vec<String>,
    #[serde(default)]
    pub inputs: Vec<String>,
    #[serde(default)]
    pub outputs: Vec<String>,
    /// Intermediate business results that do not occupy a transaction Cell.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<String>,
    #[serde(default)]
    pub requires: Vec<RecipeRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<RecipeEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub roots: Vec<String>,
    pub actions: BTreeMap<String, RecipeAction>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub typed_results: BTreeMap<String, RecipeTypedResult>,
}

#[derive(Debug, Serialize)]
pub struct RecipePlan {
    inputs: Vec<RecipeRole>,
    outputs: Vec<RecipeRole>,
    execution_order: Vec<String>,
    entries: BTreeMap<String, RecipeEntry>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    typed_results: BTreeMap<String, RecipeTypedResult>,
}

impl Recipe {
    pub fn plan(&self) -> Result<RecipePlan> {
        if self.roots.is_empty() {
            return Err(CompileError::without_span("Recipe needs a root Action"));
        }
        let mut plan = RecipePlan {
            inputs: Vec::new(),
            outputs: Vec::new(),
            execution_order: Vec::new(),
            entries: BTreeMap::new(),
            typed_results: self.typed_results.clone(),
        };
        let mut visited = BTreeSet::new();
        let mut pending: Vec<_> = self.roots.iter().rev().collect();
        let mut dependencies = BTreeMap::new();
        while let Some(name) = pending.pop() {
            if name.is_empty() || !visited.insert(name) {
                return Err(CompileError::without_span(format!("Recipe Action '{name}' is empty or placed more than once")));
            }
            let action =
                self.actions.get(name).ok_or_else(|| CompileError::without_span(format!("Recipe requires Action '{name}'")))?;
            for (slots, names) in [(&mut plan.inputs, &action.inputs), (&mut plan.outputs, &action.outputs)] {
                let mut ports = BTreeSet::new();
                for port in names {
                    if port.is_empty() || !ports.insert(port) {
                        return Err(CompileError::without_span(format!("Recipe Action '{name}' repeats or omits a port name")));
                    }
                    slots.push(RecipeRole::new(name, port));
                }
            }
            let mut results: BTreeSet<_> = action.outputs.iter().collect();
            if action.results.iter().any(|result| result.is_empty() || !results.insert(result)) {
                return Err(CompileError::without_span(format!("Recipe Action '{name}' repeats or omits a result name")));
            }
            if let Some(entry) = &action.entry {
                plan.entries.insert(name.clone(), entry.clone());
            }
            pending.extend(action.children.iter().rev());
            let dependencies_for_action: BTreeSet<_> =
                action.children.iter().chain(action.requires.iter().map(|result| &result.action)).collect();
            dependencies.insert(name, dependencies_for_action);
        }
        if visited.len() != self.actions.len() {
            return Err(CompileError::without_span("Recipe contains Actions outside its roots"));
        }
        for (name, entry) in &plan.entries {
            plan.entry_index(name, entry)?;
        }
        for (consumer, action) in &self.actions {
            for result in &action.requires {
                if self
                    .actions
                    .get(&result.action)
                    .is_none_or(|producer| !producer.outputs.contains(&result.port) && !producer.results.contains(&result.port))
                {
                    return Err(CompileError::without_span(format!(
                        "Recipe Action '{consumer}' requires missing result '{}.{}'",
                        result.action, result.port
                    )));
                }
            }
        }
        for (name, result) in &self.typed_results {
            plan.output_index(&result.output.action, &result.output.port)?;
            if name.is_empty() || result.consumers.is_empty() || !plan.entries.contains_key(&result.output.action) {
                return Err(CompileError::without_span(format!(
                    "Recipe typed result '{name}' needs a name, producer entry and consumers"
                )));
            }
            let mut consumers = BTreeSet::new();
            for consumer in &result.consumers {
                if !plan.entries.contains_key(consumer) || !consumers.insert(consumer) {
                    return Err(CompileError::without_span(format!(
                        "Recipe typed result '{name}' has a missing or repeated consumer entry '{consumer}'"
                    )));
                }
                dependencies.get_mut(consumer).expect("declared Recipe consumer").insert(&result.output.action);
            }
        }
        // The hierarchy determines physical layout. Required results determine
        // a separate evaluation order where producers precede consumers.
        let mut remaining: BTreeMap<_, _> = dependencies.iter().map(|(name, deps)| (*name, deps.len())).collect();
        let mut consumers = BTreeMap::<_, Vec<_>>::new();
        for (consumer, producers) in dependencies {
            for producer in producers {
                consumers.entry(producer).or_default().push(consumer);
            }
        }
        let mut ready: BTreeSet<_> = remaining.iter().filter_map(|(name, &count)| (count == 0).then_some(*name)).collect();
        while let Some(producer) = ready.pop_first() {
            plan.execution_order.push(producer.clone());
            for consumer in consumers.remove(producer).into_iter().flatten() {
                let count = remaining.get_mut(consumer).expect("declared Recipe consumer");
                *count -= 1;
                if *count == 0 {
                    ready.insert(consumer);
                }
            }
        }
        if plan.execution_order.len() != self.actions.len() {
            return Err(CompileError::without_span("Recipe result dependencies contain a cycle"));
        }
        Ok(plan)
    }
}

impl RecipePlan {
    pub fn execution_order(&self) -> &[String] {
        &self.execution_order
    }

    fn index(&self, location: ProtocolCellLocation, action: &str, port: &str) -> Result<usize> {
        let slots = match location {
            ProtocolCellLocation::Input => &self.inputs,
            ProtocolCellLocation::Output => &self.outputs,
        };
        slots
            .iter()
            .position(|role| role.action == action && role.port == port)
            .ok_or_else(|| CompileError::without_span(format!("Recipe has no {location:?} slot for '{action}.{port}'")))
    }

    pub fn input_index(&self, action: &str, port: &str) -> Result<usize> {
        self.index(ProtocolCellLocation::Input, action, port)
    }

    pub fn output_index(&self, action: &str, port: &str) -> Result<usize> {
        self.index(ProtocolCellLocation::Output, action, port)
    }

    fn entry_index(&self, name: &str, entry: &RecipeEntry) -> Result<usize> {
        self.index(entry.location, entry.slot_action.as_deref().unwrap_or(name), &entry.port)
    }

    pub fn bind_inputs<T>(&self, values: BTreeMap<RecipeRole, T>) -> Result<Vec<T>> {
        bind(&self.inputs, values)
    }

    pub fn bind_outputs<T>(&self, values: BTreeMap<RecipeRole, T>) -> Result<Vec<T>> {
        bind(&self.outputs, values)
    }

    /// Check the business Action projections against the roles of the admitted
    /// bundle. The ordinary bundle and node checks still own Script admission.
    pub fn check_bundle(&self, bundle: &ResolvedProtocolBundle) -> Result<()> {
        self.check_typed_results(bundle, &self.checked_entries(bundle)?)
    }

    /// Check the named Cells and declared output claims of a source-compiled
    /// bundle. Independently checked closed roles use `check_bundle`.
    pub fn check_compiled_projection(&self, bundle: &ResolvedProtocolBundle) -> Result<()> {
        let entries = self.checked_entries(bundle)?;
        self.check_typed_result_claims(&entries, bundle)
    }

    fn checked_entries<'a>(&'a self, bundle: &'a ResolvedProtocolBundle) -> Result<BTreeMap<&'a str, &'a str>> {
        if self.inputs.len() != bundle.transaction.inputs.len() || self.outputs.len() != bundle.transaction.outputs.len() {
            return Err(CompileError::without_span("Recipe Cell layout differs from the checked ProtocolBundle"));
        }
        let mut entries = BTreeMap::new();
        for (name, entry) in &self.entries {
            let index = self.entry_index(name, entry)?;
            let slot = match entry.location {
                ProtocolCellLocation::Input => &bundle.transaction.inputs[index],
                ProtocolCellLocation::Output => &bundle.transaction.outputs[index],
            };
            let script = match (entry.script_role, entry.location) {
                (ProtocolScriptRole::Lock, ProtocolCellLocation::Input) => Some(&slot.lock),
                (ProtocolScriptRole::Type, _) => slot.r#type.as_ref(),
                _ => None,
            };
            let mut matched = bundle.artifacts.iter().filter(|artifact| {
                script == Some(&entry.script)
                    && artifact.entry == entry.entry
                    && artifact.script_role == entry.script_role
                    && artifact.deployment.script == entry.script
                    && bundle
                        .roles
                        .iter()
                        .any(|role| role.artifact == artifact.id && role.location == entry.location && role.index as usize == index)
            });
            let Some(artifact) = matched.next() else {
                return Err(CompileError::without_span(format!(
                    "Recipe Action '{name}' has no matching checked entry at '{}'",
                    entry.port
                )));
            };
            if matched.next().is_some() {
                return Err(CompileError::without_span(format!(
                    "Recipe Action '{name}' matches multiple checked entries at '{}'",
                    entry.port
                )));
            }
            entries.insert(name.as_str(), artifact.id.as_str());
        }
        Ok(entries)
    }
}

fn bind<T>(slots: &[RecipeRole], mut values: BTreeMap<RecipeRole, T>) -> Result<Vec<T>> {
    let materialized = slots
        .iter()
        .map(|role| {
            values
                .remove(role)
                .ok_or_else(|| CompileError::without_span(format!("Recipe slot '{}.{}' is unbound", role.action, role.port)))
        })
        .collect::<Result<Vec<_>>>()?;
    if let Some(role) = values.keys().next() {
        return Err(CompileError::without_span(format!("Recipe has no slot for '{}.{}'", role.action, role.port)));
    }
    Ok(materialized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe() -> Recipe {
        Recipe {
            roots: vec!["batch".into()],
            actions: BTreeMap::from([
                ("batch".into(), RecipeAction { children: vec!["payout".into(), "swap".into()], ..Default::default() }),
                (
                    "payout".into(),
                    RecipeAction {
                        outputs: vec!["wallet".into()],
                        requires: vec![RecipeRole::new("swap", "reserve")],
                        ..Default::default()
                    },
                ),
                (
                    "swap".into(),
                    RecipeAction { inputs: vec!["reserve".into()], outputs: vec!["reserve".into()], ..Default::default() },
                ),
            ]),
            typed_results: BTreeMap::new(),
        }
    }

    #[test]
    fn separates_required_result_order_from_cell_positions() {
        let plan = recipe().plan().unwrap();
        assert_eq!(plan.execution_order, ["swap", "payout", "batch"]);
        assert_eq!(plan.output_index("payout", "wallet").unwrap(), 0);
        assert_eq!(
            plan.bind_outputs(BTreeMap::from([(RecipeRole::new("swap", "reserve"), 10), (RecipeRole::new("payout", "wallet"), 20)]))
                .unwrap(),
            [20, 10]
        );
        assert!(plan.bind_inputs(BTreeMap::<_, ()>::new()).is_err());
    }

    #[test]
    fn intermediate_results_order_actions_without_adding_cells() {
        let mut definition = recipe();
        let swap = definition.actions.get_mut("swap").unwrap();
        swap.outputs.clear();
        swap.results.push("reserve".into());
        let plan = definition.plan().unwrap();
        assert_eq!(plan.execution_order(), ["swap", "payout", "batch"]);
        assert_eq!(plan.output_index("payout", "wallet").unwrap(), 0);
        assert!(plan.output_index("swap", "reserve").is_err());
        definition.actions.get_mut("swap").unwrap().outputs.push("reserve".into());
        assert!(definition.plan().is_err());
    }

    #[test]
    fn resolves_known_partitions_and_preserves_opaque_quantities() {
        let plan = recipe().plan().unwrap();
        let mut requests = [
            RecipeUnitRequest { output: RecipeRole::new("swap", "reserve"), exact_start: None, units: Some(4) },
            RecipeUnitRequest { output: RecipeRole::new("payout", "wallet"), exact_start: None, units: Some(6) },
        ];
        let RecipeUnitAllocationOutcome::Compatible { allocations } = plan.partition_units(10, 12, &requests).unwrap() else {
            panic!("known quantities must resolve");
        };
        assert_eq!(allocations.iter().map(|span| (span.index, span.start, span.end)).collect::<Vec<_>>(), [(1, 0, 4), (0, 4, 10)]);
        requests[0].units = None;
        let RecipeUnitAllocationOutcome::Unknown { outputs } = plan.partition_units(10, 12, &requests).unwrap() else {
            panic!("opaque quantity must be reported");
        };
        assert_eq!(outputs, [requests[0].output.clone()]);
        requests[1].exact_start = Some(0);
        assert!(plan.partition_units(10, 12, &requests).unwrap_err().message.contains("overlaps prior units"));
        requests[1].exact_start = None;
        requests[0].units = Some(u64::MAX);
        assert!(plan.partition_units(u64::MAX, u64::MAX, &requests).unwrap_err().message.contains("exceeds supply"));
    }

    #[test]
    fn rejects_missing_children_unbound_results_and_cycles() {
        let mut missing = recipe();
        missing.actions.remove("swap");
        assert!(missing.plan().is_err());
        let mut unbound = recipe();
        unbound.actions.get_mut("swap").unwrap().outputs.clear();
        assert!(unbound.plan().is_err());
        let mut cycle = recipe();
        cycle.actions.get_mut("swap").unwrap().requires.push(RecipeRole::new("payout", "wallet"));
        assert!(cycle.plan().is_err());
    }
}
