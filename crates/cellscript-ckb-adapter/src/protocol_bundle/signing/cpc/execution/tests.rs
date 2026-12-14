// SPDX-License-Identifier: MIT
use super::*;
use ckb_types::{
    core::TransactionBuilder,
    packed::{CellInput, WitnessArgs},
};

fn transaction(bytes: &[u8]) -> TransactionView {
    let witness = |lock: &[u8]| WitnessArgs::new_builder().lock(Some(Bytes::copy_from_slice(lock)).pack()).build().as_bytes().pack();
    TransactionBuilder::default().witness(witness(&[0; 65])).witness(witness(bytes)).build()
}

#[test]
fn proof_dependent_callers_must_agree_before_any_approval() {
    let blank = Site {
        entry: "helper:blank".into(),
        profile: PROFILE.into(),
        block: 0,
        operation: 6,
        offsets: 0,
        lengths: 1,
        prefix: 2,
        suffix: 3,
        personalization: Personalization::Local { id: 4 },
        digest: 5,
        frames: vec![],
        constraints: message_constraints(),
    };
    let proof = Site { entry: "helper:proof".into(), ..blank.clone() };
    let tx = transaction(&[0; 64]);
    let input = policy_transcript([1; 32], &tx).unwrap();
    let check = |sites: &[&Site]| check_policy_sites(sites, &input, tx.data().as_slice());
    check(&[&blank]).unwrap();
    check(&[&blank, &proof]).unwrap();
    assert!(check(&[]).is_err());
    let edits: [fn(&mut Site); 8] = [
        |s| s.profile = "unreviewed".into(),
        |s| s.frames.push(crate::signing::Frame::Raw),
        |s| s.personalization = Personalization::CkbDefaultHash,
        |s| s.constraints.prefix = ByteConstraint::Width { length: 31 },
        |s| s.constraints.suffix = ByteConstraint::Literal { bytes: vec![1] },
        |s| s.constraints.personalization = ByteConstraint::Literal { bytes: b"other".to_vec() },
        |s| s.constraints.offsets = ColumnConstraint::Dynamic,
        |s| s.constraints.lengths = ColumnConstraint::Dynamic,
    ];
    for edit in edits {
        let mut other = proof.clone();
        edit(&mut other);
        assert!(check(&[&blank, &other]).is_err());
        assert!(check(&[&other, &blank]).is_err());
    }
}

#[test]
fn wallet_uses_the_resolved_lock_and_requires_a_fixed_zeroed_head() {
    let empty = transaction(&[0]);
    assert!(secp_wallet_plan(&empty, [7; 32]).is_err());
    let tx = empty.as_advanced_builder().input(CellInput::default()).build();
    assert_eq!(
        secp_wallet_plan(&tx, [7; 32]).unwrap(),
        SigningPlan::Lock { lock_hash: [7; 32], profile: resolved::Profile::SecpSighash {} }
    );
    assert!(secp_wallet_plan(&tx.as_advanced_builder().input(CellInput::default()).build(), [7; 32]).is_err());
    assert!(secp_wallet_plan(&tx.as_advanced_builder().witness(Bytes::new().pack()).build(), [7; 32]).is_err());
    for (lock, extra) in [(vec![1; 65], 0), (vec![0; 64], 0), (vec![0; 65], 256)] {
        let wrong = WitnessArgs::new_builder()
            .lock(Some(Bytes::from(lock)).pack())
            .input_type(Some(Bytes::from(vec![0; extra])).pack())
            .build();
        let candidate = tx.as_advanced_builder().set_witnesses(vec![wrong.as_bytes().pack(), tx.witnesses().get(1).unwrap()]).build();
        assert_eq!(secp_wallet_plan(&candidate, [7; 32]).is_ok(), extra == 256);
    }
}

fn rotation() -> Plan {
    let first = Member { algorithm: 7, verifier: [2; 32], key: [3; 32], encoding: SealEncoding::U32Le { minimum: 1, maximum: 3 } };
    let second = Member { algorithm: 13, verifier: [4; 32], key: [5; 32], encoding: SealEncoding::Fixed { bytes: 2 } };
    let next = Policy { revision: 0, members: vec![first, second] };
    Plan { previous: None, approvals: next.approvals(None, None).unwrap(), next, writers: vec![] }
}

#[test]
fn probes_keep_prior_seals_and_only_fill_outstanding_proofs() {
    let members = rotation().approvals;
    let tx = transaction(&[0, 0]);
    let probe =
        |tx: &TransactionView, index, seals: [Option<&[u8]>; 2]| probe_transaction(tx, &members, &[1, 1], index, seals.into_iter());
    let initial = probe(&tx, 0, [None, None]).unwrap();
    assert_eq!(lock_at(&initial, 1).unwrap().1.as_ref(), &[3, 0, 0, 0, 0, 0, 0, 0, 0]);
    let seal: &[u8] = &[1, 0, 0, 0, 77];
    let partial = transaction(&[1, 0, 0, 0, 77, 0]);
    let next = probe(&partial, 1, [Some(seal), None]).unwrap();
    assert_eq!(lock_at(&next, 1).unwrap().1.as_ref(), &[1, 0, 0, 0, 77, 0, 0]);
    assert_eq!(lock_at(&tx, 1).unwrap().1.as_ref(), &[0, 0]);
    assert_eq!(next.hash(), tx.hash());
    assert_eq!(lock_at(&next, 0).unwrap().1, lock_at(&tx, 0).unwrap().1);
    assert!(probe(&tx, 1, [None, None]).is_err());
    assert!(probe(&partial, 0, [Some(seal), None]).is_err());
    assert!(probe(&partial, 1, [Some(&seal[..4]), None]).is_err());
    assert!(probe(&tx, 2, [Some(seal), Some(&[8, 9])]).is_err());
    let signed = transaction(&[1, 0, 0, 0, 77, 8, 9]);
    let final_tx = probe(&signed, 2, [Some(seal), Some(&[8, 9])]).unwrap();
    assert_eq!(signed.data().as_slice(), final_tx.data().as_slice());
}

#[test]
fn a_later_reply_survives_the_first_missing_approval_without_becoming_an_observed_call() {
    let mut plan = rotation();
    for member in &mut plan.approvals {
        member.key[20..].fill(0);
    }
    let probe = |bytes: &[u8], tail: &[u8]| {
        probe_transaction(&transaction(bytes), &plan.approvals, &[1, 2], 0, [None, Some(tail)].into_iter())
    };
    let delayed = probe(&[0, 8, 9], &[8, 9]).unwrap();
    assert_eq!(lock_at(&delayed, 1).unwrap().1.as_ref(), &[3, 0, 0, 0, 0, 0, 0, 8, 9]);
    let reject =
        Some(ProofRejection { verifier: std::num::NonZeroI8::new(1).unwrap(), policy: std::num::NonZeroI8::new(48).unwrap() });
    assert_eq!(verifier_plan(&plan, &delayed, [6; 32], 0, reject).unwrap().len(), 1);
    assert!(probe(&[0, 8, 9], &[9, 8]).is_err());
    assert!(probe(&[0, 8], &[8]).is_err());
    assert!(probe(&[1, 8, 9], &[8, 9]).is_err());
    assert!(probe(&[0, 8, 9, 0], &[8, 9]).is_err());
    assert!(probe(&[], &[8, 9]).is_err());
}

#[test]
fn observed_execution_requires_the_exact_probe_site_and_each_child_in_order() {
    let plan = rotation();
    let tx = transaction(&[1, 0, 0, 0, 77, 0, 0]);
    let script = Script::new_builder().code_hash([1; 32].pack()).build();
    let script_hash = script.calc_script_hash().unpack();
    let transcript = policy_transcript(script_hash, &tx).unwrap();
    let digest = transcript.digest(tx.data().as_slice()).unwrap();
    let call = |i: usize, proof: &[u8]| VerifierCall {
        verifier: plan.approvals[i].verifier,
        algorithm: plan.approvals[i].algorithm,
        key: plan.approvals[i].key,
        digest,
        proof_bytes: proof.len() as u32,
        proof_hash: blake2b_256(proof),
    };
    let execution = TypeExecution {
        packed_hash: blake2b_256(tx.data().as_slice()),
        script_hash,
        executable: [1; 32],
        transcript,
        digest,
        calls: vec![call(0, &[77]), call(1, &[0, 0])],
        exit: 48,
    };
    let check = |e: &TypeExecution| e.check(&tx, &script, &plan, 1, 48);
    check(&execution).unwrap();
    let mut padded = execution.clone();
    padded.transcript.personalization.push(0);
    assert_eq!(padded.transcript.digest(tx.data().as_slice()).unwrap(), digest);
    assert!(check(&padded).is_err());
    let refuse = |edit: fn(&mut TypeExecution)| {
        let mut changed = execution.clone();
        edit(&mut changed);
        assert!(check(&changed).is_err());
    };
    refuse(|e| e.packed_hash[0] ^= 1);
    refuse(|e| e.script_hash[0] ^= 1);
    refuse(|e| e.executable[0] ^= 1);
    refuse(|e| e.transcript.spans[0].offset += 1);
    refuse(|e| e.digest[0] ^= 1);
    refuse(|e| e.exit = 0);
    refuse(|e| e.calls.truncate(1));
    refuse(|e| e.calls.swap(0, 1));
    refuse(|e| e.calls[0].verifier[0] ^= 1);
    refuse(|e| e.calls[0].proof_hash[0] ^= 1);
    refuse(|e| e.calls[1].proof_hash[0] ^= 1);
    refuse(|e| e.calls[1].proof_bytes += 1);
    refuse(|e| e.calls[1].key[0] ^= 1);
    refuse(|e| e.calls[1].algorithm += 1);
    refuse(|e| e.calls[1].digest[0] ^= 1);
    assert!(execution.check(&tx, &script, &plan, 0, 48).is_err());
    assert!(execution.check(&tx, &script, &plan, 2, 0).is_err());
}

#[test]
fn the_prefix_ends_at_the_pending_member_and_the_entire_route_must_fit_hex4() {
    let mut plan = rotation();
    for member in &mut plan.approvals {
        member.key[20..].fill(0);
    }
    let reject =
        Some(ProofRejection { verifier: std::num::NonZeroI8::new(1).unwrap(), policy: std::num::NonZeroI8::new(48).unwrap() });
    let tx = transaction(&[1, 0, 0, 0, 77, 0, 0]);
    let children = |plan: &Plan, n, rejection| verifier_plan(plan, &tx, [9; 32], n, rejection);
    assert_eq!(children(&plan, 0, reject).unwrap().len(), 1);
    assert_eq!(children(&plan, 1, reject).unwrap().len(), 2);
    assert_eq!(children(&plan, 2, None).unwrap().len(), 2);
    assert!(children(&plan, 2, reject).is_err());
    assert!(children(&plan, 1, None).is_err());
    plan.approvals[1].key[31] = 1;
    assert!(children(&plan, 0, reject).is_err());
    plan.approvals[1].key[31] = 0;
    plan.approvals[1].algorithm = 256;
    assert!(children(&plan, 0, reject).is_err());
}
