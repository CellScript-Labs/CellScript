//! Cross-deployment Position quote and canonical witness conformance.
#![cfg(all(feature = "cli", not(feature = "wasm")))]

#[path = "../examples/finance_client/concentrated_pool.rs"]
#[allow(dead_code)]
mod concentrated_pool;
#[path = "../examples/finance_client/concentrated_position_migration.rs"]
mod concentrated_position_migration;
#[path = "../examples/finance_client/concentrated_positions.rs"]
#[allow(dead_code)]
mod concentrated_positions;
#[path = "../examples/finance_client/concentrated_range_settlement.rs"]
#[allow(dead_code)]
mod concentrated_range_settlement;
#[path = "../examples/finance_client/concentrated_settlement.rs"]
#[allow(dead_code)]
mod concentrated_settlement;
#[path = "../examples/finance_client/concentrated_swaps.rs"]
#[allow(dead_code)]
mod concentrated_swaps;
#[path = "../examples/finance_client/concentrated_tick_index.rs"]
#[allow(dead_code)]
mod concentrated_tick_index;

use camino::Utf8Path;
use cellscript::{
    package::frozen_interface::{compile_module, compile_ordinary_module, EntrySelection, FrozenCompiledModule, FrozenPackageModule},
    CompileMetadata, CompileOptions, EntryWitnessArg,
};
use ckb_testtool::{
    ckb_types::{
        bytes::Bytes,
        core::{ScriptHashType, TransactionBuilder},
        packed,
        prelude::*,
    },
    context::Context,
};
use concentrated_pool::{script_hash, PoolBalances, PoolKey, PositionOpening};
use concentrated_position_migration::{migration_receipt_fields, quote, Order, QuoteError, Rebalance, Snapshot, ORDER_BYTES};
use concentrated_positions::{FeeAccount, FundingChange, Q64};
use concentrated_range_settlement::{prepare_funding, PositionFunding, RangeTape};
use concentrated_settlement::prepare_swap;
use concentrated_swaps::{price_at_tick, Amount, Direction, Request};
use concentrated_tick_index::TickIndex;
use std::{fs, process::Command};

const NETWORK: [u8; 32] = [10; 32];
const OWNER: [u8; 32] = [11; 32];
const POLICY: [u8; 32] = [12; 32];
const VM_CYCLES: u64 = 5_000_000;

fn script(byte: u8) -> packed::Script {
    packed::Script::new_builder().code_hash([byte; 32].pack()).hash_type(4u8).args(Bytes::copy_from_slice(&[byte; 32]).pack()).build()
}

struct Fixture {
    keys: [PoolKey; 2],
    pools: [packed::Script; 2],
    positions: [packed::Script; 2],
}

impl Fixture {
    fn new() -> Self {
        let mut assets = [script(7), script(8)];
        assets.sort_by_key(script_hash);
        let keys = [1, 2].map(|byte| PoolKey {
            assets: assets.clone(),
            network: NETWORK,
            deployment: [byte; 32],
            fee: 30,
            fee_policy: None,
            spacing: 10,
        });
        Self { keys, pools: [script(3), script(4)], positions: [script(5), script(6)] }
    }

    fn order(&self) -> Order {
        Order {
            genesis: NETWORK,
            pools: self.pools.each_ref().map(script_hash),
            positions: self.positions.each_ref().map(script_hash),
            owner: OWNER,
            policy_type: POLICY,
            policy_dep_index: 9,
            withdraw: 250_000,
            deposit: 160_000,
            minimum_withdrawal: [1, 1],
            maximum_deposit: [5_000, 5_000],
            maximum_fee: 100_000_000,
            maximum_capacity_debit: 100_000_000,
            rebalance: None,
        }
    }

    fn snapshots(&self) -> [Snapshot<'_>; 2] {
        std::array::from_fn(|index| {
            let key = &self.keys[index];
            let pool = &self.pools[index];
            let pool_hash = script_hash(pool);
            let empty = PoolBalances {
                price: price_at_tick(4096).unwrap(),
                tick: 4096,
                liquidity: 0,
                root: [0; 32],
                principal: [0; 2],
                position_fees: [0; 2],
                protocol_fees: [0; 2],
                growth: [0; 2],
                surplus: [0; 2],
                revision: index as u64 + 4,
            };
            let opening =
                PositionOpening { pool: pool_hash, owner: OWNER, boundaries: [[3956, 4236], [4006, 4186]][index], liquidity: 0 };
            let start = PositionFunding { opening, account: FeeAccount::default() };
            let empty_ticks = TickIndex::reconstruct(pool_hash, empty.root, []).unwrap();
            let opened = prepare_funding(key.spacing, empty, &empty_ticks, start, FundingChange::Add, 1_000_000).unwrap();
            let ticks = empty_ticks.apply_range_update(&opened.update).unwrap();
            let mut balances = opened.balances;
            if index == 0 {
                balances.growth = [Q64 + Q64 / 2, Q64 / 3];
                balances.position_fees = [1_600_000, 500_000];
            }
            let tx = [u8::try_from(index).unwrap() + 15; 32].pack();
            Snapshot {
                key,
                pool,
                position: &self.positions[index],
                predecessors: [packed::OutPoint::new(tx.clone(), 0), packed::OutPoint::new(tx, 3)],
                funding: opened.position,
                balances,
                ticks,
            }
        })
    }
}

#[test]
fn moves_withdrawal_principal_without_prefunding_and_preserves_source_fees() {
    let fixture = Fixture::new();
    let quotes = [
        None,
        Some(Rebalance {
            direction: Direction::AToB,
            amount: Amount::ExactInput { gross: 120, minimum_output: 100 },
            price_limit: price_at_tick(4050).unwrap(),
            step_limit: 3,
        }),
        Some(Rebalance {
            direction: Direction::BToA,
            amount: Amount::ExactOutput { output: 90, maximum_input: 200 },
            price_limit: price_at_tick(4160).unwrap(),
            step_limit: 3,
        }),
    ];
    let [source, target] = fixture.snapshots();
    for rebalance in quotes {
        let order = Order { rebalance, ..fixture.order() };
        let bytes = order.encode().unwrap();
        assert_eq!(Order::decode(&bytes), Some(order));
        let result = quote(order, fixture.snapshots()).unwrap();
        let mut funds = result.withdrawal.principal;
        assert_eq!(result.predecessors, [source.predecessors.clone(), target.predecessors.clone()]);
        assert_eq!(result.withdrawal.position.opening.liquidity, source.funding.opening.liquidity - order.withdraw);
        assert_eq!(result.deposit.position.opening.liquidity, target.funding.opening.liquidity + order.deposit);
        assert_eq!(result.withdrawal.position.account.owed, [1_500_000, 333_333]);
        assert_ne!(result.withdrawal.position.account.fraction[1], 0);
        assert_eq!(result.withdrawal.balances.position_fees, source.balances.position_fees);
        let mut deposit_base = target.balances;
        if let Some(executed) = &result.rebalance {
            let input_asset = usize::from(rebalance.unwrap().direction == Direction::BToA);
            funds[input_asset] -= u128::from(executed.amounts[0]);
            funds[1 - input_asset] += u128::from(executed.amounts[1]);
            assert!(!executed.proof.is_empty());
            assert_eq!(executed.balances.revision, target.balances.revision + 1);
            let fields = migration_receipt_fields(order, target.key.fee, [1; 32], [2; 32]).unwrap();
            let mode = u64::from_le_bytes(fields[2].1.as_slice().try_into().unwrap());
            let bytes = result.destination_tape(order, target.key.fee).unwrap();
            let tape = RangeTape::parse(&bytes, mode, target.key.fee).unwrap();
            assert_eq!(tape.withdrawn, 0);
            assert_eq!(tape.added, order.deposit);
            assert_eq!(tape.swaps, executed.proof);
            assert!(tape.matches_midpoint(executed.balances));
            deposit_base = executed.balances;
        } else {
            assert!(result.destination_tape(order, target.key.fee).is_none());
            assert!(migration_receipt_fields(order, target.key.fee, [1; 32], [2; 32]).is_none());
        }
        assert_eq!(result.withdrawal.balances.revision, source.balances.revision + 1);
        assert_eq!(result.deposit.balances.revision, target.balances.revision + 1);
        assert_eq!(result.tick_successors[0].root_hash(), result.withdrawal.balances.root);
        assert_eq!(result.tick_successors[1].root_hash(), result.deposit.balances.root);
        for (asset, available) in funds.into_iter().enumerate() {
            assert_eq!(result.refund[asset] + result.deposit.principal[asset], available);
            assert_eq!(
                result.withdrawal.balances.principal[asset] + result.withdrawal.principal[asset],
                source.balances.principal[asset]
            );
            assert_eq!(deposit_base.principal[asset] + result.deposit.principal[asset], result.deposit.balances.principal[asset]);
        }
    }
    let order = Order { withdraw: source.funding.opening.liquidity, ..fixture.order() };
    let full = quote(order, fixture.snapshots()).unwrap();
    assert_eq!(full.withdrawal.position.opening.liquidity, 0);
    assert_eq!(full.withdrawal.position.account.owed, [1_500_000, 333_333]);
    assert_eq!(full.tick_successors[0].root_hash(), [0; 32]);
}

#[test]
fn rejects_wrong_lineage_failed_selected_swap_and_excess_debit() {
    let fixture = Fixture::new();
    let order = fixture.order();
    let [source, mut target] = fixture.snapshots();
    target.balances.root[0] ^= 1;
    assert_eq!(quote(order, [source, target]).err(), Some(QuoteError::StaleTicks));
    let [source, mut target] = fixture.snapshots();
    target.predecessors[0] = source.predecessors[1].clone();
    assert_eq!(quote(order, [source, target]).err(), Some(QuoteError::RepeatedPredecessor));
    let [source, mut target] = fixture.snapshots();
    target.funding.opening.owner[0] ^= 1;
    assert_eq!(quote(order, [source, target]).err(), Some(QuoteError::WrongIdentity));
    let floor = Order { minimum_withdrawal: [5_000, 0], ..order };
    assert_eq!(quote(floor, fixture.snapshots()).err(), Some(QuoteError::MinimumWithdrawal));
    let too_small = Order { maximum_deposit: [0, 0], ..order };
    assert_eq!(quote(too_small, fixture.snapshots()).err(), Some(QuoteError::MaximumDeposit));
    let too_large = Order { deposit: 500_000, ..order };
    assert_eq!(quote(too_large, fixture.snapshots()).err(), Some(QuoteError::InsufficientProceeds));
    let failed = Order {
        rebalance: Some(Rebalance {
            direction: Direction::AToB,
            amount: Amount::ExactOutput { output: 120, maximum_input: 1 },
            price_limit: price_at_tick(4050).unwrap(),
            step_limit: 3,
        }),
        ..order
    };
    assert!(failed.encode().is_some());
    assert_eq!(quote(failed, fixture.snapshots()).err(), Some(QuoteError::Rebalance));
    assert!(quote(order, fixture.snapshots()).is_ok());
}

#[test]
fn rebuild_retains_the_order_after_a_competing_target_swap() {
    let fixture = Fixture::new();
    let order = fixture.order();
    let encoded = order.encode().unwrap();
    let before = quote(order, fixture.snapshots()).unwrap();
    let [source, mut target] = fixture.snapshots();
    let trade = Request {
        direction: Direction::AToB,
        amount: Amount::ExactInput { gross: 500, minimum_output: 400 },
        price_limit: price_at_tick(4030).unwrap(),
        fee_bps: target.key.fee,
        step_limit: 3,
    };
    let competing = prepare_swap(order.pools[1], target.balances, target.ticks, trade).unwrap();
    target.balances = competing.successor;
    target.ticks = competing.index;
    target.predecessors[0] = packed::OutPoint::new([38; 32].pack(), 0);
    let after = quote(Order::decode(&encoded).unwrap(), [source, target]).unwrap();
    assert_eq!(Order::decode(&encoded).unwrap().encode().unwrap(), encoded);
    assert_eq!(before.predecessors[0], after.predecessors[0]);
    assert_ne!(before.predecessors[1][0], after.predecessors[1][0]);
    assert_eq!(before.predecessors[1][1], after.predecessors[1][1]);
    assert_eq!(before.withdrawal.balances, after.withdrawal.balances);
    assert_eq!(after.deposit.balances.revision, before.deposit.balances.revision + 1);
    assert_ne!(before.deposit.principal, after.deposit.principal);
}

fn compile_fixture(source: &str) -> (tempfile::TempDir, FrozenCompiledModule, FrozenPackageModule) {
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path().join("entry");
    let dependency = snapshot.path().join("command");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(dependency.join("src")).unwrap();
    fs::write(dependency.join("Cell.toml"), include_str!("../examples/finance/concentrated-position-migration/Cell.toml")).unwrap();
    fs::write(dependency.join("src/lib.cell"), include_str!("../examples/finance/concentrated-position-migration/src/lib.cell"))
        .unwrap();
    fs::write(
        root.join("Cell.toml"),
        format!(
            "[package]\nname = \"migration_command_fixture\"\nversion = \"0.1.0\"\ncellscript_version = \">=0.33.0-alpha.2\"\nedition = \"2027\"\n\
             [dependencies]\nfinance_concentrated_position_migration = {{ path = \"../command\" }}\n\
             [environments.dev]\nchain_id = \"migration-command-test\"\ngenesis_hash = \"0x{}\"\n\
             [build]\ntarget = \"riscv64-elf\"\ntarget_profile = \"ckb\"\n",
            hex::encode(NETWORK)
        ),
    )
    .unwrap();
    fs::write(root.join("src/main.cell"), source).unwrap();
    let locked = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(&root).args(["lock", "--json"]).output().unwrap();
    assert!(locked.status.success(), "{}", String::from_utf8_lossy(&locked.stderr));
    let root = Utf8Path::from_path(&root).unwrap();
    let entry = EntrySelection::Action("verify".into());
    let developer = compile_ordinary_module(root, "dev", CompileOptions::default(), entry.clone()).unwrap();
    let architect = compile_module(root, "dev", CompileOptions::default(), entry).unwrap();
    (snapshot, developer, architect)
}

#[test]
fn developer_and_architect_execute_the_same_canonical_command() {
    let (_snapshot, developer, architect) = compile_fixture(
        "module migration_command_fixture;
         use finance_concentrated_position_migration::{PositionMigrationOrder, valid_order};
         public action verify(witness order: PositionMigrationOrder) { require valid_order(order); }
",
    );
    let metadata: CompileMetadata = serde_json::from_slice(architect.bundle()[1]).unwrap();
    assert_eq!(developer.artifact(), architect.bundle()[0]);

    let order = Fixture::new().order();
    let selected = Order {
        rebalance: Some(Rebalance {
            direction: Direction::BToA,
            amount: Amount::ExactOutput { output: 90, maximum_input: 200 },
            price_limit: price_at_tick(4160).unwrap(),
            step_limit: 3,
        }),
        ..order
    };
    let skip = order.encode().unwrap();
    let swap = selected.encode().unwrap();
    let mut cases = vec![(skip, true), (swap, true)];
    for (base, index, changed) in [(skip, 0, 0), (skip, 232, 32), (skip, 304 + 8, 1), (swap, 304, 5), (swap, 328, 9)] {
        let mut malformed = base;
        malformed[index] = changed;
        cases.push((malformed, false));
    }
    for (bytes, expected) in cases {
        assert_eq!(Order::decode(&bytes).is_some(), expected, "native codec");
        let witness =
            |metadata: &CompileMetadata| metadata.actions[0].entry_witness_args(&[EntryWitnessArg::Bytes(bytes.to_vec())]).unwrap();
        let ordinary = witness(developer.metadata());
        let checked = witness(&metadata);
        assert_eq!(ordinary, checked);
        let run = |elf, bytes: Vec<u8>| {
            let mut node = Context::new_with_deterministic_rng();
            let dep = node.deploy_cell(Bytes::copy_from_slice(elf));
            let always = node.deploy_cell(Bytes::from_static(ckb_testtool::builtin::ALWAYS_SUCCESS.as_ref()));
            let lock = node.build_script(&always, Bytes::new()).unwrap();
            let type_script = node.build_script(&dep, Bytes::new()).unwrap();
            let input = node
                .create_cell(packed::CellOutput::new_builder().capacity(100_000_000_000u64).lock(lock.clone()).build(), Bytes::new());
            let tx = TransactionBuilder::default()
                .input(packed::CellInput::new(input, 0))
                .output(
                    packed::CellOutput::new_builder().capacity(99_900_000_000u64).lock(lock).type_(Some(type_script).pack()).build(),
                )
                .output_data(Bytes::new().pack())
                .witness(packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(bytes)).pack()).build().as_bytes().pack())
                .build();
            let tx = node.complete_tx(tx);
            node.verify_tx(&tx, VM_CYCLES).ok()
        };
        let cycles = run(developer.artifact(), ordinary);
        assert_eq!(cycles.is_some(), expected, "compiled VM command");
        assert_eq!(cycles, run(architect.bundle()[0], checked));
    }
    assert!(Order::decode(&[0; ORDER_BYTES - 1]).is_none());
}

#[test]
fn both_assurance_modes_resolve_the_immutable_type_id_permit() {
    let mut context = Context::new_with_deterministic_rng();
    let minimum = cellscript::compile(
        include_str!("../examples/finance/minimum/src/main.cell"),
        CompileOptions {
            edition: cellscript::CellScriptEdition::Edition2027,
            target: Some("riscv64-elf".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let minimum_dep = context.deploy_cell(Bytes::copy_from_slice(&minimum.artifact_bytes));
    let immutable = context.build_script_with_hash_type(&minimum_dep, ScriptHashType::Data2, Bytes::new()).unwrap();
    let always_dep = context.deploy_cell(Bytes::from_static(ckb_testtool::builtin::ALWAYS_SUCCESS.as_ref()));
    let owner = context.build_script(&always_dep, Bytes::new()).unwrap();
    let dep = |point| packed::CellDep::new_builder().out_point(point).build();
    let funding = packed::CellOutput::new_builder().capacity(200_000_000_000u64).lock(owner.clone()).build();
    let first = packed::CellInput::new(context.create_cell(funding.clone(), Bytes::new()), 0);
    let policy_at = |index| {
        let args = cellscript_ckb_adapter::type_id_args_from_first_input(&first, index);
        packed::Script::new_builder()
            .code_hash(cellscript::ckb_abi::type_id::CODE_HASH)
            .hash_type(1u8)
            .args(Bytes::copy_from_slice(&args).pack())
            .build()
    };
    let anchored = policy_at(0);
    let order = Order { policy_type: script_hash(&anchored), policy_dep_index: 0, ..Fixture::new().order() };
    let payload = Bytes::copy_from_slice(&order.permit_bytes());
    let output_at = |type_script: packed::Script| {
        packed::CellOutput::new_builder().capacity(99_900_000_000u64).lock(immutable.clone()).type_(Some(type_script).pack()).build()
    };
    let outputs = [output_at(anchored), output_at(policy_at(1))];
    let publication = TransactionBuilder::default()
        .input(first)
        .cell_dep(dep(always_dep.clone()))
        .outputs(outputs.clone())
        .outputs_data([payload.clone().pack(), payload.clone().pack()])
        .build();
    context.verify_tx(&publication, VM_CYCLES).expect("native Type ID permit creation");
    let permits = std::array::from_fn::<_, 2, _>(|index| {
        let point = packed::OutPoint::new(publication.hash(), index as u32);
        context.create_cell_with_out_point(point.clone(), outputs[index].clone(), payload.clone());
        point
    });

    let attempted_spend = TransactionBuilder::default()
        .input(packed::CellInput::new(permits[0].clone(), 0))
        .cell_dep(dep(minimum_dep))
        .output(funding.clone().as_builder().capacity(99_800_000_000u64).build())
        .output_data(Bytes::new().pack())
        .build();
    let failure = context.verify_tx(&attempted_spend, VM_CYCLES).expect_err("the locked policy cannot be spent");
    let assertion = cellscript::runtime_errors::CellScriptRuntimeError::AssertionFailed as u8;
    assert!(failure.to_string().contains(&format!("error code {assertion} ")), "{failure}");

    let literal = |bytes: &[u8]| bytes.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
    let (_snapshot, developer, architect) = compile_fixture(&format!(
        "module migration_command_fixture;\n\
         use finance_concentrated_position_migration::{{PositionMigrationOrder, valid_permit}};\n\
         public action verify(witness order: PositionMigrationOrder) {{\n\
             require valid_permit(order, Hash::from_bytes(b\"{}\"), Hash::from_bytes(b\"{}\"), Hash::from_bytes(b\"{}\"));\n\
         }}\n",
        literal(&NETWORK),
        literal(&order.policy_type),
        literal(immutable.code_hash().as_slice())
    ));
    assert_eq!(developer.artifact(), architect.bundle()[0]);
    let metadata: CompileMetadata = serde_json::from_slice(architect.bundle()[1]).unwrap();

    let changed_destination = Order { positions: [order.positions[0], [77; 32]], ..order };
    let changed_domain = Order { genesis: [17; 32], ..order };
    let out_of_bounds = Order { policy_dep_index: 31, ..order };
    let cases = [
        (Some(&permits[0]), order, true),
        (Some(&permits[1]), order, false),
        (None, order, false),
        (Some(&permits[0]), out_of_bounds, false),
        (Some(&permits[0]), changed_destination, false),
        (Some(&permits[0]), changed_domain, false),
    ];
    let input = context.create_cell(funding.clone(), Bytes::new());
    let code = context.deploy_cell(Bytes::copy_from_slice(developer.artifact()));
    let contract = context.build_script_with_hash_type(&code, ScriptHashType::Data2, Bytes::new()).unwrap();
    for (selected, order, succeeds) in cases {
        let encoded = order.encode().unwrap();
        let witness = |metadata: &CompileMetadata| {
            let input_type = metadata.actions[0].entry_witness_args(&[EntryWitnessArg::Bytes(encoded.to_vec())]).unwrap();
            packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(input_type)).pack()).build().as_bytes().pack()
        };
        let candidate = |witness| {
            TransactionBuilder::default()
                .input(packed::CellInput::new(input.clone(), 0))
                .cell_deps(selected.cloned().map(dep).into_iter().chain([dep(always_dep.clone()), dep(code.clone())]))
                .output(funding.clone().as_builder().capacity(199_900_000_000u64).type_(Some(contract.clone()).pack()).build())
                .output_data(Bytes::new().pack())
                .witness(witness)
                .build()
        };
        let ordinary = candidate(witness(developer.metadata()));
        let independent = candidate(witness(&metadata));
        assert_eq!(ordinary.data().as_slice(), independent.data().as_slice());
        let cycles = context.verify_tx(&ordinary, VM_CYCLES).ok();
        assert_eq!(cycles.is_some(), succeeds);
        assert_eq!(cycles, context.verify_tx(&independent, VM_CYCLES).ok());
    }
}
