//! Discover backed protocol and extension fee balances for one admitted pool.

use super::{
    cell_index::{BlockRef, CellIndex, Filter, Hash, IndexedCell},
    cell_index_recovery::{CheckpointStore, Recovery},
    quote::{Direction, MAX_AMOUNT},
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::ChainSnapshot,
    swap_fees::{constant_product_extension_settlement, ExtensionAdjustment, ExtensionSettlement},
};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::fixed_cell_builder::FixedCellContract;
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::{
    core::Capacity,
    packed::{self, Script},
    prelude::*,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub enum FeeClaimTerms {
    Protocol { beneficiary: Hash, share_bps: u64 },
    Extension { authority: Hash, maximum_charge: u64, maximum_rebate: u64 },
}

impl FeeClaimTerms {
    pub fn claimant(self) -> Hash {
        match self {
            Self::Protocol { beneficiary, .. } => beneficiary,
            Self::Extension { authority, .. } => authority,
        }
    }
}

pub struct FeeClaimDeployment<'a> {
    pub pool_type: &'a Script,
    pub pool_lock: &'a Script,
    pub assets: [Option<&'a Script>; 2],
    pub state_type: &'a Script,
    pub state_lock: &'a Script,
    pub vault_lock: &'a Script,
    pub pool_layout: &'a FixedCellContract,
    pub state_layout: &'a FixedCellContract,
    pub terms: FeeClaimTerms,
}

pub struct FeeClaim {
    pub genesis: Hash,
    pub tip: BlockRef,
    pub pool: IndexedCell,
    pub treasury: [IndexedCell; 3],
    pub assets: [Hash; 2],
    pub amounts: [u128; 2],
    pub occupied_shannons: [u64; 2],
    pub transcript: Hash,
    pub terms: FeeClaimTerms,
}

impl FeeClaim {
    /// Calculate continuing vault amounts for an explicit claimant and payout.
    /// The builder still supplies funding, fee change and the claimant's lock.
    pub fn after_payout(&self, owner: &Script, payout: [u128; 2]) -> Result<[u128; 2]> {
        let owner: Hash = owner.calc_script_hash().unpack();
        ensure!(owner == self.terms.claimant(), "fee payout claimant differs from the admitted authority");
        ensure!(payout != [0; 2], "fee payout is empty");
        Ok([
            self.amounts[0].checked_sub(payout[0]).context("fee payout exceeds the first live vault")?,
            self.amounts[1].checked_sub(payout[1]).context("fee payout exceeds the second live vault")?,
        ])
    }

    pub fn quote_adjustment(
        &self,
        direction: Direction,
        gross: u128,
        maximum_wallet_debit: u128,
        adjustment: ExtensionAdjustment,
    ) -> Result<([u128; 2], ExtensionSettlement)> {
        let FeeClaimTerms::Extension { maximum_charge, maximum_rebate, .. } = self.terms else {
            anyhow::bail!("a protocol fee claim cannot quote an extension adjustment");
        };
        match adjustment {
            ExtensionAdjustment::Charge(amount) => ensure!(amount <= u128::from(maximum_charge), "extension charge exceeds policy"),
            ExtensionAdjustment::Rebate(amount) => ensure!(amount <= u128::from(maximum_rebate), "extension rebate exceeds policy"),
            ExtensionAdjustment::None => {}
        }
        let settlement = constant_product_extension_settlement(gross, maximum_wallet_debit, adjustment)
            .map_err(|error| anyhow!("extension debit: {error:?}"))?;
        let mut amounts = self.amounts;
        let slot = usize::from(direction == Direction::BForA);
        amounts[slot] = amounts[slot]
            .checked_add(settlement.upfront_debit - gross)
            .and_then(|balance| balance.checked_sub(settlement.rebate))
            .filter(|amount| *amount <= MAX_AMOUNT)
            .context("extension adjustment exceeds its live vault backing or amount domain")?;
        Ok((amounts, settlement))
    }

    pub fn freshness(&self, client: &CkbRpcClient) -> Result<QuoteFreshness> {
        let inputs: [_; 4] = std::array::from_fn(|index| {
            let cell = if index == 0 { &self.pool } else { &self.treasury[index - 1] };
            ProtocolBundleLiveCellObservation {
                out_point: cell.out_point.clone(),
                output: cell.output.clone(),
                data: cell.data.clone(),
            }
        });
        let reference = ChainSnapshot { genesis: self.genesis, tip: self.tip.hash, height: self.tip.height, confirmed: true };
        Ok(observe_freshness(client, reference, &inputs)?)
    }
}

impl FeeClaimDeployment<'_> {
    pub fn filters(&self) -> [Filter; 3] {
        [
            Filter::TypeHash(self.pool_type.calc_script_hash().unpack()),
            Filter::TypeHash(self.state_type.calc_script_hash().unpack()),
            Filter::LockHash(self.vault_lock.calc_script_hash().unpack()),
        ]
    }

    pub fn discover(
        &self,
        store: &CheckpointStore,
        client: &CkbRpcClient,
        genesis: Hash,
        rollback_depth: usize,
        fetch_limit: usize,
    ) -> Result<(FeeClaim, Recovery)> {
        let scope = CellIndex::new(genesis, self.filters().to_vec(), rollback_depth)
            .map_err(|error| anyhow!("fee claim index scope: {error:?}"))?;
        let (index, recovery) = store.sync_node_tip(scope, client, fetch_limit)?;
        let claim = self.inspect(&index)?;
        let status = claim.freshness(client)?;
        ensure!(status == QuoteFreshness::Current, "fee claim observation is stale: {status:?}");
        Ok((claim, recovery))
    }

    pub fn inspect(&self, index: &CellIndex) -> Result<FeeClaim> {
        ensure!(self.filters().iter().all(|filter| index.filters.contains(filter)), "incomplete fee claim index scope");
        let tip = index.tip().context("fee claim index has no selected tip")?;
        let genesis = index.genesis();
        let pool_hash = self.pool_type.calc_script_hash();
        let state_hash = self.state_type.calc_script_hash();
        ensure!(
            self.pool_type != self.state_type
                && self.state_type.args().raw_data().as_ref() == pool_hash.as_slice()
                && self.vault_lock.args().raw_data().as_ref() == state_hash.as_slice(),
            "fee state or vault Script arguments differ from the admitted pool"
        );
        let pool = unique_type(index, self.pool_type, self.pool_lock)?;
        let state = unique_type(index, self.state_type, self.state_lock)?;
        let fields = self.pool_layout.decode_fields(&pool.data)?;
        let state_fields = self.state_layout.decode_fields(&state.data)?;
        let assets = self.assets.map(|asset| asset.map_or([0; 32], |script| script.calc_script_hash().unpack()));
        ensure!(
            assets[0] != assets[1]
                && field::<32>(&fields, "pool")? == pool_hash.as_slice()
                && field::<32>(&state_fields, "pool")? == pool_hash.as_slice()
                && field::<32>(&fields, "network")? == genesis
                && field::<32>(&fields, "asset_a")? == assets[0]
                && field::<32>(&fields, "asset_b")? == assets[1]
                && field::<32>(&state_fields, "asset_a")? == assets[0]
                && field::<32>(&state_fields, "asset_b")? == assets[1],
            "fee state or pool disagrees with the admitted chain or assets"
        );
        let amount_fields = match self.terms {
            FeeClaimTerms::Protocol { beneficiary, share_bps } => {
                ensure!(
                    share_bps <= 10_000
                        && field::<32>(&state_fields, "beneficiary")? == beneficiary
                        && u64::from_le_bytes(field(&state_fields, "share_bps")?) == share_bps,
                    "protocol fee claimant or share differs from deployment"
                );
                ["accrued_a", "accrued_b"]
            }
            FeeClaimTerms::Extension { authority, maximum_charge, maximum_rebate } => {
                ensure!(
                    u128::from(maximum_charge.max(maximum_rebate)) <= MAX_AMOUNT
                        && field::<32>(&state_fields, "authority")? == authority
                        && u64::from_le_bytes(field(&state_fields, "maximum_charge")?) == maximum_charge
                        && u64::from_le_bytes(field(&state_fields, "maximum_rebate")?) == maximum_rebate,
                    "extension fee claimant or limits differ from deployment"
                );
                ["balance_a", "balance_b"]
            }
        };
        ensure!(self.terms.claimant() != [0; 32], "fee claim has no authenticated owner");
        let amounts = [
            u128::from_le_bytes(field(&state_fields, amount_fields[0])?),
            u128::from_le_bytes(field(&state_fields, amount_fields[1])?),
        ];
        let [left, right] = [1, 2].map(|offset| {
            let index_number = u32::from(state.out_point.index()).checked_add(offset).context("fee vault coordinate overflow")?;
            let point = packed::OutPoint::new(state.out_point.tx_hash(), index_number);
            let vault = index.get(&point).context("missing live sibling fee vault")?;
            ensure!(vault.created_in == state.created_in, "fee vault is outside the state creation block");
            let slot = (offset - 1) as usize;
            check_vault(vault, self.vault_lock, self.assets[slot], amounts[slot])
        });
        let (left, left_storage) = left?;
        let (right, right_storage) = right?;
        Ok(FeeClaim {
            genesis,
            tip,
            pool: pool.clone(),
            treasury: [state.clone(), left.clone(), right.clone()],
            assets,
            amounts,
            occupied_shannons: [left_storage, right_storage],
            transcript: field(&state_fields, "transcript")?,
            terms: self.terms,
        })
    }
}

fn unique_type<'a>(index: &'a CellIndex, script: &Script, lock: &Script) -> Result<&'a IndexedCell> {
    let mut matches = index.cells().filter(|cell| cell.output.type_().to_opt().as_ref() == Some(script));
    let found = matches.next().context("missing live pool or fee state")?;
    ensure!(matches.next().is_none() && found.output.lock() == *lock, "ambiguous or mismatched pool or fee state envelope");
    Ok(found)
}

fn field<const N: usize>(fields: &BTreeMap<&str, &[u8]>, name: &str) -> Result<[u8; N]> {
    Ok((*fields.get(name).with_context(|| format!("missing fee claim layout field {name}"))?).try_into()?)
}

fn check_vault<'a>(vault: &'a IndexedCell, lock: &Script, asset: Option<&Script>, amount: u128) -> Result<(&'a IndexedCell, u64)> {
    ensure!(
        amount <= MAX_AMOUNT
            && vault.output.lock() == *lock
            && vault.output.type_().to_opt().as_ref() == asset
            && vault.data.as_ref() == amount.to_le_bytes(),
        "fee vault envelope or amount differs from the liability"
    );
    let capacity = u64::from(vault.output.capacity());
    let occupied = vault.output.occupied_capacity(Capacity::bytes(vault.data.len())?)?.as_u64();
    let principal = capacity.checked_sub(occupied).context("fee vault is below occupied capacity")?;
    ensure!(asset.is_some() || u128::from(principal) == amount, "native fee vault is not backed above occupied capacity");
    Ok((vault, occupied))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cellscript::fixed_cell_builder::FixedCellFieldContract;
    use ckb_types::{
        bytes::Bytes,
        core::{BlockBuilder, EpochNumberWithFraction, HeaderBuilder, TransactionBuilder},
    };

    fn script(code: u8, args: &[u8]) -> Script {
        Script::new_builder().code_hash([code; 32].pack()).hash_type(4u8).args(Bytes::copy_from_slice(args).pack()).build()
    }

    fn encoded(fields: &[(&str, &[u8])]) -> (FixedCellContract, Bytes) {
        let bytes = fields.iter().flat_map(|(_, bytes)| bytes.iter().copied()).collect::<Vec<_>>();
        let contract = FixedCellContract {
            schema_hash: String::new(),
            encoded_bytes: bytes.len() as u32,
            fields: fields
                .iter()
                .map(|(name, bytes)| FixedCellFieldContract {
                    name: (*name).to_owned(),
                    ty: match bytes.len() {
                        8 => "u64",
                        16 => "u128",
                        32 => "Hash",
                        width => panic!("unexpected test layout width {width}"),
                    }
                    .to_owned(),
                    width: bytes.len() as u32,
                })
                .collect(),
        };
        (contract, bytes.into())
    }

    fn funded(lock: &Script, asset: Option<&Script>, bytes: usize, principal: u64) -> packed::CellOutput {
        let output = packed::CellOutput::new_builder().lock(lock.clone()).type_(asset.cloned().pack()).build();
        let occupied = output.occupied_capacity(Capacity::bytes(bytes).unwrap()).unwrap().as_u64();
        output.as_builder().capacity(occupied + principal).build()
    }

    #[test]
    fn quote_authenticates_sibling_vaults_and_separates_native_storage_from_entitlement() -> Result<()> {
        let genesis = BlockBuilder::default().build();
        let network: Hash = genesis.hash().unpack();
        let pool = script(1, b"pool");
        let pool_lock = script(2, &[]);
        let pool_hash = pool.calc_script_hash();
        let owner = script(3, b"owner");
        let authority = owner.calc_script_hash();
        let state = script(4, pool_hash.as_slice());
        let state_lock = script(5, &[]);
        let vault = script(6, state.calc_script_hash().as_slice());
        let token = script(7, b"B");
        let token_hash = token.calc_script_hash();
        let balances = [20u128, 9];
        let (pool_layout, pool_data) = encoded(&[
            ("pool", pool_hash.as_slice()),
            ("asset_a", &[0; 32]),
            ("asset_b", token_hash.as_slice()),
            ("network", &network),
        ]);
        let (state_layout, state_data) = encoded(&[
            ("pool", pool_hash.as_slice()),
            ("authority", authority.as_slice()),
            ("asset_a", &[0; 32]),
            ("asset_b", token_hash.as_slice()),
            ("maximum_charge", &10u64.to_le_bytes()),
            ("maximum_rebate", &30u64.to_le_bytes()),
            ("balance_a", &balances[0].to_le_bytes()),
            ("balance_b", &balances[1].to_le_bytes()),
            ("transcript", &[42; 32]),
        ]);
        let deployment = FeeClaimDeployment {
            pool_type: &pool,
            pool_lock: &pool_lock,
            assets: [None, Some(&token)],
            state_type: &state,
            state_lock: &state_lock,
            vault_lock: &vault,
            pool_layout: &pool_layout,
            state_layout: &state_layout,
            terms: FeeClaimTerms::Extension { authority: authority.unpack(), maximum_charge: 10, maximum_rebate: 30 },
        };
        let build_index = |native_principal: u64, missing_sibling: bool| -> Result<CellIndex> {
            let mut outputs = vec![
                funded(&pool_lock, Some(&pool), pool_data.len(), 0),
                funded(&state_lock, Some(&state), state_data.len(), 0),
                funded(&vault, None, 16, native_principal),
            ];
            let mut data = vec![pool_data.pack(), state_data.pack(), Bytes::copy_from_slice(&balances[0].to_le_bytes()).pack()];
            let token_output = funded(&vault, Some(&token), 16, 100);
            let token_data = Bytes::copy_from_slice(&balances[1].to_le_bytes()).pack();
            if !missing_sibling {
                outputs.push(token_output.clone());
                data.push(token_data.clone());
            }
            let tx = TransactionBuilder::default().outputs(outputs).outputs_data(data).build();
            let lookalike = TransactionBuilder::default().output(token_output).output_data(token_data).build();
            let header =
                HeaderBuilder::default().number(1).epoch(EpochNumberWithFraction::new(0, 1, 10)).parent_hash(genesis.hash()).build();
            let block = BlockBuilder::default().header(header).transaction(tx).transaction(lookalike).build();
            let mut index = CellIndex::new(network, deployment.filters().to_vec(), 4).unwrap();
            index.apply(&genesis).unwrap();
            index.apply(&block).unwrap();
            Ok(index)
        };

        let claim = deployment.inspect(&build_index(20, false)?)?;
        assert_eq!(claim.amounts, balances);
        assert_eq!(claim.after_payout(&owner, [20, 8])?, [0, 1]);
        assert!(claim.after_payout(&script(8, b"other"), [20, 8]).is_err());
        assert!(claim.after_payout(&owner, [21, 0]).is_err());
        assert!(claim.after_payout(&owner, [0; 2]).is_err());
        assert_eq!(claim.quote_adjustment(Direction::AForB, 100, 100, ExtensionAdjustment::Rebate(17))?.0, [3, 9]);
        assert!(claim.quote_adjustment(Direction::AForB, 100, 111, ExtensionAdjustment::Charge(11)).is_err());
        assert!(claim.quote_adjustment(Direction::BForA, 100, 100, ExtensionAdjustment::Rebate(10)).is_err());
        assert!(claim.quote_adjustment(Direction::BForA, 100, 104, ExtensionAdjustment::Charge(5)).is_err());
        let error = deployment.inspect(&build_index(19, false)?).err().context("native capacity mismatch accepted")?;
        assert!(error.to_string().contains("not backed"));
        let error = deployment.inspect(&build_index(20, true)?).err().context("non-sibling token vault accepted")?;
        assert!(error.to_string().contains("missing live sibling"));
        Ok(())
    }
}
