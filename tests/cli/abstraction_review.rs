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
