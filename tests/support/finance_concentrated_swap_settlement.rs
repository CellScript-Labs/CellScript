use super::*;
use concentrated_settlement::{prepare_swap, receipt_fields, receipt_script, SwapWitness, STEPS, STEP_BYTES};
use concentrated_swaps::{quote_swap, Amount, Direction, Estimate, Request, Snapshot};

pub(super) fn witness_leg<'a>(programs: &Programs, proof: &'a [u8], state_input: usize, state_output: usize) -> SwapWitness<'a> {
    let coordinates = [Arg::U64(state_input as u64), Arg::U64(state_output as u64)];
    let entry = |program: &Program| packed::WitnessArgs::from_slice(&program.witness(&coordinates).raw_data()).unwrap();
    SwapWitness {
        state_input,
        state_output,
        pool_entry: entry(&programs.pool),
        receipt_entry: entry(&programs.swap),
        range_entries: None,
        proof,
    }
}

fn swap_witnesses(programs: &Programs, proof: &[u8], inputs: usize, outputs: usize) -> Vec<packed::Bytes> {
    concentrated_settlement::swap_witnesses([witness_leg(programs, proof, 0, 0)], inputs, outputs)
        .unwrap()
        .into_iter()
        .map(|witness| witness.as_bytes().pack())
        .collect()
}

fn execute_swap(fixture: &mut PoolFixture<'_>, request: Request, label: &str, crossings: &[u64], negatives: bool) -> Estimate {
    let programs = fixture.programs;
    let pool = hash(&fixture.script);
    let prior = fixture.balances;
    let plan = prepare_swap(pool, prior, fixture.index(), request).unwrap_or_else(|| panic!("{label}: missing SDK swap plan"));
    assert_eq!(plan.crossings, crossings);
    let snapshot = Snapshot {
        price: prior.price,
        liquidity: prior.liquidity,
        principal: prior.principal,
        fee_inventory: prior.position_fees,
        growth: prior.growth,
    };
    let reference = quote_swap(snapshot, fixture.index().swap_ticks(), request).unwrap();
    assert_eq!((plan.input, plan.output), (reference.gross_input, reference.output));
    assert_eq!(plan.successor.price, reference.state.price);
    assert_eq!(plan.successor.liquidity, reference.state.liquidity);
    assert_eq!(plan.successor.principal, reference.state.principal);
    assert_eq!(plan.successor.position_fees, reference.state.fee_inventory);
    assert_eq!(plan.successor.growth, reference.state.growth);
    assert_eq!(plan.crossings, reference.crossings.iter().map(|tick| tick.index).collect::<Vec<_>>());
    let starts_on_crossed_boundary = request.direction == Direction::AToB
        && plan.crossings.first() == Some(&prior.tick)
        && price_at_tick(prior.tick) == Some(prior.price);
    assert_eq!(plan.proof.len(), (reference.steps.len() + usize::from(starts_on_crossed_boundary)) * STEP_BYTES);

    let owner_script = owner_lock(ALICE);
    let owner = hash(&owner_script);
    let receipt_type = receipt_script(pool, &fixture.cells[0], programs.swap.script(&[]).code_hash());
    let receipt = programs.swap.data("SwapReceipt", &receipt_fields(pool, owner, request));
    let mut outputs = plan.successor.cells(programs, &fixture.key, &fixture.script);
    outputs.push(cell(owner_script.clone(), Some(receipt_type), receipt));
    let asset = usize::from(request.direction == Direction::BToA);
    let funding = fixture.wallets[0].assets[asset].clone();
    let change = amount(&fixture.ledger, &funding).checked_sub(u128::from(plan.input)).unwrap();
    outputs.push(wallet_asset(&programs.asset, &fixture.key.assets[1 - asset], ALICE, u128::from(plan.output)));
    outputs.push(wallet_asset(&programs.asset, &fixture.key.assets[asset], ALICE, change));
    outputs.push(cell(owner_script, None, vec![]));
    let fee = fixture.fee_input(ALICE);
    let inputs = [&fixture.cells[..], &[funding, fee]].concat();
    let output_count = outputs.len();
    let tx = fixture.ledger.build(&inputs, outputs.clone(), 6, swap_witnesses(programs, &plan.proof, inputs.len(), output_count));
    if negatives {
        for (label, offset) in
            [("swap-binds-final-price", 200), ("swap-binds-final-active-liquidity", 224), ("swap-binds-fee-growth", 432)]
        {
            let wrong = replace_output_data(&tx, 0, |bytes| bytes[offset] ^= 1);
            fixture.ledger.reject(&wrong, &["Outputs[3].Type"], label);
        }
        let impossible = replace_output_data(&tx, 3, |bytes| {
            let too_high = plan.output + 1;
            bytes[80..88].copy_from_slice(&too_high.to_le_bytes());
        });
        fixture.ledger.reject(&impossible, &["Outputs[3].Type"], "swap-binds-signed-minimum-output");
        let index = fixture.index();
        let skipped = index.boundary(plan.crossings[0], true).unwrap().next.unwrap();
        let mut wrong = plan.proof.clone();
        wrong[..8].copy_from_slice(&skipped.index.to_le_bytes());
        wrong[521..1034].copy_from_slice(&skipped.packed_bytes());
        let omitted = fixture.ledger.build(&inputs, outputs.clone(), 6, swap_witnesses(programs, &wrong, inputs.len(), output_count));
        fixture.ledger.reject(&omitted, &["Outputs[3].Type"], "swap-cannot-skip-an-authenticated-intermediate-tick");
        let mut missing = plan.proof.clone();
        missing.truncate(missing.len() - STEP_BYTES);
        let short = fixture.ledger.build(&inputs, outputs, 6, swap_witnesses(programs, &missing, inputs.len(), output_count));
        fixture.ledger.reject(&short, &["Outputs[3].Type"], "swap-binds-complete-step-tape");
    }
    let cycles = fixture.ledger.context.verify_tx(&tx, 8_000_000).unwrap_or_else(|error| panic!("{label}: {error:?}"));
    let bytes = tx.data().as_slice().len();
    let witnesses = tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
    assert!(bytes <= 13_824 && witnesses <= 9216, "{label}: {bytes} Tx bytes, {witnesses} witness bytes");
    println!("{label}: {cycles} cycles, {bytes} Tx bytes, {witnesses} witness bytes, crossings {:?}", plan.crossings);
    let points = fixture.ledger.commit(&tx, label);
    assert_eq!(amount(&fixture.ledger, &points[4]), u128::from(plan.output));
    assert_eq!(amount(&fixture.ledger, &points[5]), change);
    fixture.wallets[0].assets[asset] = points[5].clone();
    fixture.cells = positions_at(&points, 0);
    fixture.balances = plan.successor;
    for tick in plan.index.swap_ticks() {
        fixture.ticks.get_mut(&tick.index).unwrap().growth_outside = tick.growth_outside;
    }
    fixture.check_reserves();
    reference
}

#[test]
fn swaps_cross_live_boundaries_in_both_directions_and_amount_modes() {
    let programs = Programs::compile();
    let mut fixture = PoolFixture::create(&programs);
    let mut positions = [
        fixture.mint(0, [4036, 4156], 50_000, "swap-fund-first-interval"),
        fixture.mint(1, [4096, 4216], 50_000, "swap-fund-middle-interval"),
        fixture.mint(0, [4156, 4336], 50_000, "swap-fund-upper-interval"),
    ];
    let prices = positions.each_ref().map(|position| position.opening.boundaries.map(|tick| price_at_tick(tick).unwrap()));
    let mut inside_growth = [[0u128; 2]; 3];
    let upward = Amount::ExactInput { gross: 20_000, minimum_output: 1000 };
    let short = Amount::ExactInput { gross: 20_000, minimum_output: 1 };
    for (round, (direction, amount, price_tick, label, crossings)) in [
        (Direction::BToA, upward, 4270, "live-upward-exact-input", &[4156, 4216][..]),
        (
            Direction::AToB,
            Amount::ExactOutput { output: 1050, maximum_input: 2500 },
            4100,
            "live-downward-exact-output",
            &[4216, 4156],
        ),
        (Direction::BToA, Amount::ExactOutput { output: 1000, maximum_input: 2500 }, 4320, "live-upward-exact-output", &[4156, 4216]),
        (Direction::AToB, upward, 4040, "live-downward-exact-input", &[4216, 4156, 4096]),
        (Direction::BToA, upward, 4270, "swap-returns-above-the-next-limit", &[4096, 4156, 4216]),
        (Direction::AToB, short, 4156, "swap-stops-at-the-right-side-of-its-exact-limit", &[4216]),
        (Direction::AToB, short, 4040, "swap-starts-downward-at-the-prior-exact-limit", &[4156, 4096]),
    ]
    .into_iter()
    .enumerate()
    {
        let request = Request { direction, amount, price_limit: price_at_tick(price_tick).unwrap(), fee_bps: 30, step_limit: STEPS };
        let mut start = fixture.balances.price;
        let estimate = execute_swap(&mut fixture, request, label, crossings, round == 0);
        let asset = usize::from(direction == Direction::BToA);
        for step in estimate.steps {
            let active = prices.map(|[lower, upper]| lower <= start.min(step.price) && upper >= start.max(step.price));
            let shares = active.iter().filter(|&&contains| contains).count() as u128;
            assert_ne!(shares, 0);
            let growth = (u128::from(step.fee) << 64) / (50_000 * shares);
            for (position, contains) in active.into_iter().enumerate() {
                if contains {
                    inside_growth[position][asset] += growth;
                }
            }
            start = step.price;
        }
        if round == 5 {
            assert_eq!(fixture.balances.tick, 4156);
        }
    }
    let principal = fixture.balances.principal;
    let root = fixture.balances.root;
    for (position, growth) in positions.iter_mut().zip(inside_growth) {
        let expected = growth.map(|value| (value * u128::from(position.opening.liquidity)) >> 64);
        assert_ne!(expected, [0; 2]);
        fixture.settle(position, expected, "collect-fees-from-the-crossed-tick-root", None);
    }
    assert_eq!(fixture.balances.root, root);
    assert_eq!(fixture.balances.principal, principal);
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/concentrated-swap-settlement");
    fixture.ledger.archive(&directory, &programs.all());
}

#[test]
fn accepts_two_ordered_swaps_against_one_pool_with_interim_wallet_credit() {
    execute_ordered_swaps([[0; 2]; 3]);
}

#[test]
fn credits_donations_against_the_active_range_and_the_wallet_at_each_stage() {
    execute_ordered_swaps([[0, 700], [23, 17], [13, 29]]);
}

fn execute_ordered_swaps(donations: [[u64; 2]; 3]) {
    use concentrated_settlement::{pair_receipt_fields, prepare_swap_pair, PairProof, PAIR_HEADER_BYTES};

    let donating = donations != [[0; 2]; 3];

    let programs = Programs::compile();
    let mut fixture = PoolFixture::create(&programs);
    fixture.mint(0, [4036, 4156], 50_000, "ordered-swap-first-range");
    fixture.mint(1, [4096, 4216], 50_000, "ordered-swap-middle-range");
    fixture.mint(0, [4156, 4336], 50_000, "ordered-swap-last-range");
    let previous = fixture.balances;
    let pool = hash(&fixture.script);
    let owner = owner_lock(ALICE);
    let orders = [
        Request {
            direction: Direction::BToA,
            amount: Amount::ExactInput { gross: 20_000, minimum_output: 1000 },
            price_limit: price_at_tick(4270).unwrap(),
            fee_bps: 30,
            step_limit: STEPS,
        },
        Request {
            direction: Direction::AToB,
            amount: Amount::ExactOutput { output: 1050, maximum_input: 2500 },
            price_limit: price_at_tick(4100).unwrap(),
            fee_bps: 30,
            step_limit: STEPS,
        },
    ];
    let funding = fixture.wallets[0].assets[1].clone();
    let opening = [0, amount(&fixture.ledger, &funding)];
    let paired = prepare_swap_pair(pool, previous, fixture.index(), opening, orders, donations).unwrap();
    let snapshot = Snapshot {
        price: previous.price,
        liquidity: previous.liquidity,
        principal: previous.principal,
        fee_inventory: previous.position_fees,
        growth: previous.growth,
    };
    let donate = |mut state: Snapshot, amounts: [u64; 2]| {
        for (asset, amount) in amounts.map(u128::from).into_iter().enumerate() {
            state.fee_inventory[asset] += amount;
            state.growth[asset] += (amount << 64) / u128::from(state.liquidity);
        }
        state
    };
    let mut ticks = fixture.index().swap_ticks().to_vec();
    let forward = quote_swap(donate(snapshot, donations[0]), &ticks, orders[0]).unwrap();
    for crossing in &forward.crossings {
        *ticks.iter_mut().find(|tick| tick.index == crossing.index).unwrap() = *crossing;
    }
    let reverse = quote_swap(donate(forward.state, donations[1]), &ticks, orders[1]).unwrap();
    let expected = donate(reverse.state, donations[2]);
    assert_eq!(forward.crossings.iter().map(|tick| tick.index).collect::<Vec<_>>(), [4156, 4216]);
    assert_eq!(reverse.crossings.iter().map(|tick| tick.index).collect::<Vec<_>>(), [4216, 4156]);
    assert!(reverse.gross_input > 0 && reverse.gross_input <= forward.output);
    assert_eq!(paired.amounts, [[forward.gross_input, forward.output], [reverse.gross_input, reverse.output]]);
    let donated = [0, 1].map(|asset| donations.iter().map(|entry| u128::from(entry[asset])).sum::<u128>());
    assert_eq!(
        paired.closing,
        [
            u128::from(forward.output - reverse.gross_input) - donated[0],
            opening[1] - u128::from(forward.gross_input) + u128::from(reverse.output) - donated[1]
        ]
    );
    assert_eq!((paired.successor.price, paired.successor.liquidity), (reverse.state.price, reverse.state.liquidity));
    assert_eq!(paired.successor.principal, reverse.state.principal);
    assert_eq!(paired.successor.position_fees, expected.fee_inventory);
    assert_eq!(paired.successor.growth, expected.growth);
    assert_eq!(paired.successor.revision, previous.revision + 1);
    assert!(paired.index.matches(pool, paired.successor.root));
    let parsed = PairProof::parse(&paired.proof, orders[0].fee_bps).unwrap();
    assert_eq!(parsed.first_tick, 4270);
    assert_eq!(parsed.opening, opening);
    assert_eq!(parsed.donations, donations);
    assert_eq!(parsed.second.amount, orders[1].amount);
    assert_eq!(parsed.tapes.map(|tape| tape.len()), [3 * STEP_BYTES; 2]);

    let receipt_type = receipt_script(pool, &fixture.cells[0], programs.swap.script(&[]).code_hash());
    let mut outputs = paired.successor.cells(&programs, &fixture.key, &fixture.script);
    let receipt = programs.swap.data("SwapReceipt", &pair_receipt_fields(pool, hash(&owner), orders[0], donations));
    outputs.push(cell(owner.clone(), Some(receipt_type), receipt));
    outputs.extend((0..2).map(|asset| {
        if paired.closing[asset] == 0 {
            cell(owner.clone(), None, vec![])
        } else {
            wallet_asset(&programs.asset, &fixture.key.assets[asset], ALICE, paired.closing[asset])
        }
    }));
    outputs.push(cell(owner.clone(), None, vec![]));
    let untyped = fixture.fee_input(ALICE);
    assert!(fixture.ledger.live[&untyped].0.type_().is_none());
    let inputs = [&fixture.cells[..], &[untyped, funding]].concat();
    let encode = |proof: &[u8]| swap_witnesses(&programs, proof, inputs.len(), outputs.len());
    let transaction = fixture.ledger.build(&inputs, outputs.clone(), 6, encode(&paired.proof));

    for (name, offset, bytes) in [
        ("ordered-swap-rejects-false-intermediate-tick", 8, 4216u64.to_le_bytes().to_vec()),
        ("ordered-swap-rejects-unfunded-opening-asset", 56, 1u128.to_le_bytes().to_vec()),
        ("ordered-swap-enforces-second-maximum-input", 32, (reverse.gross_input - 1).to_le_bytes().to_vec()),
    ] {
        let mut proof = paired.proof.clone();
        proof[offset..offset + bytes.len()].copy_from_slice(&bytes);
        let changed = fixture.ledger.build(&inputs, outputs.clone(), 6, encode(&proof));
        fixture.ledger.reject(&changed, &["Outputs[3].Type"], name);
    }

    if donating {
        let [before_a, between_a, after_a] = donations.map(|amounts| amounts[0]);
        let mut early = donations;
        early[0][0] = before_a + between_a;
        early[1][0] = 0;
        assert!(prepare_swap_pair(pool, previous, fixture.index(), opening, orders, early).is_none());

        let mut late = donations;
        late[1][0] = 0;
        late[2][0] = after_a + between_a;
        let late_plan = prepare_swap_pair(pool, previous, fixture.index(), opening, orders, late).unwrap();
        assert_eq!(late_plan.closing, paired.closing);
        assert_eq!(late_plan.successor.position_fees, paired.successor.position_fees);
        assert_ne!(late_plan.successor.growth, paired.successor.growth);
        assert_ne!(late_plan.successor.root, paired.successor.root);

        for (label, amended) in [("cannot-donate-future-swap-proceeds", early), ("cannot-move-donation-past-a-tick-crossing", late)] {
            let mut proof = paired.proof.clone();
            for (offset, amount) in proof[PAIR_HEADER_BYTES..].chunks_exact_mut(size_of::<u64>()).zip(amended.into_iter().flatten()) {
                offset.copy_from_slice(&amount.to_le_bytes());
            }
            let changed = fixture.ledger.build(&inputs, outputs.clone(), 6, encode(&proof));
            fixture.ledger.reject(&changed, &["Outputs[3].Type"], label);
        }
    } else {
        // The transaction actually supplies zero A, so it cannot sell A first.
        let earlier = Request {
            direction: Direction::AToB,
            amount: Amount::ExactOutput { output: 60, maximum_input: 1000 },
            price_limit: price_at_tick(4040).unwrap(),
            ..orders[0]
        };
        let later = Request {
            direction: Direction::BToA,
            amount: Amount::ExactInput { gross: 100, minimum_output: 1 },
            price_limit: price_at_tick(4120).unwrap(),
            ..orders[1]
        };
        assert!(prepare_swap_pair(pool, previous, fixture.index(), opening, [earlier, later], donations).is_none());
        let mut insolvent =
            prepare_swap_pair(pool, previous, fixture.index(), [1000, opening[1]], [earlier, later], donations).unwrap();
        insolvent.proof[56..72].copy_from_slice(&0u128.to_le_bytes());
        let mut changed = outputs.clone();
        changed[3].1 = programs.swap.data("SwapReceipt", &pair_receipt_fields(pool, hash(&owner), earlier, donations)).into();
        let unpaid = fixture.ledger.build(&inputs, changed, 6, encode(&insolvent.proof));
        fixture.ledger.reject(&unpaid, &["Outputs[3].Type"], "ordered-swap-rejects-spending-future-credit");
    }

    let cycles = fixture.ledger.context.verify_tx(&transaction, 10_000_000).unwrap();
    let bytes = transaction.data().as_slice().len();
    let witnesses = transaction.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
    assert!(bytes <= 12_288 && witnesses <= 8192);
    let case = if donating { "same-pool-swaps-and-tick-scoped-donations" } else { "same-pool-two-order-swap-uses-first-order-credit" };
    println!("{case}: {cycles} cycles, {bytes} tx bytes, {witnesses} witness bytes");
    let points = fixture.ledger.commit(&transaction, case);
    for asset in 0..2 {
        assert_eq!(amount(&fixture.ledger, &points[4 + asset]), paired.closing[asset]);
        assert_eq!(
            amount(&fixture.ledger, &points[1 + asset]),
            paired.successor.principal[asset] + paired.successor.position_fees[asset]
        );
    }
    let archive = if donating { "concentrated-swap-donations" } else { "concentrated-swap-transcript" };
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence").join(archive);
    fixture.ledger.archive(&directory, &programs.all());
}

#[test]
fn same_pool_orders_close_their_own_signed_wallets() {
    two_owner_settlement(TwoOwnerMode::Independent);
}

#[test]
fn same_pool_orders_settle_a_signed_payment_from_first_order_proceeds() {
    two_owner_settlement(TwoOwnerMode::Delegated);
}

#[test]
fn same_pool_orders_forfeit_signed_proceeds_to_pool_surplus() {
    two_owner_settlement(TwoOwnerMode::Forfeiture([257, 19]));
}

#[derive(Clone, Copy)]
enum TwoOwnerMode {
    Independent,
    Delegated,
    Forfeiture([u64; 2]),
}

fn two_owner_settlement(mode: TwoOwnerMode) {
    use concentrated_settlement::{
        delegated_pair_receipt_fields, forfeiture_receipt_fields, prepare_delegated_pair, prepare_forfeiture_pair,
        prepare_two_owner_swaps, two_owner_receipt_fields, PairProof, FORFEIT_AMOUNTS_OFFSET, PAIR_HEADER_BYTES,
    };

    let delegated = matches!(mode, TwoOwnerMode::Delegated);
    let forfeiture = match mode {
        TwoOwnerMode::Forfeiture(amounts) => Some(amounts),
        _ => None,
    };
    let programs = match mode {
        TwoOwnerMode::Independent => Programs::compile(),
        TwoOwnerMode::Delegated => Programs::compile_with_swap_entry(Programs::source_snapshot(), false, None, "verify_delegated"),
        TwoOwnerMode::Forfeiture(_) => {
            Programs::compile_with_swap_entry(Programs::source_snapshot(), false, None, "verify_forfeiture")
        }
    };
    let mut fixture = PoolFixture::create(&programs);
    fixture.mint(0, [4036, 4156], 50_000, "two-owner-first-range");
    fixture.mint(1, [4096, 4216], 50_000, "two-owner-middle-range");
    fixture.mint(0, [4156, 4336], 50_000, "two-owner-last-range");
    let previous = fixture.balances;
    let pool = hash(&fixture.script);
    let orders = [
        Request {
            direction: Direction::BToA,
            amount: Amount::ExactInput { gross: 20_000, minimum_output: 1000 },
            price_limit: price_at_tick(4270).unwrap(),
            fee_bps: 30,
            step_limit: STEPS,
        },
        Request {
            direction: Direction::AToB,
            amount: Amount::ExactOutput { output: 1050, maximum_input: 2500 },
            price_limit: price_at_tick(4100).unwrap(),
            fee_bps: 30,
            step_limit: STEPS,
        },
    ];
    let a_funding = fixture.wallets[0].assets[1].clone();
    let b_funding = if delegated { fixture.fee_input(BOB) } else { fixture.wallets[1].assets[0].clone() };
    let second_opening = if delegated {
        let cell = &fixture.ledger.live[&b_funding];
        assert!(cell.0.type_().is_none() && cell.1.is_empty());
        0
    } else {
        amount(&fixture.ledger, &b_funding)
    };
    let (a_position, first_opening) = if forfeiture.is_some() {
        let asset = fixture.wallets[0].assets[0].clone();
        let opening = amount(&fixture.ledger, &asset);
        assert!(opening > 0);
        (asset, opening)
    } else {
        (fixture.fee_input(ALICE), 0)
    };
    let opening = [[first_opening, amount(&fixture.ledger, &a_funding)], [second_opening, 0]];
    let index = fixture.index();
    let snapshot = Snapshot {
        price: previous.price,
        liquidity: previous.liquidity,
        principal: previous.principal,
        fee_inventory: previous.position_fees,
        growth: previous.growth,
    };
    let mut ticks = index.swap_ticks().to_vec();
    let first = quote_swap(snapshot, &ticks, orders[0]).unwrap();
    for crossed in &first.crossings {
        *ticks.iter_mut().find(|tick| tick.index == crossed.index).unwrap() = *crossed;
    }
    let second = quote_swap(first.state, &ticks, orders[1]).unwrap();
    let payment = if delegated { second.gross_input } else { 0 };
    let plan = if delegated {
        let plan = prepare_delegated_pair(pool, previous, fixture.index(), opening, orders, payment).unwrap();
        assert!(prepare_delegated_pair(pool, previous, fixture.index(), opening, orders, payment + 1).is_none());
        assert!(prepare_delegated_pair(pool, previous, fixture.index(), opening, orders, payment - 1).is_none());
        plan
    } else if let Some(retained) = forfeiture {
        let plan = prepare_forfeiture_pair(pool, previous, fixture.index(), opening, orders, retained).unwrap();
        assert!(prepare_forfeiture_pair(pool, previous, fixture.index(), opening, orders, [0; 2]).is_none());
        assert!(prepare_forfeiture_pair(pool, previous, fixture.index(), opening, orders, [first.output + 1, 0]).is_none());
        assert!(prepare_forfeiture_pair(pool, previous, fixture.index(), [opening[0], [0; 2]], orders, retained).is_none());
        plan
    } else {
        prepare_two_owner_swaps(pool, previous, fixture.index(), opening, orders).unwrap()
    };
    assert_eq!(plan.amounts, [[first.gross_input, first.output], [second.gross_input, second.output]]);
    assert_eq!(first.crossings.iter().map(|tick| tick.index).collect::<Vec<_>>(), [4156, 4216]);
    assert_eq!(second.crossings.iter().map(|tick| tick.index).collect::<Vec<_>>(), [4216, 4156]);
    let retained = forfeiture.unwrap_or_default();
    let closing = [
        [opening[0][0] + u128::from(first.output - payment - retained[0]), opening[0][1] - u128::from(first.gross_input)],
        [opening[1][0] + u128::from(payment) - u128::from(second.gross_input), u128::from(second.output - retained[1])],
    ];
    assert_eq!([plan.first_closing.unwrap(), plan.closing], closing);
    assert_eq!(plan.successor.principal, second.state.principal);
    assert_eq!(plan.successor.position_fees, second.state.fee_inventory);
    assert_eq!(plan.successor.growth, second.state.growth);
    assert_eq!(plan.successor.surplus, [0, 1].map(|asset| previous.surplus[asset] + u128::from(retained[asset])));
    assert_eq!(plan.successor.revision, previous.revision + 1);
    let parsed = PairProof::parse(&plan.proof, fixture.key.fee).unwrap();
    assert_eq!(parsed.opening, opening[0]);
    assert_eq!(parsed.second_opening, Some(opening[1]));
    assert_eq!(parsed.payment, delegated.then_some(payment));
    assert_eq!(parsed.forfeiture, forfeiture);
    assert_eq!(parsed.tapes.map(<[u8]>::len), [3 * STEP_BYTES; 2]);
    assert!(u128::from(first.output) >= u128::from(second.gross_input));
    assert!(prepare_two_owner_swaps(pool, previous, fixture.index(), [opening[0], [0; 2]], orders).is_none());

    let mut outputs = plan.successor.cells(&programs, &fixture.key, &fixture.script);
    let owner = owner_lock(ALICE);
    let receipt = receipt_script(pool, &fixture.cells[0], programs.swap.script(&[]).code_hash());
    let receipt_fields = match mode {
        TwoOwnerMode::Independent => two_owner_receipt_fields(pool, hash(&owner), orders[0]),
        TwoOwnerMode::Delegated => delegated_pair_receipt_fields(pool, hash(&owner), orders[0]),
        TwoOwnerMode::Forfeiture(_) => forfeiture_receipt_fields(pool, hash(&owner), orders[0]),
    };
    outputs.push(cell(owner.clone(), Some(receipt), programs.swap.data("SwapReceipt", &receipt_fields)));
    let assets = fixture.key.assets.clone();
    let wallet_cell = |key, asset, quantity| {
        if quantity == 0 {
            cell(owner_lock(key), None, vec![])
        } else {
            wallet_asset(&programs.asset, &assets[asset], key, quantity)
        }
    };
    for (who, amounts) in [ALICE, BOB].into_iter().zip(closing) {
        for (asset, balance) in amounts.into_iter().enumerate() {
            outputs.push(wallet_cell(who, asset, balance));
        }
    }
    let fee_payer = 0x41;
    outputs.push(cell(owner_lock(fee_payer), None, vec![]));
    let b_empty = fixture.fee_input(BOB);
    let sponsor = fixture.fee_input(fee_payer);
    let inputs = [&fixture.cells[..], &[a_position, a_funding, b_funding, b_empty, sponsor]].concat();
    let encode = |proof: &[u8]| swap_witnesses(&programs, proof, inputs.len(), outputs.len());
    let tx = fixture.ledger.build(&inputs, outputs.clone(), 8, encode(&plan.proof));

    let mut moved = outputs.clone();
    moved[4].0 = moved[4].0.clone().as_builder().lock(owner_lock(BOB)).build();
    let wrong_recipient = fixture.ledger.build(&inputs, moved, 8, encode(&plan.proof));
    fixture.ledger.reject(&wrong_recipient, &["Outputs[3].Type"], "two-owner-payout-cannot-change-owner");

    if delegated {
        let offset = PAIR_HEADER_BYTES + 2 * size_of::<u128>();
        let mut tape = plan.proof.clone();
        for (amount, name) in [(0, "delegated-swap-requires-an-explicit-payment"), (payment - 1, "delegated-swap-rejects-unpaid-debt")]
        {
            tape[offset..offset + 8].copy_from_slice(&amount.to_le_bytes());
            let wrong = fixture.ledger.build(&inputs, outputs.clone(), 8, encode(&tape));
            fixture.ledger.reject(&wrong, &["Outputs[3].Type"], name);
        }
        // A surplus gift cannot be disguised as settlement of the second order.
        tape[offset..offset + 8].copy_from_slice(&(payment + 1).to_le_bytes());
        let mut gifted = outputs.clone();
        gifted[4] = wallet_cell(ALICE, 0, closing[0][0] - 1);
        gifted[6] = wallet_cell(BOB, 0, 1);
        let wrong = fixture.ledger.build(&inputs, gifted, 8, encode(&tape));
        fixture.ledger.reject(&wrong, &["Outputs[3].Type"], "delegated-swap-cannot-overpay-the-order");
    } else {
        // Preserve total token conservation and both signatures while attempting
        // to charge the second trade entirely against the first wallet's proceeds.
        let mut unfunded = inputs.clone();
        unfunded[5] = fixture.fee_input(BOB);
        let mut shifted = outputs.clone();
        shifted[4] = wallet_cell(ALICE, 0, closing[0][0] - u128::from(second.gross_input));
        shifted[6] = wallet_cell(BOB, 0, 0);
        let mut tape = plan.proof.clone();
        tape[PAIR_HEADER_BYTES..PAIR_HEADER_BYTES + size_of::<u128>()].copy_from_slice(&0u128.to_le_bytes());
        let cross_net = fixture.ledger.build(&unfunded, shifted, 8, encode(&tape));
        fixture.ledger.reject(&cross_net, &["Outputs[3].Type"], "two-owner-credit-cannot-pay-another-wallet");
    }

    if forfeiture.is_some() {
        let mut tape = plan.proof.clone();
        let end = FORFEIT_AMOUNTS_OFFSET + 2 * size_of::<u64>();
        tape[FORFEIT_AMOUNTS_OFFSET..end].fill(0);
        let wrong = fixture.ledger.build(&inputs, outputs.clone(), 8, encode(&tape));
        fixture.ledger.reject(&wrong, &["Outputs[3].Type"], "forfeiture-requires-positive-terms");
        let mut tape = plan.proof.clone();
        let excess = first.output + 1;
        tape[FORFEIT_AMOUNTS_OFFSET..FORFEIT_AMOUNTS_OFFSET + size_of::<u64>()].copy_from_slice(&excess.to_le_bytes());
        let extra = u128::from(excess - retained[0]);
        let mut excess_state = plan.successor;
        excess_state.surplus[0] += extra;
        let mut overdrawn = outputs.clone();
        overdrawn.splice(..3, excess_state.cells(&programs, &fixture.key, &fixture.script));
        overdrawn[4] = wallet_cell(ALICE, 0, closing[0][0] - extra);
        let wrong = fixture.ledger.build(&inputs, overdrawn, 8, encode(&tape));
        fixture.ledger.reject(&wrong, &["Outputs[3].Type"], "forfeiture-cannot-use-opening-funds");

        let mut wrong_state = plan.successor;
        wrong_state.surplus[0] -= u128::from(retained[0]);
        wrong_state.position_fees[0] += u128::from(retained[0]);
        let mut redirected = outputs.clone();
        redirected.splice(..3, wrong_state.cells(&programs, &fixture.key, &fixture.script));
        let wrong = fixture.ledger.build(&inputs, redirected, 8, encode(&plan.proof));
        fixture.ledger.reject(&wrong, &["Outputs[3].Type"], "forfeiture-cannot-be-reclassified-as-lp-fees");
    }
    if delegated || forfeiture.is_some() {
        let mut unsigned = tx.witnesses().into_iter().collect::<Vec<_>>();
        let alice = packed::WitnessArgs::from_slice(&unsigned[3].raw_data()).unwrap();
        assert!(alice.lock().is_some());
        unsigned[3] = alice.as_builder().lock(None::<Bytes>.pack()).build().as_bytes().pack();
        let no_payer = tx.as_advanced_builder().set_witnesses(unsigned).build();
        fixture.ledger.reject_signed(&no_payer, &["Inputs[3].Lock"], "two-owner-first-wallet-must-sign-terms");
    }
    let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
    let bob = packed::WitnessArgs::from_slice(&witnesses[5].raw_data()).unwrap();
    assert!(bob.lock().is_some());
    witnesses[5] = bob.as_builder().lock(None::<Bytes>.pack()).build().as_bytes().pack();
    let no_signature = tx.as_advanced_builder().set_witnesses(witnesses).build();
    fixture.ledger.reject_signed(&no_signature, &["Inputs[5].Lock"], "two-owner-second-wallet-must-sign");

    let cycles = fixture.ledger.context.verify_tx(&tx, 9_000_000).unwrap();
    let bytes = tx.data().as_slice().len();
    let witnesses = tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
    assert!(bytes <= 12_288 && witnesses <= 8192);
    let name = match mode {
        TwoOwnerMode::Independent => "same-pool-two-independent-wallet-orders",
        TwoOwnerMode::Delegated => "same-pool-signed-delegated-payment",
        TwoOwnerMode::Forfeiture(_) => "same-pool-signed-credit-forfeiture",
    };
    println!("{name}: {cycles} cycles, {bytes} tx bytes, {witnesses} witness bytes, closing {closing:?}");
    let points = fixture.ledger.commit(&tx, name);
    for (wallet, balances) in closing.into_iter().enumerate() {
        for (asset, expected) in balances.into_iter().enumerate() {
            let point = &points[4 + 2 * wallet + asset];
            if expected == 0 {
                let cell = &fixture.ledger.live[point];
                assert!(cell.0.type_().is_none() && cell.1.is_empty());
            } else {
                assert_eq!(amount(&fixture.ledger, point), expected);
            }
        }
    }
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence").join(name);
    fixture.ledger.archive(&directory, &programs.all());
}
