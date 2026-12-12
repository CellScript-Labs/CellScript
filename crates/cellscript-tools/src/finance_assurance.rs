//! Paired Developer and Architect admission for finance node experiments.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};

use anyhow::{ensure, Context, Result};
use ckb_types::packed;
use serde_json::Value;

use crate::crypto::{ckb_blake2b256, hex0x};

pub mod claim_swap_batch;
pub mod credit_forfeiture;
pub mod delegated_settlement;
pub mod fee_export;
pub mod fee_node;
pub mod hook_lifecycle;
mod intent_races;
mod intent_settlement;
mod intent_variants;
pub mod inventory;
mod inventory_deferred;
mod inventory_governed;
mod inventory_returns;
mod inventory_shares;
pub mod mixed_routes;
pub mod multi_pool_settlement;
pub mod native_pool_retirement;
pub mod native_pool_storage;
mod ordered_settlement;
mod position_migration_recipe;
pub mod price_observation;
mod range_fee_recipe;
mod range_wallet_recipe;
pub mod route_hook;
pub mod solvency;
pub mod tick_recovery;
pub mod wallet_deadlines;
pub mod work_order_recipe;

const BOOTSTRAP: &str = "disposable-miner-bootstrap-code-deployment-and-untyped-signed-wallet-funding";

const RUN_IDENTITY_FIELDS: &[&str] = &[
    "ckb_binary_hash",
    "chain_id",
    "genesis_header_hash",
    "network_domain",
    "compiler_binary_hash",
    "application_binary_hash",
    "application_compiled_source_hashes",
];
const VERIFIED: &[&str] =
    &["binding_verification", "structural_verification", "lowering_record_verification", "typed_semantics_verification"];
const SETTLEMENTS: &[&str] = &["position-migration-after-competing-target-update", "position-migration-full-source-liquidity-exit"];
const REJECTIONS: &[&str] = &[
    "position-migration-missing-permit",
    "position-migration-lookalike-permit",
    "position-migration-exceeds-fee-limit",
    "position-migration-redirects-refund",
];

fn read_report(path: &Path) -> Result<Value> {
    serde_json::from_slice(&fs::read(path).with_context(|| format!("read {}", path.display()))?)
        .with_context(|| format!("parse {}", path.display()))
}

fn hex_field(record: &Value, field: &str) -> Result<Vec<u8>> {
    let value = record[field].as_str().and_then(|value| value.strip_prefix("0x")).with_context(|| format!("missing {field} bytes"))?;
    Ok(hex::decode(value)?)
}

fn bootstrap_executables(cases: &BTreeMap<&str, &Value>, hashes: &[&str]) -> Result<BTreeMap<String, packed::OutPoint>> {
    deployment_executables(cases.iter().filter(|(name, _)| name.starts_with(BOOTSTRAP)).map(|(_, case)| *case), hashes)
}

fn deployment_executables<'a>(cases: impl Iterator<Item = &'a Value>, hashes: &[&str]) -> Result<BTreeMap<String, packed::OutPoint>> {
    let mut found = BTreeMap::new();
    for case in cases {
        ensure!(case["status"] == "node-committed", "missing confirmed program deployment");
        let raw = ordered_settlement::signed(case)?.raw();
        for (slot, data) in raw.outputs_data().into_iter().enumerate() {
            let data = data.raw_data();
            if data.is_empty() {
                continue;
            }
            let digest = hex0x(&ckb_blake2b256(&data)?);
            if hashes.contains(&digest.as_str()) {
                let point = packed::OutPoint::new(raw.calc_tx_hash(), u32::try_from(slot)?);
                ensure!(found.insert(digest, point).is_none(), "multiple deployed copies of a quoted executable");
            }
        }
    }
    Ok(found)
}

fn check_quote_reference(case: &Value, reference: &Value, network: &[u8; 32]) -> Result<()> {
    let committed = case["commitment"]["block_number"]
        .as_str()
        .and_then(|height| height.strip_prefix("0x"))
        .and_then(|height| u64::from_str_radix(height, 16).ok())
        .context("missing quote settlement height")?;
    ensure!(
        reference["confirmed"] == true
            && hex_field(reference, "genesis")? == network.as_slice()
            && hex_field(reference, "block_hash")?.len() == 32
            && reference["block_number"].as_u64().is_some_and(|height| height < committed),
        "live quote lacks a confirmed reference before commitment"
    );
    Ok(())
}

fn verified(report: &Value) -> bool {
    VERIFIED.iter().all(|field| report[*field] == "verified")
}

fn offline_report(case: &Value) -> Option<&Value> {
    case.pointer("/formal_bundle/offline_report").or_else(|| case.pointer("/node_admission/formal_bundle/offline_report"))
}

fn check_bundle(report: &Value, mode: &str) -> Result<BTreeSet<String>> {
    let schema = match mode {
        "compiled" => "cellscript-protocol-bundle-compiled-report-v1",
        _ => "cellscript-protocol-bundle-report-v1",
    };
    ensure!(report["schema"] == schema && report["status"] == "ok", "invalid {mode} ProtocolBundle report");

    let artifacts = report["bundle"]["artifacts"].as_array().context("missing authored artifact list")?;
    let ids = artifacts
        .iter()
        .map(|artifact| artifact["id"].as_str().context("missing artifact ID").map(str::to_owned))
        .collect::<Result<BTreeSet<_>>>()?;
    ensure!(!ids.is_empty() && ids.len() == artifacts.len(), "missing or duplicate authored artifacts");

    let evidence = &report["evidence"];
    let checked = |name: &str, valid: fn(&Value) -> bool| -> Result<()> {
        let records = evidence[name].as_object().with_context(|| format!("missing {name}"))?;
        ensure!(records.len() == ids.len() && ids.iter().all(|id| records.get(id).is_some_and(valid)), "incomplete or failed {name}");
        Ok(())
    };
    checked("metadata_transaction_validation", |result| result["status"] == "ok")?;
    if mode == "compiled" {
        checked("compiled_source_admission", |digest| {
            digest.as_str().is_some_and(|value| value.len() == 64 && hex::decode(value).is_ok())
        })?;
        ensure!(
            evidence["artifact_admission"].as_object().is_some_and(serde_json::Map::is_empty),
            "Developer emitted independent artifact receipts"
        );
    } else {
        checked("artifact_admission", verified)?;
        ensure!(evidence["compiled_source_admission"].is_null(), "Architect emitted compiled-source admissions");
    }
    Ok(ids)
}

fn compare_bundle(developer: &Value, architect: &Value, name: &str) -> Result<bool> {
    match (offline_report(developer), offline_report(architect)) {
        (Some(developer), Some(architect)) => {
            let a = check_bundle(developer, "compiled").with_context(|| format!("{name} Developer bundle"))?;
            let b = check_bundle(architect, "independent").with_context(|| format!("{name} Architect bundle"))?;
            ensure!(a == b, "{name}: authored Script groups differ");
            Ok(true)
        }
        (None, None) => Ok(false),
        _ => anyhow::bail!("{name}: missing bundle in one mode"),
    }
}

fn execution_observation(mut value: Value) -> Value {
    // Block inclusion, timing and assurance identifiers belong to each run.
    match &mut value {
        Value::Object(fields) => {
            fields.retain(|key, _| {
                !matches!(
                    key.as_str(),
                    "timings_ms"
                        | "elapsed_ms"
                        | "commit_observation_ms"
                        | "dry_run_ms"
                        | "send_ms"
                        | "block_hash"
                        | "block_number"
                        | "formal_bundle"
                        | "bundle_hash"
                        | "artifact_assurance"
                )
            });
            for child in fields.values_mut() {
                *child = execution_observation(std::mem::take(child));
            }
        }
        Value::Array(items) => {
            for child in items {
                *child = execution_observation(std::mem::take(child));
            }
        }
        _ => {}
    }
    value
}

fn paired_cases<'d, 'a>(developer: &'d Value, architect: &'a Value) -> Result<impl Iterator<Item = (&'d Value, &'a Value)>> {
    let developer_cases = developer["cases"].as_array().context("missing Developer cases")?;
    let architect_cases = architect["cases"].as_array().context("missing Architect cases")?;
    ensure!(developer_cases.len() == architect_cases.len(), "node case counts differ");
    Ok(developer_cases.iter().zip(architect_cases))
}

fn compare_cases<'a>(developer: &'a Value, architect: &Value) -> Result<Vec<&'a Value>> {
    let mut settlements = Vec::new();
    let mut rejected = BTreeSet::new();
    let mut stale = false;
    let uses_recipe = developer["application_compiled_source_hashes"][position_migration_recipe::SOURCE].is_string();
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
            "capacity",
            "position_migration",
            "original_signed_transaction",
            "rebuilt_raw_hash",
            "expected_verifiers",
            "expected_verifier_code_hashes",
            "rejection_stage",
            "submitted",
            "transaction_cycles",
        ] {
            ensure!(developer[field] == architect[field], "{name}: {field} differs");
        }
        for field in ["node_admission", "original_preflight", "observation", "commitment", "signing"] {
            ensure!(
                execution_observation(developer[field].clone()) == execution_observation(architect[field].clone()),
                "{name}: {field} differs"
            );
        }
        let has_bundle = compare_bundle(developer, architect, name)?;
        if SETTLEMENTS.contains(&name) {
            ensure!(
                developer["status"] == "node-committed"
                    && has_bundle
                    && developer["transaction"].as_str().is_some_and(|tx| tx.starts_with("0x") && tx.len() > 2)
                    && developer["capacity"]["fee_shannons"].is_u64()
                    && developer["node_admission"]["tx_pool"]["cycles"].is_string(),
                "{name}: missing settlement evidence"
            );
            ensure!(settlements.iter().all(|case: &&Value| case["case"] != name), "{name}: duplicate settlement");
            if uses_recipe {
                position_migration_recipe::compare(developer, architect, name)?;
            }
            settlements.push(developer);
        }
        if REJECTIONS.contains(&name) && developer["status"] == "node-dry-run-rejected" {
            rejected.insert(name);
        }
        if name == "position-migration-rejects-failed-selected-rebalance" {
            let code = developer["expected_verifier_code_hashes"][0].as_str().context("missing destination receipt code hash")?;
            ensure!(
                developer["status"] == "node-dry-run-rejected"
                    && developer["submitted"] == false
                    && developer["observation"]["matched_expected"] == true
                    && developer["observation"]["expected"]["error_code"] == 5
                    && developer["observation"]["reason"]
                        .as_str()
                        .zip(code.strip_prefix("0x"))
                        .is_some_and(|(reason, hash)| reason.contains(hash)),
                "selected rebalance did not reach its signed receipt check"
            );
        }
        if name == "position-migration-stale-destination" && developer["status"] == "stale-input-rejected" {
            stale = true;
        }
    }
    ensure!(
        settlements.len() == SETTLEMENTS.len() && rejected.len() == REJECTIONS.len() && stale,
        "incomplete migration, verifier rejection or stale-input evidence"
    );
    Ok(settlements)
}

fn run_cellc(command: &mut Command) -> Result<Value> {
    let output = command.output().with_context(|| format!("execute {command:?}"))?;
    if !output.status.success() {
        let diagnostic = serde_json::from_slice::<Value>(&output.stdout)
            .ok()
            .and_then(|error| error["diagnostics"][0]["message"].as_str().map(str::to_owned));
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("{command:?} failed ({}): {}", output.status, diagnostic.as_deref().unwrap_or(&stderr).trim());
    }
    serde_json::from_slice(&output.stdout).with_context(|| format!("parse output of {command:?}"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArtifactScope {
    Compilation,
    Deployment,
}

fn artifact_inventory(directory: &Path, declared: &serde_json::Map<String, Value>, independent: bool) -> Result<BTreeSet<String>> {
    artifact_inventory_for_scope(directory, declared, independent, ArtifactScope::Compilation)
}

fn artifact_inventory_for_scope(
    directory: &Path,
    declared: &serde_json::Map<String, Value>,
    independent: bool,
    scope: ArtifactScope,
) -> Result<BTreeSet<String>> {
    let mut elfs = BTreeSet::new();
    let mut sidecars = BTreeSet::new();
    let mut expected_sidecars = BTreeSet::new();
    for entry in directory.read_dir()? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| anyhow::anyhow!("non-UTF8 artifact name"))?;
        if let Some(stem) = name.strip_suffix(".elf") {
            expected_sidecars.extend([format!("{name}.lowering.json"), format!("{name}.sourcemap.json")]);
            if scope == ArtifactScope::Compilation || declared.contains_key(stem) {
                let digest = hex0x(&ckb_blake2b256(&fs::read(entry.path())?)?);
                ensure!(declared.get(stem).and_then(Value::as_str) == Some(digest.as_str()), "{name}: declared ELF hash differs");
                elfs.insert(name.clone());
            }
        } else if name.ends_with(".lowering.json") || name.ends_with(".sourcemap.json") {
            sidecars.insert(name);
        }
    }
    ensure!(!elfs.is_empty() && elfs.len() == declared.len(), "incomplete ELF inventory at {}", directory.display());
    ensure!(
        if independent { sidecars == expected_sidecars } else { sidecars.is_empty() },
        "incorrect assurance sidecars at {}",
        directory.display()
    );
    Ok(elfs)
}

enum DeveloperReplay {
    Individual,
    Shared,
}

fn replay_developer(directory: &Path, settlements: &[&Value], cellc: &Path, replay: DeveloperReplay) -> Result<()> {
    let expected = settlements
        .iter()
        .map(|case| offline_report(case).context("missing Developer settlement report"))
        .collect::<Result<Vec<_>>>()?;
    let mut inputs = BTreeMap::new();
    for entry in directory.read_dir()? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".protocol-report.json")) {
            let report = read_report(&entry.path())?;
            if let Some(index) = expected.iter().position(|expected| **expected == report) {
                let input = directory.join(format!("{stem}.protocol-input.json"));
                ensure!(
                    inputs.insert(index, input).is_none(),
                    "duplicate report for Developer settlement {}",
                    settlements[index]["case"]
                );
            }
        }
    }
    ensure!(inputs.len() == expected.len(), "missing captured Developer settlement reports at {}", directory.display());
    let observed: Vec<Value> = match replay {
        DeveloperReplay::Individual => inputs
            .values()
            .map(|input| {
                run_cellc(Command::new(cellc).args(["protocol", "bundle", "check"]).arg(input).args([
                    "--artifact-assurance",
                    "compiled",
                    "--json",
                ]))
            })
            .collect::<Result<_>>()?,
        DeveloperReplay::Shared => {
            let observed = run_cellc(Command::new(cellc).args(["protocol", "bundle", "replay"]).args(inputs.values()).arg("--json"))?;
            serde_json::from_value(observed).context("expected frozen-source replay report array")?
        }
    };
    ensure!(observed.len() == expected.len(), "incomplete Developer frozen-source replay");
    for ((observed, expected), input) in observed.iter().zip(expected).zip(inputs.values()) {
        ensure!(observed == expected, "frozen-source replay differs for {}", input.display());
    }
    Ok(())
}

fn load_pair(developer_dir: &Path, architect_dir: &Path) -> Result<(Value, Value)> {
    let developer = read_report(&developer_dir.join("finance-node-report.json"))?;
    let architect = read_report(&architect_dir.join("finance-node-report.json"))?;
    for (report, mode) in [(&developer, "compiled"), (&architect, "independent")] {
        ensure!(
            report["schema"] == "cellscript-finance-node-example-v1"
                && report["status"] == "passed"
                && report["artifact_assurance"] == mode
                && report["execution"] == "real-disposable-pinned-node"
                && report["compiler_snapshot_unchanged"] == true,
            "expected successful pinned-node {mode} run"
        );
    }
    for field in RUN_IDENTITY_FIELDS.iter().copied().chain(["selected_lane", "profile_parameters", "protocol_elf_hashes"]) {
        ensure!(!developer[field].is_null() && developer[field] == architect[field], "paired node reports differ in {field}");
    }
    solvency::shared_pool_recipe::check(&developer, &architect)?;
    Ok((developer, architect))
}

pub fn check_migration(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    let lane = developer["selected_lane"].as_str().context("missing lane")?;
    ensure!(
        matches!(
            lane,
            "concentrated-position-migration" | "concentrated-position-migration-split" | "concentrated-position-migration-unified"
        ),
        "unsupported Position migration lane {lane}"
    );
    let settlements = compare_cases(&developer, &architect)?;
    if developer["application_compiled_source_hashes"][position_migration_recipe::SOURCE].is_string() {
        position_migration_recipe::check_accounting(&developer, &settlements)?;
    }
    // Position migration archives also use compiler snapshots that predate batch replay.
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &settlements, cellc, DeveloperReplay::Individual)
}

fn qualify_pair(
    developer_dir: &Path,
    architect_dir: &Path,
    developer: &Value,
    architect: &Value,
    settlements: &[&Value],
    cellc: &Path,
    replay: DeveloperReplay,
) -> Result<()> {
    qualify_pair_for_scope(
        developer_dir,
        architect_dir,
        developer,
        architect,
        settlements,
        cellc,
        (replay, ArtifactScope::Compilation),
    )
}

fn qualify_pair_for_scope(
    developer_dir: &Path,
    architect_dir: &Path,
    developer: &Value,
    architect: &Value,
    settlements: &[&Value],
    cellc: &Path,
    (replay, scope): (DeveloperReplay, ArtifactScope),
) -> Result<()> {
    let developer_artifacts = developer_dir.join("artifacts");
    let architect_artifacts = architect_dir.join("artifacts");
    let developer_hashes = developer["protocol_elf_hashes"].as_object().context("missing Developer ELF inventory")?;
    let architect_hashes = architect["protocol_elf_hashes"].as_object().context("missing Architect ELF inventory")?;
    let elfs = artifact_inventory_for_scope(&developer_artifacts, developer_hashes, false, scope)?;
    ensure!(
        elfs == artifact_inventory_for_scope(&architect_artifacts, architect_hashes, true, scope)?,
        "paired ELF inventories differ"
    );
    let cellc = cellc.canonicalize()?;
    ensure!(
        developer["compiler_binary_hash"] == hex0x(&ckb_blake2b256(&fs::read(&cellc)?)?),
        "replay compiler differs from node run compiler"
    );
    for name in &elfs {
        let artifact = architect_artifacts.join(name);
        ensure!(fs::read(developer_artifacts.join(name))? == fs::read(&artifact)?, "{name}: paired ELF bytes differ");
    }
    replay_developer(developer_dir, settlements, &cellc, replay)?;
    for name in &elfs {
        let artifact = architect_artifacts.join(name);
        let expected = architect_hashes[name.trim_end_matches(".elf")].as_str().context("missing Architect ELF hash")?;
        verify_architect_elf(&cellc, &artifact, expected)?;
    }
    println!(
        "{} passed paired node admission, {} Developer frozen-source replays, and production verification of {} Architect ELFs",
        developer["selected_lane"].as_str().context("missing lane")?,
        settlements.len(),
        elfs.len()
    );
    Ok(())
}

fn verify_architect_elf(cellc: &Path, artifact: &Path, expected: &str) -> Result<()> {
    let report =
        run_cellc(Command::new(cellc).arg("verify-artifact").arg(artifact).args(["--production", "--verify-sources", "--json"]))?;
    ensure!(
        report["status"] == "ok"
            && report["sources_verified"] == true
            && report["policy_verified"] == true
            && report["artifact_hash"].as_str() == expected.strip_prefix("0x")
            && verified(&report["checker_report"]),
        "{}: incomplete standalone production verification",
        artifact.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_mode_requires_its_own_complete_evidence() {
        let mut developer = json!({
            "schema": "cellscript-protocol-bundle-compiled-report-v1", "status": "ok",
            "bundle": {"artifacts": [{"id": "pool"}]},
            "evidence": {
                "metadata_transaction_validation": {"pool": {"status": "ok"}},
                "compiled_source_admission": {"pool": "a1".repeat(32)},
                "artifact_admission": {},
            },
        });
        let mut architect = developer.clone();
        architect["schema"] = json!("cellscript-protocol-bundle-report-v1");
        let evidence = architect["evidence"].as_object_mut().unwrap();
        evidence.remove("compiled_source_admission");
        evidence["artifact_admission"] = json!({"pool": {
            "binding_verification": "verified", "structural_verification": "verified",
            "lowering_record_verification": "verified", "typed_semantics_verification": "verified",
        }});
        assert_eq!(check_bundle(&developer, "compiled").unwrap(), check_bundle(&architect, "independent").unwrap());
        developer["evidence"]["artifact_admission"] = architect["evidence"]["artifact_admission"].clone();
        assert!(check_bundle(&developer, "compiled").is_err());
        architect["evidence"]["artifact_admission"]["pool"]["typed_semantics_verification"] = json!("unavailable");
        assert!(check_bundle(&architect, "independent").is_err());
    }
}
