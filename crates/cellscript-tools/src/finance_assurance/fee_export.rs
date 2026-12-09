//! Verify and replay both assurance modes of the offline governed fee exporter.

use super::{artifact_inventory, read_report, run_cellc, verify_architect_elf};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{Map, Value};
use std::{fs, path::Path, process::Command};

const ENTRY_METADATA: &[&str] =
    &["actions", "locks", "target_profile", "cell_data_codec_manifest", "molecule_schema_manifest", "interface_hash"];

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let mut developer = read_report(&developer_dir.join("deployment.json"))?;
    let mut architect = read_report(&architect_dir.join("deployment.json"))?;
    for (report, mode) in [(&mut developer, "compiled"), (&mut architect, "independent")] {
        ensure!(report["schema"] == "cellscript-finance-fee-build-v1", "expected a fee deployment export");
        ensure!(
            report.as_object_mut().context("invalid deployment report")?.remove("artifact_assurance") == Some(Value::from(mode)),
            "expected the {mode} fee deployment export"
        );
    }
    ensure!(developer == architect, "fee deployment report differs between assurance modes");
    let declared = developer["artifacts"].as_object().context("missing fee deployment artifact inventory")?;
    let mut required =
        vec!["asset", "reserve", "lp", "minimum", "fee-hold", "fee-state", "protocol-state", "protocol-vault", "fee-pool"];
    match developer["fee_state_entry"].as_str() {
        Some("receipt_policy") => ensure!(developer["callback_cell_dep_index"].is_null(), "unexpected child callback"),
        Some("child_policy") => {
            ensure!(developer["callback_cell_dep_index"].is_u64(), "missing fee callback position");
            required.push("fee-callback");
        }
        _ => bail!("unknown fee state entry"),
    }
    if !developer["extension"].is_null() {
        required.extend(["extension-state", "extension-vault"]);
    }
    ensure!(
        declared.len() == required.len() && required.iter().all(|name| declared.contains_key(*name)),
        "incomplete fee deployment artifact inventory"
    );
    let hashes = declared.iter().map(|(name, artifact)| (name.clone(), artifact["ckb_code_hash"].clone())).collect::<Map<_, _>>();
    let developer_artifacts = developer_dir.join("artifacts");
    let architect_artifacts = architect_dir.join("artifacts");
    artifact_inventory(&developer_artifacts, &hashes, false)?;
    artifact_inventory(&architect_artifacts, &hashes, true)?;
    let cellc = cellc.canonicalize()?;

    for (name, artifact) in declared {
        let relative = format!("artifacts/{name}.elf");
        ensure!(artifact["elf"] == relative, "{name}: unexpected ELF path");
        let bytes = fs::read(developer_dir.join(&relative))?;
        ensure!(bytes == fs::read(architect_dir.join(&relative))?, "{name}: ELF bytes differ");
        let context = format!("{name}.context.json");
        ensure!(
            fs::read(developer_artifacts.join(&context))? == fs::read(architect_artifacts.join(&context))?,
            "{name}: frozen source context differs"
        );
        let metadata = format!("{name}.elf.meta.json");
        let developer_metadata = read_report(&developer_artifacts.join(&metadata))?;
        let architect_metadata = read_report(&architect_artifacts.join(&metadata))?;
        ensure!(
            developer_metadata["verified_artifact"]["state"] == "not-requested"
                && developer_metadata["verified_artifact"]["verified_bundle_id"].is_null()
                && architect_metadata["verified_artifact"]["state"] == "emitted",
            "{name}: incorrect metadata assurance"
        );
        compare_metadata(name, &developer_metadata, &architect_metadata)?;

        let package = artifact["package"]
            .as_str()
            .and_then(|path| path.strip_prefix("packages/finance/"))
            .filter(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-'))
            .with_context(|| format!("{name}: invalid local finance package"))?;
        let package = format!("packages/finance/{package}");
        let developer_package = developer_dir.join(&package).canonicalize()?;
        let lock = fs::read(developer_package.join("Cell.lock"))?;
        ensure!(lock == fs::read(architect_dir.join(package).join("Cell.lock"))?, "{name}: package lock differs");
        let entry_flag = match artifact["entry"]["kind"].as_str() {
            Some("action") => "--entry-action",
            Some("lock") => "--entry-lock",
            Some("artifact") => "--artifact",
            _ => bail!("{name}: invalid replay entry kind"),
        };
        let entry = artifact["entry"]["name"].as_str().context("missing replay entry name")?;
        let build = run_cellc(Command::new(&cellc).current_dir(&developer_package).args([
            "build",
            "--frozen",
            "--environment",
            "dev",
            "--artifact-assurance",
            "compiled",
            "--deny-fail-closed",
            "--source-contracts",
            "--target",
            "riscv64-elf",
            entry_flag,
            entry,
            "--json",
        ]))?;
        let path = build["artifact"].as_str().context("missing replay artifact path")?;
        ensure!(
            build["artifact_assurance"] == "not-requested"
                && build["lowering_record"].is_null()
                && build["source_map"].is_null()
                && bytes == fs::read(developer_package.join(path))?
                && lock == fs::read(developer_package.join("Cell.lock"))?,
            "{name}: frozen-source replay differs"
        );
        let metadata = build["metadata"].as_str().context("missing replay metadata path")?;
        compare_metadata(name, &developer_metadata, &read_report(&developer_package.join(metadata))?)?;
        verify_architect_elf(&cellc, &architect_dir.join(relative), hashes[name].as_str().context("missing CKB code hash")?)?;
    }
    println!("{} Developer frozen-source replays and {} Architect production-verified ELFs", declared.len(), declared.len());
    Ok(())
}

fn compare_metadata(name: &str, developer: &Value, other: &Value) -> Result<()> {
    for field in ENTRY_METADATA.iter().copied() {
        ensure!(developer.get(field).is_some() && developer[field] == other[field], "{name}: metadata differs in {field}");
    }
    Ok(())
}
