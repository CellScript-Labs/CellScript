//! Canonical scope encoding for delegated Position fee collection.

#[path = "signed_intent.rs"]
#[allow(dead_code)]
mod signing;

use cellscript::{fixed_cell_builder::encode_fixed_cell_data, CompileMetadata};
pub use signing::AuthorizationDomain;
use std::{error::Error, path::Path};

const SCOPE_BYTES: usize = 384;
const STATE_BYTES: usize = 432;

#[derive(Clone, Copy)]
pub struct PositionScope {
    pub owner: [u8; 32],
    pub owner_key: [u8; 32],
    pub delegate: [u8; 32],
    pub beneficiary: [u8; 32],
    pub pool: [u8; 32],
    pub controller: [u8; 32],
    pub assets: [[u8; 32]; 2],
    pub position: [u8; 32],
    pub liquidity: u128,
    pub minimum: [u128; 2],
    pub maximum: [u128; 2],
    pub maximum_fee: u64,
    pub maximum_payout_capacity: u64,
}

impl PositionScope {
    pub fn state(self, metadata: &CompileMetadata, nonce: u64, registered: [u8; 32], pending: bool) -> Result<Vec<u8>, String> {
        let fields = [
            ("owner", self.owner.to_vec()),
            ("owner_key", self.owner_key.to_vec()),
            ("delegate", self.delegate.to_vec()),
            ("beneficiary", self.beneficiary.to_vec()),
            ("pool", self.pool.to_vec()),
            ("controller", self.controller.to_vec()),
            ("asset_a", self.assets[0].to_vec()),
            ("asset_b", self.assets[1].to_vec()),
            ("position", self.position.to_vec()),
            ("liquidity", self.liquidity.to_le_bytes().to_vec()),
            ("minimum_a", self.minimum[0].to_le_bytes().to_vec()),
            ("minimum_b", self.minimum[1].to_le_bytes().to_vec()),
            ("maximum_a", self.maximum[0].to_le_bytes().to_vec()),
            ("maximum_b", self.maximum[1].to_le_bytes().to_vec()),
            ("maximum_fee", self.maximum_fee.to_le_bytes().to_vec()),
            ("maximum_payout_capacity", self.maximum_payout_capacity.to_le_bytes().to_vec()),
            ("nonce", nonce.to_le_bytes().to_vec()),
            ("registered", registered.to_vec()),
            ("pending", u64::from(pending).to_le_bytes().to_vec()),
        ];
        let fields = fields.iter().map(|(name, value)| ((*name).to_owned(), value.as_slice())).collect();
        encode_fixed_cell_data(metadata, "PositionMandate", &fields).map_err(|error| error.to_string())
    }
}

pub fn position_digest(domain: AuthorizationDomain, state: &[u8], nonce: u64) -> Option<[u8; 32]> {
    if state.len() != STATE_BYTES {
        return None;
    }
    let message = domain.message_for_scope(b"CSFIN-POSFEE-V1!", state.get(..SCOPE_BYTES)?, nonce);
    Some(cellscript_artifact_checker::ckb_blake2b256(&message))
}

pub fn freeze_position_deployment(
    package: &Path,
    genesis: [u8; 32],
    signer: [u8; 32],
    bip340: [u8; 32],
    pool: [u8; 32],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    signing::freeze_bindings(
        package,
        &[("INTENT_GENESIS", genesis), ("INTENT_SIGNER", signer), ("INTENT_BIP340", bip340), ("INTENT_POOL", pool)],
    )
}
