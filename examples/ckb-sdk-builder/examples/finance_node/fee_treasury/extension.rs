//! Confirm independently funded charges and rebates on the pinned node.

use super::super::{
    backend::{cell, Backend, Cell, Program},
    fee_claims::{FeeClaim, FeeClaimTerms},
    fee_deployment::ExtensionTerms,
    native_capacity::{AmountMode, LiquidityChange},
    native_pool::{self, wallet_output, wallet_principal, Pool},
    protocol::{self, Programs as FinancePrograms},
    quote::Direction,
    route_quote_rpc::QuoteFreshness,
    swap_fees::ExtensionAdjustment,
    CommitBudget,
};
use super::{
    discover_claim, empty_token_vault, fee_program, initialise, move_capacity, native_vault, observe_trade, occupied, recipe, retain,
    trade_candidate, update_rate, ClaimObservation, Custody as ProtocolCustody, FeePrograms, Trade, TradeCandidate, Wallet, CKB,
    SHARE_BPS,
};
use anyhow::{ensure, Context, Result};
use cellscript::runtime_errors::CellScriptRuntimeError;
use ckb_hash::blake2b_256;
use ckb_types::{bytes::Bytes, core::TransactionView, packed, prelude::*};
use serde::Serialize;
use serde_json::json;

const LIMIT: u64 = 500_000;
const BUDGET: CommitBudget = CommitBudget { cycles: 6_000_000, transaction_bytes: 8192, witness_bytes: 1024 };

pub(super) struct Programs {
    pub(super) state: Program,
    pub(super) vault: Program,
    pub(super) authority: u8,
}

impl Programs {
    pub(super) fn terms(&self, node: &Backend) -> ExtensionTerms<'_> {
        ExtensionTerms {
            state: fee_program(&self.state),
            vault: fee_program(&self.vault),
            authority: node.owner(self.authority).calc_script_hash().unpack(),
            maximum_charge: LIMIT,
            maximum_rebate: LIMIT,
        }
    }

    pub(super) fn genesis(&self, node: &Backend, modules: &FeePrograms, pool: &Pool) -> Result<[Cell; 3]> {
        let pool_id = pool.cells.identity.calc_script_hash();
        let state = self.state.script(pool_id.as_slice());
        let lock = self.vault.script(state.calc_script_hash().as_slice());
        Ok([
            occupied(cell(modules.hold.script(&[]), Some(state), Balance::default().encode(node, self, pool)?))?,
            native_vault(lock.clone(), 0)?,
            empty_token_vault(lock, pool.cells.token.clone())?,
        ])
    }
}

#[derive(Clone, Copy, Default)]
struct Balance {
    amounts: [u128; 2],
    transcript: [u8; 32],
}

impl Balance {
    fn encode(&self, node: &Backend, programs: &Programs, pool: &Pool) -> Result<Vec<u8>> {
        programs.state.data(
            "ExtensionState",
            &[
                ("pool", pool.cells.identity.calc_script_hash().as_slice().to_vec()),
                ("authority", node.owner(programs.authority).calc_script_hash().as_slice().to_vec()),
                ("asset_a", vec![0; 32]),
                ("asset_b", pool.cells.token.calc_script_hash().as_slice().to_vec()),
                ("maximum_charge", LIMIT.to_le_bytes().to_vec()),
                ("maximum_rebate", LIMIT.to_le_bytes().to_vec()),
                ("balance_a", self.amounts[0].to_le_bytes().to_vec()),
                ("balance_b", self.amounts[1].to_le_bytes().to_vec()),
                ("transcript", self.transcript.to_vec()),
            ],
        )
    }
}

pub(super) struct Custody {
    points: [packed::OutPoint; 3],
    balance: Balance,
    empty_capacity: u64,
}

impl Custody {
    pub(super) fn from_genesis(cells: [Cell; 3], out: &[packed::OutPoint]) -> Self {
        let empty_capacity = cells.iter().map(|cell| u64::from(cell.0.capacity())).sum();
        Self { points: [out[12].clone(), out[13].clone(), out[14].clone()], balance: Balance::default(), empty_capacity }
    }

    fn outputs(&self, node: &Backend, programs: &Programs, pool: &Pool, balance: &Balance) -> Result<[Cell; 3]> {
        Ok([
            retain(node, &self.points[0], balance.encode(node, programs, pool)?),
            native_vault(node.live[&self.points[1]].0.lock(), balance.amounts[0])?,
            retain(node, &self.points[2], balance.amounts[1].to_le_bytes().to_vec()),
        ])
    }

    fn observe(&self, node: &mut Backend, modules: &FeePrograms, programs: &Programs, pool: &Pool) -> Result<()> {
        let pool_id = pool.cells.identity.calc_script_hash();
        let state_type = programs.state.script(pool_id.as_slice());
        let lock = programs.vault.script(state_type.calc_script_hash().as_slice());
        let state = node.refresh(&self.points[0])?;
        let native = node.refresh(&self.points[1])?;
        let token = node.refresh(&self.points[2])?;
        ensure!(
            state.0.lock() == modules.hold.script(&[])
                && state.0.type_().to_opt() == Some(state_type)
                && state.1.as_ref() == self.balance.encode(node, programs, pool)?,
            "confirmed extension state differs"
        );
        ensure!(native == native_vault(lock.clone(), self.balance.amounts[0])?, "confirmed extension native backing differs");
        ensure!(
            token.0.lock() == lock
                && token.0.type_().to_opt().as_ref() == Some(&pool.cells.token)
                && token.1.as_ref() == self.balance.amounts[1].to_le_bytes(),
            "confirmed extension token backing differs"
        );
        let capacity = [state, native, token].into_iter().map(|cell| u128::from(u64::from(cell.0.capacity()))).sum::<u128>();
        ensure!(capacity == u128::from(self.empty_capacity) + self.balance.amounts[0], "extension storage capacity changed");
        Ok(())
    }

    fn advance(&mut self, points: &[packed::OutPoint], balance: Balance) {
        self.points = [points[0].clone(), points[1].clone(), points[2].clone()];
        self.balance = balance;
    }
}

fn seed_authority(
    node: &mut Backend,
    finance: &FinancePrograms,
    token: &packed::Script,
    provider: &mut Wallet,
    authority: &mut Wallet,
) -> Result<()> {
    let inputs = [authority.funding()?, provider.b.clone()];
    let remaining = protocol::value(node, &provider.b)?.checked_sub(100).context("provider token funding")?;
    let outputs = vec![
        protocol::token_cell(&finance.asset, node, token, provider.key, remaining)?,
        protocol::token_cell(&finance.asset, node, token, authority.key, 100)?,
        wallet_output(node, authority.key, 100 * CKB)?,
        cell(node.owner(authority.key), None, vec![]),
    ];
    let tx = node.build(&inputs, outputs, 3, vec![])?;
    let out = node.commit(&node.sign(&tx)?, "fee-extension-fund-authority-wallet")?;
    provider.b = out[0].clone();
    authority.b = out[1].clone();
    authority.a = out[2].clone();
    Ok(())
}

fn wallet_balances(node: &mut Backend, wallet: &Wallet) -> Result<[u128; 2]> {
    asset_balances(node, [&wallet.a, &wallet.b])
}

fn asset_balances(node: &mut Backend, [native, token]: [&packed::OutPoint; 2]) -> Result<[u128; 2]> {
    node.refresh(native)?;
    node.refresh(token)?;
    Ok([wallet_principal(node, native)?, protocol::value(node, token)?])
}

fn management_candidate(
    node: &Backend,
    finance: &FinancePrograms,
    programs: &Programs,
    pool: &Pool,
    custody: &Custody,
    authority: &Wallet,
    amounts: [u128; 2],
) -> Result<([u128; 2], Vec<Cell>)> {
    let balances = [wallet_principal(node, &authority.a)?, protocol::value(node, &authority.b)?];
    let [a, b] = [0, 1].map(|i| balances[i] + custody.balance.amounts[i]);
    let a = a.checked_sub(amounts[0]).context("unfunded native extension top-up")?;
    let b = b.checked_sub(amounts[1]).context("unfunded token extension top-up")?;
    let next = Balance { amounts, ..custody.balance };
    let mut outputs = custody.outputs(node, programs, pool, &next)?.to_vec();
    outputs.extend([
        wallet_output(node, authority.key, a)?,
        protocol::token_cell(&finance.asset, node, &pool.cells.token, authority.key, b)?,
        cell(node.owner(authority.key), None, vec![]),
    ]);
    Ok(([a, b], outputs))
}

fn receipt(tx: &TradeCandidate, node: &Backend, pool: &Pool, custody: &Custody, witness: &[u8; 32]) -> Result<[u8; 32]> {
    let entry = &tx.witnesses[0];
    let pool_payload = entry.input_type().to_opt().context("missing pool witness payload")?.raw_data();
    let gross_payload = entry.output_type().to_opt().context("missing gross input witness")?.raw_data();
    let state = &custody.points[0];
    Ok(blake2b_256(
        [
            &[1],
            pool.cells.identity.calc_script_hash().as_slice(),
            pool.points[0].as_slice(),
            &blake2b_256(&tx.outputs[0].1),
            state.as_slice(),
            &blake2b_256(&node.live[state].1),
            &blake2b_256(pool_payload),
            &blake2b_256(gross_payload),
            &blake2b_256(witness),
        ]
        .concat(),
    ))
}

struct SwapExtension<'a> {
    custody: &'a Custody,
    claim: &'a FeeClaim,
    programs: &'a Programs,
    approval: &'a packed::OutPoint,
    adjustment: ExtensionAdjustment,
    trader: u8,
    direction: Direction,
}

impl SwapExtension<'_> {
    fn bind(&self, node: &Backend, finance: &FinancePrograms, pool: &Pool, tx: &mut TradeCandidate) -> Result<Balance> {
        let gross = tx.settled_amounts[0];
        let charge = if let ExtensionAdjustment::Charge(amount) = self.adjustment { amount } else { 0 };
        let cap = gross + charge;
        let (amounts, settlement) = self.claim.quote_adjustment(self.direction, gross, cap, self.adjustment)?;
        let sold = usize::from(self.direction == Direction::BForA);
        let additional_debit = settlement.upfront_debit - gross;
        tx.wallet_balances[sold] =
            tx.wallet_balances[sold].checked_sub(additional_debit).context("unfunded extension charge")? + settlement.rebate;
        tx.outputs[3 + sold] = if sold == 0 {
            wallet_output(node, self.trader, tx.wallet_balances[0])?
        } else {
            protocol::token_cell(&finance.asset, node, &pool.cells.token, self.trader, tx.wallet_balances[1])?
        };
        let next = Balance { amounts, transcript: receipt(tx, node, pool, self.custody, &settlement.witness)? };
        tx.inputs.extend(self.custody.points.clone());
        tx.inputs.push(self.approval.clone());
        tx.outputs.extend(self.custody.outputs(node, self.programs, pool, &next)?);
        tx.outputs.push(node.live[self.approval].clone());
        tx.witnesses.resize(11, packed::WitnessArgs::default());
        tx.witnesses[10] =
            packed::WitnessArgs::new_builder().output_type(Some(Bytes::copy_from_slice(&settlement.witness)).pack()).build();
        Ok(next)
    }
}

const TRADES: [(Trade, ExtensionAdjustment, [u128; 2]); 5] = [
    (
        Trade {
            direction: Direction::AForB,
            mode: AmountMode::ExactInput { input: 20 * CKB, minimum_output: 1 },
            expected: [2_000_000_000, 19_092, 3_750_000],
            label: "fee-extension-ckb-exact-input-charge",
        },
        ExtensionAdjustment::Charge(100_000),
        [300_000, 10],
    ),
    (
        Trade {
            direction: Direction::BForA,
            mode: AmountMode::ExactInput { input: 8_000, minimum_output: 1 },
            expected: [8_000, 844_537_003, 15],
            label: "fee-extension-token-exact-input-rebate",
        },
        ExtensionAdjustment::Rebate(7),
        [300_000, 3],
    ),
    (
        Trade {
            direction: Direction::AForB,
            mode: AmountMode::ExactOutput { output: 5_000, maximum_input: 8 * CKB },
            expected: [535_234_061, 5_000, 1_672_606],
            label: "fee-extension-ckb-exact-output-rebate",
        },
        ExtensionAdjustment::Rebate(200_000),
        [100_000, 3],
    ),
    (
        Trade {
            direction: Direction::BForA,
            mode: AmountMode::ExactOutput { output: 10 * CKB, maximum_input: 20_000 },
            expected: [9_668, 1_000_000_000, 30],
            label: "fee-extension-token-exact-output-charge",
        },
        ExtensionAdjustment::Charge(9),
        [100_000, 12],
    ),
    (
        Trade {
            direction: Direction::BForA,
            mode: AmountMode::ExactInput { input: 5, minimum_output: 1 },
            expected: [5, 509_640, 0],
            label: "fee-extension-token-exact-input-zero",
        },
        ExtensionAdjustment::None,
        [100_000, 12],
    ),
];

fn with_transcript(tx: &TransactionView, transcript: &[u8; 32]) -> TransactionView {
    let mut data = tx.outputs_data().into_iter().collect::<Vec<_>>();
    let mut state = data[10].raw_data().to_vec();
    let start = state.len() - transcript.len();
    state[start..].copy_from_slice(transcript);
    data[10] = Bytes::from(state).pack();
    tx.as_advanced_builder().set_outputs_data(data).build()
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct Effects {
    reserves: [u128; 2],
    trader: [u128; 2],
    protocol_accrued: [u128; 2],
    withdrawn: [u128; 2],
    authority: [u128; 2],
    minted_and_redeemed: u128,
    lp_supply: u128,
    extension_capacity: u64,
}

struct Lifecycle<'a> {
    finance: &'a FinancePrograms,
    modules: &'a FeePrograms,
    programs: &'a Programs,
    pool: Pool,
    protocol: ProtocolCustody,
    extension: Custody,
    trader: Wallet,
    authority: Wallet,
    beneficiary: Wallet,
}

impl Lifecycle<'_> {
    fn discover(&self, node: &Backend) -> Result<ClaimObservation> {
        let terms = self.programs.terms(node);
        let terms = FeeClaimTerms::Extension {
            authority: terms.authority,
            maximum_charge: terms.maximum_charge,
            maximum_rebate: terms.maximum_rebate,
        };
        let observation = discover_claim(
            node,
            &self.pool,
            &self.finance.pool,
            &self.modules.hold,
            [&self.programs.state, &self.programs.vault],
            terms,
        )?;
        ensure!(
            observation.claim.treasury.each_ref().map(|cell| cell.out_point.clone()) == self.extension.points
                && observation.claim.amounts == self.extension.balance.amounts
                && observation.claim.transcript == self.extension.balance.transcript,
            "indexed extension fee state differs from the independent fixture"
        );
        Ok(observation)
    }

    fn protocol_claim(&self, node: &Backend) -> Result<ClaimObservation> {
        let terms = FeeClaimTerms::Protocol {
            beneficiary: node.owner(self.beneficiary.key).calc_script_hash().unpack(),
            share_bps: SHARE_BPS,
        };
        discover_claim(node, &self.pool, &self.finance.pool, &self.modules.hold, [&self.modules.state, &self.modules.vault], terms)
    }

    fn manage(&mut self, node: &mut Backend, amounts: [u128; 2], withdrawing: bool) -> Result<()> {
        let before = self.discover(node)?;
        let payout = withdrawing
            .then(|| {
                let available = before.claim.amounts;
                let payout = [
                    available[0].checked_sub(amounts[0]).context("extension withdrawal increases the native vault")?,
                    available[1].checked_sub(amounts[1]).context("extension withdrawal increases the token vault")?,
                ];
                ensure!(
                    before.claim.after_payout(&node.owner(self.authority.key), payout)? == amounts
                        && before.claim.after_payout(&node.owner(self.beneficiary.key), payout).is_err(),
                    "extension fee quote did not bind the exact authority"
                );
                Ok::<_, anyhow::Error>(payout)
            })
            .transpose()?;
        let protocol_before = withdrawing.then(|| self.protocol_claim(node)).transpose()?;
        let (wallet, outputs) =
            management_candidate(node, self.finance, self.programs, &self.pool, &self.extension, &self.authority, amounts)?;
        let funding = self.authority.funding()?;
        let mut inputs = vec![funding];
        inputs.extend(before.claim.treasury.each_ref().map(|cell| cell.out_point.clone()));
        inputs.extend([self.authority.a.clone(), self.authority.b.clone()]);
        let tx = node.build(&inputs, outputs.clone(), 5, vec![])?;
        if withdrawing {
            inputs[0] = self.beneficiary.funding()?;
            let wrong = node.build(&inputs, outputs, 5, vec![])?;
            node.reject(
                &wrong,
                &self.programs.state,
                "fee-extension-reject-beneficiary-withdrawal",
                CellScriptRuntimeError::ScriptRoleMismatch.code() as i64,
            )?;
        }
        let label = if withdrawing { "fee-extension-withdraw-owned-liability" } else { "fee-extension-prefund-independent-vaults" };
        ensure!(before.claim.freshness(&node.rpc)? == QuoteFreshness::Current, "extension fee claim changed before signing");
        let operation = if withdrawing { recipe::Payout::ExtensionWithdrawal } else { recipe::Payout::ExtensionPrefund };
        let out = recipe::treasury_payout(node, self.finance, self.modules, operation, tx)?.submit(
            node,
            &self.modules.installed(self.finance),
            label,
            &BUDGET,
        )?;
        self.extension.advance(&out, Balance { amounts, ..self.extension.balance });
        let after = self.discover(node)?;
        ensure!(
            matches!(before.claim.freshness(&node.rpc)?, QuoteFreshness::TipChanged(_))
                && before.claim.pool.out_point == after.claim.pool.out_point,
            "extension management did not retain the pool or invalidate the previous claim"
        );
        let protocol = protocol_before
            .map(|prior| {
                let next = self.protocol_claim(node)?;
                ensure!(
                    prior.claim.treasury == next.claim.treasury
                        && prior.claim.amounts == next.claim.amounts
                        && next.claim.amounts == self.protocol.treasury.balance,
                    "extension withdrawal changed the protocol fee claim"
                );
                Ok::<_, anyhow::Error>(json!({"before":prior.evidence,"after":next.evidence}))
            })
            .transpose()?;
        node.records.last_mut().context("missing extension management receipt")?["fee_claim"] =
            json!({"before":before.evidence,"after":after.evidence,"paid":payout,"protocol":protocol,"previous_quote_stale":true});
        self.authority.a = out[3].clone();
        self.authority.b = out[4].clone();
        ensure!(wallet_balances(node, &self.authority)? == wallet, "confirmed extension management wallet differs");
        self.extension.observe(node, self.modules, self.programs, &self.pool)?;
        for point in &self.pool.points {
            node.refresh(point)?;
        }
        self.protocol.observe(node, self.modules, &self.pool)
    }

    fn swap(&mut self, node: &mut Backend, trade: Trade, adjustment: ExtensionAdjustment, expected: [u128; 2]) -> Result<()> {
        let indexed = self.discover(node)?;
        let bps = self.protocol.policy.rates[usize::from(matches!(trade.mode, AmountMode::ExactOutput { .. }))];
        let funding = self.trader.funding()?;
        let mut candidate =
            trade_candidate(node, self.finance, self.modules, &self.pool, &self.protocol, &self.trader, &funding, &trade, bps)?;
        let [gross, received, protocol_cut] = candidate.settled_amounts;
        ensure!(candidate.settled_amounts == trade.expected, "extension base swap differs from the independent fixture");
        let approval = self.authority.funding()?;
        let binder = SwapExtension {
            custody: &self.extension,
            claim: &indexed.claim,
            programs: self.programs,
            approval: &approval,
            adjustment,
            trader: self.trader.key,
            direction: trade.direction,
        };
        let balance = binder.bind(node, self.finance, &self.pool, &mut candidate)?;
        ensure!(balance.amounts == expected, "computed extension balances differ from the independent fixture");
        let tx = candidate.build(node)?;
        if self.pool.revision == 0 {
            let wrong_authority = packed::CellInput::new_builder().previous_output(self.beneficiary.funding()?).build();
            let mut inputs = tx.inputs().into_iter().collect::<Vec<_>>();
            inputs[13] = wrong_authority;
            let wrong = tx.as_advanced_builder().set_inputs(inputs).build();
            node.reject(
                &wrong,
                &self.programs.state,
                "fee-extension-reject-beneficiary-approval",
                CellScriptRuntimeError::ScriptRoleMismatch.code() as i64,
            )?;
            node.reject(
                &move_capacity(&tx, 11, 5)?,
                &self.programs.state,
                "fee-extension-reject-one-shannon-backing-deficit",
                CellScriptRuntimeError::AssertionFailed.code() as i64,
            )?;
            let original = candidate.witnesses[10].clone();
            let encoded = original.output_type().to_opt().context("missing extension witness")?.raw_data();
            let mut lowered: [u8; 32] = encoded.as_ref().try_into()?;
            let cap = u64::from_le_bytes(lowered[24..].try_into()?);
            lowered[24..].copy_from_slice(&(cap - 1).to_le_bytes());
            let transcript = receipt(&candidate, node, &self.pool, &self.extension, &lowered)?;
            let wrong = with_transcript(&tx, &transcript);
            let mut witnesses = wrong.witnesses().into_iter().collect::<Vec<_>>();
            witnesses[10] = original.as_builder().output_type(Some(Bytes::copy_from_slice(&lowered)).pack()).build().as_bytes().pack();
            let wrong = wrong.as_advanced_builder().set_witnesses(witnesses).build();
            node.reject_one_of(
                &wrong,
                &[&self.finance.pool, &self.programs.state],
                "fee-extension-reject-one-unit-over-signed-cap",
                CellScriptRuntimeError::AssertionFailed.code() as i64,
            )?;
        }
        if self.pool.revision == 1 {
            node.reject(
                &with_transcript(&tx, &self.extension.balance.transcript),
                &self.programs.state,
                "fee-extension-reject-replayed-adjustment-receipt",
                CellScriptRuntimeError::AssertionFailed.code() as i64,
            )?;
        }
        ensure!(indexed.claim.freshness(&node.rpc)? == QuoteFreshness::Current, "extension adjustment backing changed before signing");
        let out = recipe::swap(node, self.finance, self.modules, tx)?.submit(
            node,
            &self.modules.installed(self.finance),
            trade.label,
            &BUDGET,
        )?;
        let record = node.records.last_mut().context("missing extension swap receipt")?;
        record["extension_settlement"] = json!({"gross":gross,"received":received,"protocol_cut":protocol_cut,
            "wallet_balances":candidate.wallet_balances,"vault_balances":balance.amounts,"fee_claim":indexed.evidence});
        observe_trade(node, self.modules, &mut self.pool, &mut self.protocol, &mut self.trader, &out, candidate)?;
        self.extension.advance(&out[10..], balance);
        self.extension.observe(node, self.modules, self.programs, &self.pool)
    }

    fn round_trip_liquidity(&mut self, node: &mut Backend) -> Result<(u128, [packed::OutPoint; 2])> {
        native_pool::liquidity(
            node,
            self.finance,
            &mut self.pool,
            &mut self.trader,
            LiquidityChange::Deposit { offered: [8 * CKB, 20_000], minimum_shares: 1 },
            true,
        )?;
        let minted = self.trader.lp.as_ref().context("extension-enabled pool did not mint LP shares")?;
        node.refresh(minted)?;
        let shares = protocol::value(node, minted)?;
        self.extension.observe(node, self.modules, self.programs, &self.pool)?;
        self.protocol.observe(node, self.modules, &self.pool)?;
        let payouts = native_pool::liquidity(
            node,
            self.finance,
            &mut self.pool,
            &mut self.trader,
            LiquidityChange::Withdraw { shares, minimum: [1, 1] },
            true,
        )?;
        ensure!(self.trader.lp.is_none(), "full LP redemption kept an LP remainder");
        self.extension.observe(node, self.modules, self.programs, &self.pool)?;
        self.protocol.observe(node, self.modules, &self.pool)?;
        Ok((shares, payouts))
    }
}

pub(super) fn run_route(node: &mut Backend, finance: &FinancePrograms, modules: &FeePrograms) -> Result<Effects> {
    let programs = modules.extension.as_ref().context("extension deployment missing")?;
    let amounts = [4, 7, 1, 3, 8];
    let funds = std::array::from_fn(|i| (node.key_labels[i], amounts[i]));
    let [mut provider, mut trader, mut governor, mut beneficiary, mut authority] =
        protocol::deploy_and_fund(node, &modules.installed(finance), funds)?;
    let token = native_pool::fund_wallets(node, &finance.asset, &mut provider, &mut trader)?;
    seed_authority(node, finance, &token, &mut provider, &mut authority)?;
    let (pool, mut protocol, extension) = initialise(node, finance, modules, token, &mut provider, governor.key, beneficiary.key)?;
    let extension = extension.context("genesis extension vaults missing")?;
    extension.observe(node, modules, programs, &pool)?;
    update_rate(node, finance, modules, &pool, &mut protocol, &mut governor, &mut beneficiary)?;
    let mut lifecycle = Lifecycle { finance, modules, programs, pool, protocol, extension, trader, authority, beneficiary };
    lifecycle.manage(node, [200_000, 10], false)?;
    for (trade, adjustment, expected) in TRADES {
        lifecycle.swap(node, trade, adjustment, expected)?;
    }
    let (minted_and_redeemed, payouts) = lifecycle.round_trip_liquidity(node)?;
    let withdrawn = lifecycle.extension.balance.amounts;
    lifecycle.manage(node, [0; 2], true)?;
    let held = wallet_balances(node, &lifecycle.trader)?;
    let paid = asset_balances(node, [&payouts[0], &payouts[1]])?;
    let effects = Effects {
        reserves: [lifecycle.pool.state.reserve_a, lifecycle.pool.state.reserve_b],
        trader: std::array::from_fn(|i| held[i] + paid[i]),
        protocol_accrued: lifecycle.protocol.treasury.balance,
        withdrawn,
        authority: wallet_balances(node, &lifecycle.authority)?,
        minted_and_redeemed,
        lp_supply: lifecycle.pool.state.total_lp,
        extension_capacity: lifecycle.extension.empty_capacity,
    };
    let expected = Effects {
        reserves: [50_684_764_813, 493_537],
        trader: [199_309_912_581, 406_416],
        protocol_accrued: [5_422_606, 45],
        withdrawn: [100_000, 12],
        authority: [100 * CKB - 100_000, 102],
        minted_and_redeemed: 2_495_643,
        lp_supply: 158_113_883,
        extension_capacity: 55_700_000_001,
    };
    ensure!(effects == expected, "confirmed extension lifecycle differs from the independent fixture: {effects:?}");
    Ok(effects)
}
