//! Matched delegated claim redemption against live vault and reserve Cells.

#[path = "../../../finance_client/signed_claim_intent.rs"]
mod client;
#[path = "signed_native_claim.rs"]
mod native;

use super::super::{
    backend::{cell, prefixed, Backend, Cell, Program, CELL_CAPACITY, FEE},
    signed_intent::{bytes_record, checked_signature, pinned_verifier, VERIFIER_NAME},
    signed_intent_recipe::Domain,
};
use super::{deposit, issue_asset, observe_vault, open, protocol, submit, value, Position, Programs, Wallet};
use anyhow::{ensure, Context, Result};
use cellscript::{package::frozen_interface::EntrySelection, runtime_errors::CellScriptRuntimeError, EntryWitnessArg as Arg};
use ckb_types::{bytes::Bytes, core::TransactionView, packed, prelude::*};
use client::{claim_digest, freeze_claim_deployment, AuthorizationDomain, ClaimScope};
use secp256k1::{Keypair, Secp256k1, SecretKey};
use serde_json::json;
use std::{collections::BTreeMap, path::Path};

const VERIFIER_INDEX: usize = 7;
const SUPPLY: u128 = 12_000;
const FUNDED: u128 = 8_000;
const REDEEM: u128 = 2_500;
const INDEPENDENT_REDEEM: u128 = 500;
const REGISTERED: u64 = 0;
const DETACHED: u64 = 1;
const REGISTER: u64 = 2;
const REVOKE: u64 = 3;
const REFUND: u64 = 4;

struct Mandate {
    scope: ClaimScope,
    domain: AuthorizationDomain,
    state: packed::OutPoint,
    custody: packed::OutPoint,
    nonce: u64,
}

impl Mandate {
    fn create(
        node: &mut Backend,
        programs: &Programs,
        intent: &Program,
        vault: &Position,
        owner: &mut Wallet,
        ticket: packed::OutPoint,
        keys: [u8; 2],
        signing_key: &Keypair,
    ) -> Result<(Self, packed::OutPoint)> {
        let [delegate, recipient] = keys;
        let scope = ClaimScope {
            owner: node.owner(owner.key).calc_script_hash().unpack(),
            owner_key: signing_key.x_only_public_key().0.serialize(),
            delegate: node.owner(delegate).calc_script_hash().unpack(),
            recipient: node.owner(recipient).calc_script_hash().unpack(),
            vault: vault.layout.vault_type.calc_script_hash().unpack(),
            controller: vault.layout.state_lock.calc_script_hash().unpack(),
            asset: vault.asset.calc_script_hash().unpack(),
            claim: vault.layout.claim_type.calc_script_hash().unpack(),
            maximum_burn: 3_000,
            minimum_payment: 1_000,
            maximum_fee: FEE,
            maximum_payment_capacity: CELL_CAPACITY,
        };
        let remainder = value(node, &ticket)?.checked_sub(FUNDED).context("insufficient claim for mandate")?;
        let claims = [programs.ticket(node, vault, owner.key, FUNDED)?, programs.ticket(node, vault, owner.key, remainder)?];
        Self::grant(node, programs, intent, owner, ticket, scope, claims)
    }

    fn grant(
        node: &mut Backend,
        programs: &Programs,
        intent: &Program,
        owner: &mut Wallet,
        ticket: packed::OutPoint,
        scope: ClaimScope,
        [mut custody, remainder]: [Cell; 2],
    ) -> Result<(Self, packed::OutPoint)> {
        let funding = owner.funding()?;
        let input = packed::CellInput::new_builder().previous_output(funding.clone()).build();
        let args = cellscript_ckb_adapter::type_id_args_from_first_input(&input, 0);
        let identity = packed::Script::new_builder()
            .code_hash(cellscript::ckb_abi::type_id::CODE_HASH)
            .hash_type(1u8)
            .args(Bytes::copy_from_slice(&args).pack())
            .build();
        let domain = AuthorizationDomain {
            network: node.network_domain,
            genesis: node.network_domain,
            instance: identity.calc_script_hash().unpack(),
        };
        let lock = intent.script(&domain.instance);
        let state = scope.state(&intent.metadata, 0, [0; 32]).map_err(anyhow::Error::msg)?;
        custody.0 = custody.0.as_builder().lock(lock.clone()).build();
        if scope.asset == [0; 32] {
            let occupied = custody.0.occupied_capacity(ckb_types::core::Capacity::bytes(custody.1.len())?)?.as_u64();
            custody.0 = custody.0.as_builder().capacity(occupied).build();
        }
        let grant = node.build(
            &[funding, ticket],
            vec![cell(lock, Some(identity), state), custody, remainder, cell(node.owner(owner.key), None, vec![])],
            3,
            programs.witness(&[(1, 0, 0)])?,
        )?;
        let points = submit(node, programs, &grant, "holder-funds-claim-mandate-and-retains-an-independent-claim")?;
        Ok((Self { scope, domain, state: points[0].clone(), custody: points[1].clone(), nonce: 0 }, points[2].clone()))
    }

    fn digest(&self, intent: &Program) -> Result<[u8; 32]> {
        let state = self.scope.state(&intent.metadata, self.nonce, [0; 32]).map_err(anyhow::Error::msg)?;
        claim_digest(self.domain, &state, self.nonce).context("invalid claim intent layout")
    }

    fn auth(&self, node: &Backend, intent: &Program, owner: &mut Wallet, operation: u64) -> Result<TransactionView> {
        let (nonce, hash, headers) = if operation == REGISTER {
            (self.nonce, self.digest(intent)?, vec![self.domain.genesis.pack()])
        } else {
            (self.nonce + 1, [0; 32], Vec::new())
        };
        let state = self.scope.state(&intent.metadata, nonce, hash).map_err(anyhow::Error::msg)?;
        node.build_with_header_deps(
            &[self.state.clone(), owner.funding()?],
            vec![(node.live[&self.state].0.clone(), state.into()), cell(node.owner(owner.key), None, vec![])],
            1,
            vec![witness(intent, operation, [0; 64])?],
            &headers,
        )
    }

    fn refund(
        &self,
        node: &Backend,
        programs: &Programs,
        intent: &Program,
        funding: packed::OutPoint,
        owner: u8,
    ) -> Result<TransactionView> {
        let (custody, data) = &node.live[&self.custody];
        let mut witnesses = programs.witness(&[(1, 0, 0)])?;
        witnesses[0] = witness(intent, REFUND, [0; 64])?;
        node.build(
            &[self.state.clone(), self.custody.clone(), funding],
            vec![(custody.clone().as_builder().lock(node.owner(owner)).build(), data.clone()), cell(node.owner(owner), None, vec![])],
            1,
            witnesses,
        )
    }

    fn settle(&mut self, node: &mut Backend, vault: &mut Position, outputs: &[packed::OutPoint], amount: u128) -> Result<()> {
        self.nonce += 1;
        self.state = outputs[4].clone();
        self.custody = outputs[3].clone();
        vault.continue_at(outputs, vault.supply - amount);
        observe_vault(node, vault)?;
        let (payment, _) = node.refresh(&outputs[2])?;
        ensure!(payment.type_().to_opt() == Some(vault.asset.clone()), "actual payment uses a different asset");
        ensure!(payment.lock().calc_script_hash().as_slice() == self.scope.recipient, "actual payment changed the recipient");
        ensure!(value(node, &outputs[2])? == amount, "actual payment amount differs from the debit");
        Ok(())
    }
}

struct Redemption<'a> {
    programs: &'a Programs,
    intent: &'a Program,
    vault: &'a Position,
    mandate: &'a Mandate,
    delegate: u8,
}

impl Redemption<'_> {
    fn candidate(&self, node: &Backend, funding: &packed::OutPoint, amount: u128, recipient: u8) -> Result<TransactionView> {
        let mandate = self.mandate;
        let [state, reserve, payment, mut change] =
            self.vault.release(node, self.programs, self.delegate, recipient, &mandate.custody, amount)?;
        let original = &node.live[&mandate.custody].0;
        change.0 = change.0.as_builder().lock(original.lock()).capacity(original.capacity()).build();
        let next = mandate.scope.state(&self.intent.metadata, mandate.nonce + 1, [0; 32]).map_err(anyhow::Error::msg)?;
        node.build_with_header_deps(
            &[
                mandate.state.clone(),
                self.vault.points[0].clone(),
                self.vault.points[1].clone(),
                mandate.custody.clone(),
                funding.clone(),
            ],
            vec![
                state,
                reserve,
                payment,
                change,
                (node.live[&mandate.state].0.clone(), next.into()),
                cell(node.owner(self.delegate), None, vec![]),
            ],
            5,
            self.programs.witness(&[(1, 1, 0), (3, 1, 0)])?,
            &[mandate.domain.genesis.pack()],
        )
    }
}

fn witness(intent: &Program, mode: u64, signature: [u8; 64]) -> Result<packed::WitnessArgs> {
    intent.witness(&[Arg::U64(mode), Arg::Bytes(signature.to_vec())])
}

fn authorize(tx: &TransactionView, intent: &Program, mode: u64, signature: [u8; 64]) -> Result<TransactionView> {
    let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
    witnesses[0] = witness(intent, mode, signature)?.as_bytes().pack();
    Ok(tx.as_advanced_builder().set_witnesses(witnesses).build())
}

fn require_matched(registered: &TransactionView, detached: &TransactionView) -> Result<()> {
    ensure!(registered.data().raw().as_slice() == detached.data().raw().as_slice(), "the two claim modes changed the raw transaction");
    ensure!(registered.witnesses().len() == detached.witnesses().len(), "the two claim modes changed witness cardinality");
    for (index, (left, right)) in registered.witnesses().into_iter().zip(detached.witnesses()).enumerate() {
        ensure!(left.raw_data().len() == right.raw_data().len(), "the two claim modes changed witness widths");
        ensure!((left == right) == (index != 0), "the two claim modes changed a non-mandate witness");
    }
    Ok(())
}

pub(crate) fn run(
    node: &mut Backend,
    programs: &Programs,
    cellc: &Path,
    verifier_path: &Path,
    elf_hashes: &mut BTreeMap<String, String>,
    native_claim: bool,
) -> Result<()> {
    let (verifier, verifier_hash) = pinned_verifier(verifier_path)?;
    let package = node.run_dir.join("packages/finance/signed-claim-intent");
    freeze_claim_deployment(
        &package,
        node.network_domain,
        node.secp_code.unpack(),
        verifier_hash,
        ckb_hash::blake2b_256(programs.claims.code()),
    )
    .map_err(anyhow::Error::msg)?;
    let (name, lock) = if native_claim { ("signed-native-claim-intent", "verify_native") } else { ("signed-claim-intent", "verify") };
    let intent =
        Program::compile_entry(&package, name, EntrySelection::Lock(lock.into()), cellc, node, &node.run_dir.join("artifacts"))?;
    let sources = [&programs.pool.asset, &programs.pool.reserve, &programs.lock, &programs.claims, &intent];
    let recipe = Domain::Claim(&programs.claims);
    let mut deployment = sources.iter().map(|program| (program.name.as_str(), program.code())).collect::<Vec<_>>();
    deployment.insert(4, (VERIFIER_NAME, &verifier));
    let [owner, delegate, recipient] = [node.key_labels[0], node.key_labels[1], node.key_labels[2]];
    let [mut holder, mut delegate_wallet] =
        protocol::deploy_code_and_fund(node, &deployment, [(owner, 24), (delegate, 12)], "deploy-claim-vault-and-pinned-bip340")?;
    let verifier_point = node.code_points[VERIFIER_NAME].clone();
    ensure!(node.deps[VERIFIER_INDEX].out_point() == verifier_point, "the pinned verifier has the wrong CellDep index");
    ensure!(ckb_hash::blake2b_256(&node.refresh(&verifier_point)?.1) == verifier_hash, "live BIP340 code differs from deployment");
    elf_hashes.extend(deployment.iter().map(|(name, code)| ((*name).to_owned(), prefixed(&ckb_hash::blake2b_256(code)))));

    if native_claim {
        return native::run(node, programs, &intent, &sources, holder, delegate_wallet, recipient);
    }
    let (asset, issued) = issue_asset(&programs.pool.asset, node, owner, owner, holder.funding()?, "claim-intent-issue-asset")?;
    let (mut vault, fund) = open(node, programs, asset, &mut holder, issued)?;
    let deposited = deposit(node, programs, &mut vault, &mut holder, fund, SUPPLY)?;
    let curve = Secp256k1::new();
    let key = Keypair::from_secret_key(&curve, &SecretKey::from_byte_array(&[owner; 32])?);
    let (mut mandate, independent_ticket) =
        Mandate::create(node, programs, &intent, &vault, &mut holder, deposited[2].clone(), [delegate, recipient], &key)?;

    let fee = delegate_wallet.funding()?;
    let redemption = Redemption { programs, intent: &intent, vault: &vault, mandate: &mandate, delegate };
    let base = redemption.candidate(node, &fee, REDEEM, recipient)?;
    let sig = curve.sign_schnorr_no_aux_rand(&mandate.digest(&intent)?, &key).to_byte_array();
    let unregistered = authorize(&base, &intent, REGISTERED, [0; 64])?;
    node.reject(
        &unregistered,
        &intent,
        "unregistered-claim-cannot-use-registered-authorization",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;
    let detached = authorize(&base, &intent, DETACHED, sig)?;
    let (detached, evidence) = recipe.prepare(node, &sources, &intent, &detached)?.observe();
    node.records.push(json!({"case":"detached-claim-without-registration","status":"node-tx-pool-accepted","candidate":bytes_record(&detached, evidence)}));

    let register = mandate.auth(node, &intent, &mut holder, REGISTER)?;
    let other = node.node.get_block_by_number(1)?;
    let other = other["header"]["hash"].as_str().context("missing canonical non-genesis header")?;
    let other = packed::Byte32::from_slice(&hex::decode(other.trim_start_matches("0x"))?)?;
    let wrong_register = register.as_advanced_builder().set_header_deps(vec![other.clone()]).build();
    node.reject(
        &wrong_register,
        &intent,
        "claim-registration-rejects-a-canonical-non-genesis-header",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;
    let (register, _) = checked_signature(node, &sources, &register)?;
    mandate.state = node.commit(&register, "register-exact-vault-claim-and-nonce")?[0].clone();

    let redemption = Redemption { programs, intent: &intent, vault: &vault, mandate: &mandate, delegate };
    let base = redemption.candidate(node, &fee, REDEEM, recipient)?;
    let mut matched = Vec::new();
    for (name, mode, proof) in [("registered", REGISTERED, [0; 64]), ("detached", DETACHED, sig)] {
        let authorized = authorize(&base, &intent, mode, proof)?;
        let wrong = authorized.as_advanced_builder().set_header_deps(vec![other.clone()]).build();
        let missing = authorized.as_advanced_builder().set_header_deps(vec![]).build();
        node.reject(
            &wrong,
            &intent,
            &format!("{name}-claim-rejects-a-canonical-non-genesis-header"),
            CellScriptRuntimeError::AssertionFailed as i64,
        )?;
        node.reject(
            &missing,
            &intent,
            &format!("{name}-claim-rejects-a-missing-header"),
            CellScriptRuntimeError::HeaderDepMissing as i64,
        )?;
        for (amount, payee, reason, error) in [
            (999, recipient, "below-signed-minimum", CellScriptRuntimeError::AssertionFailed),
            (3_001, recipient, "above-signed-maximum", CellScriptRuntimeError::AssertionFailed),
            (REDEEM, owner, "wrong-recipient", CellScriptRuntimeError::ScriptRoleMismatch),
        ] {
            let invalid = redemption.candidate(node, &fee, amount, payee)?;
            let invalid = authorize(&invalid, &intent, mode, proof)?;
            node.reject(&invalid, &intent, &format!("{name}-claim-{reason}"), error as i64)?;
        }
        matched.push(recipe.prepare(node, &sources, &intent, &authorized)?.observe());
    }
    let [(registered, registered_evidence), (detached, detached_evidence)] =
        <[_; 2]>::try_from(matched).map_err(|_| anyhow::anyhow!("expected both claim authorization routes"))?;
    require_matched(&registered, &detached)?;
    node.records.push(json!({"case":"matched-claim-authorizations","status":"both-node-tx-pool-accepted",
        "genesis":node.genesis,"verifier_cell_dep_index":VERIFIER_INDEX,"verifier_out_point":prefixed(verifier_point.as_slice()),
        "registered":bytes_record(&registered, registered_evidence),"detached":bytes_record(&detached, detached_evidence)}));

    let mut outputs = vault.release(node, programs, owner, owner, &independent_ticket, INDEPENDENT_REDEEM)?.to_vec();
    outputs.push(cell(node.owner(owner), None, vec![]));
    let competitor = node.build(
        &[vault.points[0].clone(), vault.points[1].clone(), independent_ticket, holder.funding()?],
        outputs,
        4,
        programs.witness(&[(0, 0, 0), (2, 0, 0)])?,
    )?;
    let remained = submit(node, programs, &competitor, "independent-redemption-spends-the-vault-predecessor")?;
    vault.continue_at(&remained, vault.supply - INDEPENDENT_REDEEM);
    let stale = node.submit_stale_original(&detached)?;
    node.records.push(json!({"case":"original-claim-transaction-is-stale","status":"stale-input-rejected","observation":stale}));
    let redemption = Redemption { programs, intent: &intent, vault: &vault, mandate: &mandate, delegate };
    let rebuilt = authorize(&redemption.candidate(node, &fee, REDEEM, recipient)?, &intent, DETACHED, sig)?;
    let rebuilt = recipe.prepare(node, &sources, &intent, &rebuilt)?;
    ensure!(detached.hash() != rebuilt.signed.hash(), "the replacement did not spend the live vault successor");
    ensure!(detached.witnesses().get(0) == rebuilt.signed.witnesses().get(0), "replacement changed the owner's authorization");
    ensure!(detached.witnesses().get(4) != rebuilt.signed.witnesses().get(4), "delegate did not sign the replacement");
    let outputs = rebuilt.commit(node, "commit-rebuilt-detached-redemption-with-the-original-owner-signature")?;
    mandate.settle(node, &mut vault, &outputs, REDEEM)?;

    let fee = delegate_wallet.funding()?;
    let redemption = Redemption { programs, intent: &intent, vault: &vault, mandate: &mandate, delegate };
    let replay = authorize(&redemption.candidate(node, &fee, REDEEM, recipient)?, &intent, DETACHED, sig)?;
    node.reject(
        &replay,
        &intent,
        "old-claim-nonce-rejects-with-live-vault-and-custody",
        CellScriptRuntimeError::Bip340ChildRejected as i64,
    )?;
    let register = mandate.auth(node, &intent, &mut holder, REGISTER)?;
    let (register, _) = checked_signature(node, &sources, &register)?;
    mandate.state = node.commit(&register, "owner-registers-the-next-claim-nonce")?[0].clone();
    let redemption = Redemption { programs, intent: &intent, vault: &vault, mandate: &mandate, delegate };
    let registered = authorize(&redemption.candidate(node, &fee, REDEEM, recipient)?, &intent, REGISTERED, [0; 64])?;
    let registered = recipe.prepare(node, &sources, &intent, &registered)?;
    let outputs = registered.commit(node, "commit-registered-claim-redemption")?;
    mandate.settle(node, &mut vault, &outputs, REDEEM)?;

    let amount = value(node, &mandate.custody)?;
    ensure!(amount == FUNDED - 2 * REDEEM, "custodied balance changed outside the authorized burns");
    let fee = delegate_wallet.funding()?;
    let redemption = Redemption { programs, intent: &intent, vault: &vault, mandate: &mandate, delegate };
    let revoked_sig = curve.sign_schnorr_no_aux_rand(&mandate.digest(&intent)?, &key).to_byte_array();
    let pending = authorize(&redemption.candidate(node, &fee, amount, recipient)?, &intent, DETACHED, revoked_sig)?;
    recipe.prepare(node, &sources, &intent, &pending)?;
    let revoke = mandate.auth(node, &intent, &mut holder, REVOKE)?;
    let (revoke, _) = checked_signature(node, &sources, &revoke)?;
    mandate.state = node.commit(&revoke, "owner-revokes-a-live-full-claim-redemption")?[0].clone();
    mandate.nonce += 1;
    let redemption = Redemption { programs, intent: &intent, vault: &vault, mandate: &mandate, delegate };
    let last = redemption.candidate(node, &fee, amount, recipient)?;
    let revoked = authorize(&last, &intent, DETACHED, revoked_sig)?;
    node.reject(
        &revoked,
        &intent,
        "revoked-claim-signature-rejects-with-live-inputs",
        CellScriptRuntimeError::Bip340ChildRejected as i64,
    )?;
    let new_sig = curve.sign_schnorr_no_aux_rand(&mandate.digest(&intent)?, &key).to_byte_array();
    let last = authorize(&last, &intent, DETACHED, new_sig)?;
    let last = recipe.prepare(node, &sources, &intent, &last)?;
    let rebate_capacity = node.live[&mandate.custody].0.capacity();
    let outputs = last.commit(node, "new-owner-signature-authorizes-the-full-remaining-claim")?;
    mandate.settle(node, &mut vault, &outputs, amount)?;
    let (rebate, data) = node.refresh(&mandate.custody)?;
    ensure!(
        rebate.type_().is_none() && data.is_empty() && rebate.capacity() == rebate_capacity,
        "full burn failed to preserve ticket capacity"
    );

    let wrong = mandate.refund(node, programs, &intent, delegate_wallet.funding()?, owner)?;
    node.reject(
        &wrong,
        &intent,
        "delegate-cannot-collect-the-full-burn-capacity-refund",
        CellScriptRuntimeError::ScriptRoleMismatch as i64,
    )?;
    let refund = mandate.refund(node, programs, &intent, holder.funding()?, owner)?;
    let (refund, _) = checked_signature(node, &sources, &refund)?;
    let points = node.commit(&refund, "owner-recovers-exact-original-ticket-capacity-and-closes-mandate")?;
    let (paid, data) = node.refresh(&points[0])?;
    ensure!(
        paid.lock() == node.owner(owner) && paid.type_().is_none() && data.is_empty() && paid.capacity() == rebate_capacity,
        "refund changed owner, capacity or layout"
    );
    let book = observe_vault(node, &vault)?;
    let free_claim = value(node, &remained[3])?;
    ensure!(
        free_claim == SUPPLY - FUNDED - INDEPENDENT_REDEEM
            && book.balances.assets == free_claim
            && book.balances.claim_backing == free_claim,
        "confirmed vault backing differs from the independent live claim"
    );
    node.records.push(json!({"case":"confirmed-typed-claim-backing-after-delegated-redemptions","status":"matched",
        "outstanding":free_claim.to_string(),"reserve":book.balances.assets.to_string(),"revision":vault.revision,
        "refund_capacity_shannons":u64::from(rebate_capacity)}));
    Ok(())
}
