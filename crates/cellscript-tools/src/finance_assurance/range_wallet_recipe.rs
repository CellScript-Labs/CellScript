//! Verify the signed Recipe projections for wallet transcripts and funded genesis.

use super::claim_swap_batch::{compare_case, compare_recipe};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::recipe::{Recipe, RecipeRole};
use serde_json::Value;

pub(super) const INDEPENDENT_WALLETS: &str = "concentrated-two-independent-wallets";
pub(super) const FUNDED_GENESIS: &str = "funded-genesis-atomic";
pub(super) const WALLET_SWAPS: &[&str] = &["concentrated-same-wallet-two-pool-batch", "concentrated-same-pool-swaps-and-donations"];
const SOURCE: &str = "finance_node/concentrated_wallet_recipe.rs";

pub(super) fn enabled(run: &Value) -> bool {
    run["application_compiled_source_hashes"][SOURCE].is_string()
}

fn projection(dev: &Value, arc: &Value, root: &str, types: usize) -> Result<Recipe> {
    let name = dev["case"].as_str().context("missing range wallet case")?;
    compare_recipe(dev, arc, name, types, 0)?;
    let recipe: Recipe = serde_json::from_value(dev["recipe"]["definition"].clone())?;
    ensure!(recipe.roots == [root], "{name}: wrong Recipe root");
    Ok(recipe)
}

pub(super) fn check_order(dev: &Value, arc: &Value, operations: &[&str]) -> Result<()> {
    let recipe = projection(dev, arc, "settle-ordered-wallets", 2)?;
    let mut previous = Vec::new();
    for (index, operation) in operations.iter().enumerate() {
        let name = format!("operation-{index:02}-{operation}");
        let action = recipe.actions.get(&name).with_context(|| format!("missing ordered Recipe Action {name}"))?;
        ensure!(action.requires == previous && action.results == ["posting"], "Recipe does not preserve the wallet posting order");
        previous = vec![RecipeRole::new(name, "posting")];
    }
    ensure!(
        recipe.actions.keys().filter(|name| name.starts_with("operation-")).count() == operations.len()
            && recipe.actions.get("pool").is_some_and(|pool| pool.requires == previous),
        "pool successor does not require the complete signed wallet transcript"
    );
    Ok(())
}

pub(super) fn check_swap(dev: &Value, arc: &Value, name: &str) -> Result<()> {
    ensure!(compare_case(dev, arc, name)?, "{name}: missing committed wallet swap bundle");
    match name {
        "concentrated-same-wallet-two-pool-batch" => {
            projection(dev, arc, "settle-wallet-across-two-pools", 4)?;
            Ok(())
        }
        "concentrated-same-pool-swaps-and-donations" => check_order(dev, arc, &["donate", "swap", "donate", "swap", "donate"]),
        _ => anyhow::bail!("unrecognized concentrated wallet settlement {name}"),
    }
}

pub(super) fn check_genesis(dev: &Value, arc: &Value) -> Result<()> {
    let recipe = projection(dev, arc, "funded-pool-genesis", 2)?;
    ensure!(
        recipe.actions.get("position").is_some_and(|action| action.requires == [RecipeRole::new("pool", "state")])
            && recipe.actions.get("wallet").is_some_and(|action| action.requires == [RecipeRole::new("position", "position")]),
        "funded genesis does not bind the funded Position to the created pool and the wallet refund"
    );
    Ok(())
}
