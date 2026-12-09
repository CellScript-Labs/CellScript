//! Quote concentrated Position fees from one confirmed pool and Position.

#[cfg(test)]
#[path = "concentrated_position_fee_tests.rs"]
mod tests;

use super::{
    cell_index::{CellIndex, Filter, IndexedCell},
    cell_index_recovery::{CheckpointStore, Recovery},
    concentrated_pool::{script_hash, PoolBalances, PoolKey, PositionCell, PositionOpening},
    concentrated_positions::{FeeAccount, TickRange, MAX_AMOUNT},
    concentrated_tick_history::{
        cache::{read_ticks_cached, CachedTickSnapshot, TickCacheRecovery},
        ReplayLimits, TickContracts,
    },
    concentrated_tick_index::{TickIndex, OPENING_BYTES},
    pool_history::PoolSource,
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::ChainSnapshot,
};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::{ckb_blake2b256, fixed_cell_builder::FixedCellContract, CompileMetadata};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::{bytes::Bytes, core::Capacity, packed, prelude::*};
use std::path::Path;

pub struct PositionFeeDeployment<'a> {
    pub pool: &'a PoolSource,
    pub key: &'a PoolKey,
    pub ticks: &'a TickContracts<'a>,
    pub position_metadata: &'a CompileMetadata,
    pub reserve_layout: &'a FixedCellContract,
}

pub struct PositionFeeCache<'a> {
    pub cells: &'a CheckpointStore,
    pub tick_directory: &'a Path,
    pub rollback_depth: usize,
    pub cell_fetch_limit: usize,
    pub tick_replay: ReplayLimits,
}

pub struct PositionFeeQuote {
    pub origin: ChainSnapshot,
    /// Pool state, asset A reserve, asset B reserve and Position.
    pub predecessors: [IndexedCell; 4],
    pub position: PositionOpening,
    pub balances: PoolBalances,
    pub accrued: FeeAccount,
    pub proof: [u8; 2 * OPENING_BYTES],
    pub cell_recovery: Recovery,
    pub tick_recovery: TickCacheRecovery,
}

pub struct FeeCollection {
    pub account: FeeAccount,
    pub pool: PoolBalances,
}

impl PositionFeeQuote {
    pub fn collection(&self, payout: [u128; 2]) -> Result<FeeCollection> {
        collection(self.accrued, self.balances, payout)
    }

    pub fn freshness(&self, client: &CkbRpcClient) -> Result<QuoteFreshness> {
        let inputs = self.predecessors.each_ref().map(|cell| ProtocolBundleLiveCellObservation {
            out_point: cell.out_point.clone(),
            output: cell.output.clone(),
            data: cell.data.clone(),
        });
        Ok(observe_freshness(client, self.origin, &inputs)?)
    }
}

impl PositionFeeDeployment<'_> {
    pub fn discover(
        &self,
        client: &CkbRpcClient,
        cache: &PositionFeeCache<'_>,
        position: &packed::Script,
    ) -> Result<PositionFeeQuote> {
        ensure!(
            position.code_hash() == self.ticks.position_code
                && u8::from(position.hash_type()) == 4
                && position.args().raw_data().len() == 32
                && position != &self.pool.pool_type,
            "Position Type is outside the admitted pool deployment"
        );
        let reserve_locks = self.key.assets.each_ref().map(|asset| {
            let identity = [script_hash(&self.pool.pool_type), script_hash(&self.pool.state_lock), script_hash(asset)].concat();
            packed::Script::new_builder()
                .code_hash(self.ticks.reserve_code.clone())
                .hash_type(4u8)
                .args(Bytes::copy_from_slice(&ckb_blake2b256(&identity)).pack())
                .build()
        });
        let filters = [
            Filter::TypeHash(script_hash(&self.pool.pool_type)),
            Filter::TypeHash(script_hash(position)),
            Filter::LockHash(script_hash(&reserve_locks[0])),
            Filter::LockHash(script_hash(&reserve_locks[1])),
        ];
        let scope = CellIndex::new(self.pool.network, filters.to_vec(), cache.rollback_depth)
            .map_err(|error| anyhow!("Position fee index: {error:?}"))?;
        let (index, cell_recovery) = cache.cells.sync_node_tip(scope, client, cache.cell_fetch_limit)?;
        let tip = cell_recovery.selected;
        let CachedTickSnapshot { snapshot, recovery: tick_recovery } =
            read_ticks_cached(self.pool, self.key, self.ticks, tip, cache.tick_replay, cache.tick_directory, client)?;
        let pool = exact_type(&index, &self.pool.pool_type, "pool")?;
        ensure!(
            pool.out_point == snapshot.state && pool.output.lock() == self.pool.state_lock,
            "pool differs from the authenticated tick state"
        );
        let live = exact_type(&index, position, "Position")?;
        let (position, account) =
            PositionCell::read(self.position_metadata, &live.output, &live.data, position, script_hash(&self.pool.pool_type))
                .and_then(|record| record.fee_state())
                .context("invalid or foreign Position fee state")?;
        let [left, right] = [0, 1].map(|slot| {
            let offset = u32::from(pool.out_point.index()).checked_add(slot as u32 + 1).context("reserve coordinate overflow")?;
            let point = packed::OutPoint::new(pool.out_point.tx_hash(), offset);
            let reserve = index.get(&point).context("missing live sibling concentrated reserve")?;
            let amounts = snapshot.balances;
            let amount = amounts.principal[slot]
                .checked_add(amounts.position_fees[slot])
                .and_then(|balance| balance.checked_add(amounts.surplus[slot]))
                .context("concentrated reserve balance overflow")?;
            self.check_reserve(reserve, pool, &reserve_locks[slot], &self.key.assets[slot], amount)?;
            Ok::<_, anyhow::Error>(reserve.clone())
        });
        let (accrued, proof) = accrue(self.key.spacing, snapshot.balances, &snapshot.index, position, account)?;
        let quote = PositionFeeQuote {
            origin: ChainSnapshot { genesis: self.pool.network, tip: tip.hash, height: tip.height, confirmed: true },
            predecessors: [pool.clone(), left?, right?, live.clone()],
            position,
            balances: snapshot.balances,
            accrued,
            proof,
            cell_recovery,
            tick_recovery,
        };
        let status = quote.freshness(client)?;
        ensure!(status == QuoteFreshness::Current, "Position fee quote is stale: {status:?}");
        Ok(quote)
    }

    fn check_reserve(
        &self,
        reserve: &IndexedCell,
        pool: &IndexedCell,
        lock: &packed::Script,
        asset: &packed::Script,
        amount: u128,
    ) -> Result<()> {
        let fields = self.reserve_layout.decode_fields(&reserve.data)?;
        let field = |name| fields.get(name).copied().with_context(|| format!("missing reserve field {name}"));
        ensure!(
            reserve.created_in == pool.created_in
                && reserve.output.lock() == *lock
                && reserve.output.type_().to_opt().as_ref() == Some(asset)
                && field("amount")? == amount.to_le_bytes()
                && field("pool")? == script_hash(&self.pool.pool_type)
                && field("controller")? == script_hash(&self.pool.state_lock)
                && field("asset")? == script_hash(asset)
                && reserve.output.occupied_capacity(Capacity::bytes(reserve.data.len())?)?.as_u64()
                    <= u64::from(reserve.output.capacity()),
            "concentrated reserve does not back the quoted pool"
        );
        Ok(())
    }
}

fn exact_type<'a>(index: &'a CellIndex, script: &packed::Script, role: &str) -> Result<&'a IndexedCell> {
    let mut cells = index.cells().filter(|cell| cell.output.type_().to_opt().as_ref() == Some(script));
    let cell = cells.next().with_context(|| format!("missing live {role}"))?;
    ensure!(cells.next().is_none(), "multiple live Cells with the same {role} Type");
    Ok(cell)
}

fn accrue(
    spacing: u64,
    pool: PoolBalances,
    ticks: &TickIndex,
    position: PositionOpening,
    account: FeeAccount,
) -> Result<(FeeAccount, [u8; 2 * OPENING_BYTES])> {
    let [lower, upper] = position.boundaries;
    let range = TickRange::new(lower, upper, spacing).context("invalid Position fee range")?;
    ensure!(ticks.matches(position.pool, pool.root), "Position fee boundaries do not match the observed pool root");
    let accrued = if position.liquidity == 0 {
        account
    } else {
        let lower = ticks.boundary(lower, true).map_err(|error| anyhow!("lower fee boundary: {error:?}"))?.pivot.tick;
        let upper = ticks.boundary(upper, true).map_err(|error| anyhow!("upper fee boundary: {error:?}"))?.pivot.tick;
        let liquidity = u128::from(position.liquidity);
        ensure!(liquidity <= lower.gross && liquidity <= upper.gross, "Position fee accrual needs both funded boundaries");
        let inside = range
            .inside_growth(pool.tick, pool.growth, lower.growth_outside, upper.growth_outside)
            .context("invalid Position inside fee growth")?;
        account.accrue(position.liquidity, inside, pool.growth).context("invalid Position fee accrual")?
    };
    ensure!((0..2).all(|slot| accrued.owed[slot] <= pool.position_fees[slot]), "Position fees exceed live pool inventory");
    Ok((accrued, ticks.position_fee_proof(range)))
}

fn collection(accrued: FeeAccount, pool: PoolBalances, payout: [u128; 2]) -> Result<FeeCollection> {
    ensure!(payout.iter().all(|&amount| amount <= u128::from(MAX_AMOUNT)), "Position fee payout exceeds the amount domain");
    let account = FeeAccount {
        owed: [
            accrued.owed[0].checked_sub(payout[0]).context("Position payout exceeds A entitlement")?,
            accrued.owed[1].checked_sub(payout[1]).context("Position payout exceeds B entitlement")?,
        ],
        ..accrued
    };
    let pool = PoolBalances {
        position_fees: [
            pool.position_fees[0].checked_sub(payout[0]).context("Position payout exceeds A inventory")?,
            pool.position_fees[1].checked_sub(payout[1]).context("Position payout exceeds B inventory")?,
        ],
        revision: pool.revision.checked_add(1).context("Position fee revision overflow")?,
        ..pool
    };
    Ok(FeeCollection { account, pool })
}
