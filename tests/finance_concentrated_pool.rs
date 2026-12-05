//! Signed CKB-VM transactions for pool identity and idle reserve accounting.
#![cfg(all(feature = "cli", not(feature = "wasm")))]

#[path = "../examples/finance_client/cell_index.rs"]
#[allow(dead_code)]
mod cell_index;
#[path = "support/finance_ledger.rs"]
#[allow(dead_code)]
mod ledger;
#[path = "../examples/finance_client/concentrated_pool.rs"]
mod pool_client;

use cellscript::{ckb_blake2b256, EntryWitnessArg as Arg};
use ckb_testtool::ckb_types::{
    bytes::Bytes,
    core::{Capacity, TransactionView},
    packed,
    prelude::*,
};
use ledger::{cell, copy_package, owner_lock, Cell, Ledger, Program};
use pool_client::{script_hash as hash, Digest, PoolKey, KEY_BYTES, STATE_BYTES};
use std::{fs, path::Path};

const NETWORK: [u8; 32] = [0x11; 32];
const RESERVE_BYTES: usize = 112;
const INITIAL_POSITION: u128 = 1 << 32;
const INITIAL_TICK_INDEX: u64 = 4096;
const MAX_CYCLES: u64 = 5_000_000;
const MAX_TX_BYTES: usize = 4096;
const MAX_WITNESS_BYTES: usize = 512;
const MAX_POOL_ELF: usize = 64 * 1024;

struct Programs {
    _snapshot: tempfile::TempDir,
    asset: Program,
    reserve: Program,
    lock: Program,
    pool: Program,
    deployment: Digest,
}

impl Programs {
    fn compile() -> Self {
        let snapshot = tempfile::tempdir().unwrap();
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        let finance = snapshot.path().join("finance");
        copy_package(&examples.join("finance"), &finance);
        copy_package(&examples.join("finance_math"), &snapshot.path().join("finance_math"));
        let asset = Program::compile(&finance.join("asset"), "asset", true);
        let reserve = Program::compile(&finance.join("reserve"), "reserve", false);
        let lock = Program::compile(&finance.join("concentrated-state-lock"), "range-state-lock", false);
        let hashes = [ckb_blake2b256(asset.code()), ckb_blake2b256(reserve.code()), ckb_blake2b256(lock.code())];
        let mut bindings = String::from("module finance_concentrated_deployment;\n");
        for (name, hash) in ["asset_code_hash", "reserve_code_hash", "state_lock_code_hash", "network_domain"]
            .into_iter()
            .zip(hashes.into_iter().chain([NETWORK]))
        {
            let literal = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
            bindings.push_str(&format!("public fn {name}() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"));
        }
        fs::write(finance.join("concentrated-deployment/src/lib.cell"), bindings).unwrap();
        let pool = Program::compile(&finance.join("concentrated-pool"), "range-pool", true);
        assert!(pool.code().len() <= MAX_POOL_ELF, "range pool artifact grew to {}", pool.code().len());
        let deployment = ckb_blake2b256(&hashes.concat());
        Self { _snapshot: snapshot, asset, reserve, lock, pool, deployment }
    }

    fn all(&self) -> [&Program; 4] {
        [&self.asset, &self.reserve, &self.lock, &self.pool]
    }
}

impl PoolKey {
    fn state_data(&self, pool: &Program, revision: u64, surplus: [u128; 2]) -> Vec<u8> {
        let fields = self
            .fields()
            .into_iter()
            .chain([
                ("sqrt_price", INITIAL_POSITION.to_le_bytes().to_vec()),
                ("tick_index", INITIAL_TICK_INDEX.to_le_bytes().to_vec()),
                ("active_liquidity", 0u128.to_le_bytes().to_vec()),
                ("tick_root", vec![0; 32]),
                ("principal_a", vec![0; 16]),
                ("principal_b", vec![0; 16]),
                ("position_fees_a", vec![0; 16]),
                ("position_fees_b", vec![0; 16]),
                ("protocol_fees_a", vec![0; 16]),
                ("protocol_fees_b", vec![0; 16]),
                ("extension_fees_a", vec![0; 16]),
                ("extension_fees_b", vec![0; 16]),
                ("claim_backing_a", vec![0; 16]),
                ("claim_backing_b", vec![0; 16]),
                ("idle_surplus_a", surplus[0].to_le_bytes().to_vec()),
                ("idle_surplus_b", surplus[1].to_le_bytes().to_vec()),
                ("revision", revision.to_le_bytes().to_vec()),
            ])
            .collect::<Vec<_>>();
        let contents = pool.data("PoolState", &fields);
        assert_eq!(contents.len(), STATE_BYTES);
        assert_eq!(contents[..KEY_BYTES], self.bytes());
        contents
    }
}

fn wallet_asset(asset: &Program, ty: &packed::Script, owner: u8, amount: u128) -> Cell {
    cell(owner_lock(owner), Some(ty.clone()), asset.data("AssetData", &[("amount", amount.to_le_bytes().to_vec())]))
}

fn reserve_cell(reserve: &Program, ty: &packed::Script, pool: Digest, controller: Digest, amount: u128) -> Cell {
    let asset = hash(ty);
    let data = reserve.data(
        "ReserveData",
        &[
            ("amount", amount.to_le_bytes().to_vec()),
            ("pool", pool.to_vec()),
            ("controller", controller.to_vec()),
            ("asset", asset.to_vec()),
        ],
    );
    assert_eq!(data.len(), RESERVE_BYTES);
    cell(reserve.script(&ckb_blake2b256(&data[16..])), Some(ty.clone()), data)
}

fn amount(ledger: &Ledger, point: &packed::OutPoint) -> u128 {
    u128::from_le_bytes(ledger.live[point].1[..16].try_into().unwrap())
}

fn issue(ledger: &mut Ledger, asset: &Program, issuer: u8, owner: u8) -> (packed::Script, packed::OutPoint) {
    let ty = asset.script(&hash(&owner_lock(issuer)));
    let funding = ledger.seed_funding(issuer, 0);
    let payment = wallet_asset(asset, &ty, owner, 100_000);
    let transaction = ledger.build(&[funding], vec![payment, cell(owner_lock(issuer), None, vec![])], 1, vec![asset.witness(&[])]);
    let outputs = ledger.commit(&transaction, "asset-issuance");
    (ty, outputs[0].clone())
}

#[derive(Clone)]
struct Wallet {
    owner: u8,
    assets: [packed::OutPoint; 2],
}

#[derive(Clone)]
struct Pool {
    key: PoolKey,
    script: packed::Script,
    cells: [packed::OutPoint; 3],
    revision: u64,
    surplus: [u128; 2],
}

fn pool_outputs(programs: &Programs, key: &PoolKey, script: &packed::Script, revision: u64, surplus: [u128; 2]) -> Vec<Cell> {
    let pool = hash(script);
    let controller = programs.lock.script(&pool);
    vec![
        cell(controller.clone(), Some(script.clone()), key.state_data(&programs.pool, revision, surplus)),
        reserve_cell(&programs.reserve, &key.assets[0], pool, hash(&controller), surplus[0]),
        reserve_cell(&programs.reserve, &key.assets[1], pool, hash(&controller), surplus[1]),
    ]
}

fn genesis(
    programs: &Programs,
    ledger: &Ledger,
    key: &PoolKey,
    wallet: &Wallet,
    funding: &packed::OutPoint,
    state_output: usize,
    override_script: Option<&packed::Script>,
) -> (TransactionView, packed::Script) {
    let first = packed::CellInput::new_builder().previous_output(funding.clone()).build();
    let script = override_script
        .cloned()
        .unwrap_or_else(|| key.genesis_script(programs.pool.script(&[]).code_hash(), &first, state_output as u64));
    let mut outputs = vec![cell(owner_lock(wallet.owner), None, vec![]); state_output];
    outputs.extend(pool_outputs(programs, key, &script, 0, [0, 0]));
    for index in 0..2 {
        let point = &wallet.assets[index];
        let actual_ty = ledger.live[point].0.type_().to_opt().unwrap();
        outputs.push(wallet_asset(&programs.asset, &actual_ty, wallet.owner, amount(ledger, point)));
    }
    outputs.push(cell(owner_lock(wallet.owner), None, vec![]));
    let mut witnesses = vec![packed::WitnessArgs::default().as_bytes().pack(); state_output];
    witnesses.push(programs.pool.witness(&[Arg::U64(0), Arg::U64(state_output as u64)]));
    let inputs = [funding.clone(), wallet.assets[0].clone(), wallet.assets[1].clone()];
    let change = outputs.len() - 1;
    (ledger.build(&inputs, outputs, change, witnesses), script)
}

fn donation(
    programs: &Programs,
    ledger: &Ledger,
    pool: &Pool,
    wallet: &Wallet,
    funding: &packed::OutPoint,
    successor: [u128; 2],
) -> TransactionView {
    let mut outputs = pool_outputs(programs, &pool.key, &pool.script, pool.revision + 1, successor);
    for (index, reserve) in successor.into_iter().enumerate() {
        let change = amount(ledger, &wallet.assets[index]) + pool.surplus[index] - reserve;
        outputs.push(wallet_asset(&programs.asset, &pool.key.assets[index], wallet.owner, change));
    }
    outputs.push(cell(owner_lock(wallet.owner), None, vec![]));
    let inputs = pool.cells.iter().chain(&wallet.assets).chain([funding]).cloned().collect::<Vec<_>>();
    ledger.build(&inputs, outputs, 5, vec![programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])])
}

fn replace_output_data(tx: &TransactionView, index: usize, mutate: impl FnOnce(&mut Vec<u8>)) -> TransactionView {
    let mut outputs = tx.outputs_data().into_iter().collect::<Vec<_>>();
    let mut bytes = outputs[index].raw_data().to_vec();
    mutate(&mut bytes);
    outputs[index] = Bytes::from(bytes).pack();
    tx.as_advanced_builder().set_outputs_data(outputs).build()
}

fn check_budget(ledger: &Ledger, tx: &TransactionView, state_index: usize, label: &str) {
    let cycles = ledger.context.verify_tx(tx, MAX_CYCLES).unwrap_or_else(|error| panic!("{label}: {error:?}"));
    let bytes = tx.data().as_slice().len();
    let witness_bytes = tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
    assert!(bytes <= MAX_TX_BYTES && witness_bytes <= MAX_WITNESS_BYTES, "{label}: {bytes} Tx bytes, {witness_bytes} witness bytes");
    let state = tx.outputs().get(state_index).unwrap();
    let capacity = state.occupied_capacity(Capacity::bytes(STATE_BYTES).unwrap()).unwrap().as_u64();
    println!("{label}: {cycles} cycles, {bytes} tx bytes, {witness_bytes} witness bytes, {capacity} occupied state shannons");
}

#[test]
fn independent_pool_origins_and_reserves_execute_under_shared_code() {
    let programs = Programs::compile();
    println!("range pool ELF bytes: {}", programs.pool.code().len());
    let mut ledger = Ledger::new(&programs.all(), &[0x41, 0x42, 0x43, 0x44, 0x65, 0x66]);
    let mut profiles = Vec::new();
    for (owner, issuer, fee, spacing) in [(0x65, 0x41, 30, 60), (0x66, 0x43, 9, 10)] {
        let mut assets = [issue(&mut ledger, &programs.asset, issuer, owner), issue(&mut ledger, &programs.asset, issuer + 1, owner)];
        assets.sort_by_key(|(ty, _)| hash(ty));
        let [(a, a_point), (b, b_point)] = assets;
        let wallet = Wallet { owner, assets: [a_point, b_point] };
        let key = PoolKey { assets: [a, b], network: NETWORK, deployment: programs.deployment, fee, spacing };
        let funding = ledger.seed_funding(owner, 1);
        profiles.push((wallet, key, funding));
    }

    let (wallet, key, funding) = &profiles[0];
    let mut changed = key.clone();
    changed.assets.swap(0, 1);
    let mut reversed = wallet.clone();
    reversed.assets.swap(0, 1);
    let (tx, _) = genesis(&programs, &ledger, &changed, &reversed, funding, 0, None);
    ledger.reject(&tx, &["Outputs[0].Type"], "noncanonical-asset-order");
    changed = key.clone();
    changed.network = [0x22; 32];
    let (tx, _) = genesis(&programs, &ledger, &changed, wallet, funding, 0, None);
    ledger.reject(&tx, &["Outputs[0].Type"], "wrong-network-domain");
    changed = key.clone();
    changed.deployment = [0xff; 32];
    let (tx, _) = genesis(&programs, &ledger, &changed, wallet, funding, 0, None);
    ledger.reject(&tx, &["Outputs[0].Type"], "wrong-deployment-identity");

    let first = genesis(&programs, &ledger, &profiles[0].1, &profiles[0].0, &profiles[0].2, 0, None);
    let second = genesis(&programs, &ledger, &profiles[1].1, &profiles[1].0, &profiles[1].2, 1, None);
    assert_ne!(first.1.calc_script_hash(), second.1.calc_script_hash());
    assert_eq!(first.1.code_hash(), second.1.code_hash());
    let mut deps = first.0.cell_deps().into_iter().collect::<Vec<_>>();
    deps.remove(3);
    let missing_pool_dep = ledger.authorize(&first.0.as_advanced_builder().set_cell_deps(deps).build());
    let error = ledger.context.verify_tx(&missing_pool_dep, MAX_CYCLES).unwrap_err();
    assert!(format!("{error:?}").contains("ScriptNotFound"), "{error:?}");

    let mut outputs = first.0.outputs().into_iter().collect::<Vec<_>>();
    let mut data = first.0.outputs_data().into_iter().collect::<Vec<_>>();
    let duplicate = outputs[0].clone();
    let change = outputs.last_mut().unwrap();
    *change = change.clone().as_builder().capacity(u64::from(change.capacity()) - u64::from(duplicate.capacity())).build();
    outputs.push(duplicate);
    data.push(data[0].clone());
    let duplicate_state = first.0.as_advanced_builder().set_outputs(outputs).set_outputs_data(data).build();
    ledger.reject(&duplicate_state, &["Outputs[0].Type"], "duplicate-pool-state-at-genesis");

    let mut inputs = first.0.inputs().into_iter().collect::<Vec<_>>();
    inputs[0] = inputs[0].clone().as_builder().since(1u64).build();
    let altered_since = first.0.as_advanced_builder().set_inputs(inputs).build();
    ledger.reject(&altered_since, &["Outputs[0].Type"], "genesis-origin-includes-packed-since");

    let mut live_pools = Vec::new();
    for (index, ((mut wallet, key, _), (transaction, script))) in profiles.into_iter().zip([first, second]).enumerate() {
        check_budget(&ledger, &transaction, index, "permissionless genesis");
        let points = ledger.commit(&transaction, "permissionless-genesis");
        let (output, data) = &ledger.live[&points[index]];
        let state_lock_code = programs.lock.script(&[]).code_hash();
        let observed = key.inspect_candidate(NETWORK, &script, &state_lock_code, output, data).unwrap();
        assert_eq!((observed.fee_bps, observed.tick_spacing, observed.revision), (key.fee, key.spacing, 0));
        assert_eq!(observed.occupied_shannons, 61_000_000_000);
        assert!(key.inspect_candidate([0x22; 32], &script, &state_lock_code, output, data).is_none());
        assert!(key.inspect_candidate(NETWORK, &script, &programs.reserve.script(&[]).code_hash(), output, data).is_none());
        wallet.assets = [points[index + 3].clone(), points[index + 4].clone()];
        let cells = points[index..index + 3].to_vec().try_into().unwrap();
        live_pools.push((wallet, Pool { key, script, cells, revision: 0, surplus: [0, 0] }));
    }

    let (owner, pool) = &live_pools[0];
    let funding = ledger.seed_funding(owner.owner, 2);
    let (forged, _) = genesis(&programs, &ledger, &pool.key, owner, &funding, 0, Some(&pool.script));
    ledger.reject(&forged, &["Outputs[0].Type"], "replayed-pool-id-from-another-outpoint");
    let gift_funding = ledger.seed_funding(owner.owner, 4);
    let reserve_copy = ledger.live[&pool.cells[1]].clone();
    let gift = ledger.build(
        &[owner.assets[0].clone(), gift_funding],
        vec![reserve_copy, ledger.live[&owner.assets[0]].clone(), cell(owner_lock(owner.owner), None, vec![])],
        2,
        vec![],
    );
    let points = ledger.commit(&gift, "unsolicited-reserve-lookalike");
    let mut imitated_pool = pool.clone();
    imitated_pool.cells[1] = points[0].clone();
    let mut updated_wallet = owner.clone();
    updated_wallet.assets[0] = points[1].clone();
    let spoofed = donation(&programs, &ledger, &imitated_pool, &updated_wallet, &funding, [50, 20]);
    ledger.reject(&spoofed, &["Inputs[0].Type"], "reserve-with-exact-script-and-data-from-wrong-outpoint");

    let donate = donation(&programs, &ledger, pool, &updated_wallet, &funding, [50, 20]);
    let changed_fee = replace_output_data(&donate, 0, |data| data[176..184].copy_from_slice(&31u64.to_le_bytes()));
    ledger.reject(&changed_fee, &["Inputs[0].Type"], "cannot-change-genesis-fee-policy");
    let reclassified = replace_output_data(&donate, 0, |data| {
        data[KEY_BYTES + 104..KEY_BYTES + 120].copy_from_slice(&50u128.to_le_bytes());
        data[STATE_BYTES - 40..STATE_BYTES - 24].fill(0);
    });
    ledger.reject(&reclassified, &["Inputs[0].Type"], "cannot-credit-idle-donation-as-position-fees");
    let changed_capacity = donate.outputs().get(1).unwrap();
    let change = donate.outputs().get(5).unwrap();
    let mut outputs = donate.outputs().into_iter().collect::<Vec<_>>();
    outputs[1] = changed_capacity.clone().as_builder().capacity(u64::from(changed_capacity.capacity()) + 1).build();
    outputs[5] = change.clone().as_builder().capacity(u64::from(change.capacity()) - 1).build();
    let overfunded = donate.as_advanced_builder().set_outputs(outputs).build();
    ledger.reject(&overfunded, &["Inputs[0].Type"], "cannot-change-continuing-reserve-capacity");

    live_pools[0].0 = updated_wallet;
    let other_funding = ledger.seed_funding(live_pools[1].0.owner, 2);
    let pending = live_pools
        .iter()
        .zip([funding, other_funding])
        .enumerate()
        .map(|(index, ((wallet, pool), funding))| {
            let provided = [50 + index as u128, 20];
            (donation(&programs, &ledger, pool, wallet, &funding, provided), provided)
        })
        .collect::<Vec<_>>();
    assert!(!pending[0].0.input_pts_iter().any(|left| pending[1].0.input_pts_iter().any(|right| left == right)));
    for ((wallet, pool), (transaction, provided)) in live_pools.iter_mut().zip(pending) {
        check_budget(&ledger, &transaction, 0, "idle reserve donation");
        let points = ledger.commit(&transaction, "idle-reserve-donation");
        pool.cells = points[..3].to_vec().try_into().unwrap();
        pool.revision += 1;
        let (output, data) = &ledger.live[&pool.cells[0]];
        let observed =
            pool.key.inspect_candidate(NETWORK, &pool.script, &programs.lock.script(&[]).code_hash(), output, data).unwrap();
        assert_eq!(observed.revision, pool.revision);
        pool.surplus = provided;
        wallet.assets = [points[3].clone(), points[4].clone()];
        assert_eq!(amount(&ledger, &pool.cells[1]), provided[0]);
        assert_eq!(amount(&ledger, &pool.cells[2]), provided[1]);
    }

    let (wallet, pool) = &live_pools[0];
    let funding = ledger.seed_funding(wallet.owner, 3);
    let withdrawal = donation(&programs, &ledger, pool, wallet, &funding, [49, 20]);
    ledger.reject(&withdrawal, &["Inputs[0].Type"], "cannot-redeem-idle-surplus");
    let output = cell(owner_lock(wallet.owner), None, vec![]);
    let no_pool = ledger.build(
        &[pool.cells[1].clone(), funding],
        vec![wallet_asset(&programs.asset, &pool.key.assets[0], wallet.owner, pool.surplus[0]), output],
        1,
        vec![],
    );
    ledger.reject(&no_pool, &["Inputs[0].Lock"], "reserve-spend-without-pool-transition");

    verify_indexed_pools(&programs, &ledger, &live_pools);

    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/concentrated-pool");
    ledger.archive(&directory, &programs.all());
    println!("{} archived complete-transaction VM cases", ledger.records.len());
}

fn verify_indexed_pools(programs: &Programs, ledger: &Ledger, pools: &[(Wallet, Pool)]) {
    use cell_index::{CellIndex, Filter};
    use ckb_testtool::ckb_types::core::{BlockBuilder, EpochNumberWithFraction, HeaderBuilder};
    let transactions = |name: &str| {
        ledger
            .records
            .iter()
            .filter(|record| record["case"] == name && record["outcome"] == "accepted")
            .map(|record| {
                let bytes = hex::decode(record["transaction"].as_str().unwrap()).unwrap();
                packed::Transaction::from_slice(&bytes).unwrap().into_view()
            })
            .collect::<Vec<_>>()
    };
    let created = transactions("permissionless-genesis");
    let continued = transactions("idle-reserve-donation");
    assert_eq!((created.len(), continued.len()), (2, 2));
    // The transactions are the exact VM-accepted bytes from the fixture.
    // The block containers give this test an independent index timeline.
    let origin = BlockBuilder::default().transactions(created.clone()).build();
    let header = HeaderBuilder::default().parent_hash(origin.hash()).number(1).epoch(EpochNumberWithFraction::new(0, 1, 10)).build();
    let continuation = BlockBuilder::default().header(header).transactions(continued).build();
    let filter = Filter::TypeCode { code_hash: programs.pool.script(&[]).code_hash().unpack(), hash_type: 4 };
    let mut index = CellIndex::new(origin.hash().unpack(), vec![filter], 4).unwrap();
    let creation_point = index.apply(&origin).unwrap();
    let live_tip = index.apply(&continuation).unwrap();
    assert_eq!(index.cells().count(), 2);
    for (offset, (_, pool)) in pools.iter().enumerate() {
        let cell = index.get(&pool.cells[0]).unwrap();
        assert_eq!(cell.created_in, live_tip);
        assert_eq!((&cell.output, &cell.data), (&ledger.live[&pool.cells[0]].0, &ledger.live[&pool.cells[0]].1));
        let state_lock_code = programs.lock.script(&[]).code_hash();
        let discovered = pool.key.inspect_candidate(NETWORK, &pool.script, &state_lock_code, &cell.output, &cell.data).unwrap();
        assert_eq!(discovered.revision, pool.revision);
        let prior = packed::OutPoint::new(created[offset].hash(), offset as u32);
        assert!(index.get(&prior).is_none());
    }
    index.rollback_to(creation_point).unwrap();
    for (offset, (tx, (_, pool))) in created.iter().zip(pools).enumerate() {
        let prior = packed::OutPoint::new(tx.hash(), offset as u32);
        assert_eq!(index.get(&prior).unwrap().created_in, creation_point);
        assert!(index.get(&pool.cells[0]).is_none());
    }
}
