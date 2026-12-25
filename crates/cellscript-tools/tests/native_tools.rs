use ring::signature::{Ed25519KeyPair, KeyPair};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const RECEIPT_SCHEMA: &str = "cellscript-fiber-execution-receipt-v1";
const TRUST_ROOT_ENV: &str = "CELLSCRIPT_FIBER_RECEIPT_TRUST_ROOT";
const FIBER_SUITES: &[&str] = &[
    "open-use-close-a-channel",
    "3-nodes-transfer",
    "router-pay",
    "invoice-ops",
    "shutdown-force",
    "reestablish",
    "external-funding-open",
    "funding-tx-verification",
    "udt",
    "udt-router-pay",
    "watchtower/force-close-after-open-channel",
    "watchtower/force-close-with-pending-tlcs",
    "watchtower/force-close-with-pending-tlcs-and-udt",
    "watchtower/force-close-preimage-multiple",
    "cross-chain-hub",
    "cross-chain-hub-separate",
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("CellScript repository root must exist")
}

fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cellscript-tools"));
    command.arg("--root").arg(root).args(args).current_dir(root).env_remove(TRUST_ROOT_ENV);
    command
}

fn run(root: &Path, args: &[&str]) -> Output {
    command(root, args).output().expect("cellscript-tools must run")
}

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock must follow Unix epoch").as_nanos();
        let path = std::env::temp_dir().join(format!("cellscript-tools-rust-test-{label}-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).expect("test directory must be creatable");
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        if self.0.parent() == Some(std::env::temp_dir().as_path())
            && self.0.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("cellscript-tools-rust-test-"))
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn write_json(root: &Path, relative: &str, value: &serde_json::Value) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("evidence path must have a parent")).expect("evidence directory must be creatable");
    fs::write(path, serde_json::to_vec(value).expect("test evidence must serialize")).expect("test evidence must be writable");
}

fn hex32(byte: u8) -> String {
    format!("0x{}", format!("{byte:02x}").repeat(32))
}

fn write_operator_evidence(root: &Path) -> String {
    let tx_hash = hex32(0x11);
    write_json(
        root,
        "target/novaseal-fungible-xudt-devnet-stateful-live.json",
        &serde_json::json!({
            "status": "passed",
            "issue": {"commit": {"tx_hash": tx_hash}},
            "transfer": {"commit": {"tx_hash": tx_hash}},
            "settle": {"commit": {"tx_hash": tx_hash}},
        }),
    );
    write_json(
        root,
        "target/novaseal-rwa-receipt-devnet-stateful-live.json",
        &serde_json::json!({
            "status": "passed",
            "materialize": {"commit": {"tx_hash": tx_hash}},
            "claim": {"commit": {"tx_hash": tx_hash}},
            "settle": {"commit": {"tx_hash": tx_hash}},
        }),
    );
    write_json(
        root,
        "target/novaseal-btc-transaction-commitment-devnet-stateful-live.json",
        &serde_json::json!({
            "status": "passed",
            "commit_transaction": {
                "commit": {"tx_hash": tx_hash},
                "public_btc_anchor": {
                    "kind": "btc_transaction_commitment",
                    "anchor_source": "isolated-test-evidence",
                    "btc_txid": hex32(0x21),
                    "btc_wtxid": hex32(0x22),
                    "btc_output_index": 0,
                    "btc_amount_sats": 1,
                    "ckb_btc_commitment_hash": hex32(0x23),
                },
            },
        }),
    );
    for (relative, action, kind) in [
        ("target/novaseal-btc-utxo-seal-devnet-stateful-live.json", "close_utxo_seal", "btc_utxo_spend"),
        ("target/novaseal-dual-seal-devnet-stateful-live.json", "finalize_dual_seal", "dual_seal_btc_closure"),
    ] {
        write_json(
            root,
            relative,
            &serde_json::json!({
                "status": "passed",
                (action): {
                    "commit": {"tx_hash": tx_hash},
                    "public_btc_anchor": {
                        "kind": kind,
                        "anchor_source": "isolated-test-evidence",
                        "sealed_btc_txid": hex32(0x31),
                        "sealed_btc_vout_index": 0,
                        "sealed_btc_amount_sats": 1,
                        "script_pubkey_hash": hex32(0x32),
                        "btc_txid": hex32(0x33),
                        "btc_wtxid": hex32(0x34),
                        "spend_input_index": 0,
                        "ckb_btc_commitment_hash": hex32(0x35),
                        "sealed_utxo_commitment_hash": hex32(0x36),
                    },
                },
            }),
        );
    }
    write_json(
        root,
        "target/novaseal-fiber-candidate-devnet-stateful-live.json",
        &serde_json::json!({
            "status": "passed",
            "settle_fiber_candidate": {"commit": {"tx_hash": tx_hash}},
        }),
    );
    // The CLI rejects the public unit-test key. Only the verifier subprocess
    // receives this run's public key. The private key stays in memory here.
    let key = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).expect("temporary operator key");
    let pair = Ed25519KeyPair::from_pkcs8(key.as_ref()).expect("operator key pair");
    let trust_root = pair.public_key().as_ref();
    let sign = |suite: &str, execution: &mut serde_json::Value| {
        let mut unsigned = execution.clone();
        unsigned.as_object_mut().unwrap().remove("receipt");
        unsigned.sort_all_objects();
        let message = format!("{RECEIPT_SCHEMA}:{suite}:{}", serde_json::to_string(&unsigned).expect("stable execution JSON"));
        let signature = pair.sign(message.as_bytes());
        execution["receipt"] = serde_json::json!({
            "schema": RECEIPT_SCHEMA,
            "signature": hex::encode(signature.as_ref()),
        });
    };
    let fiber_workflows = FIBER_SUITES
        .iter()
        .map(|suite| {
            let mut execution = serde_json::json!({
                "status": "passed", "started_node": true,
                "completion_basis": "process_exit_status", "runner_timed_out": false,
                "runner_forced_cleanup_after_terminal_summary": false,
                "command": ["./tests/nodes/start.sh", format!("e2e/{suite}")],
                "returncode": 0, "duration_seconds": 9.5,
                "fiber_repo": {"path": "fiber", "origin": "origin", "branch": "develop", "commit": "abc", "dirty": false},
            });
            sign(suite, &mut execution);
            serde_json::json!({"suite": suite, "present": true, "execution": execution})
        })
        .collect::<Vec<_>>();
    // Sanity: every fixture receipt verifies against the trust root.
    {
        let verifier = ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, trust_root);
        for row in &fiber_workflows {
            let suite = row["suite"].as_str().unwrap();
            let mut unsigned = row["execution"].clone();
            unsigned.as_object_mut().unwrap().remove("receipt");
            unsigned.sort_all_objects();
            let message = format!("{RECEIPT_SCHEMA}:{suite}:{}", serde_json::to_string(&unsigned).expect("stable execution JSON"));
            let signature = hex::decode(row["execution"]["receipt"]["signature"].as_str().unwrap()).unwrap();
            verifier.verify(message.as_bytes(), &signature).expect("fixture receipt verifies");
        }
    }
    write_json(
        root,
        "target/novaseal-fiber-node-experiments.json",
        &serde_json::json!({
            "schema": "novaseal-fiber-node-execution-v0.4", "status": "passed",
            "workflows": fiber_workflows,
            "workflow_coverage": {
                "required_count": FIBER_SUITES.len(), "present_count": FIBER_SUITES.len(),
                "executed_count": FIBER_SUITES.len(), "passed_execution_count": FIBER_SUITES.len(),
                "unsigned_passed_execution_count": 0, "all_required_workflows_present": true,
                "all_required_workflows_executed": true, "all_required_workflows_executed_passed": true,
            },
        }),
    );
    hex::encode(trust_root)
}

#[test]
fn repository_policy_commands_pass_without_an_interpreter() {
    let root = repo_root();
    for command in ["check-skill-pack", "validate-tooling-release", "check-source-policy"] {
        let output = run(&root, &[command]);
        assert!(
            output.status.success(),
            "{command} failed:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn fixture_generators_emit_complete_rust_reports() {
    let root = repo_root();
    let temp = TestDir::new("fixtures");
    let evidence = temp.0.join("evidence");
    let operator = temp.0.join("operator.json");
    let service = temp.0.join("service.json");
    let public_key = write_operator_evidence(&evidence);
    let args = ["profile-operator-fixtures", "--evidence-root", evidence.to_str().unwrap(), "--output", operator.to_str().unwrap()];
    let untrusted = run(&root, &args);
    assert_eq!(untrusted.status.code(), Some(1), "an unconfigured operator must fail verification");
    let generate = || command(&root, &args).env(TRUST_ROOT_ENV, &public_key).output().expect("operator generator must run");
    let operator_output = generate();
    assert!(
        operator_output.status.success(),
        "operator generator failed: stdout={} stderr={}",
        String::from_utf8_lossy(&operator_output.stdout),
        String::from_utf8_lossy(&operator_output.stderr)
    );
    let service_output = run(
        &root,
        &["service-builder-fixtures", "--operator-fixtures", operator.to_str().unwrap(), "--output", service.to_str().unwrap()],
    );
    assert!(service_output.status.success(), "service generator failed: {}", String::from_utf8_lossy(&service_output.stderr));
    let operator_json: serde_json::Value = serde_json::from_slice(&fs::read(&operator).unwrap()).unwrap();
    let service_json: serde_json::Value = serde_json::from_slice(&fs::read(service).unwrap()).unwrap();
    assert_eq!(operator_json["status"], "passed");
    assert_eq!(service_json["status"], "passed");
    assert!(service_json["cases"].as_array().is_some_and(|cases| !cases.is_empty()));

    let fiber_path = evidence.join("target/novaseal-fiber-node-experiments.json");
    let valid: serde_json::Value = serde_json::from_slice(&fs::read(&fiber_path).unwrap()).unwrap();
    for malformed in [
        serde_json::Value::Null,
        serde_json::json!({}),
        {
            let mut report = valid.clone();
            report["workflows"] = serde_json::json!([]);
            report
        },
        {
            let mut report = valid.clone();
            report["workflows"][1] = report["workflows"][0].clone();
            report
        },
        {
            let mut report = valid.clone();
            report["workflows"][0]["execution"]["duration_seconds"] = serde_json::json!(3.0);
            report
        },
    ] {
        fs::write(&fiber_path, serde_json::to_vec(&malformed).unwrap()).unwrap();
        let rejected = generate();
        assert_eq!(rejected.status.code(), Some(1), "invalid Fiber evidence reached aggregate success: {malformed}");
    }
}

#[test]
fn novaseal_summary_preserves_shell_contract() {
    let root = repo_root();
    let temp = TestDir::new("summary");
    let report = temp.0.join("report.json");
    fs::write(
        &report,
        r#"{"status":"local_devnet_passed_external_endpoint_required","live_devnet_rpc_executed":true,"local_blocker_count":0,"acceptance_blocker_count":1,"blocker_count":1,"external_endpoint_coverage":{"status":"external_required"}}"#,
    )
    .unwrap();
    let output = run(&root, &["novaseal-acceptance-summary", report.to_str().unwrap()]);
    assert!(output.status.success(), "summary failed: {}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "local_devnet_passed_external_endpoint_required\ttrue\t0\t1\t1\texternal_required\n"
    );
}
