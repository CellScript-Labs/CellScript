//! Bind the ordinary pool, wallet and LP groups to a standalone Recipe.

use super::{
    backend::{Backend, Program},
    protocol::{Pool, Programs},
    recipe_builder::{group_entry, ComparedCandidate, RecipeBuilder},
};
use anyhow::{Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};
use ckb_types::{core::TransactionView, packed};

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Initialise,
    Swap,
    Deposit,
    Withdraw,
}

pub(super) fn compose(
    node: &Backend,
    programs: &Programs,
    pool: &Pool,
    operation: Operation,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    compose_bound(node, Entries { controller: (&programs.pool, &pool.controller), lp: (&programs.lp, &pool.lp) }, operation, reference)
}

pub(super) struct Entries<'a> {
    pub(super) controller: (&'a Program, &'a packed::Script),
    pub(super) lp: (&'a Program, &'a packed::Script),
}

pub(super) fn initialise(node: &Backend, entries: Entries<'_>, reference: TransactionView) -> Result<ComparedCandidate> {
    compose_bound(node, entries, Operation::Initialise, reference)
}

fn compose_bound(node: &Backend, entries: Entries<'_>, operation: Operation, reference: TransactionView) -> Result<ComparedCandidate> {
    let mut recipe = RecipeBuilder::default();
    let (inputs, outputs) = super::recipe_builder::transaction_cells(&reference);
    let (pool_head, wallet_inputs, lp_input) = match (operation, inputs.as_slice()) {
        (Operation::Initialise, [_, bootstrap, _, _]) => {
            recipe.action("funding", RecipeAction { inputs: vec!["fee".into()], ..Default::default() }, [inputs[0].clone()], [])?;
            (std::slice::from_ref(bootstrap), &inputs[2..], None)
        }
        (Operation::Swap | Operation::Deposit, [head @ .., _, _, _]) if head.len() == 3 => (head, &inputs[3..], None),
        (Operation::Withdraw, [head @ .., _, shares]) if head.len() == 3 => (head, &inputs[3..4], Some(shares.clone())),
        _ => anyhow::bail!("ordinary pool Recipe has incompatible inputs"),
    };
    let [state, reserve_a, reserve_b, wallet_a, wallet_b, lp_outputs @ .., change] = outputs.as_slice() else {
        anyhow::bail!("ordinary pool Recipe needs a pool successor, wallet proceeds and change");
    };
    let pool_ports = ["state", "reserve-a", "reserve-b"].map(str::to_owned);
    recipe.action(
        "pool",
        RecipeAction {
            inputs: pool_ports[..pool_head.len()].to_vec(),
            outputs: pool_ports.to_vec(),
            entry: Some(group_entry(entries.controller.0, Input, "state", entries.controller.1)?),
            ..Default::default()
        },
        pool_head.iter().cloned(),
        [state.clone(), reserve_a.clone(), reserve_b.clone()],
    )?;
    let (share_outputs, lp_result) = match (operation, lp_outputs) {
        (Operation::Initialise, [_, _]) => (&["shares", "locked-minimum"][..], Some("shares")),
        (Operation::Deposit | Operation::Withdraw, [_]) => (&["shares"][..], Some("shares")),
        (Operation::Withdraw, []) => (&[][..], Some("burn")),
        (Operation::Swap, []) => (&[][..], None),
        _ => anyhow::bail!("ordinary pool Recipe has incompatible LP proceeds"),
    };
    let mut requires = vec![RecipeRole::new("pool", "state")];
    if let Some(result) = lp_result {
        recipe.action(
            "liquidity-shares",
            RecipeAction {
                inputs: lp_input.iter().map(|_| "shares".into()).collect(),
                outputs: share_outputs.iter().map(|port| (*port).into()).collect(),
                results: share_outputs.is_empty().then(|| "burn".into()).into_iter().collect(),
                requires: requires.clone(),
                entry: Some(group_entry(entries.lp.0, if lp_input.is_some() { Input } else { Output }, "shares", entries.lp.1)?),
                ..Default::default()
            },
            lp_input,
            lp_outputs.iter().cloned(),
        )?;
        requires.push(RecipeRole::new("liquidity-shares", result));
    }
    let wallet_ports: &[&str] = match operation {
        Operation::Initialise => &["asset-a", "asset-b"],
        Operation::Swap | Operation::Deposit => &["funding", "asset-a", "asset-b"],
        Operation::Withdraw => &["funding"],
    };
    recipe.action(
        "wallet",
        RecipeAction {
            inputs: wallet_ports.iter().map(|port| (*port).into()).collect(),
            outputs: vec!["asset-a".into(), "asset-b".into()],
            requires,
            ..Default::default()
        },
        wallet_inputs.iter().cloned(),
        [wallet_a.clone(), wallet_b.clone()],
    )?;
    recipe.action(
        "change",
        RecipeAction { outputs: vec!["capacity".into()], requires: vec![RecipeRole::new("wallet", "asset-a")], ..Default::default() },
        [],
        [change.clone()],
    )?;
    let mut children = Vec::new();
    if matches!(operation, Operation::Initialise) {
        children.push("funding".into());
    }
    children.extend(["pool".into(), "wallet".into()]);
    if lp_result.is_some() {
        children.push("liquidity-shares".into());
    }
    children.push("change".into());
    let root = match operation {
        Operation::Initialise => "initialise-pool",
        Operation::Swap => "swap",
        Operation::Deposit => "add-liquidity",
        Operation::Withdraw => "remove-liquidity",
    };
    recipe.action(root, RecipeAction { children, ..Default::default() }, [], [])?;
    recipe.compare_reference(node, root, RecipeRole::new("change", "capacity"), reference)
}

pub(super) fn increase_requote_fee(candidate: &mut ComparedCandidate) -> Result<()> {
    let change = candidate.recipe.layout.output_index("change", "capacity")?;
    for tx in [&mut candidate.recipe.transaction, &mut candidate.reference] {
        use ckb_types::prelude::*;
        let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
        let output = &mut outputs[change];
        let capacity = u64::from(output.capacity()).checked_sub(1).context("requote change cannot fund an additional shannon")?;
        *output = output.clone().as_builder().capacity(capacity).build();
        *tx = tx.as_advanced_builder().set_outputs(outputs).build();
    }
    Ok(())
}
