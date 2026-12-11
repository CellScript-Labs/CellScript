// Integer specification for the admitted concentrated-liquidity math profile.
export const maxTick = 4096;
export const scale = 1n << 32n;
export const maxUnits = 1_000_000_000_000n;
const denominator = 10_000n;
export const prices = Array(2 * maxTick + 1);
for (let tick = 0, numerator = 1n, divisor = 1n; tick <= maxTick; tick++) {
    prices[maxTick + tick] = scale * numerator / divisor;
    prices[maxTick - tick] = scale * divisor / numerator;
    numerator *= 10001n;
    divisor *= 10000n;
}
if (prices.some((price, index) => index > 0 && price <= prices[index - 1])) {
    throw new Error("the tick grid must be strictly increasing");
}
function divide(numerator, divisor, roundUp) {
    return (numerator + (roundUp ? divisor - 1n : 0n)) / divisor;
}

export function rangeAmounts(lower, upper, current, liquidity, roundUp) {
    const clamped = current < lower ? lower : current > upper ? upper : current;
    return [
        divide(liquidity * scale * (upper - clamped), upper * clamped, roundUp),
        divide(liquidity * (clamped - lower), scale, roundUp),
    ];
}

export function lastTrue(high, predicate) {
    let low = 0n;
    while (low < high) {
        const mid = (low + high + 1n) / 2n;
        if (predicate(mid)) low = mid;
        else high = mid - 1n;
    }
    return low;
}

function firstTrue(high, predicate) {
    let low = 0n;
    while (low < high) {
        const mid = (low + high) / 2n;
        if (predicate(mid)) high = mid;
        else low = mid + 1n;
    }
    return low;
}

// Search the integer price grid using reserve deltas as the predicate.
// The on-chain implementation solves the price equations algebraically.
export function swapStep(current, limit, liquidity, specified, fee, aToB, exactInput) {
    const distance = aToB ? current - limit : limit - current;
    const at = movement => aToB ? current - movement : current + movement;
    function deltas(movement) {
        const next = at(movement);
        const lower = aToB ? next : current;
        const upper = aToB ? current : next;
        const deltaA = divide(liquidity * scale * (upper - lower), upper * lower, aToB);
        const deltaB = divide(liquidity * (upper - lower), scale, !aToB);
        const [net, out] = aToB ? [deltaA, deltaB] : [deltaB, deltaA];
        return { net, out, gross: divide(net * denominator, denominator - fee, true) };
    }
    let movement = 0n;
    if (exactInput) {
        movement = lastTrue(distance, moved => deltas(moved).gross <= specified);
    } else if (specified > 0n) {
        movement = deltas(distance).out <= specified
            ? distance
            : firstTrue(distance, moved => deltas(moved).out >= specified);
    }
    const { net, out, gross } = deltas(movement);
    return [at(movement), !exactInput && out > specified ? specified : out, net, gross - net, movement === distance];
}
