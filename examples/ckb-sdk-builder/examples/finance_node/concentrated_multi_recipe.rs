//! Compose ordered wallet postings and bind the settlement to its Cell layout.

use super::*;
use crate::{
    concentrated_multi_batch::{Action, Operation, WalletChange},
    concentrated_multi_batch_quotes::BatchQuote,
    recipe_builder::{Candidate, RecipeBuilder},
};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeEntry, RecipeRole},
    ProtocolCellLocation, ProtocolEntryIdentity, ProtocolEntryKind, ProtocolScriptRole,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const TRANSCRIPT: &str = "transcript";
const SETTLEMENT: &str = "settlement";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Resource {
    Pool(usize),
    Claim(usize),
    Position(usize),
}

fn state_resources(action: Action) -> [Option<Resource>; 2] {
    match action {
        Action::Swap { pool, .. } | Action::Donate { pool, .. } | Action::Forfeit { pool, .. } => [Some(Resource::Pool(pool)), None],
        Action::Redeem { claim, .. } => [Some(Resource::Claim(claim)), None],
        Action::FundPosition { pool, position, .. } => [Some(Resource::Pool(pool)), Some(Resource::Position(position))],
        Action::Pay { .. } => [None, None],
    }
}

fn row_name(index: usize, action: Action) -> String {
    let kind = match action {
        Action::Swap { .. } => "swap",
        Action::Donate { .. } => "donate",
        Action::Pay { .. } => "pay",
        Action::Forfeit { .. } => "forfeit",
        Action::Redeem { .. } => "redeem",
        Action::FundPosition { .. } => "fund-position",
    };
    format!("row-{index:02}-{kind}")
}

struct Credit {
    amount: u128,
    producer: Option<usize>,
}

fn wallet_result(owner: usize, asset: usize) -> String {
    format!("wallet-{owner}-asset-{asset}")
}

fn spend(
    balance: &mut VecDeque<Credit>,
    mut amount: u128,
    row_names: &[String],
    result: &str,
    requires: &mut BTreeSet<RecipeRole>,
) -> Result<()> {
    while amount != 0 {
        let credit = balance.front_mut().context("ordered Recipe debit exceeds the available wallet postings")?;
        let spent = credit.amount.min(amount);
        if let Some(producer) = credit.producer {
            requires.insert(RecipeRole::new(&row_names[producer], result));
        }
        credit.amount -= spent;
        amount -= spent;
        if credit.amount == 0 {
            balance.pop_front();
        }
    }
    Ok(())
}

fn add_transcript(recipe: &mut RecipeBuilder<'_>, quote: &BatchQuote, operations: &[Operation]) -> Result<Vec<String>> {
    ensure!(operations.len() == quote.execution.wallet_postings.len(), "Recipe commands differ from the quoted transcript");
    let names: Vec<_> = operations.iter().enumerate().map(|(index, operation)| row_name(index, operation.action)).collect();
    let mut wallets: Vec<Vec<VecDeque<Credit>>> = quote
        .opening
        .iter()
        .map(|wallet| {
            wallet.iter().map(|&amount| (amount > 0).then_some(Credit { amount, producer: None }).into_iter().collect()).collect()
        })
        .collect();
    let mut writers = BTreeMap::new();
    for (index, (operation, postings)) in operations.iter().zip(&quote.execution.wallet_postings).enumerate() {
        let mut requires = BTreeSet::new();
        let mut results = vec!["posting".into()];
        for resource in state_resources(operation.action).into_iter().flatten() {
            if let Some(previous) = writers.insert(resource, index) {
                requires.insert(RecipeRole::new(&names[previous], "posting"));
            }
        }
        for posting in postings {
            let balance = &mut wallets[posting.owner][posting.asset];
            let result = wallet_result(posting.owner, posting.asset);
            match posting.change {
                WalletChange::Debit(amount) => spend(balance, amount, &names, &result, &mut requires)?,
                WalletChange::Credit(amount) => {
                    balance.push_back(Credit { amount, producer: Some(index) });
                    results.push(result);
                }
            }
        }
        recipe.action(
            &names[index],
            RecipeAction { results, requires: requires.into_iter().collect(), ..Default::default() },
            [],
            [],
        )?;
    }
    recipe.action(
        TRANSCRIPT,
        RecipeAction { children: names.clone(), results: vec![SETTLEMENT.into()], ..Default::default() },
        [],
        [],
    )?;
    Ok(names)
}

fn entry(location: ProtocolCellLocation, port: &str, program: &Program, script: &packed::Script) -> Result<RecipeEntry> {
    Ok(RecipeEntry {
        location,
        port: port.into(),
        slot_action: None,
        entry: ProtocolEntryIdentity { kind: ProtocolEntryKind::Action, name: program.entry.clone() },
        script_role: ProtocolScriptRole::Type,
        script: bundle::script_identity(script)?,
    })
}

fn result() -> Vec<RecipeRole> {
    vec![RecipeRole::new(TRANSCRIPT, SETTLEMENT)]
}

fn witnesses<'a, const N: usize>(
    recipe: &mut RecipeBuilder<'a>,
    name: &str,
    anchor: &'static str,
    slots: [&str; N],
    program: &'a Program,
) {
    let action = name.to_owned();
    recipe.witnesses(slots.map(|port| RecipeRole::new(name, port)), move |_, layout| {
        let input = layout.input_index(&action, anchor)?;
        let output = layout.output_index(&action, anchor)?;
        let witness = program.witness(&[Arg::U64(input as u64), Arg::U64(output as u64)])?;
        Ok(std::array::from_fn(|_| witness.clone()))
    });
}

fn take<const N: usize, T>(cells: &mut impl Iterator<Item = T>) -> Result<[T; N]> {
    cells.take(N).collect::<Vec<_>>().try_into().ok().context("ordered Recipe has incomplete Cell bindings")
}

pub(super) fn market_name(index: usize) -> String {
    format!("market-{index}")
}

pub(super) fn claim_name(index: usize) -> String {
    format!("claim-{index}")
}

pub(super) fn compose(node: &Backend, programs: &Programs, quote: &BatchQuote, outputs: &[Cell], sponsor: u8) -> Result<Candidate> {
    let mut recipe = RecipeBuilder::default();
    let rows = add_transcript(&mut recipe, quote, quote.operations())?;
    let mut children = vec![TRANSCRIPT.into()];
    let mut inputs = quote.inputs().cloned();
    let mut outputs = outputs.iter().cloned();
    for index in 0..quote.execution.markets.len() {
        let name = market_name(index);
        let receipt_name = format!("receipt-{index}");
        let [pool, reserve_a, reserve_b, receipt] = take::<4, _>(&mut outputs)?;
        let pool_type = pool.0.type_().to_opt().context("ordered pool successor lacks its Type")?;
        let receipt_type = receipt.0.type_().to_opt().context("ordered receipt lacks its Type")?;
        recipe.action(
            &name,
            RecipeAction {
                inputs: ["pool", "reserve-a", "reserve-b"].map(str::to_owned).into(),
                outputs: ["pool", "reserve-a", "reserve-b"].map(str::to_owned).into(),
                requires: result(),
                entry: Some(entry(ProtocolCellLocation::Input, "pool", &programs.pool, &pool_type)?),
                ..Default::default()
            },
            take::<3, _>(&mut inputs)?,
            [pool, reserve_a, reserve_b],
        )?;
        recipe.action(
            &receipt_name,
            RecipeAction {
                outputs: vec!["receipt".into()],
                requires: vec![RecipeRole::new(&name, "pool")],
                entry: Some(entry(ProtocolCellLocation::Output, "receipt", &programs.swap, &receipt_type)?),
                ..Default::default()
            },
            [],
            [receipt],
        )?;
        witnesses(&mut recipe, &name, "pool", ["pool"], &programs.pool);
        children.extend([name, receipt_name]);
    }
    for (owner, wallet) in quote.opening.iter().enumerate() {
        let name = format!("wallet-{owner}");
        let ports: Vec<_> = (0..wallet.len()).map(|index| format!("asset-{index}")).collect();
        recipe.action(
            &name,
            RecipeAction { inputs: ports.clone(), outputs: ports, requires: result(), ..Default::default() },
            inputs.by_ref().take(wallet.len()).collect::<Vec<_>>(),
            outputs.by_ref().take(wallet.len()).collect::<Vec<_>>(),
        )?;
        children.push(name);
    }
    for index in 0..quote.claims.len() {
        let name = claim_name(index);
        let program = programs.claims.as_ref().context("ordered Recipe needs the Claim program")?;
        let [vault, backing, ticket] = take::<3, _>(&mut inputs)?;
        let ticket_cell = &node.live.get(&ticket).context("missing ordered Claim input")?.0;
        let ticket_type = ticket_cell.type_().to_opt().context("ordered Claim ticket lacks its Type")?;
        recipe.action(
            &name,
            RecipeAction {
                inputs: ["vault", "backing", "ticket"].map(str::to_owned).into(),
                outputs: ["vault", "backing", "residual"].map(str::to_owned).into(),
                requires: result(),
                entry: Some(entry(ProtocolCellLocation::Input, "ticket", program, &ticket_type)?),
                ..Default::default()
            },
            [vault, backing, ticket],
            take::<3, _>(&mut outputs)?,
        )?;
        witnesses(&mut recipe, &name, "vault", ["vault", "ticket"], program);
        children.push(name);
    }
    for index in 0..quote.execution.positions.len() {
        let name = format!("position-{index}");
        let [position] = take::<1, _>(&mut outputs)?;
        let position_type = position.0.type_().to_opt().context("ordered Position successor lacks its Type")?;
        recipe.action(
            &name,
            RecipeAction {
                inputs: vec!["position".into()],
                outputs: vec!["position".into()],
                requires: result(),
                entry: Some(entry(ProtocolCellLocation::Input, "position", &programs.position, &position_type)?),
                ..Default::default()
            },
            take::<1, _>(&mut inputs)?,
            [position],
        )?;
        witnesses(&mut recipe, &name, "position", ["position"], &programs.position);
        children.push(name);
    }
    let [fee] = take::<1, _>(&mut inputs)?;
    ensure!(inputs.next().is_none() && outputs.next().is_none(), "ordered Recipe has unbound Cells");
    let indices: BTreeMap<_, _> = rows.iter().enumerate().map(|(index, row)| (row.as_str(), index)).collect();
    recipe.finish_with_witnesses(node, sponsor, fee, children, |layout, _, outputs| {
        let order = layout.execution_order().iter().filter_map(|name| indices.get(name.as_str()).copied()).collect::<Vec<_>>();
        let tape = quote.execution.tape_for_order(&order).context("ordered Recipe has an incomplete transcript")?;
        let mut witnesses = vec![packed::WitnessArgs::default(); outputs];
        witnesses.push(packed::WitnessArgs::new_builder().output_type(Some(Bytes::from(tape)).pack()).build());
        Ok(witnesses)
    })
}
