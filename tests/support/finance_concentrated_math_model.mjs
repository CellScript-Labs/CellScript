// Integer specification for the admitted concentrated-liquidity math profile.
const maxTick = 4096;
const scale = 1n << 32n;
const maxUnits = 1_000_000_000_000n;
const denominator = 10_000n;
const prices = Array(2 * maxTick + 1);
for (let tick = 0, numerator = 1n, divisor = 1n; tick <= maxTick; tick++) {
    prices[maxTick + tick] = scale * numerator / divisor;
    prices[maxTick - tick] = scale * divisor / numerator;
    numerator *= 10001n;
    divisor *= 10000n;
}
if (prices.some((price, index) => index > 0 && price <= prices[index - 1])) {
    throw new Error("the tick grid must be strictly increasing");
}
const minPrice = prices[0];
const maxPrice = prices.at(-1);
const price = tick => prices[tick + maxTick];
const cases = [];
const record = (entry, id, args, exit = 0) => cases.push({ entry, id, args, exit });

function divide(numerator, divisor, roundUp) {
    return (numerator + (roundUp ? divisor - 1n : 0n)) / divisor;
}

function rangeAmounts(lower, upper, current, liquidity, roundUp) {
    const clamped = current < lower ? lower : current > upper ? upper : current;
    return [
        divide(liquidity * scale * (upper - clamped), upper * clamped, roundUp),
        divide(liquidity * (clamped - lower), scale, roundUp),
    ];
}

function lastTrue(high, predicate) {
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
function swapStep(current, limit, liquidity, specified, fee, aToB, exactInput) {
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

prices.forEach((value, tick) => record("tick_price", `tick-${tick - maxTick}`, [tick, value]));
record("tick_price", "above-tick-domain", [8193, 0], 5);
record("tick_price", "unsigned-max-is-not-negative-one", [(1n << 64n) - 1n, 0], 5);
record("tick_price", "incorrect-rounded-tick-price", [4097, price(1) + 1n], 5);

for (const tick of [-4096, -4095, -2048, -1234, -60, -2, -1, 0, 1, 2, 60, 1023, 2048, 4095, 4096]) {
    const boundary = price(tick);
    for (const offset of [-1n, 0n, 1n]) {
        const value = boundary + offset;
        const expected = prices.findLastIndex(candidate => candidate <= value);
        const admitted = value >= minPrice && value <= maxPrice;
        record("inverse_tick", `inverse-${tick}-${offset}`, [value, admitted ? expected : 0], admitted ? 0 : 5);
    }
    for (const spacing of [0, 1, 3, 60, 4096, 4097]) {
        record("spacing", `spacing-${tick}-${spacing}`, [
            tick + maxTick, spacing, spacing > 0 && spacing <= maxTick && tick % spacing === 0,
        ]);
    }
}
record("inverse_tick", "price-u128-max", [(1n << 128n) - 1n, 0], 5);
record("spacing", "noncanonical-index", [8193, 1, false]);

const lower = price(-900);
const upper = price(900);
for (const current of [minPrice, lower, price(0), upper, maxPrice]) {
    for (const liquidity of [0n, 1n, 54321n, maxUnits]) {
        for (const roundUp of [false, true]) {
            const amounts = rangeAmounts(lower, upper, current, liquidity, roundUp);
            record("amounts", `amounts-${current}-${liquidity}-${roundUp}`, [lower, upper, current, liquidity, roundUp, ...amounts]);
        }
    }
    for (const [maxA, maxB] of [[0n, 0n], [0n, 21n], [1n, 1n], [10000n, 100n], [maxUnits, maxUnits]]) {
        const liquidity = lastTrue(maxUnits, candidate => {
            const [a, b] = rangeAmounts(lower, upper, current, candidate, true);
            return a <= maxA && b <= maxB;
        });
        record("liquidity", `liquidity-${current}-${maxA}-${maxB}`, [lower, upper, current, maxA, maxB, liquidity]);
    }
}
record("amounts", "reversed-range", [upper, lower, scale, 1, true, 0, 0], 5);
record("amounts", "overflow-domain-liquidity", [lower, upper, scale, (1n << 128n) - 1n, true, 0, 0], 5);
record("liquidity", "equal-boundary", [scale, scale, scale, 1, 1, 0], 5);
record("liquidity", "funding-above-domain", [lower, upper, scale, maxUnits + 1n, 1, 0], 5);

function recordStep(id, current, limit, liquidity, specified, fee, aToB, exactInput) {
    const [next, out, net, feePaid, reached] = swapStep(current, limit, liquidity, specified, fee, aToB, exactInput);
    record("step", id, [current, limit, liquidity, specified, fee, aToB, exactInput, next, net, out, feePaid, reached]);
}

for (const aToB of [false, true]) {
    for (const exactInput of [false, true]) {
        for (const liquidity of [1n, maxUnits]) {
            for (const specified of [0n, 1n, 12345n, maxUnits]) {
                for (const fee of [0n, 30n, 9999n]) {
                    recordStep(`step-${aToB}-${exactInput}-${liquidity}-${specified}-${fee}`,
                        scale, aToB ? minPrice : maxPrice, liquidity, specified, fee, aToB, exactInput);
                }
            }
        }
        recordStep(`same-price-${aToB}-${exactInput}`, scale, scale, 100000n, 1n, 30n, aToB, exactInput);
        recordStep(`price-unit-${aToB}-${exactInput}`, scale, scale + (aToB ? -1n : 1n), maxUnits, 1n, 1n, aToB, exactInput);
        const limit = aToB ? minPrice : maxPrice;
        const [next, out, net, feePaid, reached] = swapStep(scale, limit, maxUnits, 12345n, 30n, aToB, exactInput);
        record("step", `incorrect-one-unit-payout-${aToB}-${exactInput}`,
            [scale, limit, maxUnits, 12345n, 30n, aToB, exactInput, next, net, out + 1n, feePaid, reached], 5);
    }
}
for (const [id, current, limit, liquidity, specified, fee, aToB] of [
    ["zero-liquidity", scale, minPrice, 0, 1, 30, true],
    ["price-below-domain", minPrice - 1n, minPrice, 1, 1, 30, false],
    ["price-above-domain", scale, maxPrice + 1n, 1, 1, 30, false],
    ["wrong-direction", scale, minPrice, 1, 1, 30, false],
    ["overflow-domain-amount", scale, minPrice, 1, (1n << 128n) - 1n, 30, true],
    ["fee-at-denominator", scale, minPrice, 1, 1, 10000, true],
]) {
    record("step", id, [current, limit, liquidity, specified, fee, aToB, true, 0, 0, 0, 0, false], 5);
}

process.stdout.write(JSON.stringify(cases, (_, value) => typeof value === "bigint" ? value.toString() : value));
