//! Paired node acceptance for split and unified mixed-pool routes.

use super::{compare_bundle, load_pair, paired_cases, qualify_pair, DeveloperReplay, RUN_IDENTITY_FIELDS};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

const SPLIT_LANE: &str = "mixed-pool-route";
const UNIFIED_LANE: &str = "mixed-pool-route-unified";
const ROUTE_CASES: &[&str] = &[
    "mixed-route-forward-exact-input",
    "mixed-route-forward-exact-output",
    "mixed-route-reverse-exact-input",
    "mixed-route-reverse-exact-output",
];
const MISSING_FUNDING: &str = "mixed-route-missing-intermediate-funding";
const SETTLEMENT_FIELDS: &[&str] = &[
    "amounts",
    "maximum_input",
    "minimum_output",
    "wallet_before",
    "wallet_after",
    "intermediate_required",
    "crossings",
    "constant_product_successor",
    "concentrated_successor",
    "fresh_input_count",
    "fee_shannons",
];
const NODE_MEASUREMENTS: &[&str] = &["aggregate_dry_run_cycles", "tx_pool_cycles", "tx_pool_accepted", "fee_shannons"];

fn compare_node_cases<'a>(developer: &'a Value, architect: &Value) -> Result<BTreeMap<&'a str, &'a Value>> {
    let mut routes = BTreeMap::new();
    let mut rejected = false;
    for (developer, architect) in paired_cases(developer, architect)? {
        let name = developer["case"].as_str().context("missing case name")?;
        for field in [
            "case",
            "status",
            "transaction",
            "inputs",
            "raw_transaction_hash",
            "serialized_transaction_hash",
            "transaction_bytes",
            "witness_bytes",
            "signed",
        ] {
            ensure!(developer[field] == architect[field], "{name}: {field} differs");
        }
        let has_bundle = compare_bundle(developer, architect, name)?;
        let pool = &developer["node_admission"]["tx_pool"];
        let architect_pool = &architect["node_admission"]["tx_pool"];
        for field in NODE_MEASUREMENTS {
            ensure!(pool[*field] == architect_pool[*field], "{name}: node {field} differs");
        }
        if name == MISSING_FUNDING {
            ensure!(
                !rejected
                    && developer["status"] == "builder-rejected"
                    && developer["signed"] == false
                    && developer["transaction"].is_null()
                    && !has_bundle,
                "{name}: expected rejection before signing"
            );
            rejected = true;
            continue;
        }

        ensure!(
            developer["status"] == "node-committed"
                && developer["commitment"]["status"] == "committed"
                && architect["commitment"]["status"] == "committed",
            "{name}: missing committed node transaction"
        );
        let route = &developer["mixed_route"];
        let architect_route = &architect["mixed_route"];
        if ROUTE_CASES.contains(&name) {
            ensure!(
                has_bundle
                    && pool["tx_pool_accepted"] == true
                    && pool["tx_pool_cycles"].as_u64().is_some_and(|cycles| cycles > 0)
                    && route["fee_shannons"].is_u64()
                    && route["fee_shannons"] == pool["fee_shannons"]
                    && developer["transaction"].as_str().is_some_and(|tx| tx.starts_with("0x") && tx.len() > 2)
                    && developer["transaction_bytes"].as_u64().is_some_and(|bytes| bytes > 0)
                    && developer["witness_bytes"].as_u64().is_some_and(|bytes| bytes > 0),
                "{name}: incomplete signed settlement evidence"
            );
            for field in SETTLEMENT_FIELDS.iter().copied().chain(["legs", "range_funding", "tick_successor"]) {
                ensure!(!route[field].is_null() && route[field] == architect_route[field], "{name}: {field} differs");
            }
            ensure!(
                route["intermediate_required"].as_u64().is_some_and(|amount| amount > 0)
                    && route["wallet_before"][1].as_str().is_some()
                    && route["wallet_before"][1] == route["wallet_after"][1],
                "{name}: intermediate wallet balance differs"
            );
            ensure!(routes.insert(name, developer).is_none(), "{name}: duplicate mixed settlement");
        } else {
            ensure!(route.is_null() && architect_route.is_null(), "{name}: unexpected mixed settlement");
        }
    }
    ensure!(routes.len() == ROUTE_CASES.len() && rejected, "incomplete mixed settlements or missing-funding rejection");
    Ok(routes)
}

fn compare_architectures(split: &Value, unified: &Value, name: &str) -> Result<()> {
    let split = &split["mixed_route"];
    let unified = &unified["mixed_route"];
    for field in SETTLEMENT_FIELDS {
        ensure!(split[*field] == unified[*field], "{name}: {field} differs across receipt architectures");
    }
    for field in ["asset", "gross_input", "value"] {
        let expected = &split["range_funding"][field];
        ensure!(
            !expected.is_null() && expected == &unified["range_funding"][field],
            "{name}: funding {field} differs across receipt architectures"
        );
    }
    let split_legs = split["legs"].as_array().context("missing split route legs")?;
    let unified_legs = unified["legs"].as_array().context("missing unified route legs")?;
    ensure!(split_legs.len() == 2 && unified_legs.len() == 2, "{name}: expected two route legs");
    for (split, unified) in split_legs.iter().zip(unified_legs) {
        for field in ["amounts", "currencies"] {
            ensure!(
                !split[field].is_null() && split[field] == unified[field],
                "{name}: leg {field} differs across receipt architectures"
            );
        }
    }
    Ok(())
}

pub fn check(
    split_developer_dir: &Path,
    split_architect_dir: &Path,
    unified_developer_dir: &Path,
    unified_architect_dir: &Path,
    cellc: &Path,
) -> Result<()> {
    let (split_developer, split_architect) = load_pair(split_developer_dir, split_architect_dir)?;
    let (unified_developer, unified_architect) = load_pair(unified_developer_dir, unified_architect_dir)?;
    ensure!(
        split_developer["selected_lane"] == SPLIT_LANE && unified_developer["selected_lane"] == UNIFIED_LANE,
        "expected split and unified mixed-pool runs"
    );
    for field in RUN_IDENTITY_FIELDS {
        ensure!(split_developer[*field] == unified_developer[*field], "mixed-pool deployments differ in {field}");
    }
    let mut profile = unified_developer["profile_parameters"].clone();
    ensure!(
        split_developer["profile_parameters"]["lane"] == SPLIT_LANE && profile["lane"] == UNIFIED_LANE,
        "mixed-pool deployment fixture lanes differ from their reported lanes"
    );
    profile["lane"] = Value::String(SPLIT_LANE.to_owned());
    ensure!(split_developer["profile_parameters"] == profile, "mixed-pool deployment fixture parameters differ");

    let split = compare_node_cases(&split_developer, &split_architect)?;
    let unified = compare_node_cases(&unified_developer, &unified_architect)?;
    for name in ROUTE_CASES.iter().copied() {
        compare_architectures(split[name], unified[name], name)?;
    }
    qualify_pair(
        split_developer_dir,
        split_architect_dir,
        &split_developer,
        &split_architect,
        &split.into_values().collect::<Vec<_>>(),
        cellc,
        DeveloperReplay::Shared,
    )?;
    qualify_pair(
        unified_developer_dir,
        unified_architect_dir,
        &unified_developer,
        &unified_architect,
        &unified.into_values().collect::<Vec<_>>(),
        cellc,
        DeveloperReplay::Shared,
    )?;
    println!("split and unified mixed routes matched authenticated settlement for all {} cases", ROUTE_CASES.len());
    Ok(())
}
