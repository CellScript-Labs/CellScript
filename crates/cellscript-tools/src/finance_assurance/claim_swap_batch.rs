//! Compare admitted signed Claim swaps under both assurance and settlement modes.

use super::*;
use cellscript::protocol_bundle::{recipe::Recipe, ProtocolScriptRole, ResolvedProtocolBundle};
use cellscript::{CompileMetadata, EntryWitnessArg as Arg, LockMetadata};
use ckb_types::{packed, prelude::*};
use serde_json::json;

#[path = "mixed_claim_swap.rs"]
mod mixed;
#[path = "range_claim_batch.rs"]
mod range;

const SERIAL: [&str; 2] = ["claim-swap-sequential-a-for-b", "claim-swap-sequential-b-for-a"];
const ATOMIC: &str = "claim-swap-atomic-two-owners";
const MAXIMUM_INPUT: u128 = 550;
const FEE: u64 = 100_000_000;

fn amount(data: &[u8], offset: usize) -> Result<u128> {
    Ok(u128::from_le_bytes(data.get(offset..offset + 16).context("missing packed amount")?.try_into()?))
}

fn input(case: &Value, tx: &packed::Transaction, index: usize) -> Result<(packed::CellOutput, Vec<u8>)> {
    let record = &case["inputs"][index];
    let point = packed::OutPoint::from_slice(&hex_field(record, "out_point")?)?;
    ensure!(
        tx.raw().inputs().get(index).context("missing physical input")?.previous_output() == point,
        "reported predecessor differs from the signed transaction"
    );
    let output = packed::CellOutput::from_slice(&hex_field(record, "output")?)?;
    Ok((output, hex_field(record, "data")?))
}

fn exact_output_debit(pool: &[u8], sold: usize, desired: u128) -> Result<u128> {
    let [sold_offset, bought_offset] = if sold == 0 { [208, 224] } else { [224, 208] };
    let reserve_in = amount(pool, sold_offset)?;
    let reserve_out = amount(pool, bought_offset)?;
    let fee = u128::from(u64::from_le_bytes(pool[192..200].try_into()?));
    ensure!(
        fee <= 1000 && (1..=1_000_000_000_000).contains(&reserve_in) && (1..=1_000_000_000_000).contains(&reserve_out),
        "pool outside the admitted numeric domain"
    );
    (1..=MAXIMUM_INPUT)
        .find(|gross| {
            let adjusted = gross * (10_000 - fee);
            adjusted * reserve_out / (10_000 * reserve_in + adjusted) >= desired
        })
        .context("independent model finds no affordable gross amount")
}

fn settlement(case: &Value, lock: &LockMetadata, directions: &[usize], wallet: bool) -> Result<Vec<Value>> {
    let tx = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    let outputs = tx.raw().outputs();
    let data = tx.raw().outputs_data();
    let wallet_cells = 6 * usize::from(wallet);
    ensure!(
        tx.raw().inputs().len() == 6 * directions.len() + wallet_cells + 1 && outputs.len() == 7 * directions.len() + wallet_cells + 1,
        "incorrect number of Claim and pool role cells"
    );
    let mut owners = BTreeSet::new();
    let mut pools = BTreeSet::new();
    let mut observed = Vec::new();
    for (group, &sold) in directions.iter().enumerate() {
        let before = group * 6;
        let after = group * 7;
        let (_, vault_before) = input(case, &tx, before)?;
        let (claim, claim_data) = input(case, &tx, before + 2)?;
        let (pool, pool_before) = input(case, &tx, before + 3)?;
        let payout = outputs.get(after + 2).context("missing payout")?;
        let refund = outputs.get(after + 3).context("missing residual Claim")?;
        let next_pool = outputs.get(after + 4).context("missing pool successor")?;
        let datum = |index| data.get(index).context("missing signed output data").map(|bytes| bytes.raw_data());
        let pool_after = datum(after + 4)?;
        let vault_after = datum(after)?;
        ensure!(
            pool_before.len() == 264
                && pool_after.len() == 264
                && vault_before.len() == 88
                && vault_after.len() == 88
                && claim_data.len() == 16
                && datum(after + 2)?.len() == 16
                && datum(after + 3)?.len() == 16,
            "signed or predecessor Cell has an unexpected layout"
        );
        let [sold_offset, bought_offset] = if sold == 0 { [208, 224] } else { [224, 208] };
        let [asset_sold, asset_bought] = if sold == 0 { [32, 64] } else { [64, 32] };
        ensure!(
            owners.insert(claim.lock().as_slice().to_vec()) && pools.insert(pool.type_().as_slice().to_vec()),
            "atomic settlement repeats an owner or pool"
        );
        ensure!(
            pool.type_() == next_pool.type_()
                && pool.lock() == next_pool.lock()
                && pool_before[..208] == pool_after[..208]
                && u64::from_le_bytes(pool_before[256..264].try_into()?).checked_add(1)
                    == Some(u64::from_le_bytes(pool_after[256..264].try_into()?)),
            "pool successor has a different identity or revision"
        );
        ensure!(
            payout.lock() == claim.lock()
                && refund.lock() == claim.lock()
                && refund.type_() == claim.type_()
                && refund.capacity() == claim.capacity(),
            "signed outputs do not preserve the residual owner's lock, Claim Type and capacity"
        );
        let bought_type = payout.type_().to_opt().context("missing purchased asset Type")?;
        ensure!(
            bought_type.calc_script_hash().as_slice() == &pool_before[asset_bought..asset_bought + 32]
                && vault_before[32..64] == pool_before[asset_sold..asset_sold + 32],
            "signed sale or payout asset is unrelated to the pool"
        );
        let desired = if sold == 0 { 301 } else { 276 };
        let [a_max, b_max] = if sold == 0 { [MAXIMUM_INPUT, desired] } else { [desired, MAXIMUM_INPUT] };
        let pool_witness =
            packed::WitnessArgs::from_slice(&tx.witnesses().get(before + 3).context("missing pool witness")?.raw_data())?;
        let expected_witness = lock.entry_witness_args(&[
            Arg::U64(7 + sold as u64),
            Arg::U64((before + 3) as u64),
            Arg::U64((after + 4) as u64),
            Arg::U128(a_max),
            Arg::U128(b_max),
            Arg::U128(0),
            Arg::U128(0),
            Arg::U128(0),
            Arg::Hash([0; 32]),
        ])?;
        ensure!(
            pool_witness.input_type().to_opt().context("missing pool entry payload")?.raw_data().as_ref() == expected_witness,
            "signed pool witness does not select the expected exact-output command"
        );
        let claim_witness =
            packed::WitnessArgs::from_slice(&tx.witnesses().get(before + 2).context("missing Claim witness")?.raw_data())?;
        ensure!(
            claim_witness.lock().to_opt().is_some_and(|signature| signature.raw_data().len() == 65),
            "signed case omitted a Claim owner's secp256k1 signature"
        );

        let reserve_in = amount(&pool_before, sold_offset)?;
        let reserve_out = amount(&pool_before, bought_offset)?;
        let debit = exact_output_debit(&pool_before, sold, desired)?;
        let claim_refund = amount(&claim_data, 0)?.checked_sub(debit).context("not enough backing in the predecessor Claim")?;
        let vault_supply = amount(&vault_before, 64)?.checked_sub(debit).context("not enough backing in the vault")?;
        let reserves = [amount(&pool_after, 208)?, amount(&pool_after, 224)?];
        let lp_supply = amount(&pool_before, 240)?;
        ensure!(
            amount(&datum(after + 2)?, 0)? == desired
                && amount(&datum(after + 3)?, 0)? == claim_refund
                && amount(&vault_after, 64)? == vault_supply
                && amount(&datum(after + 1)?, 0)? == vault_supply
                && reserves[sold] == reserve_in + debit
                && reserves[1 - sold] == reserve_out - desired
                && amount(&datum(after + 5)?, 0)? == reserves[0]
                && amount(&datum(after + 6)?, 0)? == reserves[1]
                && amount(&pool_after, 240)? == lp_supply,
            "signed Cell amounts differ from the independent exact-output model"
        );
        observed
            .push(json!({"debit":debit,"payout":desired,"claim_refund":claim_refund,"refund_capacity":u64::from(refund.capacity()),
            "vault_supply":vault_supply,"reserves":reserves,"lp_supply":lp_supply,"maximum_input":MAXIMUM_INPUT}));
    }
    Ok(observed)
}

pub(super) fn compare_case(dev: &Value, arc: &Value, name: &str) -> Result<bool> {
    for field in [
        "case",
        "status",
        "transaction",
        "inputs",
        "serialized_transaction_hash",
        "transaction_bytes",
        "witness_bytes",
        "capacity",
        "expected_verifier_code_hashes",
    ] {
        ensure!(dev[field] == arc[field], "{name}: {field} differs");
    }
    for field in ["node_admission", "observation", "commitment"] {
        ensure!(execution_observation(dev[field].clone()) == execution_observation(arc[field].clone()), "{name}: {field} differs");
    }
    let has_bundle = compare_bundle(dev, arc, name)?;
    ensure!(!has_bundle || dev["status"] == "node-committed", "{name} has a bundle without a commit");
    Ok(has_bundle)
}

pub(super) fn compare_recipe(dev: &Value, arc: &Value, name: &str, types: usize, locks: usize) -> Result<()> {
    ensure!(dev["recipe"]["definition"] == arc["recipe"]["definition"], "{name}: Recipe definitions differ");
    let definition: Recipe =
        serde_json::from_value(dev["recipe"]["definition"].clone()).with_context(|| format!("{name}: missing Recipe"))?;
    let entries = definition.actions.values().filter_map(|action| action.entry.as_ref());
    let type_count = entries.clone().filter(|entry| entry.script_role == ProtocolScriptRole::Type).count();
    let lock_count = entries.filter(|entry| entry.script_role == ProtocolScriptRole::Lock).count();
    ensure!((type_count, lock_count) == (types, locks), "{name}: expected {types} Type and {locks} Lock projections");
    let plan = definition.plan()?;
    let layout = serde_json::to_value(&plan)?;
    for (record, compiled) in [(dev, true), (arc, false)] {
        let report = offline_report(record).with_context(|| format!("{name}: missing checked Recipe bundle"))?;
        let bundle: ResolvedProtocolBundle = serde_json::from_value(report["bundle"].clone())?;
        if compiled {
            plan.check_compiled_projection(&bundle)?;
        } else {
            plan.check_bundle(&bundle)?;
        }
        let recipe = &record["recipe"];
        ensure!(
            recipe["layout"] == layout
                && recipe["bundle_hash"] == report["bundle_hash"]
                && recipe["reference_signed_hash"] == record["serialized_transaction_hash"],
            "{name}: Recipe layout, bundle or signed transaction differs from the recorded reference"
        );
    }
    Ok(())
}

pub(super) fn check_rejection(case: &Value, verifier: &str, source: &str, exit: i64) -> Result<()> {
    ensure!(
        case["status"] == "node-dry-run-rejected"
            && case["submitted"] == false
            && case["expected_verifiers"] == json!([verifier])
            && case["observation"]["matched_expected"] == true
            && case["observation"]["expected"]["error_code"] == exit
            && case["observation"]["reason"].as_str().is_some_and(|reason| reason.contains(&format!("source: {source},"))),
        "{}: missing verifier rejection",
        case["case"]
    );
    Ok(())
}

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    if developer["selected_lane"] == "mixed-claim-swap" {
        return mixed::check(developer_dir, architect_dir, &developer, &architect, cellc);
    }
    if developer["selected_lane"] == "concentrated-claim-batch" {
        return range::check(developer_dir, architect_dir, &developer, &architect, cellc);
    }
    ensure!(developer["selected_lane"] == "claim-swap-batch", "expected the Claim swap batch lane");
    let metadata: CompileMetadata = serde_json::from_slice(&fs::read(developer_dir.join("artifacts/pool.elf.meta.json"))?)?;
    let lock = metadata.locks.iter().find(|entry| entry.name == "verify").context("missing pool Lock metadata")?;
    let mut all_bundles = Vec::new();
    let mut executions = BTreeMap::new();
    let mut rejected = BTreeSet::new();
    let mut reconciled = None;
    let mut opens = 0;
    let recipe_source = "finance_node/claim_swap_recipe.rs";
    // Archived pairs from before Recipe used the same settlement oracle.
    let has_recipe = [&developer, &architect].iter().any(|run| run["application_compiled_source_hashes"][recipe_source].is_string());

    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing Claim case")?;
        let has_bundle = compare_case(dev, arc, name)?;
        if has_bundle {
            all_bundles.push(dev);
        }
        if name == "claim-swap-initialise-and-provide" {
            ensure!(has_bundle, "missing bundle for atomic pool funding");
            opens += 1;
        }
        if SERIAL.contains(&name) || name == ATOMIC {
            ensure!(
                has_bundle && dev["capacity"]["fee_shannons"] == FEE && executions.insert(name, dev).is_none(),
                "{name}: missing or duplicate committed swap"
            );
            if has_recipe {
                let legs = 1 + usize::from(name == ATOMIC);
                compare_recipe(dev, arc, name, legs, legs)?;
            }
        }
        let rejection = match name {
            "claim-swap-batch-rejects-second-leg-cap" => Some(("pool", "Inputs[9].Lock", 5)),
            "claim-swap-batch-rejects-redirected-refund" => Some(("claims", "Inputs[6].Type", 47)),
            _ => None,
        };
        if let Some((verifier, source, exit)) = rejection {
            for case in [dev, arc] {
                check_rejection(case, verifier, source, exit)?;
            }
            ensure!(rejected.insert(name), "{name}: duplicate rejection");
        }
        if name == "claim-swap-batch-reconciled" {
            ensure!(dev == arc && dev["status"] == "matched" && reconciled.replace(dev).is_none(), "invalid Claim reconciliation");
        }
    }
    ensure!(opens == 4 && rejected.len() == 2, "missing funded genesis or rollback evidence");
    let records = &executions;
    let first = settlement(records.get(SERIAL[0]).context("missing serial A for B")?, lock, &[0], false)?;
    let second = settlement(records.get(SERIAL[1]).context("missing serial B for A")?, lock, &[1], false)?;
    let observed = settlement(records.get(ATOMIC).context("missing atomic settlement")?, lock, &[0, 1], false)?;
    let report = reconciled.context("missing reconciled Claim balances")?;
    ensure!(
        [first, second].concat() == observed
            && report["atomic"] == json!(observed)
            && report["sequential"] == report["atomic"]
            && report["atomic_fee_shannons"] == FEE
            && report["sequential_fee_shannons"] == 2 * FEE,
        "serial and atomic executions fail signed accounting reconciliation"
    );
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &all_bundles, cellc, DeveloperReplay::Shared)
}
