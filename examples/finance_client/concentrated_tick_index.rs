//! Reconstruct the sparse index committed by an observed pool state.

use super::{
    concentrated_positions::{MAX_AMOUNT, MAX_TICK},
    concentrated_swaps,
};
use cellscript::ckb_blake2b256;
use std::{collections::BTreeMap, ops::Bound};

const LEVELS: usize = 14;
const EMPTY: Digest = [0; 32];
type Digest = [u8; 32];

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

#[derive(Debug, Eq, PartialEq)]
pub struct BoundaryProof {
    pub pivot: Opening,
    pub next: Option<Opening>,
}

#[derive(Debug)]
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
                    let left = row.get(&(index << 1)).unwrap_or(&EMPTY);
                    let right = row.get(&((index << 1) + 1)).unwrap_or(&EMPTY);
                    let mut data = [0; 65];
                    data[0] = 1;
                    data[1..33].copy_from_slice(left);
                    data[33..].copy_from_slice(right);
                    ckb_blake2b256(&data)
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

    fn opening(&self, index: u64) -> Opening {
        Opening {
            index,
            tick: self.leaves.get(&index).copied().unwrap_or_default(),
            siblings: std::array::from_fn(|level| self.levels[level].get(&((index >> level) ^ 1)).copied().unwrap_or(EMPTY)),
        }
    }
}
