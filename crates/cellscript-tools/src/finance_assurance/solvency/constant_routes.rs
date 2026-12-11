//! Reconcile routed pool transitions and wallet balances from signed Cells.

use super::*;
use cellscript::protocol_bundle::recipe::{Recipe, RecipeRole};

const CASES: &[&str] = &[
    "atomic-split-exact-input",
    "atomic-split-exact-output",
    "atomic-multihop-split-exact-input",
    "atomic-multihop-split-exact-output",
    "atomic-split-requoted-exact-output",
    "atomic-two-branch-two-hop-exact-input",
    "atomic-two-branch-two-hop-exact-output",
    "atomic-single-two-hop-exact-output",
];

const FEE_TIER_CASE: &str = "atomic-split-across-fixed-fee-tiers";

pub(super) fn cases(lane: &str) -> &'static [&'static str] {
    match lane {
        "split-route" => CASES,
        "fee-tiers" => &[FEE_TIER_CASE],
        _ => &[],
    }
}

pub(super) fn check_case<'a>(name: &str, dev: &'a Value, arc: &Value, ledger: &mut Ledger, replay: &mut Vec<&'a Value>) -> Result<()> {
    let field = if name == "atomic-single-two-hop-exact-output" { "route" } else { "split_route" };
    let route = &dev[field];
    for key in ["mode", "paths", "actual_input", "actual_output", "input_cap", "output_floor", "actual_occupied_shannons"] {
        ensure!(route[key] == arc[field][key] && !route[key].is_null(), "{name}: route {key} differs");
    }
    let [input, output] = reconcile(name, dev, arc, route, &signed(dev)?)?;
    ensure!(
        route["actual_input"] == input.to_string()
            && route["actual_output"] == output.to_string()
            && input <= decimal(&route["input_cap"])?
            && output >= decimal(&route["output_floor"])?,
        "{name}: confirmed wallet settlement differs from the quoted bounds"
    );
    if name.starts_with("atomic-two-branch-two-hop-") {
        let before = &route["best_single_path"];
        let peer = &arc[field]["best_single_path"];
        for key in ["transaction", "inputs", "cycles", "paths", "submitted", "input", "output", "mode"] {
            ensure!(before[key] == peer[key] && !before[key].is_null(), "{name}: preflight {key} differs");
        }
        ensure!(
            before["submitted"] == false && compare_bundle(before, peer, name)?,
            "{name}: missing unsigned-path comparison evidence"
        );
        let tx = validate_signed(before)?;
        ledger.inputs(before, &tx.raw(), false)?;
        let [input, output] = reconcile(name, before, peer, before, &tx)?;
        ensure!(
            before["input"] == input.to_string()
                && before["output"] == output.to_string()
                && input <= decimal(&route["input_cap"])?
                && output >= decimal(&route["output_floor"])?,
            "{name}: single-path preflight differs from the matched quote"
        );
        replay.push(before);
    }
    if name == "atomic-split-requoted-exact-output" {
        let rebuild = &dev["quote_rebuild"];
        for key in ["stale_predecessor", "observed_replacement", "original_unsigned_hash", "original_signed", "original_submitted"] {
            ensure!(rebuild[key] == arc["quote_rebuild"][key] && !rebuild[key].is_null(), "{name}: rebuild {key} differs");
        }
        let replaced = packed::OutPoint::from_slice(&hex_field(rebuild, "stale_predecessor")?)?;
        let replacement = packed::OutPoint::from_slice(&hex_field(rebuild, "observed_replacement")?)?;
        ensure!(
            rebuild["original_signed"] == false
                && rebuild["original_submitted"] == false
                && ledger.spent.contains(&replaced)
                && ledger.live.contains_key(&replacement)
                && route["paths"]
                    .as_array()
                    .context("missing rebuilt route")?
                    .iter()
                    .filter_map(Value::as_array)
                    .flatten()
                    .any(|leg| leg["predecessor"] == rebuild["observed_replacement"]),
            "{name}: rebuilt route does not spend the observed replacement"
        );
    }
    Ok(())
}

fn decimal(value: &Value) -> Result<u128> {
    Ok(value.as_str().context("missing route amount")?.parse()?)
}

fn read_amount(data: &[u8]) -> Result<u128> {
    let amount = reserve_amount(data)?;
    ensure!(amount <= MAX_AMOUNT, "route amount exceeds its bounded arithmetic domain");
    Ok(amount)
}

fn script_type(cell: &Cell) -> Result<packed::Script> {
    cell.0.type_().to_opt().context("route input or output has no Type Script")
}

fn reconcile(name: &str, dev: &Value, arc: &Value, route: &Value, tx: &packed::Transaction) -> Result<[u128; 2]> {
    let paths = route["paths"]
        .as_array()
        .context("missing quoted paths")?
        .iter()
        .map(|path| path.as_array().context("missing quoted path legs"))
        .collect::<Result<Vec<_>>>()?;
    let legs = paths.iter().map(|legs| legs.len()).sum::<usize>();
    ensure!((1..=2).contains(&paths.len()) && (1..=4).contains(&legs), "{name}: unexpected route extent");
    super::super::claim_swap_batch::compare_recipe(dev, arc, name, 0, legs)?;
    let recipe: Recipe = serde_json::from_value(dev["recipe"]["definition"].clone())?;
    let layout = recipe.plan()?;
    let actions = &recipe.actions;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, dev)?;
    let outputs = (0..raw.outputs().len()).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    ensure!(
        inputs.len() == 3 * legs + 3
            && inputs.len() == outputs.len()
            && dev["transaction_bytes"] == tx.as_slice().len()
            && dev["witness_bytes"] == witness_size(tx),
        "{name}: signed route layout or size differs"
    );
    let endpoints = ["asset-in", "asset-out"].map(|port| {
        Ok::<_, anyhow::Error>((&inputs[layout.input_index("wallet", port)?], &outputs[layout.output_index("wallet", port)?]))
    });
    let [debit, credit] = endpoints;
    let [(sold, remainder), (received, proceeds)] = [debit?, credit?];
    let currencies = [script_type(sold)?.calc_script_hash(), script_type(received)?.calc_script_hash()];
    for (before, after) in [(sold, remainder), (received, proceeds)] {
        ensure!(
            script_type(before)? == script_type(after)? && before.0.lock() == after.0.lock() && before.0.lock() == sold.0.lock(),
            "{name}: wallet Type or holder changed"
        );
    }
    let funding = &inputs[layout.input_index("wallet", "funding")?];
    let change = &outputs[layout.output_index("wallet", "change")?];
    ensure!(
        [funding, change].into_iter().all(|cell| cell.0.lock() == sold.0.lock() && cell.0.type_().is_none() && cell.1.is_empty()),
        "{name}: wallet capacity Cell contains a route asset"
    );
    let mut totals = [0u128; 2];
    let mut required = Vec::new();
    let mut seen = BTreeSet::new();
    for (path_index, path) in paths.into_iter().enumerate() {
        let path_name = format!("path-{path_index}");
        let action_name = |leg: usize| format!("{path_name}-leg-{leg}");
        let terminal = path.len().checked_sub(1).context("missing terminal route leg")?;
        let children = (0..path.len()).map(action_name).collect::<Vec<_>>();
        ensure!(
            actions.get(&path_name).is_some_and(|action| {
                action.children == children && action.requires == [RecipeRole::new(action_name(terminal), "proceeds")]
            }),
            "{name}: path omits its legs or terminal result"
        );
        required.push(RecipeRole::new(path_name.clone(), "proceeds"));
        let mut previous = None;
        for (position, leg) in path.iter().enumerate() {
            let action = action_name(position);
            ensure!(
                actions.get(&action).is_some_and(|action| action.requires.as_slice() == previous.as_slice()),
                "{name}: route leg omits its predecessor's proceeds"
            );
            let from = layout.input_index(&action, "state")?;
            let to = layout.output_index(&action, "state")?;
            let prior = raw.inputs().get(from).context("missing signed pool predecessor")?.previous_output();
            ensure!(
                seen.insert(prior.clone()) && hex_field(leg, "predecessor")? == prior.as_slice(),
                "{name}: quoted predecessor differs"
            );
            check_leg(leg, [&inputs[from], &outputs[to]], route["mode"].as_str().context("missing amount mode")?)?;
            if position == 0 {
                ensure!(leg["currencies"][0] == hex0x(currencies[0].as_slice()), "{name}: path input asset differs");
                totals[0] += u128::from(number(&leg["input"])?);
            } else {
                let preceding = &path[position - 1];
                ensure!(
                    leg["currencies"][0] == preceding["currencies"][1] && leg["input"] == preceding["output"],
                    "{name}: intermediate proceeds do not fund the next leg"
                );
            }
            if position == terminal {
                ensure!(leg["currencies"][1] == hex0x(currencies[1].as_slice()), "{name}: path output asset differs");
                totals[1] += u128::from(number(&leg["output"])?);
            }
            previous = Some(RecipeRole::new(action, "proceeds"));
        }
    }
    ensure!(
        recipe.roots == ["constant-product-route"]
            && actions.get("wallet").is_some_and(|wallet| wallet.requires == required)
            && actions.get("constant-product-route").is_some_and(|root| root.requires == [RecipeRole::new("wallet", "change")])
            && read_amount(&remainder.1)?.checked_add(totals[0]) == Some(read_amount(&sold.1)?)
            && read_amount(&received.1)?.checked_add(totals[1]) == Some(read_amount(&proceeds.1)?),
        "{name}: signed wallet movements or required results differ from the routes"
    );
    Ok(totals)
}

fn check_leg(leg: &Value, [before, after]: [&Cell; 2], mode: &str) -> Result<()> {
    let [prior, next] = [&before.1, &after.1];
    ensure!(
        prior.len() == 264
            && next.len() == 264
            && prior[..208] == next[..208]
            && prior[240..256] == next[240..256]
            && before.0.lock() == after.0.lock()
            && script_type(before)? == script_type(after)?
            && hex_field(leg, "pool")? == script_type(before)?.calc_script_hash().as_slice(),
        "route changed pool identity, domain, fee or LP supply"
    );
    let revision = |bytes: &[u8]| u64::from_le_bytes(bytes[256..264].try_into().expect("fixed pool layout"));
    ensure!(revision(prior).checked_add(1) == Some(revision(next)), "routed pool revision did not advance");
    let asset_a = hex0x(&prior[32..64]);
    let asset_b = hex0x(&prior[64..96]);
    let [sold, bought] = if leg["currencies"] == json!([asset_a, asset_b]) {
        [208, 224]
    } else {
        ensure!(leg["currencies"] == json!([asset_b, asset_a]), "route leg assets differ from pool");
        [224, 208]
    };
    let [input, output] = [u128::from(number(&leg["input"])?), u128::from(number(&leg["output"])?)];
    let [x, y] = [read_amount(&prior[sold..])?, read_amount(&prior[bought..])?];
    ensure!(
        (1..=MAX_AMOUNT).contains(&input)
            && (1..y).contains(&output)
            && read_amount(&next[sold..])? == x + input
            && read_amount(&next[bought..])? == y - output,
        "signed pool reserve movements differ from quoted amounts"
    );
    let fee = u128::from(u64::from_le_bytes(prior[192..200].try_into()?));
    let scale = 10_000u128;
    ensure!(x > 0 && fee < scale, "invalid reserve or fee for routed price");
    let adjusted = input * (scale - fee);
    match mode {
        "exact-input" => ensure!(output == y * adjusted / (x * scale + adjusted), "wrong floor-priced output"),
        "exact-output" => ensure!(input == (x * output * scale).div_ceil((y - output) * (scale - fee)), "wrong ceil-priced input"),
        _ => anyhow::bail!("unknown route amount mode"),
    }
    Ok(())
}
