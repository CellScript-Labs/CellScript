//! Off-chain estimates for range funding, tick fee growth and position accrual.

pub const CENTER_TICK: u64 = 4096;
pub const MAX_TICK: u64 = 8192;
pub const MAX_AMOUNT: u64 = 1_000_000_000_000;
pub const Q64: u128 = 1 << 64;
const Q32: u128 = 1 << 32;
pub(super) const MIN_PRICE: u128 = 2_851_554_886;
pub(super) const MAX_PRICE: u128 = 6_469_012_454;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TickRange {
    lower: u64,
    upper: u64,
}

impl TickRange {
    pub fn new(lower: u64, upper: u64, spacing: u64) -> Option<Self> {
        (lower < upper
            && upper <= MAX_TICK
            && (1..=CENTER_TICK).contains(&spacing)
            && lower.abs_diff(CENTER_TICK).is_multiple_of(spacing)
            && upper.abs_diff(CENTER_TICK).is_multiple_of(spacing))
        .then_some(Self { lower, upper })
    }

    pub fn contains(self, tick: u64) -> bool {
        let [lower, upper] = self.bounds();
        (lower..upper).contains(&tick)
    }

    pub fn bounds(self) -> [u64; 2] {
        [self.lower, self.upper]
    }

    pub fn inside_growth(
        self,
        current: u64,
        global: [u128; 2],
        lower_outside: [u128; 2],
        upper_outside: [u128; 2],
    ) -> Option<[u128; 2]> {
        if current > MAX_TICK {
            return None;
        }
        let inside = |asset: usize| {
            let total: u128 = global[asset];
            let lower = lower_outside[asset];
            let upper = upper_outside[asset];
            if lower > total || upper > total {
                return None;
            }
            let below = if current < self.lower { total - lower } else { lower };
            let above = if current < self.upper { upper } else { total - upper };
            Some((total - below).wrapping_sub(above))
        };
        Some([inside(0)?, inside(1)?])
    }
}

/// Fee growth on the other side of a crossed boundary, in Q64 units.
pub fn growth_after_crossing(global: [u128; 2], outside: [u128; 2]) -> Option<[u128; 2]> {
    Some([global[0].checked_sub(outside[0])?, global[1].checked_sub(outside[1])?])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DonationQuote {
    pub growth: [u128; 2],
    pub position_inventory: [u64; 2],
    pub idle_surplus: [u64; 2],
}

/// Allocate deposited inventory and estimate the next global growth counters.
pub fn quote_donation(global: [u128; 2], active: u64, deposited: [u64; 2]) -> Option<DonationQuote> {
    if active > MAX_AMOUNT || deposited.iter().any(|amount| *amount > MAX_AMOUNT) {
        return None;
    }
    if active == 0 {
        return Some(DonationQuote { growth: global, position_inventory: [0; 2], idle_surplus: deposited });
    }
    let growth = |asset: usize| {
        let total: u128 = global[asset];
        total.checked_add((u128::from(deposited[asset]) << 64) / u128::from(active))
    };
    Some(DonationQuote { growth: [growth(0)?, growth(1)?], position_inventory: deposited, idle_surplus: [0; 2] })
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FeeAccount {
    pub checkpoint: [u128; 2],
    pub owed: [u128; 2],
    pub fraction: [u64; 2],
}

impl FeeAccount {
    /// Estimate accrual at the old liquidity using the committed global growth bounds.
    pub fn accrue(self, liquidity: u64, inside: [u128; 2], global: [u128; 2]) -> Option<Self> {
        if liquidity > MAX_AMOUNT {
            return None;
        }
        if liquidity == 0 {
            return Some(Self { checkpoint: inside, ..self });
        }
        let accrue_asset = |asset: usize| {
            let observed: u128 = inside[asset];
            let growth = observed.wrapping_sub(self.checkpoint[asset]);
            if growth > global[asset] {
                return None;
            }
            let liquidity = u128::from(liquidity);
            // Keep the low 64 bits for subsequent quotes. Splitting Q64
            // growth avoids needing a 192-bit intermediate.
            let low = (growth % Q64) * liquidity + u128::from(self.fraction[asset]);
            let whole = (growth / Q64).checked_mul(liquidity)?.checked_add(low / Q64)?;
            let owed = self.owed[asset].checked_add(whole)?;
            Some((owed, (low % Q64) as u64))
        };
        let (owed_a, fraction_a) = accrue_asset(0)?;
        let (owed_b, fraction_b) = accrue_asset(1)?;
        Some(Self { checkpoint: inside, owed: [owed_a, owed_b], fraction: [fraction_a, fraction_b] })
    }

    pub fn quote_collection(self) -> ([u128; 2], Self) {
        (self.owed, Self { owed: [0; 2], ..self })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FundingChange {
    Add,
    Remove,
}

/// Estimate the two principal amounts in the Q32 concentrated-pool profile.
pub fn quote_principal(prices: [u128; 2], current: u128, liquidity: u64, change: FundingChange) -> Option<[u64; 2]> {
    let [lower, upper] = prices;
    if lower >= upper || liquidity > MAX_AMOUNT || [lower, upper, current].iter().any(|p| !(MIN_PRICE..=MAX_PRICE).contains(p)) {
        return None;
    }
    let current = current.clamp(lower, upper);
    let liquidity = u128::from(liquidity);
    let divide = |n: u128, d| {
        let result = match change {
            FundingChange::Add => n.div_ceil(d),
            FundingChange::Remove => n / d,
        };
        u64::try_from(result).ok()
    };
    Some([divide(liquidity * Q32 * (upper - current), upper * current)?, divide(liquidity * (current - lower), Q32)?])
}
