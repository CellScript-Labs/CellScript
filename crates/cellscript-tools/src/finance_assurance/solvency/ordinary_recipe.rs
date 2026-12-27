//! Compare ordinary Recipe projections and post their trades to the signed ledger.

use super::*;
use super::{
    lp_migration::{amount, successor, Pool},
    order_composition::fill,
};

pub(super) const POOL_SOURCE: &str = "finance_node/pool_operation_recipe.rs";
pub(super) const ORDER_SOURCE: &str = "finance_node/order_recipe.rs";
pub(super) const FIRST_INCLUSION: &str = "operations-original-commits-after-real-transport-error";
pub(super) const REINCLUSION: &str = "operations-same-signed-original-reincluded-after-truncate";
pub(super) const REORG_OBSERVATION: &str = "operations-actual-rpc-transport-fault-and-changed-inclusion";
pub(super) const PORTFOLIO_TRANSFER: &str = "portfolio-transfer";
pub(super) const PORTFOLIO_REINCLUSION: &str = "portfolio-reinclude-identical-transfer";

const POOL_MAIN: &[(&str, usize)] = &[
    ("authentic-pool-and-lp-initialisation", 1),
    ("builder-a-swap-after-discarded-send-ack", 1),
    ("authentic-reverse-swap", 1),
    ("partial-authentic-lp-redemption", 1),
    ("all-circulating-lp-redeemed-locked-minimum-retained", 1),
];
const POOL_OPERATIONS: &[(&str, usize)] = &[
    ("operations-authentic-pool-initialise", 2),
    ("operations-second-provider-deposit-and-refunds", 1),
    ("operations-repeated-pool-winner", 3),
    ("operations-nonconflicting-pool-commit", 2),
    ("operations-state-updated-before-unsigned-rebuild", 1),
    ("operations-rebuilt-with-latest-state-new-funding-and-fee", 1),
    (FIRST_INCLUSION, 1),
    (REINCLUSION, 1),
];
const ORDERS: &[(&str, usize)] = &[
    ("actual-maker-initialises-enforcing-escrow-order", 5),
    ("actual-order-partial-fill-with-cumulative-entitlement", 3),
    ("actual-order-final-fill-and-exact-maker-capacity-refund", 1),
    ("second-maker-cancels-partially-filled-order-and-recovers-capacity", 4),
];
const ORDER_OPERATIONS: &[(&str, usize)] = &[
    ("actual-maker-initialises-enforcing-escrow-order", 1),
    ("operations-order-fill-wins-cancel-race", 1),
    ("second-maker-cancels-partially-filled-order-and-recovers-capacity", 1),
];

pub(super) fn check_counts(report: &Value, lane: &str) -> Result<()> {
    let required = match lane {
        "operations" => [POOL_OPERATIONS, ORDER_OPERATIONS].concat(),
        "complete" | "complete-c4" => [POOL_MAIN, ORDERS].concat(),
        "pool-route" => POOL_MAIN.to_vec(),
        "fee-tiers" => vec![("operations-authentic-pool-initialise", 3)],
        "lp-portfolio" => vec![
            ("operations-authentic-pool-initialise", 1),
            ("portfolio-increase", 1),
            ("portfolio-decrease", 1),
            ("portfolio-close-holder", 1),
        ],
        _ => return Ok(()),
    };
    let cases = report["cases"].as_array().context("missing ordinary Recipe cases")?;
    for (name, count) in required {
        ensure!(
            cases
                .iter()
                .filter(|case| case["case"] == name && case["status"] == "node-committed" && case["recipe"].is_object())
                .count()
                == count,
            "expected {count} ordinary Recipe records for {name}"
        );
    }
    if lane == "fee-tiers" {
        ensure!(
            cases
                .iter()
                .filter(|case| case["case"].as_str().is_some_and(|name| name.starts_with("fixed-fee-")) && case["recipe"].is_object())
                .count()
                == 12,
            "expected 12 ordinary fixed-fee swaps"
        );
    }
    Ok(())
}

pub(super) fn check(name: &str, dev: &Value, arc: &Value, tx: &packed::Transaction) -> Result<bool> {
    let (root, types, locks) = match name {
        "authentic-pool-and-lp-initialisation" | "operations-authentic-pool-initialise" => ("initialise-pool", 1, 1),
        "operations-second-provider-deposit-and-refunds" | "portfolio-increase" => ("add-liquidity", 1, 1),
        "partial-authentic-lp-redemption"
        | "all-circulating-lp-redeemed-locked-minimum-retained"
        | "portfolio-decrease"
        | "portfolio-close-holder" => ("remove-liquidity", 1, 1),
        "builder-a-swap-after-discarded-send-ack"
        | "authentic-reverse-swap"
        | "operations-repeated-pool-winner"
        | "operations-nonconflicting-pool-commit"
        | "operations-state-updated-before-unsigned-rebuild"
        | "operations-rebuilt-with-latest-state-new-funding-and-fee"
        | FIRST_INCLUSION => ("swap", 0, 1),
        "actual-maker-initialises-enforcing-escrow-order" => ("initialise-order", 0, 1),
        "actual-order-partial-fill-with-cumulative-entitlement"
        | "actual-order-final-fill-and-exact-maker-capacity-refund"
        | "operations-order-fill-wins-cancel-race" => ("fill-order", 0, 2),
        "second-maker-cancels-partially-filled-order-and-recovers-capacity" => ("cancel-order", 0, 2),
        name if name.starts_with("fixed-fee-") => ("swap", 0, 1),
        _ => return Ok(false),
    };
    super::super::claim_swap_batch::compare_recipe(dev, arc, name, types, locks)?;
    ensure!(dev["recipe"]["definition"]["roots"] == json!([root]), "{name}: unexpected ordinary Recipe root");
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, dev)?;
    let outputs = (0..raw.outputs().len()).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    ensure!(
        matches!(
            (root, inputs.len(), outputs.len()),
            ("initialise-pool", 4, 8)
                | ("add-liquidity", 6, 7)
                | ("remove-liquidity", 5, 6 | 7)
                | ("swap", 6, 6)
                | ("initialise-order", 3, 4)
                | ("fill-order", 4, 5 | 6)
                | ("cancel-order", 3, 2)
        ),
        "{name}: incompatible signed Cell layout"
    );
    let cycles = number(&dev["node_admission"]["tx_pool"]["tx_pool_cycles"])?;
    ensure!(
        cycles > 0 && cycles <= 6_000_000 && tx.as_slice().len() <= 4096 && witness_size(tx) <= 512,
        "{name}: ordinary Recipe exceeds the fixed-fee trade envelope"
    );
    if root.ends_with("-order") {
        check_order(root, &inputs, &outputs)?;
        if name == "actual-order-partial-fill-with-cumulative-entitlement" {
            for case in [dev, arc] {
                check_partial_review(case, &inputs, &outputs, tx, cycles)?;
            }
            for field in
                ["groups", "negative_controls", "transaction_cycles", "occupied_output_shannons", "serialized_transaction_hash"]
            {
                ensure!(dev["abstraction_review"][field] == arc["abstraction_review"][field], "assurance modes differ on {field}");
            }
        }
    } else {
        check_pool(name, root, &inputs, &outputs)?;
    }
    Ok(true)
}

fn balance(cell: &Cell) -> Result<u128> {
    amount(&cell.1)
}

pub(super) fn check_genesis(inputs: &[Cell], outputs: &[Cell], native: bool) -> Result<()> {
    let [_, _, wallet_a, wallet_b] = inputs else {
        anyhow::bail!("pool genesis requires an anchor, bootstrap and both wallet inputs");
    };
    let [state, _, _, next_a, next_b, minted, minimum, _] = outputs else {
        anyhow::bail!("pool genesis requires both reserves, wallet remainders and share outputs");
    };
    let next = Pool::read(state)?;
    let asset_a = |cell: &Cell| {
        if native {
            capacity(cell).checked_sub(accounts::occupied(cell)?).context("native wallet lacks occupied capacity")
        } else {
            balance(cell)
        }
    };
    ensure!(
        word(&state.1, 256)? == 0
            && next.shares == (next.reserves[0] * next.reserves[1]).isqrt()
            && balance(minimum)? == 1000
            && balance(minted)? + 1000 == next.shares
            && asset_a(wallet_a)? == asset_a(next_a)? + next.reserves[0]
            && balance(wallet_b)? == balance(next_b)? + next.reserves[1],
        "signed genesis balances disagree with the independently calculated LP supply"
    );
    Ok(())
}

fn check_pool(name: &str, root: &str, inputs: &[Cell], outputs: &[Cell]) -> Result<()> {
    let next = Pool::read(&outputs[0])?;
    let wallet_before = |slot| balance(&inputs[slot]);
    let wallet_after = |slot| balance(&outputs[slot]);
    if root == "initialise-pool" {
        return check_genesis(inputs, outputs, false);
    }
    let mut expected = Pool::read(&inputs[0])?;
    match root {
        "add-liquidity" => {
            let [max_a, max_b] = if name == "portfolio-increase" { [1000, 5000] } else { [1000, 7000] };
            let mut refunds = [max_a, max_b];
            let minted = expected.deposit(&mut refunds)?;
            ensure!(
                balance(&outputs[5])? == minted
                    && wallet_before(4)? + refunds[0] == wallet_after(3)? + max_a
                    && wallet_before(5)? + refunds[1] == wallet_after(4)? + max_b,
                "signed liquidity deposit differs from the independently calculated mint and refunds"
            );
        }
        "remove-liquidity" => {
            let remainder = if outputs.len() == 7 { balance(&outputs[5])? } else { 0 };
            let burn = wallet_before(4)?.checked_sub(remainder).context("signed retained shares exceed input")?;
            let redeemed = expected.withdraw(burn)?;
            ensure!(redeemed == [wallet_after(3)?, wallet_after(4)?], "signed LP proceeds differ from pro-rata withdrawal");
        }
        "swap" => {
            let sell_a = next.reserves[0] > expected.reserves[0];
            let sold = usize::from(!sell_a);
            let bought = 1 - sold;
            let [reserve_in, reserve_out] = [expected.reserves[sold], expected.reserves[bought]];
            let gross = next.reserves[sold].checked_sub(reserve_in).context("swap sold reserve declined")?;
            let paid = reserve_out.checked_sub(next.reserves[bought]).context("swap bought reserve increased")?;
            ensure!(
                gross > 0
                    && paid > 0
                    && next.reserves[bought] > 0
                    && wallet_before(4 + sold)? == wallet_after(3 + sold)? + gross
                    && wallet_before(4 + bought)? + paid == wallet_after(3 + bought)?,
                "signed reserve changes differ from the wallet exchange"
            );
            let effective = gross * (10_000 - expected.fee);
            if name.contains("-exact-output-") {
                let required = (paid * reserve_in * 10_000).div_ceil(next.reserves[bought] * (10_000 - expected.fee));
                ensure!(gross == required, "signed exact-output swap did not use the smallest sufficient input");
            } else {
                let output = reserve_out * effective / (reserve_in * 10_000 + effective);
                ensure!(paid == output, "signed exact-input swap differs from the independent constant product quote");
            }
            expected.reserves[sold] += gross;
            expected.reserves[bought] -= paid;
        }
        _ => anyhow::bail!("unknown ordinary pool Recipe"),
    }
    successor(&inputs[0], &outputs[0], expected)
}

fn check_order(root: &str, inputs: &[Cell], outputs: &[Cell]) -> Result<()> {
    let amount_at = |cell: &Cell, offset: usize| amount(cell.1.get(offset..).context("missing order amount")?);
    match root {
        "initialise-order" => {
            let lock = balance(&outputs[1])?;
            ensure!(
                lock == amount_at(&outputs[0], 256)?
                    && amount_at(&outputs[0], 280)? == 0
                    && amount_at(&outputs[0], 296)? == 0
                    && word(&outputs[0].1, 312)? == 0
                    && balance(&inputs[2])? == lock + balance(&outputs[2])?,
                "signed order genesis escrow differs from the maker debit"
            );
        }
        "fill-order" => {
            let (base, sold, due) = if outputs.len() == 6 {
                let [sold, due] = fill([&inputs[0], &inputs[1]], [&outputs[0], &outputs[1]])?;
                (2, sold, due)
            } else {
                let order = &inputs[0];
                let sold = balance(&inputs[1])?;
                let total = amount_at(order, 256)?;
                let denominator = amount_at(order, 240)?;
                ensure!(denominator > 0 && total == sold + amount_at(order, 280)?, "signed final fill leaves escrow unaccounted");
                let final_due = (total * amount_at(order, 224)?).div_ceil(denominator);
                let due = final_due.checked_sub(amount_at(order, 296)?).context("final entitlement declined")?;
                ensure!(
                    capacity(&outputs[3]) == capacity(order) + capacity(&inputs[1]),
                    "signed final fill refunds the wrong capacity"
                );
                (0, sold, due)
            };
            let paid = balance(&outputs[base + 1])?;
            ensure!(
                balance(&outputs[base])? == sold && paid >= due && balance(&inputs[3])? == paid + balance(&outputs[base + 2])?,
                "signed fill differs from cumulative entitlement and taker change"
            );
        }
        "cancel-order" => {
            ensure!(outputs.len() == 2 && balance(&inputs[1])? == balance(&outputs[0])?, "cancelled escrow was not returned");
        }
        _ => anyhow::bail!("unknown ordinary order Recipe"),
    }
    Ok(())
}

pub(super) fn check_reinclusion(first: &Value, second: &Value) -> Result<()> {
    for field in ["transaction", "inputs", "raw_transaction_hash", "serialized_transaction_hash", "recipe"] {
        ensure!(first[field] == second[field], "re-included transaction changed {field}");
    }
    ensure!(first["commitment"]["block_hash"] != second["commitment"]["block_hash"], "root inclusion block did not change");
    Ok(())
}

pub(super) fn check_reorg(record: &Value, first: &Value, second: &Value) -> Result<()> {
    ensure!(
        record["first_inclusion"]["tx_status"] == first["commitment"]
            && record["second_inclusion"]["tx_status"] == second["commitment"]
            && record["after_actual_truncate"]["tx_status"]["status"] == "unknown"
            && record["original_signed_bytes"] == first["transaction"]
            && record["original_hash"] == first["raw_transaction_hash"]
            && record["reorgs_observed"] == 1
            && record["new_economic_retries"] == 0
            && record["identical_original_rebroadcasts"] == 1,
        "node reorganization observations differ from the same signed Recipe posting"
    );
    Ok(())
}

pub(super) fn check_contention(name: &str, dev: &Value, arc: &Value, posting: &Value) -> Result<()> {
    let [winning, losing] = match name {
        "operations-homogeneous-pool-contention" => ["candidate_a_presend_acceptance", "candidate_b_presend_acceptance"],
        "operations-same-order-fill-versus-cancel" => ["before_fill", "before_cancel"],
        _ => anyhow::bail!("unexpected contention observation {name}"),
    };
    for field in [winning, losing] {
        ensure!(
            execution_observation(dev[field].clone()) == execution_observation(arc[field].clone()),
            "{name}: preflighted signed candidate differs"
        );
        validate_signed(&dev[field])?;
    }
    ensure!(posting["transaction_hash"] == dev[winning]["raw_transaction_hash"], "{name}: winning preflight was not posted");
    for report in [dev, arc] {
        let stale = &report["stale_submission"];
        ensure!(
            report["committed"] == 1
                && report["conflicts"] == 1
                && report["new_economic_retries"] == 0
                && stale["same_previously_signed_original"] == true
                && stale["raw_transaction_hash"] == report[losing]["raw_transaction_hash"]
                && stale["signed_serialized_transaction_hash"] == report[losing]["serialized_transaction_hash"],
            "{name}: stale candidate differs from the preflighted Recipe"
        );
    }
    Ok(())
}

pub(super) fn check_requote(dev: &Value, arc: &Value, posting: &Value) -> Result<()> {
    for field in [
        "original_unsigned_transaction",
        "old_signed_binding_probe",
        "original_resolved_inputs",
        "intent_binding",
        "original_hash",
        "rebuilt_hash",
    ] {
        ensure!(dev[field] == arc[field], "paired requote {field} differs");
    }
    let original = packed::Transaction::from_slice(&hex_field(dev, "original_unsigned_transaction")?)?;
    ensure!(
        original.raw().calc_tx_hash().as_slice() == hex_field(dev, "original_hash")?
            && dev["original_hash"] != dev["rebuilt_hash"]
            && dev["rebuilt_hash"] == posting["transaction_hash"]
            && number(&dev["old_fee_shannons"])?.checked_add(1) == Some(number(&posting["fee_shannons"])?)
            && posting["fee_shannons"] == dev["new_fee_shannons"],
        "signed requote differs from the recorded replacement and fee"
    );
    for event in [dev, arc] {
        ensure!(
            event["rebuilt_from_actual_successor"] == true
                && event["old_signature_rejected"] == true
                && event["rebuilds"] == 1
                && event["new_economic_retries"] == 1,
            "expected one requote from the actual successor"
        );
    }
    Ok(())
}

pub(super) fn check_portfolio_reorg(record: &Value, first: &Value, second: Option<&Value>) -> Result<()> {
    let raw = signed(first)?.raw();
    let recipients = [output(&raw, 0)?, output(&raw, 1)?];
    let points = [0, 1].map(|index| hex0x(packed::OutPoint::new(raw.calc_tx_hash(), index).as_slice()));
    let inputs = observed_inputs(&raw, first)?;
    let old_cell = inputs.first().context("missing transfer input")?;
    let old_point = hex0x(raw.inputs().get(0).context("missing transferred shares")?.previous_output().as_slice());
    let check_holding = |holding: &Value, point: &str, cell: &Cell, block: &Value| -> Result<()> {
        ensure!(
            holding["point"] == point
                && holding["amount"] == balance(cell)?.to_string()
                && holding["creation"]["hash"] == block["commitment"]["block_hash"],
            "portfolio notification names different LP shares or branch"
        );
        Ok(())
    };
    let updates = &record["updates"];
    if let Some(second) = second {
        for (index, (point, cell)) in points.iter().zip(&recipients).enumerate() {
            let update = &updates[index];
            check_holding(&update["added"][0], point, cell, second)?;
            ensure!(update["total"] == balance(cell)?.to_string(), "portfolio replacement total differs");
        }
    } else {
        for (index, (point, cell)) in points.iter().zip(&recipients).enumerate() {
            let update = &updates[index];
            check_holding(&update["removed"][0], point, cell, first)?;
            ensure!(update["continuity"] == "PreviousTipUnavailable", "portfolio omitted the rollback discontinuity");
        }
        ensure!(
            updates[0]["added"][0]["point"] == old_point
                && updates[0]["total"] == balance(old_cell)?.to_string()
                && updates[1]["total"] == "0",
            "portfolio rollback did not restore the original share input"
        );
    }
    Ok(())
}

fn check_partial_review(case: &Value, inputs: &[Cell], outputs: &[Cell], tx: &packed::Transaction, total: u64) -> Result<()> {
    let [state, escrow, funding, payment] = inputs else { anyhow::bail!("incomplete order inputs") };
    let [next, keep, bought, paid, change, capacity_change] = outputs else { anyhow::bail!("missing maker payment or wallet change") };
    let [sold, due] = fill([state, escrow], [next, keep])?;
    let declaration = &case["cumulative_fill"];
    let actual = balance(paid)?;
    let donation = actual.checked_sub(due).context("underpaid order")?;
    for (field, n) in [
        ("sold", sold),
        ("payment_due", due),
        ("paid", actual),
        ("donation", donation),
        ("remaining", balance(keep)?),
        ("filled", amount(&next.1[280..])?),
        ("entitlement", amount(&next.1[296..])?),
    ] {
        ensure!(declaration[field] == n.to_string(), "signed order differs from declared {field}");
    }
    let signer = funding.0.lock();
    ensure!(
        payment.0.lock() == signer
            && bought.0.lock() == signer
            && change.0.lock() == signer
            && capacity_change.0.lock() == signer
            && paid.0.lock().calc_script_hash().as_slice() == &state.1[128..160]
            && case["node_admission"]["signing"]["changed_lock_witness_indexes"] == json!([2]),
        "changed signing or proceeds destination"
    );
    let ty = |cell: &Cell| cell.0.type_().to_opt().context("missing order asset");
    let expected = [
        ("Lock", state.0.lock(), vec![0], vec![]),
        ("Lock", escrow.0.lock(), vec![1], vec![]),
        ("Lock", signer, vec![2, 3], vec![]),
        ("Type", ty(state)?, vec![0], vec![0]),
        ("Type", ty(escrow)?, vec![1], vec![1, 2]),
        ("Type", ty(payment)?, vec![3], vec![3, 4]),
    ];
    ensure!(ty(escrow)? == ty(bought)? && ty(payment)? == ty(paid)? && ty(payment)? == ty(change)?, "wrong partial fill asset");
    let review = &case["abstraction_review"];
    let occupied =
        outputs.iter().try_fold(0u128, |sum, c| sum.checked_add(accounts::occupied(c)?).context("occupied capacity overflow"))?;
    let planner = &review["planner"];
    ensure!(
        review["schema"] == "cellscript-partial-fill-review-v1"
            && review["scope"] == "local-replay-of-signed-transaction"
            && review["serialized_transaction_hash"] == case["serialized_transaction_hash"]
            && review["transaction_bytes"] == tx.as_slice().len()
            && review["witness_bytes"] == witness_size(tx)
            && review["transaction_cycles"] == total
            && review["occupied_output_shannons"] == u64::try_from(occupied)?
            && planner["actions"] == 5
            && planner["input_ports"] == 4
            && planner["output_ports"] == 6
            && number(&planner["compose_and_compare_ns"])? > 0,
        "missing or stale partial fill observations"
    );
    let rows = review["groups"].as_array().context("missing group observations")?;
    ensure!(rows.len() == expected.len(), "changed group count");
    let mut sum = 0u64;
    for (role, script, ins, outs) in expected {
        let hash = hex0x(script.calc_script_hash().as_slice());
        let group = rows.iter().find(|row| row["role"] == role && row["script_hash"] == hash).context("missing partial fill group")?;
        let cycles = number(&group["cycles"])?;
        ensure!(cycles > 0 && group["inputs"] == json!(ins) && group["outputs"] == json!(outs), "wrong signed group members");
        sum = sum.checked_add(cycles).context("group total overflow")?;
    }
    ensure!(sum == total, "partial fill total differs from the signed node receipt");
    let controls = &review["negative_controls"];
    for (name, exit) in [("wrong_recipient", 47), ("insufficient_payment", 5), ("missing_payment", 5), ("stale_signature", -31)] {
        let control = &controls[name];
        let lock = if name == "stale_signature" { funding } else { state };
        ensure!(
            control["exit_category"] == "nonzero_exit"
                && control["observation"]["exit_code"] == exit
                && control["group"]["script_hash"] == hex0x(lock.0.lock().calc_script_hash().as_slice())
                && control["observation"]["status"] == "measured"
                && number(&control["observation"]["cycles"])? > 0,
            "partial fill control {name} not rejected by the expected group"
        );
    }
    ensure!(
        controls["overlap"] == "exclusive-input-preflight" && controls["under_capacity"] == "occupied-capacity-preflight",
        "missing partial fill allocation controls"
    );
    Ok(())
}
