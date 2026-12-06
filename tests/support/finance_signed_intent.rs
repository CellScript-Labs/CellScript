//! Execute competing authorization representations against one real pool and
//! the exact same spent nonce, then verify a late-bound replacement.

use super::*;
use secp256k1::{Keypair, Secp256k1, SecretKey};

#[path = "../../examples/finance_client/signed_intent.rs"]
mod signed_intent;
use signed_intent::{freeze_deployment, AuthorizationDomain, Scope};

const OWNER: u8 = 0x61;
const DELEGATE: u8 = 0x62;
const OTHER: u8 = 0x63;
const VERIFIER_HASH: &str = "988bab12eab02ebfccc2d2a84da46f4119c5343797ada24104683e61cd07d26e";
const REGISTERED: u64 = 0;
const DETACHED: u64 = 1;
const REGISTER: u64 = 2;
const REVOKE: u64 = 3;
const REFUND: u64 = 4;

fn hash(bytes: &[u8]) -> [u8; 32] {
    cellscript_artifact_checker::ckb_blake2b256(bytes)
}

fn key(label: u8) -> Keypair {
    Keypair::from_secret_key(&Secp256k1::new(), &SecretKey::from_byte_array(&[label; 32]).unwrap())
}

fn sign(label: u8, digest: [u8; 32]) -> [u8; 64] {
    Secp256k1::new().sign_schnorr_no_aux_rand(&digest, &key(label)).to_byte_array()
}

fn owner_hash(label: u8) -> [u8; 32] {
    owner_lock(label).calc_script_hash().unpack()
}

fn slots(tx: &TransactionView) -> Vec<Cell> {
    tx.outputs().into_iter().zip(tx.outputs_data()).map(|(output, data)| (output, data.raw_data())).collect()
}

fn type_id(point: &packed::OutPoint) -> packed::Script {
    let first = packed::CellInput::new_builder().previous_output(point.clone()).build();
    let id = hash(&[first.as_slice(), &0u64.to_le_bytes()].concat());
    packed::Script::new_builder()
        .code_hash(cellscript::ckb_abi::type_id::CODE_HASH)
        .hash_type(1u8)
        .args(Bytes::copy_from_slice(&id).pack())
        .build()
}

struct Mandate {
    scope: Scope,
    domain: AuthorizationDomain,
    identity: packed::Script,
    lock: packed::Script,
    state: packed::OutPoint,
    wallet: packed::OutPoint,
    nonce: u64,
}

impl Mandate {
    fn new(
        ledger: &mut Ledger,
        programs: &Programs,
        intent: &Program,
        pool: &Pool,
        owner_asset: &packed::OutPoint,
        genesis: [u8; 32],
    ) -> Self {
        let funding = ledger.seed_funding(OWNER, 530);
        let identity = type_id(&funding);
        let domain = AuthorizationDomain { network: [0x11; 32], genesis, instance: identity.calc_script_hash().unpack() };
        let lock = intent.script(&domain.instance);
        let scope = Scope {
            owner: owner_hash(OWNER),
            owner_key: key(OWNER).x_only_public_key().0.serialize(),
            delegate: owner_hash(DELEGATE),
            recipient: owner_hash(OWNER),
            pool: pool.identity.calc_script_hash().unpack(),
            pool_controller: pool.controller.calc_script_hash().unpack(),
            asset_a: pool.assets[0].calc_script_hash().unpack(),
            asset_b: pool.assets[1].calc_script_hash().unpack(),
            maximum_input: 2200,
            minimum_output: 8000,
            maximum_fee: ledger::FEE,
            maximum_capacity_debit: 0,
        };
        let state = scope.state(&intent.metadata, 0, [0; 32]).unwrap();
        let tx = ledger.build(
            &[funding, owner_asset.clone()],
            vec![
                cell(lock.clone(), Some(identity.clone()), state),
                cell(lock.clone(), Some(pool.assets[0].clone()), amount(&programs.asset, 6000)),
                token(&programs.asset, &pool.assets[0], OWNER, value(ledger, owner_asset) - 6000),
                cell(owner_lock(OWNER), None, vec![]),
            ],
            3,
            vec![],
        );
        let points = ledger.commit(&tx, "owner-native-signature-creates-type-id-and-funds-mandate");
        Self { scope, domain, identity, lock, state: points[0].clone(), wallet: points[1].clone(), nonce: 0 }
    }

    fn digest(&self, intent: &Program, domain: AuthorizationDomain, nonce: u64) -> [u8; 32] {
        domain.digest(&self.scope.state(&intent.metadata, nonce, [0; 32]).unwrap(), nonce).unwrap()
    }

    fn witness(intent: &Program, mode: u64, signature: [u8; 64]) -> packed::Bytes {
        intent.witness(&[Arg::U64(mode), Arg::Bytes(signature.to_vec())])
    }

    fn admin(&self, ledger: &mut Ledger, intent: &Program, mode: u64, signer: u8, ordinal: u32) -> TransactionView {
        let funding = ledger.seed_funding(signer, ordinal);
        let digest = if mode == REGISTER { self.digest(intent, self.domain, self.nonce) } else { [0; 32] };
        let nonce = self.nonce + u64::from(mode == REVOKE);
        let mut state = ledger.live[&self.state].clone();
        state.1 = Bytes::from(self.scope.state(&intent.metadata, nonce, digest).unwrap());
        let headers = if mode == REGISTER { vec![self.domain.genesis.pack()] } else { Vec::new() };
        ledger.build_with_header_deps(
            &[self.state.clone(), funding],
            vec![state, cell(owner_lock(signer), None, vec![])],
            1,
            vec![Self::witness(intent, mode, [0; 64])],
            &headers,
        )
    }

    fn swap(&self, ledger: &Ledger, programs: &Programs, pool: &Pool, intent: &Program, request: Request<'_>) -> TransactionView {
        let quoted = quote::swap_exact_in(quoted_state(ledger, pool), quote::Direction::AForB, request.amount, 1).unwrap();
        let mut inputs = pool.points.clone();
        inputs.extend([self.state.clone(), self.wallet.clone(), request.funding.clone()]);
        let mut outputs = vec![
            cell(
                pool.controller.clone(),
                Some(pool.identity.clone()),
                pool_data(&programs.pool, pool, quoted.next.reserve_a, quoted.next.reserve_b, quoted.next.total_lp, pool.revision + 1),
            ),
            reserve(&programs.reserve, pool, 0, quoted.next.reserve_a),
            reserve(&programs.reserve, pool, 1, quoted.next.reserve_b),
            cell(self.lock.clone(), Some(self.identity.clone()), self.scope.state(&intent.metadata, self.nonce + 1, [0; 32]).unwrap()),
            cell(
                self.lock.clone(),
                Some(pool.assets[0].clone()),
                amount(&programs.asset, value(ledger, &self.wallet) - request.amount),
            ),
            token(&programs.asset, &pool.assets[1], request.recipient, quoted.amount_out),
            cell(owner_lock(request.signer), None, vec![]),
        ];
        for (output, point) in outputs.iter_mut().take(5).zip(&inputs) {
            let capacity = ledger.live[point].0.capacity();
            output.0 = output.0.clone().as_builder().capacity(capacity).build();
        }
        let mut pool_args = witness_args(5, 0, request.amount, 0, 0, 0, 1, OWNER);
        pool_args[8] = Arg::Hash([0; 32]);
        let mut witnesses = vec![packed::WitnessArgs::default().as_bytes().pack(); 6];
        witnesses[0] = programs.pool.witness(&pool_args);
        witnesses[3] = Self::witness(intent, request.mode, request.signature);
        ledger.build_with_header_deps(&inputs, outputs, 6, witnesses, &[self.domain.genesis.pack()])
    }
}

#[derive(Clone, Copy)]
struct Request<'a> {
    funding: &'a packed::OutPoint,
    amount: u128,
    mode: u64,
    signature: [u8; 64],
    signer: u8,
    recipient: u8,
}

#[test]
fn signed_intent_domain_has_a_canonical_digest_and_exact_state_width() {
    let state: Vec<_> = (0..344).map(|index| index as u8).collect();
    let domain = AuthorizationDomain { network: [0x10; 32], genesis: [0x20; 32], instance: [0x30; 32] };
    let message = domain.message(&state, 42).unwrap();
    assert_eq!(&message[..16], b"CSFIN-A-TO-B-V1!");
    assert_eq!(&message[16..48], &[0x10; 32]);
    assert_eq!(&message[48..80], &[0x20; 32]);
    assert_eq!(&message[80..112], &[0x30; 32]);
    assert_eq!(hex::encode(&message[112..144]), "c36efd35de4d204810a57ca586e9ddf42eb87a0e9269f33802342b99b69b9583");
    assert_eq!(&message[144..], &42u64.to_le_bytes());
    assert_eq!(hex::encode(domain.digest(&state, 42).unwrap()), "0d6d8956b0e2d77579e90f2a16ccbd22b1e22b7d4dc0a64614e1a31846c603f8");
    assert!(domain.digest(&state[..343], 42).is_none());
    let batch = domain.batch_message(&state, 42).unwrap();
    assert_eq!(&batch[..16], b"CSFIN-BATCH-V1!!");
    assert_eq!(batch[16..], message[16..]);
    assert_eq!(
        hex::encode(cellscript_artifact_checker::ckb_blake2b256(&batch)),
        "15cfcf42055ca6bec535b2460049253646a410a349f99b8a022711e9fc264601"
    );
    assert!(domain.batch_message(&state[..343], 42).is_none());
}

#[test]
#[ignore = "requires the separately built pinned NovaSeal BIP340 CKB-VM ELF"]
fn delegated_intent_nonce_requote_and_revocation_execute_with_real_signatures() {
    let executable =
        std::env::var_os("CELLSCRIPT_FINANCE_BIP340_ELF").expect("set CELLSCRIPT_FINANCE_BIP340_ELF to the pinned verifier");
    let verifier = std::fs::read(executable).unwrap();
    let pinned = hash(&verifier);
    assert_eq!(hex::encode(pinned), VERIFIER_HASH);
    let genesis = ckb_testtool::ckb_types::core::HeaderBuilder::default().number(0u64).nonce(0x31u128).build();
    let other_genesis = ckb_testtool::ckb_types::core::HeaderBuilder::default().number(0u64).nonce(0x32u128).build();
    let genesis_hash = genesis.hash().unpack();
    let other_genesis_hash = other_genesis.hash();
    let programs = Programs::compile_with_genesis(genesis_hash);
    let package = programs._directory.path().join("finance/signed-intent");
    freeze_deployment(&package, genesis_hash, owner_lock(OWNER).code_hash().unpack(), pinned).unwrap();
    let intent = Program::compile_entry_with_genesis(&package, "finance-signed-intent", false, "verify", genesis_hash);
    let mut installed = programs.all().to_vec();
    installed.push(&intent);
    let mut ledger = Ledger::new(&installed, &[OWNER, DELEGATE, OTHER, 0x71, 0x72]);
    ledger.context.insert_header(genesis);
    ledger.context.insert_header(other_genesis);
    assert_eq!(ledger.deps.len(), 8);
    let verifier_point = ledger.context.deploy_cell(Bytes::from(verifier));
    ledger.deps.push(packed::CellDep::new_builder().out_point(verifier_point).build());

    let (asset_a, a) = issue(&mut ledger, &programs.asset, 0x71);
    let (asset_b, b) = issue(&mut ledger, &programs.asset, 0x72);
    let mut owner = Wallet { key: OWNER, a: a[0].clone(), b: b[0].clone(), lp: None };
    let model = model_with_reserves(
        [100_000, 500_000],
        &[json!({"kind":"swap_a","amount":"175"}), json!({"kind":"swap_a","amount":"2000"}), json!({"kind":"swap_a","amount":"2000"})],
    );
    let (mut pool, _) = initialise(&programs, &mut ledger, [asset_a, asset_b], &mut owner, &model[0]);
    let mut market_wallet = Wallet { key: DELEGATE, a: a[1].clone(), b: b[1].clone(), lp: None };
    let (other_pool, _) =
        initialise_configured(&programs, &mut ledger, pool.assets.clone(), &mut market_wallet, &model[0], 30, 2, 545);
    let mut mandate = Mandate::new(&mut ledger, &programs, &intent, &pool, &owner.a, genesis_hash);
    let initial_digest = mandate.digest(&intent, mandate.domain, 0);
    assert_ne!(initial_digest, [0; 32]);
    let detached = sign(OWNER, initial_digest);
    let funding = ledger.seed_funding(DELEGATE, 532);
    let request = Request { funding: &funding, amount: 2000, mode: DETACHED, signature: detached, signer: DELEGATE, recipient: OWNER };
    let independently_signed = mandate.swap(&ledger, &programs, &pool, &intent, request);
    ledger.accept_candidate(&independently_signed, "detached-intent-works-without-registration");
    let unavailable = mandate.swap(&ledger, &programs, &pool, &intent, Request { mode: REGISTERED, signature: [0; 64], ..request });
    ledger.reject(&unavailable, &["Inputs[3].Lock"], "missing-native-registration-cannot-authorize-a-swap");
    let register = mandate.admin(&mut ledger, &intent, REGISTER, OWNER, 531);
    let wrong_header = register.as_advanced_builder().set_header_deps(vec![other_genesis_hash.clone()]).build();
    let wrong_header = ledger.authorize(&wrong_header);
    ledger.reject(&wrong_header, &["Inputs[0].Lock"], "registration-rejects-a-different-resolved-header");
    mandate.state = ledger.commit(&register, "owner-registers-canonical-nonce-zero")[0].clone();
    let candidate = mandate.swap(&ledger, &programs, &pool, &intent, request);
    let registered = mandate.swap(&ledger, &programs, &pool, &intent, Request { mode: REGISTERED, signature: [0; 64], ..request });
    assert_eq!(candidate.hash(), registered.hash());
    for (route, original) in [("detached", &candidate), ("registered", &registered)] {
        let wrong = original.as_advanced_builder().set_header_deps(vec![other_genesis_hash.clone()]).build();
        let wrong = ledger.authorize(&wrong);
        ledger.reject(&wrong, &["Inputs[3].Lock"], &format!("{route}-rejects-a-different-resolved-header"));
        let missing = original.as_advanced_builder().set_header_deps(Vec::new()).build();
        let missing = ledger.authorize(&missing);
        ledger.reject(&missing, &["Inputs[3].Lock"], &format!("{route}-rejects-a-missing-header"));
    }
    let detached_cycles = ledger.accept_candidate(&candidate, "detached-intent-complete-candidate");
    let registered_cycles = ledger.accept_candidate(&registered, "registered-intent-same-raw-transaction");
    println!("intent authorization VM cycles: registered={registered_cycles}, detached={detached_cycles}");

    let a_input = ledger.seed_funding(DELEGATE, 533);
    let foreign = mandate.swap(&ledger, &programs, &pool, &intent, Request { funding: &a_input, recipient: OTHER, ..request });
    ledger.reject(&foreign, &["Inputs[3].Lock"], "delegate-cannot-substitute-recipient");
    let wrong_funding = ledger.seed_funding(OTHER, 540);
    let foreign = mandate.swap(&ledger, &programs, &pool, &intent, Request { funding: &wrong_funding, signer: OTHER, ..request });
    ledger.reject(&foreign, &["Inputs[3].Lock"], "another-real-signer-cannot-act-as-delegate");
    let mut drained = slots(&candidate);
    for (index, adjustment) in [(3, -1), (6, 1)] {
        let capacity = u64::from(drained[index].0.capacity()).checked_add_signed(adjustment).unwrap();
        drained[index].0 = drained[index].0.clone().as_builder().capacity(capacity).build();
    }
    let moved_capacity = candidate.as_advanced_builder().set_outputs(drained.into_iter().map(|output| output.0).collect()).build();
    ledger.reject(&moved_capacity, &["Inputs[3].Lock"], "delegate-cannot-debit-mandate-capacity-even-with-the-same-fee");
    let over_cap = mandate.swap(&ledger, &programs, &pool, &intent, Request { amount: 2201, ..request });
    ledger.reject(&over_cap, &["Inputs[3].Lock"], "delegate-cannot-exceed-owner-debit-cap");
    let too_little = mandate.swap(&ledger, &programs, &pool, &intent, Request { amount: 100, ..request });
    ledger.reject(&too_little, &["Inputs[3].Lock"], "pool-valid-trade-cannot-credit-below-signed-floor");
    let wrong_pool = mandate.swap(&ledger, &programs, &other_pool, &intent, request);
    ledger.reject(&wrong_pool, &["Inputs[3].Lock"], "authentic-other-pool-with-identical-assets-cannot-satisfy-scope");
    let decoy = ledger.context.deploy_cell(Bytes::from_static(b"different deployed dependency"));
    let mut dependencies: Vec<_> = candidate.cell_deps().into_iter().collect();
    dependencies[8] = dependencies[8].clone().as_builder().out_point(decoy).build();
    let substituted = candidate.as_advanced_builder().set_cell_deps(dependencies).build();
    ledger.reject(&substituted, &["Inputs[3].Lock"], "detached-authorizer-rejects-substituted-verifier-code");
    let changed_domain = AuthorizationDomain { genesis: [0x12; 32], ..mandate.domain };
    let foreign_signature = sign(OWNER, mandate.digest(&intent, changed_domain, 0));
    let foreign = mandate.swap(&ledger, &programs, &pool, &intent, Request { signature: foreign_signature, ..request });
    ledger.reject(&foreign, &["Inputs[3].Lock"], "detached-authorization-from-another-genesis-domain");
    let other_instance = AuthorizationDomain { instance: [0x77; 32], ..mandate.domain };
    let foreign = mandate.swap(
        &ledger,
        &programs,
        &pool,
        &intent,
        Request { signature: sign(OWNER, mandate.digest(&intent, other_instance, 0)), ..request },
    );
    ledger.reject(&foreign, &["Inputs[3].Lock"], "detached-authorization-from-another-type-id-instance");
    let changed_terms = Scope { maximum_fee: ledger::FEE - 1, asset_b: [0x33; 32], ..mandate.scope };
    let changed_state = changed_terms.state(&intent.metadata, 0, [0; 32]).unwrap();
    let foreign = mandate.swap(
        &ledger,
        &programs,
        &pool,
        &intent,
        Request { signature: sign(OWNER, mandate.domain.digest(&changed_state, 0).unwrap()), ..request },
    );
    ledger.reject(&foreign, &["Inputs[3].Lock"], "detached-authorization-cannot-be-rebound-to-different-asset-and-fee-terms");
    let wrong_key = mandate.swap(&ledger, &programs, &pool, &intent, Request { signature: sign(OTHER, initial_digest), ..request });
    ledger.reject(&wrong_key, &["Inputs[3].Lock"], "detached-authorization-must-use-stored-owner-key");

    let competing = swap_transaction(&programs, &mut ledger, &pool, &market_wallet, &model[1], 535);
    let spent_tip = pool.points[0].clone();
    let points = ledger.commit(&competing, "independent-wallet-swap-invalidates-original-pool-predecessor");
    assert!(!ledger.live.contains_key(&spent_tip));
    pool.points = points[..3].to_vec();
    pool.revision += 1;

    let replacement = mandate.swap(&ledger, &programs, &pool, &intent, request);
    assert_ne!(candidate.hash(), replacement.hash());
    let mut stale_witnesses = replacement.witnesses().into_iter().collect::<Vec<_>>();
    stale_witnesses[5] = candidate.witnesses().get(5).unwrap();
    let stale_signature = replacement.as_advanced_builder().set_witnesses(stale_witnesses).build();
    ledger.reject_signed(&stale_signature, &["Inputs[5].Lock"], "old-delegate-transaction-signature-cannot-authorize-replacement");
    let points =
        checked_commit_with("signed-intent", &installed, &mut ledger, &replacement, "same-owner-intent-applies-to-fresh-pool-quote");
    mandate.state = points[3].clone();
    mandate.wallet = points[4].clone();
    mandate.nonce += 1;
    pool.points = points[..3].to_vec();
    pool.revision += 1;
    assert_eq!(value(&ledger, &mandate.wallet), 4000);
    assert_eq!(value(&ledger, &points[5]), number(&model[2], "received"));
    assert_model_state(quoted_state(&ledger, &pool), &model[2]);

    let funding = ledger.seed_funding(DELEGATE, 536);
    let replay = mandate.swap(&ledger, &programs, &pool, &intent, Request { funding: &funding, ..request });
    ledger.reject(&replay, &["Inputs[3].Lock"], "consumed-nonce-rejects-detached-replay");
    let registered = mandate.swap(&ledger, &programs, &pool, &intent, Request { funding: &funding, mode: REGISTERED, ..request });
    ledger.reject(&registered, &["Inputs[3].Lock"], "consumed-nonce-clears-registered-authorization");

    let register = mandate.admin(&mut ledger, &intent, REGISTER, OWNER, 541);
    mandate.state = ledger.commit(&register, "owner-registers-next-intent-with-native-signature")[0].clone();
    let zero_sig = Request { funding: &funding, mode: REGISTERED, signature: [0; 64], ..request };
    let registered = mandate.swap(&ledger, &programs, &pool, &intent, zero_sig);
    let points =
        checked_commit_with("signed-intent", &installed, &mut ledger, &registered, "delegate-settles-fresh-registered-mandate");
    mandate.state = points[3].clone();
    mandate.wallet = points[4].clone();
    mandate.nonce += 1;
    pool.points = points[..3].to_vec();
    pool.revision += 1;
    assert_eq!(value(&ledger, &mandate.wallet), 2000);
    assert_eq!(value(&ledger, &points[5]), number(&model[3], "received"));
    assert_model_state(quoted_state(&ledger, &pool), &model[3]);

    let register = mandate.admin(&mut ledger, &intent, REGISTER, OWNER, 542);
    mandate.state = ledger.commit(&register, "owner-registers-nonce-two-before-revocation")[0].clone();
    let funding = ledger.seed_funding(DELEGATE, 543);
    let future = mandate.digest(&intent, mandate.domain, mandate.nonce);
    let approved = Request { funding: &funding, signature: sign(OWNER, future), ..request };
    let before_revocation = mandate.swap(&ledger, &programs, &pool, &intent, approved);
    ledger.accept_candidate(&before_revocation, "outstanding-detached-intent-valid-before-revocation");

    let revoke = mandate.admin(&mut ledger, &intent, REVOKE, OWNER, 537);
    let unauthorized = mandate.admin(&mut ledger, &intent, REVOKE, DELEGATE, 538);
    ledger.reject(&unauthorized, &["Inputs[0].Lock"], "delegate-cannot-change-revocation-state");
    let revoked_state = mandate.state.clone();
    mandate.state = ledger.commit(&revoke, "owner-revokes-outstanding-nonce-two")[0].clone();
    assert!(!ledger.live.contains_key(&revoked_state));
    mandate.nonce += 1;
    let revoked = mandate.swap(&ledger, &programs, &pool, &intent, approved);
    ledger.reject(&revoked, &["Inputs[3].Lock"], "revoked-detached-authority-rejects-after-owner-spend");
    let revoked = mandate.swap(&ledger, &programs, &pool, &intent, Request { funding: &funding, ..zero_sig });
    ledger.reject(&revoked, &["Inputs[3].Lock"], "revocation-clears-outstanding-native-approval");

    let owner_funding = ledger.seed_funding(OWNER, 539);
    let refund = ledger.build(
        &[mandate.state.clone(), mandate.wallet.clone(), owner_funding],
        vec![token(&programs.asset, &pool.assets[0], OWNER, 2000), cell(owner_lock(OWNER), None, vec![])],
        1,
        vec![Mandate::witness(&intent, REFUND, [0; 64])],
    );
    let refund = ledger.commit(&refund, "owner-recovers-unspent-mandate-assets-and-capacity");
    assert_eq!(value(&ledger, &refund[0]), 2000);
    use std::path::Path;
    ledger.archive(&Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/signed-intent"), &installed);
}
