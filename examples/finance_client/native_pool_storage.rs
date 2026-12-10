//! Owner-funded capacity for bounded native-pool snapshot pages.

use anyhow::{ensure, Context, Result};
use cellscript::{ckb_blake2b256, fixed_cell_builder::encode_fixed_cell_data, CompileMetadata, EntryWitnessArg};
use ckb_types::{bytes::Bytes, core::Capacity, packed, prelude::*};

pub const MAX_FEE: u64 = 100_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageOperation {
    Open,
    Expand,
    Contract,
    Close,
}

#[derive(Debug, Clone, Copy)]
pub struct StorageBinding {
    pub owner: [u8; 32],
    pub pool_type: [u8; 32],
    pub pool_lock: [u8; 32],
}

impl StorageBinding {
    fn bytes(self) -> Vec<u8> {
        [self.owner, self.pool_type, self.pool_lock].concat()
    }

    pub fn origin(self, first_input: &packed::CellInput) -> [u8; 32] {
        let mut origin = first_input.as_slice().to_vec();
        origin.extend_from_slice(&0u64.to_le_bytes()); // The page is output zero.
        origin.extend_from_slice(&ckb_blake2b256(&self.bytes()));
        ckb_blake2b256(&origin)
    }

    pub fn witness(self, operation: StorageOperation, pool_dep: u64, fee: u64) -> [EntryWitnessArg; 4] {
        let operation = match operation {
            StorageOperation::Open => 0,
            StorageOperation::Expand => 1,
            StorageOperation::Contract => 2,
            StorageOperation::Close => 3,
        };
        [
            EntryWitnessArg::U64(operation),
            EntryWitnessArg::U64(pool_dep),
            EntryWitnessArg::U64(fee),
            EntryWitnessArg::Bytes(self.bytes()),
        ]
    }

    pub fn page(
        self,
        metadata: &CompileMetadata,
        owner: packed::Script,
        page_type: packed::Script,
        snapshots: &[StorageSnapshot],
    ) -> Result<(packed::CellOutput, Bytes)> {
        ensure!(owner.calc_script_hash().as_slice() == self.owner, "page Lock differs from its owner");
        let (schema, first, latest) = match snapshots {
            [latest] => ("Page", None, latest.bytes()),
            [first, latest] if first.revision < latest.revision => ("ExpandedPage", Some(first.bytes()), latest.bytes()),
            _ => anyhow::bail!("page requires one snapshot or two ordered snapshots"),
        };
        let digest = ckb_blake2b256(&self.bytes());
        let mut fields =
            std::collections::BTreeMap::from([("binding".into(), digest.as_slice()), ("latest".into(), latest.as_slice())]);
        if let Some(first) = &first {
            fields.insert("first".into(), first.as_slice());
        }
        let data = encode_fixed_cell_data(metadata, schema, &fields)?;
        let output = packed::CellOutput::new_builder().lock(owner).type_(Some(page_type).pack()).build();
        let occupied = output.occupied_capacity(Capacity::bytes(data.len())?)?.as_u64();
        Ok((output.as_builder().capacity(occupied).build(), Bytes::from(data)))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StorageSnapshot {
    pub revision: u64,
    pub data_hash: [u8; 32],
}

impl StorageSnapshot {
    pub fn new(revision: u64, data: &[u8]) -> Self {
        Self { revision, data_hash: ckb_blake2b256(data) }
    }

    fn bytes(self) -> [u8; 40] {
        let mut bytes = [0; 40];
        bytes[..8].copy_from_slice(&self.revision.to_le_bytes());
        bytes[8..].copy_from_slice(&self.data_hash);
        bytes
    }
}

/// Include all refundable storage and charge the fee against wallet funds.
pub fn storage_change(funding: &[u64], old_storage: u64, new_storage: u64, fee: u64, owner: packed::Script) -> Result<u64> {
    ensure!((1..=4).contains(&funding.len()), "expected one to four funding inputs");
    let available = funding.iter().copied().map(u128::from).sum::<u128>();
    ensure!(fee <= MAX_FEE && u128::from(fee) <= available, "wallet fee exceeds its budget");
    let spent = u128::from(new_storage) + u128::from(fee);
    let change = (available + u128::from(old_storage)).checked_sub(spent).context("insufficient wallet capacity for storage")?;
    let refund = packed::CellOutput::new_builder().lock(owner).build();
    ensure!(change >= u128::from(refund.occupied_capacity(Capacity::zero())?.as_u64()), "change falls below occupied capacity");
    Ok(u64::try_from(change)?)
}
