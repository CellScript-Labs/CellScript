//! Preserve accountable Script costs for exact signed node evidence.
#![cfg(all(feature = "cli", not(feature = "wasm")))]

#[path = "support/finance_node_chain.rs"]
mod chain;

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{ensure, Context, Result};
use ckb_testtool::{
    ckb_error::Error as CkbError,
    ckb_script::{ScriptError, TransactionScriptError, TransactionScriptsVerifier, TxVerifyEnv},
    ckb_traits::CellDataProvider,
    ckb_types::{
        core::{cell::ResolvedTransaction, TransactionView},
        packed,
        prelude::*,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const LIMITS: &str = include_str!("fixtures/finance_node_script_limits.json");

#[derive(Deserialize)]
struct RunPair {
    developer: PathBuf,
    architect: PathBuf,
}

#[derive(Deserialize)]
struct Request {
    pairs: Vec<RunPair>,
    output: PathBuf,
}

#[derive(Deserialize)]
struct Limits {
    schema: String,
    profiles: Vec<Profile>,
}

#[derive(Deserialize)]
struct Profile {
    lanes: Vec<String>,
    cycles: u64,
    transaction_bytes: usize,
    witness_bytes: usize,
    accepted: Vec<String>,
    rejected: Vec<String>,
    delivery_rejections: BTreeMap<String, String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Measurement {
    case: String,
    accepted: bool,
    raw_transaction_hash: String,
    signed_transaction_hash: String,
    transaction_bytes: usize,
    witness_bytes: usize,
    cycles: u64,
    rejecting_group: Option<Rejection>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Rejection {
    source: String,
    script_hash: String,
    code_hash: String,
    exit_code: i8,
    group_cycles: u64,
    preceding_group_cycles: u64,
    preceding_groups: usize,
}

fn failure(error: &CkbError) -> Result<&TransactionScriptError> {
    error.root_cause().downcast_ref().context("ordinary verifier error is not a Script rejection")
}

fn rejected_cost(
    verifier: &TransactionScriptsVerifier<chain::Snapshot>,
    block_limit: u64,
    recorded: &Value,
) -> Result<(u64, Rejection)> {
    let ordinary = verifier.verify(block_limit).expect_err("recorded rejected transaction now succeeds");
    let ordinary = failure(&ordinary)?;
    let expected = recorded["observation"]["expected"]["error_code"].as_i64().context("missing recorded Script exit code")?;
    let reason = recorded["observation"]["reason"].as_str().context("missing pinned-node dry-run reason")?;
    ensure!(reason.contains(&ordinary.to_string()), "ordinary replay disagrees with the pinned-node Script failure");
    let mut prefix = 0u64;
    for (ordinal, (role, hash, group)) in verifier.groups_with_type().enumerate() {
        let remaining = block_limit.checked_sub(prefix).context("group replay exceeded block limit")?;
        if group.script.code_hash().as_slice() == cellscript::ckb_abi::type_id::CODE_HASH && group.script.hash_type().as_slice() == [1]
        {
            prefix += verifier.verify_single(role, hash, remaining)?;
            continue;
        }
        let completed = verifier.detailed_run(group, remaining)?;
        if completed.exit_code == 0 {
            prefix += completed.consumed_cycles;
            continue;
        }
        let observed = ScriptError::validation_failure(&group.script, completed.exit_code).source(group);
        let code_hash = chain::prefixed(group.script.code_hash().as_slice());
        ensure!(
            observed == *ordinary
                && i64::from(completed.exit_code) == expected
                && recorded["expected_verifier_code_hashes"].as_array().is_some_and(|hashes| hashes.contains(&json!(code_hash))),
            "measured group, code or exit differs from the recorded Script rejection"
        );
        let cycles = prefix.checked_add(completed.consumed_cycles).context("rejection cycle count overflow")?;
        ensure!(cycles > 0, "zero-cycle Script failure");
        let at_limit = verifier.verify(cycles).expect_err("cycle boundary unexpectedly accepted");
        ensure!(failure(&at_limit)? == ordinary, "reported cycle total does not reach the same Script failure");
        let below = verifier.verify(cycles - 1).expect_err("lower cycle limit unexpectedly accepted");
        ensure!(
            matches!(failure(&below)?.script_error(), ScriptError::ExceededMaximumCycles(_)),
            "ordinary verifier reaches the Script failure below the measured cycle limit"
        );
        return Ok((
            cycles,
            Rejection {
                source: ordinary.originating_script().to_string(),
                script_hash: chain::prefixed(hash.as_slice()),
                code_hash,
                exit_code: completed.exit_code,
                group_cycles: completed.consumed_cycles,
                preceding_group_cycles: prefix,
                preceding_groups: ordinal,
            },
        ));
    }
    anyhow::bail!("ordinary verifier rejected but ordered group replay reached no rejecting Script");
}

fn hex_field(record: &Value, key: &str) -> Result<Vec<u8>> {
    let bytes = record[key].as_str().and_then(|text| text.strip_prefix("0x")).with_context(|| format!("missing {key}"))?;
    Ok(hex::decode(bytes)?)
}

fn number(value: &Value) -> Result<u64> {
    if let Some(number) = value.as_u64() {
        return Ok(number);
    }
    let hex = value.as_str().and_then(|s| s.strip_prefix("0x")).context("missing numeric node observation")?;
    Ok(u64::from_str_radix(hex, 16)?)
}

fn committed_cycles(case: &Value) -> Result<u64> {
    let admission = &case["node_admission"];
    let rpc = &admission["estimate_cycles"]["cycles"];
    let checked = &admission["signed_node_execution"]["aggregate_cycles"];
    let pool = &admission["tx_pool"];
    let cycles = number(if checked.is_null() { rpc } else { checked })?;
    let pool_cycles = pool.get("tx_pool_cycles").unwrap_or(&pool["cycles"]);
    ensure!(cycles > 0 && cycles == number(pool_cycles)?, "node Script estimate differs from recorded pool cycles");
    Ok(cycles)
}

fn signed(case: &Value) -> Result<TransactionView> {
    let tx = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?.into_view();
    ensure!(
        tx.hash().as_slice() == hex_field(case, "raw_transaction_hash")?
            && chain::digest(tx.data().as_slice()) == case["serialized_transaction_hash"],
        "archived signed bytes differ from their hashes"
    );
    Ok(tx)
}

fn verify_inputs(snapshot: &chain::Snapshot, resolved: &ResolvedTransaction, case: &Value) -> Result<()> {
    let archived = case["inputs"].as_array().context("missing observed input Cells")?;
    ensure!(archived.len() == resolved.resolved_inputs.len(), "input Cell inventory differs");
    for (record, cell) in archived.iter().zip(&resolved.resolved_inputs) {
        let data = hex_field(record, "data")?;
        ensure!(
            cell.out_point.as_slice() == hex_field(record, "out_point")?
                && cell.cell_output.as_slice() == hex_field(record, "output")?
                && snapshot.get_cell_data(&cell.out_point).as_deref() == Some(data.as_slice()),
            "observed input data differ from the canonical predecessor"
        );
    }
    Ok(())
}

fn replay(
    chain: &Arc<chain::Chain>,
    height: u64,
    tx: &TransactionView,
    case: &Value,
    accepted: bool,
) -> Result<(u64, Option<Rejection>, String)> {
    let snapshot = chain.at(height)?;
    let tip_hash = chain::prefixed(snapshot.tip.hash().as_slice());
    let env = TxVerifyEnv::new_submit(&snapshot.tip);
    let resolved = snapshot.resolve(tx.clone())?;
    verify_inputs(&snapshot, &resolved, case)?;
    let verifier = TransactionScriptsVerifier::new(Arc::new(resolved), snapshot, chain.consensus.clone(), Arc::new(env));
    let limit = chain.consensus.max_block_cycles();
    if accepted {
        let observed = verifier.verify(limit)?;
        ensure!(observed == committed_cycles(case)?, "accepted replay differs from the node's exact aggregate cycles");
        Ok((observed, None, tip_hash))
    } else {
        let (cycles, rejection) = rejected_cost(&verifier, limit, case)?;
        Ok((cycles, Some(rejection), tip_hash))
    }
}

fn measure_case(
    chain: &Arc<chain::Chain>,
    case: &Value,
    name: &str,
    accepted: bool,
    tips: [u64; 2],
    profile: &Profile,
) -> Result<(Measurement, Value)> {
    ensure!(tips[0] <= tips[1], "invalid canonical replay interval");
    let tx = signed(case)?;
    let (cycles, rejecting_group, start_hash) = replay(chain, tips[0], &tx, case, accepted)?;
    let end_hash = if tips[0] == tips[1] {
        start_hash.clone()
    } else {
        let (end_cycles, end_rejection, end_hash) = replay(chain, tips[1], &tx, case, accepted)?;
        ensure!(
            end_cycles == cycles && end_rejection == rejecting_group,
            "cycles or Script verdict vary across the archived tip interval"
        );
        end_hash
    };
    let transaction_bytes = tx.data().as_slice().len();
    let witness_bytes = tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum();
    ensure!(
        cycles <= profile.cycles && transaction_bytes <= profile.transaction_bytes && witness_bytes <= profile.witness_bytes,
        "frozen limits exceeded by {cycles} cycles, {transaction_bytes} transaction bytes and {witness_bytes} witness bytes"
    );
    let measurement = Measurement {
        case: name.to_owned(),
        accepted,
        raw_transaction_hash: chain::prefixed(tx.hash().as_slice()),
        signed_transaction_hash: chain::digest(tx.data().as_slice()),
        transaction_bytes,
        witness_bytes,
        cycles,
        rejecting_group,
    };
    let tips = json!([{"height":tips[0], "hash":start_hash}, {"height":tips[1], "hash":end_hash}]);
    Ok((measurement, tips))
}

fn measure_history(directory: &Path, report: &Value, profile: &Profile) -> Result<(Vec<Measurement>, Value)> {
    let chain = Arc::new(chain::Chain::read(directory)?);
    ensure!(
        chain.consensus.genesis_hash().as_slice() == hex_field(report, "genesis_header_hash")?,
        "run report and block export describe different genesis headers"
    );
    let lane = report["selected_lane"].as_str().context("missing selected finance lane")?;
    let mut remaining_accepted = profile.accepted.clone();
    let mut remaining_rejected = profile.rejected.clone();
    remaining_rejected.extend(profile.delivery_rejections.get(lane).cloned());
    let cases = report["cases"].as_array().context("missing node case inventory")?;
    let heights = cases
        .iter()
        .map(|case| (case["status"] == "node-committed").then(|| number(&case["commitment"]["block_number"])).transpose())
        .collect::<Result<Vec<_>>>()?;
    let mut previous = 0;
    let mut measurements = Vec::new();
    let mut intervals = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let name = case["case"].as_str().context("missing node case name")?;
        let tips;
        let accepted = if let Some(committed) = heights[index] {
            let entry = &case["commitment"];
            ensure!(entry["status"] == "committed" && committed > previous, "campaign report is not in block order");
            chain.check_committed(
                &signed(case)?,
                committed,
                usize::try_from(number(&entry["tx_index"])?)?,
                &hex_field(entry, "block_hash")?,
            )?;
            let start = previous;
            previous = committed;
            if !profile.accepted.iter().any(|n| n == name) {
                continue;
            }
            let selected =
                remaining_accepted.iter().position(|n| n == name).with_context(|| format!("duplicate accepted case {name}"))?;
            remaining_accepted.remove(selected);
            tips = [start, committed - 1];
            true
        } else if case["status"] == "node-dry-run-rejected" {
            ensure!(
                case["submitted"] == false && case["observation"]["matched_expected"] == true,
                "rejected candidate lacks a Script verdict"
            );
            let selected =
                remaining_rejected.iter().position(|n| n == name).with_context(|| format!("unexpected rejection {name}"))?;
            remaining_rejected.remove(selected);
            chain.check_uncommitted(&signed(case)?)?;
            let end = heights[index + 1..].iter().copied().flatten().next().map_or(chain.tip_number(), |block| block - 1);
            tips = [previous, end];
            false
        } else {
            continue;
        };
        let (observation, interval) = measure_case(&chain, case, name, accepted, tips, profile)
            .with_context(|| format!("{lane} {name} signed as {}", case["serialized_transaction_hash"]))?;
        measurements.push(observation);
        intervals.push(interval);
    }
    ensure!(remaining_accepted.is_empty() && remaining_rejected.is_empty(), "missing required accepted or rejected cases");
    Ok((
        measurements,
        json!({
            "chain_export_blake2b":chain.export_hash,
            "chain_spec_blake2b":chain.spec_hash,
            "ordered_tip_intervals":intervals,
        }),
    ))
}

fn load_node_report(directory: &Path, mode: &str) -> Result<(Value, String)> {
    let path = directory.join("finance-node-report.json");
    let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
    let report: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        report["schema"] == "cellscript-finance-node-example-v1"
            && report["status"] == "passed"
            && report["execution"] == "real-disposable-pinned-node"
            && report["artifact_assurance"] == mode
            && report["compiler_snapshot_unchanged"] == true,
        "expected a passing {mode} pinned-node report"
    );
    Ok((report, chain::digest(&bytes)))
}

fn check_request(request: Request) -> Result<()> {
    let limits: Limits = serde_json::from_str(LIMITS)?;
    ensure!(limits.schema == "cellscript-finance-node-script-limits-v1" && !request.pairs.is_empty(), "missing run pairs or limits");
    let mut lanes = BTreeSet::new();
    let mut result = Vec::new();
    for pair in request.pairs {
        let (developer, developer_hash) = load_node_report(&pair.developer, "compiled")?;
        let (architect, architect_hash) = load_node_report(&pair.architect, "independent")?;
        for field in ["selected_lane", "genesis_header_hash", "ckb_binary_hash", "compiler_binary_hash", "protocol_elf_hashes"] {
            ensure!(!developer[field].is_null() && developer[field] == architect[field], "paired node identity differs in {field}");
        }
        let lane = developer["selected_lane"].as_str().context("missing finance lane")?.to_owned();
        ensure!(lanes.insert(lane.clone()), "duplicate finance lane {lane}");
        let profile = limits
            .profiles
            .iter()
            .find(|profile| profile.lanes.contains(&lane))
            .with_context(|| format!("no frozen limits for {lane}"))?;
        let (first, dev_chain) = measure_history(&pair.developer, &developer, profile)?;
        let (second, arc_chain) = measure_history(&pair.architect, &architect, profile)?;
        ensure!(first == second, "{lane} signed bytes or measured Script costs differ across assurance modes");
        eprintln!("{lane}: {} matched signed Script workloads", first.len());
        result.push(json!({
            "lane":lane,
            "compiler_binary_hash":developer["compiler_binary_hash"],
            "ckb_binary_hash":developer["ckb_binary_hash"],
            "genesis_header_hash":developer["genesis_header_hash"],
            "developer_report_blake2b":developer_hash,
            "architect_report_blake2b":architect_hash,
            "developer_chain":dev_chain,
            "architect_chain":arc_chain,
            "ceilings":{
                "cycles":profile.cycles,
                "transaction_bytes":profile.transaction_bytes,
                "witness_bytes":profile.witness_bytes,
            },
            "cases":first,
        }));
    }
    let report = json!({
        "schema":"cellscript-finance-node-script-costs-v1",
        "status":"passed",
        "scope":"CKB Script verification replay of archived signed transactions through first rejection",
        "limits_blake2b":chain::digest(LIMITS.as_bytes()),
        "cargo_lock_blake2b":chain::digest(include_bytes!("../Cargo.lock")),
        "replay_source_blake2b":chain::digest(include_bytes!("finance_node_costs.rs")),
        "chain_reader_source_blake2b":chain::digest(include_bytes!("support/finance_node_chain.rs")),
        "lanes":result,
    });
    fs::write(&request.output, serde_json::to_vec_pretty(&report)?)?;
    Ok(())
}

#[test]
#[ignore = "requires paired signed finance-node reports and canonical chain exports"]
fn archived_node_script_costs_match_and_stay_within_frozen_limits() -> Result<()> {
    let request =
        env::var_os("CELLSCRIPT_FINANCE_NODE_COST_RUNS").context("set CELLSCRIPT_FINANCE_NODE_COST_RUNS to a replay request JSON")?;
    check_request(serde_json::from_slice(&fs::read(request)?)?)
}
