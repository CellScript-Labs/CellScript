//! Recompute every wallet and reserve posting from the signed ordered batch.

use super::{
    delegated_settlement::{reserve_amount, value, word},
    *,
};
use ckb_types::{packed, prelude::*};
use serde_json::json;

const SETTLE: &str = "ordered-batch-settle-four-owners";
const ONE: &str = "ordered-batch-admits-one-operation";
const TWO: &str = "ordered-batch-admits-two-operations";
const UNKNOWN: &str = "ordered-batch-rejects-unknown-command";
const ZERO: &str = "ordered-batch-rejects-zero-operations";
const NINE: &str = "ordered-batch-rejects-nine-operations";
const REJECTIONS: &[&str] = &[
    "ordered-batch-rejects-future-credit",
    "ordered-batch-rejects-diverted-credit",
    "ordered-batch-rejects-invented-opening",
    "ordered-batch-rejects-excess-forfeiture",
];
pub(super) const SIGNING_CODE: &str = "0x709f3fda12f561cfacf92273c57a98fede188a3f1a59b1f888d113f9cce08649";
pub(super) const MAX_AMOUNT: u128 = 1_000_000_000_000;
const ROW_BYTES: usize = 96;
pub(super) const STEP_BYTES: usize = 1066;

pub(super) type Cell = (packed::CellOutput, Vec<u8>);

pub(super) fn signed(case: &Value) -> Result<packed::Transaction> {
    let transaction = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    ensure!(transaction.raw().calc_tx_hash().as_slice() == hex_field(case, "raw_transaction_hash")?, "wrong signed identity");
    Ok(transaction)
}

pub(super) fn output(raw: &packed::RawTransaction, slot: usize) -> Result<Cell> {
    Ok((
        raw.outputs().get(slot).context("missing signed output")?,
        raw.outputs_data().get(slot).context("missing signed output data")?.raw_data().to_vec(),
    ))
}

pub(super) fn witness(tx: &packed::Transaction, slot: usize) -> Result<packed::WitnessArgs> {
    Ok(packed::WitnessArgs::from_slice(&tx.witnesses().get(slot).context("missing owner or batch witness")?.raw_data())?)
}

fn verify_batch(report: &Value, case: &Value, pool: &Value, seed: &Value, count: usize) -> Result<()> {
    let settled = count == 8;
    let tx = signed(case)?;
    let raw = tx.raw();
    let pool = signed(pool)?.raw();
    let seed = signed(seed)?.raw();
    let records = case["inputs"].as_array().context("missing resolved ordered inputs")?;
    ensure!(
        raw.inputs().len() == 12 && records.len() == 12 && raw.outputs().len() == 13 && raw.outputs_data().len() == 13,
        "unexpected signed ordered layout"
    );
    let inputs = raw
        .inputs()
        .into_iter()
        .zip(records)
        .enumerate()
        .map(|(slot, (input, resolved))| -> Result<_> {
            let (prior, index) = if slot < 3 { (&pool, slot) } else { (&seed, slot - 3) };
            let point = packed::OutPoint::new(prior.calc_tx_hash(), index as u32);
            let cell = output(prior, index)?;
            ensure!(
                input.previous_output() == point
                    && point.as_slice() == hex_field(resolved, "out_point")?
                    && cell.0.as_slice() == hex_field(resolved, "output")?
                    && cell.1 == hex_field(resolved, "data")?,
                "ordered batch input record {slot} differs from signed history"
            );
            Ok(cell)
        })
        .collect::<Result<Vec<_>>>()?;
    let receipt = output(&raw, 3)?;
    let pool_type = inputs[0].0.type_().to_opt().context("missing pool Type")?.calc_script_hash();
    let predecessor = raw.inputs().get(0).context("missing signed pool predecessor")?.previous_output();
    let origin = ckb_blake2b256(&[pool_type.as_slice(), predecessor.as_slice()].concat())?;
    let receipt_type = receipt.0.type_().to_opt().context("missing receipt Type")?;
    ensure!(
        receipt.1.len() == 104
            && receipt.1[..32] == *pool_type.as_slice()
            && receipt.1[32..64] == *receipt.0.lock().calc_script_hash().as_slice()
            && receipt_type.args().raw_data().as_ref() == origin
            && receipt_type.hash_type().as_slice() == [4]
            && hex0x(receipt_type.code_hash().as_slice()) == report["protocol_elf_hashes"]["concentrated-swap"]
            && word(&receipt.1, 64)? == 72
            && word(&receipt.1, 72)? == 4
            && word(&receipt.1, 80)? == count as u64
            && reserve_amount(&receipt.1[88..])? == 0,
        "ordered receipt changed its pool, owner, entry or bounds"
    );
    let tape = witness(&tx, 13)?.output_type().to_opt().context("missing ordered tape")?.raw_data();
    let table = 8 + 4 * 32;
    let end = table + count * ROW_BYTES;
    ensure!(
        tape.len() >= end
            && (tape.len() - end).is_multiple_of(STEP_BYTES)
            && (tape.len() - end) / STEP_BYTES <= 16
            && tape.get(..8) == Some(b"CSBATCH1"),
        "malformed ordered tape"
    );
    let assets = [
        inputs[1].0.type_().to_opt().context("missing A reserve Type")?,
        inputs[2].0.type_().to_opt().context("missing B reserve Type")?,
    ];
    let mut opening = [[0; 2]; 4];
    let mut actual = [[0; 2]; 4];
    let mut owners = BTreeSet::new();
    for owner in 0..4 {
        let slot = 3 + 2 * owner;
        let lock = inputs[slot].0.lock();
        ensure!(
            owners.insert(lock.as_slice().to_vec())
                && lock.hash_type().as_slice() == [4]
                && hex0x(lock.code_hash().as_slice()) == SIGNING_CODE
                && witness(&tx, slot)?.lock().to_opt().is_some_and(|bytes| bytes.raw_data().len() == 65),
            "missing distinct standard signature for owner {owner}"
        );
        for (asset, script) in assets.iter().enumerate() {
            let next = output(&raw, slot + 1 + asset)?;
            let (prior, bytes) = &inputs[slot + asset];
            ensure!(
                prior.lock() == lock && next.0.lock() == lock && prior.capacity() == next.0.capacity(),
                "wallet changed its owner or capacity"
            );
            opening[owner][asset] = value(prior, bytes, script)?;
            actual[owner][asset] = value(&next.0, &next.1, script)?;
            ensure!(
                opening[owner][asset] == reserve_amount(&tape[8 + owner * 32 + asset * 16..])?,
                "signed opening differs from the actual wallet Cell"
            );
        }
    }
    let refund = output(&raw, 12)?;
    ensure!(
        receipt.0.lock() == inputs[3].0.lock()
            && inputs[11].0.lock() == receipt.0.lock()
            && refund.0.lock() == receipt.0.lock()
            && inputs[11].0.type_().is_none()
            && refund.0.type_().is_none()
            && inputs[11].1.is_empty()
            && refund.1.is_empty(),
        "batch fee funding changed its signer"
    );

    let before = &inputs[0].1;
    let after = output(&raw, 0)?;
    ensure!(
        before.len() == 504
            && after.1.len() == 504
            && after.0 == inputs[0].0
            && before[..200] == after.1[..200]
            && before[336..432] == after.1[336..432]
            && word(before, 496)?.checked_add(1) == Some(word(&after.1, 496)?),
        "batch changed immutable pool fields, unrelated liabilities or the one successor revision"
    );
    let initial_reserves = [reserve_amount(&inputs[1].1)?, reserve_amount(&inputs[2].1)?];
    let mut reserves = initial_reserves;
    let mut surplus = [reserve_amount(&before[464..])?, reserve_amount(&before[480..])?];
    let mut balances = opening;
    let mut trades = Vec::new();
    let mut steps = 0;
    for bytes in tape[table..end].chunks_exact(ROW_BYTES) {
        let owner = usize::try_from(word(bytes, 8)?)?;
        let selector = usize::try_from(word(bytes, 16)?)?;
        let recipient = usize::try_from(word(bytes, 24)?)?;
        let amount = u128::from(word(bytes, 32)?);
        let limit = u128::from(word(bytes, 40)?);
        let kind = word(bytes, 0)?;
        ensure!(owner < 4 && amount <= MAX_AMOUNT && limit <= MAX_AMOUNT, "unknown owner or out-of-domain amount");
        if kind != 0 {
            ensure!(bytes[48..].iter().all(|byte| *byte == 0), "noncanonical non-swap terms");
        }
        match kind {
            0 => {
                ensure!(selector <= 3 && recipient == 0, "invalid swap selector");
                let count = usize::try_from(word(bytes, 72)?)?;
                ensure!((1..=8).contains(&count), "invalid curve span");
                steps += count;
                let [gross, payout] = [u128::from(word(bytes, 80)?), u128::from(word(bytes, 88)?)];
                ensure!(
                    gross > 0
                        && payout > 0
                        && if selector < 2 { gross <= amount && payout >= limit } else { gross <= limit && payout == amount },
                    "filled order exceeds its signed limits"
                );
                let sold = selector % 2;
                debit(&mut balances[owner][sold], gross)?;
                credit(&mut balances[owner][1 - sold], payout)?;
                credit(&mut reserves[sold], gross)?;
                debit(&mut reserves[1 - sold], payout)?;
                trades.push([gross, payout]);
            }
            1 => {
                ensure!(selector == 0 && recipient == 0 && (amount != 0 || limit != 0), "invalid donation");
                for (asset, quantity) in [amount, limit].into_iter().enumerate() {
                    debit(&mut balances[owner][asset], quantity)?;
                    credit(&mut reserves[asset], quantity)?;
                }
            }
            2 => {
                ensure!(selector < 2 && recipient < 4 && recipient != owner && amount > 0 && limit == 0, "invalid payment");
                debit(&mut balances[owner][selector], amount)?;
                credit(&mut balances[recipient][selector], amount)?;
            }
            3 => {
                ensure!(selector < 2 && recipient == 0 && amount > 0 && limit == 0, "invalid forfeiture");
                debit(&mut balances[owner][selector], amount)?;
                ensure!(balances[owner][selector] >= opening[owner][selector], "forfeiture exceeds positive credit");
                credit(&mut reserves[selector], amount)?;
                credit(&mut surplus[selector], amount)?;
            }
            _ => anyhow::bail!("unknown ordered operation"),
        }
    }
    let summary = &report["concentrated_pools"];
    ensure!(
        end + steps * STEP_BYTES == tape.len() && balances == actual && trades.len() == if settled { 3 } else { 1 },
        "signed ordered postings differ from actual final balances"
    );
    if settled {
        ensure!(
            summary["opening_wallets"] == json!(opening)
                && summary["closing_wallets"] == json!(balances)
                && summary["trades"] == json!(trades)
                && summary["surplus"] == json!(surplus),
            "ordered settlement summary differs from signed postings"
        );
    }
    for asset in 0..2 {
        let start = &inputs[asset + 1];
        let finish = output(&raw, asset + 1)?;
        ensure!(
            start.0 == finish.0
                && start.1.len() == 112
                && finish.1.len() == 112
                && start.1[16..] == finish.1[16..]
                && reserves[asset] == reserve_amount(&finish.1)?
                && initial_reserves[asset] + opening.iter().map(|wallet| wallet[asset]).sum::<u128>()
                    == reserves[asset] + balances.iter().map(|wallet| wallet[asset]).sum::<u128>()
                && reserve_amount(&after.1[464 + asset * 16..])? == surplus[asset],
            "physical reserve or asset conservation differs"
        );
    }
    let used_capacity = |cells: &[Cell]| cells.iter().map(|cell| u128::from(u64::from(cell.0.capacity()))).sum::<u128>();
    let outputs = (0..13).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    ensure!(used_capacity(&inputs).checked_sub(used_capacity(&outputs)) == Some(100_000_000), "incorrect network fee");
    Ok(())
}

pub(super) fn credit(balance: &mut u128, amount: u128) -> Result<()> {
    *balance = balance.checked_add(amount).filter(|value| *value <= MAX_AMOUNT).context("ordered credit exceeds amount domain")?;
    Ok(())
}

pub(super) fn debit(balance: &mut u128, amount: u128) -> Result<()> {
    *balance = balance.checked_sub(amount).context("a debit drew on unavailable earlier funds")?;
    Ok(())
}

fn check_command_boundary(cases: &BTreeMap<&str, &Value>, settled: &Value) -> Result<()> {
    let one = cases.get(ONE).context("missing single-operation preflight")?;
    let one = signed(one)?;
    let full = signed(settled)?;
    let tape = |tx: &packed::Transaction| -> Result<_> {
        Ok(witness(tx, 13)?.output_type().to_opt().context("missing command tape")?.raw_data())
    };
    let table = 8 + 4 * 32;
    if let Some(rejected) = cases.get(UNKNOWN) {
        let rejected = signed(rejected)?;
        let mut expected = tape(&full)?.to_vec();
        expected.get_mut(table..table + 8).context("missing first operation")?.copy_from_slice(&4u64.to_le_bytes());
        ensure!(
            rejected.raw().as_slice() == full.raw().as_slice() && tape(&rejected)?.as_ref() == expected,
            "unknown command case changed other postings"
        );
    }
    for (name, count, reference) in [(ZERO, 0, &one), (NINE, 9, &full)] {
        let tx = signed(cases.get(name).context("missing rejected command boundary")?)?;
        let raw = tx.raw();
        let good = reference.raw();
        let mut expected = output(&good, 3)?.1;
        expected[80..88].copy_from_slice(&u64::to_le_bytes(count));
        ensure!(
            raw.inputs().as_slice() == good.inputs().as_slice()
                && raw.outputs().as_slice() == good.outputs().as_slice()
                && raw.outputs_data().len() == good.outputs_data().len()
                && raw.outputs_data().into_iter().zip(good.outputs_data()).enumerate().all(|(i, (a, b))| {
                    if i == 3 {
                        a.raw_data().as_ref() == expected
                    } else {
                        a == b
                    }
                }),
            "command count rejection changed the valid transaction outside its receipt terms"
        );
        let rejected = tape(&tx)?;
        let accepted = tape(reference)?;
        if count == 0 {
            ensure!(accepted.get(..table) == Some(rejected.as_ref()), "empty command boundary has additional operations");
        } else {
            let start = table + ROW_BYTES;
            let mut twice = accepted.get(start..start + ROW_BYTES).context("missing original payment")?.to_vec();
            ensure!(word(&twice, 0)? == 2 && word(&twice, 32)? == 12, "missing twelve-unit payment to split");
            twice[32..40].copy_from_slice(&6u64.to_le_bytes());
            let expected = [&accepted[..start], &twice, &twice, &accepted[start + ROW_BYTES..]].concat();
            ensure!(rejected.as_ref() == expected, "nine-operation tape changes the original payment or curve proof");
        }
    }
    Ok(())
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
    let mut cases = BTreeMap::new();
    let mut replay = Vec::new();
    let uses_recipe = super::range_wallet_recipe::enabled(developer);
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("missing ordered case name")?;
        ensure!(execution_observation(dev.clone()) == execution_observation(arc.clone()), "{name}: signed node evidence differs");
        ensure!(cases.insert(name, dev).is_none(), "duplicate ordered case {name}");
        if compare_bundle(dev, arc, name)? {
            let status = if matches!(name, ONE | TWO) { "node-tx-pool-accepted" } else { "node-committed" };
            ensure!(dev["status"] == status, "{name}: missing node acceptance for the signed bundle");
            replay.push(dev);
        }
        if uses_recipe && name == ONE {
            super::range_wallet_recipe::check_order(dev, arc, &["swap"])?;
        } else if uses_recipe && name == TWO {
            super::range_wallet_recipe::check_order(dev, arc, &["swap", "pay"])?;
        } else if uses_recipe && name == SETTLE {
            super::range_wallet_recipe::check_order(dev, arc, &["swap", "pay", "swap", "pay", "swap", "pay", "forfeit", "donate"])?;
        }
    }
    let boundaries = [ONE, TWO, ZERO, NINE, UNKNOWN].iter().any(|name| cases.contains_key(name));
    ensure!(!uses_recipe || boundaries, "ordered Recipe requires evidence for the command boundaries");
    for name in REJECTIONS.iter().chain([ZERO, NINE, UNKNOWN].iter().filter(|_| boundaries)) {
        let case = cases.get(name).context("missing required batch rejection")?;
        let code = &developer["protocol_elf_hashes"]["concentrated-swap"];
        let reason = case["observation"]["reason"].as_str().context("missing node rejection")?;
        ensure!(
            case["status"] == "node-dry-run-rejected"
                && case["submitted"] == false
                && case["expected_verifiers"] == json!(["concentrated-swap"])
                && case["expected_verifier_code_hashes"] == json!([code])
                && case["observation"]["matched_expected"] == true
                && case["observation"]["expected"]["error_code"] == 5
                && reason.contains(code.as_str().and_then(|code| code.strip_prefix("0x")).context("missing receipt code")?),
            "{name}: wrong rejecting Script or node result"
        );
    }
    let settled = *cases.get(SETTLE).context("missing committed settlement")?;
    ensure!(replay.contains(&settled), "ordered settlement lacks paired admission");
    let predecessor = cases.get("ordered-batch-open-position").context("missing committed position opening")?;
    let funding = cases.get("ordered-batch-fund-participants").context("missing committed wallet funding")?;
    verify_batch(developer, settled, predecessor, funding, 8)?;
    if boundaries {
        let one = *cases.get(ONE).context("missing single-operation preflight")?;
        ensure!(replay.contains(&one), "single-operation preflight lacks paired admission");
        verify_batch(developer, one, predecessor, funding, 1)?;
        let two = *cases.get(TWO).context("missing two-operation preflight")?;
        ensure!(replay.contains(&two), "two-operation preflight lacks paired admission");
        verify_batch(developer, two, predecessor, funding, 2)?;
        check_command_boundary(&cases, settled)?;
    }
    ensure!(developer["concentrated_pools"] == architect["concentrated_pools"], "paired ordered balances differ");
    qualify_pair(developer_dir, architect_dir, developer, architect, &replay, cellc, DeveloperReplay::Shared)
}
