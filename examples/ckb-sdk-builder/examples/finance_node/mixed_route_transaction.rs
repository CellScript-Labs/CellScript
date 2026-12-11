//! Materialize pool and wallet coordinates for an authenticated mixed route.

use super::*;
use crate::{
    concentrated_settlement::{receipt_fields, receipt_script, swap_witnesses, SwapWitness},
    recipe_builder::{Candidate as RecipeCandidate, RecipeBuilder},
};
use cellscript::protocol_bundle::recipe::{RecipeAction, RecipePlan, RecipeRole};
use std::cmp::Reverse;

#[path = "mixed_route_recipe.rs"]
mod recipe;
use recipe::{PathRoles, RangeCells, ROOT, STATE, WALLET};

pub(super) struct Candidate {
    pub(super) recipe: RecipeCandidate,
    pub(super) reference: TransactionView,
    pub(super) expected_outputs: Vec<Cell>,
    pub(super) closing: [u128; 3],
    pub(super) wallet_outputs: Vec<(usize, usize)>,
    pub(super) capacity_funding: packed::OutPoint,
    pub(super) paths: Vec<SettlementCoordinates>,
}

pub(super) struct SettlementCoordinates {
    pub(super) fixed_output: usize,
    pub(super) range_output: usize,
    pub(super) receipt_output: usize,
    pub(super) payment: packed::OutPoint,
    pub(super) amount: u128,
}

struct PathCoordinates {
    fixed: [usize; 2],
    range: [usize; 2],
}

fn state_coordinates(layout: &RecipePlan, action: &str) -> Result<[usize; 2]> {
    Ok([layout.input_index(action, STATE)?, layout.output_index(action, STATE)?])
}

pub(super) fn materialize(
    node: &mut Backend,
    programs: &Deployments<'_>,
    pools: &Pools,
    wallet: &Wallet,
    book: &Holdings,
    quote: &Quoted,
) -> Result<Candidate> {
    let owner = node.owner(wallet.key);
    let opening = book.values(node, wallet.key)?;
    ensure!(opening[1] >= quote.intermediate_required()?, "mixed route requires wallet funding of the intermediate asset");
    let first_path = &quote.branches.first().context("mixed route lacks a path")?.legs;
    let sold = book.slot(first_path[0].currencies[0])?;
    let bought = book.slot(first_path[1].currencies[1])?;
    let mut closing = opening;
    closing[sold] = closing[sold].checked_sub(u128::from(quote.amounts[0])).context("wallet cannot fund the route input")?;
    closing[bought] = closing[bought].checked_add(u128::from(quote.amounts[1])).context("route credit exceeds u128")?;

    let payments = distinct_payments(node, wallet, book, &quote.branches)?;
    let mut recipe = RecipeBuilder::default();
    let roles = quote.branches.iter().enumerate().map(|(index, path)| PathRoles::new(index, path)).collect::<Vec<_>>();
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut positions = Vec::new();
    for (path, roles) in quote.branches.iter().zip(&roles) {
        let pool = &pools.fixed[path.fixed_index];
        positions.push([inputs.len(), outputs.len()]);
        let next = path.fixed_quote.next;
        let successors = [
            cell(
                pool.controller.clone(),
                Some(pool.identity.clone()),
                protocol::pool_data(programs.fixed, node, pool, next, pool.revision + 1)?,
            ),
            protocol::reserve(programs.fixed, pool, 0, next.reserve_a)?,
            protocol::reserve(programs.fixed, pool, 1, next.reserve_b)?,
        ];
        roles.bind_fixed(&mut recipe, &programs.fixed.pool, pool, &successors)?;
        inputs.extend_from_slice(&pool.points);
        outputs.extend(successors);
    }

    let mut wallet_outputs = Vec::new();
    let mut settlements = Vec::new();
    let mut reference_positions = Vec::new();
    let mut remaining = closing;
    for ((path, roles), fixed) in quote.branches.iter().zip(&roles).zip(positions) {
        let pool = &pools.range[path.range_index];
        let input = inputs.len();
        let output = outputs.len();
        let (payment, amount) = &payments[&path.range_index];
        let mut range_inputs = (0..3)
            .map(|offset| packed::OutPoint::new(path.range_predecessor.tx_hash(), u32::from(path.range_predecessor.index()) + offset))
            .collect::<Vec<_>>();
        range_inputs.push(payment.clone());
        let reserves = pool_cells(programs.range, pool, path.range_execution.successor)?;
        let receipt_output = output + reserves.len();
        let range_hash = script_hash(&pool.identity);
        let receipt = receipt_script(range_hash, &path.range_predecessor, programs.range.swap.script(&[]).code_hash());
        let data = programs.range.swap.data("SwapReceipt", &receipt_fields(range_hash, script_hash(&owner), path.range_request))?;
        let receipt = cell(owner.clone(), Some(receipt), data);
        settlements.push(SettlementCoordinates {
            fixed_output: fixed[1],
            range_output: output,
            receipt_output,
            payment: payment.clone(),
            amount: *amount,
        });

        let required = u128::from(path.range_execution.input);
        let mut payouts = Vec::new();
        for (port, slot, amount) in
            [("payout", path.range_output, u128::from(path.range_execution.output)), ("refund", path.range_input, amount - required)]
        {
            if amount > 0 {
                wallet_outputs.push((receipt_output + 1 + payouts.len(), slot));
                payouts.push((port, token_cell(&programs.fixed.asset, node, &book.scripts[slot], wallet.key, amount)?));
                remaining[slot] =
                    remaining[slot].checked_sub(amount).context("concentrated payout or refund exceeds the wallet settlement")?;
            }
        }
        roles.bind_range(
            &mut recipe,
            programs,
            RangeCells { inputs: &range_inputs, reserves: &reserves, receipt: &receipt, payouts: &payouts },
        )?;
        inputs.extend(range_inputs);
        outputs.extend(reserves);
        outputs.push(receipt);
        outputs.extend(payouts.into_iter().map(|(_, cell)| cell));
        reference_positions.push(PathCoordinates { fixed, range: [input, output] });
    }

    let wallet_start = outputs.len();
    let split = quote.branches.len() > 1;
    for (slot, amount) in remaining.into_iter().enumerate() {
        // Carry a second usable funding Cell forward when a route returns a large residual.
        let extra = if split { amount / 2 } else { 0 };
        for part in [amount - extra, extra].into_iter().filter(|amount| *amount > 0) {
            wallet_outputs.push((outputs.len(), slot));
            outputs.push(token_cell(&programs.fixed.asset, node, &book.scripts[slot], wallet.key, part)?);
        }
    }
    let wallet_inputs = book
        .points
        .iter()
        .flatten()
        .filter(|point| !payments.values().any(|(payment, _)| payment == *point))
        .cloned()
        .collect::<Vec<_>>();
    let capacity_funding = wallet.funding.last().context("no route capacity funding")?.clone();
    let change_output = cell(owner, None, vec![]);
    recipe.action(
        WALLET,
        RecipeAction {
            inputs: (0..wallet_inputs.len()).map(|index| format!("holding-{index}")).chain(["funding".into()]).collect(),
            outputs: (0..outputs.len() - wallet_start).map(|index| format!("holding-{index}")).chain(["change".into()]).collect(),
            requires: roles.iter().map(|role| RecipeRole::new(&role.path, "settlement")).collect(),
            ..Default::default()
        },
        wallet_inputs.iter().cloned().chain(std::iter::once(capacity_funding.clone())).collect::<Vec<_>>(),
        outputs[wallet_start..].iter().cloned().chain(std::iter::once(change_output.clone())).collect::<Vec<_>>(),
    )?;
    let children =
        roles.iter().map(|role| role.fixed.clone()).chain(roles.iter().map(|role| role.path.clone())).chain([WALLET.into()]).collect();
    recipe.action(ROOT, RecipeAction { children, requires: vec![RecipeRole::new(WALLET, "change")], ..Default::default() }, [], [])?;

    inputs.extend(wallet_inputs);
    inputs.push(capacity_funding.clone());
    ensure!(inputs.iter().collect::<BTreeSet<_>>().len() == inputs.len(), "mixed route repeats a live input");
    for point in &inputs {
        node.refresh(point)?;
    }
    let recipe = recipe.materialize(node, ROOT, RecipeRole::new(WALLET, "change"), |layout, input_count, output_count| {
        let positions = roles
            .iter()
            .map(|role| {
                Ok(PathCoordinates { fixed: state_coordinates(layout, &role.fixed)?, range: state_coordinates(layout, &role.range)? })
            })
            .collect::<Result<Vec<_>>>()?;
        witnesses(programs, pools, quote, &positions, input_count, output_count)
    })?;
    let change = outputs.len();
    let expected_outputs = outputs.clone();
    outputs.push(change_output);
    let witness = witnesses(programs, pools, quote, &reference_positions, inputs.len(), outputs.len())?;
    let reference = node.build(&inputs, outputs, change, witness)?;
    Ok(Candidate { recipe, reference, expected_outputs, closing, wallet_outputs, capacity_funding, paths: settlements })
}

fn witnesses(
    programs: &Deployments<'_>,
    pools: &Pools,
    quote: &Quoted,
    positions: &[PathCoordinates],
    input_count: usize,
    output_count: usize,
) -> Result<Vec<packed::WitnessArgs>> {
    let mut entries = Vec::new();
    let mut witnessed = BTreeSet::new();
    for (path, positions) in quote.branches.iter().zip(positions) {
        let [input, output] = positions.fixed;
        entries.push((
            input,
            protocol::composed_swap_witness(
                programs.fixed,
                [input.try_into()?, output.try_into()?],
                path.fixed_direction,
                path.fixed_amount,
            )?,
        ));
        add_asset_entries(programs.fixed, &mut entries, &mut witnessed, &pools.fixed[path.fixed_index].assets, input + 1)?;
    }

    let mut range_witnesses = Vec::new();
    for (path, positions) in quote.branches.iter().zip(positions) {
        let [input, output] = positions.range;
        add_asset_entries(programs.fixed, &mut entries, &mut witnessed, &pools.range[path.range_index].key.assets, input + 1)?;
        let coordinates = [Arg::U64(input.try_into()?), Arg::U64(output.try_into()?)];
        range_witnesses.push(SwapWitness {
            state_input: input,
            state_output: output,
            pool_entry: programs.range.pool.witness(&coordinates)?,
            receipt_entry: programs.range.swap.witness(&coordinates)?,
            range_entries: None,
            proof: &path.range_execution.proof,
        });
    }
    let mut witnesses = swap_witnesses(range_witnesses, input_count, output_count)
        .map_err(|error| anyhow::anyhow!("mixed route witness layout {error:?}"))?;
    for (index, witness) in entries {
        ensure!(witnesses[index].as_slice() == packed::WitnessArgs::default().as_slice(), "mixed route reuses entry witness {index}");
        witnesses[index] = witness;
    }
    Ok(witnesses)
}

fn distinct_payments(
    node: &mut Backend,
    wallet: &Wallet,
    book: &Holdings,
    branches: &[PathQuote],
) -> Result<BTreeMap<usize, (packed::OutPoint, u128)>> {
    let mut by_demand = branches.iter().collect::<Vec<_>>();
    by_demand.sort_by_key(|path| Reverse(path.range_execution.input));
    let mut chosen = BTreeSet::new();
    let mut payments = BTreeMap::new();
    for path in by_demand {
        let required = u128::from(path.range_execution.input);
        let slot = path.range_input;
        let mut found = None;
        for point in &book.points[slot] {
            if !chosen.contains(point) {
                let amount = book.amount_at(node, wallet.key, slot, point)?;
                if amount >= required {
                    chosen.insert(point.clone());
                    found = Some((point.clone(), amount));
                    break;
                }
            }
        }
        payments.insert(
            path.range_index,
            found.context("each concentrated leg requires a distinct wallet funding Cell for its gross input")?,
        );
    }
    Ok(payments)
}

fn add_asset_entries(
    programs: &protocol::Programs,
    entries: &mut Vec<(usize, packed::WitnessArgs)>,
    witnessed: &mut BTreeSet<[u8; 32]>,
    assets: &[packed::Script; 2],
    start: usize,
) -> Result<()> {
    for (offset, asset) in assets.iter().enumerate() {
        if witnessed.insert(script_hash(asset)) {
            entries.push((start + offset, programs.asset.witness(&[])?));
        }
    }
    Ok(())
}
