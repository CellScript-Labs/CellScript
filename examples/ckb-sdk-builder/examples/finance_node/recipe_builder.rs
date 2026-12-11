//! Materialize a finance Recipe using domain-provided Cells and witness encoders.

use super::{
    backend::{cell, Backend, Cell, Program},
    bundle,
    recovery::FinanceIntent,
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::{
    recipe::{Recipe, RecipeAction, RecipeEntry, RecipePlan, RecipeRole},
    ProtocolBundleInput, ProtocolCellLocation, ProtocolEntryIdentity, ProtocolEntryKind, ProtocolScriptRole, ResolvedProtocolBundle,
};
use cellscript_ckb_adapter::ProtocolBundleSignedTransactionEvidence;
use ckb_types::{core::TransactionView, packed, prelude::*};
use serde_json::json;
use std::collections::BTreeMap;

type WitnessEncoder<'a> = Box<dyn FnOnce(&Backend, &RecipePlan, &mut [Option<packed::WitnessArgs>]) -> Result<()> + 'a>;

pub(super) fn group_entry(
    program: &Program,
    location: ProtocolCellLocation,
    port: &str,
    script: &packed::Script,
) -> Result<RecipeEntry> {
    let (kind, script_role) = if program.action {
        (ProtocolEntryKind::Action, ProtocolScriptRole::Type)
    } else {
        (ProtocolEntryKind::Lock, ProtocolScriptRole::Lock)
    };
    Ok(RecipeEntry {
        location,
        port: port.into(),
        slot_action: None,
        entry: ProtocolEntryIdentity { kind, name: program.entry.clone() },
        script_role,
        script: bundle::script_identity(script)?,
    })
}

#[derive(Default)]
pub(super) struct RecipeBuilder<'a> {
    actions: BTreeMap<String, RecipeAction>,
    inputs: BTreeMap<RecipeRole, packed::OutPoint>,
    outputs: BTreeMap<RecipeRole, Cell>,
    encoders: Vec<WitnessEncoder<'a>>,
}

impl<'a> RecipeBuilder<'a> {
    pub(super) fn action(
        &mut self,
        name: &str,
        action: RecipeAction,
        inputs: impl IntoIterator<Item = packed::OutPoint, IntoIter: ExactSizeIterator>,
        outputs: impl IntoIterator<Item = Cell, IntoIter: ExactSizeIterator>,
    ) -> Result<()> {
        ensure!(!self.actions.contains_key(name), "Recipe Action '{name}' is declared twice");
        let inputs = inputs.into_iter();
        let outputs = outputs.into_iter();
        ensure!(
            inputs.len() == action.inputs.len() && outputs.len() == action.outputs.len(),
            "Recipe Action '{name}' has a different number of named slots and Cells"
        );
        self.inputs.extend(action.inputs.iter().map(|port| RecipeRole::new(name, port)).zip(inputs));
        self.outputs.extend(action.outputs.iter().map(|port| RecipeRole::new(name, port)).zip(outputs));
        self.actions.insert(name.into(), action);
        Ok(())
    }

    pub(super) fn witnesses<const N: usize>(
        &mut self,
        slots: [RecipeRole; N],
        encode: impl FnOnce(&Backend, &RecipePlan) -> Result<[packed::WitnessArgs; N]> + 'a,
    ) {
        self.encoders.push(Box::new(move |node, plan, witnesses| {
            for (slot, witness) in slots.into_iter().zip(encode(node, plan)?) {
                let index = plan.input_index(&slot.action, &slot.port)?;
                ensure!(witnesses[index].replace(witness).is_none(), "Recipe assigned two witnesses to input {index}");
            }
            Ok(())
        }));
    }

    pub(super) fn finish(self, node: &Backend, payer: u8, fee: packed::OutPoint, children: Vec<String>) -> Result<Candidate> {
        self.finish_with_witnesses(node, payer, fee, children, |_, _, _| Ok(Vec::new()))
    }

    pub(super) fn finish_with_witnesses(
        mut self,
        node: &Backend,
        payer: u8,
        fee: packed::OutPoint,
        mut children: Vec<String>,
        build_witnesses: impl FnOnce(&RecipePlan, usize, usize) -> Result<Vec<packed::WitnessArgs>>,
    ) -> Result<Candidate> {
        self.action(
            "fee",
            RecipeAction { inputs: vec!["funding".into()], outputs: vec!["change".into()], ..Default::default() },
            [fee],
            [cell(node.owner(payer), None, vec![])],
        )?;
        children.push("fee".into());
        self.action("batch", RecipeAction { children, ..Default::default() }, [], [])?;
        self.materialize(node, "batch", RecipeRole::new("fee", "change"), build_witnesses)
    }

    pub(super) fn compare_reference(
        self,
        node: &Backend,
        root: &str,
        change: RecipeRole,
        reference: TransactionView,
    ) -> Result<ComparedCandidate> {
        self.compare_reference_with_deps(node, root, change, &[], reference)
    }

    pub(super) fn compare_reference_with_deps(
        self,
        node: &Backend,
        root: &str,
        change: RecipeRole,
        extra_deps: &[packed::CellDep],
        reference: TransactionView,
    ) -> Result<ComparedCandidate> {
        self.compare_reference_with_dependencies(node, root, change, reference, |deps| {
            deps.chain(extra_deps.iter().cloned()).collect()
        })
    }

    pub(super) fn compare_reference_with_dependencies(
        self,
        node: &Backend,
        root: &str,
        change: RecipeRole,
        reference: TransactionView,
        select: impl FnOnce(packed::CellDepVecIterator) -> Vec<packed::CellDep>,
    ) -> Result<ComparedCandidate> {
        let headers = reference.header_deps().into_iter().collect::<Vec<_>>();
        let mut recipe = self.materialize_with_headers(node, root, change, &headers, |_, _, _| {
            reference.witnesses().into_iter().map(|bytes| Ok(packed::WitnessArgs::from_slice(&bytes.raw_data())?)).collect()
        })?;
        let deps = select(recipe.transaction.cell_deps().into_iter());
        recipe.transaction = recipe.transaction.as_advanced_builder().set_cell_deps(deps).build();
        recipe.check_reference(&reference)?;
        Ok(ComparedCandidate { recipe, reference })
    }

    pub(super) fn materialize(
        self,
        node: &Backend,
        root: &str,
        change: RecipeRole,
        build_witnesses: impl FnOnce(&RecipePlan, usize, usize) -> Result<Vec<packed::WitnessArgs>>,
    ) -> Result<Candidate> {
        self.materialize_with_headers(node, root, change, &[], build_witnesses)
    }

    pub(super) fn materialize_with_headers(
        self,
        node: &Backend,
        root: &str,
        change: RecipeRole,
        headers: &[packed::Byte32],
        build_witnesses: impl FnOnce(&RecipePlan, usize, usize) -> Result<Vec<packed::WitnessArgs>>,
    ) -> Result<Candidate> {
        let definition = Recipe { roots: vec![root.into()], actions: self.actions, typed_results: BTreeMap::new() };
        let layout = definition.plan()?;
        let inputs = layout.bind_inputs(self.inputs)?;
        let outputs = layout.bind_outputs(self.outputs)?;
        let mut witnesses = build_witnesses(&layout, inputs.len(), outputs.len())?;
        witnesses.resize(witnesses.len().max(inputs.len()), packed::WitnessArgs::default());
        let mut encoded = vec![None; inputs.len()];
        for encode in self.encoders {
            encode(node, &layout, &mut encoded)?;
        }
        for (index, witness) in encoded.into_iter().enumerate() {
            if let Some(witness) = witness {
                ensure!(
                    witnesses[index].as_slice() == packed::WitnessArgs::default().as_slice(),
                    "Recipe assigned two witnesses to input {index}"
                );
                witnesses[index] = witness;
            }
        }
        let transaction =
            node.build_with_header_deps(&inputs, outputs, layout.output_index(&change.action, &change.port)?, witnesses, headers)?;
        Ok(Candidate { transaction, definition, layout })
    }
}

pub(super) struct Candidate {
    pub transaction: TransactionView,
    pub definition: Recipe,
    pub layout: RecipePlan,
}

impl Candidate {
    pub(super) fn check_reference(&self, reference: &TransactionView) -> Result<()> {
        ensure!(self.transaction.data().as_slice() == reference.data().as_slice(), "Recipe changed the unsigned settlement");
        Ok(())
    }

    pub(super) fn prepare(&self, node: &Backend, installed: &[&Program], reference: &TransactionView) -> Result<bundle::Prepared> {
        self.prepare_with_roles(node, installed, reference, |_| Ok(()))
    }

    pub(super) fn prepare_with_roles(
        &self,
        node: &Backend,
        installed: &[&Program],
        reference: &TransactionView,
        bind_roles: impl FnOnce(&mut ProtocolBundleInput) -> Result<()>,
    ) -> Result<bundle::Prepared> {
        self.check_reference(reference)?;
        let compiled = node.artifact_assurance == cellscript::ArtifactAssurance::Compiled;
        let prepared = bundle::prepare_with_roles(&node.run_dir.join("artifacts"), installed, node, &self.transaction, |draft| {
            bind_roles(draft)?;
            if !compiled {
                self.layout.bind_typed_results(draft)?;
            }
            Ok(())
        })?;
        let checked = checked_bundle(&prepared)?;
        if compiled {
            self.layout.check_compiled_projection(&checked)?;
        } else {
            self.layout.check_bundle(&checked)?;
        }
        Ok(prepared)
    }

    pub(super) fn submit(
        &self,
        node: &mut Backend,
        installed: &[&Program],
        prepared: bundle::Prepared,
        reference: &TransactionView,
        label: &str,
        budget: &CommitBudget,
    ) -> Result<Vec<packed::OutPoint>> {
        let bundle_hash = prepared.report["offline_report"]["bundle_hash"].clone();
        let (signed, signing) = Self::sign_compared(node, installed, &prepared, reference)?;
        let points = bundle::commit_prepared(node, prepared, signed, signing, label, budget)?;
        self.record_settlement(node, bundle_hash)?;
        Ok(points)
    }

    pub(super) fn sign_compared(
        node: &Backend,
        installed: &[&Program],
        prepared: &bundle::Prepared,
        reference: &TransactionView,
    ) -> Result<(TransactionView, ProtocolBundleSignedTransactionEvidence)> {
        let reference = node.sign(reference)?;
        let (signed, signing) = prepared.sign(installed, node)?;
        ensure!(signed.data().as_slice() == reference.data().as_slice(), "Recipe changed the signed settlement");
        Ok((signed, signing))
    }

    /// Record the reference hash after submitting the byte-compared transaction.
    pub(super) fn record_settlement(&self, node: &mut Backend, bundle_hash: serde_json::Value) -> Result<()> {
        let record = node.records.last_mut().context("missing committed Recipe settlement")?;
        record["recipe"] = self.evidence(&bundle_hash, &record["serialized_transaction_hash"]);
        Ok(())
    }

    pub(super) fn evidence(&self, bundle_hash: &serde_json::Value, signed_hash: &serde_json::Value) -> serde_json::Value {
        json!({"definition":self.definition,"layout":self.layout,"bundle_hash":bundle_hash,"reference_signed_hash":signed_hash})
    }
}

pub(super) fn transaction_cells(transaction: &TransactionView) -> (Vec<packed::OutPoint>, Vec<Cell>) {
    let inputs = transaction.input_pts_iter().collect();
    let outputs = transaction.outputs().into_iter().zip(transaction.outputs_data().into_iter().map(|data| data.raw_data())).collect();
    (inputs, outputs)
}

pub(super) struct ComparedCandidate {
    pub recipe: Candidate,
    pub reference: TransactionView,
}

impl ComparedCandidate {
    pub(super) fn prepare(&self, node: &Backend, installed: &[&Program]) -> Result<bundle::Prepared> {
        self.recipe.prepare(node, installed, &self.reference)
    }

    pub(super) fn sign(
        &self,
        node: &Backend,
        installed: &[&Program],
        prepared: &bundle::Prepared,
    ) -> Result<(TransactionView, ProtocolBundleSignedTransactionEvidence)> {
        Candidate::sign_compared(node, installed, prepared, &self.reference)
    }

    pub(super) fn record(&self, node: &mut Backend, prepared: &bundle::Prepared) -> Result<()> {
        self.recipe.record_settlement(node, prepared.report["offline_report"]["bundle_hash"].clone())
    }

    pub(super) fn submit(
        &self,
        node: &mut Backend,
        installed: &[&Program],
        label: &str,
        budget: &CommitBudget,
    ) -> Result<Vec<packed::OutPoint>> {
        let prepared = self.prepare(node, installed)?;
        self.recipe.submit(node, installed, prepared, &self.reference, label, budget)
    }

    pub(super) fn submit_for_replay(
        self,
        node: &mut Backend,
        installed: &[&Program],
        label: &str,
        budget: &CommitBudget,
    ) -> Result<SignedRecipe> {
        let prepared = self.prepare(node, installed)?;
        let (signed, signing) = self.sign(node, installed, &prepared)?;
        let bundle_hash = prepared.report["offline_report"]["bundle_hash"].clone();
        let points = bundle::commit_prepared(node, prepared, signed.clone(), signing, label, budget)?;
        self.recipe.record_settlement(node, bundle_hash.clone())?;
        Ok(SignedRecipe { recipe: self.recipe, signed, points, bundle_hash })
    }

    pub(super) fn execute(
        &self,
        node: &mut Backend,
        installed: &[&Program],
        intent: FinanceIntent,
        label: &str,
        budget: Option<CommitBudget>,
    ) -> Result<Vec<packed::OutPoint>> {
        let prepared = self.prepare(node, installed)?;
        let points = super::checked_operation_for_programs(node, installed, &prepared, intent, label, budget, Some(&self.reference))?;
        self.record(node, &prepared)?;
        Ok(points)
    }
}

pub(super) struct SignedRecipe {
    recipe: Candidate,
    pub(super) signed: TransactionView,
    pub(super) points: Vec<packed::OutPoint>,
    bundle_hash: serde_json::Value,
}

impl SignedRecipe {
    pub(super) fn reinclude(&self, node: &mut Backend, label: &str, budget: &CommitBudget) -> Result<Vec<packed::OutPoint>> {
        let points = node.commit_with_budget(&self.signed, label, Some(budget))?;
        self.recipe.record_settlement(node, self.bundle_hash.clone())?;
        Ok(points)
    }
}

pub(super) fn checked_bundle(prepared: &bundle::Prepared) -> Result<ResolvedProtocolBundle> {
    Ok(serde_json::from_value(prepared.report["offline_report"]["bundle"].clone())?)
}
