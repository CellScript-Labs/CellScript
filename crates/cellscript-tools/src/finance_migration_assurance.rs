//! Paired node acceptance for the three concentrated Position migration lanes.

use std::{collections::BTreeSet, fs, path::Path, process::Command};

use anyhow::{ensure, Context, Result};
use serde_json::Value;

use crate::crypto::{ckb_blake2b256, hex0x};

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

fn execution_observation(mut value: Value) -> Value {
    // Block inclusion, timing and assurance identifiers belong to each run.
    match &mut value {
        Value::Object(fields) => {
            fields.retain(|key, _| {
                !matches!(
                    key.as_str(),
                    "timings_ms"
                        | "elapsed_ms"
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

fn compare_cases<'a>(developer: &'a Value, architect: &Value) -> Result<Vec<&'a Value>> {
    let developer_cases = developer["cases"].as_array().context("missing Developer cases")?;
    let architect_cases = architect["cases"].as_array().context("missing Architect cases")?;
    ensure!(developer_cases.len() == architect_cases.len(), "node case counts differ");
    let mut settlements = Vec::new();
    let mut rejected = BTreeSet::new();
    let mut stale = false;
    for (developer, architect) in developer_cases.iter().zip(architect_cases) {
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
        match (offline_report(developer), offline_report(architect)) {
            (Some(developer), Some(architect)) => {
                let a = check_bundle(developer, "compiled").with_context(|| format!("{name} Developer bundle"))?;
                let b = check_bundle(architect, "independent").with_context(|| format!("{name} Architect bundle"))?;
                ensure!(a == b, "{name}: authored Script groups differ");
            }
            (None, None) => {}
            _ => anyhow::bail!("{name}: missing bundle in one mode"),
        }
        if SETTLEMENTS.contains(&name) {
            ensure!(
                developer["status"] == "node-committed"
                    && offline_report(developer).is_some()
                    && developer["transaction"].as_str().is_some_and(|tx| tx.starts_with("0x") && tx.len() > 2)
                    && developer["capacity"]["fee_shannons"].is_u64()
                    && developer["node_admission"]["tx_pool"]["cycles"].is_string(),
                "{name}: missing settlement evidence"
            );
            ensure!(settlements.iter().all(|case: &&Value| case["case"] != name), "{name}: duplicate settlement");
            settlements.push(developer);
        }
        if REJECTIONS.contains(&name) && developer["status"] == "node-dry-run-rejected" {
            rejected.insert(name);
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
    ensure!(output.status.success(), "{command:?} failed: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).with_context(|| format!("parse output of {command:?}"))
}

fn artifact_inventory(directory: &Path, report: &Value, independent: bool) -> Result<BTreeSet<String>> {
    let declared = report["protocol_elf_hashes"].as_object().context("missing ELF inventory")?;
    let mut elfs = BTreeSet::new();
    let mut sidecars = BTreeSet::new();
    let mut expected_sidecars = BTreeSet::new();
    for entry in directory.read_dir()? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| anyhow::anyhow!("non-UTF8 artifact name"))?;
        if let Some(stem) = name.strip_suffix(".elf") {
            let digest = hex0x(&ckb_blake2b256(&fs::read(entry.path())?)?);
            ensure!(declared.get(stem).and_then(Value::as_str) == Some(digest.as_str()), "{name}: declared ELF hash differs");
            elfs.insert(name.clone());
            expected_sidecars.extend([format!("{name}.lowering.json"), format!("{name}.sourcemap.json")]);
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

fn replay_developer(directory: &Path, expected: &Value, cellc: &Path) -> Result<()> {
    for entry in directory.read_dir()? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".protocol-report.json"))
            && read_report(&entry.path())? == *expected
        {
            let input = directory.join(format!("{stem}.protocol-input.json"));
            let observed = run_cellc(Command::new(cellc).args(["protocol", "bundle", "check"]).arg(&input).args([
                "--artifact-assurance",
                "compiled",
                "--json",
            ]))?;
            ensure!(observed == *expected, "frozen-source replay differs for {}", input.display());
            return Ok(());
        }
    }
    anyhow::bail!("missing captured Developer ProtocolBundle report");
}

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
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
    for field in [
        "selected_lane",
        "profile_parameters",
        "ckb_binary_hash",
        "chain_id",
        "genesis_header_hash",
        "network_domain",
        "compiler_binary_hash",
        "application_binary_hash",
        "application_compiled_source_hashes",
        "protocol_elf_hashes",
    ] {
        ensure!(!developer[field].is_null() && developer[field] == architect[field], "paired node reports differ in {field}");
    }
    let lane = developer["selected_lane"].as_str().context("missing lane")?;
    ensure!(
        matches!(
            lane,
            "concentrated-position-migration" | "concentrated-position-migration-split" | "concentrated-position-migration-unified"
        ),
        "unsupported Position migration lane {lane}"
    );
    let settlements = compare_cases(&developer, &architect)?;
    let developer_artifacts = developer_dir.join("artifacts");
    let architect_artifacts = architect_dir.join("artifacts");
    let elfs = artifact_inventory(&developer_artifacts, &developer, false)?;
    ensure!(elfs == artifact_inventory(&architect_artifacts, &architect, true)?, "paired ELF inventories differ");
    let cellc = cellc.canonicalize()?;
    ensure!(
        developer["compiler_binary_hash"] == hex0x(&ckb_blake2b256(&fs::read(&cellc)?)?),
        "replay compiler differs from node run compiler"
    );
    for name in &elfs {
        let artifact = architect_artifacts.join(name);
        ensure!(fs::read(developer_artifacts.join(name))? == fs::read(&artifact)?, "{name}: paired ELF bytes differ");
    }
    for settlement in &settlements {
        let expected = offline_report(settlement).context("missing Developer settlement report")?;
        replay_developer(developer_dir, expected, &cellc)?;
    }
    for name in &elfs {
        let artifact = architect_artifacts.join(name);
        let report = run_cellc(Command::new(&cellc).arg("verify-artifact").arg(&artifact).args([
            "--production",
            "--verify-sources",
            "--json",
        ]))?;
        let expected = architect["protocol_elf_hashes"][name.trim_end_matches(".elf")].as_str().unwrap_or_default();
        ensure!(
            report["status"] == "ok"
                && report["sources_verified"] == true
                && report["policy_verified"] == true
                && report["artifact_hash"].as_str() == expected.strip_prefix("0x")
                && verified(&report["checker_report"]),
            "{name}: incomplete standalone production verification"
        );
    }
    println!("{lane} passed paired admission, node settlement parity, and production verification of {} Architect ELFs", elfs.len());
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
