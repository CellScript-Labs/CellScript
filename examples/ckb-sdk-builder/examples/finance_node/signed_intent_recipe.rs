//! Compose the business settlement from the existing Intent and domain cells.

use super::{
    backend::{Backend, Cell, Program},
    bundle,
    recipe_builder::{group_entry, Candidate, RecipeBuilder},
    signed_intent::{estimate_and_admit, IntentPreflight},
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::Input,
};
use cellscript_ckb_adapter::ProtocolBundleSignedTransactionEvidence;
use ckb_types::{core::TransactionView, packed, prelude::*};
use serde_json::{json, Value};

const BUDGET: CommitBudget = CommitBudget { cycles: 10_000_000, transaction_bytes: 8192, witness_bytes: 1024 };
const BATCH_BUDGET: CommitBudget = CommitBudget { cycles: 16_000_000, transaction_bytes: 8192, witness_bytes: 1024 };
const POSITION_BUDGET: CommitBudget = CommitBudget { cycles: 10_000_000, transaction_bytes: 8192, witness_bytes: 2048 };

#[derive(Clone, Copy)]
pub(super) enum Domain<'a> {
    Swap(&'a Program),
    Batch(&'a Program),
    Claim(&'a Program),
    NativeClaim(&'a Program),
    Position([&'a Program; 2]),
    PositionRelease,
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
            Self::Batch(pool) => batch(&mut recipe, node, [intent, pool], inputs, outputs)?,
            Self::Claim(claim) => redeem(&mut recipe, node, [intent, claim], inputs, outputs, false)?,
            Self::NativeClaim(claim) => redeem(&mut recipe, node, [intent, claim], inputs, outputs, true)?,
            Self::Position([pool, position]) => collect(&mut recipe, node, [intent, pool, position], inputs, outputs)?,
            Self::PositionRelease => release(&mut recipe, node, intent, inputs, outputs)?,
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
        let budget = match self {
            Self::Batch(_) => BATCH_BUDGET,
            Self::Position(_) => POSITION_BUDGET,
            _ => BUDGET,
        };
        budget.check(&signed, preflight.estimate_cycles.cycles.value())?;
        Ok(Prepared { candidate, prepared, signed, signing, preflight, budget })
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
    let mut inputs = inputs;
    let mut outputs = outputs;
    let fee = inputs.pop().context("missing swap fee Cell")?;
    let change = outputs.pop().context("missing swap change Cell")?;
    let [trade, mandate, payout] = ["swap", "mandate", "payout"];
    let required = swap_leg(recipe, node, [intent, pool], [trade, mandate, payout], inputs, outputs)?;
    Ok(Parts {
        children: [trade, mandate, payout, "fee"].map(str::to_owned).into(),
        required,
        fee,
        change,
        witnesses: vec![(0, RecipeRole::new(trade, "pool")), (3, RecipeRole::new(mandate, "nonce"))],
    })
}

fn swap_leg(
    recipe: &mut RecipeBuilder<'_>,
    node: &Backend,
    [intent, pool]: [&Program; 2],
    [trade, mandate, payment]: [&str; 3],
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
) -> Result<Vec<RecipeRole>> {
    let [state, a, b, nonce, custody] = into_array(inputs, "swap leg inputs")?;
    let [next_state, next_a, next_b, next_nonce, next_custody, payout] = into_array(outputs, "swap leg outputs")?;
    recipe.action(
        trade,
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
        mandate,
        RecipeAction {
            inputs: ["nonce", "custody"].map(str::to_owned).into(),
            outputs: ["nonce", "custody"].map(str::to_owned).into(),
            requires: vec![RecipeRole::new(payment, "asset")],
            entry: Some(group_entry(intent, Input, "nonce", &lock_at(node, &nonce)?)?),
            ..Default::default()
        },
        [nonce, custody],
        [next_nonce, next_custody],
    )?;
    recipe.action(
        payment,
        RecipeAction { outputs: vec!["asset".into()], requires: vec![RecipeRole::new(trade, "pool")], ..Default::default() },
        [],
        [payout],
    )?;
    Ok(vec![RecipeRole::new(payment, "asset"), RecipeRole::new(mandate, "nonce")])
}

fn batch(
    recipe: &mut RecipeBuilder<'_>,
    node: &Backend,
    programs: [&Program; 2],
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
) -> Result<Parts> {
    ensure!(inputs.len() == 11 && outputs.len() == 13, "expected two swap legs and shared fee funding");
    let mut inputs = inputs.into_iter();
    let mut outputs = outputs.into_iter();
    let mut required = Vec::new();
    let mut witnesses = Vec::new();
    for (offset, name, roles @ [trade, mandate, _]) in [
        (0, "first", ["first-swap", "first-mandate", "first-payout"]),
        (5, "second", ["second-swap", "second-mandate", "second-payout"]),
    ] {
        let results = swap_leg(recipe, node, programs, roles, inputs.by_ref().take(5).collect(), outputs.by_ref().take(6).collect())?;
        required.extend(results.iter().cloned());
        recipe.action(
            name,
            RecipeAction { children: roles.map(str::to_owned).into(), requires: results, ..Default::default() },
            [],
            [],
        )?;
        witnesses.extend([(offset, RecipeRole::new(trade, "pool")), (offset + 3, RecipeRole::new(mandate, "nonce"))]);
    }
    Ok(Parts {
        children: ["first", "second", "fee"].map(str::to_owned).into(),
        required,
        fee: inputs.next().context("missing batch fee Cell")?,
        change: outputs.next().context("missing batch change Cell")?,
        witnesses,
    })
}

fn redeem(
    recipe: &mut RecipeBuilder<'_>,
    node: &Backend,
    [intent, claim]: [&Program; 2],
    inputs: Vec<packed::OutPoint>,
    mut outputs: Vec<Cell>,
    native: bool,
) -> Result<Parts> {
    let [nonce, vault, third, fourth, fee] = into_array(inputs, "Claim inputs")?;
    ensure!(outputs.len() == if native { 5 } else { 6 }, "incorrect Claim output layout");
    let (payout_storage, reserve, ticket, next_reserve) =
        if native { (Some(fourth), None, third, None) } else { (None, Some(third), fourth, Some(outputs.remove(1))) };
    let [next_vault, payout, residual, next_nonce, change] = into_array(outputs, "Claim outputs")?;
    let mut children = vec!["mandate".into(), "redeem".into(), "nonce".into()];
    let mut redeem_requires = Vec::new();
    if let Some(storage) = payout_storage {
        recipe.action(
            "payment-storage",
            RecipeAction { inputs: vec!["funding".into()], results: vec!["capacity".into()], ..Default::default() },
            [storage],
            [],
        )?;
        children.push("payment-storage".into());
        redeem_requires.push(RecipeRole::new("payment-storage", "capacity"));
    }
    children.push("fee".into());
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
            inputs: std::iter::once("vault").chain((!native).then_some("reserve")).chain(["ticket"]).map(str::to_owned).collect(),
            outputs: std::iter::once("vault")
                .chain((!native).then_some("reserve"))
                .chain(["payout", "residual"])
                .map(str::to_owned)
                .collect(),
            requires: redeem_requires,
            entry: Some(group_entry(claim, Input, "vault", &type_at(node, &vault)?)?),
            ..Default::default()
        },
        [Some(vault), reserve, Some(ticket)].into_iter().flatten().collect::<Vec<_>>(),
        [Some(next_vault), next_reserve, Some(payout), Some(residual)].into_iter().flatten().collect::<Vec<_>>(),
    )?;
    recipe.action(
        "nonce",
        RecipeAction { outputs: vec!["successor".into()], requires: vec![RecipeRole::new("redeem", "payout")], ..Default::default() },
        [],
        [next_nonce],
    )?;
    Ok(Parts {
        children,
        required: vec![RecipeRole::new("redeem", "payout"), RecipeRole::new("nonce", "successor")],
        fee,
        change,
        witnesses: vec![
            (0, RecipeRole::new("mandate", "nonce")),
            (1, RecipeRole::new("redeem", "vault")),
            (if native { 2 } else { 3 }, RecipeRole::new("redeem", "ticket")),
        ],
    })
}

fn collect(
    recipe: &mut RecipeBuilder<'_>,
    node: &Backend,
    [intent, pool, position]: [&Program; 3],
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
) -> Result<Parts> {
    let [nonce, pool_cell, reserve_a, reserve_b, position_cell, fee] = into_array(inputs, "Position collection inputs")?;
    let [next_pool, next_a, next_b, next_position, paid_a, paid_b, next_nonce, change] =
        into_array(outputs, "Position collection outputs")?;
    let fees = ["a", "b"].map(|port| RecipeRole::new("fees", port));
    recipe.action(
        "mandate",
        RecipeAction {
            inputs: vec!["nonce".into()],
            entry: Some(group_entry(intent, Input, "nonce", &lock_at(node, &nonce)?)?),
            requires: vec![RecipeRole::new("nonce", "pending")],
            ..Default::default()
        },
        [nonce],
        [],
    )?;
    recipe.action(
        "pool",
        RecipeAction {
            inputs: ["state", "reserve-a", "reserve-b"].map(str::to_owned).into(),
            outputs: ["state", "reserve-a", "reserve-b"].map(str::to_owned).into(),
            entry: Some(group_entry(pool, Input, "state", &type_at(node, &pool_cell)?)?),
            ..Default::default()
        },
        [pool_cell, reserve_a, reserve_b],
        [next_pool, next_a, next_b],
    )?;
    recipe.action(
        "position",
        RecipeAction {
            inputs: vec!["state".into()],
            outputs: vec!["state".into()],
            requires: vec![RecipeRole::new("pool", "state")],
            entry: Some(group_entry(position, Input, "state", &type_at(node, &position_cell)?)?),
            ..Default::default()
        },
        [position_cell],
        [next_position],
    )?;
    recipe.action(
        "fees",
        RecipeAction {
            outputs: ["a", "b"].map(str::to_owned).into(),
            requires: vec![RecipeRole::new("position", "state")],
            ..Default::default()
        },
        [],
        [paid_a, paid_b],
    )?;
    recipe.action(
        "nonce",
        RecipeAction { outputs: vec!["pending".into()], requires: fees.to_vec(), ..Default::default() },
        [],
        [next_nonce],
    )?;
    Ok(Parts {
        children: ["mandate", "pool", "position", "fees", "nonce", "fee"].map(str::to_owned).into(),
        required: fees.into_iter().chain([RecipeRole::new("nonce", "pending")]).collect(),
        fee,
        change,
        witnesses: vec![
            (0, RecipeRole::new("mandate", "nonce")),
            (1, RecipeRole::new("pool", "state")),
            (4, RecipeRole::new("position", "state")),
        ],
    })
}

fn release(
    recipe: &mut RecipeBuilder<'_>,
    node: &Backend,
    intent: &Program,
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
) -> Result<Parts> {
    let [nonce, escrow_a, escrow_b, fee] = into_array(inputs, "Position release inputs")?;
    let [next_nonce, paid_a, paid_b, change] = into_array(outputs, "Position release outputs")?;
    let fees = ["a", "b"].map(|port| RecipeRole::new("release", port));
    recipe.action(
        "mandate",
        RecipeAction {
            inputs: vec!["nonce".into()],
            outputs: vec!["cleared".into()],
            requires: fees.to_vec(),
            entry: Some(group_entry(intent, Input, "nonce", &lock_at(node, &nonce)?)?),
            ..Default::default()
        },
        [nonce],
        [next_nonce],
    )?;
    recipe.action(
        "release",
        RecipeAction {
            inputs: ["a", "b"].map(str::to_owned).into(),
            outputs: ["a", "b"].map(str::to_owned).into(),
            ..Default::default()
        },
        [escrow_a, escrow_b],
        [paid_a, paid_b],
    )?;
    Ok(Parts {
        children: ["mandate", "release", "fee"].map(str::to_owned).into(),
        required: fees.into_iter().chain([RecipeRole::new("mandate", "cleared")]).collect(),
        fee,
        change,
        witnesses: vec![(0, RecipeRole::new("mandate", "nonce"))],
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
    budget: CommitBudget,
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
        let points = bundle::commit_prepared(node, self.prepared, self.signed, self.signing, label, &self.budget)?;
        self.candidate.record_settlement(node, bundle_hash)?;
        Ok(points)
    }
}
