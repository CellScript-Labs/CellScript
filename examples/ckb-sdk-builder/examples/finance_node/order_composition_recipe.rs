//! Compose existing order settlement and shared-payment Cells through Recipe.

use super::{
    backend::{Backend, Cell, Program},
    bundle, checked_operation, checked_operation_for_programs,
    protocol::{Programs, SwapAmount},
    quote::{FillQuote, SwapQuote},
    recipe_builder::{group_entry, Candidate, RecipeBuilder},
    recovery::{FinanceIntent, FinanceIntentParameters},
};
use anyhow::{ensure, Context, Result};
use cellscript::{
    protocol_bundle::{
        recipe::{RecipeAction, RecipeRole},
        ProtocolCellLocation::Input,
    },
    EntryWitnessArg as Arg,
};
use ckb_types::{core::TransactionView, packed, prelude::*};
use serde_json::{json, Value};
use std::ops::Range;

fn ports(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.into()).collect()
}

struct Cells {
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
}

impl Cells {
    fn read(reference: &TransactionView) -> Self {
        Self {
            inputs: reference.inputs().into_iter().map(|input| input.previous_output()).collect(),
            outputs: reference.outputs().into_iter().zip(reference.outputs_data().into_iter().map(|bytes| bytes.raw_data())).collect(),
        }
    }

    fn tail(&self, recipe: &mut RecipeBuilder<'_>, inputs: usize, outputs: usize, children: &mut Vec<String>) -> Result<()> {
        let input = &self.inputs[inputs..];
        let output = &self.outputs[outputs..];
        ensure!(input.len() == output.len(), "whole-Cell refunds have different extents");
        if !input.is_empty() {
            let names = (0..input.len()).map(|index| format!("refund-{index}")).collect::<Vec<_>>();
            recipe.action(
                "tail-refunds",
                RecipeAction { inputs: names.clone(), outputs: names, ..Default::default() },
                input.iter().cloned(),
                output.iter().cloned(),
            )?;
            children.push("tail-refunds".into());
        }
        Ok(())
    }
}

fn lock(node: &Backend, point: &packed::OutPoint) -> Result<packed::Script> {
    Ok(node.live.get(point).context("missing composition predecessor")?.0.lock())
}

fn root(recipe: &mut RecipeBuilder<'_>, name: &str, children: Vec<String>, result: RecipeRole) -> Result<()> {
    recipe.action(name, RecipeAction { children, requires: vec![result], ..Default::default() }, [], [])
}

fn index(layout: &cellscript::protocol_bundle::recipe::RecipePlan, action: &str, port: &str) -> Result<Arg> {
    Ok(Arg::U64(layout.input_index(action, port)?.try_into()?))
}

pub(super) fn fund(node: &Backend, programs: &Programs, reference: &TransactionView, allocation: bool) -> Result<Candidate> {
    let cells = Cells::read(reference);
    let (name, input, output, asset) = if allocation {
        ("fund-allocation", ports(&["asset", "capacity"]), ports(&["table", "left", "right", "payment", "retained", "change"]), 0)
    } else {
        ("fund-settlement", ports(&["capacity", "asset"]), ports(&["descriptor", "reserve", "offered", "change"]), 1)
    };
    let script = node
        .live
        .get(cells.inputs.get(asset).context("missing funding asset input")?)
        .context("unresolved funding asset")?
        .0
        .type_()
        .to_opt()
        .context("missing funding Type")?;
    let mut recipe = RecipeBuilder::default();
    recipe.action(
        name,
        RecipeAction {
            inputs: input,
            outputs: output,
            entry: Some(group_entry(&programs.asset, Input, "asset", &script)?),
            ..Default::default()
        },
        cells.inputs,
        cells.outputs,
    )?;
    recipe.witnesses([RecipeRole::new(name, "asset")], |_, _| Ok([programs.asset.witness(&[])?]));
    recipe.materialize(node, name, RecipeRole::new(name, "change"), |_, _, _| Ok(Vec::new()))
}

pub(super) fn submit(
    node: &mut Backend,
    programs: &Programs,
    reference: &TransactionView,
    parameters: FinanceIntentParameters,
    recipe: Option<&Candidate>,
    single: bool,
) -> Result<Vec<packed::OutPoint>> {
    let label = parameters.operation.clone();
    let intent = FinanceIntent::new(parameters)?;
    if single {
        let recipe = recipe.context("missing order composition funding Recipe")?;
        recipe.check_reference(reference)?;
        let cells = recipe
            .transaction
            .inputs()
            .into_iter()
            .map(|input| {
                let point = input.previous_output();
                let (output, data) = node.live.get(&point).context("unresolved funding Cell")?;
                Ok(cellscript_ckb_adapter::ProtocolBundleLiveCellObservation {
                    out_point: point,
                    output: output.clone(),
                    data: data.clone(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        intent.verify_candidate(&recipe.transaction, &cells)?;
        let signed = node.sign(&recipe.transaction)?;
        ensure!(
            signed.data().as_slice() == node.sign(reference)?.data().as_slice(),
            "Recipe changed signed order composition funding"
        );
        let points = node.commit(&signed, &label)?;
        recipe.record_settlement(node, Value::Null)?;
        let constraints = if label == "actual-buyer-funds-authenticated-allocation-plan" {
            "actual-resolved-inputs-and-packed-outputs"
        } else {
            "checked-against-actual-resolved-inputs-and-packed-outputs"
        };
        node.records.last_mut().context("missing funding commitment")?["application_policy"] = json!({
            "adapter_path":"ordinary-single-action","custom_groups":1,"protocol_bundle_evidence":"not-applicable",
            "candidate_constraints":constraints,"durable_recovery_journal":"not-used-for-this-funding-step"
        });
        return Ok(points);
    }
    let installed = programs.all();
    if let Some(recipe) = recipe {
        let prepared = recipe.prepare(node, &installed, reference)?;
        let points = checked_operation_for_programs(node, &installed, &prepared, intent, &label, None, Some(reference))?;
        recipe.record_settlement(node, prepared.report["offline_report"]["bundle_hash"].clone())?;
        return Ok(points);
    }
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &installed, node, reference)?;
    checked_operation(node, programs, &prepared, intent, &label)
}

pub(super) fn release(node: &Backend, programs: &Programs, reference: &TransactionView, allocation: bool) -> Result<Candidate> {
    let cells = Cells::read(reference);
    let (name, input, output, verifier) = if allocation {
        (
            "release-allocation",
            ports(&["state", "left", "right", "asset", "authorizer"]),
            ports(&["state", "left", "right", "asset", "change"]),
            &programs.allocation,
        )
    } else {
        (
            "release-settlement",
            ports(&["state", "asset", "descriptor", "authorizer"]),
            ports(&["asset", "change"]),
            &programs.settlement,
        )
    };
    let program = verifier.as_ref().context("missing composition release program")?;
    let controller = lock(node, cells.inputs.first().context("missing release input")?)?;
    let mut recipe = RecipeBuilder::default();
    recipe.action(
        name,
        RecipeAction {
            inputs: input,
            outputs: output,
            entry: Some(group_entry(program, Input, "state", &controller)?),
            ..Default::default()
        },
        cells.inputs,
        cells.outputs,
    )?;
    recipe.witnesses([RecipeRole::new(name, "state"), RecipeRole::new(name, "asset")], |_, plan| {
        let authorizer = index(plan, name, "authorizer")?;
        let args =
            if allocation { vec![Arg::U64(1), authorizer] } else { vec![Arg::U64(1), index(plan, name, "descriptor")?, authorizer] };
        Ok([program.witness(&args)?, programs.asset.witness(&[])?])
    });
    recipe.materialize(node, name, RecipeRole::new(name, "change"), |_, _, _| Ok(Vec::new()))
}

fn order_action(
    node: &Backend,
    program: &Program,
    recipe: &mut RecipeBuilder<'_>,
    name: &str,
    cells: (&[packed::OutPoint], &[Cell]),
    output_ports: &[&str],
    requires: Vec<RecipeRole>,
) -> Result<()> {
    let (inputs, outputs) = cells;
    recipe.action(
        name,
        RecipeAction {
            inputs: ports(&["state", "escrow"]),
            outputs: ports(output_ports),
            requires,
            entry: Some(group_entry(program, Input, "state", &lock(node, &inputs[0])?)?),
            ..Default::default()
        },
        inputs.iter().cloned(),
        outputs.iter().cloned(),
    )
}

pub(super) fn direct(
    node: &Backend,
    programs: &Programs,
    reference: &TransactionView,
    swap: SwapQuote,
    quote: FillQuote,
    payment_issuer: [u8; 32],
) -> Result<Candidate> {
    let cells = Cells::read(reference);
    ensure!(cells.inputs.len() >= 9 && cells.outputs.len() >= 10, "missing direct settlement Cells");
    let mut recipe = RecipeBuilder::default();
    let program = programs.settlement.as_ref().context("missing direct settlement program")?;
    let order = programs.order.as_ref().context("missing order program")?;
    let controller = lock(node, &cells.inputs[5])?;
    let settlement_hash = controller.calc_script_hash().unpack();
    let names = ports(&["state", "reserve-a", "reserve-b"]);
    recipe.action(
        "pool",
        RecipeAction {
            inputs: names.clone(),
            outputs: names,
            results: ports(&["proceeds"]),
            entry: Some(group_entry(&programs.pool, Input, "state", &lock(node, &cells.inputs[0])?)?),
            ..Default::default()
        },
        cells.inputs[..3].iter().cloned(),
        cells.outputs[..3].iter().cloned(),
    )?;
    order_action(
        node,
        order,
        &mut recipe,
        "order",
        (&cells.inputs[3..5], &cells.outputs[3..6]),
        &["state", "escrow", "maker-payment"],
        vec![RecipeRole::new("pool", "proceeds")],
    )?;
    recipe.action(
        "settlement",
        RecipeAction {
            inputs: ports(&["capacity", "asset", "descriptor", "authorizer"]),
            outputs: ports(&["change", "asset", "descriptor", "authorizer"]),
            requires: vec![RecipeRole::new("pool", "state"), RecipeRole::new("order", "maker-payment")],
            entry: Some(group_entry(program, Input, "capacity", &controller)?),
            ..Default::default()
        },
        cells.inputs[5..9].iter().cloned(),
        cells.outputs[6..10].iter().cloned(),
    )?;
    let mut children = ports(&["pool", "order", "settlement"]);
    cells.tail(&mut recipe, 9, 10, &mut children)?;
    root(&mut recipe, "order-pool-settlement", children, RecipeRole::new("settlement", "asset"))?;
    recipe.witnesses(
        [
            RecipeRole::new("pool", "state"),
            RecipeRole::new("pool", "reserve-a"),
            RecipeRole::new("pool", "reserve-b"),
            RecipeRole::new("order", "state"),
            RecipeRole::new("order", "escrow"),
            RecipeRole::new("settlement", "capacity"),
        ],
        |_, plan| {
            let pool = [plan.input_index("pool", "state")?.try_into()?, plan.output_index("pool", "state")?.try_into()?];
            let order_output = Arg::U64(plan.output_index("order", "state")?.try_into()?);
            Ok([
                super::protocol::composed_swap_witness(
                    programs,
                    pool,
                    swap.direction,
                    SwapAmount::ExactInput { gross: swap.amount_in, minimum_output: swap.amount_out },
                )?,
                programs.asset.witness(&[])?,
                programs.asset.witness(&[])?,
                order.witness(&[
                    Arg::U64(4),
                    index(plan, "order", "state")?,
                    order_output,
                    Arg::U128(quote.sold),
                    Arg::U128(quote.paid),
                    Arg::Hash(settlement_hash),
                    Arg::Hash(payment_issuer),
                ])?,
                programs.escrow.witness(&[])?,
                program.witness(&[Arg::U64(0), index(plan, "settlement", "descriptor")?, index(plan, "settlement", "authorizer")?])?,
            ])
        },
    );
    recipe.materialize(node, "order-pool-settlement", RecipeRole::new("settlement", "change"), |_, _, _| Ok(Vec::new()))
}

pub(super) struct Payments {
    pub(super) quotes: [FillQuote; 2],
    pub(super) outputs: Range<usize>,
    pub(super) by_order: [Vec<usize>; 2],
    pub(super) payment_issuer: [u8; 32],
}

pub(super) fn allocate(node: &Backend, programs: &Programs, reference: &TransactionView, payment: Payments) -> Result<Candidate> {
    let cells = Cells::read(reference);
    let Payments { quotes, outputs, by_order, payment_issuer } = payment;
    let change = outputs.end + 2;
    ensure!(cells.inputs.len() >= 9 && cells.outputs.len() > change && outputs.start == 4, "missing shared allocation Cells");
    let mut recipe = RecipeBuilder::default();
    let allocator = programs.allocation.as_ref().context("missing allocation program")?;
    let order = programs.order.as_ref().context("missing order program")?;
    let script = lock(node, &cells.inputs[0])?;
    let allocation_hash = script.calc_script_hash().unpack();
    let names = outputs.clone().map(|output| format!("maker-{output}")).collect::<Vec<_>>();
    let pay = |output| RecipeRole::new("payments", format!("maker-{output}"));
    let order_names = ["order-0", "order-1"];
    let mut requires = order_names.map(|name| RecipeRole::new(name, "state")).to_vec();
    requires.extend(outputs.clone().map(pay));
    recipe.action(
        "allocation",
        RecipeAction {
            inputs: ports(&["table"]),
            results: ports(&["settlement"]),
            requires,
            entry: Some(group_entry(allocator, Input, "table", &script)?),
            ..Default::default()
        },
        [cells.inputs[0].clone()],
        [],
    )?;
    for (i, name) in order_names.into_iter().enumerate() {
        let start = 1 + 3 * i;
        order_action(
            node,
            order,
            &mut recipe,
            name,
            (&cells.inputs[start..start + 2], &cells.outputs[2 * i..2 * i + 2]),
            &["state", "escrow"],
            by_order[i].iter().copied().map(pay).collect(),
        )?;
        let quote = quotes[i];
        recipe.witnesses([RecipeRole::new(name, "state"), RecipeRole::new(name, "escrow")], move |_, plan| {
            let successor = Arg::U64(plan.output_index(name, "state")?.try_into()?);
            Ok([
                order.witness(&[
                    Arg::U64(6),
                    index(plan, name, "state")?,
                    successor,
                    Arg::U128(quote.sold),
                    Arg::U128(quote.paid),
                    Arg::Hash(allocation_hash),
                    Arg::Hash(payment_issuer),
                ])?,
                programs.escrow.witness(&[])?,
            ])
        });
    }
    recipe.action(
        "left-capacity",
        RecipeAction { inputs: ports(&["funding"]), ..Default::default() },
        [cells.inputs[3].clone()],
        [],
    )?;
    recipe.action(
        "buyer",
        RecipeAction {
            inputs: ports(&["capacity", "payment", "authorizer"]),
            outputs: ports(&["bought", "retained", "change"]),
            requires: vec![RecipeRole::new("allocation", "settlement")],
            ..Default::default()
        },
        cells.inputs[6..9].iter().cloned(),
        cells.outputs[outputs.end..=change].iter().cloned(),
    )?;
    recipe.action(
        "payments",
        RecipeAction { outputs: names, ..Default::default() },
        [],
        cells.outputs[outputs.clone()].iter().cloned(),
    )?;
    let mut children = ports(&["allocation", "order-0", "left-capacity", "order-1", "payments", "buyer"]);
    cells.tail(&mut recipe, 9, change + 1, &mut children)?;
    root(&mut recipe, "shared-order-allocation", children, RecipeRole::new("buyer", "bought"))?;
    recipe.witnesses([RecipeRole::new("allocation", "table"), RecipeRole::new("buyer", "payment")], |_, plan| {
        for slot in outputs.clone() {
            let role = pay(slot);
            ensure!(plan.output_index(&role.action, &role.port)? == slot, "allocation payment differs from the committed table");
        }
        Ok([allocator.witness(&[Arg::U64(0), index(plan, "buyer", "authorizer")?])?, programs.asset.witness(&[])?])
    });
    recipe.materialize(node, "shared-order-allocation", RecipeRole::new("buyer", "change"), |_, _, _| Ok(Vec::new()))
}
