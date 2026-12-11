//! Registered and detached authorization for the same native CKB settlement.

use super::super::native_claims::{fund_payment_storage, issue, measured, redeem, set_capacity, NativeVault};
use super::*;

const CKB: u64 = 100_000_000;
const INITIAL: u64 = 120 * CKB;
const CUSTODY: u64 = 80 * CKB;
const PARTIAL: u64 = 25 * CKB;
const COMPETING: u64 = 5 * CKB;
const MINIMUM: u64 = 10 * CKB;
const MAXIMUM: u64 = 30 * CKB;

struct Settlement<'a> {
    programs: &'a Programs,
    intent: &'a Program,
    vault: &'a NativeVault,
    mandate: &'a Mandate,
    delegate: u8,
}

impl Settlement<'_> {
    fn candidate(
        &self,
        node: &Backend,
        storage: &packed::OutPoint,
        fee: &packed::OutPoint,
        amount: u64,
        recipient: u8,
    ) -> Result<TransactionView> {
        let mandate = self.mandate;
        let mut payment = cell(node.owner(recipient), None, vec![]);
        let occupied = measured(&payment)?.occupied;
        set_capacity(&mut payment, occupied.checked_add(amount).context("payout capacity overflow")?);
        let remaining = value(node, &mandate.custody)?.checked_sub(u128::from(amount)).context("amount exceeds custody")?;
        let original = &node.live[&mandate.custody].0;
        let mut change = if remaining == 0 {
            cell(original.lock(), None, vec![])
        } else {
            self.vault.ticket(node, self.programs, self.delegate, remaining)?
        };
        change.0 = change.0.as_builder().lock(original.lock()).capacity(original.capacity()).build();
        let next = mandate.scope.state(&self.intent.metadata, mandate.nonce + 1, [0; 32]).map_err(anyhow::Error::msg)?;
        let state = self.vault.state(
            self.programs,
            self.vault.supply.checked_sub(amount).context("amount exceeds vault supply")?,
            self.vault.revision + 1,
        )?;
        node.build_with_header_deps(
            &[mandate.state.clone(), self.vault.point.clone(), mandate.custody.clone(), storage.clone(), fee.clone()],
            vec![
                state,
                payment,
                change,
                (node.live[&mandate.state].0.clone(), next.into()),
                cell(node.owner(self.delegate), None, vec![]),
            ],
            4,
            self.programs.witness(&[(1, 1, 0), (2, 1, 0)])?,
            &[mandate.domain.genesis.pack()],
        )
    }
}

fn settle(node: &mut Backend, mandate: &mut Mandate, vault: &mut NativeVault, points: &[packed::OutPoint], amount: u64) -> Result<()> {
    mandate.nonce += 1;
    mandate.state = points[3].clone();
    mandate.custody = points[2].clone();
    vault.continue_at(node, &points[0], vault.supply - amount)?;
    let payment = node.refresh(&points[1])?;
    ensure!(payment.0.lock().calc_script_hash().as_slice() == mandate.scope.recipient, "native payout changed recipient");
    ensure!(payment.0.type_().is_none() && payment.1.is_empty(), "native payout changed layout");
    ensure!(measured(&payment)?.available == amount, "native payout differs from the claim burn");
    Ok(())
}

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    intent: &Program,
    sources: &[&Program],
    mut holder: Wallet,
    mut delegate_wallet: Wallet,
    recipient: u8,
) -> Result<()> {
    let (owner, delegate) = (holder.key, delegate_wallet.key);
    let recipe = Domain::NativeClaim(&programs.claims);
    let origin = holder.funding()?;
    let (mut vault, ticket) = issue(node, programs, &mut holder, origin, INITIAL)?;
    let curve = Secp256k1::new();
    let key = Keypair::from_secret_key(&curve, &SecretKey::from_byte_array(&[owner; 32])?);
    let vault_cell = &node.live[&vault.point].0;
    let claim_cell = &node.live[&ticket].0;
    let occupied = measured(&cell(node.owner(recipient), None, vec![]))?.occupied;
    let scope = ClaimScope {
        owner: node.owner(owner).calc_script_hash().unpack(),
        owner_key: key.x_only_public_key().0.serialize(),
        delegate: node.owner(delegate).calc_script_hash().unpack(),
        recipient: node.owner(recipient).calc_script_hash().unpack(),
        vault: vault_cell.type_().to_opt().context("missing native vault Type")?.calc_script_hash().unpack(),
        controller: vault_cell.lock().calc_script_hash().unpack(),
        asset: [0; 32],
        claim: claim_cell.type_().to_opt().context("missing native Claim Type")?.calc_script_hash().unpack(),
        maximum_burn: MAXIMUM.into(),
        minimum_payment: MINIMUM.into(),
        maximum_fee: FEE,
        maximum_payment_capacity: occupied + MAXIMUM,
    };
    let claims =
        [vault.ticket(node, programs, owner, CUSTODY.into())?, vault.ticket(node, programs, owner, (INITIAL - CUSTODY).into())?];
    let (mut mandate, independent) = Mandate::grant(node, programs, intent, &mut holder, ticket, scope, claims)?;

    let wrong_sponsor = fund_payment_storage(node, &mut holder, occupied)?;
    let storage = fund_payment_storage(node, &mut delegate_wallet, occupied)?;
    let fee = delegate_wallet.funding()?;
    let settlement = Settlement { programs, intent, vault: &vault, mandate: &mandate, delegate };
    let base = settlement.candidate(node, &storage, &fee, PARTIAL, recipient)?;
    let sig = curve.sign_schnorr_no_aux_rand(&mandate.digest(intent)?, &key).to_byte_array();
    let unregistered = authorize(&base, intent, REGISTERED, [0; 64])?;
    node.reject(
        &unregistered,
        intent,
        "unregistered-native-claim-rejects-registered-mode",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;
    let (_, detached_evidence) = recipe.prepare(node, sources, intent, &authorize(&base, intent, DETACHED, sig)?)?.observe();
    node.records.push(json!({"case":"detached-native-claim-without-registration","status":"node-tx-pool-accepted",
        "candidate":detached_evidence}));

    let register = mandate.auth(node, intent, &mut holder, REGISTER)?;
    let (register, _) = checked_signature(node, sources, &register)?;
    mandate.state = node.commit(&register, "register-exact-native-vault-claim-and-nonce")?[0].clone();
    let settlement = Settlement { programs, intent, vault: &vault, mandate: &mandate, delegate };
    let base = settlement.candidate(node, &storage, &fee, PARTIAL, recipient)?;
    let other = node.node.get_block_by_number(1)?;
    let other = other["header"]["hash"].as_str().context("missing canonical non-genesis header")?;
    let other = packed::Byte32::from_slice(&hex::decode(other.trim_start_matches("0x"))?)?;
    let wrong_domain = mandate.scope.state(&intent.metadata, mandate.nonce, [0; 32]).map_err(anyhow::Error::msg)?;
    let typed = mandate.domain.message_for(b"CSFIN-CLAIM-V1!!", &wrong_domain, mandate.nonce).context("claim scope layout changed")?;
    let wrong_sig = curve.sign_schnorr_no_aux_rand(&ckb_hash::blake2b_256(typed), &key).to_byte_array();
    node.reject(
        &authorize(&base, intent, DETACHED, wrong_sig)?,
        intent,
        "typed-claim-domain-does-not-authorize-native-claim",
        CellScriptRuntimeError::Bip340ChildRejected as i64,
    )?;
    let mut accepted = Vec::new();
    for (name, mode, proof) in [("registered", REGISTERED, [0; 64]), ("detached", DETACHED, sig)] {
        let candidate = authorize(&base, intent, mode, proof)?;
        let wrong = candidate.as_advanced_builder().set_header_deps(vec![other.clone()]).build();
        node.reject(
            &wrong,
            intent,
            &format!("{name}-native-claim-rejects-non-genesis"),
            CellScriptRuntimeError::AssertionFailed as i64,
        )?;
        for (sponsor, amount, payee, reason, error) in [
            (&storage, MINIMUM - 1, recipient, "below-minimum", CellScriptRuntimeError::AssertionFailed),
            (&storage, MAXIMUM + 1, recipient, "above-maximum", CellScriptRuntimeError::AssertionFailed),
            (&storage, PARTIAL, owner, "different-recipient", CellScriptRuntimeError::ScriptRoleMismatch),
            (&wrong_sponsor, PARTIAL, recipient, "different-storage-signer", CellScriptRuntimeError::ScriptRoleMismatch),
        ] {
            let invalid = authorize(&settlement.candidate(node, sponsor, &fee, amount, payee)?, intent, mode, proof)?;
            node.reject(&invalid, intent, &format!("{name}-native-claim-rejects-{reason}"), error as i64)?;
        }
        accepted.push(recipe.prepare(node, sources, intent, &candidate)?.observe());
    }
    let [(registered, registered_evidence), (detached, detached_evidence)] =
        <[_; 2]>::try_from(accepted).map_err(|_| anyhow::anyhow!("expected two native authorization results"))?;
    super::require_matched(&registered, &detached)?;
    node.records.push(json!({"case":"matched-native-claim-authorizations","status":"both-node-tx-pool-accepted",
        "registered":bytes_record(&registered, registered_evidence),"detached":bytes_record(&detached, detached_evidence)}));

    let (points, _) = redeem(node, programs, &mut vault, &mut holder, owner, &independent, COMPETING)?;
    let independent = points[2].clone();
    let stale = node.submit_stale_original(&detached)?;
    node.records.push(json!({"case":"original-native-claim-is-stale","status":"stale-input-rejected","observation":stale}));
    let settlement = Settlement { programs, intent, vault: &vault, mandate: &mandate, delegate };
    let rebuilt = authorize(&settlement.candidate(node, &storage, &fee, PARTIAL, recipient)?, intent, DETACHED, sig)?;
    let rebuilt = recipe.prepare(node, sources, intent, &rebuilt)?;
    ensure!(detached.hash() != rebuilt.signed.hash(), "replacement did not spend the live native vault");
    ensure!(detached.witnesses().get(0) == rebuilt.signed.witnesses().get(0), "replacement changed the owner authorization");
    ensure!(detached.witnesses().get(3) != rebuilt.signed.witnesses().get(3), "delegate did not sign the rebuilt native transaction");
    let points = rebuilt.commit(node, "commit-rebuilt-detached-native-redemption")?;
    settle(node, &mut mandate, &mut vault, &points, PARTIAL)?;

    let storage = fund_payment_storage(node, &mut delegate_wallet, occupied)?;
    let fee = delegate_wallet.funding()?;
    let settlement = Settlement { programs, intent, vault: &vault, mandate: &mandate, delegate };
    let base = settlement.candidate(node, &storage, &fee, PARTIAL, recipient)?;
    node.reject(
        &authorize(&base, intent, DETACHED, sig)?,
        intent,
        "old-native-claim-nonce-rejects-with-live-inputs",
        CellScriptRuntimeError::Bip340ChildRejected as i64,
    )?;
    let register = mandate.auth(node, intent, &mut holder, REGISTER)?;
    let (register, _) = checked_signature(node, sources, &register)?;
    mandate.state = node.commit(&register, "owner-registers-next-native-claim-nonce")?[0].clone();
    let settlement = Settlement { programs, intent, vault: &vault, mandate: &mandate, delegate };
    let registered = authorize(&settlement.candidate(node, &storage, &fee, PARTIAL, recipient)?, intent, REGISTERED, [0; 64])?;
    let points = recipe.prepare(node, sources, intent, &registered)?.commit(node, "commit-registered-native-redemption")?;
    settle(node, &mut mandate, &mut vault, &points, PARTIAL)?;

    let final_amount = CUSTODY - 2 * PARTIAL;
    ensure!(value(node, &mandate.custody)? == u128::from(final_amount), "remaining delegated Claim does not match approved burns");
    let storage = fund_payment_storage(node, &mut delegate_wallet, occupied)?;
    let fee = delegate_wallet.funding()?;
    let revoked = curve.sign_schnorr_no_aux_rand(&mandate.digest(intent)?, &key).to_byte_array();
    let settlement = Settlement { programs, intent, vault: &vault, mandate: &mandate, delegate };
    let pending = authorize(&settlement.candidate(node, &storage, &fee, final_amount, recipient)?, intent, DETACHED, revoked)?;
    recipe.prepare(node, sources, intent, &pending)?;
    let revoke = mandate.auth(node, intent, &mut holder, REVOKE)?;
    let (revoke, _) = checked_signature(node, sources, &revoke)?;
    mandate.state = node.commit(&revoke, "holder-revokes-live-native-redemption")?[0].clone();
    mandate.nonce += 1;
    let settlement = Settlement { programs, intent, vault: &vault, mandate: &mandate, delegate };
    let final_tx = settlement.candidate(node, &storage, &fee, final_amount, recipient)?;
    node.reject(
        &authorize(&final_tx, intent, DETACHED, revoked)?,
        intent,
        "revoked-native-claim-signature-rejects-with-live-inputs",
        CellScriptRuntimeError::Bip340ChildRejected as i64,
    )?;
    let sig = curve.sign_schnorr_no_aux_rand(&mandate.digest(intent)?, &key).to_byte_array();
    let final_redemption = recipe.prepare(node, sources, intent, &authorize(&final_tx, intent, DETACHED, sig)?)?;
    let rebate_capacity = node.live[&mandate.custody].0.capacity();
    let points = final_redemption.commit(node, "new-owner-signature-redeems-final-native-claim")?;
    settle(node, &mut mandate, &mut vault, &points, final_amount)?;
    let rebate = node.refresh(&mandate.custody)?;
    ensure!(
        rebate.0.type_().is_none() && rebate.1.is_empty() && rebate.0.capacity() == rebate_capacity,
        "native custody lost capacity"
    );

    let wrong = mandate.refund(node, programs, intent, delegate_wallet.funding()?, owner)?;
    node.reject(&wrong, intent, "delegate-cannot-recover-native-claim-storage", CellScriptRuntimeError::ScriptRoleMismatch as i64)?;
    let refund = mandate.refund(node, programs, intent, holder.funding()?, owner)?;
    let (refund, _) = checked_signature(node, sources, &refund)?;
    let points = node.commit(&refund, "owner-recovers-exact-native-claim-storage-and-closes-mandate")?;
    let refund = node.refresh(&points[0])?;
    ensure!(
        refund.0.lock() == node.owner(owner)
            && refund.0.type_().is_none()
            && refund.1.is_empty()
            && refund.0.capacity() == rebate_capacity,
        "owner's native refund changed capacity or layout"
    );
    redeem(node, programs, &mut vault, &mut holder, owner, &independent, INITIAL - CUSTODY - COMPETING)?;
    ensure!(vault.supply == 0, "independent and delegated redemptions did not exhaust the initial backing");
    node.records.push(json!({"case":"native-claim-settlement-balances","status":"confirmed",
        "issued_shannon":INITIAL,"recipient_shannon":CUSTODY,"holder_shannon":INITIAL-CUSTODY,
        "recipient_occupied_capacity":occupied,"owner_rebate_capacity":u64::from(rebate_capacity),"final_vault_available":vault.supply}));
    Ok(())
}
