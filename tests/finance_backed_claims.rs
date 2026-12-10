//! Signed CKB-VM transactions for issued, transferable, fully backed claims.
#![cfg(all(feature = "cli", not(feature = "wasm")))]

#[path = "../examples/finance_client/claim_accounting.rs"]
#[allow(dead_code)]
mod claim_accounting;
#[path = "../examples/finance_client/claim_cells.rs"]
mod claim_cells;
#[path = "support/finance_ledger.rs"]
#[allow(dead_code)]
mod ledger;
#[path = "support/finance_native_claims.rs"]
mod native_claims;

use cellscript::{ckb_blake2b256, EntryWitnessArg::U64};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};
use claim_accounting::{estimate, sum_fragments, Action, ClaimFragment, Holding, Operation, Vault, VaultBalances, WalletAsset};
use claim_cells::{hash, ClaimCells, ClaimDeployment};
use ledger::{cell, copy_package, owner_lock, Cell, Ledger, Program};
use std::{fs, path::Path};

const NETWORK: [u8; 32] = [0x11; 32];
const ALICE: u8 = 0x65;
const BOB: u8 = 0x66;
const ISSUER_A: u8 = 0x41;
const ISSUER_B: u8 = 0x42;

struct Programs {
    _snapshot: tempfile::TempDir,
    asset: Program,
    reserve: Program,
    state_lock: Program,
    claims: Program,
}

impl Programs {
    fn compile() -> Self {
        let snapshot = tempfile::tempdir().unwrap();
        let finance = snapshot.path().join("finance");
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        copy_package(&examples.join("finance"), &finance);
        copy_package(&examples.join("finance_math"), &snapshot.path().join("finance_math"));
        let asset = Program::compile(&finance.join("asset"), "asset", true);
        let reserve = Program::compile(&finance.join("reserve"), "reserve", false);
        let state_lock = Program::compile(&finance.join("concentrated-state-lock"), "claim-state-lock", false);
        let mut deployment = String::from("module finance_claim_deployment;\n");
        for (function, digest) in [
            ("asset_code_hash", ckb_blake2b256(asset.code())),
            ("reserve_code_hash", ckb_blake2b256(reserve.code())),
            ("state_lock_code_hash", ckb_blake2b256(state_lock.code())),
            ("swap_pool_code_hash", [0; 32]),
            ("network_domain", NETWORK),
        ] {
            let literal = digest.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
            deployment.push_str(&format!("public fn {function}() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"));
        }
        fs::write(finance.join("claim-deployment/src/lib.cell"), deployment).unwrap();
        let claims = Program::compile(&finance.join("claims"), "backed-claims", true);
        Self { _snapshot: snapshot, asset, reserve, state_lock, claims }
    }

    fn all(&self) -> [&Program; 4] {
        [&self.asset, &self.reserve, &self.state_lock, &self.claims]
    }

    fn deploy(&self) -> ClaimDeployment {
        ClaimDeployment {
            network: NETWORK,
            claims: self.claims.script(&[]).code_hash(),
            asset: self.asset.script(&[]).code_hash(),
            reserve_lock: self.reserve.script(&[]).code_hash(),
            state_lock: self.state_lock.script(&[]).code_hash(),
        }
    }

    fn asset(&self, asset: &packed::Script, owner: u8, amount: u128) -> Cell {
        cell(owner_lock(owner), Some(asset.clone()), self.asset.data("AssetData", &[("amount", amount.to_le_bytes().to_vec())]))
    }

    fn ticket(&self, vault: &ClaimCells, owner: u8, amount: u128) -> Cell {
        cell(
            owner_lock(owner),
            Some(vault.claim_type.clone()),
            self.claims.data("ClaimData", &[("amount", amount.to_le_bytes().to_vec())]),
        )
    }

    fn vault(&self, vault: &ClaimCells, asset: &packed::Script, supply: u128, revision: u64) -> [Cell; 2] {
        [
            cell(
                vault.state_lock.clone(),
                Some(vault.vault_type.clone()),
                self.claims.data("ClaimVault", &vault.vault_fields(supply, revision)),
            ),
            cell(vault.reserve_lock.clone(), Some(asset.clone()), self.reserve.data("ReserveData", &vault.reserve_fields(supply))),
        ]
    }
}

struct OpenVault {
    layouts: ClaimCells,
    asset: packed::Script,
    points: [packed::OutPoint; 2],
    revision: u64,
    supply: u128,
}

struct Fixture<'a> {
    programs: &'a Programs,
    ledger: Ledger,
    nonce: u32,
}

impl<'a> Fixture<'a> {
    fn funding(&mut self, owner: u8) -> packed::OutPoint {
        self.nonce += 1;
        self.ledger.seed_funding(owner, self.nonce)
    }

    fn issue(&mut self, issuer: u8, holder: u8, amount: u128) -> (packed::Script, packed::OutPoint) {
        let asset = self.programs.asset.script(&hash(&owner_lock(issuer)));
        let funding = self.funding(issuer);
        let outputs = vec![self.programs.asset(&asset, holder, amount), cell(owner_lock(issuer), None, vec![])];
        let tx = self.ledger.build(&[funding], outputs, 1, vec![]);
        (asset, self.ledger.commit(&tx, "issue-authentic-underlying")[0].clone())
    }

    fn open(&mut self, asset: &packed::Script, owner: u8, current: packed::OutPoint) -> (OpenVault, packed::OutPoint) {
        let layouts = self.programs.deploy().open(asset, &current, 0).unwrap();
        let fee = self.funding(owner);
        let mut outputs = self.programs.vault(&layouts, asset, 0, 0).to_vec();
        outputs.extend([self.ledger.live[&current].clone(), cell(owner_lock(owner), None, vec![])]);
        let tx = self.ledger.build(&[current, fee], outputs, 3, self.entries(&[0]));
        let outputs = self.ledger.commit(&tx, "open-zero-supply-vault");
        let vault =
            OpenVault { layouts, asset: asset.clone(), points: [outputs[0].clone(), outputs[1].clone()], revision: 0, supply: 0 };
        (vault, outputs[2].clone())
    }

    fn entries(&self, slots: &[usize]) -> Vec<packed::Bytes> {
        let mut result = vec![packed::WitnessArgs::default().as_bytes().pack(); slots.iter().max().map_or(0, |i| i + 1)];
        for &slot in slots {
            result[slot] = self.programs.claims.witness(&[U64(0), U64(0)]);
        }
        result
    }

    fn read_amount(&self, point: &packed::OutPoint) -> u128 {
        u128::from_le_bytes(self.ledger.live[point].1[..16].try_into().unwrap())
    }

    fn deposit(
        &mut self,
        vault: &mut OpenVault,
        owner: u8,
        funding: packed::OutPoint,
        added: u128,
        other_reserve: Option<&packed::OutPoint>,
    ) -> Vec<packed::OutPoint> {
        let fee = self.funding(owner);
        let revision = vault.revision + 1;
        let supply = vault.supply + added;
        let mut outputs = self.programs.vault(&vault.layouts, &vault.asset, supply, revision).to_vec();
        outputs.push(self.programs.ticket(&vault.layouts, owner, added));
        let excess = self.read_amount(&funding) - added;
        if excess > 0 {
            outputs.push(self.programs.asset(&vault.asset, owner, excess));
        }
        let change = outputs.len();
        outputs.push(cell(owner_lock(owner), None, vec![]));
        let inputs = [vault.points[0].clone(), vault.points[1].clone(), funding, fee];
        if let Some(other_reserve) = other_reserve {
            let mut wrong = outputs.clone();
            wrong[0].1 = self.programs.claims.data("ClaimVault", &vault.layouts.vault_fields(supply + 1, revision)).into();
            let mismatch = self.ledger.build(&inputs, wrong, change, self.entries(&[0, 2]));
            self.ledger.reject(&mismatch, &["Inputs[0].Type", "Outputs[2].Type"], "claim-supply-cannot-exceed-reserve");
            let mut unrelated = inputs.clone();
            unrelated[1] = other_reserve.clone();
            let wrong_reserve = self.ledger.build(&unrelated, outputs.clone(), change, self.entries(&[0, 2]));
            self.ledger.reject(
                &wrong_reserve,
                &["Inputs[0].Type", "Inputs[1].Lock"],
                "equal-balance-reserve-from-another-vault-rejects",
            );
        }
        let tx = self.ledger.build(&inputs, outputs, change, self.entries(&[0, 2]));
        let points = self.commit(&tx, "deposit-and-mint-matched-claims");
        vault.continue_at(&points, supply);
        points
    }

    fn release(
        &mut self,
        vault: &mut OpenVault,
        owner: u8,
        recipient: u8,
        funding: packed::OutPoint,
        amount: u128,
    ) -> (ckb_testtool::ckb_types::core::TransactionView, u128, u128) {
        let residual = self.read_amount(&funding) - amount;
        let supply = vault.supply - amount;
        let fee = self.funding(owner);
        let mut outputs = self.programs.vault(&vault.layouts, &vault.asset, supply, vault.revision + 1).to_vec();
        outputs.push(self.programs.asset(&vault.asset, recipient, amount));
        outputs.push(if residual > 0 {
            let actual = self.ledger.live[&funding].0.type_().to_opt().unwrap();
            let data = self.programs.claims.data("ClaimData", &[("amount", residual.to_le_bytes().to_vec())]);
            cell(owner_lock(owner), Some(actual), data)
        } else {
            cell(owner_lock(owner), None, vec![])
        });
        outputs.push(cell(owner_lock(owner), None, vec![]));
        let inputs = [vault.points[0].clone(), vault.points[1].clone(), funding, fee];
        (self.ledger.build(&inputs, outputs, 4, self.entries(&[0, 2])), supply, residual)
    }

    fn commit(&mut self, tx: &ckb_testtool::ckb_types::core::TransactionView, label: &str) -> Vec<packed::OutPoint> {
        let cycles = self.ledger.context.verify_tx(tx, 10_000_000).unwrap_or_else(|error| panic!("{label}: {error:?}"));
        let witnesses = tx.witnesses().into_iter().map(|bytes| bytes.raw_data().len()).sum::<usize>();
        let bytes = tx.data().as_slice().len();
        assert!(bytes <= 4096 && witnesses <= 512);
        println!("{label}: {cycles} cycles, {bytes} tx bytes, {witnesses} witness bytes");
        self.ledger.commit(tx, label)
    }
}

impl OpenVault {
    fn continue_at(&mut self, points: &[packed::OutPoint], supply: u128) {
        self.points = [points[0].clone(), points[1].clone()];
        self.supply = supply;
        self.revision += 1;
    }
}

#[test]
fn real_assets_stay_reserved_through_split_merge_redemption_and_payment() {
    let programs = Programs::compile();
    let ledger = Ledger::new(&programs.all(), &[ISSUER_A, ISSUER_B, ALICE, BOB]);
    let mut fixture = Fixture { programs: &programs, ledger, nonce: 0 };
    let (asset_a, issued_a) = fixture.issue(ISSUER_A, ALICE, 1000);
    let (asset_b, issued_b) = fixture.issue(ISSUER_B, BOB, 1000);
    let (mut primary, a) = fixture.open(&asset_a, ALICE, issued_a);
    let (mut distinct, a) = fixture.open(&asset_a, ALICE, a);
    let (mut other_asset, b) = fixture.open(&asset_b, BOB, issued_b);
    let primary_id = primary.layouts.identity();
    let distinct_id = distinct.layouts.identity();
    let other_id = other_asset.layouts.identity();
    assert_ne!(primary_id, distinct_id);
    assert_ne!(primary.layouts.claim_type, distinct.layouts.claim_type);
    assert_ne!(primary_id.asset, other_id.asset);

    let fee = fixture.funding(ALICE);
    let unbacked = fixture.ledger.build(
        &[fee],
        vec![programs.ticket(&primary.layouts, ALICE, 600), cell(owner_lock(ALICE), None, vec![])],
        1,
        fixture.entries(&[0]),
    );
    fixture.ledger.reject(&unbacked, &["Outputs[0].Type"], "claims-cannot-mint-without-a-vault-transition");

    let first = fixture.deposit(&mut primary, ALICE, a, 600, Some(&distinct.points[1]));
    let separate = fixture.deposit(&mut distinct, ALICE, first[3].clone(), 400, None);
    let second = fixture.deposit(&mut other_asset, BOB, b, 400, None);

    let fee = fixture.funding(ALICE);
    let split = fixture.ledger.build(
        &[first[2].clone(), fee],
        vec![
            programs.ticket(&primary.layouts, ALICE, 350),
            programs.ticket(&primary.layouts, BOB, 210),
            programs.ticket(&primary.layouts, BOB, 40),
            cell(owner_lock(ALICE), None, vec![]),
        ],
        3,
        fixture.entries(&[0]),
    );
    let fragments = fixture.commit(&split, "transfer-and-split-claims");
    let merge = fixture.ledger.build(
        &[fragments[1].clone(), fragments[2].clone()],
        vec![programs.ticket(&primary.layouts, BOB, 250), cell(owner_lock(BOB), None, vec![])],
        1,
        fixture.entries(&[0]),
    );
    let merged = fixture.commit(&merge, "merge-same-class-claims");
    let fee = fixture.funding(BOB);
    let burn = fixture.ledger.build(&[merged[0].clone(), fee], vec![cell(owner_lock(BOB), None, vec![])], 0, fixture.entries(&[0]));
    fixture.ledger.reject(&burn, &["Inputs[0].Type"], "claim-retirement-requires-the-vault-release");

    for (vault, label) in [
        (&mut distinct, "same-token-vaults-cannot-release-each-others-claims"),
        (&mut other_asset, "claims-cannot-release-a-different-asset"),
    ] {
        let (wrong, _, _) = fixture.release(vault, BOB, BOB, merged[0].clone(), 50);
        fixture.ledger.reject(&wrong, &["Inputs[0].Type", "Inputs[2].Type"], label);
    }

    let (redeem, supply, residual) = fixture.release(&mut primary, BOB, BOB, merged[0].clone(), 100);
    let mut modified = redeem.witnesses().into_iter().collect::<Vec<_>>();
    let holder = packed::WitnessArgs::from_slice(&modified[2].raw_data()).unwrap();
    assert!(holder.lock().is_some());
    modified[2] = holder.as_builder().lock(None::<Bytes>.pack()).build().as_bytes().pack();
    let unsigned = redeem.as_advanced_builder().set_witnesses(modified).build();
    fixture.ledger.reject_signed(&unsigned, &["Inputs[2].Lock"], "claim-release-requires-the-actual-holder-signature");
    let redeemed = fixture.commit(&redeem, "redeem-a-partial-claim-and-preserve-change");
    primary.continue_at(&redeemed, supply);
    assert_eq!(fixture.read_amount(&redeemed[3]), residual);

    let (payment, supply, _) = fixture.release(&mut primary, BOB, ALICE, redeemed[3].clone(), residual);
    let paid = fixture.commit(&payment, "use-a-claim-for-an-exact-third-party-payment");
    primary.continue_at(&paid, supply);
    let (capacity_refund, data) = &fixture.ledger.live[&paid[3]];
    assert!(capacity_refund.type_().is_none() && data.is_empty());
    assert_eq!(capacity_refund.lock(), owner_lock(BOB));
    assert_eq!(u64::from(capacity_refund.capacity()), ledger::CELL_CAPACITY);

    let (last, supply, _) = fixture.release(&mut primary, ALICE, ALICE, fragments[0].clone(), 350);
    let emptied = fixture.commit(&last, "redeem-the-last-outstanding-claim");
    primary.continue_at(&emptied, supply);
    assert_eq!(primary.supply, 0);
    assert!(!fixture.ledger.live.contains_key(&fragments[0]));

    let alice = hash(&owner_lock(ALICE));
    let bob = hash(&owner_lock(BOB));
    let wallet = |asset, owner, amount| WalletAsset { network: NETWORK, asset, owner, amount };
    let opening = [wallet(primary_id.asset, alice, 1000), wallet(other_id.asset, bob, 1000)];
    let books = [primary_id, distinct_id, other_id].map(|claim| Vault { claim, balances: VaultBalances::default() });
    let operations = [
        Operation { claim: primary_id, owner: alice, amount: 600, action: Action::Deposit },
        Operation { claim: distinct_id, owner: alice, amount: 400, action: Action::Deposit },
        Operation { claim: other_id, owner: bob, amount: 400, action: Action::Deposit },
        Operation { claim: primary_id, owner: alice, amount: 250, action: Action::Transfer { recipient: bob } },
        Operation { claim: primary_id, owner: bob, amount: 100, action: Action::Redeem },
        Operation { claim: primary_id, owner: bob, amount: 150, action: Action::RedeemTo { recipient: alice } },
        Operation { claim: primary_id, owner: alice, amount: 350, action: Action::Redeem },
    ];
    let estimate = estimate(&books, &[], &opening, &operations).unwrap();
    let vaults = [&primary, &distinct, &other_asset].map(|vault| {
        let custody = fixture.read_amount(&vault.points[1]);
        let data = &fixture.ledger.live[&vault.points[0]].1;
        let supply = u128::from_le_bytes(data[64..80].try_into().unwrap());
        assert_eq!(custody, supply);
        Vault {
            claim: vault.layouts.identity(),
            balances: VaultBalances { assets: custody, claim_backing: supply, ..Default::default() },
        }
    });
    let claims = [(&separate[2], distinct_id), (&second[2], other_id)].map(|(point, claim)| {
        let holding = Holding { claim, owner: hash(&fixture.ledger.live[point].0.lock()), amount: fixture.read_amount(point) };
        ClaimFragment { out_point: point.clone(), holding }
    });
    let balances = [
        wallet(primary_id.asset, alice, fixture.read_amount(&paid[2]) + fixture.read_amount(&emptied[2])),
        wallet(primary_id.asset, bob, fixture.read_amount(&redeemed[2])),
        wallet(other_id.asset, bob, fixture.read_amount(&second[3])),
    ];
    estimate.reconcile(&vaults, &sum_fragments(&claims).unwrap(), &balances).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/backed-claims");
    fixture.ledger.archive(&path, &programs.all());
}
