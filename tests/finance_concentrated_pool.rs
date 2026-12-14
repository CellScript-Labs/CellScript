//! Signed CKB-VM transactions for pool identity and idle reserve accounting.
#![cfg(all(feature = "cli", not(feature = "wasm")))]

#[path = "../examples/finance_client/cell_index.rs"]
#[allow(dead_code)]
mod cell_index;
#[path = "../examples/finance_client/concentrated_campaign.rs"]
mod concentrated_campaign;
#[path = "../examples/finance_client/concentrated_extension_pair.rs"]
#[allow(dead_code)]
mod concentrated_extension_pair;
#[path = "../examples/finance_client/concentrated_multi_batch.rs"]
#[allow(dead_code)]
mod concentrated_multi_batch;
#[path = "../examples/finance_client/concentrated_ordered_batch.rs"]
#[allow(dead_code)]
mod concentrated_ordered_batch;
#[path = "../examples/finance_client/concentrated_pool.rs"]
mod concentrated_pool;
#[path = "../examples/finance_client/concentrated_position_migration.rs"]
#[allow(dead_code)]
mod concentrated_position_migration;
#[path = "../examples/finance_client/concentrated_position_watch.rs"]
mod concentrated_position_watch;
#[path = "../examples/finance_client/concentrated_positions.rs"]
#[allow(dead_code)]
mod concentrated_positions;
#[path = "../examples/finance_client/concentrated_range_settlement.rs"]
mod concentrated_range_settlement;
#[path = "../examples/finance_client/concentrated_settlement.rs"]
#[allow(dead_code)]
mod concentrated_settlement;
#[path = "../examples/finance_client/concentrated_swaps.rs"]
#[allow(dead_code)]
mod concentrated_swaps;
#[path = "../examples/finance_client/concentrated_tick_history.rs"]
#[allow(dead_code)]
mod concentrated_tick_history;
#[path = "../examples/finance_client/concentrated_tick_index.rs"]
#[allow(dead_code)]
mod concentrated_tick_index;
#[path = "support/finance_batch_wire.rs"]
mod finance_batch_wire;
#[path = "support/finance_ledger.rs"]
#[allow(dead_code)]
mod ledger;
#[path = "support/finance_concentrated_multiple_positions.rs"]
mod multiple_positions;
#[path = "../examples/finance_client/pool_history.rs"]
#[allow(dead_code)]
mod pool_history;
#[path = "support/finance_concentrated_position_migration.rs"]
mod position_migration;
#[path = "../examples/finance_client/price_history.rs"]
#[allow(dead_code)]
mod price_history;
#[path = "../examples/finance_client/quote.rs"]
#[allow(dead_code)]
mod quote;
#[path = "../examples/finance_client/swap_fees.rs"]
#[allow(dead_code)]
mod swap_fees;

use cellscript::{ckb_blake2b256, EntryWitnessArg as Arg};
use ckb_testtool::ckb_types::{
    bytes::Bytes,
    core::{Capacity, TransactionView},
    packed,
    prelude::*,
};
use concentrated_pool::{
    script_hash as hash, Digest, PoolBalances, PoolKey, PositionOpening, SettlementDeployment, KEY_BYTES, STATE_BYTES,
};
use concentrated_positions::{quote_donation, quote_principal, FeeAccount, FundingChange, TickRange};
use concentrated_swaps::price_at_tick;
use concentrated_tick_index::{RangeLiquidityChange, TickIndex};
use ledger::{cell, copy_package, owner_lock, Cell, Ledger, Program};
use std::{fs, path::Path};

const NETWORK: [u8; 32] = [0x11; 32];
const RESERVE_BYTES: usize = 112;
const MAX_CYCLES: u64 = 5_000_000;
const MAX_TX_BYTES: usize = 4096;
const MAX_WITNESS_BYTES: usize = 512;
const MAX_FEE_TX_BYTES: usize = 4352;
const MAX_FEE_WITNESS_BYTES: usize = 1280;
const MAX_FUNDING_TX_BYTES: usize = 4608;
const MAX_FUNDING_WITNESS_BYTES: usize = 1536;
const MAX_POOL_ELF: usize = 128 * 1024;
const MAX_POSITION_ELF: usize = 104 * 1024;

struct Programs {
    _snapshot: tempfile::TempDir,
    asset: Program,
    reserve: Program,
    lock: Program,
    pool: Program,
    position: Program,
    swap: Program,
    funding: Option<Program>,
    deployment: Digest,
    settlement: SettlementDeployment,
}

impl Programs {
    fn compile() -> Self {
        let programs = Self::compile_with_position_source(|_| {});
        assert!(
            programs.position.code().len() <= MAX_POSITION_ELF,
            "range position artifact grew to {}",
            programs.position.code().len()
        );
        programs
    }

    fn compile_with_position_source(edit_position: impl FnOnce(&Path)) -> Self {
        Self::compile_with_receipts(false, edit_position)
    }

    fn source_snapshot() -> tempfile::TempDir {
        let snapshot = tempfile::tempdir().unwrap();
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        copy_package(&examples.join("finance"), &snapshot.path().join("finance"));
        copy_package(&examples.join("finance_math"), &snapshot.path().join("finance_math"));
        snapshot
    }

    fn compile_with_receipts(unified: bool, edit_position: impl FnOnce(&Path)) -> Self {
        let snapshot = Self::source_snapshot();
        edit_position(&snapshot.path().join("finance/concentrated-position/src/main.cell"));
        Self::compile_snapshot(snapshot, unified, None)
    }

    fn compile_snapshot(snapshot: tempfile::TempDir, unified: bool, migration_entry: Option<&'static str>) -> Self {
        let swap_entry = if unified { "verify_unified" } else { "verify" };
        Self::compile_with_swap_entry(snapshot, unified, migration_entry, swap_entry)
    }

    fn compile_with_swap_entry(
        snapshot: tempfile::TempDir,
        unified: bool,
        migration_entry: Option<&'static str>,
        swap_entry: &'static str,
    ) -> Self {
        Self::compile_profile(snapshot, unified, migration_entry, swap_entry, false)
    }

    fn compile_profile(
        snapshot: tempfile::TempDir,
        unified: bool,
        migration_entry: Option<&'static str>,
        swap_entry: &'static str,
        funded_genesis: bool,
    ) -> Self {
        let finance = snapshot.path().join("finance");
        let asset = Program::compile(&finance.join("asset"), "asset", true);
        let reserve = Program::compile(&finance.join("reserve"), "reserve", false);
        let lock = Program::compile(&finance.join("concentrated-state-lock"), "range-state-lock", false);
        let position = match migration_entry {
            Some(entry) => Program::compile_entry(&finance.join("concentrated-migration-position"), "migration-position", true, entry),
            None if funded_genesis => {
                Program::compile_entry(&finance.join("concentrated-position"), "range-position", true, "verify_with_funded_genesis")
            }
            None => Program::compile(&finance.join("concentrated-position"), "range-position", true),
        };
        let swap = Program::compile_entry(&finance.join("concentrated-swap"), "range-swap", true, swap_entry);
        let funding =
            (!unified).then(|| Program::compile_entry(&finance.join("concentrated-swap"), "range-funding", true, "verify_funding"));
        let funding_code = funding.as_ref().unwrap_or(&swap).code();
        let hashes = [asset.code(), reserve.code(), lock.code(), position.code(), funding_code, swap.code()].map(ckb_blake2b256);
        let settlement = SettlementDeployment::new(hashes);
        let mut bindings = String::from("module finance_concentrated_deployment;\n");
        for (name, hash) in [
            "asset_code_hash",
            "reserve_code_hash",
            "state_lock_code_hash",
            "position_code_hash",
            "funding_code_hash",
            "swap_code_hash",
            "network_domain",
        ]
        .into_iter()
        .zip(hashes.into_iter().chain([NETWORK]))
        {
            let literal = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
            bindings.push_str(&format!("pub fn {name}() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"));
        }
        fs::write(finance.join("concentrated-deployment/src/lib.cell"), bindings).unwrap();
        let entry = if funded_genesis { "verify_with_funded_genesis" } else { "verify" };
        let pool = Program::compile_entry(&finance.join("concentrated-pool"), "range-pool", true, entry);
        let pool_limit = if funded_genesis { 140 * 1024 } else { MAX_POOL_ELF };
        assert!(pool.code().len() <= pool_limit, "range pool artifact grew to {}", pool.code().len());
        let deployment = settlement.committed;
        Self { _snapshot: snapshot, asset, reserve, lock, pool, position, swap, funding, deployment, settlement }
    }

    fn all(&self) -> Vec<&Program> {
        [&self.asset, &self.reserve, &self.lock, &self.pool, &self.position, &self.swap].into_iter().chain(&self.funding).collect()
    }
}

#[test]
fn signed_funded_genesis_binds_origin_range_principal_and_change() {
    use concentrated_range_settlement::{prepare_initial_position, InitialPositionOrder};

    let programs = Programs::compile_profile(Programs::source_snapshot(), false, None, "verify", true);
    assert!(programs.position.code().len() <= 108 * 1024);
    let owner = 0x65;
    let owner_script = owner_lock(owner);
    let mut ledger = Ledger::new(&programs.all(), &[0x41, 0x42, owner]);
    let mut assets = [issue(&mut ledger, &programs.asset, 0x41, owner), issue(&mut ledger, &programs.asset, 0x42, owner)];
    assets.sort_by_key(|(ty, _)| hash(ty));
    let [(a, a_point), (b, b_point)] = assets;
    let key = PoolKey { assets: [a, b], network: NETWORK, deployment: programs.deployment, fee: 30, fee_policy: None, spacing: 60 };
    let funding = ledger.seed_funding(owner, 1);
    let first = packed::CellInput::new_builder().previous_output(funding.clone()).build();
    let pool = key.genesis_script(programs.pool.script(&[]).code_hash(), &first, 0);
    let inputs = [funding, a_point, b_point];
    let available = [amount(&ledger, &inputs[1]), amount(&ledger, &inputs[2])];
    let order = InitialPositionOrder { tick: 4096, boundaries: [4036, 4156], liquidity: 7_000, maximum_principal: [100; 2] };
    let quote = |order| prepare_initial_position(hash(&pool), hash(&owner_script), key.spacing, available, order);
    assert!(quote(InitialPositionOrder { maximum_principal: [0; 2], ..order }).is_none());
    let plan = quote(order).unwrap();
    let state = plan.execution.balances;
    assert_eq!(state.principal, [42; 2]);
    let position = plan.execution.position.opening;
    let position_type = position.script(programs.position.script(&[]).code_hash(), &inputs[0]);
    let mut outputs = state.cells(&programs, &key, &pool);
    outputs.push(cell(owner_script.clone(), Some(position_type), programs.position.data("PositionState", &position.fields())));
    outputs.extend((0..2).map(|side| wallet_asset(&programs.asset, &key.assets[side], owner, plan.change[side])));
    outputs.push(cell(owner_script, None, vec![]));
    let candidate = ledger.build(&inputs, outputs, 6, position_witnesses(&programs, &[]));
    let pool_group = ["Outputs[0].Type"];
    let position_group = ["Outputs[3].Type"];
    check_budget(&ledger, &candidate, 0, "atomic funded genesis");
    ledger.reject(&replace_output_data(&candidate, 0, |bytes| bytes[240] ^= 1), &pool_group, "funded-genesis-root");
    ledger.reject(
        &replace_output_data(&candidate, 0, |bytes| bytes[496] = 1),
        &["Outputs[0].Type", "Outputs[3].Type"],
        "funded-genesis-revision",
    );
    ledger.reject(&replace_output_data(&candidate, 0, |bytes| bytes[KEY_BYTES] ^= 1), &pool_group, "funded-genesis-grid-price");
    let mut outputs = candidate.outputs().into_iter().collect::<Vec<_>>();
    outputs[3] = outputs[3].clone().as_builder().lock(owner_lock(0x42)).build();
    ledger.reject(&candidate.as_advanced_builder().set_outputs(outputs).build(), &position_group, "funded-genesis-position-owner");
    let mut outputs = candidate.outputs().into_iter().collect::<Vec<_>>();
    outputs[3] = outputs[3].clone().as_builder().type_(Some(programs.position.script(&[0; 32])).pack()).build();
    ledger.reject(&candidate.as_advanced_builder().set_outputs(outputs).build(), &position_group, "funded-genesis-position-origin");
    let mut outputs = candidate.outputs().into_iter().collect::<Vec<_>>();
    outputs[4] = outputs[4].clone().as_builder().lock(owner_lock(0x42)).build();
    ledger.reject(&candidate.as_advanced_builder().set_outputs(outputs).build(), &pool_group, "funded-genesis-asset-refund-owner");
    let principal = state.principal[0] + 1;
    let overfunded = replace_output_data(&candidate, 0, |bytes| bytes[272..288].copy_from_slice(&principal.to_le_bytes()));
    let overfunded = replace_output_data(&overfunded, 1, |bytes| bytes[..16].copy_from_slice(&principal.to_le_bytes()));
    let overfunded = replace_output_data(&overfunded, 4, |bytes| bytes[..16].copy_from_slice(&(plan.change[0] - 1).to_le_bytes()));
    ledger.reject(&overfunded, &position_group, "funded-genesis-principal-must-match-range");
    let points = ledger.commit(&candidate, "atomic-funded-genesis");
    assert_eq!([amount(&ledger, &points[1]), amount(&ledger, &points[2])], state.principal);
    assert_eq!([amount(&ledger, &points[4]), amount(&ledger, &points[5])], plan.change);
}

impl PoolKey {
    fn state_data(&self, pool: &Program, revision: u64, surplus: [u128; 2]) -> Vec<u8> {
        let contents = pool.data("PoolState", &self.idle_state_fields(revision, surplus));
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

fn position_witnesses(programs: &Programs, proof: &[u8]) -> Vec<packed::Bytes> {
    let coordinates = [Arg::U64(0), Arg::U64(0)];
    let seed = programs.pool.witness(&coordinates);
    let pool_witness = packed::WitnessArgs::from_slice(&seed.raw_data())
        .unwrap()
        .as_builder()
        .output_type((!proof.is_empty()).then(|| Bytes::copy_from_slice(proof)).pack())
        .build();
    vec![
        pool_witness.as_bytes().pack(),
        packed::WitnessArgs::default().as_bytes().pack(),
        packed::WitnessArgs::default().as_bytes().pack(),
        programs.position.witness(&coordinates),
    ]
}

fn check_budget(ledger: &Ledger, tx: &TransactionView, state_index: usize, label: &str) {
    check_budget_with_limits(ledger, tx, state_index, label, MAX_TX_BYTES, MAX_WITNESS_BYTES);
}

fn check_budget_with_limits(
    ledger: &Ledger,
    tx: &TransactionView,
    state_index: usize,
    label: &str,
    tx_limit: usize,
    witness_limit: usize,
) {
    let cycles = ledger.context.verify_tx(tx, MAX_CYCLES).unwrap_or_else(|error| panic!("{label}: {error:?}"));
    let bytes = tx.data().as_slice().len();
    let witness_bytes = tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
    assert!(bytes <= tx_limit && witness_bytes <= witness_limit, "{label}: {bytes} Tx bytes, {witness_bytes} witness bytes");
    let state = tx.outputs().get(state_index).unwrap();
    let capacity = state.occupied_capacity(Capacity::bytes(STATE_BYTES).unwrap()).unwrap().as_u64();
    println!("{label}: {cycles} cycles, {bytes} tx bytes, {witness_bytes} witness bytes, {capacity} occupied state shannons");
}

impl PoolBalances {
    fn cells(self, programs: &Programs, key: &PoolKey, script: &packed::Script) -> Vec<Cell> {
        let pool = hash(script);
        let controller = programs.lock.script(&pool);
        vec![
            cell(controller.clone(), Some(script.clone()), programs.pool.data("PoolState", &key.state_fields(self))),
            reserve_cell(
                &programs.reserve,
                &key.assets[0],
                pool,
                hash(&controller),
                self.principal[0] + self.position_fees[0] + self.surplus[0],
            ),
            reserve_cell(
                &programs.reserve,
                &key.assets[1],
                pool,
                hash(&controller),
                self.principal[1] + self.position_fees[1] + self.surplus[1],
            ),
        ]
    }

    fn donated(self, amounts: [u64; 2]) -> Self {
        let quote = quote_donation(self.growth, self.liquidity, amounts).unwrap();
        assert_eq!(quote.idle_surplus, [0; 2]);
        Self {
            position_fees: std::array::from_fn(|index| self.position_fees[index] + u128::from(quote.position_inventory[index])),
            growth: quote.growth,
            revision: self.revision + 1,
            ..self
        }
    }
}

#[test]
fn first_position_and_active_donations_follow_the_signed_pool_lineage() {
    let programs = Programs::compile();
    let owner = 0x65;
    let mut ledger = Ledger::new(&programs.all(), &[0x41, 0x42, owner]);
    let mut assets = [issue(&mut ledger, &programs.asset, 0x41, owner), issue(&mut ledger, &programs.asset, 0x42, owner)];
    assets.sort_by_key(|(ty, _)| hash(ty));
    let [(a, a_point), (b, b_point)] = assets;
    let key = PoolKey { assets: [a, b], network: NETWORK, deployment: programs.deployment, fee: 30, fee_policy: None, spacing: 60 };
    let genesis_funding = ledger.seed_funding(owner, 1);
    let opening_wallet = Wallet { owner, assets: [a_point, b_point] };
    let (created, script) = genesis(&programs, &ledger, &key, &opening_wallet, &genesis_funding, 0, None);
    let genesis_cells = ledger.commit(&created, "genesis-before-first-position");
    let pool = hash(&script);
    let liquidity = 7000;
    let boundaries = [4036, 4156];
    let range = TickRange::new(boundaries[0], boundaries[1], key.spacing).unwrap();
    let change = TickIndex::reconstruct(pool, [0; 32], [])
        .unwrap()
        .range_liquidity_update(RangeLiquidityChange {
            range,
            current: 4096,
            amount: liquidity,
            funding: FundingChange::Add,
            active_before: 0,
            growth: [0; 2],
        })
        .unwrap();
    let principal = quote_principal(
        boundaries.map(|tick| price_at_tick(tick).unwrap()),
        price_at_tick(4096).unwrap(),
        liquidity,
        FundingChange::Add,
    )
    .unwrap()
    .map(u128::from);
    let mut state = PoolBalances {
        price: price_at_tick(4096).unwrap(),
        tick: 4096,
        root: change.next_root,
        liquidity,
        principal,
        position_fees: [0; 2],
        protocol_fees: [0; 2],
        growth: [0; 2],
        surplus: [0; 2],
        revision: 1,
    };
    let owner_script = owner_lock(owner);
    let position = PositionOpening { pool, owner: hash(&owner_script), boundaries, liquidity };
    let position_type = position.script(programs.position.script(&[]).code_hash(), &genesis_cells[0]);
    let mut outputs = state.cells(&programs, &key, &script);
    outputs.push(cell(owner_script.clone(), Some(position_type.clone()), programs.position.data("PositionState", &position.fields())));
    for (index, funded) in principal.into_iter().enumerate() {
        outputs.push(wallet_asset(&programs.asset, &key.assets[index], owner, amount(&ledger, &genesis_cells[3 + index]) - funded));
    }
    outputs.push(cell(owner_script, None, vec![]));
    let funding = ledger.seed_funding(owner, 2);
    let mut inputs = genesis_cells[..5].to_vec();
    inputs.push(funding);
    let open = ledger.build(
        &inputs,
        outputs,
        6,
        vec![
            programs.pool.witness(&[Arg::U64(0), Arg::U64(0)]),
            packed::WitnessArgs::default().as_bytes().pack(),
            packed::WitnessArgs::default().as_bytes().pack(),
            programs.position.witness(&[Arg::U64(0), Arg::U64(0)]),
        ],
    );
    let wrong_root = replace_output_data(&open, 0, |bytes| bytes[KEY_BYTES + 40] ^= 1);
    ledger.reject(&wrong_root, &["Inputs[0].Type"], "first-position-root-must-match-both-boundaries");
    let wrong_owner = replace_output_data(&open, 3, |bytes| bytes[32] ^= 1);
    ledger.reject(&wrong_owner, &["Inputs[0].Type", "Outputs[3].Type"], "first-position-owner-must-match-the-signed-lock");
    let wrong_bounds = replace_output_data(&open, 3, |bytes| bytes[64] ^= 1);
    ledger.reject(&wrong_bounds, &["Inputs[0].Type", "Outputs[3].Type"], "first-position-boundaries-are-committed");
    let donation_with_position = replace_output_data(&open, 0, |bytes| {
        bytes[KEY_BYTES + 24..KEY_BYTES + 104].fill(0);
        bytes[STATE_BYTES - 40..STATE_BYTES - 24].copy_from_slice(&principal[0].to_le_bytes());
        bytes[STATE_BYTES - 24..STATE_BYTES - 8].copy_from_slice(&principal[1].to_le_bytes());
    });
    ledger.reject(&donation_with_position, &["Outputs[3].Type"], "position-needs-a-root-changing-pool-transition");
    check_budget(&ledger, &open, 0, "first funded position");
    let opened = ledger.commit(&open, "first-funded-position");
    assert_eq!(ledger.live[&opened[3]].0.type_().to_opt(), Some(position_type.clone()));
    let mut pool_inputs = opened[..3].to_vec();
    let mut wallet = [opened[4].clone(), opened[5].clone()];
    let mut donation_total = [0u128; 2];
    for (round, donated) in [[61, 31], [0, 7]].into_iter().enumerate() {
        let successor = state.donated(donated);
        let mut outputs = successor.cells(&programs, &key, &script);
        for (index, donation) in donated.into_iter().map(u128::from).enumerate() {
            let change = amount(&ledger, &wallet[index]) - donation;
            donation_total[index] += donation;
            outputs.push(wallet_asset(&programs.asset, &key.assets[index], owner, change));
        }
        outputs.push(cell(owner_lock(owner), None, vec![]));
        let funding = ledger.seed_funding(owner, 3 + round as u32);
        let inputs = pool_inputs.iter().chain(&wallet).chain([&funding]).cloned().collect::<Vec<_>>();
        let tx = ledger.build(&inputs, outputs, 5, vec![programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])]);
        if round == 0 {
            for (label, offset) in [
                ("wrong-growth-in-active-donation", STATE_BYTES - 72),
                ("active-donation-cannot-mint-liquidity", KEY_BYTES + 24),
                ("active-donation-cannot-replace-tick-root", KEY_BYTES + 40),
            ] {
                let wrong = replace_output_data(&tx, 0, |bytes| bytes[offset] ^= 1);
                ledger.reject(&wrong, &["Inputs[0].Type"], label);
            }
            let idle = replace_output_data(&tx, 0, |bytes| {
                let fees = bytes[KEY_BYTES + 104..KEY_BYTES + 136].to_vec();
                bytes[KEY_BYTES + 104..KEY_BYTES + 136].fill(0);
                bytes[STATE_BYTES - 40..STATE_BYTES - 8].copy_from_slice(&fees);
            });
            ledger.reject(&idle, &["Inputs[0].Type"], "active-donation-cannot-credit-idle-surplus");
        }
        check_budget(&ledger, &tx, 0, "active fee-growth donation");
        let points = ledger.commit(&tx, "active-fee-growth-donation");
        let (output, data) = &ledger.live[&points[0]];
        let observed = key.inspect_candidate(NETWORK, &script, &programs.lock.script(&[]).code_hash(), output, data).unwrap();
        assert_eq!(observed.fee_growth_q64, successor.growth);
        for index in 0..2 {
            assert_eq!(amount(&ledger, &points[index + 1]), principal[index] + donation_total[index]);
        }
        wallet = [points[3].clone(), points[4].clone()];
        pool_inputs = points[..3].to_vec();
        state = successor;
    }
    let index =
        TickIndex::reconstruct(pool, state.root, [(boundaries[0], change.lower.after), (boundaries[1], change.upper.after)]).unwrap();
    let fee_proof = index.position_fee_proof(range);
    let accrued = FeeAccount::default().accrue(liquidity, state.growth, state.growth).unwrap();
    let (payment, collected) = accrued.quote_collection();
    assert_eq!(payment, [60, 37]);
    let mut position_input = opened[3].clone();
    for (round, (pay, fee_account)) in [([0, 0], accrued), (payment, collected)].into_iter().enumerate() {
        let label = ["realise-position-fees", "collect-position-fees"][round];
        let successor = PoolBalances {
            revision: state.revision + 1,
            position_fees: std::array::from_fn(|asset| state.position_fees[asset] - pay[asset]),
            ..state
        };
        let mut outputs = successor.cells(&programs, &key, &script);
        let position_data = programs.position.data("PositionState", &position.fields_with_fees(fee_account));
        outputs.push(cell(owner_lock(owner), Some(position_type.clone()), position_data.clone()));
        if round == 1 {
            for (asset, quantity) in pay.into_iter().enumerate() {
                outputs.push(wallet_asset(&programs.asset, &key.assets[asset], owner, quantity));
            }
        }
        let change_index = outputs.len();
        outputs.push(cell(owner_lock(owner), None, vec![]));
        let funding = ledger.seed_funding(owner, 5 + round as u32);
        let inputs = pool_inputs.iter().chain([&position_input, &funding]).cloned().collect::<Vec<_>>();
        let witnesses = |proof: &[u8]| position_witnesses(&programs, proof);
        let tx = ledger.build(&inputs, outputs.clone(), change_index, witnesses(&fee_proof));
        if round == 0 {
            let mut bad_opening = fee_proof;
            bad_opening[65] ^= 1;
            let bad_path = ledger.build(&inputs, outputs.clone(), change_index, witnesses(&bad_opening));
            ledger.reject(&bad_path, &["Inputs[0].Type"], "position-realisation-authenticates-both-tick-openings");
            let short = ledger.build(&inputs, outputs, change_index, witnesses(&fee_proof[1..]));
            ledger.reject(&short, &["Inputs[0].Type", "Inputs[3].Type"], "position-realisation-rejects-truncated-opening");
            let forged_position = replace_output_data(&tx, 3, |bytes| bytes[128] ^= 1);
            ledger.reject(&forged_position, &["Inputs[3].Type"], "position-realisation-recomputes-owed-fees");
        } else {
            let mut redirected = outputs;
            redirected[4].0 = redirected[4].0.clone().as_builder().lock(owner_lock(0x41)).build();
            let redirected = ledger.build(&inputs, redirected, change_index, witnesses(&fee_proof));
            ledger.reject(&redirected, &["Inputs[3].Type"], "position-collection-pays-the-recorded-owner");
            let stale_checkpoint = replace_output_data(&tx, 3, |bytes| bytes[96..112].fill(0));
            ledger.reject(&stale_checkpoint, &["Inputs[3].Type"], "position-collection-cannot-restore-spent-fee-growth");
        }
        check_budget_with_limits(&ledger, &tx, 0, label, MAX_FEE_TX_BYTES, MAX_FEE_WITNESS_BYTES);
        let points = ledger.commit(&tx, label);
        assert_eq!(ledger.live[&points[3]].1, position_data);
        for asset in 0..2 {
            assert_eq!(amount(&ledger, &points[asset + 1]), principal[asset] + successor.position_fees[asset]);
            if pay[asset] != 0 {
                assert_eq!(amount(&ledger, &points[asset + 4]), pay[asset]);
            }
        }
        assert!(!ledger.live.contains_key(&position_input));
        position_input = points[3].clone();
        pool_inputs = points[..3].to_vec();
        state = successor;
    }
    assert_eq!(state.position_fees, [1, 1]);
    let mut ticks = [change.lower.after, change.upper.after];
    let mut position = position;
    let mut account = collected;
    let steps = [
        ("increase-live-position", FundingChange::Add, 2_000),
        ("decrease-live-position", FundingChange::Remove, 3_000),
        ("withdraw-all-live-position-liquidity", FundingChange::Remove, 6_000),
        ("reopen-zero-liquidity-position", FundingChange::Add, 4_000),
    ];
    for (round, (label, direction, delta)) in steps.into_iter().enumerate() {
        let index =
            TickIndex::reconstruct(pool, state.root, boundaries.into_iter().zip(ticks).filter(|(_, tick)| tick.gross != 0)).unwrap();
        let update = index
            .range_liquidity_update(RangeLiquidityChange {
                range,
                current: state.tick,
                amount: delta,
                funding: direction,
                active_before: state.liquidity,
                growth: state.growth,
            })
            .unwrap();
        let next_ticks = [update.lower.after, update.upper.after];
        let accruing_ticks = if position.liquidity == 0 { next_ticks } else { ticks };
        let inside =
            range.inside_growth(state.tick, state.growth, accruing_ticks[0].growth_outside, accruing_ticks[1].growth_outside).unwrap();
        account = if position.liquidity == 0 {
            FeeAccount { checkpoint: inside, ..account }
        } else {
            account.accrue(position.liquidity, inside, state.growth).unwrap()
        };
        let funding = quote_principal(boundaries.map(|tick| price_at_tick(tick).unwrap()), state.price, delta, direction)
            .unwrap()
            .map(u128::from);
        let adding = direction == FundingChange::Add;
        let revised = std::array::from_fn(|asset| {
            if adding {
                state.principal[asset] + funding[asset]
            } else {
                state.principal[asset] - funding[asset]
            }
        });
        let successor = PoolBalances {
            liquidity: update.active_after,
            root: update.next_root,
            principal: revised,
            revision: state.revision + 1,
            ..state
        };
        position.liquidity = if adding { position.liquidity + delta } else { position.liquidity - delta };
        let position_data = programs.position.data("PositionState", &position.fields_with_fees(account));
        let mut inputs = pool_inputs.clone();
        inputs.push(position_input.clone());
        if adding {
            inputs.extend(wallet.iter().cloned());
        }
        inputs.push(ledger.seed_funding(owner, 7 + round as u32));
        let mut outputs = successor.cells(&programs, &key, &script);
        outputs.push(cell(owner_lock(owner), Some(position_type.clone()), position_data.clone()));
        for (asset, funded) in funding.into_iter().enumerate() {
            let quantity = if adding { amount(&ledger, &wallet[asset]) - funded } else { funded };
            outputs.push(wallet_asset(&programs.asset, &key.assets[asset], owner, quantity));
        }
        outputs.push(cell(owner_lock(owner), None, vec![]));
        let proof = update.position_funding_proof();
        let tx = ledger.build(&inputs, outputs.clone(), 6, position_witnesses(&programs, &proof));
        if round == 0 {
            let mut wrong_root = proof;
            *wrong_root.last_mut().unwrap() ^= 1;
            let wrong = ledger.build(&inputs, outputs.clone(), 6, position_witnesses(&programs, &wrong_root));
            ledger.reject(&wrong, &["Inputs[0].Type"], "funding-authenticates-the-intermediate-root");
            let mut wrong_upper = proof;
            wrong_upper[578 + 130] ^= 1;
            let wrong = ledger.build(&inputs, outputs, 6, position_witnesses(&programs, &wrong_upper));
            ledger.reject(&wrong, &["Inputs[0].Type"], "funding-authenticates-the-upper-path");
            let wrong_liquidity = replace_output_data(&tx, 3, |bytes| bytes[80] ^= 1);
            ledger.reject(&wrong_liquidity, &["Inputs[0].Type", "Inputs[3].Type"], "funding-binds-the-position-liquidity-delta");
            let wrong_fee = replace_output_data(&tx, 3, |bytes| bytes[160] ^= 1);
            ledger.reject(&wrong_fee, &["Inputs[3].Type"], "funding-preserves-the-fractional-fee-carry");
        } else if round == 1 {
            let mut redirected = outputs;
            redirected[4].0 = redirected[4].0.clone().as_builder().lock(owner_lock(0x41)).build();
            let redirected = ledger.build(&inputs, redirected, 6, position_witnesses(&programs, &proof));
            ledger.reject(&redirected, &["Inputs[3].Type"], "funding-refunds-the-recorded-owner");
            let mixed_balances = replace_output_data(&tx, 0, |bytes| {
                bytes[272..288].copy_from_slice(&(revised[0] - 1).to_le_bytes());
                bytes[304..320].copy_from_slice(&(state.position_fees[0] + 1).to_le_bytes());
            });
            ledger.reject(&mixed_balances, &["Inputs[0].Type", "Inputs[3].Type"], "funding-separates-principal-and-fees");
        }
        check_budget_with_limits(&ledger, &tx, 0, label, MAX_FUNDING_TX_BYTES, MAX_FUNDING_WITNESS_BYTES);
        let points = ledger.commit(&tx, label);
        assert_eq!(ledger.live[&points[3]].1, position_data);
        for (asset, principal) in successor.principal.into_iter().enumerate() {
            assert_eq!(amount(&ledger, &points[asset + 1]), principal + successor.position_fees[asset]);
            if !adding {
                assert_eq!(amount(&ledger, &points[asset + 4]), funding[asset]);
            }
        }
        if adding {
            wallet = [points[4].clone(), points[5].clone()];
        }
        if position.liquidity == 0 {
            assert_eq!(successor.root, [0; 32]);
            assert_eq!(successor.principal, [2, 2]);
        }
        assert!(!ledger.live.contains_key(&position_input));
        position_input = points[3].clone();
        pool_inputs = points[..3].to_vec();
        ticks = next_ticks;
        state = successor;
    }
    assert_eq!(account.checkpoint, [0, 0]);
    assert_eq!(account.fraction, collected.fraction);
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/concentrated-position-funding");
    ledger.archive(&directory, &programs.all());
}

#[test]
fn independent_pool_origins_and_reserves_execute_under_shared_code() {
    let programs = Programs::compile();
    println!("range pool ELF bytes: {}", programs.pool.code().len());
    println!("position ELF bytes: {}", programs.position.code().len());
    let mut ledger = Ledger::new(&programs.all(), &[0x41, 0x42, 0x43, 0x44, 0x65, 0x66]);
    let mut profiles = Vec::new();
    for (owner, issuer, fee, spacing) in [(0x65, 0x41, 30, 60), (0x66, 0x43, 9, 10)] {
        let mut assets = [issue(&mut ledger, &programs.asset, issuer, owner), issue(&mut ledger, &programs.asset, issuer + 1, owner)];
        assets.sort_by_key(|(ty, _)| hash(ty));
        let [(a, a_point), (b, b_point)] = assets;
        let wallet = Wallet { owner, assets: [a_point, b_point] };
        let key = PoolKey { assets: [a, b], network: NETWORK, deployment: programs.deployment, fee, fee_policy: None, spacing };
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
    let forged_growth = replace_output_data(&first.0, 0, |data| data[STATE_BYTES - 72] = 1);
    ledger.reject(&forged_growth, &["Outputs[0].Type"], "fee-growth-must-start-at-zero");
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
        assert_eq!(observed.occupied_shannons, 64_200_000_000);
        assert_eq!(observed.fee_growth_q64, [0; 2]);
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

#[test]
fn fee_policy_kind_is_bound_to_pool_genesis_identity() {
    use concentrated_pool::PoolFeePolicy;

    let assets = [1u8, 2].map(|byte| packed::Script::new_builder().code_hash([byte; 32].pack()).build());
    let first = packed::CellInput::new_builder().previous_output(packed::OutPoint::new([3; 32].pack(), 0u32)).build();
    let scope = [7; 32];
    let policies = [
        None,
        Some(PoolFeePolicy::Governed(scope)),
        Some(PoolFeePolicy::Treasury(scope)),
        Some(PoolFeePolicy::ExternalTreasury(scope)),
    ];
    let scripts = policies.map(|fee_policy| {
        let key = PoolKey { assets: assets.clone(), network: NETWORK, deployment: [8; 32], fee: 900, fee_policy, spacing: 60 };
        key.genesis_script([9; 32].pack(), &first, 0)
    });
    for (index, script) in scripts.iter().enumerate() {
        assert!(!scripts[..index].contains(script));
    }
}
