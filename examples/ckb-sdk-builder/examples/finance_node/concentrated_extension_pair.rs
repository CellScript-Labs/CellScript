//! Compare signed two-wallet extension settlement with the ordered quote.

use super::*;
use crate::concentrated_extension_pair::{self as pair, Order, Terms};

const PAIR_BUDGET: CommitBudget = CommitBudget { cycles: 12_000_000, transaction_bytes: 12_288, witness_bytes: 8192 };

pub(super) struct Participants<'a> {
    pub(super) first: &'a mut Trader,
    pub(super) second: &'a mut Wallet,
    pub(super) governor: &'a mut Wallet,
    pub(super) beneficiary: &'a mut Wallet,
    pub(super) authority: Wallet,
    pub(super) authority_holdings: [packed::OutPoint; 2],
}

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    policy: &mut Policy,
    participants: Participants<'_>,
    prefund: Value,
) -> Result<Value> {
    let Participants { first, second, governor, beneficiary, mut authority, mut authority_holdings } = participants;
    let mut second_assets = extension::seed_wallet(
        node,
        programs,
        pool,
        &mut first.wallet,
        &mut first.assets,
        (second.key, "range-extension-seed-second-trader"),
        &BUDGET,
    )?;
    let request = |direction, amount, tick| Request {
        direction,
        amount,
        price_limit: range::price_at_tick(tick).expect("fixture tick"),
        fee_bps: 0,
        step_limit: STEPS,
    };
    let input = Amount::ExactInput { gross: 100, minimum_output: 1 };
    let arguments = |adjustment| SwapTerms { adjustment, ..SwapTerms::default() };
    let first_orders = [
        (request(Direction::BToA, input, 4186), arguments(ExtensionAdjustment::Charge(5))),
        (
            request(Direction::AToB, Amount::ExactOutput { output: 24, maximum_input: 75 }, 4070),
            arguments(ExtensionAdjustment::Rebate(7)),
        ),
    ];
    let first_pair = settle(node, programs, pool, policy, first, (second.key, &mut second_assets), first_orders)?;
    let policy_program = programs.fee_policy.as_ref().context("missing pair treasury policy")?;
    policy.update(node, programs, policy_program, [governor, &mut first.wallet], [300, 900])?;
    let second_orders = [
        (request(Direction::BToA, input, 4176), arguments(ExtensionAdjustment::Charge(5))),
        (
            request(Direction::BToA, Amount::ExactOutput { output: 5, maximum_input: 75 }, 4200),
            arguments(ExtensionAdjustment::Rebate(8)),
        ),
    ];
    let second_pair = settle(node, programs, pool, policy, first, (second.key, &mut second_assets), second_orders)?;
    let vault = first.extension.as_mut().context("missing pair extension vault")?;
    let withdrawal = vault.manage(node, programs, &mut authority, &mut authority_holdings, [0; 2], &BUDGET)?;
    let payee = Payee { beneficiary, governor, claims: None };
    let collection = collect(node, programs, pool, policy, &mut first.state, payee, Collection::Final)?;
    vault.confirm(node, programs)?;
    Ok(json!({"extension_pairs":[first_pair,second_pair],"extension_management":[prefund,withdrawal],
        "protocol_collections":[collection]}))
}

fn settle(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    policy: &Policy,
    first: &mut Trader,
    (second_key, second_assets): (u8, &mut [packed::OutPoint; 2]),
    requests: [(Request, SwapTerms); 2],
) -> Result<Value> {
    let observed = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(observed.state == first.state, "extension pair has a stale predecessor");
    let pool_hash = script_hash(&pool.identity);
    let vault = first.extension.as_mut().context("missing pair extension vault")?;
    let opening = |[a, b]: &[packed::OutPoint; 2]| -> Result<[u128; 2]> { Ok([value(node, a)?, value(node, b)?]) };
    let opening = [opening(&first.assets)?, opening(second_assets)?];
    let order = |(mut request, terms): (Request, SwapTerms), opening| {
        request.fee_bps = policy.rates[usize::from(matches!(request.amount, Amount::ExactOutput { .. }))];
        Order { request, opening, maximum_debit: terms.maximum_wallet_debit, adjustment: terms.adjustment }
    };
    let orders = [order(requests[0], opening[0]), order(requests[1], opening[1])];
    let terms = Terms {
        revision: policy.revision,
        share_bps: policy.treasury.context("missing pair treasury terms")?.share_bps,
        opening_vault: vault.balances,
        charge_cap: u128::from(extension::MAXIMUM_CHARGE),
        rebate_cap: u128::from(extension::MAXIMUM_REBATE),
    };
    let plan = pair::prepare(pool_hash, observed.balances, observed.index, orders, terms).context("unquotable extension pair")?;
    let owner = node.owner(first.wallet.key);
    let mut outputs = pool_cells(programs, pool, plan.successor)?;
    let receipt = receipt_script(pool_hash, &first.state, programs.swap.script(&[]).code_hash());
    outputs.push(cell(
        owner.clone(),
        Some(receipt),
        programs.swap.data("SwapReceipt", &pair::fields(pool_hash, script_hash(&owner), orders[0].request))?,
    ));
    for (wallet, balances) in [first.wallet.key, second_key].into_iter().zip(plan.wallets) {
        for (asset, amount) in pool.key.assets.iter().zip(balances) {
            outputs.push(if amount == 0 {
                cell(node.owner(wallet), None, vec![])
            } else {
                token_cell(&programs.asset, node, asset, wallet, amount)?
            });
        }
    }
    outputs.extend(vault.successor(node, programs, plan.vault)?);
    let expected = outputs.clone();
    outputs.push(cell(owner, None, vec![]));
    let mut inputs = vec![first.state.clone(), reserve_sibling(&first.state, 1)?, reserve_sibling(&first.state, 2)?];
    inputs.extend_from_slice(&first.assets);
    inputs.extend_from_slice(second_assets);
    inputs.extend_from_slice(&vault.points);
    inputs.push(first.wallet.funding()?);
    let build = |node: &Backend, proof: &[u8]| -> Result<_> {
        let coords = [Arg::U64(0), Arg::U64(0)];
        let witness = SwapWitness {
            state_input: 0,
            state_output: 0,
            pool_entry: programs.pool.witness(&coords)?,
            receipt_entry: programs.swap.witness(&coords)?,
            range_entries: None,
            proof,
        };
        let mut witnesses = swap_witnesses([witness], inputs.len(), outputs.len())
            .map_err(|error| anyhow::anyhow!("extension pair witnesses: {error:?}"))?;
        witnesses[7] = extension::witness(programs, 7, 8)?;
        Ok(node
            .build(&inputs, outputs.clone(), expected.len(), witnesses)?
            .as_advanced_builder()
            .cell_dep(policy.dependency())
            .build())
    };
    let tx = build(node, &plan.proof)?;
    if policy.revision == 0 {
        let mut low = plan.proof.clone();
        let cap = u64::try_from(plan.adjustments[1].upfront_debit)?.checked_sub(1).context("missing second debit")?;
        low[208..216].copy_from_slice(&cap.to_le_bytes());
        let verifier = extension::vault_program(programs)?;
        node.reject_one_of(&build(node, &low)?, &[&programs.swap, verifier], "range-extension-pair-rejects-second-cap", 5)?;

        let mut wrong_rate = plan.proof.clone();
        wrong_rate[136..144].copy_from_slice(&orders[0].request.fee_bps.to_le_bytes());
        node.reject(&build(node, &wrong_rate)?, &programs.swap, "range-extension-pair-rejects-second-rate", 5)?;

        let mut moved = tx.outputs().into_iter().collect::<Vec<_>>();
        moved[4] = moved[4].clone().as_builder().lock(node.owner(second_key)).build();
        node.reject(
            &tx.as_advanced_builder().set_outputs(moved).build(),
            &programs.swap,
            "range-extension-pair-rejects-diverted-payout",
            47,
        )?;
    }
    if policy.revision == 1 {
        // Put the rebate before the charge while preserving the final
        // vault balance and settling both wallets under the new terms.
        let mut early = plan.proof.clone();
        let mut change = tx.outputs_data().into_iter().collect::<Vec<_>>();
        for (order, replacement) in [ExtensionAdjustment::Rebate(8), ExtensionAdjustment::Charge(5)].into_iter().enumerate() {
            let quote = crate::swap_fees::constant_product_extension_settlement(
                u128::from(plan.amounts[order][0]),
                orders[order].maximum_debit,
                replacement,
            )
            .map_err(|error| anyhow::anyhow!("reordered extension terms: {error:?}"))?;
            let offset = 160 + order * 32;
            early[offset..offset + 24].copy_from_slice(&quote.witness[8..]);
            let amount =
                opening[order][1].checked_sub(quote.upfront_debit).context("missing reordered upfront amount")? + quote.rebate;
            change[5 + 2 * order] = Bytes::from(amount.to_le_bytes().to_vec()).pack();
        }
        let reordered = build(node, &early)?.as_advanced_builder().set_outputs_data(change).build();
        node.reject(&reordered, extension::vault_program(programs)?, "range-extension-pair-rejects-early-rebate", 5)?;
    }
    let (signed, admission) = submit_with_budget(node, programs, &tx, PAIR_BUDGET)?;
    let label = if policy.revision == 0 { "range-extension-pair-opposite" } else { "range-extension-pair-ordered-backing" };
    let points = node.complete_submitted(&signed, label, admission)?;
    for (point, output) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == output, "extension pair committed different wallet or reserve outputs");
    }
    first.state = points[0].clone();
    first.assets.clone_from_slice(&points[4..6]);
    second_assets.clone_from_slice(&points[6..8]);
    vault.advance(node, programs, &points[8..11], plan.vault)?;
    let replay = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(
        replay.state == first.state && replay.balances == plan.successor && replay.index.initialized().eq(plan.index.initialized()),
        "extension pair differs from confirmed tick replay"
    );
    Ok(json!({"revision":policy.revision,"rates":orders.map(|order|order.request.fee_bps),"amounts":plan.amounts,
        "upfront":plan.adjustments.map(|order|order.upfront_debit),"rebates":plan.adjustments.map(|order|order.rebate),
        "opening_wallets":opening,"closing_wallets":plan.wallets,"opening_vault":terms.opening_vault,
        "closing_vault":plan.vault,"protocol":plan.protocol,"lp_fee":plan.lp,"tick_root":prefixed(&replay.balances.root)}))
}
