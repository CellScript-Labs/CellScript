use cellscript::{
    compile_path_with_executable_surface_policy, compile_with_executable_surface_policy, strip_vm_abi_trailer, CellScriptEdition,
    CompileEntryScope, CompileOptions, CompileResult, ExecutableSurfacePolicy,
};
use cellscript_artifact_checker::{
    canonical_hash, check_bundle_values, parse_elf, CheckerBudgets, CheckerRejectionCode, SourceArtifactMap, VerifiedLoweringRecord,
    LOWERING_RECORD_SCHEMA, SOURCE_MAP_SCHEMA, TYPED_SEMANTICS_SCHEMA,
};
use ckb_testtool::{builtin::ALWAYS_SUCCESS, ckb_types::bytes::Bytes};
use serde_json::Value;

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

use ckb_script_runner::{build_simple_fixture, execute_cellscript_script, FixtureCell};

#[cfg(feature = "cli")]
#[path = "support/verifier_status.rs"]
mod verifier_status;

fn hash_literal(hash: &[u8; 32]) -> String {
    hash.iter().map(|byte| format!("\\x{byte:02x}")).collect()
}

fn source(hash: &[u8; 32], trusted: bool) -> String {
    let name = if trusted { "trusted_exec_cell_dep_u8_args" } else { "exec_cell_dep_u8_args" };
    let hash_argument = if trusted { format!("Hash::from_bytes(b\"{}\"), ", hash_literal(hash)) } else { String::new() };
    format!(
        r#"module trusted_external;

pub action verify() -> u64 {{

    ckb::{name}(0, {hash_argument}0, 0, 0, 0, 0);
    require false;
    return 0;
}}
"#
    )
}

fn spawn_source(hash: &[u8; 32]) -> String {
    format!(
        r#"module trusted_external_spawn;

pub action verify() -> u64 {{

    let mut bytes = Vec::new();
    bytes.push(0 as u8);
    ckb::trusted_spawn_wait_cell_dep_hex4(
        0,
        Hash::from_bytes(b"{}"),
        bytes,
        1,
        0,
        0,
        0
    );
    return 0;
}}
"#,
        hash_literal(hash)
    )
}

fn helper_source(hash: &[u8; 32]) -> String {
    format!(
        r#"module trusted_external_helper;

pub fn delegate() -> u64 {{
    ckb::trusted_exec_cell_dep_u8_args(
        0,
        Hash::from_bytes(b"{}"),
        0,
        0,
        0,
        0,
        0
    );
    return 0;
}}

pub action verify() -> u64 {{ return delegate(); }}
"#,
        hash_literal(hash)
    )
}

fn lock_source(hash: &[u8; 32]) -> String {
    format!(
        r#"module trusted_external_lock;

pub lock delegate() {{

    ckb::trusted_exec_cell_dep_u8_args(
        0,
        Hash::from_bytes(b"{}"),
        0,
        0,
        0,
        0,
        0
    );
    return false;
}}
"#,
        hash_literal(hash)
    )
}

fn options(edition: CellScriptEdition) -> CompileOptions {
    CompileOptions { edition, target: Some("riscv64-elf".to_string()), target_profile: Some("ckb".to_string()), ..Default::default() }
}

fn compile_package(hash: &[u8; 32], declared_hash: &[u8; 32]) -> Result<CompileResult, cellscript::error::CompileError> {
    compile_package_for_edition(hash, declared_hash, CellScriptEdition::Edition2027)
}

fn compile_package_for_edition(
    hash: &[u8; 32],
    declared_hash: &[u8; 32],
    edition: CellScriptEdition,
) -> Result<CompileResult, cellscript::error::CompileError> {
    let directory = tempfile::tempdir().unwrap();
    let root = camino::Utf8Path::from_path(directory.path()).unwrap();
    let manager = cellscript::package::PackageManager::new(directory.path());
    manager.init("trusted_external").unwrap();
    let mut manifest = manager.read_manifest().unwrap();
    manifest.package.edition = edition;
    manifest.deploy.ckb = Some(cellscript::package::CkbDeployConfig {
        trusted_external_verifiers: vec![cellscript::package::CkbTrustedExternalVerifierConfig {
            proof_policy: None,
            schema: "cellscript-trusted-external-verifier-v1".to_string(),
            name: "always-success-fixture".to_string(),
            scope: "action:verify".to_string(),
            operation: "exec".to_string(),
            adapter: "u8-args-v1".to_string(),
            code_hash: cellscript_artifact_checker::hex_encode(declared_hash),
            hash_type: "data".to_string(),
            source_identity: "ckb-testtool::builtin::ALWAYS_SUCCESS".to_string(),
            applicability: "test-only EXEC process-replacement target".to_string(),
            trust_basis: "pinned ckb-testtool fixture bytes exercised in CKB-VM".to_string(),
            guarantees: vec!["returns success for the bounded test invocation".to_string()],
        }],
        ..Default::default()
    });
    manager.write_manifest(&manifest).unwrap();
    std::fs::write(root.join("src/main.cell"), source(hash, true)).unwrap();
    compile_path_with_executable_surface_policy(
        root,
        options(edition),
        Some(CompileEntryScope::Action("verify".to_string())),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
}

fn compile_spawn_package(hash: &[u8; 32]) -> CompileResult {
    let directory = tempfile::tempdir().unwrap();
    let root = camino::Utf8Path::from_path(directory.path()).unwrap();
    let manager = cellscript::package::PackageManager::new(directory.path());
    manager.init("trusted_external_spawn").unwrap();
    let mut manifest = manager.read_manifest().unwrap();
    manifest.package.edition = CellScriptEdition::Edition2027;
    manifest.deploy.ckb = Some(cellscript::package::CkbDeployConfig {
        trusted_external_verifiers: vec![cellscript::package::CkbTrustedExternalVerifierConfig {
            proof_policy: None,
            schema: "cellscript-trusted-external-verifier-v1".to_string(),
            name: "always-success-spawn-fixture".to_string(),
            scope: "action:verify".to_string(),
            operation: "spawn-wait".to_string(),
            adapter: "hex4-v1".to_string(),
            code_hash: cellscript_artifact_checker::hex_encode(hash),
            hash_type: "data".to_string(),
            source_identity: "ckb-testtool::builtin::ALWAYS_SUCCESS".to_string(),
            applicability: "test-only SPAWN/WAIT child".to_string(),
            trust_basis: "pinned ckb-testtool fixture bytes exercised in CKB-VM".to_string(),
            guarantees: vec!["returns a zero child exit status for the empty four-argument invocation".to_string()],
        }],
        ..Default::default()
    });
    manager.write_manifest(&manifest).unwrap();
    std::fs::write(root.join("src/main.cell"), spawn_source(hash)).unwrap();
    compile_path_with_executable_surface_policy(
        root,
        options(CellScriptEdition::Edition2027),
        Some(CompileEntryScope::Action("verify".to_string())),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap()
}

fn compile_helper_package(hash: &[u8; 32]) -> CompileResult {
    let directory = tempfile::tempdir().unwrap();
    let root = camino::Utf8Path::from_path(directory.path()).unwrap();
    let manager = cellscript::package::PackageManager::new(directory.path());
    manager.init("trusted_external_helper").unwrap();
    let mut manifest = manager.read_manifest().unwrap();
    manifest.package.edition = CellScriptEdition::Edition2027;
    manifest.deploy.ckb = Some(cellscript::package::CkbDeployConfig {
        trusted_external_verifiers: vec![cellscript::package::CkbTrustedExternalVerifierConfig {
            proof_policy: None,
            schema: "cellscript-trusted-external-verifier-v1".to_string(),
            name: "helper-delegate".to_string(),
            scope: "helper:delegate".to_string(),
            operation: "exec".to_string(),
            adapter: "u8-args-v1".to_string(),
            code_hash: cellscript_artifact_checker::hex_encode(hash),
            hash_type: "data".to_string(),
            source_identity: "ckb-testtool::builtin::ALWAYS_SUCCESS".to_string(),
            applicability: "test-only helper delegation".to_string(),
            trust_basis: "pinned fixture bytes".to_string(),
            guarantees: vec!["returns success for the bounded invocation".to_string()],
        }],
        ..Default::default()
    });
    manager.write_manifest(&manifest).unwrap();
    std::fs::write(root.join("src/main.cell"), helper_source(hash)).unwrap();
    compile_path_with_executable_surface_policy(
        root,
        options(CellScriptEdition::Edition2027),
        Some(CompileEntryScope::Action("verify".to_string())),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap()
}

fn compile_lock_package(hash: &[u8; 32]) -> CompileResult {
    let directory = tempfile::tempdir().unwrap();
    let root = camino::Utf8Path::from_path(directory.path()).unwrap();
    let manager = cellscript::package::PackageManager::new(directory.path());
    manager.init("trusted_external_lock").unwrap();
    let mut manifest = manager.read_manifest().unwrap();
    manifest.package.edition = CellScriptEdition::Edition2027;
    let mut trusted = declaration(hash);
    trusted.name = "lock-delegate".to_string();
    trusted.scope = "lock:delegate".to_string();
    trusted.applicability = "test-only lock delegation".to_string();
    manifest.deploy.ckb =
        Some(cellscript::package::CkbDeployConfig { trusted_external_verifiers: vec![trusted], ..Default::default() });
    manager.write_manifest(&manifest).unwrap();
    std::fs::write(root.join("src/main.cell"), lock_source(hash)).unwrap();
    compile_path_with_executable_surface_policy(
        root,
        options(CellScriptEdition::Edition2027),
        Some(CompileEntryScope::Lock("delegate".to_string())),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap()
}

fn compile_custom_package(
    package_source: &str,
    declarations: Vec<cellscript::package::CkbTrustedExternalVerifierConfig>,
) -> Result<CompileResult, cellscript::error::CompileError> {
    let directory = tempfile::tempdir().unwrap();
    let root = camino::Utf8Path::from_path(directory.path()).unwrap();
    let manager = cellscript::package::PackageManager::new(directory.path());
    manager.init("trusted_external_custom").unwrap();
    let mut manifest = manager.read_manifest().unwrap();
    manifest.package.edition = CellScriptEdition::Edition2027;
    manifest.deploy.ckb =
        Some(cellscript::package::CkbDeployConfig { trusted_external_verifiers: declarations, ..Default::default() });
    manager.write_manifest(&manifest).unwrap();
    std::fs::write(root.join("src/main.cell"), package_source).unwrap();
    compile_path_with_executable_surface_policy(
        root,
        options(CellScriptEdition::Edition2027),
        Some(CompileEntryScope::Action("verify".to_string())),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
}

fn declaration(hash: &[u8; 32]) -> cellscript::package::CkbTrustedExternalVerifierConfig {
    cellscript::package::CkbTrustedExternalVerifierConfig {
        proof_policy: None,
        schema: "cellscript-trusted-external-verifier-v1".to_string(),
        name: "bounded-external".to_string(),
        scope: "action:verify".to_string(),
        operation: "exec".to_string(),
        adapter: "u8-args-v1".to_string(),
        code_hash: cellscript_artifact_checker::hex_encode(hash),
        hash_type: "data".to_string(),
        source_identity: "exact fixture bytes".to_string(),
        applicability: "bounded test delegation".to_string(),
        trust_basis: "fixture hash and CKB-VM execution".to_string(),
        guarantees: vec!["returns success for the declared input domain".to_string()],
    }
}

fn rebind(record: &mut VerifiedLoweringRecord, source_map: &mut SourceArtifactMap, metadata: &mut Value) {
    record.typed_semantics_hash = canonical_hash(TYPED_SEMANTICS_SCHEMA, &record.typed_semantics).unwrap();
    metadata["typed_semantics"] = serde_json::to_value(&record.typed_semantics).unwrap();
    let trusted = serde_json::to_value(&record.typed_semantics.trusted_external_verifiers).unwrap();
    metadata["runtime"]["trusted_external_verifiers"] = trusted.clone();
    metadata["constraints"]["ckb"]["trusted_external_verifiers"] = trusted;
    metadata["typed_semantics_hash"] = Value::String(record.typed_semantics_hash.clone());
    let record_hash = canonical_hash(LOWERING_RECORD_SCHEMA, record).unwrap();
    source_map.lowering_record_hash = record_hash.clone();
    let source_map_hash = canonical_hash(SOURCE_MAP_SCHEMA, source_map).unwrap();
    let bundle_id = canonical_hash(
        "cellscript-verified-bundle-id-v1",
        &(
            record.artifact_hash.as_str(),
            record.typed_semantics_hash.as_str(),
            record.compatibility_profile_hash.as_str(),
            record_hash.as_str(),
            source_map_hash.as_str(),
            source_map.source_digest.as_str(),
        ),
    )
    .unwrap();
    metadata["verified_artifact"]["lowering_record_hash"] = Value::String(record_hash);
    metadata["verified_artifact"]["source_map_hash"] = Value::String(source_map_hash);
    metadata["verified_artifact"]["verified_bundle_id"] = Value::String(bundle_id);
}

#[test]
fn trusted_exec_proof_keeps_the_selected_index_separate_from_policy() {
    let hash = cellscript_artifact_checker::ckb_blake2b256(ALWAYS_SUCCESS.as_ref());
    let mut plans = Vec::new();
    for index in ["0", "3", "header_group_type_id_capacity"] {
        let dynamic = index.parse::<u64>().is_err();
        let mut program = source(&hash, true).replace("exec_cell_dep_u8_args(0,", &format!("exec_cell_dep_u8_args({index},"));
        if dynamic {
            program = program.replace("verify()", &format!("verify(witness {index}: u64)"));
        }
        let result = compile_custom_package(&program, vec![declaration(&hash)]).unwrap();
        result.validate().unwrap();
        let runtime = &result.metadata.runtime;
        let access = runtime.ckb_runtime_accesses.iter().find(|item| item.operation == "exec-process-replacement").unwrap();
        assert_eq!(access.provenance.index.value, index.parse::<u64>().ok());
        assert_eq!(access.provenance.index.binding.as_deref(), dynamic.then_some(index));
        let label = if dynamic { format!("${index}") } else { index.to_string() };
        let feature = format!("exec-process-replacement:CellDep#{label}");
        let item = runtime.verifier_obligations.iter().find(|item| item.feature == feature).expect(&feature);
        assert!(item.detail.contains(&format!("from CellDep#{label} bound to ")));
        let plan = runtime.proof_plan.iter().find(|plan| plan.feature == feature).expect(&feature);
        assert_eq!(plan.category, "cell-access");
        assert!(!plan.reads.iter().any(|read| read == "header_dep"));
        assert_eq!(plan.detail, item.detail);
        plans.push((plan.identity_lifecycle_policy.clone(), plan.group_cardinality.clone(), plan.evidence_tier));
    }
    assert!(plans.windows(2).all(|pair| pair[0] == pair[1]));
}

#[test]
fn empty_exec_is_the_zero_count_byte_transport_and_replaces_the_process() {
    let child = compile_with_executable_surface_policy(
        "module rejected; pub action verify() -> u64 { return 17; }",
        options(CellScriptEdition::Edition2027),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    let rejected = Bytes::copy_from_slice(strip_vm_abi_trailer(&child.artifact_bytes));
    for (data, expected) in [(ALWAYS_SUCCESS.clone(), 0), (rejected, 17)] {
        let hash = cellscript_artifact_checker::ckb_blake2b256(&data);
        let full = source(&hash, true);
        let short = full.replace("trusted_exec_cell_dep_u8_args", "trusted_exec_cell_dep_no_args").replace(", 0, 0, 0, 0, 0);", ");");
        let compile = |text: &str| compile_custom_package(text, vec![declaration(&hash)]).unwrap();
        let explicit = compile(&full);
        let result = compile(&short);
        result.validate().unwrap();
        let elf = strip_vm_abi_trailer(&result.artifact_bytes);
        let reference = strip_vm_abi_trailer(&explicit.artifact_bytes);
        assert_eq!(elf, reference);
        let runtime = &result.metadata.runtime;
        assert_eq!(runtime.trusted_external_verifiers, explicit.metadata.runtime.trusted_external_verifiers);
        assert!(runtime.ckb_runtime_accesses.iter().any(|a| a.operation == "exec-process-replacement"));
        assert!(runtime
            .proof_plan
            .iter()
            .any(|p| { p.category == "exec-delegation" && p.evidence_tier == cellscript::EvidenceTier::TrustedExternal }));
        let formatted = cellscript::fmt::format_default(&result.ast).unwrap();
        assert!(formatted.contains("ckb::trusted_exec_cell_dep_no_args("));
        assert_eq!(strip_vm_abi_trailer(&compile(&formatted).artifact_bytes), elf);

        let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
        fixture.current_type_script_input_indices = vec![0];
        fixture.cell_deps = vec![FixtureCell { capacity: 100_000_000_000, type_script: None, data }];
        let observed = execute_cellscript_script(elf, &fixture);
        assert_eq!(observed.exit_code, expected);
        assert_eq!(observed.cycles, execute_cellscript_script(reference, &fixture).cycles);
        fixture.cell_deps[0].data = Bytes::from_static(b"different executable");
        assert!(!matches!(execute_cellscript_script(elf, &fixture).exit_code, 0 | 17));
        fixture.cell_deps.clear();
        assert!(!matches!(execute_cellscript_script(elf, &fixture).exit_code, 0 | 17));

        let mut spawn = declaration(&hash);
        spawn.operation = "spawn-wait".into();
        spawn.adapter = "no-args-v1".into();
        assert!(compile_custom_package(&short, vec![spawn]).is_err());
        assert!(compile_custom_package(&short.replace("));", "), 1);"), vec![declaration(&hash)]).is_err());
    }
}

#[test]
fn trusted_external_is_explicit_hash_bound_and_executes_in_ckb_vm() {
    let hash = cellscript_artifact_checker::ckb_blake2b256(ALWAYS_SUCCESS.as_ref());
    let result = compile_package(&hash, &hash).unwrap();
    result.validate().unwrap();
    let verifier = &result.metadata.runtime.trusted_external_verifiers[0];
    assert_eq!(verifier.evidence_tier, "trusted-external");
    assert!(!verifier.compiler_proves_internal_semantics);
    assert!(result.metadata.runtime.proof_plan.iter().any(|plan| {
        plan.origin == "action:verify"
            && plan.category == "exec-delegation"
            && plan.evidence_tier == cellscript::EvidenceTier::TrustedExternal
            && plan.on_chain_checked
    }));
    let ckb = result.metadata.constraints.ckb.as_ref().unwrap();
    assert_eq!(ckb.trusted_external_verifiers, result.metadata.runtime.trusted_external_verifiers);
    assert!(ckb.script_references.iter().any(|reference| {
        reference.scope == "action:verify"
            && reference.purpose == "trusted-external-exec"
            && reference.code_hash.as_deref() == Some(verifier.code_hash.as_str())
            && reference.hash_type.as_deref() == Some("data")
    }));
    assert!(result.metadata.runtime.transaction_runtime_input_requirements.iter().any(|requirement| {
        requirement.scope == "action:verify"
            && requirement.status == "trusted-external"
            && requirement.blocker.is_none()
            && requirement.abi == "runtime-load-cell-data-hash-before-delegation-v1"
    }));
    assert_eq!(result.metadata.runtime.proof_plan_soundness.status, "passed");
    let formatted = cellscript::fmt::format_default(&result.ast).unwrap();
    assert!(formatted.contains("ckb::trusted_exec_cell_dep_u8_args("));
    let tokens = cellscript::lexer::lex(&formatted).unwrap();
    cellscript::parser::parse(&tokens).unwrap();

    let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.cell_deps = vec![FixtureCell { capacity: 100_000_000_000, type_script: None, data: ALWAYS_SUCCESS.clone() }];
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
    assert_eq!(execution.exit_code, 0, "{:?}", execution.captured_debug);

    fixture.cell_deps[0].data = Bytes::from_static(b"not-the-declared-verifier");
    let rejected = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
    assert_ne!(rejected.exit_code, 0, "a different CellDep must fail before EXEC");
}

#[test]
fn trusted_external_package_binding_is_source_edition_independent() {
    let hash = cellscript_artifact_checker::ckb_blake2b256(ALWAYS_SUCCESS.as_ref());
    {
        let edition = CellScriptEdition::Edition2027;
        let result = compile_package_for_edition(&hash, &hash, edition).unwrap();
        result.validate().unwrap();
        assert_eq!(result.metadata.edition, edition);
        assert_eq!(result.metadata.runtime.trusted_external_verifiers[0].evidence_tier, "trusted-external");
    }
}

#[test]
fn trusted_external_spawn_wait_binds_hash_and_checks_child_exit() {
    let hash = cellscript_artifact_checker::ckb_blake2b256(ALWAYS_SUCCESS.as_ref());
    let result = compile_spawn_package(&hash);
    result.validate().unwrap();
    assert!(result.metadata.runtime.proof_plan.iter().any(|plan| {
        plan.origin == "action:verify"
            && plan.category == "spawn-delegation"
            && plan.evidence_tier == cellscript::EvidenceTier::TrustedExternal
            && plan.on_chain_checked
    }));

    let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.cell_deps = vec![FixtureCell { capacity: 100_000_000_000, type_script: None, data: ALWAYS_SUCCESS.clone() }];
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
    assert_eq!(execution.exit_code, 0, "{:?}", execution.captured_debug);

    fixture.cell_deps[0].data = Bytes::from_static(b"not-the-declared-verifier");
    let rejected = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
    assert_ne!(rejected.exit_code, 0, "a different child must fail before SPAWN");
}

#[test]
fn trusted_child_u64_requires_the_exact_hash_result_length_and_exit() {
    const VALUE: u64 = 0x89ab_cdef_0123_4567;
    let child = |words: &[u64], exit: u64| {
        let mut statements = "let fd = inherited_fd(0);\n".to_string();
        for word in words {
            statements.push_str(&format!("require pipe_write(fd, {word}) == 0;\n"));
        }
        statements.push_str(&format!("require close(fd) == 0;\nreturn {exit};"));
        let source = format!("module child_output;\npub action verify() -> u64 {{\n{statements}\n}}");
        let compiled = compile_with_executable_surface_policy(
            &source,
            options(CellScriptEdition::Edition2027),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        Bytes::copy_from_slice(strip_vm_abi_trailer(&compiled.artifact_bytes))
    };
    let parent = |bytes: &Bytes, declared: bool, named: bool| {
        let hash = cellscript_artifact_checker::ckb_blake2b256(bytes);
        let literal = format!(r#"b"{}""#, hash_literal(&hash));
        let (constant, argument) =
            if named { (format!("const PINNED_CODE: [u8; 32] = {literal};"), "PINNED_CODE".into()) } else { (String::new(), literal) };
        let source = format!(
            "module child_result;\n{constant}\npub action verify() -> u64 {{\nlet observed = ckb::trusted_spawn_read_cell_dep_u64(0, Hash::from_bytes({argument}));\nrequire observed == {VALUE};\nreturn 0;\n}}",
        );
        let mut config = declaration(&hash);
        config.operation = "spawn-wait".into();
        config.adapter = "u64-output-v1".into();
        config.guarantees = vec!["writes one little-endian result word for the test request".into()];
        compile_custom_package(&source, if declared { vec![config] } else { vec![] })
    };
    let valid = child(&[VALUE], 0);
    assert_eq!(parent(&valid, false, true).unwrap_err().code.as_deref(), Some("E2113"));
    for (label, bytes, expected) in [
        ("one word", valid.clone(), 0),
        ("no word", child(&[], 0), 1),
        ("extra word", child(&[VALUE, 0], 0), 1),
        ("child rejection", child(&[VALUE], 3), 1),
        ("wrong result", child(&[VALUE - 1], 0), 5),
    ] {
        let compiled = parent(&bytes, true, true).unwrap_or_else(|error| panic!("{label}: {error}"));
        compiled.validate().unwrap();
        assert!(cellscript::verifier_status::status_verifier_bindings(&compiled.metadata).unwrap().is_empty());
        if expected == 0 {
            assert_eq!(compiled.artifact_bytes, parent(&bytes, true, false).unwrap().artifact_bytes);
            let mut artifact = compiled.artifact_bytes.clone();
            let elf = parse_elf(&artifact, CheckerBudgets::default().instructions).unwrap();
            let pinned = cellscript_artifact_checker::ckb_blake2b256(&bytes);
            let rodata_start = elf.rodata.offset as usize;
            let rodata = &artifact[rodata_start..rodata_start + elf.rodata.size as usize];
            let offset = rodata.windows(pinned.len()).position(|window| window == pinned).unwrap();
            artifact[rodata_start + offset] ^= 1;
            let artifact_hash = hex::encode(cellscript_artifact_checker::ckb_blake2b256(&artifact));
            let mut record = compiled.verified_lowering_record.clone().unwrap();
            let mut source_map = compiled.source_artifact_map.clone().unwrap();
            let mut metadata = serde_json::to_value(&compiled.metadata).unwrap();
            record.artifact_hash.clone_from(&artifact_hash);
            source_map.artifact_hash.clone_from(&artifact_hash);
            metadata["artifact_hash"] = Value::String(artifact_hash.clone());
            metadata["verified_artifact"]["deployable_artifact_id"] = Value::String(artifact_hash);
            rebind(&mut record, &mut source_map, &mut metadata);
            let error = check_bundle_values(&artifact, &metadata, &record, &source_map, &CheckerBudgets::default()).unwrap_err();
            assert_eq!(error.code, CheckerRejectionCode::V2420TypedMachineBindingInvalid, "{error}");
            assert!(error.message.contains("pinned hash"), "{error}");
        }
        let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
        fixture.current_type_script_input_indices = vec![0];
        fixture.cell_deps = vec![FixtureCell { capacity: 100_000_000_000, type_script: None, data: bytes }];
        let elf = strip_vm_abi_trailer(&compiled.artifact_bytes);
        let execution = execute_cellscript_script(elf, &fixture);
        assert_eq!(execution.exit_code, expected, "{label}: {:?}", execution.captured_debug);
        fixture.cell_deps[0].data = ALWAYS_SUCCESS.clone();
        assert_eq!(execute_cellscript_script(elf, &fixture).exit_code, 1, "different CellDep code");
    }
}

#[test]
fn trusted_child_bytes_bind_the_complete_message_and_exact_manifest_length() {
    let literal = |bytes: &[u8]| bytes.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
    let child = |chunks: &[&[u8]], exit| {
        let mut statements = "let fd = inherited_fd(0);\n".to_string();
        for (index, bytes) in chunks.iter().enumerate() {
            statements.push_str(&format!(
                "let part{index}: [u8; {}] = b\"{}\";\nrequire pipe_write_bytes(fd, part{index}) == 0;\n",
                bytes.len(),
                literal(bytes),
            ));
        }
        statements.push_str(&format!("require close(fd) == 0;\nreturn {exit};"));
        let source = format!("module child_bytes;\npub action verify() -> u64 {{\n{statements}\n}}");
        let compiled = compile_with_executable_surface_policy(
            &source,
            options(CellScriptEdition::Edition2027),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        compiled.validate().unwrap();
        Bytes::copy_from_slice(strip_vm_abi_trailer(&compiled.artifact_bytes))
    };
    let parent = |child: &Bytes, result: &[u8], declared_width| {
        let hash = cellscript_artifact_checker::ckb_blake2b256(child);
        let source = format!(
            r#"module child_bytes_parent;
private const RESULT_BYTES: u64 = {};
pub action verify() -> u64 {{
    let result = ckb::trusted_spawn_read_cell_dep_bytes(0, Hash::from_bytes(b"{}"), RESULT_BYTES);
    let expected: [u8; {}] = b"{}";
    require result == expected;
    return 0;
}}"#,
            result.len(),
            hash_literal(&hash),
            result.len(),
            literal(result),
        );
        let mut declared = declaration(&hash);
        declared.operation = "spawn-wait".into();
        declared.adapter = format!("bytes-output-v1:{declared_width}");
        declared.guarantees = vec!["writes the fixed quote payload for the test".into()];
        compile_custom_package(&source, vec![declared])
    };
    let execute = |compiled: &CompileResult, bytes| {
        let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
        fixture.current_type_script_input_indices = vec![0];
        fixture.cell_deps = vec![FixtureCell { capacity: 100_000_000_000, type_script: None, data: bytes }];
        execute_cellscript_script(strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture)
    };

    let check_transport_mutations = |compiled: &CompileResult| {
        let elf = parse_elf(&compiled.artifact_bytes, CheckerBudgets::default().instructions).unwrap();
        let record = compiled.verified_lowering_record.as_ref().unwrap();
        let transport = record.entries.iter().find(|entry| entry.id == "runtime:__ckb_spawn_read_cell_dep_bytes").unwrap();
        let start = record.blocks.iter().find(|block| block.id == transport.entry_block).unwrap().range.start;
        let call = elf.control_flow.iter().find(|edge| edge.target == start).unwrap().address;
        let width_instruction =
            elf.instructions.iter().find(|word| word.address < call && word.word == ((81 << 20) | (13 << 7) | 0x13)).unwrap();
        let publication = elf.instructions.iter().find(|word| word.address == call + 4).unwrap();
        for (instruction, replacement, message) in [
            (width_instruction, width_instruction.word ^ (1 << 20), "machine transport length"),
            (publication, publication.word ^ (1 << 20), "invalid child result publication"),
        ] {
            let error = rejected_instruction(compiled, &elf, instruction.address, replacement);
            assert!(error.message.contains(message), "{error}");
        }
    };

    let payload = (1u8..=81).collect::<Vec<_>>();
    for (label, deployed, expected) in [
        ("segmented 81-byte result", child(&[&payload[..8], &payload[8..80], &payload[80..]], 0), 0),
        ("empty stream", child(&[], 0), 1),
        ("short stream", child(&[&payload[..80]], 0), 1),
        ("extra byte", child(&[&payload, &[99]], 0), 1),
        ("child rejected the operation", child(&[&payload], 3), 1),
        ("wrong last byte", child(&[&payload[..80], &[99]], 0), 5),
    ] {
        let compiled = parent(&deployed, &payload, payload.len()).unwrap_or_else(|error| panic!("{label}: {error}"));
        compiled.validate().unwrap();
        let execution = execute(&compiled, deployed.clone());
        assert_eq!(execution.exit_code, expected, "{label}: {execution:?}");
        let wrong_dep = execute(&compiled, ALWAYS_SUCCESS.clone());
        assert_eq!(wrong_dep.exit_code, 1, "{label}: changed CellDep: {wrong_dep:?}");
        if expected == 0 {
            check_transport_mutations(&compiled);
            let error = parent(&deployed, &payload, payload.len() - 1).unwrap_err();
            assert_eq!(error.code.as_deref(), Some("E2113"));
        }
    }
    for width in [1, 16, 128] {
        let payload = vec![0xab; width];
        let deployed = child(&[&payload], 0);
        let compiled = parent(&deployed, &payload, width).unwrap();
        let execution = execute(&compiled, deployed);
        assert_eq!(execution.exit_code, 0, "width {width}: {execution:?}");
        let wrong = child(&[&vec![0xac; width]], 0);
        let compiled = parent(&wrong, &payload, width).unwrap();
        let execution = execute(&compiled, wrong);
        assert_eq!(execution.exit_code, 5, "width {width}: wrong result: {execution:?}");
    }
}

#[test]
fn trusted_external_helper_scope_uses_the_typed_helper_identity() {
    let hash = cellscript_artifact_checker::ckb_blake2b256(ALWAYS_SUCCESS.as_ref());
    let result = compile_helper_package(&hash);
    result.validate().unwrap();
    assert_eq!(result.metadata.runtime.trusted_external_verifiers[0].scope, "helper:delegate");
    assert!(result.metadata.functions.iter().any(|function| {
        function.name == "delegate"
            && function
                .proof_plan
                .iter()
                .any(|plan| plan.evidence_tier == cellscript::EvidenceTier::TrustedExternal && plan.on_chain_checked)
    }));
}

#[test]
fn trusted_external_lock_scope_uses_the_selected_lock_identity() {
    let hash = cellscript_artifact_checker::ckb_blake2b256(ALWAYS_SUCCESS.as_ref());
    let result = compile_lock_package(&hash);
    result.validate().unwrap();
    assert_eq!(result.metadata.runtime.trusted_external_verifiers[0].scope, "lock:delegate");
    assert!(result.metadata.locks.iter().any(|lock| {
        lock.name == "delegate"
            && lock
                .proof_plan
                .iter()
                .any(|plan| plan.evidence_tier == cellscript::EvidenceTier::TrustedExternal && plan.on_chain_checked)
    }));
}

#[test]
fn trusted_external_defaults_to_deny_and_requires_an_exact_manifest_binding() {
    let hash = [0x11; 32];
    let raw = source(&hash, false);
    let error =
        compile_with_executable_surface_policy(&raw, options(CellScriptEdition::Edition2027), ExecutableSurfacePolicy::DenyFailClosed)
            .unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E2105"));

    let trusted = source(&hash, true);
    let error = compile_with_executable_surface_policy(
        &trusted,
        options(CellScriptEdition::Edition2027),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E2113"));

    let error = compile_package(&hash, &[0x22; 32]).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E2113"));

    let mut wrong_adapter = declaration(&hash);
    wrong_adapter.adapter = "hex4-v1".to_string();
    let error = compile_custom_package(&source(&hash, true), vec![wrong_adapter]).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E2113"));
    assert!(error.to_string().contains("no exact Cell.toml binding"));

    let dynamic_hash = source(&hash, true).replace("action verify() -> u64 {", "action verify(witness verifier_hash: Hash) -> u64 {");
    let dynamic_hash = dynamic_hash.replace(&format!("Hash::from_bytes(b\"{}\")", hash_literal(&hash)), "verifier_hash");
    let error = compile_with_executable_surface_policy(
        &dynamic_hash,
        options(CellScriptEdition::Edition2027),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_err();
    assert!(error.to_string().contains("code_hash must be a compile-time Hash literal"));
}

#[test]
fn trusted_external_declarations_are_closed_used_and_canonical() {
    let hash = [0xab; 32];
    let plain = "module plain;\npub action verify() -> u64 { return 0; }\n";
    let error = compile_custom_package(plain, vec![declaration(&hash)]).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E2113"));
    assert!(error.to_string().contains("unused"));

    let mut noncanonical = declaration(&hash);
    noncanonical.code_hash.make_ascii_uppercase();
    let error = compile_custom_package(&source(&hash, true), vec![noncanonical]).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E2113"));
    assert!(error.to_string().contains("canonical lowercase"));

    let duplicate = declaration(&hash);
    let error = compile_custom_package(&source(&hash, true), vec![duplicate.clone(), duplicate]).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E2113"));
    assert!(error.to_string().contains("duplicate"));

    let mixed = format!(
        "{}\n",
        source(&hash, true).replace("    require false;", "    ckb::exec_cell_dep_u8_args(0, 0, 0, 0, 0, 0);\n    require false;")
    );
    let error = compile_custom_package(&mixed, vec![declaration(&hash)]).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E2113"));
    assert!(error.to_string().contains("mixes trusted and undeclared"));

    let unknown_field = r#"
schema = "cellscript-trusted-external-verifier-v1"
name = "closed-record"
scope = "action:verify"
operation = "exec"
adapter = "u8-args-v1"
code_hash = "abababababababababababababababababababababababababababababababab"
hash_type = "data"
source_identity = "fixture"
applicability = "test"
trust_basis = "hash"
guarantees = ["rejects malformed input"]
evidence_tier = "checked-runtime"
"#;
    let error = toml::from_str::<cellscript::package::CkbTrustedExternalVerifierConfig>(unknown_field).unwrap_err();
    assert!(error.to_string().contains("unknown field `evidence_tier`"));
}

#[test]
fn independent_checker_rejects_hash_removal_and_tier_mutations() {
    let hash = cellscript_artifact_checker::ckb_blake2b256(ALWAYS_SUCCESS.as_ref());
    let result = compile_package(&hash, &hash).unwrap();
    let artifact = result.artifact_bytes;
    let metadata = serde_json::to_value(result.metadata).unwrap();
    let record = result.verified_lowering_record.unwrap();
    let source_map = result.source_artifact_map.unwrap();

    for mutation in ["hash", "adapter", "remove", "tier"] {
        let mut changed_record = record.clone();
        let mut changed_map = source_map.clone();
        let mut changed_metadata = metadata.clone();
        match mutation {
            "hash" => changed_record.typed_semantics.trusted_external_verifiers[0].code_hash = "22".repeat(32),
            "adapter" => changed_record.typed_semantics.trusted_external_verifiers[0].adapter = "hex4-v1".to_string(),
            "remove" => changed_record.typed_semantics.trusted_external_verifiers.clear(),
            "tier" => changed_record.typed_semantics.trusted_external_verifiers[0].evidence_tier = "checked-runtime".to_string(),
            _ => unreachable!(),
        }
        rebind(&mut changed_record, &mut changed_map, &mut changed_metadata);
        let error =
            check_bundle_values(&artifact, &changed_metadata, &changed_record, &changed_map, &CheckerBudgets::default()).unwrap_err();
        assert_eq!(error.code, CheckerRejectionCode::V2419TypedSemanticsInvalid, "{mutation}: {error}");
    }
}

#[test]
fn counter_proof_record_binds_vk_context_and_proof_width() {
    use cellscript_artifact_checker::{ExternalProofPolicy, ExternalProofProfile};
    let mut verifier = declaration(&[17; 32]);
    verifier.scope = "action:verify".into();
    verifier.operation = "spawn-wait".into();
    verifier.adapter = "hex4-v1".into();
    verifier.proof_policy = Some(ExternalProofPolicy {
        name: "Update".into(),
        profile: ExternalProofProfile::Groth16Counter,
        verification_key_hash: "22".repeat(32),
        domain: "33".repeat(32),
        action: "44".repeat(32),
    });
    let result = compile_custom_package(
        "module policy; pub action verify(witness p: ZkProof<Update>) -> u64 { zk::require_valid(p); return 0; }",
        vec![verifier],
    )
    .unwrap();
    let metadata = serde_json::to_value(result.metadata).unwrap();
    let record = result.verified_lowering_record.unwrap();
    let map = result.source_artifact_map.unwrap();
    for field in ["vk", "domain", "action", "profile", "constructor-capacity"] {
        let mut record = record.clone();
        let mut map = map.clone();
        let mut metadata = metadata.clone();
        let policy = record.typed_semantics.trusted_external_verifiers[0].proof_policy.as_mut().unwrap();
        match field {
            "vk" => policy.verification_key_hash = "aa".repeat(32),
            "domain" => policy.domain = "aa".repeat(32),
            "action" => policy.action = "aa".repeat(32),
            "profile" => policy.profile = ExternalProofProfile::CompactPlonkCounter,
            "constructor-capacity" => {
                let entry = record.typed_semantics.entries.iter_mut().find(|entry| entry.name == "verify").unwrap();
                let block = entry.blocks.iter_mut().find(|block| block.id == entry.entry_block).unwrap();
                let capacity = block.operations[0].operands[0].clone();
                let constructor = block.operations.iter_mut().find(|operation| operation.opcode == "collection-new").unwrap();
                constructor.operands.push(capacity);
            }
            _ => unreachable!(),
        }
        rebind(&mut record, &mut map, &mut metadata);
        let error = check_bundle_values(&result.artifact_bytes, &metadata, &record, &map, &CheckerBudgets::default()).unwrap_err();
        assert_eq!(error.code, CheckerRejectionCode::V2419TypedSemanticsInvalid, "{field}: {error}");
    }
}

#[test]
fn failure_abi_separates_child_rejection_from_transport_and_hash_failures() {
    let child = compile_with_executable_surface_policy(
        "module rejected; pub action verify() -> u64 { return 17; }",
        options(CellScriptEdition::Edition2027),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    let child = Bytes::copy_from_slice(strip_vm_abi_trailer(&child.artifact_bytes));
    for (data, expected) in [(ALWAYS_SUCCESS.clone(), 0), (child, 23)] {
        let hash = cellscript_artifact_checker::ckb_blake2b256(&data);
        let mut binding = declaration(&hash);
        binding.operation = "spawn-wait".into();
        binding.adapter = "hex4-v1".into();
        binding.guarantees = vec!["test child returns its fixture status".into()];
        let source = spawn_source(&hash)
            .replace("module trusted_external_spawn;", "module trusted_external_spawn; error Check { Denied = 23, }")
            .replace("ckb::trusted_spawn", "require ckb::trusted_spawn")
            .replace("    );", "    ) else Check::Denied;");
        let compile = |source: &str| compile_custom_package(source, vec![binding.clone()]);
        let result = compile(&source).unwrap();
        result.validate().unwrap();
        let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
        fixture.current_type_script_input_indices = vec![0];
        fixture.cell_deps = vec![FixtureCell { capacity: 100_000_000_000, type_script: None, data }];
        let execute = |r: &CompileResult| execute_cellscript_script(strip_vm_abi_trailer(&r.artifact_bytes), &fixture).exit_code;
        assert_eq!(execute(&result), expected);
        // Segment count differs from the local buffer. The transport must
        // reject before starting a child and retain its own failure code.
        assert_eq!(execute(&compile(&source.replace("        1,", "        2,")).unwrap()), 1);
        assert!(compile(&source.replace("Denied = 23", "Denied = 1")).is_err());
        assert!(compile(&source.replace("trusted_spawn_wait", "trusted_exec")).is_err());
        fixture.cell_deps[0].data = Bytes::from_static(b"different hash");
        let mismatch = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture).exit_code;
        assert!(!matches!(mismatch, 0 | 23));
        for replacement in [None, Some(0), Some(1), Some(22)] {
            let mut record = result.verified_lowering_record.clone().unwrap();
            let mut map = result.source_artifact_map.clone().unwrap();
            let mut metadata = serde_json::to_value(&result.metadata).unwrap();
            let mapping = &mut record.typed_semantics.trusted_external_verifiers[0].child_rejection;
            if let Some(code) = replacement {
                mapping.as_mut().unwrap().exit = code;
            } else {
                *mapping = None;
            }
            rebind(&mut record, &mut map, &mut metadata);
            assert!(check_bundle_values(&result.artifact_bytes, &metadata, &record, &map, &CheckerBudgets::default()).is_err());
        }
    }
}

fn packed_delegation(kind: &str, data: &Bytes) -> CompileResult {
    let hash = cellscript_artifact_checker::ckb_blake2b256(data);
    let mut binding = declaration(&hash);
    let body = match kind {
        "exec-byte" => source(&hash, true),
        "exec-hex" => {
            binding.adapter = "hex4-v1".into();
            spawn_source(&hash)
                .replace("trusted_spawn_wait", "trusted_exec")
                .replace("    return 0;", "    require false;\n    return 1;")
        }
        "spawn" => {
            binding.operation = "spawn-wait".into();
            binding.adapter = "hex4-v1".into();
            spawn_source(&hash)
        }
        _ => unreachable!(),
    };
    let expected = cellscript_artifact_checker::ckb_blake2b256(b"ckb!");
    let check = format!(
        r#"action verify() -> u64 {{
    require ckb::hash_data_packed(b"ckb!") == Hash::from_bytes(b"{}");"#,
        hash_literal(&expected)
    );
    let program = body.replace("action verify() -> u64 {", &check);
    compile_custom_package(&program, vec![binding]).unwrap()
}

#[test]
fn packed_hash_and_byte_exec() {
    run_packed_delegation("exec-byte");
}
#[test]
fn packed_hash_and_hex_exec() {
    run_packed_delegation("exec-hex");
}
#[test]
fn packed_hash_and_hex_spawn() {
    run_packed_delegation("spawn");
}

fn run_packed_delegation(kind: &str) {
    let result = packed_delegation(kind, &ALWAYS_SUCCESS);
    result.validate().unwrap();
    let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.cell_deps = vec![FixtureCell { capacity: 100_000_000_000, type_script: None, data: ALWAYS_SUCCESS.clone() }];
    let execute = |f: &_| execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), f).exit_code;
    assert_eq!(execute(&fixture), 0);
    fixture.cell_deps[0].data = Bytes::from_static(b"wrong program");
    assert_ne!(execute(&fixture), 0);
}

fn rejected_instruction(
    compiled: &CompileResult,
    elf: &cellscript_artifact_checker::ParsedElf,
    address: u64,
    replacement: u32,
) -> cellscript_artifact_checker::CheckerError {
    let record = compiled.verified_lowering_record.as_ref().unwrap();
    let mut artifact = compiled.artifact_bytes.clone();
    let offset = (elf.text.offset + address - elf.text.address) as usize;
    artifact[offset..offset + 4].copy_from_slice(&replacement.to_le_bytes());
    let artifact_hash = hex::encode(cellscript_artifact_checker::ckb_blake2b256(&artifact));
    let mut record = record.clone();
    let block = record.blocks.iter_mut().find(|block| block.range.contains(address)).unwrap();
    let start = (elf.text.offset + block.range.start - elf.text.address) as usize;
    let end = (elf.text.offset + block.range.end - elf.text.address) as usize;
    block.byte_digest = cellscript_artifact_checker::domain_hash_bytes("cellscript-machine-block-v1", &artifact[start..end]);
    let mut source_map = compiled.source_artifact_map.clone().unwrap();
    let mut metadata = serde_json::to_value(&compiled.metadata).unwrap();
    record.artifact_hash.clone_from(&artifact_hash);
    source_map.artifact_hash.clone_from(&artifact_hash);
    metadata["artifact_hash"] = Value::String(artifact_hash.clone());
    metadata["verified_artifact"]["deployable_artifact_id"] = Value::String(artifact_hash);
    rebind(&mut record, &mut source_map, &mut metadata);
    let error = check_bundle_values(&artifact, &metadata, &record, &source_map, &CheckerBudgets::default()).unwrap_err();
    assert_eq!(error.code, CheckerRejectionCode::V2420TypedMachineBindingInvalid, "{error}");
    error
}

#[test]
fn packed_hash_binds_process_bounds_private_writes_and_failure_status() {
    for (kind, name) in [
        ("exec-byte", "__ckb_exec_cell_dep_u8_args"),
        ("exec-hex", "__ckb_exec_cell_dep_hex4"),
        ("spawn", "__ckb_spawn_wait_cell_dep_hex4"),
    ] {
        let result = packed_delegation(kind, &ALWAYS_SUCCESS);
        let elf = parse_elf(&result.artifact_bytes, CheckerBudgets::default().instructions).unwrap();
        let record = result.verified_lowering_record.as_ref().unwrap();
        let owner = record.entries.iter().find(|e| e.name == name).unwrap();
        let instructions = elf
            .instructions
            .iter()
            .filter(|i| record.blocks.iter().any(|block| block.owner_entry == owner.id && block.range.contains(i.address)))
            .collect::<Vec<_>>();
        let limit = if kind == "exec-byte" { 4 } else { 256 };
        let bound = instructions.iter().find(|w| w.word == ((limit << 20) | (5 << 7) | 0x13)).unwrap();
        let failed = instructions.iter().find(|w| w.word == ((1 << 20) | (10 << 7) | 0x13)).unwrap();
        let write_base = if kind == "exec-byte" { 5 } else { 7 };
        let store = instructions.iter().find(|w| w.word & 0x000f_807f == (write_base << 15 | 0x23)).unwrap();
        for (insn, replacement) in
            [(bound, bound.word ^ (1 << 20)), (store, (store.word & !(31 << 15)) | (11 << 15)), (failed, failed.word ^ (1 << 20))]
        {
            let error = rejected_instruction(&result, &elf, insn.address, replacement);
            assert!(error.message.contains("process adapter"), "{kind}: {error}");
        }
    }
}

#[test]
fn packed_hash_preserves_rejection_and_process_replacement() {
    let rejected = compile_with_executable_surface_policy(
        "module closed; pub action verify() -> u64 { return 17; }",
        options(CellScriptEdition::Edition2027),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    let data = Bytes::copy_from_slice(strip_vm_abi_trailer(&rejected.artifact_bytes));
    let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.cell_deps = vec![FixtureCell { capacity: 100_000_000_000, type_script: None, data: data.clone() }];
    for (kind, expected) in [("exec-byte", 17), ("exec-hex", 17), ("spawn", 1)] {
        let result = packed_delegation(kind, &data);
        let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
        assert_eq!(execution.exit_code, expected, "{kind}");
    }
}

#[test]
fn no_args_status_verifier_checks_transport_identity_and_actual_machine_arguments() {
    let child = compile_with_executable_surface_policy(
        "module rejected; pub action verify() -> u64 { return 17; }",
        options(CellScriptEdition::Edition2027),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    let child = Bytes::copy_from_slice(strip_vm_abi_trailer(&child.artifact_bytes));
    for (data, expected) in [(ALWAYS_SUCCESS.clone(), 0), (child, 23)] {
        let hash = cellscript_artifact_checker::ckb_blake2b256(&data);
        let mut binding = declaration(&hash);
        binding.operation = "spawn-wait".into();
        binding.adapter = "no-args-v1".into();
        binding.guarantees = vec!["child observes the inherited transaction and reports status".into()];
        let source = format!(
            r#"module trusted_status;
            error Check {{ Denied = 23, }}
            pub action verify() -> u64 {{
                require ckb::trusted_spawn_wait_cell_dep_no_args(0, Hash::from_bytes(b"{}")) else Check::Denied;
                return 0;
            }}"#,
            hash_literal(&hash)
        );
        let result = compile_custom_package(&source, vec![binding.clone()]).unwrap();
        result.validate().unwrap();
        assert!(result
            .metadata
            .runtime
            .proof_plan
            .iter()
            .any(|p| p.category == "spawn-delegation" && p.evidence_tier == cellscript::EvidenceTier::TrustedExternal));
        let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
        fixture.current_type_script_input_indices = vec![0];
        fixture.cell_deps = vec![FixtureCell { capacity: 100_000_000_000, type_script: None, data }];
        let execute = |fixture: &_| execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), fixture).exit_code;
        assert_eq!(execute(&fixture), expected);
        fixture.cell_deps[0].data = Bytes::from_static(b"wrong verifier");
        assert!(!matches!(execute(&fixture), 0 | 23));
        fixture.cell_deps.clear();
        assert!(!matches!(execute(&fixture), 0 | 23));
        assert!(compile_custom_package(&source.replace(")) else", "), 0) else"), vec![binding.clone()]).is_err());
        binding.adapter = "hex4-v1".into();
        assert!(compile_custom_package(&source, vec![binding]).is_err());
        let elf = parse_elf(&result.artifact_bytes, CheckerBudgets::default().instructions).unwrap();
        let record = result.verified_lowering_record.as_ref().unwrap();
        let owner = record.entries.iter().find(|e| e.name == "__ckb_spawn_wait_cell_dep_no_args").unwrap();
        let argc = elf
            .instructions
            .iter()
            .find(|i| {
                i.word == 0x00013023
                    && record.blocks.iter().any(|block| block.owner_entry == owner.id && block.range.contains(i.address))
            })
            .unwrap();
        rejected_instruction(&result, &elf, argc.address, argc.word | (10 << 20));
    }
}
