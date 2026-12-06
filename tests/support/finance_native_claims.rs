use super::*;
use ckb_testtool::ckb_types::core::{Capacity, TransactionView};
use claim_accounting::Asset;
use claim_cells::NativeClaimCells;

const CKB: u64 = 100_000_000;

fn occupied(cell: &Cell) -> u64 {
    cell.0.occupied_capacity(Capacity::bytes(cell.1.len()).unwrap()).unwrap().as_u64()
}

fn with_capacity(mut cell: Cell, capacity: u64) -> Cell {
    cell.0 = cell.0.as_builder().capacity(capacity).build();
    cell
}

struct NativeVault {
    layout: NativeClaimCells,
    point: packed::OutPoint,
    supply: u64,
    revision: u64,
}

impl NativeVault {
    fn state(layout: &NativeClaimCells, programs: &Programs, supply: u64, revision: u64) -> Cell {
        let data = programs.claims.data("ClaimVault", &layout.vault_fields(u128::from(supply), revision));
        (layout.vault_output(u128::from(supply)).unwrap(), Bytes::from(data))
    }

    fn ticket(&self, programs: &Programs, owner: u8, amount: u64) -> Cell {
        let data = programs.claims.data("ClaimData", &[("amount", u128::from(amount).to_le_bytes().to_vec())]);
        let ticket = cell(owner_lock(owner), Some(self.layout.claim_type.clone()), data);
        let capacity = occupied(&ticket);
        with_capacity(ticket, capacity)
    }

    fn release(
        &self,
        fixture: &mut Fixture<'_>,
        claim: &packed::OutPoint,
        holder: u8,
        recipient: u8,
        amount: u64,
    ) -> (TransactionView, Vec<packed::OutPoint>, Vec<Cell>) {
        let payout = cell(owner_lock(recipient), None, vec![]);
        let storage = occupied(&payout);
        let sponsor = fixture.funding(recipient);
        let preparation = fixture.ledger.build(
            &[sponsor],
            vec![with_capacity(payout.clone(), storage), cell(owner_lock(recipient), None, vec![])],
            1,
            vec![],
        );
        let funding = fixture.ledger.commit(&preparation, "prepare-exact-payout-occupancy");
        let residual = u64::try_from(fixture.read_amount(claim)).unwrap() - amount;
        let refund =
            if residual > 0 { self.ticket(fixture.programs, holder, residual) } else { cell(owner_lock(holder), None, vec![]) };
        let claim_capacity = u64::from(fixture.ledger.live[claim].0.capacity());
        let outputs = vec![
            Self::state(&self.layout, fixture.programs, self.supply - amount, self.revision + 1),
            with_capacity(payout, storage + amount),
            with_capacity(refund, claim_capacity),
            cell(owner_lock(holder), None, vec![]),
        ];
        let inputs = vec![self.point.clone(), claim.clone(), funding[0].clone(), fixture.funding(holder)];
        let tx = fixture.ledger.build(&inputs, outputs.clone(), 3, fixture.entries(&[0, 1]));
        (tx, inputs, outputs)
    }

    fn continue_at(&mut self, point: &packed::OutPoint, supply: u64) {
        self.point = point.clone();
        self.supply = supply;
        self.revision += 1;
    }
}

#[test]
fn native_claims_pay_from_principal_and_return_claim_cell_capacity() {
    let programs = Programs::compile();
    let mut fixture = Fixture { programs: &programs, ledger: Ledger::new(&programs.all(), &[ALICE, BOB]), nonce: 0 };
    let origin = fixture.funding(ALICE);
    let layout = programs.deploy().open_native(&origin, 0).unwrap();
    let empty = NativeVault::state(&layout, &programs, 0, 0);
    assert_eq!(occupied(&empty), 226 * CKB);
    assert_eq!(u64::from(empty.0.capacity()), occupied(&empty));
    let malformed = fixture.ledger.build(
        std::slice::from_ref(&origin),
        vec![with_capacity(empty.clone(), 226 * CKB + 1), cell(owner_lock(ALICE), None, vec![])],
        1,
        fixture.entries(&[0]),
    );
    fixture.ledger.reject(&malformed, &["Outputs[0].Type"], "native-vault-genesis-requires-exact-storage");
    let genesis = fixture.ledger.build(&[origin], vec![empty, cell(owner_lock(ALICE), None, vec![])], 1, fixture.entries(&[0]));
    let points = fixture.commit(&genesis, "open-native-vault-at-occupied-capacity");
    let mut vault = NativeVault { layout, point: points[0].clone(), supply: 0, revision: 0 };
    let added = 600 * CKB;
    let ticket = vault.ticket(&programs, ALICE, added);
    let funding_capacity = u64::from(fixture.ledger.live[&points[1]].0.capacity());
    let change = funding_capacity - added - occupied(&ticket);
    let outputs = vec![
        NativeVault::state(&vault.layout, &programs, added, 1),
        ticket,
        with_capacity(cell(owner_lock(ALICE), None, vec![]), change),
        cell(owner_lock(ALICE), None, vec![]),
    ];
    let inputs = [vault.point.clone(), points[1].clone(), fixture.funding(ALICE)];
    let mut short = outputs.clone();
    short[0] = with_capacity(short[0].clone(), 226 * CKB + added - 1);
    let tx = fixture.ledger.build(&inputs, short, 3, fixture.entries(&[0, 1]));
    fixture.ledger.reject(&tx, &["Inputs[0].Type"], "native-issuance-excludes-storage-from-backing");
    let mut charged = outputs.clone();
    charged[2] = with_capacity(charged[2].clone(), change - 1);
    let tx = fixture.ledger.build(&inputs, charged, 3, fixture.entries(&[0, 1]));
    fixture.ledger.reject(&tx, &["Inputs[0].Type"], "native-claim-deposit-conserves-its-funding-role");
    let tx = fixture.ledger.build(&inputs, outputs, 3, fixture.entries(&[0, 1]));
    let minted = fixture.commit(&tx, "deposit-native-ckb-and-issue-backed-claim");
    vault.continue_at(&minted[0], added);

    let fee = fixture.funding(ALICE);
    let split = fixture.ledger.build(
        &[minted[1].clone(), fee],
        vec![
            vault.ticket(&programs, ALICE, 400 * CKB),
            vault.ticket(&programs, BOB, 200 * CKB),
            cell(owner_lock(ALICE), None, vec![]),
        ],
        2,
        fixture.entries(&[0]),
    );
    let claims = fixture.commit(&split, "transfer-part-of-native-claim-to-second-holder");
    let (redeem, inputs, outputs) = vault.release(&mut fixture, &claims[1], BOB, ALICE, 125 * CKB);
    let mut old_lock = redeem.witnesses().into_iter().collect::<Vec<_>>();
    let holder = packed::WitnessArgs::from_slice(&old_lock[1].raw_data()).unwrap();
    old_lock[1] = holder.as_builder().lock(None::<Bytes>.pack()).build().as_bytes().pack();
    let unsigned = redeem.as_advanced_builder().set_witnesses(old_lock).build();
    fixture.ledger.reject_signed(&unsigned, &["Inputs[1].Lock"], "native-claim-release-requires-the-holder-signature");

    let mut short = outputs.clone();
    short[1] = with_capacity(short[1].clone(), 186 * CKB - 1);
    let tx = fixture.ledger.build(&inputs, short, 3, fixture.entries(&[0, 1]));
    fixture.ledger.reject(&tx, &["Inputs[0].Type"], "native-claim-payout-excludes-its-storage-top-up");
    let mut short = outputs;
    short[0] = with_capacity(short[0].clone(), (226 + 475) * CKB - 1);
    let tx = fixture.ledger.build(&inputs, short, 3, fixture.entries(&[0, 1]));
    fixture.ledger.reject(&tx, &["Inputs[0].Type"], "native-claim-release-cannot-charge-vault-storage");

    let first = fixture.commit(&redeem, "partially-redeem-native-claim-to-another-wallet");
    vault.continue_at(&first[0], 475 * CKB);
    assert_eq!(fixture.read_amount(&first[2]), u128::from(75 * CKB));
    let (redeem, inputs, mut outputs) = vault.release(&mut fixture, &first[2], BOB, BOB, 75 * CKB);
    outputs[2].0 = outputs[2].0.clone().as_builder().lock(owner_lock(ALICE)).build();
    let redirected = fixture.ledger.build(&inputs, outputs, 3, fixture.entries(&[0, 1]));
    fixture.ledger.reject(&redirected, &["Inputs[0].Type"], "native-claim-capacity-refund-follows-the-holder-lock");
    let second = fixture.commit(&redeem, "redeem-rest-and-refund-claim-capacity");
    let refund = &fixture.ledger.live[&second[2]];
    assert_eq!(refund.0.lock(), owner_lock(BOB));
    assert!(refund.0.type_().is_none() && refund.1.is_empty());
    assert_eq!(u64::from(refund.0.capacity()), occupied(&vault.ticket(&programs, BOB, 75 * CKB)));
    vault.continue_at(&second[0], 400 * CKB);
    let (redeem, _, _) = vault.release(&mut fixture, &claims[0], ALICE, ALICE, 400 * CKB);
    let last = fixture.commit(&redeem, "retire-last-native-claim-and-keep-vault-storage");
    vault.continue_at(&last[0], 0);
    let ending_vault = &fixture.ledger.live[&vault.point];
    assert_eq!(u64::from(ending_vault.0.capacity()), occupied(ending_vault));
    assert_eq!(u128::from_le_bytes(ending_vault.1[64..80].try_into().unwrap()), 0);

    let id = vault.layout.identity();
    assert_eq!(id.asset, Asset::NativeCkb);
    let alice = hash(&owner_lock(ALICE));
    let bob = hash(&owner_lock(BOB));
    let wallet = |owner, amount| WalletAsset { network: NETWORK, asset: Asset::NativeCkb, owner, amount };
    let depositors = [wallet(alice, u128::from(added))];
    let book = Vault { claim: id, balances: VaultBalances::default() };
    let operations = [
        Operation { claim: id, owner: alice, amount: u128::from(added), action: Action::Deposit },
        Operation { claim: id, owner: alice, amount: u128::from(200 * CKB), action: Action::Transfer { recipient: bob } },
        Operation { claim: id, owner: bob, amount: u128::from(125 * CKB), action: Action::RedeemTo { recipient: alice } },
        Operation { claim: id, owner: bob, amount: u128::from(75 * CKB), action: Action::Redeem },
        Operation { claim: id, owner: alice, amount: u128::from(400 * CKB), action: Action::Redeem },
    ];
    let principal = |point| {
        let payout = &fixture.ledger.live[point];
        u128::from(u64::from(payout.0.capacity()) - occupied(payout))
    };
    estimate(&[book], &[], &depositors, &operations)
        .unwrap()
        .reconcile(&[book], &[], &[wallet(alice, principal(&first[1]) + principal(&last[1])), wallet(bob, principal(&second[1]))])
        .unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/native-claims");
    fixture.ledger.archive(&path, &programs.all());
}
