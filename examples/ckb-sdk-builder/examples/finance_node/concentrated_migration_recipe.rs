//! Bind migration Cells, intermediate proceeds and receipts to Recipe actions.

use super::*;
use crate::recipe_builder::{group_entry, RecipeBuilder};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipePlan, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};

const WITHDRAWAL: &str = "withdrawal";
const DESTINATION: &str = "destination";
const EXPORT: &str = "export";
const IMPORT: &str = "import";
const SWAP_RECEIPT: &str = "swap-receipt";
const FUNDING_RECEIPT: &str = "funding-receipt";
const REFUND: &str = "refund";
const POOL_PORTS: [&str; 4] = ["pool", "reserve-a", "reserve-b", "position"];

struct LegAction {
    pool: &'static str,
    position: &'static str,
    selected_entry: &'static str,
    results: Vec<String>,
    requires: Vec<RecipeRole>,
    children: Vec<String>,
}

fn add_leg<'a>(
    recipe: &mut RecipeBuilder<'a>,
    leg: &Leg<'a>,
    outputs: Vec<Cell>,
    action: LegAction,
    encoded: [u8; ORDER_BYTES],
    proof: Option<Vec<u8>>,
) -> Result<()> {
    let LegAction { pool, position, selected_entry, results, requires, mut children } = action;
    let mut entry = group_entry(&leg.programs.position, Input, "position", &leg.position.script)?;
    entry.slot_action = Some(pool.into());
    if leg.programs.position.metadata.runtime.policy_artifact.is_some() {
        entry.entry.name = selected_entry.into();
    }
    recipe.action(
        position,
        RecipeAction { entry: Some(entry), requires, results: vec!["transition".into()], ..Default::default() },
        [],
        [],
    )?;
    children.insert(0, position.into());
    let ports = POOL_PORTS.map(str::to_owned);
    recipe.action(
        pool,
        RecipeAction {
            children,
            inputs: ports.clone().into(),
            outputs: ports.into(),
            results,
            requires: vec![RecipeRole::new(position, "transition")],
            entry: Some(group_entry(&leg.programs.pool, Input, "pool", &leg.pool.identity)?),
        },
        leg.position.cells.iter().cloned(),
        outputs,
    )?;
    let programs = leg.programs;
    let script = leg.position.script.clone();
    recipe.witnesses(["pool", "position"].map(|port| RecipeRole::new(pool, port)), move |_, layout| {
        Ok([
            pool_witness(&programs.pool, coordinates(layout, pool)?, proof)?,
            position_witness(&programs.position, &script, Some((selected_entry, &encoded)))?,
        ])
    });
    Ok(())
}

fn coordinates(layout: &RecipePlan, action: &str) -> Result<[Arg; 2]> {
    Ok([Arg::U64(layout.input_index(action, "pool")? as u64), Arg::U64(layout.output_index(action, "pool")? as u64)])
}

pub(super) fn compose(
    node: &Backend,
    [source, destination]: [&Leg<'_>; 2],
    order: Order,
    quote: &Quote,
    fee: packed::OutPoint,
    cells: MigrationCells<'_>,
) -> Result<Candidate> {
    let MigrationCells { legs: [source_cells, target_cells], receipts, refunds, change } = cells;
    let mut recipe = RecipeBuilder::default();
    let encoded = order.encode().context("invalid signed migration command")?;
    add_leg(
        &mut recipe,
        source,
        source_cells,
        LegAction {
            pool: WITHDRAWAL,
            position: EXPORT,
            selected_entry: "migrate_export",
            results: vec!["principal".into()],
            requires: Vec::new(),
            children: Vec::new(),
        },
        encoded,
        Some(quote.withdrawal.update.position_funding_proof().to_vec()),
    )?;

    let selected = quote.rebalance.is_some();
    let funding = if selected { "rebalance" } else { "skip" };
    recipe.action(
        funding,
        RecipeAction {
            requires: vec![RecipeRole::new(WITHDRAWAL, "principal")],
            results: vec!["inventory".into()],
            ..Default::default()
        },
        [],
        [],
    )?;
    let mut children = vec![funding.into()];
    let mut receipt_witnesses = Vec::new();
    let separate_funding = receipts.len() > 1;
    for (name, (program, output)) in [SWAP_RECEIPT, FUNDING_RECEIPT].into_iter().zip(receipts) {
        let script = output.0.type_().to_opt().context("missing migration receipt Type")?;
        let mut requires = vec![RecipeRole::new(funding, "inventory")];
        if name == FUNDING_RECEIPT || !separate_funding {
            requires.push(RecipeRole::new(IMPORT, "transition"));
        }
        recipe.action(
            name,
            RecipeAction {
                outputs: vec!["receipt".into()],
                requires,
                entry: Some(group_entry(program, Output, "receipt", &script)?),
                ..Default::default()
            },
            [],
            [output],
        )?;
        children.push(name.into());
        receipt_witnesses.push((name, program));
    }
    add_leg(
        &mut recipe,
        destination,
        target_cells,
        LegAction {
            pool: DESTINATION,
            position: IMPORT,
            selected_entry: "migrate_import",
            results: Vec::new(),
            requires: vec![RecipeRole::new(funding, "inventory")],
            children,
        },
        encoded,
        (!selected).then(|| quote.deposit.update.position_funding_proof().to_vec()),
    )?;
    recipe.action(
        REFUND,
        RecipeAction {
            outputs: ["a", "b"].map(str::to_owned).into(),
            requires: vec![RecipeRole::new(IMPORT, "transition")],
            ..Default::default()
        },
        [],
        refunds,
    )?;
    recipe.action(
        "fee",
        RecipeAction { inputs: vec!["funding".into()], outputs: vec!["change".into()], ..Default::default() },
        [fee],
        [change],
    )?;
    recipe.action(
        "migration",
        RecipeAction {
            children: [WITHDRAWAL, DESTINATION, REFUND, "fee"].map(str::to_owned).into(),
            requires: [RecipeRole::new(REFUND, "a"), RecipeRole::new(REFUND, "b")].into(),
            ..Default::default()
        },
        [],
        [],
    )?;
    let tape = quote.destination_tape(order, destination.pool.key.fee);
    recipe.materialize(node, "migration", RecipeRole::new("fee", "change"), move |layout, _, outputs| {
        let mut witnesses = Vec::new();
        if let Some(tape) = tape {
            // The range receipt reads the tape four slots after the Cell outputs.
            witnesses.resize(outputs + 4, packed::WitnessArgs::default());
            witnesses.push(packed::WitnessArgs::new_builder().output_type(Some(Bytes::from(tape)).pack()).build());
            for (action, program) in receipt_witnesses {
                let index = layout.output_index(action, "receipt")?;
                witnesses[index] = program.witness(&coordinates(layout, DESTINATION)?)?;
            }
        }
        Ok(witnesses)
    })
}
