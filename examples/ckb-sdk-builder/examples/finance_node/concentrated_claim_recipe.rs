//! Compose Claim-funded range swaps and their output-only receipts.

use super::*;
use crate::{
    concentrated_settlement::{claim_funded_receipt_fields, receipt_script, swap_witnesses, ClaimFundedSwap, SwapWitness},
    recipe_builder::RecipeBuilder,
};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeEntry, RecipePlan, RecipeRole},
    ProtocolCellLocation, ProtocolEntryIdentity, ProtocolEntryKind, ProtocolScriptRole,
};

pub(super) struct LegActions {
    exchange: String,
    pub(super) redeem: String,
    pub(super) pool: String,
    receipt: String,
}

impl LegActions {
    pub(super) fn new(index: usize) -> Self {
        Self {
            exchange: format!("exchange-{index}"),
            redeem: format!("redeem-{index}"),
            pool: format!("range-swap-{index}"),
            receipt: format!("swap-receipt-{index}"),
        }
    }

    fn attach<'a>(
        &self,
        recipe: &mut RecipeBuilder<'a>,
        programs: &Programs,
        claim: &'a Program,
        leg: &Leg,
        [vault, backing, ticket, state, reserve_a, reserve_b]: [packed::OutPoint; LEG_INPUTS],
        [next_vault, next_backing, payout, refund, next_pool, next_a, next_b, receipt]: &[Cell; LEG_OUTPUTS],
    ) -> Result<()> {
        let entry = |location, port: &str, program: &Program, script: &packed::Script| -> Result<_> {
            Ok(RecipeEntry {
                location,
                port: port.into(),
                slot_action: None,
                entry: ProtocolEntryIdentity { kind: ProtocolEntryKind::Action, name: program.entry.clone() },
                script_role: ProtocolScriptRole::Type,
                script: bundle::script_identity(script)?,
            })
        };
        recipe.action(
            &self.exchange,
            RecipeAction {
                children: vec![self.redeem.clone(), self.pool.clone(), self.receipt.clone()],
                requires: vec![RecipeRole::new(&self.redeem, "payout"), RecipeRole::new(&self.receipt, "receipt")],
                ..Default::default()
            },
            [],
            [],
        )?;
        recipe.action(
            &self.redeem,
            RecipeAction {
                inputs: ["vault", "backing", "ticket"].map(str::to_owned).into(),
                outputs: ["vault", "backing", "payout", "refund"].map(str::to_owned).into(),
                entry: Some(entry(ProtocolCellLocation::Input, "ticket", claim, &leg.vault.layout.claim_type)?),
                ..Default::default()
            },
            [vault, backing, ticket],
            [next_vault.clone(), next_backing.clone(), payout.clone(), refund.clone()],
        )?;
        recipe.action(
            &self.pool,
            RecipeAction {
                inputs: ["pool", "reserve-a", "reserve-b"].map(str::to_owned).into(),
                outputs: ["pool", "reserve-a", "reserve-b"].map(str::to_owned).into(),
                requires: vec![RecipeRole::new(&self.redeem, "payout")],
                entry: Some(entry(ProtocolCellLocation::Input, "pool", &programs.pool, &leg.pool.identity)?),
                ..Default::default()
            },
            [state, reserve_a, reserve_b],
            [next_pool.clone(), next_a.clone(), next_b.clone()],
        )?;
        let receipt_type = receipt.0.type_().to_opt().context("swap receipt has no Type")?;
        recipe.action(
            &self.receipt,
            RecipeAction {
                outputs: vec!["receipt".into()],
                requires: vec![RecipeRole::new(&self.pool, "pool"), RecipeRole::new(&self.redeem, "payout")],
                entry: Some(entry(ProtocolCellLocation::Output, "receipt", &programs.swap, &receipt_type)?),
                ..Default::default()
            },
            [],
            [receipt.clone()],
        )?;

        let redeem = self.redeem.clone();
        recipe.witnesses([RecipeRole::new(&redeem, "vault"), RecipeRole::new(&redeem, "ticket")], move |_, layout| {
            let coordinates =
                [Arg::U64(layout.input_index(&redeem, "vault")? as u64), Arg::U64(layout.output_index(&redeem, "vault")? as u64)];
            let witness = claim.witness(&coordinates)?;
            Ok([witness.clone(), witness])
        });
        Ok(())
    }

    fn state_coordinates(&self, layout: &RecipePlan) -> Result<[usize; 2]> {
        let input = layout.input_index(&self.pool, "pool")?;
        let output = layout.output_index(&self.pool, "pool")?;
        ensure!(
            layout.output_index(&self.receipt, "receipt")? == output + 3,
            "range receipt must follow the pool and its two reserves"
        );
        Ok([input, output])
    }
}

fn leg_outputs(
    node: &Backend,
    programs: &Programs,
    claim: &ClaimPrograms<'_>,
    leg: &Leg,
    plan: &ClaimFundedSwap,
) -> Result<[Cell; LEG_OUTPUTS]> {
    let owner = node.owner(leg.owner);
    let bought = usize::from(leg.spot_cap.direction == Direction::AToB);
    let [vault, backing] = claim.vault_cells(&leg.vault.layout, &leg.vault.asset, plan.remaining_backing, leg.vault.revision + 1)?;
    let payout = token_cell(&programs.asset, node, &leg.pool.key.assets[bought], leg.owner, u128::from(plan.swap.output))?;
    let refund = if plan.remaining_claim == 0 {
        cell(owner.clone(), None, vec![])
    } else {
        claim.ticket(node, &leg.vault.layout, leg.owner, plan.remaining_claim)?
    };
    let [state, reserve_a, reserve_b]: [Cell; 3] = pool_cells(programs, &leg.pool, plan.swap.successor)?
        .try_into()
        .ok()
        .context("range swap requires three pool successor Cells")?;
    let pool = script_hash(&leg.pool.identity);
    let receipt_type = receipt_script(pool, &leg.custody[0], programs.swap.script(&[]).code_hash());
    let receipt = cell(
        owner.clone(),
        Some(receipt_type),
        programs.swap.data("SwapReceipt", &claim_funded_receipt_fields(pool, script_hash(&owner), leg.spot_cap))?,
    );
    Ok([vault, backing, payout, refund, state, reserve_a, reserve_b, receipt])
}

fn swap_entry<'a>(programs: &Programs, [state_input, state_output]: [usize; 2], plan: &'a ClaimFundedSwap) -> Result<SwapWitness<'a>> {
    let coords = [Arg::U64(state_input as u64), Arg::U64(state_output as u64)];
    Ok(SwapWitness {
        state_input,
        state_output,
        pool_entry: programs.pool.witness(&coords)?,
        receipt_entry: programs.swap.witness(&coords)?,
        range_entries: None,
        proof: &plan.swap.proof,
    })
}

pub(super) fn compose(
    node: &Backend,
    programs: &Programs,
    claim: &ClaimPrograms<'_>,
    legs: &[Leg; 2],
    (inputs, plans): ([[packed::OutPoint; LEG_INPUTS]; 2], &[ClaimFundedSwap; 2]),
    actions: &[LegActions; 2],
    (payer, fee): (u8, packed::OutPoint),
) -> Result<(Candidate, TransactionView, Vec<Cell>)> {
    let mut recipe = RecipeBuilder::default();
    let mut reference_inputs = Vec::new();
    let mut expected = Vec::new();
    let mut claim_slots = Vec::new();
    let mut swap_entries = Vec::new();
    for (index, (((leg, plan), actions), inputs)) in legs.iter().zip(plans).zip(actions).zip(inputs).enumerate() {
        let outputs = leg_outputs(node, programs, claim, leg, plan)?;
        actions.attach(&mut recipe, programs, claim.claims, leg, inputs.clone(), &outputs)?;
        reference_inputs.extend(inputs);
        expected.extend(outputs);
        let input = index * LEG_INPUTS;
        let output = index * LEG_OUTPUTS;
        claim_slots.extend([(input, input as u64, output as u64), (input + 2, input as u64, output as u64)]);
        swap_entries.push(swap_entry(programs, [input + 3, output + 4], plan)?);
    }
    let candidate = recipe.finish_with_witnesses(
        node,
        payer,
        fee.clone(),
        actions.iter().map(|action| action.exchange.clone()).collect(),
        |layout, inputs, outputs| {
            let swaps = actions
                .iter()
                .zip(plans)
                .map(|(actions, plan)| swap_entry(programs, actions.state_coordinates(layout)?, plan))
                .collect::<Result<Vec<_>>>()?;
            swap_witnesses(swaps, inputs, outputs).map_err(|error| anyhow::anyhow!("range Recipe witnesses: {error:?}"))
        },
    )?;
    reference_inputs.push(fee);
    let mut reference_outputs = expected.clone();
    reference_outputs.push(cell(node.owner(payer), None, vec![]));
    let mut witnesses = swap_witnesses(swap_entries, reference_inputs.len(), reference_outputs.len())
        .map_err(|error| anyhow::anyhow!("claim-funded witnesses: {error:?}"))?;
    let claim_witnesses = claim.witness(&claim_slots)?;
    for (index, ..) in claim_slots {
        witnesses[index] = claim_witnesses[index].clone();
    }
    let reference = node.build(&reference_inputs, reference_outputs, expected.len(), witnesses)?;
    Ok((candidate, reference, expected))
}
