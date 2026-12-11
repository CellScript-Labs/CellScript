//! Reconcile the signed proceeds and nonce successor of an Intent settlement.

use super::{
    claim_swap_batch::compare_recipe,
    delegated_settlement::{reserve_amount, value, word},
    inventory_returns::observed_inputs,
    ordered_settlement::{output, signed, Cell},
    wallet_deadlines::{verifier_cell, BIP340},
    *,
};
use ckb_types::prelude::*;
use serde_json::json;

pub(super) const RECIPE_SOURCE: &str = "finance_node/signed_intent_recipe.rs";
const REDEMPTIONS: [(&str, &str, u64, u128, u128); 3] = [
    ("commit-rebuilt-detached-redemption-with-the-original-owner-signature", "register-exact-vault-claim-and-nonce", 0, 2_500, 8_000),
    ("commit-registered-claim-redemption", "owner-registers-the-next-claim-nonce", 1, 2_500, 5_500),
    ("new-owner-signature-authorizes-the-full-remaining-claim", "owner-revokes-a-live-full-claim-redemption", 3, 3_000, 3_000),
];

pub(super) fn nonce(predecessor: &Cell, successor: &Cell, offset: usize, before: u64) -> Result<()> {
    ensure!(
        predecessor.0 == successor.0
            && predecessor.1.len() == offset + 40
            && successor.1.len() == offset + 40
            && predecessor.1[..offset] == successor.1[..offset]
            && word(&predecessor.1, offset)? == before
            && word(&successor.1, offset)? == before + 1
            && successor.1[offset + 8..] == [0; 32],
        "signed settlement did not advance the exact mandate"
    );
    Ok(())
}

pub(super) fn budget(
    case: &Value,
    tx: &packed::Transaction,
    inputs: &[Cell],
    (max_cycles, max_bytes, max_witness): (u64, usize, usize),
) -> Result<()> {
    let capacity_in = inputs.iter().map(|input| u128::from(u64::from(input.0.capacity()))).sum::<u128>();
    let capacity_out = tx.raw().outputs().into_iter().map(|output| u128::from(u64::from(output.capacity()))).sum::<u128>();
    let admission = &case["node_admission"];
    let cycles = admission["tx_pool"]["cycles"]
        .as_str()
        .and_then(|text| text.strip_prefix("0x"))
        .context("missing Intent cycle measurement")?;
    let cycles = u64::from_str_radix(cycles, 16)?;
    let witness = tx.witnesses().into_iter().map(|bytes| bytes.raw_data().len()).sum::<usize>();
    ensure!(
        capacity_in.checked_sub(capacity_out) == Some(100_000_000)
            && admission["estimate_cycles"]["cycles"] == admission["tx_pool"]["cycles"]
            && cycles <= max_cycles
            && tx.as_slice().len() <= max_bytes
            && witness <= max_witness,
        "signed Intent settlement differs from its fee or fixture resource bounds"
    );
    Ok(())
}

pub(super) fn swap(dev: &Value, arc: &Value, before: u64) -> Result<()> {
    let name = dev["case"].as_str().context("missing signed swap case")?;
    ensure!(compare_bundle(dev, arc, name)?, "{name}: missing paired Recipe admission");
    compare_recipe(dev, arc, name, 0, 2)?;
    let actions = &dev["recipe"]["definition"]["actions"];
    ensure!(
        actions["mandate"]["requires"] == json!([{"action":"payout","port":"asset"}])
            && actions["payout"]["requires"] == json!([{"action":"swap","port":"pool"}]),
        "{name}: Recipe lacks the payout and nonce dependencies"
    );
    let tx = signed(dev)?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, dev)?;
    ensure!(inputs.len() == 6 && raw.outputs().len() == 7, "wrong signed Intent swap layout");
    swap_leg(&raw, &inputs[..5], 0, before, 2_000, 6_000 - u128::from(before) * 2_000)?;
    budget(dev, &tx, &inputs, (10_000_000, 8192, 1024))
}

pub(super) fn swap_leg(
    raw: &packed::RawTransaction,
    inputs: &[Cell],
    base: usize,
    before: u64,
    amount: u128,
    opening: u128,
) -> Result<u128> {
    let [pool, reserve_a, reserve_b, state, custody] = inputs else { anyhow::bail!("wrong signed swap leg layout") };
    nonce(state, &output(raw, base + 3)?, 304, before)?;
    let asset_a = reserve_a.0.type_().to_opt().context("missing swap asset A")?;
    let asset_b = reserve_b.0.type_().to_opt().context("missing swap asset B")?;
    let a = reserve_amount(&reserve_a.1)?;
    let b = reserve_amount(&reserve_b.1)?;
    ensure!(
        a <= u64::MAX.into() && b <= u64::MAX.into() && pool.1.get(192..194) == Some(&30u16.to_le_bytes()),
        "unexpected fixture reserves or fee"
    );
    let effective = amount * 9_970;
    let expected = b * effective / (a * 10_000 + effective);
    let spent = value(&custody.0, &custody.1, &asset_a)?;
    let remainder = output(raw, base + 4)?;
    let payment = output(raw, base + 5)?;
    let next_a = output(raw, base + 1)?;
    let next_b = output(raw, base + 2)?;
    ensure!(
        spent == opening
            && spent.checked_sub(amount) == Some(value(&remainder.0, &remainder.1, &asset_a)?)
            && next_a.0 == reserve_a.0
            && reserve_amount(&next_a.1)? == a + amount
            && next_b.0 == reserve_b.0
            && reserve_amount(&next_b.1)? == b - expected
            && value(&payment.0, &payment.1, &asset_b)? == expected
            && payment.0.lock().calc_script_hash().as_slice() == &state.1[96..128],
        "signed swap payout and reserve deltas differ from the independent quote"
    );
    Ok(expected)
}

fn redeem(case: &Value, prior: &Value, prior_vault: &Value, before: u64, burn: u128, backed_ticket: u128) -> Result<(u128, Cell)> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, case)?;
    let [state, vault, reserve, ticket, _] = inputs.as_slice() else { anyhow::bail!("wrong signed Intent Claim layout") };
    ensure!(raw.outputs().len() == 6, "wrong signed Intent Claim outputs");
    for (index, source) in [prior, prior_vault, prior_vault].into_iter().enumerate() {
        let predecessor = signed(source)?.raw();
        let point = packed::OutPoint::new(predecessor.calc_tx_hash(), index.saturating_sub(1) as u32);
        ensure!(raw.inputs().get(index).context("missing Claim predecessor")?.previous_output() == point, "wrong Claim continuation");
    }
    nonce(state, &output(&raw, 4)?, 304, before)?;
    let asset = reserve.0.type_().to_opt().context("missing Claim backing asset")?;
    let claim = ticket.0.type_().to_opt().context("missing spent Claim ticket Type")?;
    let backing = reserve_amount(&reserve.1)?;
    let next_vault = output(&raw, 0)?;
    let next_reserve = output(&raw, 1)?;
    let payment = output(&raw, 2)?;
    let residual = output(&raw, 3)?;
    ensure!(
        value(&ticket.0, &ticket.1, &claim)? == backed_ticket
            && value(&payment.0, &payment.1, &asset)? == burn
            && payment.0.lock().calc_script_hash().as_slice() == &state.1[96..128]
            && value(&residual.0, &residual.1, &claim)? == backed_ticket - burn
            && residual.0.capacity() == ticket.0.capacity()
            && vault.0 == next_vault.0
            && word(&next_vault.1, 80)?.checked_sub(1) == Some(word(&vault.1, 80)?)
            && backing == reserve_amount(vault.1.get(64..80).context("missing opening vault supply")?)?
            && next_reserve.0 == reserve.0
            && backing.checked_sub(burn) == Some(reserve_amount(&next_reserve.1)?)
            && backing.checked_sub(burn) == Some(reserve_amount(next_vault.1.get(64..80).context("missing successor vault supply")?)?),
        "signed Claim redemption failed backing, payout or residual accounting"
    );
    budget(case, &tx, &inputs, (10_000_000, 8192, 1024))?;
    Ok((backing - burn, residual))
}

pub(super) fn check_claim(
    developer_dir: &Path,
    architect_dir: &Path,
    mut developer: Value,
    mut architect: Value,
    cellc: &Path,
) -> Result<()> {
    for report in [&mut developer, &mut architect] {
        let inventory = report["protocol_elf_hashes"].as_object_mut().context("missing Claim Intent ELF inventory")?;
        ensure!(inventory.remove("pinned-bip340").as_ref().and_then(Value::as_str) == Some(BIP340), "missing pinned verifier");
    }
    let mut cases = BTreeMap::new();
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing Claim Intent case")?;
        ensure!(dev["case"] == arc["case"] && dev["status"] == arc["status"], "Claim case or result differs");
        if dev["status"] == "node-committed" {
            ensure!(execution_observation(dev.clone()) == execution_observation(arc.clone()), "{name}: signed Claim evidence differs");
        }
        ensure!(cases.insert(name, (dev, arc)).is_none(), "duplicate Claim Intent case");
    }
    let find = |name: &str| cases.get(name).copied().with_context(|| format!("missing {name}"));
    let verifier = verifier_cell(find("deploy-claim-vault-and-pinned-bip340")?.0)?;
    let mut prior_vault = find("independent-redemption-spends-the-vault-predecessor")?.0;
    let mut replays = Vec::new();
    let mut terminal = None;
    for (name, predecessor, before, burn, backing) in REDEMPTIONS {
        let (dev, arc) = find(name)?;
        ensure!(compare_bundle(dev, arc, name)?, "{name}: missing paired Claim admission");
        compare_recipe(dev, arc, name, 2, 1)?;
        let actions = &dev["recipe"]["definition"]["actions"];
        ensure!(
            actions["mandate"]["requires"] == json!([{"action":"nonce","port":"successor"}])
                && actions["nonce"]["requires"] == json!([{"action":"redeem","port":"payout"}]),
            "{name}: Recipe lacks the Claim payout and nonce dependencies"
        );
        let tx = signed(dev)?;
        ensure!(tx.raw().cell_deps().get(7).is_some_and(|dep| dep.out_point() == verifier), "Claim deployment differs");
        terminal = Some(redeem(dev, find(predecessor)?.0, prior_vault, before, burn, backing)?);
        prior_vault = dev;
        replays.push(dev);
    }
    let (remaining, residual) = terminal.context("missing final Claim redemption")?;
    let refund = signed(find("owner-recovers-exact-original-ticket-capacity-and-closes-mandate")?.0)?.raw();
    let refunded = output(&refund, 0)?;
    let point = packed::OutPoint::new(signed(prior_vault)?.raw().calc_tx_hash(), 3);
    ensure!(
        remaining == 3_500
            && residual.0.type_().is_none()
            && residual.1.is_empty()
            && refund.inputs().get(1).is_some_and(|input| input.previous_output() == point)
            && refunded.0.capacity() == residual.0.capacity()
            && refunded.0.type_().is_none()
            && refunded.1.is_empty(),
        "final Claim refund and backing disagree with the signed redemptions"
    );
    qualify_pair_for_scope(
        developer_dir,
        architect_dir,
        &developer,
        &architect,
        &replays,
        cellc,
        (DeveloperReplay::Shared, ArtifactScope::Deployment),
    )
}
