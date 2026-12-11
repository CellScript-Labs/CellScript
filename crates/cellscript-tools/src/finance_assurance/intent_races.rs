//! Check signed contenders against the commitment that spent their shared nonce Cell.

use super::{
    delegated_settlement::{reserve_amount, word},
    intent_settlement,
    ordered_settlement::{output, signed},
    wallet_deadlines::{verifier_cell, BIP340, BIP340_INDEX},
    *,
};
use ckb_types::prelude::*;
use serde_json::json;

const EXECUTION: &str = "settle-detached-intent-after-requote-and-delegate-resign";
const REVOCATION: &str = "owner-revokes-a-still-executable-signed-intent";
const REGISTERED_EXECUTION: &str = "settle-an-owner-registered-intent-on-the-live-pool";
const RACES: [(&str, &str, usize, u64); 3] = [
    ("same-nonce-settlement-loses-to-first-execution", EXECUTION, 3, 0),
    ("same-nonce-revocation-loses-to-execution", EXECUTION, 3, 0),
    ("same-nonce-settlement-loses-to-revocation", REVOCATION, 0, 2),
];

fn verify_race(
    loser: &Value,
    winner: &Value,
    state_slot: usize,
    nonce: u64,
    verifier: &packed::OutPoint,
    committed: &BTreeSet<&str>,
) -> Result<()> {
    let winner_tx = signed(winner)?;
    let shared = winner_tx.raw().inputs().get(state_slot).context("missing winner mandate input")?.previous_output();
    let loser_tx = packed::Transaction::from_slice(&hex_field(loser, "original_signed_transaction")?)?;
    let loser_hash = hex0x(loser_tx.raw().calc_tx_hash().as_slice());
    let observation = &loser["observation"];
    ensure!(
        loser["status"] == "stale-input-rejected"
            && winner["status"] == "node-committed"
            && loser["winner_raw_hash"] == winner["raw_transaction_hash"]
            && loser["mandate_predecessor"] == hex0x(shared.as_slice())
            && loser_tx.raw().inputs().into_iter().any(|input| input.previous_output() == shared)
            && loser_tx.raw().cell_deps().get(BIP340_INDEX).is_some_and(|dep| dep.out_point() == *verifier)
            && observation["raw_transaction_hash"] == loser_hash
            && !committed.contains(loser_hash.as_str())
            && observation["signed_serialized_transaction_hash"] == hex0x(&ckb_blake2b256(loser_tx.as_slice())?)
            && observation["status"] == "stale-input-rpc-rejected"
            && observation["same_previously_signed_original"] == true
            && observation["rebuilt"] == false
            && observation["resigned"] == false,
        "the original admitted contender did not lose to the committed spend of its nonce Cell"
    );
    let before = &winner["inputs"][state_slot];
    let before_data = hex_field(before, "data")?;
    let after = output(&winner_tx.raw(), state_slot)?;
    ensure!(
        before_data.len() == 344
            && after.1.len() == 344
            && before["out_point"] == hex0x(shared.as_slice())
            && word(&before_data, 304)? == nonce
            && word(&after.1, 304)? == nonce + 1
            && before_data[..304] == after.1[..304]
            && after.1[312..] == [0; 32]
            && after.0.as_slice() == hex_field(before, "output")?,
        "the winner did not advance the exact mandate nonce with its terms intact"
    );
    if state_slot == 3 {
        let backing = &winner["inputs"][4];
        ensure!(
            reserve_amount(&hex_field(backing, "data")?)? == 6_000 && reserve_amount(&output(&winner_tx.raw(), 4)?.1)? == 4_000,
            "the nonce race did not debit exactly one authorized swap"
        );
    } else {
        ensure!(
            winner_tx.raw().inputs().len() == 2 && winner_tx.raw().outputs().len() == 2,
            "revocation touched more than the nonce Cell and its fee funding"
        );
    }
    Ok(())
}

pub(super) fn check(
    developer_dir: &Path,
    architect_dir: &Path,
    mut developer: Value,
    mut architect: Value,
    cellc: &Path,
) -> Result<()> {
    for report in [&mut developer, &mut architect] {
        let inventory = report["protocol_elf_hashes"].as_object_mut().context("missing signed-intent ELF inventory")?;
        ensure!(inventory.remove("pinned-bip340").as_ref().and_then(Value::as_str) == Some(BIP340), "missing pinned BIP340 identity");
    }
    let mut cases = BTreeMap::new();
    let mut committed = BTreeSet::new();
    let mut replays = Vec::new();
    let has_recipe = [&developer, &architect]
        .iter()
        .any(|run| run["application_compiled_source_hashes"][intent_settlement::RECIPE_SOURCE].is_string());
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing signed-intent case")?;
        ensure!(dev["case"] == arc["case"] && dev["status"] == arc["status"], "signed-intent case or outcome differs");
        ensure!(cases.insert(name, dev).is_none(), "duplicate signed-intent case {name}");
        if dev["status"] == "node-committed" {
            ensure!(execution_observation(dev.clone()) == execution_observation(arc.clone()), "{name}: committed evidence differs");
            committed.insert(dev["raw_transaction_hash"].as_str().context("missing committed signed-intent hash")?);
        }
        if has_recipe && matches!(name, EXECUTION | REGISTERED_EXECUTION) {
            ensure!(dev["status"] == "node-committed", "{name}: missing Intent commitment");
            intent_settlement::swap(dev, arc, u64::from(name == REGISTERED_EXECUTION))?;
            replays.push(dev.clone());
        }
        if RACES.iter().any(|(loser, ..)| name == *loser) {
            let preflight = |case: &Value| -> Result<Value> {
                let preflight = &case["original_preflight"];
                ensure!(
                    preflight["tx_pool"]["cycles"].is_string()
                        && preflight["tx_pool"]["cycles"] == preflight["estimate_cycles"]["cycles"],
                    "{name}: original contender lacks agreeing successful preflight results"
                );
                Ok(json!({"formal_bundle":preflight["bundle"]}))
            };
            let observation = |case: &Value| {
                let mut case = case.clone();
                if let Some(preflight) = case["original_preflight"].as_object_mut() {
                    preflight.remove("bundle");
                }
                execution_observation(case)
            };
            ensure!(observation(dev) == observation(arc), "{name}: signed contender or node rejection differs");
            let compiled = preflight(dev)?;
            ensure!(compare_bundle(&compiled, &preflight(arc)?, name)?, "{name}: missing paired admission before the race");
            replays.push(compiled);
        }
    }
    ensure!(
        !has_recipe || [EXECUTION, REGISTERED_EXECUTION].iter().all(|name| cases.contains_key(name)),
        "missing a Recipe settlement"
    );
    let verifier = verifier_cell(cases.get("deploy-intent-pool-and-pinned-bip340").context("missing verifier deployment")?)?;
    for (loser, winner, state_slot, nonce) in RACES {
        verify_race(
            cases.get(loser).with_context(|| format!("missing nonce race {loser}"))?,
            cases.get(winner).with_context(|| format!("missing nonce winner {winner}"))?,
            state_slot,
            nonce,
            &verifier,
            &committed,
        )?;
    }
    let refund =
        signed(cases.get("owner-refunds-all-unspent-assets-and-closes-the-mandate").context("missing final mandate refund")?)?;
    ensure!(reserve_amount(&output(&refund.raw(), 0)?.1)? == 2_000, "mandate race changed the final owner refund");
    qualify_pair_for_scope(
        developer_dir,
        architect_dir,
        &developer,
        &architect,
        &replays.iter().collect::<Vec<_>>(),
        cellc,
        (DeveloperReplay::Shared, ArtifactScope::Deployment),
    )
}
