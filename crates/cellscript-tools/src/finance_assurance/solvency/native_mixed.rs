//! Check the two native trade legs directly against the signed Cells.

mod recovery;

use super::*;
use accounts::{asset_amount, occupied};
use cellscript::{CompileMetadata, EntryWitnessArg as Arg, LockMetadata};

const CLAIM: &str = "native-mixed-sequential-claim";
const WALLET: &str = "native-mixed-sequential-wallet";
const ATOMIC: &str = "native-mixed-atomic";
const SWEEP: &str = "native-mixed-sequential-sweep";
const CLAIM_LIMIT: u128 = 12_000;
const CLAIM_PAYOUT: u128 = 1_000_000_000;
const WALLET_LIMIT: u128 = 800_000_000;
const WALLET_PAYOUT: u128 = 5_000;

fn wide(data: &[u8], offset: usize) -> Result<u128> {
    reserve_amount(data.get(offset..).context("missing amount at the selected Cell field")?)
}

fn native_principal(cell: &Cell, owner: &packed::Script) -> Result<u128> {
    ensure!(cell.0.lock() == *owner && cell.0.type_().is_none() && cell.1.is_empty(), "native payment differs from its owner");
    Ok(capacity(cell) - occupied(cell)?)
}

fn gross_for_output(reserves: [u128; 2], side: usize, fee: u128, desired: u128, maximum: u128) -> Result<u128> {
    ensure!(
        reserves.into_iter().all(|amount| (1..=MAX_AMOUNT).contains(&amount))
            && fee <= 1_000
            && (1..reserves[1 - side]).contains(&desired),
        "native pool quote is outside its numeric domain"
    );
    let forward = |input: u128| {
        let weighted = input * (10_000 - fee);
        weighted * reserves[1 - side] / (10_000 * reserves[side] + weighted)
    };
    ensure!(forward(maximum) >= desired, "signed cap does not fund the requested exact output");
    let (mut lower, mut upper) = (1, maximum);
    while lower < upper {
        let midpoint = lower + (upper - lower) / 2;
        if forward(midpoint) < desired {
            lower = midpoint + 1;
        } else {
            upper = midpoint;
        }
    }
    Ok(lower)
}

struct Trade {
    debit: u128,
    reserves: [u128; 2],
    shares: u128,
}

fn verify_pool(inputs: &[Cell], outputs: &[Cell], side: usize, desired: u128, maximum: u128, token: &packed::Script) -> Result<Trade> {
    let [pool, native, typed] = inputs else { anyhow::bail!("unexpected native pool input slots") };
    let [next, next_native, next_typed] = outputs else { anyhow::bail!("unexpected native pool output slots") };
    ensure!(
        pool.0 == next.0
            && pool.1.len() == 264
            && next.1.len() == 264
            && pool.1[..208] == next.1[..208]
            && pool.1[32..64] == [0; 32]
            && &pool.1[64..96] == token.calc_script_hash().as_slice()
            && word(&pool.1, 256)?.checked_add(1) == Some(word(&next.1, 256)?),
        "native pool identity, assets or revision changed"
    );
    let prior = [wide(&pool.1, 208)?, wide(&pool.1, 224)?];
    let debit = gross_for_output(prior, side, word(&pool.1, 192)?.into(), desired, maximum)?;
    let mut reserves = prior;
    reserves[side] += debit;
    reserves[1 - side] -= desired;
    let shares = wide(&pool.1, 240)?;
    ensure!(
        [wide(&next.1, 208)?, wide(&next.1, 224)?] == reserves && shares == wide(&next.1, 240)?,
        "native pool successor differs from independently priced state"
    );
    for (before, after, opening, closing) in [(native, next_native, prior[0], reserves[0]), (typed, next_typed, prior[1], reserves[1])]
    {
        ensure!(
            before.1.len() == 112
                && after.1.len() == 112
                && before.1[16..] == after.1[16..]
                && before.0.lock() == after.0.lock()
                && before.0.type_() == after.0.type_()
                && asset_amount(before)? == opening
                && asset_amount(after)? == closing,
            "native pool custody Cells diverge from the physical reserves"
        );
    }
    ensure!(
        native.0.type_().is_none()
            && typed.0.type_().to_opt().as_ref() == Some(token)
            && capacity(native) == occupied(native)? + prior[0]
            && capacity(next_native) == occupied(next_native)? + reserves[0]
            && capacity(typed) == capacity(next_typed),
        "native principal, storage or typed reserve capacity differs"
    );
    Ok(Trade { debit, reserves, shares })
}

fn verify_claim(inputs: &[Cell], outputs: &[Cell], cap: u128, close: bool, desired: u128) -> Result<Value> {
    let [vault, backing, ticket, _, _, _, storage, funding] = inputs else { anyhow::bail!("incorrect native Claim input roles") };
    let [next_vault, next_backing, payout, refund, _, _, _, change] = outputs else {
        anyhow::bail!("incorrect native Claim output roles")
    };
    let token = backing.0.type_().to_opt().context("missing vault backing asset")?;
    let owner = ticket.0.lock();
    ensure!(
        native_principal(storage, &owner)? == 0
            && native_principal(payout, &owner)? == desired
            && occupied(storage)? == occupied(payout)?
            && native_principal(funding, &owner)? == native_principal(change, &owner)?,
        "native payout storage or holder change differs"
    );
    let trade = verify_pool(&inputs[3..6], &outputs[4..7], 1, desired, cap, &token)?;
    let opening = asset_amount(ticket)?;
    let residual = opening.checked_sub(trade.debit).context("Claim cannot fund exact output")?;
    let correct_refund = if close {
        opening == cap && residual == 0 && refund.0.type_().is_none() && refund.1.is_empty()
    } else {
        refund.0.type_() == ticket.0.type_() && asset_amount(refund)? == residual
    };
    ensure!(
        ticket.0.lock() == refund.0.lock()
            && capacity(ticket) == capacity(refund)
            && correct_refund
            && vault.0 == next_vault.0
            && vault.1.len() == 88
            && next_vault.1.len() == 88
            && vault.1[..64] == next_vault.1[..64]
            && &vault.1[32..64] == token.calc_script_hash().as_slice()
            && word(&vault.1, 80)?.checked_add(1) == Some(word(&next_vault.1, 80)?)
            && wide(&vault.1, 64)? == opening
            && wide(&next_vault.1, 64)? == residual
            && backing.0 == next_backing.0
            && asset_amount(backing)? == opening
            && asset_amount(next_backing)? == residual,
        "Claim refund and vault backing differ from the signed sale"
    );
    Ok(json!({"debit":trade.debit,"payout":desired,"remaining_claim":residual,"claim_capacity":capacity(ticket),
        "vault_supply":residual,"change":capacity(change),"reserves":trade.reserves,"lp_supply":trade.shares}))
}

fn verify_wallet(inputs: &[Cell], outputs: &[Cell]) -> Result<Value> {
    let [_, _, _, funding, native, tokens] = inputs else { anyhow::bail!("incorrect native wallet input roles") };
    let [_, _, _, next_native, next_tokens, change] = outputs else { anyhow::bail!("incorrect native wallet output roles") };
    let token = tokens.0.type_().to_opt().context("missing wallet token Type")?;
    let owner = tokens.0.lock();
    let trade = verify_pool(&inputs[..3], &outputs[..3], 0, WALLET_PAYOUT, WALLET_LIMIT, &token)?;
    let expected = [
        native_principal(native, &owner)?.checked_sub(trade.debit).context("wallet principal cannot fund exact output")?,
        asset_amount(tokens)? + WALLET_PAYOUT,
    ];
    ensure!(
        tokens.0 == next_tokens.0
            && native_principal(next_native, &owner)? == expected[0]
            && occupied(native)? == occupied(next_native)?
            && asset_amount(next_tokens)? == expected[1]
            && native_principal(funding, &owner)? == native_principal(change, &owner)?,
        "native wallet closing amounts or storage differ"
    );
    Ok(json!({"debit":trade.debit,"payout":WALLET_PAYOUT,"wallet":expected,"reserves":trade.reserves,"lp_supply":trade.shares}))
}

fn witness(
    tx: &packed::Transaction,
    lock: &LockMetadata,
    slot: usize,
    [input, output]: [usize; 2],
    claim: bool,
    owner: &packed::Script,
    [desired, claim_cap]: [u128; 2],
) -> Result<()> {
    let mode = if claim { 8 } else { 10 };
    let [a, b] = if claim { [desired, claim_cap] } else { [WALLET_LIMIT, WALLET_PAYOUT] };
    let payload = lock.entry_witness_args(&[
        Arg::U64(mode),
        Arg::U64(input as u64),
        Arg::U64(output as u64),
        Arg::U128(a),
        Arg::U128(b),
        Arg::U128(0),
        Arg::U128(0),
        Arg::U128(0),
        Arg::Hash(if claim { [0; 32] } else { owner.calc_script_hash().unpack() }),
    ])?;
    let entry = super::super::ordered_settlement::witness(tx, input)?;
    let signature = super::super::ordered_settlement::witness(tx, slot)?;
    ensure!(
        entry.input_type().to_opt().is_some_and(|bytes| bytes.raw_data().as_ref() == payload)
            && signature.lock().to_opt().is_some_and(|bytes| bytes.raw_data().len() == 65),
        "native command differs from its signed mode, coordinates, limit or owner"
    );
    Ok(())
}

fn verify_sweeps(
    tx: &packed::Transaction,
    [input, output]: [usize; 2],
    inputs: &[Cell],
    outputs: &[Cell],
    owners: &[packed::Script; 2],
    token: &packed::Script,
) -> Result<[Value; 2]> {
    let raw = tx.raw();
    let review = |index: usize, owner: &packed::Script| -> Result<_> {
        let start = input + index * 3;
        let end = output + index * 2;
        let opening = &inputs[start..start + 3];
        let typed = &outputs[end];
        let change = &outputs[end + 1];
        let points = raw.inputs().into_iter().skip(start).take(3).map(|cell| cell.previous_output()).collect::<Vec<_>>();
        ensure!(points.windows(2).all(|pair| pair[0].as_slice() < pair[1].as_slice()), "noncanonical sweep input order");
        let mut amounts = Vec::new();
        let mut native_inputs = 0;
        for cell in opening {
            ensure!(cell.0.lock() == *owner, "sweep consumed another owner's Cell");
            if cell.0.type_().is_some() {
                ensure!(cell.0.type_().to_opt().as_ref() == Some(token) && cell.1.len() == 16, "sweep used a different asset");
                amounts.push(asset_amount(cell)?);
            } else {
                ensure!(native_principal(cell, owner)? == 2_000_000_000, "sweep native opening principal differs");
                native_inputs += 1;
            }
        }
        amounts.sort_unstable();
        let tokens = amounts.iter().sum::<u128>();
        let principal = native_principal(change, owner)?;
        ensure!(
            amounts == [35, 65]
                && native_inputs == 1
                && typed.0.lock() == *owner
                && typed.0.type_().to_opt().as_ref() == Some(token)
                && typed.1.len() == 16
                && asset_amount(typed)? == tokens
                && capacity(typed) == occupied(typed)?
                && opening.iter().map(capacity).sum::<u128>() == capacity(typed) + capacity(change)
                && principal >= 100_000_000_000,
            "sweep changed an asset amount, capacity, owner or output floor"
        );
        let signature_index = if input == 0 {
            start
        } else if index == 0 {
            2
        } else {
            11
        };
        ensure!(
            super::super::ordered_settlement::witness(tx, signature_index)?
                .lock()
                .to_opt()
                .is_some_and(|lock| lock.raw_data().len() == 65),
            "missing sweep owner signature"
        );
        Ok(json!({"native":principal,"tokens":tokens}))
    };
    Ok([review(0, &owners[0])?, review(1, &owners[1])?])
}

pub(super) fn check(directory: &Path, developer: &Value, architect: &Value, rejected: &[Value]) -> Result<Value> {
    let recovery = developer["selected_lane"] == "native-mixed-sweep-recovery";
    let close = recovery || developer["selected_lane"] == "native-mixed-claim-sweep";
    let route = developer["selected_lane"] == "claim-native-route";
    let schema = if route {
        "cellscript-claim-native-route-v1"
    } else if close {
        "cellscript-native-mixed-sweep-v1"
    } else {
        "cellscript-native-mixed-swap-v1"
    };
    let metadata: CompileMetadata = serde_json::from_slice(&fs::read(directory.join("artifacts/pool.elf.meta.json"))?)?;
    let lock = metadata.locks.first().context("missing pool Lock witness metadata")?;
    let recipe_source = "finance_node/native_mixed_recipe.rs";
    let has_recipe = [developer, architect].iter().any(|run| run["application_compiled_source_hashes"][recipe_source].is_string());
    let extract = |name: &str| -> Result<_> {
        let case = developer["cases"]
            .as_array()
            .context("missing signed cases")?
            .iter()
            .find(|case| case["case"] == name && case["status"] == "node-committed")
            .with_context(|| format!("missing {name}"))?;
        if has_recipe {
            let other = architect["cases"]
                .as_array()
                .context("missing Architect signed cases")?
                .iter()
                .find(|case| case["case"] == name && case["status"] == "node-committed")
                .with_context(|| format!("missing Architect {name}"))?;
            let (claims, pools) = match name {
                CLAIM => (1, 1),
                WALLET => (0, 1),
                SWEEP => (0, 0),
                _ => (1, 2),
            };
            super::super::claim_swap_batch::compare_recipe(case, other, name, claims, pools)?;
        }
        let tx = signed(case)?;
        let raw = tx.raw();
        let inputs = observed_inputs(&raw, case)?;
        let outputs = (0..raw.outputs().len()).map(|index| output(&raw, index)).collect::<Result<Vec<_>>>()?;
        let [input_count, output_count] = match name {
            CLAIM => [9, 9],
            WALLET => [7, 7],
            SWEEP => [7, 5],
            _ if close => [21, 19],
            _ => [15, 15],
        };
        ensure!(inputs.len() == input_count && outputs.len() == output_count, "{name}: incorrect native trade role count");
        let sponsor = inputs[input_count - 1].0.lock();
        let sponsor_debit = native_principal(&inputs[input_count - 1], &sponsor)?
            .checked_sub(native_principal(&outputs[output_count - 1], &sponsor)?)
            .context("negative sponsor fee")?;
        ensure!(sponsor_debit == 100_000_000, "fee must come entirely from the sponsor");
        Ok((tx, inputs, outputs, sponsor))
    };
    let (claim_tx, ci, co, cs) = extract(CLAIM)?;
    let (wallet_tx, wi, wo, ws) = extract(WALLET)?;
    let (atomic_tx, ai, ao, sponsor) = extract(ATOMIC)?;
    let claim_cap = if close { asset_amount(&ci[2])? } else { CLAIM_LIMIT };
    ensure!((1..=CLAIM_LIMIT).contains(&claim_cap), "closing Claim exceeds the authorized cap");
    let owners = [ci[2].0.lock(), wi[3].0.lock()];
    ensure!(
        (owners[0] == owners[1]) == route
            && owners.iter().all(|owner| owner != &sponsor)
            && cs == sponsor
            && ws == sponsor
            && ai[2].0.lock() == owners[0]
            && ai[11].0.lock() == owners[1]
            && ai[3].0.type_() != ai[8].0.type_(),
        "native composition differs in owner scope, pool identity or fee sponsor"
    );
    // Derive the required native bridge from the signed second pool using
    // the independent integer search, before interpreting the first hop.
    let sequential_wallet = verify_wallet(&wi[..6], &wo[..6])?;
    let atomic_wallet = verify_wallet(&ai[8..14], &ao[8..14])?;
    let desired = if route {
        ensure!(ci[1].0.type_() != wi[5].0.type_() && ai[1].0.type_() != ai[13].0.type_(), "route endpoints must be distinct");
        let debit = u128::from(atomic_wallet["debit"].as_u64().context("missing native route debit")?);
        ensure!(sequential_wallet["debit"] == json!(debit), "route repriced the second hop");
        ensure!(
            native_principal(&ao[2], &owners[0])? == debit
                && native_principal(&ao[11], &owners[0])?.checked_add(debit) == Some(native_principal(&ai[12], &owners[0])?),
            "prefunded native principal was not restored to the holder"
        );
        debit
    } else {
        CLAIM_PAYOUT
    };
    let limits = [desired, claim_cap];
    witness(&claim_tx, lock, 2, [3, 4], true, &owners[0], limits)?;
    witness(&wallet_tx, lock, 3, [0, 0], false, &owners[1], limits)?;
    witness(&atomic_tx, lock, 2, [3, 4], true, &owners[0], limits)?;
    // With one owner both sets of funding inputs belong to one Lock group.
    witness(&atomic_tx, lock, if route { 2 } else { 11 }, [8, 8], false, &owners[1], limits)?;
    ensure!(
        rejected
            .iter()
            .map(|case| case["case"].as_str())
            .eq([Some("native-mixed-rejects-wallet-cap"), Some("native-mixed-rejects-redirected-claim-refund"),]),
        "native composition lacks both signed rejection cases"
    );
    let sequential = [verify_claim(&ci[..8], &co[..8], claim_cap, close, desired)?, sequential_wallet];
    let atomic = [verify_claim(&ai[..8], &ao[..8], claim_cap, close, desired)?, atomic_wallet];
    ensure!(sequential == atomic, "atomic native outcomes differ from the signed sequential outcomes");
    for (serial, combined) in [(&ci[3], &ai[3]), (&wi[0], &ai[8])] {
        ensure!(
            serial.1[32..96] == combined.1[32..96]
                && serial.1[160..200] == combined.1[160..200]
                && serial.1[208..] == combined.1[208..]
                && serial.0.lock().code_hash() == combined.0.lock().code_hash(),
            "native trade paths started from different assets, fees, liquidity or verifier code"
        );
    }
    let swept = if close {
        let (staged, si, so, sweep_sponsor) = extract(SWEEP)?;
        ensure!(sweep_sponsor == sponsor, "staged sweep substituted its fee sponsor");
        let token = wi[5].0.type_().to_opt().context("missing wallet trade token")?;
        let staged = verify_sweeps(&staged, [0, 0], &si, &so, &owners, &token)?;
        let swept = verify_sweeps(&atomic_tx, [14, 14], &ai, &ao, &owners, &token)?;
        ensure!(staged == swept, "staged and atomic sweeps differ");
        Some(swept)
    } else {
        None
    };
    for report in [developer, architect] {
        let cases = report["cases"].as_array().context("missing native case observations")?;
        for (name, verifier, source, exit) in [
            ("native-mixed-rejects-wallet-cap", "pool", "Inputs[8].Lock", 5),
            ("native-mixed-rejects-redirected-claim-refund", "claims", "Inputs[0].Type", 47),
        ] {
            let failure = cases.iter().find(|case| case["case"] == name).with_context(|| format!("missing {name}"))?;
            super::super::claim_swap_batch::check_rejection(failure, verifier, source, exit)?;
        }
        let observation = cases.iter().find(|case| case["case"] == "native-mixed-reconciled").context("missing native comparison")?;
        ensure!(
            observation["schema"] == schema
                && observation["claim_limit"] == json!(claim_cap)
                && observation["wallet_limit"] == json!(WALLET_LIMIT)
                && observation["sequential"] == json!(sequential)
                && observation["atomic"] == json!(atomic)
                && observation["wallet_sweeps"] == json!(swept),
            "reported native amounts differ from the signed Cells"
        );
        if close {
            ensure!(
                cases
                    .iter()
                    .any(|case| case["case"] == "native-mixed-sweep-rejects-diverted-change-before-signing"
                        && case["status"] == "matched"),
                "missing sweep recipient mutation check"
            );
        }
    }
    let mut review = json!({"sequential":sequential,"atomic":atomic,"wallet_sweeps":swept,
        "model_blake2b":hex0x(&ckb_blake2b256(include_bytes!("native_mixed.rs"))?)});
    if route {
        review["prefunded_route"] = json!({"intermediate_shannons":desired, "net_native_principal":0,
            "same_owner":true, "sponsor_fee_shannons":100_000_000, "output_units":WALLET_PAYOUT});
    }
    if recovery {
        review["recovery"] = recovery::check([developer, architect], lock, &atomic[1]["debit"])?;
    }
    Ok(review)
}
