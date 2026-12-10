use super::*;
use camino::Utf8Path;
use cellscript::{
    package::frozen_interface::{compile_ordinary_module, EntrySelection, FrozenCompiledModule},
    CompileOptions,
};
use concentrated_position_migration::{migration_receipt_fields, quote, Order, Quote, Rebalance, Snapshot, ORDER_BYTES};
use concentrated_range_settlement::{funding_receipt_fields, prepare_funding, PositionFunding};
use concentrated_settlement::receipt_script;
use concentrated_swaps::{Amount, Direction};
use std::collections::HashSet;

const OWNER: u8 = 0x68;
const AUTHORITY_FUNDING: u32 = 101;
const FUNDING_LIMIT: u64 = 100_000_000_000;

struct Deployment {
    programs: Programs,
    compiled_position: FrozenCompiledModule,
    compiled_pool: FrozenCompiledModule,
}

impl Deployment {
    fn new(entry: &'static str, permit: &packed::Script, minimum: &Program, unified: bool) -> Self {
        let source = Programs::source_snapshot();
        let finance = source.path().join("finance");
        let literal = |bytes: &[u8]| bytes.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
        let root = format!(
            "module finance_concentrated_migration_deployment;\n\
             public fn migration_genesis() -> Hash {{ return Hash::from_bytes(b\"{}\"); }}\n\
             public fn migration_permit_type() -> Hash {{ return Hash::from_bytes(b\"{}\"); }}\n\
             public fn migration_immutable_lock() -> Hash {{ return Hash::from_bytes(b\"{}\"); }}\n",
            literal(&NETWORK),
            literal(permit.calc_script_hash().as_slice()),
            literal(minimum.script(&[]).code_hash().as_slice())
        );
        fs::write(finance.join("concentrated-migration-deployment/src/lib.cell"), root).unwrap();
        let programs = Programs::compile_snapshot(source, unified, Some(entry));
        let ordinary = |path: &str, entry: &str| {
            compile_ordinary_module(
                Utf8Path::from_path(&finance.join(path)).unwrap(),
                "dev",
                CompileOptions::default(),
                EntrySelection::Action(entry.into()),
            )
            .unwrap()
        };
        let compiled_position = ordinary("concentrated-migration-position", entry);
        let compiled_pool = ordinary("concentrated-pool", "verify");
        assert_eq!(programs.position.code(), compiled_position.artifact());
        assert_eq!(programs.pool.code(), compiled_pool.artifact());
        Self { programs, compiled_position, compiled_pool }
    }

    fn witnesses(&self, index: u64, proof: &[u8], order: Option<&[u8; ORDER_BYTES]>) -> [packed::Bytes; 4] {
        let coordinate = [Arg::U64(index), Arg::U64(index)];
        let position_args = [
            Arg::U64(0),
            Arg::U64(0),
            Arg::U64(u64::from(order.is_some())),
            Arg::Bytes(order.map_or([0; ORDER_BYTES], |value| *value).to_vec()),
        ];
        let developer_entry =
            |program: &FrozenCompiledModule, args: &[Arg]| program.metadata().actions[0].entry_witness_args(args).unwrap();
        let pool = self.programs.pool.witness(&coordinate);
        let position = self.programs.position.witness(&position_args);
        for (arch, dev) in [
            (&pool, developer_entry(&self.compiled_pool, &coordinate)),
            (&position, developer_entry(&self.compiled_position, &position_args)),
        ] {
            let fields = packed::WitnessArgs::from_slice(&arch.raw_data()).unwrap();
            assert_eq!(fields.input_type().to_opt().unwrap().raw_data(), dev);
        }
        let pool = packed::WitnessArgs::from_slice(&pool.raw_data())
            .unwrap()
            .as_builder()
            .output_type((!proof.is_empty()).then(|| Bytes::copy_from_slice(proof)).pack())
            .build()
            .as_bytes()
            .pack();
        let empty = packed::WitnessArgs::default().as_bytes().pack();
        [pool, empty.clone(), empty, position]
    }
}

struct PositionedPool {
    key: PoolKey,
    pool: packed::Script,
    position: packed::Script,
    cells: [packed::OutPoint; 4],
    balance: PoolBalances,
    funding: PositionFunding,
    ticks: TickIndex,
    wallet: Wallet,
}

impl PositionedPool {
    fn snapshot(&self) -> Snapshot<'_> {
        Snapshot {
            key: &self.key,
            pool: &self.pool,
            position: &self.position,
            predecessors: [self.cells[0].clone(), self.cells[3].clone()],
            funding: self.funding,
            balances: self.balance,
            ticks: TickIndex::reconstruct(hash(&self.pool), self.balance.root, self.ticks.initialized()).unwrap(),
        }
    }

    fn open(ledger: &mut Ledger, deployment: &Deployment, key: PoolKey, wallet: Wallet, boundaries: [u64; 2], nonce: u32) -> Self {
        let payment = ledger.seed_funding(OWNER, nonce);
        let programs = &deployment.programs;
        let (tx, pool) = genesis(programs, ledger, &key, &wallet, &payment, 0, None);
        let points = ledger.commit(&tx, "migration-pool-genesis");
        let opening = PositionOpening { pool: hash(&pool), owner: hash(&owner_lock(OWNER)), boundaries, liquidity: 0 };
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
            revision: 0,
        };
        let empty_index = TickIndex::reconstruct(opening.pool, empty.root, []).unwrap();
        let start = PositionFunding { opening, account: FeeAccount::default() };
        let addition = prepare_funding(key.spacing, empty, &empty_index, start, FundingChange::Add, 1_000_000).unwrap();
        let balance = PoolBalances { revision: 1, ..addition.balances };
        let funding = addition.position;
        let position = funding.opening.script(programs.position.script(&[]).code_hash(), &points[0]);
        let mut outputs = balance.cells(programs, &key, &pool);
        outputs.push(cell(
            owner_lock(OWNER),
            Some(position.clone()),
            programs.position.data("PositionState", &funding.opening.fields_with_fees(funding.account)),
        ));
        for (index, principal) in addition.principal.into_iter().enumerate() {
            outputs.push(wallet_asset(&programs.asset, &key.assets[index], OWNER, amount(ledger, &points[3 + index]) - principal));
        }
        outputs.push(cell(owner_lock(OWNER), None, vec![]));
        let mut inputs = points[..5].to_vec();
        inputs.push(ledger.seed_funding(OWNER, nonce + 1));
        let tx = ledger.build(&inputs, outputs, 6, deployment.witnesses(0, &[], None).into());
        let points = ledger.commit(&tx, "migration-pool-position-funding");
        let cells = std::array::from_fn(|index| points[index].clone());
        let wallet = Wallet { owner: OWNER, assets: [points[4].clone(), points[5].clone()] };
        let ticks = empty_index.apply_range_update(&addition.update).unwrap();
        Self { key, pool, position, cells, balance, funding, ticks, wallet }
    }

    fn donate(&mut self, ledger: &mut Ledger, deployment: &Deployment, amounts: [u64; 2], nonce: u32) {
        let programs = &deployment.programs;
        let next = self.balance.donated(amounts);
        let mut outputs = next.cells(programs, &self.key, &self.pool);
        for (index, quantity) in amounts.into_iter().enumerate() {
            outputs.push(wallet_asset(
                &programs.asset,
                &self.key.assets[index],
                OWNER,
                amount(ledger, &self.wallet.assets[index]) - u128::from(quantity),
            ));
        }
        outputs.push(cell(owner_lock(OWNER), None, vec![]));
        let payment = ledger.seed_funding(OWNER, nonce);
        let inputs = self.cells[..3].iter().chain(&self.wallet.assets).chain([&payment]).cloned().collect::<Vec<_>>();
        let tx = ledger.build(&inputs, outputs, 5, vec![programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])]);
        let points = ledger.commit(&tx, "migration-pool-active-donation");
        self.wallet.assets = [points[3].clone(), points[4].clone()];
        self.cells[..3].clone_from_slice(&points[..3]);
        self.balance = next;
    }
}

fn permit_type(funding: packed::OutPoint, output: u64) -> packed::Script {
    let first = packed::CellInput::new(funding, 0);
    let args = cellscript_ckb_adapter::type_id_args_from_first_input(&first, output);
    packed::Script::new_builder()
        .code_hash(cellscript::ckb_abi::type_id::CODE_HASH)
        .hash_type(1u8)
        .args(Bytes::copy_from_slice(&args).pack())
        .build()
}

fn dependency(point: packed::OutPoint) -> packed::CellDep {
    packed::CellDep::new_builder().out_point(point).build()
}

fn with_occupied_capacity((output, data): Cell) -> Cell {
    let exact = output.occupied_capacity(Capacity::bytes(data.len()).unwrap()).unwrap().as_u64();
    (output.as_builder().capacity(exact).build(), data)
}

fn refund(asset: &Program, ty: &packed::Script, quantity: u128) -> Cell {
    let refund = if quantity == 0 { cell(owner_lock(OWNER), None, vec![]) } else { wallet_asset(asset, ty, OWNER, quantity) };
    with_occupied_capacity(refund)
}

fn build(
    ledger: &Ledger,
    deployments: [&Deployment; 2],
    pools: [&PositionedPool; 2],
    order: Order,
    execution: &Quote,
    fee: &packed::OutPoint,
) -> TransactionView {
    let legs = [&execution.withdrawal, &execution.deposit];
    let mut outputs = Vec::new();
    let mut witnesses = Vec::new();
    let encoded = order.encode().unwrap();
    for (index, ((deployment, pool), leg)) in deployments.into_iter().zip(pools).zip(legs).enumerate() {
        let programs = &deployment.programs;
        outputs.extend(leg.balances.cells(programs, &pool.key, &pool.pool));
        outputs.push(cell(
            owner_lock(OWNER),
            Some(pool.position.clone()),
            programs.position.data("PositionState", &leg.position.opening.fields_with_fees(leg.position.account)),
        ));
        let proof = leg.update.position_funding_proof();
        let proof = if index == 1 && execution.rebalance.is_some() { &[][..] } else { &proof };
        witnesses.extend(deployment.witnesses((index * 4) as u64, proof, Some(&encoded)));
    }
    let target = &deployments[1].programs;
    let destination = pools[1];
    let tape = execution.destination_tape(order, destination.key.fee);
    if tape.is_some() {
        let fields =
            migration_receipt_fields(order, destination.key.fee, target.settlement.funding, ckb_blake2b256(target.swap.code()))
                .unwrap();
        let coordinates = [Arg::U64(4), Arg::U64(4)];
        outputs.push(with_occupied_capacity(cell(
            owner_lock(OWNER),
            Some(receipt_script(order.pools[1], &destination.cells[0], target.swap.script(&[]).code_hash())),
            target.swap.data("RangeSwapReceipt", &fields),
        )));
        witnesses.push(target.swap.witness(&coordinates));
        if let Some(funding) = &target.funding {
            outputs.push(with_occupied_capacity(cell(
                owner_lock(OWNER),
                Some(receipt_script(order.pools[1], &destination.cells[0], funding.script(&[]).code_hash())),
                funding.data("RangeFundingReceipt", &funding_receipt_fields(order.pools[1], order.owner, target.settlement.base)),
            )));
            witnesses.push(funding.witness(&coordinates));
        }
    }
    for (index, value) in execution.refund.into_iter().enumerate() {
        outputs.push(refund(&deployments[0].programs.asset, &pools[0].key.assets[index], value));
    }
    let change = outputs.len();
    outputs.push(cell(owner_lock(OWNER), None, ckb_blake2b256(&encoded).to_vec()));
    if let Some(proof) = tape {
        witnesses.resize(outputs.len() + 4, packed::WitnessArgs::default().as_bytes().pack());
        witnesses.push(packed::WitnessArgs::new_builder().output_type(Some(Bytes::from(proof)).pack()).build().as_bytes().pack());
    }
    let inputs = pools.into_iter().flat_map(|pool| pool.cells.iter()).chain([fee]).cloned().collect::<Vec<_>>();
    ledger.build(&inputs, outputs, change, witnesses)
}

fn apply(ledger: &mut Ledger, tx: &TransactionView, quote: Quote, pools: [&mut PositionedPool; 2], label: &str) {
    let points = ledger.commit(tx, label);
    let legs = [quote.withdrawal, quote.deposit];
    for (index, ((pool, leg), ticks)) in pools.into_iter().zip(legs).zip(quote.tick_successors).enumerate() {
        let offset = index * 4;
        pool.cells.clone_from_slice(&points[offset..offset + 4]);
        pool.balance = leg.balances;
        pool.funding = leg.position;
        pool.ticks = ticks;
        let reserve: [u128; 2] = std::array::from_fn(|asset| pool.balance.principal[asset] + pool.balance.position_fees[asset]);
        let actual = std::array::from_fn(|asset| amount(ledger, &pool.cells[asset + 1]));
        assert_eq!(actual, reserve);
    }
}

struct MigrationFixture {
    ledger: Ledger,
    source: Deployment,
    target: Deployment,
    first: PositionedPool,
    second: PositionedPool,
    order: Order,
    permits: Vec<packed::OutPoint>,
    assets: [packed::Script; 2],
}

fn migration_fixture(unified: bool) -> MigrationFixture {
    let minimum_source = Programs::source_snapshot();
    let minimum = Program::compile(&minimum_source.path().join("finance/minimum"), "migration-minimum", false);
    let authority_input = packed::OutPoint::new(owner_lock(OWNER).calc_script_hash(), AUTHORITY_FUNDING);
    let anchoring_type = permit_type(authority_input.clone(), 0);
    let lookalike_type = permit_type(authority_input.clone(), 1);
    let source = Deployment::new("export", &anchoring_type, &minimum, unified);
    let target = Deployment::new("import", &anchoring_type, &minimum, unified);
    assert_ne!(source.programs.position.code(), target.programs.position.code());
    assert_ne!(source.programs.pool.code(), target.programs.pool.code());
    let mut seen = HashSet::new();
    let programs = source
        .programs
        .all()
        .into_iter()
        .chain(target.programs.all())
        .chain([&minimum])
        .filter(|program| seen.insert(program.code()))
        .collect::<Vec<_>>();
    let mut ledger = Ledger::new(&programs, &[0x41, 0x42, OWNER]);
    assert_eq!(ledger.seed_funding(OWNER, AUTHORITY_FUNDING), authority_input);
    let mut issued =
        [issue(&mut ledger, &source.programs.asset, 0x41, OWNER), issue(&mut ledger, &source.programs.asset, 0x42, OWNER)];
    issued.sort_by_key(|(script, _)| hash(script));
    let assets = issued.each_ref().map(|(script, _)| script.clone());
    let split = ledger.seed_funding(OWNER, 102);
    let mut wallets =
        (0..2).flat_map(|_| assets.iter().map(|asset| wallet_asset(&source.programs.asset, asset, OWNER, 50_000))).collect::<Vec<_>>();
    wallets.push(cell(owner_lock(OWNER), None, vec![]));
    let split = ledger.build(&[issued[0].1.clone(), issued[1].1.clone(), split], wallets, 4, vec![]);
    let points = ledger.commit(&split, "migration-wallets-funded-from-same-issuance");

    let pool_key = |programs: &Programs, fee| PoolKey {
        assets: assets.clone(),
        network: NETWORK,
        deployment: programs.deployment,
        fee,
        fee_policy: None,
        spacing: 60,
    };
    let mut first = PositionedPool::open(
        &mut ledger,
        &source,
        pool_key(&source.programs, 30),
        Wallet { owner: OWNER, assets: [points[0].clone(), points[1].clone()] },
        [3976, 4216],
        105,
    );
    let second = PositionedPool::open(
        &mut ledger,
        &target,
        pool_key(&target.programs, 45),
        Wallet { owner: OWNER, assets: [points[2].clone(), points[3].clone()] },
        [4036, 4156],
        108,
    );
    first.donate(&mut ledger, &source, [61, 31], 110);
    let original = Order {
        genesis: NETWORK,
        pools: [hash(&first.pool), hash(&second.pool)],
        positions: [hash(&first.position), hash(&second.position)],
        owner: hash(&owner_lock(OWNER)),
        policy_type: hash(&anchoring_type),
        policy_dep_index: ledger.deps.len() as u64,
        withdraw: 250_000,
        deposit: 180_000,
        minimum_withdrawal: [100, 100],
        maximum_deposit: quote_principal(
            second.funding.opening.boundaries.map(|tick| price_at_tick(tick).unwrap()),
            second.balance.price,
            180_000,
            FundingChange::Add,
        )
        .unwrap(),
        maximum_fee: ledger::FEE,
        maximum_capacity_debit: FUNDING_LIMIT,
        rebalance: None,
    };
    let payload = original.permit_bytes().to_vec();
    let permit = ledger.build(
        &[authority_input],
        vec![
            cell(minimum.script(&[]), Some(anchoring_type), payload.clone()),
            cell(minimum.script(&[]), Some(lookalike_type), payload),
            cell(owner_lock(OWNER), None, vec![]),
        ],
        2,
        vec![],
    );
    let permits = ledger.commit(&permit, "migration-permit-published-with-native-type-id");
    ledger.deps.push(dependency(permits[0].clone()));
    MigrationFixture { ledger, source, target, first, second, order: original, permits, assets }
}

#[test]
fn signed_concentrated_migration_settles_two_deployed_position_policies() {
    let MigrationFixture { mut ledger, source, target, mut first, mut second, order: original, permits, assets } =
        migration_fixture(false);
    let authorization_groups = ["Inputs[3].Type", "Inputs[7].Type"];
    let funding = ledger.seed_funding(OWNER, 111);
    let original_bytes = original.encode().unwrap();
    let first_quote = quote(original, [first.snapshot(), second.snapshot()]).unwrap();
    let candidate = build(&ledger, [&source, &target], [&first, &second], original, &first_quote, &funding);
    ledger.accept_candidate(&candidate, "original-valid-migration");
    for (label, replacement) in [("missing-permit", None), ("lookalike-permit", Some(permits[1].clone()))] {
        let deps = ledger.deps[..ledger.deps.len() - 1].iter().cloned().chain(replacement.map(dependency)).collect();
        let changed = candidate.as_advanced_builder().set_cell_deps(deps).build();
        ledger.reject(&changed, &authorization_groups, label);
    }
    let mut outputs = candidate.outputs().into_iter().collect::<Vec<_>>();
    outputs[8] = outputs[8].clone().as_builder().lock(owner_lock(0x42)).build();
    ledger.reject(&candidate.as_advanced_builder().set_outputs(outputs).build(), &authorization_groups, "refund-redirected");
    let wrong_commitment = replace_output_data(&candidate, 10, |bytes| bytes[0] ^= 1);
    ledger.reject_signed(&wrong_commitment, &["Inputs[3].Lock"], "owner-signature-binds-the-plan-commitment");
    ledger.reject(&wrong_commitment, &authorization_groups, "uncommitted-order");
    let mut ordinary_destination = candidate.witnesses().into_iter().collect::<Vec<_>>();
    ordinary_destination[7] =
        target.programs.position.witness(&[Arg::U64(4), Arg::U64(4), Arg::U64(0), Arg::Bytes(vec![0; ORDER_BYTES])]);
    let mixed = candidate.as_advanced_builder().set_witnesses(ordinary_destination).build();
    ledger.reject(&mixed, &["Inputs[3].Type"], "destination-must-select-the-same-migration");
    let too_little_capacity = Order { maximum_capacity_debit: ledger::FEE, ..original };
    let overspent = build(&ledger, [&source, &target], [&first, &second], too_little_capacity, &first_quote, &funding);
    ledger.reject(&overspent, &authorization_groups, "capacity-debit-exceeds-signed-limit");
    let fee = Order { maximum_fee: ledger::FEE - 1, ..original };
    let overspent = build(&ledger, [&source, &target], [&first, &second], fee, &first_quote, &funding);
    ledger.reject(&overspent, &authorization_groups, "fee-exceeds-signed-limit");

    second.donate(&mut ledger, &target, [20, 15], 112);
    assert!(!ledger.live.contains_key(&first_quote.predecessors[1][0]));
    let rebuilt = quote(Order::decode(&original_bytes).unwrap(), [first.snapshot(), second.snapshot()]).unwrap();
    assert_eq!(rebuilt.predecessors[0], first_quote.predecessors[0]);
    assert_ne!(rebuilt.predecessors[1], first_quote.predecessors[1]);
    let tx = build(&ledger, [&source, &target], [&first, &second], original, &rebuilt, &funding);
    assert_ne!(tx.hash(), candidate.hash());
    assert_eq!(tx.outputs_data().get(10), candidate.outputs_data().get(10));
    apply(&mut ledger, &tx, rebuilt, [&mut first, &mut second], "migration-after-competing-target-update");
    assert_eq!(first.funding.account.owed, [60, 30]);

    let exit = Order { withdraw: first.funding.opening.liquidity, ..original };
    let funding = ledger.seed_funding(OWNER, 113);
    let final_quote = quote(exit, [first.snapshot(), second.snapshot()]).unwrap();
    let tx = build(&ledger, [&source, &target], [&first, &second], exit, &final_quote, &funding);
    apply(&mut ledger, &tx, final_quote, [&mut first, &mut second], "migration-full-source-liquidity-exit");
    assert_eq!(first.funding.opening.liquidity, 0);
    assert_eq!(first.funding.account.owed, [60, 30]);
    assert_ne!(first.funding.account.fraction, [0; 2]);
    assert_eq!(first.balance.root, [0; 32]);
    assert_eq!(second.funding.opening.liquidity, 1_360_000);
    for asset in &assets {
        let supply: u128 = ledger
            .live
            .iter()
            .filter(|(_, (cell, _))| cell.type_().to_opt().as_ref() == Some(asset))
            .map(|(point, _)| amount(&ledger, point))
            .sum();
        assert_eq!(supply, 100_000);
    }
    for record in ledger
        .records
        .iter()
        .filter(|case| case["case"].as_str().unwrap().starts_with("migration-") && !case["transaction_cycles"].is_null())
    {
        eprintln!(
            "{} cycles={} bytes={} witness={}",
            record["case"], record["transaction_cycles"], record["transaction_bytes"], record["witness_bytes"]
        );
    }
}

fn change_tape(tx: &TransactionView, offset: usize, edit: impl FnOnce(&mut [u8])) -> TransactionView {
    let index = tx.outputs().len() + 4;
    let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
    let entry = packed::WitnessArgs::from_slice(&witnesses[index].raw_data()).unwrap();
    let mut tape = entry.output_type().to_opt().unwrap().raw_data().to_vec();
    edit(&mut tape[offset..]);
    witnesses[index] = entry.as_builder().output_type(Some(Bytes::from(tape)).pack()).build().as_bytes().pack();
    tx.as_advanced_builder().set_witnesses(witnesses).build()
}

#[test]
fn signed_migration_rebalances_with_both_range_receipt_architectures() {
    let directions = [Direction::AToB, Direction::BToA, Direction::AToB, Direction::BToA];
    let amounts = [
        Amount::ExactInput { gross: 80, minimum_output: 60 },
        Amount::ExactInput { gross: 80, minimum_output: 60 },
        Amount::ExactOutput { output: 60, maximum_input: 90 },
        Amount::ExactOutput { output: 60, maximum_input: 90 },
    ];
    let outcomes = [false, true].map(|unified| {
        let MigrationFixture { mut ledger, source, target, mut first, mut second, order, .. } = migration_fixture(unified);
        let funding = ledger.seed_funding(OWNER, 111);
        let command = |direction, amount| Order {
            rebalance: Some(Rebalance {
                direction,
                amount,
                price_limit: price_at_tick(if direction == Direction::AToB { 4036 } else { 4156 }).unwrap(),
                step_limit: 2,
            }),
            maximum_deposit: [2_000; 2],
            ..order
        };
        let architecture = if unified { "unified" } else { "split" };
        let mut economics = Vec::new();
        for (index, (direction, amount)) in directions.into_iter().zip(amounts).enumerate() {
            let order = command(direction, amount);
            let execution = quote(order, [first.snapshot(), second.snapshot()]).unwrap();
            let tx = build(&ledger, [&source, &target], [&first, &second], order, &execution, &funding);
            let cycles = ledger.accept_candidate(&tx, &format!("migration-{architecture}-order-{index}"));
            eprintln!("migration-{architecture}-order-{index} cycles={cycles} bytes={}", tx.data().as_slice().len());
            economics.push((execution.rebalance.as_ref().unwrap().amounts, execution.deposit.principal, execution.refund));
            if index != 0 {
                continue;
            }
            let policy_groups = ["Inputs[3].Type", "Inputs[7].Type"];
            // Both floors admit this payout. The Position must still enforce
            // the exact floor covered by the signed command.
            let changed = change_tape(&tx, 8, |bytes| bytes[0] ^= 1);
            ledger.reject(&changed, &policy_groups, "migration-tape-must-match-signed-order");
            let changed = change_tape(&tx, 32, |bytes| bytes[0] ^= 1);
            ledger.reject(&changed, &["Outputs[8].Type"], "migration-tape-cannot-invent-proceeds");
            let changed = change_tape(&tx, 104, |bytes| bytes[0] ^= 1);
            ledger.reject(&changed, &["Outputs[8].Type", "Outputs[9].Type"], "migration-tape-must-bind-post-swap-state");
            let changed = change_tape(&tx, 184 + 176, |bytes| bytes[0] ^= 1);
            ledger.reject(&changed, &["Outputs[8].Type", "Outputs[9].Type"], "migration-tape-must-prove-target-deposit");
            let refund_index = tx.outputs().len() - 3;
            let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
            outputs[refund_index] = outputs[refund_index].clone().as_builder().lock(owner_lock(0x42)).build();
            ledger.reject(
                &tx.as_advanced_builder().set_outputs(outputs).build(),
                &["Outputs[8].Type"],
                "migration-rejects-refund-redirection",
            );
            let bound = Order { maximum_deposit: [0, 0], ..order };
            let invalid = build(&ledger, [&source, &target], [&first, &second], bound, &execution, &funding);
            ledger.reject(&invalid, &policy_groups, "migration-deposit-must-obey-signed-maximum");
            if !unified {
                let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
                outputs[9] = outputs[9].clone().as_builder().type_(None::<packed::Script>.pack()).build();
                ledger.reject(
                    &tx.as_advanced_builder().set_outputs(outputs).build(),
                    &["Outputs[8].Type"],
                    "migration-split-requires-exact-funding-receipt",
                );
            }
        }
        let order = command(directions[0], amounts[0]);
        let execution = quote(order, [first.snapshot(), second.snapshot()]).unwrap();
        let tx = build(&ledger, [&source, &target], [&first, &second], order, &execution, &funding);
        apply(&mut ledger, &tx, execution, [&mut first, &mut second], "migration-rebalance-partial-settlement");
        let exit = Order { withdraw: first.funding.opening.liquidity, ..command(directions[3], amounts[3]) };
        let funding = ledger.seed_funding(OWNER, 112);
        let execution = quote(exit, [first.snapshot(), second.snapshot()]).unwrap();
        let tx = build(&ledger, [&source, &target], [&first, &second], exit, &execution, &funding);
        apply(&mut ledger, &tx, execution, [&mut first, &mut second], "migration-rebalance-full-exit");
        assert_eq!(first.funding.opening.liquidity, 0);
        assert_eq!(first.funding.account.owed, [60, 30]);
        assert_ne!(first.funding.account.fraction, [0, 0]);
        assert_eq!(first.balance.root, [0; 32]);
        for asset in &first.key.assets {
            let supply: u128 = ledger
                .live
                .iter()
                .filter(|(_, (cell, _))| cell.type_().to_opt().as_ref() == Some(asset))
                .map(|(point, _)| amount(&ledger, point))
                .sum();
            assert_eq!(supply, 100_000);
        }
        (economics, first.funding.account, second.funding.account, second.balance.principal, second.balance.position_fees)
    });
    assert_eq!(outcomes[0], outcomes[1]);
}
