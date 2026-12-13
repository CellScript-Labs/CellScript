// SPDX-License-Identifier: MIT
//! Host coordination with real ECDSA signatures and synthetic resolved Cells.
use super::*;
use crate::signing::{Authority, Request, Response, Seal, Session, Writer};
use anyhow::ensure;
use cellscript_artifact_checker::transcript::{PackedTranscript, Span};
use secp256k1::{ecdsa::Signature, Message, PublicKey, Secp256k1, SecretKey};

fn prepared(extra: Option<&[u8]>) -> (TransactionView, ProtocolBundleReadyToSignEvidence) {
    let fixture = Fixture::with_witnesses(51, 900, 100, 1_000_000_000, false, 70_000_000_000, |report| {
        let lock = [0u8; 192];
        let slot = &mut report["bundle"]["transaction"]["witnesses"][0];
        slot["lock_bytes"] = format!("0x{}", hex::encode(lock)).into();
        slot["lock"] = hash_hex(&lock).into();
        if let Some(bytes) = extra {
            append_raw_slot(report, bytes);
        }
    });
    let prep =
        protocol_bundle_ready_to_sign_evidence(&fixture.transaction, &fixture.materialization, &fixture.live, &fixture.dependencies)
            .unwrap();
    (fixture.transaction, prep)
}

fn key(i: usize) -> SecretKey {
    SecretKey::from_slice(&[i as u8 + 1; 32]).unwrap()
}

fn public(i: usize) -> PublicKey {
    PublicKey::from_secret_key(&Secp256k1::new(), &key(i))
}

fn sign(request: Request) -> Response {
    let signature = Secp256k1::new().sign_ecdsa(&Message::from_digest(request.digest), &key(request.writer));
    Response { request, seal: signature.serialize_compact().to_vec() }
}

struct TestPolicy {
    reject_final: bool,
}

impl Authority for TestPolicy {
    fn authorize(&self, _: &ProtocolBundleReadyToSignEvidence, _: &TransactionView, writers: &[Writer]) -> Result<()> {
        for (i, w) in writers.iter().enumerate() {
            ensure!(w.owner == blake2b_256(public(i).serialize()) && w.policy == [4; 32], "unknown owner or policy");
        }
        Ok(())
    }
    fn verify(&self, _: &Writer, r: &Response, _: &TransactionView) -> Result<()> {
        let sig = Signature::from_compact(&r.seal)?;
        Secp256k1::new().verify_ecdsa(&Message::from_digest(r.request.digest), &sig, &public(r.request.writer))?;
        Ok(())
    }
    fn verify_final(&self, _: &ProtocolBundleReadyToSignEvidence, _: &TransactionView) -> Result<()> {
        ensure!(!self.reject_final, "application refused candidate");
        Ok(())
    }
}

const POLICY: TestPolicy = TestPolicy { reject_final: false };

fn writer(i: usize) -> Writer {
    Writer {
        owner: blake2b_256(public(i).serialize()),
        verifier: [3; 32],
        policy: [4; 32],
        replay_context: [5; 32],
        interface: [6; 32],
        executable: [7; 32],
        transcript: PackedTranscript {
            personalization: b"test-domain".to_vec(),
            prefix: vec![i as u8],
            spans: vec![Span { offset: 12, length: 32 }],
            suffix: vec![],
        },
        seal: Seal { slot: 0, offset: 64 * i as u32, placeholder: 64, minimum: 64, maximum: 64 },
        after: BTreeSet::new(),
    }
}

fn lock_start(tx: &TransactionView) -> u32 {
    // Transaction table header, raw transaction, BytesVec header, Bytes
    // length, WitnessArgs table header and lock Bytes length.
    let start = 12 + tx.data().raw().as_slice().len() + 4 + tx.witnesses().len() * 4 + 4 + 16 + 4;
    assert_eq!(&tx.data().as_slice()[start - 4..start], &192u32.to_le_bytes());
    start as u32
}

#[test]
fn parallel_disjoint_seals_then_covered_writer_resume_and_rollback() {
    let (tx, prep) = prepared(Some(b"legacy"));
    let mut writers = vec![writer(0), writer(1), writer(2)];
    writers[2].transcript.spans.push(Span { offset: lock_start(&tx), length: 128 });
    let start = || Session::new(&POLICY, &prep, &tx, writers.clone()).unwrap();
    let mut live = start();
    let wave = live.ready().unwrap();
    assert_eq!(wave.len(), 2);
    let first = sign(wave[0].clone());
    let second = sign(wave[1].clone());
    live.submit(second.clone()).unwrap();
    assert_eq!(live.ready().unwrap(), vec![wave[0].clone()]);
    assert!(live.submit(second.clone()).is_err());
    let bytes = live.candidate().data();
    let mut wrong = first.clone();
    wrong.seal = second.seal.clone();
    assert!(live.submit(wrong).is_err());
    assert_eq!(live.candidate().data().as_slice(), bytes.as_slice());
    let partial: Vec<Response> = serde_json::from_slice(&serde_json::to_vec(live.responses()).unwrap()).unwrap();
    assert!(start().resume(partial.clone()).unwrap().finish().is_err());
    let mut resumed = start().resume(partial).unwrap();
    resumed.submit(first.clone()).unwrap();
    let third = sign(resumed.ready().unwrap().remove(0));
    assert_eq!(third.request.predecessors.len(), 2);
    assert!(live.submit(third.clone()).is_err());
    resumed.submit(third.clone()).unwrap();
    let signed = resumed.finish().unwrap();
    let other = start().resume([first.clone(), second.clone(), third.clone()]).unwrap().finish().unwrap();
    assert_eq!(signed.data().as_slice(), other.data().as_slice());
    assert_eq!(signed.witnesses().get(1).unwrap().raw_data().as_ref(), b"legacy");
    assert_eq!(tx.hash(), signed.hash());
    let denied = TestPolicy { reject_final: true };
    assert!(Session::new(&denied, &prep, &tx, writers).unwrap().resume([first, second, third]).unwrap().finish().is_err());
}

#[test]
fn bounded_resize_preserves_original_coordinates_and_orders_size_reader() {
    let (tx, prep) = prepared(Some(b"immutable"));
    let mut variable = writer(0);
    variable.seal.placeholder = 32;
    variable.seal.minimum = 60;
    variable.seal.maximum = 72;
    let mut other = writer(1);
    other.transcript.spans.push(Span { offset: 0, length: 4 });
    let mut live = Session::new(&POLICY, &prep, &tx, vec![variable.clone(), other.clone()]).unwrap();
    let requests = live.ready().unwrap();
    assert_eq!(requests.len(), 1);
    let first = sign(requests[0].clone());
    for n in [0, 59, 73] {
        assert!(live.submit(Response { request: first.request.clone(), seal: vec![0; n] }).is_err());
    }
    live.submit(first.clone()).unwrap();
    let second = sign(live.ready().unwrap().remove(0));
    assert_ne!(second.request.digest, other.transcript.digest(tx.data().as_slice()).unwrap());
    live.submit(second.clone()).unwrap();
    let finished = live.finish().unwrap();
    let args = WitnessArgs::from_slice(&finished.witnesses().get(0).unwrap().raw_data()).unwrap();
    let bytes = args.lock().to_opt().unwrap().raw_data();
    assert_eq!(bytes.len(), 224);
    assert_eq!(&bytes[0..64], first.seal);
    assert_eq!(&bytes[96..160], second.seal);
    assert_eq!(finished.witnesses().get(1), tx.witnesses().get(1));
    other.transcript.spans.push(Span { offset: lock_start(&tx), length: 1 });
    assert!(Session::new(&POLICY, &prep, &tx, vec![variable, other]).is_err());
}

#[test]
fn explicit_extension_reuses_only_unaffected_authorized_responses() {
    let (tx, p) = prepared(None);
    let (extended, q) = prepared(Some(b"extra"));
    let mut writers = vec![writer(0), writer(1)];
    writers[1].transcript.spans.push(Span { offset: 0, length: 4 });
    let mut original = Session::new(&POLICY, &p, &tx, writers.clone()).unwrap();
    for r in original.ready().unwrap() {
        original.submit(sign(r)).unwrap();
    }
    let start = || Session::new(&POLICY, &q, &extended, writers.clone()).unwrap();
    assert!(Session::new(&POLICY, &p, &extended, writers.clone()).is_err());
    assert!(start().resume(original.responses().to_vec()).is_err());
    let denied = start().extend_from(&original, |_, _, _| Ok(false)).unwrap();
    assert_eq!(denied.ready().unwrap().len(), 2);
    let mut next = start().extend_from(&original, |_, _, _| Ok(true)).unwrap();
    assert_eq!(next.responses().len(), 1);
    assert_eq!(next.responses()[0].seal, original.responses()[0].seal);
    let r = next.ready().unwrap().remove(0);
    assert_eq!(r.writer, 1);
    next.submit(sign(r)).unwrap();
    next.finish().unwrap();
    writers[0].replay_context[1] ^= 1;
    let rotated = Session::new(&POLICY, &q, &extended, writers).unwrap().extend_from(&original, |_, _, _| Ok(true)).unwrap();
    assert!(rotated.responses().is_empty());
}

#[test]
fn refuse_conflicting_unknown_frozen_and_cyclic_plans() {
    let raw = WitnessArgs::new_builder().lock(Some(Bytes::from(vec![0; 192])).pack()).build();
    let (tx, p) = prepared(Some(raw.as_slice()));
    let refuse = |w| assert!(Session::new(&POLICY, &p, &tx, w).is_err());
    refuse(vec![]);
    let mut a = writer(0);
    let mut b = writer(1);
    a.seal.slot = 1;
    refuse(vec![a.clone()]);
    a.seal.slot = 0;
    b.seal.offset = 63;
    refuse(vec![a.clone(), b.clone()]);
    b.seal.offset = 64;
    a.after.insert(1);
    refuse(vec![a.clone()]);
    b.after.insert(0);
    refuse(vec![a, b]);
    let mut a = writer(0);
    a.transcript.spans.push(Span { offset: lock_start(&tx), length: 1 });
    refuse(vec![a]);
    let mut a = writer(0);
    a.seal.offset = u32::MAX;
    refuse(vec![a]);
    let mut a = writer(0);
    a.owner = [0; 32];
    refuse(vec![a]);
}
