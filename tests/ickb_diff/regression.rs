// SPDX-License-Identifier: MIT
//! Executable regression evidence has no authority over the production claim.
use super::*;
use std::sync::OnceLock;

const SOURCE: &str = "cae740f44ecd1664331f320bfbfec4c02bce860b";
const BENCHMARK: &str = "9120a799eec0636f863fc11617a6e5f37bae1505";
const FIRST: &str = "0x21a4f7e1795c7710035770af4085c35d667f87046f902b4d07c9e32244470a37";
const REPEAT: &str = "0xf96d82f181500b35137f47f9f64b04a8b3dd9f71eb94a193f8e8c13ad624b966";

fn read(name: &str) -> Vec<u8> {
    let path = matrix_path().parent().unwrap().join("regression-0.40").join(name);
    std::fs::read(&path).unwrap_or_else(|err| panic!("failed to read {path}: {err}"))
}

fn sha256(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(Sha256::digest(bytes)))
}

pub(super) fn matrix() -> &'static Value {
    static MATRIX: OnceLock<Value> = OnceLock::new();
    MATRIX.get_or_init(|| {
        let bytes = read("matrix.json");
        assert_eq!(sha256(&bytes), FIRST, "unreviewed iCKB regression matrix");
        let measured: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(measured["equivalence_status"], "NOT_PROVEN");
        assert_eq!(measured["production_equivalence_claim"], false);
        measured
    })
}

#[test]
fn regression_preserves_the_scenario_inventory_and_cannot_approve_a_claim() {
    let current = matrix();
    assert!(validate_production_equivalence_gate(current).is_err());
    let mut historical = read_matrix();
    let rows = current["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 187);
    let expected = historical["rows"].as_array_mut().unwrap();
    assert_eq!(expected.len(), rows.len());
    let mut errors = Vec::new();
    for (old, row) in expected.iter_mut().zip(rows) {
        let scenario = row["scenario"].as_str().unwrap();
        validate_execution_object(row, scenario, &mut errors);
        for field in [
            "original_ickb_binary_sha256",
            "original_ickb_status",
            "original_ickb_exit_code",
            "original_cycles",
            "cellscript_status",
            "tx_size_bytes",
            "occupied_capacity_shannons",
            "fee_shannons",
            "failure_mode",
        ] {
            assert_eq!(old["execution"][field], row["execution"][field], "{scenario}: {field}");
        }
        old["execution"] = row["execution"].clone();
    }
    assert!(errors.is_empty(), "{errors:#?}");
    finalize_candidate(&mut historical, Some(SOURCE));
    assert_eq!(historical, *current, "scenario labels, expectations or evidence changed");
}

#[test]
fn both_clean_exports_bind_the_same_stable_execution_bytes() {
    let mut receipt: Value = serde_json::from_slice(&read("first.json")).unwrap();
    let repeat: Value = serde_json::from_slice(&read("repeat.json")).unwrap();
    assert_eq!(receipt["schema"], "cellscript-ickb-candidate-provenance-v1");
    assert_eq!(receipt["candidate_matrix_sha256"], FIRST);
    assert_eq!(receipt["inputs"]["cellscript_source_commit"], SOURCE);
    assert_eq!(receipt["inputs"]["benchmark_commit"], BENCHMARK);
    assert_eq!(receipt["inputs"]["baseline_matrix_sha256"], provenance::digest(matrix_path().as_std_path()));
    assert_eq!(receipt["inputs"]["claim_manifest_sha256"], provenance::digest(claim_manifest_path().as_std_path()));
    assert_eq!(receipt["inputs"]["cargo_lock_sha256"], "0xc5a2558a7399dbb0826aa4cd0210398c088f568533a304428d8dbc4d09edf423");
    assert_eq!(receipt["runner_sha256"], "0x19eeabbb9f6540c7822078720676f87326a29069e9a31237949a8ef85bb1741a");
    receipt["candidate_matrix_sha256"] = json!(REPEAT);
    assert_eq!(receipt, repeat);

    // Replay only the changed context pairs. Every other byte must match the second export.
    let mut contexts: BTreeMap<String, Value> = serde_json::from_slice(&read("repeat-contexts.json")).unwrap();
    assert_eq!(contexts.len(), 142);
    let mut repeated = matrix().clone();
    for row in repeated["rows"].as_array_mut().unwrap() {
        let scenario = row["scenario"].as_str().unwrap().to_owned();
        if let Some(hashes) = contexts.remove(&scenario) {
            assert_ne!(row["execution"]["transaction_context_sha256"], hashes);
            row["execution"]["transaction_context_sha256"] = hashes;
        }
        assert_matches(matrix(), &scenario, &row["execution"]);
    }
    assert!(contexts.is_empty());
    let mut bytes = serde_json::to_vec_pretty(&repeated).unwrap();
    bytes.push(b'\n');
    assert_eq!(sha256(&bytes), REPEAT);
}

#[test]
fn current_comparison_rejects_cost_exit_artifact_and_context_shape_drift() {
    let row = &matrix()["rows"][0];
    let scenario = row["scenario"].as_str().unwrap();
    for pointer in [
        "/cellscript_cycles",
        "/cellscript_exit_code",
        "/cellscript_artifact_sha256",
        "/transaction_context_sha256/original",
        "/transaction_context_sha256/cellscript",
    ] {
        let mut changed = row["execution"].clone();
        *changed.pointer_mut(pointer).unwrap() = Value::Null;
        assert!(std::panic::catch_unwind(|| assert_matches(matrix(), scenario, &changed)).is_err(), "{pointer}");
    }
}
