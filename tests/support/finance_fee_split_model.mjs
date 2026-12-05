// Independent gross search with exact arbitrary-precision arithmetic.
import { readFileSync } from 'node:fs';

const base = 10000n;
const vectors = JSON.parse(readFileSync(0, 'utf8'));
const result = vectors.map(([gross, net, bps, share, charge]) => {
    const grossBudget = BigInt(gross);
    const extension = BigInt(charge);
    const retention = base - BigInt(bps);
    if (retention <= 0n || extension >= grossBudget) return null;
    const budget = grossBudget - extension;
    const wanted = net === null ? budget * retention / base : BigInt(net);
    const effective = offered => offered * retention / base;
    if (wanted === 0n || effective(budget) < wanted) return null;
    let lower = 0n;
    let upper = budget;
    while (lower < upper) {
        const mid = (lower + upper) / 2n;
        if (effective(mid) < wanted) lower = mid + 1n;
        else upper = mid;
    }
    const totalFee = lower - wanted;
    const protocol = totalFee * BigInt(share) / base;
    return [lower + extension, wanted, totalFee - protocol, protocol, budget - lower].map(String);
});
process.stdout.write(JSON.stringify(result));
