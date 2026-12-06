//! Wire identities and fixed Cell fields for the typed-asset claim vault.

use super::claim_accounting::{Asset, ClaimId, ScriptHash};
use cellscript::ckb_blake2b256;
use ckb_types::{bytes::Bytes, packed, prelude::*};

const DATA2: u8 = 4;

pub struct ClaimDeployment {
    pub network: ScriptHash,
    pub claims: packed::Byte32,
    pub asset: packed::Byte32,
    pub reserve_lock: packed::Byte32,
    pub state_lock: packed::Byte32,
}

pub struct ClaimCells {
    identity: ClaimId,
    pub vault_type: packed::Script,
    pub claim_type: packed::Script,
    pub state_lock: packed::Script,
    pub reserve_lock: packed::Script,
}

impl ClaimDeployment {
    pub fn open(&self, asset: &packed::Script, origin: &packed::OutPoint, output: u64) -> Option<ClaimCells> {
        if self.network == [0; 32] || asset.code_hash() != self.asset || asset.hash_type().as_slice() != [DATA2] {
            return None;
        }
        let asset_hash = hash(asset);
        let mut bytes = Vec::from(1u64.to_le_bytes());
        bytes.extend(self.network);
        bytes.extend(asset_hash);
        bytes.extend_from_slice(origin.as_slice());
        bytes.extend(output.to_le_bytes());
        let vault_type = script(&self.claims, ckb_blake2b256(&bytes));
        let custody = hash(&vault_type);
        let claim_type = script(&self.claims, custody);
        let state_lock = script(&self.state_lock, custody);
        let reserve_lock = script(&self.reserve_lock, ckb_blake2b256(&[custody, hash(&state_lock), asset_hash].concat()));
        let identity = ClaimId { network: self.network, custody, asset: Asset::Typed(asset_hash) };
        Some(ClaimCells { identity, vault_type, claim_type, state_lock, reserve_lock })
    }
}

impl ClaimCells {
    pub fn identity(&self) -> ClaimId {
        self.identity
    }

    pub fn vault_fields(&self, supply: u128, revision: u64) -> [(&'static str, Vec<u8>); 4] {
        [
            ("network", self.identity.network.to_vec()),
            ("asset", self.asset().to_vec()),
            ("supply", supply.to_le_bytes().to_vec()),
            ("revision", revision.to_le_bytes().to_vec()),
        ]
    }

    pub fn reserve_fields(&self, supply: u128) -> [(&'static str, Vec<u8>); 4] {
        [
            ("amount", supply.to_le_bytes().to_vec()),
            ("pool", self.identity.custody.to_vec()),
            ("controller", hash(&self.state_lock).to_vec()),
            ("asset", self.asset().to_vec()),
        ]
    }

    fn asset(&self) -> ScriptHash {
        match self.identity.asset {
            Asset::Typed(asset) => asset,
            Asset::NativeCkb => unreachable!("this deployment constructs typed-asset vaults"),
        }
    }
}

pub fn hash(script: &packed::Script) -> ScriptHash {
    script.calc_script_hash().unpack()
}

fn script(code: &packed::Byte32, args: ScriptHash) -> packed::Script {
    packed::Script::new_builder().code_hash(code.clone()).hash_type(DATA2).args(Bytes::copy_from_slice(&args).pack()).build()
}
