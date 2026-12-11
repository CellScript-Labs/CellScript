//! Check live predecessor Cells reused by the signed settlement planners.

use super::{
    claim_accounting::Asset,
    claim_cells::ClaimCells,
    concentrated_pool::{script_hash, PoolBalances},
    concentrated_tick_history::TickSnapshot,
    route_search::Identity,
};
use anyhow::{ensure, Context, Result};
use cellscript::ckb_blake2b256;
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation as LiveCell;
use ckb_types::{
    packed::{OutPoint, Script},
    prelude::Entity,
};

pub(crate) fn sibling(point: &OutPoint, offset: u32) -> Result<OutPoint> {
    let slot = u32::from(point.index()).checked_add(offset).context("invalid sibling Cell index")?;
    Ok(OutPoint::new(point.tx_hash(), slot))
}

pub(crate) fn amount(data: &[u8]) -> Result<u128> {
    Ok(u128::from_le_bytes(*data.first_chunk::<16>().context("missing funding or reserve amount")?))
}

pub(crate) fn wallet_amount(cell: &LiveCell, owner: &Script, asset: &Script) -> Result<u128> {
    ensure!(cell.output.lock() == *owner, "wallet funding differs from the quoted owner");
    match cell.output.type_().to_opt() {
        Some(actual) if &actual == asset && cell.data.len() == 16 => amount(&cell.data),
        None if cell.data.is_empty() => Ok(0),
        _ => anyhow::bail!("wallet funding is outside the quoted asset lane"),
    }
}

pub struct ClaimOpening {
    pub(crate) owner: Identity,
    pub(crate) ticket: u128,
    pub(crate) backing: u128,
    pub(crate) revision: u64,
}

pub(crate) fn claim_opening(
    [state, reserve, ticket]: &[LiveCell; 3],
    layout: &ClaimCells,
    network: Identity,
    sold: &Script,
) -> Result<ClaimOpening> {
    ensure!(
        layout.identity().network == network
            && layout.identity().asset == Asset::Typed(script_hash(sold))
            && state.output.type_().to_opt().as_ref() == Some(&layout.vault_type)
            && state.output.lock() == layout.state_lock
            && reserve.output.type_().to_opt().as_ref() == Some(sold)
            && reserve.output.lock() == layout.reserve_lock
            && ticket.output.type_().to_opt().as_ref() == Some(&layout.claim_type)
            && ticket.data.len() == 16,
        "Claim funding differs from its admitted vault, ticket or sold asset"
    );
    let backing = amount(&reserve.data)?;
    let revision = u64::from_le_bytes(*state.data.last_chunk::<8>().context("missing live Claim revision")?);
    let bytes = |fields: &[(&str, Vec<u8>)]| fields.iter().flat_map(|(_, data)| data.iter().copied()).collect::<Vec<_>>();
    ensure!(
        reserve.out_point == sibling(&state.out_point, 1)?
            && state.data.as_ref() == bytes(&layout.vault_fields(backing, revision))
            && reserve.data.as_ref() == bytes(&layout.reserve_fields(backing)),
        "Claim funding is not backed by its live sibling reserve"
    );
    Ok(ClaimOpening { owner: script_hash(&ticket.output.lock()), ticket: amount(&ticket.data)?, backing, revision })
}

pub(crate) fn require_pool_opening(
    pool: &Script,
    assets: &[Script; 2],
    ticks: &TickSnapshot,
    pool_inputs: &[LiveCell; 3],
) -> Result<()> {
    let state = &pool_inputs[0];
    ensure!(
        state.output.type_().to_opt().as_ref() == Some(pool) && ticks.matches_opening(&state.out_point, &state.data),
        "quoted pool input differs from the authenticated tick opening"
    );
    require_pool_reserves(assets, &ticks.balances, pool_inputs)
}

pub(super) fn require_pool_reserves(assets: &[Script; 2], balances: &PoolBalances, [state, a, b]: &[LiveCell; 3]) -> Result<()> {
    for (asset, reserve) in [a, b].into_iter().enumerate() {
        ensure!(
            reserve.out_point == sibling(&state.out_point, asset as u32 + 1)?
                && reserve.output.type_().to_opt().as_ref() == Some(&assets[asset])
                && reserve.data.len() == 112
                && Some(amount(&reserve.data)?) == balances.reserve_amount(asset),
            "quoted pool reserve differs from the authenticated opening"
        );
    }
    Ok(())
}

pub(super) fn require_pool_locks(
    cells: &[LiveCell; 3],
    pool: Identity,
    assets: &[Script; 2],
    reserve_code: Identity,
    state_code: Identity,
) -> Result<()> {
    let exact_data2 = |script: &Script, code: Identity| u8::from(script.hash_type()) == 4 && script.code_hash().as_slice() == code;
    let state = cells[0].output.lock();
    ensure!(
        exact_data2(&state, state_code) && state.args().raw_data().as_ref() == pool,
        "pool Lock differs from the admitted deployment"
    );
    let controller = script_hash(&state);
    for (cell, asset) in cells[1..].iter().zip(assets) {
        let binding = [pool, controller, script_hash(asset)].concat();
        let lock = cell.output.lock();
        ensure!(
            exact_data2(&lock, reserve_code)
                && lock.args().raw_data().as_ref() == ckb_blake2b256(&binding)
                && cell.data.get(16..) == Some(binding.as_slice()),
            "pool reserve differs from the admitted Lock and asset domain"
        );
    }
    Ok(())
}
