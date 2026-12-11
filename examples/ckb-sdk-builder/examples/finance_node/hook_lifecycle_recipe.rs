//! Compose a pool transition with its ordered lifecycle phases and Hook state.

use super::{Operation, *};
use crate::recipe_builder::{group_entry, Candidate, RecipeBuilder};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};

pub(super) fn compose(
    node: &Backend,
    programs: [&Program; 3],
    pool: &TransactionView,
    operation: Operation,
    prior: Option<&packed::OutPoint>,
    successor: Cell,
) -> Result<Candidate> {
    let [controller, state, hold] = programs;
    let inputs = pool.inputs().into_iter().map(|input| input.previous_output()).collect::<Vec<_>>();
    let outputs = pool.outputs().into_iter().zip(pool.outputs_data().into_iter().map(|bytes| bytes.raw_data()));
    let (input_ports, output_ports): (&[&str], &[&str]) = match operation {
        Operation::Initialize => (
            &["funding", "pool", "wallet-a", "wallet-b"],
            &["pool", "reserve-a", "reserve-b", "wallet-a", "wallet-b", "shares", "locked-minimum", "change"],
        ),
        Operation::Deposit => (
            &["pool", "reserve-a", "reserve-b", "funding", "wallet-a", "wallet-b"],
            &["pool", "reserve-a", "reserve-b", "wallet-a", "wallet-b", "shares", "change"],
        ),
        Operation::Withdraw => (
            &["pool", "reserve-a", "reserve-b", "funding", "shares"],
            &["pool", "reserve-a", "reserve-b", "payout-a", "payout-b", "shares", "change"],
        ),
        Operation::Swap(..) | Operation::Donate => (
            &["pool", "reserve-a", "reserve-b", "funding", "wallet-a", "wallet-b"],
            &["pool", "reserve-a", "reserve-b", "wallet-a", "wallet-b", "change"],
        ),
    };
    let pool_input = inputs.get(usize::from(matches!(operation, Operation::Initialize))).context("missing lifecycle input")?;
    let pool_lock = node.live.get(pool_input).context("missing lifecycle predecessor")?.0.lock();
    let hook_type = successor.0.type_().to_opt().context("missing Hook State Type")?;
    let hook_lock = successor.0.lock();
    let mut recipe = RecipeBuilder::default();
    recipe.action(
        "pool",
        RecipeAction {
            inputs: input_ports.iter().map(|port| (*port).into()).collect(),
            outputs: output_ports.iter().map(|port| (*port).into()).collect(),
            requires: vec![RecipeRole::new("before", "checked")],
            entry: Some(group_entry(controller, Input, "pool", &pool_lock)?),
            ..Default::default()
        },
        inputs,
        outputs.collect::<Vec<_>>(),
    )?;
    recipe.action("before", RecipeAction { results: vec!["checked".into()], ..Default::default() }, [], [])?;
    recipe.action(
        "after",
        RecipeAction { results: vec!["checked".into()], requires: vec![RecipeRole::new("pool", "pool")], ..Default::default() },
        [],
        [],
    )?;
    let mut hook_children = Vec::new();
    if prior.is_some() {
        let mut entry = group_entry(hold, Input, "state", &hook_lock)?;
        entry.slot_action = Some("hook".into());
        recipe.action("carry-state", RecipeAction { entry: Some(entry), ..Default::default() }, [], [])?;
        hook_children.push("carry-state".into());
    }
    recipe.action(
        "hook",
        RecipeAction {
            inputs: prior.iter().map(|_| "state".into()).collect(),
            outputs: vec!["state".into()],
            children: hook_children,
            requires: vec![RecipeRole::new("before", "checked"), RecipeRole::new("after", "checked")],
            entry: Some(group_entry(state, if prior.is_some() { Input } else { Output }, "state", &hook_type)?),
            ..Default::default()
        },
        prior.cloned().into_iter(),
        [successor],
    )?;
    recipe.action(
        "lifecycle",
        RecipeAction {
            children: ["before", "pool", "after", "hook"].map(str::to_owned).into(),
            requires: vec![RecipeRole::new("hook", "state")],
            ..Default::default()
        },
        [],
        [],
    )?;
    recipe.materialize(node, "lifecycle", RecipeRole::new("pool", "change"), |layout, _, _| {
        let witnesses = pool
            .witnesses()
            .into_iter()
            .map(|bytes| packed::WitnessArgs::from_slice(&bytes.raw_data()))
            .collect::<Result<Vec<_>, _>>()?;
        let pool_index = layout.input_index("pool", "pool")?;
        ensure!(pool_index == usize::from(matches!(operation, Operation::Initialize)), "Recipe changed the pool witness index");
        Ok(witnesses)
    })
}
