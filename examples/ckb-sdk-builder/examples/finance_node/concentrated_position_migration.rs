use super::*;
use crate::{
    backend::{CELL_CAPACITY, FEE},
    concentrated_position_migration::{migration_receipt_fields, quote, Order, Quote, QuoteError, Rebalance, Snapshot, ORDER_BYTES},
    concentrated_range_settlement::funding_receipt_fields,
    concentrated_settlement::receipt_script,
    protocol::{sum_amounts, type_id_for_output},
    recipe_builder::Candidate,
};
use cellscript::{ckb_blake2b256, runtime_errors::CellScriptRuntimeError};
use ckb_types::core::Capacity;
use std::collections::BTreeMap;

#[path = "concentrated_migration_campaign.rs"]
mod campaign;
#[path = "concentrated_migration_recipe.rs"]
mod recipe;
pub(crate) use campaign::ORACLE as MIGRATION_CAMPAIGN_ORACLE;

const BUDGET: CommitBudget = CommitBudget { cycles: 6_000_000, transaction_bytes: 12_288, witness_bytes: 4_096 };
const SWAP_BUDGET: CommitBudget = CommitBudget { cycles: 12_000_000, transaction_bytes: 16_384, witness_bytes: 8_192 };

#[derive(Clone, Copy, Default)]
pub(crate) enum MigrationDispatch {
    #[default]
    Single,
    Tagged,
}

impl MigrationDispatch {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Tagged => "tagged",
        }
    }

    pub(super) fn selection(self, side: &str) -> EntrySelection {
        match self {
            Self::Single => EntrySelection::Action(side.into()),
            Self::Tagged => EntrySelection::Artifact(format!("tagged-position-{side}")),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MigrationLane {
    Skip,
    Split,
    Unified,
    CampaignSplit,
    CampaignUnified,
}

impl MigrationLane {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Skip => "concentrated-position-migration",
            Self::Split => "concentrated-position-migration-split",
            Self::Unified => "concentrated-position-migration-unified",
            Self::CampaignSplit => "migration-campaign-split",
            Self::CampaignUnified => "migration-campaign-unified",
        }
    }

    pub(crate) fn campaign(self) -> bool {
        matches!(self, Self::CampaignSplit | Self::CampaignUnified)
    }
}

pub(super) fn position_witness(
    program: &Program,
    script: &packed::Script,
    migration: Option<(&str, &[u8; ORDER_BYTES])>,
) -> Result<packed::WitnessArgs> {
    let coords = [Arg::U64(0), Arg::U64(0)];
    if program.metadata.runtime.policy_artifact.is_some() {
        return match migration {
            Some((action, order)) => program.policy_witness(script, action, &[Arg::Bytes(order.to_vec())]),
            None => program.policy_witness(script, "operate", &coords),
        };
    }
    let order = migration.map(|(_, order)| order);
    let [input, output] = coords;
    program.witness(&[
        input,
        output,
        Arg::U64(u64::from(order.is_some())),
        Arg::Bytes(order.copied().unwrap_or([0; ORDER_BYTES]).into()),
    ])
}

fn compile_opt_in(
    node: &Backend,
    root: &Path,
    cellc: &Path,
    minimum: &Program,
    permit: &packed::Script,
    deployment: (&str, MigrationLane, MigrationDispatch, Option<&Programs>),
) -> Result<Programs> {
    let (entry, lane, dispatch, shared) = deployment;
    let packages = node.run_dir.join("packages").join(format!("concentrated-migration-{entry}"));
    let finance = packages.join("finance");
    copy_package(&root.join("examples/finance"), &finance)?;
    copy_package(&root.join("examples/finance_math"), &packages.join("finance_math"))?;
    let literal = |bytes: &[u8]| bytes.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
    fs::write(
        finance.join("concentrated-migration-deployment/src/lib.cell"),
        format!(
            "module finance_concentrated_migration_deployment;\n\
             public fn migration_genesis() -> Hash {{ return Hash::from_bytes(b\"{}\"); }}\n\
             public fn migration_permit_type() -> Hash {{ return Hash::from_bytes(b\"{}\"); }}\n\
             public fn migration_immutable_lock() -> Hash {{ return Hash::from_bytes(b\"{}\"); }}\n",
            literal(&node.network_domain),
            literal(permit.calc_script_hash().as_slice()),
            literal(minimum.script(&[]).code_hash().as_slice())
        ),
    )?;
    let unified = matches!(lane, MigrationLane::Unified | MigrationLane::CampaignUnified);
    Programs::compile_deployment(node, &finance, cellc, unified, Some((entry, dispatch)), shared)
}

struct Leg<'a> {
    programs: &'a Programs,
    pool: Pool,
    position: LivePosition,
}

impl<'a> Leg<'a> {
    fn open(
        node: &mut Backend,
        programs: &'a Programs,
        wallet: &mut Wallet,
        key: PoolKey,
        funds: [packed::OutPoint; 2],
    ) -> Result<Self> {
        let pool = genesis_from_assets(node, programs, wallet, 0, key, funds, "position-migration-pool-genesis")?;
        let reserves = [1, 2].map(|index| packed::OutPoint::new(pool.state.tx_hash(), index));
        let idle = [&pool.state, &reserves[0], &reserves[1], &pool.assets[0], &pool.assets[1]].map(Clone::clone);
        let layout = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing pool state layout")?;
        let position = open_position(node, programs, &pool, wallet, &idle, &layout, "position-migration-open-position")?;
        Ok(Self { programs, pool, position })
    }

    fn snapshot(&self, node: &mut Backend) -> Result<Snapshot<'_>> {
        let state = observe_ticks(node, self.programs, &self.pool, current_tip(node)?, TickRead::Cold)?;
        ensure!(
            state.state == self.position.cells[0] && state.balances == self.position.balances,
            "migration must use the confirmed pool and tick state"
        );
        for point in &self.position.cells {
            node.refresh(point)?;
        }
        let (cell, data) = node.refresh(&self.position.cells[3])?;
        let expected =
            self.programs.position.data("PositionState", &self.position.position.fields_with_fees(self.position.account))?;
        ensure!(
            cell.type_().to_opt().as_ref() == Some(&self.position.script)
                && script_hash(&cell.lock()) == self.position.position.owner
                && data.as_ref() == expected,
            "migration Position does not match its live bytes and owner"
        );
        Ok(Snapshot {
            key: &self.pool.key,
            pool: &self.pool.identity,
            position: &self.position.script,
            predecessors: [state.state, self.position.cells[3].clone()],
            funding: PositionFunding { opening: self.position.position, account: self.position.account },
            balances: state.balances,
            ticks: state.index,
        })
    }

    fn donate(&mut self, node: &mut Backend, wallet: &mut Wallet, donated: [u64; 2], label: &str) -> Result<()> {
        let prior = self.position.balances;
        let change = quote_donation(prior.growth, prior.liquidity, donated).context("invalid migration donation")?;
        let next = PoolBalances {
            growth: change.growth,
            position_fees: std::array::from_fn(|asset| prior.position_fees[asset] + u128::from(change.position_inventory[asset])),
            revision: prior.revision + 1,
            ..prior
        };
        let mut outputs = pool_cells(self.programs, &self.pool, next)?;
        for (index, amount) in donated.into_iter().enumerate() {
            let available = value(node, &self.position.funding_cells[index])?;
            outputs.push(token_cell(
                &self.programs.asset,
                node,
                &self.pool.key.assets[index],
                wallet.key,
                available.checked_sub(u128::from(amount)).context("insufficient donation balance")?,
            )?);
        }
        outputs.push(cell(node.owner(wallet.key), None, vec![]));
        let funding = wallet.funding()?;
        let inputs =
            self.position.cells[..3].iter().chain(&self.position.funding_cells).chain([&funding]).cloned().collect::<Vec<_>>();
        let tx = node.build(&inputs, outputs, 5, vec![self.programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])?])?;
        let points = bundle::submit_checked_with_budget(node, &self.programs.all(), &tx, label, &BUDGET)?;
        self.position.cells[..3].clone_from_slice(&points[..3]);
        self.position.funding_cells = [points[3].clone(), points[4].clone()];
        self.position.balances = next;
        Ok(())
    }

    fn apply(
        &mut self,
        node: &mut Backend,
        points: &[packed::OutPoint],
        result: crate::concentrated_range_settlement::FundingExecution,
        expected: TickIndex,
    ) -> Result<()> {
        self.position.cells.clone_from_slice(points);
        self.position.position = result.position.opening;
        self.position.account = result.position.account;
        self.position.balances = result.balances;
        let live = self.snapshot(node)?;
        ensure!(
            live.ticks.root_hash() == expected.root_hash() && live.ticks.initialized().eq(expected.initialized()),
            "confirmed migration differs from the SDK tick settlement"
        );
        Ok(())
    }
}

fn plan(node: &mut Backend, legs: [&Leg<'_>; 2], order: Order) -> Result<Quote> {
    let [source, target] = legs;
    quote(order, [source.snapshot(node)?, target.snapshot(node)?])
        .map_err(|error| anyhow::anyhow!("concentrated Position migration quote: {error:?}"))
}

fn with_occupied_capacity((output, data): Cell) -> Result<Cell> {
    let occupied = output.occupied_capacity(Capacity::bytes(data.len())?)?.as_u64();
    Ok((output.as_builder().capacity(occupied).build(), data))
}

struct MigrationCells<'a> {
    legs: [Vec<Cell>; 2],
    receipts: Vec<(&'a Program, Cell)>,
    refunds: Vec<Cell>,
    change: Cell,
}

fn migration_cells<'a>(node: &Backend, owner: u8, legs: [&Leg<'a>; 2], order: Order, quote: &Quote) -> Result<MigrationCells<'a>> {
    let owner_lock = node.owner(owner);
    let successor = |leg: &Leg<'_>, result: &crate::concentrated_range_settlement::FundingExecution| -> Result<Vec<Cell>> {
        let mut outputs = pool_cells(leg.programs, &leg.pool, result.balances)?;
        outputs.push(cell(
            owner_lock.clone(),
            Some(leg.position.script.clone()),
            leg.programs.position.data("PositionState", &result.position.opening.fields_with_fees(result.position.account))?,
        ));
        Ok(outputs)
    };
    let [source, destination] = legs;
    let legs = [successor(source, &quote.withdrawal)?, successor(destination, &quote.deposit)?];
    let programs = destination.programs;
    let mut receipts = Vec::new();
    if quote.rebalance.is_some() {
        let settlement = programs.settlement();
        let fields =
            migration_receipt_fields(order, destination.pool.key.fee, settlement.funding, ckb_blake2b256(programs.swap.code()))
                .context("selected migration receipt has no swap")?;
        receipts.push((
            programs.swap.as_ref(),
            with_occupied_capacity(cell(
                owner_lock.clone(),
                Some(receipt_script(order.pools[1], &destination.position.cells[0], programs.swap.script(&[]).code_hash())),
                programs.swap.data("RangeSwapReceipt", &fields)?,
            ))?,
        ));
        if let Some(funding) = &programs.funding {
            receipts.push((
                funding.as_ref(),
                with_occupied_capacity(cell(
                    owner_lock.clone(),
                    Some(receipt_script(order.pools[1], &destination.position.cells[0], funding.script(&[]).code_hash())),
                    funding.data("RangeFundingReceipt", &funding_receipt_fields(order.pools[1], order.owner, settlement.base))?,
                ))?,
            ));
        }
    }
    let mut refunds = Vec::new();
    for (index, amount) in quote.refund.into_iter().enumerate() {
        let refund = if amount == 0 {
            cell(owner_lock.clone(), None, vec![])
        } else {
            token_cell(&source.programs.asset, node, &source.pool.key.assets[index], owner, amount)?
        };
        refunds.push(with_occupied_capacity(refund)?);
    }
    let encoded = order.encode().context("invalid signed migration command")?;
    let change = cell(owner_lock, None, ckb_blake2b256(&encoded).to_vec());
    Ok(MigrationCells { legs, receipts, refunds, change })
}

fn pool_witness(program: &Program, coords: [Arg; 2], proof: Option<Vec<u8>>) -> Result<packed::WitnessArgs> {
    let witness = program.witness(&coords)?;
    let Some(proof) = proof else { return Ok(witness) };
    Ok(witness.as_builder().output_type(Some(Bytes::from(proof)).pack()).build())
}

fn build_reference(
    node: &Backend,
    legs: [&Leg<'_>; 2],
    order: Order,
    quote: &Quote,
    fee: &packed::OutPoint,
    cells: &MigrationCells<'_>,
) -> Result<TransactionView> {
    let mut outputs = cells.legs.iter().flatten().cloned().collect::<Vec<_>>();
    let mut witnesses = Vec::new();
    let encoded = order.encode().context("invalid signed migration command")?;
    for (index, (leg, result)) in legs.into_iter().zip([&quote.withdrawal, &quote.deposit]).enumerate() {
        let coords = [Arg::U64((index * 4) as u64), Arg::U64((index * 4) as u64)];
        let proof = (index == 0 || quote.rebalance.is_none()).then(|| result.update.position_funding_proof().to_vec());
        witnesses.push(pool_witness(&leg.programs.pool, coords, proof)?);
        witnesses.extend([packed::WitnessArgs::default(), packed::WitnessArgs::default()]);
        let action = if index == 0 { "migrate_export" } else { "migrate_import" };
        witnesses.push(position_witness(&leg.programs.position, &leg.position.script, Some((action, &encoded)))?);
    }
    for (program, receipt) in &cells.receipts {
        outputs.push(receipt.clone());
        witnesses.push(program.witness(&[Arg::U64(4), Arg::U64(4)])?);
    }
    outputs.extend(cells.refunds.iter().cloned());
    let change = outputs.len();
    outputs.push(cells.change.clone());
    if let Some(tape) = quote.destination_tape(order, legs[1].pool.key.fee) {
        witnesses.resize(outputs.len() + 4, packed::WitnessArgs::default());
        witnesses.push(packed::WitnessArgs::new_builder().output_type(Some(Bytes::from(tape)).pack()).build());
    }
    let inputs = legs.into_iter().flat_map(|leg| leg.position.cells.iter()).chain([fee]).cloned().collect::<Vec<_>>();
    node.build(&inputs, outputs, change, witnesses)
}

struct MigrationTransaction {
    recipe: Candidate,
    reference: TransactionView,
}

impl MigrationTransaction {
    fn prepare(&self, node: &Backend, installed: &[&Program]) -> Result<bundle::Prepared> {
        self.recipe.prepare(node, installed, &self.reference)
    }
}

fn build(
    node: &Backend,
    owner: u8,
    legs: [&Leg<'_>; 2],
    order: Order,
    quote: &Quote,
    fee: &packed::OutPoint,
) -> Result<MigrationTransaction> {
    let cells = migration_cells(node, owner, legs, order, quote)?;
    let reference = build_reference(node, legs, order, quote, fee, &cells)?;
    let recipe = recipe::compose(node, legs, order, quote, fee.clone(), cells)?;
    Ok(MigrationTransaction { recipe, reference })
}

fn confirm(
    node: &mut Backend,
    installed: &[&Program],
    legs: [&mut Leg<'_>; 2],
    tx: &MigrationTransaction,
    quote: Quote,
    label: &str,
) -> Result<()> {
    let budget = if quote.rebalance.is_some() { &SWAP_BUDGET } else { &BUDGET };
    let prepared = tx.prepare(node, installed)?;
    let points = tx.recipe.submit(node, installed, prepared, &tx.reference, label, budget)?;
    let swap = quote.rebalance.map(|swap| swap.amounts);
    let results = [quote.withdrawal, quote.deposit];
    let mut values = json!({
        "withdrawn_principal":results[0].principal,"funded_principal":results[1].principal,"refund":quote.refund,
        "liquidity_after":results.each_ref().map(|leg| leg.position.opening.liquidity),
        "fees_retained_in_source":results[0].position.account.owed,
        "fractional_carry_in_source":results[0].position.account.fraction,
    });
    if let Some(amounts) = swap {
        values["swap_gross_input_and_output"] = json!(amounts);
    }
    for (index, ((leg, result), ticks)) in legs.into_iter().zip(results).zip(quote.tick_successors).enumerate() {
        leg.apply(node, &points[index * 4..index * 4 + 4], result, ticks)?;
    }
    node.records.last_mut().context("missing settlement record")?["position_migration"] = values;
    Ok(())
}

pub(crate) fn run(
    node: &mut Backend,
    root: &Path,
    cellc: &Path,
    elf_hashes: &mut BTreeMap<String, String>,
    (lane, dispatch, seed): (MigrationLane, MigrationDispatch, u64),
) -> Result<()> {
    let packages = node.run_dir.join("packages/minimum");
    copy_package(&root.join("examples/finance/minimum"), &packages)?;
    let minimum = Program::compile(&packages, "minimum", false, cellc, node, &node.run_dir.join("artifacts"))?;
    let funding =
        [(node.key_labels[0], if lane.campaign() { 26 } else { 23 }), (node.key_labels[1], if lane.campaign() { 5 } else { 3 })];
    let [mut owner, mut issuer] = deploy_and_fund(node, &[&minimum], funding)?;
    let permit_funding = owner.funding()?;
    let permit = type_id_for_output(&permit_funding, 0);
    let source = compile_opt_in(node, root, cellc, &minimum, &permit, ("export", lane, dispatch, None))?;
    let target = compile_opt_in(node, root, cellc, &minimum, &permit, ("import", lane, dispatch, Some(&source)))?;
    ensure!(
        source.pool.code() != target.pool.code() && source.position.code() != target.position.code(),
        "expected distinct deployments"
    );
    let mut installed = source.all();
    installed.extend([&target.pool, &target.position]);
    let shared = [source.asset.as_ref(), source.reserve.as_ref(), source.state_lock.as_ref(), source.swap.as_ref()]
        .into_iter()
        .chain(source.funding.as_deref())
        .collect::<Vec<_>>();
    deploy_code(node, &shared, "deploy-concentrated-position-migration-shared-code")?;
    deploy_code(node, &[&source.pool, &source.position], "deploy-concentrated-position-export-policy")?;
    deploy_code(node, &[&target.pool, &target.position], "deploy-concentrated-position-import-policy")?;
    installed.push(&minimum);
    for program in &installed {
        elf_hashes.insert(program.name.clone(), prefixed(&ckb_hash::blake2b_256(program.code())));
    }

    let a = issue_asset(&source.asset, node, owner.key, owner.key, owner.funding()?, "position-migration-token-a-issuance")?;
    let b = issue_asset(&source.asset, node, issuer.key, owner.key, issuer.funding()?, "position-migration-token-b-issuance")?;
    let mut issued = [a, b];
    issued.sort_by_key(|(asset, _)| script_hash(asset));
    let [(a, a_point), (b, b_point)] = issued;
    let assets = [a, b];
    let mut outputs = Vec::new();
    for _ in 0..2 {
        for asset in &assets {
            outputs.push(token_cell(&source.asset, node, asset, owner.key, if lane.campaign() { 490_000 } else { 500_000 })?);
        }
    }
    if lane.campaign() {
        for asset in &assets {
            outputs.push(token_cell(&source.asset, node, asset, issuer.key, 20_000)?);
        }
    }
    let change = outputs.len();
    outputs.push(cell(node.owner(owner.key), None, vec![]));
    let split = node.build(&[a_point, b_point, owner.funding()?], outputs, change, vec![])?;
    let points = bundle::submit_checked_with_budget(node, &installed, &split, "position-migration-shared-wallet-assets", &BUDGET)?;
    let key = |programs: &Programs, fee, spacing| PoolKey {
        assets: assets.clone(),
        network: node.network_domain,
        deployment: programs.settlement().committed,
        fee,
        fee_policy: None,
        spacing,
    };
    let source_key = key(&source, 30, 120);
    let target_key = key(&target, 45, 60);
    let mut first = Leg::open(node, &source, &mut owner, source_key, [points[0].clone(), points[1].clone()])?;
    let mut second = Leg::open(node, &target, &mut owner, target_key, [points[2].clone(), points[3].clone()])?;
    if lane.campaign() {
        [issuer.a, issuer.b] = [points[4].clone(), points[5].clone()];
        let authorization = campaign::Authorization { minimum: &minimum, funding: permit_funding, permit };
        return campaign::run(node, &installed, [first, second], [owner, issuer], authorization, (root, seed));
    }
    first.donate(node, &mut owner, [61, 31], "position-migration-active-donation")?;
    let deposit = 1_200;
    let state = second.position.balances;
    let [lower, upper] = second.position.position.boundaries;
    let bounds = [
        range::price_at_tick(lower).context("invalid destination lower tick")?,
        range::price_at_tick(upper).context("invalid destination upper tick")?,
    ];
    let limits = quote_principal(bounds, state.price, deposit, FundingChange::Add).context("deposit bounds")?;
    let rebalance = (lane != MigrationLane::Skip).then_some(Rebalance {
        direction: Direction::AToB,
        amount: Amount::ExactInput { gross: 5, minimum_output: 2 },
        price_limit: bounds[0],
        step_limit: 2,
    });
    let order = Order {
        genesis: node.network_domain,
        pools: [script_hash(&first.pool.identity), script_hash(&second.pool.identity)],
        positions: [script_hash(&first.position.script), script_hash(&second.position.script)],
        owner: script_hash(&node.owner(owner.key)),
        policy_type: script_hash(&permit),
        policy_dep_index: node.deps.len().try_into()?,
        withdraw: 2_200,
        deposit,
        minimum_withdrawal: [1, 1],
        maximum_deposit: if rebalance.is_some() { limits.map(|limit| limit + 3) } else { limits },
        maximum_fee: FEE,
        maximum_capacity_debit: CELL_CAPACITY,
        rebalance,
    };
    let data = order.permit_bytes().to_vec();
    let lock = minimum.script(&[]);
    let lookalike = type_id_for_output(&permit_funding, 1);
    let permit_tx = node.build(
        &[permit_funding],
        vec![
            cell(lock.clone(), Some(permit), data.clone()),
            cell(lock, Some(lookalike), data),
            cell(node.owner(owner.key), None, vec![]),
        ],
        2,
        vec![],
    )?;
    let permits = node.commit(&node.sign(&permit_tx)?, "publish-concentrated-migration-policy-and-lookalike")?;
    let dep = |point: &packed::OutPoint| packed::CellDep::new_builder().out_point(point.clone()).build();
    node.deps.push(dep(&permits[0]));

    let fee = owner.funding()?;
    let original = plan(node, [&first, &second], order)?;
    let staged = build(node, owner.key, [&first, &second], order, &original, &fee)?;
    let ready = staged.prepare(node, &installed)?;
    let candidate = &staged.reference;
    let (signed, _) = Candidate::sign_compared(node, &installed, &ready, candidate)?;
    let original_preflight =
        CkbSdkAcceptance::new(&node.rpc).test_tx_pool_accept(&signed).context("original concentrated migration preflight")?;
    let auth = [&source.position, &target.position];
    let runtime_error = CellScriptRuntimeError::AssertionFailed as i64;
    let without = node.deps[..node.deps.len() - 1].to_vec();
    for (label, replacement) in
        [("position-migration-missing-permit", None), ("position-migration-lookalike-permit", Some(&permits[1]))]
    {
        let deps = without.iter().cloned().chain(replacement.map(dep)).collect::<Vec<_>>();
        let rejected = candidate.as_advanced_builder().set_cell_deps(deps).build();
        node.reject_one_of(&rejected, &auth, label, runtime_error)?;
    }
    let excess_fee = Order { maximum_fee: FEE - 1, ..order };
    let rejected = build(node, owner.key, [&first, &second], excess_fee, &original, &fee)?;
    node.reject_one_of(&rejected.reference, &auth, "position-migration-exceeds-fee-limit", runtime_error)?;
    let mut redirected = candidate.outputs().into_iter().collect::<Vec<_>>();
    let refund = redirected.len() - 3;
    redirected[refund] = redirected[refund].clone().as_builder().lock(node.owner(issuer.key)).build();
    let rejected = candidate.as_advanced_builder().set_outputs(redirected).build();
    let role_error = CellScriptRuntimeError::ScriptRoleMismatch as i64;
    let receipt = [target.swap.as_ref()];
    let refund_verifiers: &[&Program] = if rebalance.is_some() { &receipt } else { &auth };
    node.reject_one_of(&rejected, refund_verifiers, "position-migration-redirects-refund", role_error)?;
    if let Some(rebalance) = rebalance {
        // Keep the original trade and funding proof while signing a valid command whose payout floor is one unit higher.
        let payout = original.rebalance.as_ref().context("missing selected migration swap")?.amounts[1];
        let impossible = Order {
            rebalance: Some(Rebalance { amount: Amount::ExactInput { gross: 5, minimum_output: payout + 1 }, ..rebalance }),
            ..order
        };
        ensure!(
            matches!(quote(impossible, [first.snapshot(node)?, second.snapshot(node)?]), Err(QuoteError::Rebalance)),
            "SDK produced a plan for the failing selected swap"
        );
        let rejected = build(node, owner.key, [&first, &second], impossible, &original, &fee)?;
        node.reject(&rejected.reference, &target.swap, "position-migration-rejects-failed-selected-rebalance", runtime_error)?;
    }

    second.donate(node, &mut owner, [20, 15], "position-migration-active-donation")?;
    let stale = node.submit_stale_original(&signed)?;
    let command = order.encode().context("invalid signed migration command")?;
    let retained = Order::decode(&command).context("could not recover the original migration command")?;
    let rebuilt = plan(node, [&first, &second], retained)?;
    let replacement = build(node, owner.key, [&first, &second], retained, &rebuilt, &fee)?;
    ensure!(
        original.predecessors[0] == rebuilt.predecessors[0]
            && original.predecessors[1] != rebuilt.predecessors[1]
            && signed.hash() != replacement.recipe.transaction.hash()
            && signed.outputs_data().get(signed.outputs().len() - 1)
                == replacement.recipe.transaction.outputs_data().get(replacement.recipe.transaction.outputs().len() - 1),
        "migration rebuild must retain the source and command and resolve the new destination"
    );
    node.records.push(json!({"case":"position-migration-stale-destination","status":"stale-input-rejected","observation":stale,
        "original_preflight":original_preflight,"original_signed_transaction":prefixed(signed.data().as_slice()),
        "rebuilt_raw_hash":prefixed(replacement.recipe.transaction.hash().as_slice())}));
    confirm(node, &installed, [&mut first, &mut second], &replacement, rebuilt, "position-migration-after-competing-target-update")?;

    let full = Order {
        withdraw: first.position.position.liquidity,
        rebalance: rebalance.map(|swap| Rebalance {
            direction: Direction::BToA,
            amount: Amount::ExactOutput { output: 3, maximum_input: 8 },
            price_limit: bounds[1],
            ..swap
        }),
        ..order
    };
    let exit = plan(node, [&first, &second], full)?;
    let fee = owner.funding()?;
    let tx = build(node, owner.key, [&first, &second], full, &exit, &fee)?;
    let claims = first.position.account.owed;
    let carry = first.position.account.fraction;
    confirm(node, &installed, [&mut first, &mut second], &tx, exit, "position-migration-full-source-liquidity-exit")?;
    ensure!(
        first.position.position.liquidity == 0
            && first.position.balances.root == [0; 32]
            && first.position.account.owed == claims
            && claims.iter().all(|amount| *amount > 0)
            && first.position.account.fraction == carry
            && carry != [0; 2],
        "liquidity exit must preserve the source fee claim and carry"
    );
    for asset in &assets {
        let live = node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(asset));
        ensure!(sum_amounts(live)? == 1_000_000, "issued asset supply changed during migration");
    }
    Ok(())
}
