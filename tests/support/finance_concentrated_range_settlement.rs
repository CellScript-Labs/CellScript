use super::*;
use concentrated_range_settlement::{
    funding_receipt_fields, prepare_range_swap, range_receipt_fields, PositionFunding, RangeSwapExecution, RangeSwapPlan,
};
use concentrated_settlement::{receipt_script, swap_witnesses, RangeSwapWitness, SwapWitness};
use concentrated_swaps::{quote_swap, Amount, Direction, Request, Snapshot};

#[test]
fn one_position_reinvests_swap_outputs_and_reuses_withdrawn_principal_in_order() {
    let programs = Programs::compile();
    for withdraw in [false, true] {
        execute(&programs, withdraw, Some(""));
    }
}

#[test]
#[ignore = "compiles and independently checks two complete settlement deployments"]
fn compare_unified_and_split_range_receipts() {
    let split = Programs::compile();
    let unified = Programs::compile_with_receipts(true, |_| {});
    for (name, programs) in [("split", &split), ("unified", &unified)] {
        for receipt in std::iter::once(&programs.swap).chain(&programs.funding) {
            println!("{name}: receipt ELF {} bytes, lowering {} bytes", receipt.code().len(), receipt.module.bundle()[2].len());
        }
    }
    for withdraw in [false, true] {
        println!("split receipt Types");
        let split_effects = execute(&split, withdraw, Some("range-receipts/split"));
        println!("unified receipt Type");
        let unified_effects = execute(&unified, withdraw, Some("range-receipts/unified"));
        assert_eq!(split_effects, unified_effects, "same balances, ticks and position after rebinding deployment identities");
    }
}

#[test]
#[ignore = "builds two complete otherwise identical deployments for matched measurements"]
fn compare_position_deployment_hash_implementations() {
    let span = Programs::compile();
    let pair = Programs::compile_with_position_source(|path| {
        let source = fs::read_to_string(path).unwrap();
        let span = "return ckb::cell_data_blake2b_span(receipt, 72, 64) == deployment;";
        assert_eq!(source.matches(span).count(), 1, "the comparison must replace precisely the receipt digest");
        let pair = "let funding_code = Hash::from_bytes(ckb::cell_data_bytes32(receipt, 72));\n    \
                    return hash_pair(funding_code, expected_code) == deployment;";
        fs::write(path, source.replacen(span, pair, 1)).unwrap();
    });
    for (name, programs) in [("cell-data span", &span), ("ordered Hash pair", &pair)] {
        let elf = programs.position.code().len();
        println!(
            "{name}: Position ELF {elf} bytes, lowering {} bytes, size limit {MAX_POSITION_ELF} bytes, fits: {}",
            programs.position.module.bundle()[2].len(),
            elf <= MAX_POSITION_ELF
        );
    }
    for withdraw in [false, true] {
        println!("cell-data span");
        let span = execute(&span, withdraw, None);
        println!("ordered Hash pair");
        let pair = execute(&pair, withdraw, None);
        assert_eq!(span, pair, "same balances, payout and position after rebinding deployment identities");
    }
}

#[derive(Debug, Eq, PartialEq)]
struct SettlementEffects {
    swap_amounts: [u64; 2],
    wallet: [u128; 2],
    pool: PoolBalances,
    ticks: Vec<(u64, concentrated_tick_index::Tick)>,
    position_liquidity: u64,
    accrued_fees: FeeAccount,
}

fn execute(programs: &Programs, withdraw: bool, archive: Option<&str>) -> SettlementEffects {
    let mut fixture = PoolFixture::create(programs);
    let owned = fixture.mint(0, [4036, 4156], 4096, "range-swap-owned-position");
    fixture.mint(1, [4036, 4216], 8192, "range-swap-supporting-liquidity");
    fixture.donate([96, 48], "range-swap-accrued-fees");
    let prior = fixture.balances;
    let pool = hash(&fixture.script);
    let position = PositionFunding { opening: owned.opening, account: owned.account };
    let a = fixture.fee_input(ALICE);
    let b = if withdraw { fixture.fee_input(ALICE) } else { fixture.wallets[0].assets[1].clone() };
    let plan = |opening_wallet, withdraw, deposit| RangeSwapPlan {
        position,
        owner: position.opening.owner,
        opening_wallet,
        withdraw,
        swap: Request {
            direction: Direction::BToA,
            amount: Amount::ExactOutput { output: 6, maximum_input: 14 },
            price_limit: price_at_tick(4130).unwrap(),
            fee_bps: fixture.key.fee,
            step_limit: 8,
        },
        deposit,
    };
    let prepare = |plan| prepare_range_swap(pool, fixture.key.spacing, prior, fixture.index(), plan);

    let opening = [0, if withdraw { 0 } else { amount(&fixture.ledger, &b) }];
    let removed = if withdraw { position.opening.liquidity } else { 0 };
    let selected = plan(opening, removed, 512);
    let execution = prepare(selected).unwrap();
    {
        let added = 512;
        let withdrawn = execution.withdrawal.as_ref().map_or([0; 2], |step| step.principal);
        let starting = execution.withdrawal.as_ref().map_or(prior, |step| step.balances);
        let [lower, upper] = position.opening.boundaries.map(|tick| price_at_tick(tick).unwrap());
        if let Some(step) = &execution.withdrawal {
            let expected_withdrawal = [
                u128::from(removed) * (1 << 32) * (upper - prior.price) / (upper * prior.price),
                u128::from(removed) * (prior.price - lower) / (1 << 32),
            ];
            assert_eq!(withdrawn, expected_withdrawal);
            assert_eq!(step.balances.liquidity, 8192);
            assert_ne!(step.balances.root, prior.root);
            assert_eq!(step.position.opening.liquidity, 0);
            assert_eq!(step.position.account.owed, [32, 16]);
            assert_eq!(step.position.account.fraction, [0, 0]);
        }
        let index = if let Some(step) = &execution.withdrawal {
            fixture.index().apply_range_update(&step.update).unwrap()
        } else {
            fixture.index()
        };
        let reference = quote_swap(
            Snapshot {
                price: starting.price,
                liquidity: starting.liquidity,
                principal: starting.principal,
                fee_inventory: starting.position_fees,
                growth: starting.growth,
            },
            index.swap_ticks(),
            selected.swap,
        )
        .unwrap();
        assert_eq!(execution.swap_amounts, [reference.gross_input, reference.output]);
        assert!(!execution.swap_tape.is_empty());
        assert_eq!(execution.swapped.principal, reference.state.principal);
        assert_eq!(execution.swapped.growth, reference.state.growth);
        assert_eq!(execution.swapped.position_fees, reference.state.fee_inventory);

        let midpoint = reference.state.price;
        let funded = execution.deposit.principal;
        assert_eq!(
            funded,
            [
                (u128::from(added) * (1 << 32) * (upper - midpoint)).div_ceil(upper * midpoint),
                (u128::from(added) * (midpoint - lower)).div_ceil(1 << 32),
            ]
        );
        assert!(funded[0] > opening[0]);
        if removed > 0 {
            assert!(withdrawn[1] >= u128::from(reference.gross_input));
            assert_eq!(execution.deposit.position.account.owed, [32, 16]);
            assert_eq!(execution.deposit.position.account.checkpoint, execution.swapped.growth);
        }
        let received = [u128::from(reference.output), 0];
        let spent = [0, u128::from(reference.gross_input)];
        assert_eq!(execution.closing_wallet, std::array::from_fn(|i| opening[i] + withdrawn[i] + received[i] - spent[i] - funded[i]));
        assert_eq!(execution.deposit.balances.principal, std::array::from_fn(|i| reference.state.principal[i] + funded[i]));
        assert_eq!(execution.deposit.balances.revision, prior.revision + 1);
        assert_eq!(execution.deposit.position.opening.liquidity, position.opening.liquidity - removed + added);
        assert!(execution.index.matches(pool, execution.deposit.balances.root));
    }

    assert!(prepare(plan([0, 0], 0, 512)).is_none(), "a later deposit cannot fund the earlier swap");
    assert!(prepare(plan([0, 0], 4097, 512)).is_none(), "withdrawal is limited by the owned position");
    assert!(prepare(plan([0, 100], 0, 10_000)).is_none(), "a deposit cannot exceed the wallet after its swap");
    assert!(prepare(RangeSwapPlan { owner: hash(&owner_lock(BOB)), ..plan([0, 100], 0, 512) }).is_none());
    let foreign_pool = RangeSwapPlan {
        position: PositionFunding { opening: PositionOpening { pool: [1; 32], ..position.opening }, ..position },
        ..plan([0, 100], 0, 512)
    };
    assert!(prepare(foreign_pool).is_none());

    verify_transaction(&mut fixture, &owned, [a, b], selected, &execution, archive);
    SettlementEffects {
        swap_amounts: execution.swap_amounts,
        wallet: execution.closing_wallet,
        // The tree binds each deployment's pool identity. The replay checks
        // that root, and the comparison uses the identical initialized leaves.
        pool: PoolBalances { root: [0; 32], ..execution.deposit.balances },
        ticks: execution.index.initialized().collect(),
        position_liquidity: execution.deposit.position.opening.liquidity,
        accrued_fees: execution.deposit.position.account,
    }
}

pub(super) struct RangeCandidate {
    pub inputs: Vec<packed::OutPoint>,
    pub outputs: Vec<Cell>,
    pub wallet_output: usize,
}

pub(super) fn range_candidate(
    fixture: &mut PoolFixture<'_>,
    owned: &Position,
    funding: [packed::OutPoint; 2],
    plan: RangeSwapPlan,
    execution: &RangeSwapExecution,
) -> RangeCandidate {
    let programs = fixture.programs;
    let key = fixture.wallets[owned.wallet].owner;
    let owner = owner_lock(key);
    let successor = &execution.deposit;
    let mut outputs = successor.balances.cells(programs, &fixture.key, &fixture.script);
    outputs.push(cell(
        owner.clone(),
        Some(owned.script.clone()),
        programs.position.data("PositionState", &successor.position.opening.fields_with_fees(successor.position.account)),
    ));
    let pool = owned.opening.pool;
    let receipt = receipt_script(pool, &fixture.cells[0], programs.swap.script(&[]).code_hash());
    outputs.push(cell(
        owner.clone(),
        Some(receipt),
        programs.swap.data(
            "RangeSwapReceipt",
            &range_receipt_fields(pool, hash(&owner), plan.swap, programs.settlement.funding, ckb_blake2b256(programs.swap.code())),
        ),
    ));
    if let Some(funding) = &programs.funding {
        outputs.push(cell(
            owner.clone(),
            Some(receipt_script(pool, &fixture.cells[0], funding.script(&[]).code_hash())),
            funding.data("RangeFundingReceipt", &funding_receipt_fields(pool, hash(&owner), programs.settlement.base)),
        ));
    }
    let wallet_output = outputs.len();
    for (asset, quantity) in execution.closing_wallet.into_iter().enumerate() {
        outputs.push(if quantity == 0 {
            cell(owner.clone(), None, vec![])
        } else {
            wallet_asset(&programs.asset, &fixture.key.assets[asset], key, quantity)
        });
    }
    outputs.push(cell(owner.clone(), None, vec![]));
    let fee = fixture.fee_input(key);
    let inputs = fixture.cells.iter().chain([&owned.point]).chain(&funding).chain([&fee]).cloned().collect::<Vec<_>>();
    RangeCandidate { inputs, outputs, wallet_output }
}

pub(super) fn range_witnesses(programs: &Programs, proof: &[u8], inputs: usize, outputs: usize) -> Vec<packed::Bytes> {
    let entry = |program: &Program| packed::WitnessArgs::from_slice(&program.witness(&[Arg::U64(0), Arg::U64(0)]).raw_data()).unwrap();
    let leg = SwapWitness {
        state_input: 0,
        state_output: 0,
        pool_entry: entry(&programs.pool),
        receipt_entry: entry(&programs.swap),
        range_entries: Some(RangeSwapWitness { position: entry(&programs.position), funding: programs.funding.as_ref().map(entry) }),
        proof,
    };
    swap_witnesses([leg], inputs, outputs).unwrap().into_iter().map(|witness| witness.as_bytes().pack()).collect()
}

fn verify_transaction(
    fixture: &mut PoolFixture<'_>,
    owned: &Position,
    funding: [packed::OutPoint; 2],
    plan: RangeSwapPlan,
    execution: &RangeSwapExecution,
    archive: Option<&str>,
) {
    let programs = fixture.programs;
    let owner = owner_lock(ALICE);
    let RangeCandidate { inputs, outputs, wallet_output } = range_candidate(fixture, owned, funding, plan, execution);
    let change_output = outputs.len() - 1;
    let witness = |proof: &[u8]| range_witnesses(programs, proof, inputs.len(), outputs.len());
    let proof = execution.tape(plan);
    assert_eq!(proof.len(), 184 + 1364 * (1 + usize::from(plan.withdraw > 0)) + execution.swap_tape.len());
    let tx = fixture.ledger.build(&inputs, outputs.clone(), change_output, witness(&proof));
    let label = if plan.withdraw == 0 { "range-swap-adds-liquidity-with-proceeds" } else { "range-swap-withdraws-swaps-and-reopens" };
    let cycles = fixture.ledger.context.verify_tx(&tx, 10_000_000).unwrap_or_else(|error| panic!("{label}: {error:?}"));
    let bytes = tx.data().as_slice().len();
    let witness_size = tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
    assert!(bytes <= 12_288 && witness_size <= 8_192);
    println!(
        "{label}: {cycles} cycles, {bytes} transaction bytes, {witness_size} witness bytes; swap {:?}, closing {:?}",
        execution.swap_amounts, execution.closing_wallet
    );

    for (offset, group, label) in [
        (
            184 + 176,
            if programs.funding.is_some() { "Outputs[5].Type" } else { "Outputs[4].Type" },
            "range-swap-authenticates-the-funding-opening",
        ),
        (88, "Outputs[4].Type", "range-swap-binds-the-intermediate-price"),
        (32, "Outputs[4].Type", "range-swap-binds-real-wallet-funding"),
    ] {
        let mut changed = proof.clone();
        changed[offset] ^= 1;
        let altered = fixture.ledger.build(&inputs, outputs.clone(), change_output, witness(&changed));
        fixture.ledger.reject(&altered, &[group], label);
    }
    let mut wrong_deployment = outputs.clone();
    let mut receipt = wrong_deployment[4].1.to_vec();
    receipt[72] ^= 1;
    wrong_deployment[4].1 = receipt.into();
    let wrong_deployment = fixture.ledger.build(&inputs, wrong_deployment, change_output, witness(&proof));
    fixture.ledger.reject(
        &wrong_deployment,
        &["Inputs[3].Type", "Outputs[4].Type", "Outputs[5].Type"],
        "range-swap-binds-receipt-deployment",
    );
    let mut missing = outputs.clone();
    missing[4] = cell(owner.clone(), None, vec![]);
    let omitted = fixture.ledger.build(&inputs, missing, change_output, witness(&proof));
    fixture.ledger.reject(&omitted, &["Inputs[0].Type", "Inputs[3].Type", "Outputs[5].Type"], "range-swap-requires-the-receipt-group");

    let mut redirected = outputs.clone();
    redirected[wallet_output].0 = redirected[wallet_output].0.clone().as_builder().lock(owner_lock(BOB)).build();
    let redirected = fixture.ledger.build(&inputs, redirected, change_output, witness(&proof));
    fixture.ledger.reject(&redirected, &["Outputs[4].Type"], "range-swap-cannot-redirect-wallet-output");

    let mut unrelated = outputs.clone();
    unrelated[4].0 = unrelated[4].0.clone().as_builder().type_(Some(programs.swap.script(&[0; 32])).pack()).build();
    let counterfeit = fixture.ledger.build(&inputs, unrelated, change_output, witness(&proof));
    fixture.ledger.reject(&counterfeit, &["Outputs[4].Type", "Outputs[5].Type"], "range-swap-binds-the-receipt-predecessor");

    if let Some(funding) = &programs.funding {
        let mut missing_funding = outputs.clone();
        missing_funding[5] = cell(owner.clone(), None, vec![]);
        let omitted = fixture.ledger.build(&inputs, missing_funding, change_output, witness(&proof));
        fixture.ledger.reject(&omitted, &["Outputs[4].Type"], "range-swap-requires-the-funding-group");

        let mut unrelated_funding = outputs.clone();
        let wrong_origin = funding.script(&[0; 32]);
        unrelated_funding[5].0 = unrelated_funding[5].0.clone().as_builder().type_(Some(wrong_origin).pack()).build();
        let counterfeit = fixture.ledger.build(&inputs, unrelated_funding, change_output, witness(&proof));
        fixture.ledger.reject(
            &counterfeit,
            &["Outputs[4].Type", "Outputs[5].Type"],
            "range-swap-funding-group-must-bind-the-same-predecessor",
        );
    }

    let points = fixture.ledger.commit(&tx, label);
    for (asset, quantity) in execution.closing_wallet.into_iter().enumerate() {
        if quantity > 0 {
            assert_eq!(amount(&fixture.ledger, &points[wallet_output + asset]), quantity);
        }
    }
    verify_replay(fixture, &points[0], execution.deposit.balances, &execution.index);
    if let Some(prefix) = archive {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence").join(prefix).join(label);
        fixture.ledger.archive(&directory, &programs.all());
    }
}

pub(super) fn verify_replay(fixture: &PoolFixture<'_>, final_point: &packed::OutPoint, balances: PoolBalances, index: &TickIndex) {
    use cell_index::BlockRef;
    use cellscript::fixed_cell_builder::fixed_cell_contracts;
    use ckb_testtool::ckb_types::core::{BlockBuilder, EpochNumberWithFraction, HeaderBuilder};
    use concentrated_tick_history::{FundingReceiptContract, RangeReceiptContracts, TickContracts, TickSnapshot};
    use pool_history::{PoolHistoryError, PoolSource, TimedBlock};

    let transactions = fixture
        .ledger
        .records
        .iter()
        .skip_while(|record| record["case"] != "multi-position-genesis")
        .filter(|record| record["outcome"] == "accepted")
        .map(|record| {
            let bytes = hex::decode(record["transaction"].as_str().unwrap()).unwrap();
            packed::Transaction::from_slice(&bytes).unwrap().into_view()
        })
        .collect::<Vec<_>>();
    let mut parent = packed::Byte32::default();
    let mut blocks = Vec::new();
    for (height, tx) in transactions.iter().enumerate() {
        let header = HeaderBuilder::default()
            .parent_hash(parent)
            .number(height as u64)
            .epoch(EpochNumberWithFraction::new(height as u64 / 10, height as u64 % 10, 10))
            .build();
        let block = BlockBuilder::default().header(header).transaction(tx.clone()).build();
        parent = block.hash();
        blocks.push(TimedBlock { block, median_millis: (height as u64 + 1) * 10 });
    }
    let reference = |block: &TimedBlock| BlockRef { hash: block.block.hash().unpack(), height: block.block.number() };
    let source = PoolSource {
        network: fixture.key.network,
        pool_type: fixture.script.clone(),
        state_lock: transactions[0].outputs().get(0).unwrap().lock(),
        creation: packed::OutPoint::new(transactions[0].hash(), 0),
        creation_block: reference(&blocks[0]),
    };
    let programs = fixture.programs;
    let layout = |program: &Program, name| fixed_cell_contracts(&program.metadata).unwrap().remove(name).unwrap();
    let funding_layout = programs.funding.as_ref().map(|program| layout(program, "RangeFundingReceipt"));
    let contracts = TickContracts {
        pool: &layout(&programs.pool, "PoolState"),
        position: &layout(&programs.position, "PositionState"),
        receipt: &layout(&programs.swap, "SwapReceipt"),
        reserve_code: programs.reserve.script(&[]).code_hash(),
        position_code: programs.position.script(&[]).code_hash(),
        receipt_code: programs.swap.script(&[]).code_hash(),
        fee_claim_code: None,
        range_claim_code: None,
        extension_code: None,
        range_receipts: Some(RangeReceiptContracts {
            swap: Some(&layout(&programs.swap, "RangeSwapReceipt")),
            funding: programs
                .funding
                .as_ref()
                .zip(funding_layout.as_ref())
                .map(|(program, layout)| FundingReceiptContract { layout, code: program.script(&[]).code_hash() }),
        }),
    };
    let tip = reference(blocks.last().unwrap());
    let replayed = TickSnapshot::replay(&source, &fixture.key, &contracts, tip, |height| {
        blocks.get(height as usize).cloned().ok_or(PoolHistoryError::BlockRange)
    })
    .unwrap();
    assert_eq!(&replayed.state, final_point);
    assert_eq!(replayed.balances, balances);
    assert!(replayed.index.initialized().eq(index.initialized()));
}
