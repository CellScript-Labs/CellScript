//! Compose Claim principal release with existing constant-product pool entries.

use super::{cell, lifecycle::Leg, protocol, quote, Backend, Cell, Programs, SwapAmount, BUDGET};
use crate::recipe_builder::{group_entry, RecipeBuilder};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};
use ckb_types::packed;

const POOL: &str = "pool";
const SHARES: &str = "mint-shares";

pub(super) struct PoolCells<'a> {
    pub(super) controller: &'a packed::Script,
    pub(super) inputs: &'a [packed::OutPoint],
    pub(super) outputs: &'a [Cell],
}

pub(super) enum Mode {
    Swap { direction: quote::Direction, amount: SwapAmount },
    Deposit { offered: [u128; 2], minimum_shares: u128, shares: Cell },
}

impl Mode {
    fn witness(&self, programs: &Programs, node: &Backend, payer: u8, bases: [u64; 2]) -> Result<packed::WitnessArgs> {
        match self {
            Self::Swap { direction, amount } => protocol::composed_swap_witness(&programs.pool, bases, *direction, *amount),
            Self::Deposit { offered: [a, b], minimum_shares, .. } => {
                ensure!(bases == [0, 0], "Claim-funded liquidity keeps the pool at the transaction origin");
                protocol::witness(&programs.pool, node, 9, 0, *a, *b, *minimum_shares, 0, 0, payer)
            }
        }
    }
}

pub(super) struct Funding<'a> {
    pub(super) owner: u8,
    pub(super) inputs: &'a [packed::OutPoint],
}

pub(super) fn complete(
    node: &mut Backend,
    programs: &Programs,
    claims: &[Leg<'_>],
    pool: PoolCells<'_>,
    mode: Mode,
    funding: Funding<'_>,
    label: &str,
) -> Result<Vec<packed::OutPoint>> {
    let mut recipe = RecipeBuilder::default();
    let bindings =
        claims.iter().enumerate().map(|(index, leg)| leg.attach(&mut recipe, node, programs, index)).collect::<Result<Vec<_>>>()?;
    let mut children = bindings.iter().map(|binding| binding.action.clone()).collect::<Vec<_>>();
    let pool_ports = ["state", "reserve-a", "reserve-b"].map(str::to_owned);
    recipe.action(
        POOL,
        RecipeAction {
            inputs: pool_ports.clone().into(),
            outputs: pool_ports.into(),
            entry: Some(group_entry(&programs.pool.pool, Input, "state", pool.controller)?),
            requires: bindings.iter().map(|binding| binding.result.clone()).collect(),
            ..Default::default()
        },
        pool.inputs.iter().cloned(),
        pool.outputs.iter().cloned(),
    )?;

    let (fee_ports, result) = match &mode {
        Mode::Swap { .. } => {
            ensure!(claims.len() == 1, "Claim-funded swap requires one principal");
            children.push(POOL.into());
            let mut ports = vec!["payer".into()];
            if funding.inputs.len() == 2 {
                ports.insert(0, "payout-storage".into());
            }
            (ports, RecipeRole::new(POOL, "state"))
        }
        Mode::Deposit { shares, .. } => {
            ensure!(claims.len() == 2, "Claim-funded deposit requires both principals");
            let script = shares.0.type_().to_opt().context("LP share is missing its Type Script")?;
            recipe.action(
                SHARES,
                RecipeAction {
                    outputs: vec!["shares".into()],
                    entry: Some(group_entry(&programs.pool.lp, Output, "shares", &script)?),
                    requires: vec![RecipeRole::new(POOL, "state")],
                    ..Default::default()
                },
                [],
                [shares.clone()],
            )?;
            children.splice(..0, [POOL.into(), SHARES.into()]);
            (vec!["payer".into()], RecipeRole::new(SHARES, "shares"))
        }
    };

    let change = cell(node.owner(funding.owner), None, vec![]);
    recipe.action(
        "fee",
        RecipeAction { inputs: fee_ports, outputs: vec!["change".into()], ..Default::default() },
        funding.inputs.iter().cloned(),
        [change.clone()],
    )?;
    children.push("fee".into());
    recipe.action("claim-funded-pool", RecipeAction { children, requires: vec![result], ..Default::default() }, [], [])?;
    let candidate = recipe.materialize(node, "claim-funded-pool", RecipeRole::new("fee", "change"), |plan, _, _| {
        let slots = bindings.iter().map(|binding| binding.witnesses(plan)).collect::<Result<Vec<_>>>()?;
        let slots = slots.into_iter().flatten().collect::<Vec<_>>();
        let mut witnesses = programs.witness(&slots)?;
        let index = plan.input_index(POOL, "state")?;
        witnesses.resize(witnesses.len().max(index + 1), packed::WitnessArgs::default());
        witnesses[index] =
            mode.witness(programs, node, funding.owner, [index.try_into()?, plan.output_index(POOL, "state")?.try_into()?])?;
        Ok(witnesses)
    })?;

    // Independently retain the former positional arrangement for this fixture.
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut slots = Vec::new();
    let is_deposit = matches!(&mode, Mode::Deposit { .. });
    if let Mode::Deposit { shares, .. } = &mode {
        inputs.extend_from_slice(pool.inputs);
        outputs.extend_from_slice(pool.outputs);
        outputs.push(shares.clone());
    }
    for leg in claims {
        let input = inputs.len();
        let output = outputs.len().try_into()?;
        for &slot in leg.operation.reference_witnesses() {
            slots.push((input + slot, input.try_into()?, output));
        }
        inputs.extend_from_slice(leg.inputs);
        outputs.extend_from_slice(leg.outputs);
    }
    let [input, output] = if is_deposit { [0, 0] } else { [inputs.len(), outputs.len()] };
    if !is_deposit {
        inputs.extend_from_slice(pool.inputs);
        outputs.extend_from_slice(pool.outputs);
    }
    let mut witnesses = programs.witness(&slots)?;
    witnesses.resize(witnesses.len().max(input + 1), packed::WitnessArgs::default());
    witnesses[input] = mode.witness(programs, node, funding.owner, [input.try_into()?, output.try_into()?])?;
    inputs.extend_from_slice(funding.inputs);
    let fee = outputs.len();
    outputs.push(change);
    let reference = node.build(&inputs, outputs, fee, witnesses)?;
    let installed = programs.all();
    let prepared = candidate.prepare(node, &installed, &reference)?;
    candidate.submit(node, &installed, prepared, &reference, label, &BUDGET)
}
