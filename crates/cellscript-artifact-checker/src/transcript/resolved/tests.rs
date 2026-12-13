// SPDX-License-Identifier: MIT
use super::*;

fn table(parts: &[&[u8]]) -> Vec<u8> {
    let mut wire = vec![0; 4 * (parts.len() + 1)];
    for (i, part) in parts.iter().enumerate() {
        let offset = (wire.len() as u32).to_le_bytes();
        wire[4 * i + 4..4 * i + 8].copy_from_slice(&offset);
        wire.extend_from_slice(part);
    }
    let total = (wire.len() as u32).to_le_bytes();
    wire[..4].copy_from_slice(&total);
    wire
}

fn bytes(value: &[u8]) -> Vec<u8> {
    let mut wire = (value.len() as u32).to_le_bytes().to_vec();
    wire.extend_from_slice(value);
    wire
}

fn input() -> (Vec<u8>, Vec<u8>, [u8; 32]) {
    let lock = table(&[&[1; 32], &[4], &bytes(&[2; 20])]);
    let cell = table(&[&[3; 8], &lock, &[]]);
    let mut inputs = 1u32.to_le_bytes().to_vec();
    inputs.extend_from_slice(&[0; 8]);
    inputs.extend_from_slice(&[4; 36]);
    let raw = table(&[&[0; 4], &[0; 4], &[0; 4], &inputs, &table(&[&cell]), &table(&[&bytes(&[])])]);
    (raw, cell, ckb_blake2b256(&lock))
}

#[test]
fn resolved_message_includes_every_frame_in_order_and_repeated_bytes() {
    let (raw, cell, owner) = input();
    let data = [8; 129];
    let observed = [SuppliedInputCell { out_point: [4; 36], output: &cell, data: &data }];
    let packed = table(&[&raw, &table(&[&bytes(b"seal"), &bytes(b"abc"), &bytes(b"")])]);
    let personalization = *b"test-domain-1234";
    let profile = Profile::ResolvedInputs { personalization, message: Some(WitnessRange { slot: 1, offset: 1, length: 2 }) };
    let result = review(&packed, &observed, owner, profile.clone()).unwrap();
    let mut expected = b"bc".to_vec();
    expected.extend_from_slice(&ckb_blake2b256(&raw));
    expected.extend_from_slice(&cell);
    expected.extend_from_slice(&bytes(&data));
    expected.extend_from_slice(&bytes(b"abc"));
    expected.extend_from_slice(&bytes(b""));
    assert_eq!(
        result.digest.as_slice(),
        blake2b_simd::Params::new().hash_length(32).personal(&personalization).hash(&expected).as_bytes()
    );
    assert_eq!(result.coverage.updates.len(), 6);
    assert_eq!(result.coverage.omitted_slots, [0]);
    let alternate =
        Profile::ResolvedInputs { personalization: [9; 16], message: Some(WitnessRange { slot: 1, offset: 1, length: 2 }) };
    let other = review(&packed, &observed, owner, alternate).unwrap();
    assert_ne!(result.digest, other.digest);
    assert_ne!(result.descriptor, other.descriptor);
    assert!(review(&packed, &observed, owner, Profile::SecpSighash {}).is_err());
    assert!(review(&table(&[&raw, &table(&[])]), &observed, owner, profile).is_err());
}

#[test]
fn normalized_head_preserves_field_presence_and_refuses_malformed_frames() {
    let (raw, cell, owner) = input();
    let observed = [SuppliedInputCell { out_point: [4; 36], output: &cell, data: &[] }];
    let inspect = |lock: &[u8], extra: &[u8]| {
        let head = table(&[lock, extra, &[]]);
        let packed = table(&[&raw, &table(&[&bytes(&head)])]);
        review(&packed, &observed, owner, Profile::SecpSighash {})
    };
    let lock = bytes(&[9; 65]);
    let absent = inspect(&lock, &[]).unwrap();
    let empty = inspect(&lock, &bytes(&[])).unwrap();
    assert_ne!(absent.digest, empty.digest);
    assert_ne!(absent.descriptor, empty.descriptor);
    let blank = table(&[&bytes(&[0; 65]), &bytes(&[]), &[]]);
    assert_eq!(empty.coverage.updates[1].payload_hash, hex_encode(&ckb_blake2b256(&blank)));
    assert!(inspect(&lock, &[1, 0, 0, 0]).is_err());
    assert!(inspect(&[], &[]).is_err());
    assert!(inspect(&bytes(&[]), &[]).is_err());
    let oversized = vec![0u8; MAX_BYTES + 1];
    assert!(review(&oversized, &observed, owner, Profile::SecpSighash {}).is_err());
    assert!(serde_json::from_str::<Profile>(r#"{"kind":"secp-sighash","normalize":false}"#).is_err());
}

#[test]
fn resolved_group_preserves_both_layers_of_type_field_framing_and_omits_the_lock() {
    let (raw, cell, owner) = input();
    let observed = [SuppliedInputCell { out_point: [4; 36], output: &cell, data: b"resolved" }];
    let personalization = *b"test-domain-1234";
    let profile = Profile::ResolvedGroup { personalization };
    let inspect = |lock: &[u8], input: &[u8], output: &[u8]| {
        let head = table(&[lock, input, output]);
        let packed = table(&[&raw, &table(&[&bytes(&head), &bytes(b"extra")])]);
        review(&packed, &observed, owner, profile.clone())
    };
    let input = bytes(b"batch");
    let empty = bytes(b"");
    let signed = inspect(&bytes(&[1; 15_848]), &input, &empty).unwrap();
    let unsigned = inspect(&[], &input, &empty).unwrap();
    let absent = inspect(&[], &input, &[]).unwrap();
    assert_eq!(signed.digest, unsigned.digest);
    assert_eq!(signed.descriptor, unsigned.descriptor);
    assert_ne!(signed.packed_hash, unsigned.packed_hash);
    assert_ne!(absent.digest, unsigned.digest);
    assert_ne!(absent.descriptor, unsigned.descriptor);
    let mut expected = ckb_blake2b256(&raw).to_vec();
    expected.extend_from_slice(&cell);
    for field in [b"resolved".as_slice(), &input, &empty, b"extra"] {
        expected.extend_from_slice(&bytes(field));
    }
    assert_eq!(
        signed.digest.as_slice(),
        blake2b_simd::Params::new().hash_length(32).personal(&personalization).hash(&expected).as_bytes()
    );
    let fields = &signed.coverage.updates;
    assert_eq!(fields[3].source, Source::InputType { slot: 0 });
    assert_eq!(fields[4].source, Source::OutputType { slot: 0 });
    assert_eq!((fields[3].bytes, fields[4].bytes), (9, 4));
    assert_eq!(absent.coverage.updates[4].bytes, 0);
    assert!(signed.coverage.omitted_slots.is_empty());
    let malformed = [1, 0, 0, 0];
    assert!(inspect(&malformed, &input, &empty).is_err());
    assert!(inspect(&[], &malformed, &empty).is_err());
    assert!(inspect(&[], &input, &malformed).is_err());
}

// Two disjoint owners. Extending the first transaction shifts the first
// message from an extra to an input-aligned slot without changing its bytes.
#[test]
fn segment_tracks_resolved_data_and_explicit_counts_across_an_extension() {
    let (raw, cell, owner) = input();
    let second_lock = table(&[&[5; 32], &[4], &bytes(&[6; 20])]);
    let second = table(&[&[7; 8], &second_lock, &[]]);
    let observed = [
        SuppliedInputCell { out_point: [4; 36], output: &cell, data: b"first" },
        SuppliedInputCell { out_point: [9; 36], output: &second, data: b"second" },
    ];
    let raw_fields = molecule::fields(&raw, 6).unwrap();
    let first = &raw_fields[3][4..];
    let next = [&[2u8; 8][..], &[9u8; 36]].concat();
    let mut inputs = 2u32.to_le_bytes().to_vec();
    inputs.extend_from_slice(first);
    inputs.extend_from_slice(&next);
    let dep = [&[3u8; 36][..], &[1]].concat();
    let headers = [&1u32.to_le_bytes()[..], &[8u8; 32]].concat();
    let deps = [&1u32.to_le_bytes()[..], dep.as_slice()].concat();
    let prefix_raw = table(&[&[0; 4], &deps, &headers, raw_fields[3], raw_fields[4], raw_fields[5]]);
    let prefix = table(&[&prefix_raw, &table(&[&bytes(b"header"), &bytes(b"abcS")])]);
    let extended = |second_data: &[u8], slot: &[u8]| {
        let outputs = table(&[&cell, &second]);
        let data = table(&[&bytes(b""), &bytes(second_data)]);
        let raw = table(&[&[0; 4], &deps, &headers, &inputs, &outputs, &data]);
        table(&[&raw, &table(&[&bytes(b"header"), &bytes(slot), &bytes(b"xyzT")])])
    };
    let full = extended(b"out", b"abcS");
    let one = IndexRange { start: 0, count: 1 };
    let range = Segment { inputs: one, outputs: one, cell_deps: one, header_deps: one };
    let domain = *b"test-domain-1234";
    let select = |slot, segment| Profile::ResolvedSegment {
        personalization: domain,
        message: WitnessRange { slot, offset: 0, length: 3 },
        segment,
    };
    let original = review(&prefix, &observed[..1], owner, select(1, range)).unwrap();
    let extension = review_segment_extension(&prefix, &observed[..1], &full, &observed, owner, select(1, range)).unwrap();
    assert_eq!(extension.prior, original);
    let retained = extension.extended;
    assert!(review_segment_extension(&prefix, &observed[..1], &prefix, &observed[..1], owner, select(1, range)).is_err());
    assert!(review_segment_extension(&prefix, &observed[..1], &full, &observed, owner, Profile::SecpSighash {}).is_err());
    let count = &1u32.to_le_bytes()[..];
    let preimage =
        [b"abc".as_slice(), count, first, &cell, &bytes(b"first"), count, &cell, &bytes(b""), count, &dep, count, &[8; 32]].concat();
    let digest = |data: &[u8]| blake2b_simd::Params::new().hash_length(32).personal(&domain).hash(data);
    assert_eq!(original.digest.as_slice(), digest(&preimage).as_bytes());
    assert_eq!(original.digest, retained.digest);
    assert_eq!(original.coverage.updates, retained.coverage.updates);
    assert_eq!(original.coverage.omitted_slots, [0]);
    assert_eq!(retained.coverage.omitted_slots, [0, 2]);
    assert_ne!(original.descriptor, retained.descriptor);
    assert_ne!(original.packed_hash, retained.packed_hash);
    let later = IndexRange { start: 1, count: 1 };
    let empty = IndexRange { start: 1, count: 0 };
    let tail = Segment { inputs: later, outputs: later, cell_deps: empty, header_deps: empty };
    let other = ckb_blake2b256(&second_lock);
    let second_review = review(&full, &observed, other, select(2, tail)).unwrap();
    let expected = [b"xyz".as_slice(), count, &next, &second, &bytes(b"second"), count, &second, &bytes(b"out"), &[0; 8]].concat();
    assert_eq!(second_review.digest.as_slice(), digest(&expected).as_bytes());
    let changed = extended(b"changed", b"abcX");
    assert_ne!(review(&changed, &observed, other, select(2, tail)).unwrap().digest, second_review.digest);
    let unchanged = review(&changed, &observed, owner, select(1, range)).unwrap();
    assert_eq!(unchanged.digest, retained.digest);
    // The changed seal lies outside the signed message. Digest equality
    // must not authorize replacing any byte of the retained witness.
    assert!(review_segment_extension(&prefix, &observed[..1], &changed, &observed, owner, select(1, range)).is_err());
    assert_ne!(unchanged.packed_hash, retained.packed_hash);
    let altered = [SuppliedInputCell { data: b"other", ..observed[0] }, SuppliedInputCell { ..observed[1] }];
    assert!(review_segment_extension(&prefix, &observed[..1], &full, &altered, owner, select(1, range)).is_err());
    let same_owner = [SuppliedInputCell { ..observed[0] }, SuppliedInputCell { output: &cell, ..observed[1] }];
    assert!(review(&full, &same_owner, owner, select(1, range)).is_err());
    // Even a field omitted by the chosen segment remains fixed in an extension.
    let without_deps = select(1, Segment { cell_deps: empty, ..range });
    let mut modified = full.clone();
    let start = modified.windows(dep.len()).position(|bytes| bytes == dep).unwrap();
    modified[start] ^= 1;
    let prior = review(&prefix, &observed[..1], owner, without_deps.clone()).unwrap();
    let updated = review(&modified, &observed, owner, without_deps.clone()).unwrap();
    assert_eq!(prior.digest, updated.digest);
    assert!(review_segment_extension(&prefix, &observed[..1], &modified, &observed, owner, without_deps).is_err());
    assert_ne!(review(&extended(b"out", b"aBcS"), &observed, owner, select(1, range)).unwrap().digest, retained.digest);
    assert!(review(&full, &observed, owner, select(2, tail)).is_err());
    assert!(review(&full, &observed, other, select(1, range)).is_err());
    let bad = IndexRange { start: u32::MAX, count: 1 };
    for invalid in [
        Segment { inputs: bad, ..range },
        Segment { outputs: IndexRange { start: 3, count: 0 }, ..range },
        Segment { cell_deps: later, ..range },
        Segment { header_deps: later, ..range },
    ] {
        assert!(review(&full, &observed, owner, select(1, invalid)).is_err());
    }
}

#[test]
fn ordered_fields_rebuild_the_inner_table_and_bound_repeated_reads() {
    let (raw, cell, owner) = input();
    let observed = [SuppliedInputCell { out_point: [4; 36], output: &cell, data: b"observed" }];
    let parts = molecule::fields(&raw, 6).unwrap();
    let first = [1; 37];
    let second = [0; 37];
    let deps = [2u32.to_le_bytes().as_slice(), &first, &second].concat();
    let headers = [1u32.to_le_bytes().as_slice(), &[19; 32]].concat();
    let make = |deps: &[u8], headers: &[u8]| table(&[parts[0], deps, headers, parts[3], parts[4], parts[5]]);
    let inspect = |raw: &[u8], witness: &[u8], fields| {
        let profile = Profile::ResolvedFields { personalization: *b"ckb-default-hash", fields };
        review(&table(&[raw, &table(&[&bytes(witness)])]), &observed, owner, profile)
    };
    let projected = Field::RawWithoutCellDeps {};
    let clean = make(&[0; 4], &headers);
    let expected = inspect(&clean, b"first", vec![projected]).unwrap();
    let signed = inspect(&make(&deps, &headers), b"second", vec![projected]).unwrap();
    assert_eq!(expected.digest, ckb_blake2b256(&clean));
    assert_eq!(expected.digest, signed.digest);
    assert_eq!(expected.descriptor, signed.descriptor);
    assert_ne!(expected.packed_hash, signed.packed_hash);
    assert_ne!(inspect(&raw, b"first", vec![projected]).unwrap().digest, signed.digest);
    assert_eq!(signed.coverage.omitted_slots, [0]);
    assert_eq!(signed.coverage.updates[0].bytes, clean.len());

    let witness = Field::WitnessRange { range: WitnessRange { slot: 0, offset: 1, length: 2 } };
    let reads =
        vec![Field::Output { index: 0 }, Field::OutputData { index: 0 }, Field::LockArgs { offset: 18, length: 2 }, witness, witness];
    let traced = inspect(&raw, b"abcd", reads).unwrap();
    assert!(traced.coverage.omitted_slots.is_empty());
    assert_eq!(traced.digest, ckb_blake2b256(&[cell.as_slice(), &0u32.to_le_bytes(), &[2, 2], b"bcbc"].concat()));
    for bad in [
        vec![],
        vec![projected; 33],
        vec![Field::Output { index: 1 }],
        vec![Field::OutputData { index: 1 }],
        vec![Field::LockArgs { offset: 19, length: 2 }],
        vec![Field::LockArgs { offset: u32::MAX, length: 1 }],
        vec![Field::WitnessRange { range: WitnessRange { slot: 1, offset: 0, length: 0 } }],
        vec![witness],
    ] {
        assert!(inspect(&raw, b"ab", bad).is_err());
    }
    let big = Field::WitnessRange { range: WitnessRange { slot: 0, offset: 0, length: 524289 } };
    assert!(inspect(&raw, &vec![0; 524289], vec![big; 32]).is_err());
    assert!(serde_json::from_str::<Field>(r#"{"kind":"raw-without-cell-deps","index":0}"#).is_err());
}

#[test]
fn typed_read_stream_compares_every_framing_byte_and_domain_length() {
    use crate::transcript::{
        message::{Frame as Format, Part},
        Span,
    };
    let (raw, cell, owner) = input();
    let observed = [SuppliedInputCell { out_point: [4; 36], output: &cell, data: &[] }];
    let packed = table(&[&raw, &table(&[&bytes(b"seal"), &bytes(b"abc"), &bytes(b"")])]);
    let mut personalization = [0; 16];
    personalization[..4].copy_from_slice(b"test");
    let profile = Profile::ResolvedInputs { personalization, message: None };
    let start = u32::try_from(packed.len() - 7).unwrap();
    let prefix = [ckb_blake2b256(&raw).as_slice(), &cell, &[0; 4]].concat();
    let mut input = SigningTranscript {
        mode: Mode::Blake2b256 { personalization: personalization.to_vec() },
        prefix,
        suffix: vec![],
        parts: vec![
            Part { span: Span { offset: start, length: 3 }, frame: Format::U32Le },
            Part { span: Span { offset: start + 3, length: 0 }, frame: Format::U32Le },
        ],
    };
    let check = |input: &SigningTranscript| review_inner(&packed, &observed, owner, profile.clone(), Some(input));
    let expected = review(&packed, &observed, owner, profile.clone()).unwrap();
    assert_eq!(check(&input).unwrap(), expected);
    let mut short_domain = input.clone();
    short_domain.mode = Mode::Blake2b256 { personalization: b"test".to_vec() };
    assert_eq!(short_domain.evaluate(&packed).unwrap().digest().unwrap(), expected.digest);
    assert!(check(&short_domain).is_err());
    input.parts[1].frame = Format::Raw;
    assert!(check(&input).is_err());
    input.suffix = vec![0; 4];
    assert_eq!(check(&input).unwrap(), expected);
    input.suffix.push(0);
    assert!(check(&input).is_err());
    input.suffix.pop();
    input.parts[0].frame = Format::U64Le;
    assert!(check(&input).is_err());
    input.parts[0].frame = Format::U32Le;
    input.prefix[32] ^= 1;
    assert!(check(&input).is_err());
    input.mode = Mode::Direct {};
    assert!(check(&input).is_err());
}
