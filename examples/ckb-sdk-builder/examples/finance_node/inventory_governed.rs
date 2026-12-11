//! Matched live governance transitions for inventory return permissions.

use super::{inventory_permissions::PermissionUpdate, *};

const BEFORE_SWAP_RETURN: u64 = 1 << 10;
const AFTER_SWAP_RETURN: u64 = 1 << 11;
const AFTER_ADD_RETURN: u64 = 1 << 12;
pub(super) const CEILING: u64 = returns::ALL_RETURNS & !BEFORE_SWAP_RETURN;
const REVOKED: u64 = CEILING & !(AFTER_SWAP_RETURN | AFTER_ADD_RETURN);

fn prepare(node: &mut Backend, programs: &Programs, pool: &Pool, requested: u64, ceiling: u64) -> Result<PermissionUpdate> {
    let (_, book) = node.refresh(&pool.points[0])?;
    let (_, configuration) = node.refresh(&pool.points[11])?;
    PermissionUpdate::prepare(&programs.controller.metadata, &book, &configuration, requested, ceiling)
}

fn update_candidate(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    update: &PermissionUpdate,
    signer: &packed::OutPoint,
    expected_revision: u64,
) -> Result<TransactionView> {
    let mut inputs = pool.points[..12].to_vec();
    inputs.push(signer.clone());
    let mut outputs = inputs.iter().map(|point| node.refresh(point)).collect::<Result<Vec<_>>>()?;
    outputs[0].1 = update.book.clone().into();
    outputs[11].1 = update.configuration.clone().into();
    let mut args = update.witness_args();
    args[2] = Arg::U64(expected_revision);
    node.build(&inputs, outputs, 12, vec![programs.controller.witness(&args)?])
}

fn update_commit(
    node: &mut Backend,
    programs: &[&Program],
    pool: &mut Pool,
    tx: &TransactionView,
    update: &PermissionUpdate,
    label: &str,
) -> Result<[u128; 10]> {
    let before = wallet_balances(node, pool)?;
    let outputs = submit_checked_with_budget(node, programs, tx, label, &BUDGET)?;
    let prior_authority = pool.points[12].clone();
    pool.points = outputs[..12].to_vec();
    pool.points.extend([prior_authority, outputs[12].clone()]);
    pool.revision = update.next_revision;
    ensure!(node.refresh(&pool.points[0])?.1.as_ref() == update.book, "wrong confirmed policy book");
    ensure!(node.refresh(&pool.points[11])?.1.as_ref() == update.configuration, "wrong confirmed permission configuration");
    ensure!(wallet_balances(node, pool)? == before, "permission update changed asset balances");
    node.records.last_mut().context("missing permission update record")?["inventory_permission_update"] = json!({
        "before": update.prior_permissions,
        "after": update.permissions,
        "prior_revision": update.prior_revision,
        "next_revision": update.next_revision,
        "ceiling": CEILING,
        "governor": prefixed(node.owner(TRADER).calc_script_hash().as_slice()),
        "configuration": prefixed(pool.points[11].as_slice()),
    });
    Ok(before)
}

pub(super) fn exercise(
    node: &mut Backend,
    programs: &Programs,
    asset: &Program,
    custody: &Program,
    route: Route,
) -> Result<Vec<[u128; 10]>> {
    let installed = programs.installed(asset, custody);
    let mut pool = genesis_with_permissions(node, programs, asset, custody, true, CEILING)?;
    let prefix = format!("inventory-governed-{}", route.name());
    let reject = |node: &mut Backend, tx: &TransactionView, reason: &str, error| {
        node.reject(tx, &programs.controller, &format!("{prefix}-reject-{reason}"), error)
    };
    let buy = Trade { mode: 10, specified: 3, limit: 80, extension: ExtensionAdjustment::None };
    let rebate = ExtensionAdjustment::Rebate(1);
    let (previous_quote, _) = observed_swap_candidate(node, programs, asset, custody, &pool, buy, rebate)?;

    let revoke = prepare(node, programs, &pool, REVOKED, CEILING)?;
    let sponsor = &pool.points[13];
    let unauthorized = &pool.authority_wallet.as_ref().context("missing extension authority funding")?[2];
    let wrong = update_candidate(node, programs, &pool, &revoke, unauthorized, revoke.prior_revision)?;
    reject(node, &wrong, "authority-is-not-governor", CellScriptRuntimeError::ScriptRoleMismatch.code() as i64)?;
    ensure!(
        prepare(node, programs, &pool, returns::ALL_RETURNS, CEILING).is_err(),
        "SDK admitted a grant above the deployment ceiling"
    );
    let too_wide = prepare(node, programs, &pool, returns::ALL_RETURNS, returns::ALL_RETURNS)?;
    let wrong = update_candidate(node, programs, &pool, &too_wide, sponsor, too_wide.prior_revision)?;
    reject(node, &wrong, "above-ceiling", ASSERTION)?;
    let update = update_candidate(node, programs, &pool, &revoke, sponsor, revoke.prior_revision)?;
    let draining = redirect(&update, 1, 3, asset)?;
    reject(node, &draining, "move-assets", ASSERTION)?;
    let mut balances = vec![update_commit(node, &installed, &mut pool, &update, &revoke, &format!("{prefix}-revoke"))?];
    let (observation, pricing) = previous_quote.observed.context("missing pre-revocation quote observation")?;
    let QuoteFreshness::TipChanged(now) = observation.freshness(node)? else {
        anyhow::bail!("pre-revocation quote remained current");
    };
    node.records.last_mut().context("missing revocation record")?["inventory_permission_update"]["prior_quote"] = json!({
        "reference": {
            "genesis": prefixed(&observation.origin.genesis),
            "block_hash": prefixed(&observation.origin.tip),
            "block_number": observation.origin.height,
            "confirmed": observation.origin.confirmed,
        },
        "observed_tip": {"block_hash": prefixed(&now.hash), "block_number": now.height},
        "book": prefixed(observation.inputs[0].out_point.as_slice()),
        "configuration": prefixed(pricing.configuration.as_slice()),
    });

    let observed = ObservedInventory::observe(node, programs, asset, custody, &pool)?;
    let effects = InventoryEffects { before: buy.extension, after: rebate };
    let (_, request) = observed.request(buy, effects);
    let err = observed
        .snapshot
        .quote_with_effects(request.currency_in, request.trade, effects)
        .err()
        .context("SDK quoted a revoked rebate")?;
    ensure!(err.to_string().contains("after-swap"), "SDK refused a different boundary: {err:#}");
    let formerly_valid = swap_candidate(node, programs, asset, &pool, buy, rebate, returns::quote(&pool, buy, rebate)?)?;
    reject(node, &formerly_valid.transaction, "revoked-rebate", ASSERTION)?;
    let add = Trade { mode: 20, specified: 2, limit: 3, extension: ExtensionAdjustment::Charge(1) };
    let formerly_valid = build_candidate(node, programs, asset, &pool, add, liquidity::adjustment(node, &pool, add)?)?;
    reject(node, &formerly_valid.transaction, "revoked-post-add-charge", ASSERTION)?;

    let none = ExtensionAdjustment::None;
    let (open_trade, quote) = observed_swap_candidate(node, programs, asset, custody, &pool, buy, none)?;
    let successor = (pool.curve, quote.next, quote_fields(quote)?);
    balances.push(confirm(node, &installed, &mut pool, &open_trade, successor, &format!("{prefix}-zero-return-swap"))?);
    let remove = Trade { mode: 21, specified: 2, limit: 3, extension: rebate };
    let result = liquidity::adjustment(node, &pool, remove)?;
    let successor = (result.curve, result.state, result.fields);
    let removal = build_candidate(node, programs, asset, &pool, remove, result)?;
    balances.push(confirm(node, &installed, &mut pool, &removal, successor, &format!("{prefix}-preserved-post-remove"))?);

    let restore = prepare(node, programs, &pool, CEILING, CEILING)?;
    let sponsor = &pool.points[13];
    let stale = update_candidate(node, programs, &pool, &restore, sponsor, revoke.prior_revision)?;
    reject(node, &stale, "old-revision", ASSERTION)?;
    let restore_tx = update_candidate(node, programs, &pool, &restore, sponsor, restore.prior_revision)?;
    balances.push(update_commit(node, &installed, &mut pool, &restore_tx, &restore, &format!("{prefix}-restore"))?);

    let sell = Trade { mode: 11, specified: 15, limit: 2, extension: none };
    let (restored, quote) = observed_swap_candidate(node, programs, asset, custody, &pool, sell, rebate)?;
    ensure!((quote.next.units_sold, quote.output) == (12, 15), "wrong restored rebate settlement");
    let successor = (pool.curve, quote.next, quote_fields(quote)?);
    balances.push(confirm(node, &installed, &mut pool, &restored, successor, &format!("{prefix}-restored-rebate"))?);
    let result = liquidity::adjustment(node, &pool, add)?;
    let successor = (result.curve, result.state, result.fields);
    let added = build_candidate(node, programs, asset, &pool, add, result)?;
    balances.push(confirm(node, &installed, &mut pool, &added, successor, &format!("{prefix}-restored-post-add"))?);
    Ok(balances)
}
