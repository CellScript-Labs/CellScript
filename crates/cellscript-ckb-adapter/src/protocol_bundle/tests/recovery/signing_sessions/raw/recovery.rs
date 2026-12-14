// SPDX-License-Identifier: MIT
//! Synthetic admission and observation controls. No RPC is dispatched.
use super::*;
use crate::recovery::RecoveryJournalIdentity;
use crate::signing::{Finalized, PoolAccepted};

fn finalized(f: &Fixture) -> Finalized {
    let prep = prepare(f);
    let mut session = Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![raw_writer(f, 0, 2)]).unwrap();
    session.submit(sign(session.ready().unwrap().remove(0))).unwrap();
    session.finish().unwrap()
}

fn node<'a>(f: &'a Fixture, signed: &'a Finalized) -> Node<'a> {
    Node {
        materialization: &f.materialization,
        expected: &signed.receipt().signed_serialized_transaction_hash,
        refusal: std::cell::Cell::new(Refusal::None),
        calls: Default::default(),
    }
}

fn accepted<'a>(node: &'a Node<'_>, signed: &'a Finalized) -> PoolAccepted<'a> {
    signed.dry_run(node.materialization, node).unwrap().test_tx_pool_accept().unwrap()
}

fn original() -> Fixture {
    fixture(&[&[0x81, 0x82][..], &[0; 64], &[0xfe]].concat(), false, &[2])
}

#[test]
fn persistence_must_acknowledge_the_original_before_the_only_send() {
    let f = original();
    let signed = finalized(&f);
    let node = node(&f, &signed);
    let intent = f.intent().recovery_intent("ckb-testnet".into(), H256::from([0; 32])).unwrap();
    let mut tracker = ProtocolBundleRecovery::new(intent.clone(), recovery_policy()).unwrap();
    tracker.bind_candidate(&intent, f.candidate()).unwrap();
    let admit = || accepted(&node, &signed);
    for wrong_ack in [false, true] {
        let result = admit().submit_with_recovery(&mut tracker, |snapshot| {
            assert_eq!(snapshot.signed_transaction().data().as_slice(), signed.transaction().data().as_slice());
            assert_eq!(snapshot.unsigned_transaction().data().as_slice(), f.transaction.data().as_slice());
            ensure!(wrong_ack, "storage unavailable");
            Ok("another commitment".into())
        });
        assert!(result.is_err());
        assert_eq!(tracker.state(), RecoveryState::Signed);
        assert!(!node.calls.borrow().contains(&"send"));
    }
    let mut changed = admit().evidence().clone();
    changed.tx_pool_cycles += 1;
    assert!(tracker.submission_snapshot(&changed).is_err());
    let ack = admit()
        .submit_with_recovery(&mut tracker, |snapshot| {
            assert!(!node.calls.borrow().contains(&"send"));
            let anchor = snapshot.commitment()?;
            let identity = snapshot.identity();
            let receipt = signed.receipt().commitment()?;
            assert_eq!(identity.signing_receipt_commitment(), Some(receipt.as_str()));
            let restore = |id: &RecoveryJournalIdentity, digest: &str, tx: &TransactionView| {
                id.restore_observation_only(digest, &intent, recovery_policy(), 0, &f.transaction, tx)
            };
            assert!(restore(identity, &anchor, signed.transaction()).is_ok());
            assert!(restore(identity, &receipt, signed.transaction()).is_err());
            assert!(restore(identity, &anchor, &f.transaction).is_err());
            for variant in 0..4 {
                let mut value = serde_json::to_value(identity)?;
                match variant {
                    0 => value["signing"]["receipt"] = "0".repeat(64).into(),
                    1 => value["signing"] = serde_json::json!({"kind":"sdk","frozen":[0]}),
                    2 => value["version"] = 1.into(),
                    _ => value["signed_serialized_transaction_hash"] = hash_hex(f.transaction.data().as_slice()).into(),
                }
                let altered: RecoveryJournalIdentity = serde_json::from_value(value)?;
                let tx = if variant == 3 { &f.transaction } else { signed.transaction() };
                assert!(restore(&altered, &anchor, tx).is_err());
            }
            Ok(anchor)
        })
        .unwrap();
    assert_eq!(tracker.state(), RecoveryState::Pending);
    assert_eq!(ack.signed_serialized_transaction_hash, signed.receipt().signed_serialized_transaction_hash);
    assert!(admit().submit_with_recovery(&mut tracker, |_| panic!("attempt already submitted")).is_err());
    assert_eq!(node.calls.borrow().iter().filter(|&&name| name == "send").count(), 1);
}

#[test]
fn changed_preparation_cannot_enter_recovery_even_with_the_same_transaction() {
    let f = original();
    let mut prep = prepare(&f);
    prep.verified_artifact_dependency_count += 1;
    assert!(Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![raw_writer(&f, 0, 2)]).is_err());
    separate_test_context(&mut prep);
    let mut session = Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![raw_writer(&f, 0, 2)]).unwrap();
    session.submit(sign(session.ready().unwrap().remove(0))).unwrap();
    let signed = session.finish().unwrap();
    let node = node(&f, &signed);
    let intent = f.intent().recovery_intent("ckb-testnet".into(), H256::from([0; 32])).unwrap();
    let mut tracker = ProtocolBundleRecovery::new(intent.clone(), recovery_policy()).unwrap();
    tracker.bind_candidate(&intent, f.candidate()).unwrap();
    let error = accepted(&node, &signed).submit_with_recovery(&mut tracker, |_| panic!("stale preparation")).unwrap_err();
    assert!(error.to_string().contains("preparation differs"));
    assert_eq!(tracker.state(), RecoveryState::Prepared);
    assert!(!node.calls.borrow().contains(&"send"));
}

#[test]
fn restart_after_lost_reply_follows_the_exact_session_across_a_reorg() {
    let f = original();
    let signed = finalized(&f);
    let node = node(&f, &signed);
    let journal = TestJournal::new();
    let mut client = f.client(1, 8);
    client.prepare(f.candidate(), &f.cells).unwrap();
    node.refusal.set(Refusal::NoReply);
    assert!(client.submit_signing_session(accepted(&node, &signed), &journal.journal).is_err());
    assert_eq!(client.recovery().state(), RecoveryState::SubmissionUnknown);
    node.refusal.set(Refusal::None);
    assert!(client.submit_signing_session(accepted(&node, &signed), &journal.journal).is_err());
    drop(client);
    let chain = "ckb-testnet";
    let genesis = H256::from([0; 32]);
    let mut observer = match FinanceRecovery::start_or_resume(
        f.intent(),
        chain.into(),
        genesis.clone(),
        recovery_policy(),
        &journal.journal,
    )
    .unwrap()
    {
        finance_client::FinanceRecoverySession::ObservationOnly(observer) => observer,
        finance_client::FinanceRecoverySession::Fresh(_) => panic!("lost acknowledgement allowed another submission"),
    };
    let receipt = signed.receipt().commitment().unwrap();
    assert_eq!(observer.identity().signing_receipt_commitment(), Some(receipt.as_str()));
    let hash = observer.original_transaction_hash().clone();
    let included = |block| Some(committed_body(signed.transaction(), block));
    let wrong = || Some(committed_body(&f.transaction, 3));
    assert_eq!(f.transaction.hash(), signed.transaction().hash());
    assert!(observer.observe_transaction(chain, &genesis, &hash, wrong()).is_err());
    assert!(observer
        .observe(
            chain,
            &genesis,
            &hash,
            RecoveryObservation::Included(RecoveryInclusion {
                block_hash: H256::from([3; 32]),
                block_number: 10,
                transaction_index: 0,
            })
        )
        .is_err());
    assert_eq!(observer.state(), RecoveryState::SubmissionUnknown);
    observer.observe_transaction(chain, &genesis, &hash, included(3)).unwrap();
    let tip = H256::from([5; 32]);
    assert!(observer.observe_confirmation(chain, &genesis, &hash, wrong(), tip.clone(), 11).is_err());
    assert_eq!(observer.state(), RecoveryState::Included);
    assert!(observer.observe_confirmation(chain, &genesis, &hash, included(4), tip.clone(), 11).is_err());
    assert_eq!(observer.state(), RecoveryState::Reorged);
    assert_eq!(observer.reorgs_observed(), 1);
    let observation = observer.observe_confirmation(chain, &genesis, &hash, included(4), tip, 11).unwrap();
    assert_eq!(observation.signed_serialized_transaction_hash, signed.receipt().signed_serialized_transaction_hash);
    assert_eq!(observer.state(), RecoveryState::Confirmed);
    assert_eq!(node.calls.borrow().iter().filter(|&&name| name == "send").count(), 1);
}

#[test]
fn ordinary_sdk_recovery_preserves_non_molecule_frozen_bytes() {
    let f = original();
    let prep = prepare(&f);
    let raw = f.transaction.witnesses().get(0).unwrap();
    assert!(WitnessArgs::from_slice(&raw.raw_data()).is_err());
    let lock = WitnessArgs::from_slice(&f.transaction.witnesses().get(1).unwrap().raw_data())
        .unwrap()
        .as_builder()
        .lock(Some(Bytes::from(vec![0x22; 65])).pack())
        .build();
    let tx = f.transaction.as_advanced_builder().set_witnesses(vec![raw, lock.as_bytes().pack()]).build();
    let sdk = protocol_bundle_signed_transaction_evidence(&f.transaction, &tx, &prep, 1).unwrap();
    let dry =
        protocol_bundle_signed_dry_run_evidence(&tx, &f.materialization, &sdk, &EstimateCycles { cycles: 100u64.into() }).unwrap();
    let pool = protocol_bundle_tx_pool_evidence(
        &tx,
        &f.materialization,
        &sdk,
        &dry,
        &EntryCompleted { cycles: 101u64.into(), fee: f.materialization.fee_shannons.into() },
    )
    .unwrap();
    let journal = TestJournal::new();
    let mut client = f.client(1, 8);
    client.prepare(f.candidate(), &f.cells).unwrap();
    client.bind_signed(&tx, &sdk).unwrap();
    client.begin_submission(&pool, &journal.journal).unwrap();
    let observer =
        journal.journal.restore_observation_only(&f.intent(), "ckb-testnet", H256::from([0; 32]), recovery_policy(), 0).unwrap();
    assert_eq!(observer.identity().signing_receipt_commitment(), None);
    assert_eq!(observer.identity().signed_serialized_transaction_hash(), sdk.signed_serialized_transaction_hash);
    let changed = finalized(&f);
    assert!(sdk_witness_changes(&f.transaction, changed.transaction(), &f.materialization.frozen_witness_indexes).is_err());
}
