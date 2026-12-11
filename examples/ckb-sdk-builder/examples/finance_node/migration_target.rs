//! Settle withdrawal proceeds through an ordered swap and deposit at the destination.

use super::super::backend::Program;
use super::super::liquidity_migration::{quote_target_migration, MigrationLimits, MigrationPlan, MIGRATION_PLAN_BYTES};
use super::*;
use cellscript::runtime_errors::CellScriptRuntimeError;
use cellscript_ckb_adapter::CkbSdkAcceptance;
use ckb_types::bytes::Bytes;

const MODE: u64 = 14;
pub(super) const BUDGET: CommitBudget = CommitBudget { cycles: 14_000_000, transaction_bytes: 7000, witness_bytes: 900 };
pub(super) const LIMITS: MigrationLimits = MigrationLimits { maximum_fee: FEE, maximum_capacity_debit: 3 * CELL_CAPACITY + FEE };

pub(super) struct MigrationCommand<'a> {
    pub plan: &'a MigrationPlan,
    pub proof: &'a [u8],
    pub request: Request,
    pub entries: [&'a Program; 2],
    pub mode: u64,
    pub policy_dep: Option<packed::CellDep>,
}

pub(super) fn candidate(
    node: &mut Backend,
    programs: &Programs,
    owner: &Wallet,
    pools: [&Pool; 2],
    funding: &packed::OutPoint,
    command: MigrationCommand<'_>,
) -> Result<TransactionView> {
    let [source, target] = pools;
    ensure!(
        [source.points[0].clone(), target.points[0].clone()] == command.plan.predecessors,
        "migration requires the quoted live source and destination"
    );
    let steps = &command.plan.candidates.steps;
    let mut outputs = vec![];
    let mut inputs = vec![];
    for (pool, state) in [(source, steps[0].after), (target, steps.last().context("missing target deposit")?.after)] {
        outputs.extend([
            cell(
                pool.controller.clone(),
                Some(pool.identity.clone()),
                protocol::pool_data(programs, node, pool, state, pool.revision + 1)?,
            ),
            protocol::reserve(programs, pool, 0, state.reserve_a)?,
            protocol::reserve(programs, pool, 1, state.reserve_b)?,
        ]);
        inputs.extend(pool.points.iter().cloned());
    }
    let lock = node.owner(owner.key);
    let shares = owner.lp.as_ref().context("missing source LP shares")?;
    let remainder =
        protocol::value(node, shares)?.checked_sub(command.request.shares_to_burn).context("insufficient source LP shares")?;
    outputs.push(if remainder == 0 {
        cell(lock.clone(), None, vec![])
    } else {
        protocol::shares(programs, source, lock.clone(), remainder)?
    });
    outputs.push(protocol::shares(programs, target, lock.clone(), command.plan.new_shares)?);
    for (token, amount) in target.assets.iter().zip(command.plan.returned) {
        outputs.push(protocol::token(programs, node, token, owner.key, amount)?);
    }
    outputs.push(cell(lock, None, ckb_hash::blake2b_256(command.proof).to_vec()));
    for (index, input) in inputs.iter().chain([shares]).enumerate() {
        let capacity = node.refresh(input)?.0.capacity();
        outputs[index].0 = outputs[index].0.clone().as_builder().capacity(capacity).build();
    }
    inputs.extend([funding.clone(), shares.clone()]);
    let args = protocol::witness_args(node, command.mode, 0, 0, 0, 0, 0, 0, owner.key);
    let plan = command.entries[0].witness(&args)?.as_builder().output_type(Some(Bytes::copy_from_slice(command.proof)).pack()).build();
    let entry = command.entries[1].witness(&args)?;
    let asset = programs.asset.witness(&[])?;
    let transaction = node.build(
        &inputs,
        outputs,
        10,
        vec![
            plan,
            asset.clone(),
            asset.clone(),
            entry,
            asset.clone(),
            asset,
            packed::WitnessArgs::default(),
            programs.lp.witness(&[])?,
        ],
    )?;
    if let Some(policy) = command.policy_dep {
        let deps = transaction.cell_deps().into_iter().chain([policy]).collect::<Vec<_>>();
        return Ok(transaction.as_advanced_builder().set_cell_deps(deps).build());
    }
    Ok(transaction)
}

pub(super) fn replace_plan(tx: &TransactionView, proof: &[u8], recommit: bool) -> Result<TransactionView> {
    let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
    let entry = packed::WitnessArgs::from_slice(&witnesses[0].raw_data())?;
    witnesses[0] = entry.as_builder().output_type(Some(Bytes::copy_from_slice(proof)).pack()).build().as_bytes().pack();
    let mut builder = tx.as_advanced_builder().set_witnesses(witnesses);
    if recommit {
        let mut data = tx.outputs_data().into_iter().collect::<Vec<_>>();
        data[10] = Bytes::copy_from_slice(&ckb_hash::blake2b_256(proof)).pack();
        builder = builder.set_outputs_data(data);
    }
    Ok(builder.build())
}

fn reject_plan_changes(
    node: &mut Backend,
    programs: &Programs,
    owner: &Wallet,
    tx: &TransactionView,
    witness: [u8; MIGRATION_PLAN_BYTES],
) -> Result<()> {
    let mut skipped = witness;
    skipped[8..16].fill(0);
    skipped[40..56].fill(0);
    let changed = replace_plan(tx, &skipped, false)?;
    ensure!(
        changed.hash() == tx.hash() && node.sign(&changed)?.witnesses().get(6) == node.sign(tx)?.witnesses().get(6),
        "proof-only change must preserve the owner's raw transaction signature"
    );
    let assertion = CellScriptRuntimeError::AssertionFailed as i64;
    node.reject(&changed, &programs.pool, "target-migration-rejects-different-authorized-branch", assertion)?;

    let mut different_entries = tx.witnesses().into_iter().collect::<Vec<_>>();
    different_entries[3] = protocol::witness(programs, node, 3, 0, 0, 0, 0, 0, 0, owner.key)?.as_bytes().pack();
    let asymmetric = tx.as_advanced_builder().set_witnesses(different_entries).build();
    node.reject(&asymmetric, &programs.pool, "target-migration-rejects-mismatched-pool-entries", assertion)?;

    let mut impossible = witness;
    impossible[48..56].copy_from_slice(&1_000_000u64.to_le_bytes());
    let invalid = replace_plan(tx, &impossible, true)?;
    node.reject(&invalid, &programs.pool, "target-migration-rejects-failed-selected-swap", assertion)?;

    let mut data = tx.outputs_data().into_iter().collect::<Vec<_>>();
    let mut shares = data[7].raw_data().to_vec();
    let original = u128::from_le_bytes(shares[..16].try_into()?);
    shares[..16].copy_from_slice(&(original - 1).to_le_bytes());
    data[7] = Bytes::from(shares).pack();
    let underpaid = tx.as_advanced_builder().set_outputs_data(data).build();
    node.reject_one_of(&underpaid, &[&programs.pool, &programs.lp], "target-migration-rejects-underpaid-shares", assertion)?;
    Ok(())
}

pub(super) struct Pending {
    pub request: Request,
    pub quote: MigrationPlan,
    pub proof: Vec<u8>,
    pub transaction: TransactionView,
}

fn prepare(
    node: &mut Backend,
    programs: &Programs,
    pools: [&Pool; 2],
    owner: &Wallet,
    funding: &packed::OutPoint,
    request: Request,
) -> Result<Pending> {
    let [source, target] = pools;
    let start = snapshot(node, programs, source)?;
    let destination = snapshot(node, programs, target)?;
    let quote = quote_target_migration(&start, &destination, request, LIMITS)
        .map_err(|error| anyhow::anyhow!("target migration quote: {error:?}"))?;
    let transaction = candidate(
        node,
        programs,
        owner,
        pools,
        funding,
        MigrationCommand {
            plan: &quote.plan,
            proof: &quote.witness,
            request,
            entries: [&programs.pool; 2],
            mode: MODE,
            policy_dep: None,
        },
    )?;
    Ok(Pending { request, quote: quote.plan, proof: quote.witness.into(), transaction })
}

pub(super) fn confirm(
    node: &mut Backend,
    programs: &Programs,
    entries: &[&Program],
    [source, target]: [&mut Pool; 2],
    owner: &mut Wallet,
    pending: &Pending,
    label: &str,
) -> Result<()> {
    let owner_lock = node.owner(owner.key);
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: H256::from(ckb_hash::blake2b_256(
            [label.as_bytes(), source.identity.as_slice(), target.identity.as_slice()].concat(),
        )),
        operation: label.into(),
        owner: owner_lock.clone(),
        recipient: owner_lock.clone(),
        debits: vec![
            AssetAmountBound { asset: source.assets[0].clone(), amount: 0, encoding: AmountEncoding::U128Le },
            AssetAmountBound { asset: source.assets[1].clone(), amount: 0, encoding: AmountEncoding::U128Le },
            share_bound(source, pending.request.shares_to_burn),
        ],
        credits: vec![share_bound(target, pending.request.minimum_new_shares)],
        subjects: [RecoverySubject::Type(source.identity.clone()), RecoverySubject::Type(target.identity.clone())].into(),
        maximum_fee_shannons: LIMITS.maximum_fee,
        maximum_capacity_debit_shannons: LIMITS.maximum_capacity_debit,
        maximum_occupied_capacity_shannons: MAX_OCCUPIED,
    })?;
    let recipe =
        recipe::target(node, programs, entries, &pending.transaction, owner.key, &pending.proof, pending.request.rebalance.is_some())?;
    let prepared = recipe.prepare(node, entries, &pending.transaction)?;
    let points = checked_operation_for_programs(node, entries, &prepared, intent, label, Some(BUDGET), Some(&pending.transaction))?;
    recipe.record_settlement(node, prepared.report["offline_report"]["bundle_hash"].clone())?;
    let ledger = &pending.quote.candidates;
    let source_market = advance(node, programs, source, &points[..3], ledger.steps[0].after)?;
    let destination_market =
        advance(node, programs, target, &points[3..6], ledger.steps.last().context("missing destination step")?.after)?;
    let source_remainder = node.refresh(&points[6])?;
    owner.lp = if source_remainder.0.type_().to_opt().is_some() { Some(points[6].clone()) } else { None };
    let (asset_a, asset_b) = (protocol::value(node, &points[8])?, protocol::value(node, &points[9])?);
    let minted = protocol::value(node, &points[7])?;
    let holdings = [
        Holding { owner: pending.request.owner, asset: destination_market.lp_asset, amount: minted },
        Holding { owner: pending.request.owner, asset: destination_market.assets[0], amount: asset_a },
        Holding { owner: pending.request.owner, asset: destination_market.assets[1], amount: asset_b },
    ];
    for point in &points[6..11] {
        ensure!(node.refresh(point)?.0.lock() == owner_lock, "migration paid a different holder");
    }
    ledger
        .reconcile(&[source_market, destination_market], &holdings)
        .map_err(|error| anyhow::anyhow!("confirmed destination migration differs from its ordered quote: {error:?}"))?;
    node.records.last_mut().context("missing target migration commitment")?["target_migration"] = json!({
        "steps":ledger.steps.len(),
        "source_predecessor":prefixed(pending.quote.predecessors[0].as_slice()),
        "target_predecessor":prefixed(pending.quote.predecessors[1].as_slice()),
        "source_shares_burned":pending.request.shares_to_burn,
        "target_shares_minted":minted,
        "refund_in_target_order":[asset_a,asset_b],
        "gross_token_prefunding":[0,0]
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
    let mut source = operations::initialise(node, programs, owner, assets.clone(), 815)?;
    std::mem::swap(&mut peer.a, &mut peer.b);
    let mut target =
        operations::initialise_with_reserves(node, programs, peer, [assets[1].clone(), assets[0].clone()], 816, [10_000, 20_000])?;
    let owner_hash = node.owner(owner.key).calc_script_hash().unpack();
    let currencies = target.assets.each_ref().map(|s| s.calc_script_hash().unpack());
    for (index, (label, rebalance)) in [
        (
            "target-migration-swaps-b-for-a-and-deposits",
            Some(Rebalance { currency_in: currencies[0], amount_in: 1200, minimum_output: 2000 }),
        ),
        ("target-migration-deposits-without-a-swap", None),
        (
            "target-migration-swaps-a-for-b-and-exits-source",
            Some(Rebalance { currency_in: currencies[1], amount_in: 400, minimum_output: 100 }),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let shares = protocol::value(node, owner.lp.as_ref().context("missing source position")?)?;
        let request = Request {
            owner: owner_hash,
            shares_to_burn: if index == 2 { shares } else { 2000 },
            minimum_withdrawal: [700, 3500],
            minimum_new_shares: 200,
            rebalance,
        };
        let funding = owner.funding()?;
        let mut next = prepare(node, programs, [&source, &target], owner, &funding, request)?;
        if index == 0 {
            let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, &next.transaction)?;
            let (signed, _) = prepared.sign(&programs.all(), node)?;
            CkbSdkAcceptance::new(&node.rpc).test_tx_pool_accept(&signed).context("valid target migration preflight")?;
            reject_plan_changes(node, programs, owner, &next.transaction, next.proof.as_slice().try_into()?)?;
            let peer_funding = peer.funding()?;
            let (competing, state, _) = protocol::swap(programs, node, &target, peer, peer_funding, 30, Direction::AForB)?;
            let points =
                bundle::submit_checked_with_budget(node, &programs.all(), &competing, "target-migration-competing-swap", &BUDGET)?;
            operations::apply_swap(&mut target, peer, points, state);
            let observation = node.submit_stale_original(&signed)?;
            let rebuilt = prepare(node, programs, [&source, &target], owner, &funding, request)?;
            ensure!(
                rebuilt.proof == next.proof
                    && rebuilt.quote.predecessors[0] == next.quote.predecessors[0]
                    && rebuilt.quote.predecessors[1] != next.quote.predecessors[1]
                    && signed.hash() != rebuilt.transaction.hash(),
                "stale rebuild changed the authorized command or reused the stale destination"
            );
            node.records.push(json!({"case":"target-migration-stale-destination","status":"stale-input-rejected",
                "old_raw_hash":prefixed(signed.hash().as_slice()),"rebuilt_raw_hash":prefixed(rebuilt.transaction.hash().as_slice()),"observation":observation}));
            next = rebuilt;
        }
        confirm(node, programs, &programs.all(), [&mut source, &mut target], owner, &next, label)?;
    }
    std::mem::swap(&mut peer.a, &mut peer.b);
    ensure!(owner.lp.is_none() && source.state.total_lp == super::super::quote::LOCKED_MINIMUM, "source shares remain in circulation");
    for pool in [&source, &target] {
        let supply =
            protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(&pool.lp)))?;
        ensure!(supply == pool.state.total_lp, "migration changed LP supply outside pool state");
    }
    for asset in &assets {
        let supply = protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(asset)))?;
        ensure!(supply == 1_000_000, "target migration changed token supply");
    }
    Ok(())
}
