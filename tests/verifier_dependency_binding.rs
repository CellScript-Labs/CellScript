//! The spawned BIP340 verifier is named by a compile-time hash and bound to a pinned CellDep data hash before anything is spawned.
use cellscript::{
    compile_with_executable_surface_policy, runtime_errors::CellScriptRuntimeError, strip_vm_abi_trailer, CellScriptEdition,
    CompileOptions, EntryWitnessArg, ExecutableSurfacePolicy,
};
use ckb_testtool::builtin::ALWAYS_SUCCESS;
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

const ACTION: &str = "pub action verify(witness message: Hash, witness pubkey: [u8; 32], witness signature: [u8; 64]) -> bool";
const VERIFIER: [u8; 32] = [0x11; 32];

fn hash_literal(bytes: [u8; 32]) -> String {
    format!("Hash::from_bytes(b\"{}\")", bytes.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>())
}

fn source(declarations: &str, action: &str, invocation: &str) -> String {
    format!("module verifier_binding;\n{declarations}\n{action} {{\n    {invocation};\n    true\n}}")
}

fn compile(source: &str, target: &str) -> cellscript::error::Result<cellscript::CompileResult> {
    compile_with_executable_surface_policy(
        source,
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            target: Some(target.into()),
            target_profile: Some("ckb".into()),
            ..Default::default()
        },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
}

/// The three admitted spellings of a trusted verifier identity, each with the
/// CellDep index the call spawns from.
fn trusted() -> [(String, &'static str, u64); 3] {
    let literal = hash_literal(VERIFIER);
    [
        (
            source(
                "",
                ACTION,
                &format!("verifier::btc::bip340::require_signature_from_cell_dep(3, {literal}, message, pubkey, signature)"),
            ),
            "inline literal, explicit CellDep",
            3,
        ),
        (
            source("", ACTION, &format!("verifier::btc::bip340::require_signature({literal}, message, pubkey, signature)")),
            "inline literal, CellDep 0",
            0,
        ),
        (
            source(
                &format!("private const VERIFIER: Hash = {literal};"),
                ACTION,
                "verifier::btc::bip340::require_signature_from_cell_dep(3, VERIFIER, message, pubkey, signature)",
            ),
            "module constant",
            3,
        ),
    ]
}

/// The offset of an emitted instruction line, not of a comment naming it.
fn instruction(assembly: &str, instruction: &str) -> usize {
    assembly.find(&format!("\n    {instruction}\n")).unwrap_or_else(|| panic!("missing `{instruction}`:\n{assembly}"))
}

#[test]
fn every_verifier_spawn_is_preceded_by_a_data_hash_requirement() {
    for (source, spelling, dependency) in trusted() {
        let result = compile(&source, "riscv64-elf").unwrap_or_else(|error| panic!("{spelling}: verifier call must compile: {error}"));
        result.validate().unwrap_or_else(|error| panic!("{spelling}: independently checked verifier artifact: {error}"));
        let assembly = String::from_utf8(compile(&source, "riscv64-asm").unwrap().artifact_bytes).unwrap();
        let sourced = instruction(&assembly, "call __ckb_source_cell_dep");
        let required = instruction(&assembly, "call __ckb_require_cell_data_hash");
        let spawned = instruction(&assembly, "call __ckb_spawn_with_fd1");
        assert!(
            sourced < required && required < spawned,
            "{spelling}: the dependency is not authenticated before the spawn:\n{assembly}"
        );
        // The requirement names the spawned dependency, not one beside it.
        assert!(
            assembly[..sourced].trim_end().ends_with(&format!("li a0, {dependency}")),
            "{spelling}: the source must select CellDep {dependency}:\n{}",
            &assembly[..sourced]
        );
    }
}

#[test]
fn the_verifier_data_hash_read_belongs_to_the_recorded_transaction_accesses() {
    for (source, spelling, dependency) in trusted() {
        let result = compile(&source, "riscv64-elf").unwrap_or_else(|error| panic!("{spelling}: verifier call must compile: {error}"));
        // The read is an ordinary effect fact of the action, as it is for an
        // explicit `ckb::require_cell_data_hash` in source.
        let read = cellscript_artifact_checker::effect_facts::ContextRead {
            source: cellscript_artifact_checker::effect_facts::ContextSource::CellDep,
            access: cellscript_artifact_checker::effect_facts::ContextAccess::CellData,
        };
        assert!(
            result.metadata.actions[0].effects.context_reads().contains(&read),
            "{spelling}: the CellDep data read is not an effect fact: {:?}",
            result.metadata.actions[0].effects.context_reads()
        );
        let accesses = &result.metadata.actions[0].ckb_runtime_accesses;
        let position = |operation: &str| {
            accesses
                .iter()
                .position(|access| access.operation == operation)
                .unwrap_or_else(|| panic!("{spelling}: {operation} is not recorded: {accesses:?}"))
        };
        let (sourced, required, spawned) = (position("source-cell-dep"), position("cell-data-hash-require"), position("bip340-spawn"));
        assert!(
            sourced < required && required < spawned,
            "{spelling}: the data hash read is not recorded ahead of the spawn: {accesses:?}"
        );
        let read = &accesses[required];
        assert_eq!(
            (read.syscall.as_str(), read.provenance.source.resolved_source.as_str(), read.provenance.source.binding.as_deref()),
            ("LOAD_CELL_BY_FIELD", "CellDep", Some("bip340_verifier_cell_dep")),
            "{spelling}"
        );
        assert_eq!((read.provenance.index.kind.as_str(), read.provenance.index.value), ("static", Some(dependency)), "{spelling}");
        // The spawn is recorded against the same resolved dependency.
        let spawn = &accesses[spawned];
        assert_eq!(
            (spawn.provenance.source.resolved_source.as_str(), spawn.provenance.index.value),
            ("CellDep", Some(dependency)),
            "{spelling}"
        );
    }
}

#[test]
fn a_verifier_identity_taken_from_the_transaction_is_rejected() {
    let witness_hash = "pub action verify(witness verifier_data_hash: Hash, witness message: Hash, witness pubkey: [u8; 32], witness signature: [u8; 64]) -> bool";
    let local = |invocation: &str| {
        format!("module verifier_binding;\n{ACTION} {{\n    let chosen: Hash = Hash::zero();\n    {invocation};\n    true\n}}")
    };
    let untrusted = "must be a compile-time hash";
    for (source, what) in [
        (
            source("", witness_hash, "verifier::btc::bip340::require_signature(verifier_data_hash, message, pubkey, signature)"),
            "a witness hash",
        ),
        (
            source(
                "",
                witness_hash,
                "verifier::btc::bip340::require_signature_from_cell_dep(3, verifier_data_hash, message, pubkey, signature)",
            ),
            "a witness hash",
        ),
        (local("verifier::btc::bip340::require_signature(chosen, message, pubkey, signature)"), "a local binding"),
        (local("verifier::btc::bip340::require_signature_from_cell_dep(3, chosen, message, pubkey, signature)"), "a local binding"),
    ] {
        let error = compile(&source, "riscv64-elf").expect_err(&format!("{what} must not name the verifier"));
        assert!(error.to_string().contains(untrusted), "{what}: {error}");
    }
    // A constant of another type is not an identity at all.
    let error = compile(
        &source(
            "private const VERIFIER: u64 = 0;",
            ACTION,
            "verifier::btc::bip340::require_signature(VERIFIER, message, pubkey, signature)",
        ),
        "riscv64-elf",
    )
    .expect_err("a non-hash constant must not name the verifier");
    assert!(error.to_string().contains("verifier_data_hash"), "{error}");
}

#[test]
fn verifier_calls_without_a_pinned_data_hash_are_rejected() {
    for invocation in [
        "verifier::btc::bip340::require_signature(message, pubkey, signature)",
        "verifier::btc::bip340::require_signature_from_cell_dep(3, message, pubkey, signature)",
    ] {
        let error = compile(&source("", ACTION, invocation), "riscv64-elf")
            .expect_err("a verifier call without its data hash must not type check");
        assert!(error.to_string().contains(invocation.split('(').next().unwrap()), "{error}");
    }
    for invocation in [
        "verifier::btc::bip340::require_signature(pubkey, message, pubkey, signature)",
        "verifier::btc::bip340::require_signature_from_cell_dep(3, pubkey, message, pubkey, signature)",
    ] {
        let error = compile(&source("", ACTION, invocation), "riscv64-elf").expect_err("a verifier pin must be a Hash");
        assert!(error.to_string().contains("verifier_data_hash"), "{error}");
    }
}

#[test]
fn a_substituted_verifier_dependency_is_rejected_before_the_spawn() {
    let mismatch = CellScriptRuntimeError::ScriptIdentityMismatch.code() as i64;
    let pinned = ckb_testtool::ckb_hash::blake2b_256(ALWAYS_SUCCESS.as_ref());
    let literal = hash_literal(pinned);
    for (invocation, index) in [
        (format!("verifier::btc::bip340::require_signature_from_cell_dep(3, {literal}, message, pubkey, signature)"), 3),
        (format!("verifier::btc::bip340::require_signature({literal}, message, pubkey, signature)"), 0),
    ] {
        let result = compile(&source("", ACTION, &invocation), "riscv64-elf")
            .unwrap_or_else(|error| panic!("verifier call must compile: {error}"));
        let action = &result.metadata.actions[0];
        let payload = action
            .entry_witness_args(&[
                EntryWitnessArg::Hash([0x22; 32]),
                EntryWitnessArg::Bytes(vec![0x33; 32]),
                EntryWitnessArg::Bytes(vec![0x44; 64]),
            ])
            .expect("witness payload");
        let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
        for dependencies in 0..=index + 1 {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.witnesses = vec![witness.as_bytes()];
            // Every dependency present is a program the spender chose; none has the pinned data hash.
            fixture.cell_deps = (0..dependencies)
                .map(|position| ckb_script_runner::FixtureCell {
                    capacity: 100_000_000,
                    type_script: None,
                    data: Bytes::from(vec![position as u8; 64]),
                })
                .collect();
            let execution = ckb_script_runner::execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
            // A missing dependency and a substituted one both stop before the spawn.
            if dependencies > index {
                assert_eq!(execution.exit_code, mismatch, "{invocation} with {dependencies} unrelated dependencies: {execution:?}");
            } else {
                assert_ne!(execution.exit_code, 0, "{invocation} without its dependency spawned anyway: {execution:?}");
            }
        }

        // A dependency that carries the pinned hash passes the binding.
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![witness.as_bytes()];
        fixture.cell_deps = (0..=index)
            .map(|_| ckb_script_runner::FixtureCell { capacity: 100_000_000, type_script: None, data: ALWAYS_SUCCESS.clone() })
            .collect();
        let execution = ckb_script_runner::execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
        assert_ne!(execution.exit_code, mismatch, "{invocation} rejected its pinned dependency: {execution:?}");
    }
}
