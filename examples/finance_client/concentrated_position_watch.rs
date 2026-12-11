//! Observe exact concentrated Positions across selected block tips.

use super::{
    cell_index::{BlockRef, CellIndex, Filter, Hash, IndexError, IndexedCell, SyncError},
    concentrated_pool::{script_hash, PositionCell},
};
use cellscript::CompileMetadata;
use ckb_types::{core::BlockView, packed::Script};
use std::collections::{btree_map::Entry, BTreeMap};

#[derive(Debug, Eq, PartialEq)]
pub enum WatchError {
    InvalidPositionScript,
    Index(IndexError),
    NoTip,
    MultipleLiveCells,
    InvalidPosition,
}

#[derive(Debug, Eq, PartialEq)]
pub struct PositionUpdate {
    pub previous_tip: Option<BlockRef>,
    pub tip: BlockRef,
    pub previous_tip_retained: bool,
    pub previous: Option<IndexedCell>,
    pub current: Option<IndexedCell>,
}

pub struct PositionWatch {
    index: CellIndex,
    position: Script,
    pool: Hash,
    last: Option<(BlockRef, Option<IndexedCell>)>,
}

impl PositionWatch {
    pub fn new(network: Hash, position: Script, pool: Hash, rollback_depth: usize) -> Result<Self, WatchError> {
        let filter = Filter::TypeHash(position_id(&position)?);
        let index = CellIndex::new(network, vec![filter], rollback_depth).map_err(WatchError::Index)?;
        Ok(Self { index, position, pool, last: None })
    }

    pub fn sync_to<E>(
        &mut self,
        tip: BlockRef,
        fetch_limit: usize,
        fetch: impl FnMut(Hash) -> Result<Option<BlockView>, E>,
    ) -> Result<(), SyncError<E>> {
        self.index.sync_to(tip, fetch_limit, fetch)
    }

    /// Compare observed state at the selected and previously polled tips.
    /// A caller can compare the full records, including the creation block,
    /// when identical signed transaction bytes are re-included.
    pub fn update(&mut self, metadata: &CompileMetadata) -> Result<PositionUpdate, WatchError> {
        let tip = self.index.tip().ok_or(WatchError::NoTip)?;
        let mut live = self.index.cells();
        let current = live.next();
        if live.next().is_some() {
            return Err(WatchError::MultipleLiveCells);
        }
        check_observation(metadata, &self.position, self.pool, current)?;
        let current = current.cloned();
        let previous_tip = self.last.as_ref().map(|(tip, _)| *tip);
        let previous_tip_retained = previous_tip.is_some_and(|tip| self.index.retains(tip));
        let previous = self.last.replace((tip, current.clone())).and_then(|(_, state)| state);
        Ok(PositionUpdate { previous_tip, tip, previous_tip_retained, previous, current })
    }
}

fn position_id(position: &Script) -> Result<Hash, WatchError> {
    if u8::from(position.hash_type()) != 4 || position.args().raw_data().len() != 32 {
        return Err(WatchError::InvalidPositionScript);
    }
    Ok(script_hash(position))
}

fn check_observation(metadata: &CompileMetadata, script: &Script, pool: Hash, cell: Option<&IndexedCell>) -> Result<(), WatchError> {
    if let Some(cell) = cell
        && PositionCell::read(metadata, &cell.output, &cell.data, script, pool).is_none()
    {
        return Err(WatchError::InvalidPosition);
    }
    Ok(())
}

pub const MAX_WATCHED_POSITIONS: usize = 64;
pub const MAX_POSITION_SUBSCRIBERS: usize = 64;

#[derive(Debug, Eq, PartialEq)]
pub enum SubscriptionError {
    EmptyScope,
    PositionLimit,
    SubscriberLimit,
    DuplicatePosition(Hash),
    DuplicateSubscriber(u64),
    PositionOutsideScope(Hash),
    Watch { position: Hash, error: WatchError },
    Index(IndexError),
}

#[derive(Debug, Eq, PartialEq)]
pub enum PositionPollError<E> {
    Sync(SyncError<E>),
    Watch { position: Hash, error: WatchError },
}

#[derive(Debug, Eq, PartialEq)]
pub struct PositionNotification {
    pub subscriber: u64,
    pub position: Hash,
    pub initial: bool,
    pub previous: Option<IndexedCell>,
    pub current: Option<IndexedCell>,
}

/// One snapshot comparison at an application-selected block tip.
#[derive(Debug, Eq, PartialEq)]
pub struct PositionNotificationsV1 {
    pub previous_tip: Option<BlockRef>,
    pub tip: BlockRef,
    pub common_ancestor: Option<BlockRef>,
    pub notifications: Vec<PositionNotification>,
}

struct Subscriber {
    position: Hash,
    observed: bool,
}

/// One shared index for an exact set of Position Types, with local subscriptions.
pub struct PositionSubscriptions<'metadata> {
    index: CellIndex,
    metadata: &'metadata CompileMetadata,
    positions: BTreeMap<Hash, (Script, Hash)>,
    subscribers: BTreeMap<u64, Subscriber>,
    last: BTreeMap<Hash, IndexedCell>,
}

impl<'metadata> PositionSubscriptions<'metadata> {
    pub fn new(
        network: Hash,
        metadata: &'metadata CompileMetadata,
        positions: impl IntoIterator<Item = (Script, Hash)>,
        rollback_depth: usize,
    ) -> Result<Self, SubscriptionError> {
        let mut scope = BTreeMap::new();
        for (script, pool) in positions {
            if scope.len() == MAX_WATCHED_POSITIONS {
                return Err(SubscriptionError::PositionLimit);
            }
            let position = position_id(&script).map_err(|error| SubscriptionError::Watch { position: script_hash(&script), error })?;
            match scope.entry(position) {
                Entry::Occupied(_) => return Err(SubscriptionError::DuplicatePosition(position)),
                Entry::Vacant(entry) => entry.insert((script, pool)),
            };
        }
        if scope.is_empty() {
            return Err(SubscriptionError::EmptyScope);
        }
        let filters = scope.keys().copied().map(Filter::TypeHash).collect();
        let index = CellIndex::new(network, filters, rollback_depth).map_err(SubscriptionError::Index)?;
        Ok(Self { index, metadata, positions: scope, subscribers: BTreeMap::new(), last: BTreeMap::new() })
    }

    pub fn subscribe(&mut self, subscriber: u64, position: Hash) -> Result<(), SubscriptionError> {
        if !self.positions.contains_key(&position) {
            return Err(SubscriptionError::PositionOutsideScope(position));
        }
        if self.subscribers.contains_key(&subscriber) {
            return Err(SubscriptionError::DuplicateSubscriber(subscriber));
        }
        if self.subscribers.len() == MAX_POSITION_SUBSCRIBERS {
            return Err(SubscriptionError::SubscriberLimit);
        }
        self.subscribers.insert(subscriber, Subscriber { position, observed: false });
        Ok(())
    }

    pub fn unsubscribe(&mut self, subscriber: u64) -> bool {
        self.subscribers.remove(&subscriber).is_some()
    }

    /// Return an initial snapshot and subsequent changes in subscriber ID order.
    /// Report a reorganisation to every subscriber, even for unchanged Cells.
    pub fn poll<E>(
        &mut self,
        tip: BlockRef,
        fetch_limit: usize,
        fetch: impl FnMut(Hash) -> Result<Option<BlockView>, E>,
    ) -> Result<PositionNotificationsV1, PositionPollError<E>> {
        let previous_tip = self.index.tip();
        let candidate = self.index.stage_sync(tip, fetch_limit, fetch).map_err(PositionPollError::Sync)?;
        let (index, common_ancestor) = candidate.as_ref().map_or((&self.index, previous_tip), |(index, ancestor)| (index, *ancestor));
        let reorganized = previous_tip.is_some() && previous_tip != common_ancestor;
        let mut current = BTreeMap::new();
        for cell in index.cells() {
            // The exact Type filters above admit only scoped Type hashes.
            let position = script_hash(&cell.output.type_().to_opt().expect("indexed by Type hash"));
            if current.insert(position, cell).is_some() {
                return Err(PositionPollError::Watch { position, error: WatchError::MultipleLiveCells });
            }
        }
        for (&position, &cell) in &current {
            let (script, pool) = &self.positions[&position];
            check_observation(self.metadata, script, *pool, Some(cell))
                .map_err(|error| PositionPollError::Watch { position, error })?;
        }

        let notifications = self
            .subscribers
            .iter_mut()
            .filter_map(|(&subscriber, state)| {
                let initial = !state.observed;
                state.observed = true;
                let previous = self.last.get(&state.position).filter(|_| !initial);
                let current = current.get(&state.position).copied();
                (initial || reorganized || previous != current).then(|| PositionNotification {
                    subscriber,
                    position: state.position,
                    initial,
                    previous: previous.cloned(),
                    current: current.cloned(),
                })
            })
            .collect();
        self.last = current.into_iter().map(|(position, cell)| (position, cell.clone())).collect();
        if let Some((index, _)) = candidate {
            self.index = index;
        }
        Ok(PositionNotificationsV1 { previous_tip, tip, common_ancestor, notifications })
    }
}
