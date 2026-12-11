//! Check the migration Recipe and reconcile the signed source, destination and wallet.

use super::{
    claim_swap_batch::compare_recipe,
    delegated_settlement::{reserve_amount, value, word},
    intent_settlement::budget,
    inventory_returns::observed_inputs,
    ordered_settlement::{output, signed, witness, Cell},
    *,
};
use ckb_types::prelude::*;
use serde_json::json;

pub(super) const SOURCE: &str = "finance_node/concentrated_migration_recipe.rs";

pub(super) fn compare(dev: &Value, arc: &Value, name: &str) -> Result<()> {
    let tx = signed(dev)?.raw();
    let receipts = tx.outputs().len().checked_sub(11).context("missing migration output Cells")?;
    ensure!(receipts <= 2, "unexpected migration receipts");
    compare_recipe(dev, arc, name, 4 + receipts, 0)?;
    let actions = &dev["recipe"]["definition"]["actions"];
    let next = if receipts == 0 { "skip" } else { "rebalance" };
    ensure!(
        actions[next]["requires"] == json!([{"action":"withdrawal","port":"principal"}])
            && actions["import"]["requires"] == json!([{"action":next,"port":"inventory"}])
            && actions["refund"]["requires"] == json!([{"action":"import","port":"transition"}])
            && actions["swap-receipt"].is_object() == (receipts > 0)
            && actions["funding-receipt"].is_object() == (receipts == 2),
        "{name}: Recipe did not bind the selected migration results"
    );
    if receipts > 0 {
        let rebalance = json!({"action":"rebalance","port":"inventory"});
        let import = json!({"action":"import","port":"transition"});
        if receipts == 1 {
            ensure!(actions["swap-receipt"]["requires"] == json!([rebalance, import]), "{name}: unified receipt lacks both results");
        } else {
            ensure!(
                actions["swap-receipt"]["requires"] == json!([rebalance])
                    && actions["funding-receipt"]["requires"] == json!([rebalance, import]),
                "{name}: split receipt dependencies differ"
            );
        }
    }
    Ok(())
}

fn fee_account(pool: &Cell, before: &Cell, after: &Cell, side: usize) -> Result<(u128, u64)> {
    let checkpoint = 96 + 16 * side;
    let growth = reserve_amount(&pool.1[432 + 16 * side..])?;
    let liquidity = reserve_amount(&before.1[80..])?;
    let fraction = u128::from(word(&before.1, 160 + 8 * side)?);
    let earned = growth
        .checked_sub(reserve_amount(&before.1[checkpoint..])?)
        .and_then(|growth| growth.checked_mul(liquidity))
        .and_then(|earned| earned.checked_add(fraction))
        .context("invalid source fee growth or carry")?;
    let owed = (earned >> 64).checked_add(reserve_amount(&before.1[128 + 16 * side..])?).context("source fees overflow")?;
    ensure!(
        reserve_amount(&after.1[checkpoint..])? == growth
            && reserve_amount(&after.1[128 + 16 * side..])? == owed
            && word(&after.1, 160 + 8 * side)? == earned as u64,
        "source Position successor did not preserve accrued fees and fractional carry"
    );
    Ok((owed, earned as u64))
}

fn reserve_identity(before: &Cell, after: &Cell) -> Result<()> {
    ensure!(
        before.0 == after.0 && before.1.len() == 112 && after.1.len() == 112 && before.1[16..] == after.1[16..],
        "migration moved a reserve outside its signed pool"
    );
    Ok(())
}

fn reconcile(case: &Value, sizes: (u64, usize, usize), receipts: usize, full: bool) -> Result<()> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, case)?;
    ensure!(inputs.len() == 9 && raw.outputs().len() == 11 + receipts, "incorrect migration transaction layout");
    let outs = (0..raw.outputs().len()).map(|index| output(&raw, index)).collect::<Result<Vec<_>>>()?;
    for slot in [0, 4] {
        let (pool, next_pool) = (&inputs[slot], &outs[slot]);
        let (position, next_position) = (&inputs[slot + 3], &outs[slot + 3]);
        ensure!(
            pool.1.len() == 504
                && next_pool.1.len() == 504
                && pool.0 == next_pool.0
                && word(&pool.1, 496)?.checked_add(1) == Some(word(&next_pool.1, 496)?)
                && position.1.len() == 176
                && next_position.1.len() == 176
                && position.0 == next_position.0
                && position.1[..80] == next_position.1[..80],
            "migration did not advance the existing pool and Position"
        );
    }
    let summary = &case["position_migration"];
    let source = reserve_amount(&inputs[3].1[80..])?;
    let target = reserve_amount(&inputs[7].1[80..])?;
    let after_source = reserve_amount(&outs[3].1[80..])?;
    let after_target = reserve_amount(&outs[7].1[80..])?;
    ensure!(
        source > after_source
            && after_target > target
            && summary["liquidity_after"] == json!([after_source, after_target])
            && (!full || (after_source == 0 && outs[0].1[240..272] == [0; 32])),
        "signed migration liquidity or full exit differs"
    );
    let tape = if receipts == 0 {
        None
    } else {
        let last = tx.witnesses().len().checked_sub(1).context("missing migration tape")?;
        ensure!(last == raw.outputs().len() + 4, "incorrect migration tape slot");
        let bytes = witness(&tx, last)?.output_type().to_opt().context("missing migration tape field")?.raw_data();
        ensure!(bytes.len() >= 216 && word(&bytes, 64)? == 0, "missing signed deposit record");
        Some(bytes)
    };
    let mut swap = [0; 2];
    let mut withdrawal = [0; 2];
    let mut deposit = [0; 2];
    let mut refunds = [0; 2];
    let mut fees = [0; 2];
    let mut carry = [0; 2];
    let sold = if receipts == 0 {
        0
    } else {
        let mode = word(&outs[8].1, 64)?;
        ensure!((20..=23).contains(&mode), "invalid migration rebalance receipt mode");
        (mode % 2) as usize
    };
    for side in 0..2 {
        let (before_source, next_source) = (&inputs[1 + side], &outs[1 + side]);
        let (before_target, next_target) = (&inputs[5 + side], &outs[5 + side]);
        reserve_identity(before_source, next_source)?;
        reserve_identity(before_target, next_target)?;
        let asset = before_source.0.type_().to_opt().context("missing migration asset")?;
        ensure!(before_target.0.type_().to_opt().as_ref() == Some(&asset), "migration assets differ by pool");
        withdrawal[side] = reserve_amount(&before_source.1)?
            .checked_sub(reserve_amount(&next_source.1)?)
            .context("source reserve did not fund withdrawal")?;
        let (opening, closing) = (reserve_amount(&before_target.1)?, reserve_amount(&next_target.1)?);
        if let Some(tape) = &tape {
            ensure!(reserve_amount(&tape[32 + side * 16..])? == withdrawal[side], "receipt proceeds differ from source reserves");
            deposit[side] = reserve_amount(&tape[184 + side * 16..])?;
            let midpoint = closing.checked_sub(deposit[side]).context("deposit exceeds target closing reserve")?;
            if side == sold {
                swap[0] = midpoint.checked_sub(opening).context("rebalance does not credit sold asset")?;
            } else {
                swap[1] = opening.checked_sub(midpoint).context("rebalance does not debit bought asset")?;
            }
        } else {
            deposit[side] = closing.checked_sub(opening).context("direct funding did not credit target reserve")?;
        }
        let refund = &outs[8 + receipts + side];
        refunds[side] = value(&refund.0, &refund.1, &asset)?;
        ensure!(
            opening.checked_add(withdrawal[side]) == closing.checked_add(refunds[side])
                && refund.0.lock() == outs[3].0.lock()
                && reserve_amount(&inputs[0].1[272 + side * 16..])?.checked_sub(withdrawal[side])
                    == Some(reserve_amount(&outs[0].1[272 + side * 16..])?),
            "migration wallet or pool principal does not reconcile"
        );
        (fees[side], carry[side]) = fee_account(&inputs[0], &inputs[3], &outs[3], side)?;
    }
    ensure!(
        summary["withdrawn_principal"] == json!(withdrawal)
            && summary["funded_principal"] == json!(deposit)
            && summary["refund"] == json!(refunds)
            && summary["fees_retained_in_source"] == json!(fees)
            && summary["fractional_carry_in_source"] == json!(carry)
            && (receipts == 0 && summary.get("swap_gross_input_and_output").is_none()
                || receipts > 0 && summary["swap_gross_input_and_output"] == json!(swap)),
        "signed migration ledger differs from the reported economics"
    );
    budget(case, &tx, &inputs, sizes)
}

pub(super) fn check_accounting(report: &Value, settlements: &[&Value]) -> Result<()> {
    let [rebuilt, full] = settlements else { anyhow::bail!("expected the rebuilt and full-exit migrations") };
    let (receipts, sizes) = match report["selected_lane"].as_str() {
        Some("concentrated-position-migration") => (0, (6_000_000, 12_288, 4_096)),
        Some("concentrated-position-migration-split") => (2, (12_000_000, 16_384, 8_192)),
        Some("concentrated-position-migration-unified") => (1, (12_000_000, 16_384, 8_192)),
        _ => anyhow::bail!("unknown migration settlement"),
    };
    reconcile(rebuilt, sizes, receipts, false)?;
    reconcile(full, sizes, receipts, true)?;
    let cases = report["cases"].as_array().context("missing migration cases")?;
    let stale =
        cases.iter().find(|case| case["case"] == "position-migration-stale-destination").context("missing retired migration")?;
    let donation =
        cases.iter().rev().find(|case| case["case"] == "position-migration-active-donation").context("missing destination update")?;
    let old = packed::Transaction::from_slice(&hex_field(stale, "original_signed_transaction")?)?;
    let latest = signed(rebuilt)?;
    let latest_raw = latest.raw();
    let donation_hash = signed(donation)?.raw().calc_tx_hash();
    ensure!(
        stale["rebuilt_raw_hash"] == rebuilt["raw_transaction_hash"]
            && [0, 1, 2, 3, 7, 8].into_iter().all(|index| old.raw().inputs().get(index) == latest_raw.inputs().get(index))
            && witness(&old, 3)?.input_type() == witness(&latest, 3)?.input_type()
            && witness(&old, 7)?.input_type() == witness(&latest, 7)?.input_type()
            && witness(&old, 3)?.lock() != witness(&latest, 3)?.lock()
            && (0..3).all(|index| latest_raw.inputs().get(4 + index as usize).is_some_and(|input| {
                input.previous_output() == packed::OutPoint::new(donation_hash.clone(), index)
                    && old.raw().inputs().get(4 + index as usize).as_ref() != Some(&input)
            })),
        "rebuilt migration did not bind the confirmed destination with its original source and command"
    );
    let exit = signed(full)?.raw();
    ensure!(
        (0..8).all(|index| exit
            .inputs()
            .get(index as usize)
            .is_some_and(|input| { input.previous_output() == packed::OutPoint::new(latest_raw.calc_tx_hash(), index) })),
        "full exit did not continue both rebuilt legs"
    );
    Ok(())
}
