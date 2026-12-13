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
    let result = review(&packed, &observed, owner, profile).unwrap();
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
