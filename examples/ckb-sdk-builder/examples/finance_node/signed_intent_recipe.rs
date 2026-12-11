//! Compose the business settlement from the existing Intent and domain cells.

use super::{
    backend::{Backend, Cell, Program},
    bundle,
    recipe_builder::{group_entry, Candidate, RecipeBuilder},
    signed_intent::{estimate_and_admit, IntentPreflight},
    CommitBudget,
};
use anyhow::{Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::Input,
};
use cellscript_ckb_adapter::ProtocolBundleSignedTransactionEvidence;
use ckb_types::{core::TransactionView, packed, prelude::*};
use serde_json::{json, Value};

const BUDGET: CommitBudget = CommitBudget { cycles: 10_000_000, transaction_bytes: 8192, witness_bytes: 1024 };

#[derive(Clone, Copy)]
pub(super) enum Domain<'a> {
    Swap(&'a Program),
    Claim(&'a Program),
}

impl Domain<'_> {
    pub(super) fn prepare(
        self,
        node: &Backend,
        installed: &[&Program],
        intent: &Program,
        reference: &TransactionView,
    ) -> Result<Prepared> {
        let mut recipe = RecipeBuilder::default();
        let inputs = reference.input_pts_iter().collect::<Vec<_>>();
        let outputs =
            reference.outputs().into_iter().zip(reference.outputs_data().into_iter().map(|data| data.raw_data())).collect::<Vec<_>>();
        let Parts { children, required, fee, change, witnesses } = match self {
            Self::Swap(pool) => swap(&mut recipe, node, [intent, pool], inputs, outputs)?,
            Self::Claim(claim) => redeem(&mut recipe, node, [intent, claim], inputs, outputs)?,
        };
        recipe.action(
            "fee",
            RecipeAction { inputs: vec!["funding".into()], outputs: vec!["change".into()], ..Default::default() },
            [fee],
            [change],
        )?;
        recipe.action("settlement", RecipeAction { children, requires: required, ..Default::default() }, [], [])?;
        for (original, role) in witnesses {
            let bytes = reference.witnesses().get(original).context("missing domain entry witness")?.raw_data();
            let witness = packed::WitnessArgs::from_slice(&bytes)?;
            recipe.witnesses([role], |_, _| Ok([witness]));
        }
        let headers = reference.header_deps().into_iter().collect::<Vec<_>>();
        let candidate =
            recipe
                .materialize_with_headers(node, "settlement", RecipeRole::new("fee", "change"), &headers, |_, _, _| Ok(Vec::new()))?;
        let prepared = candidate.prepare(node, installed, reference)?;
        let (signed, signing) = Candidate::sign_compared(node, installed, &prepared, reference)?;
        let preflight = estimate_and_admit(node, &signed)?;
        BUDGET.check(&signed, preflight.estimate_cycles.cycles.value())?;
        Ok(Prepared { candidate, prepared, signed, signing, preflight })
    }
}

struct Parts {
    children: Vec<String>,
    required: Vec<RecipeRole>,
    fee: packed::OutPoint,
    change: Cell,
    witnesses: Vec<(usize, RecipeRole)>,
}

fn swap(
    recipe: &mut RecipeBuilder<'_>,
    node: &Backend,
    [intent, pool]: [&Program; 2],
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
) -> Result<Parts> {
    let [state, a, b, nonce, custody, fee] = into_array(inputs, "swap inputs")?;
    let [next_state, next_a, next_b, next_nonce, next_custody, payout, change] = into_array(outputs, "swap outputs")?;
    recipe.action(
        "swap",
        RecipeAction {
            inputs: ["pool", "reserve-a", "reserve-b"].map(str::to_owned).into(),
            outputs: ["pool", "reserve-a", "reserve-b"].map(str::to_owned).into(),
            entry: Some(group_entry(pool, Input, "pool", &lock_at(node, &state)?)?),
            ..Default::default()
        },
        [state, a, b],
        [next_state, next_a, next_b],
    )?;
    recipe.action(
        "mandate",
        RecipeAction {
            inputs: ["nonce", "custody"].map(str::to_owned).into(),
            outputs: ["nonce", "custody"].map(str::to_owned).into(),
            requires: vec![RecipeRole::new("payout", "asset")],
            entry: Some(group_entry(intent, Input, "nonce", &lock_at(node, &nonce)?)?),
            ..Default::default()
        },
        [nonce, custody],
        [next_nonce, next_custody],
    )?;
    recipe.action(
        "payout",
        RecipeAction { outputs: vec!["asset".into()], requires: vec![RecipeRole::new("swap", "pool")], ..Default::default() },
        [],
        [payout],
    )?;
    Ok(Parts {
        children: ["swap", "mandate", "payout", "fee"].map(str::to_owned).into(),
        required: vec![RecipeRole::new("payout", "asset"), RecipeRole::new("mandate", "nonce")],
        fee,
        change,
        witnesses: vec![(0, RecipeRole::new("swap", "pool")), (3, RecipeRole::new("mandate", "nonce"))],
    })
}

fn redeem(
    recipe: &mut RecipeBuilder<'_>,
    node: &Backend,
    [intent, claim]: [&Program; 2],
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
) -> Result<Parts> {
    let [nonce, vault, reserve, ticket, fee] = into_array(inputs, "Claim inputs")?;
    let [next_vault, next_reserve, payout, residual, next_nonce, change] = into_array(outputs, "Claim outputs")?;
    let mut ticket_entry = group_entry(claim, Input, "ticket", &type_at(node, &ticket)?)?;
    ticket_entry.slot_action = Some("redeem".into());
    recipe.action("ticket", RecipeAction { entry: Some(ticket_entry), ..Default::default() }, [], [])?;
    recipe.action(
        "mandate",
        RecipeAction {
            inputs: vec!["nonce".into()],
            requires: vec![RecipeRole::new("nonce", "successor")],
            entry: Some(group_entry(intent, Input, "nonce", &lock_at(node, &nonce)?)?),
            ..Default::default()
        },
        [nonce],
        [],
    )?;
    recipe.action(
        "redeem",
        RecipeAction {
            children: vec!["ticket".into()],
            inputs: ["vault", "reserve", "ticket"].map(str::to_owned).into(),
            outputs: ["vault", "reserve", "payout", "residual"].map(str::to_owned).into(),
            entry: Some(group_entry(claim, Input, "vault", &type_at(node, &vault)?)?),
            ..Default::default()
        },
        [vault, reserve, ticket],
        [next_vault, next_reserve, payout, residual],
    )?;
    recipe.action(
        "nonce",
        RecipeAction { outputs: vec!["successor".into()], requires: vec![RecipeRole::new("redeem", "payout")], ..Default::default() },
        [],
        [next_nonce],
    )?;
    Ok(Parts {
        children: ["mandate", "redeem", "nonce", "fee"].map(str::to_owned).into(),
        required: vec![RecipeRole::new("redeem", "payout"), RecipeRole::new("nonce", "successor")],
        fee,
        change,
        witnesses: vec![
            (0, RecipeRole::new("mandate", "nonce")),
            (1, RecipeRole::new("redeem", "vault")),
            (3, RecipeRole::new("redeem", "ticket")),
        ],
    })
}

fn into_array<T, const N: usize>(cells: Vec<T>, label: &str) -> Result<[T; N]> {
    cells.try_into().map_err(|cells: Vec<_>| anyhow::anyhow!("Recipe requires {N} {label}, found {}", cells.len()))
}

fn lock_at(node: &Backend, point: &packed::OutPoint) -> Result<packed::Script> {
    Ok(node.live.get(point).context("missing live Recipe input")?.0.lock())
}

fn type_at(node: &Backend, point: &packed::OutPoint) -> Result<packed::Script> {
    node.live.get(point).context("missing live Recipe input")?.0.type_().to_opt().context("missing Recipe input Type")
}

pub(super) struct Prepared {
    candidate: Candidate,
    prepared: bundle::Prepared,
    pub(super) signed: TransactionView,
    signing: ProtocolBundleSignedTransactionEvidence,
    preflight: IntentPreflight,
}

impl Prepared {
    pub(super) fn observe(self) -> (TransactionView, Value) {
        let evidence = json!({
            "bundle":self.prepared.report,"signing":self.signing,
            "estimate_cycles":self.preflight.estimate_cycles,"tx_pool":self.preflight.tx_pool,
        });
        (self.signed, evidence)
    }

    pub(super) fn commit(self, node: &mut Backend, label: &str) -> Result<Vec<packed::OutPoint>> {
        let bundle_hash = self.prepared.report["offline_report"]["bundle_hash"].clone();
        let points = bundle::commit_prepared(node, self.prepared, self.signed, self.signing, label, &BUDGET)?;
        self.candidate.record_settlement(node, bundle_hash)?;
        Ok(points)
    }
}
