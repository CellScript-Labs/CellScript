//! Bounded Roadmap I acceptance. The historical manifests remain immutable.
#![cfg(all(feature = "cli", not(feature = "wasm")))]

use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const INVENTORY: &str = include_str!("fixtures/finance_m0_evidence_inventory.json");
const SDK: &str = "1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce";
const NODE: &str = "f7fa4436737756f97a24e254f22c13a36316ecea";

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn string<'a>(object: &'a Value, key: &str) -> Result<&'a str> {
    object[key].as_str().filter(|s| !s.is_empty()).with_context(|| format!("missing {key}"))
}
fn check_inventory(document: &Value) -> Result<()> {
    ensure!(document["schema"] == "cellscript-finance-roadmap-i-v1" && document["version"] == env!("CARGO_PKG_VERSION"));
    ensure!(document["seeds"] == json!([8231, 4410178]) && document["unsupported"].as_array().is_some_and(|a| !a.is_empty()));
    let rows = document["capabilities"].as_array().context("missing capability inventory")?;
    ensure!(rows.len() == 29);
    for (offset, row) in rows.iter().enumerate() {
        let issue = if offset == 0 { 43 } else { offset + 51 };
        ensure!(row["fin"] == offset + 1 && row["issue"] == issue && row["tier"] == "local-vm", "incorrect FIN row {}", offset + 1);
        for key in ["capability", "boundary", "vm_archive", "node", "positive", "negative"] {
            string(row, key)?;
        }
        ensure!(row["positive"] != row["negative"]);
        let path = string(row, "model")?;
        ensure!(row["sha256"] == digest(&fs::read(path)?), "model pin changed for #{issue} at {path}");
    }
    Ok(())
}

#[test]
fn roadmap_inventory_binds_models_owners_and_scope() -> Result<()> {
    let document: Value = serde_json::from_str(INVENTORY)?;
    check_inventory(&document)?;
    for (key, bad) in [("issue", json!(75)), ("sha256", json!("changed")), ("negative", Value::Null), ("tier", json!("deployed"))] {
        let mut copy = document.clone();
        copy["capabilities"][28][key] = bad;
        assert!(check_inventory(&copy).is_err());
    }
    Ok(())
}

fn root() -> Result<PathBuf> {
    Ok(env::var_os("CELLSCRIPT_FINANCE_ROADMAP").context("set CELLSCRIPT_FINANCE_ROADMAP")?.into())
}

fn run_report(dir: &Path, id: &str, mode: &str) -> Result<(Value, String)> {
    let bytes = fs::read(dir.join(format!("{id}-{mode}/finance-node-report.json")))?;
    let report: Value = serde_json::from_slice(&bytes)?;
    let host = &report["host_context"];
    ensure!(
        report["schema"] == "cellscript-finance-node-example-v1"
            && report["status"] == "passed"
            && report["execution"] == "real-disposable-pinned-node"
            && report["compiler_snapshot_unchanged"] == true
            && report["compiler_version"] == env!("CARGO_PKG_VERSION")
            && report["artifact_assurance"] == mode
            && host["pinned_node_source_head"] == NODE
            && host["sdk_head"] == SDK
            && host["sdk_status_porcelain"] == ""
            && host["repo_status_porcelain"] == ""
            && host["observed_cargo_lock_hash"] == host["compiled_cargo_lock_hash"],
        "unqualified report {id}-{mode}"
    );
    Ok((report, digest(&bytes)))
}

fn identity(report: &Value) -> Result<Value> {
    let mut fields = BTreeMap::new();
    for key in ["compiler_binary_hash", "application_binary_hash", "ckb_binary_hash", "genesis_header_hash", "compiler_version"] {
        fields.insert(key, string(report, key)?);
    }
    fields.insert("source_commit", string(&report["host_context"], "repo_head")?);
    Ok(json!(fields))
}

fn rebind(kind: &str, report: &Value) -> Result<Value> {
    let path = format!("examples/ckb-sdk-builder/finance-node-{kind}-limits.json");
    let mut limits: Value = serde_json::from_slice(&fs::read(path)?)?;
    for key in ["ckb_binary_hash", "compiler_version", "protocol_elf_hashes"] {
        ensure!(!report[key].is_null());
        limits[key] = report[key].clone();
    }
    if kind != "resource" {
        ensure!(limits["profile_parameters"] == report["profile_parameters"]);
        for key in ["application_binary_hash", "compiler_binary_hash", "application_compiled_source_hashes"] {
            ensure!(!report[key].is_null());
            limits[key] = report[key].clone();
        }
        for (key, value) in limits["host_build_inputs"].as_object_mut().context("missing build inputs")? {
            ensure!(!report["host_context"][key].is_null());
            *value = report["host_context"][key].clone();
        }
    }
    Ok(limits)
}

const PILOTS: [(&str, &str); 3] = [("recovery", "operations"), ("whole-operation", "complete-c4"), ("resource", "complete")];

#[test]
#[ignore = "requires three fresh unbudgeted pilots from the frozen candidate"]
fn freeze_candidate_identities_without_changing_limits() -> Result<()> {
    let root = root()?;
    let dest = root.join("limits");
    let mut pins = BTreeMap::new();
    for (kind, lane) in PILOTS {
        let (report, hash) = run_report(&root.join("pilot"), lane, "compiled")?;
        ensure!(report["selected_lane"] == lane);
        let bound = rebind(kind, &report)?;
        pins.insert(kind, (identity(&report)?, hash, bound));
    }
    ensure!(pins.values().all(|p| p.0 == pins["resource"].0));
    fs::create_dir(&dest)?;
    for (kind, (_, _, value)) in &pins {
        fs::write(dest.join(format!("{kind}.json")), serde_json::to_vec_pretty(value)?)?;
    }
    fs::write(
        dest.join("pilots.json"),
        serde_json::to_vec_pretty(&pins.iter().map(|(k, (id, h, _))| (k, (id, h))).collect::<BTreeMap<_, _>>())?,
    )?;
    Ok(())
}

fn check_budget(root: &Path, id: &str, run: &Value) -> Result<()> {
    let lane = if id == "complete-second" { "complete" } else { id };
    let Some((kind, _)) = PILOTS.into_iter().find(|(_, candidate)| *candidate == lane) else { return Ok(()) };
    let bytes = fs::read(root.join(format!("limits/{kind}.json")))?;
    ensure!(serde_json::from_slice::<Value>(&bytes)? == rebind(kind, run)?, "identity or original budget changed for {id}");
    let checked = if kind == "resource" { &run["resource_budget_validation"] } else { &run["operations_budget_validation"] };
    let hash = blake2b_simd::Params::new().hash_length(32).personal(b"ckb-default-hash").hash(&bytes);
    ensure!(
        checked["status"] == "passed-measured-scope"
            && checked["automatic_widening"] == false
            && checked["limits_hash"] == format!("0x{}", hash.to_hex())
            && checked["violations"] == json!([]),
        "budget not qualified for {id}"
    );
    Ok(())
}

fn paired_inventory(root: &Path, candidate: &Value) -> Result<BTreeMap<String, Value>> {
    let output = Command::new("bash").args(["scripts/cellscript_finance_roadmap.sh", "lanes"]).output()?;
    ensure!(output.status.success(), "cannot enumerate the candidate profiles");
    let head = Command::new("git").args(["rev-parse", "HEAD"]).output()?;
    ensure!(head.status.success() && candidate["source_commit"] == std::str::from_utf8(&head.stdout)?.trim());
    let mut pairs = BTreeMap::new();
    for id in std::str::from_utf8(&output.stdout)?.lines() {
        let lane = match id {
            "complete-second" => "complete",
            _ => id.strip_suffix("-8231").or_else(|| id.strip_suffix("-4410178")).unwrap_or(id),
        };
        let mut reports = BTreeMap::new();
        let mut programs = None;
        for mode in ["compiled", "independent"] {
            let (run, hash) = run_report(root, id, mode)?;
            ensure!(identity(&run)? == *candidate && run["selected_lane"] == lane, "different candidate at {id}-{mode}");
            ensure!(run["profile"] == if id == "complete-second" { "second" } else { "reference" });
            let elfs = &run["protocol_elf_hashes"];
            ensure!(elfs.is_object() && programs.get_or_insert_with(|| elfs.clone()) == elfs, "different deployment at {id}");
            let cases = run["cases"].as_array().context("missing node cases")?;
            let included = cases
                .iter()
                .filter(|case| case["status"] == "node-committed")
                .map(|case| string(case, "case"))
                .collect::<Result<BTreeSet<_>>>()?;
            ensure!(!included.is_empty(), "empty node history for {id}");
            if id == "temporal" {
                for case in [
                    "absolute-block",
                    "relative-block",
                    "absolute-epoch",
                    "relative-epoch",
                    "absolute-timestamp",
                    "relative-timestamp",
                    "historical-header-dep-after-local-cutoff",
                ] {
                    ensure!(included.contains(case), "missing temporal control {case}");
                }
                ensure!(cases.iter().any(|case| case["case"] == "reserved-since-flag" && case["status"] == "node-rejected"));
            }
            check_budget(root, id, &run)?;
            reports.insert(mode, hash);
        }
        ensure!(pairs.insert(id.to_owned(), json!(reports)).is_none(), "duplicate node profile");
    }
    ensure!(pairs.len() == 90, "incomplete node profile inventory");
    Ok(pairs)
}

#[test]
#[ignore = "requires fresh VM replays, paired node runs, frozen limits and assurance checkers"]
fn bind_roadmap_receipts_to_the_same_candidate() -> Result<()> {
    let root = root()?;
    let document: Value = serde_json::from_str(INVENTORY)?;
    check_inventory(&document)?;
    let mut receipts = vec![];
    let candidate = identity(&run_report(&root, "operations", "compiled")?.0)?;
    let inventory = paired_inventory(&root, &candidate)?;
    for row in document["capabilities"].as_array().unwrap() {
        let archive = string(row, "vm_archive")?;
        let dir = Path::new("target/finance-protocol-evidence").join(archive);
        let replay_bytes = fs::read(dir.join("fresh-vm-replay.json"))?;
        let replay: Value = serde_json::from_slice(&replay_bytes)?;
        let report: Value = serde_json::from_slice(&fs::read(dir.join("report.json"))?)?;
        ensure!(
            replay["schema"] == "cellscript-finance-archive-vm-replay-v1"
                && string(&replay, "archive_id")? == report["archive_id"]
                && report["compiler_version"] == document["version"]
        );
        let mut cases = vec![];
        for (key, outcome) in [("positive", "accepted"), ("negative", "rejected")] {
            let case = replay["cases"]
                .as_array()
                .context("no VM replay")?
                .iter()
                .find(|c| c["case"] == row[key] && c["outcome"] == outcome && c["fresh_context"] == true)
                .with_context(|| format!("{archive} missing {key} {}", row[key]))?;
            let original = &report["cases"][case["index"].as_u64().context("missing case index")? as usize];
            ensure!(string(case, "case_id")? == original["case_id"] && original["case"] == row[key] && original["outcome"] == outcome);
            cases.push(json!({"case_id":case["case_id"], "outcome":outcome, "tx":case["transaction_hash"]}));
        }
        let id = string(row, "node")?;
        let pair = inventory.get(id).context("missing paired node anchor")?;
        receipts.push(json!({"fin":row["fin"], "issue":row["issue"],"vm_replay_sha256":digest(&replay_bytes),"cases":cases,
            "node":id, "node_report_sha256":pair,"tier":"stateful-local-node"}));
    }
    let limits: Value = serde_json::from_str(include_str!("fixtures/finance_node_script_limits.json"))?;
    let mut pairs = Vec::new();
    for profile in limits["profiles"].as_array().context("missing cost profiles")? {
        for item in profile["lanes"].as_array().context("missing lane inventory")? {
            let lane = item.as_str().context("missing lane name")?;
            ensure!(inventory.contains_key(lane), "missing cost profile {lane}");
            pairs.push(
                json!({"developer":root.join(format!("{lane}-compiled")), "architect":root.join(format!("{lane}-independent"))}),
            );
        }
    }
    ensure!(pairs.len() == 8);
    fs::write(
        root.join("cost-request.json"),
        serde_json::to_vec_pretty(&json!({"pairs":pairs,"output":root.join("node-costs.json")}))?,
    )?;
    let result = json!({"schema":"cellscript-finance-roadmap-receipts-v1","candidate":candidate,"matrix_sha256":digest(INVENTORY.as_bytes()),
                      "rows":receipts, "profiles":inventory, "scope":"identity and coverage index, used alongside dedicated economic checks and gates"});
    fs::write(root.join("receipts.json"), serde_json::to_vec_pretty(&result)?)?;
    Ok(())
}
