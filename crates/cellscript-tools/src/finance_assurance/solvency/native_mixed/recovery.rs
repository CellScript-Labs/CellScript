//! Bind the retired unsigned quote and repricing to a committed pool replacement.

use super::*;

const STALE: &str = "native-mixed-stale-rebuilt";
const FUND: &str = "native-mixed-fund-competing-trades";
const COMPETING: [&str; 2] = ["native-mixed-competing-atomic", "native-mixed-competing-staged"];
const COMPETING_INPUT: u128 = 2_500_000_000;

fn case<'a>(cases: &'a [Value], name: &str, status: &str) -> Result<&'a Value> {
    let mut matching = cases.iter().filter(|case| case["case"] == name && case["status"] == status);
    let result = matching.next().with_context(|| format!("missing native recovery case {name}"))?;
    ensure!(matching.next().is_none(), "duplicate native recovery case {name}");
    Ok(result)
}

fn inputs(raw: &packed::RawTransaction, start: usize) -> Vec<packed::OutPoint> {
    raw.inputs().into_iter().skip(start).take(3).map(|input| input.previous_output()).collect()
}

fn competing(
    case: &Value,
    lock: &LockMetadata,
    wallet: &packed::RawTransaction,
    base: usize,
    owner: &packed::Script,
) -> Result<(packed::RawTransaction, Vec<Cell>)> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let live = observed_inputs(&raw, case)?;
    let replacement = (0..3).map(|slot| packed::OutPoint::new(raw.calc_tx_hash(), slot)).collect::<Vec<_>>();
    let sponsor = live.get(3).context("missing competing signer")?.0.lock();
    let entry = lock.entry_witness_args(&[
        Arg::U64(1),
        Arg::U64(0),
        Arg::U64(0),
        Arg::U128(COMPETING_INPUT),
        Arg::U128(0),
        Arg::U128(0),
        Arg::U128(0),
        Arg::U128(1),
        Arg::Hash(sponsor.calc_script_hash().unpack()),
    ])?;
    let witness = crate::finance_assurance::ordered_settlement::witness(&tx, 0)?;
    ensure!(
        live.len() == 6
            && raw.outputs().len() == 6
            && &sponsor != owner
            && live[4].0.lock() == sponsor
            && live[5].0.lock() == sponsor
            && witness.input_type().to_opt().is_some_and(|bytes| bytes.raw_data().as_ref() == entry)
            && inputs(wallet, base) == replacement,
        "competing native trade did not replace the wallet pool under its own funding and order"
    );
    Ok((raw, live))
}

fn unsigned_roles(old: &packed::Transaction, rebuilt: &packed::Transaction) -> Result<()> {
    let before = old.raw();
    let after = rebuilt.raw();
    ensure!(
        before.inputs().len() == 21
            && after.inputs().len() == 21
            && before.outputs().len() == 19
            && after.outputs().len() == 19
            && before.outputs_data().len() == 19
            && after.outputs_data().len() == 19
            && before.version() == after.version()
            && before.cell_deps().as_slice() == after.cell_deps().as_slice()
            && before.header_deps().as_slice() == after.header_deps().as_slice()
            && before
                .inputs()
                .into_iter()
                .zip(after.inputs())
                .enumerate()
                .all(|(i, (a, b))| { a.since() == b.since() && ((8..11).contains(&i) || a.previous_output() == b.previous_output()) }),
        "retired native quote changed a dependency, owner input or fee input"
    );
    for i in 0..19 {
        let (a, b) = (output(&before, i)?, output(&after, i)?);
        let unchanged = if (8..12).contains(&i) { a.0.lock() == b.0.lock() && a.0.type_() == b.0.type_() } else { a == b };
        ensure!(unchanged, "retired native quote changed approved output {i}");
    }

    let arguments = |tx: &packed::Transaction, i| -> Result<_> {
        match tx.witnesses().get(i).map(|item| item.raw_data()).filter(|bytes| !bytes.is_empty()) {
            Some(bytes) => Ok(packed::WitnessArgs::from_slice(&bytes)?),
            None => Ok(packed::WitnessArgs::default()),
        }
    };
    for i in 0..old.witnesses().len().max(rebuilt.witnesses().len()) {
        let (a, b) = (arguments(old, i)?, arguments(rebuilt, i)?);
        ensure!(
            a.lock().is_none()
                && a.input_type().as_slice() == b.input_type().as_slice()
                && a.output_type().as_slice() == b.output_type().as_slice(),
            "retired quote was signed or changed witness arguments at slot {i}"
        );
    }
    Ok(())
}

fn check_tips(cases: &[Value], record: &Value) -> Result<()> {
    let commit = |name| -> Result<_> { Ok(&case(cases, name, "node-committed")?["commitment"]) };
    let funded = commit(FUND)?;
    let atomic_race = commit(COMPETING[0])?;
    let staged_race = commit(COMPETING[1])?;
    let final_atomic = commit(ATOMIC)?;
    let height = |value: &Value| super::super::number(&value["block_number"]);
    let old = &record["old_tip"];
    let new = &record["new_tip"];
    let old_height = super::super::number(&old["height"])?;
    let new_height = super::super::number(&new["height"])?;
    ensure!(
        hex_field(old, "hash")?.len() == 32
            && hex_field(new, "hash")?.len() == 32
            && old["hash"] != new["hash"]
            && height(funded)? <= old_height
            && old_height < height(atomic_race)?
            && height(atomic_race)? <= height(staged_race)?
            && height(staged_race)? <= new_height
            && new_height < height(final_atomic)?,
        "native recovery quotes do not bracket the competing pool replacements"
    );
    for (tip, block) in [(old, funded), (new, staged_race)] {
        if super::super::number(&tip["height"])? == height(block)? {
            ensure!(tip["hash"] == block["block_hash"], "quote tip differs from the committed block at the same height");
        }
    }
    Ok(())
}

pub(super) fn check([developer, architect]: [&Value; 2], lock: &LockMetadata, debit: &Value) -> Result<Value> {
    let dev = developer["cases"].as_array().context("missing Developer native recovery history")?;
    let arc = architect["cases"].as_array().context("missing Architect native recovery history")?;
    let observed = case(dev, STALE, "matched")?;
    let other = case(arc, STALE, "matched")?;
    for field in [
        "abandoned",
        "abandoned_hash",
        "rebuilt_hash",
        "original_debit",
        "rebuilt_debit",
        "wallet_cap",
        "stale_rejected_before_signing",
        "tight_cap_rejected",
    ] {
        ensure!(observed[field] == other[field], "paired native recovery differs in {field}");
    }
    check_tips(dev, observed)?;
    check_tips(arc, other)?;

    let abandoned = packed::Transaction::from_slice(&hex_field(observed, "abandoned")?)?;
    let atomic_case = case(dev, ATOMIC, "node-committed")?;
    let rebuilt = signed(atomic_case)?;
    unsigned_roles(&abandoned, &rebuilt)?;
    let raw = rebuilt.raw();
    let old = abandoned.raw();
    ensure!(
        old.calc_tx_hash().as_slice() == hex_field(observed, "abandoned_hash")?
            && atomic_case["raw_transaction_hash"] == observed["rebuilt_hash"]
            && dev.iter().all(|case| case["raw_transaction_hash"] != observed["abandoned_hash"]),
        "retired quote appears in the signed history or hashes differ"
    );
    let live = observed_inputs(&raw, atomic_case)?;
    let (race, old_live) = competing(case(dev, COMPETING[0], "node-committed")?, lock, &raw, 8, &live[11].0.lock())?;
    let serial = signed(case(dev, WALLET, "node-committed")?)?.raw();
    competing(case(dev, COMPETING[1], "node-committed")?, lock, &serial, 0, &live[11].0.lock())?;
    ensure!(inputs(&old, 8) == inputs(&race, 0), "abandoned quote did not bind all three spent wallet pool Cells");

    let old_outputs = (8..14).map(|slot| output(&old, slot)).collect::<Result<Vec<_>>>()?;
    let old_inputs = [&old_live[..3], &live[11..14]].concat();
    let original = verify_wallet(&old_inputs, &old_outputs)?;
    ensure!(
        original["debit"] == observed["original_debit"]
            && debit == &observed["rebuilt_debit"]
            && super::super::number(&original["debit"])? < super::super::number(debit)?
            && u128::from(super::super::number(debit)?) <= WALLET_LIMIT
            && observed["wallet_cap"] == json!(WALLET_LIMIT)
            && observed["stale_rejected_before_signing"] == true
            && observed["tight_cap_rejected"] == true,
        "retired and rebuilt quotes do not demonstrate a repriced order under the original cap"
    );
    Ok(json!({"abandoned_hash":observed["abandoned_hash"],"rebuilt_hash":observed["rebuilt_hash"],
        "original_debit":original["debit"],"rebuilt_debit":debit,"wallet_cap":WALLET_LIMIT,
        "compiled_tips":[observed["old_tip"],observed["new_tip"]],
        "independent_tips":[other["old_tip"],other["new_tip"]],
        "model_blake2b":hex0x(&ckb_blake2b256(include_bytes!("recovery.rs"))?)}))
}
