//! Execute a migration quote using the existing signed withdrawal, swap and deposit paths.

use super::*;
use liquidity_migration::{quote_funded_migration, quote_migration, MigrationError, PoolSnapshot, Rebalance, Request};
use settlement_batch::{Action, Holding, Market};

fn snapshot(ledger: &Ledger, pool: &Pool) -> PoolSnapshot {
    PoolSnapshot {
        predecessor: pool.points[0].clone(),
        market: Market {
            pool: pool.identity.calc_script_hash().unpack(),
            assets: pool.assets.each_ref().map(|type_script| type_script.calc_script_hash().unpack()),
            lp_asset: pool.lp.calc_script_hash().unpack(),
            state: quoted_state(ledger, pool),
        },
    }
}

fn append_state(mut operation: Value, next: quote::PoolState) -> Value {
    operation["a"] = json!(next.reserve_a.to_string());
    operation["b"] = json!(next.reserve_b.to_string());
    operation["supply"] = json!(next.total_lp.to_string());
    operation
}

#[test]
fn migration_quote_matches_existing_signed_withdraw_swap_and_deposit_groups() {
    let mut programs = Programs::compile();
    programs.evidence_namespace = "migration";
    let mut ledger = Ledger::new(&programs.all(), &[0x41, 0x42, 0x61, 0x62]);
    let (asset_a, [old_a, new_a]) = issue(&mut ledger, &programs.asset, 0x41);
    let (asset_b, [old_b, new_b]) = issue(&mut ledger, &programs.asset, 0x42);
    let mut owner = Wallet { key: 0x61, a: old_a, b: old_b, lp: None };
    let mut destination_provider = Wallet { key: 0x62, a: new_a, b: new_b, lp: None };
    let source_genesis = quote::initialise(100_000, 500_000, 30, 1).unwrap();
    let target_genesis = quote::initialise(100_000, 200_000, 50, 1).unwrap();
    let assets = [asset_a, asset_b];
    let (mut source, _) = initialise_configured(
        &programs,
        &mut ledger,
        assets.clone(),
        &mut owner,
        &append_state(json!({}), source_genesis.next),
        30,
        3,
        5000,
    );
    let (mut target, _) = initialise_configured(
        &programs,
        &mut ledger,
        assets,
        &mut destination_provider,
        &append_state(json!({}), target_genesis.next),
        50,
        4,
        5200,
    );
    let before = [snapshot(&ledger, &source), snapshot(&ledger, &target)];
    let request = Request {
        owner: owner_lock(owner.key).calc_script_hash().unpack(),
        shares_to_burn: 10_000,
        minimum_withdrawal: [4000, 20_000],
        minimum_new_shares: 1,
        rebalance: Some(Rebalance { currency_in: before[1].market.assets[1], amount_in: 2000, minimum_output: 900 }),
    };
    let estimate = quote_migration(&before[0], &before[1], request).unwrap();
    assert_eq!(
        quote_funded_migration(&before[0], &before[1], Some(&before[1]), request, [10_000, 30_000]),
        Err(MigrationError::RepeatedPool)
    );
    assert_eq!(estimate.predecessors, [source.points[0].clone(), target.points[0].clone()]);
    let steps = &estimate.candidates.steps;

    let withdraw_state = &steps[0];
    let paid = [
        withdraw_state.before.reserve_a - withdraw_state.after.reserve_a,
        withdraw_state.before.reserve_b - withdraw_state.after.reserve_b,
    ];
    let step = append_state(
        json!({"burned":request.shares_to_burn.to_string(),"paidA":paid[0].to_string(),"paidB":paid[1].to_string()}),
        withdraw_state.after,
    );
    let [a, b] = withdraw(&programs, &mut ledger, &mut source, &mut owner, &step, 5300);
    owner.a = a;
    owner.b = b;
    assert_eq!(quoted_state(&ledger, &source), steps[0].after);

    let swap_state = &steps[1];
    let Action::SwapExactInput { direction: quote::Direction::BForA, amount, .. } = swap_state.operation.action else {
        panic!("expected the migration's rebalance on the destination pool");
    };
    let payout = swap_state.before.reserve_a - swap_state.after.reserve_a;
    let step = append_state(json!({"operation":"swap_b","input":amount.to_string(),"received":payout.to_string()}), swap_state.after);
    let tx = swap_transaction(&programs, &mut ledger, &target, &owner, &step, 5400);
    let points = checked_commit(&programs, &mut ledger, &tx, "migration-rebalance-destination");
    target.points = points[..3].to_vec();
    target.revision += 1;
    owner.a = points[3].clone();
    owner.b = points[4].clone();
    assert_eq!(quoted_state(&ledger, &target), steps[1].after);

    let deposit_state = &steps[2];
    let Action::Deposit { offered, minimum_shares } = deposit_state.operation.action else {
        panic!("expected the migration's deposit");
    };
    let step = append_state(json!({}), deposit_state.after);
    let mut outputs = state_outputs(&programs, &target, &step);
    outputs.extend([
        token(&programs.asset, &target.assets[0], owner.key, estimate.returned[0]),
        token(&programs.asset, &target.assets[1], owner.key, estimate.returned[1]),
        shares(&programs.lp, &target, owner_lock(owner.key), estimate.new_shares),
        cell(owner_lock(owner.key), None, vec![]),
    ]);
    let funding = ledger.seed_funding(owner.key, 5500);
    let mut inputs = target.points.clone();
    inputs.extend([funding, owner.a.clone(), owner.b.clone()]);
    let tx = ledger.build(
        &inputs,
        outputs,
        6,
        vec![
            witness(&programs.pool, 3, 0, offered[0], offered[1], minimum_shares, 0, 0, owner.key),
            programs.asset.witness(&[]),
            programs.asset.witness(&[]),
        ],
    );
    let points = checked_commit(&programs, &mut ledger, &tx, "migration-deposit-with-quoted-refunds");
    target.points = points[..3].to_vec();
    target.revision += 1;
    assert_eq!(quoted_state(&ledger, &target), steps[2].after);
    let ledger_amounts = [value(&ledger, &points[3]), value(&ledger, &points[4]), value(&ledger, &points[5])];
    let after_markets = [snapshot(&ledger, &source).market, snapshot(&ledger, &target).market];
    let keys = [after_markets[1].assets[0], after_markets[1].assets[1], after_markets[1].lp_asset];
    let final_holdings = keys
        .into_iter()
        .zip(ledger_amounts)
        .map(|(asset, amount)| Holding { owner: request.owner, asset, amount })
        .collect::<Vec<_>>();
    estimate.candidates.reconcile(&after_markets, &final_holdings).unwrap();

    let archives = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/migration");
    ledger.archive(&archives, &programs.all());
}
