//! Independent reconciliation of inventory share issuance, transfer and redemption.

use super::{
    delegated_settlement::word,
    inventory_returns::{balances, check_live_quote, observed_inputs, reconcile_adjustment, reconcile_swap, require_rejection},
    ordered_settlement::{output, signed, witness, Cell},
    *,
};
use ckb_types::{packed, prelude::*};
use serde_json::json;

type History = BTreeMap<Vec<u8>, packed::RawTransaction>;

#[derive(PartialEq, Eq)]
struct Posting {
    book: Vec<u8>,
    assets: [u128; 10],
    shares: u64,
    supply: u64,
}

fn share_amount(cell: &Cell, pool: &packed::Script, code: &Value) -> Result<u64> {
    let script = cell.0.type_().to_opt().context("missing inventory share Type")?;
    let identity = pool.calc_script_hash();
    let controller = pool.code_hash();
    let scope = ckb_blake2b256(&[identity.as_slice(), controller.as_slice()].concat())?;
    ensure!(
        cell.1.len() == 80
            && cell.1[16..48] == *identity.as_slice()
            && cell.1[48..80] == *controller.as_slice()
            && script.hash_type().as_slice() == [4]
            && script.args().raw_data().as_ref() == scope
            && code == &hex0x(script.code_hash().as_slice()),
        "share is outside the selected pool deployment"
    );
    ensure!(word(&cell.1, 8)? == 0, "share amount exceeds u64");
    word(&cell.1, 0)
}

fn current_input(raw: &packed::RawTransaction, inputs: &[Cell], slot: usize, history: &History) -> Result<packed::OutPoint> {
    let point = raw.inputs().get(slot).context("missing signed input")?.previous_output();
    let origin = history.get(point.tx_hash().as_slice()).context("missing committed input transaction")?;
    ensure!(inputs[slot] == output(origin, u32::from(point.index()) as usize)?, "resolved input differs from its committed Cell");
    Ok(point)
}

fn had_signature(tx: &packed::Transaction, slot: usize) -> Result<()> {
    ensure!(
        witness(tx, slot)?.lock().to_opt().is_some_and(|signature| signature.raw_data().len() == 65),
        "missing provider or extension authority signature"
    );
    Ok(())
}

fn genesis(raw: &packed::RawTransaction, pool: &packed::Script, codes: &Value) -> Result<()> {
    let (founder, minimum) = (output(raw, 13)?, output(raw, 14)?);
    let config = output(raw, 11)?.1;
    let supply = word(&config, 120)?;
    ensure!(
        config.len() == 128
            && Some(supply) == word(&output(raw, 0)?.1, 40)?.checked_mul(1000)
            && Some(share_amount(&founder, pool, &codes["inventory-share"])?) == supply.checked_sub(1000)
            && share_amount(&minimum, pool, &codes["inventory-share"])? == 1000
            && founder.0.lock() == output(raw, 3)?.0.lock()
            && codes["inventory-minimum"] == hex0x(minimum.0.lock().code_hash().as_slice())
            && minimum.0.lock().hash_type().as_slice() == [4]
            && minimum.0.lock().args().raw_data().is_empty(),
        "wrong founder or irrevocable minimum supply"
    );
    Ok(())
}

fn proportional(opening: [u128; 10], supply: u64, shares: u64, mint: bool) -> Result<[u128; 3]> {
    ensure!(supply >= 1000 && shares > 0 && shares <= 1_000_000_000_000, "invalid signed share supply");
    Ok([opening[1], opening[4], opening[5]].map(|balance| {
        let scale = balance * u128::from(shares);
        if mint {
            scale.div_ceil(u128::from(supply))
        } else {
            scale / u128::from(supply)
        }
    }))
}

fn reconcile(case: &Value, delivery: &str, history: &History, codes: &Value) -> Result<Posting> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let entry_bytes = |slot| witness(&tx, slot)?.input_type().to_opt().context("missing version 3 entry").map(|data| data.raw_data());
    let entry = entry_bytes(0)?;
    ensure!(
        entry.len() == 112 && entry.starts_with(b"CSARGv1\0") && entry == entry_bytes(3)? && entry == entry_bytes(12)?,
        "controller, provider and extension authority signed different orders"
    );
    had_signature(&tx, 3)?;
    had_signature(&tx, 12)?;
    let mut order = [0; 7];
    for (index, term) in order.iter_mut().enumerate() {
        *term = word(&entry, 8 + index * 8)?;
    }
    ensure!(order.iter().all(|amount| *amount <= 1_000_000_000_000), "signed order exceeds its domain");
    let [mode, stock, b_limit, charge, rebate, after_charge, after_rebate] = order;
    let shares = word(&entry, 64)?;
    let a_limit = u128::from(word(&entry, 72)?);
    let adjusts = matches!(mode, 20 | 21);
    let mint = mode == 20;
    let count = 14 + usize::from(adjusts) + usize::from(delivery == "receipt");
    let inputs = observed_inputs(&raw, case)?;
    ensure!(inputs.len() == 14 + usize::from(mode == 21) && raw.outputs().len() == count, "unexpected share settlement extent");
    let outputs = (0..count).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    let point = current_input(&raw, &inputs, 0, history)?;
    let origin = history.get(point.tx_hash().as_slice()).context("missing inventory predecessor")?;
    ensure!(u32::from(point.index()) == 0 && inputs[0].0 == outputs[0].0, "version 3 pool identity changed");
    let pool = inputs[0].0.type_().to_opt().context("missing inventory pool Type")?;
    for slot in [1, 2, 5, 6, 7, 8, 9, 10, 11] {
        ensure!(
            raw.inputs().get(slot).context("missing inventory role")?.previous_output()
                == packed::OutPoint::new(origin.calc_tx_hash(), slot as u32)
                && inputs[slot] == output(origin, slot)?,
            "pool account {slot} differs from its committed predecessor"
        );
    }
    if word(&inputs[0].1, 64)? == 0 {
        genesis(origin, &pool, codes)?;
    }
    let (before, after) = (&inputs[11], &outputs[11]);
    ensure!(
        before.1.len() == 128 && after.1.len() == 128 && before.0 == after.0 && before.1[..120] == after.1[..120],
        "configuration identity changed"
    );
    let (supply, next_supply) = (word(&before.1, 120)?, word(&after.1, 120)?);
    let grant = match mode {
        20 => 1 << 12,
        21 => 1 << 13,
        _ => 1 << 10,
    };
    for (charge, rebate, grant) in [(charge, rebate, grant), (after_charge, after_rebate, 1 << 11)] {
        ensure!(
            (charge == 0 || rebate == 0)
                && charge <= word(&before.1, 104)?
                && rebate <= word(&before.1, 112)?
                && ((charge == 0 && rebate == 0) || word(&before.1, 96)? & grant != 0),
            "signed extension result exceeds its grant"
        );
    }
    let (opening, closing) = balances(&inputs, &outputs)?;
    let (book, mut assets, quote) = if adjusts {
        reconcile_adjustment(&inputs[0].1, opening, order)?
    } else {
        ensure!(shares == 0 && a_limit == 0 && supply == next_supply, "swap changed share supply");
        reconcile_swap(&inputs[0].1, opening, order)?
    };
    check_live_quote(case, &raw, &pool, order, quote, codes, delivery)?;
    if adjusts {
        let [quoted_stock, fee_a, fee_b] = proportional(opening, supply, shares, mint)?;
        let provider = inputs[3].0.lock();
        ensure!(
            u128::from(stock) == quoted_stock
                && provider == outputs[14].0.lock()
                && opening[0] == closing[0]
                && opening[6..8] == closing[6..8],
            "share settlement moved sold-unit backing or the protocol fee vaults"
        );
        if mint {
            ensure!(
                supply.checked_add(shares) == Some(next_supply)
                    && fee_a <= a_limit
                    && u128::from(quote[4]) + fee_b <= u128::from(b_limit)
                    && share_amount(&outputs[14], &pool, &codes["inventory-share"])? == shares,
                "share mint exceeded the signed limits or issued the wrong quantity"
            );
            assets[2] = assets[2].checked_sub(fee_a).context("missing A fee contribution")?;
            assets[3] = assets[3].checked_sub(fee_b).context("missing B fee contribution")?;
            assets[4] += fee_a;
            assets[5] += fee_b;
        } else {
            let share = &inputs[14];
            let _ = current_input(&raw, &inputs, 14, history)?;
            ensure!(
                supply.checked_sub(shares) == Some(next_supply)
                    && next_supply >= 1000
                    && fee_a >= a_limit
                    && u128::from(quote[5]) + fee_b >= u128::from(b_limit)
                    && share_amount(share, &pool, &codes["inventory-share"])? == shares
                    && share.0.lock() == provider
                    && outputs[14].0.capacity() == share.0.capacity()
                    && outputs[14].0.type_().is_none()
                    && outputs[14].1.is_empty(),
                "share burn exceeded the signed limits or failed to return capacity"
            );
            assets[2] += fee_a;
            assets[3] += fee_b;
            assets[4] = assets[4].checked_sub(fee_a).context("missing A fee backing")?;
            assets[5] = assets[5].checked_sub(fee_b).context("missing B fee backing")?;
        }
    }
    let quote_bytes = std::iter::once(1).chain(quote.into_iter().flat_map(u64::to_le_bytes)).collect::<Vec<_>>();
    ensure!(
        outputs[0].1 == book
            && closing == assets
            && entry[80..112] == ckb_blake2b256(&quote_bytes)?
            && case["inventory_settlement"]["quote"] == json!(quote)
            && case["inventory_settlement"]["asset_balances_in_slot_order"] == json!(assets),
        "signed Cells differ from the independently calculated share ledger"
    );
    if delivery == "receipt" {
        let operation = ckb_blake2b256(
            &[
                &[3],
                pool.calc_script_hash().as_slice(),
                point.as_slice(),
                ckb_blake2b256(&inputs[0].1)?.as_slice(),
                ckb_blake2b256(&book)?.as_slice(),
                ckb_blake2b256(&entry)?.as_slice(),
            ]
            .concat(),
        )?;
        let (receipt, data) = &outputs[count - 1];
        let kind = receipt.type_().to_opt().context("missing share settlement receipt Type")?;
        let code = if adjusts { "inventory-adjustment-receipt" } else { "inventory-receipt-type" };
        ensure!(
            codes[code] == hex0x(kind.code_hash().as_slice())
                && kind.args().raw_data().as_ref() == pool.calc_script_hash().as_slice()
                && data.len() == 113
                && data[..32] == operation
                && data[32..] == quote_bytes,
            "receipt differs from the signed share settlement"
        );
    }
    Ok(Posting { book, assets, shares, supply: next_supply })
}

fn transfer(case: &Value, mint: &Value, redeem: &Value, history: &History, codes: &Value) -> Result<[u64; 3]> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let issue = signed(mint)?.raw();
    let redemption = signed(redeem)?.raw();
    let inputs = observed_inputs(&raw, case)?;
    ensure!(inputs.len() == 2 && raw.outputs().len() == 3, "incorrect independent share transfer shape");
    had_signature(&tx, 0)?;
    ensure!(
        current_input(&raw, &inputs, 0, history)? == packed::OutPoint::new(issue.calc_tx_hash(), 14)
            && redemption.inputs().get(14).context("missing redeemed transfer output")?.previous_output()
                == packed::OutPoint::new(raw.calc_tx_hash(), 0),
        "transfer or redemption did not consume the committed share"
    );
    let pool = output(&issue, 0)?.0.type_().to_opt().context("missing share issuer")?;
    let (left, right) = (output(&raw, 0)?, output(&raw, 1)?);
    let amounts = [&inputs[0], &left, &right].map(|cell| share_amount(cell, &pool, &codes["inventory-share"]));
    let [issued, retained, transferred] = amounts;
    let (issued, retained, transferred) = (issued?, retained?, transferred?);
    ensure!(
        retained.checked_add(transferred) == Some(issued) && left.0.lock() == inputs[0].0.lock() && right.0.lock() != left.0.lock(),
        "transfer did not conserve supply or reach the second holder"
    );
    Ok([issued, retained, transferred])
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
    let (mut cases, mut history, mut replay) = (BTreeMap::new(), History::new(), Vec::new());
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("missing inventory share case")?;
        ensure!(execution_observation(dev.clone()) == execution_observation(arc.clone()), "{name}: signed node evidence differs");
        if name.starts_with("inventory-shares-") {
            ensure!(cases.insert(name, dev).is_none(), "{name}: duplicate inventory share case");
        }
        if compare_bundle(dev, arc, name)? {
            let raw = signed(dev)?.raw();
            history.insert(raw.calc_tx_hash().as_slice().to_vec(), raw);
            replay.push(dev);
        }
    }
    ensure!(replay.len() == 18 && cases.len() == 27, "incomplete matched inventory share scenarios");
    let codes = &developer["protocol_elf_hashes"];
    let mut baseline = None;
    let mut metrics = serde_json::Map::new();
    for delivery in ["direct", "child", "receipt"] {
        let get = |suffix| {
            let name = format!("inventory-shares-{delivery}-{suffix}");
            cases.get(name.as_str()).copied().with_context(|| format!("missing {name}"))
        };
        let mut postings = Vec::new();
        let mut measurements = serde_json::Map::new();
        for operation in ["buy", "sell", "mint", "transfer", "redeem"] {
            let case = get(operation)?;
            ensure!(case["status"] == "node-committed" && replay.contains(&case), "missing admitted {delivery} {operation}");
            if operation != "transfer" {
                postings.push(reconcile(case, delivery, &history, codes).with_context(|| format!("{delivery} {operation}"))?);
            }
            let admission = &case["node_admission"];
            let cycles = &admission["tx_pool"]["cycles"];
            ensure!(cycles == &admission["estimate_cycles"]["cycles"], "unmatched inventory node cycle counts");
            let cycles = cycles.as_str().and_then(|value| value.strip_prefix("0x")).context("missing share settlement cycles")?;
            measurements.insert(operation.into(), json!({
                "cycles":u64::from_str_radix(cycles,16)?, "signed_bytes":case["transaction_bytes"], "witness_bytes":case["witness_bytes"],
            }));
        }
        let shares = transfer(get("transfer")?, get("mint")?, get("redeem")?, &history, codes)?;
        let controller = &codes[format!("inventory-controller-{delivery}")];
        let share_type = &codes["inventory-share"];
        for (suffix, hashes) in [
            ("reject-excess-mint", vec![controller, share_type]),
            ("reject-fee-dilution", vec![controller]),
            ("reject-transfer-inflation", vec![share_type]),
            ("reject-sold-backing-withdrawal", vec![controller]),
        ] {
            require_rejection(get(suffix)?, suffix, &hashes, 5)?;
        }
        if let Some(reference) = &baseline {
            ensure!(reference == &(postings, shares), "{delivery}: economic results differ from direct settlement");
        } else {
            baseline = Some((postings, shares));
        }
        metrics.insert(delivery.into(), Value::Object(measurements));
    }
    qualify_pair(developer_dir, architect_dir, developer, architect, &replay, cellc, DeveloperReplay::Shared)?;
    println!("{}", Value::Object(metrics));
    Ok(())
}
