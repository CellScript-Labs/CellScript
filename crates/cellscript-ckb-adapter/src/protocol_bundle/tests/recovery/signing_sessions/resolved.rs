// SPDX-License-Identifier: MIT
use super::*;
use crate::signing::coverage::{self, Field, Profile, Source, WitnessRange};
use ckb_sdk::{unlock::generate_message, ScriptGroup};

fn fixture(width: usize, extra_width: Option<usize>) -> Fixture {
    Fixture::with_witnesses(51, 900, 100, 1_000_000_000, false, 70_000_000_000, |report| {
        let slots = report["bundle"]["transaction"]["witnesses"].as_array_mut().unwrap();
        let zero = |n| {
            let bytes = vec![0; n];
            serde_json::json!({"lock": hash_hex(&bytes), "lock_bytes": format!("0x{}", hex::encode(bytes))})
        };
        slots[0] = zero(width);
        if let Some(n) = extra_width {
            slots.push(zero(n));
        } else {
            append_raw_slot(report, b"intent");
        }
    })
}

fn prepare(f: &Fixture) -> ProtocolBundleReadyToSignEvidence {
    protocol_bundle_ready_to_sign_evidence(&f.transaction, &f.materialization, &f.live, &f.dependencies).unwrap()
}

fn group(f: &Fixture, i: usize, profile: Profile) -> Writer {
    let mut member = writer(i);
    member.transcript = SigningPlan::Lock { lock_hash: f.cells[0].output.lock().calc_script_hash().unpack(), profile };
    member
}

#[test]
fn a_growing_head_moves_an_accepted_seal_in_another_slot_without_changing_its_message() {
    let f = fixture(1, Some(64));
    let prep = prepare(&f);
    let mut writers = vec![writer(0), writer(1)];
    // The first writer is physically last. Both sign only the raw transaction.
    writers[0].seal.slot = 1;
    writers[1].seal.offset = 0;
    writers[1].seal.placeholder = 1;
    assert!(Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, writers.clone()).is_err());
    let mut session = Session::new(&POLICY, &prep, &f.transaction, writers).unwrap();
    let [tail, head]: [Request; 2] = session.ready().unwrap().try_into().unwrap();
    let tail = sign(tail);
    session.submit(tail.clone()).unwrap();
    let partial = session.schedule().unwrap().placements;
    let end = f.transaction.data().as_slice().len() as u32;
    assert_eq!(partial[0].unsigned_packed_offset, end - 64);
    assert_eq!(partial[0].packed_offset, end - 64);
    assert_eq!(partial[0].seal_hash, Some(hash_hex(&tail.seal)));
    assert_eq!(partial[1].seal_hash, None);
    session.submit(sign(head)).unwrap();
    let complete = session.schedule().unwrap().placements;
    assert_eq!(complete[0].unsigned_packed_offset, end - 64);
    assert_eq!(complete[0].packed_offset, end - 1);
    assert_eq!(complete[0].payload_offset, 0);
    assert_eq!(complete[0].seal_hash, partial[0].seal_hash);
    assert_eq!(complete[1].packed_offset, partial[1].packed_offset);
    let signed = session.finish().unwrap();
    assert_eq!(signed.receipt().approvals[0].packed_offset, end - 1);
    assert_eq!(&signed.transaction().data().as_slice()[end as usize - 1..], tail.seal.as_slice());
}

#[test]
fn two_resolved_approvals_survive_resizing_and_resume_in_either_order() {
    let f = fixture(96, None);
    let prep = prepare(&f);
    let profile = Profile::ResolvedGroup { personalization: *b"ckb-default-hash" };
    let mut writers = vec![group(&f, 0, profile.clone()), group(&f, 1, profile.clone())];
    writers[1].seal.placeholder = 32;
    let start = || Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, writers.clone()).unwrap();
    let ready = start().ready().unwrap();
    assert_eq!(ready.len(), 2);
    let owner = f.cells[0].output.lock().calc_script_hash().unpack();
    let reference = coverage::review(&f.transaction, &f.materialization, &f.cells, owner, profile).unwrap().message;
    for request in &ready {
        assert_eq!(request.descriptor, reference.descriptor);
        assert_eq!(request.message.digest().unwrap(), reference.digest);
        let RequestTranscript::Lock(coverage) = &request.transcript else { panic!("missing Lock coverage") };
        assert_eq!(**coverage, reference.coverage);
        assert!(request.packed_transcript().is_err());
    }
    let first = sign(ready[0].clone());
    let second = sign(ready[1].clone());
    let saved = serde_json::to_vec(&second).unwrap();
    let restored = serde_json::from_slice::<Response>(&saved).unwrap();
    let mut partial = start();
    partial.submit(restored).unwrap();
    let saved = partial.checkpoint().unwrap();
    let mut resumed = start().resume(&saved.bytes, &saved.commitment).unwrap();
    assert_eq!(resumed.ready().unwrap(), std::slice::from_ref(&first.request));
    let mut altered = first.clone();
    let RequestTranscript::Lock(coverage) = &mut altered.request.transcript else { unreachable!() };
    coverage.updates.swap(0, 1);
    let pending = resumed.candidate().data();
    assert!(resumed.submit(altered).is_err());
    assert_eq!(resumed.candidate().data().as_slice(), pending.as_slice());
    resumed.submit(first.clone()).unwrap();
    let mut forward = start();
    forward.submit(first).unwrap();
    forward.submit(second).unwrap();
    let forward = forward.finish().unwrap();
    let resumed = resumed.finish().unwrap();
    assert_eq!(resumed.receipt(), forward.receipt());
    let forward = forward.into_transaction();
    assert_eq!(resumed.transaction().data().as_slice(), forward.data().as_slice());
    assert_eq!(forward.data().as_slice().len(), f.transaction.data().as_slice().len() + 32);
    assert_eq!(forward.witnesses().get(1), f.transaction.witnesses().get(1));
}

#[test]
fn reject_missing_stale_or_misplaced_lock_inputs_before_dispatch() {
    let f = fixture(64, Some(64));
    let prep = prepare(&f);
    let w = group(&f, 0, Profile::ResolvedGroup { personalization: [1; 16] });
    let refuse = |cells: &[ProtocolBundleLiveCellObservation], writer| {
        assert!(Session::with_inputs(&POLICY, &prep, &f.transaction, cells, vec![writer]).is_err());
    };
    assert!(Session::new(&POLICY, &prep, &f.transaction, vec![w.clone()]).is_err());
    let mut cells = f.cells.clone();
    cells[0].data = Bytes::from_static(b"changed");
    refuse(&cells, w.clone());
    cells.clone_from(&f.cells);
    cells[0].output = cells[0].output.clone().as_builder().capacity(3u64).build();
    refuse(&cells, w.clone());
    cells.clone_from(&f.cells);
    cells[0].out_point = cells[0].out_point.clone().as_builder().index(7u32).build();
    refuse(&cells, w.clone());
    let mut wrong = w.clone();
    let SigningPlan::Lock { lock_hash, .. } = &mut wrong.transcript else { unreachable!() };
    lock_hash[0] ^= 1;
    refuse(&f.cells, wrong);
    let mut misplaced = w;
    misplaced.seal.slot = 1;
    refuse(&f.cells, misplaced);
}

#[test]
fn standard_lock_waits_for_a_resizing_extra_then_matches_the_sdk() {
    let f = fixture(65, Some(1));
    let prep = prepare(&f);
    let mut wallet = group(&f, 0, Profile::SecpSighash {});
    wallet.seal = Seal { field: crate::signing::SealField::Lock {}, slot: 0, offset: 0, placeholder: 65, minimum: 65, maximum: 65 };
    let mut extra = writer(1);
    extra.seal = Seal { field: crate::signing::SealField::Lock {}, slot: 1, offset: 0, placeholder: 1, minimum: 64, maximum: 64 };
    let start = |a, b| Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![a, b]);
    let mut session = start(wallet.clone(), extra.clone()).unwrap();
    // Transaction hash, normalized group head, resized extra, two u64 frames.
    let length = 32 + 8 + (20 + 65) + 8 + (20 + 64);
    let bounds = session.schedule().unwrap().steps[0].input_bytes;
    assert_eq!((bounds.minimum, bounds.maximum), (length, length));
    let pending = session.ready().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].writer, 1);
    session.submit(sign(pending[0].clone())).unwrap();
    let request = session.ready().unwrap().remove(0);
    assert_eq!(request.writer, 0);
    assert_eq!(request.predecessors[0].0, 1);
    let RequestTranscript::Lock(coverage) = &request.transcript else { unreachable!() };
    assert_eq!(coverage.updates.last().unwrap().source, Source::Extra { slot: 1 });
    let mut lock = ScriptGroup::from_lock_script(&f.cells[0].output.lock());
    lock.input_indices = vec![0];
    let oracle = |tx| generate_message(tx, &lock, Bytes::from(vec![0; 65])).unwrap();
    assert_eq!(request.message.digest().unwrap().as_slice(), oracle(session.candidate()).as_ref());
    assert_ne!(oracle(&f.transaction), oracle(session.candidate()));
    let mut cycle = extra.clone();
    cycle.after.insert(0);
    assert!(start(wallet.clone(), cycle).is_err());
    wallet.seal.minimum = 64;
    assert!(start(wallet.clone(), extra.clone()).is_err());
    wallet.seal.maximum = 64;
    wallet.seal.placeholder = 64;
    assert!(start(wallet, extra).is_err());
}

#[test]
fn whole_witness_width_accounts_for_every_writer_and_repeated_frame() {
    let f = fixture(64, Some(96));
    let prep = prepare(&f);
    let mut reader = writer(0);
    let plan = packed_plan(&mut reader);
    plan.mode = Mode::Direct {};
    plan.reads = vec![Read::Witness { slot: 1, frame: Frame::Raw }, Read::Witness { slot: 1, frame: Frame::U32Le }];
    let mut a = writer(1);
    a.seal.slot = 1;
    a.seal.offset = 0;
    a.seal.placeholder = 16;
    a.seal.maximum = 66;
    let mut b = writer(2);
    b.seal.slot = 1;
    b.seal.offset = 16;
    b.seal.placeholder = 80;
    b.seal.minimum = 60;
    let mut session = Session::new(&POLICY, &prep, &f.transaction, vec![reader, a, b]).unwrap();
    let review = session.schedule().unwrap();
    assert_eq!(review.steps[0].predecessors, BTreeSet::from([1, 2]));
    assert_eq!(review.steps[0].input_bytes.minimum, 1 + 4 + 2 * (20 + 64 + 60));
    assert_eq!(review.steps[0].input_bytes.maximum, 1 + 4 + 2 * (20 + 66 + 64));
    for request in session.ready().unwrap().into_iter().rev() {
        session.submit(sign(request)).unwrap();
    }
    let request = session.ready().unwrap().remove(0);
    assert!(matches!(&request.message, SigningMessage::Direct { bytes } if bytes.len() == 301));
    session.submit(sign(request)).unwrap();
    session.finish().unwrap();
}

#[test]
fn ranges_follow_fixed_writers_moved_by_an_earlier_seal() {
    let f = fixture(64, Some(160));
    let prep = prepare(&f);
    let start = |minimum, length| {
        let wallet = group(
            &f,
            0,
            Profile::ResolvedFields {
                personalization: [5; 16],
                fields: vec![Field::WitnessRange { range: WitnessRange { slot: 1, offset: 84, length } }],
            },
        );
        let mut first = writer(1);
        first.seal.slot = 1;
        first.seal.offset = 0;
        first.seal.placeholder = 96;
        first.seal.minimum = minimum;
        let mut second = writer(2);
        second.seal.slot = 1;
        second.seal.offset = 96;
        Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![wallet, first, second])
    };
    assert!(start(63, 64).is_err());
    assert!(start(64, 64).is_ok());
    // The second seal starts at byte 116 in the template and byte 84
    // after the first writer shrinks. [84,116) must wait for both.
    let mut session = start(64, 32).unwrap();
    assert_eq!(session.schedule().unwrap().steps[0].predecessors, BTreeSet::from([1, 2]));
    session.submit(sign(session.ready().unwrap().remove(0))).unwrap();
    let pending = session.ready().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].writer, 2);
    let signed = sign(pending[0].clone());
    let expected = hex::encode(blake2b_256(&signed.seal[..32]));
    session.submit(signed).unwrap();
    let request = session.ready().unwrap().remove(0);
    let RequestTranscript::Lock(coverage) = &request.transcript else { panic!() };
    assert_eq!(coverage.updates[0].payload_hash, expected);
    session.submit(sign(request)).unwrap();
    session.finish().unwrap();
}

#[test]
fn witness_range_waits_for_its_actual_writer_and_rejects_self_coverage() {
    let f = fixture(128, None);
    let prep = prepare(&f);
    let make = |offset| {
        group(
            &f,
            0,
            Profile::ResolvedFields {
                personalization: [5; 16],
                fields: vec![Field::WitnessRange { range: WitnessRange { slot: 0, offset, length: 64 } }],
            },
        )
    };
    let raw = f.transaction.data();
    let body = raw.as_reader().witnesses().get(0).unwrap().raw_data();
    let payload = ckb_types::packed::WitnessArgsReader::from_slice(body).unwrap().lock().to_opt().unwrap().raw_data();
    let offset = (payload.as_ptr() as usize - body.as_ptr() as usize) as u32;
    let start = |w| Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![w, writer(1)]);
    assert!(start(make(offset)).is_err());
    let mut dynamic = make(offset + 64);
    dynamic.seal.maximum = 70;
    assert!(start(dynamic).is_err());
    let mut s = start(make(offset + 64)).unwrap();
    let first = s.ready().unwrap();
    assert_eq!(first.len(), 1);
    let signed = sign(first[0].clone());
    let proof = signed.seal.clone();
    s.submit(signed).unwrap();
    let request = s.ready().unwrap().remove(0);
    assert_eq!(request.writer, 0);
    let RequestTranscript::Lock(coverage) = &request.transcript else { unreachable!() };
    assert_eq!(coverage.updates[0].payload_hash, hex::encode(blake2b_256(&proof)));
    s.submit(sign(request)).unwrap();
    s.finish().unwrap();
}

#[test]
fn untagged_plans_and_coverage_records_cannot_be_restored() {
    let (tx, prep) = prepared(None);
    let w = writer(0);
    let mut old = serde_json::to_value(&w).unwrap();
    old["transcript"] = old["transcript"]["value"].take();
    assert!(serde_json::from_value::<Writer>(old).is_err());
    let first = Session::new(&POLICY, &prep, &tx, vec![w]).unwrap().ready().unwrap().remove(0);
    let mut prior = serde_json::to_value(sign(first)).unwrap();
    prior["request"]["transcript"] = prior["request"]["transcript"]["value"].take();
    assert!(serde_json::from_value::<Response>(prior).is_err());

    let f = fixture(64, None);
    let prep = prepare(&f);
    let lock = group(&f, 0, Profile::ResolvedGroup { personalization: [3; 16] });
    let session = Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![lock]).unwrap();
    let mut record = serde_json::to_value(sign(session.ready().unwrap().remove(0))).unwrap();
    record["request"]["transcript"]["value"]["updates"][0]["source"]["approved"] = true.into();
    assert!(serde_json::from_value::<Response>(record).is_err());
}
