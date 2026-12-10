//! Qualify signed native-pool storage and independently reconcile its capacity.

use super::*;
use ckb_types::{core::Capacity, packed, prelude::*};

const STEPS: [&str; 4] =
    ["native-storage-open-four-fragments", "native-storage-expand", "native-storage-contract", "native-storage-close"];
const REJECTIONS: [&str; 3] =
    ["native-storage-reject-foreign-sponsor", "native-storage-reject-history-replacement", "native-storage-reject-refund-redirect"];
const LENGTHS: [usize; 5] = [0, 72, 112, 72, 0];
const FEE: u64 = 100_000_000;

fn occupied(cell: &packed::CellOutput, length: usize) -> Result<u64> {
    Ok(cell.occupied_capacity(Capacity::bytes(length)?)?.as_u64())
}

fn check_capacity(step: usize, report: &Value, predecessor: &mut Option<packed::OutPoint>) -> Result<()> {
    let entity = packed::Transaction::from_slice(&hex_field(report, "transaction")?)?;
    let tx = entity.raw();
    let [old_bytes, new_bytes] = [LENGTHS[step], LENGTHS[step + 1]];
    let records = report["inputs"].as_array().context("missing resolved input cells")?;
    let first_funder = usize::from(old_bytes > 0);
    let change_index = usize::from(new_bytes > 0);
    ensure!(
        records.len() == tx.inputs().len()
            && records.len() == if step == 0 { 4 } else { 2 }
            && tx.outputs().len() == change_index + 1
            && tx.outputs_data().len() == tx.outputs().len(),
        "unexpected storage transaction layout"
    );
    let refund = tx.outputs().get(change_index).context("missing owner refund")?;
    ensure!(refund.type_().is_none() && tx.outputs_data().get(change_index).unwrap().raw_data().is_empty(), "non-wallet refund");
    let mut storage = 0;
    let mut funding = 0u128;
    let mut page_type = None;
    for (index, evidence) in records.iter().enumerate() {
        let point = packed::OutPoint::from_slice(&hex_field(evidence, "out_point")?)?;
        ensure!(tx.inputs().get(index).unwrap().previous_output() == point, "resolved Cell differs from signed input");
        let cell = packed::CellOutput::from_slice(&hex_field(evidence, "output")?)?;
        let length = hex_field(evidence, "data")?.len();
        ensure!(cell.lock() == refund.lock(), "funding or storage Lock differs from the refund owner");
        if index < first_funder {
            ensure!(Some(point) == *predecessor && length == old_bytes && cell.type_().is_some(), "storage predecessor changed");
            storage = occupied(&cell, length)?;
            ensure!(u64::from(cell.capacity()) == storage, "input storage also carries spendable principal");
            page_type = cell.type_().to_opt();
        } else {
            ensure!(length == 0 && cell.type_().is_none(), "foreign liability supplied as wallet funding");
            funding += u128::from(u64::from(cell.capacity()));
        }
    }
    let mut next = 0;
    if new_bytes > 0 {
        let page = tx.outputs().get(0).unwrap();
        let length = tx.outputs_data().get(0).unwrap().raw_data().len();
        let actual_type = page.type_().to_opt();
        ensure!(
            length == new_bytes
                && page.lock() == refund.lock()
                && actual_type.is_some()
                && (old_bytes == 0 || page_type == actual_type),
            "invalid storage successor"
        );
        next = occupied(&page, length)?;
        ensure!(u64::from(page.capacity()) == next, "output storage also carries spendable principal");
        *predecessor = Some(packed::OutPoint::new(tx.calc_tx_hash(), 0));
    }
    let refund_capacity = u64::from(refund.capacity());
    ensure!(
        refund_capacity >= occupied(&refund, 0)?
            && funding >= u128::from(FEE)
            && funding + u128::from(storage) == u128::from(refund_capacity) + u128::from(next) + u128::from(FEE)
            && report["capacity"]["fee_shannons"] == FEE,
        "signed capacity settlement differs from the owner-funded storage and fee equation"
    );
    Ok(())
}

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == "native-pool-storage", "expected the native pool storage lane");
    let mut replays = Vec::new();
    let mut predecessor = None;
    let mut steps = 0;
    let mut rejections = BTreeSet::new();
    let mut reconciliation = false;
    let mut first_close = None;
    let mut repeated_close = false;
    let mut rollback = false;
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing case name")?;
        for field in [
            "case",
            "status",
            "transaction",
            "inputs",
            "capacity",
            "expected_verifier_code_hashes",
            "transaction_bytes",
            "witness_bytes",
            "submitted",
        ] {
            ensure!(dev[field] == arc[field], "{name}: {field} differs between assurance modes");
        }
        for field in ["node_admission", "commitment", "observation"] {
            ensure!(execution_observation(dev[field].clone()) == execution_observation(arc[field].clone()), "{name}: {field} differs");
        }
        let bundle = compare_bundle(dev, arc, name)?;
        if STEPS.contains(&name) {
            ensure!(
                STEPS.get(steps) == Some(&name) && dev["status"] == "node-committed" && bundle,
                "{name}: incomplete storage lineage"
            );
            check_capacity(steps, dev, &mut predecessor).with_context(|| name.to_owned())?;
            steps += 1;
        }
        if name == STEPS[3] {
            first_close = Some(&dev["transaction"]);
        }
        if name == "native-storage-reinclude-identical-close" {
            ensure!(
                !repeated_close && dev["status"] == "node-committed" && first_close == Some(&dev["transaction"]),
                "the reincluded refund differs from the original signed close"
            );
            repeated_close = true;
        }
        if name == "native-storage-rollback-reconciliation" {
            ensure!(
                !rollback && repeated_close && execution_observation(dev.clone()) == execution_observation(arc.clone()),
                "rollback observations differ"
            );
            for entry in [dev, arc] {
                ensure!(
                    entry["status"] == "matched"
                        && entry["restored_inputs"] == true
                        && entry["original"]["block_hash"].is_string()
                        && entry["reincluded"]["block_hash"].is_string()
                        && entry["original"]["block_hash"] != entry["reincluded"]["block_hash"],
                    "the rollback did not restore and reinclude the same closure"
                );
            }
            rollback = true;
        }
        if REJECTIONS.contains(&name) {
            ensure!(
                dev["status"] == "node-dry-run-rejected" && dev["submitted"] == false && rejections.insert(name),
                "{name}: missing exact rejection"
            );
        }
        if name == "native-storage-pool-and-refund-reconciliation" {
            ensure!(!reconciliation && dev == arc && dev["status"] == "matched", "native pool reconciliation differs");
            reconciliation = true;
        }
        if bundle {
            replays.push(dev);
        }
    }
    ensure!(
        steps == STEPS.len() && rejections.len() == REJECTIONS.len() && reconciliation && rollback,
        "incomplete storage lifecycle evidence"
    );
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &replays, cellc, DeveloperReplay::Shared)
}
