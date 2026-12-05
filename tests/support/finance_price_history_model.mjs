// Reference walks every discrete time unit rather than interpolating segments.
import { readFileSync } from 'node:fs';

const input = JSON.parse(readFileSync(0, 'utf8'));
const samples = input.samples;
const results = input.windows.map(([start, end]) => {
    const totals = [0n, 0n, 0n];
    const provenance = new Set();
    for (let unit = start; unit < end; unit += 1) {
        const sample = samples.findLast(observation => observation.time <= unit);
        if (!sample || sample.active_liquidity === 0) return null;
        provenance.add(sample.sequence);
        totals[0] += BigInt(sample.price_q32);
        totals[1] += BigInt(sample.tick);
        totals[2] += BigInt(sample.active_liquidity);
    }
    const duration = BigInt(end - start);
    const roundedTick = totals[1] < 0n
        ? (totals[1] - duration + 1n) / duration
        : totals[1] / duration;
    return {
        price_q32: String(totals[0] / duration),
        tick: Number(roundedTick),
        liquidity: String(totals[2] / duration),
        provenance: [...provenance],
    };
});
process.stdout.write(JSON.stringify(results));
