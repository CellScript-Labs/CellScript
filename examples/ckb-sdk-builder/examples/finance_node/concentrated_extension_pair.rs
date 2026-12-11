//! Compare signed two-wallet extension settlement with the ordered quote.

use super::*;
use crate::{
    concentrated_extension_pair::{self as pair, ClaimOrder},
    concentrated_extension_quotes::ExtensionQuote,
    concentrated_pair_quotes::{Funding, Market, PairOrder, PairQuote},
};

const PAIR_BUDGET: CommitBudget = CommitBudget { cycles: 12_000_000, transaction_bytes: 12_288, witness_bytes: 8192 };

pub(super) struct Participants<'a> {
    pub(super) first: &'a mut Trader,
    pub(super) second: &'a mut Wallet,
    pub(super) governor: &'a mut Wallet,
    pub(super) beneficiary: &'a mut Wallet,
    pub(super) authority: Wallet,
    pub(super) authority_holdings: [packed::OutPoint; 2],
}

struct LiveMarket {
    policy: FeePolicyQuote,
    ticks: TickSnapshot,
    extension: ExtensionQuote,
    pool_inputs: [ProtocolBundleLiveCellObservation; 3],
}

fn live_cells<const N: usize>(node: &mut Backend, points: [packed::OutPoint; N]) -> Result<[ProtocolBundleLiveCellObservation; N]> {
    let observations = points
        .into_iter()
        .map(|out_point| {
            let (output, data) = node.refresh(&out_point)?;
            Ok(ProtocolBundleLiveCellObservation { out_point, output, data })
        })
        .collect::<Result<Vec<_>>>()?;
    observations.try_into().map_err(|_| anyhow::anyhow!("incorrect quoted cell count"))
}

impl LiveMarket {
    fn open(node: &mut Backend, programs: &Programs, pool: &Pool, state: &packed::OutPoint, vault: &extension::Vault) -> Result<Self> {
        let policy = quote_fee_policy(node, programs, pool)?;
        let ticks = observe_ticks(node, programs, pool, policy_tip(&policy), TickRead::Cold)?;
        ensure!(ticks.state == *state, "ordered extension pair has a stale pool predecessor");
        let extension = vault.observe_quote(node, programs, pool, policy.origin)?;
        let pool_inputs = live_cells(node, [state.clone(), reserve_sibling(state, 1)?, reserve_sibling(state, 2)?])?;
        Ok(Self { policy, ticks, extension, pool_inputs })
    }

    fn quote(&self, pool: &Pool, requests: [(Request, SwapTerms); 2], funding: Funding<'_>) -> Result<PairQuote> {
        Market {
            pool: &pool.identity,
            key: &pool.key,
            ticks: &self.ticks,
            policy: &self.policy,
            extension: &self.extension,
            pool_inputs: self.pool_inputs.clone(),
        }
        .quote(
            requests.map(|(request, terms)| PairOrder {
                request,
                maximum_debit: terms.maximum_wallet_debit,
                adjustment: terms.adjustment,
            }),
            funding,
        )
    }
}

fn evidence(quote: &PairQuote, opening_root: [u8; 32]) -> Value {
    json!({
        "reference":{"genesis":prefixed(&quote.origin.genesis),"block_hash":prefixed(&quote.origin.tip),
            "block_number":quote.origin.height,"confirmed":quote.origin.confirmed},
        "inputs":quote.inputs().map(|point| prefixed(point.as_slice())).collect::<Vec<_>>(),
        "tick_root":prefixed(&opening_root),
        "policy":prefixed(quote.policy.out_point().as_slice()),
        "policy_executable":prefixed(quote.policy_executable.as_slice()),
        "revision":quote.terms.revision,"share_bps":quote.terms.share_bps,
        "extension":{
            "executable":prefixed(quote.vault.executable.as_slice()),
            "child":quote.vault.child.as_ref().map(|point| prefixed(point.as_slice())),
            "revision":quote.vault.revision,
            "caps":[quote.terms.charge_cap,quote.terms.rebate_cap],
            "opening":quote.terms.opening_vault,
            "after_first":quote.execution.vault_after_first,
            "closing":quote.execution.vault,
        },
        "commands":quote.execution.adjustments.map(|adjustment| prefixed(&adjustment.witness[8..])),
    })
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
    let first_pair = settle(node, programs, pool, first, (second.key, &mut second_assets), first_orders)?;
    let policy_program = programs.fee_policy.as_ref().context("missing pair treasury policy")?;
    policy.update(node, programs, policy_program, [governor, &mut first.wallet], [300, 900])?;
    let second_orders = [
        (request(Direction::BToA, input, 4176), arguments(ExtensionAdjustment::Charge(5))),
        (
            request(Direction::BToA, Amount::ExactOutput { output: 5, maximum_input: 75 }, 4200),
            arguments(ExtensionAdjustment::Rebate(8)),
        ),
    ];
    let second_pair = settle(node, programs, pool, first, (second.key, &mut second_assets), second_orders)?;
    let vault = first.extension.as_mut().context("missing pair extension vault")?;
    let withdrawal = vault.manage(node, programs, &mut authority, &mut authority_holdings, [0; 2], &BUDGET)?;
    let payee = Payee { beneficiary, governor, claims: None };
    let collection = collect(node, programs, pool, policy, &mut first.state, payee, Collection::Final)?;
    vault.confirm(node, programs)?;
    Ok(json!({"extension_pairs":[first_pair,second_pair],"extension_management":[prefund,withdrawal],
        "protocol_collections":[collection]}))
}

pub(super) fn run_mixed(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    policy: &mut Policy,
    participants: Participants<'_>,
    prefund: Value,
) -> Result<Value> {
    let Participants { first, second, governor, beneficiary, mut authority, mut authority_holdings } = participants;
    let [mut a, mut b] = extension::seed_wallet(
        node,
        programs,
        pool,
        &mut first.wallet,
        &mut first.assets,
        (second.key, "range-extension-seed-claim-holder"),
        &BUDGET,
    )?;
    let mut claim_a = extension_claims::Funding::open(node, programs, &pool.key.assets[0], &mut a, second, (28, "a"), &BUDGET)?;
    let mut claim_b = extension_claims::Funding::open(node, programs, &pool.key.assets[1], &mut b, second, (40, "b"), &BUDGET)?;
    let order = |direction, amount, tick, adjustment| {
        (
            Request {
                direction,
                amount,
                price_limit: range::price_at_tick(tick).expect("fixture tick"),
                fee_bps: 0,
                step_limit: STEPS,
            },
            SwapTerms { adjustment, ..SwapTerms::default() },
        )
    };
    let input = Amount::ExactInput { gross: 100, minimum_output: 1 };
    let first_orders = [
        order(Direction::BToA, input, 4186, ExtensionAdjustment::Charge(5)),
        order(Direction::AToB, Amount::ExactOutput { output: 24, maximum_input: 75 }, 4070, ExtensionAdjustment::Rebate(7)),
    ];
    let first_pair = settle_mixed(node, programs, pool, first, (second.key, &mut claim_a), ClaimOrder::Second, (first_orders, None))?;
    let policy_program = programs.fee_policy.as_ref().context("missing mixed pair treasury policy")?;
    policy.update(node, programs, policy_program, [governor, &mut first.wallet], [300, 900])?;
    let second_orders = [
        order(Direction::BToA, input, 4176, ExtensionAdjustment::Charge(5)),
        order(Direction::BToA, Amount::ExactOutput { output: 5, maximum_input: 75 }, 4200, ExtensionAdjustment::Rebate(8)),
    ];
    let second_pair = settle_mixed(node, programs, pool, first, (second.key, &mut claim_b), ClaimOrder::First, (second_orders, None))?;
    let vault = first.extension.as_mut().context("missing mixed pair extension vault")?;
    let withdrawal = vault.manage(node, programs, &mut authority, &mut authority_holdings, [0; 2], &BUDGET)?;
    let payee = Payee { beneficiary, governor, claims: None };
    let collection = collect(node, programs, pool, policy, &mut first.state, payee, Collection::Final)?;
    vault.confirm(node, programs)?;
    Ok(json!({"mixed_extension_pairs":[first_pair,second_pair],"extension_management":[prefund,withdrawal],
        "protocol_collections":[collection]}))
}

pub(super) fn settle_mixed(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    trader: &mut Trader,
    (holder, funding): (u8, &mut extension_claims::Funding),
    claim: ClaimOrder,
    (orders, campaign_label): ([(Request, SwapTerms); 2], Option<&str>),
) -> Result<Value> {
    let pool_hash = script_hash(&pool.identity);
    let vault = trader.extension.as_mut().context("missing mixed extension vault")?;
    let market = LiveMarket::open(node, programs, pool, &trader.state, vault)?;
    let claim_slot = claim.index();
    let wallet_slot = 1 - claim_slot;
    let sold = usize::from(orders[claim_slot].0.direction == Direction::BToA);
    let wallet = live_cells(node, trader.assets.clone())?;
    let claim_cells = live_cells(node, funding.inputs())?;
    let requests = orders;
    let quote = market.quote(
        pool,
        requests,
        Funding::Mixed { wallet: wallet.clone(), claim: claim_cells.clone(), layout: funding.layout(), position: claim },
    )?;
    let plan = &quote.execution;
    let orders = quote.orders;
    let terms = quote.terms;
    let wallet_opening = orders[wallet_slot].opening;
    let claim_opening = orders[claim_slot].opening;
    let wallet_key = trader.wallet.key;
    let wallet_owner = node.owner(wallet_key);
    let holder_owner = node.owner(holder);
    let first_owner = if claim_slot == 0 { &holder_owner } else { &wallet_owner };
    let receipt = receipt_script(pool_hash, &trader.state, programs.swap.script(&[]).code_hash());
    let output = |node: &Backend, plan: &pair::Execution| -> Result<Vec<Cell>> {
        let closing = plan.claim.as_ref().context("missing Claim settlement")?;
        let claim_debit = plan.adjustments[claim_slot].upfront_debit;
        let [state, reserve, ticket] = funding.successor(node, programs, holder, claim_debit)?;
        let mut outputs = vec![
            state,
            reserve,
            token_cell(&programs.asset, node, &pool.key.assets[1 - sold], holder, plan.wallets[claim_slot][1 - sold])?,
            ticket,
        ];
        outputs.extend(pool_cells(programs, pool, plan.successor)?);
        outputs.push(cell(
            first_owner.clone(),
            Some(receipt.clone()),
            programs.swap.data("SwapReceipt", &pair::mixed_fields(pool_hash, script_hash(first_owner), orders[0].request, claim))?,
        ));
        for (asset, amount) in pool.key.assets.iter().zip(plan.wallets[wallet_slot]) {
            outputs.push(if amount == 0 {
                cell(wallet_owner.clone(), None, vec![])
            } else {
                token_cell(&programs.asset, node, asset, wallet_key, amount)?
            });
        }
        outputs.push(if closing.rebate == 0 {
            cell(holder_owner.clone(), None, vec![])
        } else {
            token_cell(&programs.asset, node, &pool.key.assets[sold], holder, closing.rebate)?
        });
        outputs.extend(vault.successor(node, programs, plan.vault)?);
        Ok(outputs)
    };
    let mut inputs = quote.inputs().cloned().collect::<Vec<_>>();
    inputs.push(trader.wallet.funding()?);
    let build = |node: &Backend, mut outputs: Vec<Cell>, proof: &[u8]| -> Result<TransactionView> {
        let fixed_outputs = outputs.len();
        outputs.push(cell(wallet_owner.clone(), None, vec![]));
        let coords = [Arg::U64(3), Arg::U64(4)];
        let witness = SwapWitness {
            state_input: 3,
            state_output: 4,
            pool_entry: programs.pool.witness(&coords)?,
            receipt_entry: programs.swap.witness(&coords)?,
            range_entries: None,
            proof,
        };
        let mut witnesses = swap_witnesses([witness], inputs.len(), outputs.len())
            .map_err(|error| anyhow::anyhow!("mixed extension pair witnesses: {error:?}"))?;
        let claims = extension_claims::terms(programs)?.witness(&[(0, 0, 0), (2, 0, 0)])?;
        witnesses[0] = claims[0].clone();
        witnesses[2] = claims[2].clone();
        witnesses[8] = extension::witness(programs, 8, 11)?;
        Ok(node.build(&inputs, outputs, fixed_outputs, witnesses)?.as_advanced_builder().cell_dep(quote.policy.clone()).build())
    };
    let expected = output(node, plan)?;
    let tx = build(node, expected.clone(), &plan.proof)?;
    let vault_program = extension::vault_program(programs)?;
    if campaign_label.is_none() && claim_slot == 1 {
        let mut low = plan.proof.clone();
        let cap = u64::try_from(plan.adjustments[1].upfront_debit)?.checked_sub(1).context("missing Claim debit")?;
        low[208..216].copy_from_slice(&cap.to_le_bytes());
        node.reject_one_of(
            &build(node, expected.clone(), &low)?,
            &[&programs.swap, vault_program],
            "range-mixed-extension-rejects-claim-cap",
            5,
        )?;
        let mut moved = expected.clone();
        moved[10].0 = moved[10].0.clone().as_builder().lock(wallet_owner.clone()).build();
        node.reject(&build(node, moved, &plan.proof)?, vault_program, "range-mixed-extension-rejects-diverted-rebate", 47)?;
        let mut wrong_rate = plan.proof.clone();
        wrong_rate[136..144].copy_from_slice(&orders[0].request.fee_bps.to_le_bytes());
        node.reject_one_of(
            &build(node, expected.clone(), &wrong_rate)?,
            &[&programs.swap, vault_program],
            "range-mixed-extension-rejects-second-rate",
            5,
        )?;
    } else if campaign_label.is_none() {
        let mut reversed = requests;
        reversed[0].1.adjustment = ExtensionAdjustment::Rebate(8);
        reversed[1].1.adjustment = ExtensionAdjustment::Charge(5);
        let error = market
            .quote(pool, reversed, Funding::Mixed { wallet, claim: claim_cells, layout: funding.layout(), position: claim })
            .err();
        ensure!(
            error.is_some_and(|error| error.to_string() == "unquotable ordered extension pair"),
            "mixed quote accepted a rebate before the backing charge"
        );
        let mut swapped = orders;
        swapped[0].adjustment = reversed[0].1.adjustment;
        swapped[1].adjustment = reversed[1].1.adjustment;
        let mut backed = terms;
        backed.opening_vault[sold] = 8;
        let mut early = pair::prepare_mixed(
            pool_hash,
            market.ticks.balances,
            market.ticks.index.clone(),
            swapped,
            backed,
            claim,
            funding.backing(),
        )
        .context("cannot construct the otherwise balanced early rebate candidate")?;
        early.vault = plan.vault;
        node.reject(
            &build(node, output(node, &early)?, &early.proof)?,
            vault_program,
            "range-mixed-extension-rejects-early-rebate",
            5,
        )?;
    }
    quote.verify_candidate(&tx, &node.rpc)?;
    let label = campaign_label.unwrap_or(if claim_slot == 0 {
        "range-mixed-extension-claim-first"
    } else {
        "range-mixed-extension-wallet-first"
    });
    let candidate = fee_recipe::pair(node, programs, Some(claim), quote.policy.clone(), tx)?;
    let points = fee_recipe::commit(node, programs, candidate, label, &PAIR_BUDGET)?;
    node.records.last_mut().context("missing committed extension pair report")?["live_pair_quote"] =
        evidence(&quote, market.ticks.balances.root);

    for (point, output) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == output, "mixed extension pair committed different payment or custody outputs");
    }
    let closing = plan.claim.as_ref().context("missing mixed Claim closing balances")?;
    let opening_backing = funding.backing();
    funding.confirm(node, &points, plan.adjustments[claim_slot].upfront_debit)?;
    trader.state = points[4].clone();
    trader.assets.clone_from_slice(&points[8..10]);
    vault.advance(node, programs, &points[11..14], plan.vault)?;
    let replay = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(
        replay.state == trader.state && replay.balances == plan.successor && replay.index.initialized().eq(plan.index.initialized()),
        "mixed extension pair differs from confirmed tick replay"
    );
    let mut result = json!({"revision":terms.revision,"claim_order":claim_slot,"rates":orders.map(|order|order.request.fee_bps),
        "amounts":plan.amounts,"upfront":plan.adjustments.map(|order|order.upfront_debit),
        "rebates":plan.adjustments.map(|order|order.rebate),"opening_wallet":wallet_opening,
        "closing_wallet":plan.wallets[wallet_slot],"opening_claim":[claim_opening[sold],opening_backing],
        "closing_claim":[closing.ticket,closing.backing],"claim_payout":plan.wallets[claim_slot][1-sold],"claim_rebate":closing.rebate,
        "opening_vault":terms.opening_vault,"closing_vault":plan.vault,"protocol":plan.protocol,
        "lp_fee":plan.lp,"tick_root":prefixed(&replay.balances.root)});
    if campaign_label.is_some() {
        result.as_object_mut().context("expected mixed extension result")?.remove("tick_root");
        result["after_first"] = json!(plan.vault_after_first);
        result["crossings"] = json!(campaign_crossings(&market.ticks, &plan.proof)?);
    }
    Ok(result)
}

fn campaign_crossings(opening: &TickSnapshot, proof: &[u8]) -> Result<[Vec<u64>; 2]> {
    let decoded = pair::Proof::parse(proof).context("missing ordered extension proof")?;
    let mut root = opening.balances.root;
    let mut crossed = [Vec::new(), Vec::new()];
    for (leg, tape) in decoded.orders.tapes.into_iter().enumerate() {
        for step in tape.chunks_exact(crate::concentrated_settlement::STEP_BYTES) {
            let next = step[step.len() - 32..].try_into()?;
            if std::mem::replace(&mut root, next) != next {
                crossed[leg].push(u64::from_le_bytes(step[..8].try_into()?));
            }
        }
    }
    Ok(crossed)
}

fn settle(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    first: &mut Trader,
    (second_key, second_assets): (u8, &mut [packed::OutPoint; 2]),
    requests: [(Request, SwapTerms); 2],
) -> Result<Value> {
    let pool_hash = script_hash(&pool.identity);
    let vault = first.extension.as_mut().context("missing pair extension vault")?;
    let market = LiveMarket::open(node, programs, pool, &first.state, vault)?;
    let wallets = [live_cells(node, first.assets.clone())?, live_cells(node, second_assets.clone())?];
    let quote = market.quote(pool, requests, Funding::Wallets(wallets))?;
    let plan = &quote.execution;
    let orders = quote.orders;
    let opening = orders.map(|order| order.opening);
    let terms = quote.terms;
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
    let mut inputs = quote.inputs().cloned().collect::<Vec<_>>();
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
            .cell_dep(quote.policy.clone())
            .build())
    };
    let tx = build(node, &plan.proof)?;
    if terms.revision == 0 {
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
    if terms.revision == 1 {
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
    quote.verify_candidate(&tx, &node.rpc)?;
    let label = if terms.revision == 0 { "range-extension-pair-opposite" } else { "range-extension-pair-ordered-backing" };
    let candidate = fee_recipe::pair(node, programs, None, quote.policy.clone(), tx)?;
    let points = fee_recipe::commit(node, programs, candidate, label, &PAIR_BUDGET)?;
    node.records.last_mut().context("missing committed extension pair report")?["live_pair_quote"] =
        evidence(&quote, market.ticks.balances.root);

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
    Ok(json!({"revision":terms.revision,"rates":orders.map(|order|order.request.fee_bps),"amounts":plan.amounts,
        "upfront":plan.adjustments.map(|order|order.upfront_debit),"rebates":plan.adjustments.map(|order|order.rebate),
        "opening_wallets":opening,"closing_wallets":plan.wallets,"opening_vault":terms.opening_vault,
        "closing_vault":plan.vault,"protocol":plan.protocol,"lp_fee":plan.lp,"tick_root":prefixed(&replay.balances.root)}))
}
