//! Signed Position fee collection with exact custody and release.

#[path = "../../../finance_client/signed_position_intent.rs"]
mod client;

use super::super::{
    backend::{CELL_CAPACITY, FEE},
    protocol::deploy_code_and_fund,
    signed_intent::{bytes_record, checked_signature, pinned_verifier, VERIFIER_NAME},
};
use super::*;
use cellscript::runtime_errors::CellScriptRuntimeError;
use client::{freeze_position_deployment, position_digest, AuthorizationDomain, PositionScope};
use secp256k1::{Keypair, Secp256k1, SecretKey};
use std::collections::BTreeMap;

const REGISTERED: u64 = 0;
const DETACHED: u64 = 1;
const REGISTER: u64 = 2;
const REVOKE: u64 = 3;
const RELEASE: u64 = 4;
const EXIT: u64 = 5;
const VERIFIER_DEP: usize = 8;

struct Mandate {
    scope: PositionScope,
    domain: AuthorizationDomain,
    state: packed::OutPoint,
    nonce: u64,
}

impl Mandate {
    fn data(&self, intent: &Program, nonce: u64, registered: [u8; 32], pending: bool) -> Result<Vec<u8>> {
        self.scope.state(&intent.metadata, nonce, registered, pending).map_err(anyhow::Error::msg)
    }

    fn digest(&self, intent: &Program) -> Result<[u8; 32]> {
        position_digest(self.domain, &self.data(intent, self.nonce, [0; 32], false)?, self.nonce)
            .context("Position scope layout changed")
    }

    fn authorization(&self, node: &Backend, intent: &Program, holder: &mut Wallet, mode: u64) -> Result<TransactionView> {
        let (nonce, registered, headers) = if mode == REGISTER {
            (self.nonce, self.digest(intent)?, vec![self.domain.genesis.pack()])
        } else {
            (self.nonce + 1, [0; 32], Vec::new())
        };
        let data = self.data(intent, nonce, registered, false)?;
        let state = node.live[&self.state].0.clone();
        let change = cell(node.owner(holder.key), None, vec![]);
        node.build_with_header_deps(
            &[self.state.clone(), holder.funding()?],
            vec![(state, data.into()), change],
            1,
            vec![witness(intent, mode, [0; 64])?],
            &headers,
        )
    }

    fn release(
        &self,
        node: &Backend,
        intent: &Program,
        paid: &[packed::OutPoint],
        funding: &packed::OutPoint,
        owner: u8,
        beneficiary: u8,
    ) -> Result<TransactionView> {
        let data = self.data(intent, self.nonce, [0; 32], false)?;
        let mut outputs = vec![(node.live[&self.state].0.clone(), data.into())];
        for point in paid {
            let (output, data) = &node.live[point];
            outputs.push((output.clone().as_builder().lock(node.owner(beneficiary)).build(), data.clone()));
        }
        outputs.push(cell(node.owner(owner), None, vec![]));
        node.build(
            &[self.state.clone(), paid[0].clone(), paid[1].clone(), funding.clone()],
            outputs,
            3,
            vec![witness(intent, RELEASE, [0; 64])?],
        )
    }

    fn exit(
        &self,
        node: &Backend,
        programs: &Programs,
        intent: &Program,
        position: &LivePosition,
        owner: u8,
        fee: packed::OutPoint,
    ) -> Result<TransactionView> {
        let lock = node.owner(owner);
        let (output, data) = &node.live[&position.cells[3]];
        let mut position_data = data.to_vec();
        position_data[32..64].copy_from_slice(&script_hash(&lock));
        let refund = cell(lock.clone(), None, vec![]).0.as_builder().capacity(node.live[&self.state].0.capacity()).build();
        node.build(
            &[self.state.clone(), position.cells[3].clone(), fee],
            vec![
                (refund, Bytes::new()),
                (output.clone().as_builder().lock(lock.clone()).build(), position_data.into()),
                cell(lock, None, vec![]),
            ],
            2,
            vec![witness(intent, EXIT, [0; 64])?, programs.position.witness(&[Arg::U64(1), Arg::U64(1)])?],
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

fn donate(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    owner: &mut Wallet,
    position: &mut LivePosition,
    amounts: [u64; 2],
) -> Result<()> {
    let prior = position.balances;
    let quote = quote_donation(prior.growth, prior.liquidity, amounts).context("invalid donation quote")?;
    let balances = PoolBalances {
        growth: quote.growth,
        position_fees: std::array::from_fn(|i| prior.position_fees[i] + u128::from(quote.position_inventory[i])),
        revision: prior.revision + 1,
        ..prior
    };
    let mut outputs = pool_cells(programs, pool, balances)?;
    for (index, donation) in amounts.into_iter().enumerate() {
        let amount =
            value(node, &position.funding_cells[index])?.checked_sub(donation.into()).context("insufficient donation assets")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[index], owner.key, amount)?);
    }
    outputs.push(cell(node.owner(owner.key), None, vec![]));
    let mut inputs = position.cells[..3].to_vec();
    inputs.extend_from_slice(&position.funding_cells);
    inputs.push(owner.funding()?);
    let donation = node.build(&inputs, outputs, 5, vec![programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])?])?;
    let (donation, admission) = submit(node, programs, &donation)?;
    let points = node.complete_submitted(&donation, "position-intent-independent-pool-donation", admission)?;
    position.cells[..3].clone_from_slice(&points[..3]);
    position.funding_cells = [points[3].clone(), points[4].clone()];
    position.balances = balances;
    Ok(())
}

struct Collection {
    tx: TransactionView,
    payout: [u128; 2],
    account: FeeAccount,
    balances: PoolBalances,
}

impl Collection {
    fn build(
        node: &Backend,
        programs: &Programs,
        pool: &Pool,
        position: &LivePosition,
        mandate: &Mandate,
        intent: &Program,
        funding: &packed::OutPoint,
        delegate: u8,
    ) -> Result<Self> {
        let current = position.balances;
        let boundaries = position.position.boundaries;
        let range = TickRange::new(boundaries[0], boundaries[1], pool.key.spacing).context("invalid delegated range")?;
        let index = TickIndex::reconstruct(position.position.pool, current.root, boundaries.into_iter().zip(position.ticks))
            .map_err(|error| anyhow::anyhow!("delegated position tick root: {error:?}"))?;
        let inside = range
            .inside_growth(current.tick, current.growth, position.ticks[0].growth_outside, position.ticks[1].growth_outside)
            .context("invalid delegated inside-growth quote")?;
        let (payout, account) = position
            .account
            .accrue(position.position.liquidity, inside, current.growth)
            .context("invalid delegated position fee quote")?
            .quote_collection();
        let balances = PoolBalances {
            position_fees: [current.position_fees[0] - payout[0], current.position_fees[1] - payout[1]],
            revision: current.revision + 1,
            ..current
        };
        let mut outputs = pool_cells(programs, pool, balances)?;
        let position_output = node.live[&position.cells[3]].0.clone();
        let lock = position_output.lock();
        outputs.push((position_output, programs.position.data("PositionState", &position.position.fields_with_fees(account))?.into()));
        for (index, amount) in payout.into_iter().enumerate() {
            let (output, data) = if amount == 0 {
                cell(lock.clone(), None, vec![])
            } else {
                token_cell(&programs.asset, node, &pool.key.assets[index], delegate, amount)?
            };
            outputs.push((output.as_builder().lock(lock.clone()).build(), data));
        }
        let next = mandate.data(intent, mandate.nonce + 1, [0; 32], true)?;
        outputs.push((node.live[&mandate.state].0.clone(), next.into()));
        outputs.push(cell(node.owner(delegate), None, vec![]));
        let inputs = [vec![mandate.state.clone()], position.cells.clone(), vec![funding.clone()]].concat();
        let coordinates = [Arg::U64(1), Arg::U64(0)];
        let proof = index.position_fee_proof(range);
        let pool_witness =
            programs.pool.witness(&coordinates)?.as_builder().output_type(Some(Bytes::copy_from_slice(&proof)).pack()).build();
        let tx = node.build_with_header_deps(
            &inputs,
            outputs,
            7,
            vec![
                packed::WitnessArgs::default(),
                pool_witness,
                packed::WitnessArgs::default(),
                packed::WitnessArgs::default(),
                programs.position.witness(&coordinates)?,
            ],
            &[mandate.domain.genesis.pack()],
        )?;
        Ok(Self { tx, payout, account, balances })
    }

    fn confirm(
        &self,
        node: &mut Backend,
        position: &mut LivePosition,
        mandate: &mut Mandate,
        points: &[packed::OutPoint],
    ) -> Result<()> {
        let custody = node.refresh(&points[6])?.0.lock();
        for (index, amount) in self.payout.into_iter().enumerate() {
            let paid = node.refresh(&points[4 + index])?;
            ensure!(paid.0.lock() == custody, "confirmed fee payment changed custody");
            if amount == 0 {
                ensure!(paid.0.type_().is_none() && paid.1.is_empty(), "zero payment did not use a plain Cell");
            } else {
                ensure!(value(node, &points[4 + index])? == amount, "confirmed fee amount differs from the live quote");
            }
        }
        position.cells = points[..4].to_vec();
        position.account = self.account;
        position.balances = self.balances;
        mandate.state = points[6].clone();
        mandate.nonce += 1;
        Ok(())
    }
}

fn confirm_release(
    node: &mut Backend,
    sources: &[&Program],
    mandate: &mut Mandate,
    paid: &[packed::OutPoint],
    tx: &TransactionView,
    beneficiary: u8,
) -> Result<()> {
    let before = [node.refresh(&paid[0])?, node.refresh(&paid[1])?];
    let (signed, _) = checked_signature(node, sources, tx)?;
    let points = node.commit(&signed, "owner-releases-exact-position-fees-to-beneficiary")?;
    for (point, (output, data)) in points[1..3].iter().zip(before) {
        ensure!(
            node.refresh(point)? == (output.as_builder().lock(node.owner(beneficiary)).build(), data),
            "release changed asset bytes or capacity"
        );
    }
    mandate.state = points[0].clone();
    Ok(())
}

pub(crate) fn run(
    node: &mut Backend,
    programs: &Programs,
    cellc: &Path,
    verifier_path: &Path,
    elf_hashes: &mut BTreeMap<String, String>,
) -> Result<()> {
    let (verifier, verifier_hash) = pinned_verifier(verifier_path)?;
    let package = node.run_dir.join("packages/finance/signed-position-intent");
    freeze_position_deployment(
        &package,
        node.network_domain,
        node.secp_code.unpack(),
        verifier_hash,
        ckb_hash::blake2b_256(programs.pool.code()),
    )
    .map_err(anyhow::Error::msg)?;
    let intent = Program::compile(&package, "signed-position-intent", false, cellc, node, &node.run_dir.join("artifacts"))?;
    let sources = [
        programs.asset.as_ref(),
        programs.reserve.as_ref(),
        programs.state_lock.as_ref(),
        &programs.pool,
        &programs.position,
        &intent,
    ];
    let mut deployment = sources.iter().map(|p| (p.name.as_str(), p.code())).collect::<Vec<_>>();
    deployment.insert(5, (VERIFIER_NAME, &verifier));
    let [owner, delegate, recipient, issuer] = node.key_labels.as_slice().try_into().context("expected four Position fixture keys")?;
    let [mut holder, mut delegate_wallet, mut issuer_wallet] = deploy_code_and_fund(
        node,
        &deployment,
        [(owner, 24), (delegate, 8), (issuer, 2)],
        "deploy-position-mandate-and-pinned-verifier",
    )?;
    let verifier_point = node.code_points[VERIFIER_NAME].clone();
    ensure!(
        node.deps[VERIFIER_DEP].out_point() == verifier_point
            && ckb_hash::blake2b_256(&node.refresh(&verifier_point)?.1) == verifier_hash,
        "live verifier does not match the pinned Position dependency"
    );
    elf_hashes.extend(deployment.iter().map(|(name, code)| ((*name).to_owned(), prefixed(&ckb_hash::blake2b_256(code)))));
    let pool = genesis(node, programs, &mut holder, &mut issuer_wallet, 0, 30, 60)?;
    let idle = [
        pool.state.clone(),
        packed::OutPoint::new(pool.state.tx_hash(), 1),
        packed::OutPoint::new(pool.state.tx_hash(), 2),
        pool.assets[0].clone(),
        pool.assets[1].clone(),
    ];
    let layout = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing pool layout")?;
    let mut position = open_position(node, programs, &pool, &mut holder, &idle, &layout, "open-position-for-scoped-delegation")?;

    let curve = Secp256k1::new();
    let key = Keypair::from_secret_key(&curve, &SecretKey::from_byte_array(&[owner; 32])?);
    let scope = PositionScope {
        owner: script_hash(&node.owner(owner)),
        owner_key: key.x_only_public_key().0.serialize(),
        delegate: script_hash(&node.owner(delegate)),
        beneficiary: script_hash(&node.owner(recipient)),
        pool: script_hash(&pool.identity),
        controller: script_hash(&node.live[&position.cells[0]].0.lock()),
        assets: pool.key.assets.each_ref().map(script_hash),
        position: script_hash(&position.script),
        liquidity: position.position.liquidity.into(),
        minimum: [1, 0],
        maximum: [100, 100],
        maximum_fee: FEE,
        maximum_payout_capacity: 2 * CELL_CAPACITY,
    };
    let origin = holder.funding()?;
    let first = packed::CellInput::new_builder().previous_output(origin.clone()).build();
    let args = cellscript_ckb_adapter::type_id_args_from_first_input(&first, 0);
    let identity = packed::Script::new_builder()
        .code_hash(cellscript::ckb_abi::type_id::CODE_HASH)
        .hash_type(1u8)
        .args(Bytes::copy_from_slice(&args).pack())
        .build();
    let domain = AuthorizationDomain { network: node.network_domain, genesis: node.network_domain, instance: script_hash(&identity) };
    let mut mandate = Mandate { scope, domain, state: origin.clone(), nonce: 0 };
    let lock = intent.script(&domain.instance);
    position.position.owner = script_hash(&lock);
    let custody = node.live[&position.cells[3]].0.clone().as_builder().lock(lock.clone()).build();
    let moved = programs.position.data("PositionState", &position.position.fields_with_fees(position.account))?;
    let grant = node.build(
        &[origin, position.cells[3].clone()],
        vec![
            cell(lock, Some(identity), mandate.data(&intent, 0, [0; 32], false)?),
            (custody, moved.into()),
            cell(node.owner(owner), None, vec![]),
        ],
        2,
        vec![packed::WitnessArgs::default(), programs.position.witness(&[Arg::U64(1), Arg::U64(1)])?],
    )?;
    let (grant, _) = checked_signature(node, &sources, &grant)?;
    let points = node.commit(&grant, "owner-transfers-exact-position-into-scoped-custody")?;
    mandate.state = points[0].clone();
    position.cells[3] = points[1].clone();

    donate(node, programs, &pool, &mut holder, &mut position, [61, 31])?;
    let registration = mandate.authorization(node, &intent, &mut holder, REGISTER)?;
    let (registration, _) = checked_signature(node, &sources, &registration)?;
    mandate.state = node.commit(&registration, "owner-registers-exact-position-and-collection-bounds")?[0].clone();
    let fee = delegate_wallet.funding()?;
    let quote = Collection::build(node, programs, &pool, &position, &mandate, &intent, &fee, delegate)?;
    let signature = curve.sign_schnorr_no_aux_rand(&mandate.digest(&intent)?, &key).to_byte_array();
    let registered = authorize(&quote.tx, &intent, REGISTERED, [0; 64])?;
    let detached = authorize(&quote.tx, &intent, DETACHED, signature)?;
    for (mode, tx) in [("registered", &registered), ("detached", &detached)] {
        let missing = tx.as_advanced_builder().set_header_deps(vec![]).build();
        node.reject(
            &missing,
            &intent,
            &format!("{mode}-position-collection-rejects-missing-genesis"),
            CellScriptRuntimeError::HeaderDepMissing as i64,
        )?;
        let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
        outputs[4] = outputs[4].clone().as_builder().lock(node.owner(recipient)).build();
        let redirected = tx.as_advanced_builder().set_outputs(outputs).build();
        node.reject(
            &redirected,
            &intent,
            &format!("{mode}-position-collection-rejects-redirected-fees"),
            CellScriptRuntimeError::ScriptRoleMismatch as i64,
        )?;
    }
    let (registered, first_admission) = checked_signature(node, &sources, &registered)?;
    let (detached, second_admission) = checked_signature(node, &sources, &detached)?;
    ensure!(registered.data().raw().as_slice() == detached.data().raw().as_slice(), "Position modes changed the raw transaction");
    ensure!(registered.witnesses().len() == detached.witnesses().len(), "Position modes changed witness cardinality");
    for (index, (left, right)) in registered.witnesses().into_iter().zip(detached.witnesses()).enumerate() {
        ensure!(
            (left == right) == (index != 0) && left.raw_data().len() == right.raw_data().len(),
            "Position modes changed another witness"
        );
    }
    node.records.push(json!({"case":"matched-position-collection-authorizations","status":"both-node-tx-pool-accepted",
        "payout":quote.payout,"registered":bytes_record(&registered, first_admission),"detached":bytes_record(&detached, second_admission)}));
    donate(node, programs, &pool, &mut holder, &mut position, [3, 3])?;
    let stale = node.submit_stale_original(&detached)?;
    node.records.push(json!({"case":"original-position-collection-is-stale","status":"stale-input-rejected","observation":stale}));
    let rebuilt = Collection::build(node, programs, &pool, &position, &mandate, &intent, &fee, delegate)?;
    let (new, _) = checked_signature(node, &sources, &authorize(&rebuilt.tx, &intent, DETACHED, signature)?)?;
    ensure!(
        new.hash() != detached.hash()
            && new.witnesses().get(0) == detached.witnesses().get(0)
            && new.witnesses().get(5) != detached.witnesses().get(5),
        "Position retry did not retain the permit and re-sign the transaction"
    );
    let points = node.commit(&new, "commit-rebuilt-detached-position-collection")?;
    rebuilt.confirm(node, &mut position, &mut mandate, &points)?;
    let paid = &points[4..6];
    let exit = mandate.exit(node, programs, &intent, &position, owner, holder.funding()?)?;
    node.reject(&exit, &intent, "position-exit-rejects-with-unreleased-fees", CellScriptRuntimeError::AssertionFailed as i64)?;
    let fee = holder.funding()?;
    let redirected = mandate.release(node, &intent, paid, &fee, owner, delegate)?;
    node.reject(
        &redirected,
        &intent,
        "position-fee-release-rejects-a-different-beneficiary",
        CellScriptRuntimeError::ScriptRoleMismatch as i64,
    )?;
    let release = mandate.release(node, &intent, paid, &fee, owner, recipient)?;
    confirm_release(node, &sources, &mut mandate, paid, &release, recipient)?;

    donate(node, programs, &pool, &mut holder, &mut position, [11, 0])?;
    let fee = delegate_wallet.funding()?;
    let quote = Collection::build(node, programs, &pool, &position, &mandate, &intent, &fee, delegate)?;
    let replay = authorize(&quote.tx, &intent, DETACHED, signature)?;
    node.reject(&replay, &intent, "position-collection-rejects-a-consumed-nonce", CellScriptRuntimeError::Bip340ChildRejected as i64)?;
    let registration = mandate.authorization(node, &intent, &mut holder, REGISTER)?;
    let (registration, _) = checked_signature(node, &sources, &registration)?;
    mandate.state = node.commit(&registration, "register-next-position-collection-nonce")?[0].clone();
    let quote = Collection::build(node, programs, &pool, &position, &mandate, &intent, &fee, delegate)?;
    ensure!(quote.payout[0] > 0 && quote.payout[1] == 0, "one-sided collection quote changed");
    let registered_payout = quote.payout;
    let (signed, _) = checked_signature(node, &sources, &authorize(&quote.tx, &intent, REGISTERED, [0; 64])?)?;
    let points = node.commit(&signed, "commit-registered-one-sided-position-collection")?;
    quote.confirm(node, &mut position, &mut mandate, &points)?;
    let release = mandate.release(node, &intent, &points[4..6], &holder.funding()?, owner, recipient)?;
    confirm_release(node, &sources, &mut mandate, &points[4..6], &release, recipient)?;

    donate(node, programs, &pool, &mut holder, &mut position, [7, 2])?;
    let fee = delegate_wallet.funding()?;
    let revoked = curve.sign_schnorr_no_aux_rand(&mandate.digest(&intent)?, &key).to_byte_array();
    let quote = Collection::build(node, programs, &pool, &position, &mandate, &intent, &fee, delegate)?;
    checked_signature(node, &sources, &authorize(&quote.tx, &intent, DETACHED, revoked)?)?;
    let revoke = mandate.authorization(node, &intent, &mut holder, REVOKE)?;
    let (revoke, _) = checked_signature(node, &sources, &revoke)?;
    mandate.state = node.commit(&revoke, "owner-revokes-live-position-collection")?[0].clone();
    mandate.nonce += 1;
    let quote = Collection::build(node, programs, &pool, &position, &mandate, &intent, &fee, delegate)?;
    let revoked = authorize(&quote.tx, &intent, DETACHED, revoked)?;
    node.reject(
        &revoked,
        &intent,
        "revoked-position-authorization-rejects-with-live-inputs",
        CellScriptRuntimeError::Bip340ChildRejected as i64,
    )?;
    let wrong = mandate.exit(node, programs, &intent, &position, owner, delegate_wallet.funding()?)?;
    node.reject(&wrong, &intent, "delegate-cannot-recover-position", CellScriptRuntimeError::ScriptRoleMismatch as i64)?;
    let exit = mandate.exit(node, programs, &intent, &position, owner, holder.funding()?)?;
    let (input, data) = node.refresh(&position.cells[3])?;
    let refund = node.refresh(&mandate.state)?.0.capacity();
    let (exit, _) = checked_signature(node, &sources, &exit)?;
    let points = node.commit(&exit, "owner-recovers-position-and-mandate-capacity")?;
    let recovered = node.refresh(&points[1])?;
    ensure!(
        recovered.0 == input.as_builder().lock(node.owner(owner)).build()
            && recovered.1[..32] == data[..32]
            && recovered.1[32..64] == script_hash(&node.owner(owner))
            && recovered.1[64..] == data[64..],
        "Position recovery did not preserve the live position"
    );
    ensure!(node.refresh(&points[0])?.0.capacity() == refund, "mandate refund changed the occupied capacity");
    node.records.push(json!({"case":"position-fee-custody-conservation","status":"confirmed","rebuilt_payout":rebuilt.payout,
        "registered_payout":registered_payout,"pending_pool_inventory":position.balances.position_fees,
        "restored_position_liquidity":position.position.liquidity,"capacity_refund":u64::from(refund)}));
    Ok(())
}
