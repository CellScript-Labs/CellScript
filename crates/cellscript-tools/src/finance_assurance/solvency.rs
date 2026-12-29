//! Reconstruct finite signed node histories before checking financial obligations.

mod accounts;
mod constant_routes;
mod extension_campaign;
mod funded_route;
mod lp_migration;
mod migration_campaign;
mod native_campaign;
mod native_mixed;
mod order_composition;
mod ordinary_recipe;
pub(super) mod range_campaign;
mod route_campaign;
pub(super) mod shared_pool_recipe;
mod standalone_recipe;
pub(super) mod treasury;
pub(crate) use extension_campaign::compare as compare_extension_campaign;
pub(crate) use migration_campaign::{compare as compare_migration_campaign, MigrationComparisonAxis};
pub(crate) use range_campaign::compare as compare_range_campaign;
pub(crate) use route_campaign::compare as compare_route_campaign;

use super::{
    delegated_settlement::{reserve_amount, word},
    inventory_returns::observed_inputs,
    ordered_settlement::{output, signed, Cell, MAX_AMOUNT},
    *,
};
use ckb_types::prelude::*;
use serde_json::json;

use crate::ckb_devnet::ALWAYS_SUCCESS_CODE_HASH;
use accounts::{capacity, issue, snapshot, Programs};

type Live = BTreeMap<packed::OutPoint, Cell>;

const LANES: &[&str] = &[
    "backed-claims",
    "native-claim-campaign",
    "native-pool",
    "split-route",
    "fee-tiers",
    "operations",
    "lp-portfolio",
    "liquidity-migration",
    "authorized-pool-migration",
    "pool-route",
    "route-hook-child",
    "route-hook-receipt",
    "complete",
    "complete-c4",
    "claim-native-route",
    "native-mixed-claim-swap",
    "native-mixed-claim-sweep",
    "native-mixed-sweep-recovery",
    "range-campaign-split",
    "range-campaign-unified",
    "extension-campaign-child",
    "extension-campaign-type",
    "route-campaign-split",
    "route-campaign-unified",
    "migration-campaign-split",
    "migration-campaign-unified",
    "concentrated-funded-genesis",
    "concentrated-mixed-extension-child",
    "concentrated-mixed-extension-type",
    "concentrated-multi-position-batch",
    "concentrated-multi-position-batch-replay",
];

fn number(value: &Value) -> Result<u64> {
    if let Some(count) = value.as_u64() {
        return Ok(count);
    }
    let hex = value.as_str().and_then(|raw| raw.strip_prefix("0x")).context("missing node quantity")?;
    Ok(u64::from_str_radix(hex, 16)?)
}

fn check_commitment(case: &Value, tip: &mut Option<(u64, u64)>) -> Result<()> {
    let record = &case["commitment"];
    let position = (number(&record["block_number"])?, number(&record["tx_index"])?);
    ensure!(
        record["status"] == "committed" && hex_field(record, "block_hash")?.len() == 32 && tip.is_none_or(|last| position > last),
        "committed transactions are outside canonical campaign block order"
    );
    *tip = Some(position);
    Ok(())
}

fn compare_case(developer: &Value, architect: &Value, name: &str) -> Result<()> {
    for field in [
        "case",
        "status",
        "transaction",
        "inputs",
        "raw_transaction_hash",
        "serialized_transaction_hash",
        "transaction_bytes",
        "witness_bytes",
        "capacity",
        "expected_verifier_code_hashes",
        "transaction_cycles",
        "submitted",
    ] {
        ensure!(developer[field] == architect[field], "{name}: paired {field} differs");
    }
    for field in ["node_admission", "observation"] {
        let normalize = |record: &Value| {
            let mut value = execution_observation(record[field].clone());
            if name == ordinary_recipe::FIRST_INCLUSION
                && field == "node_admission"
                && let Some(fields) = value.as_object_mut()
            {
                fields.remove("sdk_error");
            }
            value
        };
        ensure!(normalize(developer) == normalize(architect), "{name}: paired {field} differs");
    }
    Ok(())
}

fn payout(case: &Value, incoming: u128, outgoing: u128) -> Result<(u128, u64)> {
    let fee = incoming.checked_sub(outgoing).context("transaction created unbacked CKB")?;
    let admission = &case["node_admission"];
    let pool = &admission["tx_pool"];
    let fee_field = pool.get("fee_shannons").unwrap_or(&pool["fee"]);
    ensure!(fee == u128::from(number(fee_field)?), "node fee differs from signed capacity debit");
    if let Some(record) = case.get("capacity") {
        ensure!(
            u128::from(number(&record["input_total_shannons"])?) == incoming
                && u128::from(number(&record["output_total_shannons"])?) == outgoing
                && u128::from(number(&record["fee_shannons"])?) == fee,
            "reported capacity partition differs from signed Cells"
        );
    }
    let cycles = admission["signed_node_execution"].get("aggregate_cycles").unwrap_or(&admission["estimate_cycles"]["cycles"]);
    let cycles = number(cycles)?;
    let pooled = pool.get("tx_pool_cycles").unwrap_or(&pool["cycles"]);
    ensure!(cycles > 0 && number(pooled)? == cycles, "node and pool execution costs differ");
    Ok((fee, cycles))
}

#[derive(Default)]
struct Ledger {
    live: Live,
    spent: BTreeSet<packed::OutPoint>,
    issued: BTreeMap<packed::Byte32, u128>,
    anchored_capacity: u128,
    cumulative_fees: u128,
}

impl Ledger {
    fn inputs(&mut self, case: &Value, raw: &packed::RawTransaction, allow_seed: bool) -> Result<Vec<Cell>> {
        let observed = observed_inputs(raw, case)?;
        let mut unique = BTreeSet::new();
        for (input, cell) in raw.inputs().into_iter().zip(&observed) {
            let point = input.previous_output();
            ensure!(unique.insert(point.clone()) && !self.spent.contains(&point), "duplicate or already spent campaign input");
            match self.live.get(&point) {
                Some(prior) => ensure!(prior == cell, "resolved input differs from its signed predecessor"),
                None => {
                    let lock = cell.0.lock();
                    ensure!(
                        allow_seed
                            && cell.0.type_().is_none()
                            && cell.1.is_empty()
                            && lock.hash_type().as_slice() == [0]
                            && hex0x(lock.code_hash().as_slice()) == ALWAYS_SUCCESS_CODE_HASH,
                        "input has no recorded campaign predecessor"
                    );
                    self.anchored_capacity += capacity(cell);
                }
            }
        }
        Ok(observed)
    }

    fn commit(
        &mut self,
        case: &Value,
        tx: &packed::Transaction,
        programs: &Programs,
        network: &[u8],
        bootstrap: bool,
    ) -> Result<Value> {
        let raw = tx.raw();
        let inputs = self.inputs(case, &raw, bootstrap)?;
        ensure!(raw.outputs().len() == raw.outputs_data().len(), "output data is incomplete");
        let outputs = (0..raw.outputs().len()).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
        let (fee, cycles) = payout(case, inputs.iter().map(capacity).sum(), outputs.iter().map(capacity).sum())?;
        issue(&mut self.issued, programs, &inputs, &outputs)?;
        self.cumulative_fees += fee;
        for input in raw.inputs() {
            let point = input.previous_output();
            self.live.remove(&point);
            self.spent.insert(point);
        }
        for (slot, cell) in outputs.into_iter().enumerate() {
            let point = packed::OutPoint::new(raw.calc_tx_hash(), u32::try_from(slot)?);
            ensure!(!self.spent.contains(&point) && self.live.insert(point, cell).is_none(), "duplicate signed successor");
        }
        let sheet = snapshot(programs, &self.live, &self.issued, network)?;
        ensure!(
            self.anchored_capacity.checked_sub(self.cumulative_fees) == Some(sheet.capacity_shannons),
            "campaign capacity does not reconcile with anchored funding and fees"
        );
        Ok(json!({
            "case": case["case"],
            "signed_bytes_hash": case["serialized_transaction_hash"],
            "transaction_hash": case["raw_transaction_hash"],
            "cycles": cycles,
            "transaction_bytes": tx.as_slice().len(),
            "witness_bytes": witness_size(tx),
            "fee_shannons": fee,
            "cumulative_fee_shannons": self.cumulative_fees,
            "live_cells": self.live.len(),
            "accounts": sheet,
        }))
    }
}

fn witness_size(tx: &packed::Transaction) -> usize {
    tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum()
}

fn validate_signed(case: &Value) -> Result<packed::Transaction> {
    let tx = signed(case)?;
    ensure!(
        hex_field(case, "serialized_transaction_hash")? == ckb_blake2b256(tx.as_slice())?,
        "signed transaction bytes differ from their reported hash"
    );
    if case["status"] == "node-committed" {
        ensure!(
            case["transaction_bytes"] == tx.as_slice().len() && case["witness_bytes"] == witness_size(&tx),
            "signed transaction or witness extent differs from its reported size"
        );
    }
    Ok(tx)
}

fn check_funded_genesis(developer: &Value, architect: &Value, steps: &[Value]) -> Result<Value> {
    let comparison = &developer["concentrated_pools"];
    ensure!(
        comparison["schema"] == "cellscript-funded-genesis-comparison-v1"
            && comparison["matched_confirmed_tick_leaves"] == true
            && comparison == &architect["concentrated_pools"],
        "funded genesis comparison differs between assurance modes"
    );
    let archived = |name: &str| -> Result<_> {
        let case = developer["cases"]
            .as_array()
            .context("missing funded genesis cases")?
            .iter()
            .find(|case| case["case"] == name)
            .with_context(|| format!("missing committed {name}"))?;
        ensure!(case["status"] == "node-committed", "{name} is outside the signed chain history");
        Ok(signed(case)?.raw())
    };
    let direct = archived("funded-genesis-atomic")?;
    let created = archived("funded-genesis-sequential-create")?;
    let provided = archived("funded-genesis-sequential-provide")?;
    ensure!(
        direct.inputs().len() == 3
            && created.inputs().len() == 3
            && provided.inputs().len() == 6
            && direct.outputs().len() == 7
            && created.outputs().len() == 6
            && provided.outputs().len() == 7,
        "unexpected funded genesis transaction layout"
    );
    let genesis = created.calc_tx_hash();
    for index in 0..5 {
        ensure!(
            provided.inputs().get(index).context("missing sequential predecessor")?.previous_output()
                == packed::OutPoint::new(genesis.clone(), index as u32),
            "sequential provision changed its genesis predecessors"
        );
    }
    let (atomic_pool, atomic) = output(&direct, 0)?;
    let (sequential_pool, sequential) = output(&provided, 0)?;
    ensure!(
        atomic.len() == 504
            && sequential.len() == 504
            && atomic[..240] == sequential[..240]
            && atomic[272..496] == sequential[272..496]
            && atomic[496..] == 0u64.to_le_bytes()
            && sequential[496..] == 1u64.to_le_bytes(),
        "funded and sequential pool balances disagree"
    );
    let [first, second] = [&atomic_pool, &sequential_pool]
        .map(|pool| pool.type_().to_opt().map(|ty| ty.calc_script_hash()).context("missing funded pool Type"));
    let pool_hashes = [first?, second?];
    ensure!(
        comparison["pool_types"] == json!(pool_hashes.each_ref().map(|hash| hex0x(hash.as_slice()))),
        "funded genesis comparison substituted the pool Types"
    );
    let (atomic_position, a) = output(&direct, 3)?;
    let (sequential_position, b) = output(&provided, 3)?;
    ensure!(
        a.len() == 176 && b.len() == 176 && a[32..] == b[32..] && atomic_position.lock() == sequential_position.lock(),
        "funded and sequential Position accounts disagree"
    );
    let [lower, upper] = [word(&a, 64)?, word(&a, 72)?];
    let liquidity = range_campaign::wide(&a, 80)?;
    ensure!(
        lower < upper
            && (1..=MAX_AMOUNT).contains(&liquidity)
            && comparison["position_range"] == json!([lower, upper])
            && comparison["liquidity"] == json!(liquidity),
        "invalid signed initial range or liquidity"
    );
    let rows = json!([
        {"tick":lower,"gross":liquidity.to_string(),"net":liquidity.to_string(),"outside":["0","0"]},
        {"tick":upper,"gross":liquidity.to_string(),"net":format!("-{liquidity}"),"outside":["0","0"]},
    ]);
    for ((hash, state), position) in pool_hashes.iter().zip([&atomic, &sequential]).zip([&a, &b]) {
        let (root, _) = range_campaign::tick_root(hash.as_slice(), &rows)?;
        ensure!(root == state[240..272] && hash.as_slice() == &position[..32], "signed initial tick root or Position pool differs");
    }
    let current = word(&atomic, 216)?;
    let tick_price = range_campaign::tick_price(current)?;
    let lo = range_campaign::tick_price(lower)?;
    let hi = range_campaign::tick_price(upper)?;
    let clamped = tick_price.clamp(lo, hi);
    let q32 = 1u128 << 32;
    let principal = [(liquidity * q32 * (hi - clamped)).div_ceil(hi * clamped), (liquidity * (clamped - lo)).div_ceil(q32)];
    let active = if (lower..upper).contains(&current) { liquidity } else { 0 };
    ensure!(
        range_campaign::wide(&atomic, 200)? == tick_price
            && range_campaign::wide(&atomic, 224)? == active
            && range_campaign::field_pair(&atomic, 272)? == principal
            && comparison["principal"] == json!(principal),
        "signed initial price, active liquidity or principal differs from the independent quote"
    );
    for (side, principal) in principal.into_iter().enumerate() {
        ensure!(principal <= u128::from(number(&comparison["maximum_principal"][side])?), "initial principal exceeds user limits");
        ensure!(output(&direct, 4 + side)? == output(&provided, 4 + side)?, "funded and sequential asset refunds disagree");
    }
    let measurement = |name: &str| -> Result<_> {
        let step = steps.iter().find(|step| step["case"] == name).with_context(|| format!("missing measured {name}"))?;
        Ok(json!({"cycles":step["cycles"],"transaction_bytes":step["transaction_bytes"],
            "witness_bytes":step["witness_bytes"],"fee_shannons":step["fee_shannons"]}))
    };
    Ok(json!({"atomic":measurement("funded-genesis-atomic")?,"sequential":[
        measurement("funded-genesis-sequential-create")?,measurement("funded-genesis-sequential-provide")?]}))
}

pub fn check(root: &Path, developer_dir: &Path, architect_dir: &Path, cellc: &Path, destination: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    let lane = developer["selected_lane"].as_str().context("missing solvency campaign lane")?;
    ensure!(LANES.contains(&lane), "unsupported solvency campaign {lane}");
    let programs = Programs::read(&developer)?;
    let network = hex_field(&developer, "genesis_header_hash")?;
    ensure!(network.len() == 32, "invalid campaign network identity");

    let mut dev_tip = None;
    let mut arc_tip = None;
    let mut ledger = Ledger::default();
    let mut kicked_off = false;
    let mut archive = BTreeMap::new();
    let mut steps = Vec::new();
    let mut rejected = Vec::new();
    let mut replay = Vec::new();
    let mut routed_settlements = BTreeSet::new();
    let expected_lp_migrations = lp_migration::cases(lane).collect::<BTreeSet<_>>();
    let mut lp_migrations = BTreeSet::new();
    let mut rebuilt_migration = None;
    let route_cases = constant_routes::cases(lane);
    let orders = matches!(lane, "complete" | "complete-c4");
    let funded = orders || matches!(lane, "pool-route" | "route-hook-child" | "route-hook-receipt");
    let mut funded_recipes = BTreeMap::<&str, usize>::new();
    let mut order_recipes = BTreeMap::<&str, usize>::new();
    let ordinary = matches!(lane, "operations" | "complete" | "complete-c4" | "pool-route" | "fee-tiers" | "lp-portfolio")
        && developer["application_compiled_source_hashes"][ordinary_recipe::POOL_SOURCE].is_string()
        && developer["application_compiled_source_hashes"][ordinary_recipe::ORDER_SOURCE].is_string();
    if ordinary {
        ordinary_recipe::check_counts(&developer, lane)?;
    }
    let mut ordinary_recipes = 0;
    let mut first_inclusion = None;
    let mut replacement_inclusion = None;
    let mut observed_reorg = false;
    let mut observed_portfolio_rollback = false;
    let mut range = lane.starts_with("range-campaign-").then(range_campaign::Campaign::default);
    let standalone_claims = developer["application_compiled_source_hashes"][standalone_recipe::CLAIM_SOURCE].is_string();
    let composed_claims = developer["application_compiled_source_hashes"][standalone_recipe::CLAIM_POOL_SOURCE].is_string();
    let standalone_pool = developer["application_compiled_source_hashes"][standalone_recipe::POOL_SOURCE].is_string();
    standalone_recipe::check_case_counts(&developer, lane, standalone_claims, standalone_pool)?;
    let range_recipes = developer["application_compiled_source_hashes"][range_campaign::RECIPE_SOURCE].is_string();
    let mut route = lane.starts_with("route-campaign-").then(|| route_campaign::Campaign::new(root, &developer)).transpose()?;
    let route_recipe = developer["application_compiled_source_hashes"][super::mixed_routes::RECIPE_SOURCE].is_string();
    let mut migration = lane
        .starts_with("migration-campaign-")
        .then(|| migration_campaign::Campaign::new(root, &developer, &architect, &network))
        .transpose()?;
    let extension = lane.starts_with("extension-campaign-");
    if extension || matches!(lane, "concentrated-mixed-extension-child" | "concentrated-mixed-extension-type") {
        super::range_fee_recipe::check(&developer, &architect)?;
    }
    let mut campaign = (lane == "native-claim-campaign").then(native_campaign::Campaign::default);
    let campaign_commands = developer["cases"]
        .as_array()
        .and_then(|cases| cases.iter().find(|case| case["case"] == "native-campaign-plan"))
        .and_then(|case| case["plan"]["commands"].as_array())
        .map_or(&[][..], Vec::as_slice);
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing campaign case name")?;
        ensure!(dev["case"] == arc["case"] && dev["status"] == arc["status"], "{name}: paired case order differs");
        match dev["status"].as_str() {
            Some("node-committed") => {
                compare_case(dev, arc, name)?;
                if lane == "concentrated-funded-genesis"
                    && name == super::range_wallet_recipe::FUNDED_GENESIS
                    && super::range_wallet_recipe::enabled(&developer)
                {
                    super::range_wallet_recipe::check_genesis(dev, arc)?;
                }
                standalone_recipe::check(name, dev, arc, standalone_claims, standalone_pool)?;
                if composed_claims {
                    standalone_recipe::check_claim_pool(name, dev, arc, campaign_commands)?;
                }
                if extension && !dev["live_pair_quote"].is_null() {
                    ensure!(
                        execution_observation(dev["live_pair_quote"].clone()) == execution_observation(arc["live_pair_quote"].clone()),
                        "{name}: paired authenticated quote differs"
                    );
                    for case in [dev, arc] {
                        check_quote_reference(case, &case["live_pair_quote"]["reference"], network.as_slice().try_into()?)?;
                    }
                }
                check_commitment(dev, &mut dev_tip)?;
                check_commitment(arc, &mut arc_tip)?;
                let bootstrap = name.starts_with(BOOTSTRAP)
                    || (route.is_some() && route_campaign::deployment(name))
                    || (migration.is_some() && migration_campaign::deployment(name));
                let policy_deployment =
                    lane == "authorized-pool-migration" && name == "deploy-source-and-destination-migration-policies";
                ensure!(!bootstrap || !kicked_off, "bootstrap funding appeared after campaign execution");
                kicked_off |= !bootstrap;
                let tx = validate_signed(dev)?;
                if matches!(
                    (lane, name),
                    ("operations", ordinary_recipe::REINCLUSION) | ("lp-portfolio", ordinary_recipe::PORTFOLIO_REINCLUSION)
                ) {
                    let (first_dev, first_arc) = first_inclusion.context("missing first Recipe transaction inclusion")?;
                    ordinary_recipe::check_reinclusion(first_dev, dev)?;
                    ordinary_recipe::check_reinclusion(first_arc, arc)?;
                    ensure!(replacement_inclusion.replace((dev, arc)).is_none(), "duplicate replacement transaction inclusion");
                    continue;
                }
                if ordinary && ordinary_recipe::check(name, dev, arc, &tx)? {
                    ordinary_recipes += 1;
                }
                if matches!(
                    (lane, name),
                    ("operations", ordinary_recipe::FIRST_INCLUSION) | ("lp-portfolio", ordinary_recipe::PORTFOLIO_TRANSFER)
                ) {
                    ensure!(first_inclusion.replace((dev, arc)).is_none(), "duplicate first transaction inclusion");
                }
                if let Some(rebuilt) = rebuilt_migration.take() {
                    ensure!(
                        expected_lp_migrations.contains(name) && &dev["raw_transaction_hash"] == rebuilt,
                        "{name}: migration rebuild differs from its confirmed transaction"
                    );
                }
                if expected_lp_migrations.contains(name) {
                    ensure!(lp_migrations.insert(name), "repeated LP migration {name}");
                    lp_migration::check(name, dev, arc, &tx).with_context(|| format!("{name}: LP migration posting"))?;
                }
                if funded && funded_route::check(lane, name, dev, arc, &tx)? {
                    *funded_recipes.entry(name).or_default() += 1;
                }
                if orders && order_composition::CASE_COUNTS.iter().any(|(case, _)| *case == name) {
                    order_composition::check(name, dev, arc, &tx)?;
                    *order_recipes.entry(name).or_default() += 1;
                }
                if route_cases.contains(&name) {
                    ensure!(routed_settlements.insert(name), "{name}: repeated routed settlement");
                    constant_routes::check_case(name, dev, arc, &mut ledger, &mut replay)?;
                }
                let step = ledger
                    .commit(dev, &tx, &programs, &network, bootstrap || policy_deployment)
                    .with_context(|| format!("{name}: campaign ledger"))?;
                if let Some(range) = &mut range {
                    if range_recipes {
                        range.check_recipe(name, dev, arc, lane == "range-campaign-unified")?;
                    }
                    range.committed(name, dev, &tx, &programs).with_context(|| format!("{name}: signed range transaction"))?;
                }
                if let Some(route) = &mut route {
                    route.committed(name, dev, arc, &tx)?;
                    if route_recipe && name.starts_with("route-campaign-trade-") {
                        let paths = dev["mixed_split_route"]["paths"].as_array().context("missing generated route paths")?;
                        super::mixed_routes::check_recipe(name, dev, arc, paths)?;
                    }
                }
                if let Some(migration) = &mut migration {
                    migration.committed(name, dev, arc, &tx)?;
                }
                steps.push(step);
                if let Some(campaign) = &mut campaign {
                    campaign
                        .committed(name, dev, &tx, &ledger.live, &programs)
                        .with_context(|| format!("{name}: signed lifecycle"))?;
                }
                if bootstrap
                    || policy_deployment
                    || orders
                        && matches!(
                            name,
                            "signed-deployment-of-ordinary-settlement-verifier" | "signed-deployment-of-ordinary-allocation-verifier"
                        )
                {
                    archive.insert(name, dev);
                }
                if compare_bundle(dev, arc, name)? {
                    replay.push(dev);
                }
            }
            Some("node-dry-run-rejected") => {
                compare_case(dev, arc, name)?;
                ensure!(
                    dev["submitted"] == false && dev["observation"]["matched_expected"] == true,
                    "{name}: missing recorded node refusal"
                );
                let tx = validate_signed(dev)?;
                ledger.inputs(dev, &tx.raw(), false).with_context(|| format!("{name}: rejected predecessor"))?;
                rejected.push(json!({
                    "case": name,
                    "after_committed_steps": steps.len(),
                    "signed_bytes_hash": dev["serialized_transaction_hash"],
                    "rejection": dev["observation"]["expected"],
                    "measured_cycles": dev["transaction_cycles"],
                    "transaction_bytes": tx.as_slice().len(),
                    "witness_bytes": witness_size(&tx),
                }));
            }
            Some("matched") => {
                if lane == "operations" && name == "operations-unsigned-requote-preserves-original-intent" {
                    ordinary_recipe::check_requote(dev, arc, steps.last().context("requote preceded the signed candidate")?)?;
                }
                if lane == "lp-portfolio" && matches!(name, "portfolio-transfer-rollback" | "portfolio-transfer-reincluded") {
                    let (first_dev, first_arc) = first_inclusion.context("missing portfolio transfer")?;
                    let replacement = name == "portfolio-transfer-reincluded";
                    ensure!(
                        if replacement { observed_portfolio_rollback && !observed_reorg } else { !observed_portfolio_rollback },
                        "portfolio branch observations are out of order"
                    );
                    let (second_dev, second_arc) = if replacement {
                        let (dev, arc) = replacement_inclusion.context("missing portfolio replacement inclusion")?;
                        (Some(dev), Some(arc))
                    } else {
                        (None, None)
                    };
                    ordinary_recipe::check_portfolio_reorg(dev, first_dev, second_dev)?;
                    ordinary_recipe::check_portfolio_reorg(arc, first_arc, second_arc)?;
                    observed_portfolio_rollback = true;
                    observed_reorg = replacement;
                }
                if extension || funded || !route_cases.is_empty() || matches!(lane, "backed-claims" | "native-pool") {
                    ensure!(dev == arc, "{name}: paired financial observations differ");
                }
                if let Some(range) = &mut range {
                    ensure!(dev == arc, "{name}: paired range campaign observations differ");
                    range
                        .observed(
                            dev,
                            &ledger.live,
                            steps.last().context("range observation precedes signed history")?,
                            &programs,
                            lane == "range-campaign-unified",
                        )
                        .with_context(|| format!("{name}: signed range posting"))?;
                }
                if let Some(campaign) = &mut campaign {
                    ensure!(dev == arc, "{name}: paired native campaign observations differ");
                    campaign.observe(dev, &ledger.live, &programs, &steps).with_context(|| format!("{name}: lifecycle posting"))?;
                }
                if let Some(route) = &mut route {
                    route
                        .observe(dev, arc, &ledger.live, steps.last().context("route observation precedes signed history")?, &programs)
                        .with_context(|| format!("{name}: signed route history"))?;
                }
                if let Some(migration) = &mut migration {
                    migration
                        .observe(
                            dev,
                            arc,
                            &ledger.live,
                            steps.last().context("migration observation precedes signed history")?,
                            &programs,
                        )
                        .with_context(|| format!("{name}: signed migration history"))?;
                }
            }
            Some("original-reincluded-depth-observed") if lane == "operations" && name == ordinary_recipe::REORG_OBSERVATION => {
                let (first_dev, first_arc) = first_inclusion.context("missing orphaned inclusion")?;
                let (second_dev, second_arc) = replacement_inclusion.context("missing replacement inclusion")?;
                ordinary_recipe::check_reorg(dev, first_dev, second_dev)?;
                ordinary_recipe::check_reorg(arc, first_arc, second_arc)?;
                ensure!(!observed_reorg, "repeated transaction reorganization observation");
                observed_reorg = true;
            }
            Some("conflict-observed") if lane == "operations" => {
                ordinary_recipe::check_contention(name, dev, arc, steps.last().context("missing contention posting")?)?;
            }
            Some("signer-rejected" | "signer-cancelled") if lane == "operations" => {
                ensure!(dev["submitted"] == false && arc["submitted"] == false, "aborted wallet operation was submitted");
            }
            Some("original-committed-depth-observed")
                if funded && name == "durable-unknown-submission-follows-original-actual-node-transaction" =>
            {
                ensure!(
                    dev["new_economic_operation_executed"] == false
                        && arc["new_economic_operation_executed"] == false
                        && dev["original_transaction_hash"] == arc["original_transaction_hash"]
                        && steps.last().is_some_and(|step| step["transaction_hash"] == dev["original_transaction_hash"]),
                    "recovery observation differs from the recorded posting"
                );
            }
            Some("conflict-observed") if funded && name == "two-builders-one-authentic-pool-predecessor" => {
                ensure!(
                    dev["new_economic_retry_executed"] == false
                        && arc["new_economic_retry_executed"] == false
                        && dev["shared_pool_predecessor"] == arc["shared_pool_predecessor"],
                    "pool observation differs from the recorded posting"
                );
            }
            Some("conflict-observed") if orders && name == "actual-competing-allocation-plan-is-stale-after-shared-fill" => {
                ensure!(
                    dev["new_economic_retry_executed"] == false
                        && arc["new_economic_retry_executed"] == false
                        && dev["classification"] == arc["classification"],
                    "stale allocation observation differs"
                );
            }
            Some("both-preflighted-one-selected") if lane == "complete-c4" => {
                ensure!(
                    dev["selected_raw_hash"].is_string()
                        && dev["selected_raw_hash"] == arc["selected_raw_hash"]
                        && dev["whole_cell_refunds_verified"] == true
                        && arc["whole_cell_refunds_verified"] == true,
                    "selected trailing permutation differs across assurance modes"
                );
            }
            Some("stale-input-rejected") if !expected_lp_migrations.is_empty() => {
                let old = &dev["old_raw_hash"];
                let rebuilt = &dev["rebuilt_raw_hash"];
                ensure!(
                    matches!(
                        name,
                        "same-pool-migration-stale" | "target-migration-stale-destination" | "migration-policy-stale-destination"
                    ) && old.is_string()
                        && rebuilt.is_string()
                        && old == &arc["old_raw_hash"]
                        && rebuilt == &arc["rebuilt_raw_hash"]
                        && old != rebuilt
                        && rebuilt_migration.is_none(),
                    "{name}: paired migration rebuild observation differs"
                );
                rebuilt_migration = Some(rebuilt);
            }
            other => anyhow::bail!("{name}: unsupported campaign observation {other:?}"),
        }
    }
    ensure!(!matches!(lane, "operations" | "lp-portfolio") || (ordinary && observed_reorg), "expected paired reorganization evidence");
    ensure!(!replay.is_empty() && !ledger.issued.is_empty(), "campaign lacks signed financial evidence");
    ensure!(routed_settlements.len() == route_cases.len(), "constant-product route coverage is incomplete");
    ensure!(lp_migrations == expected_lp_migrations && rebuilt_migration.is_none(), "incomplete LP migration coverage");
    if funded {
        let hooked = lane.starts_with("route-hook-");
        for (case, required) in [
            (funded_route::FUND, 2 + usize::from(hooked)),
            (funded_route::INPUT, 1),
            (funded_route::OUTPUT, 1),
            (funded_route::UNWRAP, 2),
            (funded_route::REFUND, usize::from(hooked)),
        ] {
            ensure!(
                funded_recipes.get(case).copied().unwrap_or_default() == required,
                "{case}: incomplete funded route Recipe evidence"
            );
        }
    }
    if orders {
        for &(case, required) in order_composition::CASE_COUNTS {
            ensure!(order_recipes.get(case).copied().unwrap_or_default() == required, "{case}: incomplete order composition Recipe");
        }
    }

    let range = range.map(range_campaign::Campaign::finish).transpose()?;
    let route = route.map(route_campaign::Campaign::finish).transpose()?;
    let migration = migration.map(migration_campaign::Campaign::finish).transpose()?;
    let campaign = campaign.map(native_campaign::Campaign::finish).transpose()?;
    let extension = extension.then(|| super::fee_node::check_extension_campaign(&developer, &steps)).transpose()?;
    let funded_genesis =
        (lane == "concentrated-funded-genesis").then(|| check_funded_genesis(&developer, &architect, &steps)).transpose()?;
    let native_mixed =
        matches!(lane, "claim-native-route" | "native-mixed-claim-swap" | "native-mixed-claim-sweep" | "native-mixed-sweep-recovery")
            .then(|| native_mixed::check(developer_dir, &developer, &architect, &rejected))
            .transpose()?;

    let hashes = developer["protocol_elf_hashes"].as_object().context("missing program inventory")?;
    // The operations fixture compiles the complete order profile. Its standalone
    // order transactions never deploy the two programs used by composed orders.
    let requested = hashes
        .iter()
        .filter(|(name, _)| lane != "operations" || !matches!(name.as_str(), "settlement" | "allocation"))
        .map(|(_, hash)| hash.as_str().context("missing deployed program hash"))
        .collect::<Result<Vec<_>>>()?;
    let executables = deployment_executables(archive.values().copied(), &requested)?;
    let mut signed_code_cells = 0;
    for case in archive.values() {
        signed_code_cells += signed(case)?.raw().outputs_data().into_iter().filter(|data| !data.raw_data().is_empty()).count();
    }
    ensure!(
        executables.len() == requested.len() && executables.len() == signed_code_cells,
        "program inventory differs from the signed deployments"
    );
    qualify_pair_for_scope(
        developer_dir,
        architect_dir,
        &developer,
        &architect,
        &replay,
        cellc,
        (DeveloperReplay::Shared, ArtifactScope::Deployment),
    )?;

    let digest = |dir: &Path| -> Result<String> { Ok(hex0x(&ckb_blake2b256(&fs::read(dir.join("finance-node-report.json"))?)?)) };
    let report = json!({
        "schema": "cellscript-finance-solvency-replay-v1",
        "status": "passed",
        "lane": lane,
        "evidence_tier": "stateful-local-node",
        "genesis_header_hash": developer["genesis_header_hash"],
        "ckb_binary_hash": developer["ckb_binary_hash"],
        "compiler_binary_hash": developer["compiler_binary_hash"],
        "application_binary_hash": developer["application_binary_hash"],
        "model_blake2b": hex0x(&ckb_blake2b256(include_bytes!("solvency/accounts.rs"))?),
        "native_campaign_model_blake2b":hex0x(&ckb_blake2b256(include_bytes!("solvency/native_campaign.rs"))?),
        "replay_blake2b": hex0x(&ckb_blake2b256(include_bytes!("solvency.rs"))?),
        "developer_report_blake2b": digest(developer_dir)?,
        "architect_report_blake2b": digest(architect_dir)?,
        "frozen_bundle_replays": replay.len(),
        "verified_artifacts": executables.into_iter().map(|(hash, point)| (hash, hex0x(point.as_slice()))).collect::<BTreeMap<_, _>>(),
        "anchored_capacity_shannons": ledger.anchored_capacity,
        "native_campaign":campaign,
        "native_mixed_swaps":native_mixed,
        "range_campaign":range,
        "route_campaign":route,
        "migration_campaign":migration,
        "funded_genesis":funded_genesis,
        "range_campaign_model_blake2b":hex0x(&ckb_blake2b256(include_bytes!("solvency/range_campaign.rs"))?),
        "range_campaign_limits":lane.starts_with("range-campaign-").then(|| json!({"cycles":10_000_000,"transaction_bytes":12_288,"witness_bytes":8_192})),
        "extension_campaign":extension,
        "ordinary_recipe_postings": ordinary_recipes,
        "replayed_reinclusions": usize::from(observed_reorg),
        "ordinary_recipe_oracle_blake2b": ordinary.then(|| ckb_blake2b256(include_bytes!("solvency/ordinary_recipe.rs")).map(|hash| hex0x(&hash))).transpose()?,
        "steps": steps,
        "rejected": rejected,
    });
    fs::write(destination, serde_json::to_vec_pretty(&report)?).with_context(|| format!("write {}", destination.display()))?;
    Ok(())
}
