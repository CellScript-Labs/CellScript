use super::*;
use camino::Utf8Path;
use cellscript::{
    package::frozen_interface::{compile_ordinary_module, EntrySelection, FrozenCompiledModule},
    CompileOptions,
};
use concentrated_position_migration::{quote, Order, Quote, Snapshot, ORDER_BYTES};
use concentrated_range_settlement::{prepare_funding, PositionFunding};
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
    fn new(entry: &'static str, permit: &packed::Script, minimum: &Program) -> Self {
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
        let programs = Programs::compile_snapshot(source, false, Some(entry));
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

fn refund(asset: &Program, ty: &packed::Script, quantity: u128) -> Cell {
    let (output, data) = if quantity == 0 { cell(owner_lock(OWNER), None, vec![]) } else { wallet_asset(asset, ty, OWNER, quantity) };
    let exact = output.occupied_capacity(Capacity::bytes(data.len()).unwrap()).unwrap().as_u64();
    (output.as_builder().capacity(exact).build(), data)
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
        witnesses.extend(deployment.witnesses((index * 4) as u64, &proof, Some(&encoded)));
    }
    for (index, value) in execution.refund.into_iter().enumerate() {
        outputs.push(refund(&deployments[0].programs.asset, &pools[0].key.assets[index], value));
    }
    outputs.push(cell(owner_lock(OWNER), None, ckb_blake2b256(&encoded).to_vec()));
    let inputs = pools.into_iter().flat_map(|pool| pool.cells.iter()).chain([fee]).cloned().collect::<Vec<_>>();
    ledger.build(&inputs, outputs, 10, witnesses)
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

#[test]
fn signed_concentrated_migration_settles_two_deployed_position_policies() {
    let minimum_source = Programs::source_snapshot();
    let minimum = Program::compile(&minimum_source.path().join("finance/minimum"), "migration-minimum", false);
    let authority_input = packed::OutPoint::new(owner_lock(OWNER).calc_script_hash(), AUTHORITY_FUNDING);
    let anchoring_type = permit_type(authority_input.clone(), 0);
    let lookalike_type = permit_type(authority_input.clone(), 1);
    let source = Deployment::new("export", &anchoring_type, &minimum);
    let target = Deployment::new("import", &anchoring_type, &minimum);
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
    let mut second = PositionedPool::open(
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
