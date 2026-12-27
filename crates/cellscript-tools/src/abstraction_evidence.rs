//! Reconcile the opt-in observations with the independent inventory and
//! the existing v3 oracle. A checksum is a freshness check, never a budget.
use anyhow::{bail, ensure, Context, Result};
use cellscript::abstraction_review::observations::{Sample, SampleSet};
use ckb_types::{packed, prelude::*};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
mod comparison;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    schema: String,
    baseline: String,
    policy: String,
    vm_configuration: Value,
    subject_sha256: BTreeMap<String, String>,
    budgets: Value,
    subjects: Vec<Subject>,
    scans: BTreeMap<String, (usize, i8, usize)>,
    rollover: BTreeMap<String, i8>,
    transfer: BTreeMap<String, i8>,
    results: [i8; 4],
    quotes: [i8; 9],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Subject {
    id: String,
    control: String,
    claim: String,
    evidence: Vec<String>,
    excludes: String,
}

struct Expected {
    entry: &'static str,
    exit: i8,
    policy: &'static str,
    width: Option<usize>,
    scan: Option<(usize, usize)>,
}

const MODES: [(&str, &str); 2] = [("standard", cellscript::COMPILATION_POLICY), ("diagnostic:ff", "diagnostic-no-optimizations")];

fn expected(inv: &Inventory, family: &str) -> BTreeMap<String, Expected> {
    let mut cases = BTreeMap::new();
    let normal = cellscript::COMPILATION_POLICY;
    let verify = "action:verify";
    match family {
        "rollover" | "transfer" => {
            let (entry, paths) =
                if family == "rollover" { ("action:roll", &inv.rollover) } else { ("action:transfer", &inv.transfer) };
            for form in ["relation", "explicit"] {
                for (path, &exit) in paths {
                    cases.insert(format!("{family}/{form}/{path}"), Expected { entry, exit, policy: normal, width: None, scan: None });
                }
            }
        }
        "scans" => {
            for (path, &(count, exit, probes)) in &inv.scans {
                cases.insert(
                    format!("scan/{path}"),
                    Expected { entry: verify, exit, policy: normal, width: None, scan: Some((count, probes)) },
                );
            }
        }
        "results" => {
            for width in [17, 33, 66] {
                for shape in ["flat", "direct", "wrapped"] {
                    for (mode, policy) in MODES {
                        for (i, exit) in inv.results.into_iter().enumerate() {
                            cases.insert(
                                format!("result/{width}/{shape}/{mode}/{i}"),
                                Expected { entry: verify, exit, policy, width: Some(width), scan: None },
                            );
                        }
                    }
                }
            }
        }
        "quotes" => {
            for tagged in [false, true] {
                for (mode, policy) in MODES {
                    for (i, exit) in inv.quotes.into_iter().enumerate() {
                        cases.insert(
                            format!("quotes/{tagged}/{mode}/{i}"),
                            Expected { entry: verify, exit, policy, width: Some(17), scan: None },
                        );
                    }
                }
            }
        }
        _ => unreachable!("closed suite inventory"),
    }
    cases
}

fn check_transaction(row: &Sample) -> Result<()> {
    let tx = packed::Transaction::from_slice(&hex::decode(&row.packed_transaction)?).context("invalid packed transaction")?;
    ensure!(tx.serialized_size_in_block() as u64 == row.transaction_bytes, "transaction size mismatch");
    let witnesses = tx.witnesses().into_iter().map(|w| w.raw_data().len() as u64).sum::<u64>();
    ensure!(witnesses == row.witness_bytes, "witness size mismatch");
    let outputs = tx
        .raw()
        .outputs()
        .into_iter()
        .enumerate()
        .filter_map(|(i, c)| {
            c.type_().to_opt().filter(|s| hex::encode(s.calc_script_hash().as_slice()) == row.group_script_hash).map(|_| i)
        })
        .collect::<Vec<_>>();
    ensure!(outputs == row.group_outputs, "output group membership mismatch");
    ensure!(
        row.group_inputs.windows(2).all(|w| w[0] < w[1]) && row.group_inputs.iter().all(|i| *i < tx.raw().inputs().len()),
        "invalid input coordinates"
    );
    ensure!(row.input_occupied_shannons > 0 && row.code_occupied_shannons > 0, "missing capacity observations");
    Ok(())
}

fn require_cases<'a>(expected: &BTreeMap<String, Expected>, actual: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut missing = expected.keys().map(String::as_str).collect::<BTreeSet<_>>();
    for id in actual {
        ensure!(missing.remove(id), "unexpected or duplicate case {id}");
    }
    ensure!(missing.is_empty(), "missing required cases {missing:?}");
    Ok(())
}

fn validate_family(inv: &Inventory, family: &str, set: &SampleSet) -> Result<()> {
    set.validate().map_err(anyhow::Error::msg)?;
    let required = expected(inv, family);
    require_cases(&required, set.rows.iter().map(|s| s.case.as_str()))?;
    let mut identities = BTreeMap::new();
    for row in &set.rows {
        let spec = &required[&row.case];
        ensure!(
            row.entry == spec.entry && row.exit == spec.exit && row.policy == spec.policy,
            "changed outcome or policy for {}",
            row.case
        );
        ensure!(row.vm_version == 2 && row.isa == 3, "VM version or ISA changed");
        ensure!(row.static_stack_bytes.is_some_and(|s| s >= row.frame_bytes.into()), "missing required static stack bound");
        ensure!(
            row.group_cycles <= inv.vm_configuration["group_cycle_limit"].as_u64().context("missing cycle limit")?,
            "group limit exceeded"
        );
        for hash in [&row.source_content_hash, &row.entry_contract_id, &row.interface_hash] {
            ensure!(hash.len() == 64 && hex::decode(hash).is_ok(), "invalid subject digest");
        }
        check_transaction(row).with_context(|| row.case.clone())?;
        let (base, _) = row.case.rsplit_once('/').context("case path")?;
        let identity = (
            &row.source_content_hash,
            &row.elf_sha256,
            &row.typed_semantics_hash,
            &row.entry_contract_id,
            &row.interface_hash,
            &row.group_script_hash,
            row.elf_bytes,
            row.text_bytes,
            row.frame_bytes,
            row.static_stack_bytes,
        );
        ensure!(identities.insert(base, identity).is_none_or(|old| old == identity), "inconsistent subject {base}");
        if let Some((count, probes)) = spec.scan {
            ensure!(
                row.group_inputs.iter().copied().eq(0..count) && row.group_outputs.len() == usize::from(count == 0),
                "wrong scan size"
            );
            ensure!(row.group_data_indices.iter().copied().eq(0..probes as u64), "wrong termination or rejection position");
        }
        if let Some(width) = spec.width {
            if spec.policy != cellscript::COMPILATION_POLICY || !row.return_copies.is_empty() {
                let [a, b] = row.return_copies.as_slice() else { bail!("two fixed result calls required") };
                ensure!(
                    a.width as usize == width && b.width == a.width && a.offset.abs_diff(b.offset) >= a.width,
                    "overlapping or wrong width returns"
                );
                ensure!(
                    a.first_live_bytes_at_receive.is_none() && b.first_live_bytes_at_receive.as_ref() == Some(&a.bytes),
                    "first result overwritten by second"
                );
                ensure!(
                    [a, b].iter().all(|c| c.caller_frame <= row.frame_bytes
                        && c.offset.is_multiple_of(8)
                        && c.pointer_slot.is_multiple_of(8)
                        && c.pointer_slot.checked_add(8).is_some_and(|end| end <= c.offset)
                        && c.setup_pc < c.receive_pc),
                    "invalid return frame"
                );
                let copies = row.execution.get("return-copy").context("missing copy sites")?;
                ensure!(
                    a.instruction_cycles.checked_add(b.instruction_cycles) == Some(copies.instruction_cycles)
                        && a.instructions.checked_add(b.instructions) == Some(copies.instructions),
                    "inconsistent copy totals"
                );
                if family == "results" {
                    let mut first = vec![0; width];
                    if row.case.ends_with("/1") || row.case.ends_with("/2") {
                        first[0] = 1;
                        first[1..].fill(b'x');
                        first[width - 1] = b'z';
                    }
                    ensure!(
                        a.bytes == hex::encode(first) && b.bytes == hex::encode(vec![0; width]),
                        "changed observable return bytes"
                    );
                }
            }
        } else {
            ensure!(row.return_copies.is_empty(), "unexpected fixed result retention");
        }
    }

    let subjects = set
        .rows
        .iter()
        .map(|s| {
            (
                &s.case,
                &s.source_content_hash,
                &s.entry,
                &s.policy,
                &s.elf_sha256,
                &s.typed_semantics_hash,
                &s.interface_hash,
                &s.entry_contract_id,
                &s.serialized_transaction_hash,
                &s.resolved_cells_sha256,
                s.exit,
            )
        })
        .collect::<Vec<_>>();
    let digest = hex::encode(Sha256::digest(serde_json::to_vec(&subjects)?));
    ensure!(inv.subject_sha256.get(family) == Some(&digest), "changed {family} source, deployment, outcome or input fingerprint");
    Ok(())
}

fn check_corpus(report: &Value, multi: &Value, rows: &BTreeMap<&str, &Sample>) -> Result<()> {
    let runs = report["executions"].as_array().context("executions")?;
    let by_id = runs.iter().map(|r| Ok((r["name"].as_str().context("case name")?, r))).collect::<Result<BTreeMap<_, _>>>()?;
    ensure!(runs.len() == 1830 && by_id.len() == runs.len(), "changed v3 execution inventory");
    for count in [1, 2, 4, 8] {
        for index in 0..count {
            for valid in [true, false] {
                let name = format!("policy-actions-{count}-width-32/action-{index}/valid-{valid}");
                let row = by_id.get(name.as_str()).context("missing policy selection")?;
                ensure!(row["witness_bytes"] == 137 && (row["oracle_exit_code"] == 0) == valid, "policy witness or outcome changed");
            }
        }
    }
    for (name, control) in [
        ("scan/1/one", "group-bound-1/count-1/valid-true"),
        ("scan/16/full", "group-bound-16/count-16/valid-true"),
        ("scan/16/zero-last", "group-bound-16/count-16/valid-false"),
        ("scan/16/excess", "group-bound-16/count-17/valid-true"),
        ("rollover/relation/8", "schema-roll/cellscript/7/8"),
        ("rollover/relation/7", "schema-roll/cellscript/7/7"),
        ("rollover/relation/9", "schema-roll/cellscript/7/9"),
    ] {
        let sample = rows.get(name).context("missing scan or rollover control")?;
        let row = by_id.get(control).context("missing independent execution")?;
        ensure!(
            row["elf_sha256"] == sample.elf_sha256
                && row["group"]["observation"]["cycles"] == sample.group_cycles
                && row["oracle_exit_code"] == sample.exit
                && row["serialized_transaction_hash"] == sample.serialized_transaction_hash
                && row["transaction"]["observation"]["cycles"] == serde_json::json!(sample.transaction_cycles),
            "{name} differs from {control}"
        );
    }
    for out in ["7", "8", "9"] {
        let relation = rows.get(format!("rollover/relation/{out}").as_str()).context("missing relation")?;
        let explicit = rows.get(format!("rollover/explicit/{out}").as_str()).context("missing explicit")?;
        ensure!(
            relation.elf_sha256 == explicit.elf_sha256
                && relation.packed_transaction == explicit.packed_transaction
                && relation.group_cycles == explicit.group_cycles,
            "rollover erasure lost"
        );
    }
    let transfer = rows.get("transfer/relation/7-7-correct").context("missing transfer")?;
    ensure!(transfer.transaction_cycles.is_some_and(|n| n <= 9500), "transfer exceeds the existing ceiling");
    for row in multi["rows"].as_array().context("multi-script rows")? {
        let total = &row["transaction"]["observation"];
        if row["name"] == "None" {
            let groups = row["groups"].as_array().context("groups")?;
            let sum = groups.iter().try_fold(0u64, |n, group| n.checked_add(group["observation"]["cycles"].as_u64()?));
            ensure!(groups.len() == 5 && sum.is_some() && sum == total["cycles"].as_u64(), "successful group sum changed");
        } else {
            ensure!(total["status"] == "unavailable" && total.get("cycles").is_none(), "invented rejected transaction total");
        }
    }
    Ok(())
}

pub fn check(root: &Path, corpus: &Path, multi: &Path, dir: &Path) -> Result<()> {
    let bytes = fs::read(root.join("tests/fixtures/cost_corpus/abstractions.json"))?;
    let digest = hex::encode(Sha256::digest(&bytes));
    let inv: Inventory = serde_json::from_slice(&bytes)?;
    ensure!(
        inv.schema == "cellscript-abstraction-inventory-v1"
            && inv.policy == cellscript::COMPILATION_POLICY
            && inv.baseline.len() == 40,
        "unsupported inventory"
    );
    let subjects = inv.subjects.iter().map(|s| s.id.as_str()).collect::<BTreeSet<_>>();
    ensure!(
        subjects == BTreeSet::from(["erasure", "representation", "scale", "composition"])
            && inv.subjects.len() == 4
            && inv
                .subjects
                .iter()
                .all(|s| !s.control.is_empty() && !s.claim.is_empty() && !s.excludes.is_empty() && !s.evidence.is_empty()),
        "missing subject"
    );
    ensure!(inv.rollover.len() == 3 && inv.transfer.len() == 6 && inv.scans.len() == 10, "incomplete controls");
    ensure!(
        inv.results == [0, 0, 5, 5]
            && inv.quotes == [0, 0, 0, 0, 0, 5, 5, 5, 5]
            && inv.transfer.values().filter(|&&n| n != 0).count() == 5
            && inv.rollover.values().filter(|&&n| n != 0).count() == 2
            && inv.scans.values().filter(|v| v.1 != 0).count() == 4,
        "lost rejection coverage"
    );
    ensure!(
        inv.subject_sha256.len() == 5
            && inv.baseline == "bfaddfe2a1e696ebca5a1a021dd8d658ff23d7c2"
            && inv.budgets
                == serde_json::json!({
                    "growth":"tests/fixtures/cost_corpus/growth_budgets.json","composition":"tests/fixtures/cost_corpus/multi_script_budgets.json",
                    "transfer_success_cycles":9500,"order_success_cycles":6000000,"order_packed_bytes":4096,"order_witness_bytes":512
                }),
        "incompatible subject or budget mapping"
    );
    let report: Value = serde_json::from_slice(&fs::read(corpus)?)?;
    let source = &report["provenance"];
    let mut sets = Vec::new();
    for family in ["rollover", "transfer", "scans", "results", "quotes"] {
        let set = SampleSet::load(&dir.join(format!("{family}.json"))).map_err(|err| anyhow::anyhow!("{err}"))?;
        ensure!(
            set.inventory_sha256 == digest
                && source["source_commit"] == set.source_commit
                && source["tracked_diff_sha256"] == set.tracked_diff_sha256
                && source["untracked_source_sha256"] == set.untracked_source_sha256
                && source["rust_toolchain"] == set.rust_toolchain
                && source["compiler_version"] == set.compiler_version
                && source["source_dirty"] == set.source_dirty
                && source["cargo_lock_sha256"] == set.cargo_lock_sha256
                && set.vm_configuration == inv.vm_configuration
                && set.vm_configuration == source["vm_configuration"],
            "stale {family} configuration, inventory or revision"
        );
        validate_family(&inv, family, &set).with_context(|| format!("validate {family}"))?;
        sets.push(set);
    }
    let rows = sets.iter().flat_map(|s| s.rows.iter().map(|r| (r.case.as_str(), r))).collect::<BTreeMap<_, _>>();
    check_corpus(&report, &serde_json::from_slice(&fs::read(multi)?)?, &rows)?;
    let comparisons = comparison::decisions(&rows)?;
    let report = serde_json::json!({"schema":"cellscript-abstraction-decisions-v1",
        "inventory_sha256":digest,"provenance":source,
        "observations":sets.iter().map(|s|&s.observations_sha256).collect::<Vec<_>>(),
        "metrics":"candidate minus control in field units per path, no aggregation",
        "comparisons":comparisons});
    fs::write(dir.join("decisions.json"), serde_json::to_vec_pretty(&report)?)?;
    println!("{} independently reconciled abstraction observations", rows.len());
    Ok(())
}

#[test]
fn required_case_ids_cannot_be_replaced_by_duplicate_successes() {
    let inventory: Inventory = serde_json::from_str(include_str!("../../../tests/fixtures/cost_corpus/abstractions.json")).unwrap();
    for (family, n) in [("scans", 10), ("transfer", 12), ("rollover", 6), ("quotes", 36), ("results", 72)] {
        let rows = expected(&inventory, family);
        assert_eq!(rows.len(), n);
        let ids = rows.keys().map(String::as_str);
        require_cases(&rows, ids.clone()).unwrap();
        assert!(require_cases(&rows, ids.clone().filter(|id| rows[*id].exit == 0)).is_err());
        assert!(require_cases(&rows, ids.clone().skip(1).chain(ids.clone().skip(1).take(1))).is_err());
        assert!(require_cases(&rows, ids.skip(1).chain(["another-case"])).is_err());
    }
}
