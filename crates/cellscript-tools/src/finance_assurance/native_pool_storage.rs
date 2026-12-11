//! Qualify signed native-pool storage and independently reconcile its capacity.

use super::*;
use ckb_types::{core::Capacity, packed, prelude::*};

const STEPS: [&str; 4] =
    ["native-storage-open-four-fragments", "native-storage-expand", "native-storage-contract", "native-storage-close"];
const REJECTIONS: [&str; 3] =
    ["native-storage-reject-foreign-sponsor", "native-storage-reject-history-replacement", "native-storage-reject-refund-redirect"];
const RECIPE_SOURCE: &str = "finance_node/native_pool_storage_recipe.rs";
const RECIPE_ROOTS: [&str; 4] = ["open-storage-page", "expand-storage-page", "contract-storage-page", "close-storage-page"];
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

struct PoolSnapshot {
    out_point: packed::OutPoint,
    pool_type: packed::Byte32,
    pool_lock: packed::Byte32,
    record: [u8; 40],
}

impl PoolSnapshot {
    fn read(case: &Value) -> Result<Self> {
        let raw = ordered_settlement::signed(case)?.raw();
        let (cell, data) = ordered_settlement::output(&raw, 0)?;
        let pool_type = cell.type_().to_opt().context("missing pool state Type")?.calc_script_hash();
        let revision = data.get(256..264).context("missing native pool revision")?;
        let mut record = [0; 40];
        record[..8].copy_from_slice(revision);
        record[8..].copy_from_slice(&ckb_blake2b256(&data)?);
        Ok(Self {
            out_point: packed::OutPoint::new(raw.calc_tx_hash(), 0),
            pool_type,
            pool_lock: cell.lock().calc_script_hash(),
            record,
        })
    }

    fn check_page(&self, step: usize, case: &Value, opening: &mut Option<[u8; 40]>) -> Result<()> {
        if step == 3 {
            return Ok(());
        }
        let raw = ordered_settlement::signed(case)?.raw();
        let (page, bytes) = ordered_settlement::output(&raw, 0)?;
        let binding = [page.lock().calc_script_hash().as_slice(), self.pool_type.as_slice(), self.pool_lock.as_slice()].concat();
        ensure!(bytes.get(..32) == Some(&ckb_blake2b256(&binding)?[..]), "storage page belongs to a different pool or owner");
        ensure!(bytes.get(bytes.len() - 40..) == Some(&self.record[..]), "storage page snapshot differs from the signed pool state");
        if step < 2 {
            let deps = raw.cell_deps();
            let dependency = deps.into_iter().last().context("storage Recipe omitted the pool state dependency")?;
            ensure!(
                dependency == packed::CellDep::new_builder().out_point(self.out_point.clone()).build(),
                "wrong storage pool state dependency"
            );
        }
        if step == 0 {
            *opening = Some(self.record);
        }
        if step == 1 {
            ensure!(
                bytes.get(32..72) == opening.as_ref().map(|snapshot| snapshot.as_slice()),
                "expanded page dropped the original snapshot"
            );
        }
        Ok(())
    }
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
    let uses_recipe = developer["application_compiled_source_hashes"][RECIPE_SOURCE].is_string();
    let mut pool_snapshot = None;
    let mut opening_snapshot = None;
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
        if uses_recipe && matches!(name, "native-pool-initialise-real-reserves" | "native-pool-a-for-b-exact-input") {
            ensure!(dev["status"] == "node-committed", "missing signed pool state for storage");
            pool_snapshot = Some(PoolSnapshot::read(dev)?);
        }
        if STEPS.contains(&name) {
            ensure!(
                STEPS.get(steps) == Some(&name) && dev["status"] == "node-committed" && bundle,
                "{name}: incomplete storage lineage"
            );
            check_capacity(steps, dev, &mut predecessor).with_context(|| name.to_owned())?;
            if uses_recipe {
                super::claim_swap_batch::compare_recipe(dev, arc, name, 1, 0)?;
                ensure!(
                    dev["recipe"]["definition"]["roots"] == serde_json::json!([RECIPE_ROOTS[steps]]),
                    "{name}: wrong storage Recipe"
                );
                pool_snapshot.as_ref().context("missing signed snapshot predecessor")?.check_page(
                    steps,
                    dev,
                    &mut opening_snapshot,
                )?;
            }
            steps += 1;
        }
        if name == STEPS[3] {
            first_close = Some([dev, arc]);
        }
        if name == "native-storage-reinclude-identical-close" {
            let [dev_first, arc_first] = first_close.context("missing first storage closure")?;
            ensure!(
                !repeated_close && dev["status"] == "node-committed" && dev_first["transaction"] == dev["transaction"],
                "the reincluded refund differs from the original signed close"
            );
            if uses_recipe {
                for (first, replay) in [(dev_first, dev), (arc_first, arc)] {
                    ensure!(
                        first["recipe"] == replay["recipe"]
                            && first["inputs"] == replay["inputs"]
                            && first["serialized_transaction_hash"] == replay["serialized_transaction_hash"],
                        "storage re-inclusion changed the Recipe or its signed Cells"
                    );
                }
            }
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
