//! Delegated redemption spends the real vault, reserve and Auth Lock groups.

use super::*;
use ckb_testtool::ckb_types::core::HeaderBuilder;
use secp256k1::{Keypair, Secp256k1, SecretKey};

#[path = "../../examples/finance_client/signed_claim_intent.rs"]
mod client;
use client::{claim_digest, freeze_claim_deployment, AuthorizationDomain, ClaimScope};

const OWNER: u8 = HOLDER;
const DELEGATE: u8 = 0x63;
const RECIPIENT: u8 = 0x64;
const SUPPLY: u128 = 12_000;
const ENCUMBERED: u128 = 8_000;
const REGISTERED: u64 = 0;
const DETACHED: u64 = 1;
const REGISTER: u64 = 2;
const REVOKE: u64 = 3;
const REFUND: u64 = 4;
const VERIFIER_HASH: &str = "988bab12eab02ebfccc2d2a84da46f4119c5343797ada24104683e61cd07d26e";

fn lock_hash(key: u8) -> [u8; 32] {
    owner_lock(key).calc_script_hash().unpack()
}

fn witness(intent: &Program, operation: u64, signature: [u8; 64]) -> packed::Bytes {
    intent.witness(&[Arg::U64(operation), Arg::Bytes(signature.to_vec())])
}

struct Mandate {
    scope: ClaimScope,
    domain: AuthorizationDomain,
    state: packed::OutPoint,
    custody: packed::OutPoint,
    nonce: u64,
}

impl Mandate {
    fn create(
        programs: &ClaimPrograms,
        intent: &Program,
        ledger: &mut Ledger,
        vault: &Vault,
        genesis: [u8; 32],
        signing_key: &Keypair,
    ) -> (Self, packed::OutPoint) {
        let funding = ledger.seed_funding(OWNER, 1110);
        let input = packed::CellInput::new_builder().previous_output(funding.clone()).build();
        let type_id = cellscript_ckb_adapter::type_id_args_from_first_input(&input, 0);
        let identity = packed::Script::new_builder()
            .code_hash(cellscript::ckb_abi::type_id::CODE_HASH)
            .hash_type(1u8)
            .args(Bytes::copy_from_slice(&type_id).pack())
            .build();
        let domain = AuthorizationDomain { network: [0x11; 32], genesis, instance: identity.calc_script_hash().unpack() };
        let lock = intent.script(&domain.instance);
        let scope = ClaimScope {
            owner: lock_hash(OWNER),
            owner_key: signing_key.x_only_public_key().0.serialize(),
            delegate: lock_hash(DELEGATE),
            recipient: lock_hash(RECIPIENT),
            vault: vault.cells.vault_type.calc_script_hash().unpack(),
            controller: vault.cells.state_lock.calc_script_hash().unpack(),
            asset: vault.asset.calc_script_hash().unpack(),
            claim: vault.cells.claim_type.calc_script_hash().unpack(),
            maximum_burn: 3_000,
            minimum_payment: 1_000,
            maximum_fee: ledger::FEE,
            maximum_payment_capacity: ledger::CELL_CAPACITY,
        };
        let mut custody = vault.change(&programs.claims, ENCUMBERED);
        custody.0 = custody.0.as_builder().lock(lock.clone()).build();
        let state = scope.state(&intent.metadata, 0, [0; 32]).unwrap();
        let draft = ledger.build(
            &[funding, vault.points[2].clone()],
            vec![
                cell(lock, Some(identity), state),
                custody,
                vault.change(&programs.claims, SUPPLY - ENCUMBERED),
                cell(owner_lock(OWNER), None, vec![]),
            ],
            3,
            vec![Bytes::new().pack(), programs.claims.witness(&[Arg::U64(0), Arg::U64(0)])],
        );
        let points = ledger.commit(&draft, "native-holder-funds-claim-mandate-and-keeps-an-independent-claim");
        (Self { scope, domain, state: points[0].clone(), custody: points[1].clone(), nonce: 0 }, points[2].clone())
    }

    fn digest_for(&self, intent: &Program, domain: AuthorizationDomain) -> [u8; 32] {
        let state = self.scope.state(&intent.metadata, self.nonce, [0; 32]).unwrap();
        claim_digest(domain, &state, self.nonce).unwrap()
    }

    fn signature(&self, intent: &Program, signing_key: &Keypair) -> [u8; 64] {
        Secp256k1::new().sign_schnorr_no_aux_rand(&self.digest_for(intent, self.domain), signing_key).to_byte_array()
    }

    fn admin(&self, intent: &Program, ledger: &Ledger, funding: &packed::OutPoint, mode: u64) -> TransactionView {
        let (nonce, digest, headers) = if mode == REGISTER {
            (self.nonce, self.digest_for(intent, self.domain), vec![self.domain.genesis.pack()])
        } else {
            (self.nonce + 1, [0; 32], vec![])
        };
        let state = self.scope.state(&intent.metadata, nonce, digest).unwrap();
        ledger.build_with_header_deps(
            &[self.state.clone(), funding.clone()],
            vec![(ledger.live[&self.state].0.clone(), state.into()), cell(owner_lock(OWNER), None, vec![])],
            1,
            vec![witness(intent, mode, [0; 64])],
            &headers,
        )
    }

    fn refund(&self, ledger: &Ledger, intent: &Program, claims: &ClaimPrograms, funding: &packed::OutPoint) -> TransactionView {
        let (custody, data) = &ledger.live[&self.custody];
        let credit = custody.clone().as_builder().lock(owner_lock(OWNER)).build();
        ledger.build(
            &[self.state.clone(), self.custody.clone(), funding.clone()],
            vec![(credit, data.clone()), cell(owner_lock(OWNER), None, vec![])],
            1,
            vec![witness(intent, REFUND, [0; 64]), claims.claims.witness(&[Arg::U64(0), Arg::U64(0)])],
        )
    }

    fn apply(&mut self, ledger: &Ledger, points: &[packed::OutPoint], vault: &mut Vault, amount: u128) {
        self.state = points[4].clone();
        self.custody = points[3].clone();
        self.nonce += 1;
        vault.points = points[..2].to_vec();
        vault.supply -= amount;
        assert_eq!(value(ledger, &vault.points[1]), vault.supply);
        assert_eq!(value(ledger, &points[2]), amount);
        assert_eq!(ledger.live[&points[2]].0.lock(), owner_lock(RECIPIENT));
    }
}

struct Redemption<'a> {
    programs: &'a Programs,
    claims: &'a ClaimPrograms,
    intent: &'a Program,
    vault: &'a Vault,
    mandate: &'a Mandate,
    revision: u64,
}

impl Redemption<'_> {
    fn candidate(&self, ledger: &Ledger, funding: &packed::OutPoint, amount: u128, recipient: u8) -> TransactionView {
        let mandate = self.mandate;
        let mut outputs = self.vault.outputs(&self.claims.claims, &self.programs.reserve, self.vault.supply - amount, self.revision);
        let remainder = value(ledger, &mandate.custody) - amount;
        let mut custody = self.vault.change(&self.claims.claims, remainder);
        let original = &ledger.live[&mandate.custody].0;
        custody.0 = custody.0.as_builder().lock(original.lock()).capacity(original.capacity()).build();
        let next = mandate.scope.state(&self.intent.metadata, mandate.nonce + 1, [0; 32]).unwrap();
        outputs.extend([
            token(&self.programs.asset, &self.vault.asset, recipient, amount),
            custody,
            (ledger.live[&mandate.state].0.clone(), next.into()),
            cell(owner_lock(DELEGATE), None, vec![]),
        ]);
        let entry = self.claims.claims.witness(&[Arg::U64(1), Arg::U64(0)]);
        ledger.build_with_header_deps(
            &[
                mandate.state.clone(),
                self.vault.points[0].clone(),
                self.vault.points[1].clone(),
                mandate.custody.clone(),
                funding.clone(),
            ],
            outputs,
            5,
            vec![Bytes::new().pack(), entry.clone(), Bytes::new().pack(), entry],
            &[mandate.domain.genesis.pack()],
        )
    }
}

fn authorize(ledger: &Ledger, tx: &TransactionView, intent: &Program, operation: u64, signature: [u8; 64]) -> TransactionView {
    let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
    witnesses[0] = witness(intent, operation, signature);
    ledger.authorize(&tx.as_advanced_builder().set_witnesses(witnesses).build())
}

#[test]
#[ignore = "requires the separately built pinned NovaSeal BIP340 CKB-VM ELF"]
fn delegated_claim_redemption_matches_authorization_and_retains_vault_conservation() {
    let verifier = std::fs::read(std::env::var_os("CELLSCRIPT_FINANCE_BIP340_ELF").expect("set the pinned BIP340 ELF")).unwrap();
    let verifier_hash = cellscript_artifact_checker::ckb_blake2b256(&verifier);
    assert_eq!(hex::encode(verifier_hash), VERIFIER_HASH);
    let genesis = HeaderBuilder::default().number(0u64).nonce(0x41u128).build();
    let other_header = HeaderBuilder::default().number(0u64).nonce(0x42u128).build();
    let genesis_hash = genesis.hash().unpack();
    let other_hash = other_header.hash();
    let programs = Programs::compile_with_genesis(genesis_hash);
    let claims = claim_programs_with_genesis(&programs, genesis_hash);
    let package = programs._directory.path().join("finance/signed-claim-intent");
    freeze_claim_deployment(
        &package,
        genesis_hash,
        owner_lock(OWNER).code_hash().unpack(),
        verifier_hash,
        claims.deployment.claims.clone().unpack(),
    )
    .unwrap();
    let intent = Program::compile_entry_with_genesis(&package, "signed-claim-intent", false, "verify", genesis_hash);
    let installed = [&programs.asset, &programs.reserve, &claims.control, &claims.claims, &intent];
    let mut ledger = Ledger::new(&installed, &[PROVIDER, OWNER, DELEGATE, RECIPIENT]);
    ledger.context.insert_header(genesis);
    ledger.context.insert_header(other_header);
    let verifier_point = ledger.context.deploy_cell(Bytes::from(verifier));
    assert_eq!(ledger.deps.len(), 7);
    ledger.deps.push(packed::CellDep::new_builder().out_point(verifier_point).build());

    let (asset, issued) = issue(&mut ledger, &programs.asset, PROVIDER);
    let mut vault = open_and_fund(&asset, &issued[1], SUPPLY, 1100, &programs, &claims, &mut ledger);
    let secp = Secp256k1::new();
    let signing_key = Keypair::from_secret_key(&secp, &SecretKey::from_byte_array(&[OWNER; 32]).unwrap());
    let (mut mandate, independent_ticket) = Mandate::create(&claims, &intent, &mut ledger, &vault, genesis_hash, &signing_key);

    let funding = ledger.seed_funding(OWNER, 1111);
    let register = mandate.admin(&intent, &ledger, &funding, REGISTER);
    mandate.state = ledger.commit(&register, "register-exact-vault-claim-and-nonce")[0].clone();
    let funding = ledger.seed_funding(DELEGATE, 1112);
    let stage = Redemption { programs: &programs, claims: &claims, intent: &intent, vault: &vault, mandate: &mandate, revision: 2 };
    let amount = 2_500;
    let old_signature = mandate.signature(&intent, &signing_key);
    let unsigned = stage.candidate(&ledger, &funding, amount, RECIPIENT);
    let registered = authorize(&ledger, &unsigned, &intent, REGISTERED, [0; 64]);
    let detached = authorize(&ledger, &unsigned, &intent, DETACHED, old_signature);
    assert_eq!(registered.data().raw().as_slice(), detached.data().raw().as_slice());
    assert_eq!(registered.data().as_slice().len(), detached.data().as_slice().len());
    let a = ledger.accept_candidate(&registered, "registered-claim-redemption-at-the-same-predecessor");
    let b = ledger.accept_candidate(&detached, "detached-claim-redemption-at-the-same-predecessor");
    println!("matched delegated claim redemption cycles: registered={a}, detached={b}");

    for (mode, signature) in [(REGISTERED, [0; 64]), (DETACHED, old_signature)] {
        let wrong = stage.candidate(&ledger, &funding, amount, OWNER);
        let wrong = authorize(&ledger, &wrong, &intent, mode, signature);
        ledger.reject(&wrong, &["Inputs[0].Lock"], &format!("mode-{mode}-rejects-recipient-substitution"));
        for (debit, reason) in [(999, "below-signed-minimum"), (3_001, "above-signed-maximum")] {
            let wrong = stage.candidate(&ledger, &funding, debit, RECIPIENT);
            let wrong = authorize(&ledger, &wrong, &intent, mode, signature);
            ledger.reject(&wrong, &["Inputs[0].Lock"], &format!("mode-{mode}-{reason}"));
        }
        let wrong = unsigned.as_advanced_builder().set_header_deps(vec![other_hash.clone()]).build();
        let wrong = authorize(&ledger, &wrong, &intent, mode, signature);
        ledger.reject(&wrong, &["Inputs[0].Lock"], &format!("mode-{mode}-rejects-a-different-resolved-header"));
    }
    let domain = AuthorizationDomain { instance: [0x77; 32], ..mandate.domain };
    let wrong = secp.sign_schnorr_no_aux_rand(&mandate.digest_for(&intent, domain), &signing_key).to_byte_array();
    let wrong = authorize(&ledger, &unsigned, &intent, DETACHED, wrong);
    ledger.reject(&wrong, &["Inputs[0].Lock"], "claim-signature-from-another-instance");

    let fee = ledger.seed_funding(OWNER, 1113);
    let direct = claims.claims.witness(&[Arg::U64(0), Arg::U64(0)]);
    let mut outputs = vault.outputs(&claims.claims, &programs.reserve, SUPPLY - 500, 2);
    outputs.extend([
        token(&programs.asset, &asset, OWNER, 500),
        vault.change(&claims.claims, SUPPLY - ENCUMBERED - 500),
        cell(owner_lock(OWNER), None, vec![]),
    ]);
    let independent = ledger.build(
        &[vault.points[0].clone(), vault.points[1].clone(), independent_ticket, fee],
        outputs,
        4,
        vec![direct.clone(), Bytes::new().pack(), direct],
    );
    let competed = ledger.commit(&independent, "an-independent-holder-redemption-replaces-the-vault-predecessor");
    vault.points = competed[..2].to_vec();
    vault.supply -= 500;
    let stage = Redemption { programs: &programs, claims: &claims, intent: &intent, vault: &vault, mandate: &mandate, revision: 3 };
    let replacement = stage.candidate(&ledger, &funding, amount, RECIPIENT);
    let replacement = authorize(&ledger, &replacement, &intent, DETACHED, old_signature);
    assert_ne!(detached.hash(), replacement.hash());
    assert_eq!(detached.witnesses().get(0), replacement.witnesses().get(0));
    assert_ne!(detached.witnesses().get(4), replacement.witnesses().get(4));
    let points = checked_commit_with(
        "signed-claim",
        &installed,
        &mut ledger,
        &replacement,
        "same-owner-claim-signature-authorizes-rebuilt-redemption",
    );
    mandate.apply(&ledger, &points, &mut vault, amount);

    let refund_fee = ledger.seed_funding(OWNER, 1119);
    let refundable = mandate.refund(&ledger, &intent, &claims, &refund_fee);
    ledger.accept_candidate(&refundable, "owner-can-recover-the-exact-partial-ticket");
    let wrong_fee = ledger.seed_funding(DELEGATE, 1120);
    let refused = mandate.refund(&ledger, &intent, &claims, &wrong_fee);
    ledger.reject(&refused, &["Inputs[0].Lock"], "delegate-cannot-recover-the-custodied-ticket");

    let funding = ledger.seed_funding(DELEGATE, 1114);
    let stage = Redemption { programs: &programs, claims: &claims, intent: &intent, vault: &vault, mandate: &mandate, revision: 4 };
    let next = stage.candidate(&ledger, &funding, amount, RECIPIENT);
    let replay = authorize(&ledger, &next, &intent, DETACHED, old_signature);
    ledger.reject(&replay, &["Inputs[0].Lock"], "old-redemption-nonce-rejects-against-live-vault");

    let register_fee = ledger.seed_funding(OWNER, 1115);
    let register = mandate.admin(&intent, &ledger, &register_fee, REGISTER);
    mandate.state = ledger.commit(&register, "holder-registers-next-redemption")[0].clone();
    let stage = Redemption { programs: &programs, claims: &claims, intent: &intent, vault: &vault, mandate: &mandate, revision: 4 };
    let registered = stage.candidate(&ledger, &funding, amount, RECIPIENT);
    let registered = authorize(&ledger, &registered, &intent, REGISTERED, [0; 64]);
    let points = ledger.commit(&registered, "registered-claim-redemption-burns-only-the-next-authorized-amount");
    mandate.apply(&ledger, &points, &mut vault, amount);

    let funding = ledger.seed_funding(DELEGATE, 1116);
    let final_amount = value(&ledger, &mandate.custody);
    assert_eq!(final_amount, 3_000);
    let outstanding = mandate.signature(&intent, &signing_key);
    let stage = Redemption { programs: &programs, claims: &claims, intent: &intent, vault: &vault, mandate: &mandate, revision: 5 };
    let pending = stage.candidate(&ledger, &funding, final_amount, RECIPIENT);
    let pending = authorize(&ledger, &pending, &intent, DETACHED, outstanding);
    ledger.accept_candidate(&pending, "full-redemption-is-authorized-before-revocation");
    let revoke_fee = ledger.seed_funding(OWNER, 1117);
    let revoke = mandate.admin(&intent, &ledger, &revoke_fee, REVOKE);
    mandate.state = ledger.commit(&revoke, "holder-revokes-outstanding-full-redemption")[0].clone();
    mandate.nonce += 1;
    let stage = Redemption { programs: &programs, claims: &claims, intent: &intent, vault: &vault, mandate: &mandate, revision: 5 };
    let full = stage.candidate(&ledger, &funding, final_amount, RECIPIENT);
    let revoked = authorize(&ledger, &full, &intent, DETACHED, outstanding);
    ledger.reject(&revoked, &["Inputs[0].Lock"], "revoked-claim-signature-rejects-live-full-redemption");
    let full = authorize(&ledger, &full, &intent, DETACHED, mandate.signature(&intent, &signing_key));
    let rebate_capacity = ledger.live[&mandate.custody].0.capacity();
    let points = ledger.commit(&full, "fresh-authority-redeems-all-remaining-claim-units");
    mandate.apply(&ledger, &points, &mut vault, final_amount);
    let (rebate, data) = &ledger.live[&mandate.custody];
    assert!(rebate.type_().is_none() && data.is_empty());
    assert_eq!(rebate.capacity(), rebate_capacity);

    let funding = ledger.seed_funding(OWNER, 1118);
    let refund = mandate.refund(&ledger, &intent, &claims, &funding);
    let points = ledger.commit(&refund, "only-the-holder-recovers-the-original-claim-cell-capacity");
    assert_eq!(ledger.live[&points[0]].0.capacity(), rebate_capacity);
    assert_eq!(vault.supply, 3_500);
    ledger.archive(&Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/signed-claim"), &installed);
}
