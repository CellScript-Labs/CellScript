//! Bind the existing LP share transfer and merge layouts to the LP Type entry.

use super::{
    backend::Backend,
    protocol::{Pool, Programs},
    recipe_builder::{group_entry, transaction_cells, ComparedCandidate, RecipeBuilder},
};
use anyhow::Result;
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::Input,
};
use ckb_types::core::TransactionView;

pub(super) enum Operation {
    Transfer,
    Merge,
}

pub(super) fn compose(
    node: &Backend,
    programs: &Programs,
    pool: &Pool,
    operation: Operation,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let (inputs, outputs) = transaction_cells(&reference);
    let (root, source, destination) = match (operation, inputs.len(), outputs.len()) {
        (Operation::Transfer, 2, 3) => ("transfer-shares", &["holding"][..], &["retained", "recipient"][..]),
        (Operation::Merge, 3, 2) => ("merge-shares", &["existing", "added"][..], &["combined"][..]),
        _ => anyhow::bail!("share Recipe has incompatible Cell layout"),
    };
    let mut recipe = RecipeBuilder::default();
    recipe.action(
        "holdings",
        RecipeAction {
            inputs: source.iter().map(|port| (*port).into()).collect(),
            outputs: destination.iter().map(|port| (*port).into()).collect(),
            entry: Some(group_entry(&programs.lp, Input, source[0], &pool.lp)?),
            ..Default::default()
        },
        inputs[..source.len()].iter().cloned(),
        outputs[..destination.len()].iter().cloned(),
    )?;
    recipe.action(
        "funding",
        RecipeAction {
            inputs: vec!["fee".into()],
            outputs: vec!["change".into()],
            requires: destination.iter().map(|port| RecipeRole::new("holdings", *port)).collect(),
            ..Default::default()
        },
        inputs.last().cloned(),
        outputs.last().cloned(),
    )?;
    recipe.action(root, RecipeAction { children: vec!["holdings".into(), "funding".into()], ..Default::default() }, [], [])?;
    recipe.compare_reference(node, root, RecipeRole::new("funding", "change"), reference)
}
