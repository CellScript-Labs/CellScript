//! Native-capacity treasury and fee-free wallet liquidity under both fee routes.

use super::*;
use crate::finance_native_pool::{
    initialise_native_candidate, liquidity_candidate, observe_liquidity, principal, seed_wallet, NativePool, CKB,
};

fn move_capacity(tx: &TransactionView, from: usize, to: usize) -> TransactionView {
    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    outputs[from] = outputs[from].clone().as_builder().capacity(u64::from(outputs[from].capacity()) - 1).build();
    outputs[to] = outputs[to].clone().as_builder().capacity(u64::from(outputs[to].capacity()) + 1).build();
    tx.as_advanced_builder().set_outputs(outputs).build()
}

pub(super) fn native_trade(
    programs: &Programs,
    ledger: &mut Ledger,
    pool: &NativePool,
    wallet: &Wallet,
    step: &Value,
    quote: &Quote,
) -> TransactionView {
    let funding = ledger.seed_funding(wallet.key, 410 + pool.revision as u32);
    let state = decode_quoted_state(&ledger.live[&pool.points[0]].1, 30);
    let (fill, witness) = quote.transaction_quote(&programs.pool, state, false, Some(SHARE_BPS));
    assert_model_state(fill.next, step);
    assert_eq!((fill.amount_in, fill.amount_out), (number(step, "input"), number(step, "received")));
    assert_eq!(protocol_cut(fill.amount_in, quote.bps, SHARE_BPS), number(step, "protocol"));
    let mut outputs = pool.outputs(programs, step, pool.revision + 1);
    let a = principal(ledger, &wallet.a);
    let b = value(ledger, &wallet.b);
    let (a, b) = if quote.forward() { (a - fill.amount_in, b + fill.amount_out) } else { (a + fill.amount_out, b - fill.amount_in) };
    outputs.extend([
        native(wallet.key, a),
        token(&programs.asset, &pool.cells.token, wallet.key, b),
        cell(owner_lock(wallet.key), None, vec![]),
    ]);
    let inputs = [&pool.points[..], &[funding, wallet.a.clone(), wallet.b.clone()]].concat();
    ledger.build(&inputs, outputs, 5, vec![witness])
}

#[derive(Debug, PartialEq, Eq)]
struct NativeEffects {
    reserves: [u128; 2],
    collected: [u128; 2],
    minted: u128,
    burned: u128,
    supply: u128,
    custody_overhead: u64,
}

fn run_native(child: bool) -> NativeEffects {
    let mut programs = Programs::compile();
    let route = if child { "child" } else { "state-type" };
    programs.evidence_namespace = if child { "native-protocol-fee-child" } else { "native-protocol-fee-type" };
    let modules = VaultPrograms::compile(&mut programs, child);
    let executables = programs.all().into_iter().chain(modules.cells()).collect::<Vec<_>>();
    let mut ledger = modules.ledger(&programs, &[TRADER, GOVERNOR, BENEFICIARY, 0x71]);
    let (token_type, token_points) = issue(&mut ledger, &programs.asset, 0x71);
    let a = seed_wallet(TRADER, &mut ledger);
    let mut wallet = Wallet { key: TRADER, a, b: token_points[0].clone(), lp: None };
    let initial = [500 * CKB, 500_000];
    let mut operations = vec![
        json!({"kind":"swap_a", "amount":(20 * CKB).to_string(), "fee":75, "protocol_share":SHARE_BPS}),
        json!({"kind":"deposit", "a":(8 * CKB).to_string(), "b":"20000"}),
        json!({"kind":"swap_b", "amount":"8000", "fee":75, "protocol_share":SHARE_BPS}),
        json!({"kind":"swap_a_out", "amount":"5000", "fee":125, "protocol_share":SHARE_BPS}),
        json!({"kind":"swap_b_out", "amount":(10 * CKB).to_string(), "fee":125, "protocol_share":SHARE_BPS}),
        json!({"kind":"withdraw", "shares":"1000000"}),
    ];
    let provisional = model_with_reserves(initial, &operations);
    let minted = number(&provisional[2], "minted");
    operations.push(json!({"kind":"withdraw", "shares":(minted - 1_000_000).to_string()}));
    let trace = model_with_reserves(initial, &operations);
    let (mut pool, genesis) =
        initialise_native_candidate(&programs, &mut ledger, token_type.clone(), &wallet, &trace[0], Some([0, 0]));
    let custody = Custody { pool_id: pool.cells.identity.calc_script_hash(), assets: [None, Some(token_type)] };
    let mut policy = genesis_policy();
    let mut treasury = Treasury { balance: [0; 2], transcript: [0; 32] };
    let cells = modules.genesis_outputs(&custody, &treasury);
    let custody_overhead = cells.iter().map(|(output, _)| u64::from(output.capacity())).sum::<u64>();
    let genesis = attach_genesis(&ledger, &genesis, &modules.fee_output(&custody, &policy));
    let genesis = append_genesis(&ledger, &genesis, &cells);
    ledger.reject(&move_capacity(&genesis, 7, 10), &["Outputs[9].Type"], "native-vault-genesis-requires-zero-principal");
    let output = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &genesis, "native-fee-genesis");
    pool.observe(&ledger, &output, &trace[0], 0);
    wallet.a = output[3].clone();
    wallet.b = output[4].clone();
    let genesis_lp = output[5].clone();
    let mut points = [output[9].clone(), output[10].clone(), output[11].clone()];
    let funding = ledger.seed_funding(GOVERNOR, 301);
    policy = Policy { epoch: 1, base: 75, exact_output: 125, ..policy };
    let update = update_transaction(&ledger, &output[8], &funding, policy.encode(&modules.fee, &custody.pool_id));
    let mut fee_point =
        checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &update, "native-fee-governance")[0].clone();

    for (index, operation) in operations.iter().enumerate() {
        let step = &trace[index + 1];
        let name = operation["kind"].as_str().unwrap();
        let mode = match name {
            "swap_a" => 1,
            "swap_b" => 2,
            "swap_a_out" => 10,
            "swap_b_out" => 11,
            "deposit" | "withdraw" => {
                let funding = ledger.seed_funding(wallet.key, 720 + pool.revision as u32);
                let (tx, change) = liquidity_candidate(&programs, &ledger, &pool, &wallet, &funding, step, Some([0, 0]));
                if name == "deposit" {
                    let (with_fee, _) =
                        liquidity_candidate(&programs, &ledger, &pool, &wallet, &funding, step, Some([75, policy.epoch]));
                    ledger.reject(&with_fee, &["Inputs[0].Lock"], "liquidity-entry-rejects-an-authored-swap-fee");
                }
                let out = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &tx, name);
                observe_liquidity(&ledger, &mut pool, &mut wallet, step, &out, change);
                assert!(points.iter().chain(std::iter::once(&fee_point)).all(|point| ledger.live.contains_key(point)));
                report(&format!("{route} native {name}"), &ledger);
                continue;
            }
            _ => unreachable!(),
        };
        let quote = Quote { mode, amount: number(operation, "amount"), epoch: policy.epoch, bps: operation["fee"].as_u64().unwrap() };
        let swap = native_trade(&programs, &mut ledger, &pool, &wallet, step, &quote);
        let (swap, next_fee) = attach_fee(&ledger, &modules.fee, &swap, &custody.pool_id, &fee_point, &policy, &quote);
        let mut next = treasury.clone();
        next.balance[usize::from(!quote.forward())] += number(step, "protocol");
        next.transcript = transition_receipt(&ledger, &swap, &custody, &points[0]);
        let swap = add_treasury(&ledger, &swap, &custody, &modules.state, &points, &next);
        if index == 0 {
            ledger.reject(&move_capacity(&swap, 8, 5), &["Inputs[7].Type"], "native-accrual-requires-exact-shannon-backing");
        }
        let out = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &swap, name);
        pool.observe(&ledger, &out, step, pool.revision + 1);
        wallet.a = out[3].clone();
        wallet.b = out[4].clone();
        fee_point = out[6].clone();
        points = [out[7].clone(), out[8].clone(), out[9].clone()];
        assert_eq!(principal(&ledger, &points[1]), next.balance[0]);
        assert_eq!(value(&ledger, &points[1]), next.balance[0]);
        assert_eq!(value(&ledger, &points[2]), next.balance[1]);
        report(&format!("{route} native {name}"), &ledger);
        policy = next_fee;
        treasury = next;
    }
    assert!(wallet.lp.is_none());
    assert!(ledger.live.contains_key(&genesis_lp));
    let collected = treasury.balance;
    let first = [10_000, 1];
    let last = [collected[0] - first[0], collected[1] - first[1]];
    for (index, payout) in [first, last].into_iter().enumerate() {
        let mut next = treasury.clone();
        next.balance = [treasury.balance[0] - payout[0], treasury.balance[1] - payout[1]];
        let funding = ledger.seed_funding(BENEFICIARY, 500 + index as u32);
        let tx = collect(&programs, &ledger, &custody, &modules.state, &points, &funding, &next, payout, BENEFICIARY);
        if index == 0 {
            ledger.reject(&move_capacity(&tx, 5, 3), &["Inputs[1].Type"], "native-payout-must-equal-the-liability-reduction");
        }
        let out = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &tx, "collect-native-protocol-fees");
        assert_eq!(principal(&ledger, &out[3]), payout[0]);
        assert_eq!(value(&ledger, &out[4]), payout[1]);
        points = [out[0].clone(), out[1].clone(), out[2].clone()];
        assert_eq!(principal(&ledger, &points[1]), next.balance[0]);
        assert!(pool.points.iter().chain(std::iter::once(&fee_point)).all(|point| ledger.live.contains_key(point)));
        report(&format!("{route} native collection"), &ledger);
        treasury = next;
    }
    assert_eq!(treasury.balance, [0; 2]);
    assert_eq!(points.iter().map(|point| u64::from(ledger.live[point].0.capacity())).sum::<u64>(), custody_overhead);
    let state = decode_quoted_state(&ledger.live[&pool.points[0]].1, 30);
    assert_eq!(state.total_lp, number(&trace[0], "supply"));
    NativeEffects {
        reserves: [state.reserve_a, state.reserve_b],
        collected,
        minted,
        burned: minted,
        supply: state.total_lp,
        custody_overhead,
    }
}

#[test]
fn native_fee_vault_and_liquidity_match_in_both_hook_routes() {
    let child = run_native(true);
    let receipt = run_native(false);
    assert_eq!(child, receipt);
    println!("{child:?}");
}
