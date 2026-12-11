//! Reconcile the signed check-only lifecycle across both on-chain routes.

use super::{
    delegated_settlement::{reserve_amount, value, word},
    ordered_settlement::{credit, debit, output, signed, witness, Cell},
    *,
};
use ckb_types::{packed, prelude::*};
use serde_json::json;

const OPERATIONS: [(&str, u64, u64); 8] = [
    ("initialise", 0, 1),
    ("add-liquidity", 3, 3),
    ("swap-a-for-b", 1, 7),
    ("swap-b-for-a", 2, 7),
    ("swap-a-for-b-exact-out", 7, 7),
    ("swap-b-for-a-exact-out", 8, 7),
    ("donate", 12, 9),
    ("remove-liquidity", 4, 5),
];

#[derive(PartialEq, Eq)]
struct Effect {
    pool: [u128; 3],
    wallets: [[u128; 2]; 2],
    capacity: u64,
}

fn input(raw: &packed::RawTransaction, case: &Value, slot: usize) -> Result<Cell> {
    let point = raw.inputs().get(slot).context("missing signed input")?.previous_output();
    let record = &case["inputs"][slot];
    ensure!(point.as_slice() == hex_field(record, "out_point")?, "observed input is not the signed predecessor");
    Ok((packed::CellOutput::from_slice(&hex_field(record, "output")?)?, hex_field(record, "data")?))
}

fn wallet_postings(
    cell: &Cell,
    owners: &[packed::Script; 2],
    assets: &[packed::Script; 2],
    balances: &mut [[u128; 2]; 2],
    apply: fn(&mut u128, u128) -> Result<()>,
) -> Result<()> {
    if let Some(owner) = owners.iter().position(|lock| lock == &cell.0.lock())
        && let Some(asset) = assets.iter().position(|asset| cell.0.type_().to_opt().as_ref() == Some(asset))
    {
        apply(&mut balances[owner][asset], value(&cell.0, &cell.1, &assets[asset])?)?;
    }
    Ok(())
}

fn reconcile(report: &Value, cases: &BTreeMap<&str, &Value>) -> Result<Vec<Effect>> {
    let funded = *cases.get("hook-fund-second-liquidity-owner").context("missing funded holder cells")?;
    ensure!(funded["status"] == "node-committed", "holder funding did not commit");
    let funding = signed(funded)?.raw();
    let funded = [output(&funding, 0)?, output(&funding, 1)?, output(&funding, 2)?, output(&funding, 3)?];
    let owners = [funded[0].0.lock(), funded[2].0.lock()];
    let assets =
        [funded[0].0.type_().to_opt().context("missing first asset")?, funded[1].0.type_().to_opt().context("missing second asset")?];
    ensure!(owners[0] != owners[1] && assets[0] != assets[1], "lifecycle fixture needs two distinct owners and assets");
    let mut wallets = [[0; 2]; 2];
    for cell in &funded {
        wallet_postings(cell, &owners, &assets, &mut wallets, credit)?;
    }
    ensure!(report["hook_lifecycle"]["opening_wallets"] == json!(wallets), "incorrect opening wallet inventory");

    let mut effects = Vec::new();
    let mut predecessor =
        signed(cases.get("real-pool-bootstrap-without-type-id-claim").context("missing committed bootstrap")?)?.raw();
    for (index, (label, mode, before)) in OPERATIONS.into_iter().enumerate() {
        let name = format!("lifecycle-{label}");
        let case = *cases.get(name.as_str()).with_context(|| format!("missing {name}"))?;
        ensure!(case["status"] == "node-committed", "{name} did not commit");
        let tx = signed(case)?;
        let raw = tx.raw();
        let pool_slot = usize::from(index == 0);
        let (prior, prior_data) = input(&raw, case, pool_slot)?;
        let prior_outpoint = raw.inputs().get(pool_slot).context("missing prior pool")?.previous_output();
        let (next, next_data) = output(&raw, 0)?;
        let pool_id = next.type_().to_opt().context("missing pool Type")?.calc_script_hash();
        ensure!(
            prior_outpoint == packed::OutPoint::new(predecessor.calc_tx_hash(), 0)
                && output(&predecessor, 0)? == (prior.clone(), prior_data.clone())
                && prior.lock() == next.lock()
                && prior_data.len() == 264
                && next_data.len() == 264
                && prior_data[..208] == next_data[..208]
                && next_data[..32] == *pool_id.as_slice()
                && word(&next_data, 256)? == index as u64,
            "{name}: pool scope or revision changed"
        );
        let entry = witness(&tx, pool_slot)?.input_type().to_opt().context("missing Pool Lock entry witness")?.raw_data();
        ensure!(
            entry.len() == 144
                && &entry[..8] == b"CSARGv1\0"
                && word(&entry, 8)? == mode
                && word(&entry, 16)? == pool_slot as u64
                && word(&entry, 24)? == 0,
            "{name}: wrong signed lifecycle entry"
        );
        let approval = ckb_blake2b256(
            &[
                &[2],
                pool_id.as_slice(),
                prior_outpoint.as_slice(),
                ckb_blake2b256(&prior_data)?.as_slice(),
                ckb_blake2b256(&next_data)?.as_slice(),
                &mode.to_le_bytes(),
                &[1],
                &before.to_le_bytes(),
                &(before + 1).to_le_bytes(),
            ]
            .concat(),
        )?;
        let hook_index = raw.outputs().len().checked_sub(1).context("missing Hook output")?;
        let (hook, hook_data) = output(&raw, hook_index)?;
        let state = hook.type_().to_opt().context("missing Hook State Type")?;
        let capacity = u64::from(hook.capacity());
        ensure!(
            hex0x(state.code_hash().as_slice()) == report["protocol_elf_hashes"]["lifecycle-state"]
                && hex0x(hook.lock().code_hash().as_slice()) == report["protocol_elf_hashes"]["lifecycle-hold"]
                && state.hash_type().as_slice() == [4]
                && state.args().raw_data().as_ref() == pool_id.as_slice()
                && hook_data.len() == 80
                && hook_data[..32] == *pool_id.as_slice()
                && word(&hook_data, 32)? == index as u64 + 1
                && word(&hook_data, 40)? == index as u64,
            "{name}: Hook successor changed its deployment, pool or counters"
        );
        let expected = if index == 0 {
            approval
        } else {
            let slot = raw.inputs().len() - 1;
            let (spent, data) = input(&raw, case, slot)?;
            let point = raw.inputs().get(slot).context("missing Hook predecessor")?.previous_output();
            let last = predecessor.outputs().len() - 1;
            ensure!(
                spent == hook
                    && point == packed::OutPoint::new(predecessor.calc_tx_hash(), last as u32)
                    && output(&predecessor, last)? == (spent, data.clone()),
                "{name}: Hook predecessor, Type, Lock or capacity changed"
            );
            ckb_blake2b256(&[&[2], point.as_slice(), ckb_blake2b256(&data)?.as_slice(), &approval].concat())?
        };
        ensure!(hook_data[48..80] == expected, "{name}: phases are not bound to the signed pool and Hook transition");

        let mut input_capacity = 0u128;
        for slot in 0..raw.inputs().len() {
            let cell = input(&raw, case, slot)?;
            input_capacity += u128::from(u64::from(cell.0.capacity()));
            wallet_postings(&cell, &owners, &assets, &mut wallets, debit)?;
        }
        let mut output_capacity = 0u128;
        for slot in 0..raw.outputs().len() {
            let cell = output(&raw, slot)?;
            output_capacity += u128::from(u64::from(cell.0.capacity()));
            wallet_postings(&cell, &owners, &assets, &mut wallets, credit)?;
        }
        ensure!(input_capacity.checked_sub(output_capacity) == Some(100_000_000), "{name}: incorrect signed network fee");
        let pool = [reserve_amount(&next_data[208..])?, reserve_amount(&next_data[224..])?, reserve_amount(&next_data[240..])?];
        for (asset, script) in assets.iter().enumerate() {
            let reserve = output(&raw, asset + 1)?;
            ensure!(
                reserve.0.type_().to_opt().as_ref() == Some(script) && reserve_amount(&reserve.1)? == pool[asset],
                "{name}: signed reserve differs from the pool balance"
            );
        }
        effects.push(Effect { pool, wallets, capacity });
        predecessor = raw;
    }
    let closing = effects.last().context("missing lifecycle results")?;
    let summary = &report["hook_lifecycle"];
    ensure!(
        summary["closing_wallets"] == json!(closing.wallets)
            && summary["reserves"] == json!(closing.pool[..2])
            && summary["lp_supply"] == json!(closing.pool[2])
            && summary["hook_capacity"] == closing.capacity
            && summary["hook_calls"] == 8
            && summary["pool_revision"] == 7,
        "reported lifecycle settlement differs from signed transitions"
    );
    Ok(effects)
}

fn check(developer_dir: &Path, architect_dir: &Path, lane: &str, cellc: &Path) -> Result<(Vec<Effect>, Value)> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(
        developer["selected_lane"] == lane && developer["hook_lifecycle"] == architect["hook_lifecycle"],
        "incorrect paired lifecycle"
    );
    let mut cases = BTreeMap::new();
    let mut replay = Vec::new();
    let source = "finance_node/hook_lifecycle_recipe.rs";
    let has_recipe = [&developer, &architect].iter().any(|run| run["application_compiled_source_hashes"][source].is_string());
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing lifecycle case")?;
        ensure!(execution_observation(dev.clone()) == execution_observation(arc.clone()), "{name}: signed node evidence differs");
        ensure!(cases.insert(name, dev).is_none(), "duplicate lifecycle case {name}");
        if compare_bundle(dev, arc, name)? {
            replay.push(dev);
            if has_recipe && let Some(operation) = name.strip_prefix("lifecycle-") {
                super::claim_swap_batch::compare_recipe(dev, arc, name, 1, if operation == "initialise" { 1 } else { 2 })?;
                let actions = &dev["recipe"]["definition"]["actions"];
                ensure!(
                    actions["pool"]["requires"] == json!([{"action":"before","port":"checked"}])
                        && actions["after"]["requires"] == json!([{"action":"pool","port":"pool"}])
                        && actions["hook"]["requires"]
                            == json!([{"action":"before","port":"checked"},{"action":"after","port":"checked"}])
                        && actions["lifecycle"]["requires"] == json!([{"action":"hook","port":"state"}]),
                    "{name}: Recipe does not connect the ordered phases to the Hook state"
                );
            }
        }
    }
    let mut metrics = serde_json::Map::new();
    for (label, _, _) in OPERATIONS {
        let settled = format!("lifecycle-{label}");
        let accepted = *cases.get(settled.as_str()).context("missing signed lifecycle operation")?;
        ensure!(replay.contains(&accepted), "{settled}: missing paired assurance");
        let admission = &accepted["node_admission"];
        let measured = &admission["tx_pool"]["cycles"];
        ensure!(
            measured == &admission["estimate_cycles"]["cycles"] && admission["tx_pool"]["fee"] == "0x5f5e100",
            "{settled}: node estimate, mempool cycles or fee differ"
        );
        let cycles = measured.as_str().and_then(|value| value.strip_prefix("0x")).context("missing lifecycle cycles")?;
        metrics.insert(
            label.into(),
            json!({
                "cycles":u64::from_str_radix(cycles, 16)?,
                "signed_bytes":accepted["transaction_bytes"],
                "witness_bytes":accepted["witness_bytes"],
            }),
        );
        for (suffix, verifier, error) in [("requires-hook", "pool", 34), ("rejects-phase-order", "lifecycle-state", 5)] {
            let case = cases.get(format!("{settled}-{suffix}").as_str()).context("missing lifecycle rejection")?;
            let hash = &developer["protocol_elf_hashes"][verifier];
            let code = hash.as_str().and_then(|hash| hash.strip_prefix("0x")).context("missing rejecting ELF hash")?;
            let reason = case["observation"]["reason"].as_str().context("missing rejection reason")?.to_ascii_lowercase();
            ensure!(
                case["status"] == "node-dry-run-rejected"
                    && case["submitted"] == false
                    && case["expected_verifier_code_hashes"] == json!([hash])
                    && reason.contains(code)
                    && case["observation"]["matched_expected"] == true
                    && case["observation"]["expected"]["error_code"] == error,
                "{settled}: wrong rejecting Script or node result"
            );
        }
    }
    let effects = reconcile(&developer, &cases)?;
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &replay, cellc, DeveloperReplay::Shared)?;
    Ok((effects, Value::Object(metrics)))
}

pub fn compare(receipt_dev: &Path, receipt_arc: &Path, child_dev: &Path, child_arc: &Path, cellc: &Path) -> Result<()> {
    let (receipt, receipt_metrics) = check(receipt_dev, receipt_arc, "hook-lifecycle-type", cellc)?;
    let (child, child_metrics) = check(child_dev, child_arc, "hook-lifecycle-child", cellc)?;
    ensure!(receipt == child, "lifecycle callback routes realized different signed postings");
    println!("{}", json!({"receipt":receipt_metrics,"child":child_metrics}));
    Ok(())
}
