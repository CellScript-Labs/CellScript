//! Canonical owner authorization for the bounded A-for-B mandate.

use cellscript::{fixed_cell_builder::encode_fixed_cell_data, CompileMetadata};
use std::{error::Error, fs, path::Path};

const SWAP_DOMAIN: &[u8; 16] = b"CSFIN-A-TO-B-V1!";
const BATCH_DOMAIN: &[u8; 16] = b"CSFIN-BATCH-V1!!";
const SCOPE_BYTES: usize = 304;
const STATE_BYTES: usize = SCOPE_BYTES + 8 + 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub owner: [u8; 32],
    pub owner_key: [u8; 32],
    pub delegate: [u8; 32],
    pub recipient: [u8; 32],
    pub pool: [u8; 32],
    pub pool_controller: [u8; 32],
    pub asset_a: [u8; 32],
    pub asset_b: [u8; 32],
    pub maximum_input: u128,
    pub minimum_output: u128,
    pub maximum_fee: u64,
    pub maximum_capacity_debit: u64,
}

impl Scope {
    pub fn state(self, metadata: &CompileMetadata, nonce: u64, registered: [u8; 32]) -> Result<Vec<u8>, String> {
        let fields = [
            ("owner", self.owner.to_vec()),
            ("owner_key", self.owner_key.to_vec()),
            ("delegate", self.delegate.to_vec()),
            ("recipient", self.recipient.to_vec()),
            ("pool", self.pool.to_vec()),
            ("pool_controller", self.pool_controller.to_vec()),
            ("asset_a", self.asset_a.to_vec()),
            ("asset_b", self.asset_b.to_vec()),
            ("maximum_input", self.maximum_input.to_le_bytes().to_vec()),
            ("minimum_output", self.minimum_output.to_le_bytes().to_vec()),
            ("maximum_fee", self.maximum_fee.to_le_bytes().to_vec()),
            ("maximum_capacity_debit", self.maximum_capacity_debit.to_le_bytes().to_vec()),
            ("nonce", nonce.to_le_bytes().to_vec()),
            ("registered", registered.to_vec()),
        ];
        let fields = fields.iter().map(|(name, value)| ((*name).to_owned(), value.as_slice())).collect();
        encode_fixed_cell_data(metadata, "IntentState", &fields).map_err(|error| error.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthorizationDomain {
    pub network: [u8; 32],
    pub genesis: [u8; 32],
    pub instance: [u8; 32],
}

impl AuthorizationDomain {
    pub fn message(self, state: &[u8], nonce: u64) -> Option<[u8; 152]> {
        self.message_for(SWAP_DOMAIN, state, nonce)
    }

    pub fn batch_message(self, state: &[u8], nonce: u64) -> Option<[u8; 152]> {
        self.message_for(BATCH_DOMAIN, state, nonce)
    }

    pub(crate) fn message_for(self, domain: &[u8; 16], state: &[u8], nonce: u64) -> Option<[u8; 152]> {
        if state.len() != STATE_BYTES {
            return None;
        }
        Some(self.message_for_scope(domain, state.get(..SCOPE_BYTES)?, nonce))
    }

    pub(crate) fn message_for_scope(self, domain: &[u8; 16], scope: &[u8], nonce: u64) -> [u8; 152] {
        let scope = cellscript_artifact_checker::ckb_blake2b256(scope);
        let mut message = [0; 152];
        message[..16].copy_from_slice(domain);
        message[16..48].copy_from_slice(&self.network);
        message[48..80].copy_from_slice(&self.genesis);
        message[80..112].copy_from_slice(&self.instance);
        message[112..144].copy_from_slice(&scope);
        message[144..].copy_from_slice(&nonce.to_le_bytes());
        message
    }

    pub fn digest(self, state: &[u8], nonce: u64) -> Option<[u8; 32]> {
        Some(cellscript_artifact_checker::ckb_blake2b256(&self.message(state, nonce)?))
    }
}

pub fn freeze_deployment(
    package: &Path,
    genesis: [u8; 32],
    signer: [u8; 32],
    bip340: [u8; 32],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    freeze_bindings(package, &[("INTENT_GENESIS", genesis), ("INTENT_SIGNER", signer), ("INTENT_BIP340", bip340)])
}

pub(crate) fn freeze_bindings(package: &Path, bindings: &[(&str, [u8; 32])]) -> Result<(), Box<dyn Error + Send + Sync>> {
    let path = package.join("src/main.cell");
    let mut source = fs::read_to_string(&path)?;
    for &(marker, value) in bindings {
        let old = format!("Hash::zero(); // {marker}");
        if source.matches(&old).count() != 1 || value == [0; 32] {
            return Err(
                std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("missing unique nonzero binding for {marker}")).into()
            );
        }
        let bytes = value.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
        source = source.replace(&old, &format!("Hash::from_bytes(b\"{bytes}\");"));
    }
    fs::write(path, source)?;
    Ok(())
}
