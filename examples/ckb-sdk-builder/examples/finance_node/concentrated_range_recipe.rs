//! Named pool, Position, receipt and wallet slots for range lifecycle settlements.

use super::*;
use crate::recipe_builder::{group_entry, Candidate, RecipeBuilder};
use anyhow::bail;
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipePlan, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};

const POOL: &str = "pool";
const WALLET: &str = "wallet";
const SWAP: &str = "swap";
const REINVEST: &str = "reinvest";
const FUNDING: &str = "fund-reinvestment";
const WITHDRAW: &str = "withdraw";

pub(super) fn wallet_output(layout: &RecipePlan) -> Result<usize> {
    Ok(layout.output_index(WALLET, "asset-a")?)
}

pub(super) fn pool_coordinates(layout: &RecipePlan) -> Result<[usize; 2]> {
    Ok([layout.input_index(POOL, "state")?, layout.output_index(POOL, "state")?])
}

fn output_type(output: &Cell) -> Result<packed::Script> {
    output.0.type_().to_opt().context("missing range Recipe output Type")
}

fn pool(
    recipe: &mut RecipeBuilder<'_>,
    programs: &Programs,
    inputs: &[packed::OutPoint; 3],
    outputs: &[Cell; 3],
    requires: Vec<RecipeRole>,
) -> Result<()> {
    let roles = ["state", "reserve-a", "reserve-b"].map(str::to_owned);
    recipe.action(
        POOL,
        RecipeAction {
            inputs: roles.clone().into(),
            outputs: roles.into(),
            requires,
            entry: Some(group_entry(&programs.pool, Input, "state", &output_type(&outputs[0])?)?),
            ..Default::default()
        },
        inputs.clone(),
        outputs.clone(),
    )
}

fn position(
    recipe: &mut RecipeBuilder<'_>,
    programs: &Programs,
    action: &str,
    input: Option<packed::OutPoint>,
    output: Cell,
    requires: Vec<RecipeRole>,
) -> Result<()> {
    let entry = group_entry(&programs.position, if input.is_some() { Input } else { Output }, "position", &output_type(&output)?)?;
    recipe.action(
        action,
        RecipeAction {
            inputs: input.iter().map(|_| "position".into()).collect(),
            outputs: vec!["position".into()],
            requires,
            entry: Some(entry),
            ..Default::default()
        },
        input,
        [output],
    )
}

fn wallet(recipe: &mut RecipeBuilder<'_>, inputs: &[packed::OutPoint], outputs: &[Cell; 2], payment: RecipeRole) -> Result<()> {
    let assets = ["asset-a", "asset-b"];
    ensure!(inputs.is_empty() || inputs.len() == assets.len(), "range Recipe wallet input count changed");
    recipe.action(
        WALLET,
        RecipeAction {
            inputs: assets[..inputs.len()].iter().map(|&name| name.into()).collect(),
            outputs: assets.map(str::to_owned).into(),
            requires: vec![payment],
            ..Default::default()
        },
        inputs.iter().cloned(),
        outputs.clone(),
    )
}

fn receipt(recipe: &mut RecipeBuilder<'_>, name: &str, program: &Program, output: Cell, requires: Vec<RecipeRole>) -> Result<()> {
    let entry = group_entry(program, Output, "receipt", &output_type(&output)?)?;
    recipe.action(
        name,
        RecipeAction { outputs: vec!["receipt".into()], requires, entry: Some(entry), ..Default::default() },
        [],
        [output],
    )
}

#[derive(Clone, Copy)]
pub(super) enum PositionOperation {
    Open,
    Collect,
}

impl PositionOperation {
    fn name(self) -> &'static str {
        match self {
            Self::Open => "open-position",
            Self::Collect => "collect-position-fees",
        }
    }
}

pub(super) fn position_witnesses(
    programs: &Programs,
    [state_input, state_output]: [usize; 2],
    position_slot: usize,
    proof: &[u8],
) -> Result<Vec<packed::WitnessArgs>> {
    let coordinates = [Arg::U64(state_input.try_into()?), Arg::U64(state_output.try_into()?)];
    let mut witnesses = vec![packed::WitnessArgs::default(); state_input.max(position_slot) + 1];
    witnesses[state_input] =
        programs.pool.witness(&coordinates)?.as_builder().output_type(Some(Bytes::copy_from_slice(proof)).pack()).build();
    witnesses[position_slot] = programs.position.witness(&coordinates)?;
    Ok(witnesses)
}

pub(super) fn position_transition(
    node: &Backend,
    programs: &Programs,
    payer: u8,
    operation: PositionOperation,
    inputs: &[packed::OutPoint],
    outputs: &[Cell],
    proof: &[u8],
) -> Result<Candidate> {
    let [state, reserve_a, reserve_b, position_out, a_out, b_out] = outputs else {
        bail!("range Position Recipe needs pool, reserves, Position and wallet outputs");
    };
    let name = operation.name();
    let (custody, position_input, wallet_inputs, fee) = match (operation, inputs) {
        (PositionOperation::Open, [state, reserve_a, reserve_b, a, b, fee]) => {
            ([state.clone(), reserve_a.clone(), reserve_b.clone()], None, [a.clone(), b.clone()].to_vec(), fee)
        }
        (PositionOperation::Collect, [state, reserve_a, reserve_b, position, fee]) => {
            ([state.clone(), reserve_a.clone(), reserve_b.clone()], Some(position.clone()), vec![], fee)
        }
        _ => bail!("unexpected range Position Recipe inputs"),
    };
    let mut recipe = RecipeBuilder::default();
    pool(&mut recipe, programs, &custody, &[state.clone(), reserve_a.clone(), reserve_b.clone()], vec![])?;
    position(&mut recipe, programs, name, position_input, position_out.clone(), vec![RecipeRole::new(POOL, "state")])?;
    wallet(&mut recipe, &wallet_inputs, &[a_out.clone(), b_out.clone()], RecipeRole::new(name, "position"))?;
    recipe.finish_with_witnesses(node, payer, fee.clone(), [POOL, name, WALLET].map(str::to_owned).into(), |layout, _, _| {
        let position_slot = match operation {
            PositionOperation::Open => layout.output_index(name, "position")?,
            PositionOperation::Collect => layout.input_index(name, "position")?,
        };
        position_witnesses(programs, pool_coordinates(layout)?, position_slot, proof)
    })
}

pub(super) fn mixed_settlement(
    node: &Backend,
    programs: &Programs,
    payer: u8,
    withdraws: bool,
    inputs: &[packed::OutPoint],
    outputs: &[Cell],
    witnesses: impl FnOnce(&RecipePlan, usize, usize) -> Result<Vec<packed::WitnessArgs>>,
) -> Result<Candidate> {
    let [state, reserve_a, reserve_b, prior_position, a, b, fee] = inputs else {
        bail!("mixed range Recipe needs the pool, Position and wallet funding");
    };
    let [next_state, next_a, next_b, next_position, swap_out, tail @ ..] = outputs else {
        bail!("missing mixed range Recipe outputs");
    };
    let (funding, a_out, b_out) = match (programs.funding.as_deref(), tail) {
        (Some(program), [funding, a, b]) => (Some((program, funding)), a, b),
        (None, [a, b]) => (None, a, b),
        _ => bail!("range Recipe receipt layout differs from deployment"),
    };
    let mut recipe = RecipeBuilder::default();
    pool(
        &mut recipe,
        programs,
        &[state.clone(), reserve_a.clone(), reserve_b.clone()],
        &[next_state.clone(), next_a.clone(), next_b.clone()],
        vec![RecipeRole::new(REINVEST, "position")],
    )?;
    let mut requirements = vec![RecipeRole::new(SWAP, "receipt")];
    if funding.is_some() {
        requirements.push(RecipeRole::new(FUNDING, "receipt"));
    }
    position(&mut recipe, programs, REINVEST, Some(prior_position.clone()), next_position.clone(), requirements)?;
    let sources = if withdraws { vec![RecipeRole::new(WITHDRAW, "principal")] } else { Vec::new() };
    receipt(&mut recipe, SWAP, &programs.swap, swap_out.clone(), sources)?;
    let mut children = vec![POOL.into(), REINVEST.into(), SWAP.into()];
    if let Some((program, output)) = funding {
        receipt(&mut recipe, FUNDING, program, output.clone(), vec![RecipeRole::new(SWAP, "receipt")])?;
        children.push(FUNDING.into());
    }
    wallet(&mut recipe, &[a.clone(), b.clone()], &[a_out.clone(), b_out.clone()], RecipeRole::new(REINVEST, "position"))?;
    children.push(WALLET.into());
    if withdraws {
        recipe.action(WITHDRAW, RecipeAction { results: vec!["principal".into()], ..Default::default() }, [], [])?;
        children.push(WITHDRAW.into());
    }
    recipe.finish_with_witnesses(node, payer, fee.clone(), children, |layout, inputs, outputs| {
        let [state_input, state_output] = pool_coordinates(layout)?;
        ensure!(
            layout.input_index(REINVEST, "position")? == state_input + 3
                && layout.output_index(REINVEST, "position")? == state_output + 3
                && layout.output_index(SWAP, "receipt")? == state_output + 4
                && (funding.is_none() || layout.output_index(FUNDING, "receipt")? == state_output + 5)
                && layout.output_index(WALLET, "asset-a")? == state_output + 5 + usize::from(funding.is_some()),
            "mixed range Recipe differs from the signed range witness layout"
        );
        witnesses(layout, inputs, outputs)
    })
}

pub(super) fn donation(
    node: &Backend,
    programs: &Programs,
    payer: u8,
    inputs: &[packed::OutPoint],
    outputs: &[Cell],
) -> Result<Candidate> {
    let ([state, reserve_a, reserve_b, a, b, fee], [next_state, next_a, next_b, a_out, b_out]) = (inputs, outputs) else {
        bail!("unexpected range donation layout");
    };
    let mut recipe = RecipeBuilder::default();
    pool(
        &mut recipe,
        programs,
        &[state.clone(), reserve_a.clone(), reserve_b.clone()],
        &[next_state.clone(), next_a.clone(), next_b.clone()],
        vec![],
    )?;
    wallet(&mut recipe, &[a.clone(), b.clone()], &[a_out.clone(), b_out.clone()], RecipeRole::new(POOL, "state"))?;
    recipe.finish_with_witnesses(node, payer, fee.clone(), [POOL, WALLET].map(str::to_owned).into(), |layout, _, _| {
        let [input, output] = pool_coordinates(layout)?;
        let mut witnesses = vec![packed::WitnessArgs::default(); input + 1];
        witnesses[input] = programs.pool.witness(&[Arg::U64(input.try_into()?), Arg::U64(output.try_into()?)])?;
        Ok(witnesses)
    })
}

pub(super) fn submit(
    node: &mut Backend,
    programs: &Programs,
    candidate: Candidate,
    reference: &TransactionView,
    label: &str,
    budget: CommitBudget,
) -> Result<Vec<packed::OutPoint>> {
    let installed = programs.all();
    let prepared = candidate.prepare(node, &installed, reference)?;
    let bundle_hash = prepared.report["offline_report"]["bundle_hash"].clone();
    let (signed, signing) = Candidate::sign_compared(node, &installed, &prepared, reference)?;
    let (signed, admission) = submit_signed(node, prepared, signed, signing, &budget)?;
    let points = node.complete_submitted(&signed, label, admission)?;
    candidate.record_settlement(node, bundle_hash)?;
    Ok(points)
}
