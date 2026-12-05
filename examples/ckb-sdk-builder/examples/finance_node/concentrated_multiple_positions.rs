use super::*;

const EARLY: [u64; 2] = [125, 250];
const LATE: [u64; 2] = [250, 500];
const PEER_FUNDING: u128 = 10_000;

struct Position {
    opening: PositionOpening,
    script: packed::Script,
    account: FeeAccount,
    point: packed::OutPoint,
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
    donate(node, programs, pool, live, first, LATE, "concentrated-with-two-position-owners")?;
    let first_payment = EARLY.map(|amount| 2 * u128::from(amount));
    let second_payment = EARLY.map(u128::from);
    let second = collect(node, programs, pool, live, peer, &second_position, (second_payment, "concentrated-collect-second-owner"))?;
    ensure!(
        node.refresh(&first_position.point)?.0.type_().to_opt() == Some(first_position.script.clone()),
        "collecting the second position changed the first"
    );
    let first = collect(node, programs, pool, live, first, &first_position, (first_payment, "concentrated-collect-first-owner"))?;
    ensure!(live.balances.position_fees == [1; 2], "shared fees did not preserve the earlier rounding residue");
    Ok(json!({"opening":opening, "early_donation":EARLY, "late_donation":LATE, "active_liquidity":live.balances.liquidity,
        "first":first, "second":second, "remaining_fee_inventory":live.balances.position_fees}))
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
        let change = value(node, &live.funding_cells[asset])?.checked_sub(u128::from(donation)).context("donor balance")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, change)?);
    }
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    let mut inputs = live.cells[..3].to_vec();
    inputs.extend(live.funding_cells.iter().cloned());
    inputs.push(wallet.funding()?);
    let tx = node.build(&inputs, outputs, 5, vec![programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])?])?;
    let (signed, admission) = submit(node, programs, &tx)?;
    let spent = node.complete_submitted(&signed, label, admission)?;
    live.cells[..3].clone_from_slice(&spent[..3]);
    live.funding_cells = [spent[3].clone(), spent[4].clone()];
    live.balances = next;
    Ok(())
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
    let created =
        position_transaction(node, programs, wallet, &inputs, outputs, &proof, ("concentrated-second-owner-mint", 4608, 1536))?;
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
    (expected, label): ([u128; 2], &str),
) -> Result<Value> {
    let prior = live.balances;
    let [lower, upper] = position.opening.boundaries;
    let range = TickRange::new(lower, upper, pool.key.spacing).context("invalid shared position bounds")?;
    let tree = TickIndex::reconstruct(position.opening.pool, prior.root, [lower, upper].into_iter().zip(live.ticks))
        .map_err(|error| anyhow::anyhow!("shared range collection root: {error:?}"))?;
    let inside = range
        .inside_growth(prior.tick, prior.growth, live.ticks[0].growth_outside, live.ticks[1].growth_outside)
        .context("invalid current inside growth")?;
    let (paid, account) =
        position.account.accrue(position.opening.liquidity, inside, prior.growth).context("shared-range accrual")?.quote_collection();
    ensure!(paid == expected, "owner's fee quote disagrees with the independent share");
    let [a, b] = std::array::from_fn(|i| prior.position_fees[i].checked_sub(paid[i]));
    let next = PoolBalances { position_fees: [a.context("A fees")?, b.context("B fees")?], revision: prior.revision + 1, ..prior };
    let mut outputs = pool_cells(programs, pool, next)?;
    let data = programs.position.data("PositionState", &position.opening.fields_with_fees(account))?;
    outputs.push(cell(node.owner(wallet.key), Some(position.script.clone()), data));
    for (asset, quantity) in paid.into_iter().enumerate() {
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, quantity)?);
    }
    let mut inputs = live.cells[..3].to_vec();
    inputs.extend([position.point.clone(), wallet.funding()?]);
    let proof = tree.position_fee_proof(range);
    let collected = position_transaction(node, programs, wallet, &inputs, outputs, &proof, (label, 4352, 1280))?;
    live.cells[..3].clone_from_slice(&collected[..3]);
    if live.cells[3] == position.point {
        live.cells[3] = collected[3].clone();
        live.account = account;
    }
    live.balances = next;
    Ok(json!({"owner":prefixed(&position.opening.owner), "position_out_point":prefixed(collected[3].as_slice()), "fees":paid}))
}

fn position_transaction(
    node: &mut Backend,
    programs: &Programs,
    wallet: &Wallet,
    inputs: &[packed::OutPoint],
    mut outputs: Vec<Cell>,
    proof: &[u8],
    (label, tx_limit, witness_limit): (&str, usize, usize),
) -> Result<Vec<packed::OutPoint>> {
    let expected = outputs.clone();
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    let coords = [Arg::U64(0), Arg::U64(0)];
    let witness = programs.pool.witness(&coords)?.as_builder().output_type(Some(Bytes::copy_from_slice(proof)).pack()).build();
    let tx = node.build(
        inputs,
        outputs,
        expected.len(),
        vec![witness, packed::WitnessArgs::default(), packed::WitnessArgs::default(), programs.position.witness(&coords)?],
    )?;
    let (signed, admission) = submit_with_limits(node, programs, &tx, tx_limit, witness_limit)?;
    let points = node.complete_submitted(&signed, label, admission)?;
    for (point, cell) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == cell, "committed position transaction differs from SDK output");
    }
    Ok(points)
}
