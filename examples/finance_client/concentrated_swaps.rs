//! Cross-tick swap estimates for an off-chain snapshot.

use super::concentrated_positions::{
    growth_after_crossing, quote_principal, FundingChange, CENTER_TICK, MAX_AMOUNT, MAX_PRICE, MAX_TICK, MIN_PRICE,
};

const BASIS_POINTS: u128 = 10_000;
const MAX_STEPS: usize = 64;

pub fn price_at_tick(tick: u64) -> Option<u128> {
    if tick > MAX_TICK {
        return None;
    }
    let mut distance = tick.abs_diff(CENTER_TICK);
    let mut price = 1 << 60;
    let mut factor = if tick < CENTER_TICK { 1_152_806_223_984_448_531 } else { 1_153_036_796_757_307_660 };
    while distance != 0 {
        if distance & 1 != 0 {
            price = (price * factor) >> 60;
        }
        distance >>= 1;
        if distance != 0 {
            factor = (factor * factor) >> 60;
        }
    }
    Some(price >> 28)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    AToB,
    BToA,
}

impl Direction {
    fn input_asset(self) -> usize {
        usize::from(self == Self::BToA)
    }

    fn target_in_direction(self, current: u128, target: u128) -> bool {
        match self {
            Self::AToB => target <= current,
            Self::BToA => target >= current,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Amount {
    ExactInput { gross: u64, minimum_output: u64 },
    ExactOutput { output: u64, maximum_input: u64 },
}

impl Amount {
    fn specified(self) -> u64 {
        match self {
            Self::ExactInput { gross, .. } => gross,
            Self::ExactOutput { output, .. } => output,
        }
    }

    fn exact_input(self) -> bool {
        matches!(self, Self::ExactInput { .. })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tick {
    pub index: u64,
    pub net: i64,
    pub growth_outside: [u128; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub price: u128,
    pub liquidity: u64,
    pub principal: [u128; 2],
    pub fee_inventory: [u128; 2],
    pub growth: [u128; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    pub direction: Direction,
    pub amount: Amount,
    pub price_limit: u128,
    pub fee_bps: u64,
    pub step_limit: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Step {
    pub price: u128,
    pub gross_input: u64,
    pub output: u64,
    pub fee: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    AmountReached,
    PriceLimit,
    NoActiveLiquidity,
    CannotMovePrice,
    StepLimit,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Estimate {
    pub state: Snapshot,
    pub gross_input: u64,
    pub output: u64,
    pub stop: Stop,
    pub crossings: Vec<Tick>,
    pub steps: Vec<Step>,
}

impl Estimate {
    pub fn meets_amount(&self, amount: Amount) -> bool {
        match amount {
            Amount::ExactInput { gross, minimum_output } => self.gross_input <= gross && self.output >= minimum_output,
            Amount::ExactOutput { output, maximum_input } => self.output == output && self.gross_input <= maximum_input,
        }
    }
}

fn amount_deltas(start: u128, end: u128, liquidity: u64, direction: Direction) -> Option<[u64; 2]> {
    if start == end {
        return Some([0; 2]);
    }
    let prices = [start.min(end), start.max(end)];
    let input = quote_principal(prices, end, liquidity, FundingChange::Add)?[direction.input_asset()];
    let output = quote_principal(prices, start, liquidity, FundingChange::Remove)?[1 - direction.input_asset()];
    Some([input, output])
}

pub fn quote_step(
    start: u128,
    target: u128,
    liquidity: u64,
    specified: u64,
    fee_bps: u64,
    direction: Direction,
    exact_input: bool,
) -> Option<Step> {
    if liquidity == 0
        || liquidity > MAX_AMOUNT
        || specified > MAX_AMOUNT
        || u128::from(fee_bps) >= BASIS_POINTS
        || !(MIN_PRICE..=MAX_PRICE).contains(&start)
        || !(MIN_PRICE..=MAX_PRICE).contains(&target)
        || !direction.target_in_direction(start, target)
    {
        return None;
    }
    let retained = BASIS_POINTS - u128::from(fee_bps);
    let gross = |net| u64::try_from((u128::from(net) * BASIS_POINTS).div_ceil(retained)).ok();
    let price = |distance| match direction {
        Direction::AToB => start - distance,
        Direction::BToA => start + distance,
    };
    let distance = start.abs_diff(target);
    let mut low = 0;
    let mut high = distance;
    if exact_input {
        while low < high {
            let mid = (low + high).div_ceil(2);
            let [net, _] = amount_deltas(start, price(mid), liquidity, direction)?;
            if gross(net)? <= specified {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
    } else if specified != 0 {
        let [_, boundary_output] = amount_deltas(start, target, liquidity, direction)?;
        if boundary_output <= specified {
            low = distance;
        } else {
            while low < high {
                let mid = (low + high) / 2;
                let [_, payout] = amount_deltas(start, price(mid), liquidity, direction)?;
                if payout >= specified {
                    high = mid;
                } else {
                    low = mid + 1;
                }
            }
        }
    }
    let price = price(low);
    let [net, output] = amount_deltas(start, price, liquidity, direction)?;
    let gross_input = gross(net)?;
    let output = if exact_input { output } else { output.min(specified) };
    Some(Step { price, gross_input, output, fee: gross_input - net })
}

fn cross(state: &mut Snapshot, tick: Tick, direction: Direction) -> Option<Tick> {
    let signed = if direction == Direction::AToB { tick.net.checked_neg()? } else { tick.net };
    state.liquidity = state.liquidity.checked_add_signed(signed)?;
    if state.liquidity > MAX_AMOUNT {
        return None;
    }
    Some(Tick { growth_outside: growth_after_crossing(state.growth, tick.growth_outside)?, ..tick })
}

pub fn quote_swap(initial: Snapshot, ticks: &[Tick], request: Request) -> Option<Estimate> {
    quote_swap_with_share(initial, ticks, request, 0)
}

pub fn quote_swap_with_share(initial: Snapshot, ticks: &[Tick], request: Request, share_bps: u64) -> Option<Estimate> {
    if initial.liquidity > MAX_AMOUNT
        || !(MIN_PRICE..=MAX_PRICE).contains(&initial.price)
        || !(MIN_PRICE..=MAX_PRICE).contains(&request.price_limit)
        || !request.direction.target_in_direction(initial.price, request.price_limit)
        || !(1..=MAX_STEPS).contains(&request.step_limit)
        || request.amount.specified() > MAX_AMOUNT
        || u128::from(request.fee_bps) >= BASIS_POINTS
        || u128::from(share_bps) > BASIS_POINTS
        || ticks.windows(2).any(|pair| pair[0].index >= pair[1].index)
        || ticks.iter().any(|tick| tick.index > MAX_TICK || tick.net.unsigned_abs() > MAX_AMOUNT)
    {
        return None;
    }
    let boundaries = ticks.iter().map(|tick| Some((*tick, price_at_tick(tick.index)?))).collect::<Option<Vec<_>>>()?;
    let mut cursor = boundaries.partition_point(|(_, price)| *price <= initial.price);
    let mut estimate =
        Estimate { state: initial, gross_input: 0, output: 0, stop: Stop::AmountReached, crossings: Vec::new(), steps: Vec::new() };
    let mut remaining = request.amount.specified();
    while remaining != 0 {
        if estimate.state.price == request.price_limit {
            estimate.stop = Stop::PriceLimit;
            break;
        }
        if estimate.steps.len() == request.step_limit {
            estimate.stop = Stop::StepLimit;
            break;
        }
        let mut state = estimate.state;
        let leftward = request.direction == Direction::AToB;
        // At an exact tick, the canonical snapshot represents liquidity to its
        // right. A leftward step starts with the liquidity to its left.
        let mut crossed = None;
        if leftward && cursor != 0 && boundaries[cursor - 1].1 == state.price {
            cursor -= 1;
            crossed = Some(cross(&mut state, boundaries[cursor].0, request.direction)?);
        }
        if state.liquidity == 0 {
            estimate.stop = Stop::NoActiveLiquidity;
            break;
        }
        let boundary = if leftward { cursor.checked_sub(1).and_then(|index| boundaries.get(index)) } else { boundaries.get(cursor) };
        let target = boundary.map_or(request.price_limit, |(_, price)| {
            if leftward {
                request.price_limit.max(*price)
            } else {
                request.price_limit.min(*price)
            }
        });
        let exact_input = request.amount.exact_input();
        let step = quote_step(state.price, target, state.liquidity, remaining, request.fee_bps, request.direction, exact_input)?;
        if step.price == state.price {
            estimate.stop = Stop::CannotMovePrice;
            break;
        }
        if let Some(tick) = crossed {
            estimate.crossings.push(tick);
        }
        let input = request.direction.input_asset();
        state.principal[input] = state.principal[input].checked_add(u128::from(step.gross_input - step.fee))?;
        state.principal[1 - input] = state.principal[1 - input].checked_sub(u128::from(step.output))?;
        let fee = u128::from(step.fee);
        let lp_fee = fee - fee * u128::from(share_bps) / BASIS_POINTS;
        state.fee_inventory[input] = state.fee_inventory[input].checked_add(lp_fee)?;
        state.growth[input] = state.growth[input].checked_add((lp_fee << 64) / u128::from(state.liquidity))?;
        state.price = step.price;
        if !leftward
            && let Some((tick, price)) = boundary
            && step.price == *price
        {
            estimate.crossings.push(cross(&mut state, *tick, request.direction)?);
            cursor += 1;
        }
        estimate.gross_input = estimate.gross_input.checked_add(step.gross_input)?;
        estimate.output = estimate.output.checked_add(step.output)?;
        estimate.state = state;
        estimate.steps.push(step);
        remaining -= if exact_input { step.gross_input } else { step.output };
        if exact_input && remaining != 0 && step.price != target {
            estimate.stop = Stop::CannotMovePrice;
            break;
        }
    }
    Some(estimate)
}
