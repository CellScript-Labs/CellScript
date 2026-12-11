//! Construct standalone wallet trades and liquidity operations from named Cells.

use super::{programs as installed_programs, Pool, BUDGET};
use crate::{
    backend::{Backend, Cell},
    protocol::Programs,
    recipe_builder::{group_entry, RecipeBuilder},
};
use anyhow::{ensure, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};
use ckb_types::packed;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Swap,
    Deposit,
    Withdraw,
}

pub(super) struct Cells<'a> {
    pub(super) inputs: &'a [packed::OutPoint],
    pub(super) outputs: &'a [Cell],
}

pub(super) fn complete(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    operation: Operation,
    cells: Cells<'_>,
    label: &str,
    witness: impl Fn([u64; 2]) -> Result<packed::WitnessArgs>,
) -> Result<Vec<packed::OutPoint>> {
    let mut recipe = RecipeBuilder::default();
    let Cells { inputs, outputs } = cells;
    let [state, native, token, funding, tail @ ..] = inputs else {
        anyhow::bail!("native pool Recipe requires its three predecessors and the fee input")
    };
    let [successor, next_native, next_token, wallet_native, wallet_token, remainder @ .., change] = outputs else {
        anyhow::bail!("native pool Recipe requires the pool successor and both wallet outputs")
    };
    // The same fixed mode witness covers the pool controller and the adjacent reserves.
    let pool_names = ["state", "native-reserve", "token-reserve"].map(str::to_owned);
    recipe.action(
        "pool",
        RecipeAction {
            inputs: pool_names.clone().into(),
            outputs: pool_names.into(),
            entry: Some(group_entry(&programs.pool, Input, "state", &pool.cells.controller)?),
            ..Default::default()
        },
        [state.clone(), native.clone(), token.clone()],
        [successor.clone(), next_native.clone(), next_token.clone()],
    )?;

    let (wallet_ports, wallet_inputs, share) = match (operation, tail, remainder) {
        (Operation::Swap, [a, b], []) => (vec!["funding", "native", "token"], vec![funding.clone(), a.clone(), b.clone()], None),
        (Operation::Deposit, [a, b], [minted]) => {
            (vec!["funding", "native", "token"], vec![funding.clone(), a.clone(), b.clone()], Some((None, Some(minted.clone()))))
        }
        (Operation::Withdraw, [spent], []) => (vec!["funding"], vec![funding.clone()], Some((Some(spent.clone()), None))),
        (Operation::Withdraw, [spent], [retained]) => {
            (vec!["funding"], vec![funding.clone()], Some((Some(spent.clone()), Some(retained.clone()))))
        }
        _ => anyhow::bail!("native pool Recipe has an incompatible wallet or LP layout"),
    };
    let mut wallet_requires = vec![RecipeRole::new("pool", "state")];
    if let Some((input, output)) = share {
        let location = if input.is_some() { Input } else { Output };
        let result = if output.is_some() { "share" } else { "burn" };
        recipe.action(
            "liquidity-shares",
            RecipeAction {
                inputs: input.iter().map(|_| "share".into()).collect(),
                outputs: output.iter().map(|_| "share".into()).collect(),
                results: output.is_none().then(|| "burn".into()).into_iter().collect(),
                requires: vec![RecipeRole::new("pool", "state")],
                entry: Some(group_entry(&programs.lp, location, "share", &pool.cells.lp)?),
                ..Default::default()
            },
            input,
            output,
        )?;
        wallet_requires.push(RecipeRole::new("liquidity-shares", result));
    }
    recipe.action(
        "wallet",
        RecipeAction {
            inputs: wallet_ports.into_iter().map(str::to_owned).collect(),
            outputs: vec!["native".into(), "token".into()],
            requires: wallet_requires,
            ..Default::default()
        },
        wallet_inputs,
        [wallet_native.clone(), wallet_token.clone()],
    )?;
    recipe.action(
        "change",
        RecipeAction { outputs: vec!["change".into()], requires: vec![RecipeRole::new("wallet", "native")], ..Default::default() },
        [],
        [change.clone()],
    )?;
    let mut children = vec!["pool".into(), "wallet".into()];
    if !matches!(operation, Operation::Swap) {
        children.push("liquidity-shares".into());
    }
    children.push("change".into());
    recipe.action("native-pool-operation", RecipeAction { children, ..Default::default() }, [], [])?;
    recipe.witnesses([RecipeRole::new("pool", "state")], |_, layout| {
        let input = layout.input_index("pool", "state")?;
        let output = layout.output_index("pool", "state")?;
        ensure!(
            layout.input_index("wallet", "funding")? == input + 3 && layout.output_index("wallet", "native")? == output + 3,
            "native pool wallet must follow the reserve Cells"
        );
        Ok([witness([input.try_into()?, output.try_into()?])?])
    });
    let candidate =
        recipe.materialize(node, "native-pool-operation", RecipeRole::new("change", "change"), |_, _, _| Ok(Vec::new()))?;
    let reference = node.build(inputs, outputs.to_vec(), outputs.len() - 1, vec![witness([0, 0])?])?;
    let installed = installed_programs(programs);
    let prepared = candidate.prepare(node, &installed, &reference)?;
    candidate.submit(node, &installed, prepared, &reference, label, &BUDGET)
}
