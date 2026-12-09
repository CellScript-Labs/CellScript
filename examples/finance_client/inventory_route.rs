//! Exact standalone inventory quotes from observed Cells of an admitted deployment.

use super::{ChainSnapshot, Costs, Identity, IndexedPool, PoolModel, Trade};
use crate::{
    concentrated_swaps::{Amount, Direction},
    inventory_curve::{Curve, CurveQuote, CurveSnapshot, FeeTerms},
    quote::{FEE_DENOMINATOR, MAX_AMOUNT},
    swap_fees::{ExtensionAdjustment, FeeMode, Schedule},
};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::{fixed_cell_builder::fixed_cell_contracts, CompileMetadata};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;
use ckb_types::{packed, prelude::*};
use std::collections::BTreeMap;

/// Code identities selected by the client for the deployed inventory profile.
/// The caller resolves each executable and observes the Cells at the same tip.
#[derive(Clone, Copy, Debug)]
pub struct InventoryDeployment {
    pub controller: Identity,
    pub custody: Identity,
    pub asset: Identity,
    pub signer: Identity,
    pub callback: Option<Identity>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InventoryPricing {
    pub quote: CurveQuote,
    pub configuration: packed::OutPoint,
    pub authority: packed::OutPoint,
    pub extension_vault: packed::OutPoint,
    pub controller: Identity,
    pub callback: Option<Identity>,
}

#[derive(Debug)]
pub struct InventorySnapshot {
    origin: ChainSnapshot,
    pool: Identity,
    predecessor: packed::OutPoint,
    currencies: [Identity; 2],
    curve: Curve,
    state: CurveSnapshot,
    schedule: Schedule,
    permissions: u64,
    maximum_adjustments: [u128; 2],
    trader_balances: [u128; 2],
    rebate_backing: [u128; 2],
    fee_balances: [[u128; 2]; 2],
    configuration: packed::OutPoint,
    authority: packed::OutPoint,
    extension_vaults: [packed::OutPoint; 2],
    deployment: InventoryDeployment,
}

impl InventorySnapshot {
    /// Inspect the exact predecessor roles of the current standalone controller.
    /// Freshness and deployment code resolution belong to the RPC caller.
    pub fn inspect(
        origin: ChainSnapshot,
        cells: &[ProtocolBundleLiveCellObservation; 14],
        deployment: InventoryDeployment,
        metadata: &CompileMetadata,
    ) -> Result<Self> {
        ensure!(origin.confirmed, "inventory quoting requires confirmed predecessors");
        let controller_hash = hex::encode(deployment.controller);
        ensure!(
            metadata.artifact_hash.as_deref() == Some(controller_hash.as_str()),
            "inventory codecs belong to a different controller artifact"
        );
        let book = &cells[0];
        let script = book.output.type_().to_opt().context("missing inventory controller Type")?;
        ensure!(matches_code(&script, deployment.controller) && script.args().raw_data().len() == 32, "unknown inventory controller");
        let pool = script.calc_script_hash().unpack();
        let custody = book.output.lock();
        ensure!(matches_code(&custody, deployment.custody) && custody.args().raw_data().as_ref() == pool, "invalid inventory custody");

        let layouts = fixed_cell_contracts(metadata)?;
        let config = &cells[11];
        let config_fields = layouts.get("InventoryConfig").context("missing InventoryConfig codec")?.decode_fields(&config.data)?;
        let currencies = [field(&config_fields, "asset_a")?, field(&config_fields, "asset_b")?];
        ensure!(currencies[0] != currencies[1], "inventory currencies must differ");
        let authority_lock: Identity = field(&config_fields, "authority")?;
        let permissions = read_u64(&config_fields, "permissions")?;
        let caps = [read_u64(&config_fields, "maximum_charge")?, read_u64(&config_fields, "maximum_rebate")?].map(u128::from);
        ensure!(
            permissions <= 3 && caps.iter().all(|cap| *cap <= MAX_AMOUNT) && authority_lock != [0; 32],
            "invalid inventory adjustment policy"
        );
        ensure!(config.output.lock() == custody && config.output.type_().to_opt().is_none(), "invalid inventory configuration Cell");
        let start = u32::from(book.out_point.index());
        for slot in [1usize, 2, 5, 6, 7, 8, 9, 10, 11] {
            let index = start.checked_add(slot as u32).context("inventory sibling coordinate overflow")?;
            ensure!(
                cells[slot].out_point == packed::OutPoint::new(book.out_point.tx_hash(), index),
                "inventory custody cell {slot} is outside the book's live sibling set"
            );
        }

        let wallet_lock = cells[3].output.lock();
        ensure!(matches_code(&wallet_lock, deployment.signer), "inventory trader must use the selected signer");
        let authority = &cells[12];
        ensure!(
            matches_code(&authority.output.lock(), deployment.signer)
                && authority.output.lock().calc_script_hash().as_slice() == authority_lock
                && authority.output.type_().to_opt().is_none()
                && authority.data.is_empty(),
            "missing live authority Cell for the selected inventory adjustment policy"
        );
        let sponsor = &cells[13];
        ensure!(
            sponsor.output.lock() == wallet_lock && sponsor.output.type_().to_opt().is_none() && sponsor.data.is_empty(),
            "invalid inventory fee funding Cell"
        );

        let mut amounts = [[0u128; 2]; 5];
        for (pair, balances) in amounts.iter_mut().enumerate() {
            let lock = if pair == 1 { &wallet_lock } else { &custody };
            for (side, amount) in balances.iter_mut().enumerate() {
                let cell = &cells[1 + pair * 2 + side];
                let token = cell.output.type_().to_opt().context("missing inventory currency Type")?;
                ensure!(
                    &cell.output.lock() == lock
                        && matches_code(&token, deployment.asset)
                        && token.calc_script_hash().as_slice() == currencies[side],
                    "inventory balance has a different owner or currency"
                );
                *amount = u128::from_le_bytes(cell.data.as_ref().try_into().context("invalid inventory asset amount bytes")?);
                ensure!(*amount <= MAX_AMOUNT, "inventory balance is outside the controller's bounded amount domain");
            }
        }
        let mut unique = std::collections::BTreeSet::new();
        ensure!(cells.iter().all(|cell| unique.insert(&cell.out_point)), "inventory quote repeats a live input");

        let fields = layouts.get("InventoryBook").context("missing InventoryBook codec")?.decode_fields(&book.data)?;
        let curve = Curve::new(read_u64(&fields, "inventory")?, read_u64(&fields, "first_price")?, read_u64(&fields, "increment")?)
            .map_err(|error| anyhow!("invalid inventory curve {error:?}"))?;
        let state = curve.snapshot(read_u64(&fields, "units_sold")?).map_err(|error| anyhow!("invalid inventory state {error:?}"))?;
        ensure!(
            state.reserve_a == u128::from(read_u64(&fields, "reserve_a")?)
                && state.inventory_b == read_u64(&fields, "inventory_b")?
                && amounts[0] == [state.reserve_a, u128::from(state.inventory_b)],
            "inventory book does not match the actual vaults"
        );
        let rate = read_u64(&fields, "rate_bps")?;
        let share = read_u64(&fields, "protocol_share_bps")?;
        ensure!(u128::from(rate) < FEE_DENOMINATOR && u128::from(share) <= FEE_DENOMINATOR, "invalid inventory fee schedule");
        Ok(Self {
            origin,
            pool,
            predecessor: book.out_point.clone(),
            currencies,
            curve,
            state,
            schedule: Schedule { mode: FeeMode::Fixed { bps: rate as u16 }, protocol_share_bps: share as u16 },
            permissions,
            maximum_adjustments: caps,
            trader_balances: amounts[1],
            rebate_backing: amounts[4],
            fee_balances: [amounts[2], amounts[3]],
            configuration: config.out_point.clone(),
            authority: authority.out_point.clone(),
            extension_vaults: [cells[9].out_point.clone(), cells[10].out_point.clone()],
            deployment,
        })
    }

    pub fn indexed_pool(&self, adjustment: ExtensionAdjustment, costs: Costs) -> IndexedPool<'_> {
        IndexedPool {
            identity: self.pool,
            predecessor: self.predecessor.clone(),
            currencies: self.currencies,
            model: PoolModel::Inventory { snapshot: self, adjustment },
            costs,
        }
    }

    pub(super) fn matches(&self, origin: ChainSnapshot, pool: &IndexedPool<'_>) -> bool {
        self.origin == origin
            && self.pool == pool.identity
            && self.predecessor == pool.predecessor
            && self.currencies == pool.currencies
    }

    pub fn quote(&self, sold: Identity, trade: Trade, adjustment: ExtensionAdjustment) -> Result<InventoryPricing> {
        let side = self.currencies.iter().position(|asset| *asset == sold).context("sold currency is outside the inventory pool")?;
        let permitted = match adjustment {
            ExtensionAdjustment::None => true,
            ExtensionAdjustment::Charge(amount) => self.permissions & 1 != 0 && (1..=self.maximum_adjustments[0]).contains(&amount),
            ExtensionAdjustment::Rebate(amount) => self.permissions & 2 != 0 && (1..=self.maximum_adjustments[1]).contains(&amount),
        };
        ensure!(permitted, "inventory adjustment exceeds the active authority permissions or cap");
        if let ExtensionAdjustment::Rebate(amount) = adjustment {
            ensure!(amount <= self.rebate_backing[side], "inventory rebate exceeds live sold-currency backing");
        }
        let direction = if side == 0 { Direction::AToB } else { Direction::BToA };
        let amount = match trade {
            Trade::ExactInput { gross, minimum_output } => Amount::ExactInput { gross, minimum_output },
            Trade::ExactOutput { output, maximum_input } => Amount::ExactOutput { output, maximum_input },
        };
        let terms = FeeTerms { schedule: self.schedule, proposed_bps: None, extension: adjustment };
        let quote = self.curve.quote(self.state, direction, amount, terms).map_err(|error| anyhow!("inventory quote {error:?}"))?;
        ensure!(quote.fees.gross_debit <= self.trader_balances[side], "inventory wallet cannot fund the gross debit");
        let rebate = match adjustment {
            ExtensionAdjustment::Rebate(amount) => amount,
            _ => 0,
        };
        ensure!(
            self.trader_balances[side] - quote.fees.gross_debit + rebate <= MAX_AMOUNT
                && self.trader_balances[1 - side] + quote.output <= MAX_AMOUNT
                && self.fee_balances[0][side] + quote.fees.lp <= MAX_AMOUNT
                && self.fee_balances[1][side] + quote.fees.protocol <= MAX_AMOUNT,
            "inventory wallet or treasury credit exceeds the controller's bounded amount domain"
        );
        if let ExtensionAdjustment::Charge(amount) = adjustment {
            ensure!(self.rebate_backing[side] + amount <= MAX_AMOUNT, "inventory extension balance exceeds the bounded amount domain");
        }
        Ok(InventoryPricing {
            quote,
            configuration: self.configuration.clone(),
            authority: self.authority.clone(),
            extension_vault: self.extension_vaults[side].clone(),
            controller: self.deployment.controller,
            callback: self.deployment.callback,
        })
    }
}

fn matches_code(script: &packed::Script, expected: Identity) -> bool {
    script.code_hash().as_slice() == expected && u8::from(script.hash_type()) == 4
}

fn field<const N: usize>(fields: &BTreeMap<&str, &[u8]>, name: &str) -> Result<[u8; N]> {
    let bytes = fields.get(name).with_context(|| format!("missing inventory field {name}"))?;
    (*bytes).try_into().with_context(|| format!("wrong inventory field width for {name}"))
}

fn read_u64(fields: &BTreeMap<&str, &[u8]>, name: &str) -> Result<u64> {
    Ok(u64::from_le_bytes(field(fields, name)?))
}
