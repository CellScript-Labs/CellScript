//! Settle a native Claim payout and wallet purchase in two independent pools.

#[path = "native_mixed_recovery.rs"]
mod recovery;

use super::*;
use crate::{
    claim_swap_plan::{quote_mixed_native_swaps, WalletSwapLeg, WalletSwapQuote},
    native_capacity::quote_change,
    native_pool::{self, wallet_output, Pool},
    wallet_sweep::{self, SweepMinimum, WalletSweep},
};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation as LiveCell;
use native_claims::{fund_payment_storage, measured, set_capacity};
use quote::Direction;

const CKB: u128 = native_pool::CKB;
const CLAIM_PAYOUT: u128 = 10 * CKB;
const CLAIM_LIMIT: u128 = 12_000;
const CLAIM_BALANCE: u128 = 15_000;
const WALLET_PAYOUT: u128 = 5_000;
const WALLET_LIMIT: u128 = 8 * CKB;
const CLAIM_CELLS: usize = 8;
const WALLET_CELLS: usize = 6;
const SWEEP_INPUTS: usize = 3;
const SWEEP_OUTPUTS: usize = 2;
const SWEEP_MINIMUM: SweepMinimum = SweepMinimum { native: 100_000_000_000, tokens: 100 };

type Outcome = ([serde_json::Value; 2], Option<[serde_json::Value; 2]>);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    Swap,
    Sweep,
    RecoverSweep,
}

impl Profile {
    pub(crate) fn lane(self) -> &'static str {
        match self {
            Self::Swap => "native-mixed-claim-swap",
            Self::Sweep => "native-mixed-claim-sweep",
            Self::RecoverSweep => "native-mixed-sweep-recovery",
        }
    }
}

enum Settlement<'a> {
    Staged,
    Atomic(Option<&'a recovery::Approval>),
}

struct ClaimTrade {
    pool: Pool,
    vault: Position,
    ticket: packed::OutPoint,
    storage: packed::OutPoint,
    funding: packed::OutPoint,
}

struct WalletTrade {
    pool: Pool,
    funding: packed::OutPoint,
    assets: [packed::OutPoint; 2],
}

fn live_pool(node: &mut Backend, programs: &Programs, pool: &Pool) -> Result<[packed::OutPoint; 3]> {
    let points: [_; 3] = pool.points.clone().try_into().ok().context("native pool requires three predecessor Cells")?;
    for (point, expected) in points.iter().zip(pool.outputs(&programs.pool, pool.state, pool.revision)?) {
        ensure!(node.refresh(point)? == expected, "live native pool predecessor differs from the planned Cell");
    }
    ensure!(u128::from(pool.native(node)?.tradable()) == pool.state.reserve_a, "native pool principal differs");
    Ok(points)
}

fn untyped_owner(node: &mut Backend, point: &packed::OutPoint, owner: u8) -> Result<Cell> {
    let (output, data) = node.refresh(point)?;
    ensure!(output.type_().is_none() && output.lock() == node.owner(owner) && data.is_empty(), "expected an empty owner Cell");
    Ok((output, data))
}

impl ClaimTrade {
    fn quote_input(&self, node: &mut Backend, programs: &Programs, owner: u8) -> Result<ClaimSwapLeg> {
        let [state, native, token] = live_pool(node, programs, &self.pool)?;
        observe_vault(node, &self.vault)?;
        let (ticket, _) = node.refresh(&self.ticket)?;
        ensure!(
            ticket.lock() == node.owner(owner) && ticket.type_().to_opt().as_ref() == Some(&self.vault.layout.claim_type),
            "native purchase Claim differs from the live holder and Type"
        );
        let storage = untyped_owner(node, &self.storage, owner)?;
        ensure!(measured(&storage)?.available == 0, "payout storage input must contain exactly its occupied capacity");
        untyped_owner(node, &self.funding, owner)?;
        let balance = value(node, &self.ticket)?;
        Ok(ClaimSwapLeg {
            inputs: [self.vault.points[0].clone(), self.vault.points[1].clone(), self.ticket.clone(), state, native, token],
            pool: hash(&self.pool.cells.identity),
            claim: hash(&self.vault.layout.claim_type),
            assets: [[0; 32], hash(&self.pool.cells.token)],
            collateral: hash(&self.vault.asset),
            balance,
            before: self.pool.state,
            direction: Direction::BForA,
            output: CLAIM_PAYOUT,
            maximum_input: CLAIM_LIMIT.min(balance),
        })
    }

    fn append(
        &self,
        tx: &mut SwapTransaction,
        node: &Backend,
        programs: &Programs,
        owner: u8,
        leg: &ClaimSwapLeg,
        quote: &ClaimSwapQuote,
    ) -> Result<()> {
        ensure!(tx.inputs.is_empty() && tx.outputs.is_empty(), "native Claim must occupy the transaction prefix");
        tx.inputs.extend(leg.inputs.iter().cloned());
        tx.inputs.extend([self.storage.clone(), self.funding.clone()]);
        let [state, reserve, mut refund] = self.vault.debit_claim(node, programs, owner, &self.ticket, quote.swap.amount_in)?;
        set_capacity(&mut refund, node.live[&self.ticket].0.capacity().unpack());
        let payout = wallet_output(node, owner, quote.swap.amount_out)?;
        tx.outputs.extend([state, reserve, payout, refund]);
        tx.outputs.extend(self.pool.outputs(&programs.pool, quote.swap.next, self.pool.revision + 1)?);
        let input_capacity = tx.inputs.iter().try_fold(0u64, |total, point| {
            total.checked_add(node.live[point].0.capacity().unpack()).context("native Claim capacity overflow")
        })?;
        let mut change = cell(node.owner(owner), None, vec![]);
        let change_capacity =
            quote_change(input_capacity, tx.outputs.iter().map(|(output, data)| (output.clone(), data.len())), 0, &change.0, 0)
                .map_err(|error| anyhow::anyhow!("native Claim change: {error:?}"))?
                .context("native Claim change requires its existing owner role")?;
        set_capacity(&mut change, change_capacity);
        tx.outputs.push(change);
        tx.witnesses = programs.witness(&[(0, 0, 0), (2, 0, 0)])?;
        tx.witnesses.push(protocol::composed_swap_witness(
            &programs.pool,
            [3, 4],
            Direction::BForA,
            SwapAmount::ExactOutput { output: quote.swap.amount_out, maximum_input: quote.maximum_input },
        )?);
        tx.witnesses.resize(CLAIM_CELLS, packed::WitnessArgs::default());
        Ok(())
    }

    fn confirmed(
        &mut self,
        node: &mut Backend,
        owner: u8,
        quote: &ClaimSwapQuote,
        points: &[packed::OutPoint],
        claim_capacity: u64,
    ) -> Result<serde_json::Value> {
        self.vault.continue_at(points, self.vault.supply - quote.swap.amount_in);
        let vault = observe_vault(node, &self.vault)?;
        let payout = untyped_owner(node, &points[2], owner)?;
        let (refund, data) = node.refresh(&points[3])?;
        let correct_refund = if quote.remaining_claim == 0 {
            refund.type_().is_none() && data.is_empty()
        } else {
            refund.type_().to_opt().as_ref() == Some(&self.vault.layout.claim_type)
                && value(node, &points[3])? == quote.remaining_claim
        };
        ensure!(
            refund.lock() == node.owner(owner)
                && u64::from(refund.capacity()) == claim_capacity
                && correct_refund
                && u128::from(measured(&payout)?.available) == quote.swap.amount_out,
            "confirmed native payout or Claim refund differs"
        );
        let change = untyped_owner(node, &points[7], owner)?;
        self.pool.observe(node, &points[4..7], quote.swap.next, self.pool.revision + 1)?;
        Ok(json!({"debit":quote.swap.amount_in,"payout":quote.swap.amount_out,"remaining_claim":quote.remaining_claim,
            "claim_capacity":claim_capacity,"vault_supply":vault.balances.claim_backing,"change":u64::from(change.0.capacity()),
            "reserves":[self.pool.state.reserve_a,self.pool.state.reserve_b],"lp_supply":self.pool.state.total_lp}))
    }
}

fn wallet_witness(
    node: &Backend,
    programs: &Programs,
    owner: u8,
    [input, output]: [u64; 2],
    maximum: u128,
) -> Result<packed::WitnessArgs> {
    let mut args = protocol::witness_args(node, 10, input, maximum, WALLET_PAYOUT, 0, 0, 0, owner);
    args[2] = U64(output);
    programs.pool.pool.witness(&args)
}

impl WalletTrade {
    fn quote_input(&self, node: &mut Backend, programs: &Programs, owner: u8) -> Result<WalletSwapLeg> {
        let [state, native, token] = live_pool(node, programs, &self.pool)?;
        untyped_owner(node, &self.funding, owner)?;
        let principal = measured(&untyped_owner(node, &self.assets[0], owner)?)?.available;
        let (wallet_token, _) = node.refresh(&self.assets[1])?;
        ensure!(
            wallet_token.lock() == node.owner(owner) && wallet_token.type_().to_opt().as_ref() == Some(&self.pool.cells.token),
            "wallet token differs from the pool and signed owner"
        );
        Ok(WalletSwapLeg {
            inputs: [state, native, token, self.funding.clone(), self.assets[0].clone(), self.assets[1].clone()],
            pool: hash(&self.pool.cells.identity),
            balances: [principal.into(), value(node, &self.assets[1])?],
            before: self.pool.state,
            direction: Direction::AForB,
            output: WALLET_PAYOUT,
            maximum_input: WALLET_LIMIT,
        })
    }

    fn append(
        &self,
        tx: &mut SwapTransaction,
        node: &Backend,
        programs: &Programs,
        owner: u8,
        leg: &WalletSwapLeg,
        quote: &WalletSwapQuote,
    ) -> Result<()> {
        let bases = [tx.inputs.len() as u64, tx.outputs.len() as u64];
        tx.inputs.extend(leg.inputs.iter().cloned());
        tx.outputs.extend(self.pool.outputs(&programs.pool, quote.swap.next, self.pool.revision + 1)?);
        let native = wallet_output(node, owner, quote.balances[0])?;
        let (_, token) = token_cell(&programs.pool.asset, node, &self.pool.cells.token, owner, quote.balances[1])?;
        tx.outputs.extend([native, (node.live[&self.assets[1]].0.clone(), token), node.live[&self.funding].clone()]);
        tx.witnesses.push(wallet_witness(node, programs, owner, bases, leg.maximum_input)?);
        tx.witnesses.resize(tx.inputs.len(), packed::WitnessArgs::default());
        Ok(())
    }

    fn confirmed(
        &mut self,
        node: &mut Backend,
        owner: u8,
        quote: &WalletSwapQuote,
        points: &[packed::OutPoint],
        [previous_token, previous_change]: [packed::CellOutput; 2],
    ) -> Result<serde_json::Value> {
        let native = untyped_owner(node, &points[3], owner)?;
        let (token, _) = node.refresh(&points[4])?;
        let change = untyped_owner(node, &points[5], owner)?;
        ensure!(
            token == previous_token
                && change.0 == previous_change
                && u128::from(measured(&native)?.available) == quote.balances[0]
                && value(node, &points[4])? == quote.balances[1],
            "confirmed native wallet settlement differs"
        );
        self.pool.observe(node, points, quote.swap.next, self.pool.revision + 1)?;
        Ok(json!({"debit":quote.swap.amount_in,"payout":quote.swap.amount_out,"wallet":quote.balances,
            "reserves":[self.pool.state.reserve_a,self.pool.state.reserve_b],"lp_supply":self.pool.state.total_lp}))
    }
}

fn reject_changes(
    node: &mut Backend,
    programs: &Programs,
    tx: &TransactionView,
    buyer: u8,
    wallet_quote: &WalletSwapQuote,
) -> Result<()> {
    let mut witnesses: Vec<_> = tx.witnesses().into_iter().collect();
    witnesses[CLAIM_CELLS] = wallet_witness(node, programs, buyer, [8, 8], wallet_quote.swap.amount_in - 1)?.as_bytes().pack();
    let low_cap = tx.as_advanced_builder().set_witnesses(witnesses).build();
    node.reject(&low_cap, &programs.pool.pool, "native-mixed-rejects-wallet-cap", CellScriptRuntimeError::AssertionFailed as i64)?;

    let mut outputs: Vec<_> = tx.outputs().into_iter().collect();
    outputs[3] = outputs[3].clone().as_builder().lock(node.owner(buyer)).build();
    let diverted = tx.as_advanced_builder().set_outputs(outputs).build();
    node.reject(&diverted, &programs.claims, "native-mixed-rejects-redirected-claim-refund", 47)?;
    for input in tx.inputs() {
        node.refresh(&input.previous_output())?;
    }
    Ok(())
}

fn append_sweeps(tx: &mut SwapTransaction, sweeps: &[WalletSweep; 2]) -> [usize; 2] {
    let bases = [tx.inputs.len(), tx.outputs.len()];
    for sweep in sweeps {
        tx.inputs.extend(sweep.inputs.iter().cloned());
        tx.outputs.extend(sweep.outputs.iter().cloned());
    }
    tx.witnesses.resize(tx.inputs.len(), packed::WitnessArgs::default());
    bases
}

fn check_sweeps(tx: &TransactionView, sweeps: &[WalletSweep; 2], [input, output]: [usize; 2]) -> Result<()> {
    for (index, sweep) in sweeps.iter().enumerate() {
        sweep.check_candidate(tx, input + index * SWEEP_INPUTS, output + index * SWEEP_OUTPUTS)?;
    }
    Ok(())
}

fn confirm_sweeps(node: &mut Backend, sweeps: &[WalletSweep; 2], points: &[packed::OutPoint]) -> Result<[serde_json::Value; 2]> {
    ensure!(points.len() >= 2 * SWEEP_OUTPUTS, "confirmed transaction is missing wallet sweep outputs");
    let verify = |node: &mut Backend, sweep: &WalletSweep, index: usize| -> Result<_> {
        for (point, expected) in points[index..].iter().zip(&sweep.outputs) {
            ensure!(&node.refresh(point)? == expected, "confirmed sweep output differs from the approved plan");
        }
        Ok(json!({"native":sweep.native,"tokens":sweep.tokens}))
    };
    Ok([verify(node, &sweeps[0], 0)?, verify(node, &sweeps[1], SWEEP_OUTPUTS)?])
}

fn settle(
    node: &mut Backend,
    programs: &Programs,
    payer: &mut Wallet,
    owners: [u8; 2],
    (claim, wallet): (&mut ClaimTrade, &mut WalletTrade),
    settlement: Settlement<'_>,
    sweeps: Option<&[WalletSweep; 2]>,
) -> Result<Outcome> {
    let [holder, buyer] = owners;
    let claim_input = claim.quote_input(node, programs, holder)?;
    let wallet_input = wallet.quote_input(node, programs, buyer)?;
    let native_inputs = [claim.storage.clone(), claim.funding.clone()];
    let (claim_quote, wallet_quote) = quote_mixed_native_swaps(&claim_input, &native_inputs, &wallet_input)?;
    let claim_capacity = node.live[&claim.ticket].0.capacity().unpack();
    let wallet_outputs = [&wallet.assets[1], &wallet.funding].map(|point| node.live[point].0.clone());
    let mut tx = SwapTransaction::default();
    claim.append(&mut tx, node, programs, holder, &claim_input, &claim_quote)?;
    let submit = |node: &mut Backend, tx: &TransactionView, label| {
        bundle::submit_checked_with_budget(node, &programs.all(), tx, label, &BUDGET)
    };
    let (claim_points, wallet_points, swept) = if let Settlement::Atomic(approval) = settlement {
        wallet.append(&mut tx, node, programs, buyer, &wallet_input, &wallet_quote)?;
        let sweep_bases = sweeps.map(|sweeps| append_sweeps(&mut tx, sweeps));
        let tx = tx.finish(node, payer.key, payer.funding()?)?;
        if let Some((sweeps, bases)) = sweeps.zip(sweep_bases) {
            check_sweeps(&tx, sweeps, bases)?;
            let mut outputs: Vec<_> = tx.outputs().into_iter().collect();
            outputs[bases[1] + 1] = outputs[bases[1] + 1].clone().as_builder().lock(node.owner(buyer)).build();
            let diverted = tx.as_advanced_builder().set_outputs(outputs).build();
            ensure!(check_sweeps(&diverted, sweeps, bases).is_err(), "sweep accepted redirected native change before signing");
            node.records.push(json!({"case":"native-mixed-sweep-rejects-diverted-change-before-signing","status":"matched"}));
        }
        reject_changes(node, programs, &tx, buyer, &wallet_quote)?;
        if let Some(approval) = approval {
            approval.before_signing(node, &tx)?;
        }
        let points = submit(node, &tx, "native-mixed-atomic")?;
        let swept = sweeps.map(|sweeps| confirm_sweeps(node, sweeps, &points[CLAIM_CELLS + WALLET_CELLS..])).transpose()?;
        (points[..CLAIM_CELLS].to_vec(), points[CLAIM_CELLS..CLAIM_CELLS + WALLET_CELLS].to_vec(), swept)
    } else {
        let claim_tx = tx.finish(node, payer.key, payer.funding()?)?;
        let claim_points = submit(node, &claim_tx, "native-mixed-sequential-claim")?;
        let mut tx = SwapTransaction::default();
        wallet.append(&mut tx, node, programs, buyer, &wallet_input, &wallet_quote)?;
        let wallet_tx = tx.finish(node, payer.key, payer.funding()?)?;
        let wallet_points = submit(node, &wallet_tx, "native-mixed-sequential-wallet")?;
        let swept = if let Some(sweeps) = sweeps {
            let mut tx = SwapTransaction::default();
            let bases = append_sweeps(&mut tx, sweeps);
            let tx = tx.finish(node, payer.key, payer.funding()?)?;
            check_sweeps(&tx, sweeps, bases)?;
            let points = submit(node, &tx, "native-mixed-sequential-sweep")?;
            Some(confirm_sweeps(node, sweeps, &points)?)
        } else {
            None
        };
        (claim_points, wallet_points, swept)
    };
    let trades = [
        claim.confirmed(node, holder, &claim_quote, &claim_points, claim_capacity)?,
        wallet.confirmed(node, buyer, &wallet_quote, &wallet_points, wallet_outputs)?,
    ];
    Ok((trades, swept))
}

fn open_pool(node: &mut Backend, programs: &Programs, token: &packed::Script, provider: &mut Wallet) -> Result<Pool> {
    let pool = native_pool::initialise(node, &programs.pool, token.clone(), provider)?;
    provider.a = packed::OutPoint::new(pool.points[0].tx_hash(), 3);
    provider.b = packed::OutPoint::new(pool.points[0].tx_hash(), 4);
    Ok(pool)
}

fn open_claim(
    node: &mut Backend,
    programs: &Programs,
    pool: Pool,
    holder: &mut Wallet,
    token: packed::OutPoint,
    balance: u128,
) -> Result<ClaimTrade> {
    let (mut vault, funding) = open(node, programs, pool.cells.token.clone(), holder, token)?;
    let ticket = deposit(node, programs, &mut vault, holder, funding, balance)?[2].clone();
    let storage = measured(&wallet_output(node, holder.key, 0)?)?.occupied;
    let storage = fund_payment_storage(node, holder, storage)?;
    Ok(ClaimTrade { pool, vault, ticket, storage, funding: holder.funding()? })
}

fn fund_sweeps(
    node: &mut Backend,
    programs: &Programs,
    payer: &mut Wallet,
    owners: [u8; 2],
    token: &packed::Script,
    stock: packed::OutPoint,
) -> Result<[[WalletSweep; 2]; 2]> {
    let mut outputs = Vec::new();
    for owner in owners.into_iter().cycle().take(4) {
        outputs.extend([
            wallet_output(node, owner, 20 * CKB)?,
            token_cell(&programs.pool.asset, node, token, owner, 35)?,
            token_cell(&programs.pool.asset, node, token, owner, 65)?,
        ]);
    }
    let rest = value(node, &stock)?.checked_sub(400).context("insufficient sweep fragment stock")?;
    outputs.extend([token_cell(&programs.pool.asset, node, token, owners[0], rest)?, cell(node.owner(payer.key), None, vec![])]);
    let tx = node.build(&[stock, payer.funding()?], outputs, 4 * SWEEP_INPUTS + 1, vec![])?;
    let funded = node.commit(&node.sign(&tx)?, "native-mixed-fund-wallet-fragments")?;
    let mut plan = |owner, base| -> Result<_> {
        let observations = funded[base..]
            .iter()
            .take(SWEEP_INPUTS)
            .map(|point| {
                let (output, data) = node.refresh(point)?;
                Ok(LiveCell { out_point: point.clone(), output, data })
            })
            .collect::<Result<Vec<_>>>()?;
        wallet_sweep::plan(&node.owner(owner), token, &programs.pool.asset.script(&[]).code_hash(), &observations, SWEEP_MINIMUM)
    };
    Ok([
        [plan(owners[0], 0)?, plan(owners[1], SWEEP_INPUTS)?],
        [plan(owners[0], 2 * SWEEP_INPUTS)?, plan(owners[1], 3 * SWEEP_INPUTS)?],
    ])
}

pub(crate) fn run(node: &mut Backend, programs: &Programs, profile: Profile) -> Result<()> {
    let sweep = profile != Profile::Swap;
    let keys = &node.key_labels;
    let [mut payer, mut holder, mut buyer] = deploy_and_fund(node, &programs.all(), [(keys[0], 24), (keys[1], 12), (keys[2], 4)])?;
    let token = native_pool::fund_wallets_with_inventory(node, &programs.pool.asset, &mut payer, &mut holder, [2_000_000, 100_000])?;
    let serial_claim = open_pool(node, programs, &token, &mut payer)?;
    let serial_wallet = open_pool(node, programs, &token, &mut payer)?;
    let atomic_claim = open_pool(node, programs, &token, &mut payer)?;
    let atomic_wallet = open_pool(node, programs, &token, &mut payer)?;
    let claim_balance = if sweep {
        quote::swap_exact_out(serial_claim.state, Direction::BForA, CLAIM_PAYOUT, CLAIM_LIMIT)?.amount_in
    } else {
        CLAIM_BALANCE
    };
    let stock = value(node, &holder.b)?;
    let mut outputs = Vec::new();
    for _ in 0..2 {
        outputs.extend([
            token_cell(&programs.pool.asset, node, &token, holder.key, claim_balance)?,
            wallet_output(node, buyer.key, 100 * CKB)?,
            token_cell(&programs.pool.asset, node, &token, buyer.key, 25)?,
        ]);
    }
    outputs.extend([
        token_cell(&programs.pool.asset, node, &token, holder.key, stock - 2 * (claim_balance + 25))?,
        cell(node.owner(payer.key), None, vec![]),
    ]);
    let fund = node.build(&[holder.b.clone(), payer.funding()?], outputs, 7, vec![])?;
    let points = node.commit(&node.sign(&fund)?, "native-mixed-fund-two-equivalent-paths")?;
    let mut serial_claim = open_claim(node, programs, serial_claim, &mut holder, points[0].clone(), claim_balance)?;
    let mut atomic_claim = open_claim(node, programs, atomic_claim, &mut holder, points[3].clone(), claim_balance)?;
    let mut serial_wallet =
        WalletTrade { pool: serial_wallet, funding: buyer.funding()?, assets: [points[1].clone(), points[2].clone()] };
    let mut atomic_wallet =
        WalletTrade { pool: atomic_wallet, funding: buyer.funding()?, assets: [points[4].clone(), points[5].clone()] };
    let owners = [holder.key, buyer.key];
    let sweeps = sweep.then(|| fund_sweeps(node, programs, &mut payer, owners, &token, points[6].clone())).transpose()?;
    let staged = |node: &mut Backend, payer, claim: &mut ClaimTrade, wallet: &mut WalletTrade| {
        settle(node, programs, payer, owners, (claim, wallet), Settlement::Staged, sweeps.as_ref().map(|s| &s[0]))
    };
    let combined = |node: &mut Backend, payer, claim: &mut ClaimTrade, wallet: &mut WalletTrade, approval| {
        settle(node, programs, payer, owners, (claim, wallet), Settlement::Atomic(approval), sweeps.as_ref().map(|s| &s[1]))
    };
    let ((sequential, staged_sweep), (atomic, atomic_sweep)) = if profile == Profile::RecoverSweep {
        let sweeps = &sweeps.as_ref().context("missing recovery sweep plans")?[1];
        let approval =
            recovery::requote(node, programs, &mut payer, owners, &atomic_claim, [&mut serial_wallet, &mut atomic_wallet], sweeps)?;
        let atomic = combined(node, &mut payer, &mut atomic_claim, &mut atomic_wallet, Some(&approval))?;
        let sequential = staged(node, &mut payer, &mut serial_claim, &mut serial_wallet)?;
        (sequential, atomic)
    } else {
        let sequential = staged(node, &mut payer, &mut serial_claim, &mut serial_wallet)?;
        let atomic = combined(node, &mut payer, &mut atomic_claim, &mut atomic_wallet, None)?;
        (sequential, atomic)
    };
    ensure!(sequential == atomic, "native Claim and wallet execution differs between the two transaction layouts");
    ensure!(staged_sweep == atomic_sweep, "staged and atomic wallet sweep outputs differ");
    let schema = if sweep { "cellscript-native-mixed-sweep-v1" } else { "cellscript-native-mixed-swap-v1" };
    let mut comparison = json!({"case":"native-mixed-reconciled","status":"matched","schema":schema,
        "claim_limit":CLAIM_LIMIT.min(claim_balance),"wallet_limit":WALLET_LIMIT,"sequential":sequential,"atomic":atomic});
    if let Some(swept) = atomic_sweep {
        comparison["wallet_sweeps"] = json!(swept);
    }
    node.records.push(comparison);
    Ok(())
}
