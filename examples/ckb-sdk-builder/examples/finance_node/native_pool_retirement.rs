//! Retire the live pool and verify the original signed replay after rollback.

use super::super::backend::{prefixed, FEE};
use super::*;
use cellscript::runtime_errors::CellScriptRuntimeError::{AssertionFailed, ScriptRoleMismatch};
use ckb_types::core::Capacity;
use std::{collections::BTreeMap, path::Path};

const DRAIN: u64 = 16;
const RELEASE: u64 = 17;

pub(crate) fn run(node: &mut Backend, root: &Path, cellc: &Path, hashes: &mut BTreeMap<String, String>) -> Result<()> {
    let [operator, foreign] = [node.key_labels[0], node.key_labels[1]];
    let deployment = Programs::compile_retirable_native(root, cellc, node, operator)?;
    for program in deployment.all() {
        hashes.insert(program.name.clone(), prefixed(&ckb_hash::blake2b_256(program.code())));
    }
    let installed = programs(&deployment);
    let [mut owner, mut trader] = protocol::deploy_and_fund(node, &installed, [(operator, 12), (foreign, 3)])?;
    let token = fund_wallets(node, &deployment.asset, &mut owner, &mut trader)?;
    let (mut pool, genesis) = initialise_candidate(node, &deployment, token, &mut owner, false)?;
    let open = node.build(&genesis.inputs, genesis.outputs, 7, genesis.witnesses)?;
    let opened = submit_checked(node, &installed, &open, "native-retirement-open")?;
    pool.observe(node, &opened, pool.state, 0)?;
    owner.lp = Some(opened[5].clone());
    let minimum = opened[6].clone();
    let public_shares = protocol::value(node, &opened[5])?;
    let owner_lock = node.owner(operator);
    let wallet = || cell(owner_lock.clone(), None, vec![]);
    let release_funding = owner.funding()?;
    let drain_funding = [owner.funding()?, owner.funding()?, owner.funding()?, owner.funding()?];
    let release_entry = protocol::witness(&deployment, node, RELEASE, 0, FEE.into(), 0, 0, 0, 0, operator)?;
    let drain_entry = protocol::witness(&deployment, node, DRAIN, 0, FEE.into(), 0, 0, 0, 0, operator)?;
    let original = node.build(&[pool.points[0].clone(), release_funding.clone()], vec![wallet()], 0, vec![release_entry.clone()])?;
    node.reject(&original, &deployment.pool, "native-retirement-reject-live-release", AssertionFailed as i64)?;
    let inputs = |pool: &Pool| [&pool.points[..], std::slice::from_ref(&minimum), &drain_funding].concat();
    let original = node.build(&inputs(&pool), drain_outputs(node, &deployment, &pool, operator)?, 2, vec![drain_entry.clone()])?;
    node.reject(&original, &deployment.pool, "native-retirement-reject-public-lp-outstanding", AssertionFailed as i64)?;
    liquidity(node, &deployment, &mut pool, &mut owner, LiquidityChange::Withdraw { shares: public_shares, minimum: [1, 1] }, false)?;
    ensure!(owner.lp.is_none() && pool.state.total_lp == quote::LOCKED_MINIMUM, "public LP remains");

    let inputs = inputs(&pool);
    let outputs = drain_outputs(node, &deployment, &pool, operator)?;
    let mut redirected = outputs.clone();
    redirected[1].0 = redirected[1].0.clone().as_builder().lock(node.owner(foreign)).build();
    let wrong = node.build(&inputs, redirected, 2, vec![drain_entry.clone()])?;
    node.reject(&wrong, &deployment.pool, "native-retirement-reject-token-redirect", ScriptRoleMismatch as i64)?;
    let mut redirected = outputs.clone();
    redirected[2] = cell(node.owner(foreign), None, vec![]);
    let wrong = node.build(&inputs, redirected, 2, vec![drain_entry.clone()])?;
    node.reject(&wrong, &deployment.pool, "native-retirement-reject-capacity-redirect", ScriptRoleMismatch as i64)?;
    let mut substituted = inputs.clone();
    substituted[4] = trader.funding()?;
    let wrong = node.build(&substituted, outputs.clone(), 2, vec![drain_entry.clone()])?;
    node.reject(&wrong, &deployment.pool, "native-retirement-reject-foreign-fee-funding", ScriptRoleMismatch as i64)?;
    let wrong_entry = protocol::witness(&deployment, node, DRAIN, 0, u128::from(FEE) - 1, 0, 0, 0, 0, operator)?;
    let wrong = node.build(&inputs, outputs.clone(), 2, vec![wrong_entry])?;
    node.reject(&wrong, &deployment.pool, "native-retirement-reject-mismatched-fee", AssertionFailed as i64)?;

    let native = pool.native(node)?;
    let marker_capacity = capacity(&outputs[0]);
    let token_storage = capacity(&node.live[&pool.points[2]]);
    let minimum_storage = capacity(&node.live[&minimum]);
    let payout_storage = capacity(&outputs[1]);
    let funding = drain_funding.iter().map(|point| capacity(&node.live[point])).sum::<u64>();
    let refund_capacity =
        funding + native.tradable() + native.physical().occupied + token_storage + minimum_storage - payout_storage - FEE;
    let release_capacity = capacity(&node.live[&release_funding]) + marker_capacity - FEE;
    let before_tip = node.rpc.get_tip_header()?;
    let prior = inputs.iter().chain([&release_funding]).cloned().collect::<Vec<_>>();
    let prior_cells = prior.iter().map(|point| node.refresh(point)).collect::<Result<Vec<_>>>()?;
    let drain = node.build(&inputs, outputs, 2, vec![drain_entry])?;
    let drained = submit_checked(node, &installed, &drain, "native-retirement-drain")?;
    let (drain_signed, drain_block) = last_commit(node)?;
    ensure!(capacity(&node.refresh(&drained[2])?) == refund_capacity, "drain refund differs from the independent capacity budget");
    ensure!(protocol::value(node, &drained[1])? == pool.state.reserve_b, "retirement token inventory differs");
    for point in &inputs {
        require_spent(node, point)?;
    }

    let release = node.build(&[drained[0].clone(), release_funding], vec![wallet()], 0, vec![release_entry])?;
    let released = submit_checked(node, &installed, &release, "native-retirement-release")?;
    let (release_signed, release_block) = last_commit(node)?;
    ensure!(capacity(&node.refresh(&released[0])?) == release_capacity, "state deposit refund differs");
    require_spent(node, &drained[0])?;

    node.node.rpc("truncate", vec![json!(before_tip.hash)])?;
    for (tx, outputs) in [(&drain_signed, &drained), (&release_signed, &released)] {
        let hash = prefixed(tx.hash().as_slice());
        let observed = node.node.rpc("get_transaction", vec![json!(hash)])?;
        ensure!(observed["tx_status"]["status"] != "committed", "a rolled back retirement transaction is still committed");
        for point in outputs {
            require_spent(node, point)?;
            node.live.remove(point);
        }
    }
    let restored = prior.iter().map(|point| node.refresh(point)).collect::<Result<Vec<_>>>()?;
    ensure!(restored == prior_cells, "rollback did not restore exact pool, minimum and funding Cells");
    node.node.rpc("generate_block", vec![])?;
    let re_drained = node.commit_with_budget(&drain_signed, "native-retirement-reinclude-drain", Some(&BUDGET))?;
    let (_, drain_reincluded) = last_commit(node)?;
    let re_released = node.commit_with_budget(&release_signed, "native-retirement-reinclude-release", Some(&BUDGET))?;
    let (_, release_reincluded) = last_commit(node)?;
    ensure!(
        re_drained == drained && re_released == released && drain_block != drain_reincluded && release_block != release_reincluded,
        "retirement re-inclusion differs"
    );
    for point in prior.iter().chain([&drained[0]]) {
        require_spent(node, point)?;
    }
    node.records.push(json!({
        "case":"native-retirement-reconciliation","status":"matched","restored_input_count":restored.len(),
        "original":{"drain_block_hash":drain_block,"release_block_hash":release_block},
        "reincluded":{"drain_block_hash":drain_reincluded,"release_block_hash":release_reincluded},
        "native_principal_shannons":native.tradable(),"token_base_units":pool.state.reserve_b,
        "minimum_lp_burned":quote::LOCKED_MINIMUM,"native_reserve_occupied_shannons":native.physical().occupied,
        "token_reserve_capacity_shannons":token_storage,"minimum_share_capacity_shannons":minimum_storage,
        "token_payout_occupied_shannons":payout_storage,"marker_capacity_shannons":marker_capacity,
        "drain_funding_shannons":funding,"drain_refund_shannons":refund_capacity,"release_refund_shannons":release_capacity,
        "fee_per_transaction_shannons":FEE,"final_state_absent":true
    }));
    Ok(())
}

fn drain_outputs(node: &Backend, programs: &Programs, pool: &Pool, owner: u8) -> Result<Vec<Cell>> {
    let zero = PoolState { reserve_a: 0, reserve_b: 0, total_lp: 0, fee_bps: pool.state.fee_bps };
    let marker = programs.pool.data("PoolState", &pool.cells.state_fields(zero, pool.revision + 1))?;
    let marker = (node.live[&pool.points[0]].0.clone(), Bytes::from(marker));
    let mut payout = protocol::token_cell(&programs.asset, node, &pool.cells.token, owner, pool.state.reserve_b)?;
    payout.0 = payout.0.clone().as_builder().capacity(payout.0.occupied_capacity(Capacity::bytes(payout.1.len())?)?.as_u64()).build();
    Ok(vec![marker, payout, cell(node.owner(owner), None, vec![])])
}

fn capacity(cell: &Cell) -> u64 {
    cell.0.capacity().into()
}

fn last_commit(node: &Backend) -> Result<(TransactionView, String)> {
    let record = node.records.last().context("missing retirement transaction report")?;
    let transaction = record["transaction"].as_str().context("missing signed retirement bytes")?;
    let transaction = packed::Transaction::from_slice(&hex::decode(transaction.trim_start_matches("0x"))?)?.into_view();
    let block = record["commitment"]["block_hash"].as_str().context("missing retirement commitment block")?.to_owned();
    Ok((transaction, block))
}

fn require_spent(node: &Backend, point: &packed::OutPoint) -> Result<()> {
    let result = node.node.rpc(
        "get_live_cell",
        vec![json!({"tx_hash":prefixed(point.tx_hash().as_slice()),"index":format!("0x{:x}",u32::from(point.index()))}), json!(false)],
    )?;
    ensure!(matches!(result["status"].as_str(), Some("unknown" | "dead")), "unexpected live Cell {result}");
    Ok(())
}
