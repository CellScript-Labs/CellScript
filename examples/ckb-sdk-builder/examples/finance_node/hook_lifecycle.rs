//! Commit identical lifecycle operations with exact children or a state Type.

use super::{
    backend::{cell, prefixed, Backend, Cell, Program},
    hook_lifecycle_deployment,
    protocol::{self, Pool, Programs, SwapAmount, Wallet},
    quote::{Direction, PoolState},
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::{package::frozen_interface::EntrySelection, runtime_errors::CellScriptRuntimeError};
use ckb_hash::blake2b_256;
use ckb_types::{
    core::{Capacity, TransactionView},
    packed,
    prelude::*,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

#[path = "hook_lifecycle_recipe.rs"]
mod recipe;

const BUDGET: CommitBudget = CommitBudget { cycles: 10_000_000, transaction_bytes: 8_192, witness_bytes: 1_024 };

#[derive(Clone, Copy)]
pub(super) enum Route {
    Child,
    Receipt,
}

impl Route {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Child => "hook-lifecycle-child",
            Self::Receipt => "hook-lifecycle-type",
        }
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Initialize,
    Deposit,
    Swap(Direction, SwapAmount),
    Donate,
    Withdraw,
}

impl Operation {
    fn mode(self) -> u64 {
        match self {
            Self::Initialize => 0,
            Self::Deposit => 3,
            Self::Swap(Direction::AForB, SwapAmount::ExactInput { .. }) => 1,
            Self::Swap(Direction::BForA, SwapAmount::ExactInput { .. }) => 2,
            Self::Swap(Direction::AForB, SwapAmount::ExactOutput { .. }) => 7,
            Self::Swap(Direction::BForA, SwapAmount::ExactOutput { .. }) => 8,
            Self::Donate => 12,
            Self::Withdraw => 4,
        }
    }

    fn selectors(self) -> [u64; 2] {
        match self {
            Self::Initialize => [1, 2],
            Self::Deposit => [3, 4],
            Self::Withdraw => [5, 6],
            Self::Swap(..) => [7, 8],
            Self::Donate => [9, 10],
        }
    }
}

fn transcript(
    node: &Backend,
    pool: &Pool,
    tx: &TransactionView,
    operation: Operation,
    prior_hook: Option<&packed::OutPoint>,
    selectors: [u64; 2],
) -> Result<[u8; 32]> {
    let input = tx.inputs().get(usize::from(prior_hook.is_none())).context("missing lifecycle pool input")?.previous_output();
    let prior = &node.live.get(&input).context("missing live lifecycle pool")?.1;
    let next = tx.outputs_data().get(0).context("missing lifecycle pool successor")?.raw_data();
    let approval = blake2b_256(
        [
            &[2],
            pool.identity.calc_script_hash().as_slice(),
            input.as_slice(),
            &blake2b_256(prior),
            &blake2b_256(&next),
            &operation.mode().to_le_bytes(),
            &[1],
            &selectors[0].to_le_bytes(),
            &selectors[1].to_le_bytes(),
        ]
        .concat(),
    );
    let Some(hook) = prior_hook else { return Ok(approval) };
    let prior = node.live.get(hook).context("missing lifecycle predecessor")?;
    Ok(blake2b_256([&[2], hook.as_slice(), &blake2b_256(&prior.1), approval.as_slice()].concat()))
}

fn hook_data(state: &Program, pool: &Pool, call: u64, revision: u64, transcript: [u8; 32]) -> Result<Vec<u8>> {
    state.data(
        "HookState",
        &[
            ("pool", pool.identity.calc_script_hash().as_slice().to_vec()),
            ("calls", call.to_le_bytes().to_vec()),
            ("last_pool_revision", revision.to_le_bytes().to_vec()),
            ("transcript", transcript.to_vec()),
        ],
    )
}

fn attach(node: &Backend, candidate: &TransactionView, hook: Option<&packed::OutPoint>, successor: Cell) -> Result<TransactionView> {
    let mut inputs = candidate.inputs().into_iter().map(|input| input.previous_output()).collect::<Vec<_>>();
    inputs.extend(hook.cloned());
    let mut outputs =
        candidate.outputs().into_iter().zip(candidate.outputs_data().into_iter().map(|data| data.raw_data())).collect::<Vec<_>>();
    let change = outputs.len() - 1;
    outputs.push(successor);
    let witnesses = candidate
        .witnesses()
        .into_iter()
        .map(|bytes| packed::WitnessArgs::from_slice(&bytes.raw_data()))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    node.build(&inputs, outputs, change, witnesses)
}

fn split_inventory(
    node: &mut Backend,
    programs: &Programs,
    assets: &[packed::Script; 2],
    first: &mut Wallet,
    second: &mut Wallet,
) -> Result<()> {
    const TRANSFER: u128 = 100_000;
    let outputs = vec![
        protocol::token(programs, node, &assets[0], first.key, protocol::value(node, &first.a)? - TRANSFER)?,
        protocol::token(programs, node, &assets[1], first.key, protocol::value(node, &first.b)? - TRANSFER)?,
        protocol::token(programs, node, &assets[0], second.key, TRANSFER)?,
        protocol::token(programs, node, &assets[1], second.key, TRANSFER)?,
        cell(node.owner(first.key), None, vec![]),
    ];
    let funding = first.funding()?;
    let tx = node.build(&[first.a.clone(), first.b.clone(), funding], outputs, 4, vec![programs.asset.witness(&[])?; 2])?;
    let points = node.commit(&node.sign(&tx)?, "hook-fund-second-liquidity-owner")?;
    first.a = points[0].clone();
    first.b = points[1].clone();
    second.a = points[2].clone();
    second.b = points[3].clone();
    Ok(())
}

fn donate(
    programs: &Programs,
    node: &Backend,
    pool: &Pool,
    wallet: &Wallet,
    funding: packed::OutPoint,
) -> Result<(TransactionView, PoolState)> {
    let [a, b] = [700, 900];
    let state = PoolState { reserve_a: pool.state.reserve_a + a, reserve_b: pool.state.reserve_b + b, ..pool.state };
    let inputs = [pool.points.clone(), vec![funding, wallet.a.clone(), wallet.b.clone()]].concat();
    let outputs = vec![
        cell(
            pool.controller.clone(),
            Some(pool.identity.clone()),
            protocol::pool_data(programs, node, pool, state, pool.revision + 1)?,
        ),
        protocol::reserve(programs, pool, 0, state.reserve_a)?,
        protocol::reserve(programs, pool, 1, state.reserve_b)?,
        protocol::token(
            programs,
            node,
            &pool.assets[0],
            wallet.key,
            protocol::value(node, &wallet.a)?.checked_sub(a).context("donation A balance")?,
        )?,
        protocol::token(
            programs,
            node,
            &pool.assets[1],
            wallet.key,
            protocol::value(node, &wallet.b)?.checked_sub(b).context("donation B balance")?,
        )?,
        cell(node.owner(wallet.key), None, vec![]),
    ];
    let witnesses = vec![
        protocol::witness(programs, node, 12, 0, a, b, 0, 0, 0, wallet.key)?,
        programs.asset.witness(&[])?,
        programs.asset.witness(&[])?,
    ];
    Ok((node.build(&inputs, outputs, 5, witnesses)?, state))
}

fn wallet_totals(node: &Backend, wallet: &Wallet, assets: &[packed::Script; 2]) -> Result<[u128; 2]> {
    let owner = node.owner(wallet.key);
    let amount = |asset: &packed::Script| {
        protocol::sum_amounts(
            node.live.values().filter(|(output, _)| output.lock() == owner && output.type_().to_opt().as_ref() == Some(asset)),
        )
    };
    Ok([amount(&assets[0])?, amount(&assets[1])?])
}

pub(super) fn run(
    node: &mut Backend,
    root: &Path,
    cellc: &Path,
    hashes: &mut BTreeMap<String, String>,
    route: Route,
) -> Result<Value> {
    let mut programs = Programs::compile(root, &node.run_dir, cellc, node, false)?;
    let packages = node.run_dir.join("packages/finance");
    let artifacts = node.run_dir.join("artifacts");
    let compile =
        |package: &str, name: &str, entry| Program::compile_entry(&packages.join(package), name, entry, cellc, node, &artifacts);
    let children = if matches!(route, Route::Child) {
        Some([
            compile("hook-child", "lifecycle-before", EntrySelection::Action("before_lifecycle".into()))?,
            compile("hook-child", "lifecycle-after", EntrySelection::Action("after_lifecycle".into()))?,
        ])
    } else {
        None
    };
    let state_entry = if children.is_some() { "child_lifecycle" } else { "receipt_lifecycle" };
    let state = compile("hook-state", "lifecycle-state", EntrySelection::Action(state_entry.into()))?;
    let hold = compile("hook-state", "lifecycle-hold", EntrySelection::Lock("hold".into()))?;
    let first_child_dep = (node.deps.len() + programs.all().len()) as u64;
    let pins = children
        .as_ref()
        .map(|children| std::array::from_fn(|index| (first_child_dep + index as u64, blake2b_256(children[index].code()))));
    let entry =
        hook_lifecycle_deployment::pin(&packages, blake2b_256(state.code()), hold.script(&[]).calc_script_hash().unpack(), pins)?;
    programs.pool = compile("hook-lifecycle-pool", "pool", EntrySelection::Lock(entry.into()))?;
    let installed = programs.all().into_iter().chain(children.iter().flatten()).chain([&state, &hold]).collect::<Vec<_>>();
    hashes.extend(installed.iter().map(|program| (program.name.clone(), prefixed(&blake2b_256(program.code())))));
    let funding = [(node.key_labels[0], 28), (node.key_labels[1], 16)];
    let [mut first, mut second] = protocol::deploy_and_fund(node, &installed, funding)?;
    let assets = protocol::issue_assets(&programs, node, &mut first, &mut second)?;
    split_inventory(node, &programs, &assets, &mut first, &mut second)?;

    let opening = [wallet_totals(node, &first, &assets)?, wallet_totals(node, &second, &assets)?];
    let (mut pool, candidate) = protocol::initialise(&programs, node, &mut first, assets, 30, 100, 100_000, 500_000)?;
    let pool_id = pool.identity.calc_script_hash();
    let hook_type = state.script(pool_id.as_slice());
    let hold_lock = hold.script(&[]);
    let mut hook = None;
    let mut hook_capacity = 0;
    let operations = [
        ("initialise", Operation::Initialize),
        ("add-liquidity", Operation::Deposit),
        ("swap-a-for-b", Operation::Swap(Direction::AForB, SwapAmount::ExactInput { gross: 2500, minimum_output: 1 })),
        ("swap-b-for-a", Operation::Swap(Direction::BForA, SwapAmount::ExactInput { gross: 2000, minimum_output: 1 })),
        ("swap-a-for-b-exact-out", Operation::Swap(Direction::AForB, SwapAmount::ExactOutput { output: 800, maximum_input: 10_000 })),
        ("swap-b-for-a-exact-out", Operation::Swap(Direction::BForA, SwapAmount::ExactOutput { output: 500, maximum_input: 10_000 })),
        ("donate", Operation::Donate),
        ("remove-liquidity", Operation::Withdraw),
    ];
    for (index, (label, operation)) in operations.into_iter().enumerate() {
        let (tx, next) = match operation {
            Operation::Initialize => (candidate.clone(), pool.state),
            Operation::Deposit => {
                let funding = second.funding()?;
                let (tx, quote) = protocol::deposit(&programs, node, &pool, &second, funding, 10_000, 50_000)?;
                (tx, quote.next)
            }
            Operation::Swap(direction, amount) => {
                let funding = first.funding()?;
                let (tx, quote) = protocol::swap_trade(&programs, node, &pool, &first, funding, direction, amount)?;
                (tx, quote.next)
            }
            Operation::Donate => {
                let funding = first.funding()?;
                donate(&programs, node, &pool, &first, funding)?
            }
            Operation::Withdraw => {
                let funding = second.funding()?;
                let (tx, quote) = protocol::withdraw(&programs, node, &pool, &second, funding, 1000)?;
                (tx, quote.next)
            }
        };
        let expected = operation.selectors();
        let data = hook_data(
            &state,
            &pool,
            index as u64 + 1,
            index as u64,
            transcript(node, &pool, &tx, operation, hook.as_ref(), expected)?,
        )?;
        let mut successor = cell(hold_lock.clone(), Some(hook_type.clone()), data);
        let occupied = successor.0.occupied_capacity(Capacity::bytes(successor.1.len())?)?.as_u64();
        if index == 0 {
            hook_capacity = occupied;
        }
        ensure!(occupied == hook_capacity, "Hook Cell occupied capacity changed");
        successor.0 = successor.0.as_builder().capacity(hook_capacity).build();
        node.reject(
            &tx,
            &programs.pool,
            &format!("lifecycle-{label}-requires-hook"),
            CellScriptRuntimeError::ScriptFieldMalformed.code() as i64,
        )?;
        let wrong = transcript(node, &pool, &tx, operation, hook.as_ref(), [expected[1], expected[0]])?;
        let bad = hook_data(&state, &pool, index as u64 + 1, index as u64, wrong)?;
        let reordered = attach(node, &tx, hook.as_ref(), (successor.0.clone(), bad.into()))?;
        node.reject(&reordered, &state, &format!("lifecycle-{label}-rejects-phase-order"), 5)?;
        let candidate = recipe::compose(node, [&programs.pool, &state, &hold], &tx, operation, hook.as_ref(), successor.clone())?;
        let reference = attach(node, &tx, hook.as_ref(), successor)?;
        let prepared = candidate.prepare(node, &installed, &reference)?;
        let points = candidate.submit(node, &installed, prepared, &reference, &format!("lifecycle-{label}"), &BUDGET)?;
        hook = points.last().cloned();
        pool.points = points[..3].to_vec();
        pool.state = next;
        pool.revision = index as u64;
        ensure!(
            protocol::value(node, &points[1])? == next.reserve_a && protocol::value(node, &points[2])? == next.reserve_b,
            "signed lifecycle successors disagree with the wallet quote"
        );
        match operation {
            Operation::Initialize | Operation::Swap(..) | Operation::Donate => {
                first.a = points[3].clone();
                first.b = points[4].clone();
            }
            Operation::Deposit => {
                second.a = points[3].clone();
                second.b = points[4].clone();
                second.lp = Some(points[5].clone());
            }
            Operation::Withdraw => second.lp = Some(points[5].clone()),
        }
    }
    let closing = [wallet_totals(node, &first, &pool.assets)?, wallet_totals(node, &second, &pool.assets)?];
    let (_, last_hook) = node.live.get(&hook.context("missing final live Hook Cell")?).context("Hook Cell was not committed")?;
    Ok(json!({
        "opening_wallets":opening,
        "closing_wallets":closing,
        "reserves":[pool.state.reserve_a,pool.state.reserve_b],
        "lp_supply":pool.state.total_lp,
        "hook_capacity":hook_capacity,
        "hook_calls":u64::from_le_bytes(last_hook[32..40].try_into()?),
        "pool_revision":pool.revision,
    }))
}
