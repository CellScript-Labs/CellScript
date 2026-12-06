//! Deployment identities and Cell envelopes for the native CKB/token pool.

use super::quote::PoolState;
use cellscript::{ckb_abi::type_id::CODE_HASH, ckb_blake2b256};
use cellscript_ckb_adapter::type_id_args_from_first_input;
use ckb_types::{bytes::Bytes, core::Capacity, packed, prelude::*};

pub struct NativePoolDeployment {
    pub network: [u8; 32],
    pub pool: packed::Byte32,
    pub asset: packed::Byte32,
    pub reserve: packed::Byte32,
    pub lp: packed::Byte32,
    pub minimum: packed::Byte32,
}

pub struct NativePoolCells {
    network: [u8; 32],
    nonce: u64,
    fee: u64,
    pub identity: packed::Script,
    pub controller: packed::Script,
    pub token: packed::Script,
    pub native_reserve: packed::Script,
    pub token_reserve: packed::Script,
    pub lp: packed::Script,
    pub minimum: packed::Script,
}

impl NativePoolDeployment {
    pub fn open(&self, first_input: &packed::CellInput, token: packed::Script, fee: u64, nonce: u64) -> Option<NativePoolCells> {
        if self.network == [0; 32]
            || token.code_hash() != self.asset
            || token.hash_type().as_slice() != [4]
            || token.args().raw_data().len() != 32
            || fee > 1000
        {
            return None;
        }
        let identity = packed::Script::new_builder()
            .code_hash(CODE_HASH)
            .hash_type(1u8)
            .args(Bytes::copy_from_slice(&type_id_args_from_first_input(first_input, 0)).pack())
            .build();
        let pool_hash = hash(&identity);
        let pool_code: [u8; 32] = self.pool.unpack();
        let lp = script(&self.lp, &ckb_blake2b256(&[pool_hash, pool_code].concat()));
        let minimum = script(&self.minimum, &[]);
        let token_hash = hash(&token);
        let config = configuration_fields(pool_hash, token_hash, hash(&lp), hash(&minimum), self.network, fee, nonce)
            .into_iter()
            .flat_map(|(_, value)| value)
            .collect::<Vec<_>>();
        let controller = script(&self.pool, &ckb_blake2b256(&config));
        let controller_hash = hash(&controller);
        let native = [pool_hash, controller_hash, [0; 32]];
        let typed = [pool_hash, controller_hash, token_hash];
        Some(NativePoolCells {
            network: self.network,
            nonce,
            fee,
            identity,
            controller,
            token,
            native_reserve: script(&self.reserve, &ckb_blake2b256(&native.concat())),
            token_reserve: script(&self.reserve, &ckb_blake2b256(&typed.concat())),
            lp,
            minimum,
        })
    }
}

fn configuration_fields(
    pool: [u8; 32],
    token: [u8; 32],
    lp: [u8; 32],
    minimum: [u8; 32],
    network: [u8; 32],
    fee: u64,
    nonce: u64,
) -> [(&'static str, Vec<u8>); 8] {
    [
        ("pool", pool.to_vec()),
        ("asset_a", vec![0; 32]),
        ("asset_b", token.to_vec()),
        ("lp", lp.to_vec()),
        ("minimum_lock", minimum.to_vec()),
        ("network", network.to_vec()),
        ("fee", fee.to_le_bytes().to_vec()),
        ("nonce", nonce.to_le_bytes().to_vec()),
    ]
}

impl NativePoolCells {
    pub fn state_fields(&self, state: PoolState, revision: u64) -> Vec<(&'static str, Vec<u8>)> {
        let mut fields = configuration_fields(
            hash(&self.identity),
            hash(&self.token),
            hash(&self.lp),
            hash(&self.minimum),
            self.network,
            self.fee,
            self.nonce,
        )
        .to_vec();
        fields.extend([
            ("reserve_a", state.reserve_a.to_le_bytes().to_vec()),
            ("reserve_b", state.reserve_b.to_le_bytes().to_vec()),
            ("total_lp", state.total_lp.to_le_bytes().to_vec()),
            ("revision", revision.to_le_bytes().to_vec()),
        ]);
        fields
    }

    pub fn reserve_fields(&self, amount: u128, native: bool) -> [(&'static str, Vec<u8>); 4] {
        [
            ("amount", amount.to_le_bytes().to_vec()),
            ("pool", hash(&self.identity).to_vec()),
            ("controller", hash(&self.controller).to_vec()),
            ("asset", if native { [0; 32] } else { hash(&self.token) }.to_vec()),
        ]
    }

    pub fn share_fields(&self, amount: u128) -> [(&'static str, Vec<u8>); 3] {
        [
            ("amount", amount.to_le_bytes().to_vec()),
            ("pool", hash(&self.identity).to_vec()),
            ("pool_code", self.controller.code_hash().as_slice().to_vec()),
        ]
    }

    pub fn native_reserve_output(&self, amount: u128) -> Option<packed::CellOutput> {
        native_output(self.native_reserve.clone(), 112, amount)
    }
}

pub fn native_output(lock: packed::Script, data_size: usize, amount: u128) -> Option<packed::CellOutput> {
    let output = packed::CellOutput::new_builder().lock(lock).build();
    let occupied = output.occupied_capacity(Capacity::bytes(data_size).ok()?).ok()?.as_u64();
    let capacity = occupied.checked_add(u64::try_from(amount).ok()?)?;
    Some(output.as_builder().capacity(capacity).build())
}

fn script(code: &packed::Byte32, args: &[u8]) -> packed::Script {
    packed::Script::new_builder().code_hash(code.clone()).hash_type(4u8).args(Bytes::copy_from_slice(args).pack()).build()
}

fn hash(script: &packed::Script) -> [u8; 32] {
    script.calc_script_hash().unpack()
}
