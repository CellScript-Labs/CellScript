//! Reconstruct deferred issuance and terminal payment from signed transactions.

use super::{
    delegated_settlement::{reserve_amount, word},
    inventory_returns::{balances, check_live_quote, observed_inputs, reconcile_swap, require_rejection},
    ordered_settlement::{output, signed, witness, Cell},
    *,
};
use cellscript::runtime_errors::CellScriptRuntimeError;
use ckb_types::prelude::*;
use serde_json::json;

#[derive(PartialEq, Eq)]
struct Posting {
    liquid: [u64; 10],
    balances: [u128; 10],
    deferred: u64,
}

struct Claim {
    out_point: packed::OutPoint,
    reserve: Cell,
    beneficiary: packed::Byte32,
    authority: packed::Byte32,
    terms: Vec<u8>,
}

fn issue(case: &Value, codes: &Value, delivery: &str) -> Result<(Posting, Claim)> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, case)?;
    let receipt = delivery == "receipt";
    let slot = 14 + usize::from(receipt);
    ensure!(inputs.len() == 14 && raw.outputs().len() == slot + 1, "wrong deferred issuance layout");
    let outputs = (0..=slot).map(|index| output(&raw, index)).collect::<Result<Vec<_>>>()?;
    let entry = witness(&tx, 0)?.input_type().to_opt().context("missing deferred order")?.raw_data();
    ensure!(entry.len() == 104 && &entry[..8] == b"CSARGv1\0", "wrong deferred order ABI");
    for signer in [3, 12] {
        ensure!(
            witness(&tx, signer)?.input_type().to_opt().is_some_and(|input| input.raw_data() == entry),
            "deferred order differs between the pool and a signer"
        );
    }
    let order = [8, 16, 24, 32, 40, 48, 56].map(|offset| u64::from_le_bytes(entry[offset..offset + 8].try_into().unwrap()));
    let deferred = word(&entry, 64)?;
    ensure!(
        (order[5..] == [0, 0]) && (1..=word(&inputs[11].1, 112)?).contains(&deferred) && word(&inputs[11].1, 96)? & 2048 != 0,
        "absent permission, excess reserve, or immediate after-swap result alongside the deferred one"
    );
    let (opening, closing) = balances(&inputs, &outputs)?;
    let (book, mut expected, liquid) = reconcile_swap(&inputs[0].1, opening, order)?;
    let bought = usize::from(matches!(order[0], 1 | 10));
    expected[8 + bought] = expected[8 + bought].checked_sub(u128::from(deferred)).context("unfunded signed deferred rebate")?;
    let quote = std::iter::once(1).chain(liquid.into_iter().flat_map(u64::to_le_bytes)).collect::<Vec<_>>();
    ensure!(
        closing == expected && outputs[0].1 == book && ckb_blake2b256(&quote)?.as_slice() == &entry[72..],
        "signed deferred transaction differs from the independent curve and reserve ledger"
    );
    let controller = inputs[0].0.type_().to_opt().context("missing inventory pool")?;
    ensure!(case["inventory_live_quote"].is_object(), "missing live deferred quote evidence");
    check_live_quote(case, &raw, &controller, order, liquid, codes, delivery)?;
    let pool = controller.calc_script_hash();
    let predecessor = raw.inputs().get(0).context("missing spent inventory book")?.previous_output();
    let operation = ckb_blake2b256(
        &[
            &[4][..],
            pool.as_slice(),
            predecessor.tx_hash().as_slice(),
            predecessor.index().as_slice(),
            &ckb_blake2b256(&inputs[0].1)?,
            &ckb_blake2b256(&book)?,
            &ckb_blake2b256(&entry)?,
        ]
        .concat(),
    )?;
    if receipt {
        ensure!(outputs[14].1 == [operation.as_slice(), &quote].concat(), "receipt does not commit the signed deferred order");
    }
    let beneficiary = inputs[3].0.lock().calc_script_hash();
    let authority = inputs[12].0.lock().calc_script_hash();
    let asset = inputs[1 + bought].0.type_().to_opt().context("missing bought asset")?;
    let terms = [
        &1u64.to_le_bytes()[..],
        operation.as_slice(),
        asset.calc_script_hash().as_slice(),
        beneficiary.as_slice(),
        authority.as_slice(),
        &deferred.to_le_bytes(),
    ]
    .concat();
    let commitment = ckb_blake2b256(&terms)?;
    let reserve = outputs[slot].clone();
    let lock = reserve.0.lock();
    let out_point = packed::OutPoint::new(raw.calc_tx_hash(), u32::try_from(slot)?);
    let report = &case["inventory_rebate"];
    ensure!(
        lock.code_hash().as_slice() == hex_field(codes, "inventory-deferred-rebate")?
            && lock.hash_type().as_slice() == [4]
            && lock.args().raw_data().as_ref() == commitment
            && reserve.0.type_().to_opt().as_ref() == Some(&asset)
            && reserve_amount(&reserve.1)? == u128::from(deferred)
            && report["terms_hash"] == hex0x(&commitment)
            && report["out_point"] == hex0x(out_point.as_slice())
            && report["amount"] == deferred
            && report["liquid_wallet_output"] == liquid[4],
        "deferred issue does not bind the exact funded claim and its signed terms"
    );
    Ok((Posting { liquid, balances: closing, deferred }, Claim { out_point, reserve, beneficiary, authority, terms }))
}

fn terminal(case: &Value, claim: &Claim, cancel: bool) -> Result<()> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, case)?;
    ensure!(
        inputs.len() == 2 + usize::from(cancel)
            && raw.outputs().len() == 2
            && inputs[0] == claim.reserve
            && raw.inputs().get(0).context("missing terminating claim")?.previous_output() == claim.out_point,
        "terminal spend does not consume the recorded funded claim"
    );
    let entry = witness(&tx, 0)?.input_type().to_opt().context("missing terminating claim witness")?.raw_data();
    ensure!(
        entry.len() == 20 + claim.terms.len()
            && &entry[..8] == b"CSARGv1\0"
            && word(&entry, 8)? == u64::from(cancel)
            && u32::from_le_bytes(entry[16..20].try_into().unwrap()) as usize == claim.terms.len()
            && entry[20..] == claim.terms,
        "terminal witness does not reveal the issued terms"
    );
    let (payment, data) = output(&raw, 0)?;
    let (change, change_data) = output(&raw, 1)?;
    let committed_recipient = if cancel { &claim.authority } else { &claim.beneficiary };
    let sponsor = if cancel { &inputs[2].0 } else { &claim.reserve.0 };
    ensure!(
        inputs[1].0.lock().calc_script_hash() == claim.beneficiary
            && (!cancel || inputs[2].0.lock().calc_script_hash() == claim.authority)
            && payment.lock().calc_script_hash() == *committed_recipient
            && payment.type_() == claim.reserve.0.type_()
            && payment.capacity() == sponsor.capacity()
            && data == claim.reserve.1
            && change.lock().calc_script_hash() == claim.beneficiary
            && change.type_().is_none()
            && change_data.is_empty()
            && (!cancel || u64::from(change.capacity()) >= u64::from(claim.reserve.0.capacity())),
        "terminal rebate changed the amount, signer, recipient, asset or refund"
    );
    Ok(())
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
    let mut cases = BTreeMap::new();
    let mut architectures = BTreeMap::new();
    let mut replay = Vec::new();
    let network = hex_field(developer, "genesis_header_hash")?.try_into().ok().context("missing inventory genesis hash")?;
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("missing deferred inventory case")?;
        ensure!(execution_observation(dev.clone()) == execution_observation(arc.clone()), "{name}: signed node evidence differs");
        if name.starts_with("inventory-deferred-") {
            ensure!(cases.insert(name, dev).is_none(), "{name}: duplicate deferred inventory case");
            if dev["inventory_rebate"].is_object() {
                for case in [dev, arc] {
                    check_quote_reference(case, &case["inventory_live_quote"]["reference"], &network)?;
                }
            }
        }
        if compare_bundle(dev, arc, name)? {
            ensure!(dev["status"] == "node-committed", "{name}: missing committed bundle");
            replay.push(dev);
        }
    }
    let hashes = &developer["protocol_elf_hashes"];
    let mut metrics = BTreeMap::new();
    for delivery in ["child", "receipt"] {
        let get = |label: &str| {
            cases
                .get(format!("inventory-deferred-{delivery}-{label}").as_str())
                .copied()
                .with_context(|| format!("missing {delivery} {label}"))
        };
        let first = get("buy-exact-in")?;
        let second = get("sell-exact-out")?;
        let redeem = get("redeem")?;
        let cancel = get("cancel")?;
        ensure!(
            [first, second, redeem, cancel].iter().all(|case| replay.contains(case)),
            "missing actual committed deferred settlement"
        );
        let (buy, first_claim) = issue(first, hashes, delivery)?;
        let (sell, second_claim) = issue(second, hashes, delivery)?;
        terminal(redeem, &first_claim, false)?;
        terminal(cancel, &second_claim, true)?;
        let prior = packed::OutPoint::new(first_claim.out_point.tx_hash(), 0);
        ensure!(
            second["inputs"][0]["out_point"] == hex0x(prior.as_slice()),
            "deferred sale did not consume the buying transaction's book"
        );
        ensure!(
            (buy.liquid[4], buy.deferred, sell.liquid[4], sell.deferred) == (2, 2, 25, 1),
            "unexpected matched settlement profile"
        );
        for (name, code, error) in [
            ("reject-foreign-terms", &hashes["inventory-deferred-rebate"], CellScriptRuntimeError::ScriptArgsMismatch),
            ("reject-double-credit", &hashes[format!("inventory-controller-{delivery}")], CellScriptRuntimeError::AssertionFailed),
        ] {
            require_rejection(get(name)?, name, &[code], error.code())?;
        }
        architectures.insert(delivery, [buy, sell]);
        let mut observations = BTreeMap::new();
        for (name, case) in [("buy", first), ("sell", second), ("redeem", redeem), ("cancel", cancel)] {
            let admission = &case["node_admission"];
            let count = &admission["tx_pool"]["cycles"];
            ensure!(
                count == &admission["estimate_cycles"]["cycles"] && admission["tx_pool"]["fee"] == "0x5f5e100",
                "inconsistent signed deferred settlement measurements"
            );
            let count = count.as_str().and_then(|value| value.strip_prefix("0x")).context("missing deferred settlement cycles")?;
            let count = u64::from_str_radix(count, 16)?;
            ensure!(count > 0, "missing signed deferred settlement cycles");
            observations
                .insert(name, json!({"cycles":count,"signed_bytes":case["transaction_bytes"],"witness_bytes":case["witness_bytes"]}));
        }
        metrics.insert(delivery, observations);
    }
    ensure!(architectures["child"] == architectures["receipt"], "receipt delivery changed liquid or deferred postings");
    qualify_pair(developer_dir, architect_dir, developer, architect, &replay, cellc, DeveloperReplay::Shared)?;
    println!("{}", json!(metrics));
    Ok(())
}
