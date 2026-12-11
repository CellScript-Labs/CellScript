//! Independent workload ledger for the non-financial Recipe fixture.

use super::*;
use ckb_types::prelude::*;
use serde_json::json;

const SETTLEMENT: &str = "split-work-order";

fn ledger_fields<const N: usize>(data: &[u8]) -> Result<[u64; N]> {
    ensure!(data.len() == N * 8, "unexpected fixed Work Order record length");
    let mut fields = [0; N];
    for (field, bytes) in fields.iter_mut().zip(data.chunks_exact(8)) {
        *field = u64::from_le_bytes(bytes.try_into()?);
    }
    Ok(fields)
}

fn check_ledger(genesis: &Value, split: &Value, deployed: &BTreeMap<String, packed::OutPoint>) -> Result<()> {
    use ordered_settlement::{output, signed};
    let initial = signed(genesis)?.raw();
    let transaction = signed(split)?;
    let raw = transaction.raw();
    ensure!(raw.inputs().len() == 2 && raw.outputs().len() == 5, "unexpected Work Order layout");
    let first = raw.inputs().get(0).context("missing previous Work Order")?.previous_output();
    ensure!(first == packed::OutPoint::new(initial.calc_tx_hash(), 0), "split did not consume the original work order");
    let (before, before_data) = output(&initial, 0)?;
    let (order, order_data) = output(&raw, 0)?;
    let (summary, summary_data) = output(&raw, 1)?;
    let (team_one, one_data) = output(&raw, 2)?;
    let (team_two, two_data) = output(&raw, 3)?;
    let [id, old_revision, units, previously_assigned] = ledger_fields(&before_data)?;
    let [new_id, revision, new_units, assigned] = ledger_fields(&order_data)?;
    let cut = 4;
    ensure!(
        [id, old_revision, units, previously_assigned] == [21, 0, 10, 0]
            && [new_id, revision, new_units, assigned] == [id, old_revision + 1, units, units]
            && ledger_fields::<4>(&summary_data)? == [id, revision, cut, units]
            && ledger_fields::<5>(&one_data)? == [id, revision, 1, 0, cut]
            && ledger_fields::<5>(&two_data)? == [id, revision, 2, cut, units],
        "signed work ledger does not preserve the order and partition its units"
    );
    ensure!(before.type_().as_slice() == order.type_().as_slice(), "Work Order Type changed");
    ensure!(team_one.type_().as_slice() == team_two.type_().as_slice(), "assignments belong to different groups");
    let summary_type = summary.type_().to_opt().context("missing summary Type")?;
    let receipt_hash = summary_type.calc_script_hash();
    let [advance_type, assign_type] =
        [order.type_().to_opt().context("missing advancing Type")?, team_one.type_().to_opt().context("missing assignment Type")?];
    ensure!(
        advance_type.args().raw_data().as_ref() == receipt_hash.as_slice()
            && assign_type.args().raw_data().as_ref() == receipt_hash.as_slice(),
        "both readers must link to the exact summary Type"
    );
    ensure!(deployed.len() == 3, "expected three deployed Work Order artifacts");
    for script in [advance_type, summary_type, assign_type] {
        let digest = hex0x(script.code_hash().as_slice());
        let point = deployed.get(&digest).context("work group does not select a paired executable")?;
        ensure!(
            script.hash_type().as_slice() == [4]
                && raw.cell_deps().into_iter().any(|dep| dep.dep_type().as_slice() == [0] && dep.out_point() == *point),
            "work group did not use its exact code dependency"
        );
    }
    let evidence = &split["work_order"];
    ensure!(
        evidence["live_output_data"] == json!([order_data, summary_data, one_data, two_data].map(|data| hex0x(&data))),
        "actual live output data differs from the signed work ledger"
    );
    ensure!(
        evidence["planning"]["opaque"]["status"] == "unknown"
            && evidence["planning"]["opaque"]["outputs"] == json!([{"action":"assign","port":"team-2"}]),
        "opaque assignment was not reported"
    );
    for (name, marker) in [
        ("missing_child", "requires Action 'summarize'"),
        ("contradictory_exact_role", "PB206"),
        ("overlap", "overlaps prior units"),
        ("ceiling", "ceiling"),
    ] {
        ensure!(
            evidence["planning"][name].as_str().is_some_and(|message| message.contains(marker)),
            "missing Work Order planning result {name}"
        );
    }
    ensure!(
        evidence["allocation"]
            == json!({"status":"compatible","allocations":[
                {"output":{"action":"assign","port":"team-1"},"index":2,"start":0,"end":cut},
                {"output":{"action":"assign","port":"team-2"},"index":3,"start":cut,"end":units},
            ]}),
        "recorded allocation differs from the signed ledger"
    );
    let cycles = evidence["vm_cycles"].as_u64().context("unrecorded CKB-VM cycles")?;
    let node_cycles = |measurement: &str| -> Result<u64> {
        let hex = split["node_admission"][measurement]["cycles"]
            .as_str()
            .and_then(|cycles| cycles.strip_prefix("0x"))
            .with_context(|| format!("missing node cycles for {measurement}"))?;
        Ok(u64::from_str_radix(hex, 16)?)
    };
    let witness_bytes = transaction.witnesses().into_iter().map(|field| field.raw_data().len()).sum::<usize>();
    ensure!(
        split["serialized_transaction_hash"] == hex0x(&ckb_blake2b256(transaction.as_slice())?)
            && evidence["budget"] == json!({"cycles":5_000_000,"transaction_bytes":2_048,"witness_bytes":256})
            && cycles > 0
            && cycles <= 5_000_000
            && node_cycles("estimate_cycles")? == cycles
            && node_cycles("tx_pool")? == cycles
            && witness_bytes <= 256
            && transaction.as_slice().len() <= 2_048,
        "independent Work Order resource comparison failed"
    );
    Ok(())
}

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == "work-order-recipe", "expected the Work Order Recipe lane");
    let hashes = developer["protocol_elf_hashes"].as_object().context("missing Work Order artifacts")?;
    let hashes = hashes.values().map(|hash| hash.as_str().context("invalid Work Order artifact hash")).collect::<Result<Vec<_>>>()?;
    let mut genesis = None;
    let mut split = None;
    let mut deployments = Vec::new();
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing Work Order case name")?;
        for field in ["case", "status", "transaction", "raw_transaction_hash", "serialized_transaction_hash", "capacity", "work_order"]
        {
            ensure!(dev[field] == arc[field], "{name}: paired {field} differs");
        }
        ensure!(dev["status"] == "node-committed", "{name}: missing node commitment");
        match name {
            "create-work-order" => genesis = Some(dev),
            SETTLEMENT => {
                ensure!(compare_bundle(dev, arc, name)?, "missing Work Order bundle");
                claim_swap_batch::compare_recipe(dev, arc, name, 3, 0)?;
                split = Some(dev);
            }
            name if name.starts_with("deploy-work-order-programs") => deployments.push(dev),
            _ => anyhow::bail!("unexpected Work Order case {name}"),
        }
    }
    let split = split.context("missing committed Work Order split")?;
    let deployed = deployment_executables(deployments.into_iter(), &hashes)?;
    check_ledger(genesis.context("missing committed original Work Order")?, split, &deployed)?;
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &[split], cellc, DeveloperReplay::Shared)
}
