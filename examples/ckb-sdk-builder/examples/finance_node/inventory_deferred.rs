//! Live, independently funded deferred rebates and terminal spends.

use super::{deferred_rebate::EncodedTerms, *};

const CHECK_ONLY: u64 = 1 << 7;
const REBATE_PERMISSION: u64 = 1 << 11;

fn candidate(
    node: &mut Backend,
    programs: &Programs,
    asset: &Program,
    custody: &Program,
    pool: &Pool,
    trade: Trade,
    rebate: u64,
) -> Result<(Candidate, CurveQuote)> {
    let observed = ObservedInventory::observe(node, programs, asset, custody, pool)?;
    let (indexed, request) = observed.request(trade, InventoryEffects::before_only(trade.extension));
    observed.snapshot.check_deferred_rebate(request.currency_in, ExtensionAdjustment::None, rebate)?;
    let priced = quote_route(node, observed.origin, &indexed, request)?;
    let pricing = priced.legs.into_iter().next().and_then(|leg| leg.inventory).context("missing live inventory pricing")?;
    let quote = pricing.quote;
    let mut settlement = swap_postings(node, pool, trade, ExtensionAdjustment::None, quote)?;
    let reserve = &mut settlement.balances[9 - trade.sold()];
    *reserve = reserve.checked_sub(u128::from(rebate)).context("unfunded deferred rebate")?;
    let mut candidate =
        build_execution(node, programs, asset, pool, trade, ExtensionAdjustment::None, settlement, ExecutionExtra::Deferred(rebate))?;
    candidate.observed = Some((observed, pricing));
    Ok((candidate, quote))
}

fn release(
    node: &mut Backend,
    programs: &Programs,
    claim: &packed::OutPoint,
    terms: &EncodedTerms,
    wallet: &packed::OutPoint,
    cancel: Option<&packed::OutPoint>,
) -> Result<TransactionView> {
    let (reserve, data) = node.refresh(claim)?;
    let mut inputs = vec![claim.clone(), wallet.clone()];
    let mut payment = reserve.as_builder().lock(node.owner(TRADER));
    if let Some(authority) = cancel {
        let (cap, _) = node.refresh(authority)?;
        inputs.push(authority.clone());
        payment = payment.lock(node.owner(AUTHORITY)).capacity(cap.capacity());
    }
    let rebate = programs.rebate.as_ref().context("missing deferred rebate Lock")?;
    node.build(
        &inputs,
        vec![(payment.build(), data), cell(node.owner(TRADER), None, vec![])],
        1,
        vec![rebate.witness(&terms.release_args(cancel.is_some()))?],
    )
}

pub(super) fn exercise(
    node: &mut Backend,
    programs: &Programs,
    asset: &Program,
    custody: &Program,
    route: Route,
) -> Result<Vec<[u128; 10]>> {
    let installed = programs.installed(asset, custody);
    let rebate = programs.rebate.as_ref().context("missing deferred rebate Lock")?;
    let mut pool = genesis_with_permissions(node, programs, asset, custody, true, CHECK_ONLY | REBATE_PERMISSION)?;
    let prefix = format!("inventory-deferred-{}", route.name());
    let mut balances = Vec::new();
    let mut claims = Vec::new();
    for (name, trade, units, expected) in [
        ("buy-exact-in", Trade { mode: 1, specified: 28, limit: 2, extension: ExtensionAdjustment::None }, 2, (12, 2)),
        ("sell-exact-out", Trade { mode: 11, specified: 25, limit: 3, extension: ExtensionAdjustment::None }, 1, (10, 25)),
    ] {
        let (quote, liquid) = candidate(node, programs, asset, custody, &pool, trade, units)?;
        ensure!((liquid.next.units_sold, liquid.output) == expected, "liquid quote differs from the independent fixture");
        let held_index = quote.transaction.outputs().len() - 1;
        if name == "buy-exact-in" {
            let wrong = redirect(&quote.transaction, held_index, 4, asset)?;
            node.reject(&wrong, &programs.controller, &format!("{prefix}-reject-double-credit"), ASSERTION)?;
        }
        let held = packed::OutPoint::new(quote.transaction.hash(), u32::try_from(held_index)?);
        let successor = (pool.curve, liquid.next, quote_fields(liquid)?);
        balances.push(confirm(node, &installed, &mut pool, &quote, successor, &format!("{prefix}-{name}"))?);
        let (output, _) = node.refresh(&held)?;
        let terms = quote.rebate.context("missing signed deferred terms")?;
        ensure!(
            output.lock() == rebate.script(&terms.commitment()) && value(node, &held)? == u128::from(units),
            "wrong live rebate backing"
        );
        node.records.last_mut().context("missing deferred issue")?["inventory_rebate"] = json!({
            "out_point": prefixed(held.as_slice()), "amount": units, "terms_hash": prefixed(&terms.commitment()),
            "liquid_wallet_output": liquid.output,
        });
        claims.push((held, terms));
    }

    let wallet = pool.points[13].clone();
    let authority = &pool.authority_wallet.as_ref().context("missing extension authority funding")?[2];
    let [(first, first_terms), (second, second_terms)] = claims.try_into().ok().context("missing funded inventory rebates")?;
    let stale = release(node, programs, &first, &second_terms, &wallet, None)?;
    node.reject(&stale, rebate, &format!("{prefix}-reject-foreign-terms"), CellScriptRuntimeError::ScriptArgsMismatch.code() as i64)?;
    let redeem = release(node, programs, &first, &first_terms, &wallet, None)?;
    let payout = submit_checked_with_budget(node, &installed, &redeem, &format!("{prefix}-redeem"), &BUDGET)?;
    ensure!(
        node.refresh(&payout[0])?.0.lock() == node.owner(TRADER) && value(node, &payout[0])? == 2,
        "wrong owner or amount at redemption"
    );

    let cancel = release(node, programs, &second, &second_terms, &payout[1], Some(authority))?;
    let refund = submit_checked_with_budget(node, &installed, &cancel, &format!("{prefix}-cancel"), &BUDGET)?;
    ensure!(
        node.refresh(&refund[0])?.0.lock() == node.owner(AUTHORITY) && value(node, &refund[0])? == 1,
        "wrong authority or amount at cancellation"
    );
    for point in [first, second] {
        ensure!(node.refresh(&point).is_err(), "terminal rebate remains live");
    }
    Ok(balances)
}
