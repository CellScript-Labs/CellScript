// Independent principal, fee, and wallet accounting for signed Position migrations.
import { readFileSync } from "node:fs";
import { prices, rangeAmounts, swapStep } from "./finance_concentrated_reference_math.mjs";

const seed = BigInt(readFileSync(0, "utf8").trim());
let word = seed;
const mask = (1n << 64n) - 1n;
const q64 = 1n << 64n;
const assets = [0, 1];
const supply = 1_000_000n;
const zero = () => [0n, 0n];

function draw(bound) {
    word = (word + 0x9e3779b97f4a7c15n) & mask;
    const a = ((word ^ (word >> 30n)) * 0xbf58476d1ce4e5b9n) & mask;
    const b = ((a ^ (a >> 27n)) * 0x94d049bb133111ebn) & mask;
    return Number((b ^ (b >> 31n)) % BigInt(bound));
}

function previousPosition(spacing, fee) {
    const bounds = [4096 - spacing, 4096 + spacing];
    const price = prices[4096];
    const shares = 7000;
    return {
        bounds, fee, price, shares, revision: 1,
        principal: rangeAmounts(...bounds.map(tick => prices[tick]), price, BigInt(shares), true),
        inventory: zero(), growth: zero(), checkpoint: zero(), owed: zero(), fraction: zero(),
    };
}

const source = previousPosition(120, 30);
const target = previousPosition(60, 45);
const owner = assets.map(side => supply - 20_000n - source.principal[side] - target.principal[side]);
const trader = [20_000n, 20_000n];
const records = [];

function accrued(pool) {
    return assets.map(side => (pool.growth[side] - pool.checkpoint[side]) * BigInt(pool.shares) + pool.fraction[side]);
}

function crystallize(pool) {
    const earned = accrued(pool);
    for (const side of assets) {
        pool.owed[side] += earned[side] / q64;
        pool.fraction[side] = earned[side] % q64;
        pool.checkpoint[side] = pool.growth[side];
    }
}

function state() {
    const pools = [source, target].map(pool => {
        const earned = accrued(pool);
        const claimable = assets.map(side => pool.owed[side] + earned[side] / q64);
        if (claimable.some((amount, side) => amount > pool.inventory[side])) throw new Error("unbacked Position entitlement");
        return {
            bounds: pool.bounds, price: pool.price.toString(), tick: prices.findLastIndex(value => value <= pool.price),
            liquidity: pool.shares, revision: pool.revision, principal: pool.principal.map(String),
            inventory: pool.inventory.map(String), growth: pool.growth.map(String), checkpoint: pool.checkpoint.map(String),
            owed: pool.owed.map(String), fraction: pool.fraction.map(String), claimable: claimable.map(String),
        };
    });
    for (const side of assets) {
        const amounts = [owner[side], trader[side], source.principal[side], target.principal[side], source.inventory[side], target.inventory[side]];
        if (amounts.some(amount => amount < 0n) || amounts.reduce((a, b) => a + b) !== supply) throw new Error("asset supply mismatch");
    }
    return { pools, wallets: [owner.map(String), trader.map(String)] };
}

function record(command, effect) {
    records.push({ command, effect, state: state() });
}

function donate(pool, wallet, amounts) {
    for (const side of assets) {
        wallet[side] -= BigInt(amounts[side]);
        pool.inventory[side] += BigInt(amounts[side]);
        pool.growth[side] += BigInt(amounts[side]) * q64 / BigInt(pool.shares);
    }
}

function sourceDonation(amounts) {
    donate(source, owner, amounts);
    source.revision++;
    record({ kind: "donate", amounts }, { amounts });
}

function order(left, exact_input, amount) {
    return { left, exact_input, amount, limit: exact_input ? 1 : 12 };
}

function swap(pool, wallet, { left, exact_input, amount, limit }) {
    const sold = Number(!left);
    const edge = prices[pool.bounds[sold]];
    const [price, received, principal, fees] = swapStep(pool.price, edge, BigInt(pool.shares), BigInt(amount), BigInt(pool.fee), left, exact_input);
    const paid = principal + fees;
    if (received === 0n || price === edge ||
        (exact_input ? paid !== BigInt(amount) || received < BigInt(limit) : received !== BigInt(amount) || paid > BigInt(limit))) {
        throw new Error("generated swap exceeded the signed in-range terms");
    }
    wallet[sold] -= paid;
    if (wallet[sold] < 0n) throw new Error("order spent funds that were not available at its prefix");
    wallet[1 - sold] += received;
    pool.principal[sold] += principal;
    pool.principal[1 - sold] -= received;
    pool.inventory[sold] += fees;
    pool.growth[sold] += fees * q64 / BigInt(pool.shares);
    pool.price = price;
    return [Number(paid), Number(received)];
}

function pair(left) {
    const orders = [order(left, true, 8 + draw(3)), order(!left, false, 3 + draw(2))];
    const donations = [[0, 1], [1, 0], [0, 1]];
    donate(target, trader, donations[0]);
    const first = swap(target, trader, orders[0]);
    donate(target, trader, donations[1]);
    const intermediate = trader.map(String);
    const second = swap(target, trader, orders[1]);
    donate(target, trader, donations[2]);
    target.revision++;
    record({ kind: "pair", orders, donations }, { amounts: [first, second], intermediate });
}

function migrate(withdraw, deposit, rebalance) {
    crystallize(source);
    const withdrawn = rangeAmounts(...source.bounds.map(tick => prices[tick]), source.price, BigInt(withdraw), false);
    const available = [...withdrawn];
    source.shares -= withdraw;
    for (const side of assets) source.principal[side] -= withdrawn[side];
    const traded = rebalance && swap(target, available, rebalance);
    crystallize(target);
    const funded = rangeAmounts(...target.bounds.map(tick => prices[tick]), target.price, BigInt(deposit), true);
    target.shares += deposit;
    const refund = assets.map(side => available[side] - funded[side]);
    for (const side of assets) {
        target.principal[side] += funded[side];
        if (withdrawn[side] < 1n || funded[side] > 16n || refund[side] < 0n) throw new Error("migration exceeds proceeds or signed bounds");
        owner[side] += refund[side];
    }
    source.revision++;
    target.revision++;
    const effect = {
        withdrawn_principal: withdrawn.map(Number), funded_principal: funded.map(Number), refund: refund.map(Number),
        liquidity_after: [source.shares, target.shares], fees_retained_in_source: source.owed.map(Number),
        fractional_carry_in_source: source.fraction.map(String),
    };
    if (traded) effect.swap_gross_input_and_output = traded;
    record({ kind: "migrate", withdraw, deposit, rebalance }, effect);
}

function collect(pool, index) {
    if (pool.shares > 0) crystallize(pool);
    const paid = [...pool.owed];
    if (paid.some(amount => amount <= 0n)) throw new Error("no two-sided fees to collect");
    for (const side of assets) {
        pool.inventory[side] -= paid[side];
        pool.owed[side] = 0n;
        owner[side] += paid[side];
    }
    pool.revision++;
    record({ kind: "collect", pool: index }, { paid: paid.map(Number) });
}

const opening = state();
sourceDonation([56 + draw(10), 29 + draw(9)]);
pair(false);
migrate(1_660 + draw(180), 870 + draw(100), order(true, true, 5 + draw(2)));
migrate(1_660 + draw(180), 965 + draw(90), null);
sourceDonation([5 + draw(7), 5 + draw(6)]);
pair(true);
migrate(1_660 + draw(180), 870 + draw(100), order(false, false, 3 + draw(2)));
migrate(source.shares, 1080 + draw(80), order(true, false, 3 + draw(2)));
collect(source, 0);
collect(target, 1);

process.stdout.write(JSON.stringify({ seed: seed.toString(), opening, records }));
