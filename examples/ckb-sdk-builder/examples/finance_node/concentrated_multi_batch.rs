//! Compare receipt architectures on the same two-pool signed transcript.

use super::*;
use crate::{
    concentrated_multi_batch::{self as batch, Action, Market, Operation},
    concentrated_settlement::{receipt_script, STEPS},
};

const BUDGET: CommitBudget = CommitBudget { cycles: 28_000_000, transaction_bytes: 20_480, witness_bytes: 13_312 };

pub(crate) fn run(node: &mut Backend, programs: &Programs) -> Result<Value> {
    let keys: [u8; 4] = node.key_labels.as_slice().try_into().context("expected four fixture signers")?;
    let funding = [14, 2, 2, 0];
    let [mut trader, mut issuer_b, mut issuer_c, _] =
        deploy_and_fund(node, &programs.all(), std::array::from_fn(|index| (keys[index], funding[index])))?;
    let mut assets = [
        issue_asset(&programs.asset, node, keys[0], keys[0], trader.funding()?, "multi-batch-issue-asset-first")?,
        issue_asset(&programs.asset, node, keys[1], keys[0], issuer_b.funding()?, "multi-batch-issue-asset-second")?,
        issue_asset(&programs.asset, node, keys[2], keys[0], issuer_c.funding()?, "multi-batch-issue-asset-third")?,
    ];
    assets.sort_by_key(|(script, _)| script_hash(script));
    let [(a, a_funding), (b, b_funding), (c, c_funding)] = assets;
    let holding = value(node, &b_funding)?;
    let half = holding / 2;
    let locks = keys.map(|key| node.owner(key));
    let split = node.build(
        &[b_funding, trader.funding()?],
        vec![
            token_cell(&programs.asset, node, &b, keys[0], half)?,
            token_cell(&programs.asset, node, &b, keys[0], holding - half)?,
            cell(locks[0].clone(), None, vec![]),
        ],
        2,
        vec![],
    )?;
    let (signed, admission) = submit_with_budget(node, programs, &split, BUDGET)?;
    let split = node.complete_submitted(&signed, "multi-batch-split-shared-asset", admission)?;
    let key = |assets, fee| PoolKey {
        assets,
        network: node.network_domain,
        deployment: programs.settlement().committed,
        fee,
        fee_policy: None,
        spacing: 60,
    };
    let first_key = key([a.clone(), b.clone()], 30);
    let second_key = key([b.clone(), c.clone()], 65);
    let pools = [
        genesis_from_assets(node, programs, &mut trader, 0, first_key, [a_funding, split[0].clone()], "multi-batch-open-first-pool")?,
        genesis_from_assets(
            node,
            programs,
            &mut trader,
            0,
            second_key,
            [split[1].clone(), c_funding],
            "multi-batch-open-second-pool",
        )?,
    ];
    let layout = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing pool layout")?;
    let mut open = |pool: &Pool, label| {
        let initial = [
            pool.state.clone(),
            packed::OutPoint::new(pool.state.tx_hash(), 1),
            packed::OutPoint::new(pool.state.tx_hash(), 2),
            pool.assets[0].clone(),
            pool.assets[1].clone(),
        ];
        open_position(node, programs, pool, &mut trader, &initial, &layout, label)
    };
    let positions = [open(&pools[0], "multi-batch-fund-first-range")?, open(&pools[1], "multi-batch-fund-second-range")?];
    let snapshots = [
        observe_ticks(node, programs, &pools[0], current_tip(node)?, TickRead::Cold)?,
        observe_ticks(node, programs, &pools[1], current_tip(node)?, TickRead::Cold)?,
    ];
    let markets = || -> Result<Vec<_>> {
        pools
            .iter()
            .zip(&positions)
            .zip(&snapshots)
            .map(|((pool, position), snapshot)| {
                ensure!(snapshot.state == position.cells[0], "multi-pool predecessor changed");
                let pool_hash = script_hash(&pool.identity);
                let index = TickIndex::reconstruct(pool_hash, snapshot.balances.root, snapshot.index.initialized())
                    .map_err(|error| anyhow::anyhow!("multi-batch tick index: {error:?}"))?;
                Ok(Market {
                    pool: pool_hash,
                    assets: pool.key.assets.each_ref().map(script_hash),
                    fee: pool.key.fee,
                    balances: snapshot.balances,
                    index,
                })
            })
            .collect()
    };

    let opening = vec![
        vec![value(node, &positions[0].funding_cells[0])?, 0, 0],
        vec![0; 3],
        vec![0; 3],
        vec![
            0,
            value(node, &positions[0].funding_cells[1])? + value(node, &positions[1].funding_cells[0])?,
            value(node, &positions[1].funding_cells[1])?,
        ],
    ];
    let assets = [a, b, c];
    let wallet_cells = |node: &Backend, balances: &[Vec<u128>]| -> Result<Vec<Cell>> {
        let mut outputs = Vec::new();
        for ((key, lock), wallet) in keys.into_iter().zip(&locks).zip(balances) {
            for (asset, amount) in assets.iter().zip(wallet) {
                let (typed, data) = token_cell(&programs.asset, node, asset, key, (*amount).max(1))?;
                outputs.push(if *amount == 0 {
                    let (output, data) = cell(lock.clone(), None, vec![]);
                    (output.as_builder().capacity(typed.capacity()).build(), data)
                } else {
                    (typed, data)
                });
            }
        }
        Ok(outputs)
    };
    let mut wallets = wallet_cells(node, &opening)?;
    let wallet_count = wallets.len();
    wallets.push(cell(locks[0].clone(), None, vec![]));
    let mut seed_inputs = positions.iter().flat_map(|position| position.funding_cells.clone()).collect::<Vec<_>>();
    seed_inputs.push(trader.funding()?);
    seed_inputs.push(trader.funding()?);
    let seed = node.build(&seed_inputs, wallets, wallet_count, vec![])?;
    let (signed, admission) = submit_with_budget(node, programs, &seed, BUDGET)?;
    let seed = node.complete_submitted(&signed, "multi-batch-fund-wallets", admission)?;

    let swap = |pool: usize, direction, amount, tick| Action::Swap {
        pool,
        request: Request {
            direction,
            amount,
            price_limit: range::price_at_tick(tick).expect("fixture tick"),
            fee_bps: pools[pool].key.fee,
            step_limit: STEPS,
        },
    };
    let operations = [
        Operation { owner: 0, action: swap(0, Direction::AToB, Amount::ExactOutput { output: 20, maximum_input: 40 }, 4050) },
        Operation { owner: 0, action: Action::Pay { recipient: 1, asset: 1, amount: 12 } },
        Operation { owner: 1, action: swap(1, Direction::AToB, Amount::ExactOutput { output: 7, maximum_input: 12 }, 4050) },
        Operation { owner: 1, action: Action::Pay { recipient: 2, asset: 2, amount: 5 } },
        Operation { owner: 2, action: swap(1, Direction::BToA, Amount::ExactInput { gross: 5, minimum_output: 2 }, 4130) },
        Operation { owner: 2, action: Action::Pay { recipient: 3, asset: 1, amount: 1 } },
        Operation { owner: 3, action: Action::Forfeit { pool: 0, side: 1, amount: 1 } },
        Operation { owner: 1, action: Action::Donate { pool: 1, amounts: [0, 1] } },
    ];
    let plan = batch::prepare(markets()?, opening.clone(), &operations).context("unquotable multi-pool settlement")?;
    let mut early = operations;
    early.swap(0, 1);
    ensure!(batch::prepare(markets()?, opening.clone(), &early).is_none(), "multi-pool quote accepted future credit");

    let mut outputs = Vec::new();
    let receipt_code = programs.swap.script(&[]).code_hash();
    for (index, market) in plan.markets.iter().enumerate() {
        outputs.extend(pool_cells(programs, &pools[index], market.balances)?);
        outputs.push(cell(
            locks[0].clone(),
            Some(receipt_script(market.pool, &positions[index].cells[0], receipt_code.clone())),
            programs
                .swap
                .data("SwapReceipt", &batch::receipt_fields(market.pool, script_hash(&locks[0]), opening.len(), operations.len()))?,
        ));
    }
    outputs.extend(wallet_cells(node, &plan.closing)?);
    let expected = outputs.clone();
    outputs.push(cell(locks[0].clone(), None, vec![]));
    let mut inputs = positions.iter().flat_map(|position| position.cells[..3].iter().cloned()).collect::<Vec<_>>();
    inputs.extend(seed);
    let build = |node: &Backend, outputs: Vec<Cell>, proof: &[u8]| -> Result<TransactionView> {
        let mut witnesses = vec![packed::WitnessArgs::default(); outputs.len()];
        for index in 0..pools.len() {
            witnesses[3 * index] = programs.pool.witness(&[Arg::U64(3 * index as u64), Arg::U64(4 * index as u64)])?;
        }
        witnesses.push(packed::WitnessArgs::new_builder().output_type(Some(Bytes::copy_from_slice(proof)).pack()).build());
        node.build(&inputs, outputs, expected.len(), witnesses)
    };
    let table = batch::HEADER_BYTES + 3 * 32 + pools.len() * 16 + opening.len() * 3 * 16;
    let mut early = plan.tape.clone();
    let (a, b) = early[table..table + 2 * batch::ROW_BYTES].split_at_mut(batch::ROW_BYTES);
    a.swap_with_slice(b);
    node.reject(&build(node, outputs.clone(), &early)?, &programs.swap, "multi-batch-rejects-future-credit", 5)?;
    let mut bad_peer = outputs.clone();
    let mut data = bad_peer[7].1.to_vec();
    data[32..64].copy_from_slice(&script_hash(&locks[1]));
    bad_peer[7].1 = data.into();
    node.reject(&build(node, bad_peer, &plan.tape)?, &programs.swap, "multi-batch-rejects-peer-statement", 5)?;
    let mut bad_curve = plan.tape.clone();
    let tick = table + 2 * batch::ROW_BYTES + 64;
    let closing = u64::from_le_bytes(bad_curve[tick..tick + 8].try_into()?);
    bad_curve[tick..tick + 8].copy_from_slice(&(closing + 1).to_le_bytes());
    node.reject(&build(node, outputs.clone(), &bad_curve)?, &programs.swap, "multi-batch-rejects-peer-curve", 5)?;

    let candidate = build(node, outputs, &plan.tape)?;
    let (signed, admission) = submit_with_budget(node, programs, &candidate, BUDGET)?;
    let points = node.complete_submitted(&signed, "multi-batch-settle-two-pools", admission)?;
    for (point, output) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == output, "committed multi-pool Cell differs from signed transaction");
    }
    let mut pool_states = Vec::new();
    for (index, market) in plan.markets.into_iter().enumerate() {
        let observed = observe_ticks(node, programs, &pools[index], current_tip(node)?, TickRead::Cold)?;
        ensure!(
            observed.state == points[4 * index]
                && observed.balances == market.balances
                && observed.index.initialized().eq(market.index.initialized()),
            "committed pool differs from ordered replay"
        );
        pool_states.push(json!({"price": observed.balances.price,"tick":observed.balances.tick,"revision":observed.balances.revision,
            "principal":observed.balances.principal,"lp":observed.balances.position_fees,"surplus":observed.balances.surplus}));
    }
    Ok(json!({"operations":operations.len(),"opening_wallets":opening,"closing_wallets":plan.closing,"pool_states":pool_states}))
}
