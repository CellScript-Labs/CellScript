//! Read the current fee policy of an admitted concentrated pool.

use super::{
    cell_index::{BlockRef, CellIndex, Filter},
    cell_index_recovery::CheckpointStore,
    concentrated_pool::{script_hash, Digest, PoolFeePolicy, PoolKey, KEY_BYTES},
    concentrated_swaps::{Amount, Request},
    concentrated_tick_history::TickSnapshot,
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::{
        governed::{FeeCustody, FeePolicyBinding, GovernedBook},
        ChainSnapshot,
    },
};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::{ckb_blake2b256, fixed_cell_builder::fixed_cell_contracts, CompileMetadata};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::{packed, prelude::*};

pub struct FeePolicyDeployment<'a> {
    pub code: &'a ProtocolBundleLiveCellObservation,
    pub metadata: &'a CompileMetadata,
    pub signing_code: Digest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TreasuryQuote {
    pub share_bps: u64,
    pub beneficiary: Digest,
}

pub struct FeePolicyQuote {
    pub origin: ChainSnapshot,
    pub revision: u64,
    pub treasury: Option<TreasuryQuote>,
    rates: [u64; 2],
    cells: [ProtocolBundleLiveCellObservation; 2],
    key: [u8; KEY_BYTES],
}

impl FeePolicyQuote {
    pub fn price(&self, mut request: Request) -> Request {
        request.fee_bps = self.rates[usize::from(matches!(request.amount, Amount::ExactOutput { .. }))];
        request
    }

    pub fn dependency(&self) -> packed::CellDep {
        packed::CellDep::new_builder().out_point(self.cells[0].out_point.clone()).build()
    }

    /// The policy state followed by its admitted executable Cell.
    pub fn observations(&self) -> &[ProtocolBundleLiveCellObservation; 2] {
        &self.cells
    }

    pub fn freshness(&self, client: &CkbRpcClient) -> Result<QuoteFreshness> {
        Ok(observe_freshness(client, self.origin, &self.cells)?)
    }

    pub(super) fn require_tick_snapshot(&self, key: &PoolKey, pool: Digest, observed: &TickSnapshot) -> Result<()> {
        let tip = BlockRef { hash: self.origin.tip, height: self.origin.height };
        ensure!(
            self.key == key.bytes() && observed.matches_pool(pool, key, tip),
            "fee quote and tick snapshot must describe the same pool key and confirmed tip"
        );
        Ok(())
    }

    pub fn route_book<'a>(
        &self,
        key: &PoolKey,
        pool: &packed::Script,
        observed: &'a TickSnapshot,
        limits: [u128; 2],
        step_limit: usize,
    ) -> Result<GovernedBook<'a>> {
        let pool = script_hash(pool);
        self.require_tick_snapshot(key, pool, observed)?;
        let custody = match key.fee_policy.context("pool does not commit a governed fee policy")? {
            PoolFeePolicy::Governed(_) => FeeCustody::PositionFees,
            PoolFeePolicy::Treasury(_) => FeeCustody::InPoolTreasury,
            PoolFeePolicy::ExternalTreasury(_) => FeeCustody::IndependentTreasury,
        };
        Ok(GovernedBook {
            origin: self.origin,
            pool,
            predecessor: observed.state.clone(),
            currencies: key.assets.each_ref().map(script_hash),
            balances: observed.balances,
            ticks: &observed.index,
            rates: self.rates,
            limits,
            step_limit,
            policy: FeePolicyBinding {
                state: self.cells[0].out_point.clone(),
                executable: self.cells[1].out_point.clone(),
                revision: self.revision,
                share_bps: self.treasury.map_or(0, |treasury| treasury.share_bps),
                custody,
            },
            extension: None,
        })
    }
}

impl FeePolicyDeployment<'_> {
    /// Select the live Cell by the complete policy Type hash committed in
    /// the pool key. The caller supplies the admitted key and code Cell.
    pub fn discover(
        &self,
        key: &PoolKey,
        client: &CkbRpcClient,
        checkpoints: &CheckpointStore,
        rollback_depth: usize,
        fetch_limit: usize,
    ) -> Result<FeePolicyQuote> {
        let policy = key.fee_policy.context("pool does not commit a governed fee policy")?;
        let scope = CellIndex::new(key.network, vec![Filter::TypeHash(policy.identity())], rollback_depth)
            .map_err(|error| anyhow!("fee policy index: {error:?}"))?;
        let (index, recovered) = checkpoints.sync_node_tip(scope, client, fetch_limit)?;
        let tip = recovered.selected;
        let origin = ChainSnapshot { genesis: key.network, tip: tip.hash, height: tip.height, confirmed: true };
        let mut cells = index.cells();
        let current = cells.next().context("missing live pool fee policy")?;
        ensure!(cells.next().is_none(), "multiple live Cells for the pool fee policy");
        let observed = ProtocolBundleLiveCellObservation {
            out_point: current.out_point.clone(),
            output: current.output.clone(),
            data: current.data.clone(),
        };
        let quote = self.inspect(key, policy, observed, origin)?;
        let status = quote.freshness(client)?;
        ensure!(status == QuoteFreshness::Current, "fee policy quote is stale: {status:?}");
        Ok(quote)
    }

    fn inspect(
        &self,
        key: &PoolKey,
        policy: PoolFeePolicy,
        cell: ProtocolBundleLiveCellObservation,
        origin: ChainSnapshot,
    ) -> Result<FeePolicyQuote> {
        let code_hash = ckb_blake2b256(&self.code.data);
        ensure!(
            self.metadata.artifact_hash.as_deref() == Some(hex::encode(code_hash).as_str()),
            "fee policy metadata belongs to a different executable"
        );
        let script = cell.output.type_().to_opt().context("missing fee policy Type")?;
        let owner = cell.output.lock();
        ensure!(
            u8::from(script.hash_type()) == 4
                && script.args().raw_data().len() == 32
                && script.code_hash().as_slice() == code_hash
                && script_hash(&script) == policy.identity()
                && u8::from(owner.hash_type()) == 4
                && owner.code_hash().as_slice() == self.signing_code
                && owner.args().raw_data().len() == 20,
            "fee policy Type, executable or governance Lock differs from the admitted deployment"
        );
        let layout = match policy {
            PoolFeePolicy::Governed(_) => "FeePolicy",
            PoolFeePolicy::Treasury(_) | PoolFeePolicy::ExternalTreasury(_) => "TreasuryPolicy",
        };
        let layouts = fixed_cell_contracts(self.metadata)?;
        let fields = layouts.get(layout).context("missing fee policy codec")?.decode_fields(&cell.data)?;
        let word = |name| -> Result<u64> {
            let field = fields.get(name).with_context(|| format!("missing fee policy field {name}"))?;
            Ok(u64::from_le_bytes((*field).try_into()?))
        };
        ensure!(
            key.network != [0; 32] && fields.get("network") == Some(&key.network.as_slice()),
            "fee policy names a different network"
        );
        let revision = word("revision")?;
        let rates = [word("base_bps")?, word("exact_output_bps")?];
        ensure!(key.fee <= 1000 && rates.iter().all(|rate| *rate <= key.fee), "fee policy exceeds the pool ceiling");
        let treasury = if matches!(policy, PoolFeePolicy::Governed(_)) {
            None
        } else {
            let beneficiary: Digest = (*fields.get("beneficiary").context("missing fee beneficiary")?).try_into()?;
            let share_bps = word("share_bps")?;
            ensure!((1..=10_000).contains(&share_bps) && beneficiary != [0; 32], "invalid treasury terms");
            Some(TreasuryQuote { share_bps, beneficiary })
        };
        Ok(FeePolicyQuote { origin, revision, rates, treasury, cells: [cell, self.code.clone()], key: key.bytes() })
    }
}
