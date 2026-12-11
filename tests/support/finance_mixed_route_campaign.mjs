// Independent state-transition and route-partition oracle for the mixed route campaign.
import { readFileSync } from "node:fs";
import { prices, rangeAmounts, swapStep } from "./finance_concentrated_reference_math.mjs";

const request = JSON.parse(readFileSync(0, "utf8"));
const stock = 1_000_000n;
const fee = 30n;
const basis = 10000n;
const liquidity = 7000n;
const bounds = [4036, 4156];
const q64 = 1n << 64n;
const indices = [0, 1];
const ceil = (n, d) => (n + d - 1n) / d;

function plan(seed) {
    let word = BigInt(seed);
    const mask = (1n << 64n) - 1n;
    function draw(bound) {
        word = (word + 0x9e3779b97f4a7c15n) & mask;
        const a = ((word ^ (word >> 30n)) * 0xbf58476d1ce4e5b9n) & mask;
        const b = ((a ^ (a >> 27n)) * 0x94d049bb133111ebn) & mask;
        return Number((b ^ (b >> 31n)) % BigInt(bound));
    }
    return [
        [1, false, false], [0, false, false],
        [1, true, false], [0, true, false],
        [0, false, true], [1, true, true],
        [1, false, false], [0, true, false],
    ].map(([signer, reverse, exact_input]) => ({
        signer, reverse, exact_input, amount: exact_input ? 26 + draw(7) : 12 + draw(7), limit: exact_input ? 10 : 55,
    }));
}

function opening(middle) {
    if (!indices.includes(middle)) throw new Error("invalid middle axis");
    const principal = rangeAmounts(...bounds.map(tick => prices[tick]), prices[4096], liquidity, true).map(String);
    const fixed = () => ({ reserves: ["20000", "20000"], lp_supply: "20000", fee_bps: 30, revision: 0 });
    const range = () => ({
        price: String(prices[4096]), tick: 4096, liquidity: 7000, principal: [...principal], fee_inventory: ["0", "0"],
        fee_growth: ["0", "0"], surplus: ["0", "0"], revision: 1,
    });
    return {
        middle, fixed: [fixed(), fixed()], range: [range(), range()],
        wallets: [
            [stock - 60000n, stock - 60000n - 2n * BigInt(principal[middle]), stock - 20000n - 2n * BigInt(principal[1 - middle])].map(String),
            ["20000", "20000", "20000"],
        ],
    };
}

function fixedSwap(pool, sold, quantity, exact) {
    const balance = pool.reserves.map(BigInt);
    const [x, y] = [balance[sold], balance[1 - sold]];
    if (!exact && quantity >= y) return null;
    const n = quantity * (basis - fee);
    const paid = exact ? quantity : ceil(x * quantity * basis, (y - quantity) * (basis - fee));
    const out = exact ? y * n / (x * basis + n) : quantity;
    if (!out) return null;
    balance[sold] += paid;
    balance[1 - sold] -= out;
    return { amounts: [paid, out], state: { ...pool, reserves: balance.map(String), revision: pool.revision + 1 } };
}

function rangeSwap(pool, sold, quantity, exact) {
    const start = BigInt(pool.price);
    const edge = prices[bounds[sold]];
    const [price, out, input, charged] = swapStep(start, edge, liquidity, quantity, fee, sold === 0, exact);
    const gross = input + charged;
    if (!out || price === edge || exact && gross !== quantity || !exact && out !== quantity) return null;
    const principal = pool.principal.map(BigInt);
    const fees = pool.fee_inventory.map(BigInt);
    const growth = pool.fee_growth.map(BigInt);
    if (principal[1 - sold] < out) return null;
    principal[sold] += input;
    principal[1 - sold] -= out;
    fees[sold] += charged;
    growth[sold] += charged * q64 / liquidity;
    return { amounts: [gross, out], state: {
        ...pool, price: String(price), tick: prices.findLastIndex(value => value <= price),
        principal: principal.map(String), fee_inventory: fees.map(String), fee_growth: growth.map(String), revision: pool.revision + 1,
    } };
}

function branch(state, command, fixed, range, share) {
    const exact = command.exact_input;
    const fixedLeg = amount => fixedSwap(state.fixed[fixed], Number(command.reverse), amount, exact);
    const rangeLeg = amount => rangeSwap(state.range[range], command.reverse ? 1 - state.middle : state.middle, amount, exact);
    const path = command.reverse ? [rangeLeg, fixedLeg] : [fixedLeg, rangeLeg];
    const start = Number(!exact);
    const first = path[start](BigInt(share));
    const second = first && path[1 - start](first.amounts[start === 0 ? 1 : 0]);
    if (!second) return null;
    const ordered = exact ? [first, second] : [second, first];
    const switched = Number(command.reverse);
    return { fixed, range, legs: ordered.map(leg => leg.amounts.map(Number)),
        fixed_after: ordered[switched].state, range_after: ordered[1 - switched].state };
}

function totals(paths) {
    return paths.reduce(([sold, middle, bought], path) =>
        [sold + path.legs[0][0], middle + path.legs[0][1], bought + path.legs[1][1]], [0, 0, 0]);
}

function evaluate(state, command, allocations) {
    let best;
    for (const range of indices) {
        for (let part = 1; part < command.amount; part++) {
            const paths = [branch(state, command, 0, range, part), branch(state, command, 1, 1 - range, command.amount - part)];
            if (paths.some(path => !path)) continue;
            const [sold, , bought] = totals(paths);
            if (command.exact_input ? sold !== command.amount || bought < command.limit : bought !== command.amount || sold > command.limit) continue;
            const score = command.exact_input ? bought : -sold;
            if (best === undefined || score > best) best = score;
        }
    }
    if (best === undefined) throw new Error("no independent in-range split");
    const paths = allocations.map(({ fixed, range, share }) => branch(state, command, fixed, range, share));
    if (paths.length !== 2 || paths.some(path => !path) || paths[0].fixed === paths[1].fixed || paths[0].range === paths[1].range) {
        throw new Error("split did not use four different pools");
    }
    const [sold, middle, bought] = totals(paths);
    if (command.exact_input ? sold !== command.amount || bought !== best : bought !== command.amount || sold !== -best) {
        throw new Error("committed allocation differs from independent exhaustive split optimum");
    }
    const next = structuredClone(state);
    for (const path of paths) {
        next.fixed[path.fixed] = path.fixed_after;
        next.range[path.range] = path.range_after;
    }
    const wallet = next.wallets[command.signer].map(BigInt);
    const endpoint = command.reverse ? 2 : 0;
    wallet[endpoint] -= BigInt(sold);
    wallet[2 - endpoint] += BigInt(bought);
    if (wallet[endpoint] < 0n) throw new Error("unfunded generated wallet debit");
    next.wallets[command.signer] = wallet.map(String);
    checkStock(next);
    return { amounts: [sold, bought], intermediate: middle, paths, state: next };
}

function checkStock(state) {
    const balances = [0n, 0n, 0n];
    for (const wallet of state.wallets) wallet.forEach((amount, axis) => balances[axis] += BigInt(amount));
    for (const pool of state.fixed) pool.reserves.forEach((amount, axis) => balances[axis] += BigInt(amount));
    for (const pool of state.range) {
        for (const side of indices) {
            balances[side === state.middle ? 1 : 2] += BigInt(pool.principal[side]) + BigInt(pool.fee_inventory[side]);
        }
    }
    if (balances.some(amount => amount !== stock)) throw new Error("mixed route did not conserve all three assets");
}

const result = request.allocations === undefined
    ? { commands: plan(request.seed), state: opening(request.middle) }
    : evaluate(request.state, request.command, request.allocations);
process.stdout.write(JSON.stringify(result));
