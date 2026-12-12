//! Reconcile the signed payer and beneficiary at the exact node settlement.

use super::*;
use ckb_types::{packed, prelude::*};

const ACCEPTED: &str = "concentrated-two-wallets-with-delegated-payment";
const REJECTED: &str = "concentrated-delegated-payment-rejects-unpaid-balance";

pub(super) fn word(data: &[u8], offset: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(data.get(offset..offset + 8).context("missing settlement word")?.try_into()?))
}

pub(super) fn reserve_amount(data: &[u8]) -> Result<u128> {
    Ok(u128::from_le_bytes(data.get(..16).context("missing reserve amount")?.try_into()?))
}

pub(super) fn value(output: &packed::CellOutput, data: &[u8], asset: &packed::Script) -> Result<u128> {
    if output.type_().is_none() && data.is_empty() {
        return Ok(0);
    }
    ensure!(output.type_().to_opt().as_ref() == Some(asset), "settlement changes the asset identity");
    Ok(u128::from_le_bytes(data.try_into()?))
}

fn check_balances(report: &Value, case: &Value) -> Result<()> {
    let transaction = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    let raw = transaction.raw();
    let records = case["inputs"].as_array().context("missing observed settlement inputs")?;
    ensure!(
        raw.inputs().len() == 8 && raw.outputs().len() == 9 && raw.outputs_data().len() == 9 && records.len() == 8,
        "incorrect settlement layout"
    );
    let mut inputs = Vec::new();
    for (input, record) in raw.inputs().into_iter().zip(records) {
        ensure!(input.previous_output().as_slice() == hex_field(record, "out_point")?, "resolved Cell differs from signed input");
        inputs.push((packed::CellOutput::from_slice(&hex_field(record, "output")?)?, hex_field(record, "data")?));
    }
    let outputs = raw.outputs().into_iter().zip(raw.outputs_data().into_iter().map(|data| data.raw_data())).collect::<Vec<_>>();
    let wallet_locks = [inputs[3].0.lock(), inputs[5].0.lock()];
    ensure!(wallet_locks[0] != wallet_locks[1], "settlement requires distinct owners");
    for (index, start) in [(0, 3), (1, 5)] {
        for asset in 0..2 {
            ensure!(
                inputs[start + asset].0.lock() == wallet_locks[index] && outputs[start + asset + 1].0.lock() == wallet_locks[index],
                "incorrect wallet binding"
            );
        }
        let witness = transaction.witnesses().get(start).context("missing owner witness")?.raw_data();
        let signature = packed::WitnessArgs::from_slice(&witness)?.lock().to_opt().context("missing owner signature")?;
        ensure!(signature.raw_data().len() == 65, "incorrect owner signature shape");
    }
    let witness = transaction.witnesses().get(raw.outputs().len()).context("missing trailing payment witness")?.raw_data();
    let tape = packed::WitnessArgs::from_slice(&witness)?.output_type().to_opt().context("missing payment tape")?.raw_data();
    ensure!(tape.len() % 1066 == 128, "unexpected delegated tape layout");
    let payment = word(&tape, 120)?;
    let receipt = &outputs[3].1;
    ensure!(
        outputs[3].0.lock() == wallet_locks[0] && receipt.len() == 104 && word(receipt, 64)? == 27 && word(&tape, 16)? == 2,
        "fixture must pay from a B-to-A output for an A-to-B exact-output order"
    );

    let summary = &report["concentrated_pools"]["swap_batch"]["separate_wallets"];
    let first_output = word(receipt, 72)?;
    let second_output = word(&tape, 24)?;
    let first_input = summary["orders"][0][0].as_u64().context("missing first input amount")?;
    ensure!(
        payment > 0
            && payment <= first_output
            && payment <= word(&tape, 32)?
            && first_input <= word(receipt, 80)?
            && summary["delegated_payment_a"] == payment
            && summary["orders"] == serde_json::json!([[first_input, first_output], [payment, second_output]]),
        "incorrect amount of the delegated payment"
    );
    let assets = [1, 2].map(|index| inputs[index].0.type_().to_opt());
    let [Some(asset_a), Some(asset_b)] = assets else { anyhow::bail!("missing reserve asset Types") };
    let mut closing = [[0; 2]; 2];
    let mut opening = [[0; 2]; 2];
    for (asset, script) in [&asset_a, &asset_b].into_iter().enumerate() {
        for wallet in 0..2 {
            let input = &inputs[3 + 2 * wallet + asset];
            let output = &outputs[4 + 2 * wallet + asset];
            opening[wallet][asset] = value(&input.0, &input.1, script)?;
            closing[wallet][asset] = value(&output.0, &output.1, script)?;
        }
        let reserve_input = &inputs[1 + asset];
        let reserve_output = &outputs[1 + asset];
        ensure!(
            reserve_input.0.type_().to_opt().as_ref() == Some(script)
                && reserve_output.0.type_().to_opt().as_ref() == Some(script)
                && reserve_amount(&reserve_input.1)? + opening[0][asset] + opening[1][asset]
                    == reserve_amount(&reserve_output.1)? + closing[0][asset] + closing[1][asset],
            "signed settlement fails reserve and wallet conservation"
        );
    }
    let payer_b = opening[0][1].checked_sub(u128::from(first_input)).context("payer spent more B than it supplied")?;
    ensure!(
        opening[0][0] == 0
            && opening[1] == [0; 2]
            && closing == [[u128::from(first_output - payment), payer_b], [0, u128::from(second_output)]]
            && summary["closing_wallets"] == serde_json::json!(closing),
        "delegated payment does not match exact per-owner wallet deltas"
    );
    let input_capacity = inputs.iter().map(|cell| u128::from(u64::from(cell.0.capacity()))).sum::<u128>();
    let output_capacity = outputs.iter().map(|cell| u128::from(u64::from(cell.0.capacity()))).sum::<u128>();
    ensure!(input_capacity.checked_sub(output_capacity) == Some(100_000_000), "incorrect network fee");
    Ok(())
}

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    if developer["selected_lane"] == "concentrated-ordered-batch" {
        return super::ordered_settlement::check(developer_dir, architect_dir, &developer, &architect, cellc);
    }
    if developer["selected_lane"] == "signed-intent" {
        return super::intent_races::check(developer_dir, architect_dir, developer, architect, cellc);
    }
    if developer["selected_lane"] == "signed-claim-intent" {
        return super::intent_settlement::check_claim(developer_dir, architect_dir, developer, architect, cellc);
    }
    if matches!(
        developer["selected_lane"].as_str(),
        Some("signed-batch-intent" | "signed-native-claim-intent" | "signed-position-intent")
    ) {
        return super::intent_variants::check(developer_dir, architect_dir, developer, architect, cellc);
    }
    ensure!(developer["selected_lane"] == "concentrated-delegated-payment", "expected the delegated settlement lane");
    let mut accepted = None;
    let mut rejected = false;
    let uses_recipe = super::range_wallet_recipe::enabled(&developer);
    let mut wallet_swaps = Vec::new();
    for (dev, arc) in paired_cases(&developer, &architect)? {
        ensure!(dev["case"] == arc["case"], "node case sequence differs");
        let name = dev["case"].as_str().context("missing node case")?;
        if uses_recipe && super::range_wallet_recipe::WALLET_SWAPS.contains(&name) {
            super::range_wallet_recipe::check_swap(dev, arc, name)?;
            wallet_swaps.push(dev);
        }
        if ![ACCEPTED, REJECTED].contains(&name) {
            continue;
        }
        for field in ["status", "transaction", "inputs", "witness_bytes", "transaction_bytes", "expected_verifier_code_hashes"] {
            ensure!(dev[field] == arc[field], "{name}: {field} differs by assurance mode");
        }
        for field in ["node_admission", "commitment", "observation"] {
            ensure!(execution_observation(dev[field].clone()) == execution_observation(arc[field].clone()), "{name}: {field} differs");
        }
        if name == ACCEPTED {
            ensure!(dev["status"] == "node-committed" && compare_bundle(dev, arc, name)?, "missing signed bundled settlement");
            if uses_recipe {
                super::range_wallet_recipe::check_order(dev, arc, &["swap", "pay", "swap"])?;
            }
            ensure!(accepted.replace(dev).is_none(), "duplicate accepted settlement");
            check_balances(&developer, dev)?;
            check_balances(&architect, arc)?;
        } else {
            let hash = &developer["protocol_elf_hashes"]["concentrated-swap"];
            ensure!(
                !rejected
                    && [dev, arc].into_iter().all(|case| {
                        case["status"] == "node-dry-run-rejected"
                            && case["submitted"] == false
                            && case["expected_verifier_code_hashes"]
                                .as_array()
                                .is_some_and(|hashes| hashes.as_slice() == std::slice::from_ref(hash))
                    }),
                "the unpaid candidate did not fail its actual receipt Type"
            );
            rejected = true;
        }
    }
    ensure!(rejected, "missing unpaid settlement rejection");
    ensure!(!uses_recipe || wallet_swaps.len() == super::range_wallet_recipe::WALLET_SWAPS.len(), "missing wallet swap Recipes");
    wallet_swaps.push(accepted.context("missing signed delegated settlement")?);
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &wallet_swaps, cellc, DeveloperReplay::Shared)
}
