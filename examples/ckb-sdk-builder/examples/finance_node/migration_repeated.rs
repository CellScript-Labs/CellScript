//! Replay a same-pool migration over one set of actual Cell predecessors.

use super::super::liquidity_migration::{quote_same_pool, MigrationLimits, SamePoolPlan, MIGRATION_PLAN_BYTES};
use super::*;
use cellscript::runtime_errors::CellScriptRuntimeError;
use cellscript_ckb_adapter::CkbSdkAcceptance;
use ckb_types::bytes::Bytes;

const MODE: u64 = 13;
const BUDGET: CommitBudget = CommitBudget { cycles: 9_000_000, transaction_bytes: 4096, witness_bytes: 768 };
const LIMITS: MigrationLimits = MigrationLimits { maximum_fee: FEE, maximum_capacity_debit: 2 * CELL_CAPACITY + FEE };

fn candidate(
    node: &Backend,
    programs: &Programs,
    pool: &Pool,
    owner: &Wallet,
    funding: &packed::OutPoint,
    plan: &SamePoolPlan,
) -> Result<TransactionView> {
    ensure!(pool.points[0] == plan.predecessor, "same-pool migration must quote the current pool predecessor");
    let after = plan.candidates.steps.last().context("missing redeposit")?.after;
    let old_shares = owner.lp.as_ref().context("missing holder shares")?;
    let lock = node.owner(owner.key);
    let commitment = ckb_hash::blake2b_256(plan.witness);
    let mut outputs = vec![
        cell(
            pool.controller.clone(),
            Some(pool.identity.clone()),
            protocol::pool_data(programs, node, pool, after, pool.revision + 1)?,
        ),
        protocol::reserve(programs, pool, 0, after.reserve_a)?,
        protocol::reserve(programs, pool, 1, after.reserve_b)?,
        protocol::token(programs, node, &pool.assets[0], owner.key, plan.returned[0])?,
        protocol::token(programs, node, &pool.assets[1], owner.key, plan.returned[1])?,
        protocol::shares(programs, pool, lock.clone(), plan.closing_shares)?,
        cell(lock, None, commitment.to_vec()),
    ];
    for (index, input) in [0, 1, 2].into_iter().zip(&pool.points).chain([(5, old_shares)]) {
        outputs[index].0 = outputs[index].0.clone().as_builder().capacity(node.live[input].0.capacity()).build();
    }
    let mut inputs = pool.points.clone();
    inputs.extend([funding.clone(), old_shares.clone()]);
    let pool_witness = protocol::witness(programs, node, MODE, 0, 0, 0, 0, 0, 0, owner.key)?
        .as_builder()
        .output_type(Some(Bytes::copy_from_slice(&plan.witness)).pack())
        .build();
    node.build(
        &inputs,
        outputs,
        6,
        vec![
            pool_witness,
            programs.asset.witness(&[])?,
            programs.asset.witness(&[])?,
            packed::WitnessArgs::default(),
            programs.lp.witness(&[])?,
        ],
    )
}

fn replace_plan(tx: &TransactionView, plan: [u8; MIGRATION_PLAN_BYTES], recommit: bool) -> Result<TransactionView> {
    let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
    let entry = packed::WitnessArgs::from_slice(&witnesses[0].raw_data())?;
    witnesses[0] = entry.as_builder().output_type(Some(Bytes::copy_from_slice(&plan)).pack()).build().as_bytes().pack();
    let mut changed = tx.as_advanced_builder().set_witnesses(witnesses);
    if recommit {
        let mut data = tx.outputs_data().into_iter().collect::<Vec<_>>();
        data[6] = Bytes::copy_from_slice(&ckb_hash::blake2b_256(plan)).pack();
        changed = changed.set_outputs_data(data);
    }
    Ok(changed.build())
}

fn reject_plan_changes(
    node: &mut Backend,
    programs: &Programs,
    tx: &TransactionView,
    witness: [u8; MIGRATION_PLAN_BYTES],
) -> Result<()> {
    let mut skipped = witness;
    skipped[8..16].fill(0);
    skipped[40..56].fill(0);
    let different_proof = replace_plan(tx, skipped, false)?;
    ensure!(
        different_proof.hash() == tx.hash() && node.sign(&different_proof)?.witnesses().get(3) == node.sign(tx)?.witnesses().get(3),
        "pool witness replacement changed the raw transaction or wallet signature"
    );
    node.reject(
        &different_proof,
        &programs.pool,
        "same-pool-signed-commitment-rejects-a-different-branch",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;
    let mut unknown = witness;
    unknown[8..16].copy_from_slice(&3u64.to_le_bytes());
    let mut failed = witness;
    failed[48..56].copy_from_slice(&1_000_000u64.to_le_bytes());
    for (label, changed) in
        [("same-pool-migration-rejects-an-unknown-branch", unknown), ("selected-rebalance-cannot-fall-back-to-skip", failed)]
    {
        let invalid = replace_plan(tx, changed, true)?;
        node.reject(&invalid, &programs.pool, label, CellScriptRuntimeError::AssertionFailed as i64)?;
    }
    let mut data = tx.outputs_data().into_iter().collect::<Vec<_>>();
    let mut lower = data[5].raw_data().to_vec();
    let shares = u128::from_le_bytes(lower[..16].try_into()?);
    lower[..16].copy_from_slice(&(shares - 1).to_le_bytes());
    data[5] = Bytes::from(lower).pack();
    let underpaid = tx.as_advanced_builder().set_outputs_data(data).build();
    node.reject_one_of(
        &underpaid,
        &[&programs.pool, &programs.lp],
        "same-pool-migration-rejects-underpaid-lp",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;

    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    let capacity = u64::from(outputs[6].capacity());
    outputs[6] = outputs[6].clone().as_builder().capacity(capacity - 1).build();
    let excessive_fee = tx.as_advanced_builder().set_outputs(outputs).build();
    node.reject(
        &excessive_fee,
        &programs.pool,
        "same-pool-migration-rejects-fees-above-the-committed-cap",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;
    Ok(())
}

fn confirm(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut Pool,
    owner: &mut Wallet,
    plan: &SamePoolPlan,
    request: Request,
    tx: &TransactionView,
    label: &str,
) -> Result<()> {
    let recipe = recipe::repeated(node, programs, tx, owner.key, &plan.witness, request.rebalance.is_some())?;
    let installed = programs.all();
    let prepared = recipe.prepare(node, &installed, tx)?;
    let owner_lock = node.owner(owner.key);
    let commitment = ckb_hash::blake2b_256(plan.witness);
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: H256::from(ckb_hash::blake2b_256([label.as_bytes(), pool.identity.as_slice(), &commitment].concat())),
        operation: label.into(),
        owner: owner_lock.clone(),
        recipient: owner_lock.clone(),
        debits: vec![
            AssetAmountBound { asset: pool.assets[0].clone(), amount: 0, encoding: AmountEncoding::U128Le },
            AssetAmountBound { asset: pool.assets[1].clone(), amount: 0, encoding: AmountEncoding::U128Le },
            share_bound(pool, request.shares_to_burn.saturating_sub(request.minimum_new_shares)),
        ],
        credits: vec![],
        subjects: vec![RecoverySubject::Type(pool.identity.clone()), RecoverySubject::Lock(pool.controller.clone())],
        maximum_fee_shannons: LIMITS.maximum_fee,
        maximum_capacity_debit_shannons: LIMITS.maximum_capacity_debit,
        maximum_occupied_capacity_shannons: MAX_OCCUPIED,
    })?;
    let points = checked_operation_for_programs(node, &installed, &prepared, intent, label, Some(BUDGET), Some(tx))?;
    recipe.record_settlement(node, prepared.report["offline_report"]["bundle_hash"].clone())?;
    let successor =
        advance(node, programs, pool, &points[..3], plan.candidates.steps.last().context("missing final migration step")?.after)?;
    let mut holdings = Vec::new();
    for (point, asset) in points[3..6].iter().zip([successor.assets[0], successor.assets[1], successor.lp_asset]) {
        ensure!(node.refresh(point)?.0.lock() == owner_lock, "same-pool settlement went to a different owner");
        holdings.push(Holding { owner: request.owner, asset, amount: protocol::value(node, point)? });
    }
    plan.candidates
        .reconcile(&[successor], &holdings)
        .map_err(|error| anyhow::anyhow!("confirmed same-pool settlement differs from ordered quote: {error:?}"))?;
    ensure!(node.refresh(&points[6])?.1.as_ref() == commitment, "committed receipt Cell changed plan commitment");
    owner.lp = Some(points[5].clone());
    let steps = &plan.candidates.steps;
    node.records.last_mut().context("missing confirmed migration")?["same_pool_migration"] = json!({
        "op_count": steps.len(), "plan": prefixed(&plan.witness), "plan_hash": prefixed(&commitment),
        "pool_predecessor": prefixed(plan.predecessor.as_slice()), "pool_successor": prefixed(points[0].as_slice()), "revision": pool.revision,
        "transitions": steps.iter().map(|step| json!({
            "before": ([step.before.reserve_a,step.before.reserve_b,step.before.total_lp].map(|amount|amount.to_string())),
            "after": ([step.after.reserve_a,step.after.reserve_b,step.after.total_lp].map(|amount|amount.to_string()))
        })).collect::<Vec<_>>(),
        "shares_burned": request.shares_to_burn, "shares_minted": plan.minted, "closing_shares": plan.closing_shares,
        "owner_refund": plan.returned, "gross_token_prefunding": [0, 0],
    });
    Ok(())
}

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    owner: &mut Wallet,
    peer: &mut Wallet,
    assets: [packed::Script; 2],
) -> Result<()> {
    let mut pool = operations::initialise(node, programs, owner, assets.clone(), 814)?;
    let owner_hash = node.owner(owner.key).calc_script_hash().unpack();
    let market_assets = assets.each_ref().map(|asset| asset.calc_script_hash().unpack());
    for (label, rebalance) in [
        (
            "same-pool-migration-with-a-to-b-rebalance",
            Some(Rebalance { currency_in: market_assets[0], amount_in: 200, minimum_output: 900 }),
        ),
        ("same-pool-migration-without-rebalance", None),
        (
            "same-pool-migration-with-b-to-a-rebalance",
            Some(Rebalance { currency_in: market_assets[1], amount_in: 600, minimum_output: 110 }),
        ),
    ] {
        let request = Request {
            owner: owner_hash,
            shares_to_burn: 2_000,
            minimum_withdrawal: [700, 3_500],
            minimum_new_shares: 1_000,
            rebalance,
        };
        let before = snapshot(node, programs, &pool)?;
        let shares = protocol::value(node, owner.lp.as_ref().context("missing migration shares")?)?;
        let mut quote =
            quote_same_pool(&before, shares, request, LIMITS).map_err(|error| anyhow::anyhow!("same-pool quote: {error:?}"))?;
        let funding = owner.funding()?;
        let mut tx = candidate(node, programs, &pool, owner, &funding, &quote)?;
        if label == "same-pool-migration-with-a-to-b-rebalance" {
            reject_plan_changes(node, programs, &tx, quote.witness)?;
            let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, &tx)?;
            let (signed, _) = prepared.sign(&programs.all(), node)?;
            CkbSdkAcceptance::new(&node.rpc).test_tx_pool_accept(&signed)?;
            let peer_funding = peer.funding()?;
            let (competing, next, _) = protocol::swap(programs, node, &pool, peer, peer_funding, 50, Direction::BForA)?;
            let outputs =
                bundle::submit_checked_with_budget(node, &programs.all(), &competing, "same-pool-migration-competing-swap", &BUDGET)?;
            peer.a = outputs[3].clone();
            peer.b = outputs[4].clone();
            advance(node, programs, &mut pool, &outputs[..3], next)?;
            let rejected = node.submit_stale_original(&signed)?;
            let live = snapshot(node, programs, &pool)?;
            let rebuilt = quote_same_pool(&live, shares, request, LIMITS)
                .map_err(|error| anyhow::anyhow!("replayed migration quote: {error:?}"))?;
            ensure!(
                rebuilt.witness == quote.witness && rebuilt.predecessor != quote.predecessor,
                "rebuild changed the plan or reused the spent Cell"
            );
            quote = rebuilt;
            tx = candidate(node, programs, &pool, owner, &funding, &quote)?;
            ensure!(
                signed.hash() != tx.hash() && signed.witnesses().get(3) != node.sign(&tx)?.witnesses().get(3),
                "the wallet must sign the rebuilt transaction"
            );
            node.records.push(json!({"case":"same-pool-migration-stale","status":"stale-input-rejected",
                "old_raw_hash":prefixed(signed.hash().as_slice()),"rebuilt_raw_hash":prefixed(tx.hash().as_slice()),"observation":rejected}));
        }
        confirm(node, programs, &mut pool, owner, &quote, request, &tx, label)?;
    }
    for asset in &assets {
        let supply = protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(asset)))?;
        ensure!(supply == 1_000_000, "migration changed the live token supply");
    }
    let actual_lp =
        protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(&pool.lp)))?;
    ensure!(actual_lp == pool.state.total_lp, "same-pool migration changed conservation of LP shares");
    Ok(())
}
