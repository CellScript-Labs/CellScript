use super::cellc_command;
use serde_json::Value;
use std::fs;

#[test]
fn profile_abstractions_never_replaces_a_build_or_its_identity() {
    let mut product = None;
    for mode in ["compiled", "independent"] {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(
            root.join("Cell.toml"),
            r#"[package]
cellscript_version = ">=0.40.0-beta.1"
edition = "2027"
name = "report"
version = "0.1.0"
"#,
        )
        .unwrap();
        fs::write(
            root.join("src/main.cell"),
            "module report; private fn inc(x: u64) -> u64 { x + 1 } pub action verify(witness x: u64) { require inc(x) > x; }",
        )
        .unwrap();
        let run = |args: &[&str]| -> Value {
            let result = cellc_command().current_dir(root).args(args).arg("--json").output().unwrap();
            assert!(result.status.success(), "{args:?}: {}", String::from_utf8_lossy(&result.stderr));
            serde_json::from_slice(&result.stdout).unwrap()
        };
        super::lock_package(root);
        let build = || run(&["build", "--release", "--target", "riscv64-elf", "--artifact-assurance", mode]);
        let first = build();
        assert_eq!(first["cache_hit"], false);
        let normal = run(&["profile", "."]);
        assert!(normal.get("inlining_estimates").is_none());
        let report = || run(&["profile", ".", "--abstractions", "--artifact-assurance", mode, "--entry", "verify"]);
        fs::rename(root.join(".cell/build/cache"), root.join("control-cache")).unwrap();
        let cold = report();
        assert_eq!(cold["observations"]["status"], "unavailable");
        assert_eq!(cold["subject"]["package_lock_hash"], cellscript::package::registry::compute_lockfile_hash(root).unwrap());
        assert_eq!(cold["entries"][0]["call_changes"][0]["reason"], "absent-after-inlining");
        assert_eq!(cold["machine"].is_object(), mode == "independent");
        if mode == "independent" {
            assert!(cold["inlining_estimates"]["sites"][0]["estimate"]["body_words"].is_u64());
        }
        let artifact = root.join(first["artifact"].as_str().unwrap());
        let path = camino::Utf8Path::from_path(&artifact).unwrap();
        let files = || {
            let mut all = vec![
                fs::read(&artifact).unwrap(),
                fs::read(root.join(first["metadata"].as_str().unwrap())).unwrap(),
                fs::read(root.join("Cell.lock")).unwrap(),
            ];
            for sidecar in
                [cellscript::lowering_record_output_path_from_artifact(path), cellscript::source_map_output_path_from_artifact(path)]
            {
                assert_eq!(sidecar.exists(), mode == "independent");
                if sidecar.exists() {
                    all.push(fs::read(sidecar).unwrap());
                }
            }
            all
        };
        let bytes = files();
        if let Some(previous) = product.replace(bytes[0].clone()) {
            assert_eq!(previous, bytes[0]);
        }
        assert_eq!(cold["subject"]["artifact_sha256"], hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes[0])));
        let plan = || run(&["build-plan", "--release", "--target", "riscv64-elf", "--artifact-assurance", mode]);
        let identity = plan()["units"][0]["cache"]["cache_key"].clone();
        assert!(identity.is_string());
        let warm = report();
        assert_eq!(warm, cold);
        assert_eq!(normal, run(&["profile", "."]));
        assert_eq!(identity, plan()["units"][0]["cache"]["cache_key"]);
        assert_eq!(bytes, files());
        let next = build();
        assert_eq!(next["cache_hit"], true);
        assert_eq!(first["build_unit_id"], next["build_unit_id"]);
        assert_eq!(bytes, files());
    }
}

#[test]
fn profile_rejects_unscoped_inputs_and_diagnostic_tuning() {
    for args in [
        &["profile", "--observations", "unused"][..],
        &["profile", "--artifact-assurance", "compiled"],
        &["profile", "--abstractions", "--opt-level", "0"],
        &["profile", "--abstractions", "--disable-inlining"],
        &["profile", "tests/fixtures/bounded_group_input.cell", "--abstractions", "--entry", "unknown"],
    ] {
        let result = cellc_command().args(args).output().unwrap();
        assert!(!result.status.success(), "{args:?}");
    }
}

#[cfg(feature = "profile-vm")]
mod measured {
    use super::*;
    use serde_json::json;

    fn profile(input: &str, args: &[&str]) -> Value {
        let run = cellc_command().arg("profile").arg(input).args(args).arg("--json").output().unwrap();
        assert!(run.status.success(), "{} {}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
        serde_json::from_slice(&run.stdout).unwrap()
    }

    const SCAN: &str = "tests/fixtures/bounded_group_input.cell";
    const MATH: &str = "tests/fixtures/profile_resource_selection.cell";
    const SHARED: &str = "tests/fixtures/profile_shared_leaf.cell";
    const NUMBERS: &str = "x=0,1,2,4,16,17,33,18446744073709551615";

    #[test]
    fn automatic_scan_reconciles_costs_and_separates_failure_positions() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("scan.cell");
        fs::write(&file, fs::read_to_string(SCAN).unwrap().replace("Token, 3", "Token, 16")).unwrap();
        let args = ["--measure", "--entry", "verify", "--artifact-assurance", "independent"];
        let selected = profile(file.to_str().unwrap(), &args);
        assert_eq!(selected, profile(file.to_str().unwrap(), &args));
        assert_eq!(selected["entries"][0]["cycle_estimate"]["value"], 132);
        assert_eq!(selected["entries"][0]["cycle_upper_bound"]["status"], "unavailable");
        assert_eq!(selected["static_stack"]["static_call_chain_stack_bound_bytes"], 7168);
        assert_eq!(selected["observations"]["status"], "measured");
        assert_eq!(selected["deployment"]["status"], "unavailable");
        let rows = selected["observations"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 10);
        for row in rows {
            let n = row["size"].as_u64().unwrap();
            if row["series"] == "scan" {
                assert_eq!(row["exit"], 0);
                assert_eq!(row["group_cycles"], 1381 + 2276 * n);
                assert_eq!(row["group_data_indices"].as_array().unwrap().len() as u64, n + 1);
                assert!(row["transaction_cycles"].as_u64().unwrap() > row["group_cycles"].as_u64().unwrap());
            } else {
                assert_ne!(row["exit"], 0);
                assert!(row["transaction_cycles"].is_null());
            }
            let measured = row["execution"]
                .as_object()
                .unwrap()
                .values()
                .map(|b| b["instruction_cycles"].as_u64().unwrap() + b["syscall_cycles"].as_u64().unwrap())
                .sum::<u64>();
            assert_eq!(measured + row["scheduler_and_loading_cycles"].as_u64().unwrap(), row["group_cycles"]);
            assert_eq!(row["peak_stack_bytes"], 7168);
            assert!(row["touched_guest_page_bytes"].as_u64().unwrap() > 0);
        }
        let groups = selected["growth"]["series"].as_array().unwrap();
        let series = |s: &str| groups.iter().find(|r| r["series"] == s).unwrap();
        let scan = series("scan");
        assert_eq!(scan["sizes"], json!([0, 1, 2, 4, 8, 16]));
        assert_eq!(scan["metrics"]["group_cycles"]["rate"], json!({"delta":2276,"units":1}));
        assert_eq!(scan["metrics"]["peak_stack_bytes"]["shape"], "constant");
        for (name, pos, exit) in [("zero-first", 0, 5), ("zero-last", 15, 5), ("short-last", 15, 4), ("excess", 16, 21)] {
            let path = series(name);
            assert_eq!(path["failure_position"], pos);
            assert_eq!(path["exit"], exit);
            assert_eq!(path["metrics"]["group_cycles"]["shape"], "insufficient-samples");
            assert_eq!(path["metrics"]["transaction_cycles"]["shape"], "unavailable");
        }
    }

    #[test]
    fn release_lowering_eliminates_dominated_operations_and_keeps_mixed_results() {
        let report = profile(MATH, &["--sweep", NUMBERS]);
        let sites = &report["optimization"]["decisions"];
        assert_eq!(sites["selected"], 3);
        assert_eq!(sites["retained"], 1);
        assert_eq!(sites["sites"][1]["candidates"][0]["reason"], "trade-off");
        assert_eq!(sites["sites"][1]["candidates"][0]["delta"], json!([-3, 4, 0, 0]));
        assert!(sites["sites"][1]["selected"].is_null());
        let replay = &report["optimization"]["replay"];
        assert_eq!(replay["outcome"], "dominates");
        assert_eq!(replay["control_typed_semantics_hash"], report["subject"]["typed_semantics_hash"]);
        let rows = report["observations"]["rows"].as_array().unwrap();
        assert_eq!(rows.iter().map(|r| r["exit"].as_i64().unwrap()).collect::<Vec<_>>(), [5, 0, 5, 5, 5, 0, 0, 5]);
        assert_eq!(rows[1]["instruction_counts"]["MUL"], 1);
        assert!(rows[1]["instruction_counts"].get("DIVU").is_none());
        assert!(rows[1]["instruction_counts"].get("REMU").is_none());
        assert_eq!(rows[1]["group_cycles"], 1928);
        assert_eq!(replay["control_observations"]["rows"][1]["group_cycles"], 2010);
        assert_ne!(replay["control_artifact_hash"], report["subject"]["artifact_hash"]);
        let groups = report["growth"]["series"].as_array().unwrap();
        assert_eq!(groups.iter().filter(|s| s["exit"] == 5).count(), 2);
        assert_eq!(groups.iter().find(|s| s["exit"] == 0).unwrap()["sizes"], json!([1, 17, 33]));
        for c in replay["cases"].as_array().unwrap() {
            assert!(c["delta"]["group_cycles"].as_i64().unwrap() < 0);
            assert_eq!(c["delta"]["elf_bytes"], -32);
            assert_eq!(c["delta"]["peak_stack_bytes"], 0);
            assert_eq!(c["delta"]["touched_guest_page_bytes"], 0);
        }
        let regular = profile(MATH, &["--abstractions"]);
        assert_eq!(regular["subject"], report["subject"]);
        assert!(regular["optimization"].get("replay").is_none());
        assert_eq!(regular["optimization"]["decisions"], *sites);
        let compiled = profile(MATH, &["--abstractions", "--artifact-assurance", "compiled"]);
        assert_eq!(compiled["subject"]["artifact_sha256"], report["subject"]["artifact_sha256"]);
        assert_eq!(compiled["optimization"]["decisions"], *sites);
    }

    #[test]
    fn shared_helper_admission_obeys_the_call_budget_and_preserves_rejection() {
        let r = profile(SHARED, &["--sweep", NUMBERS]);
        let replay = &r["optimization"]["replay"];
        assert_eq!(replay["outcome"], "dominates");
        assert_eq!(replay["typed_local_calls"], json!({"control":20,"selected":0}));
        assert_eq!(replay["static_stack_delta_bytes"], -32);
        assert_eq!(r["observations"]["rows"][0]["group_cycles"], 1953);
        assert_eq!(r["observations"]["rows"][7]["exit"], 5);
        for case in replay["cases"].as_array().unwrap() {
            assert_eq!(case["delta"]["elf_bytes"], -160);
            assert!(case["delta"]["group_cycles"].as_i64().unwrap() < 0);
            assert_eq!(case["delta"]["peak_stack_bytes"], -32);
        }
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("case.cell");
        for expression in ["x / 3", "x / 0", "x % 0"] {
            fs::write(&file, fs::read_to_string(SHARED).unwrap().replace("x / 4", expression)).unwrap();
            let original = profile(file.to_str().unwrap(), &["--measure"]);
            assert_eq!(original["entries"][0]["calls"].as_array().unwrap().len(), 20);
            assert_eq!(original["optimization"]["decisions"]["selected"], 0);
            if expression.ends_with('0') {
                assert_ne!(original["observations"]["rows"][0]["exit"], 0);
            }
        }
    }

    #[test]
    fn local_fixtures_supply_only_inputs_and_lock_selection_uses_the_real_abi() {
        let fixture = "tests/fixtures/profile_group_inputs.json";
        let r = profile(SCAN, &["--fixtures", fixture]);
        assert_eq!(r["observations"]["inputs"], "fixture-file");
        assert_eq!(r["observations"]["rows"][3]["exit"], 21);
        assert_eq!(r["growth"]["series"][0]["metrics"]["group_cycles"]["rate"]["delta"], 2276);
        let lock = profile(
            "tests/fixtures/capability_anchor_authorization.cell",
            &["--entry", "lock:authorize", "--sweep", "credential=0,1,42,43"],
        );
        assert_eq!(lock["observations"]["vm_configuration"]["group_role"], "lock");
        assert_eq!(lock["observations"]["rows"][2]["exit"], 0);
        assert_eq!(lock["observations"]["rows"][0]["exit"], 5);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("cases.json");
        let original: Value = serde_json::from_slice(&fs::read(fixture).unwrap()).unwrap();
        for (field, bad) in [
            ("expected_exit", json!(1)),
            ("size", json!(17)),
            ("group_cycles", json!(42)),
            ("inputs", json!([])),
            ("inputs", json!([{"data":"0x1"}])),
            ("axis", json!("bad_axis")),
            ("axis", json!({"witness_value":1})),
        ] {
            let mut mutation = original.clone();
            mutation["cases"][0][field] = bad;
            fs::write(&path, mutation.to_string()).unwrap();
            let run = cellc_command().args(["profile", SCAN, "--fixtures"]).arg(&path).arg("--json").output().unwrap();
            assert!(!run.status.success(), "{field}");
            let failed: Value = serde_json::from_slice(&run.stdout).unwrap();
            assert_eq!(failed["status"], "failed");
            assert!(failed.get("observations").is_none());
        }
        for args in [
            &["--sweep", "x=1,1"][..],
            &["--sweep", "x=1,2,invalid"],
            &["--sweep", "bad=1,2"],
            &["--measure", "--observations", "unused"],
            &["--fixtures", fixture, "--sweep", NUMBERS],
            &["--abstractions", "--measure", "--artifact-assurance", "compiled"],
            &["--measure", "--target", "riscv64-asm"],
        ] {
            assert!(!cellc_command().args(["profile", MATH]).args(args).output().unwrap().status.success(), "{args:?}");
        }
    }
}
