//! Reconstruct the sparse index committed by an observed pool state.

use super::{
    concentrated_positions::{growth_after_crossing, FundingChange, TickRange, MAX_AMOUNT, MAX_TICK},
    concentrated_swaps,
};
use cellscript::ckb_blake2b256;
use std::{collections::BTreeMap, ops::Bound};

const LEVELS: usize = 14;
pub const TICK_BYTES: usize = 65;
const PATH_BYTES: usize = LEVELS * 32;
pub const OPENING_BYTES: usize = TICK_BYTES + PATH_BYTES;
const UPDATE_BYTES: usize = 2 * TICK_BYTES + PATH_BYTES;
pub const FUNDING_PROOF_BYTES: usize = 2 * UPDATE_BYTES + 32;
const EMPTY: Digest = [0; 32];
type Digest = [u8; 32];

fn branch_hash(left: Digest, right: Digest) -> Digest {
    if left == EMPTY && right == EMPTY {
        return EMPTY;
    }
    let mut data = [0; 65];
    data[0] = 1;
    data[1..33].copy_from_slice(&left);
    data[33..].copy_from_slice(&right);
    ckb_blake2b256(&data)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tick {
    pub gross: u128,
    pub net: i64,
    pub growth_outside: [u128; 2],
}

impl Tick {
    pub fn packed_bytes(self) -> [u8; 65] {
        let mut bytes = [0; 65];
        bytes[..16].copy_from_slice(&self.gross.to_le_bytes());
        bytes[16..32].copy_from_slice(&u128::from(self.net.unsigned_abs()).to_le_bytes());
        bytes[32] = u8::from(self.net < 0);
        bytes[33..49].copy_from_slice(&self.growth_outside[0].to_le_bytes());
        bytes[49..].copy_from_slice(&self.growth_outside[1].to_le_bytes());
        bytes
    }

    fn leaf_hash(self, pool: Digest, index: u64) -> Digest {
        let mut data = [0; 106];
        data[1..33].copy_from_slice(&pool);
        data[33..41].copy_from_slice(&index.to_le_bytes());
        data[41..].copy_from_slice(&self.packed_bytes());
        ckb_blake2b256(&data)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum IndexError {
    TickOutsideDomain(u64),
    InvalidLiquidity(u64),
    DuplicateTick(u64),
    RootMismatch { expected: Digest, reconstructed: Digest },
}

#[derive(Debug, Eq, PartialEq)]
pub struct Opening {
    pub index: u64,
    pub tick: Tick,
    pub siblings: [Digest; LEVELS],
}

impl Opening {
    pub fn packed_bytes(&self) -> [u8; OPENING_BYTES] {
        let mut bytes = [0; OPENING_BYTES];
        let (leaf, path) = bytes.split_at_mut(TICK_BYTES);
        leaf.copy_from_slice(&self.tick.packed_bytes());
        self.encode_siblings(path);
        bytes
    }

    fn encode_siblings(&self, path: &mut [u8]) {
        for (destination, sibling) in path.chunks_exact_mut(32).zip(self.siblings) {
            destination.copy_from_slice(&sibling);
        }
    }

    fn changed_subtree(&self, pool: Digest, after: Tick, levels: usize) -> Digest {
        let leaf = if after.gross == 0 { EMPTY } else { after.leaf_hash(pool, self.index) };
        self.siblings[..levels].iter().enumerate().fold(leaf, |child, (level, &adjacent)| {
            if (self.index >> level) & 1 == 0 {
                branch_hash(child, adjacent)
            } else {
                branch_hash(adjacent, child)
            }
        })
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct BoundaryProof {
    pub pivot: Opening,
    pub next: Option<Opening>,
}

#[derive(Clone, Copy, Debug)]
pub struct RangeLiquidityChange {
    pub range: TickRange,
    pub current: u64,
    pub amount: u64,
    pub funding: FundingChange,
    pub active_before: u64,
    pub growth: [u128; 2],
}

#[derive(Debug, Eq, PartialEq)]
pub struct BoundaryUpdate {
    pub before: Opening,
    pub after: Tick,
}

#[derive(Debug, Eq, PartialEq)]
pub struct RangeLiquidityUpdate {
    pub prior_root: Digest,
    pub intermediate_root: Digest,
    pub next_root: Digest,
    pub lower: BoundaryUpdate,
    pub upper: BoundaryUpdate,
    pub active_after: u64,
}

impl RangeLiquidityUpdate {
    pub fn position_funding_proof(&self) -> [u8; FUNDING_PROOF_BYTES] {
        let mut proof = [0; FUNDING_PROOF_BYTES];
        let (boundaries, root) = proof.split_at_mut(2 * UPDATE_BYTES);
        for (update, encoded) in [&self.lower, &self.upper].into_iter().zip(boundaries.chunks_exact_mut(UPDATE_BYTES)) {
            let (before, rest) = encoded.split_at_mut(TICK_BYTES);
            let (after, path) = rest.split_at_mut(TICK_BYTES);
            before.copy_from_slice(&update.before.tick.packed_bytes());
            after.copy_from_slice(&update.after.packed_bytes());
            update.before.encode_siblings(path);
        }
        root.copy_from_slice(&self.intermediate_root);
        proof
    }
}

#[derive(Clone, Debug)]
pub struct TickIndex {
    pool: Digest,
    root: Digest,
    leaves: BTreeMap<u64, Tick>,
    levels: [BTreeMap<u64, Digest>; LEVELS],
    swap_ticks: Vec<concentrated_swaps::Tick>,
}

impl TickIndex {
    /// Reconstruct from the complete initialized set. A missing or changed
    /// leaf changes the resulting root, as does a different pool identity
    /// for a nonempty set.
    pub fn reconstruct(pool: Digest, expected_root: Digest, ticks: impl IntoIterator<Item = (u64, Tick)>) -> Result<Self, IndexError> {
        let mut leaves = BTreeMap::new();
        for (index, tick) in ticks {
            if index > MAX_TICK {
                return Err(IndexError::TickOutsideDomain(index));
            }
            if tick.gross == 0 || tick.gross > u128::from(MAX_AMOUNT) || u128::from(tick.net.unsigned_abs()) > tick.gross {
                return Err(IndexError::InvalidLiquidity(index));
            }
            if leaves.insert(index, tick).is_some() {
                return Err(IndexError::DuplicateTick(index));
            }
        }
        let mut row: BTreeMap<_, _> = leaves.iter().map(|(&index, &tick)| (index, tick.leaf_hash(pool, index))).collect();
        let levels = std::array::from_fn(|_| {
            let mut parents = BTreeMap::new();
            for index in row.keys().map(|index| index >> 1) {
                parents.entry(index).or_insert_with(|| {
                    let left = row.get(&(index << 1)).copied().unwrap_or(EMPTY);
                    let right = row.get(&((index << 1) + 1)).copied().unwrap_or(EMPTY);
                    branch_hash(left, right)
                });
            }
            std::mem::replace(&mut row, parents)
        });
        let reconstructed = row.get(&0).copied().unwrap_or(EMPTY);
        if reconstructed != expected_root {
            return Err(IndexError::RootMismatch { expected: expected_root, reconstructed });
        }
        let swap_ticks = leaves
            .iter()
            .map(|(&index, tick)| concentrated_swaps::Tick { index, net: tick.net, growth_outside: tick.growth_outside })
            .collect();
        Ok(Self { pool, root: expected_root, leaves, levels, swap_ticks })
    }

    pub fn matches(&self, pool: Digest, root: Digest) -> bool {
        self.pool == pool && self.root == root
    }

    pub fn initialized(&self) -> impl ExactSizeIterator<Item = (u64, Tick)> + '_ {
        self.leaves.iter().map(|(&index, &tick)| (index, tick))
    }

    pub fn swap_ticks(&self) -> &[concentrated_swaps::Tick] {
        &self.swap_ticks
    }

    /// Prove the closest initialized tick strictly in the requested
    /// direction, or exhaust that direction if no such tick is present.
    pub fn boundary(&self, pivot: u64, increasing: bool) -> Result<BoundaryProof, IndexError> {
        if pivot > MAX_TICK {
            return Err(IndexError::TickOutsideDomain(pivot));
        }
        let next = if increasing {
            self.leaves.range((Bound::Excluded(pivot), Bound::Unbounded)).next()
        } else {
            self.leaves.range(..pivot).next_back()
        };
        Ok(BoundaryProof { pivot: self.opening(pivot), next: next.map(|(&index, _)| self.opening(index)) })
    }

    pub fn swap_boundary(&self, pivot: u64, increasing: bool) -> Result<BoundaryProof, IndexError> {
        let mut proof = self.boundary(pivot, increasing)?;
        if !increasing && proof.pivot.tick.gross != 0 {
            proof.next = Some(self.opening(pivot));
        }
        Ok(proof)
    }

    pub fn cross(&self, opening: &Opening, growth: [u128; 2]) -> Option<(Tick, Self)> {
        if opening.tick.gross == 0 || *opening != self.opening(opening.index) {
            return None;
        }
        let tick = Tick { growth_outside: growth_after_crossing(growth, opening.tick.growth_outside)?, ..opening.tick };
        let root = opening.changed_subtree(self.pool, tick, LEVELS);
        let leaves = self.leaves.iter().map(|(&key, &old)| (key, if key == opening.index { tick } else { old }));
        Some((tick, Self::reconstruct(self.pool, root, leaves).ok()?))
    }

    pub fn root_hash(&self) -> Digest {
        self.root
    }

    /// Preview both leaf updates against the reconstructed predecessor.
    /// The upper proof opens the intermediate tree after the lower change.
    pub fn range_liquidity_update(&self, change: RangeLiquidityChange) -> Option<RangeLiquidityUpdate> {
        if change.current > MAX_TICK || change.amount == 0 || change.amount > MAX_AMOUNT || change.active_before > MAX_AMOUNT {
            return None;
        }
        let increase = change.funding == FundingChange::Add;
        let mut active_after = change.active_before;
        if change.range.contains(change.current) {
            active_after =
                if increase { active_after.checked_add(change.amount)? } else { active_after.checked_sub(change.amount)? };
            if active_after > MAX_AMOUNT {
                return None;
            }
        }
        let [lower_index, upper_index] = change.range.bounds();
        let [lower, mut upper] = [self.opening(lower_index), self.opening(upper_index)];
        let amount = i64::try_from(change.amount).ok()?;
        let lower_delta = if increase { amount } else { -amount };
        let lower_after = updated_boundary(lower.tick, lower_index, change, lower_delta)?;
        let upper_after = updated_boundary(upper.tick, upper_index, change, -lower_delta)?;
        let intermediate_root = lower.changed_subtree(self.pool, lower_after, LEVELS);
        // Only the sibling covering the changed lower leaf differs in the upper path.
        let divergence_level = (lower_index ^ upper_index).ilog2() as usize;
        upper.siblings[divergence_level] = lower.changed_subtree(self.pool, lower_after, divergence_level);
        let next_root = upper.changed_subtree(self.pool, upper_after, LEVELS);
        Some(RangeLiquidityUpdate {
            prior_root: self.root,
            intermediate_root,
            next_root,
            lower: BoundaryUpdate { before: lower, after: lower_after },
            upper: BoundaryUpdate { before: upper, after: upper_after },
            active_after,
        })
    }

    pub fn apply_range_update(mut self, update: &RangeLiquidityUpdate) -> Option<Self> {
        if update.prior_root != self.root {
            return None;
        }
        for change in [&update.lower, &update.upper] {
            if change.after.gross == 0 {
                self.leaves.remove(&change.before.index);
            } else {
                self.leaves.insert(change.before.index, change.after);
            }
        }
        Self::reconstruct(self.pool, update.next_root, self.leaves).ok()
    }

    pub fn position_fee_proof(&self, range: TickRange) -> [u8; 2 * OPENING_BYTES] {
        let mut proof = [0; 2 * OPENING_BYTES];
        for (index, encoded) in range.bounds().into_iter().zip(proof.chunks_exact_mut(OPENING_BYTES)) {
            encoded.copy_from_slice(&self.opening(index).packed_bytes());
        }
        proof
    }

    fn opening(&self, index: u64) -> Opening {
        Opening {
            index,
            tick: self.leaves.get(&index).copied().unwrap_or_default(),
            siblings: std::array::from_fn(|level| self.levels[level].get(&((index >> level) ^ 1)).copied().unwrap_or(EMPTY)),
        }
    }
}

fn updated_boundary(before: Tick, index: u64, change: RangeLiquidityChange, net_delta: i64) -> Option<Tick> {
    let amount = u128::from(change.amount);
    let gross = match change.funding {
        FundingChange::Add => before.gross.checked_add(amount)?,
        FundingChange::Remove => before.gross.checked_sub(amount)?,
    };
    let net = before.net.checked_add(net_delta)?;
    if gross > u128::from(MAX_AMOUNT)
        || u128::from(net.unsigned_abs()) > gross
        || before.growth_outside.iter().zip(change.growth).any(|(&outside, global)| outside > global)
    {
        return None;
    }
    if gross == 0 {
        return Some(Tick::default());
    }
    let growth_outside = if before.gross > 0 {
        before.growth_outside
    } else if index <= change.current {
        change.growth
    } else {
        [0; 2]
    };
    Some(Tick { gross, net, growth_outside })
}
