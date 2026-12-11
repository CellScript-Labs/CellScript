//! Construct standalone Claim settlements and paired vault redemption from named roles.

use super::{Programs, BUDGET};
use crate::{
    backend::{Backend, Cell},
    recipe_builder::{group_entry, RecipeBuilder},
};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipePlan, RecipeRole},
    ProtocolCellLocation::{self, Input, Output},
};
use ckb_types::packed;

#[derive(Clone, Copy)]
pub(super) enum Backing {
    Native,
    Token,
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Open(Backing),
    Mint(Backing),
    Transfer,
    Redeem(Backing),
    SwapFunding(Backing),
    LiquidityFunding,
}

impl Operation {
    fn ports(self) -> (&'static [&'static str], &'static [&'static str]) {
        use Backing::{Native, Token};
        match self {
            Self::Open(Native) => (&["origin"], &["vault"]),
            Self::Open(Token) => (&["origin", "funding"], &["vault", "backing", "retained-asset"]),
            Self::Mint(Native) => (&["vault", "principal"], &["vault", "ticket", "retained-principal"]),
            Self::Mint(Token) => (&["vault", "backing", "asset"], &["vault", "backing", "ticket", "retained-asset"]),
            Self::Transfer => (&["ticket"], &["retained-ticket", "recipient-ticket"]),
            Self::Redeem(Native) => (&["vault", "ticket", "payout-storage"], &["vault", "payout", "residual"]),
            Self::Redeem(Token) | Self::SwapFunding(Token) => {
                (&["vault", "backing", "ticket"], &["vault", "backing", "payout", "residual"])
            }
            Self::SwapFunding(Native) => (&["vault", "ticket"], &["vault", "payout", "residual"]),
            Self::LiquidityFunding => (&["vault", "backing", "ticket"], &["vault", "backing", "residual"]),
        }
    }

    fn action(self) -> &'static str {
        match self {
            Self::Open(_) => "open-vault",
            Self::Mint(_) => "mint-claim",
            Self::Transfer => "transfer-claim",
            Self::Redeem(_) => "redeem-claim",
            Self::SwapFunding(_) | Self::LiquidityFunding => "release-claim",
        }
    }

    fn primary(self) -> (ProtocolCellLocation, &'static str) {
        match self {
            Self::Open(_) => (Output, "vault"),
            Self::Transfer => (Input, "ticket"),
            Self::Mint(_) | Self::Redeem(_) | Self::SwapFunding(_) | Self::LiquidityFunding => (Input, "vault"),
        }
    }

    fn ticket(self) -> Option<ProtocolCellLocation> {
        match self {
            Self::Mint(_) => Some(Output),
            Self::Redeem(_) | Self::SwapFunding(_) | Self::LiquidityFunding => Some(Input),
            Self::Open(_) | Self::Transfer => None,
        }
    }

    fn coordinates(self) -> (&'static str, &'static str) {
        match self {
            Self::Open(_) => ("origin", "vault"),
            Self::Transfer => ("ticket", "retained-ticket"),
            Self::Mint(_) | Self::Redeem(_) | Self::SwapFunding(_) | Self::LiquidityFunding => ("vault", "vault"),
        }
    }

    fn result(self) -> &'static str {
        match self {
            Self::Open(_) => "vault",
            Self::Mint(_) => "ticket",
            Self::Transfer => "recipient-ticket",
            Self::Redeem(_) => "payout",
            Self::SwapFunding(_) | Self::LiquidityFunding => "released-principal",
        }
    }

    pub(super) fn reference_witnesses(self) -> &'static [usize] {
        match self {
            Self::Open(_) | Self::Transfer => &[0],
            Self::Mint(Backing::Native) | Self::Redeem(Backing::Native) | Self::SwapFunding(Backing::Native) => &[0, 1],
            Self::Mint(Backing::Token) | Self::Redeem(Backing::Token) | Self::SwapFunding(Backing::Token) | Self::LiquidityFunding => {
                &[0, 2]
            }
        }
    }
}

pub(super) struct Leg<'a> {
    pub(super) operation: Operation,
    pub(super) inputs: &'a [packed::OutPoint],
    pub(super) outputs: &'a [Cell],
}

fn slot(ports: &[&str], port: &str) -> Result<usize> {
    ports.iter().position(|candidate| *candidate == port).with_context(|| format!("missing Claim port '{port}'"))
}

impl Leg<'_> {
    fn script(&self, node: &Backend, location: ProtocolCellLocation, port: &str) -> Result<packed::Script> {
        let (input_names, output_names) = self.operation.ports();
        let output = match location {
            Input => {
                &node.live.get(&self.inputs[slot(input_names, port)?]).with_context(|| format!("unresolved Claim input '{port}'"))?.0
            }
            Output => &self.outputs[slot(output_names, port)?].0,
        };
        output.type_().to_opt().with_context(|| format!("Claim port '{port}' is missing its Type Script"))
    }
}

pub(super) struct Binding {
    operation: Operation,
    pub(super) action: String,
    pub(super) result: RecipeRole,
    body: String,
}

impl Binding {
    pub(super) fn witnesses(&self, layout: &RecipePlan) -> Result<Vec<(usize, u64, u64)>> {
        let (origin, successor) = self.operation.coordinates();
        let input = layout.input_index(&self.body, origin)?.try_into()?;
        let output = layout.output_index(&self.body, successor)?.try_into()?;
        let index = |location, port| match location {
            Input => layout.input_index(&self.body, port),
            Output => layout.output_index(&self.body, port),
        };
        let (location, port) = self.operation.primary();
        let mut slots = vec![(index(location, port)?, input, output)];
        if let Some(location) = self.operation.ticket() {
            slots.push((index(location, "ticket")?, input, output));
        }
        Ok(slots)
    }
}

impl Leg<'_> {
    pub(super) fn attach(&self, recipe: &mut RecipeBuilder<'_>, node: &Backend, programs: &Programs, index: usize) -> Result<Binding> {
        let operation = self.operation;
        let (inputs, outputs) = operation.ports();
        ensure!(inputs.len() == self.inputs.len() && outputs.len() == self.outputs.len(), "Claim Recipe has the wrong Cell count");
        let action: String = if index == 0 { operation.action().into() } else { format!("{}-{index}", operation.action()) };
        let body = format!("{action}-cells");
        let (location, port) = operation.primary();
        let entry = group_entry(&programs.claims, location, port, &self.script(node, location, port)?)?;
        recipe.action(
            &body,
            RecipeAction {
                inputs: inputs.iter().map(|&port| port.into()).collect(),
                outputs: outputs.iter().map(|&port| port.into()).collect(),
                results: matches!(operation, Operation::SwapFunding(_) | Operation::LiquidityFunding)
                    .then(|| operation.result().into())
                    .into_iter()
                    .collect(),
                entry: Some(entry),
                ..Default::default()
            },
            self.inputs.iter().cloned(),
            self.outputs.iter().cloned(),
        )?;
        let mut required = vec![body.clone()];
        if let Some(location) = operation.ticket() {
            let ticket = format!("{action}-ticket");
            let mut entry = group_entry(&programs.claims, location, "ticket", &self.script(node, location, "ticket")?)?;
            entry.slot_action = Some(body.clone());
            recipe.action(
                &ticket,
                RecipeAction { requires: vec![RecipeRole::new(&body, "vault")], entry: Some(entry), ..Default::default() },
                [],
                [],
            )?;
            required.push(ticket);
        }
        let result = RecipeRole::new(&body, operation.result());
        recipe.action(&action, RecipeAction { children: required, requires: vec![result.clone()], ..Default::default() }, [], [])?;
        Ok(Binding { operation, action, result, body })
    }
}

pub(super) fn complete(
    node: &mut Backend,
    programs: &Programs,
    legs: &[Leg<'_>],
    fee_inputs: &[packed::OutPoint],
    fee_change: Cell,
    label: &str,
) -> Result<Vec<packed::OutPoint>> {
    let mut recipe = RecipeBuilder::default();
    let mut children = Vec::new();
    let mut bindings = Vec::new();
    let mut reference_inputs = Vec::new();
    let mut reference_outputs = Vec::new();
    let mut reference_slots = Vec::new();
    let mut results = Vec::new();
    for (index, leg) in legs.iter().enumerate() {
        let binding = leg.attach(&mut recipe, node, programs, index)?;
        children.push(binding.action.clone());
        results.push(binding.result.clone());
        bindings.push(binding);
        let input = reference_inputs.len();
        let output = reference_outputs.len();
        for &slot in leg.operation.reference_witnesses() {
            reference_slots.push((input + slot, input.try_into()?, output.try_into()?));
        }
        reference_inputs.extend_from_slice(leg.inputs);
        reference_outputs.extend_from_slice(leg.outputs);
    }
    recipe.action(
        "fee",
        RecipeAction {
            inputs: (0..fee_inputs.len()).map(|index| format!("payer-{index}")).collect(),
            outputs: vec!["change".into()],
            requires: results,
            ..Default::default()
        },
        fee_inputs.iter().cloned(),
        [fee_change.clone()],
    )?;
    children.push("fee".into());
    recipe.action("claim-settlement", RecipeAction { children, ..Default::default() }, [], [])?;
    let candidate = recipe.materialize(node, "claim-settlement", RecipeRole::new("fee", "change"), |layout, _, _| {
        let slots = bindings.iter().map(|binding| binding.witnesses(layout)).collect::<Result<Vec<_>>>()?;
        let slots = slots.into_iter().flatten().collect::<Vec<_>>();
        programs.witness(&slots)
    })?;
    let change = reference_outputs.len();
    reference_outputs.push(fee_change);
    reference_inputs.extend_from_slice(fee_inputs);
    let reference = node.build(&reference_inputs, reference_outputs, change, programs.witness(&reference_slots)?)?;
    let installed = programs.all();
    let prepared = candidate.prepare(node, &installed, &reference)?;
    candidate.submit(node, &installed, prepared, &reference, label, &BUDGET)
}
