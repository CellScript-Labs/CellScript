//! Materialize pool and wallet coordinates for an authenticated mixed route.

use super::*;
use crate::concentrated_settlement::{receipt_fields, receipt_script, swap_witnesses, SwapWitness};
use std::cmp::Reverse;

pub(super) struct Candidate {
    pub(super) transaction: TransactionView,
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
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut entries = Vec::new();
    let mut positions = Vec::new();
    let mut witnessed = BTreeSet::new();
    for path in &quote.branches {
        let pool = &pools.fixed[path.fixed_index];
        let input = inputs.len();
        let output = outputs.len();
        positions.push(output);
        entries.push((
            input,
            protocol::composed_swap_witness(programs.fixed, [input as u64, output as u64], path.fixed_direction, path.fixed_amount)?,
        ));
        add_asset_entries(programs.fixed, &mut entries, &mut witnessed, &pool.assets, input + 1)?;
        inputs.extend_from_slice(&pool.points);
        let next = path.fixed_quote.next;
        outputs.extend([
            cell(
                pool.controller.clone(),
                Some(pool.identity.clone()),
                protocol::pool_data(programs.fixed, node, pool, next, pool.revision + 1)?,
            ),
            protocol::reserve(programs.fixed, pool, 0, next.reserve_a)?,
            protocol::reserve(programs.fixed, pool, 1, next.reserve_b)?,
        ]);
    }

    let mut range_witnesses = Vec::new();
    let mut wallet_outputs = Vec::new();
    let mut settlements = Vec::new();
    let mut remaining = closing;
    for (path, fixed_output) in quote.branches.iter().zip(positions) {
        let pool = &pools.range[path.range_index];
        let input = inputs.len();
        let output = outputs.len();
        let (payment, amount) = &payments[&path.range_index];
        inputs.extend((0..3).map(|offset| {
            packed::OutPoint::new(path.range_predecessor.tx_hash(), u32::from(path.range_predecessor.index()) + offset)
        }));
        inputs.push(payment.clone());
        add_asset_entries(programs.fixed, &mut entries, &mut witnessed, &pool.key.assets, input + 1)?;
        outputs.extend(pool_cells(programs.range, pool, path.range_execution.successor)?);
        let receipt_output = outputs.len();
        let range_hash = script_hash(&pool.identity);
        let receipt = receipt_script(range_hash, &path.range_predecessor, programs.range.swap.script(&[]).code_hash());
        let data = programs.range.swap.data("SwapReceipt", &receipt_fields(range_hash, script_hash(&owner), path.range_request))?;
        outputs.push(cell(owner.clone(), Some(receipt), data));
        settlements.push(SettlementCoordinates {
            fixed_output,
            range_output: output,
            receipt_output,
            payment: payment.clone(),
            amount: *amount,
        });

        let required = u128::from(path.range_execution.input);
        for (slot, amount) in [(path.range_output, u128::from(path.range_execution.output)), (path.range_input, amount - required)] {
            if amount > 0 {
                wallet_outputs.push((outputs.len(), slot));
                outputs.push(token_cell(&programs.fixed.asset, node, &book.scripts[slot], wallet.key, amount)?);
                remaining[slot] =
                    remaining[slot].checked_sub(amount).context("concentrated payout or refund exceeds the wallet settlement")?;
            }
        }
        let coordinates = [Arg::U64(input as u64), Arg::U64(output as u64)];
        range_witnesses.push(SwapWitness {
            state_input: input,
            state_output: output,
            pool_entry: programs.range.pool.witness(&coordinates)?,
            receipt_entry: programs.range.swap.witness(&coordinates)?,
            range_entries: None,
            proof: &path.range_execution.proof,
        });
    }

    let split = quote.branches.len() > 1;
    for (slot, amount) in remaining.into_iter().enumerate() {
        // Carry a second usable funding Cell forward when a route returns a large residual.
        let extra = if split { amount / 2 } else { 0 };
        for part in [amount - extra, extra].into_iter().filter(|amount| *amount > 0) {
            wallet_outputs.push((outputs.len(), slot));
            outputs.push(token_cell(&programs.fixed.asset, node, &book.scripts[slot], wallet.key, part)?);
        }
    }
    inputs.extend(book.points.iter().flatten().filter(|point| !payments.values().any(|(payment, _)| payment == *point)).cloned());
    let capacity_funding = wallet.funding.last().context("no route capacity funding")?.clone();
    inputs.push(capacity_funding.clone());
    ensure!(inputs.iter().collect::<BTreeSet<_>>().len() == inputs.len(), "mixed route repeats a live input");
    for point in &inputs {
        node.refresh(point)?;
    }
    let change = outputs.len();
    let mut witnesses = swap_witnesses(range_witnesses, inputs.len(), change + 1)
        .map_err(|error| anyhow::anyhow!("mixed route witness layout {error:?}"))?;
    for (index, witness) in entries {
        ensure!(witnesses[index].as_slice() == packed::WitnessArgs::default().as_slice(), "mixed route reuses entry witness {index}");
        witnesses[index] = witness;
    }
    let expected_outputs = outputs.clone();
    outputs.push(cell(owner, None, vec![]));
    let transaction = node.build(&inputs, outputs, change, witnesses)?;
    Ok(Candidate { transaction, expected_outputs, closing, wallet_outputs, capacity_funding, paths: settlements })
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
