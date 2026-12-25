// CLI protocol behavior; included in the original cli integration target.

#[test]
fn protocol_bundle_replay_requires_manifests_and_reports_source_input_errors() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = dir.path().join("malformed.protocol-input.json");
    std::fs::write(&manifest, "{}").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["protocol", "bundle", "replay", "--json"])
        .arg(&manifest)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report.to_string().contains("failed to parse compiled ProtocolBundle"), "{report}");

    let empty = Command::new(env!("CARGO_BIN_EXE_cellc")).args(["protocol", "bundle", "replay"]).output().unwrap();
    assert!(!empty.status.success());
    assert!(String::from_utf8_lossy(&empty.stderr).contains("BUNDLE_JSON"));
}

#[test]
fn cellc_audit_bundle_embeds_protocol_graph() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("pool.cell");
    let output_dir = dir.path().join("audit");
    std::fs::write(&input, protocol_graph_pool_source()).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .arg("audit-bundle")
        .arg(&input)
        .args(["--output"])
        .arg(&output_dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));

    let bundle: serde_json::Value = serde_json::from_slice(&std::fs::read(output_dir.join("audit-bundle.json")).unwrap()).unwrap();
    assert_eq!(bundle["protocol_graph"]["schema"], "cellscript-protocol-graph-v0.22");
    assert_eq!(bundle["protocol_graph"]["cycle_detected"], true);
    assert_eq!(bundle["template_layouts"][0]["schema"], "cellscript-template-layout-v0.21");
    assert_eq!(bundle["template_layouts"][0]["type_name"], "Pool");
    assert_eq!(bundle["template_layouts"][0]["layout"], "Flat");
    assert_eq!(bundle["template_layouts"][0]["consensus_checked"], false);
}

#[test]
fn protocol_bundle_checks_three_independent_artifacts_and_hashes_canonical_composition() {
    use cellscript::protocol_bundle::{ProtocolBundleInput, ResolvedProtocolBundle, recipe::Recipe};
    use ckb_testtool::ckb_types::prelude::Entity as _;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sources = [
        (
            "order",
            r#"
module protocol::order;

pub resource SharedRecord has store, create {
    amount: u64,
}

pub action settle() -> u64 {
    if ckb::cell_data_u64_le(source::output(0), 0) != 1 { return 1; }
    return 0;
}
"#,
        ),
        (
            "token",
            r#"
module protocol::token;

pub resource SharedRecord has store, create {
    amount: u64,
}

pub action transfer() -> SharedRecord {

        create SharedRecord { amount: 1, }
}
"#,
        ),
        (
            "auth",
            r#"
module protocol::auth;

pub resource SharedRecord has store, create {
    amount: u64,
}

pub lock authorize(witness approved: bool) {

        approved
}
"#,
        ),
    ];

    let mut artifact_hashes = std::collections::BTreeMap::new();
    let mut metadata_values = std::collections::BTreeMap::new();
    for (name, source) in sources {
        let source_path = root.join(format!("{name}.cell"));
        let artifact_path = root.join(format!("{name}.elf"));
        std::fs::write(&source_path, source).unwrap();
        let build = Command::new(env!("CARGO_BIN_EXE_cellc"))
            .arg(&source_path)
            .args(["--target", "riscv64-elf", "-o"])
            .arg(&artifact_path)
            .output()
            .unwrap();
        assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
        let metadata: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join(format!("{name}.elf.meta.json"))).unwrap()).unwrap();
        artifact_hashes.insert(name, metadata["artifact_hash"].as_str().unwrap().to_string());
        metadata_values.insert(name, metadata);
    }
    for (name, action) in [("order", "settle"), ("token", "transfer")] {
        let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
            .args(["gen-builder", "--metadata"])
            .arg(root.join(format!("{name}.elf.meta.json")))
            .args(["--target", "typescript"])
            .args(["--action", action, "--output"])
            .arg(root.join(format!("{name}-builder")))
            .arg("--json")
            .output()
            .unwrap();
        assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
    }
    let shared_schema_hashes = metadata_values
        .values()
        .map(|metadata| {
            metadata["molecule_schema_manifest"]["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["type_name"] == "SharedRecord")
                .and_then(|entry| entry["schema_hash"].as_str())
                .unwrap()
                .to_string()
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(shared_schema_hashes.len(), 1, "all participants must compile the identical SharedRecord schema");
    let shared_schema_hash = shared_schema_hashes.into_iter().next().unwrap();

    let network = serde_json::json!({
        "chain_id": "ckb-testnet",
        "genesis_hash": format!("0x{}", "0".repeat(64)),
    });
    let artifact = |id: &str, entry_kind: &str, entry_name: &str, role: &str, dep_byte: &str| {
        let artifact_hash = artifact_hashes[id].clone();
        let mut artifact = serde_json::json!({
            "id": id,
            "package_coordinate": format!("example/{id}@1.0.0"),
            "lock_node_id": format!("{id}@1.0.0|path:{id}|env=default|features=default"),
            "entry": { "kind": entry_kind, "name": entry_name },
            "script_role": role,
            "files": {
                "artifact": format!("{id}.elf"),
                "metadata": format!("{id}.elf.meta.json"),
                "lowering_record": format!("{id}.elf.lowering.json"),
                "source_map": format!("{id}.elf.sourcemap.json"),
            },
            "deployment": {
                "network": network.clone(),
                "artifact_hash": artifact_hash,
                "script": {
                    "code_hash": format!("0x{}", artifact_hashes[id]),
                    "hash_type": "data2",
                    "args": "0x",
                },
                "code_cell_dep": {
                    "out_point": { "tx_hash": format!("0x{}", dep_byte.repeat(64)), "index": 0 },
                    "dep_type": "code",
                },
            },
        });
        if entry_kind == "action" {
            artifact["files"]["builder_manifest"] = serde_json::json!(format!("{id}-builder/cellscript-builder-manifest.json"));
        }
        artifact
    };
    let order = artifact("order", "action", "settle", "type", "1");
    let token = artifact("token", "action", "transfer", "type", "2");
    let auth = artifact("auth", "lock", "authorize", "lock", "3");
    let order_script = order.pointer("/deployment/script").unwrap().clone();
    let token_script = token.pointer("/deployment/script").unwrap().clone();
    let auth_script = auth.pointer("/deployment/script").unwrap().clone();
    let cell_deps = [&order, &token, &auth]
        .into_iter()
        .map(|artifact| artifact.pointer("/deployment/code_cell_dep").unwrap().clone())
        .collect::<Vec<_>>();
    let cell = |commitment_byte: &str, capacity: u64, lock: serde_json::Value, ty: serde_json::Value| {
        serde_json::json!({
            "cell_commitment": format!("0x{}", commitment_byte.repeat(64)),
            "capacity": capacity,
            "lock": lock,
            "type": ty,
            "data": "0x",
        })
    };
    let mut builder_assumption_evidence = serde_json::Map::new();
    for metadata in metadata_values.values() {
        let Some(assumptions) = metadata["runtime"]["builder_assumptions"].as_array() else {
            continue;
        };
        for assumption in assumptions {
            if assumption["kind"] != "capacity_policy" {
                continue;
            }
            let assumption_id = assumption["assumption_id"].as_str().unwrap();
            builder_assumption_evidence.insert(
                assumption_id.to_string(),
                serde_json::json!({
                    "assumption_id": assumption_id,
                    "kind": assumption["kind"].clone(),
                    "origin": assumption["origin"].clone(),
                    "feature": assumption["feature"].clone(),
                    "proof_plan_status": assumption["proof_plan_status"].clone(),
                    "evidence": {
                        "outputs": [{ "index": 0, "capacity": 80_000_000_000u64 }],
                        "occupied_capacity_shannons": 80_000_000_000u64,
                        "tx_size_bytes": 1,
                        "under_capacity_output_indexes": [],
                    },
                }),
            );
        }
    }
    assert!(!builder_assumption_evidence.is_empty(), "the creating action must expose a capacity-policy assumption");
    let mut input_cell = cell("4", 100_000_000_000, auth_script.clone(), order_script.clone());
    input_cell["out_point"] = serde_json::json!({ "tx_hash": format!("0x{}", "4".repeat(64)), "index": 0 });
    input_cell["since"] = serde_json::json!(0);
    let mut manifest = serde_json::json!({
        "schema": "cellscript-protocol-bundle-input-v1",
        "network": network,
        "artifacts": [order, token, auth],
        "transaction": {
            "version": 0,
            "inputs": [input_cell],
            "outputs": [cell("5", 80_000_000_000u64, auth_script.clone(), token_script.clone())],
            "witnesses": [{}],
            "cell_deps": cell_deps.clone(),
            "header_deps": [],
            "fee_policy_hash": format!("0x{}", "6".repeat(64)),
            "change_policy_hash": format!("0x{}", "7".repeat(64)),
            "builder_assumption_evidence": builder_assumption_evidence,
        },
        "roles": [
            {
                "artifact": "order", "name": "order-input", "location": "input", "index": 0,
                "ownership": "exclusive", "expected_type": order_script,
                "cell_commitment": format!("0x{}", "4".repeat(64)), "minimum_capacity": 100_000_000_000u64,
            },
            {
                "artifact": "auth", "name": "authorization", "location": "input", "index": 0,
                "ownership": "shared-read", "expected_lock": auth_script,
            },
            {
                "artifact": "token", "name": "token-output", "location": "output", "index": 0,
                "ownership": "exclusive", "expected_type": token_script,
                "resource_identity": "SharedRecord",
                "cell_commitment": format!("0x{}", "5".repeat(64)), "exact_capacity": 80_000_000_000u64,
            },
            {
                "artifact": "order", "name": "settlement-output", "location": "output", "index": 0,
                "ownership": "shared-read", "expected_type": token_script,
                "resource_identity": "SharedRecord",
            },
            {
                "artifact": "auth", "name": "settlement-output", "location": "output", "index": 0,
                "ownership": "shared-read", "expected_type": token_script,
                "resource_identity": "SharedRecord",
            },
        ],
        "closed_roles": [{
            "schema": "cellscript-protocol-closed-role-v1",
            "role_id": "settlement-record",
            "kind": "cell",
            "schema_identity": { "type_name": "SharedRecord", "schema_hash": shared_schema_hash },
            "provider": { "artifact": "token", "claim": "token-output" },
            "consumers": [
                { "artifact": "order", "claim": "settlement-output" },
                { "artifact": "auth", "claim": "settlement-output" },
            ],
            "correspondence": "exact-physical-binding",
        }],
        "cell_deps": [
            { "artifact": "order", "name": "order-code", "index": 0, "cell_dep": cell_deps[0].clone() },
            { "artifact": "token", "name": "token-code", "index": 1, "cell_dep": cell_deps[1].clone() },
            { "artifact": "auth", "name": "auth-code", "index": 2, "cell_dep": cell_deps[2].clone() },
        ],
    });
    let entry = |i: usize, location, port, slot_action| {
        let artifact = &manifest["artifacts"][i];
        serde_json::json!({
            "location": location, "port": port, "slot_action": slot_action,
            "entry": artifact["entry"], "script_role": artifact["script_role"],
            "script": artifact["deployment"]["script"]
        })
    };
    let recipe: Recipe = serde_json::from_value(serde_json::json!({
        "roots": ["batch"],
        "actions": {
            "batch": {"children": ["order", "fulfillment"]},
            "fulfillment": {"children": ["auth", "token"]},
            "order": {"inputs": ["order-input"], "entry": entry(0, "input", "order-input", None)},
            "auth": {"entry": entry(2, "input", "order-input", Some("order"))},
            "token": {"outputs": ["token-output"], "entry": entry(1, "output", "token-output", None)}
        },
        "typed_results": {
            "settlement-record": {
                "output": {"action": "token", "port": "token-output"},
                "schema": manifest["closed_roles"][0]["schema_identity"],
                "consumers": ["order", "auth"]
            }
        }
    }))
    .unwrap();
    let plan = recipe.plan().unwrap();
    let layout = serde_json::to_value(&plan).unwrap();
    let order = layout["execution_order"].as_array().unwrap();
    let producer = order.iter().position(|action| action == "token").unwrap();
    for reader in ["order", "auth"] {
        assert!(producer < order.iter().position(|action| action == reader).unwrap());
    }
    let mut draft: ProtocolBundleInput = serde_json::from_value(manifest.clone()).unwrap();
    let mut expected = std::mem::take(&mut draft.closed_roles);
    expected[0].consumers.sort();
    let mut misplaced = draft.clone();
    misplaced.roles.iter_mut().find(|role| role.artifact == "order" && role.name == "settlement-output").unwrap().index = 1;
    assert!(plan.bind_typed_results(&mut misplaced).is_err());
    assert!(misplaced.closed_roles.is_empty());
    plan.bind_typed_results(&mut draft).unwrap();
    plan.bind_typed_results(&mut draft).unwrap();
    assert_eq!(draft.closed_roles, expected);
    let mut authored = draft.clone();
    authored.closed_roles[0].consumers.reverse();
    plan.bind_typed_results(&mut authored).unwrap();
    assert_eq!(authored.closed_roles.len(), 1);
    manifest = serde_json::to_value(draft).unwrap();
    let manifest_path = root.join("protocol-bundle.json");
    check_role_assignment(root, &manifest, &recipe);
    check_witness_assignment(root, &manifest);
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();

    let first = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["protocol", "bundle", "check"])
        .arg(&manifest_path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        first.status.success(),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&first.stderr),
        String::from_utf8_lossy(&first.stdout)
    );
    let (materialized, materialization) = cellscript_ckb_adapter::materialize_protocol_bundle_report(&first.stdout).unwrap();
    assert_eq!(materialized.inputs().len(), 1);
    assert_eq!(materialized.outputs().len(), 1);
    assert_eq!(materialization.state, "MaterializedProtocolBundleTx");
    assert_eq!(materialization.transaction_serialization, "verified");
    assert_eq!(materialization.script_groups.len(), 3);
    assert_eq!(materialization.live_input_expectations.len(), 1);
    assert_eq!(materialization.code_cell_dep_expectations.len(), 3);
    assert_eq!(materialization.capacity_source, "bundle-skeleton-not-live-resolved");
    assert!(materialization
        .script_groups
        .iter()
        .all(|group| group.transaction_bytes_hash == materialization.serialized_transaction_hash));
    assert!(materialization.script_groups.iter().all(|group| group.execution == "not-executed"));
    assert_eq!(materialization.fee_shannons, 20_000_000_000);
    assert_eq!(materialization.ckb_vm_execution, "not-executed");
    let single_path = root.join("single-type-bundle.json");
    let mut single = manifest.clone();
    for field in ["artifacts", "roles", "cell_deps"] {
        let id = if field == "artifacts" { "id" } else { "artifact" };
        single[field].as_array_mut().unwrap().retain(|entry| entry[id] == "token");
    }
    single["closed_roles"] = serde_json::json!([]);
    std::fs::write(&single_path, serde_json::to_vec_pretty(&single).unwrap()).unwrap();
    let checked = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["protocol", "bundle", "check"])
        .arg(&single_path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(checked.status.success(), "{:?}", checked);
    let (single_transaction, single_evidence) = cellscript_ckb_adapter::materialize_protocol_bundle_report(&checked.stdout).unwrap();
    assert_eq!(single_evidence.script_groups.len(), 1);
    assert_eq!(single_evidence.script_groups[0].artifact, "token");
    assert_eq!(single_evidence.code_cell_dep_expectations.len(), 1);
    assert_eq!(single_transaction.data().as_slice(), materialized.data().as_slice());

    let first: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first["status"], "ok");
    let resolved: ResolvedProtocolBundle = serde_json::from_value(first["bundle"].clone()).unwrap();
    plan.check_bundle(&resolved).unwrap();
    let mut mismatched = resolved.clone();
    mismatched.closed_roles[0].consumers.pop();
    assert!(plan.check_bundle(&mismatched).is_err());
    assert_eq!(first["bundle"]["artifacts"].as_array().unwrap().len(), 3);
    assert_eq!(first["bundle"]["closed_roles"].as_array().unwrap().len(), 1);
    assert_eq!(first["bundle"]["closed_roles"][0]["locality"], "closed-foreign");
    assert_eq!(first["bundle"]["closed_roles"][0]["provider"]["artifact"], "token");
    assert_eq!(first["bundle"]["closed_roles"][0]["consumers"].as_array().unwrap().len(), 2);
    assert!(first["bundle"]["closed_roles"][0]["provider"]["interface_hash"].as_str().is_some());
    assert!(first["bundle"]["closed_roles"][0]["provider"]["deployment"]["script"]["code_hash"].as_str().is_some());
    let identities = first["bundle"]["artifacts"].as_array().unwrap();
    for identity in identities {
        let identity: cellscript::protocol_bundle::ProtocolArtifactIdentity = serde_json::from_value(identity.clone()).unwrap();
        let receipt = identity.exact_handle_receipt.as_ref().unwrap();
        let handle = identity.exact_handle.as_ref().unwrap();
        assert_eq!(identity.runtime_abi_hash, receipt.runtime_abi_hash);
        assert_eq!(identity.interface_hash, receipt.interface_hash);
        assert_eq!(identity.typed_semantics_hash, receipt.typed_semantics_hash);
        assert_eq!(identity.target_profile_hash, receipt.target_profile_hash);
        assert_eq!(handle.encoded.len(), 2 + cellscript::script_handle::EXACT_SCRIPT_HANDLE_BYTES * 2);
        cellscript::script_handle::validate_exact_script_handle(receipt, handle).unwrap();
        assert_eq!(identity.exact_handle_hash.unwrap(), cellscript::script_handle::exact_script_handle_value_hash(handle).unwrap());

    }
    assert_eq!(
        first["bundle"]["closed_roles"][0]["provider"]["exact_handle"],
        identities.iter().find(|identity| identity["id"] == "token").unwrap()["exact_handle"]
    );
    assert_eq!(
        first["bundle"]["closed_roles"][0]["provider"]["exact_handle_hash"],
        identities.iter().find(|identity| identity["id"] == "token").unwrap()["exact_handle_hash"]
    );
    assert_eq!(
        first["bundle"]["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|artifact| artifact.get("builder_manifest_hash").is_some())
            .count(),
        2
    );
    assert_eq!(first["evidence"]["structural_verification"], "verified");
    assert!(first["evidence"]["metadata_transaction_validation"]
        .as_object()
        .unwrap()
        .values()
        .all(|validation| validation["status"] == "ok"));
    assert_eq!(first["evidence"]["ckb_vm_execution"], "not-executed");
    assert_eq!(first["conflicts"], serde_json::json!([]));

    manifest["artifacts"].as_array_mut().unwrap().reverse();
    manifest["roles"].as_array_mut().unwrap().reverse();
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    let second = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["protocol", "bundle", "check"])
        .arg(&manifest_path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(second.status.success(), "{}", String::from_utf8_lossy(&second.stderr));
    let second: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(first["bundle_hash"], second["bundle_hash"]);

    let valid_closed_role_schema_hash = manifest["closed_roles"][0]["schema_identity"]["schema_hash"].clone();
    manifest["closed_roles"][0]["schema_identity"]["schema_hash"] = serde_json::json!("8".repeat(64));
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    let closed_role_conflict_path = root.join("protocol-closed-role-conflicts.json");
    let closed_role_conflict = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["protocol", "bundle", "check"])
        .arg(&manifest_path)
        .arg("--output")
        .arg(&closed_role_conflict_path)
        .output()
        .unwrap();
    assert!(!closed_role_conflict.status.success(), "an unknown participant schema must fail before signing");
    let closed_role_report: serde_json::Value = serde_json::from_slice(&std::fs::read(closed_role_conflict_path).unwrap()).unwrap();
    assert!(closed_role_report["conflicts"].as_array().unwrap().iter().any(|conflict| conflict["code"] == "PB213"));
    manifest["closed_roles"][0]["schema_identity"]["schema_hash"] = valid_closed_role_schema_hash;

    let valid_builder_evidence = manifest["transaction"]["builder_assumption_evidence"].clone();
    manifest["transaction"]["builder_assumption_evidence"] = serde_json::json!({});
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    let validation_path = root.join("protocol-builder-validation.json");
    let validation_conflict = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["protocol", "bundle", "check"])
        .arg(&manifest_path)
        .arg("--output")
        .arg(&validation_path)
        .output()
        .unwrap();
    assert!(!validation_conflict.status.success(), "missing builder evidence must fail before signing");
    let validation_report: serde_json::Value = serde_json::from_slice(&std::fs::read(validation_path).unwrap()).unwrap();
    assert!(validation_report["conflicts"].as_array().unwrap().iter().any(|conflict| conflict["code"] == "PB212"));
    assert_eq!(validation_report["evidence"]["metadata_transaction_validation"]["token"]["status"], "failed");
    manifest["transaction"]["builder_assumption_evidence"] = valid_builder_evidence;

    let builder_manifest_path = root.join("order-builder/cellscript-builder-manifest.json");
    let mut builder_manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&builder_manifest_path).unwrap()).unwrap();
    // Both builders use the same Cell schema. Each identity still has to
    // match the selected action and its actual deployment before signing.
    let peer: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("token-builder/cellscript-builder-manifest.json")).unwrap()).unwrap();
    let input: ProtocolBundleInput = serde_json::from_value(manifest.clone()).unwrap();
    for field in ["interface_hash", "runtime_abi_hash", "artifact_hash"] {
        let mut stale = builder_manifest.clone();
        assert_ne!(stale[field], peer[field]);
        stale[field] = peer[field].clone();
        std::fs::write(&builder_manifest_path, serde_json::to_vec(&stale).unwrap()).unwrap();
        let err = cellscript::protocol_bundle::check_protocol_bundle(&input, root).unwrap_err().to_string();
        assert!(err.contains(&format!("builder manifest field '{field}'")), "{err}");
    }
    std::fs::write(&builder_manifest_path, serde_json::to_vec(&builder_manifest).unwrap()).unwrap();
    let mut wrong_deployment = input.clone();
    let order = wrong_deployment.artifacts.iter_mut().find(|artifact| artifact.id == "order").unwrap();
    order.deployment.script.code_hash = format!("0x{}", artifact_hashes["token"]);
    let err = cellscript::protocol_bundle::check_protocol_bundle(&wrong_deployment, root).unwrap_err().to_string();
    assert!(err.contains("deployment code_hash does not match the checked ELF"), "{err}");
    assert_eq!(cellscript::protocol_bundle::check_protocol_bundle(&input, root).unwrap().status, "ok");

    let created_outputs = {
        let settle = builder_manifest["actions"].as_array_mut().unwrap().iter_mut().find(|action| action["name"] == "settle").unwrap();
        let created_outputs = settle["created_outputs"].clone();
        settle["created_outputs"] = serde_json::json!(created_outputs.as_u64().unwrap() + 1);
        created_outputs
    };
    std::fs::write(&builder_manifest_path, serde_json::to_vec_pretty(&builder_manifest).unwrap()).unwrap();
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    let tampered_builder = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["protocol", "bundle", "check"])
        .arg(&manifest_path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!tampered_builder.status.success(), "tampered builder projections must fail artifact admission");
    let diagnostics =
        format!("{}{}", String::from_utf8_lossy(&tampered_builder.stdout), String::from_utf8_lossy(&tampered_builder.stderr));
    assert!(diagnostics.contains("builder action 'settle' field 'created_outputs'"), "unexpected diagnostics: {diagnostics}");
    let settle = builder_manifest["actions"].as_array_mut().unwrap().iter_mut().find(|action| action["name"] == "settle").unwrap();
    settle["created_outputs"] = created_outputs;
    std::fs::write(&builder_manifest_path, serde_json::to_vec_pretty(&builder_manifest).unwrap()).unwrap();

    let authorization = manifest["roles"].as_array_mut().unwrap().iter_mut().find(|role| role["artifact"] == "auth").unwrap();
    authorization["ownership"] = serde_json::json!("exclusive");
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    let conflict_path = root.join("protocol-conflicts.json");
    let conflict = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["protocol", "bundle", "check"])
        .arg(&manifest_path)
        .arg("--output")
        .arg(&conflict_path)
        .output()
        .unwrap();
    assert!(!conflict.status.success(), "conflicting exclusive roles must fail before signing");
    let conflict_report: serde_json::Value = serde_json::from_slice(&std::fs::read(conflict_path).unwrap()).unwrap();
    assert_eq!(conflict_report["status"], "failed");
    assert!(conflict_report["conflicts"].as_array().unwrap().iter().any(|conflict| conflict["code"] == "PB200"));
    assert_eq!(conflict_report["evidence"]["structural_verification"], "not-provided");

    // A failed report admits nothing. It carries no digest that admits its
    // bundle, and an envelope rewritten to `ok` above the same bundle is
    // refused: the adapter re-runs the composition checks itself.
    let admitting =
        cellscript_artifact_checker::canonical_hash(conflict_report["bundle"]["schema"].as_str().unwrap(), &conflict_report["bundle"])
            .unwrap();
    assert_ne!(conflict_report["bundle_hash"], admitting);
    let mut forged = conflict_report.clone();
    forged["status"] = serde_json::json!("ok");
    forged["conflicts"] = serde_json::json!([]);
    forged["bundle_hash"] = serde_json::json!(admitting);
    forged["evidence"]["structural_verification"] = serde_json::json!("verified");
    let error =
        cellscript_ckb_adapter::materialize_protocol_bundle_report(&serde_json::to_vec(&forged).unwrap()).unwrap_err().to_string();
    assert!(error.contains("omits composition conflict PB200"), "{error}");
}

#[test]
fn cellc_receipt_sign_and_verify_binds_artifact_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("pool.cell");
    let output = dir.path().join("pool.s");
    let receipt = dir.path().join("receipt.json");
    let signed_receipt = dir.path().join("receipt.signed.json");
    let tampered_receipt = dir.path().join("receipt.tampered.json");
    let key = dir.path().join("ed25519.pkcs8");
    let source = r#"
module test;

pub resource Pool has store {
    reserve: u64,
}

pub action swap(input input: Pool,  output output: Pool) {

        require output.reserve == input.reserve;
}
"#;
    std::fs::write(&input, source).unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_cellc")).arg(&input).arg("-o").arg(&output).status().unwrap();
    assert!(build.success());
    let metadata_path = dir.path().join("pool.s.meta.json");
    let metadata: serde_json::Value = serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();

    let receipt_output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .arg("receipt")
        .arg(&input)
        .args(["--output"])
        .arg(&receipt)
        .arg("--json")
        .output()
        .unwrap();
    assert!(receipt_output.status.success(), "{}", String::from_utf8_lossy(&receipt_output.stderr));
    let receipt_json: serde_json::Value = serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
    assert_eq!(receipt_json["schema"], "cellscript-compile-receipt-v4");
    assert_eq!(receipt_json["artifact_hash"], metadata["artifact_hash"]);
    assert!(receipt_json["template_layout_hash"].as_str().is_some_and(|hash| hash.len() == 64));

    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    std::fs::write(&key, pkcs8.as_ref()).unwrap();

    let sign = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .arg("sign-receipt")
        .arg(&receipt)
        .args(["--role", "publisher", "--key"])
        .arg(&key)
        .args(["--output"])
        .arg(&signed_receipt)
        .arg("--json")
        .output()
        .unwrap();
    assert!(sign.status.success(), "{}", String::from_utf8_lossy(&sign.stderr));
    let signed_json: serde_json::Value = serde_json::from_slice(&std::fs::read(&signed_receipt).unwrap()).unwrap();
    assert_eq!(signed_json["signatures"][0]["algorithm"], "ed25519");
    assert_eq!(signed_json["signatures"][0]["role"], "publisher");

    let verify = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .arg("verify-receipt")
        .arg(&signed_receipt)
        .args(["--metadata"])
        .arg(&metadata_path)
        .args(["--artifact"])
        .arg(&output)
        .arg("--json")
        .output()
        .unwrap();
    assert!(verify.status.success(), "{}", String::from_utf8_lossy(&verify.stderr));
    let verify_json: serde_json::Value = serde_json::from_slice(&verify.stdout).unwrap();
    assert_eq!(verify_json["signatures_verified"], 1);
    assert_eq!(verify_json["unsigned_advisory"], false);

    let verify_artifact = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .arg("verify-artifact")
        .arg(&output)
        .args(["--receipt"])
        .arg(&signed_receipt)
        .arg("--json")
        .output()
        .unwrap();
    assert!(verify_artifact.status.success(), "{}", String::from_utf8_lossy(&verify_artifact.stderr));
    let verify_artifact_json: serde_json::Value = serde_json::from_slice(&verify_artifact.stdout).unwrap();
    assert_eq!(verify_artifact_json["receipt_verified"], true);
    assert_eq!(verify_artifact_json["receipt_signatures_verified"], 1);

    let mut tampered = signed_json;
    tampered["metadata_hash"] = serde_json::json!("00".repeat(32));
    std::fs::write(&tampered_receipt, serde_json::to_vec_pretty(&tampered).unwrap()).unwrap();
    let reject = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .arg("verify-receipt")
        .arg(&tampered_receipt)
        .args(["--metadata"])
        .arg(&metadata_path)
        .args(["--artifact"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(!reject.status.success(), "unexpected success: {}", String::from_utf8_lossy(&reject.stdout));
    let stderr = String::from_utf8_lossy(&reject.stderr);
    assert!(stderr.contains("metadata_hash"), "unexpected stderr: {stderr}");
}

#[test]
fn cellc_action_build_emits_builder_plan_json() {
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

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module demo::main;

pub resource Token has store, replace, relock, consume {
    amount: u64,
}

pub action mint(witness amount: u64) -> Token {

        create Token { amount: amount, }
}
"#,
    )
    .unwrap();

    let parse = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("--json")
        .arg("--parse")
        .arg("src/main.cell")
        .output()
        .unwrap();
    assert!(parse.status.success(), "stderr: {}", String::from_utf8_lossy(&parse.stderr));
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&parse.stdout).unwrap()["status"], "ok");

    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("action")
        .arg("build")
        .arg("--action")
        .arg("mint")
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["status"], "ok");
    assert_eq!(plan["policy"], "cellscript-action-builder-plan-v1");
    assert_eq!(plan["headless"], true);
    assert_eq!(plan["ui_scope"], "none");
    assert_eq!(plan["action"], "mint");
    assert_eq!(plan["target_profile"], "ckb");
    assert!(plan["entry_witness_abi"]["required"].as_bool().unwrap());
    assert_eq!(plan["builder_requirements"]["created_outputs"].as_array().unwrap().len(), 1);
    assert_eq!(plan["builder_requirements"]["action_scan_selectors"], plan["action_scan_selectors"]);
    let scan_selectors = &plan["action_scan_selectors"];
    assert_eq!(scan_selectors["schema"], "cellscript-action-scan-selectors-v0.21");
    assert_eq!(scan_selectors["source"], "transaction_runtime_input_requirements");
    assert_eq!(scan_selectors["evidence_level"], "compile-only");
    assert_eq!(scan_selectors["status"], "compile-checked-runtime-selectors");
    assert_eq!(scan_selectors["runtime_required_selector_count"], 0);
    assert!(scan_selectors["selector_count"].as_u64().is_some_and(|count| count >= 1));
    assert!(scan_selectors["non_claims"].as_array().is_some_and(|items| items.iter().any(|item| item == "does-not-query-live-cells")));
    let create_selector = scan_selectors["selectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|selector| selector["feature"].as_str().is_some_and(|feature| feature.starts_with("create-output:Token")))
        .expect("create-output selector");
    assert_eq!(create_selector["ckb_source"], "Output");
    assert_eq!(create_selector["role"], "transaction-output");
    assert_eq!(create_selector["selector"]["kind"], "output-cell-selector");
    assert_eq!(create_selector["selector"]["source"], "Output");
    assert_eq!(create_selector["requirement_status"], "checked-runtime");
    assert_eq!(create_selector["scan_status"], "verifier-covered");
    assert_eq!(create_selector["resolution"]["adapter_action"], "materialize-and-preserve-verifier-covered-shape");
    assert!(plan["ckb"]["capacity_evidence_contract"]["required"].as_bool().unwrap());
    assert_eq!(plan["transaction_draft"]["format"], "cellscript-ccc-transaction-draft-v1");
    assert_eq!(plan["transaction_draft"]["state"], "ActionPlan");
    assert_eq!(plan["transaction_draft"]["ccc_compatible"], true);
    assert_eq!(plan["transaction_draft"]["can_submit"], false);
    assert_eq!(plan["transaction_draft"]["ckb_vm_execution"], false);
    assert_eq!(plan["transaction_draft"]["tx_pool_acceptance"], false);
    assert_eq!(plan["transaction_draft"]["requires_live_cell_resolution"], true);
    assert_eq!(plan["transaction_draft"]["requires_packed_materialization"], true);
    assert_eq!(plan["transaction_draft"]["packed_materialization"]["transaction"], "ckb_types::packed::Transaction");
    assert_eq!(plan["transaction_draft"]["packed_materialization"]["script"], "ckb_types::packed::Script");
    assert_eq!(plan["transaction_draft"]["packed_materialization"]["out_point"], "ckb_types::packed::OutPoint");
    assert_eq!(plan["transaction_draft"]["packed_materialization"]["realizer"], "cellscript-ckb-adapter via ckb-sdk-rust or CCC");
    assert!(plan["transaction_draft"]["required_evidence"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item == "tx_pool_acceptance")));
    assert_eq!(plan["adapter_contract"]["schema"], "cellscript-ckb-adapter-contract-v0.19");
    assert_eq!(plan["adapter_contract"]["compiler_core_dependency"], "no-ckb-sdk-rust");
    assert_eq!(plan["adapter_contract"]["compiler_output_state"], "ActionPlan");
    assert_eq!(plan["adapter_contract"]["adapter_output_state"], "ResolvedActionTx");
    assert_eq!(plan["adapter_contract"]["accepted_output_state"], "AcceptedActionTx");
    assert_eq!(plan["adapter_contract"]["must_not_infer_protocol_semantics_from_action_name"], true);
    assert_eq!(plan["adapter_contract"]["witness_policy"]["entry_payload_abi"], "cellscript-entry-witness-v1");
    assert_eq!(plan["adapter_contract"]["witness_policy"]["placement_abi"], "cellscript-witnessargs-input-type-v2");
    assert_eq!(plan["adapter_contract"]["witness_policy"]["default_action_payload_field"], "input_type");
    assert_eq!(plan["adapter_contract"]["witness_policy"]["runtime_source"], "group-input-0-then-group-output-0");
    assert_eq!(plan["adapter_contract"]["witness_policy"]["raw_v1_compatible"], false);
    assert_eq!(plan["adapter_contract"]["witness_policy"]["lock_signature_policy"], "explicit-adapter-owned-do-not-overwrite");
    assert!(plan["adapter_contract"]["resolved_tx_required_fields"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item == "outputs_data") && items.iter().any(|item| item == "lineage")));
    assert_eq!(plan["adapter_contract"]["acceptance_report_template"]["schema"], "cellscript-ckb-action-acceptance-report-v0.19");
    assert_eq!(plan["adapter_contract"]["acceptance_report_template"]["state"], "AcceptedActionTx");
    assert_eq!(plan["adapter_contract"]["acceptance_report_template"]["action_selector"], "mint");
    assert!(plan["adapter_contract"]["acceptance_report_template"]["metadata_hash"].as_str().is_some_and(|hash| hash.len() == 64));
    assert!(plan["adapter_contract"]["acceptance_report_template"]["known_limitations"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item.as_str().is_some_and(|text| text.contains("Template only")))));
    assert_eq!(plan["preview"]["format"], "cellscript-action-preview-v1");
    assert_eq!(plan["preview"]["action"], "mint");
    assert!(plan["preview"]["warnings"].as_array().is_some_and(|warnings| !warnings.is_empty()));
}

#[test]
fn cellc_action_build_emits_runtime_required_scan_selectors() {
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

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module demo::main;

pub resource Token has store, consume {
    amount: u64,
}

pub action withdraw(input token: Token, witness fee: u64) -> Token {

        let amount = token.amount;
        let remaining = amount - fee;
        consume token;
        let out = create Token {
            amount: remaining,
        };
        return out;
}
"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("action")
        .arg("build")
        .arg("--action")
        .arg("withdraw")
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let scan_selectors = &plan["action_scan_selectors"];
    assert_eq!(scan_selectors["schema"], "cellscript-action-scan-selectors-v0.21");
    assert_eq!(scan_selectors["status"], "requires-runtime-resolution");
    assert_eq!(scan_selectors["runtime_required_selector_count"], 1);
    let selector = scan_selectors["selectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|selector| selector["feature"] == "resource-conservation:Token")
        .expect("Token resource-conservation selector");
    assert_eq!(selector["requirement_status"], "runtime-required");
    assert_eq!(selector["scan_status"], "requires-runtime-resolution");
    assert_eq!(selector["ckb_source"], "Transaction");
    assert_eq!(selector["selector"]["kind"], "transaction-selector");
    assert_eq!(selector["resolution"]["blocker_class"], "resource-conservation-proof-gap");
    assert_eq!(selector["resolution"]["adapter_action"], "resolve-or-reject-before-signing");
}

#[test]
fn cellc_action_build_emits_cellfabric_intent_envelope() {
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

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module demo::main;

pub resource Token has store, replace, relock, consume {
    amount: u64,
}

pub action mint(witness amount: u64) -> Token {

        create Token { amount: amount, }
}
"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("action")
        .arg("build")
        .arg("--action")
        .arg("mint")
        .arg("--fabric-intent")
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let envelope: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["schema"], "cellscript-cellfabric-intent-envelope-v0.20");
    assert_eq!(envelope["status"], "requires-runtime-binding");
    assert_eq!(envelope["bridge_boundary"]["kind"], "json-bridge");
    assert_eq!(envelope["bridge_boundary"]["cellscript_core_dependency"], "no-cell-fabric-rust-crate");
    assert_eq!(envelope["bridge_boundary"]["not_a_cellfabric_signed_intent"], true);
    assert_eq!(envelope["bridge_boundary"]["not_a_soft_confirmation"], true);
    assert_eq!(envelope["bridge_boundary"]["not_l1_finality"], true);

    let action_plan_hash = envelope["source"]["action_plan_hash"].as_str().expect("action plan hash");
    assert_eq!(action_plan_hash.len(), 64);
    assert_eq!(envelope["source"]["action"], "mint");
    assert_eq!(envelope["source"]["target_profile"], "ckb");
    assert_eq!(envelope["cellfabric_mapping"]["candidate_intent_action"], "App");
    assert_eq!(envelope["cellfabric_intent_template"]["domain"]["chain_id"], "ckb");
    assert_eq!(envelope["cellfabric_intent_template"]["action"]["kind"], "App");
    assert_eq!(envelope["cellfabric_intent_template"]["action"]["action"], "mint");
    assert_eq!(envelope["cellfabric_intent_template"]["action"]["payload_format"], "cellscript-action-plan-json-v1");
    assert_eq!(envelope["cellfabric_intent_template"]["action"]["payload_hash"], action_plan_hash);
    assert_eq!(envelope["cellfabric_intent_template"]["resources"]["status"], "template-only-runtime-outpoints-required");
    assert_eq!(envelope["cellfabric_intent_template"]["author"]["lock_script_hash"], serde_json::Value::Null);
    assert_eq!(envelope["cellfabric_intent_template"]["auth_mode"], "CoSignConcreteTx");
    assert!(envelope["resource_access_template"]["hard_conflicts"]["runtime_input_requirements"].as_array().is_some());
    assert!(envelope["resource_access_template"]["app_conflict_key_templates"].as_array().is_some());
    assert!(envelope["required_runtime_evidence"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item == "resolved_consumed_outpoints")
            && items.iter().any(|item| item == "l1_status_observation")));
    assert!(envelope["non_claims"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item.as_str().is_some_and(|text| text.contains("does not soft-confirm")))));
    assert_eq!(envelope["action_plan"]["policy"], "cellscript-action-builder-plan-v1");
    assert_eq!(envelope["action_plan"]["transaction_draft"]["state"], "ActionPlan");
}

#[test]
fn cellc_generated_builder_without_schemas_imports_and_creates_a_plan() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("empty_schema.cell");
    std::fs::write(&source, "module empty_schema;\npub action ping() -> u64 {  return 0; }\n").unwrap();
    let package = temp.path().join("sdk");
    let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["gen-builder", "--target", "typescript", "--target-profile", "ckb"])
        .arg(&source)
        .arg("--output")
        .arg(&package)
        .output()
        .unwrap();
    assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
    let smoke = package.join("smoke.mjs");
    std::fs::write(
        &smoke,
        "import assert from 'node:assert/strict';\n\
         import { protocolBundleArtifactIdentity, planPing } from './src/index.ts';\n\
         assert.deepEqual(protocolBundleArtifactIdentity.schemaContracts, []);\n\
         assert.equal(planPing({}).canSubmit, false);\n",
    )
    .unwrap();
    let imported = Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&smoke)
        .output()
        .expect("generated-builder execution requires Node with TypeScript stripping, as do the ZK gate vectors");
    assert!(imported.status.success(), "generated SDK import failed: {}", String::from_utf8_lossy(&imported.stderr));
    let generated_tests =
        std::fs::read_to_string(package.join("test/builder.test.mjs")).unwrap().replace("../dist/index.js", "../src/index.ts");
    let test_path = package.join("test/schema-free.test.mjs");
    std::fs::write(&test_path, generated_tests).unwrap();
    let tested = Command::new("node").args(["--experimental-strip-types", "--test"]).arg(test_path).output().unwrap();
    assert!(
        tested.status.success(),
        "generated schema-free SDK tests failed: {}\n{}",
        String::from_utf8_lossy(&tested.stdout),
        String::from_utf8_lossy(&tested.stderr)
    );
}

#[test]
fn cellc_gen_builder_typescript_emits_package_scaffold() {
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

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module demo::main;

pub resource Token has store, replace, relock, consume {
    amount: u64,
}

pub action mint(witness amount: u64, witness owner: Address) -> Token {

        create Token { amount: amount, }
}
"#,
    )
    .unwrap();

    let metadata_path = root.join("mint.meta.json");
    let metadata = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("metadata")
        .arg("--output")
        .arg(&metadata_path)
        .output()
        .unwrap();
    assert!(metadata.status.success(), "stderr: {}", String::from_utf8_lossy(&metadata.stderr));

    let output_dir = root.join("generated-builder");
    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--action")
        .arg("mint")
        .arg("--output")
        .arg(&output_dir)
        .arg("--package-name")
        .arg("@demo/token-builder")
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));

    let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(summary["status"], "ok");
    assert_eq!(summary["schema"], "cellscript-generated-builder-summary-v0.20");
    assert_eq!(summary["target"], "typescript");
    assert_eq!(summary["package_name"], "@demo/token-builder");
    assert_eq!(summary["action_count"], 1);
    assert_eq!(summary["actions"][0], "mint");
    assert!(summary["metadata_hash"].as_str().is_some_and(|hash| hash.len() == 64));
    assert_eq!(summary["cell_data_codec_abi"], "molecule");
    assert_eq!(summary["raw_cell_data_required"], false);
    assert_eq!(summary["protocol_bundle_api_schema"], "cellscript-protocol-bundle-v1");
    assert_eq!(summary["protocol_bundle_artifact_binding_schema"], "cellscript-protocol-bundle-artifact-binding-v1");
    assert_eq!(summary["exact_script_handle_receipt_schema"], "cellscript-exact-script-handle-receipt-v3");
    assert_eq!(summary["exact_script_handle_value_schema"], "cellscript-exact-script-handle-value-v1");
    assert_eq!(summary["exact_script_handle_encoding"], "CSHDLv1-fixed-202");
    assert_eq!(summary["protocol_bundle_closed_role_schema"], "cellscript-protocol-closed-role-v1");
    assert_eq!(summary["resumable_external_signing"], true);
    assert_eq!(summary["private_keys_in_generated_api"], false);

    let package_json: serde_json::Value = serde_json::from_slice(&std::fs::read(output_dir.join("package.json")).unwrap()).unwrap();
    assert_eq!(package_json["name"], "@demo/token-builder");
    assert_eq!(package_json["type"], "module");
    assert_eq!(package_json["scripts"]["build"], "tsc -p tsconfig.json");
    assert_eq!(package_json["scripts"]["test"], "npm run build && node --test test/*.test.mjs");

    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_dir.join("cellscript-builder-manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["schema"], "cellscript-generated-action-builder-v1");
    assert_eq!(manifest["target"], "typescript");
    assert_eq!(manifest["actions"][0]["name"], "mint");
    assert_eq!(manifest["cell_data_codec_manifest"]["schema"], "cellscript-cell-data-codec-manifest-v2");
    assert_eq!(manifest["cell_data_codec_manifest"]["abi"], "molecule");
    assert_eq!(manifest["cell_data_codec_manifest"]["raw_bytes_required"], false);
    assert_eq!(
        manifest["cell_data_codec_manifest"]["molecule_schema_manifest_hash"],
        manifest["molecule_schema_manifest"]["manifest_hash"]
    );
    assert_eq!(manifest["runtime_contract"]["requires_live_cell_resolution"], true);
    assert_eq!(manifest["runtime_contract"]["requires_dry_run_before_submit"], true);
    assert_eq!(manifest["runtime_contract"]["requires_cell_data_codec_materialization"], true);
    assert_eq!(manifest["runtime_contract"]["requires_external_cell_data_codec_adapter"], false);
    assert_eq!(manifest["runtime_contract"]["cell_data_codec_abi"], "molecule");
    assert_eq!(manifest["runtime_contract"]["must_not_infer_protocol_semantics_from_action_name"], true);
    assert_eq!(manifest["runtime_contract"]["action_scan_selectors_schema"], "cellscript-action-scan-selectors-v0.21");
    assert_eq!(manifest["runtime_contract"]["action_scan_selector_source"], "transaction_runtime_input_requirements");
    assert_eq!(manifest["actions"][0]["action_scan_selectors"]["schema"], "cellscript-action-scan-selectors-v0.21");
    assert_eq!(manifest["actions"][0]["action_scan_selectors"]["source"], "transaction_runtime_input_requirements");
    assert_eq!(manifest["protocol_bundle_contract"]["schema"], "cellscript-protocol-bundle-v1");
    assert_eq!(manifest["protocol_bundle_contract"]["closed_role_schema"], "cellscript-protocol-closed-role-v1");
    assert_eq!(manifest["protocol_bundle_contract"]["exact_handle_receipt_schema"], "cellscript-exact-script-handle-receipt-v3");
    assert_eq!(manifest["protocol_bundle_contract"]["exact_handle_value_schema"], "cellscript-exact-script-handle-value-v1");
    assert_eq!(manifest["protocol_bundle_contract"]["exact_handle_encoding"], "CSHDLv1-fixed-202");
    assert_eq!(manifest["protocol_bundle_contract"]["exact_handle_hash_algorithm"], "ckb-blake2b-256");
    assert_eq!(manifest["protocol_bundle_contract"]["exact_handle_hash_personalization"], "ckb-default-hash");
    assert!(manifest["runtime_abi_hash"].as_str().is_some());
    assert!(manifest["target_profile_hash"].as_str().is_some());
    assert_eq!(manifest["protocol_bundle_contract"]["runtime_adapter"], "cellscript-ckb-adapter");
    assert_eq!(manifest["protocol_bundle_contract"]["private_keys"], "never-in-bundle-or-evidence");
    assert_eq!(manifest["protocol_bundle_contract"]["states"].as_array().unwrap().len(), 9);
    assert_eq!(manifest["protocol_bundle_contract"]["states"][8], "ConfirmedProtocolBundleTx");
    assert_eq!(
        manifest["actions"][0]["action_scan_selectors"]["selector_count"],
        manifest["actions"][0]["runtime_input_requirements"]
    );
    assert!(manifest["runtime_error_catalog"]
        .as_array()
        .is_some_and(|errors| errors.iter().any(|error| { error["code"] == 25 && error["name"] == "entry-witness-abi-invalid" })));

    let index_ts = std::fs::read_to_string(output_dir.join("src").join("index.ts")).unwrap();
    assert!(index_ts.contains("ACTION_SCAN_SELECTORS_SCHEMA"), "{index_ts}");
    assert!(index_ts.contains("actionScanSelectors"), "{index_ts}");
    assert!(index_ts.contains("scanSelectorEvidence"), "{index_ts}");
    assert!(index_ts.contains("assertScanSelectorEvidence"), "{index_ts}");
    assert!(index_ts.contains("duplicate selector_index"), "{index_ts}");
    assert!(index_ts.contains("seenEvidenceIndexes"), "{index_ts}");
    assert!(index_ts.contains("missing for selector"), "{index_ts}");
    assert!(index_ts.contains("unexpected for selector"), "{index_ts}");
    assert!(index_ts.contains("export interface MintParams"), "{index_ts}");
    assert!(index_ts.contains("amount: bigint | number | string;"), "{index_ts}");
    assert!(index_ts.contains("owner: HexString | Uint8Array;"), "{index_ts}");
    assert!(index_ts.contains("export function planMint"), "{index_ts}");
    assert!(index_ts.contains("createActionBuilder"), "{index_ts}");
    assert!(index_ts.contains("ActionBuilderResult"), "{index_ts}");
    assert!(index_ts.contains("submittedTxHashFromRuntime"), "{index_ts}");
    assert!(index_ts.contains("CellScript builder runtime missing dryRun adapter"), "{index_ts}");
    assert!(index_ts.contains("runtimeErrorCatalog"), "{index_ts}");
    assert!(index_ts.contains("explainCellScriptRuntimeError"), "{index_ts}");
    assert!(index_ts.contains("runtimeErrorContextForAction"), "{index_ts}");
    assert!(index_ts.contains("deployment record has no status"), "{index_ts}");
    assert!(index_ts.contains("deployment status is"), "{index_ts}");
    assert!(index_ts.contains("validateCellScriptDeploymentTrust"), "{index_ts}");
    assert!(index_ts.contains("publisher_signature required by trust policy"), "{index_ts}");
    assert!(index_ts.contains("live deployment evidence deployment_status"), "{index_ts}");
    assert!(index_ts.contains("canSubmit: false"), "{index_ts}");
    assert!(index_ts.contains("live_cell_availability"), "{index_ts}");
    assert!(index_ts.contains("export const cellDataCodecManifest"), "{index_ts}");
    assert!(index_ts.contains("cellDataCodecManifest,"), "{index_ts}");
    assert!(index_ts.contains("cell_data_codec_materialization"), "{index_ts}");
    assert!(index_ts.contains("export const metadata = {"), "{index_ts}");
    assert!(!index_ts.contains("import metadataJson"), "{index_ts}");
    assert!(index_ts.contains("PROTOCOL_BUNDLE_ARTIFACT_BINDING_SCHEMA"), "{index_ts}");
    assert!(index_ts.contains("bindProtocolBundleArtifact"), "{index_ts}");
    assert!(index_ts.contains("PROTOCOL_CLOSED_ROLE_SCHEMA"), "{index_ts}");
    assert!(index_ts.contains("bindClosedProtocolRole"), "{index_ts}");
    assert!(index_ts.contains("schemaContracts"), "{index_ts}");
    assert!(index_ts.contains("EXACT_SCRIPT_HANDLE_RECEIPT_SCHEMA"), "{index_ts}");
    assert!(index_ts.contains("bindCheckedExactScriptHandle"), "{index_ts}");
    assert!(index_ts.contains("exactScriptHandleFromCheckedBundle"), "{index_ts}");
    assert!(index_ts.contains("deploymentLineHandleFromCheckedBundle"), "{index_ts}");
    assert!(index_ts.contains("deploymentLineHandleEvidence"), "{index_ts}");
    assert!(index_ts.contains("CSHDLv1-fixed-202"), "{index_ts}");
    assert!(index_ts.contains("createProtocolBundleClient"), "{index_ts}");
    assert!(index_ts.contains("ProtocolBundleSigningRequest"), "{index_ts}");
    assert!(index_ts.contains("ProtocolBundleConfirmationPolicy"), "{index_ts}");
    assert!(index_ts.contains("ConfirmedProtocolBundleTx"), "{index_ts}");
    assert!(index_ts.contains("privateKeysIncluded: false"), "{index_ts}");

    let builder_test = std::fs::read_to_string(output_dir.join("test").join("builder.test.mjs")).unwrap();
    assert!(builder_test.contains("node:test"), "{builder_test}");
    assert!(builder_test.contains("plans all generated actions without submitting"), "{builder_test}");
    assert!(builder_test.contains("actionScanSelectors.schema"), "{builder_test}");
    assert!(builder_test.contains("selectorEvidenceForPlan"), "{builder_test}");
    assert!(builder_test.contains("scanSelectorEvidence.role mismatch"), "{builder_test}");
    assert!(builder_test.contains("scanSelectorEvidence.source missing"), "{builder_test}");
    assert!(builder_test.contains("duplicate selector_index"), "{builder_test}");
    assert!(builder_test.contains("delegates live-cell resolution and transaction build to runtime"), "{builder_test}");
    assert!(builder_test.contains("delegates dry-run and submit modes to runtime"), "{builder_test}");
    assert!(builder_test.contains("rejects missing runtime adapters and malformed runtime shapes"), "{builder_test}");
    assert!(builder_test.contains("maps runtime errors to action field context"), "{builder_test}");
    assert!(builder_test.contains("rejects mismatched lockfile identity"), "{builder_test}");
    assert!(builder_test.contains("rejects mismatched deployment identity"), "{builder_test}");
    assert!(builder_test.contains("trust policy requires a deployment record"), "{builder_test}");
    assert!(builder_test.contains("resumable ProtocolBundle runtime state machine without private keys"), "{builder_test}");
    assert!(builder_test.contains("shared-token"), "{builder_test}");
    assert!(builder_test.contains("bindCheckedExactScriptHandle"), "{builder_test}");

    let generated_metadata: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_dir.join("src").join("metadata.json")).unwrap()).unwrap();
    assert_eq!(generated_metadata["actions"][0]["name"], "mint");
    assert_eq!(generated_metadata["cell_data_codec_manifest"], manifest["cell_data_codec_manifest"]);
}

#[test]
fn cellc_gen_builder_preserves_typed_temporal_scalar_domains() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "temporal-builder"
version = "0.1.0"

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module temporal_builder::main;

pub action schedule(
    witness epoch: EpochNumber,
    witness duration: EpochDuration,
    witness block: BlockNumber,
    witness length: EpochLength,
    witness timestamp: TimestampMillis,
    witness encoded: EncodedSince,
    witness decoded: DecodedSince,
    witness absolute_block: AbsoluteBlockSince,
    witness absolute_epoch: AbsoluteEpochSince,
    witness absolute_timestamp: AbsoluteTimestampSince,
    witness relative_block: RelativeBlockSince,
    witness relative_epoch: RelativeEpochSince,
    witness relative_timestamp: RelativeTimestampSince,
) -> bool {

        return (epoch == epoch)
            && (duration == duration)
            && (block == block)
            && (length == length)
            && (timestamp == timestamp)
            && (ckb::since_to_raw(encoded) == ckb::since_to_raw(decoded))
            && (ckb::since_to_raw(absolute_block) == ckb::since_to_raw(relative_block))
            && (ckb::since_to_raw(absolute_epoch) == ckb::since_to_raw(relative_epoch))
            && (ckb::since_to_raw(absolute_timestamp) == ckb::since_to_raw(relative_timestamp));
}
"#,
    )
    .unwrap();

    let metadata_path = root.join("temporal.meta.json");
    let metadata_output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("metadata")
        .arg("--output")
        .arg(&metadata_path)
        .output()
        .unwrap();
    assert!(metadata_output.status.success(), "stderr: {}", String::from_utf8_lossy(&metadata_output.stderr));

    let metadata: serde_json::Value = serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
    let params = metadata["actions"][0]["params"].as_array().unwrap();
    assert_eq!(params.len(), 13);
    assert!(params.iter().all(|param| param["schema_pointer_abi"] == false && param["schema_length_abi"] == false));

    let output_dir = root.join("generated-builder");
    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--output")
        .arg(&output_dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));

    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_dir.join("cellscript-builder-manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["runtime_contract"]["temporal_interface"]["schema"], "cellscript-ckb-temporal-interface-v1");
    assert_eq!(manifest["runtime_contract"]["temporal_interface"]["since_abi"], "ckb-since-rfc0017-typed-v1");

    let index_ts = std::fs::read_to_string(output_dir.join("src").join("index.ts")).unwrap();
    assert!(index_ts.contains("export type CellScriptTemporalDomain ="), "{index_ts}");
    assert!(index_ts.contains("export function temporalValue"), "{index_ts}");
    assert!(index_ts.contains("temporalContract: typeof temporalContract;"), "{index_ts}");
    assert!(index_ts.contains("epoch: EpochNumber;"), "{index_ts}");
    assert!(index_ts.contains("duration: EpochDuration;"), "{index_ts}");
    assert!(index_ts.contains("encoded: EncodedSince;"), "{index_ts}");
    assert!(index_ts.contains("absolute_epoch: AbsoluteEpochSince;"), "{index_ts}");
    assert!(index_ts.contains("relative_timestamp: RelativeTimestampSince;"), "{index_ts}");
}

#[test]
fn cellc_gen_builder_preserves_dynamic_runtime_index_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "dynamic-index-builder"
version = "0.1.0"

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module dynamic_index_builder::main;

pub resource Token has store { amount: u64, }

pub action inspect(witness source_index: u64) -> u64 {
    let input = ckb::input::<Token>(source_index);
    return input.capacity;
}
"#,
    )
    .unwrap();

    let metadata_path = root.join("inspect.meta.json");
    let metadata_output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("metadata")
        .arg("--output")
        .arg(&metadata_path)
        .output()
        .unwrap();
    assert!(metadata_output.status.success(), "stderr: {}", String::from_utf8_lossy(&metadata_output.stderr));

    let metadata: serde_json::Value = serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
    assert_eq!(metadata["metadata_schema_version"], cellscript::METADATA_SCHEMA_VERSION);
    assert_eq!(metadata["runtime"]["ckb_runtime_access_provenance_contract"], "cellscript-ckb-runtime-access-provenance-v2");
    let dynamic_access = metadata["actions"][0]["ckb_runtime_accesses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|access| access["operation"] == "source-input")
        .expect("source-input access");
    assert!(dynamic_access.get("index").is_none());
    assert_eq!(dynamic_access["provenance"]["source"]["resolved_source"], "Input");
    assert_eq!(dynamic_access["provenance"]["index"]["kind"], "dynamic");
    assert_eq!(dynamic_access["provenance"]["index"]["binding"], "source_index");
    assert_eq!(dynamic_access["provenance"]["index"]["max_inclusive"], u64::from(u32::MAX));

    let output_dir = root.join("generated-builder");
    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--output")
        .arg(&output_dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));

    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_dir.join("cellscript-builder-manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["runtime_contract"]["runtime_access_provenance"], "cellscript-ckb-runtime-access-provenance-v2");
    assert_eq!(manifest["actions"][0]["runtime_accesses"][0]["provenance"]["contract"], "cellscript-ckb-runtime-access-provenance-v2");

    let index_ts = std::fs::read_to_string(output_dir.join("src").join("index.ts")).unwrap();
    assert!(index_ts.contains("export const runtimeAccessProvenanceContract"), "{index_ts}");
    assert!(index_ts.contains("assertRuntimeAccessParams"), "{index_ts}");
    assert!(index_ts.contains("exceeds max_inclusive"), "{index_ts}");
    assert!(index_ts.contains("4294967295"), "{index_ts}");
    let builder_test = std::fs::read_to_string(output_dir.join("test").join("builder.test.mjs")).unwrap();
    assert!(builder_test.contains("dynamicIndexCases"), "{builder_test}");
    assert!(builder_test.contains("rejects dynamic source indexes above their declared bound"), "{builder_test}");
}

#[test]
fn cellc_gen_builder_emits_executable_bounded_output_plan_contract() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "bounded-output-builder"
version = "0.1.0"

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(root.join("src/main.cell"), include_str!("../fixtures/bounded_output_plan.cell")).unwrap();

    let metadata_path = root.join("verify.meta.json");
    let metadata_output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .args(["metadata", "--output"])
        .arg(&metadata_path)
        .output()
        .unwrap();
    assert!(metadata_output.status.success(), "stderr: {}", String::from_utf8_lossy(&metadata_output.stderr));

    let output_dir = root.join("generated-builder");
    let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .args(["gen-builder", "--target", "typescript", "--metadata"])
        .arg(&metadata_path)
        .args(["--action", "verify", "--output"])
        .arg(&output_dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(generated.status.success(), "stderr: {}", String::from_utf8_lossy(&generated.stderr));

    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_dir.join("cellscript-builder-manifest.json")).unwrap()).unwrap();
    let contract = &manifest["actions"][0]["bounded_output_plans"][0];
    assert_eq!(contract["schema"], "cellscript-bounded-output-plan-contract");
    assert_eq!(contract["binding"], "plans");
    assert_eq!(contract["max_elements"], 3);
    assert_eq!(contract["ordering"], "plan-index-equals-group-output-index");
    assert_eq!(contract["identity_policy"], "fresh-output-outpoint-plus-type-group-ordinal");

    let index_ts = std::fs::read_to_string(output_dir.join("src/index.ts")).unwrap();
    assert!(index_ts.contains("encodeBoundedOutputPlanV1"), "{index_ts}");
    assert!(index_ts.contains("materializeBoundedOutputPlanV1"), "{index_ts}");
    assert!(index_ts.contains("boundedOutputPlans"), "{index_ts}");
    assert!(index_ts.contains("ProtocolBundleBoundedOutputPlanEvidence"), "{index_ts}");
    assert_eq!(
        manifest["protocol_bundle_contract"]["bounded_output_plan_evidence_schema"],
        "cellscript-bounded-output-plan-evidence-v1"
    );
    let builder_test = std::fs::read_to_string(output_dir.join("test/builder.test.mjs")).unwrap();
    assert!(builder_test.contains("encodes and materializes bounded output plans with exact order and length"), "{builder_test}");
    assert!(builder_test.contains("wrongMagic"), "{builder_test}");
    assert!(builder_test.contains("trailing"), "{builder_test}");
}

#[test]
fn cellc_gen_builder_preserves_bounded_witness_owner_contract() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "bounded-witness-builder"
version = "0.1.0"

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module bounded_witness_builder::main;

pub action inspect() -> u64 {

        let witness_args = witness::args(0);
        let lock = witness::bounded_lock(witness_args, 64);
        require lock.size <= 64;
        return 0;
}
"#,
    )
    .unwrap();

    let metadata_path = root.join("inspect.meta.json");
    let metadata_output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("metadata")
        .arg("--output")
        .arg(&metadata_path)
        .output()
        .unwrap();
    assert!(metadata_output.status.success(), "stderr: {}", String::from_utf8_lossy(&metadata_output.stderr));

    let metadata: serde_json::Value = serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
    assert_eq!(metadata["metadata_schema_version"], cellscript::METADATA_SCHEMA_VERSION);
    let handle = metadata["runtime"]["transaction_view_handles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|handle| handle["handle_type"] == "WitnessBytesView<lock,64>")
        .expect("bounded lock handle");
    assert_eq!(handle["witness_owner"], "lock");
    assert_eq!(handle["max_bytes"], 64);
    assert_eq!(handle["provenance"]["range"]["length"]["max_inclusive"], 64);

    let output_dir = root.join("generated-builder");
    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--output")
        .arg(&output_dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));

    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_dir.join("cellscript-builder-manifest.json")).unwrap()).unwrap();
    let generated_handle = manifest["transaction_view_handles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|handle| handle["handle_type"] == "WitnessBytesView<lock,64>")
        .expect("generated bounded lock handle");
    assert_eq!(generated_handle["witness_owner"], "lock");
    assert_eq!(generated_handle["max_bytes"], 64);
    assert!(manifest["actions"][0]["runtime_accesses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|access| access["operation"] == "witness-bounded-lock-size"));

    let index_ts = std::fs::read_to_string(output_dir.join("src").join("index.ts")).unwrap();
    assert!(index_ts.contains("export const transactionViewHandles"), "{index_ts}");
    assert!(index_ts.contains("WitnessBytesView<lock,64>"), "{index_ts}");
    assert!(index_ts.contains("\"witness_owner\": \"lock\""), "{index_ts}");
    assert!(index_ts.contains("\"max_bytes\": 64"), "{index_ts}");
}

#[test]
fn cellc_gen_builder_preserves_zero_lock_signing_message_domain() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "sighash-zero-lock-builder"
version = "0.1.0"

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module sighash_zero_lock_builder::main;

pub action inspect() -> u64 {

        let digest = env::sighash_all_zero_lock(4, 8, 4, 4096);
        let expected = witness::lock_exact32(source::input(0));
        require Hash::from_sighash_all(digest).0 == expected;
        return 0;
}
"#,
    )
    .unwrap();

    let metadata_path = root.join("inspect.meta.json");
    let metadata_output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("metadata")
        .arg("--output")
        .arg(&metadata_path)
        .output()
        .unwrap();
    assert!(metadata_output.status.success(), "stderr: {}", String::from_utf8_lossy(&metadata_output.stderr));

    let output_dir = root.join("generated-builder");
    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--output")
        .arg(&output_dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));

    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_dir.join("cellscript-builder-manifest.json")).unwrap()).unwrap();
    let domain = &manifest["signing_message_domains"][0];
    assert_eq!(domain["contract"], "cellscript-ckb-sighash-all-zero-lock-v1");
    assert_eq!(domain["max_group_inputs"], 4);
    assert_eq!(domain["max_inputs"], 8);
    assert_eq!(domain["max_extra_witnesses"], 4);
    assert_eq!(domain["max_witness_bytes"], 4096);
    assert_eq!(manifest["runtime_contract"]["requires_pre_signing_witness_placement"], true);

    let index_ts = std::fs::read_to_string(output_dir.join("src").join("index.ts")).unwrap();
    assert!(index_ts.contains("export const signingMessageDomains"), "{index_ts}");
    assert!(index_ts.contains("cellscript-ckb-sighash-all-zero-lock-v1"), "{index_ts}");
    assert!(index_ts.contains("signingMessageDomains: typeof signingMessageDomains"), "{index_ts}");
}

#[test]
fn cellc_gen_builder_typescript_declares_raw_cell_data_codec_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "raw-codec-demo"
version = "0.1.0"

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module raw_codec_demo::main;

pub action inspect() -> u64 {

        let input = source::group_input(0);
        let quantity = ckb::cell_data_u32_le(input, 0);
        let amount = ckb::cell_data_u64_le(input, 4);
        if quantity != 7 {
            return 90;
        }
        return amount;
}
"#,
    )
    .unwrap();

    let metadata_path = root.join("inspect.meta.json");
    let metadata = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("metadata")
        .arg("--output")
        .arg(&metadata_path)
        .output()
        .unwrap();
    assert!(metadata.status.success(), "stderr: {}", String::from_utf8_lossy(&metadata.stderr));

    let output_dir = root.join("generated-builder");
    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--output")
        .arg(&output_dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));

    let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(summary["cell_data_codec_abi"], "molecule+raw-bytes-v1");
    assert_eq!(summary["raw_cell_data_required"], true);

    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_dir.join("cellscript-builder-manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["cell_data_codec_manifest"]["abi"], "molecule+raw-bytes-v1");
    assert_eq!(manifest["cell_data_codec_manifest"]["raw_bytes_required"], true);
    assert!(manifest["cell_data_codec_manifest"]["raw_runtime_accesses"]
        .as_array()
        .is_some_and(|accesses| accesses.iter().any(|access| access["binding"] == "ckb::cell_data_u32_le")
            && accesses.iter().any(|access| access["binding"] == "ckb::cell_data_u64_le")));
    assert_eq!(manifest["runtime_contract"]["requires_external_cell_data_codec_adapter"], true);
    assert_eq!(manifest["runtime_contract"]["cell_data_codec_abi"], "molecule+raw-bytes-v1");

    let index_ts = std::fs::read_to_string(output_dir.join("src").join("index.ts")).unwrap();
    assert!(index_ts.contains("export const cellDataCodecManifest"), "{index_ts}");
    assert!(index_ts.contains("molecule+raw-bytes-v1"), "{index_ts}");
    assert!(index_ts.contains("cell_data_codec_materialization"), "{index_ts}");
}

#[test]
fn cellc_gen_builder_distinguishes_frozen_finance_graph_and_build_identity() {
    let fixture = fixtures::examples();
    let root = fixture.path().join("finance/concentrated-pool");
    let cellc = || {
        let mut command = cellc_command();
        command.current_dir(&root);
        command
    };
    let report = |output: std::process::Output| {
        assert!(output.status.success(), "{} {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    lock_package(&root);
    let lock_path = root.join("Cell.lock");
    let frozen_lock = std::fs::read_to_string(&lock_path).unwrap();
    let frozen = report(cellc().args(["build", "--frozen", "--production", "--entry-action", "verify", "--json"]).output().unwrap());
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), frozen_lock);
    let metadata_path = frozen["metadata"].as_str().unwrap();
    let artifact_path = frozen["artifact"].as_str().unwrap();
    let metadata = std::fs::read(metadata_path).unwrap();
    let elf = std::fs::read(artifact_path).unwrap();
    let generate = |output, verify_lock| {
        let mut command = cellc();
        command.args(["gen-builder", "--metadata", metadata_path, "--target", "typescript", "--output", output, "--json"]);
        if verify_lock {
            command.args(["--lockfile", "Cell.lock"]);
        }
        command.output().unwrap()
    };
    let rejected = generate("rejected-sdk", true);
    assert!(!rejected.status.success());
    assert!(!root.join("rejected-sdk").exists());
    let diagnostics: serde_json::Value = serde_json::from_slice(&rejected.stdout).unwrap();
    let diagnostic = diagnostics["diagnostics"][0]["message"].as_str().unwrap();
    assert!(diagnostic.contains("[package_build]") && diagnostic.contains("cellc build --locked --offline"), "{diagnostic}");
    assert!(!diagnostic.contains("source_hash mismatch"), "{diagnostic}");
    let metadata_only = report(generate("metadata-sdk", false));
    assert_eq!(metadata_only["lockfile_verified"], false);

    let locked = report(cellc().args(["build", "--locked", "--offline", "--production", "--entry-action", "verify", "--json"]).output().unwrap());
    let verified = report(generate("verified-sdk", true));
    assert_eq!(locked["artifact_hash"], frozen["artifact_hash"]);
    assert_eq!(std::fs::read(artifact_path).unwrap(), elf);
    assert_eq!(std::fs::read(metadata_path).unwrap(), metadata);
    assert_eq!(verified["lockfile_verified"], true);
    assert_eq!(verified["metadata_hash"], metadata_only["metadata_hash"]);
    let mut written: toml::Value = toml::from_str(&std::fs::read_to_string(lock_path).unwrap()).unwrap();
    assert_eq!(written.as_table_mut().unwrap().remove("package_build").unwrap()["artifact_hash"].as_str().unwrap(), frozen["artifact_hash"].as_str().unwrap());
    let package = written.get_mut("package").unwrap().as_table_mut().unwrap();
    let compiler_source_hash = package.remove("compiler_source_hash").unwrap();
    assert_eq!(compiler_source_hash.as_str().unwrap(), frozen["source_hash"].as_str().unwrap());
    assert_ne!(package["source_hash"], compiler_source_hash);
    assert_eq!(written, toml::from_str::<toml::Value>(&frozen_lock).unwrap(), "locked build changed the dependency pin");
}

#[test]
fn frozen_finance_authoring_separates_developer_and_architect_assurance() {
    let fixture = fixtures::examples();
    let root = fixture.path().join("finance/price-gated-escrow");
    lock_package(&root);
    let lock_path = root.join("Cell.lock");
    let frozen_lock = std::fs::read(&lock_path).unwrap();
    let run = |args: &[&str]| cellc_command().current_dir(&root).args(args).arg("--json").output().unwrap();
    let report = |args: &[&str]| {
        let output = run(args);
        assert!(output.status.success(), "{args:?}: {} {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let artifact = "price-gated-escrow";
    let developer = report(&["check", "--frozen", "--artifact", artifact, "--deny-fail-closed"]);
    let architect = report(&["check", "--frozen", "--artifact", artifact, "--deny-fail-closed", "--artifact-assurance", "independent"]);
    assert_eq!(developer["checked_targets"][0]["artifact_assurance"], "not-requested");
    assert_eq!(architect["checked_targets"][0]["artifact_assurance"], "emitted");
    assert_eq!(developer["checked_targets"][0]["constraints"], architect["checked_targets"][0]["constraints"]);
    let rejected = run(&["check", "--frozen", "--artifact", artifact, "--production", "--artifact-assurance", "compiled"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stdout).contains("production checks require independent artifact assurance"));

    let developer = report(&["gen-builder", "--frozen", "--artifact", artifact, "--target", "typescript", "--output", "developer"]);
    assert_eq!(developer["artifact_assurance"], "not-requested");
    assert_eq!(developer["source_lock_frozen"], true);
    assert_eq!(developer["lockfile_verified"], false);
    let architect = report(&["gen-builder", "--frozen", "--artifact", artifact, "--target", "typescript", "--output", "architect", "--artifact-assurance", "independent"]);
    assert_eq!(architect["artifact_assurance"], "emitted");
    assert_eq!(architect["source_lock_frozen"], true);
    let read = |directory: &str| {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(root.join(directory).join("cellscript-builder-manifest.json")).unwrap()).unwrap()
    };
    let developer = read("developer");
    let architect = read("architect");
    assert_eq!(developer["artifact_assurance"], "compiled");
    assert!(developer["verified_bundle_id"].is_null());
    assert!(architect["verified_bundle_id"].is_string());
    for field in ["artifact_hash", "interface_hash", "runtime_abi_hash", "entry_witness_contract", "actions"] {
        assert!(!developer[field].is_null(), "missing developer {field}");
        assert_eq!(developer[field], architect[field], "assurance changed {field}");
    }
    let build = report(&["build", "--frozen", "--artifact", artifact, "--deny-fail-closed", "--artifact-assurance", "compiled"]);
    let elf = build["artifact"].as_str().unwrap();
    let developer_elf = std::fs::read(elf).unwrap();
    assert_eq!(developer["artifact_hash"], build["artifact_hash"]);
    for suffix in ["lowering", "sourcemap"] {
        assert!(!std::path::Path::new(&format!("{elf}.{suffix}.json")).exists());
    }
    let rejected = run(&["verify-artifact", elf, "--production", "--verify-sources"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stdout).contains("built without independent verification evidence"));

    report(&["build", "--frozen", "--artifact", artifact, "--production", "--artifact-assurance", "independent"]);
    assert_eq!(std::fs::read(elf).unwrap(), developer_elf);
    let verified = report(&["verify-artifact", elf, "--production", "--verify-sources"]);
    assert_eq!(verified["structural_verification"], "verified");
    assert_eq!(verified["sources_verified"], true);
    assert_eq!(std::fs::read(&lock_path).unwrap(), frozen_lock);
    std::fs::remove_file(lock_path).unwrap();
    let rejected = run(&["gen-builder", "--frozen", "--artifact", artifact, "--target", "typescript", "--output", "missing-lock"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stdout).contains("gen-builder --frozen requires Cell.lock"));
    assert!(!root.join("missing-lock").exists());
}

#[test]
fn cellc_gen_builder_lockfile_identity_fails_closed() {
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

[build]
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.cell"),
        r#"
module demo::main;

pub resource Token has store, replace, relock, consume {
    amount: u64,
}

pub action mint(witness amount: u64, witness owner: Address) -> Token {

        create Token { amount: amount, }
}
"#,
    )
    .unwrap();

    let metadata_path = root.join("mint.meta.json");
    let metadata_output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("metadata")
        .arg("--output")
        .arg(&metadata_path)
        .output()
        .unwrap();
    assert!(metadata_output.status.success(), "stderr: {}", String::from_utf8_lossy(&metadata_output.stderr));

    let metadata: cellscript::CompileMetadata = serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
    let build_info = locked_build_from_metadata_for_test(&metadata);
    let deployment_network = "aggron4";
    let deployment_code_hash = "0x1111111111111111111111111111111111111111111111111111111111111111";
    let deployment_out_point = "0xaaaa:0";
    let package_source_hash = "package-registry-source-hash".to_string();
    let mut lockfile = cellscript::package::Lockfile {
        version: cellscript::package::Lockfile::CURRENT_VERSION,
        schema: cellscript::package::Lockfile::CURRENT_SCHEMA.to_string(),
        resolver_model: cellscript::package::Lockfile::CURRENT_RESOLVER_MODEL.to_string(),
        package: cellscript::package::LockfilePackageInfo {
            edition: cellscript::CURRENT_EDITION,
            name: "demo".to_string(),
            version: "0.1.0".to_string(),
            namespace: None,
            source_hash: Some(package_source_hash.clone()),
            compiler_source_hash: metadata.source_hash.clone(),
            compiler_requirement: format!(">={}", cellscript::VERSION),
            resolver_compiler_version: cellscript::VERSION.to_string(),
        },
        root: Default::default(),
        dependencies: Default::default(),
        environments: Default::default(),
        package_build: Some(build_info.clone()),
        deployment: Default::default(),
    };
    lockfile.deployment.insert(
        deployment_network.to_string(),
        cellscript::package::LockfileDeploymentRef {
            record: deployment_out_point.to_string(),
            record_hash: None,
            code_hash: Some(deployment_code_hash.to_string()),
            out_point: Some(deployment_out_point.to_string()),
            data_hash: Some(deployment_code_hash.to_string()),
        },
    );
    let lockfile_path = root.join("Cell.lock");
    std::fs::write(&lockfile_path, toml::to_string_pretty(&lockfile).unwrap()).unwrap();

    let deployed = cellscript::package::DeployedManifest {
        version: cellscript::package::DeployedManifest::CURRENT_VERSION,
        schema: cellscript::package::DEPLOYED_MANIFEST_SCHEMA.to_string(),
        package: cellscript::package::DeployedPackageInfo {
            edition: cellscript::CURRENT_EDITION,
            name: "demo".to_string(),
            version: "0.1.0".to_string(),
            source_hash: Some(package_source_hash.clone()),
        },
        build: Some(cellscript::package::DeployedBuildInfo {
            edition: cellscript::CURRENT_EDITION,
            compatibility_profile_hash: build_info.compatibility_profile_hash.clone(),
            compiler_version: build_info.compiler_version.clone(),
            artifact_hash: build_info.artifact_hash.clone(),
            metadata_hash: build_info.metadata_hash.clone(),
            schema_hash: build_info.schema_hash.clone(),
            cell_data_codec_manifest_hash: build_info.cell_data_codec_manifest_hash.clone(),
            abi_hash: build_info.abi_hash.clone(),
            constraints_hash: build_info.constraints_hash.clone(),
        }),
        deployments: vec![cellscript::package::DeploymentRecord {
            edition: cellscript::CURRENT_EDITION,
            compatibility_profile_hash: build_info.compatibility_profile_hash.clone(),
            network: deployment_network.to_string(),
            chain_id: "ckb-testnet".to_string(),
            tx_hash: "0xaaaa".to_string(),
            output_index: 0,
            code_hash: deployment_code_hash.to_string(),
            hash_type: "data1".to_string(),
            dep_type: "code".to_string(),
            data_hash: deployment_code_hash.to_string(),
            out_point: deployment_out_point.to_string(),
            artifact_hash: build_info.artifact_hash.clone(),
            metadata_hash: build_info.metadata_hash.clone(),
            schema_hash: build_info.schema_hash.clone(),
            cell_data_codec_manifest_hash: build_info.cell_data_codec_manifest_hash.clone(),
            abi_hash: build_info.abi_hash.clone(),
            constraints_hash: build_info.constraints_hash.clone(),
            compiler_version: build_info.compiler_version.clone(),
            type_id: None,
            script_role: Some(cellscript::package::ScriptRole::Type),
            status: Some(cellscript::package::DeploymentStatus::Active),
            upgrade_lineage: None,
            audit_report_hash: None,
            publisher_signature: None,
            cell_deps: vec![],
        }],
    };
    let deployed_path = root.join("Deployed.toml");
    std::fs::write(&deployed_path, toml::to_string_pretty(&deployed).unwrap()).unwrap();

    let output_dir = root.join("locked-builder");
    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--lockfile")
        .arg(&lockfile_path)
        .arg("--deployed")
        .arg(&deployed_path)
        .arg("--deployment-network")
        .arg(deployment_network)
        .arg("--action")
        .arg("mint")
        .arg("--output")
        .arg(&output_dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));

    let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(summary["lockfile_verified"], true);
    assert_eq!(summary["deployment_verified"], true);

    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_dir.join("cellscript-builder-manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["locked_identity"]["schema"], "cellscript-builder-locked-identity-v0.20");
    assert_eq!(manifest["deployment_identity"]["schema"], "cellscript-builder-deployment-identity-v0.20");
    assert_eq!(manifest["deployment_identity"]["deployments"][0]["network"], deployment_network);
    assert_eq!(manifest["locked_identity"]["package"]["source_hash"], package_source_hash);
    assert_eq!(manifest["locked_identity"]["package"]["compiler_source_hash"], metadata.source_hash.as_deref().unwrap());
    assert_eq!(manifest["locked_identity"]["build"]["metadata_hash"], build_info.metadata_hash.as_deref().unwrap());

    let index_ts = std::fs::read_to_string(output_dir.join("src").join("index.ts")).unwrap();
    assert!(index_ts.contains("validateCellScriptLockfile"), "{index_ts}");
    assert!(index_ts.contains("single-package-coordinate-v1"), "{index_ts}");
    assert!(index_ts.contains("validateCellScriptDeployment"), "{index_ts}");
    assert!(index_ts.contains("assertCellScriptLockfile(options.lockfile)"), "{index_ts}");
    assert!(
        index_ts.contains(
            "assertCellScriptDeployment(options.lockfile, options.deployment, options.liveDeploymentEvidence, options.trustPolicy)"
        ),
        "{index_ts}"
    );

    let mut bad_lockfile = lockfile;
    bad_lockfile.package_build.as_mut().unwrap().metadata_hash = Some("bad_metadata_hash".to_string());
    let bad_lockfile_path = root.join("Bad.lock");
    std::fs::write(&bad_lockfile_path, toml::to_string_pretty(&bad_lockfile).unwrap()).unwrap();

    let rejected = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--lockfile")
        .arg(&bad_lockfile_path)
        .arg("--action")
        .arg("mint")
        .arg("--output")
        .arg(root.join("bad-builder"))
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(stderr.contains("generated builder identity verification failed"), "{stderr}");
    assert!(stderr.contains("metadata_hash mismatch"), "{stderr}");

    let mut bad_codec_lockfile = bad_lockfile;
    bad_codec_lockfile.package_build.as_mut().unwrap().metadata_hash = build_info.metadata_hash.clone();
    bad_codec_lockfile.package_build.as_mut().unwrap().cell_data_codec_manifest_hash = Some("bad_codec_manifest_hash".to_string());
    let bad_codec_lockfile_path = root.join("BadCodec.lock");
    std::fs::write(&bad_codec_lockfile_path, toml::to_string_pretty(&bad_codec_lockfile).unwrap()).unwrap();

    let codec_rejected = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--lockfile")
        .arg(&bad_codec_lockfile_path)
        .arg("--action")
        .arg("mint")
        .arg("--output")
        .arg(root.join("bad-codec-builder"))
        .output()
        .unwrap();
    assert!(!codec_rejected.status.success());
    let codec_stderr = String::from_utf8_lossy(&codec_rejected.stderr);
    assert!(codec_stderr.contains("cell_data_codec_manifest_hash mismatch"), "{codec_stderr}");

    let mut bad_deployed = deployed.clone();
    bad_deployed.deployments[0].code_hash = "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string();
    let bad_deployed_path = root.join("BadDeployed.toml");
    std::fs::write(&bad_deployed_path, toml::to_string_pretty(&bad_deployed).unwrap()).unwrap();

    let rejected_deployment = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--lockfile")
        .arg(&lockfile_path)
        .arg("--deployed")
        .arg(&bad_deployed_path)
        .arg("--deployment-network")
        .arg(deployment_network)
        .arg("--action")
        .arg("mint")
        .arg("--output")
        .arg(root.join("bad-deployment-builder"))
        .output()
        .unwrap();
    assert!(!rejected_deployment.status.success());
    let stderr = String::from_utf8_lossy(&rejected_deployment.stderr);
    assert!(stderr.contains("generated builder deployment identity verification failed"), "{stderr}");
    assert!(stderr.contains("code_hash mismatch"), "{stderr}");

    let mut missing_status_deployed = deployed.clone();
    missing_status_deployed.deployments[0].status = None;
    let missing_status_deployed_path = root.join("MissingStatusDeployed.toml");
    std::fs::write(&missing_status_deployed_path, toml::to_string_pretty(&missing_status_deployed).unwrap()).unwrap();

    let rejected_missing_status = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--lockfile")
        .arg(&lockfile_path)
        .arg("--deployed")
        .arg(&missing_status_deployed_path)
        .arg("--deployment-network")
        .arg(deployment_network)
        .arg("--action")
        .arg("mint")
        .arg("--output")
        .arg(root.join("missing-status-deployment-builder"))
        .output()
        .unwrap();
    assert!(!rejected_missing_status.status.success());
    let stderr = String::from_utf8_lossy(&rejected_missing_status.stderr);
    assert!(stderr.contains("generated builder deployment identity verification failed"), "{stderr}");
    assert!(stderr.contains("has no status"), "{stderr}");

    let mut deprecated_deployed = deployed;
    deprecated_deployed.deployments[0].status = Some(cellscript::package::DeploymentStatus::Deprecated);
    let deprecated_deployed_path = root.join("DeprecatedDeployed.toml");
    std::fs::write(&deprecated_deployed_path, toml::to_string_pretty(&deprecated_deployed).unwrap()).unwrap();

    let rejected_deprecated = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .current_dir(root)
        .arg("gen-builder")
        .arg("--target")
        .arg("typescript")
        .arg("--metadata")
        .arg(&metadata_path)
        .arg("--lockfile")
        .arg(&lockfile_path)
        .arg("--deployed")
        .arg(&deprecated_deployed_path)
        .arg("--deployment-network")
        .arg(deployment_network)
        .arg("--action")
        .arg("mint")
        .arg("--output")
        .arg(root.join("deprecated-deployment-builder"))
        .output()
        .unwrap();
    assert!(!rejected_deprecated.status.success());
    let stderr = String::from_utf8_lossy(&rejected_deprecated.stderr);
    assert!(stderr.contains("generated builder deployment identity verification failed"), "{stderr}");
    assert!(stderr.contains("not active"), "{stderr}");
}

#[test]
fn cellc_gen_builder_matches_an_explicit_frozen_action_build() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "scoped-builder"
version = "0.1.0"

[build]
target = "riscv64-elf"
target_profile = "ckb"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/main.cell"),
        r#"
module scoped_builder;

pub action first(witness amount: u64) {
    require amount == 7;
}

pub action second(witness amount: u128) {
    require amount == 9;
}
"#,
    )
    .unwrap();
    lock_package(root);
    let lock = std::fs::read(root.join("Cell.lock")).unwrap();
    let run = |args: &[&str]| cellc_command().current_dir(root).args(args).arg("--json").output().unwrap();
    let report = |args: &[&str]| {
        let output = run(args);
        assert!(
            output.status.success(),
            "{args:?}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let build = report(&["build", "--frozen", "--entry-action", "second"]);
    let frozen_builder = |mode: &str, output: &str| {
        let mut args = vec![
            "gen-builder", "--frozen", "--target", "typescript", "--entry-action", "second", "--output", output,
        ];
        if mode == "independent" {
            args.extend(["--artifact-assurance", mode]);
        }
        report(&args)
    };
    let developer = frozen_builder("compiled", "developer");
    let architect = frozen_builder("independent", "architect");
    assert_eq!(developer["artifact_assurance"], "not-requested");
    assert_eq!(architect["artifact_assurance"], "emitted");
    for generated in [developer, architect] {
        assert_eq!(generated["actions"], serde_json::json!(["second"]));
        assert_eq!(generated["artifact_hash"], build["artifact_hash"]);
        assert_eq!(generated["source_lock_frozen"], true);
    }
    let manifest = |output: &str| {
        serde_json::from_slice::<serde_json::Value>(
            &std::fs::read(root.join(output).join("cellscript-builder-manifest.json")).unwrap(),
        )
        .unwrap()
    };
    let developer = manifest("developer");
    let architect = manifest("architect");
    assert!(developer["verified_bundle_id"].is_null());
    assert!(architect["verified_bundle_id"].is_string());
    for field in ["artifact_hash", "interface_hash", "runtime_abi_hash", "entry_witness_contract", "actions"] {
        assert!(!developer[field].is_null(), "missing {field}");
        assert_eq!(developer[field], architect[field], "{field}");
    }

    let filter_only = report(&["gen-builder", "--frozen", "--target", "typescript", "--action", "second", "--output", "filtered"]);
    assert_eq!(filter_only["actions"], serde_json::json!(["second"]));
    assert_ne!(filter_only["artifact_hash"], build["artifact_hash"]);
    assert_eq!(std::fs::read(root.join("Cell.lock")).unwrap(), lock);

    for conflict in [
        ["--artifact", "named"],
        ["--metadata", build["metadata"].as_str().unwrap()],
        ["--action", "first"],
    ] {
        let result = run(&[
            "gen-builder", "--target", "typescript", "--entry-action", "second",
            "--output", "invalid", conflict[0], conflict[1],
        ]);
        assert!(!result.status.success(), "{conflict:?}");
        assert!(!root.join("invalid").exists());
    }
}

#[test]
fn cellc_generated_builder_reviews_messages_without_a_guest_hash() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("plain.cell");
    let sdk = temp.path().join("sdk");
    std::fs::write(&source, "module plain; pub action check(witness n: u64) { require n > 0; }").unwrap();
    let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["gen-builder", "--target", "typescript", "--target-profile", "ckb"])
        .arg(source)
        .arg("--output")
        .arg(&sdk)
        .output()
        .unwrap();
    assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
    let program = r#"
import assert from 'node:assert/strict'
import * as sdk from './src/index.ts'
for (const name of ['signingTranscripts','reviewSigningSite','reviewPackedTranscript','packedTranscriptDigest','reviewCpcTransition','prepareCpcSigning','previewCpcResize','resizeCpcSigning']) {
  assert.ok(!(name in sdk))
}
const input = {mode:{kind:'direct'},parts:[{frame:'u32-le',span:{offset:1,length:2}}],prefix:[7],suffix:[9]}
const packed = Uint8Array.of(0,1,2)
const review = sdk.reviewSigningMessage(packed,input)
assert.deepEqual(review.message,{kind:'direct',bytes:[7,2,0,0,0,1,2,9]})
assert.match(review.descriptor,/^[a-f0-9]{64}$/)
assert.throws(()=>sdk.reviewSigningMessage(packed.subarray(1), input))
const hash = sdk.reviewSigningMessage(packed,{...input,mode:{kind:'blake2b256',personalization:[]}})
assert.equal(hash.message.digest.length,32)
assert.notEqual(hash.descriptor,review.descriptor)
"#;
    std::fs::write(sdk.join("review.mjs"), program).unwrap();
    let run = Command::new("node").args(["--experimental-strip-types", "review.mjs"]).current_dir(&sdk).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
}

#[test]
fn cellc_generated_builder_checks_unanimous_cpc_transitions() {
    for (assurance, mode) in [("compiled", "compiled-source"), ("independent", "independent"), ("compiled", "misplaced")] {
        let temp = tempfile::tempdir().unwrap();
        let sdk = temp.path().join("sdk");
        let source = r#"
module review;
pub action verify(witness identity: Hash) {
    require identity == ckb::current_script_hash();
    let digest = ckb::transaction_blake2b_personalized(
        [(12, ckb::transaction_u32_le(8) - 12)], identity.0, b"", b"cs-cpc-auth-v1"
    );
    require digest != identity;
}
"#;
        let source = if mode == "misplaced" { source.replace("12", "13") } else { source.to_owned() };
        std::fs::write(temp.path().join("review.cell"), source).unwrap();
        for args in [
            &["review.cell", "--entry-action", "verify", "--target", "riscv64-elf", "--target-profile", "ckb",
              "--artifact-assurance", assurance, "-o", "review.elf"][..],
            &["gen-builder", "--target", "typescript", "--metadata", "review.elf.meta.json", "-o", "sdk"],
        ] {
            let run = Command::new(env!("CARGO_BIN_EXE_cellc")).args(args).current_dir(temp.path()).output().unwrap();
            assert!(run.status.success(), "{mode}: {}", String::from_utf8_lossy(&run.stderr));
        }
        typecheck_generated_sdk(&sdk);
        std::fs::write(sdk.join("review.mjs"), include_str!("cpc_review.mjs")).unwrap();
        let run = Command::new("node")
            .args(["--experimental-strip-types", "review.mjs", mode])
            .current_dir(&sdk)
            .output()
            .unwrap();
        assert!(run.status.success(), "{mode}: {}", String::from_utf8_lossy(&run.stderr));
    }
}

#[test]
fn cellc_generated_builder_typechecks_when_every_site_is_framed() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let sdk = temp.path().join("sdk");
    let source = temp.path().join("framed.cell");
    std::fs::copy(root.join("tests/syntax_combo/seeds/framed-transaction.cell"), &source).unwrap();
    let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["gen-builder", "--target", "typescript", "--target-profile", "ckb"])
        .arg(source)
        .arg("--output")
        .arg(&sdk)
        .output()
        .unwrap();
    assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
    typecheck_generated_sdk(&sdk);
}

fn typecheck_generated_sdk(sdk: &std::path::Path) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let tsc = root.join("website/node_modules/typescript/bin/tsc");
    if !tsc.is_file() {
        assert!(std::env::var_os("CELLSCRIPT_REQUIRE_TYPESCRIPT").is_none(), "local TypeScript compiler is required");
        eprintln!("TypeScript check unavailable because the website dependency is absent");
        return;
    }
    let checked = Command::new("node").arg(tsc).args(["-p", "tsconfig.json"]).current_dir(sdk).output().unwrap();
    assert!(
        checked.status.success(),
        "TypeScript: {}{}",
        String::from_utf8_lossy(&checked.stdout),
        String::from_utf8_lossy(&checked.stderr)
    );
}

#[test]
fn cellc_generated_builder_replays_personalized_transaction_chunks() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("transcript.cell");
    std::fs::write(&source, r#"
module signing;
pub action verify(witness expected: Hash) -> u64 {
    let prefix: Vec<u8> = [97];
    let suffix: Vec<u8> = [98, 99];
    let domain: Vec<u8> = [99, 107, 98];
    require ckb::transaction_blake2b_personalized([(16, 131), (0, 12), (16, 131)], prefix, suffix, domain) == expected;
    require ckb::transaction_blake2b_gather([(16, 131), (0, 12), (16, 131)], prefix, suffix) != expected;
    require ckb::transaction_blake2b_personalized([(12, ckb::transaction_u32_le(8) - 12)], expected.0, b"", b"policy") != expected;
    require ckb::transaction_blake2b_gather([(7, 4), (0, 20), (20, 180)], prefix, suffix) != expected;
    require ckb::transaction_blake2b_gather([(200, 0)], prefix, suffix) != expected;
    require ckb::transaction_blake2b_gather([], prefix, suffix) != expected;
    require ckb::transaction_blake2b_personalized(
        [(16, 131, "u64-le"), (200, 0, "u32-le"), (0, 12, "u32-le"), (16, 131, "u64-le")],
        b"a", b"bc", b"ckb",
    ) != expected;
    let start = ckb::transaction_u32_le(8) - 12;
    require ckb::transaction_blake2b_personalized([(start + 5, 0)], b"", b"", b"policy") != expected;
    return 0;
}
"#).unwrap();
    let package = temp.path().join("sdk");
    let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["gen-builder", "--target", "typescript", "--target-profile", "ckb"])
        .arg(&source).arg("--output").arg(&package).output().unwrap();
    assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
    let payload: Vec<u8> = (0..200).collect();
    let cases: Vec<_> = [0usize,1,127,128,129,256,257,400].into_iter().map(|size|{
        let message = payload.repeat(2);
        let digest = blake2b_simd::Params::new().hash_length(32).personal(b"ckb").hash(&message[..size]);
        serde_json::json!([size,hex::encode(digest.as_bytes())])
    }).collect();
    let mixed = [b"a".as_slice(), &payload[16..147], &payload[..12], &payload[16..147], b"bc"].concat();
    let expected = blake2b_simd::Params::new().hash_length(32).personal(b"ckb").hash(&mixed);
    use cellscript_artifact_checker::transcript::{PackedTranscript, Span};
    let resolved = PackedTranscript {
        personalization: b"ckb".to_vec(), prefix: vec![97],
        spans: vec![Span {offset:16, length:131}, Span {offset:0, length:12}, Span {offset:16, length:131}],
        suffix: vec![98,99],
    };
    use cellscript_artifact_checker::transcript::message::{Frame, Mode, Part, SigningTranscript};
    let mut reviews = vec![];
    let blake = Mode::Blake2b256 { personalization: resolved.personalization.clone() };
    for mode in [blake, Mode::Direct {}] {
        for frames in [[Frame::Raw; 3], [Frame::U64Le, Frame::U32Le, Frame::U64Le]] {
            let mut parts: Vec<_> =
                resolved.spans.iter().zip(frames).map(|(span, frame)| Part { span: span.clone(), frame }).collect();
            if frames[0] != Frame::Raw {
                parts.insert(1, Part { frame: Frame::U32Le, span: Span { offset: 200, length: 0 } });
            }
            let input =
                SigningTranscript { mode: mode.clone(), prefix: resolved.prefix.clone(), parts, suffix: resolved.suffix.clone() };
            reviews.push(
                serde_json::json!([input,{"descriptor":input.descriptor_hash().unwrap(),"message":input.evaluate(&payload).unwrap()}]),
            );
        }
    }
    let program = r#"
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {signingTranscripts,packedTranscriptDigest,reviewPackedTranscript,reviewSigningMessage,reviewSigningSite} from './src/index.ts'
const manifest = JSON.parse(readFileSync(new URL('./cellscript-builder-manifest.json',import.meta.url)))
assert.equal(signingTranscripts.length,8)
assert.equal(signingTranscripts[0].personalization.kind,'local')
assert.deepEqual(signingTranscripts[1].personalization,{kind:'ckb-default-hash'})
assert.deepEqual(manifest.signing_transcripts,signingTranscripts)
const bytes = text => new TextEncoder().encode(text)
const packed = Uint8Array.from({length:200},(_,i)=>i)
const digest = (request,index=0) => Buffer.from(packedTranscriptDigest(index,packed,request)).toString('hex')
const base = {prefix:bytes('a'),suffix:bytes('bc'),spans:[],personalization:bytes('ckb')}
const raw = input => reviewSigningMessage(packed,{
  mode:{kind:'blake2b256',personalization:[...input.personalization]},
  parts:input.spans.map(span=>({frame:'raw',span})), prefix:[...input.prefix], suffix:[...input.suffix]
})
const hashRaw = input => Buffer.from(raw(input).message.digest).toString('hex')
for(const [domain, hash] of [
  ['ckb-tcob-sighash','ab981f884d40f582e525d7ff161a581dadcfc766634c4ae410a63be993c99849'],
  ['ckb-tcob-sgohash','901055cb4214120737aad97e5bbb832ac9b7a2cd2841ea876881db277d71230b'],
  ['ckb-tcob-otxhash','966675753f4795dc6d01a2ac5cb9019e06806f4ea812adf16f38d7ca4588b00c'],
]) assert.equal(hashRaw({...base,personalization:bytes(domain)}),hash)
const span = (offset,length)=>({offset,length})
const request = {...base,spans:[span(16,131),span(0,12),span(16,131)]}
const review = input => reviewPackedTranscript(0,packed,input)
const report = review(request)
assert.equal(report.digest,process.argv[2])
assert.equal(report.descriptorHash,process.argv[4])
assert.deepEqual(report.reads,request.spans)
assert.deepEqual(report.excluded,[span(12,4),span(147,53)])
assert.equal(report.prefix,'61')
assert.equal(report.suffix,'6263')
assert.equal(report.personalization,'636b62')
assert.equal(report.site.entry,signingTranscripts[0].entry)
// A local domain supplied by a constant Vec still has a literal
// constraint. A same-width change must fail in both generated APIs.
assert.deepEqual(signingTranscripts[0].constraints.personalization,{kind:'literal',bytes:[99,107,98]})
const changedDomain = {...request,personalization:Uint8Array.of(98,107,98)}
assert.notEqual(hashRaw(changedDomain),report.digest)
assert.throws(()=>digest(changedDomain),/typed hash operation/)
assert.throws(()=>review(changedDomain),/typed hash operation/)
assert.match(report.summary,/\[16, 147\), \[0, 12\), \[16, 147\)/)
const padded = {...request,personalization:Uint8Array.of(99,107,98,0)}
assert.equal(hashRaw(padded),report.digest)
assert.notEqual(raw(padded).descriptor,report.descriptorHash)
assert.throws(()=>review(padded),/typed hash operation/)
for(const change of [{prefix:bytes('b')},{suffix:bytes('ac')},{spans:[]},
  {spans:[span(0,12),span(16,131),span(16,131)]}]) assert.throws(()=>review({...request,...change}),/typed hash operation/)
const fixed = {...base,personalization:bytes('ckb-default-hash')}
const nested = reviewPackedTranscript(3,packed,{...fixed,spans:[span(7,4),span(0,20),span(20,180)]})
assert.deepEqual(nested.excluded,[])
assert.deepEqual(reviewPackedTranscript(4,packed,{...fixed,spans:[span(200,0)]}).excluded,[span(0,200)])
assert.deepEqual(reviewPackedTranscript(5,packed,fixed).excluded,[span(0,200)])
const site = {...fixed,spans:request.spans.slice()}
assert.equal(digest(site,1),hashRaw(site))
assert.equal(reviewPackedTranscript(1,packed,site).descriptorHash,raw(site).descriptor)
const tx = new Uint8Array(209).subarray(9)
tx[8]=112
const policy = {prefix:new Uint8Array(32),suffix:new Uint8Array(),personalization:bytes('policy'),spans:[span(12,100)]}
const check = params => reviewPackedTranscript(2,tx,{...policy,...params})
assert.deepEqual(check({}).reads,policy.spans)
for(const change of [{prefix:bytes('x')},{suffix:bytes('x')},{personalization:bytes('Policy')},
  {spans:[span(11,100)]},{spans:[span(12,99)]}]) assert.throws(()=>check(change),/typed hash operation/)
const emptyAt = offset => reviewPackedTranscript(7,tx,{...policy,prefix:bytes(''),spans:[span(offset,0)]})
assert.deepEqual(emptyAt(105).reads,[span(105,0)])
assert.throws(()=>emptyAt(104),/typed hash operation/)
tx[8]=11
assert.throws(()=>emptyAt(4),/typed hash operation/)
assert.throws(()=>check({}),/typed hash operation/)
assert.throws(()=>reviewPackedTranscript(2,tx.subarray(0,11),policy))
request.spans[0].offset = 1
assert.equal(report.reads[0].offset,16)
assert.throws(()=>reviewPackedTranscript(1,packed,request),/fixed transcript domain/)
assert.throws(()=>digest({...fixed,personalization:bytes('ckb-default-hasX')},1),/fixed transcript domain/)
assert.throws(()=>reviewPackedTranscript(6,packed,request))
assert.throws(()=>reviewPackedTranscript(8,packed,request))
assert.throws(()=>packedTranscriptDigest(6,packed,request),/Framed/)
assert.throws(()=>review({...base,spans:[span(199,2)]}))
for (const [size, hash] of JSON.parse(process.argv[3])) {
  const spans = [span(0,Math.min(200,size)),span(0,Math.max(0,size-200))]
  assert.equal(hashRaw({...base,prefix:bytes(''),suffix:bytes(''),spans}),hash)
}
for(const bad of [{personalization:new Uint8Array(17)}, {prefix:new Uint8Array(257)},
  {spans:[span(201,0)]}, {spans:[span(199,2)]}, {spans:[span(-1,1)]},
  {spans:[span(0,0.5)]}, {spans:Array(33).fill(span(0,0))}]) assert.throws(()=>digest({...base,...bad}))
assert.throws(()=>digest(base,1),/fixed transcript domain/)
assert.throws(()=>digest(base,2))
const reviews = JSON.parse(process.argv[5])
for (const [wire,expected] of reviews) assert.deepEqual(reviewSigningMessage(packed,wire),expected)
assert.equal(reviews[0][1].descriptor,process.argv[4])
assert.deepEqual(reviewSigningSite(0,packed,reviews[0][0]),reviews[0][1])
const framed = reviews[1][0]
assert.deepEqual(reviewSigningSite(6,packed,framed), reviews[1][1])
assert.throws(()=>reviewSigningSite(6,packed,reviews[3][0]),/frames/)
assert.throws(()=>reviewSigningSite(0,packed,framed),/frames/)
assert.throws(()=>reviewSigningSite(6,packed,reviews[0][0]),/frames/)
for (const edit of [v=>v.parts[1].frame='raw',v=>v.parts[2].span.offset++,v=>v.parts.pop(),v=>v.mode.personalization.push(0)]) {
  const v = structuredClone(framed)
  edit(v)
  assert.throws(()=>reviewSigningSite(6,packed,v),/typed hash operation/)
}
const direct = reviews[3][0]
const part = (frame,offset,length) => ({frame, span:{offset,length}})
for (const invalid of [
  {...direct,mode:{kind:"direct",personalization:[]}}, {...direct,mode:{kind:"unknown"}},
  {...direct,parts:[part("u16-le",0,4)]}, {...direct,parts:[part("raw",199,2)]},
  {...direct,parts:[part("raw",200,0.5)]}, {...direct,parts:[...direct.parts,undefined]},
  {...direct,prefix:[-1]}, {...direct,suffix:[256]}, {...direct,parts:Array(33).fill(part("raw",0,0))}
]) assert.throws(()=>reviewSigningMessage(packed,invalid))
const full = {...direct,prefix:[],suffix:[],parts:[part("u64-le",0,65528)]}
assert.equal(reviewSigningMessage(new Uint8Array(65528),full).message.bytes.length,65536)
assert.throws(()=>reviewSigningMessage(new Uint8Array(65528),{...full,suffix:[0]}))
"#;
    let smoke = package.join("transcript.mjs");
    std::fs::write(&smoke,program).unwrap();
    let run = Command::new("node").arg("--experimental-strip-types").arg(smoke)
        .arg(hex::encode(expected.as_bytes())).arg(serde_json::to_string(&cases).unwrap()).arg(resolved.descriptor_hash().unwrap()).arg(serde_json::to_string(&reviews).unwrap()).output().unwrap();
    assert!(run.status.success(),"{}",String::from_utf8_lossy(&run.stderr));
}

fn check_role_assignment(root: &std::path::Path, manifest: &serde_json::Value, recipe: &cellscript::protocol_bundle::recipe::Recipe) {
    use cellscript::protocol_bundle::{
        composition::{Requirement, RoleRule, Verdict},
        ProtocolBundleInput, ProtocolBundleVerifier, ProtocolCellLocation, ProtocolPhysicalRoleRef,
    };
    use std::collections::BTreeMap;
    let mut verifier = ProtocolBundleVerifier::default();
    let mut input: ProtocolBundleInput = serde_json::from_value(manifest.clone()).unwrap();
    input.transaction.outputs[0].data = Some("0x01020304".into());
    let role = |id: &str| ProtocolPhysicalRoleRef { artifact: id.into(), claim: "settlement-output".into() };
    let rule = |id: &str, requirement| RoleRule { role: role(id), requirement };
    let mut rules = BTreeMap::from([
        ("share".to_string(), rule("order", Requirement::Alias { other: role("auth") })),
        ("first".to_string(), rule("order", Requirement::Capacity { start: 0, amount: 20 })),
        ("second".to_string(), rule("auth", Requirement::Capacity { start: 20, amount: 5 })),
        ("prefix".to_string(), rule("order", Requirement::Data { offset: 0, bytes: "0x0102".into(), exact_size: Some(4) })),
        ("suffix".to_string(), rule("auth", Requirement::Data { offset: 1, bytes: "0x020304".into(), exact_size: None })),
    ]);
    let report = verifier.analyze_roles(&input, root, &rules).unwrap();
    assert_eq!(report.verdict, Verdict::Compatible, "{:?} {:?}", report.conflicts, report.unknown);
    report.require_compatible().unwrap();
    let mut unresolved = input.clone();
    unresolved.transaction.inputs[0].out_point = None;
    assert!(verifier.analyze_roles(&unresolved, root, &rules).unwrap().unknown.iter().any(|d| d.code == "RC306"));
    let mut repeated = input.clone();
    repeated.transaction.inputs.push(repeated.transaction.inputs[0].clone());
    assert!(verifier.analyze_roles(&repeated, root, &rules).unwrap().conflicts.iter().any(|d| d.code == "RC211"));
    let mut exact = input.clone();
    let data = "0x0100000000000000".to_string();
    exact.transaction.outputs[0].data = Some(data.clone());
    let binding = &report.bundle.bundle.closed_roles[0];
    let pin = |reader: &str| {
        rule(
            reader,
            Requirement::Produced {
                closed_role: binding.role_id.clone(),
                index: 0,
                data: data.clone(),
                producer_handle_hash: binding.provider.exact_handle_hash.clone(),
                reader_handle_hash: binding.consumers.iter().find(|c| c.artifact == reader).unwrap().exact_handle_hash.clone(),
            },
        )
    };
    let mut pins = BTreeMap::from([("proof".to_string(), pin("order"))]);
    let proof = verifier.analyze_roles(&exact, root, &pins).unwrap();
    assert_eq!(proof.verdict, Verdict::Compatible, "{:?} {:?}", proof.conflicts, proof.unknown);
    assert_eq!(proof.schema, "cellscript-role-analysis-v3");
    let result = &proof.produced["proof"];
    assert_eq!(result.closed_role, binding.role_id);
    assert_eq!(result.schema_identity, binding.schema_identity);
    assert_eq!((result.index, result.data_bytes), (0, 8));
    assert_eq!(result.data_hash, format!("0x{}", hex::encode(cellscript::ckb_blake2b256(&1u64.to_le_bytes()))));
    assert_eq!(result.reader.role, role("order"));
    assert_eq!(result.producer.role.claim, "token-output");
    for (party, name, dep) in [(&result.producer, "token", 1), (&result.reader, "order", 0)] {
        let artifact = exact.artifacts.iter().find(|a| a.id == name).unwrap();
        let deployment = &artifact.deployment;
        assert_eq!(party.role.artifact, name);
        assert_eq!(party.cell_dep_index, dep);
        assert_eq!(exact.transaction.cell_deps[dep as usize], deployment.code_cell_dep);
        assert_eq!(party.script_hash, cellscript::script_handle::ckb_script_identity_hash(&deployment.script).unwrap());
        let file = std::fs::read(root.join(&artifact.files.metadata)).unwrap();
        let meta: cellscript::CompileMetadata = serde_json::from_slice(&file).unwrap();
        let action = meta.actions.iter().find(|a| a.name == artifact.entry.name).unwrap();
        let site = &action.ckb_runtime_accesses[party.access_index];
        assert_eq!(site.provenance.index.value, Some(0));
        assert_eq!(site.provenance.source.resolved_source, "Output");
        if name == "token" {
            assert_eq!(party.exact_handle_hash, binding.provider.exact_handle_hash);
            assert_eq!(site.operation, "create");
        } else {
            assert_eq!(party.exact_handle_hash, binding.consumers.iter().find(|c| c.artifact == name).unwrap().exact_handle_hash);
            assert_eq!(site.syscall, "LOAD_CELL_DATA");
            assert_eq!(site.provenance.range.offset.value, Some(0));
            assert_eq!(site.provenance.range.length.value, Some(8));
        }
    }
    use cellscript::protocol_bundle::recipe::{RecipeResultContract, RecipeResultRequirement};
    let plan = recipe.plan().unwrap();
    let approved = |reader: &str| RecipeResultRequirement {
        reader_action: reader.into(),
        reader: role(reader),
        reader_handle_hash: binding.consumers.iter().find(|c| c.artifact == reader).unwrap().exact_handle_hash.clone(),
        contract: RecipeResultContract::Produced {
            typed_result: binding.role_id.clone(),
            producer_handle_hash: binding.provider.exact_handle_hash.clone(),
            data: data.clone(),
        },
    };
    let mut required = BTreeMap::from([("record".to_string(), approved("order"))]);
    let checked = plan.check_results(&mut verifier, &exact, root, &required).unwrap();
    checked.require_compatible().unwrap();
    assert_eq!(checked.produced.len(), 1);
    assert_eq!(&checked.produced["record"], result);
    for other in [
        pin("auth"),
        rule("order", Requirement::Opaque {}),
        rule("order", Requirement::Position { location: ProtocolCellLocation::Input, index: 0 }),
    ] {
        let mut all = pins.clone();
        all.insert("other".into(), other);
        let blocked = verifier.analyze_roles(&exact, root, &all).unwrap();
        assert!(blocked.produced.is_empty());
        assert!(blocked.require_compatible().is_err());
    }
    assert!(plan.check_results(&mut verifier, &input, root, &required).is_err());
    assert!(plan.check_results(&mut verifier, &exact, root, &BTreeMap::new()).is_err());
    recipe_results::check_mixed_recipe_results(root, recipe, &exact, &required);
    // A declared reader with no matching read cannot borrow the first
    // reader's observation, even with the right schema and handle.
    required.insert("extra".into(), approved("auth"));
    assert!(plan.check_results(&mut verifier, &exact, root, &required).is_err());
    required.remove("extra");
    let mut wrong_action = approved("order");
    wrong_action.reader_action = "auth".into();
    assert!(plan.check_results(&mut verifier, &exact, root, &BTreeMap::from([("record".into(), wrong_action)])).is_err());
    assert!(verifier.analyze_roles(&input, root, &pins).unwrap().conflicts.iter().any(|c| c.code == "RC210"));
    let mut duplicate = exact.clone();
    duplicate.transaction.outputs.push(duplicate.transaction.outputs[0].clone());
    assert!(verifier.analyze_roles(&duplicate, root, &pins).unwrap().conflicts.iter().any(|c| c.code == "RC209"));
    for participant in ["token", "order"] {
        let mut missing = exact.clone();
        missing.cell_deps.retain(|c| c.artifact != participant);
        let refused = verifier.analyze_roles(&missing, root, &pins).unwrap();
        assert!(refused.conflicts.iter().any(|c| c.code == "RC209"));
        assert!(refused.produced.is_empty());
    }
    let mut opaque = exact.clone();
    opaque.closed_roles.clear();
    assert_eq!(verifier.analyze_roles(&opaque, root, &pins).unwrap().verdict, Verdict::Unknown);
    assert!(plan.check_results(&mut verifier, &opaque, root, &required).is_err());
    for target in ["producer", "reader", "index"] {
        let mut wrong = pin("order");
        let Requirement::Produced { producer_handle_hash, reader_handle_hash, index, .. } = &mut wrong.requirement else {
            unreachable!()
        };
        match target {
            "producer" => *producer_handle_hash = "0".repeat(64),
            "reader" => *reader_handle_hash = "0".repeat(64),
            _ => *index = 1,
        }
        pins.insert("proof".into(), wrong);
        assert!(verifier.analyze_roles(&exact, root, &pins).unwrap().conflicts.iter().any(|c| c.code == "RC208"));
    }
    pins.insert("proof".into(), pin("auth"));
    assert_eq!(verifier.analyze_roles(&exact, root, &pins).unwrap().verdict, Verdict::Unknown);
    let mut partial = input.clone();
    partial.artifacts.retain(|a| a.id != "auth");
    partial.roles.retain(|r| r.artifact != "auth");
    partial.cell_deps.retain(|c| c.artifact != "auth");
    partial.closed_roles.clear();
    let opaque = verifier.analyze_roles(&partial, root, &BTreeMap::new()).unwrap();
    assert_eq!(opaque.verdict, Verdict::Unknown);
    assert_eq!(opaque.unknown[0].code, "RC302");
    assert!(opaque.require_compatible().is_err());
    rules.insert("dynamic".into(), rule("order", Requirement::Opaque {}));
    assert_eq!(verifier.analyze_roles(&input, root, &rules).unwrap().verdict, Verdict::Unknown);
    for (expected, requirement) in [
        ("RC202", Requirement::Separate { other: role("auth") }),
        ("RC203", Requirement::Position { location: ProtocolCellLocation::Output, index: 1 }),
        ("RC204", Requirement::Capacity { start: u64::MAX, amount: 1 }),
        ("RC204", Requirement::Capacity { start: 80_000_000_000, amount: 1 }),
        ("RC205", Requirement::Data { offset: 1, bytes: "0x03".into(), exact_size: None }),
        ("RC205", Requirement::Data { offset: 0, bytes: "0x01".into(), exact_size: Some(1) }),
        ("RC206", Requirement::Capacity { start: 19, amount: 2 }),
    ] {
        rules.insert("bad".into(), rule("order", requirement));
        let result = verifier.analyze_roles(&input, root, &rules).unwrap();
        assert_eq!(result.verdict, Verdict::Conflict);
        assert!(result.conflicts.iter().any(|c| c.code == expected));
        assert!(result.unknown.iter().any(|c| c.code == "RC304"));
        assert!(result.require_compatible().is_err());
        assert_ne!(result.rules_hash, report.rules_hash);
    }
    let mut mismatched = input.clone();
    mismatched.transaction.outputs[0].r#type.as_mut().unwrap().args = "0x01".into();
    let result = verifier.analyze_roles(&mismatched, root, &rules).unwrap();
    assert!(result.conflicts.iter().any(|c| c.code == "PB204"));
    assert!(result.conflicts.iter().any(|c| c.code == "RC201"));
    let mut fake = input.clone();
    fake.artifacts[0].files.metadata = fake.artifacts[1].files.metadata.clone();
    assert!(verifier.analyze_roles(&fake, root, &rules).is_err());
    let rules_path = root.join("role-rules.json");
    let manifest_path = root.join("role-test.json");
    std::fs::write(&manifest_path, serde_json::to_vec(&input).unwrap()).unwrap();
    for (kind, success) in [("alias", true), ("separate", false)] {
        std::fs::write(
            &rules_path,
            serde_json::to_vec(&serde_json::json!([{
                "name":"same","role":role("order"),"requirement":{"kind":kind,"other":role("auth")}
            }]))
            .unwrap(),
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_cellc"))
            .args(["protocol", "bundle", "check"])
            .arg(&manifest_path)
            .arg("--role-rules")
            .arg(&rules_path)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(result.status.success(), success, "{}", String::from_utf8_lossy(&result.stderr));
        let json = String::from_utf8_lossy(&result.stdout);
        assert!(json.contains(if success { "compatible" } else { "RC202" }), "{json}");
    }
}

#[test]
fn protocol_bundle_checks_derived_type_identity_without_trusting_output_data() {
    use cellscript::protocol_bundle::{
        composition::{DerivedTypeId, Requirement, RoleRule, Verdict},
        ProtocolBundleInput, ProtocolBundleVerifier, ProtocolPhysicalRoleRef,
    };
    use ckb_testtool::ckb_types::{packed, prelude::*};
    use serde_json::json;
    use std::collections::BTreeMap;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let code = recipe_results::build_creation_reader(root, 0);
    let network = json!({"chain_id":"ckb-testnet","genesis_hash":format!("0x{}", "0".repeat(64))});
    let dep = |byte: &str| json!({"dep_type":"code", "out_point":{"tx_hash":format!("0x{}",byte.repeat(64)),"index":1}});
    let lock = json!({"hash_type":"data1","code_hash":format!("0x{}","3".repeat(64)),"args":"0x"});
    let first = packed::CellInput::new_builder().since(0x1234u64).previous_output(packed::OutPoint::new([0x44; 32].pack(), 7)).build();
    let mut preimage = first.as_slice().to_vec();
    preimage.extend_from_slice(&1u64.to_le_bytes());
    let hash = cellscript::ckb_blake2b256(&preimage);
    let mut verifier = ProtocolBundleVerifier::default();
    for size in [20, 32] {
        let identifier = format!("0x{}", hex::encode(&hash[..size]));
        let producer = packed::Script::new_builder()
            .code_hash([0x88; 32].pack())
            .hash_type(2u8)
            .args(ckb_testtool::ckb_types::bytes::Bytes::copy_from_slice(&hash[..size]).pack())
            .build();
        let script_hash = format!("0x{}", hex::encode(producer.calc_script_hash().as_slice()));
        let script = json!({"hash_type":"data1","code_hash":format!("0x{}","8".repeat(64)), "args":identifier});
        let reader = json!({"hash_type":"data2","code_hash":format!("0x{code}"), "args":script_hash});
        let input: ProtocolBundleInput = serde_json::from_value(json!({
            "schema":"cellscript-protocol-bundle-input-v1","network":network,
            "artifacts":[{"id":"reader","package_coordinate":"example/reader@1.0.0",
                "lock_node_id":"reader@1.0.0|path:reader|env=default|features=default",
                "entry":{"kind":"action","name":"accept"},"script_role":"type",
                "files":{"artifact":"reader.elf","metadata":"reader.elf.meta.json","source_map":"reader.elf.sourcemap.json",
                    "lowering_record":"reader.elf.lowering.json","builder_manifest":"builder/cellscript-builder-manifest.json"},
                "deployment":{"network":network,"artifact_hash":code,"script":reader,"code_cell_dep":dep("1")}}],
            "transaction":{"version":0,
                "inputs":[{"cell_commitment":format!("0x{}","4".repeat(64)),"capacity":110_000_000_000u64,
                    "lock":lock,"since":0x1234,"out_point":{"tx_hash":format!("0x{}","4".repeat(64)),"index":7},"data":"0x"}],
                "outputs":[{"cell_commitment":format!("0x{}","5".repeat(64)),"capacity":50_000_000_000u64,
                    "lock":lock,"type":reader,"data":"0x"},
                    {"cell_commitment":format!("0x{}","6".repeat(64)),"capacity":50_000_000_000u64,
                    "lock":lock,"type":script,"data":"0x"}],
                "cell_deps":[dep("1"),dep("2")],"witnesses":[{}],"header_deps":[],
                "fee_policy_hash":format!("0x{}","6".repeat(64)),"change_policy_hash":format!("0x{}","7".repeat(64))},
            "roles":[{"artifact":"reader","name":"read","location":"output","index":1,"ownership":"shared-read","expected_type":script},
                {"artifact":"reader","name":"anchor","location":"output","index":0,"ownership":"exclusive","expected_type":reader}],
            "cell_deps":[{"artifact":"reader","name":"reader-code","index":0,"cell_dep":dep("1")}]
        })).unwrap();
        let unbound = verifier.analyze_roles(&input, root, &BTreeMap::new()).unwrap();
        assert!(unbound.derived_type_ids.is_empty());
        let reader_handle_hash = unbound.bundle.bundle.artifacts[0].exact_handle_hash.clone().unwrap();
        let request = DerivedTypeId {
            producer: serde_json::from_value(
                json!({"network":network,"artifact_hash":"8".repeat(64),"script":script,"code_cell_dep":dep("2")}),
            )
            .unwrap(),
            reader_handle_hash,
            index: 1,
            reader_index: 0,
        };
        let rules = |r| {
            BTreeMap::from([(
                "id".into(),
                RoleRule {
                    role: ProtocolPhysicalRoleRef { artifact: "reader".into(), claim: "read".into() },
                    requirement: Requirement::DerivedTypeId(Box::new(r)),
                },
            )])
        };
        let checks = rules(request.clone());
        let observed = verifier.analyze_roles(&input, root, &checks).unwrap();
        assert_eq!(observed.verdict, Verdict::Unknown, "{:?}", observed.conflicts);
        assert!(observed.require_compatible().is_err());
        assert!(observed.unknown.iter().all(|d| d.code == "RC302"));
        assert_eq!(observed.derived_type_ids["id"].identifier, identifier);
        assert_eq!(observed.derived_type_ids["id"].script_hash, script_hash);
        use cellscript::protocol_bundle::recipe::{Recipe, RecipeResultContract, RecipeResultRequirement, RecipeRole};
        let recipe: Recipe = serde_json::from_value(json!({
            "roots":["accept"],
            "actions":{"accept":{"inputs":["funding"],"outputs":["reader","record"],
                "entry":{"location":"output","port":"reader","entry":{"kind":"action","name":"accept"},
                    "script_role":"type","script":reader}}}
        })).unwrap();
        let plan = recipe.plan().unwrap();
        let requirements = |port: &str| {
            BTreeMap::from([("creation".into(), RecipeResultRequirement {
                reader_action: "accept".into(),
                reader: checks["id"].role.clone(),
                reader_handle_hash: request.reader_handle_hash.clone(),
                contract: RecipeResultContract::DerivedTypeId {
                    output: RecipeRole::new("accept", port),
                    producer: Box::new(request.producer.clone()),
                },
            })])
        };
        let derived = plan.check_results(&mut verifier, &input, root, &requirements("record")).unwrap();
        assert_eq!(derived.derived_type_ids["creation"].identifier, identifier);
        assert!(plan.check_results(&mut verifier, &input, root, &requirements("reader")).is_err());
        let mut incomplete = input.clone();
        incomplete.transaction.inputs[0].since = None;
        assert!(plan.check_results(&mut verifier, &incomplete, root, &requirements("record")).is_err());
        let missing = verifier.analyze_roles(&incomplete, root, &checks).unwrap();
        assert!(missing.derived_type_ids.is_empty() && missing.unknown.iter().any(|d| d.code == "RC305"));
        for case in ["since", "duplicate", "missing", "code", "reader", "position"] {
            let mut changed = input.clone();
            let mut r = request.clone();
            match case {
                "since" => changed.transaction.inputs[0].since = Some(0),
                "duplicate" => changed.transaction.outputs.push(changed.transaction.outputs[1].clone()),
                "missing" => {
                    changed.transaction.cell_deps.pop();
                }
                "code" => r.producer.artifact_hash = "9".repeat(64),
                "reader" => r.reader_handle_hash = "9".repeat(64),
                _ => r.index = 0,
            }
            let failure = verifier.analyze_roles(&changed, root, &rules(r)).unwrap();
            assert_eq!(failure.verdict, Verdict::Conflict, "{case}");
            assert!(failure.derived_type_ids.is_empty());
        }
    }
}

fn check_witness_assignment(root: &std::path::Path, manifest: &serde_json::Value) {
    use cellscript::protocol_bundle::{
        composition::{RoleRule, Verdict},
        ProtocolBundleInput, ProtocolBundleVerifier,
    };
    use serde_json::json;
    use std::collections::BTreeMap;
    let mut verifier = ProtocolBundleVerifier::default();
    let mut candidate = manifest.clone();
    let hash = |raw: &[u8]| format!("0x{}", hex::encode(cellscript::ckb_blake2b256(raw)));
    let commitment = hash(&[1, 2, 3, 4]);
    candidate["transaction"]["witnesses"] = json!([{"input_type":commitment,"input_type_bytes":"0x01020304"}]);
    let claim =
        |id: &str| json!({"name":"view","artifact":id,"index":0,"field":"input_type","ownership":"shared-read","abi":"physical"});
    candidate["witnesses"] = json!([claim("order"), claim("auth")]);
    let read = |id: &str, field: &str, expect: serde_json::Value| {
        serde_json::from_value::<RoleRule>(json!({
            "role":{"artifact":id,"claim":"view"},
            "requirement":{"kind":"witness-read","index":0,"field":field,"expect":expect}
        }))
        .unwrap()
    };
    let prefix = json!({"kind":"bytes","offset":0,"bytes":"0x0102","exact_size":4});
    let suffix = json!({"kind":"bytes","offset":1,"bytes":"0x020304"});
    let rules = |field: &str| {
        BTreeMap::from([
            ("prefix".to_string(), read("order", field, prefix.clone())),
            ("suffix".to_string(), read("auth", field, suffix.clone())),
        ])
    };
    let check = |v: &serde_json::Value, rules: &BTreeMap<String, RoleRule>, verifier: &mut ProtocolBundleVerifier| {
        let input: ProtocolBundleInput = serde_json::from_value(v.clone()).unwrap();
        verifier.analyze_roles(&input, root, rules)
    };
    let field = "input_type";
    let mut both = rules(field);
    let report = check(&candidate, &both, &mut verifier).unwrap();
    report.require_compatible().unwrap();
    for invalid in [
        json!({"kind":"bytes","offset":1,"bytes":"0x01"}),
        json!({"kind":"bytes","offset":0,"bytes":"0x01","exact_size":3}),
        json!({"kind":"bytes","offset":4294967295u32,"bytes":"0x"}),
        json!({"kind":"absent"}),
    ] {
        both.insert("suffix".into(), read("auth", field, invalid));
        let report = check(&candidate, &both, &mut verifier).unwrap();
        assert_eq!(report.verdict, Verdict::Conflict);
        assert!(report.conflicts.iter().any(|i| i.code == "RC213" && i.key.contains("suffix:auth:view@witness[0]")));
    }
    both.insert("suffix".into(), read("auth", field, json!({"kind":"bytes","offset":0,"bytes":"0xaB"})));
    assert!(check(&candidate, &both, &mut verifier).is_err());
    assert!(check(&candidate, &rules("lock"), &mut verifier).unwrap().conflicts.iter().any(|i| i.code == "RC212"));
    let mut omitted = candidate.clone();
    omitted["transaction"]["witnesses"][0] = json!({"input_type":commitment});
    let report = check(&omitted, &rules(field), &mut verifier).unwrap();
    assert_eq!(report.verdict, Verdict::Unknown);
    assert_eq!(report.unknown.iter().filter(|i| i.code == "RC307").count(), 2);
    for invalid in [
        json!({"kind":"bytes","offset":1,"bytes":"0x0304"}),
        json!({"kind":"bytes","offset":0,"bytes":"0x01","exact_size":5}),
        json!({"kind":"bytes","offset":4,"bytes":"0x00"}),
    ] {
        let mut impossible = rules(field);
        impossible.insert("suffix".into(), read("auth", field, invalid));
        let conflict = check(&omitted, &impossible, &mut verifier).unwrap();
        assert_eq!(conflict.verdict, Verdict::Conflict);
        assert_eq!(conflict.conflicts[0].code, "RC214");
        assert_eq!(conflict.unknown.len(), 2);
    }
    let single = |expect| BTreeMap::from([("optional".into(), read("order", field, expect))]);
    let empty = single(json!({"kind":"bytes","offset":0,"bytes":"0x","exact_size":0}));
    let absent = single(json!({"kind":"absent"}));
    assert_eq!(check(&omitted, &absent, &mut verifier).unwrap().verdict, Verdict::Conflict);
    omitted["transaction"]["witnesses"][0] = json!({});
    check(&omitted, &absent, &mut verifier).unwrap().require_compatible().unwrap();
    assert_eq!(check(&omitted, &empty, &mut verifier).unwrap().verdict, Verdict::Conflict);
    // Concrete bytes are what materialization packs, so the skeleton must
    // also state their commitment: bytes alone are refused.
    omitted["transaction"]["witnesses"][0] = json!({"input_type_bytes":"0x"});
    let uncommitted = check(&omitted, &empty, &mut verifier).unwrap_err();
    assert!(uncommitted.message.contains("witness[0].input_type_bytes has no input_type commitment"), "{uncommitted}");
    omitted["transaction"]["witnesses"][0] = json!({"input_type":hash(b""),"input_type_bytes":"0x"});
    check(&omitted, &empty, &mut verifier).unwrap().require_compatible().unwrap();
    assert_eq!(check(&omitted, &absent, &mut verifier).unwrap().verdict, Verdict::Conflict);
    let schema = hash(b"one frozen slot");
    candidate["transaction"]["witnesses"] = json!([{"raw":{"bytes":"0x01020304","schema_hash":schema,"commitment":commitment}}]);
    candidate["witnesses"] = json!([claim("order"), claim("auth"), claim("token")]);
    for claim in candidate["witnesses"].as_array_mut().unwrap() {
        claim["field"] = json!("raw");
        claim["abi"] = json!(schema);
        claim["value_commitment"] = json!(commitment);
        claim["signing_domain"] = json!("frozen");
    }
    candidate["witnesses"][2]["ownership"] = json!("exclusive-write");
    check(&candidate, &rules("raw"), &mut verifier).unwrap().require_compatible().unwrap();
    let writer = BTreeMap::from([("writer".into(), read("token", "raw", prefix.clone()))]);
    assert!(check(&candidate, &writer, &mut verifier).unwrap().conflicts.iter().any(|i| i.code == "RC212"));
    candidate["witnesses"][0]["signing_domain"] = json!("changed");
    assert!(check(&candidate, &rules("raw"), &mut verifier).unwrap().conflicts.iter().any(|i| i.code == "PB210"));
    candidate["witnesses"][1]["ownership"] = json!("exclusive-write");
    assert!(check(&candidate, &rules("raw"), &mut verifier).is_err());
}
