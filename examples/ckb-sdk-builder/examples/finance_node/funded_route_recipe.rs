//! Bind route custody, pool transitions and the existing Hook result to a Recipe.

use super::{pool_witness, Backend, Programs};
use crate::{
    backend::Cell,
    quote::SwapQuote,
    recipe_builder::{group_entry, Candidate, RecipeBuilder},
    route_hook::Delivery,
};
use anyhow::{ensure, Context, Result};
use cellscript::{
    protocol_bundle::{
        recipe::{RecipeAction, RecipeRole},
        ProtocolCellLocation::{Input, Output},
    },
    EntryWitnessArg as Arg,
};
use ckb_types::packed;

fn ports(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.into()).collect()
}

pub(super) fn fund(node: &Backend, programs: &Programs, inputs: &[packed::OutPoint; 2], outputs: &[Cell; 4]) -> Result<Candidate> {
    let mut recipe = RecipeBuilder::default();
    let asset =
        node.live.get(&inputs[0]).context("missing route funding asset")?.0.type_().to_opt().context("missing funding Type")?;
    recipe.action(
        "fund-route",
        RecipeAction {
            inputs: ports(&["asset-in", "funding"]),
            outputs: ports(&["asset-in", "capacity", "descriptor", "change"]),
            entry: Some(group_entry(&programs.asset, Input, "asset-in", &asset)?),
            ..Default::default()
        },
        inputs.iter().cloned(),
        outputs.iter().cloned(),
    )?;
    recipe.witnesses([RecipeRole::new("fund-route", "asset-in")], |_, _| Ok([programs.asset.witness(&[])?]));
    recipe.materialize(node, "fund-route", RecipeRole::new("fund-route", "change"), |_, _, _| Ok(Vec::new()))
}

pub(super) struct Settlement<'a> {
    pub(super) inputs: &'a [packed::OutPoint],
    pub(super) outputs: &'a [Cell],
    pub(super) tails: &'a [packed::OutPoint],
    pub(super) headers: &'a [packed::Byte32],
    pub(super) quotations: &'a [SwapQuote; 2],
    pub(super) mode: u64,
}

pub(super) fn settle(node: &Backend, programs: &Programs, route: Settlement<'_>) -> Result<Candidate> {
    let Settlement { inputs, outputs, tails, headers, quotations, mode } = route;
    let hook = programs.route_hook.as_ref();
    let with_receipt = hook.is_some_and(|hook| hook.delivery == Delivery::Receipt);
    ensure!(
        inputs.len() == 10 + usize::from(hook.is_some())
            && outputs.len() == 11 + usize::from(hook.is_some()) + usize::from(with_receipt),
        "funded route Recipe has an unexpected Cell layout"
    );
    let mut recipe = RecipeBuilder::default();
    let mut children = ports(&["pool-x", "pool-y", "settlement"]);
    for (index, name) in ["pool-x", "pool-y"].into_iter().enumerate() {
        let start = index * 3;
        let lock = node.live.get(&inputs[start]).context("missing pool predecessor")?.0.lock();
        recipe.action(
            name,
            RecipeAction {
                inputs: ports(&["state", "reserve-a", "reserve-b"]),
                outputs: ports(&["state", "reserve-a", "reserve-b"]),
                results: ports(&["proceeds"]),
                requires: (index == 1).then(|| RecipeRole::new("pool-x", "proceeds")).into_iter().collect(),
                entry: Some(group_entry(&programs.pool, Input, "state", &lock)?),
                ..Default::default()
            },
            inputs[start..start + 3].iter().cloned(),
            outputs[start..start + 3].iter().cloned(),
        )?;
        recipe.witnesses([RecipeRole::new(name, "state")], move |_, layout| {
            let input = layout.input_index(name, "state")?;
            let output = layout.output_index(name, "state")?;
            Ok([pool_witness(programs, mode, quotations[index], [input.try_into()?, output.try_into()?])?])
        });
    }
    recipe.witnesses(
        [RecipeRole::new("pool-x", "reserve-a"), RecipeRole::new("pool-x", "reserve-b"), RecipeRole::new("pool-y", "reserve-b")],
        |_, _| Ok([programs.asset.witness(&[])?, programs.asset.witness(&[])?, programs.asset.witness(&[])?]),
    );
    let mut results = vec![RecipeRole::new("pool-x", "state"), RecipeRole::new("pool-y", "proceeds")];
    if let Some(hook) = hook {
        recipe.action(
            "manager",
            RecipeAction { inputs: ports(&["funding"]), outputs: ports(&["change"]), ..Default::default() },
            [inputs[10].clone()],
            [outputs[11].clone()],
        )?;
        let mut approval = RecipeAction {
            requires: vec![
                RecipeRole::new("pool-x", "state"),
                RecipeRole::new("pool-y", "state"),
                RecipeRole::new("manager", "change"),
            ],
            ..Default::default()
        };
        let receipt = if with_receipt {
            let output = &outputs[12];
            let script = output.0.type_().to_opt().context("missing route receipt Type")?;
            approval.outputs.push("approval".into());
            approval.entry = Some(group_entry(&hook.callback, Output, "approval", &script)?);
            Some(output.clone())
        } else {
            approval.results.push("approval".into());
            None
        };
        recipe.action("hook", approval, [], receipt)?;
        children.extend(ports(&["manager", "hook"]));
        results.push(RecipeRole::new("hook", "approval"));
    }
    let controller = node.live.get(&inputs[6]).context("missing route custody input")?.0.lock();
    recipe.action(
        "settlement",
        RecipeAction {
            inputs: ports(&["asset-in", "capacity", "descriptor", "authorizer"]),
            outputs: ports(&["asset-in", "asset-out", "change", "descriptor", "authorizer"]),
            requires: results,
            entry: Some(group_entry(&programs.route, Input, "asset-in", &controller)?),
            ..Default::default()
        },
        inputs[6..10].iter().cloned(),
        outputs[6..11].iter().cloned(),
    )?;
    recipe.witnesses([RecipeRole::new("settlement", "asset-in")], |_, layout| {
        let descriptor = layout.input_index("settlement", "descriptor")?;
        let authorizer = layout.input_index("settlement", "authorizer")?;
        Ok([programs.route.witness(&[Arg::U64(mode), Arg::U64(descriptor.try_into()?), Arg::U64(authorizer.try_into()?)])?])
    });
    if !tails.is_empty() {
        let mut selected = tails.to_vec();
        ensure!(selected.len() >= 2, "route tail permutation requires two Cells");
        selected.swap(0, 1);
        let refunds = selected
            .iter()
            .map(|point| node.live.get(point).context("missing route tail Cell").cloned())
            .collect::<Result<Vec<_>>>()?;
        let names = (0..tails.len()).map(|index| format!("refund-{index}")).collect::<Vec<_>>();
        recipe.action(
            "tail-refunds",
            RecipeAction { inputs: names.clone(), outputs: names, ..Default::default() },
            selected,
            refunds,
        )?;
        children.push("tail-refunds".into());
    }
    recipe.action(
        "funded-route",
        RecipeAction { children, requires: vec![RecipeRole::new("settlement", "asset-out")], ..Default::default() },
        [],
        [],
    )?;
    let mut candidate =
        recipe.materialize_with_headers(node, "funded-route", RecipeRole::new("settlement", "change"), headers, |_, _, _| {
            Ok(Vec::new())
        })?;
    if let Some(hook) = hook {
        candidate.transaction = hook.bind_dependency(node, &candidate.transaction)?;
    }
    Ok(candidate)
}

pub(super) fn release(
    node: &Backend,
    programs: &Programs,
    inputs: &[packed::OutPoint],
    outputs: &[Cell],
    with_proceeds: bool,
) -> Result<Candidate> {
    let mut recipe = RecipeBuilder::default();
    let (input_ports, output_ports, first) = if with_proceeds {
        (
            ports(&["capacity", "asset-in", "asset-out", "descriptor", "authorizer"]),
            ports(&["asset-in", "asset-out", "change"]),
            "capacity",
        )
    } else {
        (ports(&["asset-in", "capacity", "descriptor", "authorizer"]), ports(&["asset-in", "change"]), "asset-in")
    };
    let controller =
        node.live.get(inputs.first().context("missing custody predecessor")?).context("unresolved route custody")?.0.lock();
    recipe.action(
        "release-route",
        RecipeAction {
            inputs: input_ports,
            outputs: output_ports,
            entry: Some(group_entry(&programs.route, Input, first, &controller)?),
            ..Default::default()
        },
        inputs.iter().cloned(),
        outputs.iter().cloned(),
    )?;
    recipe.witnesses([RecipeRole::new("release-route", first)], |_, layout| {
        let descriptor = layout.input_index("release-route", "descriptor")?;
        let authorizer = layout.input_index("release-route", "authorizer")?;
        Ok([programs.route.witness(&[Arg::U64(2), Arg::U64(descriptor.try_into()?), Arg::U64(authorizer.try_into()?)])?])
    });
    if with_proceeds {
        recipe.witnesses([RecipeRole::new("release-route", "asset-in"), RecipeRole::new("release-route", "asset-out")], |_, _| {
            Ok([programs.asset.witness(&[])?, programs.asset.witness(&[])?])
        });
    }
    recipe.materialize(node, "release-route", RecipeRole::new("release-route", "change"), |_, _, _| Ok(Vec::new()))
}
