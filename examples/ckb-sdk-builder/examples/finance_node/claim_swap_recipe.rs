//! Bind Claim swap Actions and existing domain encoders to named Recipe slots.

use super::*;
use crate::recipe_builder::{Candidate, RecipeBuilder};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeEntry, RecipeRole},
    ProtocolCellLocation, ProtocolEntryIdentity, ProtocolEntryKind, ProtocolScriptRole,
};

const CLAIM_INPUTS: [&str; 3] = ["vault", "backing", "ticket"];
const CLAIM_OUTPUTS: [&str; 4] = ["vault", "backing", "payout", "residual"];
const POOL_PORTS: [&str; 3] = ["pool", "reserve_a", "reserve_b"];

pub(super) fn pool_entry(programs: &Programs, script: &packed::Script) -> Result<RecipeEntry> {
    Ok(RecipeEntry {
        location: ProtocolCellLocation::Input,
        port: "pool".into(),
        slot_action: None,
        entry: ProtocolEntryIdentity { kind: ProtocolEntryKind::Lock, name: programs.pool.pool.entry.clone() },
        script_role: ProtocolScriptRole::Lock,
        script: bundle::script_identity(script)?,
    })
}

pub(super) fn add_claim<'a>(
    recipe: &mut RecipeBuilder<'a>,
    node: &Backend,
    programs: &'a Programs,
    index: usize,
    leg: &Leg,
    snapshot: &ClaimSwapLeg,
    quote: &ClaimSwapQuote,
) -> Result<String> {
    let exchange = format!("exchange-{index}");
    let redeem = format!("redeem-{index}");
    let swap = format!("swap-{index}");
    let payout = RecipeRole::new(&redeem, "payout");
    recipe.action(
        &exchange,
        RecipeAction {
            children: vec![redeem.clone(), swap.clone()],
            requires: vec![payout.clone(), RecipeRole::new(&swap, "pool")],
            ..Default::default()
        },
        [],
        [],
    )?;
    let (claim_outputs, pool_outputs) = claim_swap_outputs(node, programs, leg, quote)?;
    recipe.action(
        &redeem,
        RecipeAction {
            inputs: CLAIM_INPUTS.map(str::to_owned).into(),
            outputs: CLAIM_OUTPUTS.map(str::to_owned).into(),
            entry: Some(RecipeEntry {
                location: ProtocolCellLocation::Input,
                port: "ticket".into(),
                slot_action: None,
                entry: ProtocolEntryIdentity { kind: ProtocolEntryKind::Action, name: programs.claims.entry.clone() },
                script_role: ProtocolScriptRole::Type,
                script: bundle::script_identity(&leg.vault.layout.claim_type)?,
            }),
            ..Default::default()
        },
        snapshot.inputs[..3].iter().cloned(),
        claim_outputs,
    )?;
    recipe.action(
        &swap,
        RecipeAction {
            inputs: POOL_PORTS.map(str::to_owned).into(),
            outputs: POOL_PORTS.map(str::to_owned).into(),
            requires: vec![payout],
            entry: Some(pool_entry(programs, &leg.pool.controller)?),
            ..Default::default()
        },
        snapshot.inputs[3..].iter().cloned(),
        pool_outputs,
    )?;
    recipe.witnesses([RecipeRole::new(&redeem, "vault"), RecipeRole::new(&redeem, "ticket")], move |_, layout| {
        let vault = layout.input_index(&redeem, "vault")? as u64;
        let successor = layout.output_index(&redeem, "vault")? as u64;
        programs
            .witness(&[(0, vault, successor), (1, vault, successor)])?
            .try_into()
            .ok()
            .context("Claim entry must encode two witnesses")
    });
    let direction = leg.direction;
    let amount = SwapAmount::ExactOutput { output: quote.swap.amount_out, maximum_input: quote.maximum_input };
    recipe.witnesses([RecipeRole::new(&swap, "pool")], move |_, layout| {
        let input = layout.input_index(&swap, "pool")? as u64;
        let output = layout.output_index(&swap, "pool")? as u64;
        Ok([protocol::composed_swap_witness(&programs.pool, [input, output], direction, amount)?])
    });
    Ok(exchange)
}

pub(super) fn candidate(
    node: &Backend,
    programs: &Programs,
    payer: u8,
    fee: packed::OutPoint,
    legs: &[Leg],
    snapshots: &[ClaimSwapLeg],
    quotes: &[ClaimSwapQuote],
) -> Result<Candidate> {
    ensure!(legs.len() == snapshots.len() && legs.len() == quotes.len(), "Claim Recipe legs, snapshots and quotes differ");
    let mut recipe = RecipeBuilder::default();
    let actions = legs
        .iter()
        .zip(snapshots)
        .zip(quotes)
        .enumerate()
        .map(|(i, ((leg, snapshot), quote))| add_claim(&mut recipe, node, programs, i, leg, snapshot, quote))
        .collect::<Result<Vec<_>>>()?;
    recipe.finish(node, payer, fee, actions)
}
