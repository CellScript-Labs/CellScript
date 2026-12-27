//! Differential execution for the independent axes of a bounded scan.

use cellscript::{
    abstraction_review::input_scans, compile_path_with_executable_surface_policy, CompileOptions, ExecutableSurfacePolicy,
};
use ckb_testtool::ckb_types::bytes::Bytes;

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;
#[path = "support/abstraction_evidence.rs"]
mod evidence;

#[test]
fn scan_cardinality_is_independent_of_the_declared_maximum() {
    let mut rows = Vec::new();
    for bound in [1usize, 4, 16] {
        let source = include_str!("fixtures/bounded_group_input.cell")
            .replace("BoundedCellSet<Token, 3>", &format!("BoundedCellSet<Token, {bound}>"));
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("scan.cell");
        std::fs::write(&file, &source).unwrap();
        let result = compile_path_with_executable_surface_policy(
            camino::Utf8Path::from_path(&file).unwrap(),
            CompileOptions { target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
            None,
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        let action = &result.metadata.actions[0];
        let scans = input_scans(&action.ckb_runtime_accesses);
        assert_eq!(scans.len(), 1);
        assert_eq!(scans[0].maximum_elements, Some(bound as u64));
        assert_eq!(scans[0].maximum_data_probes, Some(bound as u64 + 1));
        assert_eq!(scans[0].element_bytes, Some(16));
        assert_eq!(action.estimated_cycles, 132);
        for (case, count, expected, probes) in [
            ("one", 1, 0, 2),
            ("empty", 0, 0, 1),
            ("four", 4, 0, 5),
            ("full", 16, 0, 17),
            ("zero-first", 16, 5, 1),
            ("zero-last", 16, 5, 16),
            ("short-last", 16, 4, 16),
            ("excess", 17, 21, 17),
        ] {
            if bound != 16 && count != 1 {
                continue;
            }
            // With no group inputs a funding input supplies capacity and
            // an output carries the executing Type Script.
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), usize::max(count, 1), usize::from(count == 0));
            fixture.current_type_script_input_indices = (0..count).collect();
            for (i, cell) in fixture.inputs.iter_mut().take(count).enumerate() {
                let mut bytes = (i as u64).to_le_bytes().to_vec();
                let zero = case == "zero-first" && i == 0 || case == "zero-last" && i + 1 == count;
                bytes.extend_from_slice(&u64::from(!zero).to_le_bytes());
                if case == "short-last" && i + 1 == count {
                    bytes.pop();
                }
                cell.data = bytes.into();
            }
            let row = evidence::measure(&format!("scan/{bound}/{case}"), &result, &fixture, expected, true);
            assert_eq!(row.group_data_indices, (0..probes).collect::<Vec<_>>(), "{case}");
            assert_eq!(row.group_inputs, fixture.current_type_script_input_indices);
            assert_eq!(row.group_outputs.len(), usize::from(count == 0));
            rows.push(row);
        }
    }
    let samples = evidence::publish("scans", rows);
    reject_mutations(&samples);
}

fn reject_mutations(original: &cellscript::abstraction_review::observations::SampleSet) {
    use cellscript::abstraction_review::observations::SampleSet;
    let fail = |mut sample: SampleSet| {
        sample.observations_sha256 = sample.digest();
        assert!(sample.validate().is_err());
    };
    let mut bad = original.clone();
    bad.rows[0].group_cycles += 1;
    assert_eq!(bad.validate(), Err("observation digest mismatch"));
    fail(bad);
    let mut bad = original.clone();
    bad.rows.push(bad.rows[0].clone());
    fail(bad);
    let mut bad = original.clone();
    bad.rows[0].transaction_cycles = None;
    fail(bad);
    let mut bad = original.clone();
    bad.rows.iter_mut().find(|r| r.exit != 0).unwrap().transaction_cycles = Some(99000);
    fail(bad);
    let mut bad = original.clone();
    bad.rows[0].vm_version = 1;
    fail(bad);
    let mut bad = original.clone();
    bad.vm_configuration["tip_number"] = serde_json::json!(10);
    fail(bad);
    let mut bad = original.clone();
    bad.schema.push('2');
    fail(bad);
    let mut bad = original.clone();
    bad.rows = vec![bad.rows[0].clone(); 257];
    fail(bad);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("samples.json");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(4 * 1024 * 1024 + 1).unwrap();
    assert!(SampleSet::load(&path).unwrap_err().to_string().contains("4 MiB"));
    let mut doc = serde_json::to_value(original).unwrap();
    doc["rows"][0]["unexpected"] = true.into();
    std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    assert!(SampleSet::load(&path).is_err());
}
