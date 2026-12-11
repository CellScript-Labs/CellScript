//! Prefunded atomic liquidity migration using the existing independent pool entries.

use super::{
    backend::{cell, prefixed, Backend, Cell, CELL_CAPACITY, FEE},
    bundle, checked_operation_for_programs,
    liquidity_migration::{quote_funded_migration, FundedMigration, PoolSnapshot, Rebalance, Request},
    operations, protocol,
    protocol::{Pool, Programs, Wallet},
    quote::{Direction, PoolState},
    recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters},
    settlement_batch::{Action, Holding, Market},
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::EntryWitnessArg as Arg;
use cellscript_ckb_adapter::recovery::RecoverySubject;
use ckb_types::{core::TransactionView, packed, prelude::*, H256};
use serde_json::json;

#[path = "migration_policy.rs"]
pub(super) mod policy;
#[path = "migration_recipe.rs"]
mod recipe;
#[path = "migration_repeated.rs"]
mod repeated;
#[path = "migration_target.rs"]
mod target;

const MAX_OCCUPIED: u64 = 600_000_000_000;

pub fn run(node: &mut Backend, programs: &Programs, owner: &mut Wallet, peer: &mut Wallet, assets: [packed::Script; 2]) -> Result<()> {
    operations::split_wallets(node, programs, owner, peer, &assets)?;
    let mut source = operations::initialise(node, programs, owner, assets.clone(), 811)?;
    let mut target = operations::initialise_with_reserves(node, programs, peer, assets.clone(), 812, [10_000, 20_000])?;
    let mut market = operations::initialise_with_reserves(node, programs, peer, assets.clone(), 813, [10_000, 30_000])?;

    let returned_b = migrate(node, programs, owner, &mut source, &mut target, None)?;
    migrate(node, programs, owner, &mut source, &mut target, Some((&mut market, returned_b)))?;
    repeated::run(node, programs, owner, peer, assets.clone())?;
    target::run(node, programs, owner, peer, assets)
}

fn snapshot(node: &mut Backend, programs: &Programs, pool: &Pool) -> Result<PoolSnapshot> {
    let (output, data) = node.refresh(&pool.points[0])?;
    ensure!(
        output.lock() == pool.controller
            && output.type_().to_opt().as_ref() == Some(&pool.identity)
            && data == protocol::pool_data(programs, node, pool, pool.state, pool.revision)?,
        "migration state differs from the exact live predecessor"
    );
    Ok(PoolSnapshot {
        predecessor: pool.points[0].clone(),
        market: Market {
            pool: pool.identity.calc_script_hash().unpack(),
            assets: pool.assets.each_ref().map(|script| script.calc_script_hash().unpack()),
            lp_asset: pool.lp.calc_script_hash().unpack(),
            state: pool.state,
        },
    })
}

fn migrate(
    node: &mut Backend,
    programs: &Programs,
    owner: &mut Wallet,
    source: &mut Pool,
    target: &mut Pool,
    rebalance: Option<(&mut Pool, packed::OutPoint)>,
) -> Result<packed::OutPoint> {
    let start = snapshot(node, programs, source)?;
    let destination = snapshot(node, programs, target)?;
    let exchange = rebalance.as_ref().map(|(pool, _)| snapshot(node, programs, pool)).transpose()?;
    let rebalance_request =
        exchange.as_ref().map(|_| Rebalance { currency_in: destination.market.assets[1], amount_in: 1200, minimum_output: 350 });
    let request = Request {
        owner: node.owner(owner.key).calc_script_hash().unpack(),
        shares_to_burn: 2000,
        minimum_withdrawal: [800, 4000],
        minimum_new_shares: 1000,
        rebalance: rebalance_request,
    };
    let wallet_inputs = [protocol::value(node, &owner.a)?, protocol::value(node, &owner.b)?];
    let available =
        [wallet_inputs[0], wallet_inputs[1] + rebalance.as_ref().map_or(Ok(0), |(_, point)| protocol::value(node, point))?];
    let quote = quote_funded_migration(&start, &destination, exchange.as_ref(), request, available)
        .map_err(|error| anyhow::anyhow!("atomic migration quote: {error:?}"))?;
    let source_lp = owner.lp.as_ref().context("missing source shares")?.clone();
    let shares_before = protocol::value(node, &source_lp)?;
    ensure!(shares_before > request.shares_to_burn, "fixture requires an explicit source share remainder");
    let funded_withdrawal = owner.funding()?;
    let (withdraw, _) = protocol::withdraw(programs, node, source, owner, funded_withdrawal, request.shares_to_burn)?;
    let mut candidate = Candidate::from_withdrawal(&withdraw)?;
    let swap_offset = if let Some((pool, point)) = &rebalance {
        Some(candidate.rebalance(node, programs, owner, pool, point, &quote)?)
    } else {
        None
    };
    let deposit_offset = candidate.deposit(node, programs, owner, target, &quote)?;
    for point in &candidate.inputs {
        node.refresh(point)?;
    }
    let final_change = candidate.outputs.len() - 1;
    let transaction = node.build(&candidate.inputs, candidate.outputs, final_change, candidate.witnesses)?;
    if rebalance.is_some() {
        let mut data = transaction.outputs_data().into_iter().collect::<Vec<_>>();
        let smaller_credit = protocol::shares(programs, target, node.owner(owner.key), quote.plan.new_shares - 1)?;
        data[deposit_offset + 5] = smaller_credit.1.pack();
        let invalid = transaction.as_advanced_builder().set_outputs_data(data).build();
        node.reject_one_of(
            &invalid,
            &[&programs.pool, &programs.lp],
            "atomic-migration-rejects-destination-share-credit-shortfall",
            cellscript::runtime_errors::CellScriptRuntimeError::AssertionFailed.code() as i64,
        )?;
    }
    let recipe = recipe::funded(node, programs, &transaction, rebalance.is_some())?;
    let installed = programs.all();
    let prepared = recipe.prepare(node, &installed, &transaction)?;
    let capacity = super::native_capacity::capacity_report(&prepared.transaction, &prepared.observed_inputs)
        .map_err(|error| anyhow::anyhow!("atomic migration capacity: {error:?}"))?;
    ensure!(capacity.outputs.occupied <= MAX_OCCUPIED && capacity.fee == FEE, "migration capacity outside its budget");
    let label = if rebalance.is_some() { "atomic-withdraw-rebalance-redeposit" } else { "atomic-withdraw-redeposit" };
    let involved = std::iter::once(&*source).chain(rebalance.as_ref().map(|(pool, _)| &**pool)).chain([&*target]).collect::<Vec<_>>();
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
            share_bound(source, request.shares_to_burn),
        ],
        credits: vec![share_bound(target, request.minimum_new_shares)],
        subjects: involved
            .iter()
            .flat_map(|pool| [RecoverySubject::Type(pool.identity.clone()), RecoverySubject::Lock(pool.controller.clone())])
            .collect(),
        maximum_fee_shannons: FEE,
        maximum_capacity_debit_shannons: CELL_CAPACITY + FEE,
        maximum_occupied_capacity_shannons: MAX_OCCUPIED,
    })?;
    let points = checked_operation_for_programs(
        node,
        &installed,
        &prepared,
        intent,
        label,
        Some(CommitBudget { cycles: 15_000_000, transaction_bytes: 12_288, witness_bytes: 1024 }),
        Some(&transaction),
    )?;
    recipe.record_settlement(node, prepared.report["offline_report"]["bundle_hash"].clone())?;

    let steps = &quote.plan.candidates.steps;
    let source_after = advance(node, programs, source, &points[..3], steps[0].after)?;
    let target_after = advance(node, programs, target, &points[deposit_offset..deposit_offset + 3], steps.last().unwrap().after)?;
    let mut markets = vec![source_after, target_after];
    if let Some((offset, (pool, _))) = swap_offset.zip(rebalance) {
        markets.push(advance(node, programs, pool, &points[offset..offset + 3], steps[1].after)?);
    }

    let mut wallet_after = [0u128; 2];
    for point in &points {
        let (output, _) = node.refresh(point)?;
        if output.lock() != owner_lock {
            continue;
        }
        if let Some(token) = output.type_().to_opt()
            && let Some(index) = source.assets.iter().position(|asset| *asset == token)
        {
            wallet_after[index] += protocol::value(node, point)?;
        }
    }
    let new_shares = protocol::value(node, &points[deposit_offset + 5])?;
    ensure!(protocol::value(node, &points[5])? == shares_before - request.shares_to_burn, "source share remainder differs");
    let observed_holdings = [
        Holding {
            owner: request.owner,
            asset: destination.market.assets[0],
            amount: wallet_after[0].checked_sub(available[0]).context("migration spent extra wallet A")?,
        },
        Holding {
            owner: request.owner,
            asset: destination.market.assets[1],
            amount: wallet_after[1].checked_sub(available[1]).context("migration spent extra wallet B")?,
        },
        Holding { owner: request.owner, asset: destination.market.lp_asset, amount: new_shares },
    ];
    quote
        .plan
        .candidates
        .reconcile(&markets, &observed_holdings)
        .map_err(|error| anyhow::anyhow!("actual migration differs from the quoted ledger: {error:?}"))?;
    owner.lp = Some(points[5].clone());
    owner.a = points[deposit_offset + 3].clone();
    owner.b = points[deposit_offset + 4].clone();
    let record = node.records.last_mut().context("missing migration commitment")?;
    record["migration"] = json!({
        "steps":steps.len(),
        "old_state":prefixed(quote.plan.predecessors[0].as_slice()),
        "destination_state":prefixed(quote.plan.predecessors[1].as_slice()),
        "rebalance_state":quote.rebalance_predecessor.as_ref().map(|point|prefixed(point.as_slice())),
        "gross_token_prefunding":quote.prefunding.map(|amount|amount.to_string()),
        "burned_shares":request.shares_to_burn.to_string(),"minted_shares":new_shares.to_string(),
        "returned":observed_holdings[..2].iter().map(|holding|holding.amount.to_string()).collect::<Vec<_>>(),
        "occupied_shannons":capacity.outputs.occupied,"network_fee_shannons":capacity.fee,
    });
    Ok(points[4].clone())
}

struct Candidate {
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
    witnesses: Vec<packed::WitnessArgs>,
}

impl Candidate {
    fn from_withdrawal(tx: &TransactionView) -> Result<Self> {
        let inputs = tx.input_pts_iter().collect::<Vec<_>>();
        let outputs = transaction_outputs(tx).collect();
        let witnesses = tx
            .witnesses()
            .into_iter()
            .take(inputs.len())
            .map(|item| packed::WitnessArgs::from_slice(&item.raw_data()))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { inputs, outputs, witnesses })
    }

    fn rebalance(
        &mut self,
        node: &Backend,
        programs: &Programs,
        owner: &Wallet,
        pool: &Pool,
        wallet_funding: &packed::OutPoint,
        quote: &FundedMigration,
    ) -> Result<usize> {
        let step = &quote.plan.candidates.steps[1];
        let Action::SwapExactInput { direction: Direction::BForA, amount, .. } = step.operation.action else {
            anyhow::bail!("fixture expects a B-to-A rebalance");
        };
        let received = step.before.reserve_a - step.after.reserve_a;
        let change = protocol::value(node, wallet_funding)?.checked_sub(amount).context("rebalance funding Cell is insufficient")?;
        let input_base = self.inputs.len() as u64;
        let output_base = self.outputs.len();
        self.inputs.extend(pool.points.iter().cloned().chain([wallet_funding.clone()]));
        self.outputs.extend([
            cell(
                pool.controller.clone(),
                Some(pool.identity.clone()),
                protocol::pool_data(programs, node, pool, step.after, pool.revision + 1)?,
            ),
            protocol::reserve(programs, pool, 0, step.after.reserve_a)?,
            protocol::reserve(programs, pool, 1, step.after.reserve_b)?,
            protocol::token(programs, node, &pool.assets[0], owner.key, received)?,
            protocol::token(programs, node, &pool.assets[1], owner.key, change)?,
        ]);
        self.witnesses.extend([
            programs.pool.witness(&[
                Arg::U64(6),
                Arg::U64(input_base),
                Arg::U64(output_base as u64),
                Arg::U128(0),
                Arg::U128(amount),
                Arg::U128(0),
                Arg::U128(received),
                Arg::U128(0),
                Arg::Hash([0; 32]),
            ])?,
            packed::WitnessArgs::default(),
            packed::WitnessArgs::default(),
            packed::WitnessArgs::default(),
        ]);
        Ok(output_base)
    }

    fn deposit(
        &mut self,
        node: &Backend,
        programs: &Programs,
        owner: &mut Wallet,
        pool: &Pool,
        quote: &FundedMigration,
    ) -> Result<usize> {
        let step = quote.plan.candidates.steps.last().context("missing migration deposit")?;
        let Action::Deposit { offered, minimum_shares } = step.operation.action else {
            anyhow::bail!("migration must end with a deposit");
        };
        let funding = owner.funding()?;
        let (transaction, deposited) = protocol::deposit(programs, node, pool, owner, funding, offered[0], offered[1])?;
        ensure!(
            deposited.next == step.after && deposited.minted == quote.plan.new_shares,
            "materialized deposit differs from migration quote"
        );
        let input_base = self.inputs.len();
        let output_base = self.outputs.len();
        self.inputs.extend(transaction.input_pts_iter());
        self.outputs.extend(transaction_outputs(&transaction));
        self.witnesses.resize(self.outputs.len().max(self.inputs.len()), packed::WitnessArgs::default());
        self.witnesses[input_base] = programs.pool.witness(&[
            Arg::U64(3),
            Arg::U64(input_base as u64),
            Arg::U64(output_base as u64),
            Arg::U128(offered[0]),
            Arg::U128(offered[1]),
            Arg::U128(minimum_shares),
            Arg::U128(0),
            Arg::U128(0),
            Arg::Hash(node.owner(owner.key).calc_script_hash().unpack()),
        ])?;
        self.witnesses[output_base + 5] = programs.lp.witness(&[])?;
        Ok(output_base)
    }
}

fn transaction_outputs(transaction: &TransactionView) -> impl Iterator<Item = Cell> {
    transaction.outputs().into_iter().zip(transaction.outputs_data()).map(|(output, data)| (output, data.raw_data()))
}

fn advance(node: &mut Backend, programs: &Programs, pool: &mut Pool, points: &[packed::OutPoint], state: PoolState) -> Result<Market> {
    pool.points = points.to_vec();
    pool.state = state;
    pool.revision += 1;
    let observed = snapshot(node, programs, pool)?;
    for (point, amount) in points[1..].iter().zip([state.reserve_a, state.reserve_b]) {
        node.refresh(point)?;
        ensure!(protocol::value(node, point)? == amount, "continuing reserve differs from the quoted amount");
    }
    Ok(observed.market)
}

fn share_bound(pool: &Pool, amount: u128) -> AssetAmountBound {
    AssetAmountBound {
        asset: pool.lp.clone(),
        amount,
        encoding: AmountEncoding::PoolShares {
            pool: pool.identity.calc_script_hash().unpack(),
            controller_code: pool.controller.code_hash().unpack(),
        },
    }
}
