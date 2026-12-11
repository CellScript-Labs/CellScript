//! Paired source and independent admission for the inventory quote lanes.

use super::{compare_bundle, load_pair, paired_cases, qualify_pair, DeveloperReplay};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

const DELIVERIES: &[&str] = &["direct", "child", "receipt"];
const MODES: &[u64] = &[1, 2, 10, 11];

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    if developer["selected_lane"] == "inventory-return-deltas" {
        return super::inventory_returns::check(developer_dir, architect_dir, &developer, &architect, cellc);
    }
    if developer["selected_lane"] == "inventory-shares" {
        return super::inventory_shares::check(developer_dir, architect_dir, &developer, &architect, cellc);
    }
    if developer["selected_lane"] == "inventory-deferred-rebates" {
        return super::inventory_deferred::check(developer_dir, architect_dir, &developer, &architect, cellc);
    }
    if developer["selected_lane"] == "inventory-permission-updates" {
        return super::inventory_governed::check(developer_dir, architect_dir, &developer, &architect, cellc);
    }
    ensure!(developer["selected_lane"] == "inventory-settlement", "expected the inventory-settlement lane");
    let mut settlements = BTreeMap::new();
    let mut rejections = BTreeMap::new();
    for (developer, architect) in paired_cases(&developer, &architect)? {
        let name = developer["case"].as_str().context("missing inventory case name")?;
        for field in [
            "case",
            "status",
            "transaction",
            "raw_transaction_hash",
            "serialized_transaction_hash",
            "inputs",
            "transaction_bytes",
            "witness_bytes",
            "capacity",
            "inventory_settlement",
            "expected_verifier_code_hashes",
            "rejection_stage",
            "submitted",
        ] {
            ensure!(developer[field] == architect[field], "{name}: {field} differs");
        }
        for field in ["estimate_cycles", "tx_pool"] {
            ensure!(developer["node_admission"][field] == architect["node_admission"][field], "{name}: node {field} differs");
        }
        let has_bundle = compare_bundle(developer, architect, name)?;
        let snapshot = &developer["inventory_route"];
        let candidate = &architect["inventory_route"];
        if !snapshot.is_null() {
            let without_tip = |record: &Value| {
                let mut value = record.clone();
                if let Some(reference) = value["reference"].as_object_mut() {
                    reference.remove("tip");
                }
                value
            };
            ensure!(without_tip(snapshot) == without_tip(candidate), "{name}: authenticated quote differs");
            let pool = &developer["node_admission"]["tx_pool"];
            ensure!(
                has_bundle
                    && developer["status"] == "node-committed"
                    && pool["cycles"]
                        .as_str()
                        .and_then(|cycles| cycles.strip_prefix("0x"))
                        .and_then(|cycles| u64::from_str_radix(cycles, 16).ok())
                        .is_some_and(|cycles| cycles > 0)
                    && pool["cycles"] == developer["node_admission"]["estimate_cycles"]["cycles"]
                    && pool["fee"].is_string()
                    && developer["commitment"]["status"] == "committed"
                    && architect["commitment"]["status"] == "committed"
                    && snapshot["reference"]["confirmed"] == true,
                "{name}: missing signed settlement evidence"
            );
            ensure!(settlements.insert(name, developer).is_none(), "{name}: duplicate inventory quote");
        } else {
            ensure!(candidate.is_null(), "{name}: Architect has an unmatched quote");
        }
        if developer["status"] == "node-dry-run-rejected" {
            ensure!(
                developer["rejection_stage"] == "actual-node-script-execution"
                    && developer["submitted"] == false
                    && developer["expected_verifier_code_hashes"].as_array().is_some_and(|hashes| !hashes.is_empty()),
                "{name}: missing expected verifier rejection evidence"
            );
            ensure!(rejections.insert(name, developer).is_none(), "{name}: duplicate verifier rejection");
        }
    }

    ensure!(settlements.len() == DELIVERIES.len() * MODES.len(), "missing inventory settlement");
    ensure!(rejections.len() == 20, "missing inventory verifier rejection");
    let mut replay = Vec::new();
    for mode in MODES {
        let label = |delivery| format!("inventory-live-{delivery}-mode-{mode}");
        let direct = settlements.get(label("direct").as_str()).context("missing direct inventory quote")?;
        for delivery in DELIVERIES.iter().copied() {
            let name = label(delivery);
            let case = settlements.get(name.as_str()).with_context(|| format!("missing {name}"))?;
            let route = &case["inventory_route"];
            let ledger = &case["inventory_settlement"];
            ensure!(
                route["delivery"] == delivery
                    && (route["callback"].is_null() == (delivery == "direct"))
                    && route["book"] == case["inputs"][0]["out_point"]
                    && route["configuration"] == case["inputs"][11]["out_point"]
                    && route["authority"] == case["inputs"][12]["out_point"]
                    && route["extension_vault"] == case["inputs"][9 + usize::from(matches!(mode, 2 | 11))]["out_point"]
                    && route["amounts"][0] == ledger["quote"][5]
                    && route["amounts"][1] == ledger["quote"][4],
                "{name}: quote does not bind the actual inventory inputs and settlement"
            );
            let checks = route["checks"].as_array().context("missing inventory quote rejection checks")?;
            ensure!(checks.iter().any(|check| check == "spent-quote-rejected"), "{name}: missing spent quote check");
            for (checked_mode, check) in [
                (1, "mismatched-predecessor-rejected"),
                (2, "rebate-without-backing-rejected"),
                (10, "charge-above-policy-cap-rejected"),
            ] {
                if *mode == checked_mode {
                    ensure!(checks.iter().any(|result| result == check), "{name}: missing {check}");
                }
            }
            for field in ["quote", "asset_balances_in_slot_order"] {
                ensure!(ledger[field] == direct["inventory_settlement"][field], "{name}: {field} differs across delivery paths");
            }
            for kind in ["amounts", "gross_debit", "wallet_delta", "fee_bps", "limit", "specified"] {
                ensure!(route[kind] == direct["inventory_route"][kind], "{name}: quote {kind} differs across delivery paths");
            }
            ensure!(
                rejections.contains_key(format!("{name}-reject-principal-diversion").as_str()),
                "{name}: missing principal rejection"
            );
            if *mode == 10 {
                for reason in ["unbound-authority", "debit-cap"] {
                    ensure!(rejections.contains_key(format!("{name}-reject-{reason}").as_str()), "{name}: missing {reason} rejection");
                }
            }
            replay.push(*case);
        }
    }
    for case in ["inventory-child-reject-dependency-substitution", "inventory-receipt-reject-operation-substitution"] {
        ensure!(rejections.contains_key(case), "missing {case}");
    }
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &replay, cellc, DeveloperReplay::Shared)
}
