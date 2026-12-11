//! Bind ordered domain Cells to Recipe actions and their ProtocolBundle groups.

use crate::{
    backend::{Backend, Cell, Program},
    recipe_builder::{group_entry, transaction_cells, ComparedCandidate, RecipeBuilder},
};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeEntry, RecipeRole},
    ProtocolCellLocation::{self, Input, Output},
};
use ckb_types::{core::TransactionView, packed};

pub(super) struct Draft<'a> {
    node: &'a Backend,
    reference: TransactionView,
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
    next_input: usize,
    next_output: usize,
    children: Vec<String>,
    recipe: RecipeBuilder<'a>,
}

impl<'a> Draft<'a> {
    pub(super) fn new(node: &'a Backend, reference: TransactionView) -> Self {
        let (inputs, outputs) = transaction_cells(&reference);
        Self {
            node,
            reference,
            inputs,
            outputs,
            next_input: 0,
            next_output: 0,
            children: Vec::new(),
            recipe: RecipeBuilder::default(),
        }
    }

    pub(super) fn entry(&self, program: &Program, location: ProtocolCellLocation, offset: usize, port: &str) -> Result<RecipeEntry> {
        let cell = match location {
            Input => {
                let point = self.inputs.get(self.next_input + offset).context("missing Recipe input")?;
                &self.node.live.get(point).context("missing Recipe predecessor")?.0
            }
            Output => &self.outputs.get(self.next_output + offset).context("missing Recipe output")?.0,
        };
        let script = if program.action { cell.type_().to_opt().context("missing Recipe Type Script")? } else { cell.lock() };
        group_entry(program, location, port, &script)
    }

    pub(super) fn place(&mut self, name: &str, inputs: &[&str], outputs: &[&str], mut action: RecipeAction) -> Result<()> {
        let next_input = self.next_input + inputs.len();
        let next_output = self.next_output + outputs.len();
        action.inputs = inputs.iter().map(|port| (*port).into()).collect();
        action.outputs = outputs.iter().map(|port| (*port).into()).collect();
        self.recipe.action(
            name,
            action,
            self.inputs.get(self.next_input..next_input).context("incomplete Recipe inputs")?.iter().cloned(),
            self.outputs.get(self.next_output..next_output).context("incomplete Recipe outputs")?.iter().cloned(),
        )?;
        self.next_input = next_input;
        self.next_output = next_output;
        self.children.push(name.into());
        Ok(())
    }

    pub(super) fn bind_group(&mut self, name: &str, owner: &str, mut entry: RecipeEntry) -> Result<()> {
        entry.slot_action = Some(owner.into());
        self.place(name, &[], &[], RecipeAction { entry: Some(entry), ..Default::default() })
    }

    pub(super) fn finish(self, root: &str, change: RecipeRole) -> Result<ComparedCandidate> {
        self.finish_with_dependencies(root, change, Iterator::collect)
    }

    pub(super) fn finish_with_dependencies(
        mut self,
        root: &str,
        change: RecipeRole,
        select: impl FnOnce(packed::CellDepVecIterator) -> Vec<packed::CellDep>,
    ) -> Result<ComparedCandidate> {
        ensure!(
            self.next_input == self.inputs.len() && self.next_output == self.outputs.len(),
            "Recipe does not account for every signed Cell"
        );
        self.recipe.action(root, RecipeAction { children: self.children, ..Default::default() }, [], [])?;
        self.recipe.compare_reference_with_dependencies(self.node, root, change, self.reference, select)
    }
}
