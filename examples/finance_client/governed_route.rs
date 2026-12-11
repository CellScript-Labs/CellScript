//! Route quotes backed by the governed swap settlement planner.

use super::{ChainSnapshot, Costs, Identity, IndexedPool, PoolModel, Trade, Unavailable};
use crate::{
    concentrated_pool::PoolBalances,
    concentrated_positions::MAX_AMOUNT,
    concentrated_settlement::prepare_treasury_swap,
    concentrated_swaps::{Amount, Direction, Request},
    concentrated_tick_index::TickIndex,
    swap_fees::{constant_product_extension_settlement, ExtensionAdjustment, ExtensionSettlement},
};
use ckb_types::packed::OutPoint;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FeeCustody {
    PositionFees,
    InPoolTreasury,
    IndependentTreasury,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeePolicyBinding {
    pub state: OutPoint,
    pub executable: OutPoint,
    pub revision: u64,
    pub share_bps: u64,
    pub custody: FeeCustody,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettlementShape {
    Single,
    WalletPair,
    MixedPair,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtensionVault {
    pub(crate) shape: SettlementShape,
    pub(crate) origin: ChainSnapshot,
    pub(crate) pool: Identity,
    pub(crate) currencies: [Identity; 2],
    pub(crate) cells: [OutPoint; 3],
    pub(crate) executable: OutPoint,
    pub(crate) child: Option<OutPoint>,
    pub(crate) authority: Identity,
    pub(crate) revision: u64,
    pub(crate) balances: [u128; 2],
    pub(crate) maximum_charge: u64,
    pub(crate) maximum_rebate: u64,
}

/// The trader and extension authority supply the agreed adjustment and upfront cap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExtensionOffer {
    pub payer: Identity,
    pub available: u128,
    pub maximum_debit: u128,
    pub adjustment: ExtensionAdjustment,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtensionPricing {
    pub vault: ExtensionVault,
    pub offer: ExtensionOffer,
    pub settlement: ExtensionSettlement,
    pub balances: [u128; 2],
    pub refund: u128,
}

impl ExtensionVault {
    fn quote(&self, sold: usize, gross: u64, offer: ExtensionOffer) -> Option<ExtensionPricing> {
        let admitted = match offer.adjustment {
            ExtensionAdjustment::None => true,
            ExtensionAdjustment::Charge(amount) => amount <= u128::from(self.maximum_charge),
            ExtensionAdjustment::Rebate(amount) => amount <= u128::from(self.maximum_rebate),
        };
        let maximum = u128::from(MAX_AMOUNT);
        if !admitted || offer.payer == self.authority || offer.available > maximum {
            return None;
        }
        let gross = u128::from(gross);
        let settlement = constant_product_extension_settlement(gross, offer.maximum_debit, offer.adjustment).ok()?;
        let mut balances = self.balances;
        balances[sold] = balances[sold].checked_add(settlement.upfront_debit.checked_sub(gross)?)?.checked_sub(settlement.rebate)?;
        let refund = offer.available.checked_sub(settlement.upfront_debit)?.checked_add(settlement.rebate)?;
        (balances[sold] <= maximum && refund <= maximum).then(|| ExtensionPricing {
            vault: self.clone(),
            offer,
            settlement,
            balances,
            refund,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GovernedPricing {
    pub policy: FeePolicyBinding,
    pub request: Request,
    pub amounts: [u64; 2],
    pub successor: PoolBalances,
    pub protocol_fee: u128,
    pub extension: Option<ExtensionPricing>,
}

impl GovernedPricing {
    pub(super) fn route_amounts(&self) -> Option<[u64; 2]> {
        let [gross, payout] = self.amounts;
        let upfront = self.extension.as_ref().map_or(u128::from(gross), |price| price.settlement.upfront_debit);
        Some([u64::try_from(upfront).ok()?, payout])
    }
}

#[derive(Debug)]
pub struct GovernedBook<'a> {
    pub(crate) origin: ChainSnapshot,
    pub(crate) pool: Identity,
    pub(crate) predecessor: OutPoint,
    pub(crate) currencies: [Identity; 2],
    pub(crate) balances: PoolBalances,
    pub(crate) ticks: &'a TickIndex,
    pub(crate) rates: [u64; 2],
    pub(crate) limits: [u128; 2],
    pub(crate) step_limit: usize,
    pub(crate) policy: FeePolicyBinding,
    pub(crate) extension: Option<(ExtensionVault, ExtensionOffer)>,
}

impl GovernedBook<'_> {
    pub fn indexed_pool(&self, costs: Costs) -> IndexedPool<'_> {
        IndexedPool {
            identity: self.pool,
            predecessor: self.predecessor.clone(),
            currencies: self.currencies,
            model: PoolModel::Governed(self),
            costs,
        }
    }

    pub fn with_extension(mut self, vault: &ExtensionVault, offer: ExtensionOffer) -> Result<Self, Unavailable> {
        if vault.shape != SettlementShape::Single
            || self.policy.custody != FeeCustody::InPoolTreasury
            || vault.origin != self.origin
            || vault.pool != self.pool
            || vault.currencies != self.currencies
        {
            return Err(Unavailable::IncompleteExtensionState);
        }
        self.extension = Some((vault.clone(), offer));
        Ok(self)
    }

    pub(super) fn unavailable(&self, origin: ChainSnapshot, pool: &IndexedPool<'_>) -> Option<Unavailable> {
        if !self.ticks.matches(pool.identity, self.balances.root) {
            return Some(Unavailable::IncompleteTickState);
        }
        (!origin.confirmed
            || self.origin != origin
            || self.pool != pool.identity
            || self.predecessor != pool.predecessor
            || self.currencies != pool.currencies)
            .then_some(Unavailable::IncompleteFeePolicyState)
    }

    pub(super) fn quote(&self, asset: Identity, trade: Trade) -> Option<GovernedPricing> {
        let side = self.currencies.iter().position(|currency| *currency == asset)?;
        let (amount, rate) = match trade {
            Trade::ExactInput { gross, minimum_output } => (Amount::ExactInput { gross, minimum_output }, self.rates[0]),
            Trade::ExactOutput { output, maximum_input } => (Amount::ExactOutput { output, maximum_input }, self.rates[1]),
        };
        let request = Request {
            direction: if side == 0 { Direction::AToB } else { Direction::BToA },
            amount,
            price_limit: self.limits[side],
            fee_bps: rate,
            step_limit: self.step_limit,
        };
        let plan = prepare_treasury_swap(
            self.pool,
            self.balances,
            self.ticks.clone(),
            request,
            self.policy.share_bps,
            self.policy.custody == FeeCustody::IndependentTreasury,
        )?;
        let extension = match &self.extension {
            Some((vault, offer)) => Some(vault.quote(side, plan.input, *offer)?),
            None => None,
        };
        Some(GovernedPricing {
            policy: self.policy.clone(),
            request,
            amounts: [plan.input, plan.output],
            successor: plan.successor,
            protocol_fee: plan.protocol_fee,
            extension,
        })
    }
}
