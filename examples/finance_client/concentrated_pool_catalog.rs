//! Discover confirmed concentrated pools from admitted deployment and asset keys.

use super::{
    cell_index::{BlockRef, CellIndex, Filter, IndexedCell},
    cell_index_recovery::{CheckpointStore, Recovery},
    concentrated_pool::{script_hash, Digest, PoolBalances, PoolKey, KEY_BYTES},
    concentrated_tick_history::read_balances,
    live_settlement_cells::{require_pool_locks, require_pool_reserves, sibling},
    pool_history::{checked_block, PoolSource},
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::ChainSnapshot,
};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::{fixed_cell_builder::fixed_cell_contracts, CompileMetadata};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation as LiveCell;
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::{core::BlockView, packed, prelude::*, H256};
use std::collections::BTreeMap;

pub struct CatalogDeployment<'a> {
    pub pool_code: Digest,
    pub state_lock: Digest,
    pub reserve_lock: Digest,
    pub metadata: &'a CompileMetadata,
}

pub struct CatalogLimits {
    pub rollback_depth: usize,
    pub index_blocks: usize,
    pub origin_blocks: usize,
    pub pools: usize,
}

pub struct CatalogPool {
    pub key: PoolKey,
    pub source: PoolSource,
    pub state_block: BlockRef,
    pub balances: PoolBalances,
    pub cells: [LiveCell; 3],
}

pub struct Catalog {
    origin: ChainSnapshot,
    pools: BTreeMap<Digest, CatalogPool>,
    branch: Vec<BlockRef>,
    pub index_recovery: Recovery,
    pub origin_blocks: usize,
    pub reused_origins: usize,
}

impl Catalog {
    pub fn origin(&self) -> ChainSnapshot {
        self.origin
    }

    pub fn pools(&self) -> &BTreeMap<Digest, CatalogPool> {
        &self.pools
    }
}

impl CatalogDeployment<'_> {
    /// Match complete admitted keys. More than one independent pool may share a key.
    /// No previously known pool Script or creation OutPoint is required.
    pub fn discover(
        &self,
        client: &CkbRpcClient,
        checkpoints: &CheckpointStore,
        admitted: &[PoolKey],
        limits: CatalogLimits,
    ) -> Result<Catalog> {
        self.discover_at(client, checkpoints, admitted, limits, None)
    }

    /// Reuse proven origins at or below a shared block on the indexed branches.
    /// Discover any remaining origins with the same bounded branch walk as a cold query.
    pub fn refresh(
        &self,
        client: &CkbRpcClient,
        checkpoints: &CheckpointStore,
        admitted: &[PoolKey],
        limits: CatalogLimits,
        previous: &Catalog,
    ) -> Result<Catalog> {
        self.discover_at(client, checkpoints, admitted, limits, Some(previous))
    }

    fn discover_at(
        &self,
        client: &CkbRpcClient,
        checkpoints: &CheckpointStore,
        admitted: &[PoolKey],
        limits: CatalogLimits,
        previous: Option<&Catalog>,
    ) -> Result<Catalog> {
        let network = admitted.first().context("pool catalog requires admitted keys")?.network;
        ensure!(limits.pools > 0 && limits.origin_blocks > 0, "pool catalog needs positive pool and origin bounds");
        ensure!(network != [0; 32] && admitted.iter().all(|key| key.network == network), "pool catalog keys use different chains");
        ensure!(
            self.metadata.artifact_hash.as_deref() == Some(hex::encode(self.pool_code).as_str()),
            "pool catalog metadata belongs to a different executable"
        );
        let layout = fixed_cell_contracts(self.metadata)?.remove("PoolState").context("pool catalog lacks the PoolState codec")?;
        let mut keys = BTreeMap::new();
        for key in admitted {
            ensure!(keys.insert(key.bytes(), key).is_none(), "duplicate admitted pool key");
        }
        let filters = vec![Filter::TypeCode { code_hash: self.pool_code, hash_type: 4 }];
        let scope =
            CellIndex::new(network, filters, limits.rollback_depth).map_err(|error| anyhow!("pool catalog index: {error:?}"))?;
        let (index, index_recovery) = checkpoints.sync_node_tip(scope, client, limits.index_blocks)?;
        let tip = index_recovery.selected;
        let origin = ChainSnapshot { genesis: network, tip: tip.hash, height: tip.height, confirmed: true };
        let mut selected = BTreeMap::new();
        for state in index.cells() {
            let Some(key) = state.data.first_chunk::<KEY_BYTES>().and_then(|bytes| keys.get(bytes).copied()) else { continue };
            let identity = state.output.type_().to_opt().context("missing indexed pool Type")?;
            key.inspect_candidate(network, &identity, &self.state_lock.pack(), &state.output, &state.data)
                .context("pool catalog found an invalid admitted state")?;
            let balances = read_balances(&layout, &state.data).context("pool catalog found invalid balances")?;
            ensure!(selected.len() < limits.pools, "pool catalog exceeded its live pool bound");
            let pool = script_hash(&identity);
            ensure!(selected.insert(pool, (key, identity, state, balances)).is_none(), "ambiguous live pool identity");
        }

        let mut sources = BTreeMap::new();
        if let Some(previous) = previous.filter(|previous| previous.origin.genesis == network)
            && let Some(common) = previous.branch.iter().rev().find(|block| index.retains(**block))
        {
            for (pool, (key, identity, state, _)) in &selected {
                if let Some(prior) = previous.pools.get(pool)
                    && prior.key.bytes() == key.bytes()
                    && prior.source.pool_type == *identity
                    && prior.source.state_lock == state.output.lock()
                    && prior.source.creation_block.height <= common.height.min(state.created_in.height)
                {
                    sources.insert(*pool, prior.source.clone());
                }
            }
        }
        let reused_origins = sources.len();
        let targets = selected
            .iter()
            .filter(|(pool, _)| !sources.contains_key(*pool))
            .map(|(pool, (key, identity, state, _))| (*pool, (*key, identity, *state)))
            .collect();
        let (found, origin_blocks) = find_origins(targets, tip, limits.origin_blocks, |hash| {
            let bytes = client.get_packed_block(H256::from(hash))?.context("missing confirmed pool history block")?;
            Ok(packed::Block::from_compatible_slice(bytes.as_bytes())?.into_view_without_reset_header())
        })?;
        sources.extend(found);
        let mut pools = BTreeMap::new();
        for (pool, (key, _, state, balances)) in selected {
            let cells = [
                LiveCell { out_point: state.out_point.clone(), output: state.output.clone(), data: state.data.clone() },
                read_live(client, sibling(&state.out_point, 1)?)?,
                read_live(client, sibling(&state.out_point, 2)?)?,
            ];
            require_pool_reserves(&key.assets, &balances, &cells)?;
            require_pool_locks(&cells, pool, &key.assets, self.reserve_lock, self.state_lock)?;
            let source = sources.remove(&pool).context("missing authenticated pool origin")?;
            pools.insert(pool, CatalogPool { key: key.clone(), source, state_block: state.created_in, balances, cells });
        }
        let observations = pools.values().flat_map(|pool| pool.cells.iter().cloned()).collect::<Vec<_>>();
        let freshness = observe_freshness(client, origin, &observations)?;
        ensure!(freshness == QuoteFreshness::Current, "pool catalog is stale: {freshness:?}");
        let branch = index.retained_blocks().collect();
        Ok(Catalog { origin, pools, branch, index_recovery, origin_blocks, reused_origins })
    }
}

fn read_live(client: &CkbRpcClient, out_point: packed::OutPoint) -> Result<LiveCell> {
    let response = client.get_live_cell_with_include_tx_pool(out_point.clone().into(), true, true)?;
    let cell = response.cell.filter(|_| response.status == "live").context("pool reserve became unavailable")?;
    let data = cell.data.context("missing live pool reserve data")?.content.into_bytes();
    Ok(LiveCell { out_point, output: cell.output.into(), data })
}

fn find_origins(
    mut targets: BTreeMap<Digest, (&PoolKey, &packed::Script, &IndexedCell)>,
    mut wanted: BlockRef,
    limit: usize,
    mut fetch: impl FnMut(Digest) -> Result<BlockView>,
) -> Result<(BTreeMap<Digest, PoolSource>, usize)> {
    let mut sources = BTreeMap::new();
    let mut fetched = 0;
    while !targets.is_empty() {
        ensure!(fetched < limit, "pool origin search exceeded its confirmed block bound");
        let block = fetch(wanted.hash)?;
        let observed = checked_block(&block).map_err(|error| anyhow!("pool origin block: {error:?}"))?;
        ensure!(observed == wanted, "pool origin search lost the selected branch");
        fetched += 1;
        for tx in block.transactions() {
            let Some(seed) = tx.inputs().get(0) else { continue };
            for (slot, output) in tx.outputs().into_iter().enumerate() {
                let Some(script) = output.type_().to_opt() else { continue };
                let pool = script_hash(&script);
                let Some(&(key, identity, state)) = targets.get(&pool) else { continue };
                if wanted.height > state.created_in.height || &script != identity {
                    continue;
                }
                let data = tx.outputs_data().get(slot).context("missing pool origin output data")?.raw_data();
                if data.last_chunk::<8>() != Some(&0u64.to_le_bytes()) {
                    continue;
                }
                let slot = u32::try_from(slot)?;
                ensure!(
                    key.genesis_script(script.code_hash(), &seed, u64::from(slot)) == script
                        && key.inspect_candidate(key.network, &script, &state.output.lock().code_hash(), &output, &data).is_some(),
                    "confirmed pool origin differs from its exact genesis identity"
                );
                sources.insert(
                    pool,
                    PoolSource {
                        network: key.network,
                        pool_type: script,
                        state_lock: output.lock(),
                        creation: packed::OutPoint::new(tx.hash(), slot),
                        creation_block: wanted,
                    },
                );
                targets.remove(&pool);
            }
        }
        if targets.is_empty() {
            break;
        }
        wanted = BlockRef {
            hash: block.parent_hash().unpack(),
            height: wanted.height.checked_sub(1).context("confirmed history did not contain all pool origins")?,
        };
    }
    Ok((sources, fetched))
}
