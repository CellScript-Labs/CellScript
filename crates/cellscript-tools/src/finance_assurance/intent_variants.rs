//! Reconcile the two-mandate, native Claim and Position Intent Recipes.

use super::{
    claim_swap_batch::compare_recipe,
    delegated_settlement::{reserve_amount, value, word},
    intent_settlement::{budget, nonce, swap_leg},
    inventory_returns::observed_inputs,
    ordered_settlement::{output, signed, Cell},
    wallet_deadlines::{verifier_cell, BIP340},
    *,
};
use ckb_types::{core::Capacity, prelude::*};
use serde_json::json;

const BATCH: [&str; 2] = ["commit-rebuilt-mixed-batch-with-original-mandates", "commit-batch-with-only-the-revoked-permit-replaced"];
const NATIVE: [&str; 3] = [
    "commit-rebuilt-detached-native-redemption",
    "commit-registered-native-redemption",
    "new-owner-signature-redeems-final-native-claim",
];
const RELEASE: &str = "owner-releases-exact-position-fees-to-beneficiary";
const POSITION: [&str; 4] =
    ["commit-rebuilt-detached-position-collection", RELEASE, "commit-registered-one-sided-position-collection", RELEASE];

fn case<'a>(report: &'a Value, label: &str) -> Result<&'a Value> {
    report["cases"]
        .as_array()
        .context("missing Intent cases")?
        .iter()
        .find(|case| case["case"] == label)
        .with_context(|| format!("missing {label}"))
}

fn outpoint_of(raw: &packed::RawTransaction, index: u32) -> packed::OutPoint {
    packed::OutPoint::new(raw.calc_tx_hash(), index)
}

fn spends(raw: &packed::RawTransaction, index: usize, previous: &packed::RawTransaction, slot: u32) -> bool {
    raw.inputs().get(index).is_some_and(|input| input.previous_output() == outpoint_of(previous, slot))
}

fn available(cell: &Cell) -> Result<u64> {
    let occupied = cell.0.occupied_capacity(Capacity::bytes(cell.1.len())?)?.as_u64();
    u64::from(cell.0.capacity()).checked_sub(occupied).context("insufficient native occupied capacity")
}

fn batch(report: &Value, cases: &[&Value]) -> Result<()> {
    let starting = [[1, 0], [2, 2]];
    let mut quoted = Vec::new();
    for (step, case) in cases.iter().enumerate() {
        let tx = signed(case)?;
        let raw = tx.raw();
        let inputs = observed_inputs(&raw, case)?;
        ensure!(inputs.len() == 11 && raw.outputs().len() == 13, "two-mandate layout differs");
        let actions = &case["recipe"]["definition"]["actions"];
        let mut payouts = Vec::new();
        for (leg, prefix) in ["first", "second"].into_iter().enumerate() {
            let base = leg * 5;
            let amount = [2_000, 1_800][leg];
            let payout = format!("{prefix}-payout");
            let mandate = format!("{prefix}-mandate");
            ensure!(
                actions[prefix]["requires"] == json!([{"action":payout,"port":"asset"},{"action":mandate,"port":"nonce"}])
                    && actions[&mandate]["requires"] == json!([{"action":payout,"port":"asset"}]),
                "batch Recipe does not bind the results within each swap leg"
            );
            payouts.push(swap_leg(
                &raw,
                &inputs[base..base + 5],
                leg * 6,
                starting[step][leg],
                amount,
                6_000 - (step as u128) * amount,
            )?);
            if step > 0 {
                let previous = signed(cases[0])?.raw();
                for slot in 0..3 {
                    ensure!(spends(&raw, base + slot, &previous, (leg * 6 + slot) as u32), "batch did not continue the prior pool");
                }
                ensure!(spends(&raw, base + 4, &previous, (leg * 6 + 4) as u32), "batch did not continue the prior custody");
            }
        }
        ensure!(inputs[3].0.lock() != inputs[8].0.lock() && inputs[0].0.type_() != inputs[5].0.type_(), "batch reused an identity");
        budget(case, &tx, &inputs, (16_000_000, 8192, 1024))?;
        quoted.push(payouts);
    }
    let ledger = case(report, "batch-intent-live-accounting")?;
    ensure!(
        ledger["mixed_payments"] == json!(quoted[0]) && ledger["replacement_payments"] == json!(quoted[1]),
        "batch summary differs"
    );
    let previous = signed(cases[1])?.raw();
    let refunds = report["cases"]
        .as_array()
        .context("missing batch cases")?
        .iter()
        .filter(|case| case["case"] == "holder-recovers-exact-residual-from-batch-mandate")
        .collect::<Vec<_>>();
    let [first, second] = refunds.as_slice() else { anyhow::bail!("expected two signed batch refunds") };
    for (leg, record) in [first, second].into_iter().enumerate() {
        let raw = signed(record)?.raw();
        let refund = output(&raw, 0)?;
        let custody = output(&previous, leg * 6 + 4)?;
        ensure!(
            spends(&raw, 1, &previous, (leg * 6 + 4) as u32)
                && refund.0.type_() == custody.0.type_()
                && refund.1 == custody.1
                && reserve_amount(&refund.1)? == [2_000, 2_400][leg],
            "batch refund differs from the signed residual"
        );
    }
    Ok(())
}

fn native(report: &Value, cases: &[&Value]) -> Result<()> {
    const CKB: u64 = 100_000_000;
    let mut previous = signed(case(report, "partially-redeem-native-claim")?)?.raw();
    for (index, record) in cases.iter().enumerate() {
        let tx = signed(record)?;
        let raw = tx.raw();
        let inputs = observed_inputs(&raw, record)?;
        let [state, vault, ticket, storage, _] = inputs.as_slice() else { anyhow::bail!("incorrect native redemption layout") };
        let burn = [25, 25, 30][index] * CKB;
        let opening = [80, 55, 30][index] * CKB;
        let next_vault = output(&raw, 0)?;
        let paid = output(&raw, 1)?;
        let residual = output(&raw, 2)?;
        let claim = ticket.0.type_().to_opt().context("missing native ticket Type")?;
        ensure!(
            raw.outputs().len() == 5
                && vault.1.len() == 88
                && next_vault.1.len() == 88
                && spends(&raw, 1, &previous, 0)
                && record["recipe"]["definition"]["actions"]["redeem"]["requires"]
                    == json!([{"action":"payment-storage","port":"capacity"}])
                && record["recipe"]["definition"]["actions"]["nonce"]["requires"] == json!([{"action":"redeem","port":"payout"}]),
            "native Recipe did not continue the vault and bind payment storage"
        );
        nonce(state, &output(&raw, 3)?, 304, [0, 1, 3][index])?;
        ensure!(
            value(&ticket.0, &ticket.1, &claim)? == u128::from(opening)
                && value(&residual.0, &residual.1, &claim)? == u128::from(opening - burn)
                && residual.0.capacity() == ticket.0.capacity()
                && available(vault)?.checked_sub(burn) == Some(available(&next_vault)?)
                && reserve_amount(&vault.1[64..])? == u128::from(available(vault)?)
                && reserve_amount(&next_vault.1[64..])? == u128::from(available(&next_vault)?)
                && paid.0.type_().is_none()
                && paid.1.is_empty()
                && paid.0.lock().calc_script_hash().as_slice() == &state.1[96..128]
                && available(&paid)? == burn
                && u64::from(storage.0.capacity()) == u64::from(paid.0.capacity()) - burn,
            "native redemption paid a different available balance or lost occupied capacity"
        );
        budget(record, &tx, &inputs, (10_000_000, 8192, 1024))?;
        previous = raw;
    }
    let refund = signed(case(report, "owner-recovers-exact-native-claim-storage-and-closes-mandate")?)?.raw();
    let close = signed(case(report, "close-native-claim-and-refund-storage")?)?.raw();
    let residual = output(&previous, 2)?;
    ensure!(
        spends(&refund, 1, &previous, 2)
            && output(&refund, 0)?.0.capacity() == residual.0.capacity()
            && spends(&close, 0, &previous, 0)
            && available(&output(&previous, 0)?)? == 35 * CKB
            && available(&output(&close, 1)?)? == 35 * CKB
            && available(&output(&close, 0)?)? == 0,
        "native Claim custody refund or final vault closure differs"
    );
    Ok(())
}

fn position_mandate(before: &Cell, after: &Cell, nonce: u64, collect: bool) -> Result<()> {
    ensure!(
        before.0 == after.0
            && before.1.len() == 432
            && after.1.len() == 432
            && before.1[..384] == after.1[..384]
            && word(&before.1, 384)? == nonce
            && word(&after.1, 384)? == nonce + u64::from(collect)
            && word(&before.1, 424)? == u64::from(!collect)
            && word(&after.1, 424)? == u64::from(collect)
            && after.1[392..424] == [0; 32],
        "Position settlement did not advance or release the expected mandate"
    );
    Ok(())
}

fn position_pair(collect: &Value, release: &Value, nonce: u64) -> Result<[u128; 2]> {
    let tx = signed(collect)?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, collect)?;
    let [state, pool, reserve_a, reserve_b, position, _] = inputs.as_slice() else {
        anyhow::bail!("incorrect Position collection layout")
    };
    ensure!(raw.outputs().len() == 8 && pool.1.len() == 504 && position.1.len() == 176, "incorrect Position layout");
    position_mandate(state, &output(&raw, 6)?, nonce, true)?;
    let after_pool = output(&raw, 0)?;
    let after = output(&raw, 3)?;
    let liquidity = reserve_amount(&position.1[80..])?;
    ensure!(
        position.0 == after.0
            && after.1.len() == 176
            && after.1[..96] == position.1[..96]
            && after_pool.1.len() == 504
            && (word(&position.1, 64)?..word(&position.1, 72)?).contains(&word(&pool.1, 216)?)
            && collect["recipe"]["definition"]["actions"]["nonce"]["requires"]
                == json!([{"action":"fees","port":"a"},{"action":"fees","port":"b"}]),
        "Position Recipe changed the position or omitted the pending fees"
    );
    let mut amounts = [0; 2];
    let release_tx = signed(release)?;
    let release_raw = release_tx.raw();
    let release_inputs = observed_inputs(&release_raw, release)?;
    ensure!(
        release_inputs.len() == 4
            && release_raw.outputs().len() == 4
            && spends(&release_raw, 0, &raw, 6)
            && release["recipe"]["definition"]["actions"]["mandate"]["requires"]
                == json!([{"action":"release","port":"a"},{"action":"release","port":"b"}]),
        "release changed the mandate or omitted a fee output"
    );
    position_mandate(&release_inputs[0], &output(&release_raw, 0)?, nonce + 1, false)?;
    for (side, reserve) in [reserve_a, reserve_b].into_iter().enumerate() {
        let checkpoint = 96 + 16 * side;
        let owed = 128 + 16 * side;
        let fraction = 160 + 8 * side;
        let inventory = 304 + 16 * side;
        let growth = reserve_amount(&pool.1[432 + 16 * side..])?;
        let old_fraction = u128::from(word(&position.1, fraction)?);
        let accrued = growth
            .checked_sub(reserve_amount(&position.1[checkpoint..])?)
            .and_then(|delta| delta.checked_mul(liquidity))
            .and_then(|earned| earned.checked_add(old_fraction))
            .context("invalid Position accrual")?;
        let amount = (accrued >> 64).checked_add(reserve_amount(&position.1[owed..])?).context("Position fee overflow")?;
        let asset = reserve.0.type_().to_opt().context("missing Position asset")?;
        let remaining = output(&raw, 1 + side)?;
        let escrow = output(&raw, 4 + side)?;
        let paid = output(&release_raw, 1 + side)?;
        ensure!(
            reserve_amount(&after.1[checkpoint..])? == growth
                && reserve_amount(&after.1[owed..])? == 0
                && word(&after.1, fraction)? == accrued as u64
                && reserve.0 == remaining.0
                && reserve_amount(&reserve.1)?.checked_sub(amount) == Some(reserve_amount(&remaining.1)?)
                && reserve_amount(&pool.1[inventory..])?.checked_sub(amount) == Some(reserve_amount(&after_pool.1[inventory..])?)
                && value(&escrow.0, &escrow.1, &asset)? == amount
                && escrow.0.lock() == state.0.lock()
                && spends(&release_raw, 1 + side, &raw, 4 + side as u32)
                && release_inputs[1 + side] == escrow
                && paid.1 == escrow.1
                && paid.0.capacity() == escrow.0.capacity()
                && paid.0.type_() == escrow.0.type_()
                && paid.0.lock().calc_script_hash().as_slice() == &state.1[96..128],
            "signed Position accrual, inventory or beneficiary release differs"
        );
        amounts[side] = amount;
    }
    budget(collect, &tx, &inputs, (10_000_000, 8192, 2048))?;
    budget(release, &release_tx, &release_inputs, (10_000_000, 8192, 1024))?;
    Ok(amounts)
}

fn position(report: &Value, cases: &[&Value]) -> Result<()> {
    let first = position_pair(cases[0], cases[1], 0)?;
    let next = position_pair(cases[2], cases[3], 1)?;
    let ledger = case(report, "position-fee-custody-conservation")?;
    ensure!(ledger["rebuilt_payout"] == json!(first) && ledger["registered_payout"] == json!(next), "Position summary differs");
    Ok(())
}

pub(super) fn check(
    developer_dir: &Path,
    architect_dir: &Path,
    mut developer: Value,
    mut architect: Value,
    cellc: &Path,
) -> Result<()> {
    let (expected, deployment, index) = match developer["selected_lane"].as_str() {
        Some("signed-batch-intent") => (&BATCH[..], "deploy-intent-pool-and-pinned-bip340", 8),
        Some("signed-native-claim-intent") => (&NATIVE[..], "deploy-claim-vault-and-pinned-bip340", 7),
        Some("signed-position-intent") => (&POSITION[..], "deploy-position-mandate-and-pinned-verifier", 8),
        _ => anyhow::bail!("unexpected Intent variant"),
    };
    for report in [&mut developer, &mut architect] {
        let inventory = report["protocol_elf_hashes"].as_object_mut().context("missing Intent ELF inventory")?;
        ensure!(inventory.remove("pinned-bip340").as_ref().and_then(Value::as_str) == Some(BIP340), "missing pinned verifier");
    }
    let verifier = verifier_cell(case(&developer, deployment)?)?;
    let mut recipes = Vec::new();
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing Intent case")?;
        ensure!(dev["case"] == arc["case"] && dev["status"] == arc["status"], "Intent case or result differs");
        if dev["status"] != "node-committed" {
            continue;
        }
        for field in
            ["transaction", "inputs", "raw_transaction_hash", "serialized_transaction_hash", "transaction_bytes", "witness_bytes"]
        {
            ensure!(dev[field] == arc[field], "{name}: signed {field} differs");
        }
        for field in ["node_admission", "commitment"] {
            ensure!(
                execution_observation(dev[field].clone()) == execution_observation(arc[field].clone()),
                "{name}: node {field} differs"
            );
        }
        if expected.contains(&name) {
            let (types, locks) = if expected == BATCH {
                (0, 4)
            } else if name == RELEASE {
                (0, 1)
            } else {
                (2, 1)
            };
            ensure!(compare_bundle(dev, arc, name)?, "{name}: missing paired bundle");
            compare_recipe(dev, arc, name, types, locks)?;
            ensure!(
                signed(dev)?.raw().cell_deps().get(index).is_some_and(|dep| dep.out_point() == verifier),
                "{name}: Intent deployment differs"
            );
            recipes.push(dev);
        }
    }
    ensure!(
        recipes.iter().map(|case| case["case"].as_str()).eq(expected.iter().copied().map(Some)),
        "missing ordered Recipe settlements"
    );
    match developer["selected_lane"].as_str() {
        Some("signed-batch-intent") => batch(&developer, &recipes)?,
        Some("signed-native-claim-intent") => native(&developer, &recipes)?,
        _ => position(&developer, &recipes)?,
    }
    qualify_pair_for_scope(
        developer_dir,
        architect_dir,
        &developer,
        &architect,
        &recipes,
        cellc,
        (DeveloperReplay::Shared, ArtifactScope::Deployment),
    )
}
