// Independent complete-tick ledger for the generated signed range campaign.
import { readFileSync } from "node:fs";
import { prices, rangeAmounts, swapStep } from "./finance_concentrated_reference_math.mjs";

const plan = JSON.parse(readFileSync(0, "utf8"));
const q64 = 1n << 64n;
const assets = [0, 1];
const pair = () => [0n, 0n];
const sum = values => values.reduce((total, value) => total + value, 0n);
const principal = pair();
const feeInventory = pair();
const growth = pair();
const wallets = [[50_000n, 50_000n], [50_000n, 50_000n]];
const positions = plan.openings.map(({ owner, bounds, liquidity }) => ({
    owner, bounds, liquidity: BigInt(liquidity),
    inside: pair(), checkpoint: pair(), owed: pair(), fraction: pair(),
}));
const outside = new Map(positions.flatMap(position => position.bounds.map(tick => [tick, pair()])));
const boundaries = Array.from(outside.keys()).sort((a, b) => a - b);
let price = prices[4096];
let revision = 0;

function active(left = false) {
    return positions.filter(position => {
        const [lower, upper] = position.bounds.map(tick => prices[tick]);
        return left ? lower < price && price <= upper : lower <= price && price < upper;
    });
}

function creditFee(asset, amount, live) {
    const liquidity = sum(live.map(position => position.liquidity));
    if (liquidity === 0n) throw new Error("campaign leaves funded ranges");
    const accrued = amount * q64 / liquidity;
    growth[asset] += accrued;
    feeInventory[asset] += amount;
    for (const position of live) position.inside[asset] += accrued;
}

function accrued(position) {
    const credit = assets.map(i => (position.inside[i] - position.checkpoint[i]) * position.liquidity + position.fraction[i]);
    return [assets.map(i => position.owed[i] + credit[i] / q64), credit.map(amount => amount % q64)];
}

function crystallize(position) {
    [position.owed, position.fraction] = accrued(position);
    position.checkpoint = [...position.inside];
}

function fund(position, change) {
    const adding = change > 0n;
    const [lower, upper] = position.bounds.map(tick => prices[tick]);
    const amounts = rangeAmounts(lower, upper, price, adding ? change : -change, adding);
    crystallize(position);
    position.liquidity += change;
    if (position.liquidity <= 0n) throw new Error("campaign retires an initialized tick");
    for (const i of assets) {
        principal[i] += adding ? amounts[i] : -amounts[i];
        wallets[position.owner][i] -= adding ? amounts[i] : -amounts[i];
    }
    return amounts;
}

function cross(tick, crossings) {
    outside.set(tick, assets.map(i => growth[i] - outside.get(tick)[i]));
    crossings.push(tick);
}

function swap(command, owner) {
    const { left, exact_input } = command;
    const sold = Number(!left);
    const limit = prices[command.limit];
    let remaining = BigInt(command.amount);
    let gross = 0n;
    let receive = 0n;
    const crossings = [];
    while (remaining !== 0n && price !== limit) {
        const tick = left
            ? boundaries.findLast(tick => prices[tick] < price && prices[tick] >= limit)
            : boundaries.find(tick => prices[tick] > price && prices[tick] <= limit);
        const target = tick === undefined ? limit : prices[tick];
        const live = active(left);
        const liquidity = sum(live.map(position => position.liquidity));
        const [next, output, net, fee] = swapStep(price, target, liquidity, remaining, 30n, left, exact_input);
        if (next === price) break;
        const start = boundaries.find(tick => prices[tick] === price);
        if (left && start !== undefined) cross(start, crossings);
        principal[sold] += net;
        principal[1 - sold] -= output;
        wallets[owner][sold] -= net + fee;
        wallets[owner][1 - sold] += output;
        creditFee(sold, fee, live);
        if (!left && tick !== undefined && prices[tick] === next) cross(tick, crossings);
        price = next;
        gross += net + fee;
        receive += output;
        remaining -= exact_input ? net + fee : output;
    }
    const cap = BigInt(command.cap);
    if ((exact_input && receive < cap) || (!exact_input && (remaining !== 0n || gross > cap))) {
        throw new Error(`generated swap outside its signed amount limits: ${JSON.stringify(command)}`);
    }
    if (crossings.length === 0) throw new Error(`generated swap did not exercise a tick: ${JSON.stringify(command)}`);
    return { gross, receive, crossings };
}

function snapshot() {
    const claims = positions.map(position => accrued(position)[0]);
    for (const i of assets) {
        if (principal[i] < 0n || sum(claims.map(owed => owed[i])) > feeInventory[i]) throw new Error("pool insolvent");
        if (wallets.some(wallet => wallet[i] < 0n)) throw new Error("owner spends more than their wallet");
        if (sum(wallets.map(wallet => wallet[i])) + principal[i] + feeInventory[i] !== 100_000n) throw new Error("asset conservation");
    }
    return {
        price, revision, tick: prices.findLastIndex(value => value <= price),
        liquidity: sum(active().map(position => position.liquidity)),
        principal: [...principal], inventory: [...feeInventory], growth: [...growth],
        wallets: wallets.map(wallet => [...wallet]),
        positions: positions.map((position, index) => ({
            liquidity: position.liquidity, checkpoint: [...position.checkpoint], owed: [...position.owed], fraction: [...position.fraction],
            claimable: claims[index],
        })),
        ticks: boundaries.map(tick => {
            const arriving = sum(positions.filter(position => position.bounds[0] === tick).map(position => position.liquidity));
            const leaving = sum(positions.filter(position => position.bounds[1] === tick).map(position => position.liquidity));
            return { tick, gross: arriving + leaving, net: arriving - leaving, outside: [...outside.get(tick)] };
        }),
    };
}

for (const position of positions) {
    const liquidity = position.liquidity;
    position.liquidity = 0n;
    fund(position, liquidity);
    revision++;
}
const opening = snapshot();
const postings = plan.commands.map(command => {
    const position = positions[command.position];
    let effect;
    switch (command.kind) {
        case "donate": {
            for (const i of assets) {
                const amount = BigInt(command.amounts[i]);
                wallets[0][i] -= amount;
                creditFee(i, amount, active());
            }
            effect = {};
            break;
        }
        case "swap": {
            const withdrawal = command.withdraw === 0 ? pair() : fund(position, -BigInt(command.withdraw));
            const fills = swap(command, position.owner);
            const deposit = fund(position, BigInt(command.deposit));
            effect = { ...fills, withdrawal, deposit };
            break;
        }
        case "collect": {
            crystallize(position);
            const paid = position.owed;
            for (const i of assets) {
                feeInventory[i] -= paid[i];
                wallets[position.owner][i] += paid[i];
            }
            position.owed = pair();
            effect = { paid };
            break;
        }
        default:
            throw new Error(`unknown command ${command.kind}`);
    }
    revision++;
    return { effect, accounts: snapshot() };
});
process.stdout.write(JSON.stringify({ opening, postings }, (_, value) => typeof value === "bigint" ? value.toString() : value));
