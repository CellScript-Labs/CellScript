//! Wallet-funded atomic settlement across constant-product and concentrated pools.

use super::*;
use crate::{
    backend::{CELL_CAPACITY, FEE},
    checked_operation_for_programs,
    concentrated_settlement::{prepare_swap, SwapExecution, STEPS},
    operations, pool_discovery, protocol,
    protocol::SwapAmount,
    quote::{self, SwapQuote},
    recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters},
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::{
        discover, discover_split, ChainSnapshot, Costs, IndexedPool, Leg, PoolModel, RoutePlan, Search, SplitSearch, Trade,
    },
};
use cellscript_ckb_adapter::recovery::RecoverySubject;
use std::collections::{BTreeMap, BTreeSet};

#[path = "mixed_route_transaction.rs"]
mod transaction;
use transaction::materialize;
#[path = "mixed_route_campaign.rs"]
mod campaign;
pub(crate) use campaign::ORACLE as ROUTE_CAMPAIGN_ORACLE;

const SINGLE_LIMITS: Costs = Costs { fee_shannons: FEE, occupied_shannons: 500_000_000_000, witness_bytes: 4096, cycles: 12_000_000 };
const SPLIT_LIMITS: Costs = Costs { fee_shannons: FEE, occupied_shannons: 1_000_000_000_000, witness_bytes: 8192, cycles: 22_000_000 };

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MixedRouteLane {
    Single,
    SingleUnified,
    Split,
    SplitUnified,
    CampaignSplit,
    CampaignUnified,
}

impl MixedRouteLane {
    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Single, Self::SingleUnified, Self::Split, Self::SplitUnified, Self::CampaignSplit, Self::CampaignUnified]
            .into_iter()
            .find(|lane| lane.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Single => "mixed-pool-route",
            Self::SingleUnified => "mixed-pool-route-unified",
            Self::Split => "mixed-pool-split-route",
            Self::SplitUnified => "mixed-pool-split-route-unified",
            Self::CampaignSplit => "route-campaign-split",
            Self::CampaignUnified => "route-campaign-unified",
        }
    }

    fn split(self) -> bool {
        matches!(self, Self::Split | Self::SplitUnified) || self.campaign()
    }

    fn unified(self) -> bool {
        matches!(self, Self::SingleUnified | Self::SplitUnified | Self::CampaignUnified)
    }

    pub(crate) fn campaign(self) -> bool {
        matches!(self, Self::CampaignSplit | Self::CampaignUnified)
    }
}

struct Deployments<'a> {
    fixed: &'a protocol::Programs,
    range: &'a Programs,
}

impl Deployments<'_> {
    fn all(&self) -> Vec<&Program> {
        self.fixed.all().into_iter().chain(self.range.all().into_iter().skip(2)).collect()
    }

    fn select_route_dependencies(&self, node: &mut Backend) -> Result<()> {
        let scripts = [
            &self.fixed.asset,
            &self.fixed.reserve,
            &self.fixed.pool,
            self.range.state_lock.as_ref(),
            &self.range.pool,
            self.range.swap.as_ref(),
        ];
        let required = scripts
            .iter()
            .map(|program| node.code_points.get(&program.name).with_context(|| format!("{} code deployment missing", program.name)))
            .collect::<Result<BTreeSet<_>>>()?;
        let deployed = node.code_points.values().collect::<BTreeSet<_>>();
        // Retain the pinned bootstrap dependencies and the direct participants.
        node.deps.retain(|dep| !deployed.contains(&dep.out_point()) || required.contains(&dep.out_point()));
        Ok(())
    }
}

struct Pools {
    fixed: Vec<protocol::Pool>,
    range: Vec<Pool>,
}

#[derive(Clone)]
struct Holdings {
    scripts: [packed::Script; 3],
    points: [Vec<packed::OutPoint>; 3],
}

impl Holdings {
    fn slot(&self, identity: [u8; 32]) -> Result<usize> {
        self.scripts.iter().position(|asset| script_hash(asset) == identity).context("route asset is outside the wallet portfolio")
    }

    fn amount_at(&self, node: &mut Backend, key: u8, slot: usize, point: &packed::OutPoint) -> Result<u128> {
        let (cell, data) = node.refresh(point)?;
        ensure!(
            cell.lock() == node.owner(key) && cell.type_().to_opt().as_ref() == Some(&self.scripts[slot]) && data.len() == 16,
            "route funding differs from the holder's typed wallet Cell"
        );
        Ok(u128::from_le_bytes(data.as_ref().try_into()?))
    }

    fn values(&self, node: &mut Backend, key: u8) -> Result<[u128; 3]> {
        let mut amounts = [0u128; 3];
        for (slot, points) in self.points.iter().enumerate() {
            for point in points {
                let amount = self.amount_at(node, key, slot, point)?;
                amounts[slot] = amounts[slot].checked_add(amount).context("wallet asset balance exceeds u128")?;
            }
        }
        Ok(amounts)
    }
}

pub(crate) fn run(
    node: &mut Backend,
    root: &Path,
    cellc: &Path,
    code_hashes: &mut BTreeMap<String, String>,
    (lane, seed): (MixedRouteLane, u64),
) -> Result<()> {
    let fixed = protocol::Programs::compile(root, &node.run_dir, cellc, node, false)?;
    let range = Programs::compile_deployment(node, &node.run_dir.join("packages/finance"), cellc, lane.unified(), None, None)?;
    ensure!(
        fixed.asset.code() == range.asset.code() && fixed.reserve.code() == range.reserve.code(),
        "pool deployments require different asset or reserve executables"
    );
    let programs = Deployments { fixed: &fixed, range: &range };
    for program in programs.all() {
        code_hashes.insert(program.name.clone(), prefixed(&ckb_hash::blake2b_256(program.code())));
    }

    let [mut wallet, mut issuer_m, mut issuer_z] = deploy_and_fund(
        node,
        &fixed.all(),
        [(node.key_labels[0], 28), (node.key_labels[1], if lane.campaign() { 12 } else { 1 }), (node.key_labels[2], 1)],
    )?;
    deploy_code(node, &[&range.state_lock, &range.pool, &range.position], "mixed-route-pool-code")?;
    let receipts = [range.swap.as_ref()].into_iter().chain(range.funding.as_deref()).collect::<Vec<_>>();
    deploy_code(node, &receipts, "mixed-route-receipt-code")?;

    let [a, m] = protocol::issue_assets(&fixed, node, &mut wallet, &mut issuer_m)?;
    let (z, z_cell) = issue_asset(&fixed.asset, node, issuer_z.key, wallet.key, issuer_z.funding()?, "mixed-route-final-asset")?;
    let layout = fixed_cell_contracts(&range.pool.metadata)?.remove("PoolState").context("missing concentrated PoolState layout")?;
    let mut pools = Pools { fixed: Vec::new(), range: Vec::new() };
    for nonce in 807..(if lane.split() { 809 } else { 808 }) {
        pools.fixed.push(operations::initialise_with_reserves(node, &fixed, &mut wallet, [a.clone(), m.clone()], nonce, [20_000; 2])?);
    }
    let mut ordered = [(m.clone(), wallet.b.clone()), (z.clone(), z_cell)];
    ordered.sort_by_key(|(asset, _)| script_hash(asset));
    let [(asset_a, point_a), (asset_b, point_b)] = ordered;
    let key = PoolKey {
        assets: [asset_a, asset_b],
        network: node.network_domain,
        deployment: range.settlement().committed,
        fee: 30,
        fee_policy: None,
        spacing: 60,
    };
    let middle_slot = usize::from(key.assets[1] == m);
    let (first, mut funding) = open_range(
        node,
        &range,
        &mut wallet,
        key.clone(),
        [point_a, point_b],
        &layout,
        ["mixed-route-range-genesis", "mixed-route-funded-range"],
    )?;
    pools.range.push(first);
    if lane.split() {
        let (second, remaining) = open_range(
            node,
            &range,
            &mut wallet,
            key,
            funding,
            &layout,
            ["mixed-route-second-range-genesis", "mixed-route-second-funded-range"],
        )?;
        ensure!(second.identity != pools.range[0].identity, "mixed split requires distinct concentrated pool identities");
        pools.range.push(second);
        funding = remaining;
    }
    let mut book = Holdings {
        scripts: [a, m, z],
        points: [vec![wallet.a.clone()], vec![funding[middle_slot].clone()], vec![funding[1 - middle_slot].clone()]],
    };
    if lane.campaign() {
        return campaign::run(node, &programs, &mut pools, (wallet, book, issuer_m), (root, seed, middle_slot));
    }
    if lane.split() {
        split_funding(node, &programs, &mut wallet, &mut book)?;
    }
    programs.select_route_dependencies(node)?;

    let cases: &[_] = if lane.split() {
        &[
            ([0, 2], Trade::ExactInput { gross: 32, minimum_output: 16 }, "mixed-split-forward-exact-input"),
            ([2, 0], Trade::ExactOutput { output: 12, maximum_input: 32 }, "mixed-split-reverse-exact-output"),
            ([0, 2], Trade::ExactOutput { output: 8, maximum_input: 32 }, "mixed-split-forward-exact-output"),
            ([2, 0], Trade::ExactInput { gross: 27, minimum_output: 12 }, "mixed-split-reverse-exact-input"),
            ([0, 2], Trade::ExactOutput { output: 56, maximum_input: 80 }, "mixed-split-beyond-single-pool-liquidity"),
        ]
    } else {
        &[
            ([0, 2], Trade::ExactInput { gross: 11, minimum_output: 2 }, "mixed-route-forward-exact-input"),
            ([0, 2], Trade::ExactOutput { output: 4, maximum_input: 20 }, "mixed-route-forward-exact-output"),
            ([2, 0], Trade::ExactInput { gross: 10, minimum_output: 3 }, "mixed-route-reverse-exact-input"),
            ([2, 0], Trade::ExactOutput { output: 3, maximum_input: 20 }, "mixed-route-reverse-exact-output"),
        ]
    };
    for &(endpoints, trade, label) in cases {
        step(node, &programs, &mut pools, &mut wallet, &mut book, TradeCase { endpoints, trade, label }, lane.split())?;
    }
    for asset in &book.scripts {
        let supply = protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(asset)))?;
        ensure!(supply == 1_000_000, "routed asset supply differs from issuance");
    }
    Ok(())
}

fn open_range(
    node: &mut Backend,
    programs: &Programs,
    wallet: &mut Wallet,
    key: PoolKey,
    funding: [packed::OutPoint; 2],
    layout: &FixedCellContract,
    [genesis_label, position_label]: [&str; 2],
) -> Result<(Pool, [packed::OutPoint; 2])> {
    let pool = genesis_from_assets(node, programs, wallet, 0, key, funding, genesis_label)?;
    let seed = [
        pool.state.clone(),
        packed::OutPoint::new(pool.state.tx_hash(), 1),
        packed::OutPoint::new(pool.state.tx_hash(), 2),
        pool.assets[0].clone(),
        pool.assets[1].clone(),
    ];
    let live = open_position(node, programs, &pool, wallet, &seed, layout, position_label)?;
    Ok((pool, live.funding_cells))
}

fn split_funding(node: &mut Backend, programs: &Deployments<'_>, wallet: &mut Wallet, book: &mut Holdings) -> Result<()> {
    let [middle, final_asset] = [book.points[1][0].clone(), book.points[2][0].clone()];
    let mut outputs = Vec::new();
    for (slot, point) in [(1, &middle), (2, &final_asset)] {
        let total = book.amount_at(node, wallet.key, slot, point)?;
        ensure!(total >= 2, "wallet cannot prepare two funded route inputs");
        for amount in [total / 2, total - total / 2] {
            outputs.push(token_cell(&programs.fixed.asset, node, &book.scripts[slot], wallet.key, amount)?);
        }
    }
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    let inputs = [middle, final_asset, wallet.funding()?];
    let tx = node.build(&inputs, outputs, 4, vec![])?;
    let budget = CommitBudget { cycles: 5_000_000, transaction_bytes: 4096, witness_bytes: 1024 };
    let points = bundle::submit_checked_with_budget(node, &programs.all(), &tx, "mixed-split-wallet-funding", &budget)?;
    book.points[1] = points[..2].to_vec();
    book.points[2] = points[2..4].to_vec();
    Ok(())
}

#[derive(Clone, Copy)]
struct TradeCase<'a> {
    endpoints: [usize; 2],
    trade: Trade,
    label: &'a str,
}

struct PathQuote {
    legs: Vec<Leg>,
    fixed_index: usize,
    fixed_direction: quote::Direction,
    fixed_amount: SwapAmount,
    fixed_quote: SwapQuote,
    range_index: usize,
    range_predecessor: packed::OutPoint,
    range_request: Request,
    range_execution: SwapExecution,
    range_input: usize,
    range_output: usize,
}

struct Quoted {
    origin: ChainSnapshot,
    amounts: [u64; 2],
    branches: Vec<PathQuote>,
    split_search: Option<Value>,
}

impl Quoted {
    fn intermediate_required(&self) -> Result<u128> {
        self.branches.iter().try_fold(0u128, |sum, branch| {
            sum.checked_add(u128::from(branch.legs[0].amounts[1])).context("intermediate funding amount exceeds u128")
        })
    }
}

fn range_snapshot<'a>(pool: &Pool, history: &'a TickSnapshot) -> IndexedPool<'a> {
    let observed = history.balances;
    IndexedPool {
        identity: script_hash(&pool.identity),
        predecessor: history.state.clone(),
        currencies: pool.key.assets.each_ref().map(script_hash),
        model: PoolModel::Concentrated {
            state: Snapshot {
                price: observed.price,
                liquidity: observed.liquidity,
                principal: observed.principal,
                fee_inventory: observed.position_fees,
                growth: observed.growth,
            },
            ticks: &history.index,
            root: observed.root,
            limits: [MIN_PRICE, MAX_PRICE],
            fee_bps: pool.key.fee,
            step_limit: STEPS,
        },
        costs: Costs { fee_shannons: 0, occupied_shannons: 170_000_000_000, witness_bytes: 3000, cycles: 6_000_000 },
    }
}

fn quote_route(
    node: &Backend,
    market: &pool_discovery::Market,
    pools: &Pools,
    observed: Vec<TickSnapshot>,
    currencies: [[u8; 32]; 3],
    case: TradeCase<'_>,
    split: bool,
) -> Result<Quoted> {
    let [currency_in, currency_out] = case.endpoints.map(|index| currencies[index]);
    let search = Search {
        currency_in,
        currency_out,
        trade: case.trade,
        maximum_hops: 2,
        maximum_examined: 16,
        costs: SINGLE_LIMITS,
        fee_units_per_shannon: (0, 1),
    };
    let mut snapshots = market.snapshots.clone();
    snapshots.extend(pools.range.iter().zip(&observed).map(|(pool, state)| range_snapshot(pool, state)));
    let (amounts, costs, paths, split_search) = node.measure_quote("mixed-pool-route", || -> Result<_> {
        let single = discover(market.origin, &snapshots, search).map_err(|error| anyhow::anyhow!("mixed route search {error:?}"))?;
        if !split {
            let route = single.best.context("no mixed pool route satisfies the amounts")?;
            return Ok((route.amounts, route.costs, vec![route.legs], None));
        }
        let split_search = SplitSearch {
            currencies: [currency_in, currency_out],
            trade: case.trade,
            maximum_partitions: 64,
            maximum_examined: 128,
            shared_costs: Costs { fee_shannons: FEE, occupied_shannons: 90_000_000_000, witness_bytes: 1024, cycles: 2_000_000 },
            costs: SPLIT_LIMITS,
            fee_units_per_shannon: search.fee_units_per_shannon,
        };
        let split = discover_split(market.origin, &snapshots, search.maximum_hops, search.maximum_examined, split_search)
            .map_err(|error| anyhow::anyhow!("mixed split search {error:?}"))?;
        let route = split.best.context("no two disjoint mixed pool paths satisfy the amounts")?;
        let evidence = json!({
            "examined":split.examined,"sampled_partitions":split.sampled_partitions,"budget_exhausted":split.budget_exhausted,
            "path_discovery_truncated":split.path_discovery_truncated,
            "best_single_amounts":single.best.map(|single|single.amounts)
        });
        Ok((route.amounts, route.costs, Vec::from(route.paths), Some(evidence)))
    })?;
    let plan = RoutePlan { origin: market.origin, amounts, costs, paths: &paths };
    plan.validate([currency_in, currency_out], case.trade).map_err(|error| anyhow::anyhow!("mixed route plan {error:?}"))?;

    let mut observed = observed.into_iter().map(Some).collect::<Vec<_>>();
    let mut branches =
        paths.into_iter().map(|path| prepare_path(pools, &mut observed, currencies, case.trade, path)).collect::<Result<Vec<_>>>()?;
    // Keep transaction coordinates in pool creation order, independent of quote ordering.
    branches.sort_by_key(|branch| branch.fixed_index);
    Ok(Quoted { origin: market.origin, amounts, branches, split_search })
}

fn prepare_path(
    pools: &Pools,
    observed: &mut [Option<TickSnapshot>],
    currencies: [[u8; 32]; 3],
    trade: Trade,
    legs: Vec<Leg>,
) -> Result<PathQuote> {
    let [first, second] = legs.as_slice() else {
        anyhow::bail!("mixed route requires two settled legs per path");
    };
    let (fixed_leg, range_leg) = if first.tick_root.is_some() { (second, first) } else { (first, second) };
    let fixed_index = pools
        .fixed
        .iter()
        .position(|pool| script_hash(&pool.identity) == fixed_leg.pool)
        .context("route references an unobserved constant-product pool")?;
    let range_index = pools
        .range
        .iter()
        .position(|pool| script_hash(&pool.identity) == range_leg.pool)
        .context("route references an unobserved concentrated pool")?;
    let fixed_pool = &pools.fixed[fixed_index];
    let range_pool = &pools.range[range_index];
    let history = observed[range_index].take().context("mixed route repeats a concentrated predecessor")?;
    let prior = history.balances;
    ensure!(
        fixed_leg.predecessor == fixed_pool.points[0]
            && fixed_leg.tick_root.is_none()
            && range_leg.predecessor == history.state
            && range_leg.tick_root == Some(prior.root),
        "mixed route changed a pool predecessor or tick root"
    );
    let direction = |assets: &[packed::Script; 2], leg: &Leg| -> Result<usize> {
        let [a, b] = assets.each_ref().map(script_hash);
        match leg.currencies {
            pair if pair == [a, b] => Ok(0),
            pair if pair == [b, a] => Ok(1),
            _ => anyhow::bail!("route leg currencies differ from its pool"),
        }
    };
    let exact_input = matches!(trade, Trade::ExactInput { .. });
    let [input, output] = fixed_leg.amounts.map(u128::from);
    let fixed_direction =
        if direction(&fixed_pool.assets, fixed_leg)? == 0 { quote::Direction::AForB } else { quote::Direction::BForA };
    let (fixed_amount, fixed_quote) = if exact_input {
        (
            SwapAmount::ExactInput { gross: input, minimum_output: output },
            quote::swap_exact_in(fixed_pool.state, fixed_direction, input, output)?,
        )
    } else {
        (
            SwapAmount::ExactOutput { output, maximum_input: input },
            quote::swap_exact_out(fixed_pool.state, fixed_direction, output, input)?,
        )
    };
    ensure!([fixed_quote.amount_in, fixed_quote.amount_out] == [input, output], "constant-product quote changed during preparation");

    let [input, output] = range_leg.amounts;
    let slot = direction(&range_pool.key.assets, range_leg)?;
    let range_request = Request {
        direction: if slot == 0 { Direction::AToB } else { Direction::BToA },
        amount: if exact_input {
            Amount::ExactInput { gross: input, minimum_output: output }
        } else {
            Amount::ExactOutput { output, maximum_input: input }
        },
        price_limit: [MIN_PRICE, MAX_PRICE][slot],
        fee_bps: range_pool.key.fee,
        step_limit: STEPS,
    };
    let range_execution = prepare_swap(range_leg.pool, prior, history.index, range_request)
        .context("cannot construct the range swap proof for the quoted leg")?;
    ensure!([range_execution.input, range_execution.output] == [input, output], "concentrated quote changed during preparation");
    let [range_input, range_output] = range_leg
        .currencies
        .map(|currency| currencies.iter().position(|candidate| *candidate == currency).context("missing routed wallet asset"));
    Ok(PathQuote {
        fixed_index,
        range_index,
        fixed_direction,
        fixed_amount,
        fixed_quote,
        range_request,
        range_execution,
        range_predecessor: range_leg.predecessor.clone(),
        range_input: range_input?,
        range_output: range_output?,
        legs,
    })
}

fn observe_quote(
    node: &mut Backend,
    programs: &Deployments<'_>,
    pools: &mut Pools,
    book: &Holdings,
    case: TradeCase<'_>,
    split: bool,
) -> Result<(pool_discovery::Market, Vec<crate::concentrated_tick_history::cache::TickCacheRecovery>, Quoted)> {
    let market = pool_discovery::observe(node, programs.fixed, &mut pools.fixed)?;
    let reference = BlockRef { hash: market.origin.tip, height: market.origin.height };
    let (observed, recovery) = pools
        .range
        .iter()
        .map(|pool| observe_cached_ticks(node, programs.range, pool, reference).map(|result| (result.snapshot, result.recovery)))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .unzip();
    let quote = quote_route(node, &market, pools, observed, book.scripts.each_ref().map(script_hash), case, split)?;
    Ok((market, recovery, quote))
}

fn step(
    node: &mut Backend,
    programs: &Deployments<'_>,
    pools: &mut Pools,
    wallet: &mut Wallet,
    book: &mut Holdings,
    case: TradeCase<'_>,
    split: bool,
) -> Result<()> {
    let (market, checkpoint_recovery, quote) = observe_quote(node, programs, pools, book, case, split)?;
    let reference = BlockRef { hash: market.origin.tip, height: market.origin.height };
    if case.label == "mixed-split-beyond-single-pool-liquidity" {
        ensure!(
            quote.split_search.as_ref().and_then(|search| search.get("best_single_amounts")) == Some(&Value::Null),
            "liquidity fixture still has an admissible single path"
        );
    }
    let opening = book.values(node, wallet.key)?;
    if case.label == if split { "mixed-split-forward-exact-input" } else { "mixed-route-forward-exact-input" } {
        let mut unfunded = book.clone();
        if split {
            unfunded.points[1].truncate(1);
            ensure!(
                unfunded.values(node, wallet.key)?[1] >= quote.intermediate_required()?,
                "missing-input test requires sufficient total intermediate funds in one Cell"
            );
        } else {
            unfunded.points[1].clear();
        }
        let error = materialize(node, programs, pools, wallet, &unfunded, &quote).err().context("unfunded route was materialized")?;
        let (name, reason) = if split {
            ("mixed-split-repeated-funding-input", "requires a distinct wallet funding Cell")
        } else {
            ("mixed-route-missing-intermediate-funding", "requires wallet funding of the intermediate asset")
        };
        ensure!(error.to_string().contains(reason), "unfunded route refused for a different reason {error:#}");
        node.records.push(json!({"case":name,"status":"builder-rejected","signed":false}));
    }
    let candidate = materialize(node, programs, pools, wallet, book, &quote)?;
    let all = programs.all();
    let prepared = candidate.recipe.prepare(node, &all, &candidate.reference)?;
    let freshness = observe_freshness(&node.rpc, quote.origin, &prepared.observed_inputs)?;
    ensure!(freshness == QuoteFreshness::Current, "mixed route changed before signing {freshness:?}");
    let [input, output] = case.endpoints;
    let (maximum, minimum) = match case.trade {
        Trade::ExactInput { gross, minimum_output } => (gross, minimum_output),
        Trade::ExactOutput { output, maximum_input } => (maximum_input, output),
    };
    let bound = |slot: usize, amount: u64| AssetAmountBound {
        asset: book.scripts[slot].clone(),
        encoding: AmountEncoding::U128Le,
        amount: u128::from(amount),
    };
    let owner = node.owner(wallet.key);
    let limits = if split { SPLIT_LIMITS } else { SINGLE_LIMITS };
    let subjects = quote
        .branches
        .iter()
        .flat_map(|path| {
            let fixed = &pools.fixed[path.fixed_index];
            let range = &pools.range[path.range_index];
            [
                RecoverySubject::Type(fixed.identity.clone()),
                RecoverySubject::Type(range.identity.clone()),
                RecoverySubject::Lock(fixed.controller.clone()),
            ]
        })
        .collect();
    let mut intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: H256::from(ckb_hash::blake2b_256([case.label.as_bytes(), prepared.transaction.hash().as_slice()].concat())),
        operation: case.label.into(),
        owner: owner.clone(),
        recipient: owner,
        debits: (0..3).map(|slot| bound(slot, if slot == input { maximum } else { 0 })).collect(),
        credits: vec![bound(output, minimum)],
        subjects,
        maximum_fee_shannons: FEE,
        maximum_capacity_debit_shannons: (quote.branches.len() as u64 + 2) * CELL_CAPACITY + FEE,
        maximum_occupied_capacity_shannons: limits.occupied_shannons,
    })?;
    for path in &candidate.paths {
        let (output, data) = &candidate.expected_outputs[path.receipt_output];
        intent = intent.with_exact_owner_output(output.clone(), data)?;
    }
    let points = checked_operation_for_programs(
        node,
        &all,
        &prepared,
        intent,
        case.label,
        Some(CommitBudget {
            cycles: limits.cycles,
            transaction_bytes: if split { 24_576 } else { 12_288 },
            witness_bytes: limits.witness_bytes as usize,
        }),
        Some(&candidate.reference),
    )?;
    candidate.recipe.record_settlement(node, prepared.report["offline_report"]["bundle_hash"].clone())?;
    ensure!(wallet.funding()? == candidate.capacity_funding, "mixed route spent a different capacity input");
    ensure!(points.len() == candidate.expected_outputs.len() + 1, "confirmed route output count differs");
    for (point, expected) in points.iter().zip(&candidate.expected_outputs) {
        ensure!(node.refresh(point)? == *expected, "confirmed mixed-route output differs from its bound projection");
    }
    let mut wallet_points = std::array::from_fn(|_| Vec::new());
    for (output, slot) in candidate.wallet_outputs {
        wallet_points[slot].push(points[output].clone());
    }
    book.points = wallet_points;
    ensure!(
        book.values(node, wallet.key)? == candidate.closing && candidate.closing[1] == opening[1],
        "committed route changed the middle balance or missed the quoted wallet settlement"
    );
    let tip = current_tip(node)?;
    let mut settlements = Vec::new();
    for (path, coordinates) in quote.branches.iter().zip(candidate.paths) {
        let fixed = &mut pools.fixed[path.fixed_index];
        let range = &pools.range[path.range_index];
        fixed.points = points[coordinates.fixed_output..coordinates.fixed_output + 3].to_vec();
        fixed.state = path.fixed_quote.next;
        fixed.revision += 1;
        let CachedTickSnapshot { snapshot: after, recovery: successor_recovery } =
            observe_cached_ticks(node, programs.range, range, tip)?;
        ensure!(
            after.state == points[coordinates.range_output] && after.balances == path.range_execution.successor,
            "range replay differs from the quoted successor"
        );
        settlements.push(json!({
            "legs":path.legs.iter().map(|leg| json!({"pool":prefixed(&leg.pool),"predecessor":prefixed(leg.predecessor.as_slice()),
                "amounts":leg.amounts,"currencies":leg.currencies.map(|hash|prefixed(&hash)),"tick_root":leg.tick_root.map(|hash|prefixed(&hash))})).collect::<Vec<_>>(),
            "crossings":path.range_execution.crossings,
            "range_funding":{"out_point":prefixed(coordinates.payment.as_slice()),"asset":prefixed(&script_hash(&book.scripts[path.range_input])),
                "value":coordinates.amount.to_string(),"gross_input":path.range_execution.input},
            "constant_product_successor":{"reserves":[fixed.state.reserve_a.to_string(),fixed.state.reserve_b.to_string()],
                "lp_supply":fixed.state.total_lp.to_string(),"fee_bps":fixed.state.fee_bps,"revision":fixed.revision},
            "concentrated_successor":{"price":after.balances.price.to_string(),"tick":after.balances.tick,"liquidity":after.balances.liquidity,
                "principal":after.balances.principal.map(|value|value.to_string()),"fee_inventory":after.balances.position_fees.map(|value|value.to_string()),
                "fee_growth":after.balances.growth.map(|value|value.to_string()),"surplus":after.balances.surplus.map(|value|value.to_string()),
                "revision":after.balances.revision},
            "tick_successor":prefixed(&after.balances.root),
            "checkpoint_recovery":checkpoint_recovery[path.range_index],
            "successor_checkpoint_recovery":successor_recovery,
        }));
    }
    let mut report = json!({
        "amounts":quote.amounts,"maximum_input":maximum,"minimum_output":minimum,
        "reference_block":{"hash":prefixed(&reference.hash),"height":reference.height},
        "wallet_before":opening.map(|amount|amount.to_string()),"wallet_after":candidate.closing.map(|amount|amount.to_string()),
        "intermediate_required":u64::try_from(quote.intermediate_required()?)?,
        "fresh_input_count":prepared.observed_inputs.len(),"fee_shannons":FEE,
    });
    let record = node.records.last_mut().context("missing mixed-route commitment")?;
    record["fixed_pool_index_recovery"] = json!(market.index_recovery);
    if let Some(search) = quote.split_search {
        report["paths"] = json!(settlements);
        report["search"] = search;
        record["mixed_split_route"] = report;
    } else {
        let path = settlements.first().and_then(Value::as_object).context("missing single-path settlement report")?;
        report.as_object_mut().context("missing mixed-route report object")?.extend(path.clone());
        record["mixed_route"] = report;
    }
    Ok(())
}
