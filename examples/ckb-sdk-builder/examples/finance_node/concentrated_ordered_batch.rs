//! Exercise one signed reserve successor shared by four independently funded owners.

use super::*;
use crate::{
    concentrated_ordered_batch::{self as batch, Action, AssetSide, Operation},
    concentrated_settlement::{receipt_script, swap_witnesses, SwapWitness, STEPS},
};

const BUDGET: CommitBudget = CommitBudget { cycles: 16_000_000, transaction_bytes: 14_336, witness_bytes: 10_240 };

pub(crate) fn run(node: &mut Backend, programs: &Programs) -> Result<Value> {
    let keys: [u8; 4] = node.key_labels.as_slice().try_into().context("expected four fixture signers")?;
    let funding = [9, 2, 0, 0];
    let [mut trader, mut issuer, _, _] =
        deploy_and_fund(node, &programs.all(), std::array::from_fn(|index| (keys[index], funding[index])))?;
    let pool = genesis(node, programs, &mut trader, &mut issuer, 0, 30, 60)?;
    let initial = [
        pool.state.clone(),
        packed::OutPoint::new(pool.state.tx_hash(), 1),
        packed::OutPoint::new(pool.state.tx_hash(), 2),
        pool.assets[0].clone(),
        pool.assets[1].clone(),
    ];
    let layout = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing pool layout")?;
    let position = open_position(node, programs, &pool, &mut trader, &initial, &layout, "ordered-batch-open-position")?;
    let observed = observe_ticks(node, programs, &pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(observed.state == position.cells[0], "ordered batch has a stale pool predecessor");

    let locks = keys.map(|key| node.owner(key));
    let opening = [[0, value(node, &position.funding_cells[1])?], [0, 0], [0, 0], [value(node, &position.funding_cells[0])?, 0]];
    let wallet_cells = |node: &Backend, balances: &[[u128; 2]]| -> Result<Vec<Cell>> {
        let mut outputs = Vec::with_capacity(balances.len() * 2);
        for ((key, lock), wallet) in keys.into_iter().zip(&locks).zip(balances) {
            for (asset, amount) in pool.key.assets.iter().zip(wallet) {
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
    let mut seeded = wallet_cells(node, &opening)?;
    seeded.push(cell(locks[0].clone(), None, vec![]));
    let seed_inputs = [position.funding_cells[0].clone(), position.funding_cells[1].clone(), trader.funding()?];
    let seed = node.build(&seed_inputs, seeded, 8, vec![])?;
    let (signed, admission) = submit_with_budget(node, programs, &seed, BUDGET)?;
    let points = node.complete_submitted(&signed, "ordered-batch-fund-participants", admission)?;

    let request = |direction, amount, tick| Request {
        direction,
        amount,
        price_limit: range::price_at_tick(tick).expect("fixture tick"),
        fee_bps: pool.key.fee,
        step_limit: STEPS,
    };
    let operations = [
        Operation {
            owner: 0,
            action: Action::Swap(request(Direction::BToA, Amount::ExactOutput { output: 20, maximum_input: 40 }, 4130)),
        },
        Operation { owner: 0, action: Action::Pay { recipient: 1, asset: AssetSide::A, amount: 12 } },
        Operation {
            owner: 1,
            action: Action::Swap(request(Direction::AToB, Amount::ExactOutput { output: 7, maximum_input: 12 }, 4050)),
        },
        Operation { owner: 1, action: Action::Pay { recipient: 2, asset: AssetSide::B, amount: 5 } },
        Operation {
            owner: 2,
            action: Action::Swap(request(Direction::BToA, Amount::ExactInput { gross: 5, minimum_output: 2 }, 4130)),
        },
        Operation { owner: 2, action: Action::Pay { recipient: 3, asset: AssetSide::A, amount: 1 } },
        Operation { owner: 3, action: Action::Forfeit { asset: AssetSide::A, amount: 1 } },
        Operation { owner: 1, action: Action::Donate([0, 1]) },
    ];
    let pool_hash = script_hash(&pool.identity);
    let opening_index = || {
        TickIndex::reconstruct(pool_hash, observed.balances.root, observed.index.initialized())
            .map_err(|error| anyhow::anyhow!("ordered batch tick index: {error:?}"))
    };
    let prepare = |orders: &[Operation]| {
        Ok::<_, anyhow::Error>(batch::prepare(pool_hash, observed.balances, opening_index()?, pool.key.fee, &opening, orders))
    };
    let plan = prepare(&operations)?.context("cannot quote ordered wallet operations")?;
    let mut early = operations;
    early.swap(0, 1);
    ensure!(prepare(&early)?.is_none(), "ordered batch quote accepted proceeds from a future step");
    let outputs = |node: &Backend, plan: &batch::Execution, count| -> Result<Vec<Cell>> {
        let mut outputs = pool_cells(programs, &pool, plan.successor)?;
        outputs.push(cell(
            locks[0].clone(),
            Some(receipt_script(pool_hash, &position.cells[0], programs.swap.script(&[]).code_hash())),
            programs.swap.data("SwapReceipt", &batch::receipt_fields(pool_hash, script_hash(&locks[0]), opening.len(), count))?,
        ));
        outputs.extend(wallet_cells(node, &plan.closing)?);
        outputs.push(cell(locks[0].clone(), None, vec![]));
        Ok(outputs)
    };
    let expected = outputs(node, &plan, operations.len())?;
    let mut inputs = position.cells[..3].to_vec();
    inputs.extend_from_slice(&points[..9]);
    let coordinates = [Arg::U64(0), Arg::U64(0)];
    let construct = |node: &Backend, outputs: &[Cell], proof: &[u8]| -> Result<TransactionView> {
        let witness = SwapWitness {
            state_input: 0,
            state_output: 0,
            pool_entry: programs.pool.witness(&coordinates)?,
            receipt_entry: programs.swap.witness(&coordinates)?,
            range_entries: None,
            proof,
        };
        let witnesses = swap_witnesses([witness], inputs.len(), outputs.len())
            .map_err(|error| anyhow::anyhow!("ordered batch witnesses: {error:?}"))?;
        node.build(&inputs, outputs.to_vec(), outputs.len() - 1, witnesses)
    };
    let table = 8 + opening.len() * 32;
    let row = batch::OPERATION_BYTES;
    let operation_names = operations.map(|operation| match operation.action {
        Action::Swap(_) => "swap",
        Action::Pay { .. } => "pay",
        Action::Forfeit { .. } => "forfeit",
        Action::Donate(_) => "donate",
    });
    let single = prepare(&operations[..1])?.context("cannot quote a single pool operation")?;
    let double = prepare(&operations[..2])?.context("cannot quote a two-operation prefix")?;
    for (count, label, prefix) in
        [(1, "ordered-batch-admits-one-operation", &single), (2, "ordered-batch-admits-two-operations", &double)]
    {
        let candidate = construct(node, &outputs(node, prefix, count)?, &prefix.tape)?;
        let candidate = wallet_recipe::settle(
            node,
            programs,
            &operation_names[..count],
            wallet_recipe::WalletFunding::Sponsored(opening.len()),
            candidate,
        )?;
        let programs_for_bundle = programs.all();
        let prepared = candidate.prepare(node, &programs_for_bundle)?;
        let (signed, signing) = candidate.sign(node, &programs_for_bundle, &prepared)?;
        let acceptance = CkbSdkAcceptance::new(&node.rpc);
        let dry = acceptance.dry_run_signed_protocol_bundle(&signed, &prepared.materialization, &signing)?;
        let admitted = acceptance.test_signed_protocol_bundle(&signed, &prepared.materialization, &signing, &dry)?;
        BUDGET.check(&signed, dry.aggregate_cycles.max(admitted.tx_pool_cycles))?;
        let observations = inputs
            .iter()
            .map(|point| {
                let (output, data) = &node.live[point];
                json!({"out_point":prefixed(point.as_slice()),"output":prefixed(output.as_slice()),"data":prefixed(data)})
            })
            .collect::<Vec<_>>();
        let signed_hash = json!(prefixed(&ckb_hash::blake2b_256(signed.data().as_slice())));
        let recipe = candidate.recipe.evidence(&prepared.report["offline_report"]["bundle_hash"], &signed_hash);
        node.records.push(json!({"case":label,"status":"node-tx-pool-accepted",
        "transaction":prefixed(signed.data().as_slice()),"raw_transaction_hash":prefixed(signed.hash().as_slice()),
        "serialized_transaction_hash":signed_hash,"inputs":observations,"recipe":recipe,
        "node_admission":{"formal_bundle":prepared.report,"signing":signing,"signed_node_execution":dry,"tx_pool":admitted}}));
    }
    let mut unknown = plan.tape.clone();
    unknown[table..table + 8].copy_from_slice(&4u64.to_le_bytes());
    ensure!(
        batch::replay(pool_hash, observed.balances, opening_index()?, pool.key.fee, opening.len(), operations.len(), &unknown)
            .is_none(),
        "SDK accepted an unknown ordered command"
    );
    node.reject(&construct(node, &expected, &unknown)?, &programs.swap, "ordered-batch-rejects-unknown-command", 5)?;
    let mut over_limit = operations.to_vec();
    let half = Operation { owner: 0, action: Action::Pay { recipient: 1, asset: AssetSide::A, amount: 6 } };
    over_limit[1] = half;
    over_limit.insert(1, half);
    ensure!(prepare(&[])?.is_none() && prepare(&over_limit)?.is_none(), "SDK accepted an out-of-range command count");
    let empty = construct(node, &outputs(node, &single, 0)?, &single.tape[..table])?;
    node.reject(&empty, &programs.swap, "ordered-batch-rejects-zero-operations", 5)?;
    let mut nine = plan.tape.clone();
    let payment = table + row;
    nine[payment + 32..payment + 40].copy_from_slice(&6u64.to_le_bytes());
    let half = nine[payment..payment + row].to_vec();
    nine.splice(payment..payment, half);
    let nine = construct(node, &outputs(node, &plan, over_limit.len())?, &nine)?;
    node.reject(&nine, &programs.swap, "ordered-batch-rejects-nine-operations", 5)?;

    let mut early = plan.tape.clone();
    let (first, second) = early[table..table + 2 * row].split_at_mut(row);
    first.swap_with_slice(second);
    node.reject(&construct(node, &expected, &early)?, &programs.swap, "ordered-batch-rejects-future-credit", 5)?;
    let mut redirected = plan.tape.clone();
    let recipient = table + row + 24;
    redirected[recipient..recipient + 8].copy_from_slice(&3u64.to_le_bytes());
    node.reject(&construct(node, &expected, &redirected)?, &programs.swap, "ordered-batch-rejects-diverted-credit", 5)?;
    let mut invented = plan.tape.clone();
    invented[8..24].copy_from_slice(&20u128.to_le_bytes());
    node.reject(&construct(node, &expected, &invented)?, &programs.swap, "ordered-batch-rejects-invented-opening", 5)?;
    let mut excess = plan.tape.clone();
    let amount = table + 6 * row + 32;
    excess[amount..amount + 8].copy_from_slice(&2u64.to_le_bytes());
    node.reject(&construct(node, &expected, &excess)?, &programs.swap, "ordered-batch-rejects-excess-forfeiture", 5)?;

    let candidate = construct(node, &expected, &plan.tape)?;
    let candidate =
        wallet_recipe::settle(node, programs, &operation_names, wallet_recipe::WalletFunding::Sponsored(opening.len()), candidate)?;
    let points =
        range_recipe::submit(node, programs, candidate.recipe, &candidate.reference, "ordered-batch-settle-four-owners", BUDGET)?;
    for (point, output) in points.iter().zip(expected.into_iter().take(points.len() - 1)) {
        ensure!(node.refresh(point)? == output, "ordered batch committed different wallet or reserve Cells");
    }
    let replay = observe_ticks(node, programs, &pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(
        replay.state == points[0] && replay.balances == plan.successor && replay.index.initialized().eq(plan.index.initialized()),
        "signed batch and confirmed tick replay disagree"
    );
    Ok(json!({"opening_wallets":opening,"closing_wallets":plan.closing,"trades":plan.trades,
        "operations":operations.len(),"price":replay.balances.price,"tick":replay.balances.tick,
        "revision":replay.balances.revision,"principal":replay.balances.principal,"lp":replay.balances.position_fees,
        "surplus":replay.balances.surplus}))
}
