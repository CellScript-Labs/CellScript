// CLI cache behavior; included in the original cli integration target.

#[test]
fn cellc_source_contract_builds_and_plans_keep_separate_cache_entries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("Cell.toml"), "[package]\ncellscript_version = \">=0.33.0-alpha.1\"\nedition = \"2027\"\nname = \"source_contract_cache\"\nversion = \"0.1.0\"\n")
        .unwrap();
    std::fs::write(root.join("src/main.cell"), "module source_contract_cache;\npublic struct Value has copy, drop, store, fixed, serializable, non_linear { amount: u64, }\npublic fn unused(value: u64) -> u64 { value }\npublic action verify(witness value: Value) {  require value.amount == 1; }\n").unwrap();
    let mut elf = None;
    let mut unit_ids = std::collections::BTreeMap::new();
    let mut cache_keys = std::collections::BTreeMap::new();
    // Switching evidence mode refreshes Cell.lock build metadata. The cache
    // correctly binds that lock snapshot and requires a fresh switched build.
    for (source_contracts, cache_hit) in [(false, false), (false, true), (true, false), (true, true), (false, false), (false, true)] {
        let mut command = cellc_command();
        command.current_dir(root).args(["build", "--artifact-assurance", "independent", "--target", "riscv64-elf", "--release", "--json"]);
        if source_contracts {
            command.arg("--source-contracts");
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(summary["cache_hit"], cache_hit, "source_contracts={source_contracts}");
        let artifact = root.join(summary["artifact"].as_str().unwrap());
        let metadata = std::fs::read(root.join(summary["metadata"].as_str().unwrap())).unwrap();
        let parsed: cellscript::CompileMetadata = serde_json::from_slice(&metadata).unwrap();
        assert_eq!(parsed.typed_semantics.nominal_declarations.is_some(), source_contracts);
        assert!(parsed.public_interface.callables.iter().any(|callable| callable.name == "unused"));
        let bytes = std::fs::read(&artifact).unwrap();
        if let Some(previous) = &elf {
            assert_eq!(previous, &bytes);
        } else {
            elf = Some(bytes.clone());
        }
        let artifact = camino::Utf8Path::from_path(&artifact).unwrap();
        let inspection = cellscript_artifact_checker::interface::inspect_bundle(
            &bytes,
            &metadata,
            &std::fs::read(cellscript::lowering_record_output_path_from_artifact(artifact)).unwrap(),
            &std::fs::read(cellscript::source_map_output_path_from_artifact(artifact)).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        assert_eq!(inspection.project_module_contract().is_ok(), source_contracts);
        let mut command = cellc_command();
        command.current_dir(root).args(["build-plan", "--artifact-assurance", "independent", "--target", "riscv64-elf", "--release", "--json"]);
        if source_contracts {
            command.arg("--source-contracts");
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(plan["selection"]["source_contracts"].as_bool().unwrap_or(false), source_contracts);
        let id = plan["units"][0]["id"].clone();
        assert_eq!(summary["build_unit_id"], id);
        assert_eq!(plan["units"][0]["cache"]["status"], "up-to-date");
        let cache_key = plan["units"][0]["cache"]["cache_key"].clone();
        if let Some(previous) = unit_ids.insert(source_contracts, id.clone()) {
            assert_eq!(previous, id);
        }
        if let Some(previous) = cache_keys.insert(source_contracts, cache_key.clone()) {
            assert_eq!(previous, cache_key);
        }
    }
    assert_ne!(unit_ids[&false], unit_ids[&true]);
    assert_ne!(cache_keys[&false], cache_keys[&true]);
}

#[test]
fn cellc_build_separates_compiled_and_independently_checked_output() {
    use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("Cell.toml"), r#"[package]
cellscript_version = ">=0.33.0-alpha.1"
edition = "2027"
name = "assurance_modes"
version = "0.1.0"

[build]
target = "riscv64-elf"
"#).unwrap();
    std::fs::write(root.join("src/main.cell"), r#"
module assurance_modes;
action verify(witness expected: u64) { require expected > 0; }
"#).unwrap();
    lock_package(root);

    let run = |args: &[&str]| cellc_command().current_dir(root).args(args).output().unwrap();
    let build = |extra: &[&str]| {
        let mut args = vec!["build", "--frozen", "--offline", "--json"];
        args.extend_from_slice(extra);
        let result = run(&args);
        assert!(result.status.success(), "{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };

    let compiled = build(&[]);
    assert_eq!(compiled["artifact_assurance"], "not-requested");
    assert!(compiled["lowering_record"].is_null() && compiled["source_map"].is_null());
    let artifact = compiled["artifact"].as_str().unwrap();
    let binary = std::fs::read(root.join(artifact)).unwrap();
    let metadata_path = root.join(compiled["metadata"].as_str().unwrap());
    let compiled_meta: cellscript::CompileMetadata = serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
    assert!(!root.join(format!("{artifact}.lowering.json")).exists());
    let direct = run(&["src/main.cell", "--target", "riscv64-elf", "-o", "direct.elf", "--json"]);
    assert!(direct.status.success(), "{}", String::from_utf8_lossy(&direct.stdout));
    let direct: serde_json::Value = serde_json::from_slice(&direct.stdout).unwrap();
    assert_eq!(direct["artifact_assurance"], "not-requested");
    assert!(direct["lowering_record"].is_null() && direct["source_map"].is_null());
    let direct_advanced = run(&["src/main.cell", "--target", "riscv64-elf", "--artifact-assurance", "independent", "-o", "direct-advanced.elf", "--json"]);
    assert!(direct_advanced.status.success(), "{}", String::from_utf8_lossy(&direct_advanced.stdout));
    assert_eq!(std::fs::read(root.join("direct.elf")).unwrap(), std::fs::read(root.join("direct-advanced.elf")).unwrap());
    let plan = run(&["build-plan", "--offline", "--json"]);
    assert!(plan.status.success());
    let plan: serde_json::Value = serde_json::from_slice(&plan.stdout).unwrap();
    assert_eq!(plan["selection"]["artifact_assurance"], "compiled");
    assert_eq!(plan["units"][0]["id"], compiled["build_unit_id"]);

    let builder = run(&["gen-builder", "--metadata", compiled["metadata"].as_str().unwrap(), "--target", "typescript", "--output", "sdk"]);
    assert!(builder.status.success(), "{}", String::from_utf8_lossy(&builder.stderr));
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("sdk/cellscript-builder-manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["artifact_assurance"], "compiled");
    assert!(manifest["verified_bundle_id"].is_null());

    let advanced = build(&["--artifact-assurance", "independent"]);
    assert_eq!(advanced["artifact_assurance"], "emitted");
    assert_ne!(compiled["build_unit_id"], advanced["build_unit_id"]);
    assert_eq!(binary, std::fs::read(root.join(artifact)).unwrap());
    let advanced_meta: cellscript::CompileMetadata = serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
    assert_eq!(compiled_meta.interface_hash, advanced_meta.interface_hash);
    assert_eq!(compiled_meta.typed_semantics_hash, advanced_meta.typed_semantics_hash);
    assert!(run(&["verify-artifact", artifact, "--json"]).status.success());

    let advanced_elf = std::fs::read(root.join(artifact)).unwrap();
    for (value, expected_status) in [(1, 0), (0, 5)] {
        let payload = compiled_meta.actions[0].entry_witness_args(&[cellscript::EntryWitnessArg::U64(value)]).unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
        let ordinary_run = ckb_script_runner::execute_cellscript_script(&binary, &fixture);
        let advance_run = ckb_script_runner::execute_cellscript_script(&advanced_elf, &fixture);
        assert_eq!(ordinary_run.exit_code, expected_status);
        assert_eq!(ordinary_run.exit_code, advance_run.exit_code);
        assert_eq!(ordinary_run.cycles, advance_run.cycles);
        assert_eq!(ordinary_run.witness_bytes, advance_run.witness_bytes);
        assert_eq!(ordinary_run.transaction_bytes, advance_run.transaction_bytes);
    }

    build(&[]);
    let rejected = run(&["verify-artifact", artifact, "--json"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stdout).contains("built without independent verification evidence"));
    let hash = compiled["artifact_hash"].as_str().unwrap();
    let verification = run(&["verify-artifact", artifact, "--artifact-assurance", "compiled", "--expect-artifact-hash", hash, "--json"]);
    assert!(verification.status.success(), "{}", String::from_utf8_lossy(&verification.stdout));
    let verification: serde_json::Value = serde_json::from_slice(&verification.stdout).unwrap();
    assert_eq!(verification["structural_verification"], "not-requested");
    assert_eq!(verification["expected_hashes_verified"], true);
    assert!(verification["checker_report"].is_null());
    let production = run(&["verify-artifact", artifact, "--artifact-assurance", "compiled", "--production", "--json"]);
    assert!(!production.status.success());
    assert!(String::from_utf8_lossy(&production.stdout).contains("ELF production verification requires independent evidence"));
    let wrong_hash = "00".repeat(32);
    assert!(!run(&["verify-artifact", artifact, "--artifact-assurance", "compiled", "--expect-artifact-hash", &wrong_hash]).status.success());
    let mut forged: serde_json::Value = serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
    forged["verified_artifact"]["verified_bundle_id"] = serde_json::json!(wrong_hash);
    std::fs::write(&metadata_path, serde_json::to_vec(&forged).unwrap()).unwrap();
    let rejected = run(&["verify-artifact", artifact, "--artifact-assurance", "compiled", "--json"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stdout).contains("contradictory artifact verification claims"));
}

#[test]
fn cellc_incremental_cache_hit_on_second_build() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Set up a minimal package
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"[package]
cellscript_version = ">=0.33.0-alpha.1"
edition = "2027"
name = "cache_test"
version = "0.1.0"
"#,
    )
    .unwrap();

    let source = r#"module cache_test;
action compute() -> u64 {

        let x: u64 = 123;
        return x;
}
"#;
    std::fs::write(root.join("src").join("main.cell"), source).unwrap();

    // First build
    let output1 = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).arg("build").arg("--json").output().unwrap();
    assert!(output1.status.success(), "stderr: {}", String::from_utf8_lossy(&output1.stderr));
    let summary1: serde_json::Value = serde_json::from_slice(&output1.stdout).unwrap();
    assert_eq!(summary1["status"], "ok");
    // First build should not be a cache hit
    assert_eq!(summary1["cache_hit"], false);

    // Second build (same source, same options)
    let output2 = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).arg("build").arg("--json").output().unwrap();
    assert!(output2.status.success(), "stderr: {}", String::from_utf8_lossy(&output2.stderr));
    let summary2: serde_json::Value = serde_json::from_slice(&output2.stdout).unwrap();
    assert_eq!(summary2["status"], "ok");
    // Second build should be a cache hit
    assert_eq!(summary2["cache_hit"], true);
}

#[test]
fn cellc_incremental_cache_invalidated_on_source_change() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Set up a minimal package
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"[package]
cellscript_version = ">=0.33.0-alpha.1"
edition = "2027"
name = "inval_test"
version = "0.1.0"
"#,
    )
    .unwrap();

    let source_v1 = r#"module inval_test;
action compute() -> u64 {

        let x: u64 = 1;
        return x;
}
"#;
    std::fs::write(root.join("src").join("main.cell"), source_v1).unwrap();

    // Build v1
    let output1 = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).arg("build").arg("--json").output().unwrap();
    assert!(output1.status.success(), "stderr: {}", String::from_utf8_lossy(&output1.stderr));

    // Modify source
    let source_v2 = r#"module inval_test;
action compute() -> u64 {

        let x: u64 = 2;
        return x;
}
"#;
    std::fs::write(root.join("src").join("main.cell"), source_v2).unwrap();

    // Build v2 - should NOT be a cache hit since source changed
    let output2 = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).arg("build").arg("--json").output().unwrap();
    assert!(output2.status.success(), "stderr: {}", String::from_utf8_lossy(&output2.stderr));
    let summary2: serde_json::Value = serde_json::from_slice(&output2.stdout).unwrap();
    assert_eq!(summary2["cache_hit"], false);
}

#[test]
fn cellc_clean_cache_flag_removes_incremental_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Set up a minimal package
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"[package]
cellscript_version = ">=0.33.0-alpha.1"
edition = "2027"
name = "clean_test"
version = "0.1.0"
"#,
    )
    .unwrap();

    let source = r#"module clean_test;
action compute() -> u64 {

        let x: u64 = 55;
        return x;
}
"#;
    std::fs::write(root.join("src").join("main.cell"), source).unwrap();

    // Build to populate incremental cache
    let output = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).arg("build").arg("--json").output().unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));

    // Verify cache directory was created
    let cache_dir = root.join(".cell").join("build").join("cache");
    assert!(cache_dir.exists(), "incremental cache directory should exist after build");
    let nested_cache = root.join("examples/nested/.cell/build/cache");
    std::fs::create_dir_all(&nested_cache).unwrap();
    std::fs::write(nested_cache.join("generated"), "cache").unwrap();

    // Clean with --cache flag
    let clean_output =
        Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).arg("clean").arg("--cache").arg("--json").output().unwrap();
    assert!(clean_output.status.success(), "stderr: {}", String::from_utf8_lossy(&clean_output.stderr));

    // Verify cache directory was removed
    assert!(!cache_dir.exists(), "incremental cache directory should be removed after clean --cache");
    assert!(!nested_cache.exists(), "clean --cache should remove nested workspace caches");

    // Verify next build is NOT a cache hit
    let output2 = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).arg("build").arg("--json").output().unwrap();
    assert!(output2.status.success(), "stderr: {}", String::from_utf8_lossy(&output2.stderr));
    let summary2: serde_json::Value = serde_json::from_slice(&output2.stdout).unwrap();
    assert_eq!(summary2["cache_hit"], false, "build after clean --cache should not be a cache hit");
}

#[cfg(unix)]
#[test]
fn cellc_clean_cache_refuses_symlinked_managed_components() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("workspace");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(root.join(".cell")).unwrap();
    std::fs::create_dir_all(outside.join("cache/victim")).unwrap();
    std::fs::write(outside.join("cache/victim/evidence"), "preserve").unwrap();
    symlink(&outside, root.join(".cell/build")).unwrap();

    let output =
        Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(&root).arg("clean").arg("--cache").arg("--json").output().unwrap();

    assert!(!output.status.success(), "clean --cache must reject an intermediate symlink");
    let diagnostic = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(diagnostic.contains("symlink or non-directory component"), "unexpected diagnostic: {diagnostic}");
    assert!(outside.join("cache/victim/evidence").is_file(), "clean must not escape the workspace");
}

#[test]
fn cellc_entry_action_bypasses_incremental_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Set up a minimal package
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"[package]
cellscript_version = ">=0.33.0-alpha.1"
edition = "2027"
name = "entry_bypass"
version = "0.1.0"
"#,
    )
    .unwrap();

    let source = r#"module entry_bypass;
action compute() -> u64 {

        let x: u64 = 10;
        return x;
}
"#;
    std::fs::write(root.join("src").join("main.cell"), source).unwrap();

    // First build (default entry scope)
    let output1 = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).arg("build").arg("--json").output().unwrap();
    assert!(output1.status.success(), "stderr: {}", String::from_utf8_lossy(&output1.stderr));

    // Build with --entry-action: should bypass cache and produce a fresh compile
    let output2 = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("build")
        .arg("--entry-action")
        .arg("compute")
        .arg("--json")
        .output()
        .unwrap();
    assert!(output2.status.success(), "stderr: {}", String::from_utf8_lossy(&output2.stderr));
    let summary2: serde_json::Value = serde_json::from_slice(&output2.stdout).unwrap();
    assert_eq!(summary2["cache_hit"], false, "--entry-action should bypass incremental cache");
}
