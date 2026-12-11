//! Commit the same governed native CKB/token treasury lifecycle through both fee routes.

use super::{
    backend::{cell, copy_package, pin_environment, prefixed, Backend, Cell, Program, ProgramModule},
    fee_claims::{FeeClaim, FeeClaimDeployment, FeeClaimTerms},
    fee_deployment::{FeeDeployment, FeeProgram, RateRoute, TreasuryTerms, LOCK_ENTRY},
    native_capacity::{quote_native_swap, AmountMode, LiquidityChange},
    native_pool::{self, wallet_output, wallet_principal, Pool, BUDGET, CKB},
    native_pool_cells::native_output,
    pool_discovery::index_store,
    protocol::{self, Programs, Wallet},
    quote::{Direction, PoolState},
    route_quote_rpc::QuoteFreshness,
    swap_fees::split_constant_product_fee,
};
use anyhow::{ensure, Context, Result};
use cellscript::{
    fixed_cell_builder::fixed_cell_contracts, package::frozen_interface::EntrySelection, runtime_errors::CellScriptRuntimeError,
    EntryWitnessArg as Arg,
};
use ckb_hash::blake2b_256;
use ckb_types::{
    bytes::Bytes,
    core::{Capacity, TransactionView},
    packed,
    prelude::*,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

const SHARE_BPS: u64 = 2_500;

#[path = "fee_treasury/extension.rs"]
mod extension;
#[path = "fee_treasury/recipe.rs"]
mod recipe;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lane {
    Protocol,
    Extension,
}

impl Lane {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Protocol => "fee-treasury",
            Self::Extension => "fee-extension",
        }
    }
}

#[derive(Clone, Copy)]
enum Route {
    Child,
    StateType,
}

impl Route {
    fn name(self) -> &'static str {
        match self {
            Self::Child => "child",
            Self::StateType => "state-type",
        }
    }
}

struct FeePrograms {
    callback: Option<Program>,
    policy: Program,
    hold: Program,
    state: Program,
    vault: Program,
    extension: Option<extension::Programs>,
}

fn fee_program(program: &Program) -> FeeProgram<'_> {
    match &program.module {
        ProgramModule::Compiled(module) => FeeProgram::Compiled(module),
        ProgramModule::Independent(module) => FeeProgram::Independent(module),
    }
}

impl FeePrograms {
    fn compile(node: &Backend, cellc: &Path, route: Route, lane: Lane, programs: &mut Programs) -> Result<Self> {
        let root = node.run_dir.join("packages/finance");
        let artifacts = node.run_dir.join("artifacts");
        let compile = |root: &Path, name: &str, entry| Program::compile_entry(root, name, entry, cellc, node, &artifacts);
        let fee_root = root.join("fee-hook");
        let callback = match route {
            Route::Child => Some(compile(&fee_root, "fee-callback", EntrySelection::Action("fee_callback".into()))?),
            Route::StateType => None,
        };
        let entry = match route {
            Route::Child => "child_policy",
            Route::StateType => "receipt_policy",
        };
        let policy = compile(&fee_root, &format!("fee-{}-policy", route.name()), EntrySelection::Action(entry.into()))?;
        let hold = compile(&fee_root, "fee-hold", EntrySelection::Lock("hold".into()))?;
        let treasury = root.join("protocol-fees");
        let state = compile(&treasury, "fee-protocol-state", EntrySelection::Action("verify".into()))?;
        let vault = compile(&treasury, "fee-protocol-vault", EntrySelection::Lock("hold_vault".into()))?;
        let extension = if lane == Lane::Extension {
            let root = root.join("extension-fees");
            Some(extension::Programs {
                state: compile(&root, "fee-extension-state", EntrySelection::Action("verify".into()))?,
                vault: compile(&root, "fee-extension-vault", EntrySelection::Lock("hold_extension_vault".into()))?,
                authority: node.key_labels[4],
            })
        } else {
            None
        };
        let pool = root.join(format!("fee-{}-pool", route.name()));
        copy_package(&root.join("pool"), &pool)?;
        pin_environment(&pool, &node.chain, &node.genesis)?;
        let callback_index = u32::try_from(node.deps.len() + 4)?;
        let deployment = FeeDeployment {
            rate: match &callback {
                Some(program) => {
                    RateRoute::Child { policy: fee_program(&policy), callback: fee_program(program), cell_dep_index: callback_index }
                }
                None => RateRoute::StateType { policy: fee_program(&policy) },
            },
            hold: fee_program(&hold),
            governor: node.owner(node.key_labels[2]).calc_script_hash().unpack(),
            treasury: Some(TreasuryTerms {
                state: fee_program(&state),
                vault: fee_program(&vault),
                beneficiary: node.owner(node.key_labels[3]).calc_script_hash().unpack(),
                share_bps: SHARE_BPS,
            }),
        };
        if let Some(extension) = &extension {
            deployment.prepare_pool_with_extension(&pool, "dev", Some(&extension.terms(node)))?;
        } else {
            deployment.prepare_pool(&pool, "dev")?;
        }
        programs.pool = compile(&pool, &format!("fee-{}-pool", route.name()), EntrySelection::Lock(LOCK_ENTRY.into()))?;
        Ok(Self { callback, policy, hold, state, vault, extension })
    }

    fn installed<'a>(&'a self, programs: &'a Programs) -> Vec<&'a Program> {
        [&programs.asset, &programs.reserve, &programs.lp, &programs.minimum]
            .into_iter()
            .chain(self.callback.iter())
            .chain([&self.policy, &self.hold, &self.state, &self.vault, &programs.pool])
            .chain(self.extension.iter().flat_map(|programs| [&programs.state, &programs.vault]))
            .collect()
    }
}

#[derive(Clone)]
struct Policy {
    governor: packed::Byte32,
    epoch: u64,
    rates: [u64; 2],
    revision: u64,
    last_bps: u64,
    transcript: [u8; 32],
}

impl Policy {
    fn data(&self, program: &Program, pool_id: &packed::Byte32) -> Result<Vec<u8>> {
        program.data(
            "FeeState",
            &[
                ("pool", pool_id.as_slice().to_vec()),
                ("governor", self.governor.as_slice().to_vec()),
                ("permissions", 1u64.to_le_bytes().to_vec()),
                ("epoch", self.epoch.to_le_bytes().to_vec()),
                ("base_bps", self.rates[0].to_le_bytes().to_vec()),
                ("exact_output_bps", self.rates[1].to_le_bytes().to_vec()),
                ("last_pool_revision", self.revision.to_le_bytes().to_vec()),
                ("last_bps", self.last_bps.to_le_bytes().to_vec()),
                ("transcript", self.transcript.to_vec()),
            ],
        )
    }
}

#[derive(Clone)]
struct Treasury {
    beneficiary: packed::Byte32,
    balance: [u128; 2],
    transcript: [u8; 32],
}

impl Treasury {
    fn data(&self, program: &Program, pool: &Pool) -> Result<Vec<u8>> {
        program.data(
            "ProtocolState",
            &[
                ("pool", pool.cells.identity.calc_script_hash().as_slice().to_vec()),
                ("beneficiary", self.beneficiary.as_slice().to_vec()),
                ("asset_a", vec![0; 32]),
                ("asset_b", pool.cells.token.calc_script_hash().as_slice().to_vec()),
                ("share_bps", SHARE_BPS.to_le_bytes().to_vec()),
                ("accrued_a", self.balance[0].to_le_bytes().to_vec()),
                ("accrued_b", self.balance[1].to_le_bytes().to_vec()),
                ("transcript", self.transcript.to_vec()),
            ],
        )
    }
}

struct Custody {
    policy_point: packed::OutPoint,
    vaults: [packed::OutPoint; 3],
    policy: Policy,
    treasury: Treasury,
    empty_capacity: u64,
}

fn occupied(value: Cell) -> Result<Cell> {
    let used = value.0.occupied_capacity(Capacity::bytes(value.1.len())?)?;
    Ok((value.0.as_builder().capacity(used.as_u64()).build(), value.1))
}

fn native_vault(lock: packed::Script, amount: u128) -> Result<Cell> {
    let data = Bytes::copy_from_slice(&amount.to_le_bytes());
    Ok((native_output(lock, data.len(), amount).context("native vault capacity")?, data))
}

fn empty_token_vault(lock: packed::Script, token: packed::Script) -> Result<Cell> {
    let mut output = occupied(cell(lock, Some(token), 0u128.to_le_bytes().to_vec()))?;
    let capacity = u64::from(output.0.capacity()) + 1;
    output.0 = output.0.as_builder().capacity(capacity).build();
    Ok(output)
}

fn retain(node: &Backend, point: &packed::OutPoint, data: Vec<u8>) -> Cell {
    (node.live[point].0.clone(), Bytes::from(data))
}

impl Custody {
    fn outputs(&self, node: &Backend, modules: &FeePrograms, pool: &Pool, next: &Treasury) -> Result<[Cell; 3]> {
        let lock = node.live[&self.vaults[1]].0.lock();
        Ok([
            retain(node, &self.vaults[0], next.data(&modules.state, pool)?),
            native_vault(lock, next.balance[0])?,
            retain(node, &self.vaults[2], next.balance[1].to_le_bytes().to_vec()),
        ])
    }

    fn observe(&self, node: &mut Backend, modules: &FeePrograms, pool: &Pool) -> Result<()> {
        let pool_id = pool.cells.identity.calc_script_hash();
        let policy_type = modules.policy.script(pool_id.as_slice());
        let state_type = modules.state.script(pool_id.as_slice());
        let hold = modules.hold.script(&[]);
        let vault_lock = modules.vault.script(state_type.calc_script_hash().as_slice());
        let policy = node.refresh(&self.policy_point)?;
        let state = node.refresh(&self.vaults[0])?;
        let native = node.refresh(&self.vaults[1])?;
        let token = node.refresh(&self.vaults[2])?;
        ensure!(policy.0.lock() == hold && policy.0.type_().to_opt() == Some(policy_type), "confirmed FeeState envelope changed");
        ensure!(state.0.lock() == hold && state.0.type_().to_opt() == Some(state_type), "confirmed ProtocolState envelope changed");
        ensure!(
            policy.1.as_ref() == self.policy.data(&modules.policy, &pool_id)?
                && state.1.as_ref() == self.treasury.data(&modules.state, pool)?,
            "confirmed fee state bytes differ"
        );
        ensure!(native == native_vault(vault_lock.clone(), self.treasury.balance[0])?, "confirmed native vault backing differs");
        ensure!(
            token.0.lock() == vault_lock
                && token.0.type_().to_opt() == Some(pool.cells.token.clone())
                && token.1.as_ref() == self.treasury.balance[1].to_le_bytes(),
            "confirmed token vault backing differs"
        );
        let total = [&state.0, &native.0, &token.0].into_iter().map(|output| u64::from(output.capacity())).sum::<u64>();
        ensure!(
            u128::from(total) == u128::from(self.empty_capacity) + self.treasury.balance[0],
            "confirmed treasury capacity changed"
        );
        Ok(())
    }
}

struct ClaimObservation {
    claim: FeeClaim,
    evidence: Value,
}

fn discover_claim(
    node: &Backend,
    pool: &Pool,
    controller: &Program,
    hold: &Program,
    state_and_vault: [&Program; 2],
    terms: FeeClaimTerms,
) -> Result<ClaimObservation> {
    let [state, vault] = state_and_vault;
    let state_type = state.script(pool.cells.identity.calc_script_hash().as_slice());
    let vault_lock = vault.script(state_type.calc_script_hash().as_slice());
    let pool_layout = fixed_cell_contracts(&controller.metadata)?.remove("PoolState").context("missing pool claim layout")?;
    let schema = match terms {
        FeeClaimTerms::Protocol { .. } => "ProtocolState",
        FeeClaimTerms::Extension { .. } => "ExtensionState",
    };
    let state_layout = fixed_cell_contracts(&state.metadata)?.remove(schema).context("missing treasury claim layout")?;
    let deployment = FeeClaimDeployment {
        pool_type: &pool.cells.identity,
        pool_lock: &pool.cells.controller,
        assets: [None, Some(&pool.cells.token)],
        state_type: &state_type,
        state_lock: &hold.script(&[]),
        vault_lock: &vault_lock,
        pool_layout: &pool_layout,
        state_layout: &state_layout,
        terms,
    };
    let (claim, recovery) = deployment.discover(&index_store(&node.run_dir)?, &node.rpc, node.network_domain, 64, 4096)?;
    let cell = |cell: &super::cell_index::IndexedCell| {
        json!({"out_point":prefixed(cell.out_point.as_slice()),"block_hash":prefixed(&cell.created_in.hash),
            "block_number":cell.created_in.height,"capacity":u64::from(cell.output.capacity())})
    };
    let evidence = json!({
        "kind":schema,"genesis":prefixed(&claim.genesis),"block_hash":prefixed(&claim.tip.hash),"block_number":claim.tip.height,
        "pool":cell(&claim.pool),"state":cell(&claim.treasury[0]),
        "vaults":[cell(&claim.treasury[1]),cell(&claim.treasury[2])],
        "assets":claim.assets.map(|asset|prefixed(&asset)),"amounts":claim.amounts,
        "occupied_shannons":claim.occupied_shannons,"transcript":prefixed(&claim.transcript),
        "claimant":prefixed(&claim.terms.claimant()),"fetched_blocks":recovery.fetched_blocks,"resumed":recovery.resumed_from.is_some(),
    });
    Ok(ClaimObservation { claim, evidence })
}

fn initialise(
    node: &mut Backend,
    programs: &Programs,
    modules: &FeePrograms,
    token: packed::Script,
    provider: &mut Wallet,
    governor: u8,
    beneficiary: u8,
) -> Result<(Pool, Custody, Option<extension::Custody>)> {
    let (mut pool, mut genesis) = native_pool::initialise_candidate(node, programs, token, provider, true)?;
    let pool_id = pool.cells.identity.calc_script_hash();
    let hold = modules.hold.script(&[]);
    let policy_type = modules.policy.script(pool_id.as_slice());
    let state_type = modules.state.script(pool_id.as_slice());
    let vault = modules.vault.script(state_type.calc_script_hash().as_slice());
    let policy = Policy {
        governor: node.owner(governor).calc_script_hash(),
        epoch: 0,
        rates: [30; 2],
        revision: 0,
        last_bps: 0,
        transcript: [0; 32],
    };
    let treasury = Treasury { beneficiary: node.owner(beneficiary).calc_script_hash(), balance: [0; 2], transcript: [0; 32] };
    let fee_state = occupied(cell(hold.clone(), Some(policy_type), policy.data(&modules.policy, &pool_id)?))?;
    let state = occupied(cell(hold, Some(state_type), treasury.data(&modules.state, &pool)?))?;
    let native = native_vault(vault.clone(), 0)?;
    let token = empty_token_vault(vault, pool.cells.token.clone())?;
    let empty_capacity = [&state.0, &native.0, &token.0].into_iter().map(|output| u64::from(output.capacity())).sum();
    genesis.outputs.extend([fee_state, state, native, token]);
    let extension = modules.extension.as_ref().map(|terms| terms.genesis(node, modules, &pool)).transpose()?;
    if let Some(cells) = &extension {
        genesis.outputs.extend(cells.clone());
    }
    let tx = node.build(&genesis.inputs, genesis.outputs, 7, genesis.witnesses)?;
    let output = recipe::initialise(node, programs, modules, tx)?.submit(
        node,
        &modules.installed(programs),
        "fee-treasury-initialise",
        &BUDGET,
    )?;
    pool.observe(node, &output, pool.state, 0)?;
    let custody = Custody {
        policy_point: output[8].clone(),
        vaults: [output[9].clone(), output[10].clone(), output[11].clone()],
        policy,
        treasury,
        empty_capacity,
    };
    custody.observe(node, modules, &pool)?;
    let extension = extension.map(|cells| extension::Custody::from_genesis(cells, &output));
    Ok((pool, custody, extension))
}

fn update_rate(
    node: &mut Backend,
    programs: &Programs,
    modules: &FeePrograms,
    pool: &Pool,
    custody: &mut Custody,
    governor: &mut Wallet,
    beneficiary: &mut Wallet,
) -> Result<()> {
    let pool_id = pool.cells.identity.calc_script_hash();
    let next = Policy { epoch: 1, rates: [75, 125], ..custody.policy.clone() };
    let outputs =
        vec![retain(node, &custody.policy_point, next.data(&modules.policy, &pool_id)?), cell(node.owner(governor.key), None, vec![])];
    let wrong = node.build(&[beneficiary.funding()?, custody.policy_point.clone()], outputs.clone(), 1, vec![])?;
    node.reject(
        &wrong,
        &modules.policy,
        "fee-treasury-reject-beneficiary-rate-update",
        CellScriptRuntimeError::ScriptRoleMismatch.code() as i64,
    )?;
    let transaction = node.build(&[governor.funding()?, custody.policy_point.clone()], outputs, 1, vec![])?;
    let out = recipe::update_rate(node, modules, transaction)?.submit(
        node,
        &modules.installed(programs),
        "fee-treasury-governed-rate-update",
        &BUDGET,
    )?;
    custody.policy = next;
    custody.policy_point = out[0].clone();
    custody.observe(node, modules, pool)
}

struct Trade {
    direction: Direction,
    mode: AmountMode,
    expected: [u128; 3],
    label: &'static str,
}

const TRADES: [Trade; 4] = [
    Trade {
        direction: Direction::AForB,
        mode: AmountMode::ExactInput { input: 20 * CKB, minimum_output: 1 },
        expected: [2_000_000_000, 19_092, 3_750_000],
        label: "fee-treasury-ckb-exact-input",
    },
    Trade {
        direction: Direction::BForA,
        mode: AmountMode::ExactInput { input: 8_000, minimum_output: 1 },
        expected: [8_000, 844_743_400, 15],
        label: "fee-treasury-token-exact-input",
    },
    Trade {
        direction: Direction::AForB,
        mode: AmountMode::ExactOutput { output: 5_000, maximum_input: 8 * CKB },
        expected: [535_414_920, 5_000, 1_673_171],
        label: "fee-treasury-ckb-exact-output",
    },
    Trade {
        direction: Direction::BForA,
        mode: AmountMode::ExactOutput { output: 10 * CKB, maximum_input: 20_000 },
        expected: [9_664, 1_000_000_000, 30],
        label: "fee-treasury-token-exact-output",
    },
];

fn swap_entry(
    node: &Backend,
    pool_lock: &Program,
    owner: u8,
    trade: &Trade,
    bps: u64,
    epoch: u64,
    gross: u128,
) -> Result<packed::WitnessArgs> {
    let (mode, a, b, min_a, min_b) = match (trade.direction, trade.mode) {
        (Direction::AForB, AmountMode::ExactInput { input, minimum_output }) => (1, input, 0, 0, minimum_output),
        (Direction::BForA, AmountMode::ExactInput { input, minimum_output }) => (2, 0, input, minimum_output, 0),
        (Direction::AForB, AmountMode::ExactOutput { output, maximum_input }) => (10, maximum_input, output, 0, 0),
        (Direction::BForA, AmountMode::ExactOutput { output, maximum_input }) => (11, output, maximum_input, 0, 0),
    };
    let mut args = protocol::witness_args(node, mode, 0, a, b, 0, min_a, min_b, owner).to_vec();
    args.extend([Arg::U64(bps), Arg::U64(epoch)]);
    let gross = [b"CSCUTv1\0".as_slice(), &u64::try_from(gross)?.to_le_bytes()].concat();
    Ok(pool_lock.witness(&args)?.as_builder().output_type(Some(Bytes::from(gross)).pack()).build())
}

fn move_capacity(tx: &TransactionView, from: usize, to: usize) -> Result<TransactionView> {
    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    let from_capacity = u64::from(outputs[from].capacity()).checked_sub(1).context("mutation capacity underflow")?;
    let to_capacity = u64::from(outputs[to].capacity()).checked_add(1).context("mutation capacity overflow")?;
    outputs[from] = outputs[from].clone().as_builder().capacity(from_capacity).build();
    outputs[to] = outputs[to].clone().as_builder().capacity(to_capacity).build();
    Ok(tx.as_advanced_builder().set_outputs(outputs).build())
}

struct TradeCandidate {
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
    witnesses: Vec<packed::WitnessArgs>,
    pool_state: PoolState,
    wallet_balances: [u128; 2],
    settled_amounts: [u128; 3],
    policy: Policy,
    treasury: Treasury,
}

impl TradeCandidate {
    fn build(&self, node: &Backend) -> Result<TransactionView> {
        node.build(&self.inputs, self.outputs.clone(), 5, self.witnesses.clone())
    }
}

fn trade_candidate(
    node: &Backend,
    programs: &Programs,
    modules: &FeePrograms,
    pool: &Pool,
    custody: &Custody,
    trader: &Wallet,
    funding: &packed::OutPoint,
    case: &Trade,
    bps: u64,
) -> Result<TradeCandidate> {
    let native = pool.native(node)?;
    let mut fill = node
        .measure_quote(case.label, || {
            quote_native_swap(native, pool.state.reserve_b, pool.state.total_lp, bps, case.direction, case.mode)
                .map_err(|error| anyhow::anyhow!("native fee quote: {error:?}"))
        })?
        .swap;
    let split = split_constant_product_fee(fill.amount_in, bps, SHARE_BPS).map_err(|error| anyhow::anyhow!("fee split: {error:?}"))?;
    let cut = split.protocol_credit;
    let forward = case.direction == Direction::AForB;
    let a = wallet_principal(node, &trader.a)?;
    let b = protocol::value(node, &trader.b)?;
    let balances = if forward {
        fill.next.reserve_a -= cut;
        [a.checked_sub(fill.amount_in).context("native wallet funding")?, b + fill.amount_out]
    } else {
        fill.next.reserve_b -= cut;
        [a + fill.amount_out, b.checked_sub(fill.amount_in).context("token wallet funding")?]
    };
    let revision = pool.revision + 1;
    fill.next.fee_bps = pool.state.fee_bps;
    let mut outputs = pool.outputs(programs, fill.next, revision)?;
    outputs.extend([
        wallet_output(node, trader.key, balances[0])?,
        protocol::token_cell(&programs.asset, node, &pool.cells.token, trader.key, balances[1])?,
        cell(node.owner(trader.key), None, vec![]),
    ]);
    let witness = swap_entry(node, &programs.pool, trader.key, case, bps, custody.policy.epoch, fill.amount_in)?;
    let entry = witness.input_type().to_opt().context("compiled fee witness payload missing")?.raw_data();
    let gross = witness.output_type().to_opt().context("gross input witness missing")?.raw_data();
    let pool_id = pool.cells.identity.calc_script_hash();
    let pool_predecessor = &pool.points[0];
    let pool_successor = blake2b_256(&outputs[0].1);
    let policy = Policy {
        revision,
        last_bps: bps,
        transcript: blake2b_256(
            [
                &[1],
                pool_id.as_slice(),
                pool_predecessor.as_slice(),
                &blake2b_256(&node.live[pool_predecessor].1),
                &pool_successor,
                custody.policy_point.as_slice(),
                &blake2b_256(&node.live[&custody.policy_point].1),
                &custody.policy.epoch.to_le_bytes(),
                &bps.to_le_bytes(),
                &blake2b_256(entry),
            ]
            .concat(),
        ),
        ..custody.policy.clone()
    };
    let fee_data = policy.data(&modules.policy, &pool_id)?;
    let state_point = &custody.vaults[0];
    let mut treasury = custody.treasury.clone();
    treasury.balance[usize::from(!forward)] += cut;
    treasury.transcript = blake2b_256(
        [
            &[1],
            pool_id.as_slice(),
            pool_predecessor.as_slice(),
            &pool_successor,
            state_point.as_slice(),
            &blake2b_256(&node.live[state_point].1),
            &blake2b_256(&fee_data),
            &blake2b_256(gross),
        ]
        .concat(),
    );
    outputs.push(retain(node, &custody.policy_point, fee_data));
    outputs.extend(custody.outputs(node, modules, pool, &treasury)?);
    let mut inputs = pool.points.clone();
    inputs.extend([funding.clone(), trader.a.clone(), trader.b.clone(), custody.policy_point.clone()]);
    inputs.extend(custody.vaults.clone());
    Ok(TradeCandidate {
        inputs,
        outputs,
        witnesses: vec![witness],
        pool_state: fill.next,
        wallet_balances: balances,
        settled_amounts: [fill.amount_in, fill.amount_out, cut],
        policy,
        treasury,
    })
}

fn trade(
    node: &mut Backend,
    programs: &Programs,
    modules: &FeePrograms,
    pool: &mut Pool,
    custody: &mut Custody,
    trader: &mut Wallet,
    case: &Trade,
) -> Result<()> {
    let bps = custody.policy.rates[usize::from(matches!(case.mode, AmountMode::ExactOutput { .. }))];
    let funding = trader.funding()?;
    let candidate = trade_candidate(node, programs, modules, pool, custody, trader, &funding, case, bps)?;
    ensure!(candidate.settled_amounts == case.expected, "{} differs from the independent fixture", case.label);
    let tx = candidate.build(node)?;
    if candidate.policy.revision == 1 {
        let wrong_rate = trade_candidate(node, programs, modules, pool, custody, trader, &funding, case, bps + 1)?;
        let rate_verifier = if modules.callback.is_some() { &programs.pool } else { &modules.policy };
        node.reject(
            &wrong_rate.build(node)?,
            rate_verifier,
            "fee-treasury-reject-unauthorized-quoted-rate",
            CellScriptRuntimeError::AssertionFailed.code() as i64,
        )?;
        node.reject(
            &move_capacity(&tx, 8, 5)?,
            &modules.state,
            "fee-treasury-reject-underfunded-native-vault",
            CellScriptRuntimeError::AssertionFailed.code() as i64,
        )?;
    }
    let out = recipe::swap(node, programs, modules, tx)?.submit(node, &modules.installed(programs), case.label, &BUDGET)?;
    observe_trade(node, modules, pool, custody, trader, &out, candidate)
}

fn observe_trade(
    node: &mut Backend,
    modules: &FeePrograms,
    pool: &mut Pool,
    custody: &mut Custody,
    trader: &mut Wallet,
    out: &[packed::OutPoint],
    candidate: TradeCandidate,
) -> Result<()> {
    pool.observe(node, out, candidate.pool_state, candidate.policy.revision)?;
    trader.a = out[3].clone();
    trader.b = out[4].clone();
    node.refresh(&trader.a)?;
    node.refresh(&trader.b)?;
    ensure!(
        [wallet_principal(node, &trader.a)?, protocol::value(node, &trader.b)?] == candidate.wallet_balances,
        "confirmed wallet balances differ"
    );
    custody.policy_point = out[6].clone();
    custody.vaults = [out[7].clone(), out[8].clone(), out[9].clone()];
    custody.policy = candidate.policy;
    custody.treasury = candidate.treasury;
    custody.observe(node, modules, pool)
}

fn collect(
    node: &mut Backend,
    programs: &Programs,
    modules: &FeePrograms,
    pool: &Pool,
    custody: &mut Custody,
    beneficiary: &mut Wallet,
    governor: &mut Wallet,
) -> Result<[u128; 2]> {
    let claimant = node.owner(beneficiary.key);
    let terms = FeeClaimTerms::Protocol { beneficiary: claimant.calc_script_hash().unpack(), share_bps: SHARE_BPS };
    let state_and_vault = [&modules.state, &modules.vault];
    let mut before = discover_claim(node, pool, &programs.pool, &modules.hold, state_and_vault, terms)?;
    let accrued = before.claim.amounts;
    ensure!(accrued == custody.treasury.balance, "indexed protocol fees differ from the independent fixture");
    let first = [10_000, 1];
    let final_payout = before.claim.after_payout(&claimant, first)?;
    let mut paid = [0; 2];
    for (index, payout) in [first, final_payout].into_iter().enumerate() {
        let mut treasury = custody.treasury.clone();
        treasury.balance = before.claim.after_payout(&claimant, payout)?;
        let predecessors = before.claim.treasury.each_ref().map(|cell| cell.out_point.clone());
        ensure!(predecessors == custody.vaults, "indexed protocol fee inputs differ from the fixture");
        let mut outputs = custody.outputs(node, modules, pool, &treasury)?.to_vec();
        outputs.extend([
            wallet_output(node, beneficiary.key, payout[0])?,
            protocol::token_cell(&programs.asset, node, &pool.cells.token, beneficiary.key, payout[1])?,
            cell(node.owner(beneficiary.key), None, vec![]),
        ]);
        let mut inputs = vec![beneficiary.funding()?];
        inputs.extend(predecessors);
        let tx = node.build(&inputs, outputs.clone(), 5, vec![])?;
        if index == 0 {
            ensure!(
                before.claim.after_payout(&node.owner(governor.key), payout).is_err()
                    && before.claim.after_payout(&claimant, [accrued[0] + 1, 0]).is_err(),
                "fee claim accepted a wrong owner or an overdraw"
            );
            inputs[0] = governor.funding()?;
            let wrong = node.build(&inputs, outputs, 5, vec![])?;
            node.reject(
                &wrong,
                &modules.state,
                "fee-treasury-reject-governor-collection",
                CellScriptRuntimeError::ScriptRoleMismatch.code() as i64,
            )?;
            node.reject(
                &move_capacity(&tx, 5, 3)?,
                &modules.state,
                "fee-treasury-reject-native-overpayment",
                CellScriptRuntimeError::AssertionFailed.code() as i64,
            )?;
        }
        let case = if index == 0 { "fee-treasury-partial-collection" } else { "fee-treasury-final-collection" };
        ensure!(before.claim.freshness(&node.rpc)? == QuoteFreshness::Current, "protocol fee claim changed before signing");
        let out = recipe::treasury_payout(node, programs, modules, recipe::Payout::ProtocolCollection, tx)?.submit(
            node,
            &modules.installed(programs),
            case,
            &BUDGET,
        )?;
        let after = discover_claim(node, pool, &programs.pool, &modules.hold, state_and_vault, terms)?;
        ensure!(
            after.claim.amounts == treasury.balance
                && after.claim.treasury.each_ref().map(|cell| cell.out_point.clone()) == out[..3]
                && after.claim.pool.out_point == before.claim.pool.out_point
                && matches!(before.claim.freshness(&node.rpc)?, QuoteFreshness::TipChanged(_)),
            "protocol fee claim did not follow the committed collection"
        );
        node.records.last_mut().context("missing protocol fee collection receipt")?["fee_claim"] =
            json!({"before":before.evidence,"after":after.evidence,"paid":payout,"previous_quote_stale":true});
        before = after;
        for point in pool.points.iter().chain(std::iter::once(&custody.policy_point)) {
            node.refresh(point)?;
        }
        let native = node.refresh(&out[3])?;
        let token = node.refresh(&out[4])?;
        ensure!(native == wallet_output(node, beneficiary.key, payout[0])?, "confirmed CKB payout differs");
        ensure!(
            token == protocol::token_cell(&programs.asset, node, &pool.cells.token, beneficiary.key, payout[1])?,
            "confirmed token payout differs"
        );
        paid[0] += wallet_principal(node, &out[3])?;
        paid[1] += protocol::value(node, &out[4])?;
        custody.vaults = [out[0].clone(), out[1].clone(), out[2].clone()];
        custody.treasury = treasury;
        custody.observe(node, modules, pool)?;
    }
    ensure!(paid == accrued && custody.treasury.balance == [0; 2], "confirmed protocol treasury remains unsettled");
    Ok(paid)
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Effects {
    reserves: [u128; 2],
    paid: [u128; 2],
    minted: u128,
    supply: u128,
    custody_capacity: u64,
}

fn run_route(node: &mut Backend, programs: &Programs, modules: &FeePrograms) -> Result<Effects> {
    let funds = std::array::from_fn(|i| (node.key_labels[i], [4, 7, 2, 3][i]));
    let installed = modules.installed(programs);
    let [mut provider, mut trader, mut governor, mut beneficiary] = protocol::deploy_and_fund(node, &installed, funds)?;
    let token = native_pool::fund_wallets(node, &programs.asset, &mut provider, &mut trader)?;
    let (mut pool, mut custody, _) = initialise(node, programs, modules, token, &mut provider, governor.key, beneficiary.key)?;
    update_rate(node, programs, modules, &pool, &mut custody, &mut governor, &mut beneficiary)?;
    trade(node, programs, modules, &mut pool, &mut custody, &mut trader, &TRADES[0])?;
    native_pool::liquidity(
        node,
        programs,
        &mut pool,
        &mut trader,
        LiquidityChange::Deposit { offered: [8 * CKB, 20_000], minimum_shares: 1 },
        true,
    )?;
    let lp = trader.lp.as_ref().context("new LP position missing")?;
    node.refresh(lp)?;
    let minted = protocol::value(node, lp)?;
    custody.observe(node, modules, &pool)?;
    for case in &TRADES[1..] {
        trade(node, programs, modules, &mut pool, &mut custody, &mut trader, case)?;
    }
    for shares in [1_000_000, minted - 1_000_000] {
        native_pool::liquidity(node, programs, &mut pool, &mut trader, LiquidityChange::Withdraw { shares, minimum: [1, 1] }, true)?;
        custody.observe(node, modules, &pool)?;
    }
    ensure!(trader.lp.is_none(), "final LP redemption left a remainder");
    let paid = collect(node, programs, modules, &pool, &mut custody, &mut beneficiary, &mut governor)?;
    Ok(Effects {
        reserves: [pool.state.reserve_a, pool.state.reserve_b],
        paid,
        minted,
        supply: pool.state.total_lp,
        custody_capacity: custody.empty_capacity,
    })
}

pub(super) fn run(
    node: &mut Backend,
    root: &Path,
    cellc: &Path,
    protocol_elf_hashes: &mut BTreeMap<String, String>,
    lane: Lane,
) -> Result<()> {
    let mut programs = Programs::compile(root, &node.run_dir, cellc, node, false)?;
    for program in programs.all() {
        protocol_elf_hashes.insert(program.name.clone(), prefixed(&blake2b_256(program.code())));
    }
    let base_deps = node.deps.clone();
    let mut confirmed = None;
    for route in [Route::Child, Route::StateType] {
        let start = node.records.len();
        node.deps.clone_from(&base_deps);
        let modules = FeePrograms::compile(node, cellc, route, lane, &mut programs)?;
        for program in modules.installed(&programs) {
            protocol_elf_hashes.insert(program.name.clone(), prefixed(&blake2b_256(program.code())));
        }
        eprintln!("[finance-node] committing {} {}", route.name(), lane.name());
        let effects = match lane {
            Lane::Protocol => {
                let effects = run_route(node, &programs, &modules).with_context(|| format!("{} fee treasury", route.name()))?;
                let expected = Effects {
                    reserves: [50_705_113_417, 493_337],
                    paid: [5_423_171, 45],
                    minted: 2_432_696,
                    supply: 158_113_883,
                    custody_capacity: 54_900_000_001,
                };
                ensure!(effects == expected, "confirmed fee treasury amounts differ from the independent fixture: {effects:?}");
                serde_json::to_value(effects)?
            }
            Lane::Extension => {
                let effects =
                    extension::run_route(node, &programs, &modules).with_context(|| format!("{} fee extension", route.name()))?;
                serde_json::to_value(effects)?
            }
        };
        for record in &mut node.records[start..] {
            record["fee_route"] = json!(route.name());
        }
        node.records.push(json!({"case":format!("{}-confirmed-effects", lane.name()),"status":"matched",
            "fee_route":route.name(),"effects":effects}));
        if let Some(prior) = &confirmed {
            ensure!(prior == &effects, "the two fee routes settled different confirmed effects");
        }
        confirmed = Some(effects);
    }
    Ok(())
}
