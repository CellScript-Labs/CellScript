//! Discover the live custody Cells of an admitted swap extension.

use super::{
    cell_index::{CellIndex, Filter},
    cell_index_recovery::CheckpointStore,
    concentrated_pool::{script_hash, PoolKey},
    concentrated_positions::MAX_AMOUNT,
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::{
        governed::{ExtensionVault, SettlementShape},
        ChainSnapshot, Identity,
    },
};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::{ckb_blake2b256, fixed_cell_builder::fixed_cell_contracts, CompileMetadata};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation as LiveCell;
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::{
    bytes::Bytes,
    core::Capacity,
    packed::{self, Script},
    prelude::*,
};

impl SettlementShape {
    pub(crate) fn child_entry(self) -> &'static str {
        match self {
            Self::Single => "quote_child",
            Self::WalletPair => "quote_pair_child",
            Self::MixedPair => "quote_mixed_pair_child",
        }
    }

    pub(crate) fn type_entry(self, child: bool) -> &'static str {
        match (self, child) {
            (Self::Single, false) => "verify",
            (Self::Single, true) => "verify_child",
            (Self::WalletPair, false) => "verify_pair",
            (Self::WalletPair, true) => "verify_pair_child",
            (Self::MixedPair, false) => "verify_mixed_pair",
            (Self::MixedPair, true) => "verify_mixed_pair_child",
        }
    }
    pub(crate) fn result_bytes(self) -> usize {
        match self {
            Self::Single => 25,
            Self::WalletPair | Self::MixedPair => 49,
        }
    }
}

pub struct ExtensionDeployment<'a> {
    pub pool: &'a Script,
    pub key: &'a PoolKey,
    pub authority: &'a Script,
    pub vault_code: &'a LiveCell,
    pub child_code: Option<&'a LiveCell>,
    pub vault_metadata: &'a CompileMetadata,
    pub reserve_metadata: &'a CompileMetadata,
    pub position_code: Identity,
    pub receipt_code: Identity,
    pub entry: &'a str,
}

pub struct ExtensionQuote {
    pub vault: ExtensionVault,
    observations: Vec<LiveCell>,
}

impl ExtensionQuote {
    pub fn observations(&self) -> &[LiveCell] {
        &self.observations
    }

    pub fn freshness(&self, client: &CkbRpcClient) -> Result<QuoteFreshness> {
        Ok(observe_freshness(client, self.vault.origin, &self.observations)?)
    }
}

impl ExtensionDeployment<'_> {
    pub fn discover(
        &self,
        origin: ChainSnapshot,
        client: &CkbRpcClient,
        store: &CheckpointStore,
        rollback_depth: usize,
        fetch_limit: usize,
    ) -> Result<ExtensionQuote> {
        let pool = script_hash(self.pool);
        let vault_code = ckb_blake2b256(&self.vault_code.data);
        ensure!(
            origin.confirmed
                && self.key.network == origin.genesis
                && self.vault_metadata.artifact_hash.as_deref() == Some(hex::encode(vault_code).as_str()),
            "extension executable or network differs from the admitted deployment"
        );
        let shape = [SettlementShape::Single, SettlementShape::WalletPair, SettlementShape::MixedPair]
            .into_iter()
            .find(|shape| shape.type_entry(self.child_code.is_some()) == self.entry)
            .context("unsupported extension executable entry")?;
        match (self.child_code, self.vault_metadata.runtime.trusted_external_verifiers.as_slice()) {
            (None, []) => {}
            (Some(child), [verifier])
                if verifier.scope == format!("action:{}", self.entry)
                    && verifier.operation == "spawn-wait"
                    && verifier.adapter == format!("bytes-output-v1:{}", shape.result_bytes())
                    && verifier.hash_type == "data"
                    && verifier.code_hash == hex::encode(ckb_blake2b256(&child.data)) => {}
            _ => anyhow::bail!("extension executable does not bind the required child result"),
        }
        let vault_type =
            Script::new_builder().code_hash(vault_code.pack()).hash_type(4u8).args(Bytes::copy_from_slice(&pool).pack()).build();
        let reserve_code: Identity = self
            .reserve_metadata
            .artifact_hash
            .as_ref()
            .and_then(|hash| hex::decode(hash).ok())
            .and_then(|bytes| bytes.try_into().ok())
            .context("missing exact extension Reserve Lock code hash")?;
        let authority = script_hash(self.authority);
        let custody = script_hash(&vault_type);
        let currencies = self.key.assets.each_ref().map(script_hash);
        let reserve_locks = currencies.map(|asset| {
            let args = ckb_blake2b256(&[custody, authority, asset].concat());
            Script::new_builder().code_hash(reserve_code.pack()).hash_type(4u8).args(Bytes::copy_from_slice(&args).pack()).build()
        });
        let filters = [
            Filter::TypeHash(custody),
            Filter::LockHash(script_hash(&reserve_locks[0])),
            Filter::LockHash(script_hash(&reserve_locks[1])),
        ];
        let scope =
            CellIndex::new(origin.genesis, filters.to_vec(), rollback_depth).map_err(|error| anyhow!("extension index: {error:?}"))?;
        let (index, recovery) = store.sync_node_tip(scope, client, fetch_limit)?;
        ensure!(
            recovery.selected.hash == origin.tip && recovery.selected.height == origin.height,
            "extension and swap must use the same confirmed tip"
        );
        let mut candidates = index.cells().filter(|cell| cell.output.type_().to_opt().as_ref() == Some(&vault_type));
        let state = candidates.next().context("missing live extension vault")?;
        ensure!(candidates.next().is_none() && state.output.lock() == *self.authority, "ambiguous extension vault or wrong authority");
        let layouts = fixed_cell_contracts(self.vault_metadata)?;
        let fields = layouts.get("ExtensionVault").context("missing extension vault layout")?.decode_fields(&state.data)?;
        let field = |name| fields.get(name).copied().with_context(|| format!("missing extension vault field {name}"));
        ensure!(
            field("pool")? == pool
                && field("network")? == origin.genesis
                && field("asset_a")? == currencies[0]
                && field("asset_b")? == currencies[1]
                && field("reserve_code")? == reserve_code
                && field("position_code")? == self.position_code
                && field("receipt_code")? == self.receipt_code,
            "live extension vault differs from the admitted pool, assets or settlement codes"
        );
        let maximum_charge = u64::from_le_bytes(field("maximum_charge")?.try_into()?);
        let maximum_rebate = u64::from_le_bytes(field("maximum_rebate")?.try_into()?);
        let revision = u64::from_le_bytes(field("revision")?.try_into()?);
        let balances = [u128::from_le_bytes(field("balance_a")?.try_into()?), u128::from_le_bytes(field("balance_b")?.try_into()?)];
        ensure!(
            maximum_charge.max(maximum_rebate) <= MAX_AMOUNT
                && revision.checked_add(1).is_some()
                && balances.iter().all(|amount| *amount <= u128::from(MAX_AMOUNT)),
            "live extension caps, revision or reserve balances exceed the admitted range"
        );
        let layouts = fixed_cell_contracts(self.reserve_metadata)?;
        let layout = layouts.get("ReserveData").context("missing extension reserve layout")?;
        let mut observations =
            vec![LiveCell { out_point: state.out_point.clone(), output: state.output.clone(), data: state.data.clone() }];
        for (asset, (expected_lock, balance)) in reserve_locks.iter().zip(balances).enumerate() {
            let coordinate =
                u32::from(state.out_point.index()).checked_add(asset as u32 + 1).context("extension reserve index overflow")?;
            let point = packed::OutPoint::new(state.out_point.tx_hash(), coordinate);
            let reserve = index.get(&point).context("missing live sibling extension reserve")?;
            let fields = layout.decode_fields(&reserve.data)?;
            ensure!(
                reserve.created_in == state.created_in
                    && reserve.output.lock() == *expected_lock
                    && reserve.output.type_().to_opt().as_ref() == Some(&self.key.assets[asset])
                    && fields.get("amount").copied() == Some(balance.to_le_bytes().as_slice())
                    && fields.get("pool").copied() == Some(custody.as_slice())
                    && fields.get("controller").copied() == Some(authority.as_slice())
                    && fields.get("asset").copied() == Some(currencies[asset].as_slice())
                    && reserve.output.occupied_capacity(Capacity::bytes(reserve.data.len())?)?.as_u64()
                        <= u64::from(reserve.output.capacity()),
                "extension reserve does not back the quoted asset balance"
            );
            observations.push(LiveCell { out_point: point, output: reserve.output.clone(), data: reserve.data.clone() });
        }
        let cells = std::array::from_fn(|slot| observations[slot].out_point.clone());
        observations.push(self.vault_code.clone());
        observations.extend(self.child_code.cloned());
        let quote = ExtensionQuote {
            vault: ExtensionVault {
                shape,
                origin,
                pool,
                currencies,
                cells,
                executable: self.vault_code.out_point.clone(),
                child: self.child_code.map(|cell| cell.out_point.clone()),
                authority,
                revision,
                balances,
                maximum_charge,
                maximum_rebate,
            },
            observations,
        };
        let freshness = quote.freshness(client)?;
        ensure!(freshness == QuoteFreshness::Current, "extension quote is stale: {freshness:?}");
        Ok(quote)
    }
}
