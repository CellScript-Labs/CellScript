//! Verify local cutoff outcomes against the same signed CKB transactions.

use super::*;
use ckb_types::{packed, prelude::*};

const PROBES: [&str; 3] = ["deadline-intent-registered", "deadline-intent-detached", "deadline-order-fill"];
const RELAYS: [(&str, &str); 2] = [
    ("deadline-intent-detached-external-relay", "deadline-intent-detached"),
    ("deadline-order-fill-external-relay", "deadline-order-fill"),
];
pub(super) const BIP340: &str = "0x988bab12eab02ebfccc2d2a84da46f4119c5343797ada24104683e61cd07d26e";
pub(super) const BIP340_INDEX: usize = 8;

fn transaction(case: &Value) -> Result<packed::Transaction> {
    let tx = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    let raw = tx.raw().calc_tx_hash();
    ensure!(case["raw_transaction_hash"] == hex0x(raw.as_slice()), "recorded raw transaction hash differs");
    ensure!(case["serialized_transaction_hash"] == hex0x(&ckb_blake2b256(tx.as_slice())?), "recorded signed transaction hash differs");
    Ok(tx)
}

fn check_probe(case: &Value, genesis: &str) -> Result<packed::Transaction> {
    let tx = transaction(case)?;
    let header_deps = tx.raw().header_deps();
    let dep = header_deps.get(0).context("missing historical HeaderDep")?;
    ensure!(
        header_deps.len() == 1 && case["header_dep"] == genesis && hex0x(dep.as_slice()) == genesis,
        "wallet test did not preserve the exact genesis HeaderDep"
    );
    let integer = |field: &str| case[field].as_u64().with_context(|| format!("missing {field}"));
    ensure!(
        case["status"] == "wallet-expired-node-admitted"
            && case["wallet_expired_signing_rejected"] == true
            && case["wallet_expired_submission_rejected"] == true
            && integer("wallet_start_millis")? < integer("wallet_cutoff_millis")?
            && integer("wallet_cutoff_millis")? == integer("wallet_after_millis")?
            && integer("tip_before")? < integer("tip_after")?
            && (1..=20_000_000).contains(&integer("aggregate_cycles_before_cutoff")?)
            && integer("aggregate_cycles_before_cutoff")? == integer("aggregate_cycles_after_cutoff")?
            && tx.as_slice().len() <= 10_000
            && tx.witnesses().into_iter().map(|item| item.raw_data().len()).sum::<usize>() <= 2000,
        "wallet cutoff or preserved node admission evidence is incomplete"
    );
    Ok(tx)
}

fn check_intent_routes(registered: &packed::Transaction, detached: &packed::Transaction, verifier: packed::OutPoint) -> Result<()> {
    ensure!(registered.raw().as_slice() == detached.raw().as_slice(), "intent modes altered the raw transaction");
    let dep = registered.raw().cell_deps().get(BIP340_INDEX).context("missing pinned verifier CellDep")?;
    ensure!(dep.out_point() == verifier, "intent used a different verifier CellDep");
    let left = registered.witnesses();
    let right = detached.witnesses();
    ensure!(left.len() == right.len() && left.len() > 3, "invalid intent witness count");
    for (index, (left, right)) in left.into_iter().zip(right).enumerate() {
        ensure!(
            left.raw_data().len() == right.raw_data().len() && (left == right) == (index != 3),
            "intent modes differ outside the authorization witness"
        );
    }
    Ok(())
}

pub(super) fn verifier_cell(case: &Value) -> Result<packed::OutPoint> {
    let tx = transaction(case)?;
    ensure!(case["status"] == "node-committed" && case["commitment"]["status"] == "committed", "missing pinned verifier deployment");
    let mut matches = Vec::new();
    for (index, data) in tx.raw().outputs_data().into_iter().enumerate() {
        if hex0x(&ckb_blake2b256(&data.raw_data())?) == BIP340 {
            matches.push(packed::OutPoint::new(tx.raw().calc_tx_hash(), index as u32));
        }
    }
    ensure!(matches.len() == 1, "expected one exact pinned BIP340 deployment");
    Ok(matches.remove(0))
}

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (mut developer, mut architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == "wallet-deadlines", "expected the wallet deadlines lane");
    // The external code is pinned and authenticated by its actual deployment
    // bytes below. Only CellScript-produced artifacts carry sidecars.
    for report in [&mut developer, &mut architect] {
        let removed = report["protocol_elf_hashes"].as_object_mut().context("missing artifact inventory")?.remove("pinned-bip340");
        ensure!(
            removed.and_then(|value| value.as_str().map(str::to_owned)).as_deref() == Some(BIP340),
            "pinned verifier identity is absent"
        );
    }
    let genesis = developer["genesis_header_hash"].as_str().context("missing genesis identity")?;
    let mut replays = Vec::new();
    let mut probes = BTreeMap::new();
    let mut relays = BTreeMap::new();
    let mut verifier = None;
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing deadline case name")?;
        for field in [
            "case",
            "status",
            "transaction",
            "inputs",
            "raw_transaction_hash",
            "serialized_transaction_hash",
            "transaction_bytes",
            "witness_bytes",
            "wallet_start_millis",
            "wallet_cutoff_millis",
            "wallet_after_millis",
            "wallet_expired_signing_rejected",
            "wallet_expired_submission_rejected",
            "tip_before",
            "tip_after",
            "header_dep",
            "aggregate_cycles_before_cutoff",
            "aggregate_cycles_after_cutoff",
        ] {
            ensure!(dev[field] == arc[field], "{name}: {field} differs between assurance modes");
        }
        for field in ["node_admission", "commitment", "observation"] {
            ensure!(
                execution_observation(dev[field].clone()) == execution_observation(arc[field].clone()),
                "{name}: {field} differs between assurance modes"
            );
        }
        let bundle = compare_bundle(dev, arc, name)?;
        if PROBES.contains(&name) {
            ensure!(
                bundle && probes.insert(name, check_probe(dev, genesis)?).is_none(),
                "{name}: missing or duplicate deadline probe"
            );
        }
        if let Some((_, probe)) = RELAYS.iter().find(|(relay, _)| *relay == name) {
            ensure!(
                bundle
                    && dev["status"] == "node-committed"
                    && dev["commitment"]["status"] == "committed"
                    && relays.insert(*probe, transaction(dev)?).is_none(),
                "{name}: missing or duplicate relay commit"
            );
        }
        if bundle && (dev["status"] == "node-committed" || name == PROBES[0]) {
            replays.push(dev);
        }
        if name == "deploy-intent-pool-and-pinned-bip340" {
            ensure!(verifier.replace(verifier_cell(dev)?).is_none(), "duplicate verifier deployment");
        }
    }
    let verifier = verifier.context("missing pinned BIP340 code Cell")?;
    ensure!(probes.len() == PROBES.len() && relays.len() == RELAYS.len(), "incomplete order or intent deadline evidence");
    check_intent_routes(&probes[PROBES[0]], &probes[PROBES[1]], verifier)?;
    for (name, relay) in relays {
        ensure!(relay.as_slice() == probes[name].as_slice(), "{name}: external relay changed the pre-cutoff signed bytes");
    }
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &replays, cellc, DeveloperReplay::Shared)
}
