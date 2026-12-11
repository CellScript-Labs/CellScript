//! Bind one escrowed order's state, payment and capacity proceeds.

use super::{
    backend::Backend,
    order::Order,
    protocol::Programs,
    recipe_builder::{group_entry, transaction_cells, ComparedCandidate, RecipeBuilder},
};
use anyhow::{Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::Input,
};
use ckb_types::core::TransactionView;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Initialise,
    Fill,
    Cancel,
}

pub(super) fn compose(
    node: &Backend,
    programs: &Programs,
    order: &Order,
    operation: Operation,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let mut recipe = RecipeBuilder::default();
    let (inputs, outputs) = transaction_cells(&reference);
    let program = programs.order.as_ref().context("order lane is not enabled")?;
    let (root, state_input, state_outputs, wallet_input_ports, wallet_inputs, payout_ports, payouts) =
        match (operation, inputs.as_slice(), outputs.as_slice()) {
            (Operation::Initialise, [funding, state, _], [_, _, _, _]) => {
                recipe.action(
                    "funding",
                    RecipeAction { inputs: vec!["capacity".into()], ..Default::default() },
                    [funding.clone()],
                    [],
                )?;
                ("initialise-order", state, &outputs[..2], &["sold-asset"][..], &inputs[2..], &["maker-change"][..], &outputs[2..3])
            }
            (Operation::Fill, [state, _, _, _], [_, _, _, _, _, _]) => (
                "fill-order",
                state,
                &outputs[..2],
                &["funding", "payment"][..],
                &inputs[2..],
                &["purchased", "maker-payment", "payment-change"][..],
                &outputs[2..5],
            ),
            (Operation::Fill, [state, _, _, _], [_, _, _, _, _]) => (
                "fill-order",
                state,
                &outputs[..0],
                &["funding", "payment"][..],
                &inputs[2..],
                &["purchased", "maker-payment", "payment-change", "maker-capacity"][..],
                &outputs[..4],
            ),
            (Operation::Cancel, [state, _, _], [_, _]) => {
                ("cancel-order", state, &outputs[..0], &["funding"][..], &inputs[2..], &["returned-escrow"][..], &outputs[..1])
            }
            _ => anyhow::bail!("order Recipe has incompatible Cell layout"),
        };
    let opening = matches!(operation, Operation::Initialise);
    let order_result = if state_outputs.is_empty() { "closed" } else { "state" };
    recipe.action(
        "order",
        RecipeAction {
            inputs: vec!["state".into()],
            outputs: (!state_outputs.is_empty()).then(|| "state".into()).into_iter().collect(),
            results: state_outputs.is_empty().then(|| "closed".into()).into_iter().collect(),
            entry: Some(group_entry(program, Input, "state", &order.controller)?),
            ..Default::default()
        },
        [state_input.clone()],
        state_outputs.first().cloned(),
    )?;
    let (escrow_inputs, escrow_entry) = if opening {
        (None, None)
    } else {
        let escrow = &inputs[1];
        let lock = node.live.get(escrow).context("missing order escrow predecessor")?.0.lock();
        (Some(escrow.clone()), Some(group_entry(&programs.escrow, Input, "sold-asset", &lock)?))
    };
    let escrow_output = state_outputs.get(1);
    let escrow_result = if escrow_output.is_some() { "sold-asset" } else { "released" };
    recipe.action(
        "escrow",
        RecipeAction {
            inputs: escrow_inputs.iter().map(|_| "sold-asset".into()).collect(),
            outputs: escrow_output.iter().map(|_| "sold-asset".into()).collect(),
            results: escrow_output.is_none().then(|| "released".into()).into_iter().collect(),
            requires: vec![RecipeRole::new("order", order_result)],
            entry: escrow_entry,
            ..Default::default()
        },
        escrow_inputs,
        escrow_output.cloned(),
    )?;
    recipe.action(
        "wallet",
        RecipeAction {
            inputs: wallet_input_ports.iter().map(|port| (*port).into()).collect(),
            outputs: payout_ports.iter().map(|port| (*port).into()).collect(),
            requires: vec![RecipeRole::new("escrow", escrow_result)],
            ..Default::default()
        },
        wallet_inputs.iter().cloned(),
        payouts.iter().cloned(),
    )?;
    recipe.action(
        "change",
        RecipeAction {
            outputs: vec!["capacity".into()],
            requires: vec![RecipeRole::new("wallet", payout_ports[0])],
            ..Default::default()
        },
        [],
        outputs.last().cloned(),
    )?;
    let mut children = Vec::new();
    if opening {
        children.push("funding".into());
    }
    children.extend(["order", "escrow", "wallet", "change"].map(str::to_owned));
    recipe.action(root, RecipeAction { children, ..Default::default() }, [], [])?;
    recipe.compare_reference(node, root, RecipeRole::new("change", "capacity"), reference)
}
