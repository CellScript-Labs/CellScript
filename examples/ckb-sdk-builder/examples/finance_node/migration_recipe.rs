//! Project LP migration steps onto the existing pool and share entries.

use super::{transaction_outputs, Backend, Cell, Programs, TransactionView};
use crate::{
    backend::Program,
    recipe_builder::{group_entry, Candidate, RecipeBuilder},
};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeEntry, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};
use ckb_types::{bytes::Bytes, packed, prelude::*};
use std::ops::Range;

const POOL: &[&str] = &["pool", "reserve-a", "reserve-b"];
const ROOT: &str = "liquidity-migration";

fn ports(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).into()).collect()
}

struct Draft<'a> {
    node: &'a Backend,
    reference: &'a TransactionView,
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
    recipe: RecipeBuilder<'a>,
}

impl<'a> Draft<'a> {
    fn new(node: &'a Backend, reference: &'a TransactionView, inputs: usize, outputs: usize) -> Result<Self> {
        ensure!(reference.inputs().len() == inputs && reference.outputs().len() == outputs, "unexpected migration Cell layout");
        Ok(Self {
            node,
            reference,
            inputs: reference.input_pts_iter().collect(),
            outputs: transaction_outputs(reference).collect(),
            recipe: RecipeBuilder::default(),
        })
    }

    fn lock(&self, program: &Program, slot: usize, port: &str) -> Result<RecipeEntry> {
        let script = self.node.live.get(&self.inputs[slot]).context("missing migration predecessor")?.0.lock();
        group_entry(program, Input, port, &script)
    }

    fn shares(
        &self,
        program: &Program,
        location: cellscript::protocol_bundle::ProtocolCellLocation,
        slot: usize,
    ) -> Result<RecipeEntry> {
        let output = match location {
            Input => &self.node.live.get(&self.inputs[slot]).context("missing migration share predecessor")?.0,
            Output => &self.outputs[slot].0,
        };
        group_entry(program, location, "shares", &output.type_().to_opt().context("missing migration LP Type")?)
    }

    fn action(&mut self, name: &str, action: RecipeAction, inputs: Range<usize>, outputs: Range<usize>) -> Result<()> {
        self.recipe.action(name, action, self.inputs[inputs].iter().cloned(), self.outputs[outputs].iter().cloned())
    }

    fn phase(&mut self, name: &str, dependencies: Vec<RecipeRole>, result: &str) -> Result<RecipeRole> {
        self.action(name, RecipeAction { results: ports(&[result]), requires: dependencies, ..Default::default() }, 0..0, 0..0)?;
        Ok(RecipeRole::new(name, result))
    }

    fn finish(
        self,
        children: &[&str],
        required: RecipeRole,
        change: RecipeRole,
        encode: impl FnOnce(&cellscript::protocol_bundle::recipe::RecipePlan, &mut [packed::WitnessArgs]) -> Result<()>,
    ) -> Result<Candidate> {
        let Self { node, reference, mut recipe, .. } = self;
        recipe.action(ROOT, RecipeAction { children: ports(children), requires: vec![required], ..Default::default() }, [], [])?;
        let mut candidate = recipe.materialize(node, ROOT, change, |layout, _, _| {
            let mut witnesses = reference
                .witnesses()
                .into_iter()
                .map(|item| packed::WitnessArgs::from_slice(&item.raw_data()))
                .collect::<Result<Vec<_>, _>>()?;
            encode(layout, &mut witnesses)?;
            Ok(witnesses)
        })?;
        candidate.transaction =
            candidate.transaction.as_advanced_builder().set_cell_deps(reference.cell_deps().into_iter().collect()).build();
        Ok(candidate)
    }
}

pub(super) fn funded(node: &Backend, programs: &Programs, reference: &TransactionView, swap: bool) -> Result<Candidate> {
    let [input, output] = if swap { [9, 12] } else { [5, 7] };
    let mut draft = Draft::new(node, reference, input + 6, output + 7)?;
    draft.action(
        "source",
        RecipeAction {
            inputs: ports(&["pool", "reserve-a", "reserve-b", "funding"]),
            outputs: ports(&["pool", "reserve-a", "reserve-b", "principal-a", "principal-b"]),
            entry: Some(draft.lock(&programs.pool, 0, "pool")?),
            ..Default::default()
        },
        0..4,
        0..5,
    )?;
    draft.action(
        "source-shares",
        RecipeAction {
            inputs: ports(&["shares"]),
            outputs: ports(&["retained", "change"]),
            entry: Some(draft.shares(&programs.lp, Input, 4)?),
            ..Default::default()
        },
        4..5,
        5..7,
    )?;
    let principal = draft.phase(
        "withdrawal",
        vec![
            RecipeRole::new("source", "principal-a"),
            RecipeRole::new("source", "principal-b"),
            RecipeRole::new("source-shares", "retained"),
        ],
        "principal",
    )?;
    let next = if swap {
        draft.action(
            "rebalance",
            RecipeAction {
                inputs: ports(&["pool", "reserve-a", "reserve-b", "funding"]),
                outputs: ports(&["pool", "reserve-a", "reserve-b", "payout", "remaining"]),
                results: ports(&["proceeds"]),
                requires: vec![principal],
                entry: Some(draft.lock(&programs.pool, 5, "pool")?),
                ..Default::default()
            },
            5..9,
            7..12,
        )?;
        RecipeRole::new("rebalance", "proceeds")
    } else {
        draft.phase("skip", vec![principal], "proceeds")?
    };
    draft.action(
        "destination",
        RecipeAction {
            inputs: ports(&["pool", "reserve-a", "reserve-b", "funding", "asset-a", "asset-b"]),
            outputs: ports(&["pool", "reserve-a", "reserve-b", "refund-a", "refund-b"]),
            requires: vec![next],
            entry: Some(draft.lock(&programs.pool, input, "pool")?),
            ..Default::default()
        },
        input..input + 6,
        output..output + 5,
    )?;
    draft.action(
        "destination-shares",
        RecipeAction {
            outputs: ports(&["shares", "change"]),
            requires: vec![RecipeRole::new("destination", "pool")],
            entry: Some(draft.shares(&programs.lp, Output, output + 5)?),
            ..Default::default()
        },
        0..0,
        output + 5..output + 7,
    )?;
    let branch = if swap { "rebalance" } else { "skip" };
    draft.finish(
        &["source", "source-shares", "withdrawal", branch, "destination", "destination-shares"],
        RecipeRole::new("destination-shares", "shares"),
        RecipeRole::new("destination-shares", "change"),
        |layout, _| {
            ensure!(
                layout.input_index("destination", "pool")? == input && layout.output_index("destination", "pool")? == output,
                "migration shifted the signed deposit coordinates"
            );
            if swap {
                ensure!(
                    layout.input_index("rebalance", "pool")? == 5 && layout.output_index("rebalance", "pool")? == 7,
                    "migration shifted the signed rebalance coordinates"
                );
            }
            Ok(())
        },
    )
}

pub(super) fn repeated(
    node: &Backend,
    programs: &Programs,
    reference: &TransactionView,
    owner: u8,
    proof: &[u8],
    swap: bool,
) -> Result<Candidate> {
    let mut draft = Draft::new(node, reference, 5, 7)?;
    draft.action(
        "shares",
        RecipeAction {
            inputs: ports(&["funding", "shares"]),
            outputs: ports(&["refund-a", "refund-b", "shares", "commitment"]),
            results: ports(&["burned"]),
            entry: Some(draft.shares(&programs.lp, Input, 4)?),
            ..Default::default()
        },
        3..5,
        3..7,
    )?;
    let principal = draft.phase("withdrawal", vec![RecipeRole::new("shares", "burned")], "principal")?;
    let branch = if swap { "rebalance" } else { "skip" };
    let principal = draft.phase(branch, vec![principal], "proceeds")?;
    let deposit = draft.phase("deposit", vec![principal], "settlement")?;
    draft.action(
        "pool",
        RecipeAction {
            inputs: ports(POOL),
            outputs: ports(POOL),
            requires: vec![deposit],
            entry: Some(draft.lock(&programs.pool, 0, "pool")?),
            ..Default::default()
        },
        0..3,
        0..3,
    )?;
    draft.finish(
        &["pool", "shares", "withdrawal", branch, "deposit"],
        RecipeRole::new("pool", "pool"),
        RecipeRole::new("shares", "commitment"),
        |layout, witnesses| {
            let base = layout.input_index("pool", "pool")?;
            witnesses[base] = super::protocol::witness(programs, node, 13, 0, 0, 0, 0, 0, 0, owner)?
                .as_builder()
                .output_type(Some(Bytes::copy_from_slice(proof)).pack())
                .build();
            Ok(())
        },
    )
}

fn program_at<'a>(node: &Backend, entries: &[&'a Program], point: &packed::OutPoint) -> Result<&'a Program> {
    let script = node.live.get(point).context("missing migration pool")?.0.lock();
    entries
        .iter()
        .copied()
        .find(|program| script.code_hash().as_slice() == ckb_hash::blake2b_256(program.code()))
        .context("missing installed migration pool entry")
}

pub(super) fn target(
    node: &Backend,
    programs: &Programs,
    entries: &[&Program],
    reference: &TransactionView,
    owner: u8,
    proof: &[u8],
    swap: bool,
) -> Result<Candidate> {
    let mut draft = Draft::new(node, reference, 8, 11)?;
    let source = program_at(node, entries, &draft.inputs[0])?;
    let destination = program_at(node, entries, &draft.inputs[3])?;
    draft.action(
        "source",
        RecipeAction {
            inputs: ports(POOL),
            outputs: ports(POOL),
            results: ports(&["principal"]),
            entry: Some(draft.lock(source, 0, "pool")?),
            ..Default::default()
        },
        0..3,
        0..3,
    )?;
    let branch = if swap { "rebalance" } else { "skip" };
    let proceeds = draft.phase(branch, vec![RecipeRole::new("source", "principal")], "proceeds")?;
    draft.action(
        "destination",
        RecipeAction {
            inputs: ports(POOL),
            outputs: ports(POOL),
            requires: vec![proceeds],
            entry: Some(draft.lock(destination, 3, "pool")?),
            ..Default::default()
        },
        3..6,
        3..6,
    )?;
    draft.action(
        "source-shares",
        RecipeAction {
            inputs: ports(&["funding", "shares"]),
            outputs: ports(&["remainder"]),
            requires: vec![RecipeRole::new("source", "pool")],
            entry: Some(draft.shares(&programs.lp, Input, 7)?),
            ..Default::default()
        },
        6..8,
        6..7,
    )?;
    draft.action(
        "destination-shares",
        RecipeAction {
            outputs: ports(&["shares"]),
            requires: vec![RecipeRole::new("destination", "pool")],
            entry: Some(draft.shares(&programs.lp, Output, 7)?),
            ..Default::default()
        },
        0..0,
        7..8,
    )?;
    draft.action(
        "wallet",
        RecipeAction {
            outputs: ports(&["refund-a", "refund-b", "commitment"]),
            requires: vec![RecipeRole::new("source-shares", "remainder"), RecipeRole::new("destination-shares", "shares")],
            ..Default::default()
        },
        0..0,
        8..11,
    )?;
    let mode = if proof.len() == 88 { 15 } else { 14 };
    draft.finish(
        &["source", branch, "destination", "source-shares", "destination-shares", "wallet"],
        RecipeRole::new("wallet", "commitment"),
        RecipeRole::new("wallet", "commitment"),
        |layout, witnesses| {
            let args = super::protocol::witness_args(node, mode, 0, 0, 0, 0, 0, 0, owner);
            let source_index = layout.input_index("source", "pool")?;
            let target_index = layout.input_index("destination", "pool")?;
            witnesses[source_index] =
                source.witness(&args)?.as_builder().output_type(Some(Bytes::copy_from_slice(proof)).pack()).build();
            witnesses[target_index] = destination.witness(&args)?;
            Ok(())
        },
    )
}
