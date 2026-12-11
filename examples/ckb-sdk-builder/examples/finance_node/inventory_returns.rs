//! Signed before/after swap effects and post-liquidity effects.

use super::*;

// Lifecycle bits 4, 6, 7 and 8 use selector minus one. The four result
// permissions are independent grants in bits 10 through 13.
pub(super) const ALL_RETURNS: u64 = 15_592;
pub(super) const AFTER_SWAP_CALLBACK: u64 = 1 << 7;
const CHECK_ONLY: u64 = 232;

pub(super) fn quote(pool: &Pool, trade: Trade, after: ExtensionAdjustment) -> Result<CurveQuote> {
    let amount = if matches!(trade.mode, 1 | 2) {
        Amount::ExactInput { gross: trade.specified, minimum_output: trade.limit }
    } else {
        Amount::ExactOutput { output: trade.specified, maximum_input: trade.limit }
    };
    let direction = if trade.sold() == 0 { Direction::AToB } else { Direction::BToA };
    let terms = FeeTerms {
        schedule: Schedule { mode: FeeMode::Fixed { bps: RATE }, protocol_share_bps: SHARE },
        proposed_bps: None,
        extension: trade.extension,
    };
    pool.curve
        .quote_with_after_delta(pool.state, direction, amount, terms, after)
        .map_err(|error| anyhow!("inventory result quote: {error:?}"))
}

pub(super) fn exercise(
    node: &mut Backend,
    programs: &Programs,
    asset: &Program,
    custody: &Program,
    route: Route,
    genesis_dependencies: &[packed::CellDep],
) -> Result<Vec<[u128; 10]>> {
    let installed = programs.installed(asset, custody);
    let mut pool = genesis_with_permissions(node, programs, asset, custody, true, ALL_RETURNS)?;
    let prefix = format!("inventory-returns-{}", route.name());
    use ExtensionAdjustment::{Charge, None, Rebate};
    let first = Trade { mode: 10, specified: 10, limit: 180, extension: Charge(8) };
    let mut balances = Vec::new();
    for (name, trade, after, expected) in [
        ("buy-exact-out", first, Rebate(1), (19, 10)),
        ("sell-exact-in", Trade { mode: 2, specified: 4, limit: 55, extension: None }, Charge(2), (16, 55)),
        ("buy-exact-in", Trade { mode: 1, specified: 60, limit: 2, extension: Rebate(1) }, Charge(1), (19, 2)),
        ("sell-exact-out", Trade { mode: 11, specified: 41, limit: 8, extension: Charge(1) }, Rebate(2), (17, 41)),
    ] {
        let (candidate, quote) = observed_swap_candidate(node, programs, asset, custody, &pool, trade, after)?;
        ensure!((quote.next.units_sold, quote.output) == expected, "staged swap differs from the independent fixture");
        if name == "buy-exact-out" {
            reject_wrong_binding(node, programs, &candidate.transaction, route)?;
            let mut entries = candidate.transaction.witnesses().into_iter().collect::<Vec<_>>();
            for index in [0, 3, 12] {
                let entry = packed::WitnessArgs::from_slice(&entries[index].raw_data())?;
                let mut data = entry.input_type().to_opt().context("missing return entry")?.raw_data().to_vec();
                data[48..56].copy_from_slice(&1u64.to_le_bytes());
                entries[index] = entry.as_builder().input_type(Some(Bytes::from(data)).pack()).build().as_bytes().pack();
            }
            let wrong = candidate.transaction.as_advanced_builder().set_witnesses(entries).build();
            let mut enforcing = vec![&programs.controller];
            enforcing.extend(programs.callback.as_ref().filter(|program| program.entry.ends_with("receipt")));
            node.reject_one_of(&wrong, &enforcing, &format!("{prefix}-reject-ambiguous-after-swap"), ASSERTION)?;
        }
        if name == "sell-exact-in" {
            let missing_after_charge = redirect(&candidate.transaction, 9, 3, asset)?;
            node.reject(&missing_after_charge, &programs.controller, &format!("{prefix}-reject-omitted-after-charge"), ASSERTION)?;
        }
        let successor = (pool.curve, quote.next, quote_fields(quote)?);
        balances.push(confirm(node, &installed, &mut pool, &candidate, successor, &format!("{prefix}-{name}"))?);
    }
    for (name, trade, expected) in [
        ("after-add", Trade { mode: 20, specified: 20, limit: 23, extension: Charge(3) }, [120, 103, 20, 0, 23, 0, 3, 0, 0, 0]),
        ("after-remove", Trade { mode: 21, specified: 10, limit: 13, extension: Rebate(3) }, [110, 93, 0, 10, 0, 13, 0, 3, 0, 0]),
    ] {
        let result = liquidity::adjustment(node, &pool, trade)?;
        ensure!(result.fields == expected, "post-liquidity adjustment differs from the independent fixture");
        let successor = (result.curve, result.state, result.fields);
        let candidate = build_candidate(node, programs, asset, &pool, trade, result)?;
        if name == "after-add" {
            let wrong = liquidity::adjustment(node, &pool, trade)?;
            let wrong = build_result_candidate(node, programs, asset, &pool, trade, Charge(1), wrong)?;
            let mut enforcing = vec![&programs.controller];
            enforcing.extend(programs.adjustment.as_ref().filter(|program| program.entry.ends_with("receipt")));
            node.reject_one_of(&wrong.transaction, &enforcing, &format!("{prefix}-reject-swap-return-in-liquidity"), ASSERTION)?;
        }
        balances.push(confirm(node, &installed, &mut pool, &candidate, successor, &format!("{prefix}-{name}"))?);
    }
    ensure!(
        balances.last() == Some(&[170, 93, 999774, 999862, 6, 2, 1, 0, 9, 3]),
        "final staged-return ledger differs from the independent fixture"
    );

    node.deps = genesis_dependencies.to_vec();
    let mut check_only = genesis_with_permissions(node, programs, asset, custody, true, CHECK_ONLY)?;
    let observed = ObservedInventory::observe(node, programs, asset, custody, &check_only)?;
    for (phase, trade, after) in [("before-swap", first, None), ("after-swap", Trade { extension: None, ..first }, Rebate(1))] {
        let (_, request) = observed.request(trade, InventoryEffects { before: trade.extension, after });
        let error = observed
            .snapshot
            .quote_with_effects(request.currency_in, request.trade, InventoryEffects { before: trade.extension, after })
            .err()
            .with_context(|| format!("SDK quoted an ungranted {phase} delta"))?;
        ensure!(error.to_string().contains(phase), "SDK refused the quote at a different phase: {error:#}");
        let quoted = quote(&check_only, trade, after)?;
        let denied = swap_candidate(node, programs, asset, &check_only, trade, after, quoted)?;
        node.reject(&denied.transaction, &programs.controller, &format!("{prefix}-reject-ungranted-{phase}"), ASSERTION)?;
    }
    for (phase, trade) in [
        ("after-add", Trade { mode: 20, specified: 10, limit: 12, extension: Charge(2) }),
        ("after-remove", Trade { mode: 21, specified: 10, limit: 11, extension: Rebate(1) }),
    ] {
        let result = liquidity::adjustment(node, &check_only, trade)?;
        let denied = build_candidate(node, programs, asset, &check_only, trade, result)?;
        node.reject(&denied.transaction, &programs.controller, &format!("{prefix}-reject-ungranted-{phase}"), ASSERTION)?;
    }
    let zero_delta = Trade { extension: None, ..first };
    let baseline = zero_delta.quote(check_only.curve, check_only.state)?;
    let (candidate, quoted) = observed_swap_candidate(node, programs, asset, custody, &check_only, zero_delta, None)?;
    ensure!(quoted == baseline, "zero grants changed the alternate curve quote");
    let successor = (check_only.curve, quoted.next, quote_fields(quoted)?);
    balances.push(confirm(node, &installed, &mut check_only, &candidate, successor, &format!("{prefix}-check-only"))?);
    Ok(balances)
}
