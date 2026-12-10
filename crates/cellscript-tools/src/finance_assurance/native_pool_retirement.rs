//! Reconcile signed node retirement transactions with an independent capacity model.

use super::*;
use ckb_types::{core::Capacity, packed, prelude::*};

const OPEN: &str = "native-retirement-open";
const DRAIN: &str = "native-retirement-drain";
const RELEASE: &str = "native-retirement-release";
const REINCLUDED: [&str; 2] = ["native-retirement-reinclude-drain", "native-retirement-reinclude-release"];
const REJECTIONS: [&str; 6] = [
    "native-retirement-reject-live-release",
    "native-retirement-reject-public-lp-outstanding",
    "native-retirement-reject-token-redirect",
    "native-retirement-reject-capacity-redirect",
    "native-retirement-reject-foreign-fee-funding",
    "native-retirement-reject-mismatched-fee",
];
const FEE: u128 = 100_000_000;

struct Input {
    point: packed::OutPoint,
    output: packed::CellOutput,
    data: Vec<u8>,
}

fn signed(case: &Value) -> Result<(packed::RawTransaction, Vec<Input>)> {
    let transaction = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    let raw = transaction.raw();
    let resolved = case["inputs"].as_array().context("missing retirement resolved inputs")?;
    ensure!(raw.inputs().len() == resolved.len() && raw.outputs().len() == raw.outputs_data().len(), "invalid transaction shape");
    ensure!(hex_field(case, "raw_transaction_hash")? == raw.calc_tx_hash().as_slice(), "incorrect signed transaction identity");
    let inputs = raw
        .inputs()
        .into_iter()
        .zip(resolved)
        .map(|(input, resolved)| {
            let point = packed::OutPoint::from_slice(&hex_field(resolved, "out_point")?)?;
            ensure!(input.previous_output() == point, "resolved Cell differs from signed input");
            Ok(Input {
                point,
                output: packed::CellOutput::from_slice(&hex_field(resolved, "output")?)?,
                data: hex_field(resolved, "data")?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((raw, inputs))
}

fn total(output: &packed::CellOutput) -> u128 {
    u128::from(u64::from(output.capacity()))
}

fn occupied(output: &packed::CellOutput, length: usize) -> Result<u128> {
    Ok(u128::from(output.occupied_capacity(Capacity::bytes(length)?)?.as_u64()))
}

fn amount(field: &[u8]) -> Result<u128> {
    Ok(u128::from_le_bytes(field.try_into()?))
}

fn plain(output: &packed::CellOutput, data: &[u8], owner: &packed::Script) -> bool {
    output.lock() == *owner && output.type_().is_none() && data.is_empty()
}

fn refund(tx: &packed::RawTransaction, inputs: &[Input], owner: &packed::Script) -> Result<(u128, u128)> {
    let index = tx.outputs().len().checked_sub(1).context("missing retirement refund")?;
    let output = tx.outputs().get(index).unwrap();
    let data = tx.outputs_data().get(index).unwrap().raw_data();
    ensure!(plain(&output, &data, owner) && total(&output) >= occupied(&output, 0)?, "incorrect refund owner or capacity");
    let mut funding = 0;
    for input in inputs {
        ensure!(plain(&input.output, &input.data, owner), "unrelated input funded retirement");
        funding += total(&input.output);
    }
    ensure!(funding >= FEE, "plain funding does not cover the fee");
    Ok((total(&output), funding))
}

fn check_capacity(open: &Value, drain: &Value, release: &Value, reconciliation: &Value) -> Result<()> {
    let (genesis, opening_inputs) = signed(open)?;
    ensure!(opening_inputs.len() == 4 && genesis.outputs().len() == 8, "invalid retirement genesis layout");
    let owner = opening_inputs[0].output.lock();
    let genesis_state = genesis.outputs_data().get(0).unwrap().raw_data();
    let (tx, inputs) = signed(drain)?;
    let ([pool, native, token, minimum], funding) = inputs.split_first_chunk::<4>().context("missing retirement inputs")?;
    ensure!(funding.len() == 4 && tx.outputs().len() == 3, "drain must use four owner funding Cells");
    let marker = tx.outputs().get(0).unwrap();
    let marker_data = tx.outputs_data().get(0).unwrap().raw_data();
    let payout = tx.outputs().get(1).unwrap();
    let payout_data = tx.outputs_data().get(1).unwrap().raw_data();
    ensure!(
        genesis_state.len() == 264
            && pool.data.len() == 264
            && marker_data.len() == 264
            && native.data.len() == 112
            && token.data.len() == 112
            && minimum.data.len() == 80
            && payout_data.len() == 16,
        "unexpected retirement data layout"
    );
    let prior_revision = u64::from_le_bytes(pool.data[256..].try_into()?);
    ensure!(
        genesis.outputs().get(0).as_ref() == Some(&marker)
            && marker == pool.output
            && pool.data[..208] == genesis_state[..208]
            && marker_data[..208] == pool.data[..208]
            && marker_data[208..256] == [0; 48]
            && prior_revision.checked_add(1) == Some(u64::from_le_bytes(marker_data[256..].try_into()?)),
        "retirement marker does not preserve exact identity, capacity and next revision"
    );
    for (delta, reserve) in [(1, native), (2, token)] {
        ensure!(
            reserve.point.tx_hash() == pool.point.tx_hash()
                && u32::from(pool.point.index()).checked_add(delta) == Some(u32::from(reserve.point.index())),
            "reserve is not a sibling of the sealed pool predecessor"
        );
    }
    let native_principal = amount(&pool.data[208..224])?;
    let token_amount = amount(&pool.data[224..240])?;
    let native_occupied = occupied(&native.output, native.data.len())?;
    let payout_occupied = occupied(&payout, payout_data.len())?;
    let token_type = token.output.type_().to_opt().context("token reserve has no Type")?;
    let share_type = minimum.output.type_().to_opt().context("minimum shares have no Type")?;
    ensure!(
        amount(&pool.data[240..256])? == 1_000
            && minimum.point == packed::OutPoint::new(genesis.calc_tx_hash(), 6)
            && genesis.outputs().get(6).as_ref() == Some(&minimum.output)
            && genesis.outputs_data().get(6).unwrap().raw_data() == minimum.data
            && amount(&minimum.data[..16])? == 1_000
            && minimum.output.lock().calc_script_hash().as_slice() == &pool.data[128..160]
            && share_type.calc_script_hash().as_slice() == &pool.data[96..128]
            && native_principal == amount(&native.data[..16])?
            && native.output.type_().is_none()
            && total(&native.output) == native_occupied + native_principal
            && token_amount == amount(&token.data[..16])?
            && token_amount == amount(&payout_data)?
            && token_type.calc_script_hash().as_slice() == &pool.data[64..96]
            && payout.type_().to_opt() == Some(token_type)
            && payout.lock() == owner
            && total(&payout) == payout_occupied,
        "drain changes the currency, burns the wrong shares or mixes principal with capacity"
    );
    let (drain_refund, drain_funding) = refund(&tx, funding, &owner)?;
    ensure!(
        drain_funding + native_occupied + native_principal + total(&token.output) + total(&minimum.output)
            == drain_refund + payout_occupied + FEE,
        "drain refund differs from the exact capacity model"
    );
    let (final_tx, final_inputs) = signed(release)?;
    ensure!(final_inputs.len() == 2 && final_tx.outputs().len() == 1, "release must consume only the marker and owner funding");
    ensure!(
        final_inputs[0].point == packed::OutPoint::new(tx.calc_tx_hash(), 0)
            && final_inputs[0].output == marker
            && final_inputs[0].data == marker_data,
        "release does not consume the drained marker"
    );
    let (release_refund, release_funding) = refund(&final_tx, &final_inputs[1..], &owner)?;
    ensure!(release_funding + total(&marker) == release_refund + FEE, "state deposit refund differs from the exact capacity model");
    for case in [drain, release] {
        ensure!(case["capacity"]["fee_shannons"].as_u64() == Some(FEE as u64), "reported network fee differs");
    }
    for (key, expected) in [
        ("native_principal_shannons", native_principal),
        ("token_base_units", token_amount),
        ("minimum_lp_burned", 1_000),
        ("native_reserve_occupied_shannons", native_occupied),
        ("token_reserve_capacity_shannons", total(&token.output)),
        ("minimum_share_capacity_shannons", total(&minimum.output)),
        ("token_payout_occupied_shannons", payout_occupied),
        ("marker_capacity_shannons", total(&marker)),
        ("drain_funding_shannons", drain_funding),
        ("drain_refund_shannons", drain_refund),
        ("release_refund_shannons", release_refund),
        ("fee_per_transaction_shannons", FEE),
    ] {
        ensure!(reconciliation[key].as_u64().map(u128::from) == Some(expected), "incorrect retirement accounting for {key}");
    }
    Ok(())
}

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == "native-pool-retirement", "expected native pool retirement runs");
    let mut replays = Vec::new();
    let mut transactions = BTreeMap::new();
    let mut rejected = BTreeSet::new();
    let mut reconciled = None;
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing retirement case name")?;
        for field in [
            "case",
            "status",
            "transaction",
            "inputs",
            "capacity",
            "expected_verifier_code_hashes",
            "transaction_bytes",
            "witness_bytes",
            "submitted",
        ] {
            ensure!(dev[field] == arc[field], "{name}: {field} differs across assurance modes");
        }
        for field in ["node_admission", "commitment", "observation"] {
            ensure!(execution_observation(dev[field].clone()) == execution_observation(arc[field].clone()), "{name}: {field} differs");
        }
        let bundled = compare_bundle(dev, arc, name)?;
        if [OPEN, DRAIN, RELEASE].contains(&name) || REINCLUDED.contains(&name) {
            ensure!(
                dev["status"] == "node-committed" && transactions.insert(name, [dev, arc]).is_none(),
                "{name}: missing unique commitment"
            );
            ensure!(
                bundled == [OPEN, DRAIN, RELEASE].contains(&name),
                "{name}: expected original bundle and separately replayed signature"
            );
        }
        if REJECTIONS.contains(&name) {
            ensure!(
                [dev, arc].into_iter().all(|case| {
                    case["status"] == "node-dry-run-rejected"
                        && case["submitted"] == false
                        && case["rejection_stage"] == "actual-node-script-execution"
                        && case["expected_verifier_code_hashes"].as_array().is_some_and(|hashes| {
                            hashes.as_slice() == std::slice::from_ref(&developer["protocol_elf_hashes"]["native-pool-retirement"])
                        })
                }) && rejected.insert(name),
                "{name}: missing exact policy rejection"
            );
        }
        if name == "native-retirement-reconciliation" {
            ensure!(reconciled.replace([dev, arc]).is_none(), "duplicate retirement reconciliation");
        }
        if bundled {
            replays.push(dev);
        }
    }
    ensure!(rejected.len() == REJECTIONS.len() && transactions.len() == 5, "incomplete committed or rejected retirement cases");
    for (mode, summary) in reconciled.context("missing retirement rollback reconciliation")?.into_iter().enumerate() {
        ensure!(
            summary["status"] == "matched" && summary["restored_input_count"] == 9 && summary["final_state_absent"] == true,
            "incomplete rollback restoration or retirement"
        );
        for (name, repeated, field) in [(DRAIN, REINCLUDED[0], "drain_block_hash"), (RELEASE, REINCLUDED[1], "release_block_hash")] {
            let first = transactions[name][mode];
            let again = transactions[repeated][mode];
            let old = &first["commitment"]["block_hash"];
            let new = &again["commitment"]["block_hash"];
            ensure!(
                first["transaction"] == again["transaction"]
                    && first["inputs"] == again["inputs"]
                    && old.is_string()
                    && new.is_string()
                    && old != new
                    && summary["original"][field] == *old
                    && summary["reincluded"][field] == *new,
                "{name}: rollback and re-inclusion do not preserve exact signed bytes and predecessors"
            );
        }
        check_capacity(transactions[OPEN][mode], transactions[DRAIN][mode], transactions[RELEASE][mode], summary)?;
    }
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &replays, cellc, DeveloperReplay::Shared)
}
