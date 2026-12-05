// Independent state and wallet journal in exact integer arithmetic.
import { readFileSync } from 'node:fs';

const input = JSON.parse(readFileSync(0, 'utf8'));
const BPS = 10000n;
const markets = new Map(input.markets.map(([pool, assets, shares, a, b, supply, fee]) => [
    pool, { assets, shares, amounts: [BigInt(a), BigInt(b), BigInt(supply)], fee: BigInt(fee) },
]));
const wallets = new Map(input.holdings.map(([owner, asset, amount]) => [`${owner}/${asset}`, BigInt(amount)]));
const ceil = (n, d) => (n + d - 1n) / d;
const edges = [];
for (const [owner, id, action, side, x, y] of input.operations) {
    const market = markets.get(id);
    const before = [...market.amounts];
    const out = 1 - side;
    const retained = BPS - market.fee;
    const amount = BigInt(x);
    const other = BigInt(y);
    switch (action) {
        case 'in': {
            const eff = amount * retained;
            market.amounts[side] += amount;
            market.amounts[out] -= before[out] * eff / (before[side] * BPS + eff);
            break;
        }
        case 'out':
            market.amounts[side] += ceil(before[side] * amount * BPS, (before[out] - amount) * retained);
            market.amounts[out] -= amount;
            break;
        case 'add': {
            const offers = [amount, other];
            const shares = offers.map((cap, asset) => cap * before[2] / before[asset]).reduce((a, b) => a < b ? a : b);
            for (let asset = 0; asset < 2; asset += 1) market.amounts[asset] += ceil(shares * before[asset], before[2]);
            market.amounts[2] += shares;
            break;
        }
        case 'remove':
            for (let asset = 0; asset < 2; asset += 1) market.amounts[asset] -= amount * before[asset] / before[2];
            market.amounts[2] -= amount;
            break;
        case 'donate':
            market.amounts[0] += amount;
            market.amounts[1] += other;
            break;
        default:
            throw new Error(`unknown test operation: ${action}`);
    }
    const assets = [...market.assets, market.shares];
    for (const [slot, asset] of assets.entries()) {
        const key = `${owner}/${asset}`;
        const offset = market.amounts[slot] - before[slot];
        const post = (wallets.get(key) ?? 0n) + (slot < 2 ? -offset : offset);
        if (post < 0n) throw new Error(`model wallet overdraw: ${key}`);
        if (post === 0n) wallets.delete(key);
        else wallets.set(key, post);
    }
    edges.push([before, [...market.amounts]].map(values => values.map(String)));
}
const result = {
    edges,
    holdings: [...wallets].map(([key, amount]) => [...key.split('/').map(Number), String(amount)]),
};
process.stdout.write(JSON.stringify(result));
