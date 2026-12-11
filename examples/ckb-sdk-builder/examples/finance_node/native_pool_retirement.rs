//! Retire the live pool and verify the original signed replay after rollback.

use super::super::backend::{prefixed, FEE};
use super::*;
use cellscript::runtime_errors::CellScriptRuntimeError::{AssertionFailed, ScriptRoleMismatch};
use ckb_types::core::Capacity;
use std::{collections::BTreeMap, path::Path};

#[path = "native_pool_retirement_recipe.rs"]
mod recipe;

const DRAIN: u64 = 16;
const RELEASE: u64 = 17;
const ATOMIC: u64 = 18;

#[derive(Clone, Copy)]
pub(crate) enum Design {
    Staged,
    Atomic,
}

impl Design {
    pub(crate) fn lane(self) -> &'static str {
        match self {
            Self::Staged => "native-pool-retirement",
            Self::Atomic => "native-pool-atomic-retirement",
        }
    }
}

pub(crate) fn run(node: &mut Backend, root: &Path, cellc: &Path, hashes: &mut BTreeMap<String, String>, design: Design) -> Result<()> {
    let atomic = matches!(design, Design::Atomic);
    let [operator, foreign] = [node.key_labels[0], node.key_labels[1]];
    let deployment = Programs::compile_retirable_native(root, cellc, node, operator, atomic)?;
    for program in deployment.all() {
        hashes.insert(program.name.clone(), prefixed(&ckb_hash::blake2b_256(program.code())));
    }
    let installed = programs(&deployment);
    let retirement_groups = if atomic { &installed[1..] } else { &installed[4..] };
    let [mut owner, mut trader] = protocol::deploy_and_fund(node, &installed, [(operator, 12), (foreign, 3)])?;
    let token = fund_wallets(node, &deployment.asset, &mut owner, &mut trader)?;
    let (mut pool, genesis) = initialise_candidate(node, &deployment, token, &mut owner, false)?;
    let open = node.build(&genesis.inputs, genesis.outputs, 7, genesis.witnesses)?;
    let opened = genesis_recipe(
        node,
        Entries { controller: (&deployment.pool, &pool.cells.controller), lp: (&deployment.lp, &pool.cells.lp) },
        open,
    )?
    .submit(node, &installed, "native-retirement-open", &BUDGET)?;
    pool.observe(node, &opened, pool.state, 0)?;
    owner.lp = Some(opened[5].clone());
    let minimum = opened[6].clone();
    let public_shares = protocol::value(node, &opened[5])?;
    let owner_lock = node.owner(operator);
    let wallet = || cell(owner_lock.clone(), None, vec![]);
    let release_funding = owner.funding()?;
    let mut drain_funding = vec![owner.funding()?, owner.funding()?, owner.funding()?];
    if atomic {
        drain_funding.push(release_funding.clone());
    }
    let mode = if atomic { ATOMIC } else { DRAIN };
    let payout_index = usize::from(!atomic);
    let refund_index = payout_index + 1;
    let release_entry = protocol::witness(&deployment, node, RELEASE, 0, FEE.into(), 0, 0, 0, 0, operator)?;
    let drain_entry = protocol::witness(&deployment, node, mode, 0, FEE.into(), 0, 0, 0, 0, operator)?;
    let original = node.build(&[pool.points[0].clone(), release_funding.clone()], vec![wallet()], 0, vec![release_entry.clone()])?;
    node.reject(&original, &deployment.pool, "native-retirement-reject-live-release", AssertionFailed as i64)?;
    let inputs = |pool: &Pool| [&pool.points[..], std::slice::from_ref(&minimum), drain_funding.as_slice()].concat();
    let original = node.build(
        &inputs(&pool),
        drain_outputs(node, &deployment, &pool, operator, atomic)?,
        refund_index,
        vec![drain_entry.clone()],
    )?;
    node.reject_one_of(&original, retirement_groups, "native-retirement-reject-public-lp-outstanding", AssertionFailed as i64)?;
    liquidity(node, &deployment, &mut pool, &mut owner, LiquidityChange::Withdraw { shares: public_shares, minimum: [1, 1] }, false)?;
    ensure!(owner.lp.is_none() && pool.state.total_lp == quote::LOCKED_MINIMUM, "public LP remains");

    let inputs = inputs(&pool);
    let outputs = drain_outputs(node, &deployment, &pool, operator, atomic)?;
    let mut redirected = outputs.clone();
    redirected[payout_index].0 = redirected[payout_index].0.clone().as_builder().lock(node.owner(foreign)).build();
    let wrong = node.build(&inputs, redirected, refund_index, vec![drain_entry.clone()])?;
    node.reject(&wrong, &deployment.pool, "native-retirement-reject-token-redirect", ScriptRoleMismatch as i64)?;
    let mut redirected = outputs.clone();
    redirected[refund_index] = cell(node.owner(foreign), None, vec![]);
    let wrong = node.build(&inputs, redirected, refund_index, vec![drain_entry.clone()])?;
    node.reject(&wrong, &deployment.pool, "native-retirement-reject-capacity-redirect", ScriptRoleMismatch as i64)?;
    let mut substituted = inputs.clone();
    substituted[4] = trader.funding()?;
    let wrong = node.build(&substituted, outputs.clone(), refund_index, vec![drain_entry.clone()])?;
    node.reject_one_of(&wrong, retirement_groups, "native-retirement-reject-foreign-fee-funding", ScriptRoleMismatch as i64)?;
    let wrong_entry = protocol::witness(&deployment, node, mode, 0, u128::from(FEE) - 1, 0, 0, 0, 0, operator)?;
    let wrong = node.build(&inputs, outputs.clone(), refund_index, vec![wrong_entry])?;
    node.reject(&wrong, &deployment.pool, "native-retirement-reject-mismatched-fee", AssertionFailed as i64)?;

    let native = pool.native(node)?;
    let state_capacity = capacity(&node.live[&pool.points[0]]);
    let token_storage = capacity(&node.live[&pool.points[2]]);
    let minimum_storage = capacity(&node.live[&minimum]);
    let payout_storage = capacity(&outputs[payout_index]);
    let funding = drain_funding.iter().map(|point| capacity(&node.live[point])).sum::<u64>();
    let deposit = if atomic { state_capacity } else { 0 };
    let refund_capacity =
        funding + native.tradable() + native.physical().occupied + token_storage + minimum_storage + deposit - payout_storage - FEE;
    let before_tip = node.rpc.get_tip_header()?;
    let mut prior = inputs.clone();
    if !atomic {
        prior.push(release_funding.clone());
    }
    let prior_cells = prior.iter().map(|point| node.refresh(point)).collect::<Result<Vec<_>>>()?;
    let drain = node.build(&inputs, outputs, refund_index, vec![drain_entry])?;
    let drain = recipe::drain(node, &deployment, &pool, design, drain)?.submit_for_replay(
        node,
        &installed,
        "native-retirement-drain",
        &BUDGET,
    )?;
    let drain_block = last_block(node)?;
    ensure!(
        capacity(&node.refresh(&drain.points[refund_index])?) == refund_capacity,
        "drain refund differs from the independent capacity budget"
    );
    ensure!(protocol::value(node, &drain.points[payout_index])? == pool.state.reserve_b, "retirement token inventory differs");
    for point in &inputs {
        require_spent(node, point)?;
    }

    let release = if atomic {
        None
    } else {
        let release_capacity = capacity(&node.live[&release_funding]) + state_capacity - FEE;
        let transaction = node.build(&[drain.points[0].clone(), release_funding], vec![wallet()], 0, vec![release_entry])?;
        let released = recipe::release(node, &deployment, &pool, transaction)?.submit_for_replay(
            node,
            &installed,
            "native-retirement-release",
            &BUDGET,
        )?;
        let block = last_block(node)?;
        ensure!(capacity(&node.refresh(&released.points[0])?) == release_capacity, "state deposit refund differs");
        require_spent(node, &drain.points[0])?;
        Some((released, block, release_capacity))
    };

    node.node.rpc("truncate", vec![json!(before_tip.hash)])?;
    for phase in [&drain].into_iter().chain(release.as_ref().map(|(released, _, _)| released)) {
        let hash = prefixed(phase.signed.hash().as_slice());
        let observed = node.node.rpc("get_transaction", vec![json!(hash)])?;
        ensure!(observed["tx_status"]["status"] != "committed", "a rolled back retirement transaction is still committed");
        for point in &phase.points {
            require_spent(node, point)?;
            node.live.remove(point);
        }
    }
    let restored = prior.iter().map(|point| node.refresh(point)).collect::<Result<Vec<_>>>()?;
    ensure!(restored == prior_cells, "rollback did not restore exact pool, minimum and funding Cells");
    node.node.rpc("generate_block", vec![])?;
    let re_drained = drain.reinclude(node, "native-retirement-reinclude-drain", &BUDGET)?;
    let drain_reincluded = last_block(node)?;
    ensure!(re_drained == drain.points && drain_block != drain_reincluded, "drain re-inclusion differs");
    let release_reincluded = if let Some((released, block, _)) = &release {
        let repeated = released.reinclude(node, "native-retirement-reinclude-release", &BUDGET)?;
        let repeated_block = last_block(node)?;
        ensure!(repeated == released.points && repeated_block != *block, "release re-inclusion differs");
        require_spent(node, &drain.points[0])?;
        Some(repeated_block)
    } else {
        None
    };
    for point in &prior {
        require_spent(node, point)?;
    }
    node.records.push(json!({
        "case":"native-retirement-reconciliation","status":"matched","restored_input_count":restored.len(),
        "original":{"drain_block_hash":drain_block,"release_block_hash":release.as_ref().map(|(_, block, _)| block)},
        "reincluded":{"drain_block_hash":drain_reincluded,"release_block_hash":release_reincluded},
        "native_principal_shannons":native.tradable(),"token_base_units":pool.state.reserve_b,
        "minimum_lp_burned":quote::LOCKED_MINIMUM,"native_reserve_occupied_shannons":native.physical().occupied,
        "token_reserve_capacity_shannons":token_storage,"minimum_share_capacity_shannons":minimum_storage,
        "token_payout_occupied_shannons":payout_storage,"marker_capacity_shannons":if atomic {0} else {state_capacity},
        "state_capacity_shannons":state_capacity,"drain_funding_shannons":funding,"drain_refund_shannons":refund_capacity,
        "release_refund_shannons":release.as_ref().map(|(_, _, capacity)| capacity),
        "fee_per_transaction_shannons":FEE,"final_state_absent":true
    }));
    Ok(())
}

fn drain_outputs(node: &Backend, programs: &Programs, pool: &Pool, owner: u8, atomic: bool) -> Result<Vec<Cell>> {
    let mut outputs = Vec::new();
    if !atomic {
        let zero = PoolState { reserve_a: 0, reserve_b: 0, total_lp: 0, fee_bps: pool.state.fee_bps };
        let marker = programs.pool.data("PoolState", &pool.cells.state_fields(zero, pool.revision + 1))?;
        outputs.push((node.live[&pool.points[0]].0.clone(), Bytes::from(marker)));
    }
    let mut payout = protocol::token_cell(&programs.asset, node, &pool.cells.token, owner, pool.state.reserve_b)?;
    payout.0 = payout.0.clone().as_builder().capacity(payout.0.occupied_capacity(Capacity::bytes(payout.1.len())?)?.as_u64()).build();
    outputs.extend([payout, cell(node.owner(owner), None, vec![])]);
    Ok(outputs)
}

fn capacity(cell: &Cell) -> u64 {
    cell.0.capacity().into()
}

fn last_block(node: &Backend) -> Result<String> {
    let record = node.records.last().context("missing retirement transaction report")?;
    Ok(record["commitment"]["block_hash"].as_str().context("missing retirement commitment block")?.to_owned())
}

fn require_spent(node: &Backend, point: &packed::OutPoint) -> Result<()> {
    let result = node.node.rpc(
        "get_live_cell",
        vec![json!({"tx_hash":prefixed(point.tx_hash().as_slice()),"index":format!("0x{:x}",u32::from(point.index()))}), json!(false)],
    )?;
    ensure!(matches!(result["status"].as_str(), Some("unknown" | "dead")), "unexpected live Cell {result}");
    Ok(())
}
