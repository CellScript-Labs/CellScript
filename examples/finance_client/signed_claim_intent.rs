//! Canonical owner authorization and state encoding for claim redemption.

#[path = "signed_intent.rs"]
#[allow(dead_code)]
mod signing;

use cellscript::{fixed_cell_builder::encode_fixed_cell_data, CompileMetadata};
pub use signing::AuthorizationDomain;
use std::{error::Error, path::Path};

const CLAIM_DOMAIN: &[u8; 16] = b"CSFIN-CLAIM-V1!!";
const NATIVE_CLAIM_DOMAIN: &[u8; 16] = b"CSFIN-CKBCLM-V1!";
const ASSET_FIELD: std::ops::Range<usize> = 192..224;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimScope {
    pub owner: [u8; 32],
    pub owner_key: [u8; 32],
    pub delegate: [u8; 32],
    pub recipient: [u8; 32],
    pub vault: [u8; 32],
    pub controller: [u8; 32],
    pub asset: [u8; 32],
    pub claim: [u8; 32],
    pub maximum_burn: u128,
    pub minimum_payment: u128,
    pub maximum_fee: u64,
    pub maximum_payment_capacity: u64,
}

impl ClaimScope {
    pub fn state(self, metadata: &CompileMetadata, nonce: u64, registered: [u8; 32]) -> Result<Vec<u8>, String> {
        let fields = [
            ("owner", self.owner.to_vec()),
            ("owner_key", self.owner_key.to_vec()),
            ("delegate", self.delegate.to_vec()),
            ("recipient", self.recipient.to_vec()),
            ("vault", self.vault.to_vec()),
            ("controller", self.controller.to_vec()),
            ("asset", self.asset.to_vec()),
            ("claim", self.claim.to_vec()),
            ("maximum_burn", self.maximum_burn.to_le_bytes().to_vec()),
            ("minimum_payment", self.minimum_payment.to_le_bytes().to_vec()),
            ("maximum_fee", self.maximum_fee.to_le_bytes().to_vec()),
            ("maximum_payment_capacity", self.maximum_payment_capacity.to_le_bytes().to_vec()),
            ("nonce", nonce.to_le_bytes().to_vec()),
            ("registered", registered.to_vec()),
        ];
        let fields = fields.iter().map(|(name, value)| ((*name).to_owned(), value.as_slice())).collect();
        encode_fixed_cell_data(metadata, "ClaimIntentState", &fields).map_err(|error| error.to_string())
    }
}

pub fn claim_digest(domain: AuthorizationDomain, state: &[u8], nonce: u64) -> Option<[u8; 32]> {
    let tag = if state.get(ASSET_FIELD)? == [0; 32] { NATIVE_CLAIM_DOMAIN } else { CLAIM_DOMAIN };
    Some(cellscript_artifact_checker::ckb_blake2b256(&domain.message_for(tag, state, nonce)?))
}

pub fn freeze_claim_deployment(
    package: &Path,
    genesis: [u8; 32],
    signer: [u8; 32],
    bip340: [u8; 32],
    claims: [u8; 32],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    signing::freeze_bindings(
        package,
        &[("INTENT_GENESIS", genesis), ("INTENT_SIGNER", signer), ("INTENT_BIP340", bip340), ("INTENT_CLAIMS", claims)],
    )
}
