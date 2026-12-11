use super::*;
use crate::finance_native_pool::{initialise_native, native, occupied, principal, seed_wallets, NativePool};
use claim_cells::NativeClaimCells;

#[path = "finance_native_campaign.rs"]
mod campaign;

const CKB: u128 = 100_000_000;

struct NativeVault {
    cells: NativeClaimCells,
    point: packed::OutPoint,
    ticket: packed::OutPoint,
    supply: u128,
}

fn native_state(cells: &NativeClaimCells, claims: &Program, supply: u128, revision: u64) -> Cell {
    let data = claims.data("ClaimVault", &cells.vault_fields(supply, revision));
    (cells.vault_output(supply).unwrap(), Bytes::from(data))
}

fn set_capacity(mut cell: Cell, capacity: u64) -> Cell {
    cell.0 = cell.0.as_builder().capacity(capacity).build();
    cell
}

fn native_claim_change(cells: &NativeClaimCells, claims: &Program, owner: u8, amount: u128, capacity: u64) -> Cell {
    if amount == 0 {
        return set_capacity(native(owner, 0), capacity);
    }
    let data = claims.data("ClaimData", &[("amount", amount.to_le_bytes().to_vec())]);
    set_capacity(cell(owner_lock(owner), Some(cells.claim_type.clone()), data), capacity)
}

fn issue_native_claims(
    programs: &ClaimPrograms,
    ledger: &mut Ledger,
    origin: packed::OutPoint,
    owner: u8,
    supply: u128,
) -> (NativeVault, packed::OutPoint) {
    let claims = &programs.claims;
    let cells = programs.deployment.open_native(&origin, 0).unwrap();
    let entry = claims.witness(&[Arg::U64(0), Arg::U64(0)]);
    let genesis = ledger.build(&[origin], vec![native_state(&cells, claims, 0, 0), native(owner, 0)], 1, vec![entry.clone()]);
    let opened = ledger.commit(&genesis, "open-native-claim-vault-for-amm");
    let ticket = native_claim_change(&cells, claims, owner, supply, ledger::CELL_CAPACITY);
    let storage = occupied(&ticket);
    let change = principal(ledger, &opened[1]) - supply - u128::from(storage);
    let funding = ledger.seed_funding(owner, 802);
    let outputs =
        vec![native_state(&cells, claims, supply, 1), set_capacity(ticket, storage), native(owner, change), native(owner, 0)];
    let deposit = ledger.build(&[opened[0].clone(), opened[1].clone(), funding], outputs, 3, vec![entry.clone(), entry]);
    let points = ledger.commit(&deposit, "issue-native-claim-from-real-capacity");
    (NativeVault { cells, point: points[0].clone(), ticket: points[1].clone(), supply }, points[2].clone())
}

fn payout_storage(ledger: &mut Ledger, owner: u8, nonce: u32) -> packed::OutPoint {
    let funding = ledger.seed_funding(owner, nonce);
    let preparation = ledger.build(&[funding], vec![native(owner, 0), native(owner, 0)], 1, vec![]);
    ledger.commit(&preparation, "prepare-exact-native-swap-payout-storage")[0].clone()
}

struct Swap<'a> {
    step: &'a Value,
    exact_output: bool,
    ordinal: u32,
}

impl Swap<'_> {
    fn entry(&self, pool: &Program, base: u64, forward: bool) -> packed::Bytes {
        let input = number(self.step, "input");
        let received = number(self.step, "received");
        let (mode, a, b, min_a, min_b) = match (forward, self.exact_output) {
            (true, false) => (5, input, 0, 0, received),
            (false, false) => (6, 0, input, received, 0),
            (true, true) => (7, input, received, 0, 0),
            (false, true) => (8, received, input, 0, 0),
        };
        pool.witness(&[
            Arg::U64(mode),
            Arg::U64(base),
            Arg::U64(base + 1),
            Arg::U128(a),
            Arg::U128(b),
            Arg::U128(0),
            Arg::U128(min_a),
            Arg::U128(min_b),
            Arg::Hash([0; 32]),
        ])
    }
}

fn spend_native(
    ledger: &mut Ledger,
    programs: &Programs,
    claims: &Program,
    pool: &mut NativePool,
    vault: &mut NativeVault,
    swap: Swap<'_>,
) {
    let sold = number(swap.step, "input");
    let bought = number(swap.step, "received");
    let remaining = vault.supply - sold;
    let capacity = ledger.live[&vault.ticket].0.capacity().into();
    let revision = if swap.exact_output { 3 } else { 2 };
    let payment = token(&programs.asset, &pool.cells.token, HOLDER, bought);
    let mut outputs = vec![
        native_state(&vault.cells, claims, remaining, revision),
        payment,
        native_claim_change(&vault.cells, claims, HOLDER, remaining, capacity),
    ];
    outputs.extend(pool.outputs(programs, swap.step, pool.revision + 1));
    outputs.push(native(HOLDER, 0));
    let funding = ledger.seed_funding(HOLDER, swap.ordinal);
    let inputs = [&[vault.point.clone(), vault.ticket.clone()][..], &pool.points, &[funding]].concat();
    let entry = claims.witness(&[Arg::U64(0), Arg::U64(0)]);
    let entries = vec![entry.clone(), entry, swap.entry(&programs.pool, 2, true)];

    if !swap.exact_output {
        let mut short = outputs.clone();
        short[0] = native_state(&vault.cells, claims, remaining + 1, revision);
        short[2] = native_claim_change(&vault.cells, claims, HOLDER, remaining + 1, capacity);
        let tx = ledger.build(&inputs, short, 6, entries.clone());
        ledger.reject(&tx, &["Inputs[0].Type"], "native-vault-burn-must-match-actual-amm-credit");
        let mut wrong = outputs.clone();
        wrong[1] = token(&programs.asset, &pool.cells.token, PROVIDER, bought);
        let tx = ledger.build(&inputs, wrong, 6, entries.clone());
        ledger.reject(&tx, &["Inputs[0].Type", "Inputs[2].Lock"], "native-claim-swap-cannot-redirect-token-payment");
    }

    let tx = ledger.build(&inputs, outputs, 6, entries);
    let name = if swap.exact_output { "native-claim-for-exact-token-output" } else { "swap-exact-native-claim-input-for-token" };
    let points = ledger.commit(&tx, name);
    pool.observe(ledger, &points[3..], swap.step, pool.revision + 1);
    vault.point = points[0].clone();
    vault.ticket = points[2].clone();
    vault.supply = remaining;
    assert_eq!(principal(ledger, &points[0]), remaining);
    assert_eq!(value(ledger, &points[1]), bought);
    assert_eq!(u64::from(ledger.live[&points[2]].0.capacity()), capacity);
}

fn spend_token(ledger: &mut Ledger, programs: &Programs, claims: &Program, pool: &mut NativePool, vault: &mut Vault, swap: Swap<'_>) {
    let sold = number(swap.step, "input");
    let bought = number(swap.step, "received");
    let remaining = vault.supply - sold;
    let revision = if swap.exact_output { 3 } else { 2 };
    let mut outputs = vault.outputs(claims, &programs.reserve, remaining, revision);
    outputs.extend([native(HOLDER, bought), vault.change(claims, remaining)]);
    outputs.extend(pool.outputs(programs, swap.step, pool.revision + 1));
    outputs.push(native(HOLDER, 0));
    let storage = payout_storage(ledger, HOLDER, swap.ordinal);
    let funding = ledger.seed_funding(HOLDER, swap.ordinal + 1);
    let inputs = [&vault.points[..3], &pool.points[..], &[storage, funding]].concat();
    let entry = claims.witness(&[Arg::U64(0), Arg::U64(0)]);
    let entries = vec![entry.clone(), Bytes::new().pack(), entry, swap.entry(&programs.pool, 3, false)];

    if !swap.exact_output {
        let mut short = outputs.clone();
        short[2] = native(HOLDER, bought - 1);
        let tx = ledger.build(&inputs, short, 7, entries.clone());
        ledger.reject(&tx, &["Inputs[0].Type", "Inputs[3].Lock"], "token-claim-native-payout-cannot-include-storage-in-principal");
        let mut wrong = inputs.clone();
        wrong[6] = payout_storage(ledger, PROVIDER, swap.ordinal);
        let tx = ledger.build(&wrong, outputs.clone(), 7, entries.clone());
        ledger.reject(&tx, &["Inputs[3].Lock"], "native-payout-storage-belongs-to-the-signed-holder");
    }

    let tx = ledger.build(&inputs, outputs, 7, entries);
    let name = if swap.exact_output { "token-claim-for-exact-native-output" } else { "swap-exact-token-claim-input-for-native" };
    let points = ledger.commit(&tx, name);
    pool.observe(ledger, &points[4..], swap.step, pool.revision + 1);
    vault.points = [points[0].clone(), points[1].clone(), points[3].clone()].to_vec();
    vault.supply = remaining;
    assert_eq!(value(ledger, &points[1]), remaining);
    assert_eq!(principal(ledger, &points[2]), bought);
}

#[test]
fn claims_fund_both_directions_and_amount_modes_of_a_native_pool() {
    let mut programs = Programs::compile();
    programs.evidence_namespace = "native-claim-swap";
    let deployment = claim_programs(&programs);
    let claims = &deployment.claims;
    let installed = [programs.all().as_slice(), &[&deployment.control, claims]].concat();
    let mut ledger = Ledger::new(&installed, &[PROVIDER, HOLDER, 0x71]);
    let (token, funding) = issue(&mut ledger, &programs.asset, 0x71);
    let [native_provider, native_holder] = seed_wallets(&mut ledger);
    let trace = model_with_reserves(
        [500 * CKB, 500_000],
        &[
            json!({"kind":"swap_a","amount":(20*CKB).to_string()}),
            json!({"kind":"swap_b","amount":"8000"}),
            json!({"kind":"swap_a_out","amount":"5000"}),
            json!({"kind":"swap_b_out","amount":(10*CKB).to_string()}),
        ],
    );
    let mut pool = initialise_native(&programs, &mut ledger, token.clone(), native_provider, funding[0].clone(), &trace[0]);
    let native_supply = number(&trace[1], "input") + number(&trace[3], "input");
    let token_supply = number(&trace[2], "input") + number(&trace[4], "input");
    let (mut a, _) = issue_native_claims(&deployment, &mut ledger, native_holder, HOLDER, native_supply);
    let mut b = open_and_fund(&token, &funding[1], token_supply, 804, &programs, &deployment, &mut ledger);
    spend_native(&mut ledger, &programs, claims, &mut pool, &mut a, Swap { step: &trace[1], exact_output: false, ordinal: 810 });
    spend_token(&mut ledger, &programs, claims, &mut pool, &mut b, Swap { step: &trace[2], exact_output: false, ordinal: 812 });
    spend_native(&mut ledger, &programs, claims, &mut pool, &mut a, Swap { step: &trace[3], exact_output: true, ordinal: 814 });
    spend_token(&mut ledger, &programs, claims, &mut pool, &mut b, Swap { step: &trace[4], exact_output: true, ordinal: 816 });
    assert_eq!([a.supply, b.supply], [0, 0]);
    assert!(ledger.live[&a.ticket].0.type_().is_none() && ledger.live[&b.points[2]].0.type_().is_none());
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/native-claim-swaps");
    ledger.archive(&archive, &installed);
}
