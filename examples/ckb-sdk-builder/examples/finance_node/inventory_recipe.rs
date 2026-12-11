//! Bind inventory adjustments and their receipt to the booked successor.

use super::*;
use crate::recipe_builder::{group_entry, Candidate, RecipeBuilder};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};

const PORTS: [&str; 14] = [
    "book",
    "reserve-a",
    "reserve-b",
    "wallet-a",
    "wallet-b",
    "lp-fee-a",
    "lp-fee-b",
    "protocol-fee-a",
    "protocol-fee-b",
    "extension-a",
    "extension-b",
    "configuration",
    "authority",
    "change",
];

pub(super) fn compose(
    node: &Backend,
    controller: &Program,
    callback: Option<&Program>,
    mode: u64,
    inputs: &[packed::OutPoint],
    outputs: &[Cell],
    entry: packed::WitnessArgs,
) -> Result<Candidate> {
    let receipt = callback.filter(|program| program.entry.ends_with("receipt"));
    ensure!(
        inputs.len() == PORTS.len() && outputs.len() == PORTS.len() + usize::from(receipt.is_some()),
        "inventory Recipe requires the fixed inventory layout"
    );
    let book_type = outputs[0].0.type_().to_opt().context("missing inventory book Type")?;
    let mut recipe = RecipeBuilder::default();
    let mut children = Vec::new();
    let mut requires = Vec::new();
    let effect = match mode {
        20 => "after-add",
        21 => "after-remove",
        _ => {
            recipe.action("before-swap", RecipeAction { results: vec!["adjustment".into()], ..Default::default() }, [], [])?;
            children.push("before-swap".into());
            requires.push(RecipeRole::new("before-swap", "adjustment"));
            "after-swap"
        }
    };
    recipe.action(
        "inventory",
        RecipeAction {
            inputs: PORTS.map(str::to_owned).into(),
            outputs: PORTS.map(str::to_owned).into(),
            requires,
            entry: Some(group_entry(controller, Input, "book", &book_type)?),
            ..Default::default()
        },
        inputs.iter().cloned(),
        outputs[..PORTS.len()].iter().cloned(),
    )?;
    children.push("inventory".into());
    recipe.action(
        effect,
        RecipeAction {
            results: vec!["adjustment".into()],
            requires: vec![RecipeRole::new("inventory", "book")],
            ..Default::default()
        },
        [],
        [],
    )?;
    children.push(effect.into());
    let mut settlement_results = vec![RecipeRole::new(effect, "adjustment")];
    if let Some(program) = receipt {
        let cell = outputs[PORTS.len()].clone();
        let script = cell.0.type_().to_opt().context("missing inventory receipt Type")?;
        recipe.action(
            "quote-receipt",
            RecipeAction {
                outputs: vec!["quote".into()],
                requires: vec![RecipeRole::new(effect, "adjustment")],
                entry: Some(group_entry(program, Output, "quote", &script)?),
                ..Default::default()
            },
            [],
            [cell],
        )?;
        children.push("quote-receipt".into());
        settlement_results.push(RecipeRole::new("quote-receipt", "quote"));
    }
    recipe.action("settlement", RecipeAction { children, requires: settlement_results, ..Default::default() }, [], [])?;
    recipe.witnesses(["book", "wallet-a", "authority"].map(|port| RecipeRole::new("inventory", port)), |_, _| {
        Ok([entry.clone(), entry.clone(), entry])
    });
    recipe.materialize(node, "settlement", RecipeRole::new("inventory", "change"), |_, _, _| Ok(Vec::new()))
}
