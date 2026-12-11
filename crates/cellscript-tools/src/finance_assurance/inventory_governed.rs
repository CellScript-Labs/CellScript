//! Compare signed inventory governance, policy epochs and economic postings.

use super::{
    delegated_settlement::word,
    inventory_returns::{observed_inputs, reconcile, require_rejection},
    ordered_settlement::{output, signed, witness},
    *,
};
use cellscript::runtime_errors::CellScriptRuntimeError;
use ckb_types::prelude::*;
use serde_json::json;

const CEILING: u64 = 14568;
const REVOKED: u64 = CEILING & !(2048 | 4096);
const OPERATIONS: [&str; 6] =
    ["revoke", "zero-return-swap", "preserved-post-remove", "restore", "restored-rebate", "restored-post-add"];

fn check_update(
    case: &Value,
    governor: &packed::Script,
    chain: &BTreeMap<Vec<u8>, packed::RawTransaction>,
    expected: [u64; 3],
) -> Result<()> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, case)?;
    ensure!(inputs.len() == 13 && raw.outputs().len() == 13, "wrong permission update layout");
    let after = (0..13).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    let predecessor = raw.inputs().get(0).context("missing permission book")?.previous_output();
    let origin = chain.get(predecessor.tx_hash().as_slice()).context("missing committed permission book")?;
    let offset = u32::from(predecessor.index()) as usize;
    for slot in [0, 1, 2, 5, 6, 7, 8, 9, 10, 11] {
        let spent = raw.inputs().get(slot).context("missing signed permission predecessor")?.previous_output();
        ensure!(
            spent == packed::OutPoint::new(origin.calc_tx_hash(), u32::try_from(offset + slot)?)
                && inputs[slot] == output(origin, offset + slot)?,
            "permission update spends a Cell outside the committed custody cohort"
        );
    }
    for slot in 0..12 {
        ensure!(inputs[slot].0 == after[slot].0, "permission update changed a Cell envelope");
        if slot != 0 && slot != 11 {
            ensure!(inputs[slot].1 == after[slot].1, "permission update changed asset data");
        }
    }
    let [old, next, revision] = expected;
    let book = &inputs[0].1;
    let config = &inputs[11].1;
    let book_after = &after[0].1;
    let config_after = &after[11].1;
    let entry = witness(&tx, 0)?.input_type().to_opt().context("missing permission update witness")?.raw_data();
    ensure!(
        entry.len() == 96
            && &entry[..8] == b"CSARGv1\0"
            && [word(&entry, 8)?, word(&entry, 16)?, word(&entry, 24)?] == [30, next, revision]
            && entry[32..].iter().all(|byte| *byte == 0),
        "invalid signed permission request"
    );
    ensure!(
        book.len() == 72
            && book_after.len() == 72
            && book[..64] == book_after[..64]
            && word(book, 64)? == revision
            && word(book_after, 64)? == revision + 1
            && config.len() == 120
            && config_after.len() == 120
            && config[..96] == config_after[..96]
            && config[104..] == config_after[104..]
            && word(config, 96)? == old
            && word(config_after, 96)? == next
            && (next & !CEILING == 0)
            && (old != next),
        "permission update differs from its requested revision and grant change"
    );
    ensure!(
        inputs[12].0.lock() == *governor
            && after[12].0.lock() == *governor
            && inputs[12].0.type_().is_none()
            && after[12].0.type_().is_none()
            && inputs[12].1.is_empty()
            && after[12].1.is_empty()
            && u64::from(inputs[12].0.capacity()).checked_sub(u64::from(after[12].0.capacity())) == Some(100_000_000)
            && governor.calc_script_hash().as_slice() != &config[64..96],
        "permission update used the wrong governor, fee or extension authority"
    );
    let reported = &case["inventory_permission_update"];
    ensure!(
        reported["governor"] == hex0x(governor.calc_script_hash().as_slice())
            && reported["ceiling"] == CEILING
            && reported["before"] == old
            && reported["after"] == next
            && reported["prior_revision"] == revision
            && reported["next_revision"] == revision + 1
            && reported["configuration"] == hex0x(packed::OutPoint::new(raw.calc_tx_hash(), 11).as_slice()),
        "reported permission transition differs from the signed bytes"
    );
    Ok(())
}

fn check_prior_quote(case: &Value, network: &[u8; 32]) -> Result<()> {
    let quote = &case["inventory_permission_update"]["prior_quote"];
    let original = &quote["reference"];
    let observed = &quote["observed_tip"];
    check_quote_reference(case, original, network)?;
    let committed = case["commitment"]["block_number"]
        .as_str()
        .and_then(|height| height.strip_prefix("0x"))
        .context("missing revocation height")?;
    let committed = u64::from_str_radix(committed, 16)?;
    ensure!(
        quote["book"] == case["inputs"][0]["out_point"]
            && quote["configuration"] == case["inputs"][11]["out_point"]
            && hex_field(observed, "block_hash")?.len() == 32
            && observed["block_hash"] != original["block_hash"]
            && observed["block_number"].as_u64().is_some_and(|height| height >= committed),
        "pre-revocation quote is not tied to the consumed configuration and observed tip change"
    );
    Ok(())
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
    let mut cases = BTreeMap::new();
    let mut previous = BTreeMap::new();
    let mut governors = BTreeMap::new();
    let mut replay = Vec::new();
    let network = hex_field(developer, "genesis_header_hash")?.try_into().ok().context("missing governed inventory genesis")?;
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("missing governed inventory case")?;
        ensure!(execution_observation(dev.clone()) == execution_observation(arc.clone()), "{name}: signed node evidence differs");
        if name.starts_with("inventory-governed-") {
            ensure!(cases.insert(name, dev).is_none(), "{name}: duplicate governed inventory case");
            if name.ends_with("-revoke") {
                for case in [dev, arc] {
                    check_prior_quote(case, &network)?;
                }
            } else if dev["inventory_live_quote"].is_object() {
                for case in [dev, arc] {
                    check_quote_reference(case, &case["inventory_live_quote"]["reference"], &network)?;
                }
            }
        }
        if compare_bundle(dev, arc, name)? {
            ensure!(dev["status"] == "node-committed", "{name}: missing committed bundle");
            replay.push(dev);
            let raw = signed(dev)?.raw();
            if name == "inventory-funded-genesis" {
                let inputs = observed_inputs(&raw, dev)?;
                let (book, _) = output(&raw, 0)?;
                let controller = book.type_().to_opt().context("missing governed controller")?;
                ensure!(word(&output(&raw, 11)?.1, 96)? == CEILING, "wrong starting permission mask");
                ensure!(
                    governors.insert(hex0x(controller.code_hash().as_slice()), inputs[0].0.lock()).is_none(),
                    "duplicate governed deployment"
                );
            }
            previous.insert(raw.calc_tx_hash().as_slice().to_vec(), raw);
        }
    }

    let codes = &developer["protocol_elf_hashes"];
    let mut architectures = BTreeMap::new();
    let mut metrics = BTreeMap::new();
    for delivery in ["child", "receipt"] {
        let get = |label: &str| {
            cases
                .get(format!("inventory-governed-{delivery}-{label}").as_str())
                .copied()
                .with_context(|| format!("missing {delivery} {label}"))
        };
        let controller = &codes[format!("inventory-controller-{delivery}")];
        let governor = governors.get(controller.as_str().context("missing governed code hash")?).context("missing signed governor")?;
        let mut prior = None;
        let mut postings = Vec::new();
        let mut observations = BTreeMap::new();
        for name in OPERATIONS {
            let case = get(name)?;
            ensure!(replay.contains(&case), "missing signed governed inventory admission");
            let raw = signed(case)?.raw();
            if let Some(prior) = prior {
                ensure!(
                    raw.inputs().get(0).context("missing governed operation input")?.previous_output() == prior,
                    "governed operation did not consume the previous book"
                );
            }
            prior = Some(packed::OutPoint::new(raw.calc_tx_hash(), 0));
            match name {
                "revoke" => check_update(case, governor, &previous, [CEILING, REVOKED, 0])?,
                "restore" => check_update(case, governor, &previous, [REVOKED, CEILING, 3])?,
                _ => postings.push(reconcile(case, delivery, &previous, codes).with_context(|| format!("{delivery} {name}"))?),
            }
            let node = &case["node_admission"];
            let cycles = &node["tx_pool"]["cycles"];
            ensure!(
                cycles == &node["estimate_cycles"]["cycles"] && node["tx_pool"]["fee"] == "0x5f5e100",
                "invalid governed node measurement"
            );
            let cycles = cycles.as_str().and_then(|value| value.strip_prefix("0x")).context("missing governed cycles")?;
            let cycles = u64::from_str_radix(cycles, 16)?;
            observations
                .insert(name, json!({"cycles":cycles,"signed_bytes":case["transaction_bytes"],"witness_bytes":case["witness_bytes"]}));
        }
        for (name, error) in [
            ("authority-is-not-governor", CellScriptRuntimeError::ScriptRoleMismatch),
            ("above-ceiling", CellScriptRuntimeError::AssertionFailed),
            ("move-assets", CellScriptRuntimeError::AssertionFailed),
            ("revoked-rebate", CellScriptRuntimeError::AssertionFailed),
            ("revoked-post-add-charge", CellScriptRuntimeError::AssertionFailed),
            ("old-revision", CellScriptRuntimeError::AssertionFailed),
        ] {
            let label = format!("reject-{name}");
            require_rejection(get(&label)?, name, &[controller], error.code())?;
        }
        architectures.insert(delivery, postings);
        metrics.insert(delivery, observations);
    }
    ensure!(architectures["child"] == architectures["receipt"], "callback delivery changed the governed asset postings");
    qualify_pair(developer_dir, architect_dir, developer, architect, &replay, cellc, DeveloperReplay::Shared)?;
    println!("{}", json!(metrics));
    Ok(())
}
