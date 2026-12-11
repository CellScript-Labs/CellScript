//! Compose governed native swaps and the existing fee custody operations.

use super::{Backend, Cell, FeePrograms, Program, Programs, TransactionView};
use crate::recipe_builder::{group_entry, transaction_cells, ComparedCandidate, RecipeBuilder};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeEntry, RecipeRole},
    ProtocolCellLocation::{self, Input, Output},
};
use ckb_types::packed;

const POOL_CELLS: &[&str] = &["state", "native-reserve", "token-reserve"];
const CUSTODY_CELLS: &[&str] = &["state", "native-vault", "token-vault"];
const WALLET_ASSETS: &[&str] = &["native", "token"];

struct Draft<'a> {
    node: &'a Backend,
    reference: TransactionView,
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
    next_input: usize,
    next_output: usize,
    children: Vec<String>,
    recipe: RecipeBuilder<'a>,
}

impl<'a> Draft<'a> {
    fn new(node: &'a Backend, reference: TransactionView) -> Self {
        let (inputs, outputs) = transaction_cells(&reference);
        Self {
            node,
            reference,
            inputs,
            outputs,
            next_input: 0,
            next_output: 0,
            children: Vec::new(),
            recipe: RecipeBuilder::default(),
        }
    }

    fn entry(&self, program: &Program, location: ProtocolCellLocation, offset: usize, port: &str) -> Result<RecipeEntry> {
        let cell = match location {
            Input => {
                let point = self.inputs.get(self.next_input + offset).context("missing fee Recipe input")?;
                &self.node.live.get(point).context("missing fee Recipe predecessor")?.0
            }
            Output => &self.outputs.get(self.next_output + offset).context("missing fee Recipe output")?.0,
        };
        let script = if program.action { cell.type_().to_opt().context("missing fee Recipe Type Script")? } else { cell.lock() };
        group_entry(program, location, port, &script)
    }

    fn place(&mut self, name: &str, inputs: &[&str], outputs: &[&str], mut action: RecipeAction) -> Result<()> {
        let next_input = self.next_input + inputs.len();
        let next_output = self.next_output + outputs.len();
        action.inputs = inputs.iter().map(|port| (*port).into()).collect();
        action.outputs = outputs.iter().map(|port| (*port).into()).collect();
        self.recipe.action(
            name,
            action,
            self.inputs.get(self.next_input..next_input).context("incomplete fee Recipe inputs")?.iter().cloned(),
            self.outputs.get(self.next_output..next_output).context("incomplete fee Recipe outputs")?.iter().cloned(),
        )?;
        self.next_input = next_input;
        self.next_output = next_output;
        self.children.push(name.into());
        Ok(())
    }

    fn bind_group(&mut self, name: &str, owner: &str, mut entry: RecipeEntry) -> Result<()> {
        entry.slot_action = Some(owner.into());
        self.place(name, &[], &[], RecipeAction { entry: Some(entry), ..Default::default() })
    }

    fn open_treasury(&mut self, name: &str, state: &Program) -> Result<()> {
        let entry = self.entry(state, Output, 0, "state")?;
        self.place(
            name,
            &[],
            CUSTODY_CELLS,
            RecipeAction { requires: vec![RecipeRole::new("pool", "state")], entry: Some(entry), ..Default::default() },
        )
    }

    fn treasury(&mut self, name: &str, vault_name: &str, state: &Program, vault: &Program, requires: Vec<RecipeRole>) -> Result<()> {
        let entry = self.entry(state, Input, 0, "state")?;
        let lock = self.entry(vault, Input, 1, "native-vault")?;
        self.place(name, CUSTODY_CELLS, CUSTODY_CELLS, RecipeAction { entry: Some(entry), requires, ..Default::default() })?;
        self.bind_group(vault_name, name, lock)
    }

    fn finish(mut self, root: &str, change: RecipeRole) -> Result<ComparedCandidate> {
        ensure!(
            self.next_input == self.inputs.len() && self.next_output == self.outputs.len(),
            "fee Recipe does not account for every signed Cell"
        );
        self.recipe.action(root, RecipeAction { children: self.children, ..Default::default() }, [], [])?;
        self.recipe.compare_reference(self.node, root, change, self.reference)
    }
}

pub(super) fn initialise(
    node: &Backend,
    programs: &Programs,
    modules: &FeePrograms,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    draft.place("anchor", &["funding"], &[], RecipeAction::default())?;
    let pool = draft.entry(&programs.pool, Input, 0, "bootstrap")?;
    draft.place("pool", &["bootstrap"], POOL_CELLS, RecipeAction { entry: Some(pool), ..Default::default() })?;
    let asset = draft.entry(&programs.asset, Input, 1, "token")?;
    draft.place(
        "provider",
        WALLET_ASSETS,
        WALLET_ASSETS,
        RecipeAction { entry: Some(asset), requires: vec![RecipeRole::new("pool", "state")], ..Default::default() },
    )?;
    let lp = draft.entry(&programs.lp, Output, 0, "minted")?;
    draft.place(
        "shares",
        &[],
        &["minted", "locked-minimum"],
        RecipeAction { entry: Some(lp), requires: vec![RecipeRole::new("pool", "state")], ..Default::default() },
    )?;
    draft.place(
        "refund",
        &[],
        &["change"],
        RecipeAction {
            requires: vec![RecipeRole::new("provider", "native"), RecipeRole::new("shares", "minted")],
            ..Default::default()
        },
    )?;
    let policy = draft.entry(&modules.policy, Output, 0, "state")?;
    draft.place(
        "fee-policy",
        &[],
        &["state"],
        RecipeAction { entry: Some(policy), requires: vec![RecipeRole::new("pool", "state")], ..Default::default() },
    )?;
    draft.open_treasury("protocol-treasury", &modules.state)?;
    if let Some(extension) = &modules.extension {
        draft.open_treasury("extension-treasury", &extension.state)?;
    }
    draft.finish("initialise-governed-pool", RecipeRole::new("refund", "change"))
}

pub(super) fn update_rate(node: &Backend, modules: &FeePrograms, reference: TransactionView) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    draft.place("governor", &["funding"], &[], RecipeAction::default())?;
    let entry = draft.entry(&modules.policy, Input, 0, "state")?;
    let hold = draft.entry(&modules.hold, Input, 0, "state")?;
    draft.place("fee-policy", &["state"], &["state"], RecipeAction { entry: Some(entry), ..Default::default() })?;
    draft.bind_group("policy-holder", "fee-policy", hold)?;
    draft.place(
        "refund",
        &[],
        &["change"],
        RecipeAction { requires: vec![RecipeRole::new("fee-policy", "state")], ..Default::default() },
    )?;
    draft.finish("update-fee-rate", RecipeRole::new("refund", "change"))
}

pub(super) fn swap(
    node: &Backend,
    programs: &Programs,
    modules: &FeePrograms,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    draft.place("rate-quote", &[], &[], RecipeAction { results: vec!["rate".into()], ..Default::default() })?;
    let pool = draft.entry(&programs.pool, Input, 0, "state")?;
    let native = draft.entry(&programs.reserve, Input, 1, "native-reserve")?;
    let token = draft.entry(&programs.reserve, Input, 2, "token-reserve")?;
    let asset = draft.entry(&programs.asset, Input, 2, "token-reserve")?;
    let pool_state = RecipeRole::new("pool", "state");
    draft.place(
        "pool",
        POOL_CELLS,
        POOL_CELLS,
        RecipeAction { entry: Some(pool), requires: vec![RecipeRole::new("rate-quote", "rate")], ..Default::default() },
    )?;
    for (name, entry) in [("native-reserve", native), ("token-reserve", token), ("token-asset", asset)] {
        draft.bind_group(name, "pool", entry)?;
    }

    let mut wallet_requires = vec![pool_state.clone(), RecipeRole::new("protocol-treasury", "state")];
    if modules.extension.is_some() {
        wallet_requires.push(RecipeRole::new("extension-treasury", "state"));
    }
    draft.place(
        "wallet",
        &["funding", "native", "token"],
        &["native", "token", "change"],
        RecipeAction { requires: wallet_requires, ..Default::default() },
    )?;
    let policy = draft.entry(&modules.policy, Input, 0, "state")?;
    let hold = draft.entry(&modules.hold, Input, 0, "state")?;
    draft.place(
        "fee-policy",
        &["state"],
        &["state"],
        RecipeAction { entry: Some(policy), requires: vec![pool_state.clone()], ..Default::default() },
    )?;
    draft.bind_group("policy-holder", "fee-policy", hold)?;
    draft.treasury(
        "protocol-treasury",
        "protocol-vault",
        &modules.state,
        &modules.vault,
        vec![pool_state.clone(), RecipeRole::new("fee-policy", "state")],
    )?;
    if let Some(extension) = &modules.extension {
        draft.treasury(
            "extension-treasury",
            "extension-vault",
            &extension.state,
            &extension.vault,
            vec![pool_state, RecipeRole::new("extension-actor", "approval")],
        )?;
        draft.place("extension-actor", &["approval"], &["approval"], RecipeAction::default())?;
    }
    draft.finish("settle-governed-swap", RecipeRole::new("wallet", "change"))
}

#[derive(Clone, Copy)]
pub(super) enum Payout {
    ProtocolCollection,
    ExtensionPrefund,
    ExtensionWithdrawal,
}

pub(super) fn treasury_payout(
    node: &Backend,
    programs: &Programs,
    modules: &FeePrograms,
    operation: Payout,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    let (root, actor, state, vault, wallet_inputs) = if matches!(operation, Payout::ProtocolCollection) {
        ("collect-protocol-fees", "beneficiary", &modules.state, &modules.vault, &[][..])
    } else {
        let extension = modules.extension.as_ref().context("missing extension treasury programs")?;
        let root =
            if matches!(operation, Payout::ExtensionPrefund) { "prefund-extension-treasury" } else { "withdraw-extension-treasury" };
        (root, "extension-actor", &extension.state, &extension.vault, WALLET_ASSETS)
    };
    draft.place(actor, &["funding"], &[], RecipeAction::default())?;
    let hold = draft.entry(&modules.hold, Input, 0, "state")?;
    let asset = draft.entry(&programs.asset, Input, 2, "token-vault")?;
    draft.treasury("treasury", "vault", state, vault, Vec::new())?;
    draft.bind_group("treasury-holder", "treasury", hold)?;
    draft.bind_group("token-asset", "treasury", asset)?;
    draft.place(
        "wallet",
        wallet_inputs,
        &["native", "token", "change"],
        RecipeAction { requires: vec![RecipeRole::new("treasury", "state")], ..Default::default() },
    )?;
    draft.finish(root, RecipeRole::new("wallet", "change"))
}
