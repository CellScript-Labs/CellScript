use camino::Utf8Path;
use cellscript::{
    compile, compile_file_with_entry_action, compile_file_with_entry_lock, compile_metadata, CompileOptions, CompileResult,
    EntryWitnessArg, CURRENT_EDITION,
};
use ckb_testtool::{
    ckb_script::{ScriptError, TransactionScriptError},
    ckb_types::{bytes::Bytes, core::TransactionBuilder, packed, prelude::*},
    context::Context,
};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

fn options(target: &str) -> CompileOptions {
    CompileOptions {
        source_contracts: true,
        target: Some(target.to_string()),
        target_profile: Some("ckb".to_string()),
        ..CompileOptions::default()
    }
}

fn assert_contract(result: &CompileResult, kind: &str, name: &str) {
    let contract = &result.metadata.typed_semantics.foundation.entry_contract;
    assert_eq!(contract.exact_entry, format!("{kind}:{name}"));
    assert_eq!(contract.script_role, if kind == "lock" { "lock" } else { "type" });
    assert_eq!(contract.trigger, if kind == "lock" { "lock-group" } else { "type-group" });
    assert!(matches!(contract.dispatch, cellscript_artifact_checker::EntryDispatchContract::SingleEntry));
    if let Some(record) = &result.verified_lowering_record {
        assert_eq!(record.typed_semantics.foundation.entry_contract, *contract);
    }
    result.validate().expect("selected entry bundle must pass independent validation");
}

fn assert_execution(result: &CompileResult, kind: &str, name: &str, expected: Option<u64>, expected_exit: i64) {
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    if let Some(value) = expected {
        let args = [EntryWitnessArg::U64(value)];
        let payload = if kind == "lock" {
            result.metadata.locks.iter().find(|entry| entry.name == name).unwrap().entry_witness_args(&args).unwrap()
        } else {
            result.metadata.actions.iter().find(|entry| entry.name == name).unwrap().entry_witness_args(&args).unwrap()
        };
        fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
    }
    if kind == "lock" {
        let mut context = Context::new_with_deterministic_rng();
        let code = context.deploy_cell(Bytes::copy_from_slice(cellscript::strip_vm_abi_trailer(&result.artifact_bytes)));
        let lock = context.build_script(&code, Bytes::new()).unwrap();
        let cell = packed::CellOutput::new_builder().capacity::<packed::Uint64>(100_000_000_000u64.pack()).lock(lock).build();
        let input = context.create_cell(cell.clone(), Bytes::new());
        let transaction = context.complete_tx(
            TransactionBuilder::default()
                .input(packed::CellInput::new_builder().previous_output(input).build())
                .output(cell)
                .output_data(Bytes::new().pack())
                .witnesses(fixture.witnesses.pack())
                .build(),
        );
        let execution = context.verify_tx(&transaction, 10_000_000);
        let exit_code = match execution {
            Ok(_) => 0,
            Err(error) => {
                let Some(cause) = error.root_cause().downcast_ref::<TransactionScriptError>() else {
                    panic!("expected selected Lock execution: {error}");
                };
                let ScriptError::ValidationFailure(_, code) = cause.script_error() else {
                    panic!("expected selected Lock exit code: {error}");
                };
                i64::from(*code)
            }
        };
        assert_eq!(exit_code, expected_exit, "selected Lock exit code");
        return;
    }
    let execution = ckb_script_runner::execute_cellscript_script(cellscript::strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
    assert_eq!(execution.exit_code, expected_exit, "selected entry must run: {:?}", execution.captured_debug);
}

fn assert_default_selection(source: &str, kind: &str, name: &str, expected: Option<u64>) {
    let asm = compile(source, options("riscv64-asm")).unwrap();
    assert_contract(&asm, kind, name);
    let assembly = std::str::from_utf8(&asm.artifact_bytes).unwrap();
    let call = if expected.is_some() { format!("call {name}\n") } else { format!("j {name}\n") };
    assert!(assembly.contains(&call), "wrapper must invoke the advertised entry");

    let metadata = compile_metadata(source, CURRENT_EDITION, None).unwrap();
    assert_eq!(metadata.typed_semantics.foundation.entry_contract, asm.metadata.typed_semantics.foundation.entry_contract);

    let elf = compile(source, options("riscv64-elf")).unwrap();
    assert_contract(&elf, kind, name);
    assert_execution(&elf, kind, name, expected, 0);
}

#[test]
fn an_action_called_as_an_ordinary_action_uses_the_ordinary_wide_parameter_path() {
    // An action cannot call itself: direct recursion has no static depth
    // bound, and the checker refuses it. Another action reaches the same
    // body through the ordinary call path.
    let source = r#"
module called_wide_entry;
pub action callee(witness left: u128, witness right: u128, witness expected: u128, witness direct: bool) -> u64 {
    require left + right == expected;
    return 0;
}
pub action main(witness left: u128, witness right: u128, witness expected: u128, witness direct: bool) -> u64 {
    return callee(left, right, expected, direct);
}
"#;
    let asm = compile(source, options("riscv64-asm")).unwrap();
    let body = std::str::from_utf8(&asm.artifact_bytes).unwrap().split_once("\nmain:\n").unwrap().1;
    assert!(body.contains("call callee\n"));
    // Each parameter is read from a slot of main's own frame and passed in
    // registers. Nothing is read through the entry wrapper's parameter
    // pointer, so no following word can be mistaken for a parameter.
    for parameter in
        ["left pointer=a0 length=a1", "right pointer=a2 length=a3", "expected pointer=a4 length=a5", "scalar direct -> a6"]
    {
        assert!(
            body.contains(&format!("# cellscript abi: call callee fixed-byte param {parameter}"))
                || body.contains(&format!("# cellscript abi: call callee {parameter}")),
            "{parameter}"
        );
    }
    assert!(!body.contains("(t5)"), "an ordinary call does not read through the entry wrapper's parameter pointer: {body}");
    let elf = compile(source, options("riscv64-elf")).unwrap();
    assert_contract(&elf, "action", "main");
    let left = (1 << 90) + 3;
    for (direct, expected, exit_code) in [(true, left + 2, 0), (false, left + 2, 0), (false, left + 3, 5)] {
        let arguments =
            [EntryWitnessArg::U128(left), EntryWitnessArg::U128(2), EntryWitnessArg::U128(expected), EntryWitnessArg::Bool(direct)];
        let entry = elf.metadata.actions.iter().find(|action| action.name == "main").unwrap();
        let payload = entry.entry_witness_args(&arguments).unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
        let executed = ckb_script_runner::execute_cellscript_script(&elf.artifact_bytes, &fixture);
        assert_eq!(executed.exit_code, exit_code);
    }
}

#[test]
fn named_main_precedes_an_earlier_no_argument_action() {
    assert_default_selection(
        r#"
module entry_selection;
pub action decoy() -> u64 {

        require false;
        return 0;
}
pub action main(witness expected: u64) -> u64 {

        require expected == 42;
        return 0;
}
"#,
        "action",
        "main",
        Some(42),
    );
}

#[test]
fn first_no_argument_action_precedes_an_earlier_parameterized_action() {
    assert_default_selection(
        r#"
module entry_selection;
pub action decoy(witness expected: u64) -> u64 {

        require false;
        return expected;
}
pub action selected() -> u64 {

        return 0;
}
pub action later() -> u64 {

        require false;
        return 0;
}
"#,
        "action",
        "selected",
        None,
    );
}

#[test]
fn first_parameterized_action_is_the_fallback_without_main_or_no_argument_actions() {
    assert_default_selection(
        r#"
module entry_selection;
pub action selected(witness expected: u64) -> u64 {

        require expected == 42;
        return 0;
}
pub action later(witness other: u64) -> u64 {

        require false;
        return other;
}
"#,
        "action",
        "selected",
        Some(42),
    );
}

#[test]
fn an_action_precedes_a_lock_even_when_the_lock_is_declared_first() {
    assert_default_selection(
        r#"
module entry_selection;
pub lock decoy() {

        false
}
pub action selected() -> u64 {

        return 0;
}
"#,
        "action",
        "selected",
        None,
    );
}

#[test]
fn first_lock_is_selected_when_no_actions_exist() {
    assert_default_selection(
        r#"
module entry_selection;
pub lock selected(witness expected: u64) {

        expected == 42
}

pub lock later() {

        false
}
"#,
        "lock",
        "selected",
        Some(42),
    );
}

#[test]
fn selected_lock_captures_values_in_inlined_and_ordinary_private_calls() {
    let source = r#"
module inline_lock;
private fn first(a: u64, b: u64) -> u64 { let _ = b; return a; }
pub action unrelated() { require false; }
pub lock selected_lock(witness value: u64) {
    let mut current = value;
    let before = first(a: current, b: { current = 65; 0 });
    require before == 42;
    require current == 65;
    true
}
"#;
    let directory = tempfile::tempdir().unwrap();
    let input = Utf8Path::from_path(directory.path()).unwrap().join("policy.cell");
    std::fs::write(&input, source).unwrap();
    for (diagnostics, retains_helper) in [
        (cellscript::CompilerDiagnostics::default(), false),
        (cellscript::CompilerDiagnostics::default().without(cellscript::OptimizationPass::Inlining), true),
    ] {
        let result =
            compile_file_with_entry_lock(&input, CompileOptions { diagnostics, ..options("riscv64-elf") }, "selected_lock").unwrap();
        assert_contract(&result, "lock", "selected_lock");
        let entries = &result.verified_lowering_record.as_ref().unwrap().typed_semantics.entries;
        assert_eq!(entries.iter().any(|entry| entry.name == "first"), retains_helper);
        assert_execution(&result, "lock", "selected_lock", Some(42), 0);
        assert_execution(
            &result,
            "lock",
            "selected_lock",
            Some(65),
            cellscript::runtime_errors::CellScriptRuntimeError::AssertionFailed as i64,
        );
    }
}

#[test]
fn explicit_action_and_lock_scopes_keep_their_resolved_contracts() {
    let source = r#"
module entry_selection;
pub action main() -> u64 {

        require false;
        return 0;
}
pub action selected(witness expected: u64) -> u64 {

        require expected == 42;
        return 0;
}
pub lock first() {

        false
}
pub lock selected_lock(witness expected: u64) {

        expected == 42
}
"#;
    let directory = tempfile::tempdir().unwrap();
    let input = Utf8Path::from_path(directory.path()).unwrap().join("policy.cell");
    std::fs::write(&input, source).unwrap();
    let action = compile_file_with_entry_action(&input, options("riscv64-elf"), "selected").unwrap();
    assert_contract(&action, "action", "selected");
    assert_execution(&action, "action", "selected", Some(42), 0);
    let lock = compile_file_with_entry_lock(&input, options("riscv64-elf"), "selected_lock").unwrap();
    assert_contract(&lock, "lock", "selected_lock");
    assert_execution(&lock, "lock", "selected_lock", Some(42), 0);
}

#[test]
fn explicit_scope_cannot_be_overridden_by_retained_main_or_no_argument_actions() {
    for dependency in ["main", "zero_argument"] {
        let source = format!(
            r#"
module entry_selection;
pub fn zero(value: u64) -> u64 {{
    return value - value;
}}
action {dependency}() -> u64 {{

        return zero(1);
}}
pub action selected(witness expected: u64) -> u64 {{

        require expected == 42;
        return {dependency}();
}}
"#
        );
        let directory = tempfile::tempdir().unwrap();
        let input = Utf8Path::from_path(directory.path()).unwrap().join("policy.cell");
        std::fs::write(&input, &source).unwrap();
        let result = compile_file_with_entry_action(&input, options("riscv64-elf"), "selected").unwrap();
        assert_contract(&result, "action", "selected");
        assert!(result.metadata.actions.iter().any(|action| action.name == dependency), "called action must remain available");
        // The standard strategy may inline zero. The selected entry must still
        // execute its transitive behavior and reject the wrong witness below.
        assert_execution(&result, "action", "selected", Some(42), 0);
        assert_execution(&result, "action", "selected", Some(13), 5);
    }
}

#[test]
fn explicit_entry_keeps_transitive_enum_payload_layouts_without_retaining_unrelated_types() {
    let source = r#"
module nested_entry_scope;
pub enum Inner { Value(u64), Empty, }
pub struct Payload { inner: Inner, }
pub enum Outer { Wrapped(Payload), Empty, }
pub struct Unrelated { ignored: u64, }
pub action selected(witness choice: Outer) {  require true; }
"#;
    let directory = tempfile::tempdir().unwrap();
    let input = Utf8Path::from_path(directory.path()).unwrap().join("nested.cell");
    std::fs::write(&input, source).unwrap();
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_file_with_entry_action(
            &input,
            CompileOptions { source_contracts: true, diagnostics, ..options("riscv64-elf") },
            "selected",
        )
        .unwrap();
        assert_contract(&result, "action", "selected");
        let types = &result.verified_lowering_record.as_ref().unwrap().typed_semantics.types;
        for name in ["Inner", "Payload", "Outer"] {
            assert!(types.iter().any(|ty| ty.name == name), "missing {name} at strategy {diagnostics}");
        }
        assert!(!types.iter().any(|ty| ty.name == "Unrelated"));
        // Outer::Wrapped(Payload { inner: Inner::Value(42) }): two u8 tags
        // followed by the fixed little-endian u64 payload.
        let mut value = vec![0, 0];
        value.extend_from_slice(&42u64.to_le_bytes());
        let action = result.metadata.actions.iter().find(|entry| entry.name == "selected").unwrap();
        let payload = action.entry_witness_args(&[EntryWitnessArg::Bytes(value)]).unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
        let execution =
            ckb_script_runner::execute_cellscript_script(cellscript::strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
        assert_eq!(execution.exit_code, 0, "nested witness at strategy {diagnostics}: {:?}", execution.captured_debug);
    }
}

#[test]
fn selected_entry_retains_identity_only_generic_type_evidence() {
    let source = r#"
module generic_identity_scope;
private resource IdentityToken has consume { amount: u64, }
private struct Number has copy, drop, store, fixed, serializable, non_linear { value: u64, }
private enum Choice { Value(Number), Empty, }
private struct Pair<T: fixed_value> { left: T, right: T, }
private struct Unrelated { ignored: u64, }
pub struct Marker<phantom T> has copy, drop, store, fixed, serializable, non_linear { value: u64, }
pub fn tag<T: fixed_value>() -> u64 { ckb::cell_capacity(source::input(0)) }
pub action selected(witness marker: Marker<(IdentityToken, IdentityToken)>, witness nested: Marker<(Choice, [Pair<u64>; 2])>) {

    require tag::<Number>() > 0;
}
"#;
    let directory = tempfile::tempdir().unwrap();
    let input = Utf8Path::from_path(directory.path()).unwrap().join("generic.cell");
    std::fs::write(&input, source).unwrap();
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_file_with_entry_action(
            &input,
            CompileOptions { source_contracts: true, diagnostics, ..options("riscv64-elf") },
            "selected",
        )
        .unwrap();
        let typed = &result.verified_lowering_record.as_ref().unwrap().typed_semantics;
        for name in ["IdentityToken", "Number", "Choice"] {
            assert!(typed.types.iter().any(|ty| ty.name == name), "missing identity-only {name} at {diagnostics}");
        }
        assert!(typed.types.iter().any(|ty| ty.name.starts_with("Pair__mono__")));
        assert!(!typed.types.iter().any(|ty| ty.name == "Unrelated"));
        assert!(typed.foundation.roles.is_empty(), "phantom Cell identity does not create a runtime Cell role");
        cellscript_artifact_checker::interface::inspect_bundle(
            &result.artifact_bytes,
            &serde_json::to_vec(&result.metadata).unwrap(),
            &serde_json::to_vec(result.verified_lowering_record.as_ref().unwrap()).unwrap(),
            &serde_json::to_vec(result.source_artifact_map.as_ref().unwrap()).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        let bytes = EntryWitnessArg::Bytes(42u64.to_le_bytes().to_vec());
        let payload = result.metadata.actions[0].entry_witness_args(&[bytes.clone(), bytes]).unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
        let execution =
            ckb_script_runner::execute_cellscript_script(cellscript::strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
        assert_eq!(execution.exit_code, 0, "phantom layout at {diagnostics}: {:?}", execution.captured_debug);
    }
}

#[test]
fn selected_entry_retains_the_generic_layout_of_an_erased_record() {
    let source = r#"
module scoped_generic_record;
private struct Pair<T: fixed_value> { value: T, }
private struct Unrelated { value: u64, }
private fn extract(value: u64) -> u64 {
    let pair: Pair<u64> = new Pair<u64> { value: value, };
    pair.value
}
pub action selected(witness value: u64) { require extract(value) > 0; }
pub action other(witness value: Unrelated) { require value.value > 0; }
"#;
    let directory = tempfile::tempdir().unwrap();
    let input = Utf8Path::from_path(directory.path()).unwrap().join("main.cell");
    std::fs::write(&input, source).unwrap();
    let optimized = compile_file_with_entry_action(&input, options("riscv64-elf"), "selected").unwrap();
    assert_contract(&optimized, "action", "selected");
    let typed = &optimized.verified_lowering_record.as_ref().unwrap().typed_semantics;
    let instance = typed.instantiations.iter().find(|instance| instance.template == "Pair").unwrap();
    assert_eq!(instance.type_arguments, ["u64"]);
    assert!(typed.types.iter().any(|ty| ty.name == instance.lowered_names[0]));
    assert!(!typed.types.iter().any(|ty| ty.name == "Unrelated"));
    assert!(!typed.entries.iter().any(|entry| entry.name == "extract" || entry.name == "other"));

    std::fs::write(&input, source.replace("require extract(value) > 0", "require value > 0")).unwrap();
    let direct = compile_file_with_entry_action(&input, options("riscv64-elf"), "selected").unwrap();
    assert_eq!(optimized.artifact_bytes, direct.artifact_bytes);
    assert_execution(&optimized, "action", "selected", Some(1), 0);
    assert_execution(&optimized, "action", "selected", Some(0), 5);
}

#[test]
fn selected_entry_joins_helper_argument_ranges_and_rechecks_mutation() {
    let directory = tempfile::tempdir().unwrap();
    let input = Utf8Path::from_path(directory.path()).unwrap().join("main.cell");
    std::fs::write(
        &input,
        r#"
module scoped_argument_bounds;
private fn classify(mode: u64, turn: bool) -> u64 {
    let mut current = mode;
    if turn {
        current = 24;
    }
    if current >= 24 {
        return 41;
    }
    return 0;
}
private fn guarded(mode: u64, maximum: u64, turn: bool) -> u64 {
    if mode > maximum {
        return 7;
    }
    return classify(mode, turn);
}
pub action selected(witness mode: u64) -> u64 {
    if mode > 23 { return 7; }
    return guarded(mode, 23, false) + guarded(mode, 23, false);
}
pub action mixed(witness mode: u64) -> u64 {
    if mode > 23 { return 7; }
    return guarded(mode, 23, false) + guarded(mode, 23, true);
}
pub lock open(witness mode: u64) {
    if mode >= 24 { return false; }
    guarded(mode, 23, false) == 0 && guarded(mode, 23, false) == 0
}
"#,
    )
    .unwrap();
    let elf = options("riscv64-elf");
    for (name, admitted) in [("selected", 0), ("mixed", 41)] {
        let result = compile_file_with_entry_action(&input, elf.clone(), name).unwrap();
        assert_contract(&result, "action", name);
        for (mode, expected) in [(0, admitted), (23, admitted), (24, 7), (u64::MAX, 7)] {
            assert_execution(&result, "action", name, Some(mode), expected);
        }
    }
    let lock = compile_file_with_entry_lock(&input, elf, "open").unwrap();
    assert_contract(&lock, "lock", "open");
    assert_execution(&lock, "lock", "open", Some(23), 0);
    assert_execution(&lock, "lock", "open", Some(24), 5);
}

#[test]
fn specialization_marker_is_reserved_by_the_source_generic_kernel() {
    for declaration in [
        "struct Note__mono__not_hex { value: u64 }",
        "fn echo__mono__ff(value: u64) -> u64 { value }",
        "fn forged__mono__753634(value: u64) -> u64 { value }",
    ] {
        let source = format!("module reserved_marker;\n{declaration}\npub action main() {{ require true; }}");
        let error = compile(&source, options("riscv64-elf")).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("E2110"));
        assert!(error.message.contains("compiler-reserved monomorphization marker"), "{error}");
    }
}

#[test]
fn imported_generic_contracts_keep_owner_identity_and_lowered_aliases() {
    let directory = tempfile::tempdir().unwrap();
    let root = Utf8Path::from_path(directory.path()).unwrap();
    std::fs::write(root.join("other.cell"), "module imported_generic_other;\npub struct Pair<T: fixed_value> { value: T, }").unwrap();
    std::fs::write(
        root.join("dep.cell"),
        r#"
module imported_generic_owner;
pub struct Pair<T: fixed_value> { left: T, right: T, }
pub fn first<T: fixed_value>(value: T) -> T { value }
pub fn swap<T: fixed_value>(pair: Pair<T>) -> Pair<T> { new Pair<T> { left: pair.right, right: pair.left, } }
"#,
    )
    .unwrap();
    let input = root.join("main.cell");
    std::fs::write(
        &input,
        r#"
module imported_generic_consumer;
use imported_generic_owner::Pair as Duo;
use imported_generic_owner::first as pick;
use imported_generic_owner::swap as flip;
use imported_generic_other::Pair as Other;
pub action selected(witness pair: Duo<u64>, witness other: Other<u64>) {

    require pick::<u64>(pair.left) == pair.left;
    let swapped: Duo<u64> = flip::<u64>(pair);
    require swapped.left == pair.right;
}
"#,
    )
    .unwrap();
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_file_with_entry_action(
            &input,
            CompileOptions { source_contracts: true, diagnostics, ..options("riscv64-elf") },
            "selected",
        )
        .unwrap();
        let typed = &result.verified_lowering_record.as_ref().unwrap().typed_semantics;
        let pair = typed
            .instantiations
            .iter()
            .find(|instance| instance.template == "Pair" && instance.module == "imported_generic_owner")
            .unwrap();
        assert_eq!(pair.module, "imported_generic_owner");
        assert!(pair.lowered_names.iter().any(|name| name.starts_with("Duo__mono__")));
        assert_eq!(pair.parameters.len(), 1);
        let other = typed
            .instantiations
            .iter()
            .find(|instance| instance.template == "Pair" && instance.module == "imported_generic_other")
            .unwrap();
        assert!(other.lowered_names.iter().any(|name| name.starts_with("Other__mono__")));
        assert_eq!(typed.types.iter().find(|ty| ty.name.starts_with("Duo__mono__")).unwrap().fields.len(), 2);
        assert_eq!(typed.types.iter().find(|ty| ty.name.starts_with("Other__mono__")).unwrap().fields.len(), 1);
        if !diagnostics.is_standard() {
            let first = typed.instantiations.iter().find(|instance| instance.template == "first").unwrap();
            assert_eq!(first.module, "imported_generic_owner");
            assert!(first.lowered_names.iter().all(|name| typed.entries.iter().any(|entry| &entry.name == name)));
            assert!(first.lowered_names.iter().any(|name| name.ends_with(".first__mono__753634")));
            let swap = typed.instantiations.iter().find(|instance| instance.template == "swap").unwrap();
            assert_eq!(swap.module, "imported_generic_owner");
            assert!(swap.lowered_names.iter().all(|name| typed.entries.iter().any(|entry| &entry.name == name)));
            assert!(swap.lowered_names.iter().any(|name| name.ends_with(".swap__mono__753634")));
        }
        cellscript_artifact_checker::interface::inspect_bundle(
            &result.artifact_bytes,
            &serde_json::to_vec(&result.metadata).unwrap(),
            &serde_json::to_vec(result.verified_lowering_record.as_ref().unwrap()).unwrap(),
            &serde_json::to_vec(result.source_artifact_map.as_ref().unwrap()).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        let pair_bytes = [11u64.to_le_bytes(), 23u64.to_le_bytes()].concat();
        let payload = result.metadata.actions[0]
            .entry_witness_args(&[EntryWitnessArg::Bytes(pair_bytes), EntryWitnessArg::Bytes(42u64.to_le_bytes().to_vec())])
            .unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
        let execution =
            ckb_script_runner::execute_cellscript_script(cellscript::strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
        assert_eq!(execution.exit_code, 0, "imported generic aggregate at {diagnostics}: {:?}", execution.captured_debug);
    }
}

#[test]
fn missing_or_ambiguous_explicit_ir_entries_fail_before_codegen() {
    let source = "module entry_selection;\npub action main() -> u64 {  return 0; }";
    let ast = cellscript::frontend::parse(source, CURRENT_EDITION).unwrap();
    let mut ir = cellscript::ir::generate(&ast).unwrap();
    ir.entry_selection = cellscript::ir::IrEntrySelection::Action("missing".to_string());
    let error =
        cellscript::codegen::generate(&ir, &cellscript::codegen::CodegenOptions::default(), cellscript::ArtifactFormat::RiscvElf)
            .expect_err("missing explicit entry must never fall back to main");
    assert_eq!(error.code.as_deref(), Some("E2101"));
    assert!(error.message.contains("found 0"));

    ir.entry_selection = cellscript::ir::IrEntrySelection::Action("main".to_string());
    ir.items.push(ir.items[0].clone());
    let error =
        cellscript::codegen::generate(&ir, &cellscript::codegen::CodegenOptions::default(), cellscript::ArtifactFormat::RiscvElf)
            .expect_err("ambiguous explicit entry must never choose the first callable");
    assert_eq!(error.code.as_deref(), Some("E2101"));
    assert!(error.message.contains("found 2"));
}

#[test]
fn helper_only_modules_have_no_advertised_entry() {
    let metadata =
        compile_metadata("module entry_selection;\npub fn identity(value: u64) -> u64 { return value; }", CURRENT_EDITION, None)
            .unwrap();
    let contract = &metadata.typed_semantics.foundation.entry_contract;
    assert_eq!(contract.exact_entry, "none");
    assert_eq!(contract.script_role, "none");
    assert_eq!(contract.trigger, "none");
}
