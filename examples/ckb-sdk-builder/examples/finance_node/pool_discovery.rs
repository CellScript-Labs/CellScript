//! Discover current constant-product states from the admitted deployments.

use super::{
    backend::Backend,
    cell_index::{CellIndex, Filter, IndexedCell},
    cell_index_recovery::{CheckpointStore, Recovery},
    protocol::{self, Pool, Programs},
    quote::PoolState,
    route_search::{ChainSnapshot, Costs, Identity, IndexedPool, PoolModel, RoutePlan},
};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::fixed_cell_builder::{fixed_cell_contracts, FixedCellContract};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;
use ckb_types::{core::Capacity, prelude::*};
use std::{collections::BTreeMap, path::Path};

pub(super) fn index_store(run: &Path) -> Result<CheckpointStore> {
    CheckpointStore::open(&run.join("cell-index"), &run.join("finance-cell-index.key"))
}

pub struct Market {
    pub origin: ChainSnapshot,
    pub snapshots: Vec<IndexedPool<'static>>,
    pub index_recovery: Recovery,
    inputs: BTreeMap<Identity, [ProtocolBundleLiveCellObservation; 3]>,
}

impl Market {
    pub fn inputs(&self, quote: RoutePlan<'_>) -> Result<Vec<ProtocolBundleLiveCellObservation>> {
        ensure!(quote.origin == self.origin, "quote does not belong to this market observation");
        let mut inputs = Vec::new();
        for leg in quote.paths.iter().flatten() {
            ensure!(leg.tick_root.is_none(), "concentrated route leg requires its wallet funding and receipt builder");
            let pool = self.inputs.get(&leg.pool).context("missing quoted pool observation")?;
            ensure!(leg.predecessor == pool[0].out_point, "quote predecessor differs from observed pool");
            inputs.extend_from_slice(pool);
        }
        Ok(inputs)
    }
}

pub fn observe(node: &Backend, programs: &Programs, pools: &mut [Pool]) -> Result<Market> {
    let mut filters = Vec::new();
    for pool in pools.iter() {
        filters.push(Filter::TypeHash(pool.identity.calc_script_hash().unpack()));
        for asset in 0..2 {
            let lock = protocol::reserve(programs, pool, asset, 0)?.0.lock();
            filters.push(Filter::LockHash(lock.calc_script_hash().unpack()));
        }
    }
    let scope = CellIndex::new(node.network_domain, filters, 64).map_err(|error| anyhow!("pool index: {error:?}"))?;
    let (index, index_recovery) = index_store(&node.run_dir)?.sync_node_tip(scope, &node.rpc, 4096)?;
    let tip = index_recovery.selected;
    let origin = ChainSnapshot { genesis: node.network_domain, tip: tip.hash, height: tip.height, confirmed: false };
    let contract = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing fixed PoolState layout")?;
    let mut snapshots = Vec::new();
    let mut inputs = BTreeMap::new();
    let mut updates = Vec::new();
    for pool in pools.iter() {
        let identity = pool.identity.calc_script_hash().unpack();
        let state_cell = unique(&index, |cell| cell.output.type_().to_opt().as_ref() == Some(&pool.identity), "pool state")?;
        let (state, revision) = read_state(&contract, &state_cell.data)?;
        ensure!(
            state_cell.output.lock() == pool.controller
                && state_cell.data == protocol::pool_data(programs, node, pool, state, revision)?,
            "pool state does not match the admitted deployment configuration"
        );
        let first = read_reserve(&index, programs, pool, state_cell, 0, state.reserve_a)?;
        let second = read_reserve(&index, programs, pool, state_cell, 1, state.reserve_b)?;
        let cells = [state_cell, first, second];
        let occupied_shannons = cells.iter().try_fold(0u64, |sum, cell| {
            let occupied = cell.output.occupied_capacity(Capacity::bytes(cell.data.len())?)?.as_u64();
            sum.checked_add(occupied).context("observed pool occupied capacity exceeds u64")
        })?;
        snapshots.push(IndexedPool {
            identity,
            predecessor: state_cell.out_point.clone(),
            currencies: pool.assets.each_ref().map(|asset| asset.calc_script_hash().unpack()),
            model: PoolModel::ConstantProduct(state),
            costs: Costs { fee_shannons: 0, occupied_shannons, witness_bytes: 256, cycles: 4_000_000 },
        });
        ensure!(
            inputs
                .insert(
                    identity,
                    cells.map(|cell| ProtocolBundleLiveCellObservation {
                        out_point: cell.out_point.clone(),
                        output: cell.output.clone(),
                        data: cell.data.clone(),
                    })
                )
                .is_none(),
            "duplicate admitted pool identity"
        );
        updates.push((state, revision, cells.map(|cell| cell.out_point.clone()).to_vec()));
    }
    for (pool, (state, revision, points)) in pools.iter_mut().zip(updates) {
        pool.state = state;
        pool.revision = revision;
        pool.points = points;
    }
    Ok(Market { origin, snapshots, inputs, index_recovery })
}

pub(super) fn read_state(contract: &FixedCellContract, data: &[u8]) -> Result<(PoolState, u64)> {
    let fields = contract.decode_fields(data)?;
    fn field<const N: usize>(fields: &BTreeMap<&str, &[u8]>, name: &str) -> Result<[u8; N]> {
        fields
            .get(name)
            .and_then(|value| (*value).try_into().ok())
            .with_context(|| format!("pool state field {name} has the wrong width"))
    }
    let state = PoolState {
        reserve_a: u128::from_le_bytes(field(&fields, "reserve_a")?),
        reserve_b: u128::from_le_bytes(field(&fields, "reserve_b")?),
        total_lp: u128::from_le_bytes(field(&fields, "total_lp")?),
        fee_bps: u64::from_le_bytes(field(&fields, "fee")?),
    };
    Ok((state.validate()?, u64::from_le_bytes(field(&fields, "revision")?)))
}

fn read_reserve<'a>(
    index: &'a CellIndex,
    programs: &Programs,
    pool: &Pool,
    state_cell: &IndexedCell,
    asset: usize,
    amount: u128,
) -> Result<&'a IndexedCell> {
    let (output, data) = protocol::reserve(programs, pool, asset, amount)?;
    let cell = unique(
        index,
        |cell| {
            cell.out_point.tx_hash() == state_cell.out_point.tx_hash()
                && cell.created_in == state_cell.created_in
                && cell.output.lock() == output.lock()
                && cell.output.type_() == output.type_()
        },
        "pool reserve",
    )?;
    ensure!(cell.data == data, "reserve Cell bytes differ from the observed pool state");
    Ok(cell)
}

fn unique<'a>(index: &'a CellIndex, accepts: impl Fn(&IndexedCell) -> bool, role: &str) -> Result<&'a IndexedCell> {
    let mut candidates = index.cells().filter(|cell| accepts(cell));
    let cell = candidates.next().with_context(|| format!("missing {role} at the observed tip"))?;
    ensure!(candidates.next().is_none(), "ambiguous {role} at the observed tip");
    Ok(cell)
}
