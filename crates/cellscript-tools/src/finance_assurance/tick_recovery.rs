//! Verify automatic tick recovery and the matched wallet-signed swaps.

use super::{compare_bundle, load_pair, paired_cases, qualify_pair, DeveloperReplay};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

#[path = "concentrated_price_policy.rs"]
mod price_policy;

const TRADES: [&str; 2] = ["concentrated-swap-up-to-empty-range", "concentrated-swap-down-from-empty-range"];
const COLLECTIONS: [&str; 4] = [
    "concentrated-partial-fees-second-owner",
    "concentrated-collect-second-owner",
    "concentrated-collect-first-owner",
    "concentrated-recipient-collects-retired-fees",
];

fn verify_recovery(report: &Value) -> Result<&[Value]> {
    let swaps = report["concentrated_pools"]["first_position"]["shared_range"]["swap_settlement"]
        .as_array()
        .context("missing tick recovery observations")?;
    let [cold, warm] = swaps.as_slice() else {
        anyhow::bail!("expected a cold quote followed by a resumed quote");
    };
    ensure!(
        cold["case"] == TRADES[0]
            && cold["cold_replay_windows"].as_u64().is_some_and(|windows| windows > 1)
            && cold["checkpoint_recovery"]["resumed_from"].is_null()
            && warm["case"] == TRADES[1]
            && warm["checkpoint_recovery"]["resumed_from"].is_object(),
        "missing bounded cold and warm quote evidence"
    );
    let cache_healthy = |cache: &Value| cache["cache_errors"].as_array().is_some_and(Vec::is_empty);
    for swap in swaps {
        ensure!(
            cache_healthy(&swap["checkpoint_recovery"])
                && cache_healthy(&swap["successor_checkpoint_recovery"])
                && swap["successor_checkpoint_recovery"]["resumed_from"].is_object(),
            "missing verified successor recovery"
        );
    }

    let reorg = &warm["reorganization"];
    for (check, reason) in [
        ("cache_skipped_state", "inactive-state"),
        ("cache_corruption", "unreadable"),
        ("cache_rollback", "future-tip"),
        ("cache_reinclusion", "non-canonical-tip"),
    ] {
        let recovery = &reorg[check];
        ensure!(
            cache_healthy(recovery)
                && recovery["resumed_from"].is_object()
                && recovery["rejected"].as_array().is_some_and(|items| items.iter().any(|item| item[1] == reason)),
            "missing recovery from {reason}"
        );
    }
    ensure!(
        reorg["replacement_tip"].is_string()
            && reorg["replacement_tip"] != reorg["original_tip"]
            && reorg["replacement_root"] == warm["tick_root"]
            && reorg["rejects_skipped_spend"] == true
            && reorg["rejects_replaced_inclusion"] == true,
        "incomplete confirmed branch replacement evidence"
    );
    Ok(swaps)
}

pub fn check(
    developer_dir: &Path,
    architect_dir: &Path,
    cellc: &Path,
    require_position_fee_quotes: bool,
    require_price_policy: bool,
    require_price_checkpoints: bool,
) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    let lane = developer["selected_lane"].as_str().context("missing concentrated lane")?;
    ensure!(matches!(lane, "concentrated-pool" | "concentrated-unified"), "expected a concentrated settlement lane");
    let dev_swaps = verify_recovery(&developer)?;
    let arc_swaps = verify_recovery(&architect)?;
    if require_price_policy || require_price_checkpoints {
        price_policy::check(developer_dir, architect_dir, &developer, &architect, dev_swaps, arc_swaps)?;
    }
    if require_price_checkpoints {
        price_policy::check_recovery(&developer, dev_swaps)?;
        price_policy::check_recovery(&architect, arc_swaps)?;
    }
    for (dev, arc) in dev_swaps.iter().zip(arc_swaps) {
        for field in [
            "case",
            "pay_in",
            "receive",
            "crossings",
            "route_quote_amounts",
            "cold_replay_windows",
            "tick_root",
            "replayed_state",
            "initialized_ticks",
            "occupied_shannons",
            "receipt_capacity_refund",
        ] {
            ensure!(!dev[field].is_null() || field == "cold_replay_windows", "missing tick recovery {field}");
            ensure!(dev[field] == arc[field], "tick recovery {field} differs across assurance modes");
        }
    }
    let mut settlements = BTreeMap::new();
    let uses_wallet_recipe = super::range_wallet_recipe::enabled(&developer);
    let mut wallet_settlements = BTreeMap::new();
    let mut collections = BTreeMap::new();
    for (developer, architect) in paired_cases(&developer, &architect)? {
        let name = developer["case"].as_str().context("missing concentrated case name")?;
        for field in [
            "case",
            "status",
            "transaction",
            "inputs",
            "raw_transaction_hash",
            "serialized_transaction_hash",
            "transaction_bytes",
            "witness_bytes",
        ] {
            ensure!(developer[field] == architect[field], "{name}: {field} differs");
        }
        let has_bundle = compare_bundle(developer, architect, name)?;
        if uses_wallet_recipe && name == super::range_wallet_recipe::INDEPENDENT_WALLETS {
            ensure!(has_bundle && developer["status"] == "node-committed", "missing signed two-wallet settlement");
            super::range_wallet_recipe::check_order(developer, architect, &["swap", "swap"])?;
            ensure!(wallet_settlements.insert(name, developer).is_none(), "duplicate two-wallet settlement");
        } else if uses_wallet_recipe && super::range_wallet_recipe::WALLET_SWAPS.contains(&name) {
            super::range_wallet_recipe::check_swap(developer, architect, name)?;
            ensure!(wallet_settlements.insert(name, developer).is_none(), "{name}: duplicate wallet swap settlement");
        }
        let is_collection = require_position_fee_quotes && COLLECTIONS.contains(&name);
        if TRADES.contains(&name) || is_collection {
            ensure!(
                has_bundle
                    && developer["status"] == "node-committed"
                    && developer["commitment"]["status"] == "committed"
                    && architect["commitment"]["status"] == "committed",
                "{name}: missing settled ProtocolBundle evidence"
            );
            for field in ["aggregate_dry_run_cycles", "tx_pool_cycles", "fee_shannons"] {
                let measure = &developer["node_admission"]["tx_pool"][field];
                ensure!(measure.is_u64() && measure == &architect["node_admission"]["tx_pool"][field], "{name}: {field} differs");
            }
            ensure!(settlements.insert(name, developer).is_none(), "{name}: duplicate tick recovery settlement");
        }
        if is_collection {
            let left = verify_collection(developer, name)?;
            let right = verify_collection(architect, name)?;
            for (key, value) in left.as_object().context("missing Position fee quote")? {
                if key != "quote_block" {
                    ensure!(value == &right[key], "{name}: quoted {key} differs across assurance modes");
                }
            }
            ensure!(collections.insert(name, left).is_none(), "{name}: duplicate Position collection quote");
        }
    }
    ensure!(
        settlements.len() == TRADES.len() + if require_position_fee_quotes { COLLECTIONS.len() } else { 0 },
        "missing committed tick recovery settlements"
    );
    if require_position_fee_quotes {
        let partial = collections[COLLECTIONS[0]];
        let remainder = collections[COLLECTIONS[1]];
        let other = collections[COLLECTIONS[2]];
        let retired = collections[COLLECTIONS[3]];
        ensure!(
            partial["fees"] == serde_json::json!([50, 0])
                && partial["remaining"] == serde_json::json!([75, 250])
                && remainder["position_type"] == partial["position_type"]
                && remainder["owner"] == partial["owner"]
                && remainder["predecessors"][3] == partial["position_out_point"]
                && remainder["available"] == partial["remaining"]
                && remainder["fraction_q64"] == partial["fraction_q64"]
                && remainder["remaining"] == serde_json::json!([0, 0])
                && other["owner"] != partial["owner"]
                && other["position_type"] != partial["position_type"]
                && other["range"] == partial["range"]
                && retired["position_type"] == other["position_type"]
                && retired["owner"] != other["owner"]
                && retired["liquidity"] == 0
                && retired["remaining"] == serde_json::json!([0, 0]),
            "missing partial, same-range, or retired Position fee continuity"
        );
    }
    if uses_wallet_recipe {
        ensure!(
            wallet_settlements.len() == super::range_wallet_recipe::WALLET_SWAPS.len() + 1,
            "missing committed concentrated wallet Recipes"
        );
        settlements.extend(wallet_settlements);
    }
    qualify_pair(
        developer_dir,
        architect_dir,
        &developer,
        &architect,
        &settlements.into_values().collect::<Vec<_>>(),
        cellc,
        DeveloperReplay::Shared,
    )
}

fn verify_collection<'a>(case: &'a Value, name: &str) -> Result<&'a Value> {
    let quote = &case["position_fee_quote"];
    let points = quote["predecessors"].as_array().context("missing Position fee predecessors")?;
    let successors = quote["successors"].as_array().context("missing Position fee successors")?;
    let raw = case["raw_transaction_hash"].as_str().context("missing committed Position fee transaction")?;
    ensure!(points.len() == 4 && successors.len() == 4, "{name}: incomplete Position fee Cell roles");
    for (slot, (before, after)) in points.iter().zip(successors).enumerate() {
        let successor = format!("{raw}{}", hex::encode((slot as u32).to_le_bytes()));
        ensure!(
            before == &case["inputs"][slot]["out_point"] && after.as_str() == Some(successor.as_str()),
            "{name}: quote does not bind the committed Position fee Cell role at {slot}"
        );
    }
    for slot in 0..2 {
        let amount = |field| quote[field][slot].as_u64().context("missing Position fee amount");
        ensure!(
            amount("available")?.checked_sub(amount("fees")?) == Some(amount("remaining")?),
            "{name}: Position fee liability does not reconcile"
        );
    }
    ensure!(
        quote["owner"].is_string()
            && quote["root"].is_string()
            && quote["quote_block"].is_string()
            && quote["proof_bytes"] == 1026
            && quote["position_out_point"] == quote["successors"][3]
            && quote["previous_quote_stale"] == true
            && quote["overcollection_rejected_before_signing"] == true
            && quote["resumed_cell_index"] == true
            && quote["resumed_tick_index"] == true,
        "{name}: incomplete freshness or verified Position fee quote"
    );
    Ok(quote)
}
