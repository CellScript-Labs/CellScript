//! Bind a native pool drain, its payouts, and the staged release of the state Cell.

use super::{Backend, Design, Pool, Programs};
use crate::recipe_builder::{group_entry, transaction_cells, ComparedCandidate, RecipeBuilder};
use anyhow::{ensure, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::Input,
};
use ckb_types::core::TransactionView;

pub(super) fn drain(
    node: &Backend,
    programs: &Programs,
    pool: &Pool,
    design: Design,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let (inputs, outputs) = transaction_cells(&reference);
    let (root, state_outputs, wallet_outputs, fragments) = match design {
        Design::Staged => ("drain-native-pool", 1, 2, 3),
        Design::Atomic => ("retire-native-pool", 0, 2, 4),
    };
    ensure!(inputs.len() == 4 + fragments && outputs.len() == state_outputs + wallet_outputs, "invalid native pool drain layout");
    let mut recipe = RecipeBuilder::default();
    recipe.action(
        "pool",
        RecipeAction {
            inputs: vec!["state".into()],
            outputs: (state_outputs == 1).then(|| "marker".into()).into_iter().collect(),
            results: vec!["drained".into()],
            entry: Some(group_entry(&programs.pool, Input, "state", &pool.cells.controller)?),
            ..Default::default()
        },
        [inputs[0].clone()],
        outputs[..state_outputs].iter().cloned(),
    )?;
    let pool_result = RecipeRole::new("pool", "drained");
    for (name, offset, script) in [("native-reserve", 1, &pool.cells.native_reserve), ("token-reserve", 2, &pool.cells.token_reserve)]
    {
        recipe.action(
            name,
            RecipeAction {
                inputs: vec!["reserve".into()],
                results: vec!["released".into()],
                requires: vec![pool_result.clone()],
                entry: Some(group_entry(&programs.reserve, Input, "reserve", script)?),
                ..Default::default()
            },
            [inputs[offset].clone()],
            [],
        )?;
    }
    recipe.action(
        "minimum-shares",
        RecipeAction {
            inputs: vec!["shares".into()],
            results: vec!["burned".into()],
            requires: vec![pool_result.clone()],
            entry: Some(group_entry(&programs.lp, Input, "shares", &pool.cells.lp)?),
            ..Default::default()
        },
        [inputs[3].clone()],
        [],
    )?;
    let mut minimum_lock = group_entry(&programs.minimum, Input, "shares", &pool.cells.minimum)?;
    minimum_lock.slot_action = Some("minimum-shares".into());
    recipe.action(
        "minimum-share-holder",
        RecipeAction {
            results: vec!["released".into()],
            requires: vec![RecipeRole::new("minimum-shares", "burned")],
            entry: Some(minimum_lock),
            ..Default::default()
        },
        [],
        [],
    )?;
    let mut asset = group_entry(&programs.asset, Input, "reserve", &pool.cells.token)?;
    asset.slot_action = Some("token-reserve".into());
    recipe.action(
        "wallet",
        RecipeAction {
            inputs: (1..=fragments).map(|index| format!("funding-{index}")).collect(),
            outputs: vec!["tokens".into(), "change".into()],
            requires: vec![
                pool_result,
                RecipeRole::new("native-reserve", "released"),
                RecipeRole::new("token-reserve", "released"),
                RecipeRole::new("minimum-share-holder", "released"),
            ],
            entry: Some(asset),
            ..Default::default()
        },
        inputs[4..].iter().cloned(),
        outputs[state_outputs..].iter().cloned(),
    )?;
    recipe.action(
        root,
        RecipeAction {
            children: ["pool", "native-reserve", "token-reserve", "minimum-shares", "minimum-share-holder", "wallet"]
                .map(str::to_owned)
                .into(),
            ..Default::default()
        },
        [],
        [],
    )?;
    recipe.compare_reference(node, root, RecipeRole::new("wallet", "change"), reference)
}

pub(super) fn release(node: &Backend, programs: &Programs, pool: &Pool, reference: TransactionView) -> Result<ComparedCandidate> {
    let (inputs, outputs) = transaction_cells(&reference);
    let [marker, funding] = inputs.as_slice() else { anyhow::bail!("state release requires the drain marker and wallet funding") };
    let [refund] = outputs.as_slice() else { anyhow::bail!("state release requires an exact refund") };
    let mut recipe = RecipeBuilder::default();
    recipe.action(
        "pool",
        RecipeAction {
            inputs: vec!["marker".into()],
            results: vec!["released".into()],
            entry: Some(group_entry(&programs.pool, Input, "marker", &pool.cells.controller)?),
            ..Default::default()
        },
        [marker.clone()],
        [],
    )?;
    recipe.action(
        "wallet",
        RecipeAction {
            inputs: vec!["funding".into()],
            outputs: vec!["refund".into()],
            requires: vec![RecipeRole::new("pool", "released")],
            ..Default::default()
        },
        [funding.clone()],
        [refund.clone()],
    )?;
    let root = "release-native-pool-state";
    recipe.action(root, RecipeAction { children: vec!["pool".into(), "wallet".into()], ..Default::default() }, [], [])?;
    recipe.compare_reference(node, root, RecipeRole::new("wallet", "refund"), reference)
}
