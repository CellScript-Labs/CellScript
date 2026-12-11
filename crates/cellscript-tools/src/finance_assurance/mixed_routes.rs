//! Paired node acceptance for split and unified mixed-pool routes.

use super::{compare_bundle, load_pair, paired_cases, qualify_pair, DeveloperReplay, RUN_IDENTITY_FIELDS};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::recipe::{Recipe, RecipeRole};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

struct Fixture {
    lanes: [&'static str; 2],
    settlement: &'static str,
    cases: &'static [&'static str],
    rejected: &'static str,
    paths: usize,
}

const FIXTURES: [Fixture; 2] = [
    Fixture {
        lanes: ["mixed-pool-route", "mixed-pool-route-unified"],
        settlement: "mixed_route",
        cases: &[
            "mixed-route-forward-exact-input",
            "mixed-route-forward-exact-output",
            "mixed-route-reverse-exact-input",
            "mixed-route-reverse-exact-output",
        ],
        rejected: "mixed-route-missing-intermediate-funding",
        paths: 1,
    },
    Fixture {
        lanes: ["mixed-pool-split-route", "mixed-pool-split-route-unified"],
        settlement: "mixed_split_route",
        cases: &[
            "mixed-split-forward-exact-input",
            "mixed-split-forward-exact-output",
            "mixed-split-reverse-exact-input",
            "mixed-split-reverse-exact-output",
            "mixed-split-beyond-single-pool-liquidity",
        ],
        rejected: "mixed-split-repeated-funding-input",
        paths: 2,
    },
];

const SETTLEMENT_FIELDS: &[&str] = &[
    "amounts",
    "maximum_input",
    "minimum_output",
    "wallet_before",
    "wallet_after",
    "intermediate_required",
    "fresh_input_count",
    "fee_shannons",
];
const PATH_SETTLEMENT_FIELDS: &[&str] = &["crossings", "constant_product_successor", "concentrated_successor"];
const NODE_MEASUREMENTS: &[&str] = &["aggregate_dry_run_cycles", "tx_pool_cycles", "tx_pool_accepted", "fee_shannons"];
pub(super) const RECIPE_SOURCE: &str = "finance_node/mixed_route_recipe.rs";

pub(super) fn check_recipe(name: &str, developer: &Value, architect: &Value, paths: &[Value]) -> Result<()> {
    super::claim_swap_batch::compare_recipe(developer, architect, name, 2 * paths.len(), paths.len())?;
    let definition: Recipe = serde_json::from_value(developer["recipe"]["definition"].clone())?;
    let layout = definition.plan()?;
    let actions = &definition.actions;
    let wallet = (0..paths.len()).map(|index| RecipeRole::new(format!("path-{index}"), "settlement")).collect::<Vec<_>>();
    ensure!(
        definition.roots == ["mixed-pool-route"]
            && actions.get("mixed-pool-route").is_some_and(|root| root.requires == [RecipeRole::new("wallet", "change")])
            && actions.get("wallet").is_some_and(|action| action.requires == wallet),
        "{name}: mixed route does not require each wallet settlement"
    );
    for (index, path) in paths.iter().enumerate() {
        let fixed = format!("fixed-{index}");
        let range = format!("range-{index}");
        let receipt = format!("receipt-{index}");
        let payouts = format!("payouts-{index}");
        let fixed_result = RecipeRole::new(&fixed, "fixed-proceeds");
        let range_result = RecipeRole::new(&range, "range-proceeds");
        let receipt_result = RecipeRole::new(&receipt, "receipt");
        let fixed_first = path["legs"][0]["tick_root"].is_null();
        let (first, second, result) = if fixed_first { (&fixed, &range, &fixed_result) } else { (&range, &fixed, &range_result) };
        ensure!(
            actions.get(first).is_some_and(|action| action.requires.is_empty())
                && actions.get(second).is_some_and(|action| action.requires.as_slice() == std::slice::from_ref(result))
                && actions.get(&receipt).is_some_and(|action| action.requires == [RecipeRole::new(&range, "state")])
                && actions.get(&payouts).is_some_and(|action| action.requires == [receipt_result.clone()])
                && actions.get(&format!("path-{index}")).is_some_and(|action| {
                    action.requires == [fixed_result, range_result, receipt_result, RecipeRole::new(&payouts, "payout")]
                }),
            "{name}: path {index} does not order the quoted legs and receipt"
        );
        for (leg, action) in [first, second].into_iter().enumerate() {
            let slot = layout.input_index(action, "state")?;
            ensure!(
                developer["inputs"][slot]["out_point"] == path["legs"][leg]["predecessor"],
                "{name}: path {index} does not bind the quoted predecessor"
            );
        }
        let payment = layout.input_index(&range, "payment")?;
        ensure!(
            developer["inputs"][payment]["out_point"] == path["range_funding"]["out_point"],
            "{name}: path {index} does not bind its wallet funding Cell"
        );
    }
    Ok(())
}

impl Fixture {
    fn paths<'a>(&self, route: &'a Value) -> Result<&'a [Value]> {
        if self.paths == 1 {
            return Ok(std::slice::from_ref(route));
        }
        let paths = route["paths"].as_array().context("missing split paths")?;
        ensure!(paths.len() == self.paths, "expected {} distinct settlement paths", self.paths);
        Ok(paths)
    }
}

fn validate_paths(route: &Value, paths: &[Value], live_inputs: &BTreeSet<&str>) -> Result<()> {
    let mut pools = BTreeSet::new();
    let mut predecessors = BTreeSet::new();
    let mut funding = BTreeSet::new();
    let mut amounts = [0u64; 3];
    for path in paths {
        let legs = path["legs"].as_array().context("missing route legs")?;
        let [first, second] = legs.as_slice() else {
            anyhow::bail!("expected two legs per mixed route");
        };
        ensure!(
            first["currencies"][1].is_string()
                && first["currencies"][1] == second["currencies"][0]
                && first["amounts"][1] == second["amounts"][0],
            "route legs disagree on the intermediate asset"
        );
        ensure!(legs.iter().filter(|leg| leg["tick_root"].is_string()).count() == 1, "path needs exactly one concentrated leg");
        for leg in legs {
            ensure!(pools.insert(leg["pool"].as_str().context("missing pool identity")?), "reused pool in route");
            let predecessor = leg["predecessor"].as_str().context("missing pool predecessor")?;
            ensure!(live_inputs.contains(predecessor), "pool predecessor is outside the live input set");
            ensure!(predecessors.insert(predecessor), "reused pool predecessor in route");
        }
        let payment = path["range_funding"]["out_point"].as_str().context("missing wallet funding outpoint")?;
        ensure!(live_inputs.contains(payment), "wallet funding is outside the live input set");
        ensure!(funding.insert(payment), "reused wallet funding in route");
        for (sum, amount) in amounts.iter_mut().zip([&first["amounts"][0], &first["amounts"][1], &second["amounts"][1]]) {
            let amount = amount.as_u64().filter(|amount| *amount > 0).context("missing positive route amount")?;
            *sum = sum.checked_add(amount).context("combined route amount exceeds u64")?;
        }
    }
    ensure!(funding.is_disjoint(&predecessors), "wallet funding aliases a pool predecessor");
    ensure!(
        route["amounts"] == json!([amounts[0], amounts[2]]) && route["intermediate_required"] == amounts[1],
        "combined route amounts differ from their legs"
    );
    Ok(())
}

fn compare_node_cases<'a>(fixture: &Fixture, developer: &'a Value, architect: &Value) -> Result<BTreeMap<&'a str, &'a Value>> {
    let has_recipe = developer["application_compiled_source_hashes"][RECIPE_SOURCE].is_string();
    let mut routes = BTreeMap::new();
    let mut rejected = false;
    for (developer, architect) in paired_cases(developer, architect)? {
        let name = developer["case"].as_str().context("missing case name")?;
        for field in [
            "case",
            "status",
            "transaction",
            "inputs",
            "raw_transaction_hash",
            "serialized_transaction_hash",
            "transaction_bytes",
            "witness_bytes",
            "signed",
        ] {
            ensure!(developer[field] == architect[field], "{name}: {field} differs");
        }
        let has_bundle = compare_bundle(developer, architect, name)?;
        let pool = &developer["node_admission"]["tx_pool"];
        let architect_pool = &architect["node_admission"]["tx_pool"];
        for field in NODE_MEASUREMENTS {
            ensure!(pool[*field] == architect_pool[*field], "{name}: node {field} differs");
        }
        if name == fixture.rejected {
            ensure!(
                !rejected
                    && developer["status"] == "builder-rejected"
                    && developer["signed"] == false
                    && developer["transaction"].is_null()
                    && !has_bundle,
                "{name}: expected rejection before signing"
            );
            rejected = true;
            continue;
        }

        ensure!(
            developer["status"] == "node-committed"
                && developer["commitment"]["status"] == "committed"
                && architect["commitment"]["status"] == "committed",
            "{name}: missing committed node transaction"
        );
        let route = &developer[fixture.settlement];
        let architect_route = &architect[fixture.settlement];
        if fixture.cases.contains(&name) {
            ensure!(
                has_bundle
                    && pool["tx_pool_accepted"] == true
                    && pool["tx_pool_cycles"].as_u64().is_some_and(|cycles| cycles > 0)
                    && route["fee_shannons"].is_u64()
                    && route["fee_shannons"] == pool["fee_shannons"]
                    && developer["transaction"].as_str().is_some_and(|tx| tx.starts_with("0x") && tx.len() > 2)
                    && developer["transaction_bytes"].as_u64().is_some_and(|bytes| bytes > 0)
                    && developer["witness_bytes"].as_u64().is_some_and(|bytes| bytes > 0),
                "{name}: incomplete signed settlement evidence"
            );
            for field in SETTLEMENT_FIELDS {
                ensure!(!route[*field].is_null() && route[*field] == architect_route[*field], "{name}: {field} differs");
            }
            let paths = fixture.paths(route)?;
            if has_recipe {
                check_recipe(name, developer, architect, paths)?;
            }
            for (developer, architect) in paths.iter().zip(fixture.paths(architect_route)?) {
                for field in PATH_SETTLEMENT_FIELDS.iter().copied().chain(["legs", "range_funding", "tick_successor"]) {
                    ensure!(!developer[field].is_null() && developer[field] == architect[field], "{name}: path {field} differs");
                }
            }
            let inputs = developer["inputs"].as_array().context("missing observed live input set")?;
            let out_points = inputs
                .iter()
                .map(|input| input["out_point"].as_str().context("missing live input outpoint"))
                .collect::<Result<BTreeSet<_>>>()?;
            ensure!(out_points.len() == inputs.len() && route["fresh_input_count"] == inputs.len(), "{name}: live input set differs");
            validate_paths(route, paths, &out_points).with_context(|| name.to_owned())?;
            if fixture.paths == 2 {
                let search = &route["search"];
                ensure!(
                    search == &architect_route["search"]
                        && search["examined"].as_u64().is_some_and(|count| count > 0)
                        && search["sampled_partitions"] == false
                        && search["budget_exhausted"] == false
                        && search["path_discovery_truncated"] == false,
                    "{name}: split route search evidence differs or is incomplete"
                );
                if name == "mixed-split-beyond-single-pool-liquidity" {
                    ensure!(search.get("best_single_amounts") == Some(&Value::Null), "{name}: single route unexpectedly available");
                }
            }
            ensure!(
                route["intermediate_required"].as_u64().is_some_and(|amount| amount > 0)
                    && route["wallet_before"][1].as_str().is_some()
                    && route["wallet_before"][1] == route["wallet_after"][1],
                "{name}: intermediate wallet balance differs"
            );
            ensure!(routes.insert(name, developer).is_none(), "{name}: duplicate mixed settlement");
        } else {
            ensure!(route.is_null() && architect_route.is_null(), "{name}: unexpected mixed settlement");
        }
    }
    ensure!(routes.len() == fixture.cases.len() && rejected, "incomplete mixed settlements or missing-funding rejection");
    Ok(routes)
}

fn compare_architectures(fixture: &Fixture, split: &Value, unified: &Value, name: &str) -> Result<()> {
    let split = &split[fixture.settlement];
    let unified = &unified[fixture.settlement];
    for field in SETTLEMENT_FIELDS {
        ensure!(split[*field] == unified[*field], "{name}: {field} differs across receipt architectures");
    }
    if fixture.paths == 2 {
        let economics = |route| -> Result<_> {
            let mut paths = Vec::new();
            for path in fixture.paths(route)? {
                let legs = path["legs"].as_array().context("missing route legs")?;
                let legs = legs.iter().map(|leg| json!([leg["currencies"], leg["amounts"]])).collect::<Vec<_>>();
                paths.push(json!([
                    legs,
                    path["range_funding"]["asset"],
                    path["range_funding"]["gross_input"],
                    path["crossings"],
                    path["constant_product_successor"],
                    path["concentrated_successor"],
                ]));
            }
            // The two paths can exchange order across deployments.
            paths.sort_by_cached_key(Value::to_string);
            Ok(paths)
        };
        ensure!(split["search"] == unified["search"], "{name}: split search differs across receipt architectures");
        ensure!(economics(split)? == economics(unified)?, "{name}: path economics differ across receipt architectures");
        return Ok(());
    }
    for field in PATH_SETTLEMENT_FIELDS {
        ensure!(split[*field] == unified[*field], "{name}: {field} differs across receipt architectures");
    }
    for field in ["asset", "gross_input", "value"] {
        let expected = &split["range_funding"][field];
        ensure!(
            !expected.is_null() && expected == &unified["range_funding"][field],
            "{name}: funding {field} differs across receipt architectures"
        );
    }
    let split_legs = split["legs"].as_array().context("missing split route legs")?;
    let unified_legs = unified["legs"].as_array().context("missing unified route legs")?;
    ensure!(split_legs.len() == 2 && unified_legs.len() == 2, "{name}: expected two route legs");
    for (split, unified) in split_legs.iter().zip(unified_legs) {
        for field in ["amounts", "currencies"] {
            ensure!(
                !split[field].is_null() && split[field] == unified[field],
                "{name}: leg {field} differs across receipt architectures"
            );
        }
    }
    Ok(())
}

pub fn check(
    split_developer_dir: &Path,
    split_architect_dir: &Path,
    unified_developer_dir: &Path,
    unified_architect_dir: &Path,
    cellc: &Path,
) -> Result<()> {
    let (split_developer, split_architect) = load_pair(split_developer_dir, split_architect_dir)?;
    let (unified_developer, unified_architect) = load_pair(unified_developer_dir, unified_architect_dir)?;
    let fixture = FIXTURES
        .iter()
        .find(|fixture| split_developer["selected_lane"] == fixture.lanes[0] && unified_developer["selected_lane"] == fixture.lanes[1])
        .context("expected split and unified mixed-pool runs for the same route fixture")?;
    let [split_lane, unified_lane] = fixture.lanes;
    for field in RUN_IDENTITY_FIELDS {
        ensure!(split_developer[*field] == unified_developer[*field], "mixed-pool deployments differ in {field}");
    }
    let mut profile = unified_developer["profile_parameters"].clone();
    ensure!(
        split_developer["profile_parameters"]["lane"] == split_lane && profile["lane"] == unified_lane,
        "mixed-pool deployment fixture lanes differ from their reported lanes"
    );
    profile["lane"] = Value::String(split_lane.to_owned());
    ensure!(split_developer["profile_parameters"] == profile, "mixed-pool deployment fixture parameters differ");

    let split = compare_node_cases(fixture, &split_developer, &split_architect)?;
    let unified = compare_node_cases(fixture, &unified_developer, &unified_architect)?;
    for name in fixture.cases.iter().copied() {
        compare_architectures(fixture, split[name], unified[name], name)?;
    }
    qualify_pair(
        split_developer_dir,
        split_architect_dir,
        &split_developer,
        &split_architect,
        &split.into_values().collect::<Vec<_>>(),
        cellc,
        DeveloperReplay::Shared,
    )?;
    qualify_pair(
        unified_developer_dir,
        unified_architect_dir,
        &unified_developer,
        &unified_architect,
        &unified.into_values().collect::<Vec<_>>(),
        cellc,
        DeveloperReplay::Shared,
    )?;
    println!("split and unified mixed routes matched authenticated settlement for all {} cases", fixture.cases.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_route_requires_disjoint_pools_and_distinct_wallet_inputs() {
        let path = |pool, predecessor, funding| {
            json!({
                "legs": [
                    {"pool": pool, "predecessor":predecessor, "currencies":["a","m"], "amounts":[11,10]},
                    {"pool": format!("{pool}-range"), "predecessor":format!("{predecessor}-range"),
                        "tick_root":"root", "currencies":["m","z"], "amounts":[10,8]},
                ],
                "range_funding":{"out_point":funding}
            })
        };
        let route = json!({"amounts":[22,16], "intermediate_required":20});
        let live_inputs = BTreeSet::from(["state-1", "state-1-range", "state-2", "state-2-range", "wallet-1", "wallet-2"]);
        let first = path("pool-1", "state-1", "wallet-1");
        let mut paths = [first, path("pool-2", "state-2", "wallet-2")];
        validate_paths(&route, &paths, &live_inputs).unwrap();
        for (pointer, repeated, expected) in [
            ("/range_funding/out_point", "wallet-1", "reused wallet funding"),
            ("/legs/0/pool", "pool-1", "reused pool in route"),
            ("/legs/0/predecessor", "state-1", "reused pool predecessor"),
            ("/range_funding/out_point", "missing", "wallet funding is outside the live input set"),
        ] {
            let prior = paths[1].pointer_mut(pointer).unwrap().take();
            *paths[1].pointer_mut(pointer).unwrap() = json!(repeated);
            assert!(validate_paths(&route, &paths, &live_inputs).unwrap_err().to_string().contains(expected));
            *paths[1].pointer_mut(pointer).unwrap() = prior;
        }
    }
}
