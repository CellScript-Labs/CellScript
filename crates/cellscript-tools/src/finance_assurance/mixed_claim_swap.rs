//! Independently reconcile the mixed signed transaction's two funding sources.

use super::*;

const SERIAL_CLAIM: &str = "mixed-claim-swap-sequential-claim";
const SERIAL_WALLET: &str = "mixed-claim-swap-sequential-wallet";
const ATOMIC: &str = "mixed-claim-swap-atomic";
const WALLET_PAYOUT: u128 = 276;

fn wallet(case: &Value, lock: &LockMetadata, atomic: bool) -> Result<(packed::Script, Value)> {
    let tx = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    let raw = tx.raw();
    let [ib, ob] = if atomic { [6, 7] } else { [0, 0] };
    let outputs = raw.outputs();
    let data = raw.outputs_data();
    ensure!(raw.inputs().len() == ib + 7 && outputs.len() == ob + 7 && data.len() == outputs.len(), "unexpected wallet role counts");
    let at = |index| outputs.get(index).context("missing wallet output");
    let datum = |index| data.get(index).context("missing wallet output data").map(|bytes| bytes.raw_data());
    let (pool, before) = input(case, &tx, ib)?;
    let next = at(ob)?;
    let after = datum(ob)?;
    ensure!(
        before.len() == 264
            && after.len() == 264
            && pool == next
            && before[..208] == after[..208]
            && u64::from_le_bytes(before[256..264].try_into()?).checked_add(1)
                == Some(u64::from_le_bytes(after[256..264].try_into()?)),
        "wallet pool identity or revision differs"
    );
    let (funding, funding_data) = input(case, &tx, ib + 3)?;
    let owner = funding.lock();
    ensure!(
        funding.type_().is_none() && funding_data.is_empty() && funding == at(ob + 5)? && datum(ob + 5)?.is_empty(),
        "wallet capacity funding differs from its change"
    );
    let (fee, fee_data) = input(case, &tx, ib + 6)?;
    let fee_change = at(ob + 6)?;
    ensure!(
        fee.type_().is_none()
            && fee_data.is_empty()
            && fee.lock() == fee_change.lock()
            && fee_change.type_().is_none()
            && datum(ob + 6)?.is_empty()
            && fee.lock() != owner,
        "wallet holder funded an unrelated fee or received its change"
    );
    if atomic {
        let (claim, _) = input(case, &tx, 2)?;
        let (claim_pool, _) = input(case, &tx, 3)?;
        ensure!(
            claim.lock() == fee.lock() && claim_pool.type_() != pool.type_(),
            "mixed settlement must use distinct owners and pools"
        );
    }
    let signature = |index| -> Result<packed::WitnessArgs> {
        let bytes = tx.witnesses().get(index).context("missing wallet witness")?.raw_data();
        Ok(packed::WitnessArgs::from_slice(&bytes)?)
    };
    ensure!(
        signature(ib + 3)?.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65),
        "wallet funding lacks an owner signature"
    );
    let expected_witness = lock.entry_witness_args(&[
        Arg::U64(11),
        Arg::U64(ib as u64),
        Arg::U64(ob as u64),
        Arg::U128(WALLET_PAYOUT),
        Arg::U128(MAXIMUM_INPUT),
        Arg::U128(0),
        Arg::U128(0),
        Arg::U128(0),
        Arg::Hash(owner.calc_script_hash().unpack()),
    ])?;
    ensure!(
        signature(ib)?.input_type().to_opt().context("missing wallet pool command")?.raw_data().as_ref() == expected_witness,
        "signed wallet command does not bind its owner, coordinates and limit"
    );
    let gross = exact_output_debit(&before, 1, WALLET_PAYOUT)?;
    let reserves = [amount(&after, 208)?, amount(&after, 224)?];
    let lp_supply = amount(&before, 240)?;
    let pool_hash = pool.type_().to_opt().context("missing wallet pool Type")?.calc_script_hash();
    let controller = pool.lock().calc_script_hash();
    let mut balances = [0; 2];
    let mut capacities = [0; 3];
    capacities[2] = u64::from(funding.capacity());
    for (index, balance) in balances.iter_mut().enumerate() {
        let (prior, prior_data) = input(case, &tx, ib + 4 + index)?;
        let (reserve, prior_reserve) = input(case, &tx, ib + 1 + index)?;
        let next_reserve = at(ob + 1 + index)?;
        let next_reserve_data = datum(ob + 1 + index)?;
        let actual = at(ob + 3 + index)?;
        let next_data = datum(ob + 3 + index)?;
        let asset_type = prior.type_().to_opt().context("missing wallet asset Type")?;
        let range = 32 + 32 * index..64 + 32 * index;
        let asset_hash = asset_type.calc_script_hash();
        ensure!(
            prior == actual
                && prior.lock() == owner
                && asset_hash.as_slice() == &before[range]
                && prior_data.len() == 16
                && next_data.len() == 16,
            "wallet Cell has changed owner, Type, width or capacity"
        );
        ensure!(
            reserve == next_reserve
                && reserve.type_() == prior.type_()
                && prior_reserve.len() == 112
                && next_reserve_data.len() == 112
                && prior_reserve[16..] == next_reserve_data[16..]
                && &prior_reserve[16..48] == pool_hash.as_slice()
                && &prior_reserve[48..80] == controller.as_slice()
                && &prior_reserve[80..112] == asset_hash.as_slice(),
            "reserve Cell differs from the wallet pool and asset commitment"
        );
        let opening = amount(&prior_data, 0)?;
        ensure!(opening == [25, 600][index], "unexpected opening wallet balance");
        *balance = amount(&next_data, 0)?;
        capacities[index] = u64::from(actual.capacity());
        let reserve_before = amount(&before, 208 + 16 * index)?;
        let closing =
            if index == 0 { opening + WALLET_PAYOUT } else { opening.checked_sub(gross).context("wallet cannot fund the trade")? };
        ensure!(
            *balance == closing
                && reserve_before == amount(&prior_reserve, 0)?
                && reserves[index] == amount(&next_reserve_data, 0)?
                && reserve_before + opening == reserves[index] + closing,
            "wallet and pool quantities do not conserve the actual asset"
        );
    }
    ensure!(amount(&after, 240)? == lp_supply, "wallet swap changed LP supply");
    Ok((owner, json!({"balances":balances,"capacities":capacities,"reserves":reserves,"lp_supply":lp_supply})))
}

fn fee_owner(case: &Value) -> Result<packed::Script> {
    let tx = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    let raw = tx.raw();
    let count = raw.inputs().len();
    ensure!(count != 0, "no fee input");
    let mut inputs = 0u128;
    for index in 0..count {
        let (cell, _) = input(case, &tx, index)?;
        inputs += u128::from(u64::from(cell.capacity()));
    }
    let outputs = raw.outputs().into_iter().map(|cell| u128::from(u64::from(cell.capacity()))).sum::<u128>();
    ensure!(inputs.checked_sub(outputs) == Some(u128::from(FEE)), "signed mixed swap does not pay the declared fee");
    let (payer, _) = input(case, &tx, count - 1)?;
    Ok(payer.lock())
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
    let metadata: CompileMetadata = serde_json::from_slice(&fs::read(developer_dir.join("artifacts/pool.elf.meta.json"))?)?;
    let lock = metadata.locks.iter().find(|entry| entry.name == "verify").context("missing pool Lock metadata")?;
    let mut bundles = Vec::new();
    let mut committed = BTreeMap::new();
    let mut rejected = BTreeSet::new();
    let mut reconciled = None;
    let mut opens = 0;
    let recipe_source = "finance_node/recipe_builder.rs";
    let has_recipe = [developer, architect].iter().any(|run| run["application_compiled_source_hashes"][recipe_source].is_string());
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("missing mixed swap case")?;
        let has_bundle = compare_case(dev, arc, name)?;
        if has_bundle {
            bundles.push(dev);
        }
        match name {
            "claim-swap-initialise-and-provide" => {
                ensure!(has_bundle, "missing funded genesis bundle");
                opens += 1;
            }
            SERIAL_CLAIM | SERIAL_WALLET | ATOMIC => {
                ensure!(
                    has_bundle && dev["capacity"]["fee_shannons"] == FEE && committed.insert(name, dev).is_none(),
                    "missing or duplicate mixed swap commit"
                );
                if has_recipe {
                    compare_recipe(dev, arc, name, usize::from(name != SERIAL_WALLET), 1 + usize::from(name == ATOMIC))?;
                }
            }
            "mixed-claim-swap-reconciled" => {
                ensure!(
                    dev == arc && dev["status"] == "matched" && reconciled.replace(dev).is_none(),
                    "invalid mixed swap reconciliation"
                );
            }
            _ => {}
        }
        let rejection = match name {
            "mixed-claim-swap-rejects-wallet-cap" => Some(("pool", "Inputs[6].Lock", 5)),
            "mixed-claim-swap-rejects-redirected-wallet-output" => Some(("pool", "Inputs[6].Lock", 47)),
            "mixed-claim-swap-rejects-redirected-claim" => Some(("claims", "Inputs[0].Type", 47)),
            _ => None,
        };
        if let Some((verifier, source, exit)) = rejection {
            for report in [dev, arc] {
                check_rejection(report, verifier, source, exit)?;
            }
            ensure!(rejected.insert(name), "duplicate mixed swap rejection");
        }
    }
    ensure!(opens == 4 && rejected.len() == 3, "missing funded genesis or ownership and spend-limit evidence");
    let serial_claim = committed.get(SERIAL_CLAIM).context("missing serial Claim trade")?;
    let serial_wallet = committed.get(SERIAL_WALLET).context("missing serial wallet trade")?;
    let atomic = committed.get(ATOMIC).context("missing atomic mixed trade")?;
    let (serial_owner, serial_balance) = wallet(serial_wallet, lock, false)?;
    let (atomic_owner, atomic_balance) = wallet(atomic, lock, true)?;
    let serial_claim_tx = packed::Transaction::from_slice(&hex_field(serial_claim, "transaction")?)?;
    let (claim, _) = input(serial_claim, &serial_claim_tx, 2)?;
    ensure!(atomic_owner == serial_owner, "wallet owner differs across mixed swap plans");
    for case in [serial_claim, serial_wallet, atomic] {
        ensure!(fee_owner(case)? == claim.lock(), "fee payer differs across mixed swap plans");
    }
    let serial = [settlement(serial_claim, lock, &[0], false)?.remove(0), serial_balance];
    let combined = [settlement(atomic, lock, &[0], true)?.remove(0), atomic_balance];
    let report = reconciled.context("missing mixed accounting report")?;
    ensure!(
        serial == combined && report["atomic"] == json!(combined) && report["sequential"] == report["atomic"],
        "signed atomic and serial balances differ from the independent model"
    );
    qualify_pair(developer_dir, architect_dir, developer, architect, &bundles, cellc, DeveloperReplay::Shared)
}
