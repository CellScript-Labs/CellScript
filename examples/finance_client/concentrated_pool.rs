//! Pool identity and live candidate checks for the fixed-fee profile.

use cellscript::ckb_blake2b256;
use ckb_types::{bytes::Bytes, core::Capacity, packed, prelude::*};

pub const KEY_BYTES: usize = 200;
pub const STATE_BYTES: usize = 504;
pub type Digest = [u8; 32];

#[derive(Clone)]
pub struct PoolKey {
    pub assets: [packed::Script; 2],
    pub network: Digest,
    pub deployment: Digest,
    pub fee: u64,
    pub spacing: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct LivePool {
    pub fee_bps: u64,
    pub tick_spacing: u64,
    pub occupied_shannons: u64,
    pub revision: u64,
    pub fee_growth_q64: [u128; 2],
}

pub fn script_hash(script: &packed::Script) -> Digest {
    script.calc_script_hash().unpack()
}

impl PoolKey {
    pub fn fields(&self) -> [(&str, Vec<u8>); 10] {
        [
            ("asset_a", script_hash(&self.assets[0]).to_vec()),
            ("asset_b", script_hash(&self.assets[1]).to_vec()),
            ("network", self.network.to_vec()),
            ("deployment", self.deployment.to_vec()),
            ("hook", vec![0; 32]),
            ("version", 2u64.to_le_bytes().to_vec()),
            ("fee_mode", 0u64.to_le_bytes().to_vec()),
            ("fee_bps", self.fee.to_le_bytes().to_vec()),
            ("tick_spacing", self.spacing.to_le_bytes().to_vec()),
            ("hook_permissions", 0u64.to_le_bytes().to_vec()),
        ]
    }

    pub fn bytes(&self) -> [u8; KEY_BYTES] {
        let mut bytes = [0; KEY_BYTES];
        let mut offset = 0;
        for (_, field) in self.fields() {
            bytes[offset..offset + field.len()].copy_from_slice(&field);
            offset += field.len();
        }
        assert_eq!(offset, KEY_BYTES);
        bytes
    }

    /// Encoder fields for the fixture's idle pool at tick zero and price one.
    pub fn idle_state_fields(&self, revision: u64, surplus: [u128; 2]) -> Vec<(&str, Vec<u8>)> {
        self.fields()
            .into_iter()
            .chain([
                ("sqrt_price", (1u128 << 32).to_le_bytes().to_vec()),
                ("tick_index", 4096u64.to_le_bytes().to_vec()),
                ("active_liquidity", vec![0; 16]),
                ("tick_root", vec![0; 32]),
                ("principal_a", vec![0; 16]),
                ("principal_b", vec![0; 16]),
                ("position_fees_a", vec![0; 16]),
                ("position_fees_b", vec![0; 16]),
                ("protocol_fees_a", vec![0; 16]),
                ("protocol_fees_b", vec![0; 16]),
                ("extension_fees_a", vec![0; 16]),
                ("extension_fees_b", vec![0; 16]),
                ("claim_backing_a", vec![0; 16]),
                ("claim_backing_b", vec![0; 16]),
                ("fee_growth_a", vec![0; 16]),
                ("fee_growth_b", vec![0; 16]),
                ("idle_surplus_a", surplus[0].to_le_bytes().to_vec()),
                ("idle_surplus_b", surplus[1].to_le_bytes().to_vec()),
                ("revision", revision.to_le_bytes().to_vec()),
            ])
            .collect()
    }

    pub fn genesis_script(&self, code_hash: packed::Byte32, first: &packed::CellInput, output_index: u64) -> packed::Script {
        let mut origin = Vec::from(first.as_slice());
        origin.extend_from_slice(&output_index.to_le_bytes());
        origin.extend_from_slice(&ckb_blake2b256(&self.bytes()));
        packed::Script::new_builder()
            .code_hash(code_hash)
            .hash_type(4u8)
            .args(Bytes::copy_from_slice(&ckb_blake2b256(&origin)).pack())
            .build()
    }

    /// Check an indexer's candidate against locally derived identity and key.
    /// The caller obtains these bytes from its chosen chain's live Cell set.
    pub fn inspect_candidate(
        &self,
        network: Digest,
        expected_type: &packed::Script,
        state_lock_code: &packed::Byte32,
        output: &packed::CellOutput,
        data: &[u8],
    ) -> Option<LivePool> {
        if self.network != network
            || network == [0; 32]
            || self.deployment == [0; 32]
            || script_hash(&self.assets[0]) >= script_hash(&self.assets[1])
            || self.fee > 1000
            || !(1..=4096).contains(&self.spacing)
            || data.len() != STATE_BYTES
            || data[..KEY_BYTES] != self.bytes()
            || output.type_().to_opt().as_ref() != Some(expected_type)
            || u8::from(expected_type.hash_type()) != 4
            || expected_type.args().raw_data().len() != 32
        {
            return None;
        }
        let lock = output.lock();
        if lock.code_hash() != *state_lock_code
            || u8::from(lock.hash_type()) != 4
            || lock.args().raw_data().as_ref() != expected_type.calc_script_hash().as_slice()
        {
            return None;
        }
        let occupied_shannons = output.occupied_capacity(Capacity::bytes(data.len()).ok()?).ok()?.as_u64();
        if u64::from(output.capacity()) < occupied_shannons {
            return None;
        }
        Some(LivePool {
            fee_bps: self.fee,
            tick_spacing: self.spacing,
            occupied_shannons,
            revision: u64::from_le_bytes(data[STATE_BYTES - 8..].try_into().ok()?),
            fee_growth_q64: [
                u128::from_le_bytes(data[STATE_BYTES - 72..STATE_BYTES - 56].try_into().ok()?),
                u128::from_le_bytes(data[STATE_BYTES - 56..STATE_BYTES - 40].try_into().ok()?),
            ],
        })
    }
}
