// Reference journal keeps physical assets, classified reserves and owners'
// claim supply as independent accounts.
import { readFileSync } from 'node:fs';

const input = JSON.parse(readFileSync(0, 'utf8'));
const vaults = new Map(input.vaults.map(([id, asset, custody, principal, fees, backing]) => [
    id, { asset, custody: BigInt(custody), principal: BigInt(principal), fees: BigInt(fees), backing: BigInt(backing) },
]));
const claims = new Map(input.claims.map(([id, owner, amount]) => [`${id}/${owner}`, BigInt(amount)]));
const wallets = new Map(input.wallets.map(([asset, owner, amount]) => [`${asset}/${owner}`, BigInt(amount)]));
const add = (map, key, delta) => {
    const amount = (map.get(key) ?? 0n) + delta;
    if (amount < 0n) throw new Error(`negative journal entry ${key}`);
    if (amount === 0n) map.delete(key);
    else map.set(key, amount);
};
const transitions = [];
for (const [id, owner, action, amount, other] of input.operations) {
    const value = BigInt(amount);
    const balances = vaults.get(id);
    const claim = `${id}/${owner}`;
    const wallet = `${balances.asset}/${owner}`;
    switch (action) {
        case 'deposit':
            add(wallets, wallet, -value);
            add(claims, claim, value);
            balances.custody += value;
            balances.backing += value;
            break;
        case 'transfer':
            add(claims, claim, -value);
            add(claims, `${id}/${other}`, value);
            break;
        case 'settle':
            add(claims, claim, -value);
            balances.backing -= value;
            balances.principal += value;
            break;
        case 'redeem':
        case 'redeem_to':
            add(claims, claim, -value);
            balances.backing -= value;
            balances.custody -= value;
            add(wallets, action === 'redeem' ? wallet : `${balances.asset}/${other}`, value);
            break;
        default:
            throw new Error(action);
    }
    const total = [...claims].filter(([key]) => Number(key.split('/')[0]) === id)
        .reduce((sum, [, amount]) => sum + amount, 0n);
    if (balances.backing !== total || balances.custody < balances.backing + balances.principal + balances.fees) {
        throw new Error('reference journal does not balance');
    }
    transitions.push([balances.custody, balances.principal, balances.backing].map(String));
}
const tuples = map => [...map].map(([key, amount]) => [...key.split('/').map(Number), String(amount)]);
process.stdout.write(JSON.stringify({ transitions, claims: tuples(claims), wallets: tuples(wallets) }));
