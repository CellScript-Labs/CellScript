//! Verify automatic tick recovery and the matched wallet-signed swaps.

use super::{compare_bundle, load_pair, paired_cases, qualify_pair, DeveloperReplay};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

const TRADES: [&str; 2] = ["concentrated-swap-up-to-empty-range", "concentrated-swap-down-from-empty-range"];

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

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    let lane = developer["selected_lane"].as_str().context("missing concentrated lane")?;
    ensure!(matches!(lane, "concentrated-pool" | "concentrated-unified"), "expected a concentrated settlement lane");
    let dev_swaps = verify_recovery(&developer)?;
    let arc_swaps = verify_recovery(&architect)?;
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
        if TRADES.contains(&name) {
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
            ensure!(settlements.insert(name, developer).is_none(), "{name}: duplicate tick recovery trade");
        }
    }
    ensure!(settlements.len() == TRADES.len(), "missing committed tick recovery trades");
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
