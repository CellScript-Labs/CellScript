//! Compare sequential and atomic settlement of two exact-output Claim swaps.

use super::*;
use crate::claim_swap_plan::{quote_claim_swaps, ClaimSwapLeg, ClaimSwapQuote, MAX_LEGS};
use cellscript::runtime_errors::CellScriptRuntimeError;
use serde::Serialize;

#[path = "mixed_claim_swap.rs"]
mod mixed;
#[path = "claim_swap_recipe.rs"]
mod recipe;
pub(crate) use mixed::run as run_mixed;

#[path = "native_mixed_swap.rs"]
mod native;
pub(crate) use native::{run as run_native_mixed, Profile as NativeMixedProfile};

const CLAIM_AMOUNT: u128 = 600;
const MAXIMUM_INPUT: u128 = 550;
const BUDGET: CommitBudget = CommitBudget { cycles: 10_000_000, transaction_bytes: 12_288, witness_bytes: 2048 };

struct Leg {
    pool: Pool,
    vault: Position,
    ticket: packed::OutPoint,
    owner: u8,
    direction: quote::Direction,
    desired: u128,
}

impl Leg {
    fn snapshot(&self, node: &mut Backend, programs: &Programs, maximum_input: u128) -> Result<ClaimSwapLeg> {
        verify_pool_snapshot(node, programs, &self.pool)?;
        let [state, reserve_a, reserve_b] = self.pool.points.as_slice() else {
            anyhow::bail!("pool must have a state Cell and two reserve siblings");
        };
        observe_vault(node, &self.vault)?;
        let (ticket, _) = node.refresh(&self.ticket)?;
        ensure!(
            ticket.lock() == node.owner(self.owner) && ticket.type_().to_opt().as_ref() == Some(&self.vault.layout.claim_type),
            "claim owner or identity differs"
        );
        Ok(ClaimSwapLeg {
            inputs: [&self.vault.points[0], &self.vault.points[1], &self.ticket, state, reserve_a, reserve_b].map(Clone::clone),
            pool: hash(&self.pool.identity),
            claim: hash(&self.vault.layout.claim_type),
            assets: self.pool.assets.each_ref().map(hash),
            collateral: hash(&self.vault.asset),
            balance: value(node, &self.ticket)?,
            before: self.pool.state,
            direction: self.direction,
            output: self.desired,
            maximum_input,
        })
    }
}

fn verify_pool_snapshot(node: &mut Backend, programs: &Programs, pool: &Pool) -> Result<()> {
    let [state, _, _] = pool.points.as_slice() else {
        anyhow::bail!("pool must have a state Cell and two reserve siblings");
    };
    let (output, data) = node.refresh(state)?;
    let expected = protocol::pool_data(&programs.pool, node, pool, pool.state, pool.revision)?;
    ensure!(
        output.type_().to_opt().as_ref() == Some(&pool.identity) && output.lock() == pool.controller && data.as_ref() == expected,
        "pool state differs from the live Cell"
    );
    observe_pool_reserves(node, &pool.points, pool.state)
}

fn open_pools(
    node: &mut Backend,
    programs: &Programs,
    provider: &mut Wallet,
    assets: &[packed::Script; 2],
    nonce: u64,
) -> Result<[Pool; 2]> {
    let mut open = |fee, nonce, a, b| -> Result<Pool> {
        let (mut pool, tx) = protocol::initialise(&programs.pool, node, provider, assets.clone(), fee, nonce, a, b)?;
        let points = submit(node, programs, &tx, "claim-swap-initialise-and-provide")?;
        pool.points = points[..3].to_vec();
        provider.a = points[3].clone();
        provider.b = points[4].clone();
        let (payment, _) = node.refresh(&points[5])?;
        let (minimum, _) = node.refresh(&points[6])?;
        ensure!(
            payment.lock() == node.owner(provider.key)
                && minimum.lock() == pool.minimum
                && payment.type_().to_opt().as_ref() == Some(&pool.lp)
                && minimum.type_().to_opt().as_ref() == Some(&pool.lp)
                && value(node, &points[5])? == pool.state.total_lp - quote::LOCKED_MINIMUM
                && value(node, &points[6])? == quote::LOCKED_MINIMUM,
            "funded pool genesis did not pay both share allocations"
        );
        Ok(pool)
    };
    Ok([open(30, nonce, 80_000, 120_000)?, open(100, nonce + 1, 120_000, 80_000)?])
}

fn claim_funding(
    node: &mut Backend,
    programs: &Programs,
    provider: &mut Wallet,
    asset: &packed::Script,
    point: &packed::OutPoint,
    owner: u8,
) -> Result<[packed::OutPoint; 2]> {
    let remainder = value(node, point)?.checked_sub(2 * CLAIM_AMOUNT).context("claim fixture has insufficient assets")?;
    let funding = provider.funding()?;
    let outputs = vec![
        token_cell(&programs.pool.asset, node, asset, owner, CLAIM_AMOUNT)?,
        token_cell(&programs.pool.asset, node, asset, owner, CLAIM_AMOUNT)?,
        token_cell(&programs.pool.asset, node, asset, provider.key, remainder)?,
        cell(node.owner(provider.key), None, vec![]),
    ];
    let tx = node.build(&[point.clone(), funding], outputs, 3, vec![])?;
    let points = node.commit(&node.sign(&tx)?, "claim-swap-fund-two-independent-claims")?;
    Ok([points[0].clone(), points[1].clone()])
}

fn open_leg(
    node: &mut Backend,
    programs: &Programs,
    holder: &mut Wallet,
    funding: packed::OutPoint,
    pool: Pool,
    direction: quote::Direction,
    desired: u128,
) -> Result<Leg> {
    let sold = usize::from(direction == quote::Direction::BForA);
    let (mut vault, funded) = open(node, programs, pool.assets[sold].clone(), holder, funding)?;
    let ticket = deposit(node, programs, &mut vault, holder, funded, CLAIM_AMOUNT)?[2].clone();
    Ok(Leg { pool, vault, ticket, owner: holder.key, direction, desired })
}

#[derive(Default)]
struct SwapTransaction {
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
    witnesses: Vec<packed::WitnessArgs>,
}

fn claim_swap_outputs(node: &Backend, programs: &Programs, leg: &Leg, quote: &ClaimSwapQuote) -> Result<([Cell; 4], [Cell; 3])> {
    let [state, reserve, change] = leg.vault.debit_claim(node, programs, leg.owner, &leg.ticket, quote.swap.amount_in)?;
    let bought = usize::from(leg.direction == quote::Direction::AForB);
    let payment = token_cell(&programs.pool.asset, node, &leg.pool.assets[bought], leg.owner, quote.swap.amount_out)?;
    let successor = pool_successor(node, programs, &leg.pool, quote.swap.next, leg.pool.revision + 1)?;
    Ok(([state, reserve, payment, change], successor))
}

impl SwapTransaction {
    fn append_claim(
        &mut self,
        node: &Backend,
        programs: &Programs,
        leg: &Leg,
        snapshot: &ClaimSwapLeg,
        quote: &ClaimSwapQuote,
    ) -> Result<()> {
        let input_base = self.inputs.len() as u64;
        let output_base = self.outputs.len() as u64;
        let (claim, pool) = claim_swap_outputs(node, programs, leg, quote)?;
        self.inputs.extend(snapshot.inputs.iter().cloned());
        self.outputs.extend(claim);
        self.outputs.extend(pool);
        self.witnesses.extend(programs.witness(&[(0, input_base, output_base), (2, input_base, output_base)])?);
        self.witnesses.push(protocol::composed_swap_witness(
            &programs.pool,
            [input_base + 3, output_base + 4],
            leg.direction,
            SwapAmount::ExactOutput { output: quote.swap.amount_out, maximum_input: quote.maximum_input },
        )?);
        self.witnesses.extend([packed::WitnessArgs::default(), packed::WitnessArgs::default()]);
        Ok(())
    }

    fn finish(mut self, node: &Backend, payer: u8, fee: packed::OutPoint) -> Result<TransactionView> {
        self.inputs.push(fee);
        let change = self.outputs.len();
        self.outputs.push(cell(node.owner(payer), None, vec![]));
        node.build(&self.inputs, self.outputs, change, self.witnesses)
    }
}

fn candidate(
    node: &Backend,
    programs: &Programs,
    payer: u8,
    fee: packed::OutPoint,
    legs: &[Leg],
    plan: &[ClaimSwapLeg],
    quotes: &[ClaimSwapQuote],
) -> Result<TransactionView> {
    let mut transaction = SwapTransaction::default();
    for ((leg, snapshot), quote) in legs.iter().zip(plan).zip(quotes) {
        transaction.append_claim(node, programs, leg, snapshot, quote)?;
    }
    transaction.finish(node, payer, fee)
}

fn reject_batch_changes(
    node: &mut Backend,
    programs: &Programs,
    tx: &TransactionView,
    legs: &[Leg],
    quotes: &[ClaimSwapQuote],
) -> Result<()> {
    let [first, second] = legs else { anyhow::bail!("expected two Claim legs") };
    let quote = &quotes[1];
    let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
    witnesses[9] = protocol::composed_swap_witness(
        &programs.pool,
        [9, 11],
        second.direction,
        SwapAmount::ExactOutput { output: quote.swap.amount_out, maximum_input: quote.swap.amount_in - 1 },
    )?
    .as_bytes()
    .pack();
    let underfunded = tx.as_advanced_builder().set_witnesses(witnesses).build();
    node.reject(
        &underfunded,
        &programs.pool.pool,
        "claim-swap-batch-rejects-second-leg-cap",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;

    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    outputs[10] = outputs[10].clone().as_builder().lock(node.owner(first.owner)).build();
    let diverted_refund = tx.as_advanced_builder().set_outputs(outputs).build();
    node.reject(&diverted_refund, &programs.claims, "claim-swap-batch-rejects-redirected-refund", 47)?;
    for leg in legs {
        node.refresh(&leg.ticket)?;
        for point in &leg.pool.points {
            node.refresh(point)?;
        }
        for point in &leg.vault.points {
            node.refresh(point)?;
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Settlement {
    debit: u128,
    payout: u128,
    claim_refund: u128,
    refund_capacity: u64,
    vault_supply: u128,
    reserves: [u128; 2],
    lp_supply: u128,
    maximum_input: u128,
}

fn confirmed(
    node: &mut Backend,
    leg: &mut Leg,
    expected: &ClaimSwapQuote,
    points: &[packed::OutPoint],
    claim_capacity: u64,
) -> Result<Settlement> {
    let before = leg.vault.supply;
    leg.vault.continue_at(points, before - expected.swap.amount_in);
    let vault = observe_vault(node, &leg.vault)?;
    let bought = usize::from(leg.direction == quote::Direction::AForB);
    let owner = node.owner(leg.owner);
    let (payment, _) = node.refresh(&points[2])?;
    let (refund, _) = node.refresh(&points[3])?;
    ensure!(
        payment.lock() == owner
            && payment.type_().to_opt().as_ref() == Some(&leg.pool.assets[bought])
            && refund.lock() == owner
            && refund.type_().to_opt().as_ref() == Some(&leg.vault.layout.claim_type),
        "payout or residual claim differs from its holder's signed obligation"
    );
    observe_pool_reserves(node, &points[4..7], expected.swap.next)?;
    let payout = value(node, &points[2])?;
    let claim_refund = value(node, &points[3])?;
    let refund_capacity = u64::from(refund.capacity());
    ensure!(
        payout == leg.desired && claim_refund == expected.remaining_claim && refund_capacity == claim_capacity,
        "exact-output payout or claim refund differs from the quoted amount and capacity"
    );
    Ok(Settlement {
        debit: before - vault.balances.claim_backing,
        payout,
        claim_refund,
        refund_capacity,
        vault_supply: vault.balances.claim_backing,
        reserves: [expected.swap.next.reserve_a, expected.swap.next.reserve_b],
        lp_supply: expected.swap.next.total_lp,
        maximum_input: expected.maximum_input,
    })
}

fn execute(node: &mut Backend, programs: &Programs, payer: &mut Wallet, legs: &mut [Leg], label: &str) -> Result<Vec<Settlement>> {
    let plan = legs.iter().map(|leg| leg.snapshot(node, programs, MAXIMUM_INPUT)).collect::<Result<Vec<_>>>()?;
    let quotes = quote_claim_swaps(&plan)?;
    let capacities = legs.iter().map(|leg| Ok(u64::from(node.refresh(&leg.ticket)?.0.capacity()))).collect::<Result<Vec<_>>>()?;
    let fee = payer.funding()?;
    let planned = recipe::candidate(node, programs, payer.key, fee.clone(), legs, &plan, &quotes)?;
    let legacy = candidate(node, programs, payer.key, fee, legs, &plan, &quotes)?;
    let tx = &planned.transaction;
    ensure!(tx.data().as_slice() == legacy.data().as_slice(), "Recipe changed the unsigned Claim settlement");
    if legs.len() == MAX_LEGS {
        let mut cap_probe = legs[1].snapshot(node, programs, quotes[1].swap.amount_in - 1)?;
        ensure!(quote_claim_swaps(std::slice::from_ref(&cap_probe)).is_err(), "SDK admitted an insufficient exact-output cap");
        cap_probe.maximum_input = MAXIMUM_INPUT;
        ensure!(
            quote_claim_swaps(&[legs[0].snapshot(node, programs, MAXIMUM_INPUT)?, cap_probe]).is_ok(),
            "valid path became unavailable after SDK rejection"
        );
        reject_batch_changes(node, programs, tx, legs, &quotes)?;
    }
    let installed = programs.all();
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &installed, node, tx)?;
    let checked = &prepared.report["offline_report"];
    let checked_bundle = serde_json::from_value(checked["bundle"].clone())?;
    planned.layout.check_bundle(&checked_bundle)?;
    if let [first, _] = legs {
        let mut misbound = planned.definition.clone();
        let entry =
            misbound.actions.get_mut("redeem-1").and_then(|action| action.entry.as_mut()).context("missing second Claim Action")?;
        entry.script = bundle::script_identity(&first.vault.layout.claim_type)?;
        ensure!(misbound.plan()?.check_bundle(&checked_bundle).is_err(), "Recipe bound the second Claim to the first Claim's Script");
    }
    let bundle_hash = checked["bundle_hash"].clone();
    let expected_signed = node.sign(&legacy)?;
    let points = bundle::submit_prepared_with_budget(node, &installed, prepared, label, &BUDGET)?;
    let committed = node.records.last_mut().context("missing committed Claim settlement")?;
    ensure!(committed["transaction"] == prefixed(expected_signed.data().as_slice()), "Recipe changed the signed Claim settlement");
    committed["recipe"] = json!({"definition":planned.definition,"layout":planned.layout,"bundle_hash":bundle_hash,
        "reference_signed_hash":prefixed(&ckb_hash::blake2b_256(expected_signed.data().as_slice()))});
    legs.iter_mut()
        .zip(&quotes)
        .zip(capacities)
        .zip(points.chunks_exact(7))
        .map(|(((leg, quote), capacity), points)| confirmed(node, leg, quote, points, capacity))
        .collect()
}

pub(crate) fn run(node: &mut Backend, programs: &Programs) -> Result<()> {
    let keys = [node.key_labels[0], node.key_labels[1]];
    let [mut alice, mut bob] = deploy_and_fund(node, &programs.all(), [(keys[0], 28), (keys[1], 8)])?;
    let assets = protocol::issue_assets(&programs.pool, node, &mut alice, &mut bob)?;
    let [serial_a, serial_b] = open_pools(node, programs, &mut alice, &assets, 1)?;
    let [atomic_a, atomic_b] = open_pools(node, programs, &mut alice, &assets, 3)?;
    let [stock_a, stock_b] = [alice.a.clone(), alice.b.clone()];
    let [serial_a_funds, atomic_a_funds] = claim_funding(node, programs, &mut alice, &assets[0], &stock_a, keys[0])?;
    let [serial_b_funds, atomic_b_funds] = claim_funding(node, programs, &mut alice, &assets[1], &stock_b, keys[1])?;

    let mut serial = [
        open_leg(node, programs, &mut alice, serial_a_funds, serial_a, quote::Direction::AForB, 301)?,
        open_leg(node, programs, &mut bob, serial_b_funds, serial_b, quote::Direction::BForA, 276)?,
    ];
    let mut atomic = [
        open_leg(node, programs, &mut alice, atomic_a_funds, atomic_a, quote::Direction::AForB, 301)?,
        open_leg(node, programs, &mut bob, atomic_b_funds, atomic_b, quote::Direction::BForA, 276)?,
    ];
    let mut sequential = execute(node, programs, &mut alice, &mut serial[..1], "claim-swap-sequential-a-for-b")?;
    sequential.extend(execute(node, programs, &mut alice, &mut serial[1..], "claim-swap-sequential-b-for-a")?);
    let combined = execute(node, programs, &mut alice, &mut atomic, "claim-swap-atomic-two-owners")?;
    ensure!(sequential == combined, "atomic and sequential claim settlements differ");
    node.records.push(json!({"case":"claim-swap-batch-reconciled","status":"matched",
        "sequential":sequential,"atomic":combined,"sequential_fee_shannons":2 * super::super::backend::FEE,
        "atomic_fee_shannons":super::super::backend::FEE}));
    Ok(())
}
