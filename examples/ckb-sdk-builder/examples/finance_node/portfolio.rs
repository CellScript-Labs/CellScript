//! Observe and exercise existing LP shares with two standard wallet owners.

use super::{
    backend::{cell, prefixed, Backend, CELL_CAPACITY, FEE},
    bundle, operations,
    pool_operation_recipe::{compose, Operation},
    protocol,
    protocol::{Pool, Programs, Wallet},
    recipe_builder::ComparedCandidate,
    recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters},
    share_holdings_recipe::{compose as holdings_recipe, Operation as Holdings},
    share_portfolio::{Continuity, ShareHolding, SharePortfolio, ShareScope, ShareSubscription, ShareUpdate},
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript_ckb_adapter::recovery::RecoverySubject;
use ckb_types::{packed, prelude::*, H256};
use serde_json::{json, Value};

const TRANSFERRED: u128 = 2400;
const BUDGET: CommitBudget = CommitBudget { cycles: 6_000_000, transaction_bytes: 6144, witness_bytes: 768 };

pub fn run(
    node: &mut Backend,
    programs: &Programs,
    first: &mut Wallet,
    second: &mut Wallet,
    assets: [packed::Script; 2],
) -> Result<()> {
    operations::split_wallets(node, programs, first, second, &assets)?;
    let mut pool = operations::initialise(node, programs, first, assets, 821)?;
    let owners = [node.owner(first.key), node.owner(second.key)];
    let mut observer = Observer::new(node, &pool, &owners)?;
    let initial = observer.poll(node, &pool, "opened")?;
    let circulating = pool.state.total_lp - super::quote::LOCKED_MINIMUM;
    ensure!(initial[0].total == circulating && initial[1].total == 0, "unexpected genesis wallet portfolio");

    transfer_with_reorg(node, programs, &pool, first, second, &mut observer, circulating)?;
    let new_shares = deposit(node, programs, &mut pool, second)?;
    let increased = observer.poll(node, &pool, "increased")?;
    ensure!(increased[1].total == TRANSFERRED + new_shares.1 && increased[1].added.len() == 1, "subscription missed the increase");

    let old = second.lp.as_ref().context("missing transferred shares")?.clone();
    let funding = second.funding()?;
    let amount = TRANSFERRED + new_shares.1;
    let tx = node.build(
        &[old, new_shares.0, funding],
        vec![protocol::shares(programs, &pool, owners[1].clone(), amount)?, cell(owners[1].clone(), None, vec![])],
        1,
        vec![programs.lp.witness(&[])?],
    )?;
    let merged = holdings_recipe(node, programs, &pool, Holdings::Merge, tx)?;
    second.lp = Some(merged.submit(node, &programs.all(), "portfolio-merge-share-cells", &BUDGET)?[0].clone());
    let merged = observer.poll(node, &pool, "merged")?;
    ensure!(merged[1].total == amount && merged[1].removed.len() == 2 && merged[1].added.len() == 1, "merge should preserve shares");

    withdraw(node, programs, &mut pool, second, 1000, "portfolio-decrease")?;
    let decreased = observer.poll(node, &pool, "decreased")?;
    ensure!(decreased[1].total == amount - 1000, "partial redemption differs from the portfolio");
    withdraw(node, programs, &mut pool, second, amount - 1000, "portfolio-close-holder")?;
    let closed = observer.poll(node, &pool, "closed")?;
    ensure!(closed[1].total == 0 && closed[1].added.is_empty() && closed[1].removed.len() == 1, "holder position did not close");
    ensure!(closed[0].total == circulating - TRANSFERRED, "unrelated holder changed during redemption");

    let mut rebuilt = observer.rebuild(node, &pool)?;
    let old_scope = rebuilt.poll(node, &pool, "clean-replay")?;
    ensure!(old_scope.iter().map(|update| update.total).eq(closed.iter().map(|update| update.total)), "clean replay differs");
    for owner in &owners {
        let incremental = observer.book.snapshot(owner).map_err(portfolio_error)?;
        let clean = rebuilt.book.snapshot(owner).map_err(portfolio_error)?;
        ensure!(incremental == clean, "clean replay differs in holding bytes or creation coordinates");
    }
    Ok(())
}

fn transfer_with_reorg(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    first: &mut Wallet,
    second: &mut Wallet,
    observer: &mut Observer,
    circulating: u128,
) -> Result<()> {
    let old_lp = first.lp.as_ref().context("missing source shares")?.clone();
    let funding = first.funding()?;
    let before_tip = node.rpc.get_tip_header()?;
    let before_live = node.live.clone();
    let tx = node.build(
        &[old_lp.clone(), funding],
        vec![
            protocol::shares(programs, pool, node.owner(first.key), circulating - TRANSFERRED)?,
            protocol::shares(programs, pool, node.owner(second.key), TRANSFERRED)?,
            cell(node.owner(first.key), None, vec![]),
        ],
        2,
        vec![programs.lp.witness(&[])?],
    )?;
    let transfer = holdings_recipe(node, programs, pool, Holdings::Transfer, tx)?;
    let installed = programs.all();
    let prepared = transfer.prepare(node, &installed)?;
    let (signed, signing) = transfer.sign(node, &installed, &prepared)?;
    let bundle_hash = prepared.report["offline_report"]["bundle_hash"].clone();
    bundle::commit_prepared(node, prepared, signed.clone(), signing, "portfolio-transfer", &BUDGET)?;
    transfer.recipe.record_settlement(node, bundle_hash.clone())?;
    let first_inclusion = observer.poll(node, pool, "transfer-first-inclusion")?;
    ensure!(
        first_inclusion[0].total == circulating - TRANSFERRED
            && first_inclusion[1].total == TRANSFERRED
            && first_inclusion[0].removed.iter().any(|holding| holding.out_point == old_lp)
            && first_inclusion[1].added.len() == 1,
        "portfolio missed the transfer"
    );
    let first_holding = &first_inclusion[1].added[0];

    node.node.rpc("truncate", vec![json!(before_tip.hash)])?;
    let rolled_back = observer.poll(node, pool, "transfer-rollback")?;
    ensure!(
        rolled_back[0].total == circulating
            && rolled_back[1].total == 0
            && rolled_back[0].continuity == Continuity::PreviousTipUnavailable
            && rolled_back[1].removed.as_slice() == std::slice::from_ref(first_holding),
        "portfolio missed the actual branch rollback"
    );

    node.live = before_live;
    node.node.rpc("generate_block", vec![])?;
    let points = node.commit_with_budget(&signed, "portfolio-reinclude-identical-transfer", Some(&BUDGET))?;
    transfer.recipe.record_settlement(node, bundle_hash)?;
    let replaced = observer.poll(node, pool, "transfer-reincluded")?;
    let current = replaced[1].added.first().context("missing reincluded share Cell")?;
    ensure!(
        current.out_point == first_holding.out_point
            && current.created_in != first_holding.created_in
            && replaced[1].total == TRANSFERRED,
        "reincluded position did not change block coordinates"
    );
    first.lp = Some(points[0].clone());
    second.lp = Some(points[1].clone());
    Ok(())
}

fn deposit(node: &mut Backend, programs: &Programs, pool: &mut Pool, wallet: &mut Wallet) -> Result<(packed::OutPoint, u128)> {
    let funding = wallet.funding()?;
    let (tx, quoted) = protocol::deposit(programs, node, pool, wallet, funding, 1000, 5000)?;
    let candidate = compose(node, programs, pool, Operation::Deposit, tx)?;
    let points = apply(
        node,
        programs,
        pool,
        wallet,
        &candidate,
        Bounds {
            debits: vec![asset_bound(&pool.assets[0], quoted.used_a), asset_bound(&pool.assets[1], quoted.used_b)],
            credits: vec![share_bound(pool, quoted.minted)],
        },
        "portfolio-increase",
    )?;
    pool.state = quoted.next;
    wallet.a = points[3].clone();
    wallet.b = points[4].clone();
    ensure!(protocol::value(node, &points[5])? == quoted.minted, "minted LP differs from quote");
    Ok((points[5].clone(), quoted.minted))
}

fn withdraw(node: &mut Backend, programs: &Programs, pool: &mut Pool, wallet: &mut Wallet, burn: u128, name: &str) -> Result<()> {
    let held = protocol::value(node, wallet.lp.as_ref().context("missing LP balance")?)?;
    let funding = wallet.funding()?;
    let (tx, quoted) = protocol::withdraw(programs, node, pool, wallet, funding, burn)?;
    let candidate = compose(node, programs, pool, Operation::Withdraw, tx)?;
    let points = apply(
        node,
        programs,
        pool,
        wallet,
        &candidate,
        Bounds {
            debits: vec![share_bound(pool, burn)],
            credits: vec![asset_bound(&pool.assets[0], quoted.paid_a), asset_bound(&pool.assets[1], quoted.paid_b)],
        },
        name,
    )?;
    pool.state = quoted.next;
    ensure!(
        protocol::value(node, &points[3])? == quoted.paid_a && protocol::value(node, &points[4])? == quoted.paid_b,
        "committed redemption differs from the quote"
    );
    wallet.lp = (held > burn).then(|| points[5].clone());
    Ok(())
}

struct Bounds {
    debits: Vec<AssetAmountBound>,
    credits: Vec<AssetAmountBound>,
}

fn apply(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut Pool,
    wallet: &Wallet,
    candidate: &ComparedCandidate,
    bounds: Bounds,
    name: &str,
) -> Result<Vec<packed::OutPoint>> {
    let owner = node.owner(wallet.key);
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: H256::from(ckb_hash::blake2b_256([name.as_bytes(), pool.identity.as_slice()].concat())),
        operation: name.into(),
        owner: owner.clone(),
        recipient: owner,
        debits: bounds.debits,
        credits: bounds.credits,
        subjects: vec![RecoverySubject::Type(pool.identity.clone()), RecoverySubject::Lock(pool.controller.clone())],
        maximum_fee_shannons: FEE,
        maximum_capacity_debit_shannons: 4 * CELL_CAPACITY + FEE,
        maximum_occupied_capacity_shannons: 100 * CELL_CAPACITY,
    })?;
    let points = candidate.execute(node, &programs.all(), intent, name, Some(BUDGET))?;
    pool.points = points[..3].to_vec();
    pool.revision += 1;
    Ok(points)
}

struct Observer {
    owners: [packed::Script; 2],
    book: SharePortfolio,
    watchers: [ShareSubscription; 2],
}

impl Observer {
    fn new(node: &Backend, pool: &Pool, owners: &[packed::Script; 2]) -> Result<Self> {
        let book = SharePortfolio::new(
            ShareScope {
                network: node.network_domain,
                share_type: pool.lp.clone(),
                pool_type_hash: pool.identity.calc_script_hash().unpack(),
                controller_code: pool.controller.code_hash().unpack(),
            },
            64,
        )
        .map_err(portfolio_error)?;
        let watchers = owners.clone().map(ShareSubscription::new);
        Ok(Self { owners: owners.clone(), book, watchers })
    }

    fn rebuild(&self, node: &Backend, pool: &Pool) -> Result<Self> {
        Self::new(node, pool, &self.owners)
    }

    fn poll(&mut self, node: &mut Backend, pool: &Pool, name: &str) -> Result<[ShareUpdate; 2]> {
        let tip =
            self.book.sync_from_node(&node.rpc, 4096).map_err(|error| anyhow::anyhow!("portfolio synchronization: {error:?}"))?;
        let [first, second] = &mut self.watchers;
        let updates = [first.update(&self.book).map_err(portfolio_error)?, second.update(&self.book).map_err(portfolio_error)?];
        let floor = self.book.snapshot(&pool.minimum).map_err(portfolio_error)?;
        ensure!(floor.total == super::quote::LOCKED_MINIMUM && floor.holdings.len() == 1, "locked supply changed");
        ensure!(
            updates[0].total + updates[1].total + floor.total == pool.state.total_lp,
            "indexed share supply differs from the pool"
        );
        node.records.push(json!({
            "case":format!("portfolio-{name}"),"status":"matched",
            "block":{"hash":prefixed(&tip.hash),"height":tip.height},"pool":prefixed(pool.identity.calc_script_hash().as_slice()),
            "total_supply":pool.state.total_lp.to_string(),"locked_minimum":floor.total.to_string(),
            "updates":updates.iter().zip(&self.owners).map(|(update, owner)| update_json(update, owner)).collect::<Vec<_>>(),
        }));
        Ok(updates)
    }
}

fn update_json(update: &ShareUpdate, owner: &packed::Script) -> Value {
    let holding = |value: &ShareHolding| {
        json!({"point":prefixed(value.out_point.as_slice()),"amount":value.amount.to_string(),
        "creation":{"hash":prefixed(&value.created_in.hash),"height":value.created_in.height}})
    };
    json!({"holder":prefixed(owner.calc_script_hash().as_slice()),"total":update.total.to_string(),
        "prior_tip":update.previous_tip.map(|tip|prefixed(&tip.hash)),"continuity":format!("{:?}",update.continuity),
        "added":update.added.iter().map(holding).collect::<Vec<_>>(),"removed":update.removed.iter().map(holding).collect::<Vec<_>>()})
}

fn asset_bound(asset: &packed::Script, amount: u128) -> AssetAmountBound {
    AssetAmountBound { asset: asset.clone(), encoding: AmountEncoding::U128Le, amount }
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

fn portfolio_error(error: super::share_portfolio::ShareError) -> anyhow::Error {
    anyhow::anyhow!("LP portfolio: {error:?}")
}
