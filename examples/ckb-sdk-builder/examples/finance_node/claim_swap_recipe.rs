//! Lower the named Claim swap Actions using the existing domain encoders.

use super::*;
use cellscript::protocol_bundle::{
    recipe::{Recipe, RecipeAction, RecipeEntry, RecipePlan, RecipeRole},
    ProtocolCellLocation, ProtocolEntryIdentity, ProtocolEntryKind, ProtocolScriptRole,
};
use std::collections::BTreeMap;

const CLAIM_INPUTS: [&str; 3] = ["vault", "backing", "ticket"];
const CLAIM_OUTPUTS: [&str; 4] = ["vault", "backing", "payout", "residual"];
const POOL_PORTS: [&str; 3] = ["pool", "reserve_a", "reserve_b"];

pub(super) struct Candidate {
    pub transaction: TransactionView,
    pub definition: Recipe,
    pub layout: RecipePlan,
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
    let mut actions = BTreeMap::new();
    let mut children = Vec::new();
    let mut inputs = BTreeMap::new();
    let mut outputs = BTreeMap::new();
    for (i, ((leg, snapshot), quote)) in legs.iter().zip(snapshots).zip(quotes).enumerate() {
        let exchange = format!("exchange-{i}");
        let redeem = format!("redeem-{i}");
        let swap = format!("swap-{i}");
        actions.insert(
            exchange.clone(),
            RecipeAction {
                children: vec![redeem.clone(), swap.clone()],
                requires: vec![RecipeRole::new(&redeem, "payout"), RecipeRole::new(&swap, "pool")],
                ..Default::default()
            },
        );
        let payout = RecipeRole::new(&redeem, "payout");
        actions.insert(
            redeem.clone(),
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
        );
        actions.insert(
            swap.clone(),
            RecipeAction {
                inputs: POOL_PORTS.map(str::to_owned).into(),
                outputs: POOL_PORTS.map(str::to_owned).into(),
                requires: vec![payout],
                entry: Some(RecipeEntry {
                    location: ProtocolCellLocation::Input,
                    port: "pool".into(),
                    slot_action: None,
                    entry: ProtocolEntryIdentity { kind: ProtocolEntryKind::Lock, name: programs.pool.pool.entry.clone() },
                    script_role: ProtocolScriptRole::Lock,
                    script: bundle::script_identity(&leg.pool.controller)?,
                }),
                ..Default::default()
            },
        );
        children.push(exchange);
        let (claim, pool) = claim_swap_outputs(node, programs, leg, quote)?;
        inputs.extend(
            CLAIM_INPUTS.into_iter().zip(&snapshot.inputs[..3]).map(|(name, input)| (RecipeRole::new(&redeem, name), input.clone())),
        );
        inputs.extend(
            POOL_PORTS.into_iter().zip(&snapshot.inputs[3..]).map(|(name, input)| (RecipeRole::new(&swap, name), input.clone())),
        );
        outputs.extend(CLAIM_OUTPUTS.into_iter().zip(claim).map(|(name, output)| (RecipeRole::new(&redeem, name), output)));
        outputs.extend(POOL_PORTS.into_iter().zip(pool).map(|(name, output)| (RecipeRole::new(&swap, name), output)));
    }
    actions
        .insert("fee".into(), RecipeAction { inputs: vec!["funding".into()], outputs: vec!["change".into()], ..Default::default() });
    children.push("fee".into());
    actions.insert("batch".into(), RecipeAction { children, ..Default::default() });
    inputs.insert(RecipeRole::new("fee", "funding"), fee);
    outputs.insert(RecipeRole::new("fee", "change"), cell(node.owner(payer), None, vec![]));

    let definition = Recipe { roots: vec!["batch".into()], actions, typed_results: BTreeMap::new() };
    let layout = definition.plan()?;
    let inputs = layout.bind_inputs(inputs)?;
    let outputs = layout.bind_outputs(outputs)?;
    let mut witnesses = vec![packed::WitnessArgs::default(); inputs.len()];
    for (i, (leg, quote)) in legs.iter().zip(quotes).enumerate() {
        let redeem = format!("redeem-{i}");
        let swap = format!("swap-{i}");
        let vault = layout.input_index(&redeem, "vault")?;
        let ticket = layout.input_index(&redeem, "ticket")?;
        let vault_successor = layout.output_index(&redeem, "vault")?;
        for (index, witness) in [vault, ticket]
            .into_iter()
            .zip(programs.witness(&[(0, vault as u64, vault_successor as u64), (1, vault as u64, vault_successor as u64)])?)
        {
            witnesses[index] = witness;
        }
        let pool = layout.input_index(&swap, "pool")?;
        let pool_successor = layout.output_index(&swap, "pool")?;
        witnesses[pool] = protocol::composed_swap_witness(
            &programs.pool,
            [pool as u64, pool_successor as u64],
            leg.direction,
            SwapAmount::ExactOutput { output: quote.swap.amount_out, maximum_input: quote.maximum_input },
        )?;
    }
    let transaction = node.build(&inputs, outputs, layout.output_index("fee", "change")?, witnesses)?;
    Ok(Candidate { transaction, definition, layout })
}
