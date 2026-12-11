// Independent ledger for the signed concentrated mixed extension campaign.
import { readFileSync } from "node:fs";
import { prices, rangeAmounts, swapStep } from "./finance_concentrated_reference_math.mjs";

const seed = BigInt(readFileSync(0, "utf8").trim());
let word = seed;
const mask = (1n << 64n) - 1n;
function draw(bound) {
    word = (word + 0x9e3779b97f4a7c15n) & mask;
    const a = ((word ^ (word >> 30n)) * 0xbf58476d1ce4e5b9n) & mask;
    const b = ((a ^ (a >> 27n)) * 0x94d049bb133111ebn) & mask;
    return Number((b ^ (b >> 31n)) % BigInt(bound));
}
const share = 7500n;
const stock = 1_000_000n;
const axes = [0, 1];
const zero = () => [0n, 0n];
const ranges = [
    { bounds: [4036, 4156], shares: 7000n, growth: zero() },
    { bounds: [4156, 4216], shares: 4000n, growth: zero() },
];
const ticks = [4036, 4156, 4216];
const outside = new Map(ticks.map(tick => [tick, zero()]));
const claims = [4000n, 4000n];
const holder = [1000n, 1000n];
const authority = [180n, 180n];
const beneficiary = zero();
const vault = [20n, 20n];
const fees = { lp: zero(), protocol: zero() };
const growth = zero();
const principal = zero();
const wallet = [stock - 5200n, stock - 5200n];
let price = prices[4096];
let revision = 2;
let policyRevision = 0;
let rates = [800, 900];
for (const range of ranges) {
    const minted = rangeAmounts(...range.bounds.map(tick => prices[tick]), price, range.shares, true);
    for (const asset of axes) {
        principal[asset] += minted[asset];
        wallet[asset] -= minted[asset];
    }
}

function active(left = false) {
    const current = ranges.find(({ bounds: [lo, hi] }) =>
        left ? prices[lo] < price && price <= prices[hi] : prices[lo] <= price && price < prices[hi]);
    if (!current) throw new Error("campaign left its funded ranges");
    return current;
}

function cross(tick, crossed) {
    outside.set(tick, axes.map(asset => growth[asset] - outside.get(tick)[asset]));
    crossed.push(tick);
}

function fill(order) {
    const { left, exact_input } = order;
    const limit = prices[order.limit];
    const sold = Number(!left);
    const fee = BigInt(rates[Number(!exact_input)]);
    let remaining = BigInt(order.amount);
    let input = 0n;
    let output = 0n;
    let lp = 0n;
    let protocol = 0n;
    const crossed = [];
    if (left ? limit >= price : limit <= price) throw new Error("generated order has the wrong price direction");
    while (remaining !== 0n && price !== limit) {
        const boundary = left
            ? ticks.findLast(tick => prices[tick] < price && prices[tick] >= limit)
            : ticks.find(tick => prices[tick] > price && prices[tick] <= limit);
        const target = boundary === undefined ? limit : prices[boundary];
        const range = active(left);
        const [next, paid, net, charged] = swapStep(price, target, range.shares, remaining, fee, left, exact_input);
        if (next === price) break;
        const starting = ticks.find(tick => prices[tick] === price);
        if (left && starting !== undefined) cross(starting, crossed);
        const protocolStep = charged * share / 10000n;
        const lpStep = charged - protocolStep;
        const growthStep = lpStep * (1n << 64n) / range.shares;
        principal[sold] += net;
        principal[1 - sold] -= paid;
        fees.lp[sold] += lpStep;
        fees.protocol[sold] += protocolStep;
        growth[sold] += growthStep;
        range.growth[sold] += growthStep;
        if (!left && boundary !== undefined && next === prices[boundary]) cross(boundary, crossed);
        price = next;
        input += net + charged;
        output += paid;
        lp += lpStep;
        protocol += protocolStep;
        remaining -= exact_input ? net + charged : paid;
    }
    if (crossed.length === 0 || (exact_input ? input > BigInt(order.amount) || output < BigInt(order.cap) : remaining !== 0n || input > BigInt(order.cap))) {
        throw new Error(`generated swap outside amount or tick-crossing bounds: ${JSON.stringify(order)}`);
    }
    return { amounts: [input, output], lp, protocol, crossed, sold };
}

// Generate exact-output amounts from a seeded price inside the far interval.
function outputAt(targetTick, left) {
    let start = price;
    let output = 0n;
    const target = prices[targetTick];
    const between = ticks.filter(tick => left ? target < prices[tick] && prices[tick] < start :
        start < prices[tick] && prices[tick] < target);
    if (left) between.reverse();
    for (const end of [...between.map(tick => prices[tick]), target]) {
        const range = ranges.find(({ bounds: [lo, hi] }) =>
            prices[lo] <= (start < end ? start : end) && prices[hi] >= (start < end ? end : start));
        output += rangeAmounts(start < end ? start : end, start < end ? end : start, start, range.shares, false)[Number(left)];
        start = end;
    }
    return Number(output);
}

function snapshot() {
    const claimable = ranges.map(range => range.growth.map(g => g * range.shares >> 64n));
    for (const asset of axes) {
        const sum = [wallet, holder, authority, beneficiary, vault, claims, principal, fees.lp, fees.protocol]
            .map(balance => balance[asset]);
        if (sum.some(amount => amount < 0n) || sum.reduce((a, b) => a + b) !== stock) throw new Error("asset solvency");
        if (claimable[0][asset] + claimable[1][asset] > fees.lp[asset]) throw new Error("Position fee solvency");
    }
    return {
        price: price.toString(), tick: prices.findLastIndex(value => value <= price), liquidity: active().shares, revision,
        principal: [...principal], lp: [...fees.lp], protocol: [...fees.protocol], growth: growth.map(String),
        orders_wallet: [...wallet], claim_holder: [...holder], authority: [...authority], beneficiary: [...beneficiary],
        backing: [...claims], extension: [...vault], claimable,
        ticks: ticks.map(tick => ({ tick, outside: outside.get(tick).map(String) })),
    };
}

const opening = snapshot();
const rounds = [];
for (let i = 0; i < 8; i++) {
    const update = i === 2 || i === 5 ? [300 + draw(170), 680 + draw(170)] : null;
    if (update) {
        policyRevision++;
        rates = update;
    }
    const exact = i % 2 === 0;
    const orders = [
        { left: false, exact_input: exact, amount: exact ? 113 + draw(12) : 36 + draw(6), cap: exact ? 1 : 150,
            limit: 4182 + draw(16), adjustment: exact ? "charge" : "rebate", value: 3 + draw(4) },
        { left: true, exact_input: !exact, amount: exact ? 31 + draw(8) : 112 + draw(12), cap: exact ? 150 : 1,
            limit: 4064 + draw(18), adjustment: exact ? "rebate" : "charge", value: 3 + draw(4) },
    ];
    const claim_order = (i % 4 === 0 || i % 4 === 3) ? 1 : 0;
    const opening_vault = [...vault];
    const opening_wallet = [...wallet];
    const claim_asset = Number(!orders[claim_order].left);
    const opening_claim = [claims[claim_asset], claims[claim_asset]];
    const effects = [];
    let after_first;
    let claim_payout;
    for (let j = 0; j < orders.length; j++) {
        const order = orders[j];
        if (!order.exact_input) order.amount = outputAt(order.left ? 4110 + draw(20) : 4168 + draw(9), order.left);
        const effect = fill(order);
        const [gross, payout] = effect.amounts;
        const sold = effect.sold;
        const adjustment = BigInt(order.value);
        const is_charge = order.adjustment === "charge";
        const upfront = gross + (is_charge ? adjustment : 0n);
        const rebate = is_charge ? 0n : adjustment;
        if (upfront > 200n) throw new Error("upfront wallet cap");
        vault[sold] += is_charge ? adjustment : -adjustment;
        if (vault[sold] < 0n) throw new Error("prefix extension solvency");
        if (j === claim_order) {
            claims[sold] -= upfront;
            holder[sold] += rebate;
            holder[1 - sold] += payout;
            claim_payout = payout;
        } else {
            wallet[sold] += rebate - upfront;
            wallet[1 - sold] += payout;
        }
        effects.push({ ...effect, upfront, rebate });
        if (j === 0) after_first = [...vault];
    }
    revision++;
    rounds.push({ command: { update, orders, claim_order }, effect: {
        revision: policyRevision, claim_order, rates: orders.map(order => rates[Number(!order.exact_input)]),
        amounts: effects.map(e => e.amounts), upfront: effects.map(e => e.upfront), rebates: effects.map(e => e.rebate),
        opening_wallet, closing_wallet: [...wallet], opening_claim, closing_claim: [claims[claim_asset], claims[claim_asset]],
        claim_payout, claim_rebate: effects[claim_order].rebate, opening_vault, after_first, closing_vault: [...vault],
        protocol: effects.map(e => e.protocol), lp_fee: effects.map(e => e.lp), crossings: effects.map(e => e.crossed),
    }, accounts: snapshot() });
}

const withdrawn = [...vault];
const collected = [...fees.protocol];
const redeemed = [...claims];
for (const asset of axes) {
    authority[asset] += vault[asset];
    beneficiary[asset] += fees.protocol[asset];
    holder[asset] += claims[asset];
    claims[asset] = vault[asset] = fees.protocol[asset] = 0n;
}
revision++;
const closing = { withdrawn, collected, redeemed, accounts: snapshot() };
process.stdout.write(JSON.stringify({ seed: seed.toString(), opening, rounds, closing },
    (_, value) => typeof value === "bigint" ? Number(value) : value));
