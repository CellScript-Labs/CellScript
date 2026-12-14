// SPDX-License-Identifier: MIT
//! Host coordination with real ECDSA signatures and synthetic resolved Cells.
use super::*;
use crate::signing::{
    ApprovalStatus, Authority, Frame, Mode, Read, Request, RequestTranscript, Response, Seal, Session, SigningMessage, SigningPlan,
    SigningTranscript, Transcript, Writer,
};
use anyhow::ensure;
use cellscript_artifact_checker::transcript::{PackedTranscript, Span};
use secp256k1::{ecdsa::Signature, Message, PublicKey, Secp256k1, SecretKey};

mod checkpoint;
mod import;
mod parallel;
mod proof;
mod raw;
mod resolved;
mod schedule;
mod segments;

// The public constructor must reject an edit to an admitted context.
// Only in these unit controls, model a second, internally consistent
// context as well, so the later extension and recovery checks still run.
fn separate_test_context(preparation: &mut ProtocolBundleReadyToSignEvidence) {
    assert!(preparation.validate_identity().is_err());
    preparation.signing_identity = preparation.preparation_commitment().unwrap();
}

fn prepared(extra: Option<&[u8]>) -> (TransactionView, ProtocolBundleReadyToSignEvidence) {
    prepared_with_width(extra, 192)
}

fn prepared_with_width(extra: Option<&[u8]>, width: usize) -> (TransactionView, ProtocolBundleReadyToSignEvidence) {
    let fixture = Fixture::with_witnesses(51, 900, 100, 1_000_000_000, false, 70_000_000_000, |report| {
        let lock = vec![0u8; width];
        let slot = &mut report["bundle"]["transaction"]["witnesses"][0];
        slot["lock_bytes"] = format!("0x{}", hex::encode(&lock)).into();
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
    let secp = Secp256k1::new();
    let key = key(request.writer);
    let seal = match &request.message {
        SigningMessage::Blake2b256 { digest } => secp.sign_ecdsa(&Message::from_digest(*digest), &key).serialize_compact().to_vec(),
        SigningMessage::Direct { bytes } => secp.sign_schnorr_no_aux_rand(bytes, &key.keypair(&secp)).as_ref().to_vec(),
    };
    Response { request, seal }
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
        let secp = Secp256k1::new();
        let owner = public(r.request.writer);
        match &r.request.message {
            SigningMessage::Blake2b256 { digest } => {
                secp.verify_ecdsa(&Message::from_digest(*digest), &Signature::from_compact(&r.seal)?, &owner)?
            }
            SigningMessage::Direct { bytes } => {
                let sig = secp256k1::schnorr::Signature::from_slice(&r.seal)?;
                secp.verify_schnorr(&sig, bytes, &owner.x_only_public_key().0)?;
            }
        }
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
        transcript: SigningPlan::Packed(Transcript {
            mode: Mode::Blake2b256 { personalization: b"test-domain".to_vec() },
            prefix: vec![i as u8],
            reads: vec![Read::Packed { span: Span { offset: 12, length: 32 }, frame: Frame::Raw }],
            suffix: vec![],
        }),
        seal: Seal {
            field: crate::signing::SealField::Lock {},
            slot: 0,
            offset: 64 * i as u32,
            placeholder: 64,
            minimum: 64,
            maximum: 64,
        },
        after: BTreeSet::new(),
    }
}

fn packed_plan(writer: &mut Writer) -> &mut Transcript {
    let SigningPlan::Packed(plan) = &mut writer.transcript else { panic!("expected packed writer") };
    plan
}

fn packed_request(request: &mut Request) -> &mut SigningTranscript {
    let RequestTranscript::Packed(transcript) = &mut request.transcript else { panic!("expected packed request") };
    transcript
}

fn lock_start(tx: &TransactionView) -> u32 {
    // Transaction table header, raw transaction, BytesVec header, Bytes
    // length, WitnessArgs table header and lock Bytes length.
    let start = 12 + tx.data().raw().as_slice().len() + 4 + tx.witnesses().len() * 4 + 4 + 16 + 4;
    assert_eq!(&tx.data().as_slice()[start - 4..start], &192u32.to_le_bytes());
    start as u32
}

#[test]
fn packed_site_checks_the_declaration_in_addition_to_the_message_and_descriptor() {
    use cellscript_artifact_checker::transcript::{ByteConstraint, ColumnConstraint, Constraints, Coordinate, Personalization, Site};
    let (tx, prep) = prepared(None);
    let live = Session::new(&POLICY, &prep, &tx, vec![writer(0), writer(1), writer(2)]).unwrap();
    let request = live.ready().unwrap().remove(0);
    let mut site = Site {
        profile: cellscript_artifact_checker::transcript::PROFILE.into(),
        frames: vec![],
        entry: "action:check".into(),
        block: 0,
        operation: 1,
        offsets: 0,
        lengths: 1,
        prefix: 2,
        suffix: 3,
        personalization: Personalization::Local { id: 4 },
        digest: 5,
        constraints: Constraints {
            prefix: ByteConstraint::Width { length: 1 },
            suffix: ByteConstraint::Literal { bytes: vec![] },
            personalization: ByteConstraint::Literal { bytes: b"test-domain".to_vec() },
            offsets: ColumnConstraint::Ordered { values: vec![Coordinate::Literal { value: 12 }] },
            lengths: ColumnConstraint::Ordered { values: vec![Coordinate::Literal { value: 32 }] },
        },
    };
    request.check_packed_site(&site, &tx).unwrap();
    let mut stale = request.clone();
    stale.descriptor.clear();
    assert!(stale.check_packed_site(&site, &tx).is_err());
    let mut stale = request.clone();
    stale.message = SigningMessage::Blake2b256 { digest: [0; 32] };
    assert!(stale.check_packed_site(&site, &tx).is_err());
    for mode in [Mode::Direct {}, request.packed_transcript().unwrap().mode.clone()] {
        let mut framed = request.clone();
        packed_request(&mut framed).mode = mode;
        if packed_request(&mut framed).mode == request.packed_transcript().unwrap().mode {
            packed_request(&mut framed).parts[0].frame = Frame::U32Le;
        }
        framed.descriptor = packed_request(&mut framed).descriptor_hash().unwrap();
        framed.message = packed_request(&mut framed).evaluate(tx.data().as_slice()).unwrap();
        assert!(framed.check_packed_site(&site, &tx).is_err());
    }
    site.constraints.personalization = ByteConstraint::Literal { bytes: b"test-domain\0".to_vec() };
    assert!(request.check_packed_site(&site, &tx).is_err());
}

#[test]
fn parallel_disjoint_seals_then_covered_writer_resume_and_rollback() {
    let (tx, prep) = prepared(Some(b"legacy"));
    let mut writers = vec![writer(0), writer(1), writer(2)];
    packed_plan(&mut writers[2]).reads.push(Read::Packed { span: Span { offset: lock_start(&tx), length: 128 }, frame: Frame::Raw });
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
    let partial = live.checkpoint().unwrap();
    assert!(start().resume(&partial.bytes, &partial.commitment).unwrap().finish().is_err());
    let mut resumed = start().resume(&partial.bytes, &partial.commitment).unwrap();
    resumed.submit(first.clone()).unwrap();
    let third = sign(resumed.ready().unwrap().remove(0));
    assert_eq!(third.request.predecessors.len(), 2);
    assert!(live.submit(third.clone()).is_err());
    resumed.submit(third.clone()).unwrap();
    let signed = resumed.finish().unwrap();
    let receipt = signed.receipt();
    assert_eq!(receipt.state, "application-verified");
    assert!(receipt.selection.is_none());
    assert_eq!(receipt.approvals[2].request, third.request.commitment().unwrap());
    assert_eq!(receipt.approvals[2].predecessors, third.request.predecessors);
    assert_eq!(receipt.approvals[0].seal_hash, hash_hex(&first.seal));
    assert_eq!(receipt.approvals[1].seal_hash, hash_hex(&second.seal));
    assert_eq!(receipt.approvals[2].seal_hash, hash_hex(&third.seal));
    assert_eq!(receipt.signed_serialized_transaction_hash, hash_hex(signed.transaction().data().as_slice()));
    let mut forward = start();
    for response in [first, second, third] {
        forward.submit(response).unwrap();
    }
    let saved = forward.checkpoint().unwrap();
    let other = forward.finish().unwrap();
    assert_eq!(signed.receipt(), other.receipt());
    assert_eq!(signed.receipt().commitment().unwrap(), other.receipt().commitment().unwrap());
    assert_eq!(signed.transaction().data().as_slice(), other.transaction().data().as_slice());
    assert_eq!(signed.transaction().witnesses().get(1).unwrap().raw_data().as_ref(), b"legacy");
    assert_eq!(tx.hash(), signed.transaction().hash());
    let denied = TestPolicy { reject_final: true };
    assert!(Session::new(&denied, &prep, &tx, writers).unwrap().resume(&saved.bytes, &saved.commitment).unwrap().finish().is_err());
}

#[test]
fn bounded_resize_preserves_original_coordinates_and_orders_size_reader() {
    let (tx, prep) = prepared(Some(b"immutable"));
    let mut variable = writer(0);
    variable.seal.placeholder = 32;
    variable.seal.minimum = 60;
    variable.seal.maximum = 72;
    let mut other = writer(1);
    packed_plan(&mut other).reads.push(Read::Packed { span: Span { offset: 0, length: 4 }, frame: Frame::Raw });
    let mut live = Session::new(&POLICY, &prep, &tx, vec![variable.clone(), other.clone()]).unwrap();
    let requests = live.ready().unwrap();
    assert_eq!(requests.len(), 1);
    let first = sign(requests[0].clone());
    for n in [0, 59, 73] {
        assert!(live.submit(Response { request: first.request.clone(), seal: vec![0; n] }).is_err());
    }
    live.submit(first.clone()).unwrap();
    let second = sign(live.ready().unwrap().remove(0));
    assert_ne!(second.request.message, second.request.packed_transcript().unwrap().evaluate(tx.data().as_slice()).unwrap());
    live.submit(second.clone()).unwrap();
    let finished = live.finish().unwrap();
    let last = &finished.receipt().approvals[1];
    assert_eq!((last.reservation.offset, last.payload_offset, last.length), (64, 96, 64));
    assert_eq!(last.packed_offset, lock_start(&tx) + 96);
    let finished = finished.into_transaction();
    let args = WitnessArgs::from_slice(&finished.witnesses().get(0).unwrap().raw_data()).unwrap();
    let bytes = args.lock().to_opt().unwrap().raw_data();
    assert_eq!(bytes.len(), 224);
    assert_eq!(&bytes[0..64], first.seal);
    assert_eq!(&bytes[96..160], second.seal);
    assert_eq!(finished.witnesses().get(1), tx.witnesses().get(1));
    packed_plan(&mut other).reads.push(Read::Packed { span: Span { offset: lock_start(&tx), length: 1 }, frame: Frame::Raw });
    assert!(Session::new(&POLICY, &prep, &tx, vec![variable, other]).is_err());
}

#[test]
fn explicit_extension_reuses_only_unaffected_authorized_responses() {
    let (tx, p) = prepared(None);
    let (extended, q) = prepared(Some(b"extra"));
    let mut writers = vec![writer(0), writer(1)];
    packed_plan(&mut writers[1]).reads.push(Read::Packed { span: Span { offset: 0, length: 4 }, frame: Frame::Raw });
    let mut original = Session::new(&POLICY, &p, &tx, writers.clone()).unwrap();
    for r in original.ready().unwrap() {
        original.submit(sign(r)).unwrap();
    }
    let start = || Session::new(&POLICY, &q, &extended, writers.clone()).unwrap();
    assert!(Session::new(&POLICY, &p, &extended, writers.clone()).is_err());
    let saved = original.checkpoint().unwrap();
    assert!(start().resume(&saved.bytes, &saved.commitment).is_err());
    let plan = start().preview_extension(&original).unwrap();
    assert_eq!(plan.writers[0].status, ApprovalStatus::Eligible);
    assert_eq!(plan.writers[1].status, ApprovalStatus::MessageChanged);
    assert!(start().extend_from(&original, &plan, |_, _, _| Ok([0, 1].into())).is_err());
    let denied = start().extend_from(&original, &plan, |_, _, _| Ok(BTreeSet::new())).unwrap();
    assert_eq!(denied.ready().unwrap().len(), 2);
    let mut next = start().extend_from(&original, &plan, |_, _, _| Ok([0].into())).unwrap();
    assert_eq!(next.responses().len(), 1);
    assert_eq!(next.responses()[0].seal, original.responses()[0].seal);
    let r = next.ready().unwrap().remove(0);
    assert_eq!(r.writer, 1);
    next.submit(sign(r)).unwrap();
    next.finish().unwrap();
    writers[0].replay_context[1] ^= 1;
    let rotated = Session::new(&POLICY, &q, &extended, writers).unwrap();
    let rotated_plan = rotated.preview_extension(&original).unwrap();
    assert_eq!(rotated_plan.writers[0].status, ApprovalStatus::WriterChanged);
    let rotated = rotated.extend_from(&original, &rotated_plan, |_, _, _| Ok(BTreeSet::new())).unwrap();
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
    packed_plan(&mut a).reads.push(Read::Packed { span: Span { offset: lock_start(&tx), length: 1 }, frame: Frame::Raw });
    refuse(vec![a]);
    let mut a = writer(0);
    a.seal.offset = u32::MAX;
    refuse(vec![a]);
    let mut a = writer(0);
    a.owner = [0; 32];
    refuse(vec![a]);
}

#[test]
fn logical_reads_reframe_after_growth_and_shrink_in_either_order() {
    let (tx, prep) = prepared(Some(b"immutable"));
    for reserved in [16, 80] {
        let mut writers = vec![writer(0), writer(1), writer(2)];
        writers[0].seal.placeholder = reserved;
        writers[0].seal.minimum = 56;
        writers[0].seal.maximum = 72;
        writers[1].seal.offset = reserved;
        writers[2].seal.offset = reserved + 64;
        writers[2].seal.placeholder = 32;
        packed_plan(&mut writers[2]).reads = vec![
            Read::Seal { writer: 1, frame: Frame::Raw },
            Read::Seal { writer: 0, frame: Frame::Raw },
            Read::Seal { writer: 1, frame: Frame::Raw },
        ];
        // The reader cannot change its own earlier coordinates. Its final
        // seal lies after every range it reads, so resizing it is safe.
        let writers: Vec<Writer> = serde_json::from_slice(&serde_json::to_vec(&writers).unwrap()).unwrap();
        let start = || Session::new(&POLICY, &prep, &tx, writers.clone()).unwrap();
        let wave = start().ready().unwrap();
        assert_eq!(wave.len(), 2);
        let first = sign(wave[0].clone());
        let second = sign(wave[1].clone());
        let mut reverse = start();
        reverse.submit(second.clone()).unwrap();
        reverse.submit(first.clone()).unwrap();
        let saved = reverse.checkpoint().unwrap();
        let mut live = start().resume(&saved.bytes, &saved.commitment).unwrap();
        let request = live.ready().unwrap().remove(0);
        let base = lock_start(&tx);
        let reference = PackedTranscript {
            personalization: b"test-domain".to_vec(),
            prefix: vec![2],
            spans: vec![
                Span { offset: base + 64, length: 64 },
                Span { offset: base, length: 64 },
                Span { offset: base + 64, length: 64 },
            ],
            suffix: vec![],
        };
        assert_eq!(request.packed_transcript().unwrap().packed().unwrap(), Some(reference.clone()));
        assert_eq!(request.descriptor, reference.descriptor_hash().unwrap());
        let mut message = vec![2];
        for part in [&second, &first, &second] {
            message.extend_from_slice(&part.seal);
        }
        let mut hash = ckb_hash::Blake2bBuilder::new(32).personal(b"test-domain").build();
        hash.update(&message);
        let mut expected = [0; 32];
        hash.finalize(&mut expected);
        assert_eq!(request.message.digest().unwrap(), expected);
        let mut stale = request.clone();
        packed_request(&mut stale).parts[0].span.offset = base + reserved;
        assert!(live.submit(sign(stale)).is_err());
        let third = sign(request);
        live.submit(third.clone()).unwrap();
        let mut forward = start();
        for response in [first, second, third] {
            forward.submit(response).unwrap();
        }
        let other = forward.finish().unwrap();
        let signed = live.finish().unwrap();
        assert_eq!(signed.receipt(), other.receipt());
        assert_eq!(signed.transaction().data().as_slice(), other.transaction().data().as_slice());
        for (i, row) in signed.receipt().approvals.iter().enumerate() {
            assert_eq!(row.writer, i);
            assert_eq!(row.reservation, writers[i].seal);
            assert_eq!(row.payload_offset, 64 * i as u32);
            assert_eq!(row.packed_offset, lock_start(&tx) + row.payload_offset);
            let start = row.packed_offset as usize;
            let bytes = signed.transaction().data();
            assert_eq!(row.seal_hash, hash_hex(&bytes.as_slice()[start..start + 64]));
        }
    }
}

#[test]
fn direct_signer_reads_final_seal_width_and_framed_packed_bytes_after_growth() {
    let (tx, prep) = prepared(None);
    let mut writers = vec![writer(0), writer(1)];
    writers[0].seal.placeholder = 1;
    writers[1].seal.offset = 1;
    packed_plan(&mut writers[1]).mode = Mode::Direct {};
    packed_plan(&mut writers[1]).reads = vec![
        Read::Packed { span: Span { offset: 12, length: 4 }, frame: Frame::U32Le },
        Read::Seal { writer: 0, frame: Frame::U64Le },
        Read::Packed { span: Span { offset: 16, length: 0 }, frame: Frame::U32Le },
    ];
    for read in &packed_plan(&mut writers[1]).reads {
        let mut old = serde_json::to_value(read).unwrap();
        old.as_object_mut().unwrap().remove("frame");
        assert!(serde_json::from_value::<Read>(old).is_err());
    }
    let mut session = Session::new(&POLICY, &prep, &tx, writers.clone()).unwrap();
    let wave = session.ready().unwrap();
    assert_eq!(wave.len(), 1);
    let first = sign(wave[0].clone());
    session.submit(first.clone()).unwrap();
    let next = session.ready().unwrap().remove(0);
    let expected =
        [&[1u8][..], &4u32.to_le_bytes(), &tx.data().as_slice()[12..16], &64u64.to_le_bytes(), &first.seal, &0u32.to_le_bytes()]
            .concat();
    assert_eq!(next.message, SigningMessage::Direct { bytes: expected });
    let approval = sign(next);
    packed_plan(&mut writers[1]).reads[1] = Read::Seal { writer: 0, frame: Frame::Raw };
    assert!(Session::new(&POLICY, &prep, &tx, writers).unwrap().submit(first).is_err());
    session.submit(approval).unwrap();
    session.finish().unwrap();
}

#[test]
fn structural_dependency_moves_a_framed_frozen_witness_without_modifying_it() {
    let (tx, prep) = prepared(Some(b"immutable"));
    let mut writers = vec![writer(0), writer(1)];
    writers[0].seal.placeholder = 1;
    packed_plan(&mut writers[1]).reads =
        vec![Read::Witness { slot: 1, frame: Frame::U64Le }, Read::Witness { slot: 1, frame: Frame::Raw }];
    let mut session = Session::new(&POLICY, &prep, &tx, writers).unwrap();
    let wave = session.ready().unwrap();
    assert_eq!(wave.len(), 1);
    session.submit(sign(wave[0].clone())).unwrap();
    let request = session.ready().unwrap().remove(0);
    let len = session.candidate().data().as_slice().len();
    assert_eq!(len, tx.data().as_slice().len() + 63);
    assert_eq!(request.packed_transcript().unwrap().prefix, [1]);
    assert_eq!(request.packed_transcript().unwrap().parts[0].frame, Frame::U64Le);
    assert_eq!(request.packed_transcript().unwrap().parts[1].frame, Frame::Raw);
    assert_eq!(
        request.packed_transcript().unwrap().parts.iter().map(|p| p.span.clone()).collect::<Vec<_>>(),
        vec![Span { offset: (len - 9) as u32, length: 9 }; 2]
    );
    assert_eq!(request.predecessors.len(), 1);
    session.submit(sign(request)).unwrap();
    assert_eq!(session.finish().unwrap().transaction().witnesses().get(1), tx.witnesses().get(1));
}

#[test]
fn logical_reads_reject_invalid_layout_and_self_dependencies_before_dispatch() {
    let (tx, prep) = prepared(Some(b"immutable"));
    let reject = |reads| {
        let mut w = writer(0);
        packed_plan(&mut w).reads = reads;
        assert!(Session::new(&POLICY, &prep, &tx, vec![w]).is_err());
    };
    reject(vec![Read::Witness { slot: 0, frame: Frame::Raw }]);
    reject(vec![Read::Seal { writer: 0, frame: Frame::Raw }]);
    reject(vec![Read::Seal { writer: 1, frame: Frame::Raw }]);
    reject(vec![Read::Witness { slot: 2, frame: Frame::Raw }]);
    reject(vec![Read::Witness { slot: 1, frame: Frame::Raw }; 33]);
    let mut w = writer(0);
    packed_plan(&mut w).prefix = vec![0; 257];
    packed_plan(&mut w).reads = vec![Read::Witness { slot: 1, frame: Frame::U64Le }];
    assert!(Session::new(&POLICY, &prep, &tx, vec![w.clone()]).is_err());
    packed_plan(&mut w).prefix.pop();
    assert!(Session::new(&POLICY, &prep, &tx, vec![w.clone()]).is_ok());
    w.seal.placeholder = 32;
    assert!(Session::new(&POLICY, &prep, &tx, vec![w]).is_err());
}

#[test]
fn extension_cannot_reuse_an_unchanged_digest_at_a_changed_witness_coordinate() {
    let (first, p) = prepared_with_width(Some(b"same"), 192);
    let (next, q) = prepared_with_width(Some(b"same"), 193);
    let mut w = writer(0);
    packed_plan(&mut w).reads = vec![Read::Witness { slot: 1, frame: Frame::U64Le }];
    let mut old = Session::new(&POLICY, &p, &first, vec![w.clone()]).unwrap();
    let original = old.ready().unwrap().remove(0);
    old.submit(sign(original.clone())).unwrap();
    let extended = Session::new(&POLICY, &q, &next, vec![w]).unwrap();
    let plan = extended.preview_extension(&old).unwrap();
    assert_eq!(plan.writers[0].status, ApprovalStatus::CoverageChanged);
    let extended = extended.extend_from(&old, &plan, |_, _, _| Ok(BTreeSet::new())).unwrap();
    assert!(extended.responses().is_empty());
    let current = extended.ready().unwrap().remove(0);
    assert_eq!(current.message, original.message);
    assert_ne!(current.descriptor, original.descriptor);
    assert_eq!(
        current.packed_transcript().unwrap().parts[0].span.offset,
        original.packed_transcript().unwrap().parts[0].span.offset + 1
    );
}

#[test]
fn interleaved_frames_sign_direct_bytes_and_digests_under_distinct_contracts() {
    let fixture = Fixture::with_witnesses(51, 900, 100, 1_000_000_000, false, 70_000_000_000, |report| {
        let lock = vec![0; 192];
        let slot = &mut report["bundle"]["transaction"]["witnesses"][0];
        slot["lock_bytes"] = format!("0x{}", hex::encode(&lock)).into();
        slot["lock"] = hash_hex(&lock).into();
        append_raw_slot(report, b"");
        let head = report["bundle"]["witnesses"][0].clone();
        append_raw_slot(report, b"data");
        let mut tail = report["bundle"]["witnesses"][0].clone();
        tail["index"] = 2.into();
        tail["name"] = "second".into();
        report["bundle"]["witnesses"] = serde_json::json!([head, tail]);
        rebind_bundle_hash(report);
    });
    let tx = &fixture.transaction;
    let prep = protocol_bundle_ready_to_sign_evidence(tx, &fixture.materialization, &fixture.live, &fixture.dependencies).unwrap();
    let mut writers = vec![writer(0), writer(1), writer(2)];
    writers[0].seal.placeholder = 1;
    for w in &mut writers[1..] {
        packed_plan(w).reads = vec![
            Read::Witness { slot: 2, frame: Frame::U64Le },
            Read::Witness { slot: 1, frame: Frame::U32Le },
            Read::Witness { slot: 2, frame: Frame::U32Le },
        ];
        packed_plan(w).prefix = b"begin".to_vec();
        packed_plan(w).suffix = b"end".to_vec();
    }
    packed_plan(&mut writers[1]).mode = Mode::Direct {};
    let start = || Session::new(&POLICY, &prep, tx, writers.clone()).unwrap();
    let mut live = start();
    let first = live.ready().unwrap();
    assert_eq!(first.len(), 1);
    live.submit(sign(first[0].clone())).unwrap();
    let requests = live.ready().unwrap();
    assert_eq!(requests.len(), 2);
    let expected =
        [b"begin".as_slice(), &4u64.to_le_bytes(), b"data", &0u32.to_le_bytes(), &4u32.to_le_bytes(), b"data", b"end"].concat();
    assert_eq!(expected.len(), 32);
    assert_eq!(requests[0].message, SigningMessage::Direct { bytes: expected.clone() });
    assert!(requests[0].message.digest().is_err());
    assert_ne!(requests[0].descriptor, requests[1].descriptor);
    let mut hash = ckb_hash::Blake2bBuilder::new(32).personal(b"test-domain").build();
    hash.update(&expected);
    let mut digest = [0; 32];
    hash.finalize(&mut digest);
    assert_eq!(requests[1].message.digest().unwrap(), digest);
    let direct = sign(requests[0].clone());
    let hashed = sign(requests[1].clone());
    let mut wrong = direct.clone();
    wrong.seal.clone_from(&hashed.seal);
    assert!(live.submit(wrong).is_err());
    let mut stale = direct.clone();
    packed_request(&mut stale.request).parts[1].frame = Frame::Raw;
    assert!(live.submit(stale).is_err());
    let mut confused = direct.clone();
    confused.request.message = SigningMessage::Blake2b256 { digest: expected.try_into().unwrap() };
    assert!(live.submit(confused).is_err());
    assert_eq!(live.responses().len(), 1);
    live.submit(hashed).unwrap();
    live.submit(direct).unwrap();
    let saved = live.checkpoint().unwrap();
    let resumed = start().resume(&saved.bytes, &saved.commitment).unwrap().finish().unwrap();
    let signed = live.finish().unwrap();
    assert_eq!(resumed.receipt(), signed.receipt());
    let signed = signed.into_transaction();
    assert_eq!(resumed.transaction().data().as_slice(), signed.data().as_slice());
    for slot in [1, 2] {
        assert_eq!(signed.witnesses().get(slot), tx.witnesses().get(slot));
    }
}

#[test]
fn prepared_builder_cannot_substitute_sites_or_move_between_transactions() {
    use cellscript_artifact_checker::transcript::{ByteConstraint, ColumnConstraint, Constraints, Personalization, Site};
    let site = Site {
        profile: cellscript_artifact_checker::transcript::PROFILE.into(),
        frames: vec![],
        entry: "helper:hash".into(),
        block: 0,
        operation: 2,
        offsets: 0,
        lengths: 1,
        prefix: 2,
        suffix: 3,
        personalization: Personalization::Local { id: 4 },
        digest: 5,
        constraints: Constraints {
            prefix: ByteConstraint::Width { length: 32 },
            suffix: ByteConstraint::Literal { bytes: vec![] },
            personalization: ByteConstraint::Literal { bytes: b"test".to_vec() },
            offsets: ColumnConstraint::Dynamic,
            lengths: ColumnConstraint::Dynamic,
        },
    };
    let site = cellscript_artifact_checker::transcript::Operation::Packed(Box::new(site));
    let executable = blake2b_256(b"recovery-token-code");
    let schema = "cellscript-generated-action-builder-v1";
    let builder = serde_json::json!({
        "schema":schema, "artifact_hash":hex::encode(executable), "typed_semantics_hash":"b".repeat(64),
        "interface_hash":"e".repeat(64), "signing_transcripts":[site],
    });
    let prepare = |nonce, manifest: &Value| {
        let fixture = Fixture::with_witnesses(nonce, 900, 100, 1_000_000_000, false, 70_000_000_000, |report| {
            report["bundle"]["artifacts"][1]["builder_manifest_hash"] = canonical_hash(schema, manifest).unwrap().into();
        });
        let prep = protocol_bundle_ready_to_sign_evidence(
            &fixture.transaction,
            &fixture.materialization,
            &fixture.live,
            &fixture.dependencies,
        )
        .unwrap();
        let script = fixture.transaction.outputs().get(0).unwrap().type_().to_opt().unwrap();
        (prep, script.calc_script_hash().unpack())
    };
    let (prep, identity) = prepare(51, &builder);
    let bytes = serde_json::to_vec(&builder).unwrap();
    let sites = prep.signing_sites(&prep.bundle_hash, "token", &bytes).unwrap();
    assert_eq!(sites.sites(), &[site]);
    let interface = [0xee; 32];
    assert!(sites.packed_type_sites(&prep, identity, executable, interface).is_ok());
    assert!(sites.packed_type_sites(&prep, [0; 32], executable, interface).is_err());
    assert!(sites.packed_type_sites(&prep, identity, [0; 32], interface).is_err());
    assert!(sites.packed_type_sites(&prep, identity, executable, [1; 32]).is_err());
    assert!(prep.signing_sites(&prep.bundle_hash, "auth", &bytes).is_err());
    assert!(prep.signing_sites("other", "token", &bytes).is_err());
    let (mut other, _) = prepare(52, &builder);
    assert!(sites.packed_type_sites(&other, identity, executable, interface).is_err());
    other.bundle_hash.clone_from(&prep.bundle_hash);
    assert!(other.signing_sites(&prep.bundle_hash, "token", &bytes).is_err());
    assert!(sites.packed_type_sites(&other, identity, executable, interface).is_err());
    for field in ["interface_hash", "artifact_hash", "typed_semantics_hash"] {
        let mut altered = builder.clone();
        altered[field] = "a".repeat(64).into();
        let (rebound, _) = prepare(51, &altered);
        let changed = serde_json::to_vec(&altered).unwrap();
        assert!(rebound.signing_sites(&rebound.bundle_hash, "token", &changed).is_err(), "{field}");
    }
    let mut branched = builder.clone();
    let mut second = branched["signing_transcripts"][0].clone();
    second["entry"] = "helper:other".into();
    branched["signing_transcripts"].as_array_mut().unwrap().push(second);
    let (both, _) = prepare(51, &branched);
    let admitted = both.signing_sites(&both.bundle_hash, "token", &serde_json::to_vec(&branched).unwrap()).unwrap();
    let sites_in_order = admitted.packed_type_sites(&both, identity, executable, interface).unwrap();
    assert_eq!(sites_in_order.iter().map(|s| s.entry.as_str()).collect::<Vec<_>>(), ["helper:hash", "helper:other"]);
    assert!(admitted.packed_type_sites(&prep, identity, executable, interface).is_err());
    let mut changed = builder;
    changed["signing_transcripts"][0]["constraints"]["prefix"]["length"] = 31.into();
    assert!(prep.signing_sites(&prep.bundle_hash, "token", &serde_json::to_vec(&changed).unwrap()).is_err());
    for n in [0, 2] {
        changed["signing_transcripts"] = serde_json::to_value(vec![&sites.sites()[0]; n]).unwrap();
        let (rebound, _) = prepare(51, &changed);
        let checked = rebound.signing_sites(&rebound.bundle_hash, "token", &serde_json::to_vec(&changed).unwrap());
        if n == 0 {
            assert!(checked.is_err());
        } else {
            assert!(checked.unwrap().packed_type_sites(&rebound, identity, executable, interface).is_err());
        }
    }
}
