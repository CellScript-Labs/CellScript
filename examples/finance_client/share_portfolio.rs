//! Read-only holdings and subscription deltas for ordinary constant-product LP shares.

use super::{
    cell_index::{BlockRef, CellIndex, Filter, Hash, IndexError, SyncError},
    cell_index_rpc::sync_node_tip,
};
use cellscript::ckb_blake2b256;
use ckb_sdk::rpc::{CkbRpcClient, RpcError};
use ckb_types::{
    core::BlockView,
    packed::{OutPoint, Script},
    prelude::*,
};
use std::collections::BTreeMap;

const MAX_HOLDINGS: usize = 256;
const MAX_SHARES: u128 = 1_000_000_000_000;

pub struct ShareScope {
    pub network: Hash,
    pub share_type: Script,
    pub pool_type_hash: Hash,
    pub controller_code: Hash,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShareHolding {
    pub out_point: OutPoint,
    pub created_in: BlockRef,
    pub amount: u128,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShareSnapshot {
    pub network: Hash,
    pub tip: BlockRef,
    pub share_type_hash: Hash,
    pub owner: Script,
    pub total: u128,
    pub holdings: BTreeMap<OutPoint, ShareHolding>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum ShareError {
    InvalidScope,
    Index(IndexError),
    NoTip,
    InvalidShare(OutPoint),
    HoldingLimit,
    AmountOverflow,
}

pub struct SharePortfolio {
    scope: ShareScope,
    share_type_hash: Hash,
    index: CellIndex,
}

impl SharePortfolio {
    pub fn new(scope: ShareScope, rollback_depth: usize) -> Result<Self, ShareError> {
        let tail = [scope.pool_type_hash, scope.controller_code].concat();
        if u8::from(scope.share_type.hash_type()) != 4 || scope.share_type.args().raw_data().as_ref() != ckb_blake2b256(&tail) {
            return Err(ShareError::InvalidScope);
        }
        let share_type_hash = scope.share_type.calc_script_hash().unpack();
        let index =
            CellIndex::new(scope.network, vec![Filter::TypeHash(share_type_hash)], rollback_depth).map_err(ShareError::Index)?;
        Ok(Self { scope, share_type_hash, index })
    }

    pub fn sync_from_node(&mut self, client: &CkbRpcClient, fetch_limit: usize) -> Result<BlockRef, SyncError<RpcError>> {
        sync_node_tip(&mut self.index, client, fetch_limit)
    }

    pub fn sync_to<E>(
        &mut self,
        tip: BlockRef,
        fetch_limit: usize,
        fetch: impl FnMut(Hash) -> Result<Option<BlockView>, E>,
    ) -> Result<(), SyncError<E>> {
        self.index.sync_to(tip, fetch_limit, fetch)
    }

    pub fn snapshot(&self, owner: &Script) -> Result<ShareSnapshot, ShareError> {
        let tip = self.index.tip().ok_or(ShareError::NoTip)?;
        let mut holdings = BTreeMap::new();
        let mut total = 0u128;
        for cell in self.index.cells().filter(|cell| cell.output.lock() == *owner) {
            let invalid = || ShareError::InvalidShare(cell.out_point.clone());
            if cell.output.type_().to_opt().as_ref() != Some(&self.scope.share_type)
                || cell.data.len() != 80
                || cell.data[16..48] != self.scope.pool_type_hash
                || cell.data[48..] != self.scope.controller_code
            {
                return Err(invalid());
            }
            let amount = u128::from_le_bytes(cell.data[..16].try_into().expect("checked LP field width"));
            if amount > MAX_SHARES {
                return Err(invalid());
            }
            if holdings.len() == MAX_HOLDINGS {
                return Err(ShareError::HoldingLimit);
            }
            total = total.checked_add(amount).ok_or(ShareError::AmountOverflow)?;
            holdings.insert(
                cell.out_point.clone(),
                ShareHolding { out_point: cell.out_point.clone(), created_in: cell.created_in, amount },
            );
        }
        Ok(ShareSnapshot {
            network: self.scope.network,
            tip,
            share_type_hash: self.share_type_hash,
            owner: owner.clone(),
            total,
            holdings,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Continuity {
    Initial,
    SameTip,
    Descendant,
    PreviousTipUnavailable,
}

#[derive(Debug, Eq, PartialEq)]
pub struct ShareUpdate {
    pub previous_tip: Option<BlockRef>,
    pub tip: BlockRef,
    pub continuity: Continuity,
    pub total: u128,
    pub added: Vec<ShareHolding>,
    pub removed: Vec<ShareHolding>,
}

pub struct ShareSubscription {
    owner: Script,
    current: Option<ShareSnapshot>,
}

impl ShareSubscription {
    pub fn new(owner: Script) -> Self {
        Self { owner, current: None }
    }

    pub fn update(&mut self, portfolio: &SharePortfolio) -> Result<ShareUpdate, ShareError> {
        let next = portfolio.snapshot(&self.owner)?;
        let previous = self.current.as_ref();
        if previous.is_some_and(|snapshot| snapshot.network != next.network || snapshot.share_type_hash != next.share_type_hash) {
            return Err(ShareError::InvalidScope);
        }
        let previous_tip = previous.map(|snapshot| snapshot.tip);
        let continuity = match previous_tip {
            None => Continuity::Initial,
            Some(tip) if tip == next.tip => Continuity::SameTip,
            Some(tip) if portfolio.index.retains(tip) => Continuity::Descendant,
            Some(_) => Continuity::PreviousTipUnavailable,
        };
        let added = next
            .holdings
            .values()
            .filter(|holding| previous.and_then(|snapshot| snapshot.holdings.get(&holding.out_point)) != Some(*holding))
            .cloned()
            .collect();
        let removed = previous
            .into_iter()
            .flat_map(|snapshot| snapshot.holdings.values())
            .filter(|holding| next.holdings.get(&holding.out_point) != Some(*holding))
            .cloned()
            .collect();
        let update = ShareUpdate { previous_tip, tip: next.tip, continuity, total: next.total, added, removed };
        self.current = Some(next);
        Ok(update)
    }
}
