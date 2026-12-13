// SPDX-License-Identifier: MIT
// Cross-language comparison with a generated SDK that has no packed hash site.
#[test]
fn cellc_generated_builder_resolves_external_lock_messages() {
    use cellscript_artifact_checker::{
        code_origin::SuppliedInputCell,
        transcript::resolved::{review, Field, IndexRange, Profile, Segment, WitnessRange},
    };
    use serde_json::json;

    fn table(parts: &[&[u8]]) -> Vec<u8> {
        let mut bytes = vec![0u8; 4 * (parts.len() + 1)];
        for (i, part) in parts.iter().enumerate() {
            let offset = (bytes.len() as u32).to_le_bytes();
            bytes[4 * i + 4..4 * i + 8].copy_from_slice(&offset);
            bytes.extend_from_slice(part);
        }
        let size = (bytes.len() as u32).to_le_bytes();
        bytes[..4].copy_from_slice(&size);
        bytes
    }
    fn bytes(data: &[u8]) -> Vec<u8> {
        [(data.len() as u32).to_le_bytes().as_slice(), data].concat()
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("reader.cell");
    let sdk = tmp.path().join("sdk");
    std::fs::write(&file, "module observe;\npub action run() -> u64 { return 0; }\n").unwrap();
    let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["gen-builder", "--target", "typescript", "--target-profile", "ckb"])
        .arg(file)
        .arg("--output")
        .arg(&sdk)
        .output()
        .unwrap();
    assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
    let lock = table(&[&[7; 32], &[4], &bytes(&[4; 20])]);
    let other = table(&[&[8; 32], &[1], &bytes(&[])]);
    let selected = table(&[&[6; 8], &lock, &other]);
    let second = table(&[&[5; 8], &other, &[]]);
    let owner = cellscript::ckb_blake2b256(&lock);
    let mut inputs = 3u32.to_le_bytes().to_vec();
    let cells = [
        SuppliedInputCell { out_point: [2; 36], output: &selected, data: &[3; 129] },
        SuppliedInputCell { out_point: [3; 36], output: &second, data: &[] },
        SuppliedInputCell { out_point: [4; 36], output: &selected, data: &[8; 128] },
    ];
    for input in &cells {
        inputs.extend([0; 8]);
        inputs.extend(input.out_point);
    }
    let deps = [1u32.to_le_bytes().as_slice(), &[1; 36], &[1]].concat();
    let headers = [1u32.to_le_bytes().as_slice(), &[5; 32]].concat();
    let raw = table(&[&[0; 4], &deps, &headers, &inputs, &table(&[&second, &selected]), &table(&[&bytes(&[]), &bytes(&[7; 257])])]);
    let head = bytes(&table(&[&bytes(&[9; 65]), &[], &bytes(&[])]));
    let full = table(&[&raw, &table(&[&head, &bytes(&[7; 17]), &bytes(&[]), &bytes(&[8; 130]), &bytes(&[])])]);
    let absent = table(&[&raw, &table(&[&head])]);
    let personalization = *b"ckb-tcob-sighash";
    let range = WitnessRange { slot: 3, offset: 2, length: 127 };
    let one = IndexRange { start: 0, count: 1 };
    let segment = Segment {
        inputs: IndexRange { start: 0, count: 3 },
        outputs: IndexRange { start: 1, count: 1 },
        cell_deps: one,
        header_deps: one,
    };
    let cases: Vec<_> = [
        (&full, Profile::SecpSighash {}),
        (&absent, Profile::SecpSighash {}),
        (&full, Profile::ResolvedInputs { personalization, message: Some(range) }),
        (&full, Profile::ResolvedInputs { personalization, message: None }),
        (&full, Profile::ResolvedInputs { personalization, message: Some(WitnessRange { slot: 1, offset: 17, length: 0 }) }),
        (&full, Profile::ResolvedGroup { personalization }),
        (&absent, Profile::ResolvedGroup { personalization }),
        (&full, Profile::ResolvedFields { personalization, fields: vec![Field::RawWithoutCellDeps {}] }),
        (&absent, Profile::ResolvedFields { personalization, fields: vec![Field::RawWithoutCellDeps {}] }),
        (&full, Profile::ResolvedFields { personalization, fields: vec![
            Field::Output { index: 1 }, Field::OutputData { index: 1 },
            Field::LockArgs { offset: 1, length: 19 }, Field::WitnessRange { range },
            Field::OutputData { index: 0 }, Field::WitnessRange { range },
        ] }),
        (&full, Profile::ResolvedSegment { personalization, message: range, segment }),
    ]
    .into_iter()
    .map(|(packed, profile)| {
        let expected = review(packed, &cells, owner, profile.clone()).unwrap();
        json!({"packed":packed, "profile": profile, "expected":expected})
    })
    .collect();
    let observations: Vec<_> =
        cells.iter().map(|c| json!({"out_point":c.out_point.as_slice(),"output":c.output,"data":c.data})).collect();
    std::fs::write(sdk.join("vectors.json"), serde_json::to_vec(&json!({"cases":cases,"owner":owner,"inputs":observations})).unwrap())
        .unwrap();
    std::fs::write(sdk.join("resolved.mjs"), include_str!("resolved_lock.mjs")).unwrap();
    let output = Command::new("node").current_dir(sdk).args(["--experimental-strip-types", "resolved.mjs"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
