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
        |s| s.frames.push(Frame::Raw),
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
fn wallet_uses_only_the_zeroed_head_and_logical_framed_extra() {
    let empty = transaction(&[0]);
    assert!(secp_wallet_transcript(&empty).is_err());
    let tx = empty.as_advanced_builder().input(CellInput::default()).build();
    let transcript = secp_wallet_transcript(&tx).unwrap();
    let first = tx.witnesses().get(0).unwrap().raw_data();
    assert_eq!(transcript.prefix, [tx.hash().as_slice(), &(first.len() as u64).to_le_bytes(), &first].concat());
    assert_eq!(transcript.reads, [Read::Witness { slot: 1, frame: Frame::U64Le }]);
    assert!(secp_wallet_transcript(&tx.as_advanced_builder().input(CellInput::default()).build()).is_err());
    assert!(secp_wallet_transcript(&tx.as_advanced_builder().witness(Bytes::new().pack()).build()).is_err());
    for (lock, extra) in [(vec![1; 65], 0), (vec![0; 64], 0), (vec![0; 65], 256)] {
        let wrong = WitnessArgs::new_builder()
            .lock(Some(Bytes::from(lock)).pack())
            .input_type(Some(Bytes::from(vec![0; extra])).pack())
            .build();
        let candidate = tx.as_advanced_builder().set_witnesses(vec![wrong.as_bytes().pack(), tx.witnesses().get(1).unwrap()]).build();
        assert!(secp_wallet_transcript(&candidate).is_err());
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
    let initial = probe_transaction(&tx, &members, 0, [None, None].into_iter()).unwrap();
    assert_eq!(lock_at(&initial, 1).unwrap().1.as_ref(), &[3, 0, 0, 0, 0, 0, 0, 0, 0]);
    let seal: &[u8] = &[1, 0, 0, 0, 77];
    let next = probe_transaction(&tx, &members, 1, [Some(seal), None].into_iter()).unwrap();
    assert_eq!(lock_at(&next, 1).unwrap().1.as_ref(), &[1, 0, 0, 0, 77, 0, 0]);
    assert_eq!(lock_at(&tx, 1).unwrap().1.as_ref(), &[0, 0]);
    assert_eq!(next.hash(), tx.hash());
    assert_eq!(lock_at(&next, 0).unwrap().1, lock_at(&tx, 0).unwrap().1);
    assert!(probe_transaction(&tx, &members, 1, [None, Some(seal)].into_iter()).is_err());
    assert!(probe_transaction(&tx, &members, 0, [Some(seal), None].into_iter()).is_err());
    assert!(probe_transaction(&tx, &members, 1, [Some(&seal[..4]), None].into_iter()).is_err());
    assert!(probe_transaction(&tx, &members, 2, [Some(seal), Some(&[8, 9])].into_iter()).is_err());
    let signed = transaction(&[1, 0, 0, 0, 77, 8, 9]);
    let final_tx = probe_transaction(&signed, &members, 2, [Some(seal), Some(&[8, 9])].into_iter()).unwrap();
    assert_eq!(signed.data().as_slice(), final_tx.data().as_slice());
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
