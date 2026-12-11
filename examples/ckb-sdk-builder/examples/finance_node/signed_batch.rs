//! Two independently authorized, pool-disjoint swaps on the pinned node.

use super::super::operations;
use super::*;

const BATCH_REGISTERED: u64 = 5;
const BATCH_DETACHED: u64 = 6;
const STATE_INPUTS: [usize; 2] = [3, 8];
const INPUT_BASES: [u64; 2] = [0, 5];
const OUTPUT_BASES: [u64; 2] = [0, 6];
const AMOUNTS: [u128; 2] = [2_000, 1_800];

struct Batch<'a> {
    programs: &'a Programs,
    pools: &'a [Pool; 2],
    mandates: &'a [Mandate; 2],
    intent: &'a Program,
    keys: [u8; 2],
    delegate: u8,
}

impl Batch<'_> {
    fn candidate(
        &self,
        node: &Backend,
        funding: &packed::OutPoint,
        amounts: [u128; 2],
    ) -> Result<(TransactionView, [quote::SwapQuote; 2])> {
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        let mut witnesses = vec![packed::WitnessArgs::default(); 11];
        let [first, second] = [0, 1].map(|index| {
            let amount = amounts[index];
            let fragment =
                self.mandates[index].swap_fragment(node, self.programs, self.intent, &self.pools[index], self.keys[index], amount)?;
            inputs.extend(fragment.inputs);
            outputs.extend(fragment.outputs);
            witnesses[INPUT_BASES[index] as usize] = protocol::composed_swap_witness(
                self.programs,
                [INPUT_BASES[index], OUTPUT_BASES[index]],
                quote::Direction::AForB,
                SwapAmount::ExactInput { gross: amount, minimum_output: 1 },
            )?;
            Ok::<_, anyhow::Error>(fragment.quote)
        });
        let quotes = [first?, second?];
        inputs.push(funding.clone());
        outputs.push(cell(node.owner(self.delegate), None, vec![]));
        let transaction = node.build_with_header_deps(&inputs, outputs, 12, witnesses, &[self.mandates[0].domain.genesis.pack()])?;
        Ok((transaction, quotes))
    }
}

fn authorize_pair(
    candidate: &TransactionView,
    intent: &Program,
    modes: [u64; 2],
    signatures: [[u8; 64]; 2],
) -> Result<TransactionView> {
    let mut witnesses = candidate.witnesses().into_iter().collect::<Vec<_>>();
    for (index, (mode, signature)) in STATE_INPUTS.into_iter().zip(modes.into_iter().zip(signatures)) {
        witnesses[index] = witness(intent, mode, signature)?.as_bytes().pack();
    }
    Ok(candidate.as_advanced_builder().set_witnesses(witnesses).build())
}

fn commit_admin(
    node: &mut Backend,
    intent: &Program,
    sources: &[&Program],
    mandate: &mut Mandate,
    owner: &mut Wallet,
    mode: u64,
    label: &str,
) -> Result<()> {
    let transaction = mandate.admin_with_mode(node, intent, owner, mode)?;
    let (signed, _) = checked_signature(node, sources, &transaction)?;
    mandate.state = node.commit(&signed, label)?[0].clone();
    mandate.nonce += u64::from(mode == REVOKE);
    Ok(())
}

fn settle(
    node: &Backend,
    mandates: &mut [Mandate; 2],
    pools: &mut [Pool; 2],
    points: &[packed::OutPoint],
    quotes: [quote::SwapQuote; 2],
) -> Result<()> {
    for (index, quote) in quotes.into_iter().enumerate() {
        let base = OUTPUT_BASES[index] as usize;
        mandates[index].settle(node, &mut pools[index], &points[base..base + 6], quote)?;
        ensure!(
            node.live[&points[base + 5]].0.lock().calc_script_hash().as_slice() == mandates[index].scope.recipient,
            "batch output paid a different recipient"
        );
    }
    Ok(())
}

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    intent: &Program,
    sources: &[&Program],
    [mut first, mut second]: [Wallet; 2],
    mut delegate: Wallet,
) -> Result<()> {
    let assets = protocol::issue_assets(programs, node, &mut first, &mut second)?;
    operations::split_wallets(node, programs, &mut first, &mut second, &assets)?;
    let mut pools = [
        operations::initialise_with_reserves(node, programs, &mut first, assets.clone(), 201, [60_000, 300_000])?,
        operations::initialise_with_reserves(node, programs, &mut second, assets.clone(), 202, [70_000, 350_000])?,
    ];
    ensure!(pools[0].identity != pools[1].identity, "batch must use two pool identities");
    let keys = [first.key, second.key];
    let curve = Secp256k1::new();
    let [key_a, key_b] = keys.map(|key| SecretKey::from_byte_array(&[key; 32]));
    let owner_keys = [Keypair::from_secret_key(&curve, &key_a?), Keypair::from_secret_key(&curve, &key_b?)];
    let mut mandates = [
        Mandate::create(node, programs, intent, &pools[0], &mut first, delegate.key, &owner_keys[0])?,
        Mandate::create(node, programs, intent, &pools[1], &mut second, delegate.key, &owner_keys[1])?,
    ];
    let sign = |mandate: &Mandate, index: usize| -> Result<[u8; 64]> {
        let digest = ckb_hash::blake2b_256(mandate.message(intent, true)?);
        Ok(curve.sign_schnorr_no_aux_rand(&digest, &owner_keys[index]).to_byte_array())
    };
    let funding = delegate.funding()?;
    let delegate_key = delegate.key;
    let recipe = Domain::Batch(&programs.pool);
    let prepare = |node: &Backend, pools: &[Pool; 2], mandates: &[Mandate; 2], fee: &packed::OutPoint, amounts| {
        Batch { programs, pools, mandates, intent, keys, delegate: delegate_key }.candidate(node, fee, amounts)
    };

    commit_admin(node, intent, sources, &mut mandates[0], &mut first, REGISTER, "register-single-swap-permit-in-first-batch-mandate")?;
    let (candidate, _) = prepare(node, &pools, &mandates, &funding, AMOUNTS)?;
    let wrong = authorize_pair(&candidate, intent, [BATCH_REGISTERED, BATCH_DETACHED], [[0; 64], sign(&mandates[1], 1)?])?;
    node.reject(&wrong, intent, "single-registration-does-not-authorize-a-batch", CellScriptRuntimeError::AssertionFailed as i64)?;
    let wrong = curve.sign_schnorr_no_aux_rand(&mandates[0].digest(intent)?, &owner_keys[0]).to_byte_array();
    let wrong = authorize_pair(&candidate, intent, [BATCH_DETACHED; 2], [wrong, sign(&mandates[1], 1)?])?;
    node.reject(
        &wrong,
        intent,
        "single-detached-proof-does-not-authorize-a-batch",
        CellScriptRuntimeError::Bip340ChildRejected as i64,
    )?;
    commit_admin(node, intent, sources, &mut mandates[0], &mut first, REVOKE, "clear-first-mandate-single-swap-permit")?;
    commit_admin(node, intent, sources, &mut mandates[0], &mut first, REGISTER_BATCH, "first-holder-registers-batch-permit")?;
    commit_admin(node, intent, sources, &mut mandates[1], &mut second, REGISTER_BATCH, "second-holder-registers-batch-permit")?;
    let starting_nonces = [mandates[0].nonce, mandates[1].nonce];
    let messages = [mandates[0].message(intent, true)?, mandates[1].message(intent, true)?];
    let signatures = [sign(&mandates[0], 0)?, sign(&mandates[1], 1)?];
    let (candidate, quotes) = prepare(node, &pools, &mandates, &funding, AMOUNTS)?;
    let both_registered = authorize_pair(&candidate, intent, [BATCH_REGISTERED; 2], [[0; 64]; 2])?;
    let both_detached = authorize_pair(&candidate, intent, [BATCH_DETACHED; 2], signatures)?;
    let mixed = authorize_pair(&candidate, intent, [BATCH_REGISTERED, BATCH_DETACHED], [[0; 64], signatures[1]])?;
    let missing = mixed.as_advanced_builder().set_header_deps(vec![]).build();
    node.reject(&missing, intent, "batch-requires-genesis-header", CellScriptRuntimeError::HeaderDepMissing as i64)?;
    let swapped = authorize_pair(&candidate, intent, [BATCH_DETACHED; 2], [signatures[1], signatures[0]])?;
    node.reject(&swapped, intent, "batch-proofs-belong-to-their-own-mandates", CellScriptRuntimeError::Bip340ChildRejected as i64)?;
    let mut outputs = both_registered.outputs().into_iter().collect::<Vec<_>>();
    outputs[11] = outputs[11].clone().as_builder().lock(node.owner(first.key)).build();
    let redirected = both_registered.as_advanced_builder().set_outputs(outputs).build();
    node.reject(&redirected, intent, "batch-rejects-a-redirected-second-payment", CellScriptRuntimeError::ScriptRoleMismatch as i64)?;
    let mut outputs = both_registered.outputs().into_iter().collect::<Vec<_>>();
    let change = u64::from(outputs[12].capacity());
    outputs[12] = outputs[12].clone().as_builder().capacity(change - 1).build();
    let excessive = both_registered.as_advanced_builder().set_outputs(outputs).build();
    node.reject(&excessive, intent, "batch-cannot-exceed-either-signed-fee-cap", CellScriptRuntimeError::AssertionFailed as i64)?;
    for (amounts, label) in
        [([2_201, AMOUNTS[1]], "batch-first-leg-exceeds-signed-debit"), ([AMOUNTS[0], 1_000], "batch-second-leg-misses-signed-credit")]
    {
        let (outside, _) = prepare(node, &pools, &mandates, &funding, amounts)?;
        let outside = authorize_pair(&outside, intent, [BATCH_REGISTERED, BATCH_DETACHED], [[0; 64], signatures[1]])?;
        node.reject(&outside, intent, label, CellScriptRuntimeError::AssertionFailed as i64)?;
    }

    let (registered, registered_report) = recipe.prepare(node, sources, intent, &both_registered)?.observe();
    let (detached, detached_report) = recipe.prepare(node, sources, intent, &both_detached)?.observe();
    let (mixed, mixed_report) = recipe.prepare(node, sources, intent, &mixed)?.observe();
    for (signed, changed) in [(&detached, &[3, 8][..]), (&mixed, &[8][..])] {
        ensure!(
            registered.data().raw().as_slice() == signed.data().raw().as_slice(),
            "the authorization variant changed the raw batch"
        );
        ensure!(registered.witnesses().len() == signed.witnesses().len(), "the authorization variant changed witness cardinality");
        for (index, (left, right)) in registered.witnesses().into_iter().zip(signed.witnesses()).enumerate() {
            ensure!(
                (left == right) != changed.contains(&index) && left.raw_data().len() == right.raw_data().len(),
                "the authorization variant changed a wallet witness or witness width"
            );
        }
    }
    node.records.push(json!({"case":"matched-two-mandate-authorizations","status":"all-node-tx-pool-accepted",
        "nonces":starting_nonces,"messages":messages.map(|bytes| prefixed(&bytes)),
        "digests":messages.map(|bytes| prefixed(&ckb_hash::blake2b_256(bytes))),
        "sold":AMOUNTS,"received":quotes.map(|quote| quote.amount_out),
        "registered":bytes_record(&registered, registered_report),"detached":bytes_record(&detached, detached_report),
        "mixed":bytes_record(&mixed, mixed_report)}));

    let wallet_funding = second.funding()?;
    let (competing, next, _) = protocol::swap(programs, node, &pools[1], &second, wallet_funding, 500, quote::Direction::AForB)?;
    let (competing, _) = checked_signature(node, sources, &competing)?;
    let points = node.commit(&competing, "ordinary-swap-advances-only-the-second-batch-pool")?;
    second.a = points[3].clone();
    second.b = points[4].clone();
    update_pool(&mut pools[1], &points, next);
    let stale = node.submit_stale_original(&mixed)?;
    node.records.push(json!({"case":"original-two-mandate-batch-is-stale","status":"stale-input-rejected","observation":stale}));
    let (rebuilt, quotes) = prepare(node, &pools, &mandates, &funding, AMOUNTS)?;
    let rebuilt = authorize_pair(&rebuilt, intent, [BATCH_REGISTERED, BATCH_DETACHED], [[0; 64], signatures[1]])?;
    let rebuilt = recipe.prepare(node, sources, intent, &rebuilt)?;
    ensure!(mixed.hash() != rebuilt.signed.hash(), "the rebuilt batch must spend the current pool successor");
    for index in STATE_INPUTS {
        ensure!(rebuilt.signed.witnesses().get(index) == mixed.witnesses().get(index), "the rebuild changed a mandate authorization");
    }
    ensure!(rebuilt.signed.witnesses().get(10) != mixed.witnesses().get(10), "the delegate must re-sign the rebuilt batch");
    let points = rebuilt.commit(node, "commit-rebuilt-mixed-batch-with-original-mandates")?;
    settle(node, &mut mandates, &mut pools, &points, quotes)?;
    let first_received = quotes.map(|quote| quote.amount_out);
    let consumed_nonces = [mandates[0].nonce, mandates[1].nonce];

    let funding = delegate.funding()?;
    let (candidate, _) = prepare(node, &pools, &mandates, &funding, AMOUNTS)?;
    let replay = authorize_pair(&candidate, intent, [BATCH_DETACHED; 2], signatures)?;
    node.reject(
        &replay,
        intent,
        "batch-rejects-a-consumed-nonce-with-live-inputs",
        CellScriptRuntimeError::Bip340ChildRejected as i64,
    )?;
    let permitted = [sign(&mandates[0], 0)?, sign(&mandates[1], 1)?];
    let pending = authorize_pair(&candidate, intent, [BATCH_DETACHED; 2], permitted)?;
    recipe.prepare(node, sources, intent, &pending)?;
    let unaffected = mandates[0].state.clone();
    let unchanged = node.refresh(&unaffected)?;
    commit_admin(node, intent, sources, &mut mandates[1], &mut second, REVOKE, "second-holder-revokes-one-live-batch-permit")?;
    ensure!(node.refresh(&unaffected)? == unchanged, "revocation altered the other mandate");
    let (candidate, quotes) = prepare(node, &pools, &mandates, &funding, AMOUNTS)?;
    let revoked = authorize_pair(&candidate, intent, [BATCH_DETACHED; 2], permitted)?;
    node.reject(
        &revoked,
        intent,
        "one-live-mandate-revocation-rejects-the-entire-batch",
        CellScriptRuntimeError::Bip340ChildRejected as i64,
    )?;
    let fresh = authorize_pair(&candidate, intent, [BATCH_DETACHED; 2], [permitted[0], sign(&mandates[1], 1)?])?;
    let points = recipe.prepare(node, sources, intent, &fresh)?.commit(node, "commit-batch-with-only-the-revoked-permit-replaced")?;
    settle(node, &mut mandates, &mut pools, &points, quotes)?;
    let second_received = quotes.map(|quote| quote.amount_out);
    let last_nonces = [mandates[0].nonce, mandates[1].nonce];

    let mut residuals = [0; 2];
    for (index, wallet) in [&mut first, &mut second].into_iter().enumerate() {
        let mandate = &mandates[index];
        let owner = node.owner(wallet.key);
        let remaining = protocol::value(node, &mandate.custody)?;
        ensure!(remaining == FUNDED - 2 * AMOUNTS[index], "batch custody did not preserve the exact funded residual");
        let refund = node.build(
            &[mandate.state.clone(), mandate.custody.clone(), wallet.funding()?],
            vec![protocol::token(programs, node, &assets[0], wallet.key, remaining)?, cell(owner, None, vec![])],
            1,
            vec![witness(intent, REFUND, [0; 64])?],
        )?;
        let (refund, _) = checked_signature(node, sources, &refund)?;
        let points = node.commit(&refund, "holder-recovers-exact-residual-from-batch-mandate")?;
        residuals[index] = protocol::value(node, &points[0])?;
        ensure!(residuals[index] == remaining, "owner received an incorrect refund");
    }
    for asset in &assets {
        let supply = protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(asset)))?;
        ensure!(supply == 1_000_000, "batch changed an underlying asset's live supply");
    }
    node.records.push(json!({"case":"batch-intent-live-accounting","status":"confirmed","starting_nonces":starting_nonces,
        "nonces_after_mixed":consumed_nonces,"nonces_after_replacement":last_nonces,
        "mixed_payments":first_received,"replacement_payments":second_received,
        "owner_custody_refunds":residuals,"total_supply":[1_000_000,1_000_000]}));
    Ok(())
}
