//! Compare one funded creation transaction with creation followed by provision.

use super::*;
use crate::concentrated_range_settlement::{prepare_initial_position, InitialPositionOrder};

const ORDER: InitialPositionOrder =
    InitialPositionOrder { tick: 4096, boundaries: [4036, 4156], liquidity: 7_000, maximum_principal: [100; 2] };
const ATOMIC: &str = "funded-genesis-atomic";
const SEQUENTIAL_GENESIS: &str = "funded-genesis-sequential-create";
const SEQUENTIAL_FUND: &str = "funded-genesis-sequential-provide";

pub(crate) fn run(node: &mut Backend, programs: &Programs) -> Result<Value> {
    let keys = &node.key_labels;
    let [mut wallet, mut first_issuer, mut second_issuer] =
        deploy_and_fund(node, &programs.all(), [(keys[0], 6), (keys[1], 2), (keys[2], 2)])?;
    let a = issue_asset(&programs.asset, node, first_issuer.key, wallet.key, first_issuer.funding()?, "funded-genesis-asset-a")?;
    let b = issue_asset(&programs.asset, node, second_issuer.key, wallet.key, second_issuer.funding()?, "funded-genesis-asset-b")?;
    let mut assets = [a, b];
    assets.sort_by_key(|(script, _)| script_hash(script));
    let [(a, a_point), (b, b_point)] = assets;
    let key = PoolKey {
        assets: [a, b],
        network: node.network_domain,
        deployment: programs.settlement().committed,
        fee: 30,
        fee_policy: None,
        spacing: 60,
    };
    let owner = node.owner(wallet.key);
    let available = [value(node, &a_point)?, value(node, &b_point)?];
    ensure!(available.iter().all(|amount| amount.is_multiple_of(2)), "equal comparison funding requires even supplies");
    let per_path = available.map(|amount| amount / 2);
    let mut split = Vec::with_capacity(5);
    for _ in 0..2 {
        for (asset, amount) in key.assets.iter().zip(per_path) {
            split.push(token_cell(&programs.asset, node, asset, wallet.key, amount)?);
        }
    }
    split.push(cell(owner.clone(), None, vec![]));
    let split = node.build(&[a_point, b_point, wallet.funding()?], split, 4, vec![])?;
    let (signed, admission) = submit(node, programs, &split)?;
    let funded = node.complete_submitted(&signed, "funded-genesis-equal-wallet-funding", admission)?;
    let (atomic, atomic_refunds) = atomic_open(node, programs, &mut wallet, key.clone(), [funded[0].clone(), funded[1].clone()])?;
    let sequential =
        genesis_from_assets(node, programs, &mut wallet, 0, key.clone(), [funded[2].clone(), funded[3].clone()], SEQUENTIAL_GENESIS)?;
    let plan = prepare_initial_position(script_hash(&sequential.identity), script_hash(&owner), key.spacing, per_path, ORDER)
        .context("sequential initial position exceeds the signed funding limits")?;
    let mut idle = [0, 1, 2].map(|index| packed::OutPoint::new(sequential.state.tx_hash(), index)).to_vec();
    idle.extend(sequential.assets.iter().cloned());
    let layout = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing pool layout")?;
    let provisioned = open_position(node, programs, &sequential, &mut wallet, &idle, &layout, SEQUENTIAL_FUND)?;
    let [a, b] = [&provisioned.funding_cells[0], &provisioned.funding_cells[1]].map(|point| value(node, point));
    ensure!([a?, b?] == plan.change && plan.change == atomic_refunds, "confirmed wallet refunds differ");
    let tip = current_tip(node)?;
    let atomic_ticks = observe_ticks(node, programs, &atomic, tip, TickRead::Cold)?;
    let sequential_ticks = observe_ticks(node, programs, &sequential, tip, TickRead::Cold)?;
    let balances = atomic_ticks.balances;
    ensure!(
        (balances.revision, sequential_ticks.balances.revision) == (0, 1)
            && atomic_ticks.index.initialized().eq(sequential_ticks.index.initialized())
            && sequential_ticks.balances == provisioned.balances
            && PoolBalances { root: plan.execution.balances.root, ..balances } == plan.execution.balances
            && PoolBalances { revision: 0, ..sequential_ticks.balances } == plan.execution.balances,
        "atomic and sequential initialization differ in first-range accounting"
    );
    Ok(json!({"schema":"cellscript-funded-genesis-comparison-v1","atomic":ATOMIC,
        "sequential":[SEQUENTIAL_GENESIS,SEQUENTIAL_FUND],"owner":prefixed(owner.calc_script_hash().as_slice()),
        "pool_types":[prefixed(&script_hash(&atomic.identity)),prefixed(&script_hash(&sequential.identity))],
        "position_range":ORDER.boundaries,"liquidity":ORDER.liquidity,"maximum_principal":ORDER.maximum_principal,
        "principal":balances.principal,"asset_refunds":atomic_refunds,"matched_confirmed_tick_leaves":true}))
}

fn atomic_open(
    node: &mut Backend,
    programs: &Programs,
    wallet: &mut Wallet,
    key: PoolKey,
    assets: [packed::OutPoint; 2],
) -> Result<(Pool, [u128; 2])> {
    let origin = wallet.funding()?;
    let first = packed::CellInput::new_builder().previous_output(origin.clone()).build();
    let pool = key.genesis_script(programs.pool.script(&[]).code_hash(), &first, 0);
    let owner = node.owner(wallet.key);
    let available = [value(node, &assets[0])?, value(node, &assets[1])?];
    let plan = prepare_initial_position(script_hash(&pool), script_hash(&owner), key.spacing, available, ORDER)
        .context("atomic initial position exceeds the signed funding limits")?;
    let position = plan.execution.position.opening;
    let position_type = position.script(programs.position.script(&[]).code_hash(), &origin);
    let mut outputs = pool_state_cells(programs, &key, &pool, plan.execution.balances)?;
    let position_data = programs.position.data("PositionState", &position.fields())?;
    outputs.push(cell(owner.clone(), Some(position_type.clone()), position_data.clone()));
    for (asset, amount) in key.assets.iter().zip(plan.change) {
        outputs.push(token_cell(&programs.asset, node, asset, wallet.key, amount)?);
    }
    outputs.push(cell(owner.clone(), None, vec![]));
    let coords = [Arg::U64(0), Arg::U64(0)];
    let [a, b] = assets;
    let candidate = node.build(
        &[origin, a, b],
        outputs,
        6,
        vec![
            programs.pool.witness(&coords)?,
            packed::WitnessArgs::default(),
            packed::WitnessArgs::default(),
            programs.position.witness(&coords)?,
        ],
    )?;
    let candidate = wallet_recipe::funded_genesis(node, programs, candidate)?;
    let budget = CommitBudget { cycles: 5_000_000, transaction_bytes: 4096, witness_bytes: 512 };
    let points = range_recipe::submit(node, programs, candidate.recipe, &candidate.reference, ATOMIC, budget)?;
    let (output, data) = node.refresh(&points[3])?;
    ensure!(
        output.lock() == owner && output.type_().to_opt() == Some(position_type) && data.as_ref() == position_data.as_slice(),
        "confirmed initial Position differs from the signed plan"
    );
    let refunds = [value(node, &points[4])?, value(node, &points[5])?];
    ensure!(refunds == plan.change, "confirmed atomic refunds differ from the signed plan");
    Ok((
        Pool {
            key,
            identity: pool,
            state: points[0].clone(),
            creation_block: current_tip(node)?,
            assets: [points[4].clone(), points[5].clone()],
        },
        refunds,
    ))
}
