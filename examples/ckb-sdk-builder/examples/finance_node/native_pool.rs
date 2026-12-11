//! Signed native CKB/token pool transactions on the pinned disposable node.

#[path = "native_pool_retirement.rs"]
pub(super) mod retirement;
#[path = "native_pool_storage.rs"]
pub(super) mod storage;

#[path = "native_pool_recipe.rs"]
mod recipe;

use super::{
    backed_claims,
    backend::{cell, Backend, Cell, Program},
    bundle::submit_checked_with_budget,
    native_capacity::{
        measure, quote_native_liquidity, quote_native_swap, AmountMode, LiquidityChange, LiquidityQuote, NativeReserve,
        ReserveCommitments,
    },
    native_pool_cells::{native_output, NativePoolCells, NativePoolDeployment},
    pool_operation_recipe::{initialise as genesis_recipe, Entries},
    protocol::{self, Programs, Wallet},
    quote::{self, Direction, PoolState},
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::EntryWitnessArg;
use ckb_types::{bytes::Bytes, core::TransactionView, packed, prelude::*};
use serde_json::json;

pub(super) const CKB: u128 = 100_000_000;
const BUDGET: CommitBudget = CommitBudget { cycles: 5_000_000, transaction_bytes: 8192, witness_bytes: 1024 };

fn programs(programs: &Programs) -> [&Program; 5] {
    [&programs.asset, &programs.reserve, &programs.lp, &programs.minimum, &programs.pool]
}

pub(super) struct Pool {
    pub(super) cells: NativePoolCells,
    pub(super) points: Vec<packed::OutPoint>,
    pub(super) state: PoolState,
    pub(super) revision: u64,
}

impl Pool {
    pub(super) fn outputs(&self, programs: &Programs, state: PoolState, revision: u64) -> Result<Vec<Cell>> {
        let state_data = programs.pool.data("PoolState", &self.cells.state_fields(state, revision))?;
        let native_data = programs.reserve.data("ReserveData", &self.cells.reserve_fields(state.reserve_a, true))?;
        let token_data = programs.reserve.data("ReserveData", &self.cells.reserve_fields(state.reserve_b, false))?;
        Ok(vec![
            cell(self.cells.controller.clone(), Some(self.cells.identity.clone()), state_data),
            (self.cells.native_reserve_output(state.reserve_a).context("native reserve capacity")?, Bytes::from(native_data)),
            cell(self.cells.token_reserve.clone(), Some(self.cells.token.clone()), token_data),
        ])
    }

    fn shares(&self, programs: &Programs, owner: packed::Script, amount: u128) -> Result<Cell> {
        let data = programs.lp.data("ShareData", &self.cells.share_fields(amount))?;
        Ok(cell(owner, Some(self.cells.lp.clone()), data))
    }

    pub(super) fn observe(&mut self, node: &mut Backend, points: &[packed::OutPoint], state: PoolState, revision: u64) -> Result<()> {
        self.points = points[..3].to_vec();
        self.state = state;
        self.revision = revision;
        let (output, data) = node.refresh(&points[0])?;
        ensure!(
            output.lock() == self.cells.controller && output.type_().to_opt().as_ref() == Some(&self.cells.identity),
            "pool identity changed"
        );
        for (offset, amount) in [(208, state.reserve_a), (224, state.reserve_b), (240, state.total_lp)] {
            ensure!(u128::from_le_bytes(data[offset..offset + 16].try_into()?) == amount, "pool balance at offset {offset} differs");
        }
        ensure!(u64::from_le_bytes(data[256..264].try_into()?) == revision, "pool revision differs");
        node.refresh(&points[1])?;
        node.refresh(&points[2])?;
        let native = self.native(node)?;
        ensure!(
            u128::from(native.tradable()) == state.reserve_a && protocol::value(node, &points[1])? == state.reserve_a,
            "native reserve differs"
        );
        ensure!(protocol::value(node, &points[2])? == state.reserve_b, "typed reserve differs");
        node.records.push(json!({"case":"native-pool-capacity-observation","status":"matched","revision":revision,
            "tradable_shannons":native.tradable(),"occupied_shannons":native.physical().occupied,
            "total_shannons":native.physical().total,"token_inventory":state.reserve_b,"lp_supply":state.total_lp}));
        Ok(())
    }

    pub(super) fn native(&self, node: &Backend) -> Result<NativeReserve> {
        let (output, data) = &node.live[&self.points[1]];
        ensure!(output.type_().is_none() && output.lock() == self.cells.native_reserve, "native reserve envelope differs");
        let storage = measure(output, data.len()).map_err(|error| anyhow::anyhow!("{error:?}"))?.occupied;
        NativeReserve::from_cell(output, data.len(), ReserveCommitments { storage_deposit: storage, claims: 0, fees: 0 })
            .map_err(|error| anyhow::anyhow!("native reserve capacity: {error:?}"))
    }
}

pub(super) fn wallet_output(node: &Backend, owner: u8, amount: u128) -> Result<Cell> {
    let output = native_output(node.owner(owner), 0, amount).context("native wallet capacity")?;
    Ok((output, Bytes::new()))
}

pub(super) fn wallet_principal(node: &Backend, point: &packed::OutPoint) -> Result<u128> {
    let (output, data) = node.live.get(point).context("native wallet input missing")?;
    Ok(measure(output, data.len()).map_err(|error| anyhow::anyhow!("{error:?}"))?.available.into())
}

pub(super) fn submit_checked(
    node: &mut Backend,
    installed: &[&Program],
    tx: &TransactionView,
    label: &str,
) -> Result<Vec<packed::OutPoint>> {
    submit_checked_with_budget(node, installed, tx, label, &BUDGET)
}

pub(super) fn initialise(node: &mut Backend, programs: &Programs, token: packed::Script, provider: &mut Wallet) -> Result<Pool> {
    let (mut pool, transaction) = initialise_candidate(node, programs, token, provider, false)?;
    let tx = node.build(&transaction.inputs, transaction.outputs, 7, transaction.witnesses)?;
    let candidate = genesis_recipe(
        node,
        Entries { controller: (&programs.pool, &pool.cells.controller), lp: (&programs.lp, &pool.cells.lp) },
        tx,
    )?;
    let installed = self::programs(programs);
    let points = candidate.submit(node, &installed, "native-pool-initialise-real-reserves", &BUDGET)?;
    pool.observe(node, &points, pool.state, 0)?;
    Ok(pool)
}

pub(super) struct GenesisCandidate {
    pub(super) inputs: [packed::OutPoint; 4],
    pub(super) outputs: Vec<Cell>,
    pub(super) witnesses: Vec<packed::WitnessArgs>,
}

pub(super) fn initialise_candidate(
    node: &mut Backend,
    programs: &Programs,
    token: packed::Script,
    provider: &mut Wallet,
    governed: bool,
) -> Result<(Pool, GenesisCandidate)> {
    let anchor = provider.funding()?;
    let first = packed::CellInput::new_builder().previous_output(anchor.clone()).build();
    let deployed = NativePoolDeployment {
        network: node.network_domain,
        pool: programs.pool.script(&[]).code_hash(),
        asset: programs.asset.script(&[]).code_hash(),
        reserve: programs.reserve.script(&[]).code_hash(),
        lp: programs.lp.script(&[]).code_hash(),
        minimum: programs.minimum.script(&[]).code_hash(),
    };
    let cells = deployed.open(&first, token, 30, 1).context("native pool configuration")?;
    let [a, b] = [500 * CKB, 500_000];
    let quoted = node.measure_quote("native-pool-initialise", || quote::initialise(a, b, 30, 1))?;
    let pool = Pool { cells, points: Vec::new(), state: quoted.next, revision: 0 };
    let data = programs.pool.data("PoolState", &pool.cells.state_fields(quoted.next, 0))?;
    let bootstrap = node.build(
        &[provider.funding()?],
        vec![cell(pool.cells.controller.clone(), None, data), cell(node.owner(provider.key), None, vec![])],
        1,
        vec![],
    )?;
    let boot = node.commit(&node.sign(&bootstrap)?, "native-pool-real-bootstrap")?;
    let mut outputs = pool.outputs(programs, quoted.next, 0)?;
    outputs.extend([
        wallet_output(node, provider.key, wallet_principal(node, &provider.a)? - a)?,
        protocol::token_cell(&programs.asset, node, &pool.cells.token, provider.key, protocol::value(node, &provider.b)? - b)?,
        pool.shares(programs, node.owner(provider.key), quoted.minted)?,
        pool.shares(programs, pool.cells.minimum.clone(), quote::LOCKED_MINIMUM)?,
        cell(node.owner(provider.key), None, vec![]),
    ]);
    let inputs = [anchor, boot[0].clone(), provider.a.clone(), provider.b.clone()];
    let args = protocol::witness_args(node, 0, 1, a, b, quoted.minted, 0, 0, provider.key);
    let witnesses = vec![packed::WitnessArgs::default(), liquidity_witness(&programs.pool, args, governed)?];
    Ok((pool, GenesisCandidate { inputs, outputs, witnesses }))
}

fn pool_witness_args(mut arguments: [EntryWitnessArg; 9], [input, output]: [u64; 2]) -> [EntryWitnessArg; 9] {
    arguments[1] = EntryWitnessArg::U64(input);
    arguments[2] = EntryWitnessArg::U64(output);
    arguments
}

fn liquidity_witness(program: &Program, args: [EntryWitnessArg; 9], governed: bool) -> Result<packed::WitnessArgs> {
    if governed {
        let mut args = args.to_vec();
        args.extend([EntryWitnessArg::U64(0), EntryWitnessArg::U64(0)]);
        program.witness(&args)
    } else {
        program.witness(&args)
    }
}

pub(super) fn trade(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut Pool,
    wallet: &mut Wallet,
    direction: Direction,
    mode: AmountMode,
    label: Option<&str>,
) -> Result<()> {
    let native = pool.native(node)?;
    let priced = node.measure_quote("native-pool-swap", || {
        quote_native_swap(native, pool.state.reserve_b, pool.state.total_lp, pool.state.fee_bps, direction, mode)
            .map_err(|error| anyhow::anyhow!("{error:?}"))
    })?;
    let quote = priced.swap;
    let a = wallet_principal(node, &wallet.a)?;
    let b = protocol::value(node, &wallet.b)?;
    let (next_a, next_b) = if direction == Direction::AForB {
        (a.checked_sub(quote.amount_in).context("native trade balance")?, b + quote.amount_out)
    } else {
        (a + quote.amount_out, b.checked_sub(quote.amount_in).context("token trade balance")?)
    };
    let (id, a_max, b_max, min_a, min_b, operation) = match (direction, mode) {
        (Direction::AForB, AmountMode::ExactInput { input, minimum_output }) => {
            (1, input, 0, 0, minimum_output, "native-pool-a-for-b-exact-input")
        }
        (Direction::BForA, AmountMode::ExactInput { input, minimum_output }) => {
            (2, 0, input, minimum_output, 0, "native-pool-b-for-a-exact-input")
        }
        (Direction::AForB, AmountMode::ExactOutput { output, maximum_input }) => {
            (10, maximum_input, output, 0, 0, "native-pool-a-for-b-exact-output")
        }
        (Direction::BForA, AmountMode::ExactOutput { output, maximum_input }) => {
            (11, output, maximum_input, 0, 0, "native-pool-b-for-a-exact-output")
        }
    };
    let revision = pool.revision + 1;
    let mut outputs = pool.outputs(programs, quote.next, revision)?;
    let token_capacity = node.live.get(&wallet.b).context("token wallet input missing")?.0.capacity();
    let (token, token_data) = protocol::token_cell(&programs.asset, node, &pool.cells.token, wallet.key, next_b)?;
    outputs.extend([
        wallet_output(node, wallet.key, next_a)?,
        (token.as_builder().capacity(token_capacity).build(), token_data),
        cell(node.owner(wallet.key), None, vec![]),
    ]);
    let mut inputs = pool.points.clone();
    inputs.extend([wallet.funding()?, wallet.a.clone(), wallet.b.clone()]);
    let args = protocol::witness_args(node, id, 0, a_max, b_max, 0, min_a, min_b, wallet.key);
    let points = recipe::complete(
        node,
        programs,
        pool,
        recipe::Operation::Swap,
        recipe::Cells { inputs: &inputs, outputs: &outputs },
        label.unwrap_or(operation),
        |bases| liquidity_witness(&programs.pool, pool_witness_args(args.clone(), bases), false),
    )?;
    wallet.a = points[3].clone();
    wallet.b = points[4].clone();
    ensure!(
        wallet_principal(node, &wallet.a)? == next_a && protocol::value(node, &wallet.b)? == next_b,
        "confirmed trade balance differs"
    );
    pool.observe(node, &points, quote.next, revision)
}

/// Return the two confirmed owner asset outputs. Deposits replace the selected
/// wallet Cells. Redemptions leave those Cells live and return separate payouts.
pub(super) fn liquidity(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut Pool,
    wallet: &mut Wallet,
    change: LiquidityChange,
    governed: bool,
) -> Result<[packed::OutPoint; 2]> {
    liquidity_named(node, programs, pool, wallet, change, governed, None)
}

pub(super) fn liquidity_named(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut Pool,
    wallet: &mut Wallet,
    change: LiquidityChange,
    governed: bool,
    case: Option<&str>,
) -> Result<[packed::OutPoint; 2]> {
    let native = pool.native(node)?;
    let (quoted, _) = node.measure_quote("native-pool-liquidity", || {
        quote_native_liquidity(native, pool.state.reserve_b, pool.state.total_lp, pool.state.fee_bps, change)
            .map_err(|error| anyhow::anyhow!("{error:?}"))
    })?;
    let mut inputs = pool.points.clone();
    inputs.push(wallet.funding()?);
    let revision = pool.revision + 1;
    let (next, mut outputs, entry, label, amounts) = match (change, quoted) {
        (LiquidityChange::Deposit { offered, minimum_shares }, LiquidityQuote::Deposit(deposit)) => {
            inputs.extend([wallet.a.clone(), wallet.b.clone()]);
            let a = wallet_principal(node, &wallet.a)?.checked_sub(deposit.used_a).context("liquidity CKB funding")?;
            let b = protocol::value(node, &wallet.b)?.checked_sub(deposit.used_b).context("liquidity token funding")?;
            let mut outputs = pool.outputs(programs, deposit.next, revision)?;
            outputs.extend([
                wallet_output(node, wallet.key, a)?,
                protocol::token_cell(&programs.asset, node, &pool.cells.token, wallet.key, b)?,
                pool.shares(programs, node.owner(wallet.key), deposit.minted)?,
            ]);
            (
                deposit.next,
                outputs,
                protocol::witness_args(node, 3, 0, offered[0], offered[1], minimum_shares, 0, 0, wallet.key),
                "native-pool-lp-deposit",
                [a, b],
            )
        }
        (LiquidityChange::Withdraw { shares, minimum }, LiquidityQuote::Withdraw(withdraw)) => {
            let ticket = wallet.lp.as_ref().context("wallet has no pool LP shares")?;
            let remaining = protocol::value(node, ticket)?.checked_sub(shares).context("insufficient LP shares")?;
            inputs.push(ticket.clone());
            let mut outputs = pool.outputs(programs, withdraw.next, revision)?;
            outputs.extend([
                wallet_output(node, wallet.key, withdraw.paid_a)?,
                protocol::token_cell(&programs.asset, node, &pool.cells.token, wallet.key, withdraw.paid_b)?,
            ]);
            if remaining > 0 {
                outputs.push(pool.shares(programs, node.owner(wallet.key), remaining)?);
            }
            (
                withdraw.next,
                outputs,
                protocol::witness_args(node, 4, 0, 0, 0, shares, minimum[0], minimum[1], wallet.key),
                "native-pool-lp-withdrawal",
                [withdraw.paid_a, withdraw.paid_b],
            )
        }
        _ => anyhow::bail!("liquidity quote differs from the requested operation"),
    };
    let change_index = outputs.len();
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    let operation = match change {
        LiquidityChange::Deposit { .. } => recipe::Operation::Deposit,
        LiquidityChange::Withdraw { .. } => recipe::Operation::Withdraw,
    };
    let points = recipe::complete(
        node,
        programs,
        pool,
        operation,
        recipe::Cells { inputs: &inputs, outputs: &outputs },
        case.unwrap_or(label),
        |bases| liquidity_witness(&programs.pool, pool_witness_args(entry.clone(), bases), governed),
    )?;
    let assets = [points[3].clone(), points[4].clone()];
    node.refresh(&assets[0])?;
    node.refresh(&assets[1])?;
    ensure!(
        [wallet_principal(node, &assets[0])?, protocol::value(node, &assets[1])?] == amounts,
        "confirmed liquidity proceeds differ from the quote"
    );
    if matches!(change, LiquidityChange::Deposit { .. }) {
        [wallet.a, wallet.b] = assets.clone();
    }
    wallet.lp = (change_index == 6).then(|| points[5].clone());
    pool.observe(node, &points, next, revision)?;
    Ok(assets)
}

pub(super) fn fund_wallets(node: &mut Backend, asset: &Program, provider: &mut Wallet, trader: &mut Wallet) -> Result<packed::Script> {
    fund_wallets_with_inventory(node, asset, provider, trader, [600_000, 400_000])
}

pub(super) fn fund_wallets_with_inventory(
    node: &mut Backend,
    asset: &Program,
    provider: &mut Wallet,
    trader: &mut Wallet,
    inventory: [u128; 2],
) -> Result<packed::Script> {
    let funding = provider.funding()?;
    let (token, issued) = protocol::issue_asset_amount(
        asset,
        node,
        provider.key,
        provider.key,
        funding,
        "native-pool-issue-token",
        inventory.iter().sum(),
    )?;
    let outputs = vec![
        wallet_output(node, provider.key, 2_000 * CKB)?,
        wallet_output(node, trader.key, 2_000 * CKB)?,
        protocol::token_cell(asset, node, &token, provider.key, inventory[0])?,
        protocol::token_cell(asset, node, &token, trader.key, inventory[1])?,
        cell(node.owner(provider.key), None, vec![]),
    ];
    let tx = node.build(&[issued, provider.funding()?], outputs, 4, vec![])?;
    let wallets = node.commit(&node.sign(&tx)?, "native-pool-fund-provider-and-trader")?;
    provider.a = wallets[0].clone();
    trader.a = wallets[1].clone();
    provider.b = wallets[2].clone();
    trader.b = wallets[3].clone();
    Ok(token)
}

pub fn run(node: &mut Backend, claims: &backed_claims::Programs) -> Result<()> {
    let deployment = &claims.pool;
    let funds = [(node.key_labels[0], 12), (node.key_labels[1], 20)];
    let [mut provider, mut trader] = protocol::deploy_and_fund(node, &claims.all(), funds)?;
    let token = fund_wallets(node, &deployment.asset, &mut provider, &mut trader)?;
    let mut pool = initialise(node, deployment, token, &mut provider)?;
    for (direction, mode) in [
        (Direction::AForB, AmountMode::ExactInput { input: 20 * CKB, minimum_output: 1 }),
        (Direction::BForA, AmountMode::ExactInput { input: 8_000, minimum_output: 1 }),
        (Direction::AForB, AmountMode::ExactOutput { output: 5_000, maximum_input: 8 * CKB }),
        (Direction::BForA, AmountMode::ExactOutput { output: 10 * CKB, maximum_input: 20_000 }),
    ] {
        trade(node, deployment, &mut pool, &mut trader, direction, mode, None)?;
    }
    liquidity(
        node,
        deployment,
        &mut pool,
        &mut trader,
        LiquidityChange::Deposit { offered: [8 * CKB, 20_000], minimum_shares: 1 },
        false,
    )?;
    let funding = [trader.a.clone(), trader.b.clone()];
    liquidity(node, deployment, &mut pool, &mut trader, LiquidityChange::Withdraw { shares: 1_000_000, minimum: [1, 1] }, false)?;
    let shares = protocol::value(node, trader.lp.as_ref().context("remaining LP shares")?)?;
    liquidity(node, deployment, &mut pool, &mut trader, LiquidityChange::Withdraw { shares, minimum: [1, 1] }, false)?;
    ensure!(trader.lp.is_none(), "final LP burn left a remainder");
    backed_claims::native_pool_swaps::run(node, claims, &mut pool, &mut trader, funding)
}
