// BigInt reference uses the full product before division.
import { readFileSync } from 'node:fs';

const Q64 = 1n << 64n;
const Max = (1n << 128n) - 1n;
const requests = JSON.parse(readFileSync(0, 'utf8'));
const estimates = requests.map(({ liquidity, checkpoint, inside, global, owed, fraction }) => {
    const amount = BigInt(liquidity);
    const accumulators = [0, 1].map(asset => {
        const delta = BigInt.asUintN(128, BigInt(inside[asset]) - BigInt(checkpoint[asset]));
        if (amount !== 0n && delta > BigInt(global[asset])) return null;
        return BigInt(owed[asset]) * Q64 + BigInt(fraction[asset]) + (amount === 0n ? 0n : delta * amount);
    });
    if (accumulators.some(value => value === null || value / Q64 > Max)) return null;
    return {
        owed: accumulators.map(value => String(value / Q64)),
        fraction: accumulators.map(value => String(value % Q64)),
    };
});
process.stdout.write(JSON.stringify(estimates));
