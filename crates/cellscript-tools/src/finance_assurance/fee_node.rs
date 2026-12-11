//! Compare signed governed fee settlements under both assurance modes.

use super::{compare_bundle, execution_observation, load_pair, paired_cases, qualify_pair, DeveloperReplay};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

#[path = "range_fee_node.rs"]
mod range;
#[path = "native_fee_recipe.rs"]
mod recipe;
pub(super) use range::check_extension_campaign;

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path, require_live_claims: bool) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    if matches!(
        developer["selected_lane"].as_str(),
        Some(
            "concentrated-governed-fees"
                | "concentrated-protocol-treasury"
                | "concentrated-independent-treasury"
                | "concentrated-protocol-claims"
                | "concentrated-independent-claims"
                | "concentrated-extension-type"
                | "concentrated-extension-child"
                | "concentrated-claim-extension-type"
                | "concentrated-claim-extension-child"
                | "concentrated-extension-pair-type"
                | "concentrated-extension-pair-child"
                | "concentrated-mixed-extension-type"
                | "concentrated-mixed-extension-child"
        )
    ) {
        ensure!(
            !require_live_claims
                || matches!(
                    developer["selected_lane"].as_str(),
                    Some("concentrated-protocol-claims" | "concentrated-independent-claims")
                ),
            "this concentrated fee lane lacks live Claim payouts"
        );
        return range::check(developer_dir, architect_dir, &developer, &architect, cellc);
    }
    let extension = match developer["selected_lane"].as_str() {
        Some("fee-extension") => true,
        Some("fee-treasury") => false,
        _ => bail!("expected a governed fee lane"),
    };
    let mut route_coverage = BTreeMap::<&str, (usize, usize, usize)>::new();
    let mut claim_ledgers = BTreeMap::<&str, BTreeMap<&str, Value>>::new();
    let mut settlements = Vec::new();
    let mut recipe_counts = BTreeMap::<&str, usize>::new();
    let uses_recipe = developer["application_compiled_source_hashes"][recipe::SOURCE].is_string();
    for (developer, architect) in paired_cases(&developer, &architect)? {
        let name = developer["case"].as_str().context("missing fee-extension case name")?;
        let route = developer["fee_route"].as_str().context("missing fee route")?;
        ensure!(
            execution_observation(developer.clone()) == execution_observation(architect.clone()),
            "{route}/{name}: signed bytes or node observations differ"
        );
        let has_bundle = compare_bundle(developer, architect, name)?;
        if uses_recipe && recipe::check_pair(name, developer, architect, extension)? {
            *recipe_counts.entry(route).or_default() += 1;
        }
        if require_live_claims && let Some(ledger) = validate_claim_case(developer, name).with_context(|| format!("{route}/{name}"))? {
            ensure!(
                claim_ledgers.entry(route).or_default().insert(name, ledger).is_none(),
                "duplicate indexed fee claim in {route}/{name}"
            );
        }
        let (committed, rejected, bundled) = route_coverage.entry(route).or_default();
        match developer["status"].as_str() {
            Some("node-committed") => {
                ensure!(
                    developer["transaction"].as_str().is_some_and(|bytes| bytes.starts_with("0x") && bytes.len() > 2)
                        && developer["node_admission"]["tx_pool"]["cycles"].is_string(),
                    "{route}/{name}: missing signed transaction or node cycles"
                );
                *committed += 1;
                if has_bundle {
                    *bundled += 1;
                    settlements.push(developer);
                }
            }
            Some("node-dry-run-rejected") => {
                ensure!(
                    !has_bundle
                        && developer["rejection_stage"] == "actual-node-script-execution"
                        && developer["submitted"] == false
                        && developer["transaction"].as_str().is_some_and(|bytes| bytes.starts_with("0x") && bytes.len() > 2)
                        && developer["expected_verifier_code_hashes"].as_array().is_some_and(|hashes| !hashes.is_empty()),
                    "{route}/{name}: missing signed verifier rejection"
                );
                *rejected += 1;
            }
            Some("matched") => ensure!(!has_bundle, "{route}/{name}: observation unexpectedly admitted a bundle"),
            _ => bail!("{route}/{name}: unexpected case status"),
        }
    }
    let expected = if extension { (16, 6, 11) } else { (15, 5, 11) };
    ensure!(
        route_coverage == BTreeMap::from([("child", expected), ("state-type", expected)]),
        "incomplete fee route coverage (committed, rejected, bundled): {route_coverage:?}"
    );
    if uses_recipe {
        let expected = if extension { 9 } else { 8 };
        ensure!(
            recipe_counts == BTreeMap::from([("child", expected), ("state-type", expected)]),
            "incomplete native fee Recipe coverage: {recipe_counts:?}"
        );
    }
    if require_live_claims {
        let child = claim_ledgers.get("child").context("missing child-route fee claims")?;
        ensure!(
            child.len() == if extension { 7 } else { 2 } && Some(child) == claim_ledgers.get("state-type"),
            "fee claims differ across callback routes or the indexed ledger is incomplete"
        );
    }
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &settlements, cellc, DeveloperReplay::Shared)
}

pub fn compare_concentrated_custody(
    in_pool_developer: &Path,
    in_pool_architect: &Path,
    independent_developer: &Path,
    independent_architect: &Path,
    cellc: &Path,
    solvency_output: Option<&Path>,
) -> Result<()> {
    let (in_pool, in_pool_review) = load_pair(in_pool_developer, in_pool_architect)?;
    let (independent, independent_review) = load_pair(independent_developer, independent_architect)?;
    ensure!(
        matches!(
            (in_pool["selected_lane"].as_str(), independent["selected_lane"].as_str()),
            (Some("concentrated-protocol-treasury"), Some("concentrated-independent-treasury"))
                | (Some("concentrated-protocol-claims"), Some("concentrated-independent-claims"))
        ),
        "expected matching in-pool and independent custody lanes"
    );
    let mut solvency = super::solvency::treasury::compare(&in_pool, &independent)?;
    range::check(in_pool_developer, in_pool_architect, &in_pool, &in_pool_review, cellc)?;
    range::check(independent_developer, independent_architect, &independent, &independent_review, cellc)?;
    range::compare_custody(&in_pool, &independent)?;
    if let Some(destination) = solvency_output {
        let digest = |directory: &Path| -> Result<String> {
            let bytes = std::fs::read(directory.join("finance-node-report.json"))?;
            Ok(super::hex0x(&super::ckb_blake2b256(&bytes)?))
        };
        solvency["archive_blake2b"] = json!({
            "in_pool":{"compiled":digest(in_pool_developer)?,"independent":digest(in_pool_architect)?},
            "independent":{"compiled":digest(independent_developer)?,"independent":digest(independent_architect)?}});
        std::fs::write(destination, serde_json::to_vec_pretty(&solvency)?)
            .with_context(|| format!("write treasury solvency report {}", destination.display()))?;
    }
    let checkpoints = solvency["checkpoints"].as_array().context("missing custody checkpoints")?.len();
    println!("Reconciled {checkpoints} signed custody checkpoints across both architectures");
    Ok(())
}

pub fn compare_concentrated_extension(
    type_developer: &Path,
    type_architect: &Path,
    child_developer: &Path,
    child_architect: &Path,
    cellc: &Path,
) -> Result<()> {
    let (type_route, type_review) = load_pair(type_developer, type_architect)?;
    let (child_route, child_review) = load_pair(child_developer, child_architect)?;
    ensure!(
        matches!(
            (type_route["selected_lane"].as_str(), child_route["selected_lane"].as_str()),
            (Some("concentrated-extension-type"), Some("concentrated-extension-child"))
                | (Some("concentrated-claim-extension-type"), Some("concentrated-claim-extension-child"))
                | (Some("concentrated-extension-pair-type"), Some("concentrated-extension-pair-child"))
                | (Some("concentrated-mixed-extension-type"), Some("concentrated-mixed-extension-child"))
        ),
        "expected the Type and child extension lanes"
    );
    range::check(type_developer, type_architect, &type_route, &type_review, cellc)?;
    range::check(child_developer, child_architect, &child_route, &child_review, cellc)?;
    range::compare_extension(&type_route, &child_route)
}

fn validate_claim_case(case: &Value, name: &str) -> Result<Option<Value>> {
    let kind = match name {
        "fee-treasury-partial-collection" | "fee-treasury-final-collection" => "ProtocolState",
        "fee-extension-prefund-independent-vaults" | "fee-extension-withdraw-owned-liability" => "ExtensionState",
        _ if case["extension_settlement"].is_object() => {
            let snapshot = &case["extension_settlement"]["fee_claim"];
            let before = validate_snapshot(snapshot, "ExtensionState")?;
            validate_inputs(snapshot, case, 10)?;
            let trade = &case["extension_settlement"];
            return Ok(Some(json!({
                "before":before,"after":amounts(&trade["vault_balances"])?, "wallet":amounts(&trade["wallet_balances"])?,
                "gross":trade["gross"],"received":trade["received"],"protocol_cut":trade["protocol_cut"],
            })));
        }
        _ => return Ok(None),
    };
    let evidence = &case["fee_claim"];
    let before = &evidence["before"];
    let after = &evidence["after"];
    let opening = validate_snapshot(before, kind)?;
    let closing = validate_snapshot(after, kind)?;
    validate_inputs(before, case, 1)?;
    let hash = case["raw_transaction_hash"].as_str().context("missing committed fee transaction hash")?;
    for (index, observed) in points(after).into_iter().enumerate() {
        let expected = format!("{hash}{}", hex::encode((index as u32).to_le_bytes()));
        ensure!(observed.as_str() == Some(expected.as_str()), "fee claim successor mismatch");
    }
    ensure!(
        evidence["previous_quote_stale"] == true
            && after["resumed"] == true
            && after["fetched_blocks"].as_u64().is_some_and(|amount| amount > 0)
            && before["pool"] == after["pool"]
            && before["assets"] == after["assets"]
            && before["claimant"] == after["claimant"],
        "missing fee claim continuity or stale-quote evidence"
    );
    if name == "fee-extension-prefund-independent-vaults" {
        ensure!(evidence["paid"].is_null() && opening == [0, 0] && closing == [200_000, 10], "extension prefunding differs");
        return Ok(Some(json!({"before":opening,"after":closing,"paid":null})));
    }
    let paid = amounts(&evidence["paid"])?;
    ensure!(
        paid != [0, 0] && (0..2).all(|slot| opening[slot].checked_sub(paid[slot]) == Some(closing[slot])),
        "payout did not reduce each liability exactly"
    );
    if name == "fee-extension-withdraw-owned-liability" {
        let prior = &evidence["protocol"]["before"];
        let next = &evidence["protocol"]["after"];
        ensure!(
            validate_snapshot(prior, "ProtocolState")? == validate_snapshot(next, "ProtocolState")?
                && points(prior) == points(next)
                && prior["claimant"] == next["claimant"]
                && prior["claimant"] != before["claimant"]
                && closing == [0, 0],
            "extension withdrawal changed the protocol's independent claim"
        );
    }
    if name == "fee-treasury-final-collection" {
        ensure!(closing == [0, 0], "final protocol collection left a claim");
    }
    Ok(Some(json!({"before":opening,"after":closing,"paid":paid})))
}

fn amounts(value: &Value) -> Result<[u64; 2]> {
    let values = value.as_array().context("missing two fee amounts")?;
    ensure!(values.len() == 2, "expected two fee amounts");
    Ok([values[0].as_u64().context("invalid native fee amount")?, values[1].as_u64().context("invalid token fee amount")?])
}

fn points(snapshot: &Value) -> [&Value; 3] {
    [&snapshot["state"]["out_point"], &snapshot["vaults"][0]["out_point"], &snapshot["vaults"][1]["out_point"]]
}

fn validate_inputs(snapshot: &Value, case: &Value, base: usize) -> Result<()> {
    for (offset, point) in points(snapshot).into_iter().enumerate() {
        ensure!(point == &case["inputs"][base + offset]["out_point"], "fee claim did not authorize the exact input");
    }
    Ok(())
}

fn validate_snapshot(snapshot: &Value, kind: &str) -> Result<[u64; 2]> {
    let balances = amounts(&snapshot["amounts"])?;
    let occupied = amounts(&snapshot["occupied_shannons"])?;
    let native = snapshot["vaults"][0]["capacity"].as_u64().context("missing native fee vault capacity")?;
    ensure!(
        snapshot["kind"] == kind
            && snapshot["assets"][0] == format!("0x{:064x}", 0)
            && snapshot["assets"][1].as_str().is_some_and(|asset| asset != format!("0x{:064x}", 0))
            && snapshot["claimant"].is_string()
            && snapshot["block_number"].is_u64()
            && native.checked_sub(occupied[0]) == Some(balances[0])
            && snapshot["vaults"][1]["capacity"].as_u64().is_some_and(|capacity| capacity >= occupied[1])
            && points(snapshot).iter().all(|point| point.as_str().is_some_and(|id| id.len() == 74)),
        "invalid scoped fee claim or vault backing"
    );
    Ok(balances)
}
