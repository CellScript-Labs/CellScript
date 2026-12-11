//! Matched registered and detached swap authorizations on the pinned node.

#[path = "signed_batch.rs"]
mod batch;
use super::intent_signing as client;

use super::{
    backend::{cell, prefixed, Backend, Cell, Program, FEE},
    bundle,
    protocol::{self, Pool, Programs, SwapAmount, Wallet},
    quote,
    signed_intent_recipe::Domain,
};
use anyhow::{ensure, Context, Result};
use cellscript::{runtime_errors::CellScriptRuntimeError, EntryWitnessArg as Arg};
use cellscript_ckb_adapter::CkbSdkAcceptance;
use ckb_jsonrpc_types::{EntryCompleted, EstimateCycles};
use ckb_types::{bytes::Bytes, core::TransactionView, packed, prelude::*};
use client::{freeze_deployment, AuthorizationDomain, Scope};
use secp256k1::{Keypair, Secp256k1, SecretKey};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

const VERIFIER_HASH: &str = "988bab12eab02ebfccc2d2a84da46f4119c5343797ada24104683e61cd07d26e";
pub(super) const VERIFIER_NAME: &str = "pinned-bip340";
const VERIFIER_INDEX: usize = 8;
const REGISTERED: u64 = 0;
const DETACHED: u64 = 1;
const REGISTER: u64 = 2;
const REVOKE: u64 = 3;
const REFUND: u64 = 4;
const REGISTER_BATCH: u64 = 7;
const FUNDED: u128 = 6_000;
const TRADE: u128 = 2_000;

struct Mandate {
    scope: Scope,
    domain: AuthorizationDomain,
    state: packed::OutPoint,
    custody: packed::OutPoint,
    nonce: u64,
}

struct SwapFragment {
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
    quote: quote::SwapQuote,
}

impl Mandate {
    fn create(
        node: &mut Backend,
        programs: &Programs,
        intent: &Program,
        pool: &Pool,
        owner: &mut Wallet,
        delegate: u8,
        signing_key: &Keypair,
    ) -> Result<Self> {
        let funding = owner.funding()?;
        let input = packed::CellInput::new_builder().previous_output(funding.clone()).build();
        let type_id = cellscript_ckb_adapter::type_id_args_from_first_input(&input, 0);
        let identity = packed::Script::new_builder()
            .code_hash(cellscript::ckb_abi::type_id::CODE_HASH)
            .hash_type(1u8)
            .args(Bytes::copy_from_slice(&type_id).pack())
            .build();
        let domain = AuthorizationDomain {
            network: node.network_domain,
            genesis: node.network_domain,
            instance: identity.calc_script_hash().unpack(),
        };
        let owner_hash = node.owner(owner.key).calc_script_hash().unpack();
        let scope = Scope {
            owner: owner_hash,
            owner_key: signing_key.x_only_public_key().0.serialize(),
            delegate: node.owner(delegate).calc_script_hash().unpack(),
            recipient: owner_hash,
            pool: pool.identity.calc_script_hash().unpack(),
            pool_controller: pool.controller.calc_script_hash().unpack(),
            asset_a: pool.assets[0].calc_script_hash().unpack(),
            asset_b: pool.assets[1].calc_script_hash().unpack(),
            maximum_input: 2_200,
            minimum_output: 8_000,
            maximum_fee: FEE,
            maximum_capacity_debit: 0,
        };
        let lock = intent.script(&domain.instance);
        let state = scope.state(&intent.metadata, 0, [0; 32]).map_err(anyhow::Error::msg)?;
        let mut custody = protocol::token(programs, node, &pool.assets[0], owner.key, FUNDED)?;
        custody.0 = custody.0.as_builder().lock(lock.clone()).build();
        let remainder = protocol::value(node, &owner.a)?.checked_sub(FUNDED).context("owner cannot fund mandate")?;
        let transaction = node.build(
            &[funding, owner.a.clone()],
            vec![
                cell(lock, Some(identity), state),
                custody,
                protocol::token(programs, node, &pool.assets[0], owner.key, remainder)?,
                cell(node.owner(owner.key), None, vec![]),
            ],
            3,
            vec![],
        )?;
        let outputs = node.commit(&node.sign(&transaction)?, "owner-creates-type-id-and-funds-signed-swap-mandate")?;
        owner.a = outputs[2].clone();
        Ok(Self { scope, domain, state: outputs[0].clone(), custody: outputs[1].clone(), nonce: 0 })
    }

    fn message(&self, intent: &Program, batch: bool) -> Result<[u8; 152]> {
        let state = self.scope.state(&intent.metadata, self.nonce, [0; 32]).map_err(anyhow::Error::msg)?;
        let message = if batch { self.domain.batch_message(&state, self.nonce) } else { self.domain.message(&state, self.nonce) };
        message.context("mandate has an invalid fixed state layout")
    }

    fn digest(&self, intent: &Program) -> Result<[u8; 32]> {
        let state = self.scope.state(&intent.metadata, self.nonce, [0; 32]).map_err(anyhow::Error::msg)?;
        self.domain.digest(&state, self.nonce).context("mandate has an invalid fixed state layout")
    }

    fn admin(&self, node: &mut Backend, intent: &Program, owner: &mut Wallet, register: bool) -> Result<TransactionView> {
        self.admin_with_mode(node, intent, owner, if register { REGISTER } else { REVOKE })
    }

    fn admin_with_mode(&self, node: &Backend, intent: &Program, owner: &mut Wallet, mode: u64) -> Result<TransactionView> {
        let register = mode != REVOKE;
        let nonce = self.nonce + u64::from(!register);
        let commitment = if register { ckb_hash::blake2b_256(self.message(intent, mode == REGISTER_BATCH)?) } else { [0; 32] };
        let state = self.scope.state(&intent.metadata, nonce, commitment).map_err(anyhow::Error::msg)?;
        let current = &node.live[&self.state].0;
        let headers = if register { vec![self.domain.genesis.pack()] } else { vec![] };
        node.build_with_header_deps(
            &[self.state.clone(), owner.funding()?],
            vec![(current.clone(), Bytes::from(state)), cell(node.owner(owner.key), None, vec![])],
            1,
            vec![witness(intent, mode, [0; 64])?],
            &headers,
        )
    }

    fn candidate(
        &self,
        node: &Backend,
        programs: &Programs,
        intent: &Program,
        pool: &Pool,
        funding: &packed::OutPoint,
        keys: [u8; 2],
    ) -> Result<(TransactionView, quote::SwapQuote)> {
        let [owner, delegate] = keys;
        let SwapFragment { mut inputs, mut outputs, quote } = self.swap_fragment(node, programs, intent, pool, owner, TRADE)?;
        ensure!(quote.amount_out >= self.scope.minimum_output, "swap cannot meet the signed minimum");
        inputs.push(funding.clone());
        outputs.push(cell(node.owner(delegate), None, vec![]));
        let pool_witness = protocol::composed_swap_witness(
            programs,
            [0, 0],
            quote::Direction::AForB,
            SwapAmount::ExactInput { gross: TRADE, minimum_output: 1 },
        )?;
        let transaction = node.build_with_header_deps(&inputs, outputs, 6, vec![pool_witness], &[self.domain.genesis.pack()])?;
        Ok((transaction, quote))
    }

    fn swap_fragment(
        &self,
        node: &Backend,
        programs: &Programs,
        intent: &Program,
        pool: &Pool,
        owner: u8,
        amount: u128,
    ) -> Result<SwapFragment> {
        let quoted = node
            .measure_quote("signed-intent-exact-a-for-b", || quote::swap_exact_in(pool.state, quote::Direction::AForB, amount, 1))?;
        let mut inputs = pool.points.clone();
        inputs.extend([self.state.clone(), self.custody.clone()]);
        let reserve_a = protocol::reserve(programs, pool, 0, quoted.next.reserve_a)?;
        let reserve_b = protocol::reserve(programs, pool, 1, quoted.next.reserve_b)?;
        let state = self.scope.state(&intent.metadata, self.nonce + 1, [0; 32]).map_err(anyhow::Error::msg)?;
        let custody = protocol::value(node, &self.custody)?.checked_sub(amount).context("mandate custody cannot fund swap")?;
        let mut custody_output = protocol::token(programs, node, &pool.assets[0], owner, custody)?;
        custody_output.0 = node.live[&self.custody].0.clone();
        let mut outputs = vec![
            cell(
                pool.controller.clone(),
                Some(pool.identity.clone()),
                protocol::pool_data(programs, node, pool, quoted.next, pool.revision + 1)?,
            ),
            reserve_a,
            reserve_b,
            (node.live[&self.state].0.clone(), Bytes::from(state)),
            custody_output,
            protocol::token(programs, node, &pool.assets[1], owner, quoted.amount_out)?,
        ];
        for (output, point) in outputs.iter_mut().take(5).zip(&inputs) {
            output.0 = output.0.clone().as_builder().capacity(node.live[point].0.capacity()).build();
        }
        Ok(SwapFragment { inputs, outputs, quote: quoted })
    }

    fn settle(&mut self, node: &Backend, pool: &mut Pool, outputs: &[packed::OutPoint], quote: quote::SwapQuote) -> Result<()> {
        self.nonce += 1;
        self.state = outputs[3].clone();
        self.custody = outputs[4].clone();
        update_pool(pool, outputs, quote.next);
        ensure!(protocol::value(node, &pool.points[1])? == quote.next.reserve_a, "incorrect live reserve A");
        ensure!(protocol::value(node, &pool.points[2])? == quote.next.reserve_b, "incorrect live reserve B");
        ensure!(protocol::value(node, &outputs[5])? == quote.amount_out, "recipient did not receive exact quote");
        Ok(())
    }
}

fn update_pool(pool: &mut Pool, outputs: &[packed::OutPoint], state: quote::PoolState) {
    pool.points = outputs[..3].to_vec();
    pool.state = state;
    pool.revision += 1;
}

fn witness(intent: &Program, mode: u64, signature: [u8; 64]) -> Result<packed::WitnessArgs> {
    intent.witness(&[Arg::U64(mode), Arg::Bytes(signature.to_vec())])
}

fn authorize(tx: &TransactionView, intent: &Program, mode: u64, signature: [u8; 64]) -> Result<TransactionView> {
    let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
    witnesses[3] = witness(intent, mode, signature)?.as_bytes().pack();
    Ok(tx.as_advanced_builder().set_witnesses(witnesses).build())
}

pub(super) fn checked_signature(node: &Backend, programs: &[&Program], tx: &TransactionView) -> Result<(TransactionView, Value)> {
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), programs, node, tx)?;
    let (signed, evidence) = prepared.sign(programs, node)?;
    let preflight = estimate_and_admit(node, &signed)?;
    Ok((
        signed,
        json!({"bundle":prepared.report,"signing":evidence,"estimate_cycles":preflight.estimate_cycles,"tx_pool":preflight.tx_pool}),
    ))
}

pub(super) struct IntentPreflight {
    pub(super) estimate_cycles: EstimateCycles,
    pub(super) tx_pool: EntryCompleted,
}

pub(super) fn estimate_and_admit(node: &Backend, signed: &TransactionView) -> Result<IntentPreflight> {
    let acceptance = CkbSdkAcceptance::new(&node.rpc);
    let estimate = acceptance.estimate_cycles(signed)?;
    let pool = acceptance.test_tx_pool_accept(signed)?;
    ensure!(estimate.cycles == pool.cycles, "estimation and tx-pool validation disagree for signed intent");
    Ok(IntentPreflight { estimate_cycles: estimate, tx_pool: pool })
}

pub(super) fn bytes_record(tx: &TransactionView, acceptance: Value) -> Value {
    json!({
        "raw_transaction_hash":prefixed(tx.hash().as_slice()),
        "serialized_transaction_hash":prefixed(&ckb_hash::blake2b_256(tx.data().as_slice())),
        "transaction_bytes":tx.data().as_slice().len(),
        "witness_bytes":tx.witnesses().into_iter().map(|w| w.raw_data().len()).sum::<usize>(),
        "acceptance":acceptance,
    })
}

pub(super) fn pinned_verifier(path: &Path) -> Result<(Vec<u8>, [u8; 32])> {
    let verifier = fs::read(path)?;
    let verifier_hash = ckb_hash::blake2b_256(&verifier);
    ensure!(hex::encode(verifier_hash) == VERIFIER_HASH, "BIP340 verifier differs from the pinned executable");
    Ok((verifier, verifier_hash))
}

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    cellc: &Path,
    verifier_path: &Path,
    elf_hashes: &mut BTreeMap<String, String>,
    batch: bool,
    wallet_deadlines: bool,
) -> Result<()> {
    let (verifier, verifier_hash) = pinned_verifier(verifier_path)?;
    let package = node.run_dir.join("packages/finance/signed-intent");
    freeze_deployment(&package, node.network_domain, node.secp_code.unpack(), verifier_hash).map_err(anyhow::Error::msg)?;
    let intent = Program::compile(&package, "signed-intent", false, cellc, node, &node.run_dir.join("artifacts"))?;
    let admitted = [&programs.asset, &programs.reserve, &programs.lp, &programs.minimum, &programs.pool, &intent];
    let recipe = Domain::Swap(&programs.pool);
    let mut deployment = admitted.iter().map(|program| (program.name.as_str(), program.code())).collect::<Vec<_>>();
    deployment.insert(5, (VERIFIER_NAME, &verifier));
    let keys = [node.key_labels[0], node.key_labels[1]];
    let [mut owner, mut delegate, second_owner] = protocol::deploy_code_and_fund(
        node,
        &deployment,
        [(keys[0], 24), (keys[1], 12), (node.key_labels[2], if batch { 12 } else { 0 })],
        "deploy-intent-pool-and-pinned-bip340",
    )?;
    let verifier_point = node.code_points[VERIFIER_NAME].clone();
    ensure!(node.deps[VERIFIER_INDEX].out_point() == verifier_point, "the pinned verifier has the wrong CellDep index");
    ensure!(ckb_hash::blake2b_256(&node.refresh(&verifier_point)?.1) == verifier_hash, "live BIP340 code differs from the deployment");
    elf_hashes.extend(deployment.iter().map(|(name, code)| ((*name).to_owned(), prefixed(&ckb_hash::blake2b_256(code)))));

    if batch {
        return batch::run(node, programs, &intent, &admitted, [owner, second_owner], delegate);
    }
    let assets = protocol::issue_assets(programs, node, &mut owner, &mut delegate)?;
    let (mut pool, create) = protocol::initialise(programs, node, &mut owner, assets, 30, 1, 100_000, 500_000)?;
    let genesis =
        crate::pool_operation_recipe::compose(node, programs, &pool, crate::pool_operation_recipe::Operation::Initialise, create)?;
    let prepared = genesis.prepare(node, &admitted)?;
    let (signed, signing) = genesis.sign(node, &admitted, &prepared)?;
    let outputs = node.commit(&signed, "bootstrap-live-pool-for-the-matched-intent-paths")?;
    genesis.record(node, &prepared)?;
    let record = node.records.last_mut().context("missing intent pool genesis")?;
    record["formal_bundle"] = prepared.report;
    record["signing"] = serde_json::to_value(signing)?;
    pool.points = outputs[..3].to_vec();
    owner.a = outputs[3].clone();
    owner.b = outputs[4].clone();
    let curve = Secp256k1::new();
    let signing_key = Keypair::from_secret_key(&curve, &SecretKey::from_byte_array(&[keys[0]; 32])?);
    let mut mandate = Mandate::create(node, programs, &intent, &pool, &mut owner, keys[1], &signing_key)?;

    let funding = delegate.funding()?;
    let (candidate, _) = mandate.candidate(node, programs, &intent, &pool, &funding, keys)?;
    let detached_signature = curve.sign_schnorr_no_aux_rand(&mandate.digest(&intent)?, &signing_key).to_byte_array();
    let before = authorize(&candidate, &intent, REGISTERED, [0; 64])?;
    node.reject(
        &before,
        &intent,
        "unregistered-mandate-cannot-use-the-registered-path",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;
    let detached = authorize(&candidate, &intent, DETACHED, detached_signature)?;
    let (detached, evidence) = recipe.prepare(node, &admitted, &intent, &detached)?.observe();
    node.records.push(
        json!({"case":"detached-without-registration","status":"node-tx-pool-accepted","candidate":bytes_record(&detached, evidence)}),
    );

    let register = mandate.admin(node, &intent, &mut owner, true)?;
    let wrong = node.node.get_block_by_number(1)?;
    let wrong_hash = wrong["header"]["hash"].as_str().context("missing canonical non-genesis header")?;
    let wrong_hash = packed::Byte32::from_slice(&hex::decode(wrong_hash.trim_start_matches("0x"))?)?;
    let wrong_register = register.as_advanced_builder().set_header_deps(vec![wrong_hash.clone()]).build();
    node.reject(
        &wrong_register,
        &intent,
        "registration-rejects-another-canonical-header",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;
    let (register, _) = checked_signature(node, &admitted, &register)?;
    mandate.state = node.commit(&register, "owner-registers-nonce-zero")?[0].clone();

    let (candidate, _) = mandate.candidate(node, programs, &intent, &pool, &funding, keys)?;
    if wallet_deadlines {
        let registered = authorize(&candidate, &intent, REGISTERED, [0; 64])?;
        let detached = authorize(&candidate, &intent, DETACHED, detached_signature)?;
        ensure!(
            registered.data().raw().as_slice() == detached.data().raw().as_slice(),
            "wallet deadline routes must authorize the same raw transaction"
        );
        let artifacts = node.run_dir.join("artifacts");
        let candidates = vec![
            ("deadline-intent-registered", bundle::prepare(&artifacts, &admitted, node, &registered)?),
            ("deadline-intent-detached", bundle::prepare(&artifacts, &admitted, node, &detached)?),
        ];
        let genesis = packed::Byte32::from_slice(&node.network_domain)?;
        super::wallet_deadlines::compare(node, &admitted, candidates, genesis, "deadline-intent-detached")?;
        return Ok(());
    }
    let mut matched = Vec::new();
    for (name, mode, signature) in [("registered", REGISTERED, [0; 64]), ("detached", DETACHED, detached_signature)] {
        let candidate = authorize(&candidate, &intent, mode, signature)?;
        let wrong = candidate.as_advanced_builder().set_header_deps(vec![wrong_hash.clone()]).build();
        node.reject(
            &wrong,
            &intent,
            &format!("{name}-rejects-another-canonical-header"),
            CellScriptRuntimeError::AssertionFailed as i64,
        )?;
        let absent = candidate.as_advanced_builder().set_header_deps(vec![]).build();
        node.reject(
            &absent,
            &intent,
            &format!("{name}-rejects-an-absent-header"),
            CellScriptRuntimeError::HeaderDepMissing.code() as i64,
        )?;
        matched.push(recipe.prepare(node, &admitted, &intent, &candidate)?.observe());
    }
    let [(registered, registered_evidence), (detached, detached_evidence)] =
        <[_; 2]>::try_from(matched).map_err(|_| anyhow::anyhow!("expected both authorization routes"))?;
    ensure!(registered.data().raw().as_slice() == detached.data().raw().as_slice(), "the two modes changed the raw transaction");
    for (index, (left, right)) in registered.witnesses().into_iter().zip(detached.witnesses()).enumerate() {
        ensure!(left.raw_data().len() == right.raw_data().len(), "the two modes changed the witness sizes");
        ensure!((left == right) == (index != 3), "the two modes changed witnesses outside the mandate Lock");
    }
    node.records.push(json!({"case":"matched-authorizations","status":"both-node-tx-pool-accepted",
        "genesis":node.genesis,"verifier_cell_dep_index":VERIFIER_INDEX,"verifier_out_point":prefixed(verifier_point.as_slice()),
        "registered":bytes_record(&registered, registered_evidence),"detached":bytes_record(&detached, detached_evidence)}));

    let market_funding = owner.funding()?;
    let (market, state, _) = protocol::swap(programs, node, &pool, &owner, market_funding, 175, quote::Direction::AForB)?;
    let points = node.commit(&node.sign(&market)?, "market-swap-replaces-the-quoted-pool-predecessor")?;
    update_pool(&mut pool, &points, state);
    let stale = node.submit_stale_original(&detached)?;
    node.records.push(
        json!({"case":"original-signed-quote-spends-a-dead-pool-predecessor","status":"stale-input-rejected","observation":stale}),
    );
    let (replacement, quote) = mandate.candidate(node, programs, &intent, &pool, &funding, keys)?;
    let replacement = authorize(&replacement, &intent, DETACHED, detached_signature)?;
    let replacement = recipe.prepare(node, &admitted, &intent, &replacement)?;
    ensure!(replacement.signed.hash() != detached.hash(), "the successor quote did not change the raw transaction");
    ensure!(replacement.signed.witnesses().get(3) == detached.witnesses().get(3), "owner had to sign again");
    ensure!(replacement.signed.witnesses().get(5) != detached.witnesses().get(5), "delegate failed to sign the new transaction");
    let competing_funding = delegate.funding()?;
    let (competing, _) = mandate.candidate(node, programs, &intent, &pool, &competing_funding, keys)?;
    let competing = authorize(&competing, &intent, DETACHED, detached_signature)?;
    let (competing, competing_evidence) = recipe.prepare(node, &admitted, &intent, &competing)?.observe();
    let revoke = mandate.admin(node, &intent, &mut owner, false)?;
    let (revoke, revoke_evidence) = checked_signature(node, &admitted, &revoke)?;
    let spent_nonce_cell = mandate.state.clone();
    ensure!(
        replacement.signed.hash() != competing.hash()
            && replacement.signed.hash() != revoke.hash()
            && [&replacement.signed, &competing, &revoke].iter().all(|tx| tx.input_pts_iter().any(|point| point == spent_nonce_cell)),
        "the nonce race lacks distinct contenders spending the same live mandate"
    );
    let winner = replacement.signed.hash();
    let points = replacement.commit(node, "settle-detached-intent-after-requote-and-delegate-resign")?;
    mandate.settle(node, &mut pool, &points, quote)?;
    let nonce_state = mandate.scope.state(&intent.metadata, mandate.nonce, [0; 32]).map_err(anyhow::Error::msg)?;
    ensure!(
        mandate.nonce == 1
            && node.refresh(&mandate.state)?.1.as_ref() == nonce_state.as_slice()
            && protocol::value(node, &mandate.custody)? == FUNDED - TRADE,
        "nonce race settled a different output state or debited custody more than once"
    );
    for (case, loser, preflight) in [
        ("same-nonce-settlement-loses-to-first-execution", competing, competing_evidence),
        ("same-nonce-revocation-loses-to-execution", revoke, revoke_evidence),
    ] {
        let rejected = node.submit_stale_original(&loser)?;
        node.records.push(json!({"case":case,"status":"stale-input-rejected","observation":rejected,
            "original_signed_transaction":prefixed(loser.data().as_slice()),"original_preflight":preflight,
            "mandate_predecessor":prefixed(spent_nonce_cell.as_slice()),"winner_raw_hash":prefixed(winner.as_slice())}));
    }

    let funding = delegate.funding()?;
    let (next, quote) = mandate.candidate(node, programs, &intent, &pool, &funding, keys)?;
    let replay = authorize(&next, &intent, DETACHED, detached_signature)?;
    node.reject(
        &replay,
        &intent,
        "advancing-the-nonce-invalidates-the-prior-owner-signature",
        CellScriptRuntimeError::Bip340ChildRejected as i64,
    )?;
    let register = mandate.admin(node, &intent, &mut owner, true)?;
    let (register, _) = checked_signature(node, &admitted, &register)?;
    mandate.state = node.commit(&register, "owner-registers-at-the-next-nonce")?[0].clone();
    let (next, _) = mandate.candidate(node, programs, &intent, &pool, &funding, keys)?;
    let registered = authorize(&next, &intent, REGISTERED, [0; 64])?;
    let registered = recipe.prepare(node, &admitted, &intent, &registered)?;
    let points = registered.commit(node, "settle-an-owner-registered-intent-on-the-live-pool")?;
    mandate.settle(node, &mut pool, &points, quote)?;

    let funding = delegate.funding()?;
    let (pending, _) = mandate.candidate(node, programs, &intent, &pool, &funding, keys)?;
    let signature = curve.sign_schnorr_no_aux_rand(&mandate.digest(&intent)?, &signing_key).to_byte_array();
    let pending = authorize(&pending, &intent, DETACHED, signature)?;
    let (pending, pending_evidence) = recipe.prepare(node, &admitted, &intent, &pending)?.observe();
    let revoke = mandate.admin(node, &intent, &mut owner, false)?;
    let (revoke, _) = checked_signature(node, &admitted, &revoke)?;
    let spent_nonce_cell = mandate.state.clone();
    let backed_before = protocol::value(node, &mandate.custody)?;
    ensure!(
        pending.input_pts_iter().any(|point| point == spent_nonce_cell)
            && revoke.input_pts_iter().any(|point| point == spent_nonce_cell),
        "settlement and revocation do not contend for the same live mandate"
    );
    mandate.state = node.commit(&revoke, "owner-revokes-a-still-executable-signed-intent")?[0].clone();
    mandate.nonce += 1;
    let rejected = node.submit_stale_original(&pending)?;
    let nonce_state = mandate.scope.state(&intent.metadata, mandate.nonce, [0; 32]).map_err(anyhow::Error::msg)?;
    ensure!(
        mandate.nonce == 3
            && node.refresh(&mandate.state)?.1.as_ref() == nonce_state.as_slice()
            && protocol::value(node, &mandate.custody)? == backed_before,
        "revocation changed custody or failed to advance its nonce"
    );
    node.records.push(
        json!({"case":"same-nonce-settlement-loses-to-revocation","status":"stale-input-rejected","observation":rejected,
        "original_signed_transaction":prefixed(pending.data().as_slice()),"original_preflight":pending_evidence,
        "mandate_predecessor":prefixed(spent_nonce_cell.as_slice()),"winner_raw_hash":prefixed(revoke.hash().as_slice())}),
    );
    let (revoked, _) = mandate.candidate(node, programs, &intent, &pool, &funding, keys)?;
    let revoked = authorize(&revoked, &intent, DETACHED, signature)?;
    node.reject(&revoked, &intent, "revoked-signature-rejects-with-live-inputs", CellScriptRuntimeError::Bip340ChildRejected as i64)?;

    let remainder = protocol::value(node, &mandate.custody)?;
    ensure!(remainder == FUNDED - 2 * TRADE, "mandate custody conservation failed");
    let refund = node.build(
        &[mandate.state, mandate.custody, owner.funding()?],
        vec![protocol::token(programs, node, &pool.assets[0], owner.key, remainder)?, cell(node.owner(owner.key), None, vec![])],
        1,
        vec![witness(&intent, REFUND, [0; 64])?],
    )?;
    let (refund, _) = checked_signature(node, &admitted, &refund)?;
    let points = node.commit(&refund, "owner-refunds-all-unspent-assets-and-closes-the-mandate")?;
    ensure!(protocol::value(node, &points[0])? == remainder, "incorrect final owner refund");
    Ok(())
}
