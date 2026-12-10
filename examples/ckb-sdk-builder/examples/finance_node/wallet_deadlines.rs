//! Observe wallet cutoff decisions and ordinary node admission independently.

use super::{
    backend::{prefixed, Backend, Program},
    bundle, order, protocol,
    time_observation::{ReferencedHeader, WalletDeadline, WalletDeadlineExpired},
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript_ckb_adapter::{CkbSdkAcceptance, ProtocolBundleSignedTransactionEvidence};
use ckb_types::{core::TransactionView, prelude::*};
use serde_json::json;

const WALLET_NOW: u64 = 1_700_000_000_000;
const WALLET_CUTOFF: u64 = WALLET_NOW + 10;
const BUDGET: CommitBudget = CommitBudget { cycles: 20_000_000, transaction_bytes: 10_000, witness_bytes: 2000 };

struct SignedCandidate<'a> {
    label: &'a str,
    prepared: bundle::Prepared,
    signed: TransactionView,
    signing: ProtocolBundleSignedTransactionEvidence,
    before_cycles: u64,
}

fn expired<T>(result: Result<T>) -> Result<WalletDeadlineExpired> {
    let error = result.err().context("wallet permitted an expired effect")?;
    error.downcast::<WalletDeadlineExpired>().context("wallet rejected the effect for another reason")
}

pub(super) fn compare(
    node: &mut Backend,
    programs: &[&Program],
    candidates: Vec<(&str, bundle::Prepared)>,
    historical_hash: ckb_types::packed::Byte32,
    commit_label: &str,
) -> Result<()> {
    let deadline = WalletDeadline::from_unix_millis(WALLET_CUTOFF);
    let historical = node.rpc.get_header(historical_hash.clone().into())?.context("missing historical header")?.into();
    let tip_before = node.rpc.get_tip_header()?.inner.number.value();
    let mut signed_candidates = Vec::with_capacity(candidates.len());
    for (label, prepared) in candidates {
        let referenced = ReferencedHeader::from_dependency(prepared.candidate().transaction, 0, &historical)
            .map_err(|error| anyhow::anyhow!("dependent historical Header: {error:?}"))?;
        ensure!(referenced.hash == historical_hash && referenced.block_number < tip_before, "expected a historical HeaderDep");

        let (signed, signing) = deadline.run_at(WALLET_NOW, || prepared.sign(programs, node))?;
        let acceptance = CkbSdkAcceptance::new(&node.rpc);
        let dry = acceptance.dry_run_signed_protocol_bundle(&signed, &prepared.materialization, &signing)?;
        let pool = acceptance.test_signed_protocol_bundle(&signed, &prepared.materialization, &signing, &dry)?;
        BUDGET.check(&signed, pool.tx_pool_cycles.max(dry.aggregate_cycles))?;
        signed_candidates.push(SignedCandidate { label, prepared, signed, signing, before_cycles: pool.tx_pool_cycles });
    }

    node.node.rpc("generate_block", vec![])?;
    node.node.wait_tx_pool_tip(commit_label)?;
    let tip_after = node.rpc.get_tip_header()?.inner.number.value();
    ensure!(tip_after > tip_before, "expected the node to progress during the wallet test");

    // Admit every alternative before submitting one, since the alternatives
    // can spend the same inputs.
    let mut chosen = None;
    for candidate in signed_candidates {
        let SignedCandidate { label, prepared, signed, signing, before_cycles } = candidate;
        let sign_error = expired(deadline.run_at(WALLET_CUTOFF, || prepared.sign(programs, node)))?;
        let acceptance = CkbSdkAcceptance::new(&node.rpc);
        let dry = acceptance.dry_run_signed_protocol_bundle(&signed, &prepared.materialization, &signing)?;
        let pool = acceptance.test_signed_protocol_bundle(&signed, &prepared.materialization, &signing, &dry)?;
        ensure!(pool.tx_pool_cycles == before_cycles, "same signed bytes changed their node execution cost");
        let submit_error =
            expired(deadline.run_at(WALLET_CUTOFF, || acceptance.submit_signed_protocol_bundle(&signed, &signing, &pool)))?;
        ensure!(sign_error == submit_error, "wallet boundary clocks disagree");
        let inputs = signed.input_pts_iter().zip(&prepared.inputs).map(|(point, (output, data))| {
            json!({"out_point":prefixed(point.as_slice()),"output":prefixed(output.as_slice()),"data":prefixed(data)})
        }).collect::<Vec<_>>();
        node.records.push(json!({"case":label,"status":"wallet-expired-node-admitted",
            "wallet_start_millis":WALLET_NOW,"wallet_cutoff_millis":WALLET_CUTOFF,"wallet_after_millis":sign_error.now_millis,
            "wallet_expired_signing_rejected":true,"wallet_expired_submission_rejected":true,
            "header_dep":prefixed(historical_hash.as_slice()),"tip_before":tip_before,"tip_after":tip_after,
            "raw_transaction_hash":prefixed(signed.hash().as_slice()),
            "serialized_transaction_hash":prefixed(&ckb_hash::blake2b_256(signed.data().as_slice())),
            "aggregate_cycles_before_cutoff":before_cycles,"aggregate_cycles_after_cutoff":pool.tx_pool_cycles,
            "transaction":prefixed(signed.data().as_slice()),"formal_bundle":prepared.report,"inputs":inputs,
            "transaction_bytes":signed.data().as_slice().len(),
            "witness_bytes":signed.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>()}));
        if label == commit_label {
            chosen = Some((signed, signing, dry, pool, prepared.report));
        }
    }

    // A separate relay has the already-signed bytes. There is no wallet
    // deadline on its node RPC. The wallet path above never calls submit.
    let (signed, signing, dry, pool, report) = chosen.context("missing selected relay candidate")?;
    let submission = CkbSdkAcceptance::new(&node.rpc).submit_signed_protocol_bundle(&signed, &signing, &pool)?;
    node.complete_submitted(
        &signed,
        &format!("{commit_label}-external-relay"),
        json!({"formal_bundle":report,"signing":signing,"signed_node_execution":dry,"tx_pool":pool,"submission":submission}),
    )?;
    Ok(())
}

pub(super) fn run_order(node: &mut Backend, programs: &protocol::Programs) -> Result<()> {
    let order_lock = programs.order.as_ref().context("deadline lane requires the ordinary Order Lock")?;
    let keys = [node.key_labels[0], node.key_labels[1]];
    let [mut maker, mut taker] = protocol::deploy_and_fund(node, &[order_lock, &programs.escrow], [(keys[0], 6), (keys[1], 6)])?;
    let assets = protocol::issue_assets(programs, node, &mut maker, &mut taker)?;
    // Both assets are issued to the provider by issue_assets. Move the
    // payment asset to the actual taker before building the fill.
    let funding = maker.funding()?;
    let payment = protocol::value(node, &maker.b)?;
    let transfer = node.build(
        &[maker.b.clone(), funding],
        vec![
            protocol::token(programs, node, &assets[1], taker.key, payment)?,
            super::backend::cell(node.owner(maker.key), None, vec![]),
        ],
        1,
        vec![],
    )?;
    taker.b = node.commit(&node.sign(&transfer)?, "deadline-order-fund-taker")?[0].clone();
    let order = order::initialise(programs, node, &mut maker, assets, 1, 1000)?;
    let (candidate, terms, _) = order::build_fill(programs, node, &order, &mut taker, 1000, 2334)?;
    let historical = ckb_types::packed::Byte32::from_slice(&node.network_domain)?;
    let candidate = candidate.as_advanced_builder().set_header_deps(vec![historical.clone()]).build();
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, &candidate)?;
    terms.verify_candidate(prepared.candidate().transaction, &prepared.observed_inputs)?;
    compare(node, &programs.all(), vec![("deadline-order-fill", prepared)], historical, "deadline-order-fill")
}
