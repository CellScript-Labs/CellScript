//! Recompute the signed staged result ledger for each inventory delivery path.

use super::{
    delegated_settlement::{reserve_amount, word},
    ordered_settlement::{output, signed, witness, Cell},
    *,
};
use ckb_types::{packed, prelude::*};
use serde_json::json;

const DELIVERIES: [&str; 3] = ["direct", "child", "receipt"];
const CASES: [&str; 7] =
    ["buy-exact-out", "sell-exact-in", "buy-exact-in", "sell-exact-out", "after-add", "after-remove", "check-only"];
const SIGNED_FEE: u128 = 100_000_000;

#[derive(PartialEq, Eq)]
pub(super) struct Posting {
    book: Vec<u8>,
    balances: [u128; 10],
    quote: [u64; 10],
}

pub(super) fn observed_inputs(raw: &packed::RawTransaction, case: &Value) -> Result<Vec<Cell>> {
    let records = case["inputs"].as_array().context("missing inventory input Cells")?;
    ensure!(records.len() == raw.inputs().len(), "invalid inventory input extent");
    raw.inputs()
        .into_iter()
        .zip(records)
        .map(|(input, record)| {
            ensure!(
                input.previous_output().as_slice() == hex_field(record, "out_point")?,
                "inventory input differs from the signed OutPoint"
            );
            Ok((packed::CellOutput::from_slice(&hex_field(record, "output")?)?, hex_field(record, "data")?))
        })
        .collect()
}

pub(super) fn balances(inputs: &[Cell], outputs: &[Cell]) -> Result<([u128; 10], [u128; 10])> {
    let mut opening = [0; 10];
    let mut closing = opening;
    for index in 1..11 {
        let (input, prior) = &inputs[index];
        let (output, next) = &outputs[index];
        ensure!(
            input == output
                && input.type_().to_opt() == inputs[1 + (index - 1) % 2].0.type_().to_opt()
                && input.type_().is_some()
                && prior.len() == 16
                && next.len() == 16,
            "inventory account {index} changed its Type, Lock, capacity or amount width"
        );
        opening[index - 1] = reserve_amount(prior)?;
        closing[index - 1] = reserve_amount(next)?;
    }
    ensure!(opening.iter().chain(&closing).all(|value| *value <= 1_000_000_000_000), "inventory amount outside the executable domain");
    Ok((opening, closing))
}

pub(super) fn reconcile_swap(book: &[u8], opening: [u128; 10], order: [u64; 7]) -> Result<(Vec<u8>, [u128; 10], [u64; 10])> {
    let [mode, specified, limit, charge, rebate, after_charge, after_rebate] = order.map(u128::from);
    let exact_input = matches!(mode, 1 | 2);
    let buy = matches!(mode, 1 | 10);
    ensure!(matches!(mode, 1 | 2 | 10 | 11), "unknown inventory order mode");
    let inventory = u128::from(word(book, 0)?);
    let sold = u128::from(word(book, 24)?);
    ensure!(
        (1..=120).contains(&inventory)
            && sold <= inventory
            && word(book, 8)? == 2
            && word(book, 16)? == 1
            && word(book, 48)? == 300
            && word(book, 56)? == 2500,
        "unexpected inventory fixture curve"
    );
    let cumulative = |n: u128| -> u128 { (0..n).map(|i| 2 + i).sum() };
    let previous_a = cumulative(sold);
    ensure!(opening[..2] == [previous_a, inventory - sold], "starting reserves do not match the curve");
    let cap = if exact_input { specified } else { limit };
    let available = if buy { inventory - sold } else { sold };
    let selected = (1..=available)
        .filter_map(|units| {
            let next_sold = if buy { sold + units } else { sold - units };
            let reserve_a = cumulative(next_sold);
            let (curve_input, curve_output) = if buy { (reserve_a - previous_a, units) } else { (units, previous_a - reserve_a) };
            let gross = (curve_input * 10_000).div_ceil(9700);
            let debit = gross + charge;
            let payout = (curve_output + after_rebate).checked_sub(after_charge)?;
            let within_order = if exact_input { payout >= limit } else { payout == specified };
            (debit <= cap && within_order && payout > 0).then_some((
                next_sold,
                reserve_a,
                curve_input,
                debit,
                gross - curve_input,
                payout,
            ))
        })
        .next_back()
        .context("signed order has no valid curve fill")?;
    let (next_sold, reserve_a, curve_input, debit, fee, payout) = selected;
    let side = usize::from(!buy);
    let mut next = opening;
    let protocol = fee / 4;
    next[0] = reserve_a;
    next[1] = inventory - next_sold;
    next[2 + side] = opening[2 + side].checked_sub(debit).context("unfunded signed curve debit")? + rebate;
    next[2 + (1 - side)] += payout;
    next[4 + side] += fee - protocol;
    next[6 + side] += protocol;
    next[8 + side] = opening[8 + side].checked_sub(rebate).context("unbacked before-swap rebate")? + charge;
    next[8 + (1 - side)] = opening[8 + (1 - side)].checked_sub(after_rebate).context("unbacked after-swap rebate")? + after_charge;
    let mut next_book = book.to_vec();
    for (offset, value) in [(24, next_sold), (32, reserve_a), (40, next[1]), (64, u128::from(word(book, 64)?) + 1)] {
        next_book[offset..offset + 8].copy_from_slice(&u64::try_from(value)?.to_le_bytes());
    }
    let quote = [next_sold, reserve_a, next[1], curve_input, payout, debit, rebate, fee - protocol, protocol, cap - debit];
    let quote = quote.map(u64::try_from).into_iter().collect::<std::result::Result<Vec<_>, _>>()?.try_into().unwrap();
    Ok((next_book, next, quote))
}

pub(super) fn reconcile_adjustment(book: &[u8], opening: [u128; 10], order: [u64; 7]) -> Result<(Vec<u8>, [u128; 10], [u64; 10])> {
    let [mode, units, limit, charge, rebate, after_charge, after_rebate] = order;
    ensure!(matches!(mode, 20 | 21) && after_charge == 0 && after_rebate == 0, "swap return appeared in a stock adjustment");
    let add = mode == 20;
    let stock_in = if add { units } else { 0 };
    let stock_out = if add { 0 } else { units };
    let debit = stock_in + charge;
    let payout = stock_out + rebate;
    ensure!((add && debit <= limit) || (!add && payout >= limit), "liquidity result violated the signed wallet bounds");
    let inventory = word(book, 0)?;
    let remaining = word(book, 40)?;
    ensure!(
        (1..=1_000_000_000_000).contains(&inventory) && remaining <= inventory && opening[1] == u128::from(remaining),
        "starting liquidity does not match the book"
    );
    let inventory = (inventory + stock_in).checked_sub(stock_out).context("overdrawn inventory")?;
    let remaining = (remaining + stock_in).checked_sub(stock_out).context("overdrawn unsold stock")?;
    let mut next = opening;
    next[1] = remaining.into();
    next[3] = next[3].checked_sub(debit.into()).context("unfunded liquidity debit")? + u128::from(payout);
    next[9] = next[9].checked_sub(rebate.into()).context("unfunded liquidity rebate")? + u128::from(charge);
    let mut next_book = book.to_vec();
    for (offset, value) in [(0, inventory), (40, remaining), (64, word(book, 64)?.checked_add(1).context("revision overflow")?)] {
        next_book[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    Ok((next_book, next, [inventory, remaining, stock_in, stock_out, debit, payout, charge, rebate, 0, 0]))
}

pub(super) fn require_rejection(case: &Value, name: &str, codes: &[&Value], error: u64) -> Result<()> {
    let reason = case["observation"]["reason"].as_str().context("missing inventory rejection reason")?.to_ascii_lowercase();
    ensure!(
        case["status"] == "node-dry-run-rejected"
            && case["submitted"] == false
            && case["observation"]["matched_expected"] == true
            && case["observation"]["expected"]["error_code"] == error
            && case["expected_verifier_code_hashes"] == json!(codes)
            && codes
                .iter()
                .any(|code| code.as_str().and_then(|hash| hash.strip_prefix("0x")).is_some_and(|hash| reason.contains(hash))),
        "{name}: incorrect permitted-return rejection"
    );
    Ok(())
}

pub(super) fn check_live_quote(
    case: &Value,
    raw: &packed::RawTransaction,
    controller: &packed::Script,
    order: [u64; 7],
    quote: [u64; 10],
    codes: &Value,
    delivery: &str,
) -> Result<()> {
    let record = &case["inventory_live_quote"];
    // Earlier run archives predate the live quote record.
    if record.is_null() {
        return Ok(());
    }
    let [mode, _, _, charge, rebate, after_charge, after_rebate] = order;
    ensure!(matches!(mode, 1 | 2 | 10 | 11), "live inventory quote is not a swap");
    let side = usize::from(matches!(mode, 2 | 11));
    for (field, slot) in [
        ("book", 0),
        ("configuration", 11),
        ("authority", 12),
        ("sold_extension_vault", 9 + side),
        ("bought_extension_vault", 10 - side),
    ] {
        let point = raw.inputs().get(slot).context("missing signed inventory quote input")?.previous_output();
        ensure!(hex_field(record, field)? == point.as_slice(), "live quote {field} differs from the signed input");
    }
    let callback = match delivery {
        "direct" => &Value::Null,
        "child" => &codes["inventory-child-result"],
        "receipt" => &codes["inventory-receipt-type"],
        _ => anyhow::bail!("unknown inventory delivery"),
    };
    ensure!(
        record["controller"] == hex0x(controller.code_hash().as_slice())
            && &record["callback"] == callback
            && (delivery == "direct" || hex_field(record, "callback")?.len() == 32)
            && record["before"] == json!([charge, rebate])
            && record["after"] == json!([after_charge, after_rebate])
            && record["gross_debit"] == quote[5]
            && record["wallet_output"] == quote[4],
        "live quote differs from the signed terms or independently calculated amounts"
    );
    let reference = &record["reference"];
    let committed = case["commitment"]["block_number"]
        .as_str()
        .and_then(|height| height.strip_prefix("0x"))
        .and_then(|height| u64::from_str_radix(height, 16).ok())
        .context("missing inventory commitment height")?;
    ensure!(
        reference["confirmed"] == true
            && hex_field(reference, "genesis")?.len() == 32
            && hex_field(reference, "block_hash")?.len() == 32
            && reference["block_number"].as_u64().is_some_and(|height| height < committed),
        "live inventory quote lacks a reference before commitment"
    );
    Ok(())
}

pub(super) fn reconcile(
    case: &Value,
    delivery: &str,
    previous: &BTreeMap<Vec<u8>, packed::RawTransaction>,
    codes: &Value,
) -> Result<Posting> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, case)?;
    ensure!(inputs.len() == 14, "wrong return-order input extent");
    let count = if delivery == "receipt" { 15 } else { 14 };
    ensure!(raw.outputs().len() == count, "wrong receipt extent for {delivery}");
    let outputs = (0..count).map(|index| output(&raw, index)).collect::<Result<Vec<_>>>()?;
    let (state, prior) = &inputs[0];
    let (successor, book) = &outputs[0];
    ensure!(
        prior.len() == 72 && book.len() == 72 && state == successor && inputs[11] == outputs[11],
        "inventory state or grant identity changed"
    );
    let point = raw.inputs().get(0).context("missing signed inventory predecessor")?.previous_output();
    let origin = previous.get(point.tx_hash().as_slice()).context("missing committed inventory predecessor")?;
    for index in [0, 1, 2, 5, 6, 7, 8, 9, 10, 11] {
        let spent = raw.inputs().get(index).context("missing inventory role")?.previous_output();
        let slot = u32::from(point.index()) as usize + index;
        ensure!(
            spent == packed::OutPoint::new(origin.calc_tx_hash(), slot as u32) && inputs[index] == output(origin, slot)?,
            "inventory role {index} differs from its committed predecessor"
        );
    }
    let signed_entry =
        |slot| witness(&tx, slot)?.input_type().to_opt().context("missing signed return entry").map(|bytes| bytes.raw_data());
    let entry = signed_entry(0)?;
    ensure!(
        entry.len() == 96 && &entry[..8] == b"CSARGv1\0" && entry == signed_entry(3)? && entry == signed_entry(12)?,
        "controller, trader and authority did not sign the same return entry"
    );
    let mut order = [0; 7];
    for (index, item) in order.iter_mut().enumerate() {
        *item = word(&entry, 8 + index * 8)?;
    }
    ensure!(order.iter().all(|amount| *amount <= 1_000_000_000_000), "signed return order exceeds its domain");
    for slot in [3, 12] {
        ensure!(
            witness(&tx, slot)?.lock().to_opt().is_some_and(|signature| signature.raw_data().len() == 65),
            "missing trader or extension authority signature"
        );
    }
    let grants = &inputs[11].1;
    ensure!(grants.len() == 120, "wrong inventory grant extent");
    let mask = word(grants, 96)?;
    let first = match order[0] {
        20 => 1 << 12,
        21 => 1 << 13,
        _ => 1 << 10,
    };
    for (charge, rebate, permission) in [(order[3], order[4], first), (order[5], order[6], 1 << 11)] {
        ensure!(
            (charge == 0 || rebate == 0)
                && charge <= word(grants, 104)?
                && rebate <= word(grants, 112)?
                && ((charge == 0 && rebate == 0) || (mask & permission != 0)),
            "signed return exceeds its configured grant"
        );
    }
    let (opening, closing) = balances(&inputs, &outputs)?;
    let (expected_book, expected_balances, quote) =
        if order[0] < 20 { reconcile_swap(prior, opening, order)? } else { reconcile_adjustment(prior, opening, order)? };
    let controller = state.type_().to_opt().context("missing inventory pool Type")?;
    check_live_quote(case, &raw, &controller, order, quote, codes, delivery)?;
    for side in 0..2 {
        let total = |balances: [u128; 10]| balances.into_iter().skip(side).step_by(2).sum::<u128>();
        ensure!(total(opening) == total(closing), "staged return was not balanced by the wallet or extension vault");
    }
    let quote_bytes = std::iter::once(1).chain(quote.into_iter().flat_map(u64::to_le_bytes)).collect::<Vec<_>>();
    if delivery == "receipt" {
        let pool = state.type_().to_opt().context("missing inventory pool Type")?.calc_script_hash();
        let operation = ckb_blake2b256(
            &[
                &[2],
                pool.as_slice(),
                point.as_slice(),
                ckb_blake2b256(prior)?.as_slice(),
                ckb_blake2b256(book)?.as_slice(),
                ckb_blake2b256(&entry)?.as_slice(),
            ]
            .concat(),
        )?;
        let (output, data) = &outputs[14];
        let receipt = output.type_().to_opt().context("missing inventory receipt Type")?;
        ensure!(
            receipt.args().raw_data().as_ref() == pool.as_slice()
                && data.len() == 113
                && data[..32] == operation
                && data[32..] == quote_bytes,
            "inventory receipt differs from the exact versioned operation and result"
        );
    }
    ensure!(
        *book == expected_book
            && closing == expected_balances
            && entry[64..96] == ckb_blake2b256(&quote_bytes)?
            && case["inventory_settlement"]["quote"] == json!(quote)
            && case["inventory_settlement"]["asset_balances_in_slot_order"] == json!(closing),
        "signed inventory ledger differs from the independent result"
    );
    let capacity = |cells: &[Cell]| cells.iter().map(|(cell, _)| u128::from(u64::from(cell.capacity()))).sum::<u128>();
    ensure!(capacity(&inputs).checked_sub(capacity(&outputs)) == Some(SIGNED_FEE), "incorrect signed inventory network fee");
    Ok(Posting { book: expected_book, balances: closing, quote })
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
    let mut cases = BTreeMap::new();
    let mut architect_results = BTreeMap::new();
    let mut previous = BTreeMap::new();
    let mut replay = Vec::new();
    let source = "finance_node/inventory_recipe.rs";
    let has_recipe = [developer, architect].iter().any(|run| run["application_compiled_source_hashes"][source].is_string());
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("missing inventory return case")?;
        ensure!(execution_observation(dev.clone()) == execution_observation(arc.clone()), "{name}: signed node evidence differs");
        if name.contains("-reject-") || name.starts_with("inventory-returns-") {
            ensure!(cases.insert(name, dev).is_none(), "{name}: duplicate inventory result case");
            architect_results.insert(name, arc);
        }
        if compare_bundle(dev, arc, name)? {
            replay.push(dev);
            let raw = signed(dev)?.raw();
            previous.insert(raw.calc_tx_hash().as_slice().to_vec(), raw);
        }
    }
    let mut expected = None;
    let mut metrics = serde_json::Map::new();
    for delivery in DELIVERIES {
        let prefix = format!("inventory-returns-{delivery}");
        let mut postings = Vec::new();
        let mut observations = serde_json::Map::new();
        for operation in CASES {
            let name = format!("{prefix}-{operation}");
            let case = *cases.get(name.as_str()).context("missing inventory return settlement")?;
            ensure!(case["status"] == "node-committed" && replay.contains(&case), "{name}: missing paired committed result");
            if has_recipe {
                let receipt = delivery == "receipt";
                super::claim_swap_batch::compare_recipe(case, architect_results[name.as_str()], &name, 1 + usize::from(receipt), 0)?;
                let actions = &case["recipe"]["definition"]["actions"];
                let effect = if matches!(operation, "after-add" | "after-remove") { operation } else { "after-swap" };
                let adjustment = json!({"action":effect,"port":"adjustment"});
                ensure!(
                    actions[effect]["requires"] == json!([{"action":"inventory","port":"book"}])
                        && actions["settlement"]["requires"][0] == adjustment
                        && if receipt {
                            actions["quote-receipt"]["requires"] == json!([adjustment])
                                && actions["settlement"]["requires"][1] == json!({"action":"quote-receipt","port":"quote"})
                        } else {
                            actions["quote-receipt"].is_null()
                        },
                    "{name}: Recipe does not connect the booked successor and its adjustment"
                );
                let before = if effect == "after-swap" { json!([{"action":"before-swap","port":"adjustment"}]) } else { json!([]) };
                ensure!(actions["inventory"]["requires"] == before, "{name}: unexpected before-swap Recipe dependency");
            }
            postings.push(reconcile(case, delivery, &previous, &developer["protocol_elf_hashes"]).with_context(|| name.clone())?);
            let admission = &case["node_admission"];
            let cycles = &admission["tx_pool"]["cycles"];
            ensure!(
                cycles == &admission["estimate_cycles"]["cycles"] && admission["tx_pool"]["fee"] == "0x5f5e100",
                "{name}: invalid node measurement"
            );
            let cycles = cycles.as_str().and_then(|value| value.strip_prefix("0x")).context("missing inventory cycles")?;
            observations.insert(operation.into(), json!({"cycles":u64::from_str_radix(cycles, 16)?,"signed_bytes":case["transaction_bytes"],"witness_bytes":case["witness_bytes"]}));
        }
        let controller = &developer["protocol_elf_hashes"][format!("inventory-controller-{delivery}")];
        for suffix in [
            "ambiguous-after-swap",
            "omitted-after-charge",
            "swap-return-in-liquidity",
            "ungranted-before-swap",
            "ungranted-after-swap",
            "ungranted-after-add",
            "ungranted-after-remove",
        ] {
            let name = format!("{prefix}-reject-{suffix}");
            let rejection = cases.get(name.as_str()).context("missing signed return rejection")?;
            let mut codes = vec![controller];
            if delivery == "receipt" {
                match suffix {
                    "ambiguous-after-swap" => codes.push(&developer["protocol_elf_hashes"]["inventory-receipt-type"]),
                    "swap-return-in-liquidity" => codes.push(&developer["protocol_elf_hashes"]["inventory-adjustment-receipt"]),
                    _ => (),
                }
            }
            require_rejection(rejection, &name, &codes, 5)?;
        }
        let unpaired = format!("inventory-controller-{delivery}-reject-return-without-callback");
        let rejection = cases.get(unpaired.as_str()).context("missing result permission without its callback rejection")?;
        require_rejection(rejection, &unpaired, &[controller], 5)?;
        if let Some(reference) = &expected {
            ensure!(&postings == reference, "{delivery}: signed return postings differ from direct settlement");
        } else {
            expected = Some(postings);
        }
        metrics.insert(delivery.into(), Value::Object(observations));
    }
    qualify_pair(developer_dir, architect_dir, developer, architect, &replay, cellc, DeveloperReplay::Shared)?;
    println!("{}", Value::Object(metrics));
    Ok(())
}
