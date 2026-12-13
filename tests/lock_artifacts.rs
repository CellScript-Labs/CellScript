#![cfg(not(feature = "wasm"))]

use cellscript::{
    artifact::{
        compile_artifact, compile_artifact_metadata, compile_sources_artifact, ArtifactContext, ArtifactDeclaration, ArtifactDispatch,
        EntryCellBindings, EntryCoverage,
    },
    strip_vm_abi_trailer, CompileOptions, EntryWitnessArg, ExecutableSurfacePolicy, InMemorySource,
};
use cellscript_artifact_checker::{CellBindingMembership, CellBindingRole, CellBindingSource};
use ckb_testtool::{
    ckb_script::{ScriptError, TransactionScriptError},
    ckb_types::{bytes::Bytes, core::TransactionBuilder, packed, prelude::*},
    context::Context,
};

const SOURCE: &str = include_str!("syntax_combo/authoring/lock-artifact.cell");

fn options() -> CompileOptions {
    CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }
}

#[test]
fn named_lock_artifacts_select_one_lock_and_inline_its_pure_helper() {
    let declaration = ArtifactDeclaration::single_lock_group("vault-lock", "unlock");
    let result = compile_artifact(SOURCE, options(), declaration.clone(), ExecutableSurfacePolicy::DenyFailClosed).unwrap();
    result.validate().unwrap();
    assert!(result.metadata.actions.is_empty());
    assert_eq!(result.metadata.locks.len(), 1);
    assert_eq!(result.metadata.locks[0].name, "unlock");
    assert!(!result.metadata.functions.iter().any(|helper| helper.name == "permitted"));
    let ordinary = compile_artifact(
        SOURCE,
        CompileOptions {
            diagnostics: cellscript::CompilerDiagnostics::default().without(cellscript::OptimizationPass::Inlining),
            ..options()
        },
        declaration.clone(),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    ordinary.validate().unwrap();
    assert!(ordinary.metadata.functions.iter().any(|helper| helper.name == "permitted"));
    assert_eq!(result.metadata.interface_hash, ordinary.metadata.interface_hash);
    let foundation = &result.metadata.typed_semantics.foundation;
    assert_eq!(
        (&*foundation.entry_contract.script_role, &*foundation.entry_contract.trigger, &*foundation.entry_contract.exact_entry),
        ("lock", "lock-group", "lock:unlock")
    );
    let cells = foundation.entry_contract.cells.as_ref().unwrap();
    assert_eq!(cells.coverage, EntryCoverage::AuthorizationOnly);
    assert_eq!(cells.bindings, EntryCellBindings::GroupRelative);
    assert!(cells.layout.is_none());
    let binding = &result.metadata.typed_semantics.entries.iter().find(|entry| entry.id == "lock:unlock").unwrap().cell_bindings[0];
    assert_eq!(
        (binding.role, binding.source, binding.ordinal, binding.membership),
        (CellBindingRole::ReadOnly, CellBindingSource::GroupInput, 0, CellBindingMembership::CurrentLockGroup)
    );
    let inspected = compile_artifact_metadata(SOURCE, options(), declaration).unwrap();
    assert_eq!(inspected.typed_semantics, result.metadata.typed_semantics);

    let denied = compile_artifact(
        SOURCE,
        options(),
        ArtifactDeclaration::single_lock_group("deny-lock", "deny"),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    denied.validate().unwrap();
    assert_eq!(denied.metadata.locks[0].name, "deny");
    assert!(denied.metadata.functions.is_empty());
}

#[test]
fn lock_artifact_binding_is_independent_of_schema_imports_and_helper_placement() {
    let declaration = ArtifactDeclaration::single_lock_group("vault", "unlock");
    let schema = "pub resource Vault has store { value: u64, }";
    let imported = SOURCE.replace(schema, "use lock_schema::Vault as State;").replace("vault: Vault", "vault: State");
    let sources = [
        InMemorySource { path: "main.cell".into(), source: imported, role: None },
        InMemorySource { path: "schema.cell".into(), source: format!("module lock_schema; {schema}"), role: None },
    ];
    compile_sources_artifact(&sources, "main.cell", options(), declaration.clone(), ExecutableSurfacePolicy::DenyFailClosed)
        .unwrap()
        .validate()
        .unwrap();
    let helper = "pub fn permitted(value: u64, expected: u64) -> bool {\n    value == expected\n}";
    let moved = SOURCE.replace(helper, "").replace("pub lock unlock", &format!("{helper}\npub lock unlock"));
    let before = compile_artifact(SOURCE, options(), declaration.clone(), ExecutableSurfacePolicy::DenyFailClosed).unwrap();
    let after = compile_artifact(&moved, options(), declaration, ExecutableSurfacePolicy::DenyFailClosed).unwrap();
    assert_eq!(before.metadata.typed_semantics, after.metadata.typed_semantics);
    assert_eq!(
        before.metadata.locks[0].entry_witness_args(&[EntryWitnessArg::U64(7)]).unwrap(),
        after.metadata.locks[0].entry_witness_args(&[EntryWitnessArg::U64(7)]).unwrap()
    );
}

#[test]
fn lock_artifact_retains_explicit_read_only_cell_dependencies() {
    let source = "module lock_dependency;\npub resource Config has store { value: u64, }\npub lock configured(read config: Config) { config.value == 7 }";
    let result = compile_artifact(
        source,
        options(),
        ArtifactDeclaration::single_lock_group("config", "configured"),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    result.validate().unwrap();
    let binding =
        &result.metadata.typed_semantics.entries.iter().find(|entry| entry.id == "lock:configured").unwrap().cell_bindings[0];
    assert_eq!(
        (binding.role, binding.source, binding.membership),
        (CellBindingRole::ReadOnly, CellBindingSource::CellDep, CellBindingMembership::Unproven)
    );
    assert!(result.metadata.locks[0].entry_witness_args(&[]).unwrap().is_empty());
}

#[test]
fn lock_artifacts_reject_unsupported_context_coverage_and_port_combinations() {
    for mutation in ["context", "layout", "bindings", "coverage", "dispatch", "tags"] {
        let mut declaration = ArtifactDeclaration::single_lock_group("vault", "unlock");
        match mutation {
            "context" => declaration.context = ArtifactContext::TypeGroup {},
            "layout" => declaration.layout = Some("Vault".into()),
            "bindings" => declaration.bindings = EntryCellBindings::TransactionAbsolute,
            "coverage" => declaration.coverage = EntryCoverage::FixedGroup,
            "dispatch" => declaration.dispatch = ArtifactDispatch::PolicyWitnessV1,
            "tags" => declaration.actions.push(cellscript::artifact::ArtifactAction { tag: 1, action: "unlock".into() }),
            _ => unreachable!(),
        }
        assert!(declaration.validate().is_err(), "{mutation}");
    }
    for source in [
        SOURCE.replace("witness claimed", "input claimed"),
        SOURCE.replace("protected vault: Vault", "protected vault: Vault, protected other: Vault"),
    ] {
        assert!(compile_artifact(
            &source,
            options(),
            ArtifactDeclaration::single_lock_group("vault", "unlock"),
            ExecutableSurfacePolicy::DenyFailClosed
        )
        .is_err());
    }
    assert!(compile_artifact(
        SOURCE,
        options(),
        ArtifactDeclaration::single_lock_group("wrong-kind", "unrelated"),
        ExecutableSurfacePolicy::DenyFailClosed
    )
    .is_err());
}

fn execute(value: u64, claimed: u64, limit: u64, payload: bool) -> Result<u64, String> {
    execute_source(SOURCE, value, claimed, limit, payload)
}

fn execute_source(source: &str, value: u64, claimed: u64, limit: u64, payload: bool) -> Result<u64, String> {
    execute_code(source, value, claimed, limit, payload).map_err(|code| format!("Lock exit {code}"))
}

fn execute_code(source: &str, value: u64, claimed: u64, limit: u64, payload: bool) -> Result<u64, i8> {
    let native = compile_artifact(
        source,
        options(),
        ArtifactDeclaration::single_lock_group("vault", "unlock"),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    native.validate().unwrap();
    let foreign = cellscript::compile("module foreign; pub lock allow() { true }", options()).unwrap();
    let mut context = Context::new_with_deterministic_rng();
    let foreign_code = context.deploy_cell(Bytes::copy_from_slice(strip_vm_abi_trailer(&foreign.artifact_bytes)));
    let foreign_lock = context.build_script(&foreign_code, Bytes::new()).unwrap();
    let native_code = context.deploy_cell(Bytes::copy_from_slice(strip_vm_abi_trailer(&native.artifact_bytes)));
    let native_lock = context.build_script(&native_code, Bytes::copy_from_slice(&limit.to_le_bytes())).unwrap();
    let make_cell = |lock: packed::Script| packed::CellOutput::new_builder().capacity(10_000_000_000u64).lock(lock).build();
    let unrelated = context.create_cell(make_cell(foreign_lock.clone()), Bytes::copy_from_slice(&99u64.to_le_bytes()));
    let protected = context.create_cell(make_cell(native_lock), Bytes::copy_from_slice(&value.to_le_bytes()));
    let mut builder = TransactionBuilder::default()
        .input(packed::CellInput::new_builder().previous_output(unrelated).build())
        .input(packed::CellInput::new_builder().previous_output(protected).build())
        .output(make_cell(foreign_lock))
        .output_data(Bytes::new().pack());
    if payload {
        let bytes = native.metadata.locks[0].entry_witness_args(&[EntryWitnessArg::U64(claimed)]).unwrap();
        let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(bytes)).pack()).build().as_bytes();
        builder = builder.witnesses([Bytes::new(), witness].pack());
    }
    let transaction = context.complete_tx(builder.build());
    context.verify_tx(&transaction, 10_000_000).map_err(|error| {
        let Some(cause) = error.root_cause().downcast_ref::<TransactionScriptError>() else {
            panic!("expected script failure: {error}")
        };
        let ScriptError::ValidationFailure(_, code) = cause.script_error() else { panic!("expected validation failure: {error}") };
        *code
    })
}

#[test]
fn selected_lock_mutable_witness_remains_a_local_value_binding() {
    let source = SOURCE
        .replace("witness claimed: u64", "mut witness claimed: u64")
        .replace("    claimed == limit", "    claimed = claimed + 1;\n    claimed == limit");
    assert!(source.contains("claimed = claimed + 1;"));
    assert!(execute_source(&source, 8, 7, 8, true).unwrap() > 0);
    assert!(execute_source(&source, 8, 8, 8, true).is_err());
    assert!(execute_source(&source, 7, 7, 8, true).is_err());
}

#[test]
fn selected_lock_artifact_executes_protected_group_input_args_and_witness_in_ckb_vm() {
    assert!(execute(7, 7, 7, true).unwrap() > 0);
    assert!(execute(7, 8, 7, true).is_err());
    assert!(execute(7, 99, 99, true).is_err(), "transaction Input[0] must not supply the protected Cell value");
    assert!(execute(7, 7, 7, false).is_err());
}

const TYPED_LOCK: &str = r#"module vault;
error SpendError {
    WrongClaim = 7,
    WrongValue = -128,
}
pub resource Vault has store { value: u64, }

pub lock unlock(protected vault: Vault, lock_args limit: u64, witness claimed: u64) {
    require claimed == limit else SpendError::WrongClaim;
    require vault.value == limit else SpendError::WrongValue;
    true
}
"#;

#[test]
fn failure_abi_keeps_first_failed_condition_and_signed_lock_exits() {
    for (value, claimed, expected) in [(7, 7, 0), (7, 6, 7), (5, 7, -128), (5, 6, 7)] {
        let result = execute_code(TYPED_LOCK, value, claimed, 7, true);
        if expected == 0 {
            assert!(result.unwrap() > 0);
        } else {
            assert_eq!(result.unwrap_err(), expected);
        }
    }
}

#[test]
fn failure_abi_rejects_invalid_declarations_and_unresolved_variants() {
    for invalid in ["0", "-129", "128", "999", "-128", "not_a_code"] {
        assert!(cellscript::compile(&TYPED_LOCK.replace("WrongClaim = 7", &format!("WrongClaim = {invalid}")), options()).is_err());
    }
    for (from, to) in [("::WrongValue", "::Unknown"), ("SpendError::", "Unbound::"), ("WrongValue =", "WrongClaim =")] {
        assert!(cellscript::compile(&TYPED_LOCK.replace(from, to), options()).is_err());
    }
}

#[test]
fn failure_abi_preserves_short_circuit_traps_and_helper_precedence() {
    let src = TYPED_LOCK.replace("pub resource Vault", "fn permits(value: u64, limit: u64) -> bool { require value != 9 else SpendError::WrongClaim; return value == limit || 42 / value == 6; }\npub resource Vault")
        .replace("require claimed == limit else SpendError::WrongClaim;","require permits(claimed, limit) else SpendError::WrongValue;");
    // A skipped division, a taken trap, a nested rejection, then an ordinary false result.
    assert!(execute_code(&src, 0, 0, 0, true).unwrap() > 0);
    assert_eq!(execute_code(&src, 3, 0, 7, true), Err(20));
    assert_eq!(execute_code(&src, 3, 9, 7, true), Err(7));
    assert_eq!(execute_code(&src, 3, 2, 7, true), Err(-128));
}

#[test]
fn failure_abi_round_trips_and_binds_signed_assignments() {
    let source = include_str!("syntax_combo/seeds/failure-abi.cell");
    cellscript::fmt::verify_idempotent(source, Default::default()).unwrap();
    let compiled = cellscript::compile(source, options()).unwrap();
    let abi = compiled.metadata.typed_semantics.failure_abi.as_ref().unwrap();
    assert_eq!(abi.schema, cellscript_artifact_checker::FAILURE_ABI_SCHEMA);
    assert_eq!(abi.assignments.iter().map(|v| v.exit).collect::<Vec<_>>(), [7, -128]);
    compiled.validate().unwrap();
}

fn script_args_exit(code: &[u8], args: &[u8]) -> i8 {
    let mut context = Context::new_with_deterministic_rng();
    let program = context.deploy_cell(Bytes::copy_from_slice(strip_vm_abi_trailer(code)));
    let lock = context.build_script(&program, Bytes::copy_from_slice(args)).unwrap();
    let cell = packed::CellOutput::new_builder().lock(lock).capacity(200_000_000_000u64).build();
    let prev = context.create_cell(cell.clone(), Bytes::new());
    let tx = TransactionBuilder::default()
        .input(packed::CellInput::new_builder().previous_output(prev).build())
        .output(cell)
        .output_data(Bytes::new().pack())
        .witness(Bytes::from_static(b"opaque external bytes").pack())
        .build();
    let tx = context.complete_tx(tx);
    let Err(error) = context.verify_tx(&tx, 10_000_000) else { return 0 };
    let script = error.root_cause().downcast_ref::<TransactionScriptError>().unwrap();
    let ScriptError::ValidationFailure(_, code) = script.script_error() else { panic!("unexpected script failure: {error}") };
    *code
}

#[test]
fn script_args_only_keep_fixed_pointers_and_outgoing_words_in_a_smaller_frame() {
    let source = r#"module fixed_arguments;
pub lock unlock(lock_args first: Hash, lock_args second: Hash, lock_args wide: u128,
            lock_args small: u8, lock_args medium: u16, lock_args last: u64) {
    require first == second;
    require wide == 18446744073709551617;
    require small == 7;
    require medium == 513;
    require last == 19;
    true
}"#;
    let args =
        [[0x23u8; 64].as_slice(), &((1u128 << 64) + 1).to_le_bytes(), &[7], &513u16.to_le_bytes(), &19u64.to_le_bytes()].concat();
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_artifact(
            source,
            CompileOptions { diagnostics, ..options() },
            ArtifactDeclaration::single_lock_group("fixed", "unlock"),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        let mut record = result.verified_lowering_record.clone().unwrap();
        let wrapper = record.entries.iter().position(|e| e.name == "_cellscript_entry").unwrap();
        assert_eq!(record.entries[wrapper].frame_size_bytes, 1280 + 16);
        let metadata = serde_json::to_vec(&result.metadata).unwrap();
        let map = serde_json::to_vec(result.source_artifact_map.as_ref().unwrap()).unwrap();
        let check = |record: &_| {
            cellscript_artifact_checker::check_bundle(
                &result.artifact_bytes,
                &metadata,
                &serde_json::to_vec(record).unwrap(),
                &map,
                &Default::default(),
            )
        };
        check(&record).unwrap();
        record.entries[wrapper].frame_size_bytes -= 16;
        assert!(check(&record).is_err());
        assert!(result.metadata.locks[0].entry_witness_args(&[]).unwrap().is_empty());
        assert_eq!(script_args_exit(&result.artifact_bytes, &args), 0);
        for offset in [0, 32, 64, 72, 80, 81, 83, 90] {
            let mut changed = args.clone();
            changed[offset] ^= 1;
            assert_eq!(script_args_exit(&result.artifact_bytes, &changed), 5, "offset {offset}");
        }
        assert_eq!(script_args_exit(&result.artifact_bytes, &args[..90]), 25);
        assert_eq!(script_args_exit(&result.artifact_bytes, &[args.as_slice(), &[0]].concat()), 25);
    }
}

#[test]
fn script_args_only_retain_the_full_load_script_bound() {
    let source = "module large_parameter; pub lock unlock(lock_args payload: [u8; 971]) { require payload[970] == 7; true }";
    let result = compile_artifact(
        source,
        options(),
        ArtifactDeclaration::single_lock_group("large", "unlock"),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    result.validate().unwrap();
    let wrapper = result.verified_lowering_record.as_ref().unwrap().entries.iter().find(|e| e.name == "_cellscript_entry").unwrap();
    assert_eq!(wrapper.frame_size_bytes, 1280);
    // The canonical Script adds 53 bytes to the argument array.
    assert_eq!(script_args_exit(&result.artifact_bytes, &[7; 970]), 25);
    assert_eq!(script_args_exit(&result.artifact_bytes, &[7; 971]), 0);
    assert_eq!(script_args_exit(&result.artifact_bytes, &[7; 972]), 25);
    let mixed = compile_artifact(
        SOURCE,
        options(),
        ArtifactDeclaration::single_lock_group("mixed", "unlock"),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    let wrapper = mixed.verified_lowering_record.as_ref().unwrap().entries.iter().find(|e| e.name == "_cellscript_entry").unwrap();
    assert_eq!(wrapper.frame_size_bytes, 5376);
}
