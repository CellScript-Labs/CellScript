use super::*;
use crate::cell_index::BlockRef;
use crate::concentrated_position_watch::{PositionSubscriptions, PositionWatch};
use crate::{concentrated_pool::PositionCell, route_quote_rpc::QuoteFreshness, CommitBudget};

#[path = "concentrated_swap_settlement.rs"]
mod swaps;

const EARLY: [u64; 2] = [125, 250];
const LATE: [u64; 2] = [250, 500];
const PEER_FUNDING: u128 = 10_000;
const CLOSE_POSITION: &str = "concentrated-close-and-refund";

struct Position {
    opening: PositionOpening,
    script: packed::Script,
    account: FeeAccount,
    point: packed::OutPoint,
}

struct CollectionRequest<'a> {
    expected: [u128; 2],
    payout: [u128; 2],
    label: &'a str,
}

pub(super) fn observe(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    live: &mut LivePosition,
    first: &mut Wallet,
    peer: &mut Wallet,
) -> Result<Value> {
    let mut inputs = live.funding_cells.to_vec();
    inputs.push(first.funding()?);
    let mut outputs = Vec::new();
    for (asset, point) in live.funding_cells.iter().enumerate() {
        let remaining = value(node, point)?.checked_sub(PEER_FUNDING).context("peer asset funding")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], first.key, remaining)?);
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], peer.key, PEER_FUNDING)?);
    }
    outputs.push(cell(node.owner(first.key), None, vec![]));
    let transfer = node.build(&inputs, outputs, 4, vec![])?;
    let (signed, admission) = submit(node, programs, &transfer)?;
    let funded = node.complete_submitted(&signed, "concentrated-pay-second-owner", admission)?;
    live.funding_cells = [funded[0].clone(), funded[2].clone()];
    let peer_assets = [funded[1].clone(), funded[3].clone()];

    donate(node, programs, pool, live, first, EARLY, "concentrated-before-second-position")?;
    let first_position =
        Position { opening: live.position, script: live.script.clone(), account: live.account, point: live.cells[3].clone() };
    let (second_position, opening) = mint_peer(node, programs, pool, live, peer, peer_assets)?;
    ensure!(second_position.script != first_position.script, "distinct positions shared a Type identity");
    ensure!(second_position.account.checkpoint != [0; 2], "identical-range mint omitted its current checkpoint");
    let mut observers = PositionObservers::new(node, programs, [&first_position, &second_position])?;
    observers.check(node, "both-open", [true, true], [Some(&first_position.point), Some(&second_position.point)], None)?;
    donate(node, programs, pool, live, first, LATE, "concentrated-with-two-position-owners")?;
    let first_payment = EARLY.map(|amount| 2 * u128::from(amount));
    let second_payment = EARLY.map(u128::from);
    let partial_payment = [50, 0];
    let (continued, partial) = collect(
        node,
        programs,
        pool,
        live,
        peer,
        &second_position,
        CollectionRequest { expected: second_payment, payout: partial_payment, label: "concentrated-partial-fees-second-owner" },
    )?;
    observers.check(node, "second-partial", [false, true], [Some(&first_position.point), Some(&continued.point)], None)?;
    let remaining = std::array::from_fn(|asset| second_payment[asset] - partial_payment[asset]);
    let (settled_peer, second) = collect(
        node,
        programs,
        pool,
        live,
        peer,
        &continued,
        CollectionRequest { expected: remaining, payout: remaining, label: "concentrated-collect-second-owner" },
    )?;
    ensure!(
        node.refresh(&first_position.point)?.0.type_().to_opt() == Some(first_position.script.clone()),
        "collecting the second position changed the first"
    );
    let (settled_first, first_collection) = collect(
        node,
        programs,
        pool,
        live,
        first,
        &first_position,
        CollectionRequest { expected: first_payment, payout: first_payment, label: "concentrated-collect-first-owner" },
    )?;
    observers.check(node, "both-collected", [true, true], [Some(&settled_first.point), Some(&settled_peer.point)], None)?;
    ensure!(live.balances.position_fees == [1; 2], "shared fees did not preserve the earlier rounding residue");
    let remaining_fee_inventory = live.balances.position_fees;
    let shared_active_liquidity = live.balances.liquidity;
    let lifecycle = transfer_and_close(node, programs, pool, live, first, peer, (&mut observers, &settled_peer.point))?;
    ensure!(observers.shared.unsubscribe(0), "closed Position subscription was missing");
    observers.check(node, "unchanged-after-unsubscribe", [false, false], [None, Some(&settled_peer.point)], None)?;
    let swap_settlement = swaps::observe(node, programs, pool, live, first)?;
    Ok(json!({"opening":opening, "early_donation":EARLY, "late_donation":LATE, "active_liquidity":shared_active_liquidity,
        "first":first_collection, "second":second, "second_partial":partial, "remaining_fee_inventory":remaining_fee_inventory,
        "transfer_and_close":lifecycle,"swap_settlement":swap_settlement,"position_subscriptions":observers.observations}))
}

struct PositionObservers<'a> {
    metadata: &'a cellscript::CompileMetadata,
    shared: PositionSubscriptions<'a>,
    separate: [PositionWatch; 2],
    identities: [[u8; 32]; 2],
    observations: Vec<Value>,
}

impl<'a> PositionObservers<'a> {
    fn new(node: &Backend, programs: &'a Programs, positions: [&Position; 2]) -> Result<Self> {
        let metadata = &programs.position.metadata;
        let scope = positions.map(|position| (position.script.clone(), position.opening.pool));
        let identities = positions.map(|position| script_hash(&position.script));
        let mut shared = PositionSubscriptions::new(node.network_domain, metadata, scope.clone(), 64)
            .map_err(|error| anyhow::anyhow!("Position subscription scope: {error:?}"))?;
        for (id, identity) in identities.into_iter().enumerate() {
            shared.subscribe(id as u64, identity).map_err(|error| anyhow::anyhow!("subscribe to Position: {error:?}"))?;
        }
        let [first, second] = scope.map(|(script, pool)| {
            PositionWatch::new(node.network_domain, script, pool, 64)
                .map_err(|error| anyhow::anyhow!("independent Position watcher: {error:?}"))
        });
        Ok(Self { metadata, shared, separate: [first?, second?], identities, observations: Vec::new() })
    }

    fn check(
        &mut self,
        node: &Backend,
        stage: &str,
        notified: [bool; 2],
        points: [Option<&packed::OutPoint>; 2],
        rollback_to: Option<BlockRef>,
    ) -> Result<BlockRef> {
        let tip = current_tip(node)?;
        let fetched = std::cell::Cell::new(0);
        let fetch = |hash| -> Result<Option<ckb_types::core::BlockView>> {
            fetched.set(fetched.get() + 1);
            node.rpc
                .get_packed_block(ckb_types::H256::from(hash))?
                .map(|bytes| {
                    packed::Block::from_compatible_slice(bytes.as_bytes())
                        .map(IntoBlockView::into_view_without_reset_header)
                        .context("decode packed Position observation block")
                })
                .transpose()
        };
        let mut separate = Vec::new();
        for observer in &mut self.separate {
            observer.sync_to(tip, 4096, fetch).map_err(|error| anyhow::anyhow!("read Position tip: {error:?}"))?;
            separate.push(observer.update(self.metadata).map_err(|error| anyhow::anyhow!("read Position state: {error:?}"))?);
        }
        let separate_fetches = fetched.get();
        let batch = self.shared.poll(tip, 4096, fetch).map_err(|error| anyhow::anyhow!("poll Position subscribers: {error:?}"))?;
        let shared_fetches = fetched.get() - separate_fetches;
        ensure!(current_tip(node)? == tip, "Position notification tip changed at {stage}");
        ensure!(separate_fetches == 2 * shared_fetches, "Position observers replayed different history at {stage}");
        ensure!(batch.tip == tip && batch.common_ancestor == rollback_to.or(batch.previous_tip), "wrong Position ancestor at {stage}");
        if let Some(ancestor) = rollback_to {
            ensure!(tip == ancestor && batch.previous_tip != Some(ancestor), "Position rollback did not replace the previous tip");
        }
        let subscribers = batch.notifications.iter().map(|event| event.subscriber).collect::<Vec<_>>();
        let expected = notified.into_iter().enumerate().filter_map(|(id, notify)| notify.then_some(id as u64));
        ensure!(subscribers.iter().copied().eq(expected), "wrong Position subscriber order or membership at {stage}");
        for (id, update) in separate.iter().enumerate() {
            let event = batch.notifications.iter().find(|event| event.subscriber == id as u64);
            ensure!(update.current.as_ref().map(|cell| &cell.out_point) == points[id], "unexpected live Position at {stage}");
            if let Some(event) = event {
                ensure!(
                    event.position == self.identities[id]
                        && event.initial == batch.previous_tip.is_none()
                        && event.previous == update.previous
                        && event.current == update.current,
                    "Position notification at {stage} differs from independent watcher {id}"
                );
            }
        }
        let positions = separate
            .iter()
            .map(|update| {
                update
                    .current
                    .as_ref()
                    .map(|cell| json!({"out_point":prefixed(cell.out_point.as_slice()), "created_in":cell.created_in}))
            })
            .collect::<Vec<_>>();
        self.observations.push(json!({
            "stage":stage, "previous_tip":batch.previous_tip, "tip":tip, "common_ancestor":batch.common_ancestor,
            "separate_block_fetches":separate_fetches, "shared_block_fetches":shared_fetches,
            "notified_subscribers":subscribers, "positions":positions
        }));
        Ok(tip)
    }
}

fn transfer_and_close(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    live: &mut LivePosition,
    sender: &mut Wallet,
    recipient: &mut Wallet,
    (observers, peer_point): (&mut PositionObservers<'_>, &packed::OutPoint),
) -> Result<Value> {
    donate(node, programs, pool, live, sender, LATE, "concentrated-fund-fees-before-transfer")?;
    let pool_before_transfer = observed_pool(node, live)?;
    let (output, data) = node.refresh(&live.cells[3])?;
    let observed = PositionCell::read(&programs.position.metadata, &output, &data, &live.script, live.position.pool)
        .context("unbound position before transfer")?;
    let receiver = node.owner(recipient.key);
    let target = observed.transfer(receiver.clone()).context("could not encode position owner change")?;
    ensure!(observed.close().is_none(), "funded position cannot be closed");
    let former_point = live.cells[3].clone();
    live.cells[3] = wallet_action(node, &programs.position, sender, former_point, target, "concentrated-transfer-unclaimed-position")?;
    ensure!(observed_pool(node, live)? == pool_before_transfer, "transfer changed the pool or reserves");
    let transferred_point = live.cells[3].clone();
    live.position.owner = script_hash(&receiver);

    let liquidity = live.position.liquidity;
    let withdrawal =
        live.fund(node, programs, pool, recipient, (FundingChange::Remove, liquidity), "concentrated-recipient-withdraws-principal")?;
    let owed = EARLY.map(u128::from);
    ensure!(live.account.owed == owed, "unclaimed fees did not follow the transferred position");
    ensure!(live.position.liquidity == 0 && live.balances.liquidity == 4000, "withdrawal changed the other owner's liquidity");
    let position =
        Position { opening: live.position, script: live.script.clone(), account: live.account, point: live.cells[3].clone() };
    let (_, collection) = collect(
        node,
        programs,
        pool,
        live,
        recipient,
        &position,
        CollectionRequest { expected: owed, payout: owed, label: "concentrated-recipient-collects-retired-fees" },
    )?;
    let (output, data) = node.refresh(&live.cells[3])?;
    let observed = PositionCell::read(&programs.position.metadata, &output, &data, &live.script, live.position.pool)
        .context("unbound position before close")?;
    let refund = observed.close().context("position still has a payable liability")?;
    let capacity = u64::from(refund.0.capacity());
    let fractions = live.account.fraction;
    let pool_before_close = observed_pool(node, live)?;
    let closing_point = &live.cells[3];
    let open_points = [Some(closing_point), Some(peer_point)];
    let closed_points = [None, Some(peer_point)];
    let common = observers.check(node, "first-before-close", [true, false], open_points, None)?;
    let signed = sign_wallet_action(node, &programs.position, recipient, closing_point.clone(), &refund)?;
    let before_close = node.live.clone();
    let original_refund = commit_wallet_action(node, &signed, &refund, CLOSE_POSITION)?;
    let orphan = node.records.pop().context("missing original Position closure commitment")?;
    let orphan_tip = observers.check(node, "first-closed", [true, false], closed_points, None)?;

    node.node.rpc("truncate", vec![json!(prefixed(&common.hash))])?;
    node.live = before_close;
    ensure!(node.refresh(closing_point)? == (output, data), "rollback did not restore the exact live Position");
    observers.check(node, "first-close-rolled-back", [true, true], open_points, Some(common))?;

    node.node.generate_block()?;
    let refund_point = commit_wallet_action(node, &signed, &refund, CLOSE_POSITION)?;
    let replacement = node.records.last().context("missing re-included Position closure commitment")?;
    ensure!(
        replacement["transaction"] == orphan["transaction"]
            && replacement["commitment"]["block_hash"] != orphan["commitment"]["block_hash"]
            && node.rpc.get_block_hash(orphan_tip.height.into())? != Some(ckb_types::H256::from(orphan_tip.hash))
            && refund_point == original_refund,
        "Position closure did not reinclude the same signed transaction on a replacement branch"
    );
    let closure_reorg = json!({"orphan_commitment":orphan["commitment"], "replacement_commitment":replacement["commitment"],
        "serialized_transaction_hash":replacement["serialized_transaction_hash"]});
    observers.check(node, "first-close-reincluded", [true, false], closed_points, None)?;
    ensure!(observed_pool(node, live)? == pool_before_close, "close changed the pool or reserves");
    Ok(json!({"transferred_position":prefixed(transferred_point.as_slice()), "withdrawal":withdrawal,
        "fees_collected":collection, "capacity_refunded_shannons":capacity, "refund_out_point":prefixed(refund_point.as_slice()),
        "fractional_q64_retired":fractions, "retained_pool_liquidity":live.balances.liquidity, "closure_reorg":closure_reorg}))
}

fn observed_pool(node: &mut Backend, live: &LivePosition) -> Result<Vec<Cell>> {
    live.cells[..3].iter().map(|point| node.refresh(point)).collect()
}

pub(super) fn wallet_action(
    node: &mut Backend,
    program: &Program,
    wallet: &mut Wallet,
    input: packed::OutPoint,
    target: Cell,
    label: &str,
) -> Result<packed::OutPoint> {
    let signed = sign_wallet_action(node, program, wallet, input, &target)?;
    commit_wallet_action(node, &signed, &target, label)
}

fn sign_wallet_action(
    node: &Backend,
    program: &Program,
    wallet: &mut Wallet,
    input: packed::OutPoint,
    target: &Cell,
) -> Result<TransactionView> {
    let inputs = [input, wallet.funding()?];
    let change = cell(node.owner(wallet.key), None, vec![]);
    let outputs = vec![target.clone(), change];
    let witnesses = vec![program.witness(&[Arg::U64(0), Arg::U64(0)])?];
    let tx = node.build(&inputs, outputs, 1, witnesses)?;
    node.sign(&tx)
}

fn commit_wallet_action(node: &mut Backend, signed: &TransactionView, target: &Cell, label: &str) -> Result<packed::OutPoint> {
    let limits = CommitBudget { cycles: 1_900_000, transaction_bytes: 1800, witness_bytes: 256 };
    let points = node.commit_with_budget(signed, label, Some(&limits))?;
    ensure!(&node.refresh(&points[0])? == target, "committed wallet operation differs from the SDK output");
    Ok(points[0].clone())
}

fn donate(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    live: &mut LivePosition,
    wallet: &mut Wallet,
    amounts: [u64; 2],
    label: &str,
) -> Result<()> {
    let (spent, next) = commit_donation(node, programs, pool, live, (wallet, &live.funding_cells), amounts, label)?;
    live.cells[..3].clone_from_slice(&spent[..3]);
    live.funding_cells = [spent[3].clone(), spent[4].clone()];
    live.balances = next;
    Ok(())
}

pub(super) fn commit_donation(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    live: &LivePosition,
    (wallet, funding): (&mut Wallet, &[packed::OutPoint; 2]),
    amounts: [u64; 2],
    label: &str,
) -> Result<(Vec<packed::OutPoint>, PoolBalances)> {
    let (tx, next) = donation_candidate(node, programs, pool, live, (wallet, funding), amounts)?;
    let (signed, admission) = submit(node, programs, &tx)?;
    let spent = node.complete_submitted(&signed, label, admission)?;
    Ok((spent, next))
}

pub(super) fn donation_candidate(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    live: &LivePosition,
    (wallet, funding): (&mut Wallet, &[packed::OutPoint; 2]),
    amounts: [u64; 2],
) -> Result<(TransactionView, PoolBalances)> {
    let current = live.balances;
    let quote = quote_donation(current.growth, current.liquidity, amounts).context("shared-range donation")?;
    let next = PoolBalances {
        growth: quote.growth,
        position_fees: std::array::from_fn(|i| current.position_fees[i] + u128::from(quote.position_inventory[i])),
        revision: current.revision + 1,
        ..current
    };
    let mut outputs = pool_cells(programs, pool, next)?;
    for (asset, donation) in amounts.into_iter().enumerate() {
        let change = value(node, &funding[asset])?.checked_sub(u128::from(donation)).context("donor balance")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, change)?);
    }
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    let mut inputs = live.cells[..3].to_vec();
    inputs.extend(funding.iter().cloned());
    inputs.push(wallet.funding()?);
    let tx = node.build(&inputs, outputs, 5, vec![programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])?])?;
    Ok((tx, next))
}

fn mint_peer(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    live: &mut LivePosition,
    wallet: &mut Wallet,
    funding_cells: [packed::OutPoint; 2],
) -> Result<(Position, Value)> {
    let prior = live.balances;
    let bounds = live.position.boundaries;
    let range = TickRange::new(bounds[0], bounds[1], pool.key.spacing).context("invalid shared range")?;
    let tree = TickIndex::reconstruct(live.position.pool, prior.root, bounds.into_iter().zip(live.ticks))
        .map_err(|error| anyhow::anyhow!("second position predecessor root: {error:?}"))?;
    let liquidity = live.position.liquidity;
    let update = tree
        .range_liquidity_update(RangeLiquidityChange {
            range,
            current: prior.tick,
            amount: liquidity,
            funding: FundingChange::Add,
            active_before: prior.liquidity,
            growth: prior.growth,
        })
        .context("second position tick update")?;
    let prices = [range::price_at_tick(bounds[0]).context("lower tick")?, range::price_at_tick(bounds[1]).context("upper tick")?];
    let principal =
        quote_principal(prices, prior.price, liquidity, FundingChange::Add).context("second position principal")?.map(u128::from);
    let next = PoolBalances {
        liquidity: update.active_after,
        root: update.next_root,
        revision: prior.revision + 1,
        principal: std::array::from_fn(|i| prior.principal[i] + principal[i]),
        ..prior
    };
    let ticks = [update.lower.after, update.upper.after];
    let checkpoint = range
        .inside_growth(prior.tick, prior.growth, ticks[0].growth_outside, ticks[1].growth_outside)
        .context("second position checkpoint")?;
    let account = FeeAccount { checkpoint, ..FeeAccount::default() };
    let owner = node.owner(wallet.key);
    let opening = PositionOpening { owner: script_hash(&owner), ..live.position };
    let script = opening.script(programs.position.script(&[]).code_hash(), &live.cells[0]);
    let data = programs.position.data("PositionState", &opening.fields_with_fees(account))?;
    let mut outputs = pool_cells(programs, pool, next)?;
    outputs.push(cell(owner.clone(), Some(script.clone()), data));
    for (asset, point) in funding_cells.iter().enumerate() {
        let change = value(node, point)?.checked_sub(principal[asset]).context("second position funding balance")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, change)?);
    }
    let mut inputs = live.cells[..3].to_vec();
    inputs.extend(funding_cells);
    inputs.push(wallet.funding()?);
    let proof = update.position_funding_proof();
    let created = position_transaction(
        node,
        programs,
        wallet,
        &inputs,
        outputs,
        &proof,
        (range_recipe::PositionOperation::Open, "concentrated-second-owner-mint", 4608, 1536),
    )?;
    live.cells[..3].clone_from_slice(&created[..3]);
    live.balances = next;
    live.ticks = ticks;
    let opening_details = json!({"position_type":prefixed(&script_hash(&script)), "checkpoint_q64":checkpoint.map(|g|g.to_string()),
        "principal":principal, "proof_bytes":proof.len()});
    Ok((Position { opening, script, account, point: created[3].clone() }, opening_details))
}

fn collect(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    live: &mut LivePosition,
    wallet: &mut Wallet,
    position: &Position,
    request: CollectionRequest<'_>,
) -> Result<(Position, Value)> {
    let CollectionRequest { expected, payout, label } = request;
    let quote = quote_position_fees(node, programs, pool, &position.script)?;
    let points = quote.predecessors.each_ref().map(|cell| cell.out_point.clone());
    ensure!(
        quote.accrued.owed == expected
            && quote.balances == live.balances
            && points[..3] == live.cells[..3]
            && points[3] == position.point
            && quote.predecessors[3].output.lock() == node.owner(wallet.key)
            && quote.position.owner == position.opening.owner,
        "live Position fee quote disagrees with its owner, pool or independently calculated share"
    );
    ensure!(quote.collection([expected[0] + 1, 0]).is_err(), "Position quote admitted overcollection");
    let settlement = quote.collection(payout)?;
    let next = settlement.pool;
    let account = settlement.account;
    let mut outputs = pool_cells(programs, pool, next)?;
    let data = programs.position.data("PositionState", &quote.position.fields_with_fees(account))?;
    outputs.push((quote.predecessors[3].output.clone(), data.into()));
    for (asset, quantity) in payout.into_iter().enumerate() {
        let payment = if quantity == 0 {
            cell(node.owner(wallet.key), None, vec![])
        } else {
            token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, quantity)?
        };
        outputs.push(payment);
    }
    let mut inputs = points.to_vec();
    inputs.push(wallet.funding()?);
    ensure!(quote.freshness(&node.rpc)? == QuoteFreshness::Current, "Position fee snapshot changed before signing");
    let collected = position_transaction(
        node,
        programs,
        wallet,
        &inputs,
        outputs,
        &quote.proof,
        (range_recipe::PositionOperation::Collect, label, 4352, 1280),
    )?;
    live.cells[..3].clone_from_slice(&collected[..3]);
    if live.cells[3] == position.point {
        live.cells[3] = collected[3].clone();
        live.account = account;
    }
    live.balances = next;
    let after = quote_position_fees(node, programs, pool, &position.script)?;
    ensure!(
        after.accrued == account
            && after.balances == next
            && after.predecessors.each_ref().map(|cell| cell.out_point.clone()) == collected[..4]
            && after.cell_recovery.resumed_from == Some(quote.cell_recovery.selected)
            && after.tick_recovery.resumed_from == Some(quote.cell_recovery.selected)
            && matches!(quote.freshness(&node.rpc)?, QuoteFreshness::TipChanged(_)),
        "Position fee quote did not follow the committed successor or invalidate its predecessor"
    );
    let evidence = json!({
        "owner":prefixed(&position.opening.owner), "position_type":prefixed(&script_hash(&position.script)),
        "position_out_point":prefixed(collected[3].as_slice()),"fees":payout,"available":expected,"remaining":account.owed,
        "fraction_q64":account.fraction,"range":quote.position.boundaries,"root":prefixed(&quote.balances.root),
        "liquidity":quote.position.liquidity,"proof_bytes":quote.proof.len(),
        "predecessors":quote.predecessors.each_ref().map(|cell|prefixed(cell.out_point.as_slice())),
        "successors":after.predecessors.each_ref().map(|cell|prefixed(cell.out_point.as_slice())),
        "quote_block":prefixed(&quote.origin.tip),"quote_height":quote.origin.height,"successor_height":after.origin.height,
        "resumed_cell_index":after.cell_recovery.resumed_from.is_some(),"resumed_tick_index":after.tick_recovery.resumed_from.is_some(),
        "previous_quote_stale":true,"overcollection_rejected_before_signing":true,
    });
    node.records.last_mut().context("missing committed Position fee collection")?["position_fee_quote"] = evidence.clone();
    Ok((Position { opening: quote.position, script: position.script.clone(), account, point: collected[3].clone() }, evidence))
}

pub(super) fn position_transaction(
    node: &mut Backend,
    programs: &Programs,
    wallet: &Wallet,
    inputs: &[packed::OutPoint],
    mut outputs: Vec<Cell>,
    proof: &[u8],
    (operation, label, tx_limit, witness_limit): (range_recipe::PositionOperation, &str, usize, usize),
) -> Result<Vec<packed::OutPoint>> {
    let expected = outputs.clone();
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    let candidate = range_recipe::position_transition(node, programs, wallet.key, operation, inputs, &expected, proof)?;
    let witnesses = range_recipe::position_witnesses(programs, [0, 0], 3, proof)?;
    let reference = node.build(inputs, outputs, expected.len(), witnesses)?;
    let budget = CommitBudget { cycles: 5_000_000, transaction_bytes: tx_limit, witness_bytes: witness_limit };
    let points = range_recipe::submit(node, programs, candidate, &reference, label, budget)?;
    for (point, cell) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == cell, "committed position transaction differs from SDK output");
    }
    Ok(points)
}
