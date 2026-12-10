//! Compare the same signed postings under the two deployed receipt architectures.

use super::{
    delegated_settlement::{reserve_amount, value, word},
    ordered_settlement::{credit, debit, output, signed, witness, Cell, MAX_AMOUNT, SIGNING_CODE},
    *,
};
use ckb_types::{packed, prelude::*};
use serde_json::json;

const SETTLE: &str = "multi-batch-settle-two-pools";
const PREDECESSORS: [&str; 3] = ["multi-batch-fund-first-range", "multi-batch-fund-second-range", "multi-batch-fund-wallets"];
const REJECTIONS: [&str; 3] =
    ["multi-batch-rejects-future-credit", "multi-batch-rejects-peer-statement", "multi-batch-rejects-peer-curve"];
const STEPS: usize = 1066;
const ROW: usize = 104;
const TABLE: usize = 24 + 3 * 32 + 2 * 16 + 4 * 3 * 16;
const END: usize = TABLE + 8 * ROW;

#[derive(PartialEq, Eq)]
struct Postings {
    orders: Vec<u8>,
    wallets: Vec<Cell>,
    pools: Vec<Vec<u8>>,
    reserves: [[u128; 2]; 2],
}

fn linked_inputs(raw: &packed::RawTransaction, settled: &Value, cases: &BTreeMap<&str, &Value>) -> Result<Vec<Cell>> {
    let prior = PREDECESSORS
        .iter()
        .map(|name| {
            let case = cases.get(name).context("missing committed predecessor")?;
            ensure!(case["status"] == "node-committed", "predecessor {name} was not committed");
            Ok(signed(case)?.raw())
        })
        .collect::<Result<Vec<_>>>()?;
    let records = settled["inputs"].as_array().context("missing resolved input Cells")?;
    ensure!(raw.inputs().len() == 19 && records.len() == 19, "incorrect multi-pool input layout");
    raw.inputs()
        .into_iter()
        .zip(records)
        .enumerate()
        .map(|(slot, (input, record))| {
            let (tx, index) = if slot < 6 { (&prior[slot / 3], slot % 3) } else { (&prior[2], slot - 6) };
            let point = packed::OutPoint::new(tx.calc_tx_hash(), index as u32);
            let cell = output(tx, index)?;
            ensure!(
                input.previous_output() == point
                    && point.as_slice() == hex_field(record, "out_point")?
                    && cell.0.as_slice() == hex_field(record, "output")?
                    && cell.1 == hex_field(record, "data")?,
                "input {slot} does not spend the recorded committed predecessor"
            );
            Ok(cell)
        })
        .collect()
}

fn reconcile(case: &Value, cases: &BTreeMap<&str, &Value>, report: &Value) -> Result<Postings> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let inputs = linked_inputs(&raw, case, cases)?;
    ensure!(raw.outputs().len() == 21 && raw.outputs_data().len() == 21, "incorrect multi-pool output layout");
    let outputs = (0..21).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    let tape = witness(&tx, 21)?.output_type().to_opt().context("missing multi-pool tape")?.raw_data();
    ensure!(
        tape.len() >= END && tape.get(..8) == Some(b"CSBATCH2") && word(&tape, 8)? == 2 && word(&tape, 16)? == 3,
        "incorrect multi-pool tape header"
    );
    let asset = |slot: usize| inputs[slot].0.type_().to_opt().context("missing signed reserve Type");
    let assets = [asset(1)?, asset(2)?, asset(5)?];
    ensure!(asset(4)? == assets[1], "pools do not share the exact intermediate asset");
    for (index, script) in assets.iter().enumerate() {
        ensure!(
            tape[24 + index * 32..56 + index * 32] == *script.calc_script_hash().as_slice() && !assets[..index].contains(script),
            "asset {index} has the wrong identity"
        );
    }
    let owner = inputs[6].0.lock();
    let mut normalized = Vec::new();
    let mut reserves = [[0; 2]; 2];
    let mut surplus = reserves;
    for pool in 0..2 {
        ensure!(
            word(&tape, 120 + pool * 16)? == pool as u64 && word(&tape, 128 + pool * 16)? == pool as u64 + 1,
            "wrong pool asset lanes"
        );
        let before = &inputs[pool * 3];
        let after = &outputs[pool * 4];
        let receipt = &outputs[pool * 4 + 3];
        let pool_type = before.0.type_().to_opt().context("missing pool Type")?.calc_script_hash();
        let predecessor = raw.inputs().get(pool * 3).context("missing pool predecessor")?.previous_output();
        let origin = ckb_blake2b256(&[pool_type.as_slice(), predecessor.as_slice()].concat())?;
        let receipt_type = receipt.0.type_().to_opt().context("missing pool receipt")?;
        ensure!(
            receipt.0.lock() == owner
                && receipt.1.len() == 104
                && receipt.1[..32] == *pool_type.as_slice()
                && receipt.1[32..64] == *owner.calc_script_hash().as_slice()
                && receipt_type.args().raw_data().as_ref() == origin
                && receipt_type.hash_type().as_slice() == [4]
                && hex0x(receipt_type.code_hash().as_slice()) == report["protocol_elf_hashes"]["concentrated-swap"]
                && word(&receipt.1, 64)? == 73
                && word(&receipt.1, 72)? == 4
                && word(&receipt.1, 80)? == 8
                && reserve_amount(&receipt.1[88..])? == 0,
            "receipt {pool} does not bind the signed shared statement"
        );
        ensure!(
            before.0 == after.0
                && before.1.len() == 504
                && after.1.len() == 504
                && before.1[..200] == after.1[..200]
                && before.1[336..432] == after.1[336..432]
                && word(&before.1, 496)?.checked_add(1) == Some(word(&after.1, 496)?),
            "pool {pool} changed its immutable state or unrelated liabilities"
        );
        for data in [&before.1, &after.1] {
            // The receipt deployment changes the Pool Type identity and the
            // identity-scoped tree root. Economic state remains comparable.
            normalized.push([&data[..96], &data[128..240], &data[272..]].concat());
        }
        for side in 0..2 {
            let start = &inputs[pool * 3 + side + 1];
            let finish = &outputs[pool * 4 + side + 1];
            ensure!(
                start.0 == finish.0 && start.1.len() == 112 && finish.1.len() == 112 && start.1[16..] == finish.1[16..],
                "pool {pool} moved a reserve outside its authenticated scope"
            );
            reserves[pool][side] = reserve_amount(&start.1)?;
            surplus[pool][side] = reserve_amount(&before.1[464 + side * 16..])?;
        }
    }
    let mut opening = [[0; 3]; 4];
    let mut closing = opening;
    let mut locks = BTreeSet::new();
    for index in 0..4 {
        let slot = 6 + index * 3;
        let lock = inputs[slot].0.lock();
        ensure!(
            locks.insert(lock.as_slice().to_vec())
                && lock.hash_type().as_slice() == [4]
                && hex0x(lock.code_hash().as_slice()) == SIGNING_CODE
                && witness(&tx, slot)?.lock().to_opt().is_some_and(|bytes| bytes.raw_data().len() == 65),
            "missing distinct standard signature for wallet {index}"
        );
        for (asset, script) in assets.iter().enumerate() {
            let (prior, data) = &inputs[slot + asset];
            let (next, after) = &outputs[slot + 2 + asset];
            ensure!(prior.lock() == lock && next.lock() == lock && prior.capacity() == next.capacity(), "wallet role changed");
            opening[index][asset] = value(prior, data, script)?;
            closing[index][asset] = value(next, after, script)?;
            ensure!(
                opening[index][asset] == reserve_amount(&tape[152 + (index * 3 + asset) * 16..])?,
                "opening differs from the actual wallet Cell"
            );
        }
    }
    for cell in [&inputs[18], &outputs[20]] {
        ensure!(cell.0.lock() == owner && cell.0.type_().is_none() && cell.1.is_empty(), "fee sponsor role changed");
    }
    let capacity = |cells: &[Cell]| cells.iter().map(|cell| u128::from(u64::from(cell.0.capacity()))).sum::<u128>();
    ensure!(capacity(&inputs).checked_sub(capacity(&outputs)) == Some(100_000_000), "incorrect signed network fee");
    apply_orders(&tape, opening, closing, &mut reserves, &mut surplus)?;
    for pool in 0..2 {
        for side in 0..2 {
            ensure!(
                reserves[pool][side] == reserve_amount(&outputs[pool * 4 + side + 1].1)?
                    && surplus[pool][side] == reserve_amount(&outputs[pool * 4].1[464 + side * 16..])?,
                "a pool reserve or forfeiture balance differs from the signed postings"
            );
        }
    }
    let summary = &report["concentrated_pools"];
    ensure!(
        summary["operations"] == 8 && summary["opening_wallets"] == json!(opening) && summary["closing_wallets"] == json!(closing),
        "reported balances differ from signed settlement"
    );
    Ok(Postings { orders: tape[..END].to_vec(), wallets: outputs[8..20].to_vec(), pools: normalized, reserves })
}

fn apply_orders(
    tape: &[u8],
    opening: [[u128; 3]; 4],
    closing: [[u128; 3]; 4],
    reserves: &mut [[u128; 2]; 2],
    surplus: &mut [[u128; 2]; 2],
) -> Result<()> {
    let mut balances = opening;
    let mut steps = 0;
    let mut trades = [0; 2];
    for row in tape[TABLE..END].chunks_exact(ROW) {
        let kind = word(row, 0)?;
        let owner = usize::try_from(word(row, 8)?)?;
        let side = usize::try_from(word(row, 16)?)?;
        let recipient = usize::try_from(word(row, 24)?)?;
        let amount = u128::from(word(row, 32)?);
        let bound = u128::from(word(row, 40)?);
        let pool = usize::try_from(word(row, 96)?)?;
        ensure!(pool < 2 && owner < 4 && amount <= MAX_AMOUNT && bound <= MAX_AMOUNT, "operation outside signed bounds");
        ensure!(kind == 0 || row[48..96].iter().all(|byte| *byte == 0), "unexpected curve words in a non-swap row");
        match kind {
            0 => {
                let count = usize::try_from(word(row, 72)?)?;
                let gross = u128::from(word(row, 80)?);
                let payout = u128::from(word(row, 88)?);
                ensure!(
                    side <= 3
                        && recipient == 0
                        && (1..=8).contains(&count)
                        && gross > 0
                        && payout > 0
                        && if side < 2 { gross <= amount && payout >= bound } else { gross <= bound && payout == amount },
                    "fill violates signed swap limits"
                );
                steps += count;
                trades[pool] += 1;
                let sold = side % 2;
                debit(&mut balances[owner][pool + sold], gross)?;
                credit(&mut balances[owner][pool + 1 - sold], payout)?;
                credit(&mut reserves[pool][sold], gross)?;
                debit(&mut reserves[pool][1 - sold], payout)?;
            }
            1 => {
                ensure!(side == 0 && recipient == 0 && (amount > 0 || bound > 0), "invalid donation");
                for (side, amount) in [amount, bound].into_iter().enumerate() {
                    debit(&mut balances[owner][pool + side], amount)?;
                    credit(&mut reserves[pool][side], amount)?;
                }
            }
            2 => {
                ensure!(pool == 0 && side < 3 && recipient < 4 && recipient != owner && amount > 0 && bound == 0, "invalid payment");
                debit(&mut balances[owner][side], amount)?;
                credit(&mut balances[recipient][side], amount)?;
            }
            3 => {
                ensure!(side < 2 && recipient == 0 && amount > 0 && bound == 0, "invalid forfeiture");
                debit(&mut balances[owner][pool + side], amount)?;
                ensure!(balances[owner][pool + side] >= opening[owner][pool + side], "forfeiture exceeds available credit");
                credit(&mut reserves[pool][side], amount)?;
                credit(&mut surplus[pool][side], amount)?;
            }
            _ => anyhow::bail!("unexpected operation in signed multi-pool tape"),
        }
    }
    ensure!(trades == [1, 2] && steps <= 16 && END + steps * STEPS == tape.len(), "incorrect swap proof spans");
    ensure!(balances == closing, "decoded ordered postings differ from the wallet successors");
    Ok(())
}

fn check(developer_dir: &Path, architect_dir: &Path, lane: &str, cellc: &Path) -> Result<(Postings, Value)> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == lane, "expected {lane}");
    let mut cases = BTreeMap::new();
    let mut replay = Vec::new();
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing multi-pool case name")?;
        ensure!(execution_observation(dev.clone()) == execution_observation(arc.clone()), "{name}: signed node evidence differs");
        ensure!(cases.insert(name, dev).is_none(), "duplicate case {name}");
        if compare_bundle(dev, arc, name)? {
            ensure!(dev["status"] == "node-committed", "{name}: missing committed bundle");
            replay.push(dev);
        }
    }
    let code = &developer["protocol_elf_hashes"]["concentrated-swap"];
    for name in REJECTIONS {
        let case = cases.get(name).context("missing required batch rejection")?;
        ensure!(
            case["status"] == "node-dry-run-rejected"
                && case["submitted"] == false
                && case["expected_verifier_code_hashes"] == json!([code])
                && case["observation"]["matched_expected"] == true
                && case["observation"]["expected"]["error_code"] == 5,
            "{name}: wrong rejecting Script or node result"
        );
    }
    let settled = *cases.get(SETTLE).context("missing committed multi-pool settlement")?;
    ensure!(replay.contains(&settled), "settlement lacks paired admission");
    ensure!(developer["concentrated_pools"] == architect["concentrated_pools"], "paired tick recovery or balances differ");
    let postings = reconcile(settled, &cases, &developer)?;
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &replay, cellc, DeveloperReplay::Shared)?;
    let cycles = settled["node_admission"]["signed_node_execution"]["aggregate_cycles"].as_u64().context("missing cycles")?;
    Ok((postings, json!({"cycles":cycles,"signed_bytes":settled["transaction_bytes"],"witness_bytes":settled["witness_bytes"]})))
}

pub fn compare(developer: &Path, architect: &Path, complete_dev: &Path, complete_arc: &Path, cellc: &Path) -> Result<()> {
    let (partitioned, partitioned_metrics) = check(developer, architect, "concentrated-multi-batch", cellc)?;
    let (complete, complete_metrics) = check(complete_dev, complete_arc, "concentrated-multi-batch-replay", cellc)?;
    ensure!(partitioned == complete, "receipt architectures realized different signed postings");
    println!("{}", json!({"partitioned":partitioned_metrics,"complete":complete_metrics}));
    Ok(())
}
