//! Lay out the existing native pool storage page and its wallet funding.

use super::{Backend, Program, StorageOperation};
use crate::recipe_builder::{group_entry, transaction_cells, ComparedCandidate, RecipeBuilder};
use anyhow::{ensure, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};
use ckb_types::{core::TransactionView, packed};

pub(super) fn compose(
    node: &Backend,
    storage: &Program,
    page_type: &packed::Script,
    operation: StorageOperation,
    pool_dependency: Option<packed::CellDep>,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let (root, page_input, page_output, fragments, reads_pool) = match operation {
        StorageOperation::Open => ("open-storage-page", 0, 1, 4, true),
        StorageOperation::Expand => ("expand-storage-page", 1, 1, 1, true),
        StorageOperation::Contract => ("contract-storage-page", 1, 1, 1, false),
        StorageOperation::Close => ("close-storage-page", 1, 0, 1, false),
    };
    let (inputs, outputs) = transaction_cells(&reference);
    ensure!(
        inputs.len() == page_input + fragments && outputs.len() == page_output + 1 && pool_dependency.is_some() == reads_pool,
        "storage Recipe has incompatible Cells or pool dependency"
    );
    let mut recipe = RecipeBuilder::default();
    recipe.action(
        "storage-page",
        RecipeAction {
            inputs: ["page"][..page_input].iter().map(|port| (*port).into()).collect(),
            outputs: ["page"][..page_output].iter().map(|port| (*port).into()).collect(),
            results: (page_output == 0).then(|| "released".into()).into_iter().collect(),
            entry: Some(group_entry(storage, if page_input == 0 { Output } else { Input }, "page", page_type)?),
            ..Default::default()
        },
        inputs[..page_input].iter().cloned(),
        outputs[..page_output].iter().cloned(),
    )?;
    recipe.action(
        "wallet",
        RecipeAction {
            inputs: (1..=fragments).map(|index| format!("funding-{index}")).collect(),
            outputs: vec!["change".into()],
            requires: vec![RecipeRole::new("storage-page", if page_output == 0 { "released" } else { "page" })],
            ..Default::default()
        },
        inputs[page_input..].iter().cloned(),
        outputs[page_output..].iter().cloned(),
    )?;
    recipe.action(root, RecipeAction { children: vec!["storage-page".into(), "wallet".into()], ..Default::default() }, [], [])?;
    recipe.compare_reference_with_deps(node, root, RecipeRole::new("wallet", "change"), pool_dependency.as_slice(), reference)
}
