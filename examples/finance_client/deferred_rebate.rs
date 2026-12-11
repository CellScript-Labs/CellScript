//! Coordinates and generated witness input for one funded inventory rebate.

use cellscript::{ckb_blake2b256, fixed_cell_builder::encode_fixed_struct_data, CompileMetadata, EntryWitnessArg};
use ckb_types::{packed::OutPoint, prelude::*};

pub type Hash = [u8; 32];

pub fn operation(pool: Hash, predecessor: &OutPoint, before: &[u8], after: &[u8], entry: &[u8]) -> Hash {
    ckb_blake2b256(
        &[
            &[4],
            &pool[..],
            predecessor.tx_hash().as_slice(),
            predecessor.index().as_slice(),
            &ckb_blake2b256(before),
            &ckb_blake2b256(after),
            &ckb_blake2b256(entry),
        ]
        .concat(),
    )
}

pub struct RebateTerms {
    pub operation: Hash,
    pub asset: Hash,
    pub beneficiary: Hash,
    pub authority: Hash,
    pub amount: u64,
}

pub struct EncodedTerms(Vec<u8>);

impl RebateTerms {
    pub fn encode(&self, metadata: &CompileMetadata) -> cellscript::error::Result<EncodedTerms> {
        let version = 1u64.to_le_bytes();
        let amount = self.amount.to_le_bytes();
        let fields = [
            ("version", version.as_slice()),
            ("operation", &self.operation),
            ("asset", &self.asset),
            ("beneficiary", &self.beneficiary),
            ("authority", &self.authority),
            ("amount", amount.as_slice()),
        ]
        .into_iter()
        .map(|(name, bytes)| (name.to_owned(), bytes))
        .collect();
        encode_fixed_struct_data(metadata, "RebateTerms", &fields).map(EncodedTerms)
    }
}

impl EncodedTerms {
    pub fn commitment(&self) -> Hash {
        ckb_blake2b256(&self.0)
    }

    pub fn release_args(&self, cancel: bool) -> [EntryWitnessArg; 2] {
        [EntryWitnessArg::U64(u64::from(cancel)), EntryWitnessArg::Bytes(self.0.clone())]
    }
}
