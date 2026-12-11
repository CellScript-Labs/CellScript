//! Compose native trades and wallet sweeps from their named Cell roles.

use super::*;
use crate::recipe_builder::{Candidate, RecipeBuilder};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeEntry, RecipePlan, RecipeRole},
    ProtocolCellLocation, ProtocolEntryIdentity, ProtocolEntryKind, ProtocolScriptRole,
};

const CLAIM: &str = "native-claim";
const REDEEM: &str = "redeem";
const CLAIM_POOL: &str = "claim-pool";
const PAYOUT_FUNDING: &str = "payout-funding";
const WALLET: &str = "native-wallet-swap";
const SWEEPS: [&str; 2] = ["holder-sweep", "buyer-sweep"];
const POOL_PORTS: [&str; 3] = ["pool", "native-reserve", "token-reserve"];

#[derive(Default)]
pub(super) struct NativeBuilder<'a> {
    recipe: RecipeBuilder<'a>,
    children: Vec<String>,
    // Positional predecessor builder, retained as a byte comparison for this fixture.
    reference: SwapTransaction,
}

impl<'a> NativeBuilder<'a> {
    pub(super) fn claim(
        &mut self,
        node: &Backend,
        programs: &'a Programs,
        owner: u8,
        trade: &ClaimTrade,
        leg: &ClaimSwapLeg,
        quote: &ClaimSwapQuote,
    ) -> Result<()> {
        ensure!(self.children.is_empty(), "native Claim must occupy the transaction prefix");
        let (inputs, outputs) = trade.cells(node, programs, owner, leg, quote)?;
        let amount = SwapAmount::ExactOutput { output: quote.swap.amount_out, maximum_input: quote.maximum_input };
        self.reference.inputs.extend(inputs.iter().cloned());
        self.reference.outputs.extend(outputs.iter().cloned());
        self.reference.witnesses = programs.witness(&[(0, 0, 0), (2, 0, 0)])?;
        self.reference.witnesses.push(protocol::composed_swap_witness(&programs.pool, [3, 4], Direction::BForA, amount)?);
        self.reference.witnesses.resize(CLAIM_CELLS, packed::WitnessArgs::default());

        let [vault, backing, ticket, pool, native, token, storage, funding] = inputs;
        let [state, reserve, payout, refund, successor, next_native, next_token, change] = outputs;
        self.recipe.action(
            CLAIM,
            RecipeAction {
                children: [REDEEM, CLAIM_POOL, PAYOUT_FUNDING].map(str::to_owned).into(),
                requires: vec![
                    RecipeRole::new(REDEEM, "payout"),
                    RecipeRole::new(CLAIM_POOL, "pool"),
                    RecipeRole::new(PAYOUT_FUNDING, "change"),
                ],
                ..Default::default()
            },
            [],
            [],
        )?;
        self.recipe.action(
            REDEEM,
            RecipeAction {
                inputs: ["vault", "backing", "ticket"].map(str::to_owned).into(),
                outputs: ["vault", "backing", "payout", "refund"].map(str::to_owned).into(),
                entry: Some(RecipeEntry {
                    location: ProtocolCellLocation::Input,
                    port: "ticket".into(),
                    slot_action: None,
                    entry: ProtocolEntryIdentity { kind: ProtocolEntryKind::Action, name: programs.claims.entry.clone() },
                    script_role: ProtocolScriptRole::Type,
                    script: bundle::script_identity(&trade.vault.layout.claim_type)?,
                }),
                ..Default::default()
            },
            [vault, backing, ticket],
            [state, reserve, payout, refund],
        )?;
        self.recipe.action(
            CLAIM_POOL,
            RecipeAction {
                inputs: POOL_PORTS.map(str::to_owned).into(),
                outputs: POOL_PORTS.map(str::to_owned).into(),
                requires: vec![RecipeRole::new(REDEEM, "payout")],
                entry: Some(recipe::pool_entry(programs, &trade.pool.cells.controller)?),
                ..Default::default()
            },
            [pool, native, token],
            [successor, next_native, next_token],
        )?;
        self.recipe.action(
            PAYOUT_FUNDING,
            RecipeAction {
                inputs: ["storage", "funding"].map(str::to_owned).into(),
                outputs: vec!["change".into()],
                requires: vec![RecipeRole::new(REDEEM, "payout")],
                ..Default::default()
            },
            [storage, funding],
            [change],
        )?;
        self.recipe.witnesses([RecipeRole::new(REDEEM, "vault"), RecipeRole::new(REDEEM, "ticket")], move |_, layout| {
            let input = layout.input_index(REDEEM, "vault")? as u64;
            let output = layout.output_index(REDEEM, "vault")? as u64;
            programs
                .witness(&[(0, input, output), (1, input, output)])?
                .try_into()
                .ok()
                .context("Claim entry must encode two witnesses")
        });
        self.recipe.witnesses([RecipeRole::new(CLAIM_POOL, "pool")], move |_, layout| {
            let input = layout.input_index(CLAIM_POOL, "pool")? as u64;
            let output = layout.output_index(CLAIM_POOL, "pool")? as u64;
            Ok([protocol::composed_swap_witness(&programs.pool, [input, output], Direction::BForA, amount)?])
        });
        self.children.push(CLAIM.into());
        Ok(())
    }

    pub(super) fn wallet(
        &mut self,
        node: &Backend,
        programs: &'a Programs,
        owner: u8,
        trade: &WalletTrade,
        leg: &WalletSwapLeg,
        quote: &WalletSwapQuote,
    ) -> Result<()> {
        let outputs = trade.outputs(node, programs, owner, quote)?;
        let bases = [self.reference.inputs.len() as u64, self.reference.outputs.len() as u64];
        self.reference.inputs.extend(leg.inputs.iter().cloned());
        self.reference.outputs.extend(outputs.iter().cloned());
        self.reference.witnesses.push(wallet_witness(node, programs, owner, bases, leg.maximum_input)?);
        self.reference.witnesses.resize(self.reference.inputs.len(), packed::WitnessArgs::default());
        self.recipe.action(
            WALLET,
            RecipeAction {
                inputs: ["pool", "native-reserve", "token-reserve", "funding", "native", "token"].map(str::to_owned).into(),
                outputs: ["pool", "native-reserve", "token-reserve", "native", "token", "change"].map(str::to_owned).into(),
                entry: Some(recipe::pool_entry(programs, &trade.pool.cells.controller)?),
                ..Default::default()
            },
            leg.inputs.iter().cloned(),
            outputs,
        )?;
        let maximum = leg.maximum_input;
        self.recipe.witnesses([RecipeRole::new(WALLET, "pool")], move |node, layout| {
            let input = layout.input_index(WALLET, "pool")? as u64;
            let output = layout.output_index(WALLET, "pool")? as u64;
            Ok([wallet_witness(node, programs, owner, [input, output], maximum)?])
        });
        self.children.push(WALLET.into());
        Ok(())
    }

    pub(super) fn sweeps(&mut self, sweeps: &[WalletSweep; 2]) -> Result<()> {
        for (name, sweep) in SWEEPS.into_iter().zip(sweeps) {
            self.reference.inputs.extend(sweep.inputs.iter().cloned());
            self.reference.outputs.extend(sweep.outputs.iter().cloned());
            self.recipe.action(
                name,
                RecipeAction {
                    inputs: (0..sweep.inputs.len()).map(|index| format!("fragment-{index}")).collect(),
                    outputs: ["asset", "change"].map(str::to_owned).into(),
                    ..Default::default()
                },
                sweep.inputs.iter().cloned(),
                sweep.outputs.iter().cloned(),
            )?;
            self.children.push(name.into());
        }
        self.reference.witnesses.resize(self.reference.inputs.len(), packed::WitnessArgs::default());
        Ok(())
    }

    pub(super) fn finish(self, node: &Backend, payer: u8, fee: packed::OutPoint) -> Result<(Candidate, TransactionView)> {
        let candidate = self.recipe.finish(node, payer, fee.clone(), self.children)?;
        let reference = self.reference.finish(node, payer, fee)?;
        Ok((candidate, reference))
    }
}

pub(super) fn check_sweeps(layout: &RecipePlan, tx: &TransactionView, sweeps: &[WalletSweep; 2]) -> Result<()> {
    for (name, sweep) in SWEEPS.into_iter().zip(sweeps) {
        sweep.check_candidate(tx, layout.input_index(name, "fragment-0")?, layout.output_index(name, "asset")?)?;
    }
    Ok(())
}

pub(super) fn holder_change(layout: &RecipePlan) -> Result<usize> {
    Ok(layout.output_index(SWEEPS[0], "change")?)
}
