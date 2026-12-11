//! Reconcile signed node retirement transactions with an independent capacity model.

use super::*;
use ckb_types::{core::Capacity, packed, prelude::*};

const RECIPE_SOURCE: &str = "finance_node/native_pool_retirement_recipe.rs";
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

#[derive(Debug, PartialEq, Eq)]
struct Economics {
    owner: packed::Script,
    genesis_amounts: Vec<u8>,
    state_capacity: u128,
    minimum_capacity: u128,
    native_occupied: u128,
    token_reserve_capacity: u128,
    native_principal: u128,
    token_amount: u128,
    payout_occupied: u128,
    gross_refund: u128,
    owner_funding: u128,
}

fn check_capacity(open: &Value, drain: &Value, release: Option<&Value>, reconciliation: &Value) -> Result<Economics> {
    let (genesis, opening_inputs) = signed(open)?;
    ensure!(opening_inputs.len() == 4 && genesis.outputs().len() == 8, "invalid retirement genesis layout");
    let owner = opening_inputs[0].output.lock();
    let genesis_state = genesis.outputs_data().get(0).unwrap().raw_data();
    let (tx, inputs) = signed(drain)?;
    let ([pool, native, token, minimum], funding) = inputs.split_first_chunk::<4>().context("missing retirement inputs")?;
    let payout_index = usize::from(release.is_some());
    ensure!((3..=4).contains(&funding.len()) && tx.outputs().len() == payout_index + 2, "unexpected retirement funding or outputs");
    let payout = tx.outputs().get(payout_index).unwrap();
    let payout_data = tx.outputs_data().get(payout_index).unwrap().raw_data();
    ensure!(
        genesis_state.len() == 264
            && pool.data.len() == 264
            && native.data.len() == 112
            && token.data.len() == 112
            && minimum.data.len() == 80
            && payout_data.len() == 16,
        "unexpected retirement data layout"
    );
    ensure!(
        genesis.outputs().get(0).as_ref() == Some(&pool.output) && pool.data[..208] == genesis_state[..208],
        "retirement changes identity, configuration or deposited capacity"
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
    let state_capacity = total(&pool.output);
    let deposit = if release.is_none() { state_capacity } else { 0 };
    ensure!(
        drain_funding + native_occupied + native_principal + total(&token.output) + total(&minimum.output) + deposit
            == drain_refund + payout_occupied + FEE,
        "drain refund differs from the exact capacity model"
    );
    let (release_refund, release_funding) = if let Some(release) = release {
        let marker = tx.outputs().get(0).unwrap();
        let marker_data = tx.outputs_data().get(0).unwrap().raw_data();
        let prior_revision = u64::from_le_bytes(pool.data[256..].try_into()?);
        ensure!(
            marker_data.len() == 264
                && marker == pool.output
                && marker_data[..208] == pool.data[..208]
                && marker_data[208..256] == [0; 48]
                && prior_revision.checked_add(1) == Some(u64::from_le_bytes(marker_data[256..].try_into()?)),
            "marker does not preserve exact identity, capacity and next revision"
        );
        let (final_tx, final_inputs) = signed(release)?;
        ensure!(final_inputs.len() == 2 && final_tx.outputs().len() == 1, "release must consume only the marker and owner funding");
        ensure!(
            final_inputs[0].point == packed::OutPoint::new(tx.calc_tx_hash(), 0)
                && final_inputs[0].output == marker
                && final_inputs[0].data == marker_data,
            "release does not consume the drained marker"
        );
        let (refund, funding) = refund(&final_tx, &final_inputs[1..], &owner)?;
        ensure!(funding + state_capacity == refund + FEE, "state deposit refund differs from the exact capacity model");
        ensure!(reconciliation["release_refund_shannons"].as_u64().map(u128::from) == Some(refund), "incorrect release refund");
        (refund, funding)
    } else {
        ensure!(
            payout.type_() != pool.output.type_() && reconciliation["release_refund_shannons"].is_null(),
            "atomic closure retained a pool state"
        );
        (0, 0)
    };
    for case in [drain].into_iter().chain(release) {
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
        ("marker_capacity_shannons", state_capacity - deposit),
        ("drain_funding_shannons", drain_funding),
        ("drain_refund_shannons", drain_refund),
        ("fee_per_transaction_shannons", FEE),
    ] {
        ensure!(reconciliation[key].as_u64().map(u128::from) == Some(expected), "incorrect retirement accounting for {key}");
    }
    Ok(Economics {
        owner,
        genesis_amounts: genesis_state[192..256].to_vec(),
        state_capacity,
        minimum_capacity: total(&minimum.output),
        native_occupied,
        token_reserve_capacity: total(&token.output),
        native_principal,
        token_amount,
        payout_occupied,
        gross_refund: drain_refund + release_refund + FEE * (1 + u128::from(release.is_some())),
        owner_funding: drain_funding + release_funding,
    })
}

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    verify_pair(developer_dir, architect_dir, cellc).map(|_| ())
}

fn verify_pair(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<(Value, Economics)> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    let lane = developer["selected_lane"].as_str().context("missing retirement design")?;
    let atomic = lane == "native-pool-atomic-retirement";
    ensure!(atomic || lane == "native-pool-retirement", "expected native pool retirement runs");
    let uses_recipe = developer["application_compiled_source_hashes"][RECIPE_SOURCE].is_string();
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
        if uses_recipe {
            let projection = match name {
                OPEN => Some(("initialise-pool", 1, 1)),
                DRAIN => Some((if atomic { "retire-native-pool" } else { "drain-native-pool" }, 2, 4)),
                RELEASE => Some(("release-native-pool-state", 0, 1)),
                _ => None,
            };
            if let Some((root, types, locks)) = projection {
                super::claim_swap_batch::compare_recipe(dev, arc, name, types, locks)?;
                ensure!(dev["recipe"]["definition"]["roots"] == serde_json::json!([root]), "{name}: wrong retirement Recipe root");
            }
        }
        if REJECTIONS.contains(&name) {
            let programs = if atomic
                && matches!(name, "native-retirement-reject-public-lp-outstanding" | "native-retirement-reject-foreign-fee-funding")
            {
                vec!["atomic-reserve", "atomic-lp", "atomic-minimum", lane]
            } else {
                vec![lane]
            };
            let hashes = programs.into_iter().map(|program| &developer["protocol_elf_hashes"][program]).collect::<Vec<_>>();
            ensure!(
                [dev, arc].into_iter().all(|case| {
                    case["status"] == "node-dry-run-rejected"
                        && case["submitted"] == false
                        && case["rejection_stage"] == "actual-node-script-execution"
                        && case["expected_verifier_code_hashes"]
                            .as_array()
                            .is_some_and(|actual| actual.iter().eq(hashes.iter().copied()))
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
    ensure!(
        rejected.len() == REJECTIONS.len() && transactions.len() == if atomic { 3 } else { 5 },
        "incomplete committed or rejected retirement cases"
    );
    let originals = [DRAIN, RELEASE];
    let blocks = ["drain_block_hash", "release_block_hash"];
    let mut models = Vec::new();
    for (mode, summary) in reconciled.context("missing retirement rollback reconciliation")?.into_iter().enumerate() {
        let inputs = transactions[DRAIN][mode]["inputs"].as_array().context("missing drain inputs")?.len();
        ensure!(
            summary["status"] == "matched"
                && summary["restored_input_count"] == inputs + usize::from(!atomic)
                && summary["final_state_absent"] == true,
            "incomplete rollback restoration or retirement"
        );
        for index in 0..if atomic { 1 } else { 2 } {
            let (name, repeated, field) = (originals[index], REINCLUDED[index], blocks[index]);
            let first = transactions[name][mode];
            let again = transactions[repeated][mode];
            let old = &first["commitment"]["block_hash"];
            let new = &again["commitment"]["block_hash"];
            ensure!(
                first["transaction"] == again["transaction"]
                    && first["inputs"] == again["inputs"]
                    && (!uses_recipe || first["recipe"] == again["recipe"])
                    && old.is_string()
                    && new.is_string()
                    && old != new
                    && summary["original"][field] == *old
                    && summary["reincluded"][field] == *new,
                "{name}: rollback and re-inclusion do not preserve exact signed bytes and predecessors"
            );
        }
        let release = transactions.get(RELEASE).map(|pair| pair[mode]);
        models.push(check_capacity(transactions[OPEN][mode], transactions[DRAIN][mode], release, summary)?);
    }
    ensure!(models[0] == models[1], "retirement economics differ by assurance mode");
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &replays, cellc, DeveloperReplay::Shared)?;
    Ok((developer, models.remove(0)))
}

pub fn compare(
    staged_developer: &Path,
    staged_architect: &Path,
    atomic_developer: &Path,
    atomic_architect: &Path,
    cellc: &Path,
) -> Result<()> {
    let (staged, staged_model) = verify_pair(staged_developer, staged_architect, cellc)?;
    let (atomic, atomic_model) = verify_pair(atomic_developer, atomic_architect, cellc)?;
    ensure!(
        staged["selected_lane"] == "native-pool-retirement" && atomic["selected_lane"] == "native-pool-atomic-retirement",
        "expected distinct retirement designs"
    );
    for &field in RUN_IDENTITY_FIELDS {
        ensure!(staged[field] == atomic[field], "comparison context differs in {field}");
    }
    let profile = |report: &Value| -> Result<_> {
        let mut fields = report["profile_parameters"].as_object().context("missing retirement profile parameters")?.clone();
        ensure!(fields.remove("lane").as_ref() == Some(&report["selected_lane"]), "profile lane differs from the run");
        Ok(fields)
    };
    ensure!(profile(&staged)? == profile(&atomic)?, "retirement profile parameters differ");
    ensure!(staged_model == atomic_model, "retirement economics differ before fees: {staged_model:?} versus {atomic_model:?}");
    println!("Both retirement designs have identical pre-fee economics and pinned execution conditions");
    Ok(())
}
