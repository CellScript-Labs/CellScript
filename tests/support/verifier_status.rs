//! Compare the status adapters on exactly the same executable and observations.
use super::{compile_custom_package, declaration, hash_literal, source, spawn_source, ALWAYS_SUCCESS};
use cellscript::verifier_status::{review_status_verifier, ProcessEvent, StatusOutcome};
use serde_json::json;
use std::{fs, process::Command};

#[test]
fn compare_bound_status_adapters_across_native_and_generated_reviews() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let program: &[u8] = ALWAYS_SUCCESS.as_ref();
    let hash = cellscript_artifact_checker::ckb_blake2b256(program);
    fs::write(root.join("child.bin"), program).unwrap();
    let mut cases = Vec::new();
    for (dir, operation, adapter, body) in [
        ("exec", "exec", "u8-args-v1", source(&hash, true)),
        ("hex", "spawn-wait", "hex4-v1", spawn_source(&hash)),
        ("replace", "exec", "hex4-v1", spawn_source(&hash).replace("trusted_spawn_wait", "trusted_exec")),
        (
            "status",
            "spawn-wait",
            "no-args-v1",
            format!(
                r#"module status_only;
                   error Check {{ Rejected = -128, }}
                   pub action verify() -> u64 {{
                       require ckb::trusted_spawn_wait_cell_dep_no_args(0, Hash::from_bytes(b"{}")) else Check::Rejected;
                       return 0;
                   }}"#,
                hash_literal(&hash)
            ),
        ),
    ] {
        let mut config = declaration(&hash);
        config.operation = operation.into();
        config.adapter = adapter.into();
        let result = compile_custom_package(&body, vec![config.clone()]).unwrap();
        result.validate().unwrap();
        let metadata = &result.metadata;
        let file = root.join(format!("{dir}.json"));
        fs::write(&file, serde_json::to_vec(metadata).unwrap()).unwrap();
        let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
            .args(["gen-builder", "--target", "typescript", "--metadata"])
            .arg(file)
            .arg("--output")
            .arg(root.join(dir))
            .output()
            .unwrap();
        assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
        let review = |inputs: &[&[u8]], event| review_status_verifier(metadata, &config.name, program, inputs, event);
        let waited = |child_exit| ProcessEvent::Waited { child_exit };
        let mut check = |inputs: &[&[u8]], event, expected: &[&[u8]], outcome| {
            let actual = review(inputs, event).unwrap();
            assert_eq!(actual.argv, expected.iter().map(|arg| arg.to_vec()).collect::<Vec<_>>());
            assert_eq!(actual.outcome, outcome);
            cases.push(json!({"dir": dir, "name": config.name, "inputs": inputs, "event": event, "expected": actual}));
        };
        let bytes: &[&[u8]] = &[&[0, 0xab], &[], &[0x9f], &[255]];
        let encoded: &[&[u8]] = &[b"00ab", b"", b"9f", b"ff"];
        if operation == "exec" {
            let (args, argv): (&[&[u8]], &[&[u8]]) = if dir == "exec" {
                check(&[], ProcessEvent::Replaced {}, &[], StatusOutcome::Replaced);
                assert!(review(&[&[1, 2]], ProcessEvent::Replaced {}).is_err());
                (&[&[0], &[255]], &[&[], &[255]])
            } else {
                (bytes, encoded)
            };
            check(args, ProcessEvent::Replaced {}, argv, StatusOutcome::Replaced);
            check(args, ProcessEvent::ExecFailed {}, argv, StatusOutcome::TransportFailure { operation: "exec", parent_exit: 1 });
            assert!(review(args, waited(0)).is_err());
        } else {
            let (args, argv): (&[&[u8]], &[&[u8]]) = if dir == "hex" { (bytes, encoded) } else { (&[], &[]) };
            check(args, waited(0), argv, StatusOutcome::Resumed);
            for (event, op) in [(ProcessEvent::SpawnFailed {}, "spawn"), (ProcessEvent::WaitFailed {}, "wait")] {
                check(args, event, argv, StatusOutcome::TransportFailure { operation: op, parent_exit: 1 });
            }
            for child_exit in [-128, 1, 127] {
                let protocol = metadata.runtime.trusted_external_verifiers[0].child_rejection.as_ref();
                assert_eq!(protocol.is_some(), dir == "status");
                check(
                    args,
                    waited(child_exit),
                    argv,
                    StatusOutcome::ChildRejection { child_exit, parent_exit: if dir == "status" { -128 } else { 1 }, protocol },
                );
            }
            assert!(review(args, ProcessEvent::Replaced {}).is_err());
            assert!(review(&[&[0]], waited(0)).is_err());
            if dir == "hex" {
                assert!(review(&[&[0; 256], &[], &[], &[]], waited(0)).is_ok());
                assert!(review(&[&[0; 256], &[], &[], &[1]], waited(0)).is_err());
            }
        }
        let first = cases.iter().find(|row| row["dir"] == dir).unwrap();
        let event = serde_json::from_value(first["event"].clone()).unwrap();
        let args: &[&[u8]] = if adapter == "hex4-v1" { bytes } else { &[] };
        assert!(review_status_verifier(metadata, "other", program, args, event).is_err());
        assert!(review_status_verifier(metadata, &config.name, b"other", args, event).is_err());
        let mut stale = metadata.clone();
        stale.runtime.trusted_external_verifiers[0].scope = "helper:other".into();
        assert!(review_status_verifier(&stale, &config.name, program, args, event).is_err());
    }
    assert!(serde_json::from_value::<ProcessEvent>(json!({"kind":"wait-failed", "child_exit":23})).is_err());
    fs::write(root.join("cases.json"), serde_json::to_vec(&cases).unwrap()).unwrap();
    fs::write(root.join("compare.mjs"), include_str!("verifier_status.mjs")).unwrap();
    let output = Command::new("node").args(["--experimental-strip-types", "compare.mjs"]).current_dir(root).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
