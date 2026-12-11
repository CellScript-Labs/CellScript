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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InventoryProfile {
    Wallet,
    ReturnDeltas,
    Shares,
    Deferred,
}

const BEFORE_SWAP: u64 = 1 << 6;
const AFTER_SWAP: u64 = 1 << 7;
const RETURN_BEFORE_SWAP: u64 = 1 << 10;
const RETURN_AFTER_SWAP: u64 = 1 << 11;
const CALLBACKS: [u64; 4] = [BEFORE_SWAP, AFTER_SWAP, 1 << 3, 1 << 5];
const RETURNS: [u64; 4] = [RETURN_BEFORE_SWAP, RETURN_AFTER_SWAP, 1 << 12, 1 << 13];

impl InventoryProfile {
    fn config(self) -> &'static str {
        if self == Self::Shares {
            "InventoryShareConfig"
        } else {
            "InventoryConfig"
        }
    }

    fn check_return_abi(self, metadata: &CompileMetadata) -> Result<()> {
        let middle: &[&str] = match self {
            Self::Wallet => return Ok(()),
            Self::ReturnDeltas => &["after_charge", "after_rebate"],
            Self::Shares => &["after_charge", "after_rebate", "shares", "a_limit"],
            Self::Deferred => &["after_charge", "after_rebate", "deferred"],
        };
        let entry = metadata.actions.iter().find(|action| action.name == "verify").context("missing inventory swap entry")?;
        let words = ["mode", "specified", "limit", "charge", "rebate"].into_iter().chain(middle.iter().copied());
        let expected = words.map(|name| (name, "u64", true)).chain(std::iter::once(("expected", "Hash", true)));
        ensure!(
            entry.params.iter().map(|param| (param.name.as_str(), param.ty.as_str(), param.witness_data_source)).eq(expected),
            "inventory swap witness layout differs from the admitted profile"
        );
        Ok(())
    }

    fn valid_permissions(self, permissions: u64) -> bool {
        match self {
            Self::Wallet => permissions <= 3,
            Self::ReturnDeltas | Self::Shares | Self::Deferred => {
                let supported = CALLBACKS.into_iter().chain(RETURNS).fold(0, |mask, flag| mask | flag);
                permissions & !supported == 0
                    && CALLBACKS
                        .into_iter()
                        .zip(RETURNS)
                        .all(|(callback, grant)| permissions & grant == 0 || permissions & callback != 0)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InventoryEffects {
    pub before: ExtensionAdjustment,
    pub after: ExtensionAdjustment,
}

impl InventoryEffects {
    pub fn before_only(before: ExtensionAdjustment) -> Self {
        Self { before, after: ExtensionAdjustment::None }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InventoryPricing {
    pub quote: CurveQuote,
    pub configuration: packed::OutPoint,
    pub authority: packed::OutPoint,
    pub extension_vault: packed::OutPoint,
    pub bought_extension_vault: packed::OutPoint,
    pub after: ExtensionAdjustment,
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
    separate_authority: bool,
    extension_vaults: [packed::OutPoint; 2],
    deployment: InventoryDeployment,
    profile: InventoryProfile,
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
        Self::inspect_profile(origin, cells, deployment, metadata, InventoryProfile::Wallet)
    }

    /// Inspect the roles of a selected deployed controller under its admitted profile.
    pub fn inspect_profile(
        origin: ChainSnapshot,
        cells: &[ProtocolBundleLiveCellObservation; 14],
        deployment: InventoryDeployment,
        metadata: &CompileMetadata,
        profile: InventoryProfile,
    ) -> Result<Self> {
        ensure!(origin.confirmed, "inventory quoting requires confirmed predecessors");
        let controller_hash = hex::encode(deployment.controller);
        ensure!(
            metadata.artifact_hash.as_deref() == Some(controller_hash.as_str()),
            "inventory codecs belong to a different controller artifact"
        );
        profile.check_return_abi(metadata)?;
        let book = &cells[0];
        let script = book.output.type_().to_opt().context("missing inventory controller Type")?;
        ensure!(matches_code(&script, deployment.controller) && script.args().raw_data().len() == 32, "unknown inventory controller");
        let pool = script.calc_script_hash().unpack();
        let custody = book.output.lock();
        ensure!(matches_code(&custody, deployment.custody) && custody.args().raw_data().as_ref() == pool, "invalid inventory custody");

        let layouts = fixed_cell_contracts(metadata)?;
        let config = &cells[11];
        let config_fields =
            layouts.get(profile.config()).context("missing inventory configuration codec")?.decode_fields(&config.data)?;
        let currencies = [field(&config_fields, "asset_a")?, field(&config_fields, "asset_b")?];
        ensure!(currencies[0] != currencies[1], "inventory currencies must differ");
        let authority_lock: Identity = field(&config_fields, "authority")?;
        let permissions = read_u64(&config_fields, "permissions")?;
        let caps = [read_u64(&config_fields, "maximum_charge")?, read_u64(&config_fields, "maximum_rebate")?].map(u128::from);
        ensure!(
            profile.valid_permissions(permissions) && caps.iter().all(|cap| *cap <= MAX_AMOUNT) && authority_lock != [0; 32],
            "invalid inventory adjustment policy"
        );
        if profile == InventoryProfile::Shares {
            let supply = u128::from(read_u64(&config_fields, "total_shares")?);
            ensure!((1000..=MAX_AMOUNT).contains(&supply), "inventory share supply is outside the admitted range");
        }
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
        ensure!(read_u64(&fields, "revision")? < u64::MAX, "inventory book has no admissible successor revision");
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
            separate_authority: authority.output.lock() != wallet_lock,
            extension_vaults: [cells[9].out_point.clone(), cells[10].out_point.clone()],
            deployment,
            profile,
        })
    }

    pub fn indexed_pool(&self, adjustment: ExtensionAdjustment, costs: Costs) -> IndexedPool<'_> {
        self.indexed_pool_with_effects(InventoryEffects::before_only(adjustment), costs)
    }

    pub fn indexed_pool_with_effects(&self, effects: InventoryEffects, costs: Costs) -> IndexedPool<'_> {
        IndexedPool {
            identity: self.pool,
            predecessor: self.predecessor.clone(),
            currencies: self.currencies,
            model: PoolModel::Inventory { snapshot: self, effects },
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
        self.quote_with_effects(sold, trade, InventoryEffects::before_only(adjustment))
    }

    /// Admit a future rebate separately from the liquid curve quote.
    pub fn check_deferred_rebate(&self, sold: Identity, after: ExtensionAdjustment, amount: u64) -> Result<()> {
        ensure!(self.profile == InventoryProfile::Deferred, "inventory deployment has no deferred rebate entry");
        if amount == 0 {
            return Ok(());
        }
        ensure!(
            after == ExtensionAdjustment::None && self.separate_authority,
            "deferred rebate requires separate signer Locks and no immediate after-swap result"
        );
        let side = self.currencies.iter().position(|asset| *asset == sold).context("sold currency is outside the inventory pool")?;
        self.check_effect(1 - side, ExtensionAdjustment::Rebate(amount.into()), [RETURN_AFTER_SWAP; 2], "deferred after-swap")?;
        Ok(())
    }

    pub fn quote_with_effects(&self, sold: Identity, trade: Trade, effects: InventoryEffects) -> Result<InventoryPricing> {
        let side = self.currencies.iter().position(|asset| *asset == sold).context("sold currency is outside the inventory pool")?;
        let [charge_grant, rebate_grant, after_grant] = match self.profile {
            InventoryProfile::Wallet => [1, 2, 0],
            InventoryProfile::ReturnDeltas | InventoryProfile::Shares | InventoryProfile::Deferred => {
                [RETURN_BEFORE_SWAP, RETURN_BEFORE_SWAP, RETURN_AFTER_SWAP]
            }
        };
        let rebate = self.check_effect(side, effects.before, [charge_grant, rebate_grant], "before-swap")?;
        self.check_effect(1 - side, effects.after, [after_grant; 2], "after-swap")?;
        let direction = if side == 0 { Direction::AToB } else { Direction::BToA };
        let amount = match trade {
            Trade::ExactInput { gross, minimum_output } => Amount::ExactInput { gross, minimum_output },
            Trade::ExactOutput { output, maximum_input } => Amount::ExactOutput { output, maximum_input },
        };
        let terms = FeeTerms { schedule: self.schedule, proposed_bps: None, extension: effects.before };
        let quote = match self.profile {
            InventoryProfile::Wallet => self.curve.quote(self.state, direction, amount, terms),
            InventoryProfile::ReturnDeltas | InventoryProfile::Shares | InventoryProfile::Deferred => {
                self.curve.quote_with_after_delta(self.state, direction, amount, terms, effects.after)
            }
        }
        .map_err(|error| anyhow!("inventory quote {error:?}"))?;
        ensure!(quote.fees.gross_debit <= self.trader_balances[side], "inventory wallet cannot fund the gross debit");
        ensure!(
            self.trader_balances[side] - quote.fees.gross_debit + rebate <= MAX_AMOUNT
                && self.trader_balances[1 - side] + quote.output <= MAX_AMOUNT
                && self.fee_balances[0][side] + quote.fees.lp <= MAX_AMOUNT
                && self.fee_balances[1][side] + quote.fees.protocol <= MAX_AMOUNT,
            "inventory wallet or treasury credit exceeds the controller's bounded amount domain"
        );
        Ok(InventoryPricing {
            quote,
            configuration: self.configuration.clone(),
            authority: self.authority.clone(),
            extension_vault: self.extension_vaults[side].clone(),
            bought_extension_vault: self.extension_vaults[1 - side].clone(),
            after: effects.after,
            controller: self.deployment.controller,
            callback: self.deployment.callback,
        })
    }

    fn check_effect(&self, side: usize, effect: ExtensionAdjustment, grants: [u64; 2], phase: &str) -> Result<u128> {
        let (kind, amount) = match effect {
            ExtensionAdjustment::None => return Ok(0),
            ExtensionAdjustment::Charge(amount) => (0, amount),
            ExtensionAdjustment::Rebate(amount) => (1, amount),
        };
        ensure!(
            self.permissions & grants[kind] != 0 && (1..=self.maximum_adjustments[kind]).contains(&amount),
            "inventory {phase} adjustment exceeds the active authority permissions or cap"
        );
        if kind == 1 {
            ensure!(amount <= self.rebate_backing[side], "inventory {phase} rebate exceeds live currency backing");
            Ok(amount)
        } else {
            ensure!(
                self.rebate_backing[side] + amount <= MAX_AMOUNT,
                "inventory {phase} extension balance exceeds the bounded amount domain"
            );
            Ok(0)
        }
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
