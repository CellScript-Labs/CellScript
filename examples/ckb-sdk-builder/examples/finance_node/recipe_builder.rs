//! Materialize a finance Recipe using domain-provided Cells and witness encoders.

use super::{
    backend::{cell, prefixed, Backend, Cell, Program},
    bundle, CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::{
    recipe::{Recipe, RecipeAction, RecipePlan, RecipeRole},
    ResolvedProtocolBundle,
};
use ckb_types::{core::TransactionView, packed, prelude::Entity};
use serde_json::json;
use std::collections::BTreeMap;

type WitnessEncoder<'a> = Box<dyn FnOnce(&Backend, &RecipePlan, &mut [Option<packed::WitnessArgs>]) -> Result<()> + 'a>;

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

    pub(super) fn finish(mut self, node: &Backend, payer: u8, fee: packed::OutPoint, mut children: Vec<String>) -> Result<Candidate> {
        self.action(
            "fee",
            RecipeAction { inputs: vec!["funding".into()], outputs: vec!["change".into()], ..Default::default() },
            [fee],
            [cell(node.owner(payer), None, vec![])],
        )?;
        children.push("fee".into());
        self.action("batch", RecipeAction { children, ..Default::default() }, [], [])?;
        let definition = Recipe { roots: vec!["batch".into()], actions: self.actions, typed_results: BTreeMap::new() };
        let layout = definition.plan()?;
        let inputs = layout.bind_inputs(self.inputs)?;
        let outputs = layout.bind_outputs(self.outputs)?;
        let mut encoded = vec![None; inputs.len()];
        for encode in self.encoders {
            encode(node, &layout, &mut encoded)?;
        }
        let witnesses = encoded.into_iter().map(Option::unwrap_or_default).collect();
        let transaction = node.build(&inputs, outputs, layout.output_index("fee", "change")?, witnesses)?;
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
        self.check_reference(reference)?;
        let prepared = bundle::prepare(&node.run_dir.join("artifacts"), installed, node, &self.transaction)?;
        self.layout.check_bundle(&checked_bundle(&prepared)?)?;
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
        let reference = node.sign(reference)?;
        let (signed, signing) = prepared.sign(installed, node)?;
        ensure!(signed.data().as_slice() == reference.data().as_slice(), "Recipe changed the signed settlement");
        let points = bundle::commit_prepared(node, prepared, signed, signing, label, budget)?;
        let record = node.records.last_mut().context("missing committed Recipe settlement")?;
        record["recipe"] = json!({"definition":self.definition,"layout":self.layout,"bundle_hash":bundle_hash,
            "reference_signed_hash":prefixed(&ckb_hash::blake2b_256(reference.data().as_slice()))});
        Ok(points)
    }
}

pub(super) fn checked_bundle(prepared: &bundle::Prepared) -> Result<ResolvedProtocolBundle> {
    Ok(serde_json::from_value(prepared.report["offline_report"]["bundle"].clone())?)
}
