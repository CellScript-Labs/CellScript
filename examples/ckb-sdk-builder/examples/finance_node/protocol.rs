use super::{
    backend::{cell, copy_package, Backend, Cell, Program, CELL_CAPACITY, FEE},
    quote,
};
use anyhow::{Context, Result};
use cellscript::{package::frozen_interface::EntrySelection, EntryWitnessArg as Arg};
use ckb_types::{
    bytes::Bytes,
    core::{tx_pool::TRANSACTION_SIZE_LIMIT, TransactionView},
    packed,
    prelude::*,
};
use std::{fs, path::Path};

pub struct Programs {
    pub asset: Program,
    pub reserve: Program,
    pub lp: Program,
    pub minimum: Program,
    pub pool: Program,
    pub escrow: Program,
    pub order: Option<Program>,
    pub route: Program,
    pub(super) route_hook: Option<super::route_guard::Hook>,
    pub settlement: Option<Program>,
    pub allocation: Option<Program>,
}
enum PoolProfile {
    Standard,
    Lifecycle,
    Retirement { authority: [u8; 32], atomic: bool },
    HookedRoute(super::route_hook::Delivery),
}

impl Programs {
    pub fn compile(root: &Path, run: &Path, cellc: &Path, backend: &Backend, include_orders: bool) -> Result<Self> {
        Self::compile_profile(root, run, cellc, backend, include_orders, PoolProfile::Standard)
    }

    pub(super) fn compile_lifecycle(root: &Path, cellc: &Path, backend: &Backend) -> Result<Self> {
        Self::compile_profile(root, &backend.run_dir, cellc, backend, false, PoolProfile::Lifecycle)
    }

    pub(super) fn compile_retirable_native(root: &Path, cellc: &Path, backend: &Backend, owner: u8, atomic: bool) -> Result<Self> {
        let authority = backend.owner(owner).calc_script_hash().unpack();
        Self::compile_profile(root, &backend.run_dir, cellc, backend, false, PoolProfile::Retirement { authority, atomic })
    }

    pub(super) fn compile_hooked_route(
        root: &Path,
        cellc: &Path,
        backend: &Backend,
        delivery: super::route_hook::Delivery,
    ) -> Result<Self> {
        Self::compile_profile(root, &backend.run_dir, cellc, backend, false, PoolProfile::HookedRoute(delivery))
    }

    fn compile_profile(
        root: &Path,
        run: &Path,
        cellc: &Path,
        backend: &Backend,
        include_orders: bool,
        profile: PoolProfile,
    ) -> Result<Self> {
        let packages = run.join("packages");
        copy_package(&root.join("examples/finance"), &packages.join("finance"))?;
        copy_package(&root.join("examples/finance_math"), &packages.join("finance_math"))?;
        let artifacts = run.join("artifacts");
        let compile = |name: &str, action| {
            Program::compile(&packages.join("finance").join(name), name, action, cellc, backend, &artifacts)
                .with_context(|| format!("compile the {name} package for the private node"))
        };
        if let PoolProfile::Retirement { authority, .. } = profile {
            let literal = authority.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
            fs::write(
                packages.join("finance/retirement-authority/src/lib.cell"),
                format!("module finance_retirement_authority;\npublic fn retirement_owner() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"),
            )?;
        }
        let asset = compile("asset", true)?;
        let atomic = matches!(profile, PoolProfile::Retirement { atomic: true, .. });
        let [reserve, lp, minimum] = if atomic {
            let policy = packages.join("finance/atomic-retirement-policy");
            [
                Program::compile_entry(
                    &policy,
                    "atomic-reserve",
                    EntrySelection::Lock("verify_reserve".into()),
                    cellc,
                    backend,
                    &artifacts,
                )?,
                Program::compile_entry(&policy, "atomic-lp", EntrySelection::Action("verify_lp".into()), cellc, backend, &artifacts)?,
                Program::compile_entry(
                    &policy,
                    "atomic-minimum",
                    EntrySelection::Lock("verify_minimum".into()),
                    cellc,
                    backend,
                    &artifacts,
                )?,
            ]
        } else {
            [
                compile("reserve", false)?,
                compile("lp", true)?,
                compile(if matches!(profile, PoolProfile::Retirement { .. }) { "retirable-minimum" } else { "minimum" }, false)?,
            ]
        };
        let escrow = compile("escrow", false)?;
        let mut configuration = vec![
            ("asset_code_hash", ckb_hash::blake2b_256(asset.code())),
            ("reserve_code_hash", ckb_hash::blake2b_256(reserve.code())),
            ("lp_code_hash", ckb_hash::blake2b_256(lp.code())),
            ("minimum_code_hash", ckb_hash::blake2b_256(minimum.code())),
            ("escrow_code_hash", ckb_hash::blake2b_256(escrow.code())),
            ("allocation_code_hash", [0; 32]),
            ("network_domain", backend.network_domain),
        ];
        let write_configuration = |values: &[(&str, [u8; 32])]| -> Result<()> {
            let mut source = String::from("module finance_deployment;\n");
            for (name, hash) in values {
                let literal = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
                source.push_str(&format!("public fn {name}() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"));
            }
            fs::write(packages.join("finance/deployment/src/lib.cell"), source)?;
            Ok(())
        };
        write_configuration(&configuration)?;
        let allocation = if include_orders {
            let preliminary = compile("allocation", false)?;
            configuration
                .iter_mut()
                .find(|(name, _)| *name == "allocation_code_hash")
                .context("allocation configuration missing")?
                .1 = ckb_hash::blake2b_256(preliminary.code());
            write_configuration(&configuration)?;
            let actual = compile("allocation", false)?;
            if preliminary.code() != actual.code() {
                anyhow::bail!("allocation self-hash changes its ELF; no cyclic deployment admitted");
            }
            Some(actual)
        } else {
            None
        };
        let pool = match profile {
            PoolProfile::Lifecycle => Program::compile_entry(
                &packages.join("finance/pool"),
                "pool",
                EntrySelection::Lock("verify_lifecycle".into()),
                cellc,
                backend,
                &artifacts,
            )?,
            PoolProfile::Retirement { atomic: false, .. } => compile("native-pool-retirement", false)?,
            PoolProfile::Retirement { atomic: true, .. } => compile("native-pool-atomic-retirement", false)?,
            PoolProfile::Standard | PoolProfile::HookedRoute(_) => compile("pool", false)?,
        };
        let order = include_orders.then(|| compile("order", false)).transpose()?;
        let (route, route_hook) = if let PoolProfile::HookedRoute(delivery) = profile {
            let (controller, hook) =
                super::route_guard::Hook::compile(&packages.join("finance"), cellc, backend, &artifacts, delivery)?;
            (controller, Some(hook))
        } else {
            (compile("route", false)?, None)
        };
        let settlement = include_orders.then(|| compile("settlement", false)).transpose()?;
        Ok(Self { asset, reserve, lp, minimum, pool, escrow, order, route, route_hook, settlement, allocation })
    }
    pub fn all(&self) -> Vec<&Program> {
        let mut programs = vec![&self.asset, &self.reserve, &self.lp, &self.minimum, &self.pool, &self.escrow, &self.route];
        programs.extend(self.order.as_ref());
        programs.extend(self.settlement.as_ref());
        programs.extend(self.allocation.as_ref());
        programs.extend(self.route_hook.as_ref().map(|hook| &hook.callback));
        programs
    }
}

pub struct Wallet {
    pub key: u8,
    pub funding: Vec<packed::OutPoint>,
    pub a: packed::OutPoint,
    pub b: packed::OutPoint,
    pub lp: Option<packed::OutPoint>,
}
pub struct Pool {
    pub points: Vec<packed::OutPoint>,
    pub identity: packed::Script,
    pub controller: packed::Script,
    pub assets: [packed::Script; 2],
    pub lp: packed::Script,
    pub minimum: packed::Script,
    pub state: quote::PoolState,
    pub nonce: u64,
    pub revision: u64,
}
impl Wallet {
    pub fn funding(&mut self) -> Result<packed::OutPoint> {
        self.funding.pop().context("no remaining real funding Cell")
    }
}

pub fn bootstrap(programs: &Programs, backend: &mut Backend) -> Result<(Wallet, Wallet)> {
    let initial_programs =
        programs.all().into_iter().filter(|p| !matches!(p.name.as_str(), "settlement" | "allocation")).collect::<Vec<_>>();
    let funding_plan = [(backend.key_labels[0], 80), (backend.key_labels[1], 30)];
    let [primary, secondary] = deploy_and_fund(backend, &initial_programs, funding_plan)?;
    Ok((primary, secondary))
}

pub fn deploy_and_fund<const N: usize>(
    backend: &mut Backend,
    programs: &[&Program],
    funding_plan: [(u8, usize); N],
) -> Result<[Wallet; N]> {
    deploy_group(backend, programs, funding_plan, "disposable-miner-bootstrap-code-deployment-and-untyped-signed-wallet-funding")
}

pub fn deploy_code(backend: &mut Backend, programs: &[&Program], name: &str) -> Result<()> {
    deploy_group(backend, programs, [], name).map(|_| ())
}

fn deploy_group<const N: usize>(
    backend: &mut Backend,
    programs: &[&Program],
    funding_plan: [(u8, usize); N],
    name: &str,
) -> Result<[Wallet; N]> {
    let programs = programs.iter().map(|program| (program.name.as_str(), program.code())).collect::<Vec<_>>();
    deploy_code_and_fund(backend, &programs, funding_plan, name)
}

pub(super) fn deploy_code_and_fund<const N: usize>(
    backend: &mut Backend,
    programs: &[(&str, &[u8])],
    funding_plan: [(u8, usize); N],
    name: &str,
) -> Result<[Wallet; N]> {
    let primary = backend.key_labels[0];
    let mut outputs = Vec::new();
    for (_, code) in programs {
        let mut output = cell(backend.owner(primary), None, code.to_vec());
        let capacity = output.0.occupied_capacity(ckb_types::core::Capacity::bytes(output.1.len())?)?.as_u64() + CELL_CAPACITY;
        output.0 = output.0.as_builder().capacity(capacity).build();
        outputs.push(output);
    }
    let funding_ranges = funding_plan.map(|(key, count)| {
        let first = outputs.len();
        for _ in 0..count {
            let mut output = cell(backend.owner(key), None, vec![]);
            output.0 = output.0.as_builder().capacity(10 * CELL_CAPACITY).build();
            outputs.push(output);
        }
        (key, first..outputs.len())
    });
    let change = cell(backend.owner(primary), None, vec![]);
    let mut points = Vec::with_capacity(outputs.len());
    let mut inputs = Vec::new();
    let mut part = 1;
    loop {
        let remaining = &outputs[points.len()..];
        let fixed = remaining.iter().try_fold(FEE + CELL_CAPACITY, |total, cell| {
            total.checked_add(u64::from(cell.0.capacity())).context("bootstrap capacity overflow")
        })?;
        let funded = inputs.iter().try_fold(0u64, |total, point| {
            let cell = backend.live.get(point).context("missing bootstrap change Cell")?;
            total.checked_add(u64::from(cell.0.capacity())).context("bootstrap input capacity overflow")
        })?;
        let funds = backend.node.collect_spendable(fixed.saturating_sub(funded))?;
        for value in funds["cells"].as_array().context("mined bootstrap cells missing")? {
            let point = super::backend::point(value)?;
            backend.refresh(&point)?;
            inputs.push(point);
        }

        let (count, tx) = size_bounded_deployment(backend, &inputs, remaining, &change)?;
        let label = if part == 1 { name.to_owned() } else { format!("{name}-part-{part}") };
        let committed = backend.commit(&tx, &label)?;
        points.extend_from_slice(&committed[..count]);
        if points.len() == outputs.len() {
            break;
        }
        inputs = vec![committed[count].clone()];
        part += 1;
    }
    for (index, (name, _)) in programs.iter().enumerate() {
        backend.code_points.insert((*name).to_owned(), points[index].clone());
        backend.deps.push(packed::CellDep::new_builder().out_point(points[index].clone()).build());
    }
    Ok(funding_ranges.map(|(key, range)| Wallet {
        key,
        funding: points[range].to_vec(),
        a: packed::OutPoint::default(),
        b: packed::OutPoint::default(),
        lp: None,
    }))
}

fn size_bounded_deployment(
    backend: &Backend,
    inputs: &[packed::OutPoint],
    outputs: &[Cell],
    change: &Cell,
) -> Result<(usize, TransactionView)> {
    let build = |count: usize| -> Result<TransactionView> {
        let mut batch = outputs[..count].to_vec();
        batch.push(change.clone());
        backend.sign(&backend.build(inputs, batch, count, vec![])?)
    };
    let fits = |tx: &TransactionView| tx.data().serialized_size_in_block() as u64 <= TRANSACTION_SIZE_LIMIT;
    let complete = build(outputs.len())?;
    if fits(&complete) {
        return Ok((outputs.len(), complete));
    }

    // Input Locks and signature widths are fixed across these candidates.
    // Appending an output can only increase the signed transaction size.
    let mut lower = 0;
    let mut upper = outputs.len();
    let mut longest = None;
    while upper - lower > 1 {
        let count = lower.midpoint(upper);
        let candidate = build(count)?;
        if fits(&candidate) {
            lower = count;
            longest = Some((count, candidate));
        } else {
            upper = count;
        }
    }
    longest.context("one bootstrap output exceeds the pinned CKB transaction pool size limit")
}

pub fn token(programs: &Programs, backend: &Backend, asset: &packed::Script, key: u8, value: u128) -> Result<Cell> {
    token_cell(&programs.asset, backend, asset, key, value)
}

pub fn token_cell(program: &Program, backend: &Backend, asset: &packed::Script, key: u8, value: u128) -> Result<Cell> {
    Ok(cell(backend.owner(key), Some(asset.clone()), program.data("AssetData", &[("amount", value.to_le_bytes().to_vec())])?))
}

pub fn issue_asset(
    program: &Program,
    backend: &mut Backend,
    issuer: u8,
    recipient: u8,
    funding: packed::OutPoint,
    name: &str,
) -> Result<(packed::Script, packed::OutPoint)> {
    issue_asset_amount(program, backend, issuer, recipient, funding, name, 1_000_000)
}

pub(super) fn issue_asset_amount(
    program: &Program,
    backend: &mut Backend,
    issuer: u8,
    recipient: u8,
    funding: packed::OutPoint,
    name: &str,
    amount: u128,
) -> Result<(packed::Script, packed::OutPoint)> {
    let asset = program.script(backend.owner(issuer).calc_script_hash().as_slice());
    let outputs = vec![token_cell(program, backend, &asset, recipient, amount)?, cell(backend.owner(issuer), None, vec![])];
    let unsigned = backend.build(&[funding], outputs, 1, vec![program.witness(&[])?])?;
    let points = backend.commit(&backend.sign(&unsigned)?, name)?;
    Ok((asset, points[0].clone()))
}

pub fn issue_assets(
    programs: &Programs,
    backend: &mut Backend,
    wallet: &mut Wallet,
    secondary: &mut Wallet,
) -> Result<[packed::Script; 2]> {
    let (a, a_point) = issue_asset(
        &programs.asset,
        backend,
        wallet.key,
        wallet.key,
        wallet.funding()?,
        "genuine-enforcing-asset-0-issuance-with-upstream-issuer-signature",
    )?;
    let (b, b_point) = issue_asset(
        &programs.asset,
        backend,
        secondary.key,
        wallet.key,
        secondary.funding()?,
        "genuine-enforcing-asset-1-issuance-with-upstream-issuer-signature",
    )?;
    wallet.a = a_point;
    wallet.b = b_point;
    Ok([a, b])
}

pub fn pool_data(programs: &Programs, backend: &Backend, pool: &Pool, state: quote::PoolState, revision: u64) -> Result<Vec<u8>> {
    programs.pool.data(
        "PoolState",
        &[
            ("pool", pool.identity.calc_script_hash().as_slice().to_vec()),
            ("asset_a", pool.assets[0].calc_script_hash().as_slice().to_vec()),
            ("asset_b", pool.assets[1].calc_script_hash().as_slice().to_vec()),
            ("lp", pool.lp.calc_script_hash().as_slice().to_vec()),
            ("minimum_lock", pool.minimum.calc_script_hash().as_slice().to_vec()),
            ("network", backend.network_domain.to_vec()),
            ("fee", state.fee_bps.to_le_bytes().to_vec()),
            ("nonce", pool.nonce.to_le_bytes().to_vec()),
            ("reserve_a", state.reserve_a.to_le_bytes().to_vec()),
            ("reserve_b", state.reserve_b.to_le_bytes().to_vec()),
            ("total_lp", state.total_lp.to_le_bytes().to_vec()),
            ("revision", revision.to_le_bytes().to_vec()),
        ],
    )
}
pub fn reserve(programs: &Programs, pool: &Pool, asset: usize, amount: u128) -> Result<Cell> {
    reserve_cell(&programs.reserve, &pool.assets[asset], &pool.identity, &pool.controller, amount)
}

pub fn reserve_cell(
    reserve: &Program,
    asset: &packed::Script,
    pool: &packed::Script,
    controller: &packed::Script,
    amount: u128,
) -> Result<Cell> {
    let bytes = reserve.data(
        "ReserveData",
        &[
            ("amount", amount.to_le_bytes().to_vec()),
            ("pool", pool.calc_script_hash().as_slice().to_vec()),
            ("controller", controller.calc_script_hash().as_slice().to_vec()),
            ("asset", asset.calc_script_hash().as_slice().to_vec()),
        ],
    )?;
    Ok(cell(reserve.script(&ckb_hash::blake2b_256(&bytes[16..])), Some(asset.clone()), bytes))
}
pub fn shares(programs: &Programs, pool: &Pool, holder: packed::Script, amount: u128) -> Result<Cell> {
    let bytes = programs.lp.data(
        "ShareData",
        &[
            ("amount", amount.to_le_bytes().to_vec()),
            ("pool", pool.identity.calc_script_hash().as_slice().to_vec()),
            ("pool_code", pool.controller.code_hash().as_slice().to_vec()),
        ],
    )?;
    Ok(cell(holder, Some(pool.lp.clone()), bytes))
}
pub fn witness(
    programs: &Programs,
    backend: &Backend,
    mode: u64,
    ib: u64,
    a: u128,
    b: u128,
    shares: u128,
    min_a: u128,
    min_b: u128,
    key: u8,
) -> Result<packed::WitnessArgs> {
    programs.pool.witness(&witness_args(backend, mode, ib, a, b, shares, min_a, min_b, key))
}

pub(super) fn witness_args(
    backend: &Backend,
    mode: u64,
    ib: u64,
    a: u128,
    b: u128,
    shares: u128,
    min_a: u128,
    min_b: u128,
    key: u8,
) -> [Arg; 9] {
    [
        Arg::U64(mode),
        Arg::U64(ib),
        Arg::U64(0),
        Arg::U128(a),
        Arg::U128(b),
        Arg::U128(shares),
        Arg::U128(min_a),
        Arg::U128(min_b),
        Arg::Hash(backend.owner(key).calc_script_hash().unpack()),
    ]
}
fn decode_amount(data: &[u8]) -> Result<u128> {
    let bytes = data.first_chunk::<16>().context("asset data is shorter than a u128 amount")?;
    Ok(u128::from_le_bytes(*bytes))
}

pub fn value(backend: &Backend, point: &packed::OutPoint) -> Result<u128> {
    let (_, data) = backend.live.get(point).context("asset Cell is missing from the live set")?;
    decode_amount(data)
}

pub fn sum_amounts<'a>(mut cells: impl Iterator<Item = &'a Cell>) -> Result<u128> {
    cells.try_fold(0u128, |total, (_, data)| total.checked_add(decode_amount(data)?).context("total asset amount overflow"))
}

pub(super) fn type_id_for_output(funding: &packed::OutPoint, index: u64) -> packed::Script {
    let first = packed::CellInput::new_builder().previous_output(funding.clone()).build();
    packed::Script::new_builder()
        .code_hash(cellscript::ckb_abi::type_id::CODE_HASH)
        .hash_type(1u8)
        .args(Bytes::copy_from_slice(&cellscript_ckb_adapter::type_id_args_from_first_input(&first, index)).pack())
        .build()
}

pub fn initialise(
    programs: &Programs,
    backend: &mut Backend,
    wallet: &mut Wallet,
    assets: [packed::Script; 2],
    fee: u64,
    nonce: u64,
    a: u128,
    b: u128,
) -> Result<(Pool, ckb_types::core::TransactionView)> {
    initialise_with_controller(programs, &programs.pool, backend, wallet, assets, fee, nonce, a, b)
}

pub(super) fn initialise_with_controller(
    programs: &Programs,
    controller: &Program,
    backend: &mut Backend,
    wallet: &mut Wallet,
    assets: [packed::Script; 2],
    fee: u64,
    nonce: u64,
    a: u128,
    b: u128,
) -> Result<(Pool, ckb_types::core::TransactionView)> {
    let funding = wallet.funding()?;
    let identity = type_id_for_output(&funding, 0);
    let configuration =
        [identity.calc_script_hash().as_slice(), packed::CellOutput::calc_data_hash(controller.code()).as_slice()].concat();
    let quotation = backend.measure_quote("pool-initialise", || quote::initialise(a, b, fee, 1))?;
    let mut pool = Pool {
        points: vec![],
        identity,
        controller: controller.script(&[]),
        assets,
        lp: programs.lp.script(&ckb_hash::blake2b_256(&configuration)),
        minimum: programs.minimum.script(&[]),
        state: quotation.next,
        nonce,
        revision: 0,
    };
    let state = pool_data(programs, backend, &pool, pool.state, 0)?;
    pool.controller = controller.script(&ckb_hash::blake2b_256(&state[..208]));
    let bootfund = wallet.funding()?;
    let unsigned = backend.build(
        &[bootfund],
        vec![cell(pool.controller.clone(), None, state.clone()), cell(backend.owner(wallet.key), None, vec![])],
        1,
        vec![],
    )?;
    let signed = backend.sign(&unsigned)?;
    let bootstrap = backend.commit(&signed, "real-pool-bootstrap-without-type-id-claim")?[0].clone();
    let outputs = vec![
        cell(pool.controller.clone(), Some(pool.identity.clone()), state),
        reserve(programs, &pool, 0, a)?,
        reserve(programs, &pool, 1, b)?,
        token(
            programs,
            backend,
            &pool.assets[0],
            wallet.key,
            value(backend, &wallet.a)?.checked_sub(a).context("provider lacks requested asset A in selected Cell")?,
        )?,
        token(
            programs,
            backend,
            &pool.assets[1],
            wallet.key,
            value(backend, &wallet.b)?.checked_sub(b).context("provider lacks requested asset B in selected Cell")?,
        )?,
        shares(programs, &pool, backend.owner(wallet.key), quotation.minted)?,
        shares(programs, &pool, pool.minimum.clone(), quote::LOCKED_MINIMUM)?,
        cell(backend.owner(wallet.key), None, vec![]),
    ];
    let unsigned = backend.build(
        &[funding, bootstrap, wallet.a.clone(), wallet.b.clone()],
        outputs,
        7,
        vec![
            packed::WitnessArgs::default(),
            controller.witness(&witness_args(backend, 0, 1, a, b, quotation.minted, 0, 0, wallet.key))?,
            programs.asset.witness(&[])?,
            programs.asset.witness(&[])?,
            packed::WitnessArgs::default(),
            programs.lp.witness(&[])?,
        ],
    )?;
    Ok((pool, unsigned))
}

pub fn swap(
    programs: &Programs,
    backend: &Backend,
    pool: &Pool,
    wallet: &Wallet,
    funding: packed::OutPoint,
    input: u128,
    direction: quote::Direction,
) -> Result<(ckb_types::core::TransactionView, quote::PoolState, u128)> {
    let (transaction, quoted) =
        swap_trade(programs, backend, pool, wallet, funding, direction, SwapAmount::ExactInput { gross: input, minimum_output: 1 })?;
    Ok((transaction, quoted.next, quoted.amount_out))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SwapAmount {
    ExactInput { gross: u128, minimum_output: u128 },
    ExactOutput { output: u128, maximum_input: u128 },
}

pub(super) fn composed_swap_witness(
    programs: &Programs,
    bases: [u64; 2],
    direction: quote::Direction,
    amount: SwapAmount,
) -> Result<packed::WitnessArgs> {
    let (mode, sold, bought, minimum) = match amount {
        SwapAmount::ExactInput { gross, minimum_output } => (5, gross, 0, minimum_output),
        SwapAmount::ExactOutput { output, maximum_input } => (7, maximum_input, output, 0),
    };
    let (mode, a, b, min_a, min_b) =
        if direction == quote::Direction::AForB { (mode, sold, bought, 0, minimum) } else { (mode + 1, bought, sold, minimum, 0) };
    programs.pool.witness(&[
        Arg::U64(mode),
        Arg::U64(bases[0]),
        Arg::U64(bases[1]),
        Arg::U128(a),
        Arg::U128(b),
        Arg::U128(0),
        Arg::U128(min_a),
        Arg::U128(min_b),
        Arg::Hash([0; 32]),
    ])
}

pub(super) fn swap_trade(
    programs: &Programs,
    backend: &Backend,
    pool: &Pool,
    wallet: &Wallet,
    funding: packed::OutPoint,
    direction: quote::Direction,
    amount: SwapAmount,
) -> Result<(ckb_types::core::TransactionView, quote::SwapQuote)> {
    let forward = direction == quote::Direction::AForB;
    let quoted =
        match amount {
            SwapAmount::ExactInput { gross, minimum_output } => backend
                .measure_quote("pool-swap-exact-input", || quote::swap_exact_in(pool.state, direction, gross, minimum_output))?,
            SwapAmount::ExactOutput { output, maximum_input } => backend
                .measure_quote("pool-swap-exact-output", || quote::swap_exact_out(pool.state, direction, output, maximum_input))?,
        };
    let input = quoted.amount_in;
    let held_a = value(backend, &wallet.a)?;
    let held_b = value(backend, &wallet.b)?;
    let (amount_a, amount_b) = if forward {
        (held_a.checked_sub(input), held_b.checked_add(quoted.amount_out))
    } else {
        (held_a.checked_add(quoted.amount_out), held_b.checked_sub(input))
    };
    let mut inputs = pool.points.clone();
    inputs.extend([funding, wallet.a.clone(), wallet.b.clone()]);
    let outputs = vec![
        cell(
            pool.controller.clone(),
            Some(pool.identity.clone()),
            pool_data(programs, backend, pool, quoted.next, pool.revision + 1)?,
        ),
        reserve(programs, pool, 0, quoted.next.reserve_a)?,
        reserve(programs, pool, 1, quoted.next.reserve_b)?,
        token(programs, backend, &pool.assets[0], wallet.key, amount_a.context("swap asset A balance is outside the u128 range")?)?,
        token(programs, backend, &pool.assets[1], wallet.key, amount_b.context("swap asset B balance is outside the u128 range")?)?,
        cell(backend.owner(wallet.key), None, vec![]),
    ];
    let pool_witness = match amount {
        SwapAmount::ExactInput { .. } => witness(
            programs,
            backend,
            if forward { 1 } else { 2 },
            0,
            if forward { input } else { 0 },
            if forward { 0 } else { input },
            0,
            if forward { 0 } else { quoted.amount_out },
            if forward { quoted.amount_out } else { 0 },
            wallet.key,
        )?,
        SwapAmount::ExactOutput { .. } => composed_swap_witness(programs, [0, 0], direction, amount)?,
    };
    let witnesses = vec![pool_witness, programs.asset.witness(&[])?, programs.asset.witness(&[])?];
    Ok((backend.build(&inputs, outputs, 5, witnesses)?, quoted))
}

pub fn withdraw(
    programs: &Programs,
    backend: &Backend,
    pool: &Pool,
    wallet: &Wallet,
    funding: packed::OutPoint,
    burn: u128,
) -> Result<(ckb_types::core::TransactionView, quote::WithdrawQuote)> {
    let quoted = backend.measure_quote("pool-withdraw", || quote::withdraw(pool.state, burn, 1, 1))?;
    let lp = wallet.lp.as_ref().context("holder has no live LP Cell")?;
    let remaining = value(backend, lp)?.checked_sub(burn).context("LP burn exceeds actual holder balance")?;
    let mut inputs = pool.points.clone();
    inputs.extend([funding, lp.clone()]);
    let mut outputs = vec![
        cell(
            pool.controller.clone(),
            Some(pool.identity.clone()),
            pool_data(programs, backend, pool, quoted.next, pool.revision + 1)?,
        ),
        reserve(programs, pool, 0, quoted.next.reserve_a)?,
        reserve(programs, pool, 1, quoted.next.reserve_b)?,
        token(programs, backend, &pool.assets[0], wallet.key, quoted.paid_a)?,
        token(programs, backend, &pool.assets[1], wallet.key, quoted.paid_b)?,
    ];
    if remaining > 0 {
        outputs.push(shares(programs, pool, backend.owner(wallet.key), remaining)?);
    }
    let change = outputs.len();
    outputs.push(cell(backend.owner(wallet.key), None, vec![]));
    let tx = backend.build(
        &inputs,
        outputs,
        change,
        vec![
            witness(programs, backend, 4, 0, 0, 0, burn, quoted.paid_a, quoted.paid_b, wallet.key)?,
            programs.asset.witness(&[])?,
            programs.asset.witness(&[])?,
            packed::WitnessArgs::default(),
            programs.lp.witness(&[])?,
        ],
    )?;
    Ok((tx, quoted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_amounts_report_short_data_and_overflow() -> Result<()> {
        assert!(decode_amount(&[0; 15]).is_err());
        let cells = [u128::MAX, 1].map(|value| (packed::CellOutput::default(), Bytes::copy_from_slice(&value.to_le_bytes())));
        assert_eq!(sum_amounts(cells[..1].iter())?, u128::MAX);
        assert!(sum_amounts(cells.iter()).is_err());
        Ok(())
    }
}

pub fn deposit(
    programs: &Programs,
    backend: &Backend,
    pool: &Pool,
    wallet: &Wallet,
    funding: packed::OutPoint,
    max_a: u128,
    max_b: u128,
) -> Result<(ckb_types::core::TransactionView, quote::DepositQuote)> {
    let quoted = backend.measure_quote("pool-proportional-deposit", || quote::deposit(pool.state, max_a, max_b, 1))?;
    let inputs = [pool.points.clone(), vec![funding, wallet.a.clone(), wallet.b.clone()]].concat();
    let outputs = vec![
        cell(
            pool.controller.clone(),
            Some(pool.identity.clone()),
            pool_data(programs, backend, pool, quoted.next, pool.revision + 1)?,
        ),
        reserve(programs, pool, 0, quoted.next.reserve_a)?,
        reserve(programs, pool, 1, quoted.next.reserve_b)?,
        token(
            programs,
            backend,
            &pool.assets[0],
            wallet.key,
            value(backend, &wallet.a)?.checked_sub(quoted.used_a).context("deposit A balance")?,
        )?,
        token(
            programs,
            backend,
            &pool.assets[1],
            wallet.key,
            value(backend, &wallet.b)?.checked_sub(quoted.used_b).context("deposit B balance")?,
        )?,
        shares(programs, pool, backend.owner(wallet.key), quoted.minted)?,
        cell(backend.owner(wallet.key), None, vec![]),
    ];
    let tx = backend.build(
        &inputs,
        outputs,
        6,
        vec![
            witness(programs, backend, 3, 0, max_a, max_b, quoted.minted, 0, 0, wallet.key)?,
            programs.asset.witness(&[])?,
            programs.asset.witness(&[])?,
            packed::WitnessArgs::default(),
            packed::WitnessArgs::default(),
            programs.lp.witness(&[])?,
        ],
    )?;
    Ok((tx, quoted))
}
