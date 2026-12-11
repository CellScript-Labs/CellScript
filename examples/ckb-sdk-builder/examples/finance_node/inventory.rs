//! Alternate-curve settlement through the same controller, custody and quote
//! artifacts used by the signed VM comparison.

use super::{
    backend::{cell, copy_package, pin_environment, prefixed, Backend, Cell, Program, FEE},
    bundle::{self, submit_checked_with_budget},
    concentrated_swaps::{Amount, Direction},
    inventory_curve::{Curve, CurveQuote, CurveSnapshot, FeeTerms},
    inventory_deployment::{
        write_controller, write_deferred_controller, write_governed_controller, write_return_controller, write_share_controller,
        DeploymentCode, LiquidityDeployment, PermissionPolicy, QuoteDelivery, ShareDeployment,
    },
    protocol::{deploy_and_fund, issue_asset, token_cell, value},
    recipe_builder,
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::{
        discover,
        inventory::{InventoryDeployment, InventoryEffects, InventoryPricing, InventoryProfile, InventorySnapshot},
        ChainSnapshot, Costs, IndexedPool, Route as PricedRoute, RoutePlan, Search, Trade as RouteTrade, Unavailable,
    },
    swap_fees::{ExtensionAdjustment, FeeMode, Schedule},
    CommitBudget,
};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::{package::frozen_interface::EntrySelection, runtime_errors::CellScriptRuntimeError, EntryWitnessArg as Arg};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;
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
const ADJUSTMENT_DEPENDENCY: usize = CHILD_DEPENDENCY + 1;

#[path = "inventory_deferred.rs"]
mod deferred;
#[path = "../../../finance_client/deferred_rebate.rs"]
mod deferred_rebate;
#[path = "inventory_governed.rs"]
mod governed;
#[path = "../../../finance_client/inventory_permissions.rs"]
mod inventory_permissions;
#[path = "inventory_liquidity.rs"]
mod liquidity;
#[path = "inventory_recipe.rs"]
mod recipe;
#[path = "inventory_returns.rs"]
mod returns;
#[path = "inventory_shares.rs"]
mod shares;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Profile {
    Swap,
    Liquidity,
    ReturnDeltas,
    Shares,
    Deferred,
    Governed,
}

impl Profile {
    fn liquidity(self) -> bool {
        matches!(self, Self::Liquidity | Self::ReturnDeltas | Self::Shares | Self::Governed)
    }

    fn return_deltas(self) -> bool {
        matches!(self, Self::ReturnDeltas | Self::Shares | Self::Deferred | Self::Governed)
    }
}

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
    adjustment: Option<Program>,
    shares: Option<shares::Programs>,
    rebate: Option<Program>,
    profile: Profile,
}

impl Programs {
    fn compile(
        node: &Backend,
        root: &Path,
        cellc: &Path,
        custody: &Program,
        asset: &Program,
        route: Route,
        profile: Profile,
    ) -> Result<Self> {
        let return_deltas = profile.return_deltas();
        let shared = profile == Profile::Shares;
        let deferred = profile == Profile::Deferred;
        let artifacts = node.run_dir.join("artifacts");
        let compile = |package: &Path, name: &str, entry| {
            Program::compile_entry(package, name, EntrySelection::Action(entry), cellc, node, &artifacts)
        };
        let callback = match route {
            Route::Direct => None,
            Route::Child => Some(compile(
                &root.join("inventory-hook"),
                "inventory-child-result",
                if deferred {
                    "deferred_child"
                } else if shared {
                    "share_child"
                } else if return_deltas {
                    "return_child"
                } else {
                    "child"
                }
                .into(),
            )?),
            Route::Receipt => Some(compile(
                &root.join("inventory-hook"),
                "inventory-receipt-type",
                if deferred {
                    "deferred_receipt"
                } else if shared {
                    "share_receipt"
                } else if return_deltas {
                    "return_receipt"
                } else {
                    "receipt"
                }
                .into(),
            )?),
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
        let adjustment = match (profile.liquidity(), route) {
            (true, Route::Child) => Some(compile(
                &root.join("inventory-hook"),
                "inventory-adjustment-child",
                if shared {
                    "share_adjustment_child"
                } else if return_deltas {
                    "return_adjustment_child"
                } else {
                    "adjustment_child"
                }
                .into(),
            )?),
            (true, Route::Receipt) => Some(compile(
                &root.join("inventory-hook"),
                "inventory-adjustment-receipt",
                if shared {
                    "share_adjustment_receipt"
                } else if return_deltas {
                    "return_adjustment_receipt"
                } else {
                    "adjustment_receipt"
                }
                .into(),
            )?),
            _ => None,
        };
        let owner = node.owner(TRADER).calc_script_hash();
        let liquidity = profile.liquidity().then(|| LiquidityDeployment {
            owner: owner.as_slice().try_into().expect("packed lock hash is 32 bytes"),
            delivery: match &adjustment {
                Some(program) if route == Route::Child => {
                    QuoteDelivery::Child { code: hash(program.code()), dependency_index: ADJUSTMENT_DEPENDENCY as u64 }
                }
                Some(program) => QuoteDelivery::Receipt { code: hash(program.code()) },
                None => QuoteDelivery::Direct,
            },
        });
        let package = root.join(format!("inventory-parent-{}", route.name()));
        let deployment =
            DeploymentCode { custody: hash(custody.code()), asset: hash(asset.code()), signer: node.secp_code.as_slice().try_into()? };
        let rebate = if deferred {
            Some(Program::compile(&root.join("deferred-rebate"), "inventory-deferred-rebate", false, cellc, node, &artifacts)?)
        } else {
            None
        };
        let shares = if let Some(rebate) = &rebate {
            write_deferred_controller(&package, deployment, delivery, hash(rebate.code())).map_err(anyhow::Error::from_boxed)?;
            None
        } else if shared {
            let share = compile(&root.join("inventory-share"), "inventory-share", "verify".into())?;
            let minimum = Program::compile(&root.join("minimum"), "inventory-minimum", false, cellc, node, &artifacts)?;
            let liquidity = liquidity.context("missing liquidity deployment")?;
            let pins =
                ShareDeployment { share_code: hash(share.code()), minimum_code: hash(minimum.code()), delivery: liquidity.delivery };
            write_share_controller(&package, deployment, delivery, pins).map_err(anyhow::Error::from_boxed)?;
            Some(shares::Programs { share, minimum })
        } else {
            if profile == Profile::Governed {
                let permission = PermissionPolicy { governor: owner.unpack(), ceiling: governed::CEILING };
                write_governed_controller(
                    &package,
                    deployment,
                    delivery,
                    liquidity.context("missing liquidity deployment")?,
                    permission,
                )
                .map_err(anyhow::Error::from_boxed)?;
            } else if return_deltas {
                write_return_controller(&package, deployment, delivery, liquidity.context("missing liquidity deployment")?)
                    .map_err(anyhow::Error::from_boxed)?;
            } else {
                write_controller(&package, deployment, delivery, liquidity).map_err(anyhow::Error::from_boxed)?;
            }
            None
        };
        let name = format!("inventory-controller-{}", route.name());
        Ok(Self { controller: compile(&package, &name, "verify".into())?, callback, adjustment, shares, rebate, profile })
    }

    fn installed<'a>(&'a self, asset: &'a Program, custody: &'a Program) -> Vec<&'a Program> {
        let mut installed = vec![&self.controller, asset, custody];
        installed.extend(&self.callback);
        installed.extend(&self.adjustment);
        installed.extend(&self.rebate);
        if let Some(shares) = &self.shares {
            installed.extend([&shares.share, &shares.minimum]);
        }
        installed
    }
}

fn book(program: &Program, curve: Curve, snapshot: CurveSnapshot, revision: u64) -> Result<Vec<u8>> {
    program.data(
        "InventoryBook",
        &[
            ("inventory", curve.inventory().to_le_bytes().to_vec()),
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

    fn route_trade(self) -> RouteTrade {
        if matches!(self.mode, 1 | 2) {
            RouteTrade::ExactInput { gross: self.specified, minimum_output: self.limit }
        } else {
            RouteTrade::ExactOutput { output: self.specified, maximum_input: self.limit }
        }
    }

    fn witness_order(
        self,
        controller: &Program,
        expected: [u8; 32],
        after: Option<ExtensionAdjustment>,
        extra: &[u64],
    ) -> Result<packed::WitnessArgs> {
        let words = |effect| {
            Ok::<[Arg; 2], anyhow::Error>(match effect {
                ExtensionAdjustment::None => [Arg::U64(0), Arg::U64(0)],
                ExtensionAdjustment::Charge(amount) => [Arg::U64(u64::try_from(amount)?), Arg::U64(0)],
                ExtensionAdjustment::Rebate(amount) => [Arg::U64(0), Arg::U64(u64::try_from(amount)?)],
            })
        };
        let mut args = vec![Arg::U64(self.mode), Arg::U64(self.specified), Arg::U64(self.limit)];
        args.extend(words(self.extension)?);
        if let Some(after) = after {
            args.extend(words(after)?);
        }
        args.extend(extra.iter().copied().map(Arg::U64));
        args.push(Arg::Hash(expected));
        controller.witness(&args)
    }
}

struct Pool {
    identity: packed::Script,
    points: Vec<packed::OutPoint>,
    curve: Curve,
    state: CurveSnapshot,
    revision: u64,
    authority_wallet: Option<[packed::OutPoint; 3]>,
    share_funding: Option<shares::Funding>,
    last_extra: Option<packed::OutPoint>,
}

fn genesis(node: &mut Backend, programs: &Programs, asset: &Program, custody: &Program, lifecycle: bool) -> Result<Pool> {
    genesis_with_permissions(node, programs, asset, custody, lifecycle, 3)
}

fn genesis_with_permissions(
    node: &mut Backend,
    programs: &Programs,
    asset: &Program,
    custody: &Program,
    lifecycle: bool,
    permissions: u64,
) -> Result<Pool> {
    let installed = programs.installed(asset, custody);
    let base_dependencies = node.deps.clone();
    let shared = programs.shares.is_some();
    let [mut trader, mut issuer, mut authority, mut investor] = deploy_and_fund(
        node,
        &installed,
        [
            (TRADER, 4 + usize::from(lifecycle) + 2 * usize::from(shared)),
            (ISSUER, 1),
            (AUTHORITY, usize::from(lifecycle)),
            (shares::INVESTOR, 2 * usize::from(shared)),
        ],
    )?;
    let code_dependencies = node.deps[base_dependencies.len()..].to_vec();
    node.deps = base_dependencies[..2].iter().cloned().chain(code_dependencies).collect();
    for (slot, callback) in [(CHILD_DEPENDENCY, &programs.callback), (ADJUSTMENT_DEPENDENCY, &programs.adjustment)] {
        if let Some(callback) = callback {
            let deployed = node.code_points.get(&callback.name).context("callback deployment is missing")?;
            ensure!(
                node.deps.get(slot).is_some_and(|dependency| dependency.out_point() == *deployed),
                "callback is outside the selected bundle dependency slot"
            );
        }
    }
    let (a, mut a_point) = issue_asset(asset, node, TRADER, TRADER, trader.funding()?, "inventory-issue-asset-a")?;
    let (b, mut b_point) = issue_asset(asset, node, ISSUER, TRADER, issuer.funding()?, "inventory-issue-asset-b")?;
    let authority_wallet = if lifecycle {
        let mut outputs = vec![];
        for (kind, point) in [(&a, &a_point), (&b, &b_point)] {
            outputs.push(token_cell(asset, node, kind, TRADER, value(node, point)? - 40)?);
            outputs.push(token_cell(asset, node, kind, AUTHORITY, 40)?);
        }
        outputs.push(cell(node.owner(TRADER), None, vec![]));
        let funding = node.build(&[a_point, b_point, trader.funding()?], outputs, 4, vec![])?;
        let signed = node.sign(&funding)?;
        let split = node.commit(&signed, "fund-inventory-extension-authority-wallet")?;
        a_point = split[0].clone();
        b_point = split[2].clone();
        Some([split[1].clone(), split[3].clone(), authority.funding()?])
    } else {
        None
    };
    let investor_cells = if shared {
        let outputs = vec![
            token_cell(asset, node, &a, TRADER, value(node, &a_point)? - 200)?,
            token_cell(asset, node, &b, TRADER, value(node, &b_point)? - 200)?,
            token_cell(asset, node, &a, shares::INVESTOR, 200)?,
            token_cell(asset, node, &b, shares::INVESTOR, 200)?,
            cell(node.owner(TRADER), None, vec![]),
        ];
        let tx = node.build(&[a_point, b_point, trader.funding()?], outputs, 4, vec![])?;
        let points = node.commit(&node.sign(&tx)?, "fund-independent-inventory-provider")?;
        a_point = points[0].clone();
        b_point = points[1].clone();
        Some([points[2].clone(), points[3].clone(), investor.funding()?])
    } else {
        None
    };
    let funding = trader.funding()?;
    let custody_capacity = trader.funding()?;
    let sponsor = trader.funding()?;
    let input = packed::CellInput::new_builder().previous_output(funding.clone()).build();
    let identity = programs.controller.script(&hash([input.as_slice(), &0u64.to_le_bytes()].concat()));
    let lock = custody.script(identity.calc_script_hash().as_slice());
    let curve = Curve::new(100, 2, 1).map_err(|error| anyhow!("inventory curve: {error:?}"))?;
    let state = curve.snapshot(10).map_err(|error| anyhow!("initial inventory: {error:?}"))?;
    let mut fields = vec![
        ("asset_a", a.calc_script_hash().as_slice().to_vec()),
        ("asset_b", b.calc_script_hash().as_slice().to_vec()),
        ("authority", node.owner(AUTHORITY).calc_script_hash().as_slice().to_vec()),
        ("permissions", permissions.to_le_bytes().to_vec()),
        ("maximum_charge", 8u64.to_le_bytes().to_vec()),
        ("maximum_rebate", 4u64.to_le_bytes().to_vec()),
    ];
    let initial_shares = state.inventory_b * shares::UNITS_PER_INITIAL_B;
    let config = if shared {
        fields.push(("total_shares", initial_shares.to_le_bytes().to_vec()));
        programs.controller.data("InventoryShareConfig", &fields)?
    } else {
        programs.controller.data("InventoryConfig", &fields)?
    };
    let vault = |kind: &packed::Script, amount: u128| -> Result<Cell> {
        Ok(cell(lock.clone(), Some(kind.clone()), asset.data("AssetData", &[("amount", amount.to_le_bytes().to_vec())])?))
    };
    let a_wallet = value(node, &a_point)?.checked_sub(state.reserve_a + 2).context("initial A balance")?;
    let b_wallet = value(node, &b_point)?.checked_sub(u128::from(state.inventory_b) + 2).context("initial B balance")?;
    let mut outputs = vec![
        cell(lock.clone(), Some(identity.clone()), book(&programs.controller, curve, state, 0)?),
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
    let mut inputs = vec![funding, a_point, b_point, custody_capacity];
    if let Some(shares) = &programs.shares {
        inputs.push(trader.funding()?);
        outputs.push(shares.cell(&identity, node.owner(TRADER), initial_shares - shares::MINIMUM)?);
        outputs.push(shares.cell(&identity, shares.minimum.script(&[]), shares::MINIMUM)?);
    }
    let order = Trade { mode: 0, specified: 0, limit: 0, extension: ExtensionAdjustment::None };
    let extra: &[u64] = if shared {
        &[0, 0]
    } else if programs.profile == Profile::Deferred {
        &[0]
    } else {
        &[]
    };
    let witness = order.witness_order(
        &programs.controller,
        [0; 32],
        programs.profile.return_deltas().then_some(ExtensionAdjustment::None),
        extra,
    )?;
    let tx = node.build(&inputs, outputs, 12, vec![witness])?;
    if programs.profile == Profile::ReturnDeltas && permissions == returns::ALL_RETURNS {
        let mut data = tx.outputs_data().into_iter().map(|bytes| bytes.raw_data()).collect::<Vec<_>>();
        let mut wrong = data[11].to_vec();
        wrong[96..104].copy_from_slice(&(permissions & !returns::AFTER_SWAP_CALLBACK).to_le_bytes());
        data[11] = Bytes::from(wrong);
        let bad = tx.as_advanced_builder().set_outputs_data(data.into_iter().map(|bytes| bytes.pack()).collect::<Vec<_>>()).build();
        node.reject(&bad, &programs.controller, &format!("{}-reject-return-without-callback", programs.controller.name), ASSERTION)?;
    }
    let mut points = submit_checked_with_budget(node, &installed, &tx, "inventory-funded-genesis", &BUDGET)?;
    let share_funding = if let Some(investor_cells) = investor_cells {
        let funding = shares::Funding { founder: points[13].clone(), investor_cells, transfer: investor.funding()? };
        points.truncate(13);
        Some(funding)
    } else {
        None
    };
    points.push(sponsor);
    Ok(Pool { identity, points, curve, state, revision: 0, authority_wallet, share_funding, last_extra: None })
}

struct Candidate {
    transaction: TransactionView,
    recipe: Option<recipe_builder::Candidate>,
    balances: [u128; 10],
    rebate: Option<deferred_rebate::EncodedTerms>,
    observed: Option<(ObservedInventory, InventoryPricing)>,
}

struct ObservedInventory {
    origin: ChainSnapshot,
    inputs: Vec<ProtocolBundleLiveCellObservation>,
    code: Vec<ProtocolBundleLiveCellObservation>,
    snapshot: InventorySnapshot,
}

impl ObservedInventory {
    fn observe(node: &mut Backend, programs: &Programs, asset: &Program, custody: &Program, pool: &Pool) -> Result<Self> {
        let origin = inventory_origin(node)?;
        let mut read = |point: &packed::OutPoint| -> Result<_> {
            let (output, data) = node.refresh(point)?;
            Ok(ProtocolBundleLiveCellObservation { out_point: point.clone(), output, data })
        };
        let inputs = pool.points.iter().map(&mut read).collect::<Result<Vec<_>>>()?;
        let mut code = Vec::new();
        // Resolve the same dependencies that will enter the authored ProtocolBundle.
        for program in programs.installed(asset, custody) {
            let point = node.code_points.get(&program.name).with_context(|| format!("missing {} deployment", program.name))?.clone();
            ensure!(
                node.deps.iter().any(|dep| dep.out_point() == point),
                "inventory profile executable is outside the selected dependencies"
            );
            let (output, data) = node.refresh(&point)?;
            ensure!(data.as_ref() == program.code(), "inventory dependency bytes differ from the admitted executable");
            code.push(ProtocolBundleLiveCellObservation { out_point: point, output, data });
        }
        let deployment = InventoryDeployment {
            controller: hash(programs.controller.code()),
            custody: hash(custody.code()),
            asset: hash(asset.code()),
            signer: node.secp_code.as_slice().try_into()?,
            callback: programs.callback.as_ref().map(|program| hash(program.code())),
        };
        let roles = inputs.as_slice().try_into().map_err(|_| anyhow!("expected fourteen inventory spending inputs"))?;
        let metadata = &programs.controller.metadata;
        let snapshot = match programs.profile {
            Profile::Swap | Profile::Liquidity => InventorySnapshot::inspect(origin, roles, deployment, metadata)?,
            Profile::ReturnDeltas | Profile::Governed => {
                InventorySnapshot::inspect_profile(origin, roles, deployment, metadata, InventoryProfile::ReturnDeltas)?
            }
            Profile::Deferred => InventorySnapshot::inspect_profile(origin, roles, deployment, metadata, InventoryProfile::Deferred)?,
            Profile::Shares => InventorySnapshot::inspect_profile(origin, roles, deployment, metadata, InventoryProfile::Shares)?,
        };
        let observed = Self { origin, inputs, code, snapshot };
        ensure!(observed.freshness(node)? == QuoteFreshness::Current, "inventory inputs or deployment changed during observation");
        Ok(observed)
    }

    fn freshness(&self, node: &Backend) -> Result<QuoteFreshness> {
        let cells = self.inputs.iter().chain(&self.code).cloned().collect::<Vec<_>>();
        Ok(observe_freshness(&node.rpc, self.origin, &cells)?)
    }

    fn request(&self, trade: Trade, effects: InventoryEffects) -> (IndexedPool<'_>, Search) {
        let costs = Costs {
            fee_shannons: FEE,
            occupied_shannons: 1_200_000_000_000,
            witness_bytes: BUDGET.witness_bytes as u64,
            cycles: BUDGET.cycles,
        };
        let indexed = self.snapshot.indexed_pool_with_effects(effects, costs);
        let [currency_in, currency_out] =
            if trade.sold() == 0 { indexed.currencies } else { [indexed.currencies[1], indexed.currencies[0]] };
        let request = Search {
            currency_in,
            currency_out,
            trade: trade.route_trade(),
            maximum_hops: 4,
            maximum_examined: 16,
            costs,
            fee_units_per_shannon: (0, 1),
        };
        (indexed, request)
    }
}

fn quote_route(node: &Backend, origin: ChainSnapshot, indexed: &IndexedPool<'_>, request: Search) -> Result<PricedRoute> {
    let selected = node.measure_quote("inventory-linear-curve-route", || {
        discover(origin, std::slice::from_ref(indexed), request).map_err(|reason| anyhow!("inventory route search {reason:?}"))
    })?;
    let route = selected.best.context("no eligible inventory route")?;
    RoutePlan::from(&route)
        .validate([request.currency_in, request.currency_out], request.trade)
        .map_err(|reason| anyhow!("inventory route plan {reason:?}"))?;
    ensure!(route.legs[0].predecessor == indexed.predecessor, "inventory route selected a different book");
    Ok(route)
}

fn observed_swap_candidate(
    node: &mut Backend,
    programs: &Programs,
    asset: &Program,
    custody: &Program,
    pool: &Pool,
    trade: Trade,
    after: ExtensionAdjustment,
) -> Result<(Candidate, CurveQuote)> {
    let observed = ObservedInventory::observe(node, programs, asset, custody, pool)?;
    let (indexed, request) = observed.request(trade, InventoryEffects { before: trade.extension, after });
    let route = quote_route(node, observed.origin, &indexed, request)?;
    let pricing = route.legs[0].inventory.clone().context("missing authenticated inventory price")?;
    let mut candidate = swap_candidate(node, programs, asset, pool, trade, pricing.after, pricing.quote)?;
    let quote = pricing.quote;
    candidate.observed = Some((observed, pricing));
    Ok((candidate, quote))
}

fn inventory_origin(node: &Backend) -> Result<ChainSnapshot> {
    let tip = node.rpc.get_tip_header()?;
    Ok(ChainSnapshot { genesis: node.network_domain, tip: tip.hash.into(), height: tip.inner.number.value(), confirmed: true })
}

struct Settlement {
    fields: [u64; 10],
    balances: [u128; 10],
    curve: Curve,
    state: CurveSnapshot,
}

fn wallet_balances(node: &Backend, pool: &Pool) -> Result<[u128; 10]> {
    let mut balances = [0; 10];
    for (balance, index) in balances.iter_mut().zip(ASSET_SLOTS) {
        *balance = value(node, &pool.points[index])?;
    }
    Ok(balances)
}

fn candidate(node: &Backend, programs: &Programs, asset: &Program, pool: &Pool, trade: Trade, quote: CurveQuote) -> Result<Candidate> {
    swap_candidate(node, programs, asset, pool, trade, ExtensionAdjustment::None, quote)
}

fn swap_candidate(
    node: &Backend,
    programs: &Programs,
    asset: &Program,
    pool: &Pool,
    trade: Trade,
    after: ExtensionAdjustment,
    quote: CurveQuote,
) -> Result<Candidate> {
    let settlement = swap_postings(node, pool, trade, after, quote)?;
    build_result_candidate(node, programs, asset, pool, trade, after, settlement)
}

fn swap_postings(node: &Backend, pool: &Pool, trade: Trade, after: ExtensionAdjustment, quote: CurveQuote) -> Result<Settlement> {
    let sold = trade.sold();
    let bought = 1 - sold;
    let mut balances = wallet_balances(node, pool)?;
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
    match after {
        ExtensionAdjustment::None => (),
        ExtensionAdjustment::Charge(charge) => balances[8 + bought] += charge,
        ExtensionAdjustment::Rebate(rebate) => {
            balances[8 + bought] = balances[8 + bought].checked_sub(rebate).context("unfunded after-swap rebate")?;
        }
    }
    Ok(Settlement { fields: quote_fields(quote)?, balances, curve: pool.curve, state: quote.next })
}

fn build_candidate(
    node: &Backend,
    programs: &Programs,
    asset: &Program,
    pool: &Pool,
    trade: Trade,
    quote: Settlement,
) -> Result<Candidate> {
    build_result_candidate(node, programs, asset, pool, trade, ExtensionAdjustment::None, quote)
}

fn build_result_candidate(
    node: &Backend,
    programs: &Programs,
    asset: &Program,
    pool: &Pool,
    trade: Trade,
    after: ExtensionAdjustment,
    quote: Settlement,
) -> Result<Candidate> {
    build_execution(node, programs, asset, pool, trade, after, quote, ExecutionExtra::Ordinary)
}

enum ExecutionExtra {
    Ordinary,
    Shares(shares::Movement),
    Deferred(u64),
}

#[allow(clippy::too_many_arguments)] // Quote and independently constructed transaction roles.
fn build_execution(
    node: &Backend,
    programs: &Programs,
    asset: &Program,
    pool: &Pool,
    trade: Trade,
    after: ExtensionAdjustment,
    quote: Settlement,
    extra: ExecutionExtra,
) -> Result<Candidate> {
    let quote_payload = std::iter::once(1).chain(quote.fields.into_iter().flat_map(u64::to_le_bytes)).collect::<Vec<_>>();
    let return_deltas = programs.profile.return_deltas();
    let shared = programs.profile == Profile::Shares;
    let deferred = match &extra {
        ExecutionExtra::Deferred(amount) => Some(*amount),
        _ => None,
    };
    let share_args = match &extra {
        ExecutionExtra::Shares(movement) => [movement.shares, movement.a_limit],
        _ => [0, 0],
    };
    let extra_args = if shared { &share_args[..] } else { deferred.as_slice() };
    let entry = trade.witness_order(&programs.controller, hash(&quote_payload), return_deltas.then_some(after), extra_args)?;
    let mut witnesses = vec![packed::WitnessArgs::default(); 14];
    for index in [0, 3, 12] {
        witnesses[index] = entry.clone();
    }
    let mut outputs =
        pool.points.iter().map(|point| node.live.get(point).cloned().context("missing predecessor")).collect::<Result<Vec<_>>>()?;
    let prior_book = outputs[0].1.clone();
    let next_book = book(&programs.controller, quote.curve, quote.state, pool.revision + 1)?;
    outputs[0].1 = Bytes::copy_from_slice(&next_book);
    for (index, amount) in ASSET_SLOTS.into_iter().zip(quote.balances) {
        outputs[index].1 = Bytes::from(asset.data("AssetData", &[("amount", amount.to_le_bytes().to_vec())])?);
    }
    let mut inputs = pool.points.clone();
    if let ExecutionExtra::Shares(movement) = extra {
        inputs.extend(movement.prior);
        outputs[11].1 = Bytes::from(movement.config);
        outputs.push(movement.successor);
    }
    let callback = if trade.mode >= 20 { &programs.adjustment } else { &programs.callback };
    let input_type = entry.input_type().to_opt().context("missing signed inventory entry")?.raw_data();
    let predecessor = &pool.points[0];
    let pool_hash = pool.identity.calc_script_hash();
    let deferred_operation =
        deferred.map(|_| deferred_rebate::operation(pool_hash.unpack(), predecessor, &prior_book, &next_book, &input_type));
    if let Some(receipt) = callback.as_ref().filter(|item| item.entry.ends_with("receipt")) {
        let operation = deferred_operation.unwrap_or_else(|| {
            hash(
                [
                    &[if shared {
                        3
                    } else if return_deltas {
                        2
                    } else {
                        1
                    }],
                    pool_hash.as_slice(),
                    predecessor.tx_hash().as_slice(),
                    predecessor.index().as_slice(),
                    &hash(&prior_book),
                    &hash(&next_book),
                    &hash(&input_type),
                ]
                .concat(),
            )
        });
        let data = receipt.data("InventoryQuoteReceipt", &[("operation", operation.to_vec()), ("quote", quote_payload)])?;
        let (output, bytes) = cell(outputs[3].0.lock(), Some(receipt.script(pool_hash.as_slice())), data);
        let occupied = output.occupied_capacity(Capacity::bytes(bytes.len())?)?;
        outputs.push((output.as_builder().capacity(occupied.as_u64()).build(), bytes));
    }
    let rebate = if let Some(amount) = deferred.filter(|amount| *amount > 0) {
        let rebate = programs.rebate.as_ref().context("missing deferred custody Lock")?;
        let bought = 1 - trade.sold();
        let asset = outputs[3 + bought].0.type_().to_opt().context("missing deferred rebate asset")?;
        let terms = deferred_rebate::RebateTerms {
            operation: deferred_operation.context("missing deferred operation")?,
            asset: asset.calc_script_hash().unpack(),
            beneficiary: outputs[3 + bought].0.lock().calc_script_hash().unpack(),
            authority: outputs[12].0.lock().calc_script_hash().unpack(),
            amount,
        }
        .encode(&rebate.metadata)?;
        outputs.push(cell(rebate.script(&terms.commitment()), Some(asset), u128::from(amount).to_le_bytes().to_vec()));
        Some(terms)
    } else {
        None
    };
    let recipe = if programs.profile == Profile::ReturnDeltas {
        Some(recipe::compose(node, &programs.controller, callback.as_ref(), trade.mode, &inputs, &outputs, entry)?)
    } else {
        None
    };
    let transaction = node.build(&inputs, outputs, 13, witnesses)?;
    Ok(Candidate { transaction, recipe, balances: quote.balances, rebate, observed: None })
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
    let mut pool = genesis(node, programs, asset, custody, false)?;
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
        let state = ObservedInventory::observe(node, programs, asset, custody, &pool)?;
        let (indexed, request) = state.request(trade, InventoryEffects::before_only(trade.extension));
        let route_quote = quote_route(node, state.origin, &indexed, request)?;
        let leg = &route_quote.legs[0];
        let pricing = leg.inventory.as_ref().context("missing authenticated inventory price")?;
        let quote = pricing.quote;
        let curve = pool.curve;
        ensure!(quote_fields(quote)? == expected, "independent inventory oracle differs");
        let mut checks = Vec::new();
        if trade.mode == 1 {
            let mut mismatched = indexed;
            mismatched.predecessor = pool.points[11].clone();
            let invalid =
                discover(state.origin, &[mismatched], request).map_err(|reason| anyhow!("inventory route search {reason:?}"))?;
            ensure!(
                invalid.best.is_none() && invalid.unavailable == [(leg.pool, Unavailable::IncompleteExtensionState)],
                "inventory router used economics from a different predecessor"
            );
            checks.push("mismatched-predecessor-rejected");
        }
        if trade.mode == 2 || trade.mode == 10 {
            let (adjustment, expected, check) = if trade.mode == 2 {
                (ExtensionAdjustment::Rebate(3), "backing", "rebate-without-backing-rejected")
            } else {
                (ExtensionAdjustment::Charge(9), "permissions or cap", "charge-above-policy-cap-rejected")
            };
            let error = state
                .snapshot
                .quote(request.currency_in, request.trade, adjustment)
                .err()
                .context("inventory quoted an unauthorized adjustment")?;
            ensure!(error.to_string().contains(expected), "inventory refused the quote for a different reason {error:#}");
            checks.push(check);
        }
        let label = format!("inventory-live-{}-mode-{}", route.name(), trade.mode);
        let mut proposed = candidate(node, programs, asset, &pool, trade, quote)?;
        proposed.observed = Some((state, pricing.clone()));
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
        let actual = confirm(node, &installed, &mut pool, &proposed, (curve, quote.next, expected), &label)?;
        let (state, _) = proposed.observed.as_ref().context("missing submitted inventory observation")?;
        ensure!(matches!(state.freshness(node)?, QuoteFreshness::TipChanged(_)), "older inventory quote did not become stale");
        let stale = observe_freshness(&node.rpc, inventory_origin(node)?, &state.inputs)?;
        ensure!(
            stale == QuoteFreshness::InputUnavailable(leg.predecessor.clone()),
            "reusing the spent inventory book was not rejected"
        );
        checks.push("spent-quote-rejected");
        let record = node.records.last_mut().context("missing committed inventory route")?;
        record["inventory_route"] = json!({
            "delivery":route.name(),"revision":pool.revision,
            "reference":{"genesis":prefixed(&state.origin.genesis),"tip":prefixed(&state.origin.tip),"height":state.origin.height,
                "confirmed":state.origin.confirmed},
            "currencies":leg.currencies.map(|id| prefixed(&id)),"book":prefixed(leg.predecessor.as_slice()),
            "configuration":prefixed(pricing.configuration.as_slice()), "authority":prefixed(pricing.authority.as_slice()),
            "extension_vault":prefixed(pricing.extension_vault.as_slice()),
            "controller":prefixed(&pricing.controller),"callback":pricing.callback.map(|hash|prefixed(&hash)),
            "executables":state.code.iter().map(|cell| json!({"out_point":prefixed(cell.out_point.as_slice()),"hash":prefixed(&hash(&cell.data))})).collect::<Vec<_>>(),
            "amounts":leg.amounts,"fee_bps":quote.fees.effective_bps,
            "gross_debit":quote.fees.gross_debit,"wallet_delta":quote.fees.wallet_delta().map_err(|error| anyhow!("inventory wallet delta: {error:?}"))?,
            "limit":trade.limit,"specified":trade.specified,"checks":checks,
        });
        observed.push(actual);
    }
    ensure!(
        observed.last() == Some(&[170, 83, 999814, 999914, 5, 2, 1, 0, 10, 1]),
        "final inventory settlement disagrees with the independent line-item ledger"
    );
    Ok(observed)
}

type SettlementSuccessor = (Curve, CurveSnapshot, [u64; 10]);

fn confirm(
    node: &mut Backend,
    installed: &[&Program],
    pool: &mut Pool,
    candidate: &Candidate,
    successor: SettlementSuccessor,
    label: &str,
) -> Result<[u128; 10]> {
    let (curve, next, quote) = successor;
    let points = if candidate.observed.is_some() || candidate.recipe.is_some() {
        let prepared = match &candidate.recipe {
            Some(recipe) => recipe.prepare(node, installed, &candidate.transaction)?,
            None => bundle::prepare(&node.run_dir.join("artifacts"), installed, node, &candidate.transaction)?,
        };
        if let Some((observed, _)) = &candidate.observed {
            ensure!(
                prepared.observed_inputs.len() == observed.inputs.len()
                    && prepared
                        .observed_inputs
                        .iter()
                        .zip(&observed.inputs)
                        .all(|(actual, expected)| actual.out_point == expected.out_point
                            && actual.output == expected.output
                            && actual.data == expected.data),
                "inventory builder resolved inputs outside the admitted quote"
            );
            ensure!(observed.freshness(node)? == QuoteFreshness::Current, "inventory quote changed before signing");
        }
        match &candidate.recipe {
            Some(recipe) => recipe.submit(node, installed, prepared, &candidate.transaction, label, &BUDGET)?,
            None => bundle::submit_prepared_with_budget(node, installed, prepared, label, &BUDGET)?,
        }
    } else {
        submit_checked_with_budget(node, installed, &candidate.transaction, label, &BUDGET)?
    };
    let mut actual = [0; 10];
    for (amount, index) in actual.iter_mut().zip(ASSET_SLOTS) {
        node.refresh(&points[index])?;
        *amount = value(node, &points[index])?;
    }
    let expected_book = book(installed[0], curve, next, pool.revision + 1)?;
    ensure!(node.refresh(&points[0])?.1.as_ref() == expected_book, "confirmed inventory book differs");
    ensure!(actual == candidate.balances, "confirmed inventory balances differ from the signed quote");
    node.records.last_mut().context("missing confirmed inventory case")?["inventory_settlement"] =
        json!({"quote": quote, "asset_balances_in_slot_order": actual, "pool": prefixed(pool.identity.calc_script_hash().as_slice())});
    if let Some((observed, pricing)) = &candidate.observed {
        let effect_words = |effect| match effect {
            ExtensionAdjustment::None => [0, 0],
            ExtensionAdjustment::Charge(amount) => [amount, 0],
            ExtensionAdjustment::Rebate(amount) => [0, amount],
        };
        node.records.last_mut().context("missing live inventory quote")?["inventory_live_quote"] = json!({
            "reference": {
                "genesis": prefixed(&observed.origin.genesis),
                "block_hash": prefixed(&observed.origin.tip),
                "block_number": observed.origin.height,
                "confirmed": observed.origin.confirmed,
            },
            "book": prefixed(observed.inputs[0].out_point.as_slice()),
            "configuration": prefixed(pricing.configuration.as_slice()),
            "authority": prefixed(pricing.authority.as_slice()),
            "sold_extension_vault": prefixed(pricing.extension_vault.as_slice()),
            "bought_extension_vault": prefixed(pricing.bought_extension_vault.as_slice()),
            "controller": prefixed(&pricing.controller),
            "callback": pricing.callback.map(|hash| prefixed(&hash)),
            "before": effect_words(pricing.quote.fees.extension),
            "after": effect_words(pricing.after),
            "gross_debit": pricing.quote.fees.gross_debit,
            "wallet_output": pricing.quote.output,
        });
    }
    pool.points = points[..14].to_vec();
    pool.last_extra = points.get(14).cloned();
    pool.curve = curve;
    pool.state = next;
    pool.revision += 1;
    Ok(actual)
}

pub(super) fn run(
    node: &mut Backend,
    repository: &Path,
    cellc: &Path,
    hashes: &mut BTreeMap<String, String>,
    profile: Profile,
) -> Result<()> {
    let root = node.run_dir.join("packages/finance");
    for package in [
        "inventory-settlement",
        "inventory-curve",
        "inventory-hook",
        "inventory-share",
        "deferred-rebate",
        "minimum",
        "asset",
        "layouts",
    ] {
        copy_package(&repository.join("examples/finance").join(package), &root.join(package))?;
    }
    copy_package(&repository.join("examples/finance_math"), &node.run_dir.join("packages/finance_math"))?;
    // Freeze each executable package's environment before a dependent
    // compilation locks its manifest. The hook and Share Type are also
    // dependencies of the controller.
    for package in ["inventory-settlement", "inventory-hook", "inventory-share", "deferred-rebate", "minimum", "asset"] {
        pin_environment(&root.join(package), &node.chain, &node.genesis)?;
    }
    let artifacts = node.run_dir.join("artifacts");
    let custody = Program::compile_entry(
        &root.join("inventory-settlement"),
        "inventory-custody",
        EntrySelection::Lock("hold".into()),
        cellc,
        node,
        &artifacts,
    )?;
    let asset = Program::compile(&root.join("asset"), "inventory-asset", true, cellc, node, &artifacts)?;
    let genesis_dependencies = node.deps.clone();
    let mut reference = None;
    let routes: &[Route] = if matches!(profile, Profile::Deferred | Profile::Governed) {
        &[Route::Child, Route::Receipt]
    } else {
        &[Route::Direct, Route::Child, Route::Receipt]
    };
    for &route in routes {
        node.deps.clone_from(&genesis_dependencies);
        let programs = Programs::compile(node, &root, cellc, &custody, &asset, route, profile)?;
        for program in programs.installed(&asset, &custody) {
            hashes.insert(program.name.clone(), prefixed(&hash(program.code())));
        }
        eprintln!("[finance-node] running inventory settlement route {}", route.name());
        let balances = match profile {
            Profile::Deferred => deferred::exercise(node, &programs, &asset, &custody, route)?,
            Profile::Governed => governed::exercise(node, &programs, &asset, &custody, route)?,
            Profile::ReturnDeltas => returns::exercise(node, &programs, &asset, &custody, route, &genesis_dependencies)?,
            Profile::Shares => shares::exercise(node, &programs, &asset, &custody, route)?,
            Profile::Liquidity => liquidity::exercise(node, &programs, &asset, &custody, route)?,
            Profile::Swap => exercise(node, &programs, &asset, &custody, route)?,
        };
        if let Some(expected) = &reference {
            ensure!(&balances == expected, "inventory route changed the confirmed settlement");
        } else {
            reference = Some(balances);
        }
    }
    Ok(())
}
