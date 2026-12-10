//! Pool identity and live candidate checks for concentrated deployments.

use super::concentrated_positions::FeeAccount;
use cellscript::{
    ckb_blake2b256,
    fixed_cell_builder::{encode_fixed_cell_data, fixed_cell_contracts},
    CompileMetadata,
};
use ckb_types::{bytes::Bytes, core::Capacity, packed, prelude::*};
use std::collections::BTreeMap;

pub const KEY_BYTES: usize = 200;
pub const STATE_BYTES: usize = 504;
pub type Digest = [u8; 32];

/// Data2 code digests committed by the concentrated pool at genesis.
pub struct SettlementDeployment {
    pub base: Digest,
    pub funding: Digest,
    pub committed: Digest,
}

impl SettlementDeployment {
    pub fn new([asset, reserve, state_lock, position, funding, swap]: [Digest; 6]) -> Self {
        let base = ckb_blake2b256(&[asset, reserve, state_lock, position].concat());
        let funding = ckb_blake2b256(&[base, funding].concat());
        let committed = ckb_blake2b256(&[funding, swap].concat());
        Self { base, funding, committed }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PoolBalances {
    pub price: u128,
    pub tick: u64,
    pub liquidity: u64,
    pub root: Digest,
    pub principal: [u128; 2],
    pub position_fees: [u128; 2],
    pub protocol_fees: [u128; 2],
    pub growth: [u128; 2],
    pub surplus: [u128; 2],
    pub revision: u64,
}

impl PoolBalances {
    pub fn reserve_amount(&self, asset: usize) -> Option<u128> {
        self.principal
            .get(asset)?
            .checked_add(self.position_fees[asset])?
            .checked_add(self.protocol_fees[asset])?
            .checked_add(self.surplus[asset])
    }
}

#[derive(Clone, Copy)]
pub struct PositionOpening {
    pub pool: Digest,
    pub owner: Digest,
    pub boundaries: [u64; 2],
    pub liquidity: u64,
}

impl PositionOpening {
    pub fn script(self, code_hash: packed::Byte32, predecessor: &packed::OutPoint) -> packed::Script {
        let mut origin = Vec::from(self.pool);
        origin.extend(self.owner);
        origin.extend(self.boundaries.into_iter().flat_map(u64::to_le_bytes));
        origin.extend_from_slice(predecessor.tx_hash().as_slice());
        origin.extend(u32::from(predecessor.index()).to_le_bytes());
        packed::Script::new_builder()
            .code_hash(code_hash)
            .hash_type(4u8)
            .args(Bytes::copy_from_slice(&ckb_blake2b256(&origin)).pack())
            .build()
    }

    pub fn fields(self) -> [(&'static str, Vec<u8>); 11] {
        self.fields_with_fees(FeeAccount::default())
    }

    pub fn fields_with_fees(self, fees: FeeAccount) -> [(&'static str, Vec<u8>); 11] {
        [
            ("pool", self.pool.to_vec()),
            ("owner", self.owner.to_vec()),
            ("lower", self.boundaries[0].to_le_bytes().to_vec()),
            ("upper", self.boundaries[1].to_le_bytes().to_vec()),
            ("liquidity", u128::from(self.liquidity).to_le_bytes().to_vec()),
            ("checkpoint_a", fees.checkpoint[0].to_le_bytes().to_vec()),
            ("checkpoint_b", fees.checkpoint[1].to_le_bytes().to_vec()),
            ("owed_a", fees.owed[0].to_le_bytes().to_vec()),
            ("owed_b", fees.owed[1].to_le_bytes().to_vec()),
            ("fraction_a", fees.fraction[0].to_le_bytes().to_vec()),
            ("fraction_b", fees.fraction[1].to_le_bytes().to_vec()),
        ]
    }
}

/// A position decoded using the selected deployment's generated layout.
pub struct PositionCell<'a> {
    metadata: &'a CompileMetadata,
    output: &'a packed::CellOutput,
    fields: BTreeMap<String, &'a [u8]>,
}

impl<'a> PositionCell<'a> {
    pub fn read(
        metadata: &'a CompileMetadata,
        output: &'a packed::CellOutput,
        data: &'a [u8],
        expected_position: &packed::Script,
        expected_pool: Digest,
    ) -> Option<Self> {
        if output.type_().to_opt().as_ref() != Some(expected_position) {
            return None;
        }
        let layout = fixed_cell_contracts(metadata).ok()?.remove("PositionState")?;
        let fields: BTreeMap<_, _> =
            layout.decode_fields(data).ok()?.into_iter().map(|(name, field)| (name.to_owned(), field)).collect();
        if fields.get("pool")? != &expected_pool.as_slice() || fields.get("owner")? != &script_hash(&output.lock()).as_slice() {
            return None;
        }
        Some(Self { metadata, output, fields })
    }

    pub fn fee_state(&self) -> Option<(PositionOpening, FeeAccount)> {
        fn bytes<const N: usize>(fields: &BTreeMap<String, &[u8]>, name: &str) -> Option<[u8; N]> {
            (*fields.get(name)?).try_into().ok()
        }
        let fields = &self.fields;
        let word = |name| Some(u64::from_le_bytes(bytes(fields, name)?));
        let wide = |name| Some(u128::from_le_bytes(bytes(fields, name)?));
        Some((
            PositionOpening {
                pool: bytes(fields, "pool")?,
                owner: bytes(fields, "owner")?,
                boundaries: [word("lower")?, word("upper")?],
                liquidity: wide("liquidity")?.try_into().ok()?,
            },
            FeeAccount {
                checkpoint: [wide("checkpoint_a")?, wide("checkpoint_b")?],
                owed: [wide("owed_a")?, wide("owed_b")?],
                fraction: [word("fraction_a")?, word("fraction_b")?],
            },
        ))
    }

    pub fn transfer(&self, recipient: packed::Script) -> Option<(packed::CellOutput, Bytes)> {
        let owner = script_hash(&recipient);
        if self.fields.get("owner")? == &owner.as_slice() {
            return None;
        }
        let mut fields = self.fields.clone();
        fields.insert("owner".to_owned(), owner.as_slice());
        let data = encode_fixed_cell_data(self.metadata, "PositionState", &fields).ok()?;
        let output = self.output.clone().as_builder().lock(recipient).build();
        Some((output, Bytes::from(data)))
    }

    pub fn close(&self) -> Option<(packed::CellOutput, Bytes)> {
        for field in ["liquidity", "owed_a", "owed_b"] {
            if self.fields.get(field)?.iter().any(|&byte| byte != 0) {
                return None;
            }
        }
        let refund = self.output.clone().as_builder().type_(None::<packed::Script>.pack()).build();
        Some((refund, Bytes::new()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PoolFeePolicy {
    Governed(Digest),
    Treasury(Digest),
    ExternalTreasury(Digest),
}

impl PoolFeePolicy {
    pub fn identity(self) -> Digest {
        match self {
            Self::Governed(identity) | Self::Treasury(identity) | Self::ExternalTreasury(identity) => identity,
        }
    }

    fn mode(self) -> u64 {
        match self {
            Self::Governed(_) => 1,
            Self::Treasury(_) => 2,
            Self::ExternalTreasury(_) => 3,
        }
    }
}

#[derive(Clone)]
pub struct PoolKey {
    pub assets: [packed::Script; 2],
    pub network: Digest,
    pub deployment: Digest,
    pub fee: u64,
    pub fee_policy: Option<PoolFeePolicy>,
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
            ("hook", self.fee_policy.map_or([0; 32], PoolFeePolicy::identity).to_vec()),
            ("version", 2u64.to_le_bytes().to_vec()),
            ("fee_mode", self.fee_policy.map_or(0, PoolFeePolicy::mode).to_le_bytes().to_vec()),
            ("fee_bps", self.fee.to_le_bytes().to_vec()),
            ("tick_spacing", self.spacing.to_le_bytes().to_vec()),
            ("hook_permissions", u64::from(self.fee_policy.is_some()).to_le_bytes().to_vec()),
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
        self.state_fields(PoolBalances {
            price: 1u128 << 32,
            tick: 4096,
            liquidity: 0,
            root: [0; 32],
            principal: [0; 2],
            position_fees: [0; 2],
            protocol_fees: [0; 2],
            growth: [0; 2],
            surplus,
            revision,
        })
    }

    pub fn state_fields(&self, state: PoolBalances) -> Vec<(&str, Vec<u8>)> {
        self.fields()
            .into_iter()
            .chain([
                ("sqrt_price", state.price.to_le_bytes().to_vec()),
                ("tick_index", state.tick.to_le_bytes().to_vec()),
                ("active_liquidity", u128::from(state.liquidity).to_le_bytes().to_vec()),
                ("tick_root", state.root.to_vec()),
                ("principal_a", state.principal[0].to_le_bytes().to_vec()),
                ("principal_b", state.principal[1].to_le_bytes().to_vec()),
                ("position_fees_a", state.position_fees[0].to_le_bytes().to_vec()),
                ("position_fees_b", state.position_fees[1].to_le_bytes().to_vec()),
                ("protocol_fees_a", state.protocol_fees[0].to_le_bytes().to_vec()),
                ("protocol_fees_b", state.protocol_fees[1].to_le_bytes().to_vec()),
                ("extension_fees_a", vec![0; 16]),
                ("extension_fees_b", vec![0; 16]),
                ("claim_backing_a", vec![0; 16]),
                ("claim_backing_b", vec![0; 16]),
                ("fee_growth_a", state.growth[0].to_le_bytes().to_vec()),
                ("fee_growth_b", state.growth[1].to_le_bytes().to_vec()),
                ("idle_surplus_a", state.surplus[0].to_le_bytes().to_vec()),
                ("idle_surplus_b", state.surplus[1].to_le_bytes().to_vec()),
                ("revision", state.revision.to_le_bytes().to_vec()),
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
            || self.fee_policy.is_some_and(|policy| policy.identity() == [0; 32])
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
