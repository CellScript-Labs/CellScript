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
const VAULT_PREDECESSORS: [&str; 2] = ["multi-batch-fund-first-claim", "multi-batch-fund-second-claim"];
const CLAIM_REJECTION: &str = "multi-batch-rejects-extra-claim-residual";
const REJECTIONS: [&str; 3] =
    ["multi-batch-rejects-future-credit", "multi-batch-rejects-peer-statement", "multi-batch-rejects-peer-curve"];
const STEPS: usize = 1066;
const ROW: usize = 104;

#[derive(PartialEq, Eq)]
struct Postings {
    orders: Vec<u8>,
    wallets: Vec<Cell>,
    pools: Vec<Vec<u8>>,
    reserves: [[u128; 2]; 2],
    claims: Vec<Value>,
}

fn linked_inputs(raw: &packed::RawTransaction, settled: &Value, cases: &BTreeMap<&str, &Value>, claims: usize) -> Result<Vec<Cell>> {
    let prior = PREDECESSORS
        .iter()
        .chain(VAULT_PREDECESSORS[..claims].iter())
        .map(|name| {
            let case = cases.get(name).context("missing committed predecessor")?;
            ensure!(case["status"] == "node-committed", "predecessor {name} was not committed");
            Ok(signed(case)?.raw())
        })
        .collect::<Result<Vec<_>>>()?;
    let records = settled["inputs"].as_array().context("missing resolved input Cells")?;
    let expected_inputs = 19 + 3 * claims;
    ensure!(raw.inputs().len() == expected_inputs && records.len() == expected_inputs, "incorrect multi-pool input layout");
    raw.inputs()
        .into_iter()
        .zip(records)
        .enumerate()
        .map(|(slot, (input, record))| {
            let (tx, index) = match slot {
                0..6 => (&prior[slot / 3], slot % 3),
                6..18 => (&prior[2], slot - 6),
                index if index == expected_inputs - 1 => (&prior[2], 12),
                _ => (&prior[3 + (slot - 18) / 3], (slot - 18) % 3),
            };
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

fn reconcile(case: &Value, cases: &BTreeMap<&str, &Value>, report: &Value, with_claims: bool) -> Result<Postings> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let claims = if with_claims { 2 } else { 0 };
    let inputs = linked_inputs(&raw, case, cases, claims)?;
    let output_count = 21 + 3 * claims;
    ensure!(raw.outputs().len() == output_count && raw.outputs_data().len() == output_count, "incorrect multi-pool output layout");
    let outputs = (0..output_count).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    let tape = witness(&tx, output_count)?.output_type().to_opt().context("missing multi-pool tape")?.raw_data();
    let (header, magic, mode) = if with_claims { (32, b"CSBATCH3", 74) } else { (24, b"CSBATCH2", 73) };
    let routes = header + 3 * 32;
    let claim_lanes = routes + 2 * 16;
    let wallet_openings = claim_lanes + claims * 16;
    let table = wallet_openings + 4 * 3 * 16;
    let end = table + 8 * ROW;
    ensure!(
        tape.len() >= end
            && tape.get(..8) == Some(magic)
            && word(&tape, 8)? == 2
            && word(&tape, 16)? == 3
            && (!with_claims || word(&tape, 24)? == 2),
        "incorrect multi-pool tape header"
    );
    let asset = |slot: usize| inputs[slot].0.type_().to_opt().context("missing signed reserve Type");
    let assets = [asset(1)?, asset(2)?, asset(5)?];
    ensure!(asset(4)? == assets[1], "pools do not share the exact intermediate asset");
    for (index, script) in assets.iter().enumerate() {
        ensure!(
            tape[header + index * 32..header + (index + 1) * 32] == *script.calc_script_hash().as_slice()
                && !assets[..index].contains(script),
            "asset {index} has the wrong identity"
        );
    }
    let owner = inputs[6].0.lock();
    let mut normalized = Vec::new();
    let mut reserves = [[0; 2]; 2];
    let mut surplus = reserves;
    for pool in 0..2 {
        ensure!(
            word(&tape, routes + pool * 16)? == pool as u64 && word(&tape, routes + 8 + pool * 16)? == pool as u64 + 1,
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
                && word(&receipt.1, 64)? == mode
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
                opening[index][asset] == reserve_amount(&tape[wallet_openings + (index * 3 + asset) * 16..])?,
                "opening differs from the actual wallet Cell"
            );
        }
    }
    for cell in [&inputs[18 + 3 * claims], &outputs[20 + 3 * claims]] {
        ensure!(cell.0.lock() == owner && cell.0.type_().is_none() && cell.1.is_empty(), "fee sponsor role changed");
    }
    let capacity = |cells: &[Cell]| cells.iter().map(|cell| u128::from(u64::from(cell.0.capacity()))).sum::<u128>();
    ensure!(capacity(&inputs).checked_sub(capacity(&outputs)) == Some(100_000_000), "incorrect signed network fee");
    let claim_roles = (0..claims)
        .map(|lane| {
            let owner = usize::try_from(word(&tape, claim_lanes + lane * 16)?)?;
            let asset = usize::try_from(word(&tape, claim_lanes + lane * 16 + 8)?)?;
            ensure!(owner == 0 && asset == lane, "incorrect fixture Claim owner or asset");
            Ok((owner, asset))
        })
        .collect::<Result<Vec<_>>>()?;
    let redeemed = apply_orders(
        BatchTape { rows: &tape[table..end], proof_bytes: tape.len() - end, claim_roles: &claim_roles },
        opening,
        closing,
        &mut reserves,
        &mut surplus,
    )?;
    let verified_claims = redeemed
        .iter()
        .zip(&claim_roles)
        .enumerate()
        .map(|(lane, (&removed, &(owner, asset)))| {
            check_claim(
                report,
                &inputs[18 + 3 * lane..21 + 3 * lane],
                &outputs[20 + 3 * lane..23 + 3 * lane],
                &inputs[6 + owner * 3].0.lock(),
                &assets[asset],
                removed,
            )
        })
        .collect::<Result<Vec<_>>>()?;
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
        summary["operations"] == 8
            && summary["opening_wallets"] == json!(opening)
            && summary["closing_wallets"] == json!(closing)
            && (!with_claims || summary["claims"] == json!(verified_claims)),
        "reported balances differ from signed settlement"
    );
    Ok(Postings {
        orders: tape[..end].to_vec(),
        wallets: outputs[8..20].to_vec(),
        pools: normalized,
        reserves,
        claims: verified_claims,
    })
}

fn check_claim(
    report: &Value,
    inputs: &[Cell],
    outputs: &[Cell],
    owner: &packed::Script,
    asset: &packed::Script,
    removed: u128,
) -> Result<Value> {
    let (vault, reserve, ticket) = (&inputs[0], &inputs[1], &inputs[2]);
    let vault_type = vault.0.type_().to_opt().context("missing Claim vault Type")?;
    let ticket_type = ticket.0.type_().to_opt().context("missing Claim ticket Type")?;
    let vault_hash = vault_type.calc_script_hash();
    let asset_hash = asset.calc_script_hash();
    let code = &report["protocol_elf_hashes"]["claims"];
    ensure!(
        vault.0 == outputs[0].0
            && reserve.0 == outputs[1].0
            && reserve.0.type_().to_opt().as_ref() == Some(asset)
            && [&vault_type, &ticket_type]
                .into_iter()
                .all(|ty| ty.hash_type().as_slice() == [4] && hex0x(ty.code_hash().as_slice()) == *code)
            && ticket_type.args().raw_data().as_ref() == vault_hash.as_slice()
            && ticket.0.lock() == *owner
            && outputs[2].0.lock() == *owner
            && ticket.0.capacity() == outputs[2].0.capacity()
            && vault.1.len() == 88
            && outputs[0].1.len() == 88
            && vault.1[..64] == outputs[0].1[..64]
            && vault.1[32..64] == *asset_hash.as_slice()
            && hex0x(&vault.1[..32]) == report["network_domain"]
            && word(&vault.1, 80)?.checked_add(1) == Some(word(&outputs[0].1, 80)?)
            && reserve.1.len() == 112
            && outputs[1].1.len() == 112
            && reserve.1[16..48] == *vault_hash.as_slice()
            && reserve.1[48..80] == *vault.0.lock().calc_script_hash().as_slice()
            && reserve.1[80..112] == *asset_hash.as_slice()
            && reserve.1[16..] == outputs[1].1[16..],
        "Claim scope or custody identity changed"
    );
    let opening = reserve_amount(&vault.1[64..])?;
    let closing = reserve_amount(&outputs[0].1[64..])?;
    let ticket_amount = value(&ticket.0, &ticket.1, &ticket_type)?;
    let residual = value(&outputs[2].0, &outputs[2].1, &ticket_type)?;
    ensure!(
        removed > 0
            && opening.checked_sub(removed) == Some(closing)
            && ticket_amount.checked_sub(removed) == Some(residual)
            && reserve_amount(&reserve.1)? == opening
            && reserve_amount(&outputs[1].1)? == closing
            && (residual != 0 || outputs[2].0.type_().is_none()),
        "one-to-one backing or the signed Claim change differs from the ordered postings"
    );
    Ok(json!({"released":removed,"supply":closing,"residual":residual}))
}

struct BatchTape<'a> {
    rows: &'a [u8],
    proof_bytes: usize,
    claim_roles: &'a [(usize, usize)],
}

fn apply_orders(
    tape: BatchTape<'_>,
    opening: [[u128; 3]; 4],
    closing: [[u128; 3]; 4],
    reserves: &mut [[u128; 2]; 2],
    surplus: &mut [[u128; 2]; 2],
) -> Result<Vec<u128>> {
    let mut balances = opening;
    let mut steps = 0;
    let mut trades = [0; 2];
    let mut redeemed = vec![0; tape.claim_roles.len()];
    for row in tape.rows.chunks_exact(ROW) {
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
            4 => {
                let &(claim_owner, asset) = tape.claim_roles.get(side).context("unknown Claim coordinate")?;
                ensure!(pool == 0 && owner == claim_owner && recipient == 0 && bound == 0 && amount > 0, "invalid Claim redemption");
                credit(&mut redeemed[side], amount)?;
                credit(&mut balances[owner][asset], amount)?;
            }
            _ => anyhow::bail!("unexpected operation in signed multi-pool tape"),
        }
    }
    ensure!(trades == [1, 2] && steps <= 16 && steps * STEPS == tape.proof_bytes, "incorrect swap proof spans");
    ensure!(balances == closing, "decoded ordered postings differ from the wallet successors");
    Ok(redeemed)
}

fn check(developer_dir: &Path, architect_dir: &Path, lane: &str, cellc: &Path) -> Result<(Postings, Value)> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == lane, "expected {lane}");
    let with_claims = lane.starts_with("concentrated-multi-claim-");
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
    let claim_code = &developer["protocol_elf_hashes"]["claims"];
    for name in REJECTIONS.iter().copied().chain(with_claims.then_some(CLAIM_REJECTION)) {
        let case = cases.get(name).context("missing required batch rejection")?;
        let two_verifiers = with_claims && name != "multi-batch-rejects-peer-curve";
        let codes = if two_verifiers { vec![code, claim_code] } else { vec![code] };
        let reason = case["observation"]["reason"].as_str().context("missing node rejection reason")?.to_ascii_lowercase();
        ensure!(
            case["status"] == "node-dry-run-rejected"
                && case["submitted"] == false
                && case["expected_verifier_code_hashes"] == json!(codes)
                && codes
                    .iter()
                    .any(|hash| hash.as_str().and_then(|hash| hash.strip_prefix("0x")).is_some_and(|hash| reason.contains(hash)))
                && case["observation"]["matched_expected"] == true
                && case["observation"]["expected"]["error_code"] == 5,
            "{name}: wrong rejecting Script or node result"
        );
    }
    let settled = *cases.get(SETTLE).context("missing committed multi-pool settlement")?;
    ensure!(replay.contains(&settled), "settlement lacks paired admission");
    ensure!(developer["concentrated_pools"] == architect["concentrated_pools"], "paired tick recovery or balances differ");
    let postings = reconcile(settled, &cases, &developer, with_claims)?;
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &replay, cellc, DeveloperReplay::Shared)?;
    let cycles = settled["node_admission"]["signed_node_execution"]["aggregate_cycles"].as_u64().context("missing cycles")?;
    Ok((postings, json!({"cycles":cycles,"signed_bytes":settled["transaction_bytes"],"witness_bytes":settled["witness_bytes"]})))
}

pub fn compare(developer: &Path, architect: &Path, complete_dev: &Path, complete_arc: &Path, cellc: &Path) -> Result<()> {
    let report = read_report(&developer.join("finance-node-report.json"))?;
    let (first, second) = match report["selected_lane"].as_str() {
        Some("concentrated-multi-batch") => ("concentrated-multi-batch", "concentrated-multi-batch-replay"),
        Some("concentrated-multi-claim-batch") => ("concentrated-multi-claim-batch", "concentrated-multi-claim-batch-replay"),
        _ => anyhow::bail!("expected a partitioned multi-pool settlement lane"),
    };
    let (partitioned, partitioned_metrics) = check(developer, architect, first, cellc)?;
    let (complete, complete_metrics) = check(complete_dev, complete_arc, second, cellc)?;
    ensure!(partitioned == complete, "receipt architectures realized different signed postings");
    println!("{}", json!({"partitioned":partitioned_metrics,"complete":complete_metrics}));
    Ok(())
}
