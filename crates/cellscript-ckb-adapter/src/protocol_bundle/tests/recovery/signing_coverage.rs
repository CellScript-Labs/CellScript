// SPDX-License-Identifier: MIT
//! Synthetic resolution with independent SDK and explicit-byte oracles.
use super::*;
use crate::signing::coverage::{review, Frame, Profile, Source, WitnessRange};
use cellscript_artifact_checker::{code_origin::SuppliedInputCell, transcript::resolved};
use ckb_sdk::{unlock::generate_message, ScriptGroup};

fn fixture() -> Fixture {
    Fixture::with_witnesses(51, 900, 100, 1_000_000_000, false, 70_000_000_000, |report| {
        let lock = [7u8; 65];
        let slot = &mut report["bundle"]["transaction"]["witnesses"][0];
        slot["lock_bytes"] = format!("0x{}", hex::encode(lock)).into();
        slot["lock"] = hash_hex(&lock).into();
        append_raw_slot(report, b"intent");
    })
}

fn snapshot(cell: &ProtocolBundleLiveCellObservation) -> SuppliedInputCell<'_> {
    SuppliedInputCell { out_point: cell.out_point.as_slice().try_into().unwrap(), output: cell.output.as_slice(), data: &cell.data }
}

#[test]
fn both_profiles_bind_the_same_extra_with_distinct_frames() {
    let f = fixture();
    let tx = &f.transaction;
    let cell = &f.cells[0];
    let owner = blake2b_256(cell.output.lock().as_slice());
    let standard = review(tx, &f.materialization, &f.cells, owner, Profile::SecpSighash {}).unwrap();
    let mut group = ScriptGroup::from_lock_script(&cell.output.lock());
    group.input_indices = vec![0];
    let wallet = generate_message(tx, &group, Bytes::from(vec![0; 65])).unwrap();
    assert_eq!(standard.message.digest.as_slice(), wallet.as_ref());
    let updates = &standard.message.coverage.updates;
    assert_eq!(updates.len(), 3);
    assert_eq!(updates[1].source, Source::GroupHead { slot: 0, zero_offset: 20, zero_bytes: 65 });
    assert_eq!(updates[2].source, Source::Extra { slot: 1 });
    assert_eq!(updates[2].frame, Frame::U64Le);

    let profile = Profile::ResolvedInputs { personalization: *b"ckb-default-hash", message: None };
    let all = review(tx, &f.materialization, &f.cells, owner, profile.clone()).unwrap();
    let mut preimage = tx.hash().as_slice().to_vec();
    preimage.extend_from_slice(cell.output.as_slice());
    preimage.extend_from_slice(cell.data.pack().as_slice());
    preimage.extend_from_slice(tx.witnesses().get(1).unwrap().as_slice());
    assert_eq!(all.message.digest, blake2b_256(&preimage));
    assert_ne!(standard.message.digest, all.message.digest);
    assert_eq!(all.message.coverage.omitted_slots, [0]);
    assert_eq!(all.message.coverage.updates[3].frame, Frame::U32Le);
    assert_eq!(all.message.coverage.updates[3].payload_hash, updates[2].payload_hash);
    let mut changed = f.materialization.clone();
    changed.artifact_assurance = "another-assurance";
    let different = review(tx, &changed, &f.cells, owner, profile).unwrap();
    assert_eq!(all.message, different.message);
    assert_ne!(all.binding, different.binding);
}

#[test]
fn normalized_seal_does_not_freeze_the_whole_transaction() {
    let f = fixture();
    let tx = &f.transaction;
    let owner = blake2b_256(f.cells[0].output.lock().as_slice());
    let mut group = ScriptGroup::from_lock_script(&f.cells[0].output.lock());
    group.input_indices = vec![0, 2];
    let mut w = tx.witnesses().into_iter().collect::<Vec<_>>();
    let mut inputs = tx.inputs().into_iter().collect::<Vec<_>>();
    let mut cells = f.cells.clone();
    for i in 1..=2 {
        let mut cell = f.cells[0].clone();
        cell.out_point = cell.out_point.as_builder().index(i as u32).build();
        if i == 1 {
            cell.output = cell.output.as_builder().lock(Script::default()).build();
        }
        inputs.push(CellInput::new_builder().previous_output(cell.out_point.clone()).build());
        cells.push(cell);
    }
    let data = cells.iter().map(snapshot).collect::<Vec<_>>();
    let build = |w: Vec<_>| tx.as_advanced_builder().set_inputs(inputs.clone()).set_witnesses(w).build();
    let replay = |tx: &TransactionView| {
        let trace = resolved::review(tx.data().as_slice(), &data, owner, Profile::SecpSighash {}).unwrap();
        assert_eq!(trace.digest.as_slice(), generate_message(tx, &group, Bytes::from(vec![0; 65])).unwrap().as_ref());
        assert_eq!(trace.coverage.omitted_slots, [1]);
        assert_eq!(trace.coverage.group_inputs, [0, 2]);
        trace
    };
    let missing = replay(&build(w.clone()));
    assert_eq!(missing.coverage.absent_group_slots, [2]);
    w.push(Bytes::new().pack());
    let empty = replay(&build(w.clone()));
    assert!(empty.coverage.absent_group_slots.is_empty());
    assert_ne!(empty.digest, missing.digest);
    w.push(Bytes::from_static(b"extra").pack());
    w.push(Bytes::new().pack());
    let original = replay(&build(w.clone()));
    assert_ne!(original.digest, empty.digest);
    let resolved_group = |w: &[ckb_types::packed::Bytes]| {
        let profile = Profile::ResolvedGroup { personalization: *b"ckb-default-hash" };
        resolved::review(build(w.to_vec()).data().as_slice(), &data, owner, profile).unwrap()
    };
    let trace = resolved_group(&w);
    assert_eq!(trace.coverage.group_inputs, [0, 2]);
    assert_eq!(trace.coverage.omitted_slots, [1]);
    assert_eq!(trace.coverage.updates[9].source, Source::GroupWitness { slot: 2 });
    assert_eq!(trace.coverage.updates[9].frame, Frame::U32Le);
    assert_ne!(trace.digest, original.digest);
    let mut other = w.clone();
    other[1] = Bytes::from_static(b"another group").pack();
    assert_eq!(trace.digest, resolved_group(&other).digest);
    other[2] = Bytes::from_static(b"continuation").pack();
    assert_ne!(trace.digest, resolved_group(&other).digest);
    other.truncate(2);
    let missing = resolved_group(&other);
    assert_eq!(missing.coverage.absent_group_slots, [2]);
    other.push(Bytes::new().pack());
    assert_ne!(missing.digest, resolved_group(&other).digest);
    let args = WitnessArgs::from_slice(&w[0].raw_data()).unwrap();
    w[0] = args.as_builder().lock(Some(Bytes::from(vec![8; 65])).pack()).build().as_bytes().pack();
    let replaced = replay(&build(w.clone()));
    assert_eq!(original.digest, replaced.digest);
    assert_eq!(original.descriptor, replaced.descriptor);
    assert_ne!(original.packed_hash, replaced.packed_hash);
    w[1] = Bytes::from_static(b"not covered").pack();
    assert_eq!(original.digest, replay(&build(w.clone())).digest);
    w.swap(3, 4);
    assert_ne!(original.digest, replay(&build(w.clone())).digest);
    assert_ne!(trace.digest, resolved_group(&w).digest);
    let mut wrong = data;
    wrong.swap(1, 2);
    assert!(resolved::review(build(w).data().as_slice(), &wrong, owner, Profile::SecpSighash {}).is_err());
}

#[test]
fn checked_message_ranges_preserve_empty_and_reject_truncation_and_stale_observations() {
    let f = fixture();
    let tx = &f.transaction;
    let owner = blake2b_256(f.cells[0].output.lock().as_slice());
    let replay = |message| {
        review(tx, &f.materialization, &f.cells, owner, Profile::ResolvedInputs { personalization: *b"ckb-default-hash", message })
    };
    let range = |slot, offset, length| Some(WitnessRange { slot, offset, length });
    let bare = replay(None).unwrap().message;
    let empty = replay(range(1, 6, 0)).unwrap().message;
    assert_eq!(empty.digest, bare.digest);
    assert_ne!(empty.descriptor, bare.descriptor);
    let prefix = replay(range(1, 1, 3)).unwrap().message;
    assert_eq!(prefix.coverage.updates[0].payload_hash, hex::encode(blake2b_256(b"nte")));
    assert_ne!(prefix.digest, bare.digest);
    for bad in [range(1, 6, 1), range(2, 0, 0), range(1, u32::MAX, 1)] {
        assert!(replay(bad).is_err());
    }
    let profile = Profile::SecpSighash {};
    assert!(review(tx, &f.materialization, &f.cells, [0; 32], profile.clone()).is_err());
    assert!(review(tx, &f.materialization, &[], owner, profile.clone()).is_err());
    let mut cells = f.cells.clone();
    cells[0].data = Bytes::new();
    assert!(review(tx, &f.materialization, &cells, owner, profile.clone()).is_err());
    cells[0].out_point = OutPoint::default();
    assert!(review(tx, &f.materialization, &cells, owner, profile.clone()).is_err());
    let packed = tx.data();
    let supplied = [snapshot(&f.cells[0])];
    for length in 0..packed.as_slice().len() {
        assert!(resolved::review(&packed.as_slice()[..length], &supplied, owner, profile.clone()).is_err());
    }
    for count in [0, 64, 66] {
        let w = WitnessArgs::new_builder().lock(Some(Bytes::from(vec![0; count])).pack()).build();
        let changed = tx.as_advanced_builder().set_witnesses(vec![w.as_bytes().pack()]).build();
        assert!(resolved::review(changed.data().as_slice(), &supplied, owner, profile.clone()).is_err());
        assert!(review(&changed, &f.materialization, &f.cells, owner, profile.clone()).is_err());
    }
}

#[test]
fn counted_segment_binds_observations_and_output_serialization() {
    use crate::signing::coverage::{Column, IndexRange, Segment};
    let f = fixture();
    let tx = &f.transaction;
    let cell = &f.cells[0];
    let owner = blake2b_256(cell.output.lock().as_slice());
    let one = IndexRange { start: 0, count: 1 };
    let empty = IndexRange { start: 0, count: 0 };
    let profile = Profile::ResolvedSegment {
        personalization: *b"ckb-default-hash",
        message: WitnessRange { slot: 1, offset: 0, length: 6 },
        segment: Segment { inputs: one, outputs: one, cell_deps: empty, header_deps: empty },
    };
    let checked = review(tx, &f.materialization, &f.cells, owner, profile.clone()).unwrap();
    let mut preimage = b"intent".to_vec();
    preimage.extend_from_slice(&1u32.to_le_bytes());
    preimage.extend_from_slice(tx.inputs().get(0).unwrap().as_slice());
    preimage.extend_from_slice(cell.output.as_slice());
    preimage.extend_from_slice(cell.data.pack().as_slice());
    preimage.extend_from_slice(&1u32.to_le_bytes());
    preimage.extend_from_slice(tx.outputs().get(0).unwrap().as_slice());
    preimage.extend_from_slice(tx.outputs_data().get(0).unwrap().as_slice());
    preimage.extend_from_slice(&[0; 8]);
    assert_eq!(checked.message.digest, blake2b_256(&preimage));
    assert_eq!(checked.message.coverage.omitted_slots, [0]);
    let updates = &checked.message.coverage.updates;
    assert_eq!(updates[1].source, Source::Count { column: Column::Inputs });
    assert_eq!(updates[7].source, Source::OutputData { index: 0 });
    assert_eq!(updates[7].frame, Frame::U32Le);
    let mut changed = f.cells.clone();
    changed[0].data = Bytes::from_static(b"other");
    assert!(review(tx, &f.materialization, &changed, owner, profile).is_err());
}

#[test]
fn selected_fields_match_ckb_molecule_reconstruction() {
    use crate::signing::coverage::Field;
    let f = fixture();
    let tx = &f.transaction;
    let owner = blake2b_256(f.cells[0].output.lock().as_slice());
    let raw = tx.data().raw().as_builder().cell_deps(ckb_types::packed::CellDepVec::default()).build();
    let profile = Profile::ResolvedFields {
        personalization: *b"ckb-default-hash",
        fields: vec![Field::RawWithoutCellDeps {}, Field::WitnessRange { range: WitnessRange { slot: 1, offset: 1, length: 3 } }],
    };
    let binding = review(tx, &f.materialization, &f.cells, owner, profile).unwrap();
    let coverage = binding.message.coverage;
    assert_eq!(coverage.updates[0].source, Source::RawWithoutCellDeps {});
    assert_eq!(coverage.updates[0].payload_hash, hex::encode(blake2b_256(raw.as_slice())));
    assert_eq!(coverage.omitted_slots, [0]);
    assert_eq!(binding.message.digest, blake2b_256([raw.as_slice(), b"nte"].concat()));
}

#[test]
fn direct_lock_builder_binds_typed_operation_and_materialized_inputs() {
    use crate::signing::coverage::{Field, LockInput};
    use cellscript_artifact_checker::transcript::{
        message::{Frame as Format, Mode, Part, SigningTranscript},
        Span, PROFILE, RAW_PROFILE,
    };
    let schema = "cellscript-generated-action-builder-v1";
    let raw = serde_json::json!({"kind":"raw-without-cell-deps", "profile":RAW_PROFILE, "entry":"lock:authorize",
        "block":0,"operation":0,"digest":0});
    let packed = serde_json::json!({"kind":"packed", "profile":PROFILE, "entry":"helper:read",
        "block":0,"operation":2,"offsets":1,"lengths":2,"prefix":3,"suffix":4,"digest":5,
        "frames":[],"personalization":{"kind":"ckb-default-hash"},
        "constraints":{"prefix":{"kind":"dynamic"},"suffix":{"kind":"dynamic"},
        "personalization":{"kind":"literal","bytes":b"ckb-default-hash".to_vec()},
        "offsets":{"kind":"dynamic"},"lengths":{"kind":"dynamic"}}});
    let mut manifest = serde_json::json!({"schema":schema, "artifact_hash":hex::encode(blake2b_256(b"recovery-auth-code")),
        "typed_semantics_hash":"3".repeat(64),"interface_hash":"6".repeat(64),"signing_transcripts":[raw,packed]});
    let prepare = |nonce| {
        Fixture::with_witnesses(nonce, 900, 100, 1_000_000_000, false, 70_000_000_000, |report| {
            report["bundle"]["artifacts"][0]["builder_manifest_hash"] = canonical_hash(schema, &manifest).unwrap().into();
            append_raw_slot(report, b"intent");
        })
    };
    let f = prepare(51);
    let other = prepare(52);
    let tx = &f.transaction;
    let ev = &f.materialization;
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let sites = ev.signing_sites(&ev.bundle_hash, "auth", &bytes).unwrap();
    let prep = protocol_bundle_ready_to_sign_evidence(tx, ev, &f.live, &f.dependencies).unwrap();
    assert_eq!(prep.signing_sites(&ev.bundle_hash, "auth", &bytes).unwrap().sites(), sites.sites());
    assert!(sites.packed_type_sites(&prep, [0; 32], [0; 32], [0; 32]).is_err());
    assert!(ev.signing_sites("wrong", "auth", &bytes).is_err());
    assert!(ev.signing_sites(&ev.bundle_hash, "token", &bytes).is_err());
    manifest["signing_transcripts"][0]["kind"] = "packed".into();
    assert!(ev.signing_sites(&ev.bundle_hash, "auth", &serde_json::to_vec(&manifest).unwrap()).is_err());
    let raw = LockInput::RawWithoutCellDeps;
    let reviewed = sites.review_lock(0, tx, ev, &f.cells, raw).unwrap();
    let owner = blake2b_256(f.cells[0].output.lock().as_slice());
    let check = |index| sites.review_lock(index, tx, ev, &f.cells, LockInput::RawWithoutCellDeps);
    assert_eq!(reviewed, check(0).unwrap());
    assert_eq!(reviewed.resolved.message.digest.as_slice(), tx.as_advanced_builder().set_cell_deps(vec![]).build().hash().as_slice());
    assert!(check(1).is_err());
    assert!(check(2).is_err());
    assert!(sites.review_lock(0, &other.transaction, &other.materialization, &other.cells, LockInput::RawWithoutCellDeps).is_err());
    assert!(sites.review_lock(0, tx, ev, &other.cells, LockInput::RawWithoutCellDeps).is_err());
    let start = u32::try_from(tx.data().as_slice().len() - 6).unwrap();
    let mut args = SigningTranscript {
        mode: Mode::Blake2b256 { personalization: b"ckb-default-hash".to_vec() },
        prefix: b"in".to_vec(),
        suffix: b"t".to_vec(),
        parts: vec![Part { span: Span { offset: start + 2, length: 3 }, frame: Format::Raw }],
    };
    let profile = Profile::ResolvedFields {
        personalization: *b"ckb-default-hash",
        fields: vec![
            Field::WitnessRange { range: WitnessRange { slot: 1, offset: 0, length: 4 } },
            Field::WitnessRange { range: WitnessRange { slot: 1, offset: 4, length: 2 } },
        ],
    };
    let gather = |index, arguments: &SigningTranscript| {
        sites.review_lock(index, tx, ev, &f.cells, LockInput::Packed { profile: profile.clone(), arguments })
    };
    let first = gather(1, &args).unwrap();
    assert_eq!(first.resolved, review(tx, ev, &f.cells, owner, profile.clone()).unwrap());
    assert_eq!(first.resolved.message.digest, blake2b_256(b"intent"));
    assert!(gather(0, &args).is_err());
    args.suffix[0] ^= 1;
    assert!(gather(1, &args).is_err());
    args.suffix.clear();
    args.prefix.clear();
    args.parts[0].span = Span { offset: start, length: 6 };
    let second = gather(1, &args).unwrap();
    assert_eq!(first.resolved, second.resolved);
    assert_ne!(first.operation_descriptor, second.operation_descriptor);
    assert_ne!(first.binding, second.binding);
}
