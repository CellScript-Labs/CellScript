//! Check the signed two-wallet settlement and isolated surplus credit.

use super::{
    delegated_settlement::{reserve_amount, value, word},
    *,
};
use ckb_types::{packed, prelude::*};
use serde_json::json;

const ACCEPTED: &str = "concentrated-two-wallets-with-credit-forfeiture";
const REJECTED: &str = "concentrated-forfeiture-rejects-excess-credit";

fn check_balances(report: &Value, case: &Value) -> Result<()> {
    let tx = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    let raw = tx.raw();
    let records = case["inputs"].as_array().context("missing observed settlement inputs")?;
    ensure!(
        records.len() == 8 && raw.inputs().len() == 8 && raw.outputs().len() == 9 && raw.outputs_data().len() == 9,
        "unexpected two-wallet forfeiture layout"
    );
    let inputs = raw
        .inputs()
        .into_iter()
        .zip(records)
        .map(|(input, record)| {
            ensure!(input.previous_output().as_slice() == hex_field(record, "out_point")?, "wrong signed predecessor");
            Ok((packed::CellOutput::from_slice(&hex_field(record, "output")?)?, hex_field(record, "data")?))
        })
        .collect::<Result<Vec<_>>>()?;
    let outputs = raw.outputs().into_iter().zip(raw.outputs_data().into_iter().map(|data| data.raw_data())).collect::<Vec<_>>();
    let owners = [inputs[3].0.lock(), inputs[5].0.lock()];
    ensure!(owners[0] != owners[1] && outputs[3].0.lock() == owners[0], "receipt belongs to the wrong owner");
    let sighash = hex::decode("709f3fda12f561cfacf92273c57a98fede188a3f1a59b1f888d113f9cce08649")?;
    for (index, owner) in [3, 5].into_iter().zip(&owners) {
        let witness = tx.witnesses().get(index).context("missing owner witness")?.raw_data();
        let signature = packed::WitnessArgs::from_slice(&witness)?.lock().to_opt().context("missing owner signature")?;
        ensure!(
            owner.code_hash().as_slice() == sighash && owner.hash_type().as_slice() == [4] && signature.raw_data().len() == 65,
            "forfeiture requires the exact signing Lock for both owners"
        );
    }
    let witness = tx.witnesses().get(raw.outputs().len()).context("missing trailing terms")?.raw_data();
    let tape = packed::WitnessArgs::from_slice(&witness)?.output_type().to_opt().context("missing forfeiture tape")?.raw_data();
    let receipt = &outputs[3].1;
    ensure!(
        receipt.len() == 104
            && word(receipt, 64)? == 31
            && tape.len() % 1066 == 144
            && word(&tape, 120)? == 1
            && word(&tape, 16)? == 2,
        "unexpected signed receipt or forfeiture terms"
    );
    let gross_limits = [word(&tape, 32)?, word(receipt, 80)?].map(u128::from);
    let payouts = [word(receipt, 72)?, word(&tape, 24)?].map(u128::from);
    let retained = [word(&tape, 128)?, word(&tape, 136)?].map(u128::from);
    ensure!(retained != [0; 2], "missing positive forfeiture");
    let before = &inputs[0].1;
    let after = &outputs[0].1;
    ensure!(
        inputs[0].0 == outputs[0].0
            && before.len() == 504
            && after.len() == 504
            && before[..200] == after[..200]
            && before[336..432] == after[336..432]
            && word(before, 496)?.checked_add(1) == Some(word(after, 496)?),
        "pool identity, accounting scope or revision differs"
    );
    let mut costs = [0; 2];
    let mut opening = [[0; 2]; 2];
    let mut closing = [[0; 2]; 2];
    for asset in 0..2 {
        let reserve = &inputs[1 + asset];
        let next_reserve = &outputs[1 + asset];
        let script = reserve.0.type_().to_opt().context("untyped reserve")?;
        ensure!(
            reserve.0 == next_reserve.0
                && reserve.1.len() == 112
                && next_reserve.1.len() == 112
                && reserve.1[16..] == next_reserve.1[16..],
            "reserve identity or capacity differs"
        );
        let offset = 464 + 16 * asset;
        let idle_before = reserve_amount(&before[offset..])?;
        let idle_after = reserve_amount(&after[offset..])?;
        ensure!(idle_after.checked_sub(idle_before) == Some(retained[asset]), "forfeiture did not enter idle surplus");
        let payout = payouts[asset].checked_sub(retained[asset]).context("forfeiture exceeds realised output")?;
        let opening_reserve = reserve_amount(&reserve.1)?;
        costs[asset] = reserve_amount(&next_reserve.1)?
            .checked_add(payout)
            .and_then(|sum| sum.checked_sub(opening_reserve))
            .context("invalid consumed reserve flow")?;
        ensure!((1..=gross_limits[asset]).contains(&costs[asset]), "other wallet did not pay its own bounded input");
        for (wallet, owner) in owners.iter().enumerate() {
            let input = &inputs[3 + 2 * wallet + asset];
            let output = &outputs[4 + 2 * wallet + asset];
            ensure!(input.0.lock() == *owner && output.0.lock() == *owner, "wallet Cell has the wrong Lock");
            let initial = value(&input.0, &input.1, &script)?;
            let expected = if wallet == asset { initial.checked_add(payout) } else { initial.checked_sub(costs[asset]) };
            let actual = value(&output.0, &output.1, &script)?;
            ensure!(expected == Some(actual), "wallet delta differs from its own signed order");
            opening[wallet][asset] = initial;
            closing[wallet][asset] = actual;
        }
    }
    let summary = &report["concentrated_pools"]["swap_batch"]["separate_wallets"];
    ensure!(
        summary["opening_wallets"] == json!(opening)
            && summary["closing_wallets"] == json!(closing)
            && summary["orders"] == json!([[costs[1], payouts[0]], [costs[0], payouts[1]]])
            && summary["forfeited_credit"] == json!(retained),
        "summary differs from the signed settlement"
    );
    let in_capacity = inputs.iter().map(|cell| u128::from(u64::from(cell.0.capacity()))).sum::<u128>();
    let out_capacity = outputs.iter().map(|cell| u128::from(u64::from(cell.0.capacity()))).sum::<u128>();
    ensure!(in_capacity.checked_sub(out_capacity) == Some(100_000_000), "incorrect transaction fee");
    Ok(())
}

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == "concentrated-credit-forfeiture", "expected the credit forfeiture lane");
    let mut accepted = None;
    let mut rejected = false;
    let uses_recipe = super::range_wallet_recipe::enabled(&developer);
    let mut wallet_swaps = Vec::new();
    for (dev, arc) in paired_cases(&developer, &architect)? {
        ensure!(dev["case"] == arc["case"], "case sequence differs");
        if uses_recipe && let Some(name) = dev["case"].as_str().filter(|name| super::range_wallet_recipe::WALLET_SWAPS.contains(name))
        {
            super::range_wallet_recipe::check_swap(dev, arc, name)?;
            wallet_swaps.push(dev);
        }
        let Some(name) = dev["case"].as_str().filter(|name| [ACCEPTED, REJECTED].contains(name)) else { continue };
        for field in ["status", "transaction", "inputs", "witness_bytes", "transaction_bytes", "expected_verifier_code_hashes"] {
            ensure!(dev[field] == arc[field], "{name}: {field} differs");
        }
        for field in ["node_admission", "commitment", "observation"] {
            ensure!(execution_observation(dev[field].clone()) == execution_observation(arc[field].clone()), "{name}: {field} differs");
        }
        if name == ACCEPTED {
            ensure!(dev["status"] == "node-committed" && compare_bundle(dev, arc, name)?, "missing signed forfeiture");
            if uses_recipe {
                super::range_wallet_recipe::check_order(dev, arc, &["swap", "forfeit", "swap", "forfeit"])?;
            }
            ensure!(accepted.replace(dev).is_none(), "duplicate accepted forfeiture");
            check_balances(&developer, dev)?;
            check_balances(&architect, arc)?;
        } else {
            let hash = &developer["protocol_elf_hashes"]["concentrated-swap"];
            ensure!(
                !rejected
                    && [dev, arc].into_iter().all(|case| {
                        case["status"] == "node-dry-run-rejected"
                            && case["submitted"] == false
                            && case["observation"]["matched_expected"] == true
                            && case["expected_verifier_code_hashes"]
                                .as_array()
                                .is_some_and(|hashes| hashes.as_slice() == std::slice::from_ref(hash))
                    }),
                "excess credit did not fail the actual receipt Type"
            );
            rejected = true;
        }
    }
    ensure!(rejected, "missing excess-credit rejection");
    ensure!(!uses_recipe || wallet_swaps.len() == super::range_wallet_recipe::WALLET_SWAPS.len(), "missing wallet swap Recipes");
    wallet_swaps.push(accepted.context("missing accepted credit forfeiture")?);
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &wallet_swaps, cellc, DeveloperReplay::Shared)
}
