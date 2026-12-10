use super::*;
use concentrated_settlement::{prepare_swap, receipt_fields, receipt_script, swap_witnesses, SwapExecution, SwapWitnessError, STEPS};
use concentrated_swaps::{quote_swap, Amount, Direction, Request, Snapshot};
use swap_settlement::witness_leg;

struct Trade {
    previous: [packed::OutPoint; 3],
    key: PoolKey,
    script: packed::Script,
    request: Request,
    execution: SwapExecution,
    expected: [u128; 2],
}

impl Trade {
    fn prepare(fixture: &PoolFixture<'_>, request: Request, crossing: u64) -> Self {
        let previous = fixture.balances;
        let pool = hash(&fixture.script);
        let snapshot = Snapshot {
            price: previous.price,
            liquidity: previous.liquidity,
            principal: previous.principal,
            fee_inventory: previous.position_fees,
            growth: previous.growth,
        };
        let oracle = quote_swap(snapshot, fixture.index().swap_ticks(), request).unwrap();
        let execution = prepare_swap(pool, previous, fixture.index(), request).unwrap();
        assert_eq!(execution.crossings, [crossing]);
        assert_eq!(execution.protocol_fee, 0);
        assert_eq!(execution.successor.principal, oracle.state.principal);
        assert_eq!(execution.successor.position_fees, oracle.state.fee_inventory);
        assert_eq!(execution.successor.growth, oracle.state.growth);
        assert_eq!(execution.successor.price, oracle.state.price);
        assert_eq!(execution.successor.liquidity, oracle.state.liquidity);
        let expected = [u128::from(oracle.gross_input), u128::from(oracle.output)];
        assert_eq!([u128::from(execution.input), u128::from(execution.output)], expected);
        Self {
            previous: fixture.cells.clone(),
            key: fixture.key.clone(),
            script: fixture.script.clone(),
            request,
            execution,
            expected,
        }
    }

    fn inputs_and_outputs(&self, fixture: &PoolFixture<'_>) -> (Vec<packed::OutPoint>, Vec<Cell>) {
        let programs = fixture.programs;
        let pool = hash(&self.script);
        let owner = owner_lock(ALICE);
        let spent_asset = usize::from(self.request.direction == Direction::BToA);
        let funding = fixture.wallets[0].assets[spent_asset].clone();
        let refund = amount(&fixture.ledger, &funding).checked_sub(u128::from(self.execution.input)).unwrap();
        let receipt = receipt_script(pool, &self.previous[0], programs.swap.script(&[]).code_hash());
        let data = programs.swap.data("SwapReceipt", &receipt_fields(pool, hash(&owner), self.request));
        let mut outputs = self.execution.successor.cells(programs, &self.key, &self.script);
        outputs.push(cell(owner, Some(receipt), data));
        outputs.push(wallet_asset(&programs.asset, &self.key.assets[1 - spent_asset], ALICE, u128::from(self.execution.output)));
        outputs.push(wallet_asset(&programs.asset, &self.key.assets[spent_asset], ALICE, refund));
        let mut inputs = self.previous.to_vec();
        inputs.push(funding);
        (inputs, outputs)
    }
}

#[test]
fn signed_batch_settles_prefunded_concentrated_swaps_over_two_pools() {
    let programs = Programs::compile();
    let mut fixture = PoolFixture::create(&programs);
    let empty = fixture.balances;
    fixture.mint(0, [4036, 4156], 50_000, "batch-first-pool-lower-position");
    fixture.mint(0, [4156, 4336], 50_000, "batch-first-pool-upper-position");
    let first = Trade::prepare(
        &fixture,
        Request {
            direction: Direction::BToA,
            amount: Amount::ExactInput { gross: 20_000, minimum_output: 1 },
            price_limit: price_at_tick(4250).unwrap(),
            fee_bps: fixture.key.fee,
            step_limit: STEPS,
        },
        4156,
    );

    let key = PoolKey { fee: 90, ..fixture.key.clone() };
    let payment = fixture.fee_input(ALICE);
    let (created, script) = genesis(&programs, &fixture.ledger, &key, &fixture.wallets[0], &payment, 0, None);
    let points = fixture.ledger.commit(&created, "batch-second-pool-with-a-separate-origin");
    fixture.key = key;
    fixture.cells = positions_at(&points, 0);
    fixture.script = script;
    fixture.balances = empty;
    fixture.ticks.clear();
    fixture.wallets[0].assets = positions_at(&points, 3);
    fixture.mint(0, [3976, 4096], 50_000, "batch-second-pool-lower-position");
    fixture.mint(0, [4096, 4216], 50_000, "batch-second-pool-upper-position");
    let second = Trade::prepare(
        &fixture,
        Request {
            direction: Direction::AToB,
            amount: Amount::ExactOutput { output: 100, maximum_input: 150 },
            price_limit: price_at_tick(4020).unwrap(),
            fee_bps: fixture.key.fee,
            step_limit: STEPS,
        },
        4096,
    );
    assert_ne!(first.script, second.script);
    let opening = fixture.wallets[0].assets.each_ref().map(|point| amount(&fixture.ledger, point));
    let closing = [opening[0] + first.expected[1] - second.expected[0], opening[1] + second.expected[1] - first.expected[0]];

    let (mut inputs, mut outputs) = first.inputs_and_outputs(&fixture);
    let [next_input, next_output] = [inputs.len(), outputs.len()];
    let (other_inputs, other_outputs) = second.inputs_and_outputs(&fixture);
    inputs.extend(other_inputs);
    outputs.extend(other_outputs);
    inputs.push(fixture.fee_input(ALICE));
    let change = outputs.len();
    outputs.push(cell(owner_lock(ALICE), None, vec![]));
    let encode = |first_proof: &[u8], second_proof: &[u8]| -> Vec<packed::Bytes> {
        swap_witnesses(
            [witness_leg(&programs, first_proof, 0, 0), witness_leg(&programs, second_proof, next_input, next_output)],
            inputs.len(),
            outputs.len(),
        )
        .unwrap()
        .into_iter()
        .map(|witness| witness.as_bytes().pack())
        .collect()
    };
    assert!(matches!(
        swap_witnesses(
            [witness_leg(&programs, &first.execution.proof, 0, 0), witness_leg(&programs, &second.execution.proof, 3, next_output)],
            inputs.len(),
            outputs.len(),
        ),
        Err(SwapWitnessError::ReusedSlot(3))
    ));
    let tx = fixture.ledger.build(&inputs, outputs.clone(), change, encode(&first.execution.proof, &second.execution.proof));
    let wrong_tapes = fixture.ledger.build(&inputs, outputs.clone(), change, encode(&second.execution.proof, &first.execution.proof));
    fixture.ledger.reject(&wrong_tapes, &["Outputs[3].Type", "Outputs[9].Type"], "batch-binds-each-tape-to-its-pool");

    let mut wrong = tx.outputs().into_iter().collect::<Vec<_>>();
    wrong[next_output + 4] = wrong[next_output + 4].clone().as_builder().lock(owner_lock(BOB)).build();
    let redirected = tx.as_advanced_builder().set_outputs(wrong).build();
    fixture.ledger.reject(&redirected, &["Outputs[9].Type"], "batch-keeps-the-second-payment-with-its-signer");

    let mut wrong = tx.outputs().into_iter().collect::<Vec<_>>();
    wrong[next_output + 3] = wrong[next_output + 3].clone().as_builder().type_(None::<packed::Script>.pack()).build();
    let omitted = tx.as_advanced_builder().set_outputs(wrong).build();
    fixture.ledger.reject(&omitted, &["Inputs[4].Type"], "batch-cannot-omit-the-second-receipt");

    let cycles = fixture.ledger.context.verify_tx(&tx, 10_000_000).unwrap();
    let bytes = tx.data().as_slice().len();
    let witnesses = tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
    assert!(bytes <= 12_288 && witnesses <= 6144);
    println!("concentrated two-pool batch: {cycles} cycles, {bytes} transaction bytes, {witnesses} witness bytes");
    let committed = fixture.ledger.commit(&tx, "signed-concentrated-two-pool-batch");
    for (start, trade) in [(0, &first), (next_output, &second)] {
        for asset in 0..2 {
            let balances = trade.execution.successor;
            assert_eq!(
                amount(&fixture.ledger, &committed[start + asset + 1]),
                balances.principal[asset] + balances.position_fees[asset]
            );
        }
        assert_eq!(
            tx.outputs_data().get(start).unwrap().raw_data(),
            trade.execution.successor.cells(&programs, &trade.key, &trade.script)[0].1
        );
    }
    assert_eq!(
        [
            amount(&fixture.ledger, &committed[4]) + amount(&fixture.ledger, &committed[next_output + 5]),
            amount(&fixture.ledger, &committed[5]) + amount(&fixture.ledger, &committed[next_output + 4]),
        ],
        closing
    );
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/concentrated-swap-batch");
    fixture.ledger.archive(&directory, &programs.all());
}

#[test]
fn claim_funding_charges_realised_exact_output_debits_and_rejects_reused_cells() {
    use concentrated_settlement::{claim_funded_receipt_fields, prepare_claim_funded_batch, ClaimFundedOrder};

    let order = |id: u8, direction| {
        let pool = [id; 32];
        let tick = 4096;
        let liquidity = 50_000;
        let range = TickRange::new(4036, 4156, 60).unwrap();
        let update = TickIndex::reconstruct(pool, [0; 32], [])
            .unwrap()
            .range_liquidity_update(RangeLiquidityChange {
                range,
                current: tick,
                amount: liquidity,
                funding: FundingChange::Add,
                active_before: 0,
                growth: [0; 2],
            })
            .unwrap();
        let index = TickIndex::reconstruct(pool, update.next_root, [(4036, update.lower.after), (4156, update.upper.after)]).unwrap();
        let before = PoolBalances {
            price: price_at_tick(tick).unwrap(),
            tick,
            liquidity,
            root: update.next_root,
            principal: [149, 150],
            position_fees: [0; 2],
            protocol_fees: [0; 2],
            growth: [0; 2],
            surplus: [0; 2],
            revision: 1,
        };
        let assets = [[10; 32], [11; 32]];
        let sold = usize::from(direction == Direction::BToA);
        ClaimFundedOrder {
            inputs: std::array::from_fn(|i| packed::OutPoint::new([id; 32].pack(), i as u32)),
            pool,
            assets,
            collateral: assets[sold],
            claim_balance: 20,
            vault_supply: 23,
            before,
            index,
            request: Request {
                direction,
                amount: Amount::ExactOutput { output: 4, maximum_input: 100 },
                price_limit: price_at_tick(if sold == 0 { 4066 } else { 4126 }).unwrap(),
                fee_bps: 30,
                step_limit: STEPS,
            },
        }
    };
    let [a, b] = [order(1, Direction::AToB), order(2, Direction::BToA)];
    assert_eq!(claim_funded_receipt_fields(a.pool, [0; 32], a.request)[2].1, 34u64.to_le_bytes());
    assert_eq!(claim_funded_receipt_fields(b.pool, [1; 32], b.request)[2].1, 35u64.to_le_bytes());
    for plan in prepare_claim_funded_batch([a, b]).unwrap() {
        let debit = u128::from(plan.swap.input);
        assert!((1..20).contains(&debit));
        assert_eq!(plan.swap.output, 4);
        assert_eq!((plan.remaining_claim, plan.remaining_backing), (20 - debit, 23 - debit));
    }

    let [a, mut b] = [order(1, Direction::AToB), order(2, Direction::BToA)];
    b.inputs[2] = a.inputs[2].clone();
    assert!(prepare_claim_funded_batch([a, b]).is_none());
    let [a, mut b] = [order(1, Direction::AToB), order(2, Direction::BToA)];
    b.claim_balance = 1;
    assert!(prepare_claim_funded_batch([a, b]).is_none());
}
