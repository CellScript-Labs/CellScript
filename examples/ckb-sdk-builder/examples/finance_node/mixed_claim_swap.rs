//! Mixed Claim-backed and wallet-funded exact-output settlement.

use super::*;
use crate::claim_swap_plan::{quote_mixed_swaps, WalletSwapLeg, WalletSwapQuote};
use crate::recipe_builder::RecipeBuilder;
use cellscript::protocol_bundle::recipe::{RecipeAction, RecipeRole};

const WALLET_OUTPUT: u128 = 276;
const CLAIM_OUTPUT: u128 = 301;
const CLAIM_OUTPUTS: usize = 7;
const WALLET_OUTPUTS: usize = 6;
const WALLET_SWAP: &str = "wallet-swap";

struct WalletLeg {
    pool: Pool,
    owner: u8,
    funding: packed::OutPoint,
    assets: [packed::OutPoint; 2],
}

impl WalletLeg {
    fn snapshot(&self, node: &mut Backend, programs: &Programs) -> Result<WalletSwapLeg> {
        verify_pool_snapshot(node, programs, &self.pool)?;
        let [state, reserve_a, reserve_b] = self.pool.points.as_slice() else {
            anyhow::bail!("wallet leg requires a state Cell and two reserves");
        };
        let (funding, data) = node.refresh(&self.funding)?;
        let owner = node.owner(self.owner);
        ensure!(funding.lock() == owner && funding.type_().is_none() && data.is_empty(), "wallet funding differs from its live lock");
        let mut balances = [0; 2];
        for (index, point) in self.assets.iter().enumerate() {
            let (output, _) = node.refresh(point)?;
            ensure!(
                output.lock() == owner && output.type_().to_opt().as_ref() == Some(&self.pool.assets[index]),
                "wallet input has the wrong owner or asset"
            );
            balances[index] = value(node, point)?;
        }
        Ok(WalletSwapLeg {
            inputs: [state, reserve_a, reserve_b, &self.funding, &self.assets[0], &self.assets[1]].map(Clone::clone),
            pool: hash(&self.pool.identity),
            balances,
            before: self.pool.state,
            direction: quote::Direction::BForA,
            output: WALLET_OUTPUT,
            maximum_input: MAXIMUM_INPUT,
        })
    }

    fn witness(
        &self,
        node: &Backend,
        programs: &Programs,
        [input_base, output_base]: [u64; 2],
        maximum: u128,
    ) -> Result<packed::WitnessArgs> {
        let mut args = protocol::witness_args(node, 11, input_base, WALLET_OUTPUT, maximum, 0, 0, 0, self.owner);
        args[2] = cellscript::EntryWitnessArg::U64(output_base);
        programs.pool.pool.witness(&args)
    }

    fn add_to_recipe<'a>(
        &'a self,
        recipe: &mut RecipeBuilder<'a>,
        node: &Backend,
        programs: &'a Programs,
        snapshot: &WalletSwapLeg,
        quote: &WalletSwapQuote,
    ) -> Result<()> {
        recipe.action(
            WALLET_SWAP,
            RecipeAction {
                inputs: ["pool", "reserve_a", "reserve_b", "funding", "asset_a", "asset_b"].map(str::to_owned).into(),
                outputs: ["pool", "reserve_a", "reserve_b", "asset_a", "asset_b", "change"].map(str::to_owned).into(),
                entry: Some(recipe::pool_entry(programs, &self.pool.controller)?),
                ..Default::default()
            },
            snapshot.inputs.iter().cloned(),
            wallet_outputs(node, programs, self, quote)?,
        )?;
        let maximum = snapshot.maximum_input;
        recipe.witnesses([RecipeRole::new(WALLET_SWAP, "pool")], move |node, layout| {
            let input = layout.input_index(WALLET_SWAP, "pool")? as u64;
            let output = layout.output_index(WALLET_SWAP, "pool")? as u64;
            Ok([self.witness(node, programs, [input, output], maximum)?])
        });
        Ok(())
    }
}

fn wallet_outputs(node: &Backend, programs: &Programs, leg: &WalletLeg, quote: &WalletSwapQuote) -> Result<[Cell; WALLET_OUTPUTS]> {
    let [state, reserve_a, reserve_b] = pool_successor(node, programs, &leg.pool, quote.swap.next, leg.pool.revision + 1)?;
    let asset = |index: usize| {
        let (_, data) = token_cell(&programs.pool.asset, node, &leg.pool.assets[index], leg.owner, quote.balances[index])?;
        let (input, _) = node.live.get(&leg.assets[index]).context("missing wallet asset predecessor")?;
        Ok::<Cell, anyhow::Error>((input.clone(), data))
    };
    let change = node.live.get(&leg.funding).context("missing wallet funding predecessor")?.clone();
    Ok([state, reserve_a, reserve_b, asset(0)?, asset(1)?, change])
}

fn append_wallet(
    transaction: &mut SwapTransaction,
    node: &Backend,
    programs: &Programs,
    leg: &WalletLeg,
    snapshot: &WalletSwapLeg,
    quote: &WalletSwapQuote,
) -> Result<()> {
    let bases = [transaction.inputs.len() as u64, transaction.outputs.len() as u64];
    transaction.inputs.extend(snapshot.inputs.iter().cloned());
    transaction.outputs.extend(wallet_outputs(node, programs, leg, quote)?);
    transaction.witnesses.push(leg.witness(node, programs, bases, snapshot.maximum_input)?);
    transaction.witnesses.extend(std::iter::repeat_with(packed::WitnessArgs::default).take(5));
    Ok(())
}

fn fund_wallets(
    node: &mut Backend,
    programs: &Programs,
    provider: &mut Wallet,
    bob: &Wallet,
    assets: &[packed::Script; 2],
) -> Result<[[packed::OutPoint; 2]; 2]> {
    let mut outputs = vec![];
    let points = [provider.a.clone(), provider.b.clone()];
    for (index, amount) in [25, 600].into_iter().enumerate() {
        let remainder = value(node, &points[index])?.checked_sub(2 * amount).context("insufficient wallet funding")?;
        outputs.extend([
            token_cell(&programs.pool.asset, node, &assets[index], bob.key, amount)?,
            token_cell(&programs.pool.asset, node, &assets[index], bob.key, amount)?,
            token_cell(&programs.pool.asset, node, &assets[index], provider.key, remainder)?,
        ]);
    }
    outputs.push(cell(node.owner(provider.key), None, vec![]));
    let [a, b] = points;
    let tx = node.build(&[a, b, provider.funding()?], outputs, 6, vec![])?;
    let points = node.commit(&node.sign(&tx)?, "mixed-swap-fund-bob-wallets")?;
    provider.a = points[2].clone();
    provider.b = points[5].clone();
    Ok([[points[0].clone(), points[3].clone()], [points[1].clone(), points[4].clone()]])
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct WalletSettlement {
    balances: [u128; 2],
    capacities: [u64; 3],
    reserves: [u128; 2],
    lp_supply: u128,
}

fn confirmed_wallet(
    node: &mut Backend,
    programs: &Programs,
    leg: &mut WalletLeg,
    quote: &WalletSwapQuote,
    points: &[packed::OutPoint],
    predecessors: &[packed::CellOutput; 3],
) -> Result<WalletSettlement> {
    let [state, reserve_a, reserve_b, a, b, change] = points else { anyhow::bail!("unexpected wallet output roles") };
    let mut capacities = [0; 3];
    let owner = node.owner(leg.owner);
    for (index, (point, input)) in [a, b, change].into_iter().zip(predecessors).enumerate() {
        let (output, data) = node.refresh(point)?;
        ensure!(&output == input && output.lock() == owner, "wallet output differs from the funded owner, Type or capacity");
        if index < 2 {
            ensure!(value(node, point)? == quote.balances[index], "confirmed wallet asset balance differs from the quote");
        } else {
            ensure!(data.is_empty(), "wallet capacity change has data");
        }
        capacities[index] = output.capacity().unpack();
    }
    leg.pool.points = [state, reserve_a, reserve_b].map(Clone::clone).to_vec();
    leg.pool.state = quote.swap.next;
    leg.pool.revision += 1;
    verify_pool_snapshot(node, programs, &leg.pool)?;
    Ok(WalletSettlement {
        balances: quote.balances,
        capacities,
        reserves: [quote.swap.next.reserve_a, quote.swap.next.reserve_b],
        lp_supply: quote.swap.next.total_lp,
    })
}

fn reject_altered_limits_and_outputs(
    node: &mut Backend,
    programs: &Programs,
    tx: &TransactionView,
    wallet: &WalletLeg,
    quote: &WalletSwapQuote,
) -> Result<()> {
    let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
    witnesses[6] = wallet.witness(node, programs, [6, CLAIM_OUTPUTS as u64], quote.swap.amount_in - 1)?.as_bytes().pack();
    let cap = tx.as_advanced_builder().set_witnesses(witnesses).build();
    node.reject(&cap, &programs.pool.pool, "mixed-claim-swap-rejects-wallet-cap", CellScriptRuntimeError::AssertionFailed as i64)?;

    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    outputs[CLAIM_OUTPUTS + 3] = outputs[CLAIM_OUTPUTS + 3].clone().as_builder().lock(node.owner(node.key_labels[0])).build();
    let diverted = tx.as_advanced_builder().set_outputs(outputs).build();
    let role_mismatch = CellScriptRuntimeError::ScriptRoleMismatch as i64;
    node.reject(&diverted, &programs.pool.pool, "mixed-claim-swap-rejects-redirected-wallet-output", role_mismatch)?;

    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    outputs[3] = outputs[3].clone().as_builder().lock(node.owner(wallet.owner)).build();
    let diverted_refund = tx.as_advanced_builder().set_outputs(outputs).build();
    node.reject(&diverted_refund, &programs.claims, "mixed-claim-swap-rejects-redirected-claim", role_mismatch)?;
    for input in tx.inputs() {
        node.refresh(&input.previous_output())?;
    }
    Ok(())
}

fn execute(
    node: &mut Backend,
    programs: &Programs,
    payer: &mut Wallet,
    claim: &mut Leg,
    wallet: &mut WalletLeg,
    atomic: bool,
) -> Result<(Settlement, WalletSettlement)> {
    let claim_snapshot = claim.snapshot(node, programs, MAXIMUM_INPUT)?;
    let wallet_snapshot = wallet.snapshot(node, programs)?;
    let predecessors = [node.refresh(&wallet.assets[0])?.0, node.refresh(&wallet.assets[1])?.0, node.refresh(&wallet.funding)?.0];
    let (claim_quote, wallet_quote) = quote_mixed_swaps(&claim_snapshot, &wallet_snapshot)?;
    let capacity = u64::from(node.refresh(&claim.ticket)?.0.capacity());
    let installed = programs.all();
    let mut claim_tx = SwapTransaction::default();
    claim_tx.append_claim(node, programs, claim, &claim_snapshot, &claim_quote)?;
    let mut claim_recipe = RecipeBuilder::default();
    let claim_action = recipe::add_claim(&mut claim_recipe, node, programs, 0, claim, &claim_snapshot, &claim_quote)?;
    let fee = payer.funding()?;
    let (claim_points, wallet_points) = if atomic {
        append_wallet(&mut claim_tx, node, programs, wallet, &wallet_snapshot, &wallet_quote)?;
        wallet.add_to_recipe(&mut claim_recipe, node, programs, &wallet_snapshot, &wallet_quote)?;
        let planned = claim_recipe.finish(node, payer.key, fee.clone(), vec![claim_action, WALLET_SWAP.into()])?;
        let reference = claim_tx.finish(node, payer.key, fee)?;
        let prepared = planned.prepare(node, &installed, &reference)?;
        reject_altered_limits_and_outputs(node, programs, &planned.transaction, wallet, &wallet_quote)?;
        let points = planned.submit(node, &installed, prepared, &reference, "mixed-claim-swap-atomic", &BUDGET)?;
        (points[..CLAIM_OUTPUTS].to_vec(), points[CLAIM_OUTPUTS..CLAIM_OUTPUTS + WALLET_OUTPUTS].to_vec())
    } else {
        let mut wallet_tx = SwapTransaction::default();
        append_wallet(&mut wallet_tx, node, programs, wallet, &wallet_snapshot, &wallet_quote)?;
        let mut wallet_recipe = RecipeBuilder::default();
        wallet.add_to_recipe(&mut wallet_recipe, node, programs, &wallet_snapshot, &wallet_quote)?;
        let planned_claim = claim_recipe.finish(node, payer.key, fee.clone(), vec![claim_action])?;
        let reference_claim = claim_tx.finish(node, payer.key, fee)?;
        let prepared = planned_claim.prepare(node, &installed, &reference_claim)?;
        let claim_points =
            planned_claim.submit(node, &installed, prepared, &reference_claim, "mixed-claim-swap-sequential-claim", &BUDGET)?;
        let fee = payer.funding()?;
        let planned_wallet = wallet_recipe.finish(node, payer.key, fee.clone(), vec![WALLET_SWAP.into()])?;
        let reference_wallet = wallet_tx.finish(node, payer.key, fee)?;
        let prepared = planned_wallet.prepare(node, &installed, &reference_wallet)?;
        let wallet_points =
            planned_wallet.submit(node, &installed, prepared, &reference_wallet, "mixed-claim-swap-sequential-wallet", &BUDGET)?;
        (claim_points[..CLAIM_OUTPUTS].to_vec(), wallet_points[..WALLET_OUTPUTS].to_vec())
    };
    Ok((
        confirmed(node, claim, &claim_quote, &claim_points, capacity)?,
        confirmed_wallet(node, programs, wallet, &wallet_quote, &wallet_points, &predecessors)?,
    ))
}

pub(crate) fn run(node: &mut Backend, programs: &Programs) -> Result<()> {
    let keys = [node.key_labels[0], node.key_labels[1]];
    let [mut alice, mut bob] = deploy_and_fund(node, &programs.all(), [(keys[0], 28), (keys[1], 8)])?;
    let assets = protocol::issue_assets(&programs.pool, node, &mut alice, &mut bob)?;
    let [serial_claim, serial_wallet] = open_pools(node, programs, &mut alice, &assets, 1)?;
    let [atomic_claim, atomic_wallet] = open_pools(node, programs, &mut alice, &assets, 3)?;
    let [serial_assets, atomic_assets] = fund_wallets(node, programs, &mut alice, &bob, &assets)?;
    let stock = alice.a.clone();
    let [serial_funds, atomic_funds] = claim_funding(node, programs, &mut alice, &assets[0], &stock, keys[0])?;
    let mut serial_claim = open_leg(node, programs, &mut alice, serial_funds, serial_claim, quote::Direction::AForB, CLAIM_OUTPUT)?;
    let mut atomic_claim = open_leg(node, programs, &mut alice, atomic_funds, atomic_claim, quote::Direction::AForB, CLAIM_OUTPUT)?;
    let mut serial_wallet = WalletLeg { pool: serial_wallet, owner: bob.key, funding: bob.funding()?, assets: serial_assets };
    let mut atomic_wallet = WalletLeg { pool: atomic_wallet, owner: bob.key, funding: bob.funding()?, assets: atomic_assets };
    let sequential = execute(node, programs, &mut alice, &mut serial_claim, &mut serial_wallet, false)?;
    let atomic = execute(node, programs, &mut alice, &mut atomic_claim, &mut atomic_wallet, true)?;
    ensure!(sequential == atomic, "atomic and sequential mixed settlements differ");
    node.records.push(json!({"case":"mixed-claim-swap-reconciled","status":"matched","sequential":sequential,"atomic":atomic}));
    Ok(())
}
