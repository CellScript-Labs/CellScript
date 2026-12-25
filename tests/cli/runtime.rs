// CLI runtime behavior; included in the original cli integration target.

#[cfg(not(feature = "vm-runner"))]
#[test]
fn cellc_run_subcommand_without_vm_runner_degrades_gracefully() {
    let output = Command::new(env!("CARGO_BIN_EXE_cellc")).arg("run").output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("simulate") || stderr.contains("experimental") || stderr.contains("Cell.toml") || stderr.contains("compile")
    );
}

#[test]
fn cellc_run_simulate_json_reports_steps_and_null_cycles() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        "[package]\ncellscript_version = \">=0.40.0-alpha.1\"\nedition = \"2027\"\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src/main.cell"), "module demo::main;\npub action main() -> u64 {\n    \n        0\n}\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).args(["run", "--simulate", "--json"]).output().unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(summary["status"], "ok");
    assert_eq!(summary["mode"], "simulate");
    assert_eq!(summary["artifact_format"], "RISC-V ELF");
    assert_eq!(summary["entry"]["kind"], "action");
    assert_eq!(summary["entry"]["name"], "main");
    assert!(summary["steps"].as_u64().is_some());
    assert!(summary["cycles"].is_null());
    assert!(summary["has_cell_operations"].is_boolean());
    assert!(summary["result"].is_string());
    assert!(summary["trace"].is_array());
}

#[cfg(feature = "vm-runner")]
#[test]
fn cellc_run_subcommand_executes_pure_elf_package() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "demo"
version = "0.1.0"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module demo::main;

pub action main() -> u64 {

        0
}
"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).args(["run", "--json"]).output().unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(summary["status"], "ok");
    assert_eq!(summary["mode"], "ckb-vm");
    assert_eq!(summary["artifact_format"], "RISC-V ELF");
    assert_eq!(summary["entry"]["kind"], "action");
    assert_eq!(summary["entry"]["name"], "main");
    assert!(summary["cycles"].as_u64().is_some());
    assert!(summary["steps"].is_null());
    assert!(summary["has_cell_operations"].is_null());
    assert!(summary["result"].is_null());
    assert!(summary["trace"].is_array());
}

#[cfg(feature = "vm-runner")]
#[test]
fn cellc_run_subcommand_rejects_parameterized_schema_elf() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "demo"
version = "0.1.0"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module demo::main;

pub struct Snapshot {
    amount: u64,
}

pub action main(witness snapshot: Snapshot) -> u64 {

        snapshot.amount
}
"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).arg("run").output().unwrap();
    assert!(!output.status.success(), "stdout: {}", String::from_utf8_lossy(&output.stdout));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no-argument pure ELF entrypoints"), "stderr: {}", stderr);
    assert!(stderr.contains("action main"), "stderr: {}", stderr);
}

#[cfg(feature = "vm-runner")]
#[test]
fn cellc_run_subcommand_rejects_ckb_runtime_elf() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "demo"
version = "0.1.0"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module demo::main;

pub resource Config {
    threshold: u64,
}

pub action main() -> u64 {

        let cfg = read_ref::<Config>();
        cfg.threshold
}
"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).arg("run").output().unwrap();
    assert!(!output.status.success(), "stdout: {}", String::from_utf8_lossy(&output.stdout));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot provide CKB transaction/syscall context"), "stderr: {}", stderr);
    assert!(stderr.contains("read-cell-dep"), "stderr: {}", stderr);
}

/// Run `source` on one backend: `Ok(())` when it exits zero, `Err(code)` with
/// the exit code, or the message when the backend could not run it.
#[cfg(feature = "vm-runner")]
fn backend_outcome(source: &str, simulate: bool) -> Result<(), u64> {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        "[package]\ncellscript_version = \">=0.40.0-alpha.1\"\nedition = \"2027\"\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src").join("main.cell"), source).unwrap();
    let mut arguments = vec!["run"];
    if simulate {
        arguments.push("--simulate");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).args(&arguments).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let code = if simulate {
        stderr
            .split("CellScript runtime error ")
            .nth(1)
            .and_then(|rest| rest.split([' ', '(']).next())
            .and_then(|code| code.parse().ok())
    } else {
        stderr.split("exited with code ").nth(1).and_then(|rest| rest.trim().parse().ok())
    };
    match (output.status.success(), code) {
        (true, _) => Ok(()),
        (false, Some(code)) => Err(code),
        (false, None) => panic!("neither backend outcome in: {stderr}"),
    }
}

/// Narrow array elements keep their width through unannotated locals on both
/// backends: the sums wrap, and a shift amount the width cannot hold traps.
/// The out-of-range amount is read from an element (100 >> 3 is 12 for a
/// `u8`): a literal one is rejected while compiling.
#[cfg(feature = "vm-runner")]
#[test]
fn simulator_and_ckb_vm_agree_on_narrow_array_elements_in_unannotated_locals() {
    for (body, exit) in [
        ("require sum == 44;", None),
        // The wrapped sum is 44 on both backends, where an un-wrapped one would be 300.
        ("require sum > 255;", Some(5)),
        ("let moved = one << 7;\n        require moved == 128;", None),
        ("let amount = arr[1] >> 3;\n        let moved = one << amount;\n        require moved == 0;", Some(65)),
        ("let amount = arr[1] >> 3;\n        let direct = arr[2] << amount;", Some(65)),
        ("let pair = (a, b);\n        let (x, y) = pair;\n        require x + y == 44;", None),
        ("let mut total: u8 = 0;\n        for item in arr { total = total + item; }\n        require total == 45;", None),
        ("let z = { arr[0] };\n        require z + b == 44;", None),
    ] {
        let source = format!(
            "module demo::main;\npub action main() -> u64 {{\n    let arr = [200 as u8, 100 as u8, 1 as u8];\n    let a = arr[0];\n    let b = arr[1];\n    let one = arr[2];\n    let sum = a + b;\n    {body}\n    return 0;\n}}\n"
        );
        let vm = backend_outcome(&source, false);
        let simulated = backend_outcome(&source, true);
        assert_eq!(vm.as_ref().err().copied(), exit, "CKB-VM on {body:?}");
        assert_eq!(simulated.as_ref().err().copied(), exit, "the simulator on {body:?}");
    }
}
