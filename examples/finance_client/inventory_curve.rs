//! An alternative discrete linear inventory quote for a pair of assets.

use super::{
    concentrated_swaps::{Amount, Direction},
    quote::MAX_AMOUNT,
    swap_fees::{ExtensionAdjustment, FeeError, FeeQuote, Schedule},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    inventory: u64,
    first_price: u64,
    increment: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveSnapshot {
    pub units_sold: u64,
    pub reserve_a: u128,
    pub inventory_b: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeTerms {
    pub schedule: Schedule,
    pub proposed_bps: Option<u16>,
    pub extension: ExtensionAdjustment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveQuote {
    pub next: CurveSnapshot,
    pub output: u128,
    pub fees: FeeQuote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveError {
    Domain,
    SnapshotMismatch,
    Inventory,
    NoFill,
    MinimumOutput,
    UnreachableIncrement { next_output: u128 },
    Fees(FeeError),
}

impl Curve {
    pub fn inventory(self) -> u64 {
        self.inventory
    }

    pub fn resize(self, inventory: u64) -> Result<Self, CurveError> {
        Self::new(inventory, self.first_price, self.increment)
    }

    pub fn new(inventory: u64, first_price: u64, increment: u64) -> Result<Self, CurveError> {
        let curve = Self { inventory, first_price, increment };
        if inventory == 0
            || first_price == 0
            || [inventory, first_price, increment].into_iter().any(|value| u128::from(value) > MAX_AMOUNT)
            || curve.cumulative(inventory) > MAX_AMOUNT
        {
            return Err(CurveError::Domain);
        }
        Ok(curve)
    }

    fn cumulative(self, sold: u64) -> u128 {
        let sold = u128::from(sold);
        u128::from(self.first_price) * sold + u128::from(self.increment) * sold * sold.saturating_sub(1) / 2
    }

    pub fn snapshot(self, units_sold: u64) -> Result<CurveSnapshot, CurveError> {
        if units_sold > self.inventory {
            return Err(CurveError::Inventory);
        }
        Ok(CurveSnapshot { units_sold, reserve_a: self.cumulative(units_sold), inventory_b: self.inventory - units_sold })
    }

    fn affordable_units(self, state: CurveSnapshot, budget: u128) -> u64 {
        let mut low = 0;
        let mut high = state.inventory_b;
        while low < high {
            let middle = (low + high).div_ceil(2);
            let cost = self.cumulative(state.units_sold + middle) - state.reserve_a;
            if cost <= budget {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        low
    }

    fn units_for_payout(self, state: CurveSnapshot, desired: u128) -> Result<u64, CurveError> {
        if desired > state.reserve_a {
            return Err(CurveError::Inventory);
        }
        let payout = |units| state.reserve_a - self.cumulative(state.units_sold - units);
        let mut low = 0;
        let mut high = state.units_sold;
        while low < high {
            let middle = (low + high) / 2;
            if payout(middle) < desired {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let next_output = payout(low);
        if next_output != desired {
            return Err(CurveError::UnreachableIncrement { next_output });
        }
        Ok(low)
    }

    pub fn quote(self, state: CurveSnapshot, direction: Direction, amount: Amount, terms: FeeTerms) -> Result<CurveQuote, CurveError> {
        if state != self.snapshot(state.units_sold)? {
            return Err(CurveError::SnapshotMismatch);
        }
        let (units, gross_cap, minimum_output) = match amount {
            Amount::ExactInput { gross, minimum_output } => {
                let cap = u128::from(gross);
                let budget =
                    terms.schedule.for_gross_budget(cap, terms.proposed_bps, terms.extension).map_err(CurveError::Fees)?.net_input;
                let units = match direction {
                    Direction::AToB => self.affordable_units(state, budget),
                    Direction::BToA => budget.min(u128::from(state.units_sold)) as u64,
                };
                (units, cap, u128::from(minimum_output))
            }
            Amount::ExactOutput { output, maximum_input } => {
                let units = match direction {
                    Direction::AToB => {
                        if output > state.inventory_b {
                            return Err(CurveError::Inventory);
                        }
                        output
                    }
                    Direction::BToA => self.units_for_payout(state, u128::from(output))?,
                };
                (units, u128::from(maximum_input), u128::from(output))
            }
        };
        if units == 0 {
            return Err(CurveError::NoFill);
        }
        let (next, net_input, output) = match direction {
            Direction::AToB => {
                let next = self.snapshot(state.units_sold + units)?;
                (next, next.reserve_a - state.reserve_a, u128::from(units))
            }
            Direction::BToA => {
                let next = self.snapshot(state.units_sold - units)?;
                (next, u128::from(units), state.reserve_a - next.reserve_a)
            }
        };
        if output < minimum_output {
            return Err(CurveError::MinimumOutput);
        }
        let fees =
            terms.schedule.for_required_net(net_input, gross_cap, terms.proposed_bps, terms.extension).map_err(CurveError::Fees)?;
        Ok(CurveQuote { next, output, fees })
    }

    #[allow(dead_code)] // Shared by the staged inventory executor.
    pub fn quote_with_after_delta(
        self,
        state: CurveSnapshot,
        direction: Direction,
        amount: Amount,
        terms: FeeTerms,
        after: ExtensionAdjustment,
    ) -> Result<CurveQuote, CurveError> {
        let (charge, rebate) = match after {
            ExtensionAdjustment::None => (0, 0),
            ExtensionAdjustment::Charge(charge) => (charge, 0),
            ExtensionAdjustment::Rebate(rebate) => (0, rebate),
        };
        let bounded_output = |amount: u128, credit: u128, debit: u128| {
            amount
                .checked_add(credit)
                .and_then(|gross| gross.checked_sub(debit))
                .filter(|&net| (1..=MAX_AMOUNT).contains(&net))
                .ok_or(CurveError::Domain)
        };
        if charge > MAX_AMOUNT || rebate > MAX_AMOUNT {
            return Err(CurveError::Domain);
        }
        let (curve_order, wallet_minimum) = match amount {
            Amount::ExactInput { gross, minimum_output } => (Amount::ExactInput { gross, minimum_output: 0 }, minimum_output),
            Amount::ExactOutput { output, maximum_input } => {
                (Amount::ExactOutput { output: bounded_output(output.into(), charge, rebate)? as u64, maximum_input }, output)
            }
        };
        let mut quote = self.quote(state, direction, curve_order, terms)?;
        quote.output = bounded_output(quote.output, rebate, charge)?;
        if quote.output < wallet_minimum.into() {
            return Err(CurveError::MinimumOutput);
        }
        Ok(quote)
    }
}
