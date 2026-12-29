use super::*;
use concentrated_pool::PositionCell;
use concentrated_position_watch::{PositionPollError, PositionSubscriptions, PositionWatch, SubscriptionError, WatchError};

fn check_wallet_operation(ledger: &Ledger, tx: &TransactionView, label: &str) {
    let cycles = ledger.context.verify_tx(tx, 1_900_000).unwrap_or_else(|error| panic!("{label}: {error:?}"));
    let bytes = tx.data().as_slice().len();
    let witness_bytes = tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
    assert!(bytes <= 1800 && witness_bytes <= 256, "{label}: {bytes} Tx bytes, {witness_bytes} witness bytes");
    println!("{label}: {cycles} cycles, {bytes} tx bytes, {witness_bytes} witness bytes");
}

fn validate_position<'a>(programs: &'a Programs, ledger: &'a Ledger, position: &Position) -> PositionCell<'a> {
    let (output, data) = &ledger.live[&position.point];
    let verified = PositionCell::read(&programs.position.metadata, output, data, &position.script, position.opening.pool).unwrap();
    let (opening, account) = verified.fee_state().unwrap();
    assert_eq!(opening.boundaries, position.opening.boundaries);
    assert_eq!(opening.liquidity, position.opening.liquidity);
    assert_eq!(account, position.account);
    verified
}

fn retire_liquidity(fixture: &mut PoolFixture<'_>, position: &mut Position) {
    let programs = fixture.programs;
    let prior = fixture.balances;
    let [lower, upper] = position.opening.boundaries;
    let range = TickRange::new(lower, upper, fixture.key.spacing).unwrap();
    let liquidity = position.opening.liquidity;
    let update = fixture
        .index()
        .range_liquidity_update(RangeLiquidityChange {
            range,
            current: prior.tick,
            amount: liquidity,
            funding: FundingChange::Remove,
            active_before: prior.liquidity,
            growth: prior.growth,
        })
        .unwrap();
    let quantities =
        quote_principal([lower, upper].map(|tick| price_at_tick(tick).unwrap()), prior.price, liquidity, FundingChange::Remove)
            .unwrap()
            .map(u128::from);
    let inside = range
        .inside_growth(prior.tick, prior.growth, update.lower.before.tick.growth_outside, update.upper.before.tick.growth_outside)
        .unwrap();
    position.account = position.account.accrue(liquidity, inside, prior.growth).unwrap();
    position.opening.liquidity = 0;
    let next = PoolBalances {
        principal: std::array::from_fn(|asset| prior.principal[asset] - quantities[asset]),
        liquidity: update.active_after,
        root: update.next_root,
        revision: prior.revision + 1,
        ..prior
    };
    let mut outputs = next.cells(programs, &fixture.key, &fixture.script);
    let owner = fixture.wallets[position.wallet].owner;
    outputs.push(cell(
        owner_lock(owner),
        Some(position.script.clone()),
        programs.position.data("PositionState", &position.opening.fields_with_fees(position.account)),
    ));
    for (asset, payout) in quantities.into_iter().enumerate() {
        outputs.push(wallet_asset(&programs.asset, &fixture.key.assets[asset], owner, payout));
    }
    outputs.push(cell(owner_lock(owner), None, vec![]));
    let payment = fixture.fee_input(owner);
    let inputs: Vec<_> = fixture.cells.iter().chain([&position.point, &payment]).cloned().collect();
    let tx = fixture.ledger.build(&inputs, outputs, 6, position_witnesses(programs, &update.position_funding_proof()));
    check_budget_with_limits(
        &fixture.ledger,
        &tx,
        0,
        "new-owner-withdraws-principal",
        MAX_FUNDING_TX_BYTES,
        MAX_FUNDING_WITNESS_BYTES,
    );
    let points = fixture.ledger.commit(&tx, "new-owner-withdraws-principal");
    assert_eq!(next.root, [0; 32]);
    assert_eq!(next.liquidity, 0);
    assert_eq!(next.position_fees, prior.position_fees);
    for (asset, payout) in quantities.into_iter().enumerate() {
        assert_eq!(amount(&fixture.ledger, &points[4 + asset]), payout);
    }
    fixture.cells = positions_at(&points, 0);
    fixture.ticks.clear();
    fixture.balances = next;
    position.point = points[3].clone();
    fixture.check_reserves();
}

fn close_candidate(fixture: &mut PoolFixture<'_>, position: &Position, refund: Cell, output_index: usize) -> TransactionView {
    let owner = fixture.wallets[position.wallet].owner;
    let funding = fixture.fee_input(owner);
    let mut outputs = vec![refund, cell(owner_lock(owner), None, vec![])];
    outputs.swap(0, output_index);
    fixture.ledger.build(
        &[position.point.clone(), funding],
        outputs,
        1 - output_index,
        vec![fixture.programs.position.witness(&[Arg::U64(0), Arg::U64(output_index as u64)])],
    )
}

fn exact_refund(fixture: &PoolFixture<'_>, position: &Position) -> Cell {
    let source = &fixture.ledger.live[&position.point].0;
    (source.clone().as_builder().type_(None::<packed::Script>.pack()).build(), Bytes::new())
}

#[test]
fn transferred_position_keeps_its_claim_and_closes_only_after_settlement() {
    let programs = Programs::compile();
    let mut fixture = PoolFixture::create(&programs);
    let mut position = fixture.mint(0, [4036, 4156], 4000, "issue-transferable-range");
    fixture.donate([126, 251], "fund-pre-transfer-range-fees");
    assert!(validate_position(&programs, &fixture.ledger, &position).close().is_none());
    let early_refund = exact_refund(&fixture, &position);
    let early = close_candidate(&mut fixture, &position, early_refund, 0);
    fixture.ledger.reject(&early, &["Inputs[0].Type"], "live-liquidity-cannot-be-closed");
    let unchanged_pool = fixture.cells.each_ref().map(|point| fixture.ledger.live[point].clone());

    let recipient = owner_lock(BOB);
    let replacement = validate_position(&programs, &fixture.ledger, &position).transfer(recipient.clone()).unwrap();
    let funding = fixture.fee_input(ALICE);
    let inputs = [position.point.clone(), funding];
    let mut outputs = vec![replacement.clone(), cell(owner_lock(ALICE), None, vec![])];
    let witness = |input| vec![programs.position.witness(&[Arg::U64(input), Arg::U64(0)])];
    let transfer = fixture.ledger.build(&inputs, outputs.clone(), 1, witness(0));
    let wrong_input = fixture.ledger.build(&inputs, outputs.clone(), 1, witness(1));
    fixture.ledger.reject(&wrong_input, &["Inputs[0].Type"], "transfer-requires-the-exact-spent-position");
    for (offset, label) in [(0, "transfer-keeps-pool"), (64, "transfer-keeps-range"), (128, "transfer-keeps-owed-fees")] {
        let wrong = replace_output_data(&transfer, 0, |bytes| bytes[offset] ^= 1);
        fixture.ledger.reject(&wrong, &["Inputs[0].Type"], label);
    }
    let position_capacity = u64::from(replacement.0.capacity());
    outputs[0].0 = replacement.0.clone().as_builder().capacity(position_capacity - 1).build();
    let wrong_funding = fixture.ledger.build(&inputs, outputs, 1, witness(0));
    fixture.ledger.reject(&wrong_funding, &["Inputs[0].Type"], "transfer-keeps-position-capacity");
    check_wallet_operation(&fixture.ledger, &transfer, "transfer-position-with-unrealised-fees");
    let points = fixture.ledger.commit(&transfer, "transfer-position-with-unrealised-fees");
    assert_eq!(fixture.cells.each_ref().map(|point| fixture.ledger.live[point].clone()), unchanged_pool);
    assert_eq!(fixture.ledger.live[&points[0]], replacement);
    position.point = points[0].clone();
    position.opening.owner = hash(&recipient);
    position.wallet = 1;

    retire_liquidity(&mut fixture, &mut position);
    assert_eq!(position.account.owed, [125, 250]);
    assert!(validate_position(&programs, &fixture.ledger, &position).close().is_none());
    let early_refund = exact_refund(&fixture, &position);
    let unpaid = close_candidate(&mut fixture, &position, early_refund, 0);
    fixture.ledger.reject(&unpaid, &["Inputs[0].Type"], "zero-liquidity-position-cannot-abandon-whole-fees");
    fixture.settle(&mut position, [125, 250], "close-owner-collects-after-all-ticks-retire", Some(ALICE));
    assert_eq!(position.account.owed, [0; 2]);
    assert!(position.account.fraction.iter().all(|fraction| *fraction != 0));
    let refund = validate_position(&programs, &fixture.ledger, &position).close().unwrap();
    assert_eq!(u64::from(refund.0.capacity()), position_capacity);
    let alias = close_candidate(&mut fixture, &position, refund.clone(), 1);
    fixture.ledger.reject(&alias, &["Inputs[0].Type"], "close-binds-single-use-refund-coordinate");
    let wrong_owner = (refund.0.clone().as_builder().lock(owner_lock(ALICE)).build(), Bytes::new());
    let redirected = close_candidate(&mut fixture, &position, wrong_owner, 0);
    fixture.ledger.reject(&redirected, &["Inputs[0].Type"], "close-refunds-the-current-owner");
    let short = (refund.0.clone().as_builder().capacity(position_capacity - 1).build(), Bytes::new());
    let short = close_candidate(&mut fixture, &position, short, 0);
    fixture.ledger.reject(&short, &["Inputs[0].Type"], "close-refunds-all-position-capacity");

    let close = close_candidate(&mut fixture, &position, refund.clone(), 0);
    check_wallet_operation(&fixture.ledger, &close, "close-and-refund-position");
    let pool_before_close = fixture.cells.each_ref().map(|point| fixture.ledger.live[point].clone());
    let closed = fixture.ledger.commit(&close, "close-and-refund-position");
    assert!(!fixture.ledger.live.contains_key(&position.point));
    assert_eq!(fixture.ledger.live[&closed[0]], refund);
    assert_eq!(fixture.cells.each_ref().map(|point| fixture.ledger.live[point].clone()), pool_before_close);
    assert_eq!(fixture.balances.position_fees, [1; 2]);
    fixture.check_reserves();
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/concentrated-transfer-close");
    fixture.ledger.archive(&directory, &programs.all());
    replay_position_updates(&programs, &fixture.ledger, &position);
}

fn replay_position_updates(programs: &Programs, ledger: &Ledger, position: &Position) {
    use cell_index::{BlockRef, SyncError};
    use ckb_testtool::ckb_types::core::{BlockBuilder, EpochNumberWithFraction, HeaderBuilder};
    use std::collections::BTreeMap;

    let genesis = BlockBuilder::default().build();
    let mut parent = genesis.hash();
    let mut blocks = BTreeMap::from([(parent.unpack(), genesis)]);
    let identity = hash(&position.script);
    let mut watcher = PositionWatch::new(parent.unpack(), position.script.clone(), position.opening.pool, 64).unwrap();
    let mut subscriptions = PositionSubscriptions::new(
        parent.unpack(),
        &programs.position.metadata,
        [(position.script.clone(), position.opening.pool)],
        64,
    )
    .unwrap();
    assert_eq!(subscriptions.subscribe(10, [0; 32]), Err(SubscriptionError::PositionOutsideScope([0; 32])));
    subscriptions.subscribe(20, identity).unwrap();
    subscriptions.subscribe(10, identity).unwrap();
    assert_eq!(subscriptions.subscribe(10, identity), Err(SubscriptionError::DuplicateSubscriber(10)));
    // A noisy subscriber cannot evict either existing observer or exceed
    // the public fan-out cap. Remove the temporary subscriptions before replay.
    let extra = (100..).take(concentrated_position_watch::MAX_POSITION_SUBSCRIBERS - 2);
    for id in extra.clone() {
        subscriptions.subscribe(id, identity).unwrap();
    }
    assert_eq!(subscriptions.subscribe(u64::MAX, identity), Err(SubscriptionError::SubscriberLimit));
    for id in extra {
        assert!(subscriptions.unsubscribe(id));
    }
    let mut corrupted = 0;
    let mut last_tx = None;
    let mut last_tip = None;
    let mut predecessor = None;
    let accepted = ledger.records.iter().filter(|record| record["outcome"] == "accepted");
    for (index, record) in accepted.enumerate() {
        let raw = hex::decode(record["transaction"].as_str().unwrap()).unwrap();
        let tx = packed::Transaction::from_slice(&raw).unwrap().into_view();
        let height = index as u64 + 1;
        let header =
            HeaderBuilder::default().parent_hash(parent).number(height).epoch(EpochNumberWithFraction::new(0, height, 64)).build();
        let block = BlockBuilder::default().header(header).transaction(tx.clone()).build();
        parent = block.hash();
        let tip = BlockRef { height, hash: parent.unpack() };
        blocks.insert(tip.hash, block);
        let fetch = |hash| Ok::<_, std::convert::Infallible>(blocks.get(&hash).cloned());
        assert_eq!(subscriptions.poll(tip, 0, fetch), Err(PositionPollError::Sync(SyncError::FetchLimit)));
        watcher.sync_to(tip, 64, |hash| Ok::<_, std::convert::Infallible>(blocks.get(&hash).cloned())).unwrap();
        let update = watcher.update(&programs.position.metadata).unwrap();
        let batch = subscriptions.poll(tip, 64, fetch).unwrap();
        assert_eq!(batch.previous_tip, last_tip);
        assert_eq!(batch.common_ancestor, last_tip);
        if last_tip.is_none() || update.previous != update.current {
            assert_eq!(batch.notifications.iter().map(|event| event.subscriber).collect::<Vec<_>>(), [10, 20]);
            for mut event in batch.notifications {
                assert_eq!(event.position, identity);
                assert_eq!(event.initial, last_tip.is_none());
                assert_eq!(event.previous, update.previous);
                assert_eq!(event.current, update.current);
                // Subscribers own only detached snapshots. Mutate and drop
                // the first copy before inspecting the second and the next tip.
                if event.subscriber == 10
                    && let Some(cell) = event.current.as_mut()
                {
                    cell.data = Default::default();
                    cell.out_point = Default::default();
                    cell.output = Default::default();
                    assert_ne!(event.current, update.current);
                    corrupted += 1;
                }
            }
        } else {
            assert!(batch.notifications.is_empty());
        }
        match record["case"].as_str().unwrap() {
            "issue-transferable-range" => {
                assert!(update.previous.is_none());
                assert_eq!(update.current.unwrap().output.lock(), owner_lock(ALICE));
            }
            "fund-pre-transfer-range-fees" => assert_eq!(update.previous, update.current),
            "transfer-position-with-unrealised-fees" => {
                assert!(update.previous_tip_retained);
                assert_eq!(update.previous.unwrap().output.lock(), owner_lock(ALICE));
                assert_eq!(update.current.unwrap().output.lock(), owner_lock(BOB));
            }
            "new-owner-withdraws-principal" | "close-owner-collects-after-all-ticks-retire" => {
                assert_ne!(update.previous, update.current);
                assert_eq!(update.current.unwrap().output.lock(), owner_lock(BOB));
            }
            "close-and-refund-position" => {
                assert!(update.current.is_none());
                assert_eq!(update.previous.unwrap().out_point, position.point);
                predecessor = last_tip;
                last_tx = Some(tx);
            }
            _ => {}
        }
        last_tip = Some(tip);
    }

    assert!(corrupted >= 2, "expected live notifications across the transfer");
    let prior = predecessor.unwrap();
    assert!(subscriptions.unsubscribe(10));
    assert!(!subscriptions.unsubscribe(10));
    let fetch = |hash| Ok::<_, std::convert::Infallible>(blocks.get(&hash).cloned());
    let batch = subscriptions.poll(prior, 64, fetch).unwrap();
    assert_eq!(batch.previous_tip, last_tip);
    assert_eq!(batch.common_ancestor, Some(prior));
    let [event] = batch.notifications.as_slice() else { panic!("expected one rollback notification") };
    assert_eq!(event.subscriber, 20);
    assert_eq!(event.current.as_ref().unwrap().out_point, position.point);
    watcher.sync_to(prior, 64, |hash| Ok::<_, std::convert::Infallible>(blocks.get(&hash).cloned())).unwrap();
    let rollback = watcher.update(&programs.position.metadata).unwrap();
    assert_eq!(rollback.previous_tip, last_tip);
    assert!(!rollback.previous_tip_retained);
    assert!(rollback.previous.is_none());
    let restored = rollback.current.unwrap();
    assert_eq!(restored.out_point, position.point);
    assert_eq!(restored.output.lock(), owner_lock(BOB));

    let height = prior.height + 1;
    let header = HeaderBuilder::default()
        .parent_hash(prior.hash.pack())
        .number(height)
        .epoch(EpochNumberWithFraction::new(0, height, 64))
        .nonce(1u128)
        .build();
    let replacement = BlockBuilder::default().header(header).transaction(last_tx.unwrap()).build();
    let tip = BlockRef { height: replacement.number(), hash: replacement.hash().unpack() };
    assert_ne!(Some(tip), last_tip);
    blocks.insert(tip.hash, replacement);
    let batch = subscriptions.poll(tip, 64, |hash| Ok::<_, std::convert::Infallible>(blocks.get(&hash).cloned())).unwrap();
    assert_eq!(batch.common_ancestor, Some(prior));
    let [event] = batch.notifications.as_slice() else { panic!("expected one re-inclusion notification") };
    assert_eq!(event.subscriber, 20);
    assert_eq!(event.previous, Some(restored.clone()));
    assert!(event.current.is_none());
    watcher.sync_to(tip, 64, |hash| Ok::<_, std::convert::Infallible>(blocks.get(&hash).cloned())).unwrap();
    let reincluded = watcher.update(&programs.position.metadata).unwrap();
    assert!(reincluded.previous_tip_retained);
    assert_eq!(reincluded.previous, Some(restored));
    assert!(reincluded.current.is_none());

    // The previous ABI exposes journal retention. Notification continuity is
    // based on the branch used for replay, even after a long forward catch-up.
    let genesis = blocks.values().find(|block| block.number() == 0).unwrap();
    let genesis_tip = BlockRef { height: 0, hash: genesis.hash().unpack() };
    let mut short = PositionSubscriptions::new(
        genesis_tip.hash,
        &programs.position.metadata,
        [(position.script.clone(), position.opening.pool)],
        1,
    )
    .unwrap();
    short.subscribe(1, identity).unwrap();
    let fetch = |hash| Ok::<_, std::convert::Infallible>(blocks.get(&hash).cloned());
    assert!(short.poll(genesis_tip, 1, fetch).unwrap().notifications[0].initial);
    let caught_up = short.poll(tip, 64, fetch).unwrap();
    assert_eq!(caught_up.common_ancestor, Some(genesis_tip));
    assert!(caught_up.notifications.is_empty());
    assert_eq!(
        short.poll(genesis_tip, 64, fetch),
        Err(PositionPollError::Sync(SyncError::Index(cell_index::IndexError::UnknownAncestor)))
    );

    // A payload that cannot be read for the admitted pool cannot advance the
    // subscription tip or consume its initial snapshot.
    let mut wrong_pool =
        PositionSubscriptions::new(genesis_tip.hash, &programs.position.metadata, [(position.script.clone(), [0; 32])], 64).unwrap();
    wrong_pool.subscribe(1, identity).unwrap();
    assert_eq!(
        wrong_pool.poll(prior, 64, fetch),
        Err(PositionPollError::Watch { position: identity, error: WatchError::InvalidPosition })
    );
    let initial = wrong_pool.poll(genesis_tip, 1, fetch).unwrap();
    assert!(initial.previous_tip.is_none());
    assert!(initial.notifications[0].initial);
}
