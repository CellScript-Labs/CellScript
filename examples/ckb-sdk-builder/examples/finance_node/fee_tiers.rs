//! Verify retained fees in existing constant-product pools at fixed fee tiers.

use super::{
    backend::{prefixed, Backend, FEE},
    bundle, checked_operation_with_budget, operations, pool_discovery,
    protocol::{self, Pool, Programs, SwapAmount, Wallet},
    quote::{self, Direction, PoolState},
    recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters},
    route_search::Trade,
    split_route, CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::fixed_cell_builder::{fixed_cell_contracts, FixedCellContract};
use cellscript_ckb_adapter::recovery::RecoverySubject;
use ckb_types::{packed, prelude::*, H256};
use serde_json::json;

const BUDGET: CommitBudget = CommitBudget { cycles: 6_000_000, transaction_bytes: 4096, witness_bytes: 512 };
const INPUT_MAX: u128 = 700;

pub fn run(
    node: &mut Backend,
    programs: &Programs,
    trader: &mut Wallet,
    provider: &mut Wallet,
    assets: [packed::Script; 2],
) -> Result<()> {
    operations::split_wallets(node, programs, trader, provider, &assets)?;
    let contract = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing fixed PoolState contract")?;
    let mut roundoff_seen = false;
    let mut pools = Vec::new();
    for (nonce, fee_bps) in [(901, 0), (902, 30), (903, 1000)] {
        let mut pool = operations::initialise_at_fee(node, programs, provider, assets.clone(), nonce, [10_000, 50_000], fee_bps)?;
        let initial = read_pool(node, programs, &pool, &contract)?;
        ensure!(initial.fee_bps == fee_bps, "committed fee tier differs from the requested creation");
        for (direction, amount) in [
            (Direction::AForB, SwapAmount::ExactInput { gross: 334, minimum_output: 1 }),
            (Direction::BForA, SwapAmount::ExactInput { gross: 503, minimum_output: 1 }),
            (Direction::AForB, SwapAmount::ExactOutput { output: 103, maximum_input: INPUT_MAX }),
            (Direction::BForA, SwapAmount::ExactOutput { output: 103, maximum_input: INPUT_MAX }),
        ] {
            roundoff_seen |= execute(node, programs, &mut pool, trader, &contract, direction, amount)?;
        }
        pools.push(pool);
    }
    ensure!(roundoff_seen, "fixture missed an exact-output case that retains a whole output unit");
    route_across_tiers(node, programs, trader, &assets, &mut pools)
}

fn route_across_tiers(
    node: &mut Backend,
    programs: &Programs,
    trader: &mut Wallet,
    assets: &[packed::Script; 2],
    pools: &mut [Pool],
) -> Result<()> {
    let prior = pools.iter().map(|pool| pool.points[0].clone()).collect::<Vec<_>>();
    split_route::execute(
        node,
        programs,
        pools,
        trader,
        assets,
        split_route::Execution {
            trade: Trade::ExactInput { gross: 3000, minimum_output: 12_000 },
            hops: 1,
            label: "atomic-split-across-fixed-fee-tiers",
        },
    )?;
    let selected = pools
        .iter()
        .zip(&prior)
        .filter_map(|(pool, predecessor)| (pool.points[0] != *predecessor).then_some(pool.state.fee_bps))
        .collect::<Vec<_>>();
    ensure!(selected == [0, 30], "the two lower-fee venues should win at the measured reserve levels");
    node.refresh(&prior[2]).context("unselected higher-fee predecessor is missing")?;
    let record = node.records.last_mut().context("missing mixed-tier split receipt")?;
    record["mixed_fee_selection"] = json!({
        "observed_fee_tiers_bps":pools.iter().map(|pool|pool.state.fee_bps).collect::<Vec<_>>(),
        "selected_fee_tiers_bps":selected,
        "unselected_predecessor":prefixed(prior[2].as_slice()),
    });
    Ok(())
}

fn execute(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut Pool,
    wallet: &mut Wallet,
    contract: &FixedCellContract,
    direction: Direction,
    amount: SwapAmount,
) -> Result<bool> {
    let before = read_pool(node, programs, pool, contract)?;
    let sold = usize::from(direction == Direction::BForA);
    let bought = 1 - sold;
    let reserves = [before.reserve_a, before.reserve_b];
    let invariant = Invariant { reserve_in: reserves[sold], reserve_out: reserves[bought], fee_bps: before.fee_bps };
    let (mode, input, output, cap) = match amount {
        SwapAmount::ExactInput { gross, .. } => ("exact-input", gross, invariant.highest_output(gross), gross),
        SwapAmount::ExactOutput { output, maximum_input } => {
            let required = (1..=maximum_input)
                .find(|&input| invariant.holds(input, output))
                .context("oracle found no exact-output input within cap")?;
            ensure!(
                matches!(quote::swap_exact_out(before, direction, output, required - 1),
                Err(quote::QuoteError::MaximumExceeded { maximum, actual, .. }) if maximum == required - 1 && actual == required),
                "one-under exact-output cap was not rejected"
            );
            ("exact-output", required, output, maximum_input)
        }
    };
    let direction_label = if sold == 0 { "a-for-b" } else { "b-for-a" };
    let label = format!("fixed-fee-{}-{mode}-{direction_label}", before.fee_bps);
    let predecessor = pool.points[0].clone();
    let funding = wallet.funding.last().context("no remaining real funding Cell")?.clone();
    let wallet_before = read_wallet(node, wallet, &pool.assets)?;
    let (transaction, quoted) = protocol::swap_trade(programs, node, pool, wallet, funding.clone(), direction, amount)?;
    ensure!(
        quoted.amount_in == input && quoted.amount_out == output && quoted.priced_output == invariant.highest_output(input),
        "SDK quote differs from the independent reserve product search"
    );
    ensure!(
        quoted.fee_numerator == input * u128::from(before.fee_bps)
            && quoted.effective_input_numerator + quoted.fee_numerator == input * quoted.fee_denominator
            && quoted.fee_denominator == quote::FEE_DENOMINATOR,
        "scaled fee and effective input do not reconcile"
    );
    ensure!(
        quoted.input_refund == cap - input && quoted.retained_output == quoted.priced_output - output,
        "rounding or unused cap differs from the independent quote"
    );
    ensure!(transaction.outputs().len() == 6 && transaction.inputs().len() == 6, "unexpected settlement shape for fixed-fee swap");
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, &transaction)?;
    let bound =
        |index: usize, amount| AssetAmountBound { asset: pool.assets[index].clone(), encoding: AmountEncoding::U128Le, amount };
    let owner = node.owner(wallet.key);
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: H256::from(ckb_hash::blake2b_256([label.as_bytes(), predecessor.as_slice()].concat())),
        operation: label.clone(),
        owner: owner.clone(),
        recipient: owner,
        debits: vec![bound(sold, cap), bound(bought, 0)],
        credits: vec![bound(bought, output)],
        subjects: vec![RecoverySubject::Type(pool.identity.clone()), RecoverySubject::Lock(pool.controller.clone())],
        maximum_fee_shannons: FEE,
        maximum_capacity_debit_shannons: FEE,
        maximum_occupied_capacity_shannons: 180_000_000_000,
    })?;
    let points = checked_operation_with_budget(node, programs, &prepared, intent, &label, Some(BUDGET))?;
    ensure!(wallet.funding()? == funding, "committed fixed-fee swap used different wallet funding");
    operations::apply_swap(pool, wallet, points, quoted.next);

    let after = read_pool(node, programs, pool, contract)?;
    let actual = [after.reserve_a, after.reserve_b];
    let wallet_after = read_wallet(node, wallet, &pool.assets)?;
    ensure!(
        actual[sold] == reserves[sold] + input
            && actual[bought] == reserves[bought] - output
            && wallet_after[sold] == wallet_before[sold] - input
            && wallet_after[bought] == wallet_before[bought] + output,
        "actual reserves and wallet deltas do not balance the fixed-fee swap"
    );
    ensure!(
        after.fee_bps == before.fee_bps && after.total_lp == before.total_lp && actual[0] * actual[1] >= reserves[0] * reserves[1],
        "immutable fee, LP supply or reserve product changed unexpectedly"
    );
    let record = node.records.last_mut().context("missing fixed-fee swap receipt")?;
    record["fee_accounting"] = json!({
        "pool_type_hash":prefixed(pool.identity.calc_script_hash().as_slice()),
        "predecessor":prefixed(predecessor.as_slice()),"successor":prefixed(pool.points[0].as_slice()),
        "mode":mode,"direction":direction_label,"fee_bps":before.fee_bps,
        "gross_input":input.to_string(),"output":output.to_string(),"input_cap":cap.to_string(),"input_left_in_wallet":(cap - input).to_string(),
        "effective_input_numerator":quoted.effective_input_numerator.to_string(),"reserve_fee_numerator":quoted.fee_numerator.to_string(),
        "pricing_denominator":quoted.fee_denominator.to_string(),"rounded_output_retained":quoted.retained_output.to_string(),
        "protocol_fee_paid":"0","extension_fee_paid":"0","separate_lp_fee_cell":false,
        "reserves_before":reserves.map(|value| value.to_string()),"reserves_after":actual.map(|value| value.to_string()),
        "wallet_before":wallet_before.map(|value| value.to_string()),"wallet_after":wallet_after.map(|value| value.to_string()),
        "lp_supply":after.total_lp.to_string(),"network_fee_shannons":FEE,"one_under_cap_rejected":mode=="exact-output",
    });
    Ok(quoted.retained_output != 0)
}

struct Invariant {
    reserve_in: u128,
    reserve_out: u128,
    fee_bps: u64,
}

impl Invariant {
    // Search for the spend and credit in the product inequality, independently
    // of the divisions and rounding in the quote implementation.
    fn holds(&self, input: u128, output: u128) -> bool {
        const DENOMINATOR: u128 = 10_000;
        let increase = input * (DENOMINATOR - u128::from(self.fee_bps));
        (self.reserve_in * DENOMINATOR + increase) * (self.reserve_out - output) >= self.reserve_in * self.reserve_out * DENOMINATOR
    }

    fn highest_output(&self, input: u128) -> u128 {
        (1..self.reserve_out).take_while(|&output| self.holds(input, output)).last().unwrap_or_default()
    }
}

fn read_pool(node: &mut Backend, programs: &Programs, pool: &Pool, contract: &FixedCellContract) -> Result<PoolState> {
    let (output, data) = node.refresh(&pool.points[0])?;
    let (state, revision) = pool_discovery::read_state(contract, &data)?;
    ensure!(
        output.lock() == pool.controller
            && output.type_().to_opt().as_ref() == Some(&pool.identity)
            && state == pool.state
            && revision == pool.revision
            && data == protocol::pool_data(programs, node, pool, state, revision)?,
        "committed state differs from the pool identity or expected balances"
    );
    for (asset, amount) in [state.reserve_a, state.reserve_b].into_iter().enumerate() {
        let (output, data) = node.refresh(&pool.points[asset + 1])?;
        let (expected, expected_data) = protocol::reserve(programs, pool, asset, amount)?;
        ensure!(
            output.lock() == expected.lock() && output.type_() == expected.type_() && data == expected_data,
            "committed reserve bytes differ from the decoded state"
        );
    }
    Ok(state)
}

fn read_wallet(node: &mut Backend, wallet: &Wallet, assets: &[packed::Script; 2]) -> Result<[u128; 2]> {
    let owner = node.owner(wallet.key);
    let mut amounts = [0; 2];
    for (index, point) in [&wallet.a, &wallet.b].into_iter().enumerate() {
        let (output, _) = node.refresh(point)?;
        ensure!(
            output.lock() == owner && output.type_().to_opt().as_ref() == Some(&assets[index]),
            "wallet token has unexpected identity"
        );
        amounts[index] = protocol::value(node, point)?;
    }
    Ok(amounts)
}
