//! Alternate-curve settlement through the same controller, custody and quote
//! artifacts used by the signed VM comparison.

use super::{
    backend::{cell, copy_package, prefixed, Backend, Cell, Program},
    bundle::submit_checked_with_budget,
    concentrated_swaps::{Amount, Direction},
    inventory_curve::{Curve, CurveQuote, CurveSnapshot, FeeTerms},
    inventory_deployment::{write_controller, DeploymentCode, QuoteDelivery},
    protocol::{deploy_and_fund, issue_asset, token_cell, value},
    swap_fees::{ExtensionAdjustment, FeeMode, Schedule},
    CommitBudget,
};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::{package::frozen_interface::EntrySelection, runtime_errors::CellScriptRuntimeError, EntryWitnessArg as Arg};
use ckb_hash::blake2b_256 as hash;
use ckb_types::{
    bytes::Bytes,
    core::{Capacity, TransactionView},
    packed,
    prelude::*,
};
use serde_json::json;
use std::{collections::BTreeMap, path::Path};

pub(super) const RATE: u16 = 300;
const SHARE: u16 = 2_500;
const TRADER: u8 = 0x61;
const ISSUER: u8 = 0x62;
const AUTHORITY: u8 = 0x65;
const BUDGET: CommitBudget = CommitBudget { cycles: 5_000_000, transaction_bytes: 8192, witness_bytes: 1024 };
const ASSET_SLOTS: [usize; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
const ASSERTION: i64 = CellScriptRuntimeError::AssertionFailed.code() as i64;
const CHILD_DEPENDENCY: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Direct,
    Child,
    Receipt,
}

impl Route {
    fn name(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Child => "child",
            Self::Receipt => "receipt",
        }
    }
}

struct Programs {
    controller: Program,
    callback: Option<Program>,
}

impl Programs {
    fn compile(node: &Backend, root: &Path, cellc: &Path, custody: &Program, asset: &Program, route: Route) -> Result<Self> {
        let artifacts = node.run_dir.join("artifacts");
        let compile = |package: &Path, name: &str, entry| {
            Program::compile_entry(package, name, EntrySelection::Action(entry), cellc, &node.chain, &node.genesis, &artifacts)
        };
        let callback = match route {
            Route::Direct => None,
            Route::Child => Some(compile(&root.join("inventory-hook"), "inventory-child-result", "child".into())?),
            Route::Receipt => Some(compile(&root.join("inventory-hook"), "inventory-receipt-type", "receipt".into())?),
        };
        let delivery = match route {
            Route::Direct => QuoteDelivery::Direct,
            Route::Child => QuoteDelivery::Child {
                code: hash(callback.as_ref().context("child code")?.code()),
                // Two genesis signature dependencies followed by controller, asset and custody.
                dependency_index: CHILD_DEPENDENCY as u64,
            },
            Route::Receipt => QuoteDelivery::Receipt { code: hash(callback.as_ref().context("receipt code")?.code()) },
        };
        let package = root.join(format!("inventory-parent-{}", route.name()));
        let deployment =
            DeploymentCode { custody: hash(custody.code()), asset: hash(asset.code()), signer: node.secp_code.as_slice().try_into()? };
        write_controller(&package, deployment, delivery).map_err(anyhow::Error::from_boxed)?;
        let name = format!("inventory-controller-{}", route.name());
        Ok(Self { controller: compile(&package, &name, "verify".into())?, callback })
    }

    fn installed<'a>(&'a self, asset: &'a Program, custody: &'a Program) -> Vec<&'a Program> {
        let mut installed = vec![&self.controller, asset, custody];
        installed.extend(&self.callback);
        installed
    }
}

fn book(program: &Program, snapshot: CurveSnapshot, revision: u64) -> Result<Vec<u8>> {
    program.data(
        "InventoryBook",
        &[
            ("inventory", 100u64.to_le_bytes().to_vec()),
            ("first_price", 2u64.to_le_bytes().to_vec()),
            ("increment", 1u64.to_le_bytes().to_vec()),
            ("units_sold", snapshot.units_sold.to_le_bytes().to_vec()),
            ("reserve_a", u64::try_from(snapshot.reserve_a)?.to_le_bytes().to_vec()),
            ("inventory_b", snapshot.inventory_b.to_le_bytes().to_vec()),
            ("rate_bps", u64::from(RATE).to_le_bytes().to_vec()),
            ("protocol_share_bps", u64::from(SHARE).to_le_bytes().to_vec()),
            ("revision", revision.to_le_bytes().to_vec()),
        ],
    )
}

fn quote_fields(quote: CurveQuote) -> Result<[u64; 10]> {
    let rebate = match quote.fees.extension {
        ExtensionAdjustment::Rebate(amount) => amount,
        _ => 0,
    };
    [
        quote.next.units_sold.into(),
        quote.next.reserve_a,
        quote.next.inventory_b.into(),
        quote.fees.net_input,
        quote.output,
        quote.fees.gross_debit,
        rebate,
        quote.fees.lp,
        quote.fees.protocol,
        quote.fees.unused_input,
    ]
    .map(u64::try_from)
    .into_iter()
    .collect::<std::result::Result<Vec<_>, _>>()?
    .try_into()
    .map_err(|_| anyhow!("quote field count"))
}

#[derive(Clone, Copy)]
struct Trade {
    mode: u64,
    specified: u64,
    limit: u64,
    extension: ExtensionAdjustment,
}

impl Trade {
    fn sold(self) -> usize {
        usize::from(matches!(self.mode, 2 | 11))
    }

    fn quote(self, curve: Curve, state: CurveSnapshot) -> Result<CurveQuote> {
        let amount = if matches!(self.mode, 1 | 2) {
            Amount::ExactInput { gross: self.specified, minimum_output: self.limit }
        } else {
            Amount::ExactOutput { output: self.specified, maximum_input: self.limit }
        };
        let direction = if self.sold() == 0 { Direction::AToB } else { Direction::BToA };
        let terms = FeeTerms {
            schedule: Schedule { mode: FeeMode::Fixed { bps: RATE }, protocol_share_bps: SHARE },
            proposed_bps: None,
            extension: self.extension,
        };
        curve.quote(state, direction, amount, terms).map_err(|error| anyhow!("inventory quote: {error:?}"))
    }

    fn witness(self, controller: &Program, expected: [u8; 32]) -> Result<packed::WitnessArgs> {
        let (charge, rebate) = match self.extension {
            ExtensionAdjustment::None => (0, 0),
            ExtensionAdjustment::Charge(value) => (u64::try_from(value)?, 0),
            ExtensionAdjustment::Rebate(value) => (0, u64::try_from(value)?),
        };
        controller.witness(&[
            Arg::U64(self.mode),
            Arg::U64(self.specified),
            Arg::U64(self.limit),
            Arg::U64(charge),
            Arg::U64(rebate),
            Arg::Hash(expected),
        ])
    }
}

struct Pool {
    identity: packed::Script,
    points: Vec<packed::OutPoint>,
    curve: Curve,
    state: CurveSnapshot,
    revision: u64,
}

fn genesis(node: &mut Backend, programs: &Programs, asset: &Program, custody: &Program) -> Result<Pool> {
    let installed = programs.installed(asset, custody);
    let base_dependencies = node.deps.clone();
    let [mut trader, mut issuer] = deploy_and_fund(node, &installed, [(TRADER, 4), (ISSUER, 1)])?;
    let code_dependencies = node.deps[base_dependencies.len()..].to_vec();
    node.deps = base_dependencies[..2].iter().cloned().chain(code_dependencies).collect();
    if let Some(callback) = &programs.callback {
        let deployed = node.code_points.get(&callback.name).context("callback deployment is missing")?;
        ensure!(
            node.deps.get(CHILD_DEPENDENCY).is_some_and(|dependency| dependency.out_point() == *deployed),
            "callback is outside the selected bundle dependency slot"
        );
    }
    let (a, a_point) = issue_asset(asset, node, TRADER, TRADER, trader.funding()?, "inventory-issue-asset-a")?;
    let (b, b_point) = issue_asset(asset, node, ISSUER, TRADER, issuer.funding()?, "inventory-issue-asset-b")?;
    let funding = trader.funding()?;
    let custody_capacity = trader.funding()?;
    let sponsor = trader.funding()?;
    let input = packed::CellInput::new_builder().previous_output(funding.clone()).build();
    let identity = programs.controller.script(&hash([input.as_slice(), &0u64.to_le_bytes()].concat()));
    let lock = custody.script(identity.calc_script_hash().as_slice());
    let curve = Curve::new(100, 2, 1).map_err(|error| anyhow!("inventory curve: {error:?}"))?;
    let state = curve.snapshot(10).map_err(|error| anyhow!("initial inventory: {error:?}"))?;
    let config = programs.controller.data(
        "InventoryConfig",
        &[
            ("asset_a", a.calc_script_hash().as_slice().to_vec()),
            ("asset_b", b.calc_script_hash().as_slice().to_vec()),
            ("authority", node.owner(AUTHORITY).calc_script_hash().as_slice().to_vec()),
            ("permissions", 3u64.to_le_bytes().to_vec()),
            ("maximum_charge", 8u64.to_le_bytes().to_vec()),
            ("maximum_rebate", 4u64.to_le_bytes().to_vec()),
        ],
    )?;
    let vault = |kind: &packed::Script, amount: u128| -> Result<Cell> {
        Ok(cell(lock.clone(), Some(kind.clone()), asset.data("AssetData", &[("amount", amount.to_le_bytes().to_vec())])?))
    };
    let a_wallet = value(node, &a_point)?.checked_sub(state.reserve_a + 2).context("initial A balance")?;
    let b_wallet = value(node, &b_point)?.checked_sub(u128::from(state.inventory_b) + 2).context("initial B balance")?;
    let outputs = vec![
        cell(lock.clone(), Some(identity.clone()), book(&programs.controller, state, 0)?),
        vault(&a, state.reserve_a)?,
        vault(&b, state.inventory_b.into())?,
        token_cell(asset, node, &a, TRADER, a_wallet)?,
        token_cell(asset, node, &b, TRADER, b_wallet)?,
        vault(&a, 0)?,
        vault(&b, 0)?,
        vault(&a, 0)?,
        vault(&b, 0)?,
        vault(&a, 2)?,
        vault(&b, 2)?,
        cell(lock, None, config),
        cell(node.owner(AUTHORITY), None, vec![]),
    ];
    let witness =
        Trade { mode: 0, specified: 0, limit: 0, extension: ExtensionAdjustment::None }.witness(&programs.controller, [0; 32])?;
    let tx = node.build(&[funding, a_point, b_point, custody_capacity], outputs, 12, vec![witness])?;
    let mut points = submit_checked_with_budget(node, &installed, &tx, "inventory-funded-genesis", &BUDGET)?;
    points.push(sponsor);
    Ok(Pool { identity, points, curve, state, revision: 0 })
}

struct Candidate {
    transaction: TransactionView,
    balances: [u128; 10],
}

fn candidate(node: &Backend, programs: &Programs, asset: &Program, pool: &Pool, trade: Trade, quote: CurveQuote) -> Result<Candidate> {
    let fields = quote_fields(quote)?;
    let quote_payload = std::iter::once(1).chain(fields.into_iter().flat_map(u64::to_le_bytes)).collect::<Vec<_>>();
    let entry = trade.witness(&programs.controller, hash(&quote_payload))?;
    let mut witnesses = vec![packed::WitnessArgs::default(); 14];
    for index in [0, 3, 12] {
        witnesses[index] = entry.clone();
    }
    let mut outputs =
        pool.points.iter().map(|point| node.live.get(point).cloned().context("missing predecessor")).collect::<Result<Vec<_>>>()?;
    let prior_book = outputs[0].1.clone();
    let next_book = book(&programs.controller, quote.next, pool.revision + 1)?;
    outputs[0].1 = Bytes::copy_from_slice(&next_book);
    let sold = trade.sold();
    let bought = 1 - sold;
    let mut balances = [0; 10];
    for (balance, index) in balances.iter_mut().zip(ASSET_SLOTS) {
        *balance = value(node, &pool.points[index])?;
    }
    balances[0] = quote.next.reserve_a;
    balances[1] = quote.next.inventory_b.into();
    let debit = quote.fees.gross_debit;
    let (charge, rebate) = match trade.extension {
        ExtensionAdjustment::None => (0, 0),
        ExtensionAdjustment::Charge(amount) => (amount, 0),
        ExtensionAdjustment::Rebate(amount) => (0, amount),
    };
    balances[2 + sold] = balances[2 + sold].checked_sub(debit).context("unfunded actual upfront debit")? + rebate;
    balances[2 + bought] += quote.output;
    balances[4 + sold] += quote.fees.lp;
    balances[6 + sold] += quote.fees.protocol;
    balances[8 + sold] = (balances[8 + sold] + charge).checked_sub(rebate).context("unfunded extension rebate")?;
    for (index, amount) in ASSET_SLOTS.into_iter().zip(balances) {
        outputs[index].1 = Bytes::from(asset.data("AssetData", &[("amount", amount.to_le_bytes().to_vec())])?);
    }
    if let Some(receipt) = programs.callback.as_ref().filter(|callback| callback.entry == "receipt") {
        let input_type = entry.input_type().to_opt().context("missing signed inventory entry")?.raw_data();
        let predecessor = &pool.points[0];
        let pool_hash = pool.identity.calc_script_hash();
        let operation = hash(
            [
                &[1],
                pool_hash.as_slice(),
                predecessor.tx_hash().as_slice(),
                predecessor.index().as_slice(),
                &hash(&prior_book),
                &hash(&next_book),
                &hash(&input_type),
            ]
            .concat(),
        );
        let data = receipt.data("InventoryQuoteReceipt", &[("operation", operation.to_vec()), ("quote", quote_payload)])?;
        let (output, bytes) = cell(node.owner(TRADER), Some(receipt.script(pool_hash.as_slice())), data);
        let occupied = output.occupied_capacity(Capacity::bytes(bytes.len())?)?;
        outputs.push((output.as_builder().capacity(occupied.as_u64()).build(), bytes));
    }
    let transaction = node.build(&pool.points, outputs, 13, witnesses)?;
    Ok(Candidate { transaction, balances })
}

fn redirect(tx: &TransactionView, from: usize, to: usize, asset: &Program) -> Result<TransactionView> {
    let mut data = tx.outputs_data().into_iter().map(|entry| entry.raw_data()).collect::<Vec<_>>();
    let (old, new) = (u128::from_le_bytes(data[from].as_ref().try_into()?), u128::from_le_bytes(data[to].as_ref().try_into()?));
    let old = old.checked_sub(1).context("empty principal for payout mutation")?;
    for (index, amount) in [(from, old), (to, new + 1)] {
        data[index] = Bytes::from(asset.data("AssetData", &[("amount", amount.to_le_bytes().to_vec())])?);
    }
    Ok(tx.as_advanced_builder().set_outputs_data(data.into_iter().map(|bytes| bytes.pack()).collect::<Vec<_>>()).build())
}

fn reject_wrong_binding(node: &mut Backend, programs: &Programs, tx: &TransactionView, route: Route) -> Result<()> {
    let Some(callback) = &programs.callback else { return Ok(()) };
    if route == Route::Child {
        let mut dependencies = tx.cell_deps().into_iter().collect::<Vec<_>>();
        dependencies.swap(CHILD_DEPENDENCY - 1, CHILD_DEPENDENCY);
        let wrong = tx.as_advanced_builder().set_cell_deps(dependencies).build();
        return node.reject(
            &wrong,
            &programs.controller,
            "inventory-child-reject-dependency-substitution",
            CellScriptRuntimeError::SyscallFailed.code() as i64,
        );
    }
    let mut data = tx.outputs_data().into_iter().collect::<Vec<_>>();
    let mut changed = data[14].raw_data().to_vec();
    changed[0] ^= 1;
    data[14] = Bytes::from(changed).pack();
    let wrong = tx.as_advanced_builder().set_outputs_data(data).build();
    node.reject_one_of(&wrong, &[&programs.controller, callback], "inventory-receipt-reject-operation-substitution", ASSERTION)
}

fn exercise(node: &mut Backend, programs: &Programs, asset: &Program, custody: &Program, route: Route) -> Result<Vec<[u128; 10]>> {
    let installed = programs.installed(asset, custody);
    let mut pool = genesis(node, programs, asset, custody)?;
    let mut observed = Vec::new();
    for (trade, expected) in [
        (Trade { mode: 1, specified: 28, limit: 2, extension: ExtensionAdjustment::None }, [12, 90, 88, 25, 2, 26, 0, 1, 0, 2]),
        (Trade { mode: 2, specified: 4, limit: 30, extension: ExtensionAdjustment::Rebate(1) }, [9, 54, 91, 3, 36, 4, 1, 1, 0, 0]),
        (
            Trade { mode: 10, specified: 10, limit: 180, extension: ExtensionAdjustment::Charge(8) },
            [19, 209, 81, 155, 10, 168, 0, 4, 1, 12],
        ),
        (Trade { mode: 11, specified: 39, limit: 4, extension: ExtensionAdjustment::None }, [17, 170, 83, 2, 39, 3, 0, 1, 0, 1]),
    ] {
        for point in &pool.points {
            node.refresh(point)?;
        }
        let quote = node.measure_quote("inventory-linear-curve", || trade.quote(pool.curve, pool.state))?;
        ensure!(quote_fields(quote)? == expected, "independent inventory oracle differs");
        let label = format!("inventory-live-{}-mode-{}", route.name(), trade.mode);
        let proposed = candidate(node, programs, asset, &pool, trade, quote)?;
        let bought = 1 - trade.sold();
        node.reject(
            &redirect(&proposed.transaction, 1 + bought, 3 + bought, asset)?,
            &programs.controller,
            &format!("{label}-reject-principal-diversion"),
            ASSERTION,
        )?;
        if trade.mode == 1 {
            reject_wrong_binding(node, programs, &proposed.transaction, route)?;
        }
        if trade.mode == 10 {
            let mut witnesses = proposed.transaction.witnesses().into_iter().collect::<Vec<_>>();
            witnesses[12] = packed::WitnessArgs::default().as_bytes().pack();
            node.reject(
                &proposed.transaction.as_advanced_builder().set_witnesses(witnesses).build(),
                &programs.controller,
                &format!("{label}-reject-unbound-authority"),
                CellScriptRuntimeError::WitnessFieldAbsent.code() as i64,
            )?;
            let capped = candidate(node, programs, asset, &pool, Trade { limit: expected[5] - 1, ..trade }, quote)?;
            let mut allowed = vec![&programs.controller];
            allowed.extend(programs.callback.iter().filter(|callback| callback.entry == "receipt"));
            node.reject_one_of(&capped.transaction, &allowed, &format!("{label}-reject-debit-cap"), ASSERTION)?;
        }
        let points = submit_checked_with_budget(node, &installed, &proposed.transaction, &label, &BUDGET)?;
        let mut actual = [0; 10];
        for (amount, index) in actual.iter_mut().zip(ASSET_SLOTS) {
            node.refresh(&points[index])?;
            *amount = value(node, &points[index])?;
        }
        let expected_book = book(&programs.controller, quote.next, pool.revision + 1)?;
        ensure!(node.refresh(&points[0])?.1.as_ref() == expected_book, "confirmed inventory book differs");
        ensure!(actual == proposed.balances, "confirmed inventory balances differ from the signed quote");
        node.records.last_mut().context("missing confirmed inventory case")?["inventory_settlement"] = json!({"quote": expected, "asset_balances_in_slot_order": actual, "pool": prefixed(pool.identity.calc_script_hash().as_slice())});
        pool.points = points[..14].to_vec();
        pool.state = quote.next;
        pool.revision += 1;
        observed.push(actual);
    }
    ensure!(
        observed.last() == Some(&[170, 83, 999814, 999914, 5, 2, 1, 0, 10, 1]),
        "final inventory settlement disagrees with the independent line-item ledger"
    );
    Ok(observed)
}

pub(super) fn run(node: &mut Backend, repository: &Path, cellc: &Path, hashes: &mut BTreeMap<String, String>) -> Result<()> {
    let root = node.run_dir.join("packages/finance");
    for package in ["inventory-settlement", "inventory-curve", "inventory-hook", "asset", "layouts"] {
        copy_package(&repository.join("examples/finance").join(package), &root.join(package))?;
    }
    copy_package(&repository.join("examples/finance_math"), &node.run_dir.join("packages/finance_math"))?;
    let artifacts = node.run_dir.join("artifacts");
    let custody = Program::compile_entry(
        &root.join("inventory-settlement"),
        "inventory-custody",
        EntrySelection::Lock("hold".into()),
        cellc,
        &node.chain,
        &node.genesis,
        &artifacts,
    )?;
    let asset = Program::compile(&root.join("asset"), "inventory-asset", true, cellc, &node.chain, &node.genesis, &artifacts)?;
    let genesis_dependencies = node.deps.clone();
    let mut reference = None;
    for route in [Route::Direct, Route::Child, Route::Receipt] {
        node.deps.clone_from(&genesis_dependencies);
        let programs = Programs::compile(node, &root, cellc, &custody, &asset, route)?;
        for program in programs.installed(&asset, &custody) {
            hashes.insert(program.name.clone(), prefixed(&hash(program.code())));
        }
        eprintln!("[finance-node] running inventory settlement route {}", route.name());
        let balances = exercise(node, &programs, &asset, &custody, route)?;
        if let Some(expected) = &reference {
            ensure!(&balances == expected, "inventory route changed the confirmed settlement");
        } else {
            reference = Some(balances);
        }
    }
    Ok(())
}
