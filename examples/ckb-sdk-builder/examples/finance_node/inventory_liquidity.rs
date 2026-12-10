//! Signed changes to unsold inventory and collection of extension balances.

use super::*;
use anyhow::bail;

pub(super) fn adjustment(node: &Backend, pool: &Pool, trade: Trade) -> Result<Settlement> {
    let amount = trade.specified;
    let (stock_in, stock_out) = match trade.mode {
        20 => (amount, 0),
        21 => (0, amount),
        _ => (0, 0),
    };
    let (charge, rebate) = match trade.extension {
        ExtensionAdjustment::Charge(value) => (u64::try_from(value)?, 0),
        ExtensionAdjustment::Rebate(value) => (0, u64::try_from(value)?),
        ExtensionAdjustment::None => (0, 0),
    };
    let (credit_b, refund_b, refund_a) = match trade.mode {
        20 | 21 => (charge, rebate, 0),
        22 => (amount, 0, 0),
        23 => (0, amount, 0),
        24 => (0, 0, amount),
        _ => bail!("unsupported inventory adjustment"),
    };
    let inventory = pool
        .curve
        .inventory()
        .checked_add(stock_in)
        .and_then(|total| total.checked_sub(stock_out))
        .context("inventory extent overflow")?;
    let curve = pool.curve.resize(inventory).map_err(|error| anyhow!("inventory adjustment: {error:?}"))?;
    let state = curve.snapshot(pool.state.units_sold).map_err(|error| anyhow!("inventory stock: {error:?}"))?;
    let debit = stock_in.checked_add(credit_b).context("inventory debit overflow")?;
    let payout = stock_out.checked_add(refund_b).context("inventory payout overflow")?;
    if matches!(trade.mode, 20 | 22) {
        ensure!(debit <= trade.limit, "inventory debit exceeds signed cap");
    } else {
        ensure!(payout.max(refund_a) >= trade.limit, "inventory payout below signed floor");
    }
    let mut balances = wallet_balances(node, pool)?;
    balances[1] = u128::from(state.inventory_b);
    balances[2] += u128::from(refund_a);
    balances[3] = balances[3].checked_sub(u128::from(debit)).context("unfunded inventory debit")? + u128::from(payout);
    balances[8] = balances[8].checked_sub(u128::from(refund_a)).context("unfunded A withdrawal")?;
    balances[9] = balances[9].checked_sub(u128::from(refund_b)).context("unfunded B withdrawal")? + u128::from(credit_b);
    let fields = [inventory, state.inventory_b, stock_in, stock_out, debit, payout, credit_b, refund_b, refund_a, refund_a];
    Ok(Settlement { fields, balances, curve, state })
}

fn match_trade(
    node: &mut Backend,
    installed: &[&Program],
    programs: &Programs,
    asset: &Program,
    pool: &mut Pool,
    trade: Trade,
    label: &str,
) -> Result<[u128; 10]> {
    for point in &pool.points {
        node.refresh(point)?;
    }
    let curve = pool.curve;
    let quote = node.measure_quote("inventory-liquidity-swap", || trade.quote(curve, pool.state))?;
    let tx = candidate(node, programs, asset, pool, trade, quote)?;
    confirm(node, installed, pool, &tx, (curve, quote.next, quote_fields(quote)?), label)
}

pub(super) fn exercise(
    node: &mut Backend,
    programs: &Programs,
    asset: &Program,
    custody: &Program,
    route: Route,
) -> Result<Vec<[u128; 10]>> {
    let installed = programs.installed(asset, custody);
    let mut pool = genesis(node, programs, asset, custody, true)?;
    let buy = Trade { mode: 10, specified: 10, limit: 180, extension: ExtensionAdjustment::Charge(8) };
    let prefix = format!("inventory-liquidity-{}", route.name());
    let mut balances = vec![match_trade(node, &installed, programs, asset, &mut pool, buy, &format!("{prefix}-buy"))?];
    let no_fee = ExtensionAdjustment::None;
    let mut trader = None;
    for (trade, expected) in [
        (
            Trade { mode: 20, specified: 20, limit: 23, extension: ExtensionAdjustment::Charge(3) },
            [120, 100, 20, 0, 23, 0, 3, 0, 0, 0],
        ),
        (Trade { mode: 21, specified: 10, limit: 13, extension: ExtensionAdjustment::Rebate(3) }, [110, 90, 0, 10, 0, 13, 0, 3, 0, 0]),
        (Trade { mode: 22, specified: 7, limit: 7, extension: no_fee }, [110, 90, 0, 0, 7, 0, 7, 0, 0, 0]),
        (Trade { mode: 23, specified: 6, limit: 6, extension: no_fee }, [110, 90, 0, 0, 0, 6, 0, 6, 0, 0]),
        (Trade { mode: 24, specified: 8, limit: 8, extension: no_fee }, [110, 90, 0, 0, 0, 0, 0, 0, 8, 8]),
    ] {
        for point in &pool.points {
            node.refresh(point)?;
        }
        let label = format!("{prefix}-mode-{}", trade.mode);
        if trade.mode == 23 {
            let wrong = build_candidate(node, programs, asset, &pool, trade, adjustment(node, &pool, trade)?)?;
            node.reject(&wrong.transaction, &programs.controller, &format!("{label}-reject-wrong-cash-recipient"), ASSERTION)?;
            trader = Some([3, 4, 13].map(|slot| pool.points[slot].clone()));
            for (slot, point) in [3, 4, 13].into_iter().zip(pool.authority_wallet.take().context("missing funded authority wallet")?) {
                node.refresh(&point)?;
                pool.points[slot] = point;
            }
        }
        let quote = node.measure_quote("inventory-liquidity-adjustment", || adjustment(node, &pool, trade))?;
        ensure!(quote.fields == expected, "node adjustment differs from the independent line-item ledger");
        let successor = (quote.curve, quote.state, quote.fields);
        let tx = build_candidate(node, programs, asset, &pool, trade, quote)?;
        if trade.mode == 20 {
            let missing_charge = redirect(&tx.transaction, 10, 4, asset)?;
            node.reject(&missing_charge, &programs.controller, &format!("{label}-reject-missing-extension-charge"), ASSERTION)?;
        }
        balances.push(confirm(node, &installed, &mut pool, &tx, successor, &label)?);
    }
    ensure!(balances.last().is_some_and(|last| [last[2], last[3]] == [48, 46]), "extension withdrawal payout differs");
    for (slot, point) in [3, 4, 13].into_iter().zip(trader.context("missing inventory owner wallet")?) {
        pool.points[slot] = point;
    }
    let sell = Trade { mode: 11, specified: 165, limit: 11, extension: no_fee };
    let final_balances = match_trade(node, &installed, programs, asset, &mut pool, sell, &format!("{prefix}-sell"))?;
    ensure!(final_balances == [65, 100, 999879, 999850, 5, 1, 1, 0, 2, 3], "final inventory lifecycle ledger differs");
    balances.push(final_balances);
    Ok(balances)
}
