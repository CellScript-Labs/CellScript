//! Compare the same signed postings under the two deployed receipt architectures.

mod catalog;
mod replacement;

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
const POSITION_TRANSFER: &str = "multi-batch-transfer-second-position";
const DONATION_CASE: &str = "multi-batch-replace-first-pool-with-donation";
const POSITION_REJECTIONS: [&str; 2] = ["multi-batch-rejects-position-proof", "multi-batch-rejects-position-successor"];
const CLAIM_REJECTION: &str = "multi-batch-rejects-extra-claim-residual";
const REJECTIONS: [&str; 3] =
    ["multi-batch-rejects-future-credit", "multi-batch-rejects-peer-statement", "multi-batch-rejects-peer-curve"];
const STEPS: usize = 1066;
const FUNDING: usize = 1364;
const ROW: usize = 104;

#[derive(PartialEq, Eq)]
struct Postings {
    orders: Vec<u8>,
    wallets: Vec<Cell>,
    pools: Vec<Vec<u8>>,
    reserves: [[u128; 2]; 2],
    claims: Vec<Value>,
    positions: Vec<Vec<u8>>,
}

fn linked_inputs(
    raw: &packed::RawTransaction,
    settled: &Value,
    cases: &BTreeMap<&str, &Value>,
    claims: usize,
    positions: usize,
) -> Result<Vec<Cell>> {
    let prior = PREDECESSORS
        .iter()
        .chain(VAULT_PREDECESSORS[..claims].iter())
        .chain((positions > 0).then_some(&POSITION_TRANSFER))
        .map(|name| {
            let case = cases.get(name).context("missing committed predecessor")?;
            ensure!(case["status"] == "node-committed", "predecessor {name} was not committed");
            Ok(signed(case)?.raw())
        })
        .collect::<Result<Vec<_>>>()?;
    let replacement = cases
        .get(DONATION_CASE)
        .map(|case| -> Result<_> {
            ensure!(positions == 2 && case["status"] == "node-committed", "unexpected competing Position donation");
            Ok(signed(case)?.raw())
        })
        .transpose()?;
    let records = settled["inputs"].as_array().context("missing resolved input Cells")?;
    let first_position = 18 + 3 * claims;
    let expected_inputs = first_position + positions + 1;
    ensure!(raw.inputs().len() == expected_inputs && records.len() == expected_inputs, "incorrect multi-pool input layout");
    raw.inputs()
        .into_iter()
        .zip(records)
        .enumerate()
        .map(|(slot, (input, record))| {
            let (tx, index) = match slot {
                0..3 => (replacement.as_ref().unwrap_or(&prior[0]), slot),
                3..6 => (&prior[1], slot % 3),
                6..18 => (&prior[2], slot - 6),
                index if index == expected_inputs - 1 => (&prior[2], 12),
                index if index == first_position => (&prior[0], 3),
                index if index == first_position + 1 => (&prior[3 + claims], 0),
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

fn check_live_quote(
    case: &Value,
    cases: &BTreeMap<&str, &Value>,
    report: &Value,
    raw: &packed::RawTransaction,
    inputs: &[Cell],
    tape: &[u8],
) -> Result<()> {
    let quote = &case["live_batch_quote"];
    ensure!(quote.is_object(), "missing live multi-pool quote");
    let points = raw.inputs().into_iter().map(|input| hex0x(input.previous_output().as_slice())).collect::<Vec<_>>();
    let roots = [0, 3].map(|slot| inputs[slot].1.get(240..272).map(hex0x));
    ensure!(
        quote["inputs"] == json!(points)
            && roots.iter().all(Option::is_some)
            && quote["tick_roots"] == json!(roots)
            && hex_field(quote, "tape_hash")? == ckb_blake2b256(tape)?,
        "live multi-pool quote differs from the signed inputs, tick roots or ordered tape"
    );

    let programs = report["protocol_elf_hashes"].as_object().context("missing deployed multi-pool executables")?;
    let hashes = programs
        .values()
        .map(|hash| hash.as_str().context("missing exact multi-pool executable hash"))
        .collect::<Result<BTreeSet<_>>>()?;
    let deployed = bootstrap_executables(cases, &hashes.iter().copied().collect::<Vec<_>>())?;
    let expected = deployed.values().map(|point| hex0x(point.as_slice())).collect::<BTreeSet<_>>();
    let quoted = quote["code_dependencies"].as_array().context("missing quoted executable dependencies")?;
    let points = quoted
        .iter()
        .map(|point| point.as_str().map(str::to_owned).context("missing quoted dependency coordinate"))
        .collect::<Result<BTreeSet<_>>>()?;
    ensure!(
        deployed.len() == hashes.len()
            && quoted.len() == expected.len()
            && points == expected
            && deployed
                .values()
                .all(|point| raw.cell_deps().into_iter().any(|dep| dep.out_point() == *point && dep.dep_type().as_slice() == [0])),
        "live multi-pool quote names different deployed dependencies"
    );

    let network = hex_field(report, "genesis_header_hash")?.try_into().ok().context("missing multi-pool genesis hash")?;
    let reference = &quote["reference"];
    let stale = &quote["stale_reference"];
    check_quote_reference(case, reference, &network)?;
    check_quote_reference(case, stale, &network)?;
    let stale_height = stale["block_number"].as_u64().context("missing earlier quote height")?;
    ensure!(stale["block_hash"] != reference["block_hash"], "retired quote reused the rebuilt block hash");
    if let Some(donation) = cases.get(DONATION_CASE) {
        ensure!(quote["refresh"] == "pool-replaced", "missing observed pool replacement before signing");
        let funding = cases.get(PREDECESSORS[2]).context("missing committed original wallet funding")?;
        replacement::check_tips(funding, donation, stale, reference)?;
        if quote.get("catalog").is_some()
            || report["application_compiled_source_hashes"]["finance_client/concentrated_pool_catalog.rs"].is_string()
        {
            catalog::check(cases, quote, donation, report)?;
        }
    } else {
        ensure!(
            quote["refresh"] == "tip-changed"
                && quote.get("retired").is_none()
                && stale_height.checked_add(1) == reference["block_number"].as_u64(),
            "live multi-pool quote lacks the observed stale-then-refreshed tip"
        );
    }
    Ok(())
}

fn reconcile(case: &Value, cases: &BTreeMap<&str, &Value>, report: &Value, mode: u64) -> Result<Postings> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let claims = if mode >= 74 { 2 } else { 0 };
    let positions = if mode == 75 { 2 } else { 0 };
    let inputs = linked_inputs(&raw, case, cases, claims, positions)?;
    let output_count = 21 + 3 * claims + positions;
    ensure!(raw.outputs().len() == output_count && raw.outputs_data().len() == output_count, "incorrect multi-pool output layout");
    let outputs = (0..output_count).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    let tape = witness(&tx, output_count)?.output_type().to_opt().context("missing multi-pool tape")?.raw_data();
    if report["application_compiled_source_hashes"]["finance_client/concentrated_multi_batch_quotes.rs"].is_string() {
        check_live_quote(case, cases, report, &raw, &inputs, &tape)?;
    }
    let (header, magic) = match mode {
        75 => (40, b"CSBATCH4"),
        74 => (32, b"CSBATCH3"),
        _ => (24, b"CSBATCH2"),
    };
    let routes = header + 3 * 32;
    let claim_lanes = routes + 2 * 16;
    let position_lanes = claim_lanes + claims * 16;
    let code_start = position_lanes + positions * 16;
    let wallet_openings = code_start + if positions == 0 { 0 } else { 160 };
    let table = wallet_openings + 4 * 3 * 16;
    let end = table + 8 * ROW;
    ensure!(
        tape.len() >= end
            && tape.get(..8) == Some(magic)
            && word(&tape, 8)? == 2
            && word(&tape, 16)? == 3
            && (claims == 0 || word(&tape, 24)? == claims as u64)
            && (positions == 0 || word(&tape, 32)? == positions as u64),
        "incorrect multi-pool tape header"
    );
    if cases.contains_key(DONATION_CASE) {
        replacement::check(cases, &case["live_batch_quote"], &raw, &inputs, &tape, end)?;
    }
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
        if positions != 0 {
            let base = ckb_blake2b256(&tape[code_start..code_start + 128])?;
            let funding = ckb_blake2b256(&[base.as_slice(), &tape[code_start + 128..wallet_openings]].concat())?;
            let deployment = ckb_blake2b256(&[funding.as_slice(), receipt_type.code_hash().as_slice()].concat())?;
            ensure!(
                before.1[96..128] == deployment
                    && tape[code_start..code_start + 32] == *assets[0].code_hash().as_slice()
                    && tape[code_start + 32..code_start + 64] == *inputs[pool * 3 + 1].0.lock().code_hash().as_slice()
                    && tape[code_start + 64..code_start + 96] == *before.0.lock().code_hash().as_slice()
                    && hex0x(&tape[code_start + 128..wallet_openings]) == report["protocol_elf_hashes"]["concentrated-range-funding"],
                "position tape changes the pool deployment identity"
            );
        }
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
    for cell in [&inputs[18 + 3 * claims + positions], &outputs[20 + 3 * claims + positions]] {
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
    let mut position_roles = (0..positions)
        .map(|lane| {
            let owner = usize::try_from(word(&tape, position_lanes + lane * 16)?)?;
            let pool = usize::try_from(word(&tape, position_lanes + lane * 16 + 8)?)?;
            ensure!(owner == lane && pool == lane, "incorrect fixture Position owner or pool");
            let before = &inputs[18 + 3 * claims + lane];
            let after = &outputs[20 + 3 * claims + lane];
            let holder = inputs[6 + owner * 3].0.lock();
            let pool_type = inputs[pool * 3].0.type_().to_opt().context("missing Position pool Type")?;
            let script = before.0.type_().to_opt().context("missing Position Type")?;
            ensure!(
                before.0 == after.0
                    && before.0.lock() == holder
                    && before.1.len() == 176
                    && after.1.len() == 176
                    && before.1[..80] == after.1[..80]
                    && before.1[..32] == *pool_type.calc_script_hash().as_slice()
                    && before.1[32..64] == *holder.calc_script_hash().as_slice()
                    && script.hash_type().as_slice() == [4]
                    && tape[code_start + 96..code_start + 128] == *script.code_hash().as_slice()
                    && hex0x(script.code_hash().as_slice()) == report["protocol_elf_hashes"]["concentrated-position"],
                "Position predecessor and successor do not share the authenticated scope"
            );
            Ok(PositionPosting { owner, pool, balance: before.1[80..].try_into()?, after: &after.1 })
        })
        .collect::<Result<Vec<_>>>()?;
    let redeemed = apply_orders(
        BatchTape { rows: &tape[table..end], proof: &tape[end..], claim_roles: &claim_roles },
        opening,
        closing,
        &mut reserves,
        &mut surplus,
        &mut position_roles,
    )?;
    let verified_positions = position_roles.iter().map(PositionPosting::summary).collect::<Result<Vec<_>>>()?;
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
            && (claims == 0 || summary["claims"] == json!(verified_claims))
            && (positions == 0 || summary["positions"] == json!(verified_positions)),
        "reported balances differ from signed settlement"
    );
    Ok(Postings {
        orders: tape[..end].to_vec(),
        wallets: outputs[8..20].to_vec(),
        pools: normalized,
        reserves,
        claims: verified_claims,
        positions: position_roles.iter().map(|position| position.after[32..].to_vec()).collect(),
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
    proof: &'a [u8],
    claim_roles: &'a [(usize, usize)],
}

struct PositionPosting<'a> {
    owner: usize,
    pool: usize,
    balance: [u8; 96],
    after: &'a [u8],
}

impl PositionPosting<'_> {
    fn summary(&self) -> Result<Value> {
        ensure!(self.balance == self.after[80..], "ordered funding does not reach the signed Position successor");
        Ok(json!({
            "liquidity": reserve_amount(&self.balance)?,
            "checkpoint": [reserve_amount(&self.balance[16..])?, reserve_amount(&self.balance[32..])?],
            "owed": [reserve_amount(&self.balance[48..])?, reserve_amount(&self.balance[64..])?],
            "fraction": [word(&self.balance, 80)?, word(&self.balance, 88)?],
        }))
    }
}

fn apply_orders(
    tape: BatchTape<'_>,
    opening: [[u128; 3]; 4],
    closing: [[u128; 3]; 4],
    reserves: &mut [[u128; 2]; 2],
    surplus: &mut [[u128; 2]; 2],
    positions: &mut [PositionPosting<'_>],
) -> Result<Vec<u128>> {
    let mut balances = opening;
    let mut steps = 0;
    let mut proof = tape.proof;
    let mut funding = Vec::new();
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
        let unused = if matches!(kind, 5 | 6) { &row[48..80] } else { &row[48..96] };
        ensure!(kind == 0 || unused.iter().all(|byte| *byte == 0), "unexpected curve words in a non-swap row");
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
                proof = proof.get(count * STEPS..).context("missing ordered swap proof")?;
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
            5 | 6 => {
                let position = positions.get_mut(side).context("unknown Position coordinate")?;
                ensure!(
                    owner == position.owner && pool == position.pool && recipient == 0 && bound == 0 && amount > 0,
                    "invalid Position funding role"
                );
                let (record, rest) = proof.split_at_checked(FUNDING).context("missing ordered funding proof")?;
                proof = rest;
                let liquidity = reserve_amount(&position.balance)?;
                let next = if kind == 5 { liquidity.checked_add(amount) } else { liquidity.checked_sub(amount) };
                ensure!(next == Some(reserve_amount(&record[80..])?), "funding changes the wrong liquidity amount");
                let principals = [reserve_amount(record)?, reserve_amount(&record[16..])?];
                for (asset, &principal) in principals.iter().enumerate() {
                    ensure!(principal == u128::from(word(row, 80 + asset * 8)?), "funding proof changes signed principal");
                    if kind == 5 {
                        debit(&mut balances[owner][pool + asset], principal)?;
                        credit(&mut reserves[pool][asset], principal)?;
                    } else {
                        debit(&mut reserves[pool][asset], principal)?;
                        credit(&mut balances[owner][pool + asset], principal)?;
                    }
                }
                position.balance.copy_from_slice(&record[80..176]);
                funding.push((kind, side, trades[pool]));
            }
            _ => anyhow::bail!("unexpected operation in signed multi-pool tape"),
        }
    }
    let expected_trades = if positions.is_empty() { [1, 2] } else { [1, 1] };
    ensure!(trades == expected_trades && steps <= 16 && proof.is_empty(), "incorrect ordered proof spans");
    ensure!(
        positions.is_empty() || funding == [(6, 0, 0), (5, 0, 1), (5, 1, 1)],
        "missing withdrawal before swap or funding after swap"
    );
    ensure!(balances == closing, "decoded ordered postings differ from the wallet successors");
    Ok(redeemed)
}

fn check(developer_dir: &Path, architect_dir: &Path, lane: &str, cellc: &Path) -> Result<(Postings, Value)> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == lane, "expected {lane}");
    let mode = if lane.starts_with("concentrated-multi-position-") {
        75
    } else if lane.starts_with("concentrated-multi-claim-") {
        74
    } else {
        73
    };
    let mut cases = BTreeMap::new();
    let mut architect_cases = BTreeMap::new();
    let mut replay = Vec::new();
    let recipe_source = "finance_node/concentrated_multi_recipe.rs";
    let has_recipe = [&developer, &architect].iter().any(|run| run["application_compiled_source_hashes"][recipe_source].is_string());
    let signed_observation = |case: &Value| {
        let mut observation = execution_observation(case.clone());
        if has_recipe && let Some(fields) = observation.as_object_mut() {
            fields.remove("recipe");
        }
        // Catalog coordinates are checked against each run's commitments in reconcile.
        if let Some(quote) = observation.get_mut("live_batch_quote").and_then(Value::as_object_mut) {
            quote.remove("catalog");
        }
        observation
    };
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing multi-pool case name")?;
        ensure!(signed_observation(dev) == signed_observation(arc), "{name}: signed node evidence differs");
        ensure!(cases.insert(name, dev).is_none(), "duplicate case {name}");
        architect_cases.insert(name, arc);
        if compare_bundle(dev, arc, name)? {
            ensure!(dev["status"] == "node-committed", "{name}: missing committed bundle");
            replay.push(dev);
        }
    }
    let code = &developer["protocol_elf_hashes"]["concentrated-swap"];
    let claim_code = &developer["protocol_elf_hashes"]["claims"];
    for name in REJECTIONS
        .iter()
        .copied()
        .chain((mode >= 74).then_some(CLAIM_REJECTION))
        .chain(POSITION_REJECTIONS.into_iter().filter(|_| mode == 75))
    {
        let case = cases.get(name).context("missing required batch rejection")?;
        let two_verifiers =
            mode >= 74 && matches!(name, "multi-batch-rejects-future-credit" | "multi-batch-rejects-peer-statement" | CLAIM_REJECTION);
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
    if has_recipe {
        let entry_count = match mode {
            75 => 8,
            74 => 6,
            _ => 4,
        };
        super::claim_swap_batch::compare_recipe(settled, architect_cases[SETTLE], SETTLE, entry_count, 0)?;
        if mode == 74 {
            let actions = &settled["recipe"]["definition"]["actions"];
            ensure!(
                actions["row-01-swap"]["requires"] == json!([{"action":"row-00-redeem","port":"wallet-0-asset-0"}])
                    && actions["row-03-pay"]["requires"]
                        == json!([
                            {"action":"row-01-swap","port":"wallet-0-asset-1"},
                            {"action":"row-02-redeem","port":"wallet-0-asset-1"}
                        ])
                    && actions["row-04-swap"]["requires"] == json!([{"action":"row-03-pay","port":"wallet-1-asset-1"}]),
                "ordered Claim Recipe differs from the fixture funding dependencies"
            );
        }
    }
    ensure!(developer["concentrated_pools"] == architect["concentrated_pools"], "paired tick recovery or balances differ");
    let postings = reconcile(settled, &cases, &developer, mode)?;
    ensure!(
        postings == reconcile(architect_cases[SETTLE], &architect_cases, &architect, mode)?,
        "paired assurance realized different signed postings"
    );
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &replay, cellc, DeveloperReplay::Shared)?;
    let cycles = settled["node_admission"]["signed_node_execution"]["aggregate_cycles"].as_u64().context("missing cycles")?;
    Ok((postings, json!({"cycles":cycles,"signed_bytes":settled["transaction_bytes"],"witness_bytes":settled["witness_bytes"]})))
}

pub fn compare(developer: &Path, architect: &Path, complete_dev: &Path, complete_arc: &Path, cellc: &Path) -> Result<()> {
    let report = read_report(&developer.join("finance-node-report.json"))?;
    let (first, second) = match report["selected_lane"].as_str() {
        Some("concentrated-multi-batch") => ("concentrated-multi-batch", "concentrated-multi-batch-replay"),
        Some("concentrated-multi-claim-batch") => ("concentrated-multi-claim-batch", "concentrated-multi-claim-batch-replay"),
        Some("concentrated-multi-position-batch") => ("concentrated-multi-position-batch", "concentrated-multi-position-batch-replay"),
        _ => anyhow::bail!("expected a partitioned multi-pool settlement lane"),
    };
    let (partitioned, partitioned_metrics) = check(developer, architect, first, cellc)?;
    let (complete, complete_metrics) = check(complete_dev, complete_arc, second, cellc)?;
    ensure!(partitioned == complete, "receipt architectures realized different signed postings");
    println!("{}", json!({"partitioned":partitioned_metrics,"complete":complete_metrics}));
    Ok(())
}
