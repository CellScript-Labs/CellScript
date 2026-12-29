//! Reconcile two signed Claim-funded range swaps from physical Cells and witnesses.

use super::{super::delegated_settlement::word, *};

const ACCEPTED: &str = "range-claim-batch-two-funded-orders";
const REJECTED: &str = "range-claim-batch-rejects-redirected-payout";
const STEP_BYTES: usize = 1066;

fn check_balances(case: &Value, report: &Value) -> Result<()> {
    let tx = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    let raw = tx.raw();
    ensure!(
        raw.inputs().len() == 13 && raw.outputs().len() == 17 && raw.outputs_data().len() == 17,
        "unexpected signed Claim-funded layout"
    );
    let inputs = (0..13).map(|index| input(case, &tx, index)).collect::<Result<Vec<_>>>()?;
    let outputs = raw.outputs().into_iter().zip(raw.outputs_data().into_iter().map(|data| data.raw_data())).collect::<Vec<_>>();
    let sighash = hex::decode("709f3fda12f561cfacf92273c57a98fede188a3f1a59b1f888d113f9cce08649")?;
    let artifacts = &report["protocol_elf_hashes"];
    let mut owners = BTreeSet::new();
    let mut vaults = BTreeSet::new();
    let mut pools = BTreeSet::new();
    let mut observed = Vec::new();
    for sold in 0..2 {
        let ib = sold * 6;
        let ob = sold * 8;
        let (vault, backing) = &inputs[ib];
        let (holder, ticket) = &inputs[ib + 2];
        let (state, before) = &inputs[ib + 3];
        let (next_vault, next_backing) = &outputs[ob];
        let (payment, payout) = &outputs[ob + 2];
        let (residual, remainder) = &outputs[ob + 3];
        let (next_state, after) = &outputs[ob + 4];
        let (receipt, order) = &outputs[ob + 7];
        let owner = holder.lock();
        let vault_type = vault.type_().to_opt().context("missing vault Type")?;
        let claim_type = holder.type_().to_opt().context("missing Claim Type")?;
        let pool_type = state.type_().to_opt().context("missing concentrated pool Type")?;
        let pool = pool_type.calc_script_hash();
        let bought_asset = payment.type_().to_opt().context("missing bought asset Type")?;
        let receipt_type = receipt.type_().to_opt().context("missing swap receipt Type")?;
        ensure!(
            artifacts["claims"] == hex0x(vault_type.code_hash().as_slice())
                && artifacts["concentrated-pool"] == hex0x(pool_type.code_hash().as_slice())
                && artifacts["concentrated-swap"] == hex0x(receipt_type.code_hash().as_slice())
                && artifacts["asset"] == hex0x(bought_asset.code_hash().as_slice()),
            "signed settlement selects an undeclared artifact"
        );
        ensure!(
            owners.insert(owner.clone()) && vaults.insert(vault_type.clone()) && pools.insert(pool_type),
            "batch repeats a Claim holder, vault or pool"
        );
        ensure!(
            owner.code_hash().as_slice() == sighash
                && owner.hash_type().as_slice() == [4]
                && vault_type.code_hash() == claim_type.code_hash()
                && vault_type.hash_type().as_slice() == [4]
                && claim_type.hash_type() == vault_type.hash_type()
                && claim_type.args().raw_data().as_ref() == vault_type.calc_script_hash().as_slice()
                && *vault == *next_vault
                && *holder == *residual
                && payment.lock() == owner
                && receipt.lock() == owner,
            "wrong signing Lock, Claim backing identity or recipient"
        );
        let w = tx.witnesses().get(ib + 2).context("missing Claim owner's witness")?.raw_data();
        let w = packed::WitnessArgs::from_slice(&w)?;
        ensure!(w.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65), "missing Claim owner's signature");
        ensure!(
            before.len() == 504
                && after.len() == 504
                && backing.len() == 88
                && next_backing.len() == 88
                && ticket.len() == 16
                && payout.len() == 16
                && remainder.len() == 16
                && order.len() == 104,
            "unexpected Claim or concentrated pool data length"
        );
        let sold_asset = &before[sold * 32..(sold + 1) * 32];
        ensure!(
            *state == *next_state
                && before[..200] == after[..200]
                && before[336..432] == after[336..432]
                && before[464..496] == after[464..496]
                && word(before, 496)?.checked_add(1) == Some(word(after, 496)?)
                && backing[..64] == next_backing[..64]
                && backing[..32] == before[64..96]
                && &backing[32..64] == sold_asset
                && word(backing, 80)?.checked_add(1) == Some(word(next_backing, 80)?)
                && bought_asset.calc_script_hash().as_slice() == &before[(1 - sold) * 32..(2 - sold) * 32],
            "pool or vault identity, unrelated balances or revision changed"
        );
        ensure!(
            &order[..32] == pool.as_slice()
                && &order[32..64] == owner.calc_script_hash().as_slice()
                && word(order, 64)? == 32 + sold as u64
                && word(order, 72)? == 100
                && word(order, 80)? == 1,
            "signed receipt does not select the expected Claim-funded exact-input order"
        );
        let next_supply = amount(next_backing, 64)?;
        let gross = amount(backing, 64)?.checked_sub(next_supply).context("vault supply increased")?;
        let paid = amount(payout, 0)?;
        let change = amount(remainder, 0)?;
        ensure!(
            (1..=100).contains(&gross)
                && paid >= 1
                && amount(ticket, 0)? == 600
                && amount(backing, 64)? == 600
                && amount(ticket, 0)?.checked_sub(gross) == Some(change),
            "actual Claim debit, payout or residual violates the signed bounds"
        );
        for (i, o, asset, controller, identity, delta) in [
            (ib + 1, ob + 1, sold_asset, vault.lock().calc_script_hash(), vault_type.calc_script_hash(), (0, gross)),
            (ib + 4 + sold, ob + 5 + sold, sold_asset, state.lock().calc_script_hash(), pool.clone(), (gross, 0)),
            (
                ib + 5 - sold,
                ob + 6 - sold,
                bought_asset.calc_script_hash().as_slice(),
                state.lock().calc_script_hash(),
                pool,
                (0, paid),
            ),
        ] {
            let (cell, data) = &inputs[i];
            let (successor, next) = &outputs[o];
            ensure!(
                *cell == *successor
                    && cell.type_().to_opt().is_some_and(|token| token.calc_script_hash().as_slice() == asset)
                    && artifacts["reserve"] == hex0x(cell.lock().code_hash().as_slice())
                    && data.len() == 112
                    && next.len() == 112
                    && data[16..] == next[16..]
                    && &data[16..48] == identity.as_slice()
                    && &data[48..80] == controller.as_slice()
                    && &data[80..112] == asset
                    && amount(data, 0)?.checked_add(delta.0).and_then(|balance| balance.checked_sub(delta.1))
                        == Some(amount(next, 0)?),
                "authenticated reserve identity or physical debit and credit differs"
            );
        }
        ensure!(
            amount(&inputs[ib + 1].1, 0)? == 600 && amount(&outputs[ob + 1].1, 0)? == next_supply,
            "vault supply differs from its physical backing"
        );
        let spent = 272 + sold * 16;
        let bought = 272 + (1 - sold) * 16;
        let fee = 304 + sold * 16;
        let lp_fees = amount(after, fee)?.checked_sub(amount(before, fee)?).context("sold-side LP fees fell")?;
        ensure!(
            amount(after, spent)?.checked_sub(amount(before, spent)?).and_then(|net| net.checked_add(lp_fees)) == Some(gross)
                && amount(before, bought)?.checked_sub(amount(after, bought)?) == Some(paid)
                && amount(before, 304 + (1 - sold) * 16)? == amount(after, 304 + (1 - sold) * 16)?,
            "pool principal and LP fee changes do not reconcile the physical flow"
        );
        let tape = tx.witnesses().get(17 + ob + 4).context("missing signed range proof")?.raw_data();
        let tape = packed::WitnessArgs::from_slice(&tape)?.output_type().to_opt().context("missing signed range tape")?.raw_data();
        ensure!(
            !tape.is_empty() && tape.len().is_multiple_of(STEP_BYTES) && tape.len() <= STEP_BYTES * 8,
            "invalid signed tick tape length"
        );
        let mut root = &before[240..272];
        let mut crossings = Vec::new();
        for step in tape.chunks_exact(STEP_BYTES) {
            let next_root = &step[STEP_BYTES - 32..];
            if root != next_root {
                crossings.push(word(step, 0)?);
                root = next_root;
            }
        }
        ensure!(!crossings.is_empty() && root == &after[240..272], "no authenticated crossing or wrong successor root");
        observed.push(json!({
            "gross": gross, "payout": paid, "residual_claim": change, "backing": next_supply,
            "crossings": crossings, "tick_root": hex0x(root)
        }));
    }
    let held = inputs.iter().map(|(cell, _)| u128::from(u64::from(cell.capacity()))).sum::<u128>();
    let released = outputs.iter().map(|(cell, _)| u128::from(u64::from(cell.capacity()))).sum::<u128>();
    ensure!(
        held.checked_sub(released) == Some(u128::from(FEE)) && report["concentrated_pools"]["claim_funded_orders"] == json!(observed),
        "signed settlement differs from the recorded node fee or reconciled balances"
    );
    Ok(())
}

// Both the second Claim and its swap receipt bind the payout Lock. A change in
// deployed code can change which of those two groups reports the failure first.
fn payout_rejection(case: &Value, report: &Value) -> Result<()> {
    let programs = &report["protocol_elf_hashes"];
    let claims = programs["claims"].as_str().context("missing Claim code")?;
    let swap = programs["concentrated-swap"].as_str().context("missing receipt code")?;
    let reason = case["observation"]["reason"].as_str().context("missing rejection reason")?;
    let matches = |source: &str, hash: &str| {
        hash.strip_prefix("0x").is_some_and(|code| {
            code.len() == 64
                && reason.contains(&format!("source: {source},"))
                && reason.contains(&format!("/by-data-hash/{code}.html#47"))
        })
    };
    let claim = matches("Inputs[6].Type", claims);
    let receipt = matches("Outputs[15].Type", swap);
    let paired = case["expected_verifiers"] == json!(["claims", "concentrated-swap"])
        && case["expected_verifier_code_hashes"] == json!([claims, swap]);
    let original =
        claim && case["expected_verifiers"] == json!(["claims"]) && case["expected_verifier_code_hashes"] == json!([claims]);
    ensure!(
        (paired || original)
            && claim != receipt
            && case["status"] == "node-dry-run-rejected"
            && case["submitted"] == false
            && case["observation"]["matched_expected"] == true
            && case["observation"]["expected"]["error_code"] == 47,
        "wrong Script group, deployment or exit for redirected second payout"
    );
    Ok(())
}

fn compare_redirect(rejected: &Value, settled: &Value) -> Result<()> {
    let good = packed::Transaction::from_slice(&hex_field(settled, "transaction")?)?;
    let bad = packed::Transaction::from_slice(&hex_field(rejected, "transaction")?)?;
    let mut outputs = good.raw().outputs().into_iter().collect::<Vec<_>>();
    ensure!(outputs.len() == 17 && outputs[2].lock() != outputs[10].lock(), "missing distinct payout owners");
    outputs[10] = outputs[10].clone().as_builder().lock(outputs[2].lock()).build();
    ensure!(
        good.raw().as_builder().outputs(outputs).build().as_slice() == bad.raw().as_slice()
            && bad.raw().calc_tx_hash().as_slice() == hex_field(rejected, "raw_transaction_hash")?
            && bad.witnesses().len() == good.witnesses().len(),
        "rejected transaction must redirect only the second payout"
    );
    for index in 0..13 {
        ensure!(input(settled, &good, index)? == input(rejected, &bad, index)?, "changed resolved Claim batch input");
    }
    for (index, (a, b)) in good.witnesses().into_iter().zip(bad.witnesses()).enumerate() {
        if matches!(index, 2 | 8 | 12) {
            let a = packed::WitnessArgs::from_slice(&a.raw_data())?;
            let b = packed::WitnessArgs::from_slice(&b.raw_data())?;
            ensure!(
                a.input_type() == b.input_type()
                    && a.output_type() == b.output_type()
                    && b.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65),
                "changed signed Claim order or missing signature"
            );
        } else {
            ensure!(a == b, "changed Claim batch witness {index}");
        }
    }
    Ok(())
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
    let mut settlement = None;
    let mut replays = Vec::new();
    let mut rejected = None;
    let recipe_source = "finance_node/concentrated_claim_recipe.rs";
    let has_recipe = [developer, architect].iter().any(|run| run["application_compiled_source_hashes"][recipe_source].is_string());
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("missing range Claim case")?;
        let bundled = compare_case(dev, arc, name)?;
        if bundled {
            replays.push(dev);
        }
        match name {
            ACCEPTED => {
                ensure!(bundled && settlement.replace(dev).is_none(), "missing or duplicate range Claim bundle");
                if has_recipe {
                    compare_recipe(dev, arc, name, 6, 0)?;
                }
            }
            REJECTED => {
                ensure!(!bundled && rejected.replace(dev).is_none(), "unexpected bundle or duplicate range Claim rejection");
                payout_rejection(dev, developer)?;
                payout_rejection(arc, architect)?;
            }
            _ => {}
        }
    }
    let settlement = settlement.context("missing admitted Claim-funded batch")?;
    check_balances(settlement, developer)?;
    check_balances(settlement, architect)?;
    compare_redirect(rejected.context("missing signed redirected payout rejection")?, settlement)?;
    qualify_pair(developer_dir, architect_dir, developer, architect, &replays, cellc, DeveloperReplay::Shared)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirected_payout_binds_the_first_failing_group_to_its_deployment() -> Result<()> {
        let claims = "ab".repeat(32);
        let swap = "cd".repeat(32);
        let hashes = [format!("0x{claims}"), format!("0x{swap}")];
        let report = json!({"protocol_elf_hashes":{"claims":hashes[0],"concentrated-swap":hashes[1]}});
        let sample = |source: &str, code: &str| {
            json!({
                "status":"node-dry-run-rejected","submitted":false,
                "expected_verifiers":["claims","concentrated-swap"],
                "expected_verifier_code_hashes":hashes,
                "observation":{"matched_expected":true,"expected":{"error_code":47},
                    "reason":format!("source: {source}, cause: ValidationFailure /by-data-hash/{code}.html#47")}
            })
        };
        let vault = "Inputs[6].Type";
        let receipt = "Outputs[15].Type";
        payout_rejection(&sample(vault, &claims), &report)?;
        payout_rejection(&sample(receipt, &swap), &report)?;
        for bad in
            [sample(vault, &swap), sample(receipt, &claims), sample("Outputs[7].Type", &swap), sample("Inputs[0].Type", &claims)]
        {
            assert!(payout_rejection(&bad, &report).is_err());
        }
        let mut wrong = sample(receipt, &swap);
        wrong["observation"]["expected"]["error_code"] = json!(5);
        assert!(payout_rejection(&wrong, &report).is_err());
        Ok(())
    }
}
