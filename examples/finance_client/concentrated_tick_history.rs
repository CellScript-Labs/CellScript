//! Reconstruct an authenticated tick index from committed concentrated pool transactions.

use super::{
    cell_index::BlockRef,
    concentrated_extension_pair as extension_pair, concentrated_multi_batch as multi_batch,
    concentrated_ordered_batch as ordered_batch,
    concentrated_pool::{script_hash, Digest, PoolBalances, PoolFeePolicy, PoolKey, PositionOpening, SettlementDeployment, KEY_BYTES},
    concentrated_positions::{FundingChange, TickRange, MAX_AMOUNT, MAX_PRICE, MAX_TICK, MIN_PRICE},
    concentrated_range_settlement::{prepare_initial_position, replay_range_funding, InitialPositionOrder, RangeTape},
    concentrated_settlement::{
        prepare_delegated_pair, prepare_forfeiture_pair, prepare_protocol_collection, prepare_swap, prepare_swap_pair,
        prepare_treasury_swap, prepare_two_owner_swaps, receipt_script, request_from_order, PairProof, STEP_BYTES,
    },
    concentrated_swaps::Direction,
    concentrated_tick_index::{RangeLiquidityChange, TickIndex, FUNDING_PROOF_BYTES, OPENING_BYTES, TICK_BYTES},
    pool_history::{
        checked_block, read_at_node, replay_states_from, NodeHistoryError, PoolHistoryError, PoolSource, ReplayAnchor,
        StateTransition, TimedBlock, MAX_REPLAY_BLOCKS,
    },
};
use cellscript::{ckb_blake2b256, fixed_cell_builder::FixedCellContract};
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::{bytes::Bytes, core::TransactionView, packed, prelude::*, H256};
use std::{collections::BTreeMap, path::Path};

#[path = "concentrated_tick_checkpoint.rs"]
mod checkpoint;
pub use checkpoint::TickCheckpoint;
#[path = "concentrated_tick_cache.rs"]
pub mod cache;

#[derive(Clone)]
pub struct TickContracts<'a> {
    pub pool: &'a FixedCellContract,
    pub position: &'a FixedCellContract,
    pub receipt: &'a FixedCellContract,
    pub reserve_code: packed::Byte32,
    pub position_code: packed::Byte32,
    pub receipt_code: packed::Byte32,
    pub fee_claim_code: Option<packed::Byte32>,
    pub range_claim_code: Option<packed::Byte32>,
    pub extension_code: Option<packed::Byte32>,
    pub range_receipts: Option<RangeReceiptContracts<'a>>,
}

#[derive(Clone)]
pub struct RangeReceiptContracts<'a> {
    pub swap: Option<&'a FixedCellContract>,
    pub funding: Option<FundingReceiptContract<'a>>,
}

#[derive(Clone)]
pub struct FundingReceiptContract<'a> {
    pub layout: &'a FixedCellContract,
    pub code: packed::Byte32,
}

/// Bound a cold scan before fetching blocks. Adjacent windows share one
/// validated endpoint, so each following window advances by one fewer block.
#[derive(Clone, Copy)]
pub struct ReplayLimits {
    pub window_blocks: u64,
    pub max_windows: u64,
}

impl ReplayLimits {
    pub fn window_count(self, creation: BlockRef, tip: BlockRef) -> Result<u64, PoolHistoryError> {
        if !(2..=MAX_REPLAY_BLOCKS as u64).contains(&self.window_blocks) {
            return Err(PoolHistoryError::BlockRange);
        }
        let span = tip.height.checked_sub(creation.height).ok_or(PoolHistoryError::BlockRange)?;
        let windows = span.div_ceil(self.window_blocks - 1).max(1);
        if windows > self.max_windows {
            return Err(PoolHistoryError::BlockRange);
        }
        Ok(windows)
    }
}

#[derive(Debug)]
pub struct TickSnapshot {
    pub tip: BlockRef,
    pub state: packed::OutPoint,
    pub balances: PoolBalances,
    pub index: TickIndex,
    network: Digest,
    pool: Digest,
    state_block: BlockRef,
    data_hash: Digest,
    key: [u8; KEY_BYTES],
}

impl TickSnapshot {
    pub(super) fn matches_pool(&self, pool: Digest, key: &PoolKey, tip: BlockRef) -> bool {
        self.pool == pool && self.tip == tip && self.key == key.bytes()
    }

    pub(super) fn matches_opening(&self, point: &packed::OutPoint, data: &[u8]) -> bool {
        self.state == *point && self.data_hash == ckb_blake2b256(data)
    }

    pub fn replay<E: From<PoolHistoryError>>(
        source: &PoolSource,
        key: &PoolKey,
        contracts: &TickContracts<'_>,
        tip: BlockRef,
        fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        Self::replay_from(source, key, contracts, tip, None, fetch)
    }

    pub fn replay_paginated<E: From<PoolHistoryError>>(
        source: &PoolSource,
        key: &PoolKey,
        contracts: &TickContracts<'_>,
        tip: BlockRef,
        limits: ReplayLimits,
        fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        Self::replay_windows(source, key, contracts, tip, limits, None, fetch)
    }

    fn replay_windows<E: From<PoolHistoryError>>(
        source: &PoolSource,
        key: &PoolKey,
        contracts: &TickContracts<'_>,
        tip: BlockRef,
        limits: ReplayLimits,
        mut snapshot: Option<Self>,
        mut fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        let first = snapshot.as_ref().map_or(source.creation_block, |prior| prior.tip);
        let windows = limits.window_count(first, tip)?;
        let mut end_height = first.height;
        let mut boundary: Option<TimedBlock> = None;
        for _ in 0..windows {
            end_height = end_height.saturating_add(limits.window_blocks - 1).min(tip.height);
            let end = fetch(end_height)?;
            let page_tip = BlockRef { hash: end.block.hash().unpack(), height: end.block.number() };
            if page_tip.height != end_height || (end_height == tip.height && page_tip != tip) {
                return Err(PoolHistoryError::BlockRange.into());
            }
            snapshot = Some(Self::replay_from(source, key, contracts, page_tip, snapshot, |height| {
                if height == end_height {
                    return Ok(end.clone());
                }
                if let Some(previous) = &boundary
                    && height == previous.block.number()
                {
                    return Ok(previous.clone());
                }
                fetch(height)
            })?);
            boundary = Some(end);
        }
        snapshot.ok_or_else(|| PoolHistoryError::MissingCreation.into())
    }

    pub fn save_checkpoint(&self, path: &Path) -> anyhow::Result<()> {
        TickCheckpoint::save(self, path)
    }

    pub(super) fn resume<E: From<PoolHistoryError>>(
        source: &PoolSource,
        key: &PoolKey,
        contracts: &TickContracts<'_>,
        tip: BlockRef,
        checkpoint: TickCheckpoint,
        mut fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        let prior = Self::restore_anchor(source, key, contracts, tip, checkpoint, &mut fetch)?;
        Self::replay_from(source, key, contracts, tip, Some(prior), fetch)
    }

    pub(super) fn resume_paginated<E: From<PoolHistoryError>>(
        source: &PoolSource,
        key: &PoolKey,
        contracts: &TickContracts<'_>,
        tip: BlockRef,
        checkpoint: TickCheckpoint,
        limits: ReplayLimits,
        mut fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        limits.window_count(checkpoint.tip, tip)?;
        let prior = Self::restore_anchor(source, key, contracts, tip, checkpoint, &mut fetch)?;
        Self::replay_windows(source, key, contracts, tip, limits, Some(prior), fetch)
    }

    fn restore_anchor<E: From<PoolHistoryError>>(
        source: &PoolSource,
        key: &PoolKey,
        contracts: &TickContracts<'_>,
        tip: BlockRef,
        checkpoint: TickCheckpoint,
        mut fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        let pool = script_hash(&source.pool_type);
        if checkpoint.network != source.network
            || checkpoint.pool != pool
            || checkpoint.state_block.height < source.creation_block.height
            || checkpoint.state_block.height > checkpoint.tip.height
            || checkpoint.tip.height > tip.height
        {
            return Err(PoolHistoryError::TickCheckpoint.into());
        }
        let timed = fetch(checkpoint.state_block.height)?;
        let actual = checked_block(&timed.block)?;
        if actual != checkpoint.state_block {
            return Err(PoolHistoryError::TickCheckpoint.into());
        }
        let tx = timed
            .block
            .transactions()
            .into_iter()
            .find(|tx| tx.hash() == checkpoint.state.tx_hash())
            .ok_or(PoolHistoryError::TickCheckpoint)?;
        let coordinate = u32::from(checkpoint.state.index()) as usize;
        let cell = tx.outputs().get(coordinate).ok_or(PoolHistoryError::TickCheckpoint)?;
        let data = tx.outputs_data().get(coordinate).ok_or(PoolHistoryError::TickCheckpoint)?.raw_data();
        let balances = observe_balances(source, key, contracts.pool, &cell, &data).map_err(|_| PoolHistoryError::TickCheckpoint)?;
        if (balances.revision == 0) != (checkpoint.state == source.creation)
            || (balances.revision == 0 && actual != source.creation_block)
        {
            return Err(PoolHistoryError::TickCheckpoint.into());
        }
        let index = TickIndex::reconstruct(pool, balances.root, checkpoint.leaves).map_err(|_| PoolHistoryError::TickCheckpoint)?;
        Ok(Self {
            tip: checkpoint.tip,
            state: checkpoint.state,
            balances,
            index,
            network: source.network,
            pool,
            state_block: actual,
            data_hash: ckb_blake2b256(&data),
            key: key.bytes(),
        })
    }

    fn replay_from<E: From<PoolHistoryError>>(
        source: &PoolSource,
        key: &PoolKey,
        contracts: &TickContracts<'_>,
        tip: BlockRef,
        mut current: Option<Self>,
        fetch: impl FnMut(u64) -> Result<TimedBlock, E>,
    ) -> Result<Self, E> {
        let asset = key.assets[0].code_hash();
        let codes = [
            asset.clone(),
            contracts.reserve_code.clone(),
            source.state_lock.code_hash(),
            contracts.position_code.clone(),
            contracts.receipt_code.clone(),
        ];
        let deployment = if let Some(range) = &contracts.range_receipts {
            let [asset, reserve, lock, position, swap] = codes.map(|code| code.unpack());
            let funding = range.funding.as_ref().map_or(swap, |receipt| receipt.code.unpack());
            SettlementDeployment::new([asset, reserve, lock, position, funding, swap]).committed
        } else {
            let hashes = codes.iter().flat_map(|code| code.as_slice().iter().copied()).collect::<Vec<_>>();
            ckb_blake2b256(&hashes)
        };
        if key.assets[1].code_hash() != asset || key.deployment != deployment {
            return Err(PoolHistoryError::TickDeployment.into());
        }
        let pool_hash = script_hash(&source.pool_type);
        let anchor = current.as_ref().map(|prior| ReplayAnchor {
            tip: prior.tip,
            state: prior.state.clone(),
            revision: prior.balances.revision,
        });
        replay_states_from(source, tip, anchor, fetch, |state| {
            let balances = observe_balances(source, key, contracts.pool, &state.output, state.data)?;
            if balances.revision != state.revision {
                return Err(PoolHistoryError::Lineage);
            }
            let index = if let Some(prior) = current.take() {
                advance(prior, balances, &state, contracts, pool_hash, key)
            } else {
                initial_index(source, key, contracts, &state, balances)
            }
            .ok_or(PoolHistoryError::TickTransition { revision: state.revision })?;
            current = Some(Self {
                tip,
                state: state.point,
                balances,
                index,
                network: source.network,
                pool: pool_hash,
                state_block: state.block,
                data_hash: ckb_blake2b256(state.data),
                key: key.bytes(),
            });
            Ok(())
        })?;
        let mut snapshot = current.ok_or(PoolHistoryError::MissingCreation)?;
        snapshot.tip = tip;
        Ok(snapshot)
    }
}

fn initial_index(
    source: &PoolSource,
    key: &PoolKey,
    contracts: &TickContracts<'_>,
    state: &StateTransition<'_>,
    balances: PoolBalances,
) -> Option<TickIndex> {
    let pool = script_hash(&source.pool_type);
    if balances.root == [0; 32] {
        return TickIndex::reconstruct(pool, balances.root, []).ok().filter(|_| balances.liquidity == 0);
    }
    let tx = state.transaction;
    if key.fee_policy.is_some() || u32::from(state.point.index()) != 0 || tx.inputs().len() != 3 || tx.outputs().len() != 7 {
        return None;
    }
    let origin = tx.inputs().get(0)?;
    if key.genesis_script(source.pool_type.code_hash(), &origin, 0) != source.pool_type {
        return None;
    }
    let position_cell = tx.outputs().get(3)?;
    let position_type = position_cell.type_().to_opt()?;
    let position_data = tx.outputs_data().get(3)?.raw_data();
    let fields = contracts.position.decode_fields(&position_data).ok()?;
    let owner = script_hash(&position_cell.lock());
    let boundaries = [u64::from_le_bytes(field(&fields, "lower")?), u64::from_le_bytes(field(&fields, "upper")?)];
    let liquidity = u64::try_from(u128::from_le_bytes(field(&fields, "liquidity")?)).ok()?;
    let order = InitialPositionOrder { tick: balances.tick, boundaries, liquidity, maximum_principal: balances.principal };
    let plan = prepare_initial_position(pool, owner, key.spacing, balances.principal, order)?.execution;
    let position = plan.position.opening;
    if plan.balances != balances
        || position.script(contracts.position_code.clone(), &origin.previous_output()) != position_type
        || position.fields().iter().any(|(name, value)| fields.get(*name) != Some(&value.as_slice()))
    {
        return None;
    }
    let update = plan.update;
    TickIndex::reconstruct(pool, balances.root, [(boundaries[0], update.lower.after), (boundaries[1], update.upper.after)]).ok()
}

pub fn read_ticks(
    source: &PoolSource,
    key: &PoolKey,
    contracts: &TickContracts<'_>,
    tip: BlockRef,
    client: &CkbRpcClient,
) -> Result<TickSnapshot, NodeHistoryError> {
    read_at_node(source, tip, client, |fetch| TickSnapshot::replay(source, key, contracts, tip, fetch))
}

pub fn read_ticks_paginated(
    source: &PoolSource,
    key: &PoolKey,
    contracts: &TickContracts<'_>,
    tip: BlockRef,
    limits: ReplayLimits,
    client: &CkbRpcClient,
) -> Result<TickSnapshot, NodeHistoryError> {
    let snapshot =
        read_at_node(source, tip, client, |fetch| TickSnapshot::replay_paginated(source, key, contracts, tip, limits, fetch))?;
    require_live_snapshot(source, &snapshot, client)?;
    Ok(snapshot)
}

pub fn read_ticks_from_checkpoint(
    source: &PoolSource,
    key: &PoolKey,
    contracts: &TickContracts<'_>,
    tip: BlockRef,
    checkpoint: TickCheckpoint,
    client: &CkbRpcClient,
) -> Result<TickSnapshot, NodeHistoryError> {
    let snapshot = read_at_node(source, tip, client, |fetch| TickSnapshot::resume(source, key, contracts, tip, checkpoint, fetch))?;
    require_live_snapshot(source, &snapshot, client)?;
    Ok(snapshot)
}

fn require_live_snapshot(source: &PoolSource, snapshot: &TickSnapshot, client: &CkbRpcClient) -> Result<(), NodeHistoryError> {
    let tip = snapshot.tip;
    require_tip(client, tip)?;
    let response = client.get_live_cell_with_include_tx_pool(snapshot.state.clone().into(), true, false)?;
    let live = response.cell.filter(|_| response.status == "live").ok_or(PoolHistoryError::InactiveCheckpointState)?;
    let output = packed::CellOutput::from(live.output);
    if output.lock() != source.state_lock
        || output.type_().to_opt().as_ref() != Some(&source.pool_type)
        || live.data.is_none_or(|data| ckb_blake2b256(&data.content.into_bytes()) != snapshot.data_hash)
        || client.get_block_hash(snapshot.state_block.height.into())? != Some(H256::from(snapshot.state_block.hash))
    {
        return Err(PoolHistoryError::InactiveCheckpointState.into());
    }
    require_tip(client, tip)?;
    Ok(())
}

fn require_tip(client: &CkbRpcClient, tip: BlockRef) -> Result<(), NodeHistoryError> {
    let observed = client.get_tip_header()?;
    if observed.hash != H256::from(tip.hash) || observed.inner.number.value() != tip.height {
        return Err(PoolHistoryError::SnapshotChanged.into());
    }
    Ok(())
}

fn observe_balances(
    source: &PoolSource,
    key: &PoolKey,
    layout: &FixedCellContract,
    cell: &packed::CellOutput,
    data: &[u8],
) -> Result<PoolBalances, PoolHistoryError> {
    let live = key
        .inspect_candidate(source.network, &source.pool_type, &source.state_lock.code_hash(), cell, data)
        .ok_or(PoolHistoryError::InvalidState)?;
    if cell.lock() != source.state_lock {
        return Err(PoolHistoryError::InvalidState);
    }
    let balances = read_balances(layout, data).ok_or(PoolHistoryError::InvalidState)?;
    if live.revision != balances.revision {
        return Err(PoolHistoryError::Lineage);
    }
    Ok(balances)
}

fn field<const N: usize>(fields: &BTreeMap<&str, &[u8]>, name: &str) -> Option<[u8; N]> {
    (*fields.get(name)?).try_into().ok()
}

pub(super) fn read_balances(layout: &FixedCellContract, data: &[u8]) -> Option<PoolBalances> {
    let fields = layout.decode_fields(data).ok()?;
    let wide = |name| Some(u128::from_le_bytes(field(&fields, name)?));
    let price = wide("sqrt_price")?;
    let tick = u64::from_le_bytes(field(&fields, "tick_index")?);
    let liquidity = u64::try_from(wide("active_liquidity")?).ok()?;
    if !(MIN_PRICE..=MAX_PRICE).contains(&price) || tick > MAX_TICK || liquidity > MAX_AMOUNT {
        return None;
    }
    Some(PoolBalances {
        price,
        tick,
        liquidity,
        root: field(&fields, "tick_root")?,
        principal: [wide("principal_a")?, wide("principal_b")?],
        position_fees: [wide("position_fees_a")?, wide("position_fees_b")?],
        protocol_fees: [wide("protocol_fees_a")?, wide("protocol_fees_b")?],
        growth: [wide("fee_growth_a")?, wide("fee_growth_b")?],
        surplus: [wide("idle_surplus_a")?, wide("idle_surplus_b")?],
        revision: u64::from_le_bytes(field(&fields, "revision")?),
    })
}

fn advance(
    prior: TickSnapshot,
    balances: PoolBalances,
    state: &StateTransition<'_>,
    contracts: &TickContracts<'_>,
    pool: Digest,
    key: &PoolKey,
) -> Option<TickIndex> {
    let tx = state.transaction;
    let state_output = usize::try_from(u32::from(state.point.index())).ok()?;
    let companion = state_output + 3;
    let output = tx.outputs().get(companion);
    let script = output.as_ref().and_then(|cell| cell.type_().to_opt());
    if script.as_ref().is_some_and(|script| script.code_hash() == contracts.receipt_code && script.hash_type().as_slice() == [4]) {
        let output = output?;
        let data = tx.outputs_data().get(companion)?.raw_data();
        let fields = contracts.receipt.decode_fields(&data).ok()?;
        if field::<32>(&fields, "pool")? != pool || field::<32>(&fields, "owner")? != script_hash(&output.lock()) {
            return None;
        }
        let mode = u64::from_le_bytes(field(&fields, "mode")?);
        let specified = u64::from_le_bytes(field(&fields, "specified")?);
        let limit = u64::from_le_bytes(field(&fields, "limit")?);
        let price_limit = u128::from_le_bytes(field(&fields, "price_limit")?);
        if script? != receipt_script(pool, &prior.state, contracts.receipt_code.clone()) {
            return None;
        }
        let treasury = matches!(key.fee_policy, Some(PoolFeePolicy::Treasury(_)));
        let external = matches!(key.fee_policy, Some(PoolFeePolicy::ExternalTreasury(_)));
        if matches!(mode, multi_batch::MODE | multi_batch::CLAIM_MODE | multi_batch::POSITION_MODE) {
            if key.fee_policy.is_some() || !state_output.is_multiple_of(4) || price_limit != 0 {
                return None;
            }
            let own = state_output / 4;
            if state.input_index? != 3 * own {
                return None;
            }
            let tape = witness_output(tx, tx.outputs().len())??;
            let market = multi_batch::Market {
                pool,
                assets: key.assets.each_ref().map(script_hash),
                fee: key.fee,
                spacing: key.spacing,
                deployment: key.deployment,
                balances: prior.balances,
                index: prior.index,
            };
            let position_range = |slot: usize, wallet: usize| {
                let point = tx.outputs().get(slot)?;
                let claimant = tx.outputs().get(wallet)?.lock();
                let ty = point.type_().to_opt()?;
                let data = tx.outputs_data().get(slot)?.raw_data();
                let fields = contracts.position.decode_fields(&data).ok()?;
                if ty.code_hash() != contracts.position_code
                    || ty.hash_type().as_slice() != [4]
                    || point.lock() != claimant
                    || field::<32>(&fields, "owner")? != script_hash(&claimant)
                    || field::<32>(&fields, "pool")? != pool
                {
                    return None;
                }
                TickRange::new(u64::from_le_bytes(field(&fields, "lower")?), u64::from_le_bytes(field(&fields, "upper")?), key.spacing)
            };
            let replay = multi_batch::replay(
                market,
                own,
                usize::try_from(specified).ok()?,
                usize::try_from(limit).ok()?,
                &tape,
                contracts.receipt_code.unpack(),
                position_range,
            )?;
            let owners = replay.closing.len();
            let assets = replay.assets.len();
            let claims = replay.redeemed.len();
            if mode != replay.mode
                || tx.inputs().len() != 3 * replay.pools + owners * assets + claims * 3 + replay.positions + 1
                || tx.outputs().len() != 4 * replay.pools + owners * assets + claims * 3 + replay.positions + 1
                || !matching_multi_outputs(tx, 4 * replay.pools, &output.lock(), &replay)
            {
                return None;
            }
            return (replay.market.balances == balances).then_some(replay.market.index);
        }
        if mode == ordered_batch::MODE {
            let owners = usize::try_from(specified).ok()?;
            let operations = usize::try_from(limit).ok()?;
            if key.fee_policy.is_some()
                || state_output != 0
                || state.input_index? != 0
                || price_limit != 0
                || !(1..=ordered_batch::MAX_OWNERS).contains(&owners)
                || tx.inputs().len() != 4 + 2 * owners
                || tx.outputs().len() != 5 + 2 * owners
            {
                return None;
            }
            let tape = witness_output(tx, tx.outputs().len())??;
            let plan = ordered_batch::replay(pool, prior.balances, prior.index, key.fee, owners, operations, &tape)?;
            let mut seen = Vec::with_capacity(owners);
            for (index, amounts) in plan.closing.into_iter().enumerate() {
                let wallet = 4 + 2 * index;
                let lock = tx.outputs().get(wallet)?.lock();
                if (index == 0 && lock != output.lock())
                    || seen.contains(&lock)
                    || !check_wallet_outputs(tx, wallet, &lock, &key.assets, amounts)
                {
                    return None;
                }
                seen.push(lock);
            }
            return (plan.successor == balances).then_some(plan.index);
        }
        if mode == 44 || mode == 45 {
            let amounts = [specified, limit].map(u128::from);
            let paid = if mode == 44 {
                check_wallet_outputs(tx, state_output + 4, &output.lock(), &key.assets, amounts)
            } else {
                state_output == 0 && check_claim_outputs(contracts, tx, &output.lock(), key, amounts).is_some()
            };
            return (treasury
                && price_limit == 0
                && paid
                && prepare_protocol_collection(prior.balances, [specified, limit])? == balances)
                .then_some(prior.index);
        }
        if (60..=71).contains(&mode) {
            let claim = match mode {
                60..=63 => None,
                64..=67 => Some(extension_pair::ClaimOrder::Second),
                _ => Some(extension_pair::ClaimOrder::First),
            };
            let (pool_input, pool_output, tape_index) = if claim.is_some() { (3, 4, 19) } else { (0, 0, 12) };
            if !treasury || state_output != pool_output || state.input_index? != pool_input {
                return None;
            }
            let proof = witness_output(tx, tape_index)??;
            let transcript = extension_pair::Proof::parse(&proof)?;
            let first = request_from_order(mode % 4, specified, limit, price_limit, transcript.first_bps)?;
            return advance_extension_pair(prior, balances, contracts, key, tx, &output.lock(), first, &proof, transcript, claim);
        }
        let extension = (52..=59).contains(&mode);
        let claim_extension = (56..=59).contains(&mode);
        if mode > 59 || (44..48).contains(&mode) || (12..=15).contains(&mode) || (20..=23).contains(&mode) {
            return None;
        }
        let governed = (36..=39).contains(&mode);
        if governed != matches!(key.fee_policy, Some(PoolFeePolicy::Governed(_)))
            || treasury != ((40..=43).contains(&mode) || extension)
            || external != (48..=51).contains(&mode)
        {
            return None;
        }
        let witness_index = tx.inputs().len().max(tx.outputs().len()).checked_add(state_output)?;
        let proof = witness_output(tx, witness_index)??;
        let mut fee_bps = key.fee;
        let mut share_bps = 0;
        let tape = if governed || treasury || external {
            // The receipt authenticates the applied terms against the
            // policy CellDep resolved for this committed transaction.
            fee_bps = u64::from_le_bytes(proof.get(8..16)?.try_into().ok()?);
            if fee_bps > key.fee {
                return None;
            }
            if treasury || external {
                share_bps = u64::from_le_bytes(proof.get(16..24)?.try_into().ok()?);
                if !(1..=10_000).contains(&share_bps) {
                    return None;
                }
            }
            proof.get(
                if extension {
                    64
                } else if treasury || external {
                    24
                } else {
                    16
                }..,
            )?
        } else {
            proof.as_ref()
        };
        let request = request_from_order(mode % 4, specified, limit, price_limit, fee_bps)?;
        if (4..32).contains(&mode) {
            let transcript = PairProof::parse(tape, key.fee)?;
            if (mode >= 16) != transcript.second_opening.is_some()
                || (24..=27).contains(&mode) != transcript.payment.is_some()
                || (28..=31).contains(&mode) != transcript.forfeiture.is_some()
                || (8..=11).contains(&mode) != (transcript.donations != [[0; 2]; 3])
            {
                return None;
            }
            let orders = [request, transcript.second];
            let plan = if let Some(second) = transcript.second_opening {
                let opening = [transcript.opening, second];
                let plan = if let Some(payment) = transcript.payment {
                    prepare_delegated_pair(pool, prior.balances, prior.index, opening, orders, payment)?
                } else if let Some(retained) = transcript.forfeiture {
                    prepare_forfeiture_pair(pool, prior.balances, prior.index, opening, orders, retained)?
                } else {
                    prepare_two_owner_swaps(pool, prior.balances, prior.index, opening, orders)?
                };
                let first_owner = output.lock();
                let second_owner = tx.outputs().get(state_output + 6)?.lock();
                if first_owner == second_owner
                    || !check_wallet_outputs(tx, state_output + 4, &first_owner, &key.assets, plan.first_closing?)
                    || !check_wallet_outputs(tx, state_output + 6, &second_owner, &key.assets, plan.closing)
                {
                    return None;
                }
                plan
            } else {
                prepare_swap_pair(pool, prior.balances, prior.index, transcript.opening, orders, transcript.donations)?
            };
            let expected = PairProof::parse(&plan.proof, key.fee)?;
            let matches = transcript.first_tick == expected.first_tick
                && transcript.tapes.into_iter().zip(expected.tapes).all(|(actual, expected)| same_swap_proof(actual, expected));
            return (plan.successor == balances && matches).then_some(plan.index);
        }
        let plan = prepare_treasury_swap(pool, prior.balances, prior.index, request, share_bps, external)?;
        if extension
            && (state_output != if claim_extension { 4 } else { 0 }
                || check_extension_output(contracts, tx, pool, key, &proof, plan.input, claim_extension).is_none())
        {
            return None;
        }
        return (plan.successor == balances && same_swap_proof(tape, &plan.proof)).then_some(plan.index);
    }
    if balances.protocol_fees != prior.balances.protocol_fees {
        return None;
    }
    if let Some(range) = &contracts.range_receipts
        && tx
            .outputs()
            .get(companion + 1)
            .and_then(|cell| cell.type_().to_opt())
            .is_some_and(|script| script.code_hash() == contracts.receipt_code && script.hash_type().as_slice() == [4])
        && script.as_ref().is_some_and(|script| script.code_hash() == contracts.position_code && script.hash_type().as_slice() == [4])
    {
        return advance_range_swap(prior, balances, state, contracts, range, key);
    }
    if balances.root == prior.balances.root {
        return (balances.tick == prior.balances.tick
            && balances.price == prior.balances.price
            && balances.liquidity == prior.balances.liquidity)
            .then_some(prior.index);
    }

    let script = script?;
    if script.code_hash() != contracts.position_code || script.hash_type().as_slice() != [4] {
        return None;
    }
    let data = tx.outputs_data().get(companion)?.raw_data();
    let fields = contracts.position.decode_fields(&data).ok()?;
    let opening = PositionOpening {
        pool: field(&fields, "pool")?,
        owner: field(&fields, "owner")?,
        boundaries: [u64::from_le_bytes(field(&fields, "lower")?), u64::from_le_bytes(field(&fields, "upper")?)],
        liquidity: u64::try_from(u128::from_le_bytes(field(&fields, "liquidity")?)).ok()?,
    };
    if opening.pool != pool || opening.owner != script_hash(&output?.lock()) || opening.liquidity > MAX_AMOUNT {
        return None;
    }
    let position = TickRange::new(opening.boundaries[0], opening.boundaries[1], key.spacing)?;
    let compact = prior.balances.root == [0; 32]
        && prior.balances.principal == [0; 2]
        && prior.balances.growth == [0; 2]
        && script == opening.script(contracts.position_code.clone(), &prior.state);
    let proof = if compact { None } else { Some(witness_output(tx, state.input_index?)??) };
    let (funding, amount) = match &proof {
        None => (FundingChange::Add, opening.liquidity),
        Some(bytes) => funding_amount(bytes)?,
    };
    let update = prior.index.range_liquidity_update(RangeLiquidityChange {
        range: position,
        current: prior.balances.tick,
        amount,
        funding,
        active_before: prior.balances.liquidity,
        growth: prior.balances.growth,
    })?;
    if balances.root != update.next_root
        || balances.liquidity != update.active_after
        || balances.tick != prior.balances.tick
        || balances.price != prior.balances.price
        || balances.growth != prior.balances.growth
        || proof.is_some_and(|proof| proof.as_ref() != update.position_funding_proof())
    {
        return None;
    }
    prior.index.apply_range_update(&update)
}

fn advance_range_swap(
    prior: TickSnapshot,
    successor: PoolBalances,
    state: &StateTransition<'_>,
    contracts: &TickContracts<'_>,
    range: &RangeReceiptContracts<'_>,
    key: &PoolKey,
) -> Option<TickIndex> {
    let pool = prior.pool;
    let state_output = usize::try_from(u32::from(state.point.index())).ok()?;
    let tx = state.transaction;
    let data = |offset| Some(tx.outputs_data().get(state_output + offset)?.raw_data());
    let swap_output = tx.outputs().get(state_output + 4)?;
    let owner = script_hash(&swap_output.lock());
    if swap_output.type_().to_opt()? != receipt_script(pool, &prior.state, contracts.receipt_code.clone()) {
        return None;
    }
    let swap_data = data(4)?;
    let swap = range.swap?.decode_fields(&swap_data).ok()?;
    let swap_code = field::<32>(&swap, "swap_code")?;
    let funding_base = field::<32>(&swap, "funding_base")?;
    if field::<32>(&swap, "pool")? != pool
        || field::<32>(&swap, "owner")? != owner
        || swap_code != contracts.receipt_code.as_slice()
        || key.deployment != ckb_blake2b256(&[funding_base, swap_code].concat())
    {
        return None;
    }
    if let Some(funding) = &range.funding {
        let output = tx.outputs().get(state_output + 5)?;
        let funding_data = data(5)?;
        let fields = funding.layout.decode_fields(&funding_data).ok()?;
        let base = field::<32>(&fields, "deployment_base")?;
        if script_hash(&output.lock()) != owner
            || output.type_().to_opt()? != receipt_script(pool, &prior.state, funding.code.clone())
            || field::<32>(&fields, "pool")? != pool
            || field::<32>(&fields, "owner")? != owner
            || u64::from_le_bytes(field(&fields, "mode")?) != 16
            || funding_base != ckb_blake2b256(&[base.as_slice(), funding.code.as_slice()].concat())
        {
            return None;
        }
    }
    let position_output = tx.outputs().get(state_output + 3)?;
    let position_data = data(3)?;
    let position = contracts.position.decode_fields(&position_data).ok()?;
    if field::<32>(&position, "pool")? != pool
        || field::<32>(&position, "owner")? != owner
        || script_hash(&position_output.lock()) != owner
    {
        return None;
    }
    let span =
        TickRange::new(u64::from_le_bytes(field(&position, "lower")?), u64::from_le_bytes(field(&position, "upper")?), key.spacing)?;
    let witness_index = tx.inputs().len().max(tx.outputs().len()).checked_add(state_output)?;
    let proof = witness_output(tx, witness_index)??;
    let mode = u64::from_le_bytes(field(&swap, "mode")?);
    if (20..=23).contains(&mode)
        && (state.input_index != Some(4)
            || state_output != 4
            || tx.inputs().len() != 9
            || tx.outputs().len() != 12 + usize::from(range.funding.is_some()))
    {
        return None;
    }
    let tape = RangeTape::parse(&proof, mode, key.fee)?;
    if !tape.matches_position_balance(position_data.get(80..)?) {
        return None;
    }
    let (opening, index) = if let Some(withdrawal) = tape.withdrawal {
        replay_range_funding(prior.balances, prior.index, span, FundingChange::Remove, tape.withdrawn, withdrawal)?
    } else {
        (prior.balances, prior.index)
    };
    let swap = prepare_swap(pool, opening, index, tape.request)?;
    if !tape.matches_midpoint(swap.successor) || !same_swap_proof(tape.swaps, &swap.proof) {
        return None;
    }
    let (closing, index) = replay_range_funding(swap.successor, swap.index, span, FundingChange::Add, tape.added, tape.deposit)?;
    (closing == successor).then_some(index)
}

fn check_wallet_outputs(
    tx: &TransactionView,
    index: usize,
    owner: &packed::Script,
    assets: &[packed::Script; 2],
    amounts: [u128; 2],
) -> bool {
    (0..2).all(|asset| wallet_asset_output(tx, index + asset, owner, &assets[asset], amounts[asset]))
}

fn matching_multi_outputs(
    transaction: &TransactionView,
    start: usize,
    sponsor: &packed::Script,
    replay: &multi_batch::Replay,
) -> bool {
    let mut seen = Vec::with_capacity(replay.closing.len());
    for (index, wallet) in replay.closing.iter().enumerate() {
        let slot = start + index * replay.assets.len();
        let Some(first) = transaction.outputs().get(slot) else { return false };
        let owner = first.lock();
        if (index == 0 && owner != *sponsor) || seen.contains(&owner) {
            return false;
        }
        for (asset, (&identity, amount)) in replay.assets.iter().zip(wallet).enumerate() {
            let Some(output) = transaction.outputs().get(slot + asset) else { return false };
            let Some(data) = transaction.outputs_data().get(slot + asset) else { return false };
            let matches = if *amount == 0 {
                output.type_().is_none() && data.raw_data().is_empty()
            } else {
                output.type_().to_opt().is_some_and(|ty| script_hash(&ty) == identity)
                    && data.raw_data().as_ref() == amount.to_le_bytes()
            };
            if output.lock() != owner || !matches {
                return false;
            }
        }
        seen.push(owner);
    }
    true
}

fn wallet_asset_output(tx: &TransactionView, index: usize, owner: &packed::Script, asset: &packed::Script, amount: u128) -> bool {
    let Some(output) = tx.outputs().get(index) else { return false };
    let Some(data) = tx.outputs_data().get(index) else { return false };
    if output.lock() != *owner {
        return false;
    }
    if amount == 0 {
        output.type_().is_none() && data.raw_data().is_empty()
    } else {
        output.type_().to_opt().as_ref() == Some(asset) && data.raw_data().as_ref() == amount.to_le_bytes()
    }
}

#[allow(clippy::too_many_arguments)]
fn advance_extension_pair(
    prior: TickSnapshot,
    balances: PoolBalances,
    contracts: &TickContracts<'_>,
    key: &PoolKey,
    tx: &TransactionView,
    first_owner: &packed::Script,
    first: super::concentrated_swaps::Request,
    proof: &[u8],
    transcript: extension_pair::Proof<'_>,
    claim: Option<extension_pair::ClaimOrder>,
) -> Option<TickIndex> {
    let code = contracts.extension_code.as_ref()?;
    let second = transcript.orders.second;
    let (inputs, outputs, pool_slot, vault_slot) = if claim.is_some() { (12, 15, 4, 11) } else { (11, 12, 0, 8) };
    let vault = tx.outputs().get(vault_slot)?.type_().to_opt()?;
    let data = tx.outputs_data().get(vault_slot)?.raw_data();
    let pool = script_hash(&tx.outputs().get(pool_slot)?.type_().to_opt()?);
    if tx.inputs().len() != inputs
        || tx.outputs().len() != outputs
        || first.fee_bps > key.fee
        || second.fee_bps > key.fee
        || !matches_script(&vault, code, &pool)
        || data.len() != 280
        || data[..32] != pool
        || data[32..64] != key.network
        || data[64..96] != script_hash(&key.assets[0])
        || data[96..128] != script_hash(&key.assets[1])
    {
        return None;
    }
    let word = |offset| Some(u64::from_le_bytes(data.get(offset..offset + 8)?.try_into().ok()?));
    let wide = |offset| Some(u128::from_le_bytes(data.get(offset..offset + 16)?.try_into().ok()?));
    let vault_balances = [wide(248)?, wide(264)?];
    let terms = extension_pair::Terms {
        revision: transcript.revision,
        share_bps: transcript.share_bps,
        opening_vault: transcript.vault_opening(vault_balances, first)?,
        charge_cap: u128::from(word(224)?),
        rebate_cap: u128::from(word(232)?),
    };
    let openings = [transcript.orders.opening, transcript.orders.second_opening?];
    let [(first_adjustment, first_cap), (second_adjustment, second_cap)] = transcript.adjustments;
    let orders = [
        extension_pair::Order { request: first, opening: openings[0], maximum_debit: first_cap, adjustment: first_adjustment },
        extension_pair::Order { request: second, opening: openings[1], maximum_debit: second_cap, adjustment: second_adjustment },
    ];
    let (plan, paid) = if let Some(claim) = claim {
        let claim_slot = claim.index();
        let wallet_slot = 1 - claim_slot;
        let owner = tx.outputs().get(2)?.lock();
        let wallet_owner = tx.outputs().get(8)?.lock();
        if owner == wallet_owner || first_owner != (if claim_slot == 0 { &owner } else { &wallet_owner }) {
            return None;
        }
        let sold = usize::from(orders[claim_slot].request.direction == Direction::BToA);
        let (adjustment, cap) = transcript.adjustments[claim_slot];
        let debit = super::swap_fees::constant_product_extension_settlement(u128::from(transcript.gross[claim_slot]), cap, adjustment)
            .ok()?
            .upfront_debit;
        let claim_data = tx.outputs_data().get(0)?.raw_data();
        let closing_backing = u128::from_le_bytes(claim_data.get(64..80)?.try_into().ok()?);
        let backing = closing_backing.checked_add(debit)?;
        let plan = extension_pair::prepare_mixed(pool, prior.balances, prior.index, orders, terms, claim, backing)?;
        let closing = plan.claim.as_ref()?;
        let paid = check_wallet_outputs(tx, 8, &wallet_owner, &key.assets, plan.wallets[wallet_slot])
            && wallet_asset_output(tx, 2, &owner, &key.assets[1 - sold], plan.wallets[claim_slot][1 - sold])
            && wallet_asset_output(tx, 10, &owner, &key.assets[sold], closing.rebate)
            && check_mixed_claim_output(tx, contracts, key, closing, &owner, sold).is_some();
        (plan, paid)
    } else {
        let second_owner = tx.outputs().get(6)?.lock();
        let plan = extension_pair::prepare(pool, prior.balances, prior.index, orders, terms)?;
        let paid = *first_owner != second_owner
            && check_wallet_outputs(tx, 4, first_owner, &key.assets, plan.wallets[0])
            && check_wallet_outputs(tx, 6, &second_owner, &key.assets, plan.wallets[1]);
        (plan, paid)
    };
    let expected = extension_pair::Proof::parse(&plan.proof)?;
    (plan.successor == balances
        && plan.vault == vault_balances
        && plan.proof[..extension_pair::HEADER_BYTES] == proof[..extension_pair::HEADER_BYTES]
        && transcript.orders.tapes.into_iter().zip(expected.orders.tapes).all(|(actual, expected)| same_swap_proof(actual, expected))
        && paid)
        .then_some(plan.index)
}

fn check_mixed_claim_output(
    tx: &TransactionView,
    contracts: &TickContracts<'_>,
    key: &PoolKey,
    closing: &extension_pair::ClaimClosing,
    owner: &packed::Script,
    sold: usize,
) -> Option<()> {
    let code = contracts.range_claim_code.as_ref()?;
    let vault = tx.outputs().get(0)?;
    let vault_type = vault.type_().to_opt()?;
    let vault_hash = script_hash(&vault_type);
    let reserve = tx.outputs().get(1)?;
    let state = tx.outputs_data().get(0)?.raw_data();
    let backing = tx.outputs_data().get(1)?.raw_data();
    let change = tx.outputs().get(3)?;
    let change_data = tx.outputs_data().get(3)?.raw_data();
    let asset = &key.assets[sold];
    let state_code = tx.outputs().get(4)?.lock().code_hash();
    if vault_type.code_hash() != *code
        || vault_type.hash_type().as_slice() != [4]
        || !matches_script(&vault.lock(), &state_code, &vault_hash)
        || state.len() != 88
        || state[..32] != key.network
        || state[32..64] != script_hash(asset)
        || state[64..80] != closing.backing.to_le_bytes()
        || backing.len() != 112
        || backing[..16] != closing.backing.to_le_bytes()
        || backing[16..48] != vault_hash
        || backing[48..80] != script_hash(&vault.lock())
        || backing[80..112] != script_hash(asset)
        || reserve.type_().to_opt().as_ref() != Some(asset)
        || !matches_script(&reserve.lock(), &contracts.reserve_code, &ckb_blake2b256(&backing[16..]))
        || change.lock() != *owner
    {
        return None;
    }
    (if closing.ticket == 0 {
        change.type_().is_none() && change_data.is_empty()
    } else {
        matches_script(&change.type_().to_opt()?, code, &vault_hash) && change_data.as_ref() == closing.ticket.to_le_bytes()
    })
    .then_some(())
}

fn check_extension_output(
    contracts: &TickContracts<'_>,
    tx: &TransactionView,
    pool: Digest,
    key: &PoolKey,
    proof: &[u8],
    gross: u64,
    claims: bool,
) -> Option<()> {
    let (input_count, output_count, vault_output) = if claims { (10, 13, 9) } else { (8, 10, 6) };
    let code = contracts.extension_code.as_ref()?;
    let vault = tx.outputs().get(vault_output)?.type_().to_opt()?;
    let data = tx.outputs_data().get(vault_output)?.raw_data();
    if tx.inputs().len() != input_count
        || tx.outputs().len() != output_count
        || !matches_script(&vault, code, &pool)
        || data.len() != 280
        || data[..32] != pool
        || data[32..64] != key.network
        || data[64..96] != script_hash(&key.assets[0])
        || data[96..128] != script_hash(&key.assets[1])
        || proof.get(24..32)? != b"CSEXT1\0\0"
        || proof.get(56..64)? != gross.to_le_bytes()
    {
        return None;
    }
    Some(())
}

// The executing Claim code is pinned by the receipt deployment. Replay
// checks its committed outputs and leaves the pool tick index unchanged.
fn check_claim_outputs(
    contracts: &TickContracts<'_>,
    tx: &TransactionView,
    owner: &packed::Script,
    key: &PoolKey,
    amounts: [u128; 2],
) -> Option<()> {
    let code = contracts.fee_claim_code.as_ref()?;
    let count = amounts.iter().filter(|amount| **amount > 0).count();
    if count == 0 || tx.inputs().len() != 4 + count * 2 || tx.outputs().len() != 5 + count * 3 {
        return None;
    }
    let state_code = tx.outputs().get(0)?.lock().code_hash();
    for (lane, (asset, amount)) in key.assets.iter().zip(amounts).filter(|(_, amount)| *amount != 0).enumerate() {
        let vault_index = 4 + lane * 2;
        let vault = tx.outputs().get(vault_index)?;
        let reserve = tx.outputs().get(vault_index + 1)?;
        let ticket_index = 4 + count * 2 + lane;
        let ticket = tx.outputs().get(ticket_index)?;
        let vault_type = vault.type_().to_opt()?;
        let ticket_type = ticket.type_().to_opt()?;
        let custody = script_hash(&vault_type);
        let asset_hash = script_hash(asset);
        let vault_data = tx.outputs_data().get(vault_index)?.raw_data();
        let reserve_data = tx.outputs_data().get(vault_index + 1)?.raw_data();
        let ticket_data = tx.outputs_data().get(ticket_index)?.raw_data();
        if !matches_script(&vault.lock(), &state_code, &custody)
            || vault_type.code_hash() != *code
            || vault_type.hash_type().as_slice() != [4]
            || vault_type.args().raw_data().len() != 32
            || vault_data.len() != 88
            || vault_data[..32] != key.network
            || vault_data[32..64] != asset_hash
            || u128::from_le_bytes(vault_data[64..80].try_into().ok()?) < amount
            || reserve.type_().to_opt().as_ref() != Some(asset)
            || reserve_data.len() != 112
            || reserve_data[..16] != vault_data[64..80]
            || reserve_data[16..48] != custody
            || reserve_data[48..80] != script_hash(&vault.lock())
            || reserve_data[80..112] != asset_hash
            || !matches_script(&reserve.lock(), &contracts.reserve_code, &ckb_blake2b256(&reserve_data[16..]))
            || !matches_script(&ticket_type, code, &custody)
            || ticket.lock() != *owner
            || ticket_data.as_ref() != amount.to_le_bytes()
        {
            return None;
        }
    }
    Some(())
}

fn matches_script(script: &packed::Script, code: &packed::Byte32, args: &Digest) -> bool {
    script.code_hash() == *code && script.hash_type().as_slice() == [4] && script.args().raw_data().as_ref() == args
}

fn witness_output(tx: &TransactionView, index: usize) -> Option<Option<Bytes>> {
    let raw = tx.witnesses().get(index)?.raw_data();
    let witness = packed::WitnessArgs::from_slice(&raw).ok()?;
    Some(witness.output_type().to_opt().map(|value| value.raw_data()))
}

fn funding_amount(proof: &[u8]) -> Option<(FundingChange, u64)> {
    if proof.len() != FUNDING_PROOF_BYTES {
        return None;
    }
    let before = u128::from_le_bytes(proof[..size_of::<u128>()].try_into().ok()?);
    let after = u128::from_le_bytes(proof[TICK_BYTES..TICK_BYTES + size_of::<u128>()].try_into().ok()?);
    let direction = if after > before { FundingChange::Add } else { FundingChange::Remove };
    Some((direction, u64::try_from(after.abs_diff(before)).ok()?))
}

fn same_swap_proof(proof: &[u8], expected: &[u8]) -> bool {
    const CANDIDATE_OFFSET: usize = size_of::<u64>() + OPENING_BYTES;
    const CANDIDATE_SIGN: usize = CANDIDATE_OFFSET + 2 * size_of::<u128>();
    const ROOT_OFFSET: usize = CANDIDATE_OFFSET + OPENING_BYTES;
    if proof.len() != expected.len() {
        return false;
    }
    proof.chunks_exact(STEP_BYTES).zip(expected.chunks_exact(STEP_BYTES)).all(|(actual, step)| {
        // The receipt checks only the sign byte of an absent candidate.
        let absent = step[..size_of::<u64>()] == (MAX_TICK + 1).to_le_bytes();
        actual == step
            || (absent
                && actual[..CANDIDATE_OFFSET] == step[..CANDIDATE_OFFSET]
                && actual[CANDIDATE_SIGN] <= 1
                && actual[ROOT_OFFSET..] == step[ROOT_OFFSET..])
    })
}
