//! Two independently backed claims fund two authenticated range swaps.

use super::*;
use crate::{
    backed_claims::{observe_vault, ClaimPrograms, Position},
    concentrated_settlement::{
        claim_funded_receipt_fields, prepare_claim_funded_batch, receipt_script, swap_witnesses, ClaimFundedOrder, SwapWitness, STEPS,
    },
};

const OPENING_CLAIM: u128 = 600;
const LEG_OUTPUTS: usize = 8;
const LEG_INPUTS: usize = 6;
const BUDGET: CommitBudget = CommitBudget { cycles: 12_000_000, transaction_bytes: 12_288, witness_bytes: 8192 };

struct Leg {
    pool: Pool,
    custody: [packed::OutPoint; 3],
    vault: Position,
    ticket: packed::OutPoint,
    owner: u8,
    spot_cap: Request,
}

fn quote_leg(node: &mut Backend, programs: &Programs, leg: &Leg) -> Result<ClaimFundedOrder> {
    let observed = observe_ticks(node, programs, &leg.pool, current_tip(node)?, TickRead::Cold)?;
    let [state, reserve_a, reserve_b] = &leg.custody;
    ensure!(observed.state == *state, "claim order has a stale pool predecessor");
    let (claim, _) = node.refresh(&leg.ticket)?;
    ensure!(
        claim.lock() == node.owner(leg.owner) && claim.type_().to_opt().as_ref() == Some(&leg.vault.layout.claim_type),
        "claim holder or Type did not match"
    );
    let backing = observe_vault(node, &leg.vault)?;
    Ok(ClaimFundedOrder {
        inputs: [&leg.vault.points[0], &leg.vault.points[1], &leg.ticket, state, reserve_a, reserve_b].map(Clone::clone),
        pool: script_hash(&leg.pool.identity),
        assets: leg.pool.key.assets.each_ref().map(script_hash),
        collateral: script_hash(&leg.vault.asset),
        claim_balance: value(node, &leg.ticket)?,
        vault_supply: backing.balances.claim_backing,
        before: observed.balances,
        index: observed.index,
        request: leg.spot_cap,
    })
}

fn open_leg(
    node: &mut Backend,
    programs: &Programs,
    claim: &ClaimPrograms<'_>,
    holder: &mut Wallet,
    issuer: &mut Wallet,
    sold: usize,
) -> Result<Leg> {
    let pool = genesis(node, programs, holder, issuer, 0, if sold == 0 { 30 } else { 90 }, 60)?;
    let initial = [
        pool.state.clone(),
        packed::OutPoint::new(pool.state.tx_hash(), 1),
        packed::OutPoint::new(pool.state.tx_hash(), 2),
        pool.assets[0].clone(),
        pool.assets[1].clone(),
    ];
    let layout = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing pool state layout")?;
    let position = open_position(node, programs, &pool, holder, &initial, &layout, "range-claim-open-position")?;
    let [lower, upper] = position.position.boundaries;
    let adjacent_lower = if sold == 0 { lower - pool.key.spacing } else { upper };
    let funding = holder.funding()?;
    let inputs =
        [&position.cells[0], &position.cells[1], &position.cells[2], &position.funding_cells[0], &position.funding_cells[1], &funding]
            .map(Clone::clone);
    let expanded = swap_transcript::fund_adjacent_range(
        node,
        programs,
        &pool,
        holder,
        inputs,
        adjacent_lower,
        "range-claim-fund-adjacent-range",
    )?;
    let custody = [&expanded[0], &expanded[1], &expanded[2]].map(Clone::clone);
    let asset = pool.key.assets[sold].clone();
    let origin = expanded[4 + sold].clone();
    let (layouts, tx) = claim.open_candidate(node, &asset, holder, origin)?;
    let points = bundle::submit_checked_with_budget(node, &programs.all(), &tx, "range-claim-open-vault", &BUDGET)?;
    let mut vault = Position { asset, layout: layouts, points: [points[0].clone(), points[1].clone()], supply: 0, revision: 0 };
    let (supply, tx) = claim.deposit_candidate(node, &vault, holder, points[2].clone(), OPENING_CLAIM)?;
    let points = bundle::submit_checked_with_budget(node, &programs.all(), &tx, "range-claim-fund-vault", &BUDGET)?;
    vault.continue_at(&points, supply);
    let tick = position.balances.tick;
    let price_limit = range::price_at_tick(if sold == 0 { tick - 90 } else { tick + 90 }).context("claim trade limit price")?;
    let spot_cap = Request {
        direction: if sold == 0 { Direction::AToB } else { Direction::BToA },
        amount: Amount::ExactInput { gross: 100, minimum_output: 1 },
        price_limit,
        fee_bps: pool.key.fee,
        step_limit: STEPS,
    };
    Ok(Leg { pool, custody, vault, ticket: points[2].clone(), owner: holder.key, spot_cap })
}

pub(crate) fn run(node: &mut Backend, programs: &Programs) -> Result<Value> {
    let script = programs.claims.as_ref().context("missing claim deployment")?;
    let claim = ClaimPrograms { asset: &programs.asset, reserve: &programs.reserve, lock: &programs.state_lock, claims: script };
    let [first, first_issuer, second, second_issuer]: [u8; 4] =
        node.key_labels.as_slice().try_into().context("expected four disposable wallet keys")?;
    let pool_programs = programs
        .all()
        .into_iter()
        .filter(|program| !matches!(program.name.as_str(), "claims" | "concentrated-swap"))
        .collect::<Vec<_>>();
    let [mut first, mut first_issuer, mut second, mut second_issuer] =
        deploy_and_fund(node, &pool_programs, [(first, 12), (first_issuer, 4), (second, 12), (second_issuer, 4)])?;
    deploy_code(node, &[script, &programs.swap], "range-claim-deploy-settlement-code")?;
    let mut legs = [
        open_leg(node, programs, &claim, &mut first, &mut first_issuer, 0)?,
        open_leg(node, programs, &claim, &mut second, &mut second_issuer, 1)?,
    ];
    let snapshots = [quote_leg(node, programs, &legs[0])?, quote_leg(node, programs, &legs[1])?];
    let mut inputs: Vec<_> = snapshots.iter().flat_map(|order| &order.inputs).cloned().collect();
    let plans = prepare_claim_funded_batch(snapshots).context("claim-funded batch exceeds authenticated funding")?;
    ensure!(plans.iter().all(|plan| !plan.swap.crossings.is_empty()), "each claim-funded order must cross an authenticated tick");
    let mut outputs = Vec::new();
    let mut claim_slots = Vec::new();
    let mut swap_entries = Vec::new();
    for (index, (leg, plan)) in legs.iter().zip(&plans).enumerate() {
        let ib = (index * LEG_INPUTS) as u64;
        let ob = (index * LEG_OUTPUTS) as u64;
        let pool = script_hash(&leg.pool.identity);
        let owner = node.owner(leg.owner);
        let bought = usize::from(leg.spot_cap.direction == Direction::AToB);
        outputs.extend(claim.vault_cells(&leg.vault.layout, &leg.vault.asset, plan.remaining_backing, leg.vault.revision + 1)?);
        outputs.push(token_cell(&programs.asset, node, &leg.pool.key.assets[bought], leg.owner, u128::from(plan.swap.output))?);
        let residual = if plan.remaining_claim == 0 {
            cell(owner.clone(), None, vec![])
        } else {
            claim.ticket(node, &leg.vault.layout, leg.owner, plan.remaining_claim)?
        };
        outputs.push(residual);
        outputs.extend(pool_cells(programs, &leg.pool, plan.swap.successor)?);
        let receipt = receipt_script(pool, &leg.custody[0], programs.swap.script(&[]).code_hash());
        outputs.push(cell(
            owner.clone(),
            Some(receipt),
            programs.swap.data("SwapReceipt", &claim_funded_receipt_fields(pool, script_hash(&owner), leg.spot_cap))?,
        ));
        claim_slots.extend([(ib as usize, ib, ob), (ib as usize + 2, ib, ob)]);
        let coords = [Arg::U64(ib + 3), Arg::U64(ob + 4)];
        swap_entries.push(SwapWitness {
            state_input: (ib + 3) as usize,
            state_output: (ob + 4) as usize,
            pool_entry: programs.pool.witness(&coords)?,
            receipt_entry: programs.swap.witness(&coords)?,
            range_entries: None,
            proof: &plan.swap.proof,
        });
    }
    inputs.push(first_issuer.funding()?);
    let expected = outputs.clone();
    outputs.push(cell(node.owner(first_issuer.key), None, vec![]));
    let mut witnesses = swap_witnesses(swap_entries, inputs.len(), outputs.len())
        .map_err(|error| anyhow::anyhow!("claim-funded witnesses: {error:?}"))?;
    let claim_witnesses = claim.witness(&claim_slots)?;
    for (index, ..) in claim_slots {
        witnesses[index] = claim_witnesses[index].clone();
    }
    let tx = node.build(&inputs, outputs, expected.len(), witnesses)?;
    let mut diverted = tx.outputs().into_iter().collect::<Vec<_>>();
    diverted[LEG_OUTPUTS + 2] = diverted[LEG_OUTPUTS + 2].clone().as_builder().lock(node.owner(first.key)).build();
    node.reject(&tx.as_advanced_builder().set_outputs(diverted).build(), script, "range-claim-batch-rejects-redirected-payout", 47)?;
    for input in &inputs {
        node.refresh(input)?;
    }
    let (signed, admission) = submit_with_budget(node, programs, &tx, BUDGET)?;
    let points = node.complete_submitted(&signed, "range-claim-batch-two-funded-orders", admission)?;
    for (point, expected) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == expected, "live claim or pool output differs from signed settlement");
    }
    let mut settled = vec![];
    for (index, (leg, plan)) in legs.iter_mut().zip(&plans).enumerate() {
        let base = index * LEG_OUTPUTS;
        leg.vault.continue_at(&points[base..base + 2], plan.remaining_backing);
        let backing = observe_vault(node, &leg.vault)?;
        let replay = observe_ticks(node, programs, &leg.pool, current_tip(node)?, TickRead::Cold)?;
        ensure!(
            replay.state == points[base + 4]
                && replay.balances == plan.swap.successor
                && replay.index.initialized().eq(plan.swap.index.initialized()),
            "confirmed claim swap diverges from authenticated history"
        );
        settled.push(json!({"gross":plan.swap.input, "payout":plan.swap.output, "residual_claim":plan.remaining_claim,
            "backing":backing.balances.claim_backing, "crossings":plan.swap.crossings,"tick_root":prefixed(&replay.balances.root)}));
    }
    Ok(json!({"claim_funded_orders":settled}))
}
