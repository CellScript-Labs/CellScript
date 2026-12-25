//! Runtime mechanics for explicit persistent Type policies. These fixtures do
//! not authenticate token issuance or ownership and are not a token standard.

use super::*;
use crate::policy_witness::{
    decode_policy_witness_bundle, encode_policy_witness_bundle, PolicyScriptRole, PolicyWitnessRecord, POLICY_WITNESS_MAGIC,
};
use crate::{
    strip_vm_abi_trailer, CellScriptEdition, CompileOptions, CompileResult, EntryWitnessArg, ExecutableSurfacePolicy, CURRENT_EDITION,
};
use ckb_testtool::{
    ckb_types::{bytes::Bytes, core::TransactionBuilder, packed, prelude::*},
    context::Context,
};
use std::sync::OnceLock;

const SOURCE: &str = r#"
module policy_vm_mechanics;
pub resource Token has store, consume, burn { amount: u64, }
pub action common() { require true; }
pub action mint(witness amount: u64, witness recipient: Address) {
    require amount == 7;
    create Token { amount: amount, } with_lock(recipient)
}
pub action transfer(input before: Token, witness amount: u64, witness recipient: Address) {
    require before.amount == 7;
    require amount == before.amount;
    let preserved = before.amount;
    consume before;
    create Token { amount: preserved, } with_lock(recipient)
}
pub action merge(input left: Token, input right: Token, witness recipient: Address) {
    require left.amount == 7;
    require right.amount == 5;
    require left.amount <= 18446744073709551615 - right.amount;
    let amount = left.amount + right.amount;
    consume left;
    consume right;
    create Token { amount: amount, } with_lock(recipient)
}
pub action burn(input before: Token) {
    require before.amount == 7;
    destroy_singleton_type(before);
}
"#;

const MINT: u32 = 0;
const TRANSFER: u32 = 17;
const MERGE: u32 = 255;
const BURN: u32 = u32::MAX;
const CAPACITY: u64 = 100_000_000_000;

fn declaration() -> ArtifactDeclaration {
    ArtifactDeclaration {
        name: "TokenPolicy".to_string(),
        context: ArtifactContext::TypeGroup {},
        bindings: crate::artifact::EntryCellBindings::GroupRelative,
        coverage: crate::artifact::EntryCoverage::FixedGroup,
        layout: Some("Token".to_string()),
        dispatch: ArtifactDispatch::PolicyWitnessV1,
        entry: None,
        actions: vec![
            ArtifactAction { tag: MINT, action: "mint".to_string() },
            ArtifactAction { tag: TRANSFER, action: "transfer".to_string() },
            ArtifactAction { tag: MERGE, action: "merge".to_string() },
            ArtifactAction { tag: BURN, action: "burn".to_string() },
        ],
        common_checks: vec!["common".to_string()],
    }
}

fn options() -> CompileOptions {
    CompileOptions { edition: CURRENT_EDITION, target: Some("riscv64-elf".to_string()), ..Default::default() }
}

fn shared_status() -> ArtifactDeclaration {
    ArtifactDeclaration {
        name: "payment".into(),
        context: ArtifactContext::LockAndType {},
        bindings: EntryCellBindings::TransactionAbsolute,
        coverage: EntryCoverage::ActionDefined,
        layout: None,
        dispatch: ArtifactDispatch::SingleEntry,
        entry: Some("verify".into()),
        actions: vec![],
        common_checks: vec![],
    }
}

#[test]
fn lock_and_type_checks_status_in_each_group_without_extra_instructions() {
    let source = r#"module shared_status;
pub action verify() -> u64 {
    if ckb::cell_count(source::input(0)) != 1 { return 23; }
    return 0;
}"#;
    let compiled = compile_artifact(source, options(), shared_status(), ExecutableSurfacePolicy::DenyFailClosed).unwrap();
    compiled.validate().unwrap();
    let plain = compile_artifact(
        source,
        options(),
        ArtifactDeclaration { context: ArtifactContext::TypeGroup {}, ..shared_status() },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    assert_eq!(strip_vm_abi_trailer(&compiled.artifact_bytes), strip_vm_abi_trailer(&plain.artifact_bytes));
    let metadata = compile_artifact_metadata(source, options(), shared_status()).unwrap();
    let contract = &metadata.typed_semantics.foundation.entry_contract;
    assert_eq!(contract, &compiled.metadata.typed_semantics.foundation.entry_contract);
    assert_eq!(contract.script_role, "lock-and-type");
    assert_eq!(contract.trigger, "lock-or-type-group");
    assert_ne!(metadata.typed_semantics_hash, plain.metadata.typed_semantics_hash);
    for (as_lock, as_type) in [(true, false), (false, true), (true, true)] {
        let mut ctx = Context::new_with_deterministic_rng();
        let script = deploy(&mut ctx, &compiled, &[]);
        let other = deploy(&mut ctx, foreign(), &[]);
        let target = cell(if as_lock { &script } else { &other }, as_type.then_some(&script));
        let mut tx = TransactionBuilder::default().output(cell(&other, None)).output_data(data(1).pack());
        for count in 1..=2 {
            let point = ctx.create_cell(target.clone(), data(1));
            tx = tx.input(packed::CellInput::new_builder().previous_output(point).build());
            let transaction = ctx.complete_tx(tx.clone().build());
            let result = ctx.verify_tx(&transaction, 30_000_000);
            if count == 1 {
                result.expect("single input succeeds");
            } else {
                assert_exit(format!("{:?}", result.expect_err("second input must reject")), 23);
            }
        }
    }
}

#[test]
fn lock_and_type_rejects_role_specific_inputs_and_implicit_results() {
    for source in [
        "action verify(witness value: u64) -> u64 { return value; }",
        "action verify() -> bool { true }",
        "action verify() { require true; }",
        "fn count() -> u64 { return ckb::cell_count(source::group_input(0)); } action verify() -> u64 { return count(); }",
        "action verify() -> u64 { return ckb::cell_count(source::group_output(0)); }",
    ] {
        let source = format!("module shared_invalid;\n{source}");
        let err = compile_artifact_metadata(&source, options(), shared_status()).unwrap_err();
        assert!(err.message.contains("lock-and-type"), "{err:?}");
    }
    for bad in [
        ArtifactDeclaration { bindings: EntryCellBindings::GroupRelative, ..shared_status() },
        ArtifactDeclaration { coverage: EntryCoverage::AuthorizationOnly, ..shared_status() },
        ArtifactDeclaration { layout: Some("Token".into()), ..shared_status() },
        ArtifactDeclaration { dispatch: ArtifactDispatch::PolicyWitnessV1, ..shared_status() },
    ] {
        assert!(bad.validate().is_err());
    }
}

fn policy(failing_common: bool) -> &'static CompileResult {
    static POLICY: OnceLock<CompileResult> = OnceLock::new();
    static FAILING: OnceLock<CompileResult> = OnceLock::new();
    let cache = if failing_common { &FAILING } else { &POLICY };
    cache.get_or_init(|| {
        let source = if failing_common { SOURCE.replace("require true", "require false") } else { SOURCE.to_string() };
        let compiled = compile_artifact(&source, options(), declaration(), ExecutableSurfacePolicy::DenyFailClosed)
            .expect("fixed policy fixture compiles without fail-closed placeholders");
        compiled.validate().expect("policy bundle independently validates");
        compiled
    })
}

fn foreign() -> &'static CompileResult {
    static FOREIGN: OnceLock<CompileResult> = OnceLock::new();
    FOREIGN.get_or_init(|| {
        crate::compile("module policy_vm_foreign;\npub lock allow() { true }", options()).expect("test-only always-success Lock")
    })
}

fn deploy(context: &mut Context, compiled: &CompileResult, args: &[u8]) -> packed::Script {
    let code = context.deploy_cell(Bytes::copy_from_slice(strip_vm_abi_trailer(&compiled.artifact_bytes)));
    context.build_script(&code, Bytes::copy_from_slice(args)).unwrap()
}

fn cell(lock: &packed::Script, type_script: Option<&packed::Script>) -> packed::CellOutput {
    packed::CellOutput::new_builder()
        .capacity::<packed::Uint64>(CAPACITY.pack())
        .lock(lock.clone())
        .type_(type_script.cloned().pack())
        .build()
}

fn data(amount: u64) -> Bytes {
    Bytes::copy_from_slice(&amount.to_le_bytes())
}

fn args(compiled: &CompileResult, tag: u32, recipient: &packed::Script) -> Vec<u8> {
    let (name, values) = match tag {
        MINT => ("mint", vec![EntryWitnessArg::U64(7), EntryWitnessArg::Address(recipient.calc_script_hash().unpack())]),
        TRANSFER => ("transfer", vec![EntryWitnessArg::U64(7), EntryWitnessArg::Address(recipient.calc_script_hash().unpack())]),
        MERGE => ("merge", vec![EntryWitnessArg::Address(recipient.calc_script_hash().unpack())]),
        BURN => return Vec::new(),
        _ => return Vec::new(),
    };
    compiled.metadata.actions.iter().find(|action| action.name == name).unwrap().entry_witness_args(&values).unwrap()
}

fn record(script: &packed::Script, tag: u32, args: Vec<u8>) -> PolicyWitnessRecord {
    PolicyWitnessRecord { role: PolicyScriptRole::Type, script_hash: script.calc_script_hash().unpack(), tag, args }
}

fn witness(bundle: Vec<u8>) -> Bytes {
    packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(bundle)).pack()).build().as_bytes()
}

#[derive(Clone, Copy, Default)]
enum Invocation {
    #[default]
    Type,
    Lock,
    Ambiguous,
}

struct Case<'a> {
    tag: u32,
    inputs: &'a [u64],
    outputs: &'a [u64],
    prepend_input: bool,
    prepend_output: bool,
    invocation: Invocation,
    witness_at: Option<usize>,
}

impl<'a> Case<'a> {
    fn new(tag: u32, inputs: &'a [u64], outputs: &'a [u64]) -> Self {
        Self { tag, inputs, outputs, prepend_input: true, prepend_output: true, invocation: Invocation::Type, witness_at: None }
    }
}

fn execute(
    compiled: &CompileResult,
    case: Case<'_>,
    mutate: impl FnOnce(Vec<u8>, &packed::Script, &packed::Script) -> Vec<u8>,
) -> std::result::Result<u64, String> {
    execute_with_cell_data(compiled, case, mutate, |bytes| bytes)
}

fn execute_with_cell_data(
    compiled: &CompileResult,
    case: Case<'_>,
    mutate: impl FnOnce(Vec<u8>, &packed::Script, &packed::Script) -> Vec<u8>,
    cell_data: impl Fn(Bytes) -> Bytes,
) -> std::result::Result<u64, String> {
    let mut context = Context::new_with_deterministic_rng();
    let foreign = deploy(&mut context, foreign(), &[]);
    let script = deploy(&mut context, compiled, &[0x71]);
    let policy_cell = match case.invocation {
        Invocation::Type => cell(&foreign, Some(&script)),
        Invocation::Lock => cell(&script, None),
        Invocation::Ambiguous => cell(&script, Some(&script)),
    };
    let mut transaction = TransactionBuilder::default();
    if case.prepend_input {
        let out_point = context.create_cell(cell(&foreign, None), data(99));
        transaction = transaction.input(packed::CellInput::new_builder().previous_output(out_point).build());
    }
    for amount in case.inputs {
        let out_point = context.create_cell(policy_cell.clone(), cell_data(data(*amount)));
        transaction = transaction.input(packed::CellInput::new_builder().previous_output(out_point).build());
    }
    if case.prepend_output {
        transaction = transaction.output(cell(&foreign, None)).output_data(data(99).pack());
    }
    for amount in case.outputs {
        transaction = transaction.output(policy_cell.clone()).output_data(cell_data(data(*amount)).pack());
    }
    let bundle = encode_policy_witness_bundle(&[record(&script, case.tag, args(compiled, case.tag, &foreign))]).unwrap();
    let bundle = mutate(bundle, &script, &foreign);
    let index = case.witness_at.unwrap_or_else(|| {
        if case.inputs.is_empty() {
            usize::from(case.prepend_output)
        } else {
            usize::from(case.prepend_input)
        }
    });
    let mut witnesses = vec![Bytes::new(); index];
    witnesses.push(witness(bundle));
    let transaction = context.complete_tx(transaction.witnesses(witnesses.pack()).build());
    context.verify_tx(&transaction, 30_000_000).map_err(|error| format!("{error:?}"))
}

fn unchanged(bundle: Vec<u8>, _: &packed::Script, _: &packed::Script) -> Vec<u8> {
    bundle
}

#[test]
fn certified_fixed_cell_read_gates_check_real_group_bytes_and_lengths_in_vm() {
    for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
        let mut selected = declaration();
        selected.actions.retain(|action| matches!(action.tag, MINT | BURN));
        let compiled = compile_artifact(
            SOURCE,
            CompileOptions { source_contracts: true, diagnostics, ..options() },
            selected,
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        cellscript_artifact_checker::fixed_cell_reads::check_fixed_cell_reads(
            &compiled.artifact_bytes,
            &serde_json::to_vec(&compiled.metadata).unwrap(),
            &serde_json::to_vec(compiled.verified_lowering_record.as_ref().unwrap()).unwrap(),
            &serde_json::to_vec(compiled.source_artifact_map.as_ref().unwrap()).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        cellscript_artifact_checker::fixed_cell_storage::check_fixed_cell_parameter_storage(
            &compiled.artifact_bytes,
            &serde_json::to_vec(&compiled.metadata).unwrap(),
            &serde_json::to_vec(compiled.verified_lowering_record.as_ref().unwrap()).unwrap(),
            &serde_json::to_vec(compiled.source_artifact_map.as_ref().unwrap()).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        for (tag, inputs, outputs) in [(MINT, &[][..], &[7][..]), (BURN, &[7][..], &[][..])] {
            for prepend in [false, true] {
                let case = || {
                    let mut case = Case::new(tag, inputs, outputs);
                    case.prepend_input = prepend;
                    case.prepend_output = prepend;
                    case
                };
                execute_with_cell_data(&compiled, case(), unchanged, |bytes| {
                    assert_eq!(bytes.as_ref(), &[7, 0, 0, 0, 0, 0, 0, 0]);
                    bytes
                })
                .unwrap();
                for length in [7, 9, 512, 513] {
                    let error = execute_with_cell_data(&compiled, case(), unchanged, |bytes| {
                        let mut actual = bytes.to_vec();
                        actual.resize(length, 0xA5);
                        Bytes::from(actual)
                    })
                    .unwrap_err();
                    assert_exit(error, 4);
                }
            }
        }
    }
}

#[test]
fn certified_fixed_cell_scalar_fields_have_real_unsigned_byte_oracles() {
    for (members, predicate, oracle) in [
        ("amount: u64", "require before.amount == 7;", &[7, 0, 0, 0, 0, 0, 0, 0][..]),
        (
            "a: u8, b: u16, c: u32, d: u64",
            "require before.a == 42; require before.b == 513; require before.c == 67305985; require before.d == 123456789012345;",
            &[42, 1, 2, 1, 2, 3, 4, 121, 223, 13, 134, 72, 112, 0, 0][..],
        ),
    ] {
        let source = format!("module unsigned_cell_fields;\npub resource Token has store, consume, burn {{ {members} }}\npub action burn(input before: Token) {{ {predicate} destroy_singleton_type(before); }}\n");
        for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let mut selected = declaration();
            selected.actions.retain(|action| action.tag == BURN);
            selected.common_checks.clear();
            let compiled = compile_artifact(
                &source,
                CompileOptions { source_contracts: true, diagnostics, ..options() },
                selected,
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            let evidence = cellscript_artifact_checker::fixed_cell_fields::check_fixed_cell_scalar_fields(
                &compiled.artifact_bytes,
                &serde_json::to_vec(&compiled.metadata).unwrap(),
                &serde_json::to_vec(compiled.verified_lowering_record.as_ref().unwrap()).unwrap(),
                &serde_json::to_vec(compiled.source_artifact_map.as_ref().unwrap()).unwrap(),
                &cellscript_artifact_checker::CheckerBudgets::default(),
            )
            .unwrap();
            let external = cellscript_artifact_checker::external_codec::check_fixed_external_codec(
                [
                    &compiled.artifact_bytes,
                    &serde_json::to_vec(&compiled.metadata).unwrap(),
                    &serde_json::to_vec(compiled.verified_lowering_record.as_ref().unwrap()).unwrap(),
                    &serde_json::to_vec(compiled.source_artifact_map.as_ref().unwrap()).unwrap(),
                ],
                &cellscript_artifact_checker::CheckerBudgets::default(),
            )
            .unwrap();
            assert_eq!(external.fields().unwrap().identity(), evidence.identity());
            assert!(!evidence.storage().reads().module_projection().artifact_report().semantic_equivalence_claimed);
            for prepend in [false, true] {
                let case = || {
                    let mut case = Case::new(BURN, &[7], &[]);
                    case.prepend_input = prepend;
                    case
                };
                execute_with_cell_data(&compiled, case(), unchanged, |_| Bytes::copy_from_slice(oracle)).unwrap();
                for index in 0..oracle.len() {
                    let error = execute_with_cell_data(&compiled, case(), unchanged, |_| {
                        let mut actual = oracle.to_vec();
                        actual[index] ^= 0x80;
                        Bytes::from(actual)
                    })
                    .unwrap_err();
                    assert_exit(error, 5);
                }
                for length in [oracle.len() - 1, oracle.len() + 1, 512, 513] {
                    let error = execute_with_cell_data(&compiled, case(), unchanged, |_| {
                        let mut actual = oracle.to_vec();
                        actual.resize(length, 0xA5);
                        Bytes::from(actual)
                    })
                    .unwrap_err();
                    assert_exit(error, 4);
                }
            }
        }
    }
}

#[test]
fn certified_external_scalar_reception_has_real_vm_witness_oracles() {
    let mut resources = Vec::new();
    for ty in ["u8", "u16", "u32", "u64", "i32"] {
        let (parameters, predicate, values, oracle) = match ty {
            "u8" => ("witness value: u8", "require value == 129;", vec![EntryWitnessArg::U8(129)], vec![129]),
            "u16" => ("witness value: u16", "require value == 513;", vec![EntryWitnessArg::U16(513)], vec![1, 2]),
            "u32" => ("witness value: u32", "require value == 67305985;", vec![EntryWitnessArg::U32(67305985)], vec![1, 2, 3, 4]),
            "u64" => (
                "witness value: u64",
                "require value == 123456789012345;",
                vec![EntryWitnessArg::U64(123456789012345)],
                vec![121, 223, 13, 134, 72, 112, 0, 0],
            ),
            _ => (
                "witness value: i32, witness zero: i32",
                "require value < zero;",
                vec![EntryWitnessArg::I32(-1), EntryWitnessArg::I32(0)],
                vec![255, 255, 255, 255, 0, 0, 0, 0],
            ),
        };
        let source = format!("module external_scalar_vm;\npub resource Token has store, consume, burn {{ amount: u64 }}\npub action burn(input before: Token, {parameters}) {{ require before.amount == 7; {predicate} destroy_singleton_type(before); }}\n");
        for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let mut selected = declaration();
            selected.actions.retain(|action| action.tag == BURN);
            selected.common_checks.clear();
            let compiled = compile_artifact(
                &source,
                CompileOptions { source_contracts: true, diagnostics, ..options() },
                selected,
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            let checked = cellscript_artifact_checker::external_codec::check_fixed_external_codec(
                [
                    &compiled.artifact_bytes,
                    &serde_json::to_vec(&compiled.metadata).unwrap(),
                    &serde_json::to_vec(compiled.verified_lowering_record.as_ref().unwrap()).unwrap(),
                    &serde_json::to_vec(compiled.source_artifact_map.as_ref().unwrap()).unwrap(),
                ],
                &cellscript_artifact_checker::CheckerBudgets::default(),
            )
            .unwrap();
            assert!(!checked.parameters().module_projection().artifact_report().semantic_equivalence_claimed);
            let action = compiled.metadata.actions.iter().find(|action| action.name == "burn").unwrap();
            let args = action.entry_witness_args(&values).unwrap();
            assert_eq!(&args[..crate::ENTRY_WITNESS_ABI_MAGIC.len()], crate::ENTRY_WITNESS_ABI_MAGIC);
            assert_eq!(&args[crate::ENTRY_WITNESS_ABI_MAGIC.len()..], oracle.as_slice());
            for prepend in [false, true] {
                let case = || {
                    let mut case = Case::new(BURN, &[7], &[]);
                    case.prepend_input = prepend;
                    case
                };
                let run = |args: Vec<u8>| {
                    execute(&compiled, case(), |_, script, _| encode_policy_witness_bundle(&[record(script, BURN, args)]).unwrap())
                };
                let cycles = run(args.clone()).unwrap();
                resources.push(serde_json::json!({"type":ty,"diagnostics":diagnostics.to_string(),"prepend_input":prepend,"cycles":cycles,"elf_bytes":compiled.artifact_bytes.len(),"inner_args_bytes":args.len(),"codec_identity":checked.identity()}));
                for extend in [false, true] {
                    let mut malformed = args.clone();
                    if extend {
                        malformed.push(0);
                    } else {
                        malformed.pop();
                    }
                    assert_exit(run(malformed).unwrap_err(), 25);
                }
                if ty == "i32" {
                    let mut invalid = args.clone();
                    invalid[crate::ENTRY_WITNESS_ABI_MAGIC.len() + 3] = 127;
                    assert_exit(run(invalid).unwrap_err(), 5);
                } else {
                    for index in 0..oracle.len() {
                        let mut invalid = args.clone();
                        invalid[crate::ENTRY_WITNESS_ABI_MAGIC.len() + index] ^= 128;
                        assert_exit(run(invalid).unwrap_err(), 5);
                    }
                }
            }
        }
    }
    println!("{}", serde_json::json!({"profile":"policy-unit-scalars-flat-unsigned-cell-v1","scalar_vm_resources":resources}));
}

#[test]
fn fixed_policy_parameter_decoder_certificate_has_real_vm_byte_oracles() {
    for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_artifact(
            SOURCE,
            CompileOptions { source_contracts: true, diagnostics, ..options() },
            declaration(),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        cellscript_artifact_checker::entry_codec::check_fixed_policy_parameter_decoders(
            &compiled.artifact_bytes,
            &serde_json::to_vec(&compiled.metadata).unwrap(),
            &serde_json::to_vec(compiled.verified_lowering_record.as_ref().unwrap()).unwrap(),
            &serde_json::to_vec(compiled.source_artifact_map.as_ref().unwrap()).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        for (tag, inputs, outputs) in
            [(MINT, &[][..], &[7][..]), (TRANSFER, &[7][..], &[7][..]), (MERGE, &[7, 5][..], &[12][..]), (BURN, &[7][..], &[][..])]
        {
            execute(&compiled, Case::new(tag, inputs, outputs), unchanged).unwrap();
            for mode in 0..3 {
                let error = execute(&compiled, Case::new(tag, inputs, outputs), |bundle, _, _| {
                    let mut records = decode_policy_witness_bundle(&bundle).unwrap();
                    if tag == BURN {
                        records[0].args = crate::ENTRY_WITNESS_ABI_MAGIC.to_vec();
                    } else if mode == 1 {
                        records[0].args.pop();
                    } else if mode == 2 {
                        records[0].args.push(1);
                    }
                    let mut encoded = encode_policy_witness_bundle(&records).unwrap();
                    if mode == 0 {
                        // Corrupt after canonical envelope construction: the
                        // host encoder deliberately rejects invalid magic.
                        encoded[POLICY_WITNESS_MAGIC.len() + 8 + 61] ^= 1;
                    }
                    encoded
                })
                .unwrap_err();
                assert_exit(error, 25);
            }
        }
    }
}

#[test]
fn certified_shared_fixed_decoders_preserve_signed_bytes_in_vm() {
    let mut source = "module signed_fixed_decoder;\npub resource Token has store, consume, burn { amount: u64, }\n".to_string();
    for name in ["first", "second"] {
        source.push_str(&format!("action {name}(witness signed: i32, witness zero: i32, witness recipient: Address) {{\nrequire signed < zero;\ncreate Token {{ amount: 7 }} with_lock(recipient)\n}}\n"));
    }
    for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
        let declaration = ArtifactDeclaration {
            name: "SignedFixedDecoder".into(),
            context: ArtifactContext::TypeGroup {},
            bindings: crate::artifact::EntryCellBindings::GroupRelative,
            coverage: crate::artifact::EntryCoverage::FixedGroup,
            layout: Some("Token".into()),
            dispatch: ArtifactDispatch::PolicyWitnessV1,
            entry: None,
            actions: vec![ArtifactAction { tag: 100, action: "first".into() }, ArtifactAction { tag: 101, action: "second".into() }],
            common_checks: Vec::new(),
        };
        let compiled = compile_artifact(
            &source,
            CompileOptions { source_contracts: true, diagnostics, ..options() },
            declaration,
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        cellscript_artifact_checker::entry_codec::check_fixed_policy_parameter_decoders(
            &compiled.artifact_bytes,
            &serde_json::to_vec(&compiled.metadata).unwrap(),
            &serde_json::to_vec(compiled.verified_lowering_record.as_ref().unwrap()).unwrap(),
            &serde_json::to_vec(compiled.source_artifact_map.as_ref().unwrap()).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        for (tag, name) in [(100, "first"), (101, "second")] {
            for valid in [true, false] {
                let result = execute(&compiled, Case::new(tag, &[], &[7]), |_, script, recipient| {
                    let values = [
                        EntryWitnessArg::I32(if valid { -1 } else { 1 }),
                        EntryWitnessArg::I32(0),
                        EntryWitnessArg::Address(recipient.calc_script_hash().unpack()),
                    ];
                    let action = compiled.metadata.actions.iter().find(|action| action.name == name).unwrap();
                    encode_policy_witness_bundle(&[record(script, tag, action.entry_witness_args(&values).unwrap())]).unwrap()
                });
                if valid {
                    result.unwrap();
                } else {
                    assert_exit(result.unwrap_err(), 5);
                }
            }
        }
    }
}

fn assert_exit(error: String, code: u64) {
    assert!(error.contains(&format!("error code {code}")) || error.contains(&format!("error code: {code}")), "{error}");
}

#[test]
fn shared_policy_decoder_preserves_wide_and_outgoing_stack_arguments() {
    let parameters = (0..9).map(|index| format!("witness p{index}: u64")).collect::<Vec<_>>().join(", ");
    let checks = (0..9).map(|index| format!("require p{index} == {};\n", index + 1)).collect::<String>();
    let wide = (1u128 << 90) + 7;
    let mut source = "module shared_stack_policy;\npub resource Token has store, consume, burn { amount: u64, }\n".to_string();
    for name in ["first", "second"] {
        source.push_str(&format!(
            "action {name}(input before: Token, {parameters}, witness wide: u128, witness recipient: Address) {{\n\
             require before.amount == 7;\n{checks}require wide + 3 == {};\nconsume before;\n\
             create Token {{ amount: before.amount }} with_lock(recipient)\n}}\n",
            wide + 3
        ));
    }
    {
        let edition = CellScriptEdition::Edition2027;
        for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let declaration = ArtifactDeclaration {
                name: "SharedStackPolicy".into(),
                context: ArtifactContext::TypeGroup {},
                bindings: crate::artifact::EntryCellBindings::GroupRelative,
                coverage: crate::artifact::EntryCoverage::FixedGroup,
                layout: Some("Token".into()),
                dispatch: ArtifactDispatch::PolicyWitnessV1,
                entry: None,
                actions: vec![
                    ArtifactAction { tag: 100, action: "first".into() },
                    ArtifactAction { tag: 101, action: "second".into() },
                ],
                common_checks: Vec::new(),
            };
            let compiled = compile_artifact(
                &source,
                CompileOptions { edition, diagnostics, ..options() },
                declaration,
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            compiled.validate().unwrap();
            assert_eq!(
                compiled
                    .verified_lowering_record
                    .as_ref()
                    .unwrap()
                    .entries
                    .iter()
                    .filter(|entry| entry.name.starts_with(".Lpolicy_shared_decoder_"))
                    .count(),
                1
            );
            for (tag, name) in [(100, "first"), (101, "second")] {
                for (bad_scalar, bad_wide) in [(false, false), (true, false), (false, true)] {
                    let result = execute(&compiled, Case::new(tag, &[7], &[7]), |_, script, recipient| {
                        let mut values = (1..=9).map(EntryWitnessArg::U64).collect::<Vec<_>>();
                        if bad_scalar {
                            values[8] = EntryWitnessArg::U64(10);
                        }
                        values.push(EntryWitnessArg::U128(wide + u128::from(bad_wide)));
                        values.push(EntryWitnessArg::Address(recipient.calc_script_hash().unpack()));
                        let args = compiled.metadata.actions.iter().find(|action| action.name == name).unwrap();
                        encode_policy_witness_bundle(&[record(script, tag, args.entry_witness_args(&values).unwrap())]).unwrap()
                    });
                    if !bad_scalar && !bad_wide {
                        assert!(
                            result.expect("shared decoder must preserve every scalar, the wide value, and the recipient pointer") > 0
                        );
                    } else {
                        assert_exit(result.unwrap_err(), 5);
                    }
                }
            }
        }
    }
}

#[test]
fn same_policy_bytes_select_all_four_group_cardinalities_at_nonzero_indices() {
    let compiled = policy(false);
    for case in
        [Case::new(MINT, &[], &[7]), Case::new(TRANSFER, &[7], &[7]), Case::new(MERGE, &[7, 5], &[12]), Case::new(BURN, &[7], &[])]
    {
        assert!(execute(compiled, case, unchanged).expect("valid explicitly selected transition") > 0);
    }
}

#[test]
fn transaction_absolute_policy_dispatch_preserves_action_defined_checks() {
    let source = r#"
module absolute_policy_vm;
pub resource Token has store { amount: u64, }
pub enum CheckMode { Exact, Other, }
pub struct Order { amount: u64, limit: u64, }
pub action keep(witness order: Order, witness commitment: Hash) {
    require check_cells(CheckMode::Exact, order, commitment);
}
private fn check_cells(mode: CheckMode, order: Order, commitment: Hash) -> bool {
    if mode != CheckMode::Exact || ckb::cell_count(source::group_input(0)) != 1 || ckb::cell_count(source::group_output(0)) != 1 {
        return false;
    }
    let own_hash = Hash::from_bytes(ckb::current_script_hash().0);
    ckb::require_cell_type_hash(source::input(1), own_hash);
    ckb::require_cell_type_hash(source::output(1), own_hash);
    let witness = witness::bounded_raw(source::input(0), 8);
    let prior = ckb::input::<Token>(1).data;
    let next = ckb::output::<Token>(1).data;
    return (witness.size == 0) && (prior.amount == order.amount) && (next.amount == order.amount)
        && (order.amount <= order.limit) && (ckb::hash_data_packed(order) == commitment);
}
pub action divide(witness first: u64, witness second: u64) {
    require ckb::cell_count(source::group_input(0)) == 1;
    require ckb::cell_count(source::group_output(0)) == 2;
    ckb::require_cell_type_hash(source::input(1), ckb::current_script_hash());
    ckb::require_cell_type_hash(source::output(1), ckb::current_script_hash());
    ckb::require_cell_type_hash(source::output(2), ckb::current_script_hash());
    require ckb::input::<Token>(1).data.amount == first + second;
    require ckb::output::<Token>(1).data.amount == first;
    require ckb::output::<Token>(2).data.amount == second;
}
"#;
    let mut declaration = declaration();
    declaration.bindings = EntryCellBindings::TransactionAbsolute;
    declaration.coverage = EntryCoverage::ActionDefined;
    declaration.layout = None;
    declaration.common_checks.clear();
    declaration.actions = vec![ArtifactAction { tag: 10, action: "keep".into() }, ArtifactAction { tag: 20, action: "divide".into() }];
    let compile = |declaration| {
        compile_artifact(
            source,
            CompileOptions { diagnostics: crate::CompilerDiagnostics::without_optimizations(), ..options() },
            declaration,
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap()
    };
    let tagged = compile(declaration.clone());
    let lowering = tagged.verified_lowering_record.as_ref().unwrap();
    let metadata = serde_json::to_value(&tagged.metadata).unwrap();
    let mut forged = lowering.typed_semantics.clone();
    let retained = forged.entries.iter_mut().find(|entry| entry.id == "helper:check_cells").unwrap();
    let call = retained
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.operations)
        .filter_map(|operation| operation.call.as_mut())
        .find(|call| call.target == "__ckb_cell_count")
        .unwrap();
    call.target = "__ckb_process_id".into();
    let rejected = cellscript_artifact_checker::validate_policy_metadata(&metadata, &forged).unwrap_err();
    assert!(rejected.message.contains("requires a retained callable body"), "{rejected}");

    let mut typed = lowering.typed_semantics.clone();
    let cellscript_artifact_checker::EntryDispatchContract::PolicyWitnessV1(dispatch) = &mut typed.foundation.entry_contract.dispatch
    else {
        panic!("expected the verified dispatch contract");
    };
    assert!(dispatch.variants.iter().all(|variant| variant.input_count.is_none() && variant.output_count.is_none()));
    dispatch.variants[0].input_count = Some(1);
    assert!(cellscript_artifact_checker::validate_policy_metadata(&metadata, &typed).is_err());

    for export in &declaration.actions {
        let mut single = declaration.clone();
        single.entry = Some(export.action.clone());
        single.dispatch = ArtifactDispatch::SingleEntry;
        single.actions.clear();
        let single = compile(single);
        let arguments = match export.tag {
            10 => {
                let order = [7u64.to_le_bytes(), 8u64.to_le_bytes()].concat();
                let commitment = crate::ckb_blake2b256(&order);
                vec![EntryWitnessArg::Bytes(order), EntryWitnessArg::Hash(commitment)]
            }
            20 => vec![EntryWitnessArg::U64(3), EntryWitnessArg::U64(4)],
            _ => unreachable!(),
        };
        let encode = |compiled: &CompileResult| {
            compiled
                .metadata
                .actions
                .iter()
                .find(|action| action.name == export.action)
                .unwrap()
                .entry_witness_args(&arguments)
                .unwrap()
        };
        let inner = encode(&tagged);
        assert_eq!(inner, encode(&single));
        let wrap = |script: &packed::Script, tag, payload| encode_policy_witness_bundle(&[record(script, tag, payload)]).unwrap();
        let valid_outputs: &[u64] = if export.tag == 10 { &[7] } else { &[3, 4] };
        let invalid_outputs: &[u64] = if export.tag == 10 { &[6] } else { &[4, 3] };
        for (inputs, outputs, expected) in
            [(&[7][..], valid_outputs, true), (&[7][..], invalid_outputs, false), (&[7, 7][..], valid_outputs, false)]
        {
            assert_eq!(execute(&single, Case::new(export.tag, inputs, outputs), |_, _, _| inner.clone()).is_ok(), expected);
            assert_eq!(
                execute(&tagged, Case::new(export.tag, inputs, outputs), |_, script, _| wrap(script, export.tag, inner.clone()))
                    .is_ok(),
                expected
            );
        }
        for (tag, payload) in [(30, inner.clone()), (export.tag, Vec::new())] {
            let rejected = execute(&tagged, Case::new(export.tag, &[7], valid_outputs), |_, script, _| wrap(script, tag, payload));
            assert_exit(rejected.unwrap_err(), 25);
        }
        if export.tag == 10 {
            let mut wrong_extent = inner.clone();
            wrong_extent[8..12].copy_from_slice(&15u32.to_le_bytes());
            let rejected = execute(&single, Case::new(export.tag, &[7], valid_outputs), |_, _, _| wrong_extent.clone());
            assert_exit(rejected.unwrap_err(), 25);
            let rejected =
                execute(&tagged, Case::new(export.tag, &[7], valid_outputs), |_, script, _| wrap(script, export.tag, wrong_extent));
            assert_exit(rejected.unwrap_err(), 25);
        }
    }
}

#[test]
fn tagged_type_entries_compare_exact_peer_witness_payloads() {
    let source = r#"
module peer_policy_vm;
pub const PAIR: u64 = 101;
pub action compare(witness value: u64) {
    require value > 0;
    require same_payload();
}
pub action no_payload() {}
private fn same_payload() -> bool {
    let left = witness::bounded_entry(source::input(0), 512);
    let right = witness::bounded_entry(source::input(1), 512);
    return witness::type_policy_args_blake2b(left, PAIR) == witness::type_policy_args_blake2b(right, PAIR);
}
"#;
    let mut selected = declaration();
    selected.bindings = EntryCellBindings::TransactionAbsolute;
    selected.coverage = EntryCoverage::ActionDefined;
    selected.layout = None;
    selected.common_checks.clear();
    selected.actions =
        vec![ArtifactAction { tag: 101, action: "compare".into() }, ArtifactAction { tag: 102, action: "no_payload".into() }];
    for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_artifact(
            source,
            CompileOptions { diagnostics, ..options() },
            selected.clone(),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        let mut context = Context::new_with_deterministic_rng();
        let lock = deploy(&mut context, foreign(), &[]);
        let left = deploy(&mut context, &compiled, &[1]);
        let right = deploy(&mut context, &compiled, &[2]);
        let other = deploy(&mut context, &compiled, &[3]);
        let left_input = context.create_cell(cell(&lock, Some(&left)), data(0));
        let right_input = context.create_cell(cell(&lock, Some(&right)), data(0));
        let payload = |value| {
            compiled
                .metadata
                .actions
                .iter()
                .find(|action| action.name == "compare")
                .unwrap()
                .entry_witness_args(&[EntryWitnessArg::U64(value)])
                .unwrap()
        };
        let left_bundle = encode_policy_witness_bundle(&[record(&left, 101, payload(7))]).unwrap();
        let mut evaluate = |records: Vec<PolicyWitnessRecord>| {
            let bundle = encode_policy_witness_bundle(&records).unwrap();
            let right = packed::WitnessArgs::new_builder()
                .input_type(Some(Bytes::from(bundle)).pack())
                .output_type(Some(Bytes::from(vec![8; 64])).pack())
                .build();
            let transaction = TransactionBuilder::default()
                .input(packed::CellInput::new_builder().previous_output(left_input.clone()).build())
                .input(packed::CellInput::new_builder().previous_output(right_input.clone()).build())
                .witness(witness(left_bundle.clone()).pack())
                .witness(right.as_bytes().pack())
                .build();
            let transaction = context.complete_tx(transaction);
            context.verify_tx(&transaction, 30_000_000).map_err(|error| format!("{error:?}"))
        };
        evaluate(vec![record(&right, 101, payload(7)), record(&other, 102, Vec::new())]).unwrap();
        assert_exit(evaluate(vec![record(&right, 101, payload(8))]).unwrap_err(), 5);
        assert_exit(evaluate(vec![record(&right, 102, Vec::new())]).unwrap_err(), 25);
        assert_exit(evaluate(vec![record(&other, 101, payload(7))]).unwrap_err(), 25);
        let mut large = payload(7);
        large.resize(480, 0);
        assert_exit(evaluate(vec![record(&right, 101, payload(7)), record(&other, 102, large)]).unwrap_err(), 25);
    }
}

#[test]
fn optimized_policy_dispatch_keeps_variant_and_common_check_obligations() {
    {
        let diagnostics = crate::CompilerDiagnostics::default();
        let compiled = compile_artifact(
            SOURCE,
            CompileOptions { diagnostics, ..options() },
            declaration(),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .expect("optimized fixed policy");
        for case in
            [Case::new(MINT, &[], &[7]), Case::new(TRANSFER, &[7], &[7]), Case::new(MERGE, &[7, 5], &[12]), Case::new(BURN, &[7], &[])]
        {
            execute(&compiled, case, unchanged).expect("optimization preserves all selected variants");
        }
        assert!(execute(&compiled, Case::new(TRANSFER, &[7], &[8]), unchanged).is_err());
        let failing = compile_artifact(
            &SOURCE.replace("require true", "require false"),
            CompileOptions { diagnostics, ..options() },
            declaration(),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .expect("optimized failing common action remains explicit");
        assert_exit(execute(&failing, Case::new(BURN, &[7], &[]), unchanged).expect_err("common failure cannot disappear"), 5);
    }
}

#[test]
fn policy_group_ordinals_do_not_follow_foreign_transaction_positions() {
    for (input, output) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = Case { prepend_input: input, prepend_output: output, ..Case::new(TRANSFER, &[7], &[7]) };
        assert!(execute(policy(false), case, unchanged).expect("valid independent input/output positions") > 0);
        let invalid = Case { prepend_input: input, prepend_output: output, ..Case::new(TRANSFER, &[99], &[99]) };
        assert!(execute(policy(false), invalid, unchanged).is_err(), "foreign Cells must not supply selected roles");
    }
}

#[test]
fn artifact_dispatch_checks_unified_group_actions_and_their_branch_obligations() {
    let source = r#"
module unified_policy;
pub resource Token has store, create, consume, burn, replace, relock { amount: u64, }

pub action common() { require true; }
pub action mint(witness amount: u64, witness recipient: Address, output after: Token) {
    fresh after {
        data { amount = amount, };
        identity = none;
        lock = exact(recipient);
    }
}
pub action transfer(input before: Token, witness amount: u64, witness recipient: Address, output after: Token) {
    require amount == before.amount;
    if amount == 7 {
        replace before -> after {
            data = same;
            lock = exact(recipient);
            type_script = same;
            capacity = same;
        }
    } else {
        replace before -> after {
            data = same;
            lock = exact(recipient);
            type_script = same;
            capacity = same;
        }
    }
}
pub fn helper() -> u64 { 0 }
pub action merge(input left: Token, input right: Token, witness recipient: Address, output after: Token) {
    pool combine {
        inputs { left, right };
        outputs { after };
        data { amount = conserve };
        lock { after = exact(recipient) };
    }
}
pub action burn(input before: Token) {
    retire before { absence = singleton_type; }
}
"#;
    let compiled = compile_artifact(source, options(), declaration(), ExecutableSurfacePolicy::AllowFailClosed).unwrap();
    compiled.validate().unwrap();
    for case in
        [Case::new(MINT, &[], &[7]), Case::new(TRANSFER, &[7], &[7]), Case::new(MERGE, &[7, 5], &[12]), Case::new(BURN, &[7], &[])]
    {
        execute(&compiled, case, unchanged).unwrap();
    }
    execute(&compiled, Case::new(TRANSFER, &[8], &[8]), |bundle, _, recipient| {
        let mut records = decode_policy_witness_bundle(&bundle).unwrap();
        let action = compiled.metadata.actions.iter().find(|action| action.name == "transfer").unwrap();
        records[0].args = action
            .entry_witness_args(&[EntryWitnessArg::U64(8), EntryWitnessArg::Address(recipient.calc_script_hash().unpack())])
            .unwrap();
        encode_policy_witness_bundle(&records).unwrap()
    })
    .unwrap();
    assert!(execute(&compiled, Case::new(TRANSFER, &[7], &[7, 7]), unchanged).is_err());
    assert!(execute(&compiled, Case::new(MERGE, &[7, 5], &[13]), unchanged).is_err());
    assert!(execute(&compiled, Case::new(MINT, &[7], &[7]), unchanged).is_err());
    assert!(execute(&compiled, Case::new(BURN, &[7], &[]), |bundle, _, _| {
        let mut records = decode_policy_witness_bundle(&bundle).unwrap();
        records[0].tag = 1234;
        encode_policy_witness_bundle(&records).unwrap()
    })
    .is_err());
    let missing = source.replacen("} else {\n        replace before -> after {\n            data = same;\n            lock = exact(recipient);\n            type_script = same;\n            capacity = same;\n        }", "} else {", 1);
    assert_ne!(source, missing);
    let error = compile_artifact(&missing, options(), declaration(), ExecutableSurfacePolicy::DenyFailClosed).unwrap_err();
    assert!(error.message.contains("every accepting path"), "{error}");
}

#[test]
fn selected_variant_checks_data_and_exact_missing_or_extra_roles() {
    for case in [
        Case::new(MINT, &[], &[8]),
        Case::new(MINT, &[7], &[7]),
        Case::new(MINT, &[], &[7, 7]),
        Case::new(TRANSFER, &[8], &[8]),
        Case::new(TRANSFER, &[7], &[8]),
        Case::new(TRANSFER, &[7, 7], &[7]),
        Case::new(TRANSFER, &[7], &[]),
        Case::new(TRANSFER, &[], &[7]),
        Case::new(MERGE, &[7, 6], &[13]),
        Case::new(MERGE, &[7], &[12]),
        Case::new(MERGE, &[7, 5], &[12, 12]),
        Case::new(BURN, &[8], &[]),
        Case::new(BURN, &[7], &[7]),
        Case::new(BURN, &[7, 7], &[]),
    ] {
        assert!(execute(policy(false), case, unchanged).is_err(), "selected fixed group obligations must reject");
    }
}

#[test]
fn common_unit_action_failure_prevents_every_selected_variant() {
    for case in
        [Case::new(MINT, &[], &[7]), Case::new(TRANSFER, &[7], &[7]), Case::new(MERGE, &[7, 5], &[12]), Case::new(BURN, &[7], &[])]
    {
        assert_exit(execute(policy(true), case, unchanged).expect_err("common requirement applies to all variants"), 5);
    }
}

#[test]
fn selector_is_bound_to_full_script_hash_role_and_declared_numeric_tag() {
    for mutation in 0..4 {
        assert_exit(
            execute(policy(false), Case::new(BURN, &[7], &[]), |bundle, _, _| {
                let mut records = decode_policy_witness_bundle(&bundle).unwrap();
                match mutation {
                    0 => records[0].role = PolicyScriptRole::Lock,
                    1 => records[0].script_hash[31] ^= 1,
                    2 => records[0].tag = 999,
                    _ => {
                        let mut wrong_version = bundle;
                        wrong_version[6] = b'2';
                        return wrong_version;
                    }
                }
                encode_policy_witness_bundle(&records).unwrap()
            })
            .expect_err("wrong selector key, tag or version"),
            25,
        );
    }
    for invocation in [Invocation::Lock, Invocation::Ambiguous] {
        let case = Case { invocation, ..Case::new(BURN, &[7], &[]) };
        assert!(execute(policy(false), case, unchanged).is_err(), "Type policy must not accept a Lock or ambiguous group");
    }
}

#[test]
fn payload_free_action_still_requires_selector_and_exact_empty_args() {
    execute(policy(false), Case::new(BURN, &[7], &[]), unchanged).expect("canonical empty burn args");
    for payload in [crate::ENTRY_WITNESS_ABI_MAGIC.to_vec(), Vec::new()] {
        assert_exit(
            execute(policy(false), Case::new(BURN, &[7], &[]), |bundle, _, _| {
                if payload.is_empty() {
                    return payload;
                }
                let mut records = decode_policy_witness_bundle(&bundle).unwrap();
                records[0].args = payload;
                encode_policy_witness_bundle(&records).unwrap()
            })
            .expect_err("a no-payload variant is not a no-selector entry"),
            25,
        );
    }
}

#[test]
fn selected_record_reuses_exact_positional_argument_widths() {
    for tag in [MINT, TRANSFER, MERGE] {
        for trailing in [false, true] {
            let case = match tag {
                MINT => Case::new(tag, &[], &[7]),
                TRANSFER => Case::new(tag, &[7], &[7]),
                _ => Case::new(tag, &[7, 5], &[12]),
            };
            assert_exit(
                execute(policy(false), case, |bundle, _, _| {
                    let mut records = decode_policy_witness_bundle(&bundle).unwrap();
                    if trailing {
                        records[0].args.push(0);
                    } else {
                        records[0].args.pop();
                    }
                    // Structural CSARG framing remains valid; only the selected
                    // variant decoder knows its exact parameter widths.
                    encode_policy_witness_bundle(&records).unwrap()
                })
                .expect_err("selected action rejects truncated and trailing typed args"),
                25,
            );
        }
    }
}

#[test]
fn malformed_canonical_layouts_and_oversized_whole_witness_fail_before_dispatch() {
    let corruptions: &[(usize, u8)] = &[
        (8, 0),   // DynVec total.
        (12, 9),  // Unaligned first offset.
        (12, 4),  // Empty DynVec with inconsistent bytes.
        (12, 40), // More than eight records.
        (16, 0),  // Record total.
        (20, 24), // Table offset0: extra field/incorrect header.
        (24, 22), // Role width.
        (28, 52), // Hash width.
        (32, 58), // Tag width.
        (36, 2),  // Unknown role.
        (73, 1),  // Bytes length exceeds record.
    ];
    for (offset, value) in corruptions {
        assert_exit(
            execute(policy(false), Case::new(BURN, &[7], &[]), |mut bundle, _, _| {
                bundle[*offset] = *value;
                bundle
            })
            .expect_err("noncanonical record must reject"),
            25,
        );
    }
    for size in [4096, 4097] {
        assert_exit(
            execute(policy(false), Case::new(BURN, &[7], &[]), |mut bundle, _, _| {
                bundle.resize(size, 0);
                bundle
            })
            .expect_err("whole WitnessArgs size includes the enclosing table"),
            25,
        );
    }
}

#[test]
fn all_records_are_canonical_but_only_the_current_key_interprets_its_tag() {
    execute(policy(false), Case::new(BURN, &[7], &[]), |bundle, script, _| {
        let mut records = decode_policy_witness_bundle(&bundle).unwrap();
        for index in 0..7 {
            let mut hash: [u8; 32] = script.calc_script_hash().unpack();
            hash[31] ^= index + 1;
            records.push(PolicyWitnessRecord { role: PolicyScriptRole::Type, script_hash: hash, tag: 999, args: Vec::new() });
        }
        encode_policy_witness_bundle(&records).unwrap()
    })
    .expect("eight sorted records; unknown foreign tags are opaque");
    assert_exit(
        execute(policy(false), Case::new(BURN, &[7], &[]), |bundle, _, _| {
            let mut records = decode_policy_witness_bundle(&bundle).unwrap();
            records.push(PolicyWitnessRecord {
                role: PolicyScriptRole::Lock,
                script_hash: [0; 32],
                tag: 999,
                args: crate::ENTRY_WITNESS_ABI_MAGIC.to_vec(),
            });
            let mut encoded = encode_policy_witness_bundle(&records).unwrap();
            // The Lock key sorts first. Its envelope is structurally exact,
            // but even a foreign record must keep the common CSARG framing.
            encoded[POLICY_WITNESS_MAGIC.len() + 12 + 61] ^= 1;
            encoded
        })
        .expect_err("foreign record args magic is part of canonical framing"),
        25,
    );
    for mutation in 0..3 {
        assert_exit(
            execute(policy(false), Case::new(BURN, &[7], &[]), |bundle, _, _| {
                let selected = decode_policy_witness_bundle(&bundle).unwrap().remove(0);
                let mut foreign = selected.clone();
                foreign.script_hash[31] ^= 1;
                let mut two = encode_policy_witness_bundle(&[selected, foreign]).unwrap();
                // Both records have exactly 61 bytes; DynVec header is 12.
                let first = POLICY_WITNESS_MAGIC.len() + 12;
                let second = first + 61;
                match mutation {
                    0 => {
                        let duplicate = two[first + 20..first + 53].to_vec();
                        two[second + 20..second + 53].copy_from_slice(&duplicate);
                    }
                    1 => {
                        for offset in 0..61 {
                            two.swap(first + offset, second + offset);
                        }
                    }
                    _ => two[second + 4] = 24,
                }
                two
            })
            .expect_err("duplicate/unsorted keys and malformed foreign records must reject"),
            25,
        );
    }
}

#[test]
fn one_shared_witness_slot_dispatches_two_script_args_groups_independently() {
    let compiled = policy(false);
    let mut context = Context::new_with_deterministic_rng();
    let foreign = deploy(&mut context, foreign(), &[]);
    let mint_script = deploy(&mut context, compiled, &[0xa1]);
    let burn_script = mint_script.clone().as_builder().args(Bytes::from_static(&[0xb2]).pack()).build();
    assert_eq!(mint_script.code_hash(), burn_script.code_hash(), "one persistent artifact");
    assert_ne!(mint_script.calc_script_hash(), burn_script.calc_script_hash(), "full Script identity includes args");
    let funding = context.create_cell(cell(&foreign, None), data(99));
    let old = context.create_cell(cell(&foreign, Some(&burn_script)), data(7));
    let records = vec![record(&mint_script, MINT, args(compiled, MINT, &foreign)), record(&burn_script, BURN, Vec::new())];
    let bundle = encode_policy_witness_bundle(&records).unwrap();
    let transaction = context.complete_tx(
        TransactionBuilder::default()
            .input(packed::CellInput::new_builder().previous_output(funding).build())
            .input(packed::CellInput::new_builder().previous_output(old).build())
            .output(cell(&foreign, None))
            .output_data(data(99).pack())
            .output(cell(&foreign, Some(&mint_script)))
            .output_data(data(7).pack())
            .witness(Bytes::new().pack())
            .witness(witness(bundle).pack())
            .build(),
    );
    context.verify_tx(&transaction, 30_000_000).expect("burn GroupInput[0] and mint GroupOutput[0] both map to witnesses[1]");
    // Keep both canonical records identical. Only the unrelated output field grows.
    let payload = Bytes::from(encode_policy_witness_bundle(&records).unwrap());
    assert!(payload.starts_with(b"CSPOLv1\0"));
    for size in [4095, 4096, 4097] {
        let slot = packed::WitnessArgs::new_builder()
            .lock(Some(Bytes::from(vec![0; 65])).pack())
            .input_type(Some(payload.clone()).pack())
            .output_type(Some(Bytes::from(vec![0x5a; size - 16 - 12 - 65 - payload.len()])).pack())
            .build();
        assert_eq!(slot.as_slice().len(), size);
        let tx = transaction.as_advanced_builder().set_witnesses(vec![Bytes::new().pack(), slot.as_bytes().pack()]).build();
        let result = context.verify_tx(&tx, 30_000_000);
        if size > 4096 {
            assert_exit(format!("{:?}", result.expect_err("oversized policy slot must reject")), 25);
        } else {
            result.expect("both groups must accept a policy slot within budget");
        }
    }
    let missing = encode_policy_witness_bundle(&records[..1]).unwrap();
    let missing_tx = transaction.as_advanced_builder().set_witnesses(vec![Bytes::new().pack(), witness(missing).pack()]).build();
    assert!(context.verify_tx(&missing_tx, 30_000_000).is_err(), "one policy record cannot authorize the other Script args group");
}

#[test]
fn missing_input_group_witness_cannot_fall_back_to_output_position() {
    let case = Case { prepend_input: true, prepend_output: false, witness_at: Some(0), ..Case::new(TRANSFER, &[7], &[7]) };
    assert_exit(execute(policy(false), case, unchanged).expect_err("existing GroupInput[0] at Input[1] has no witness"), 25);
}

fn callable_policy_source(common_body: &str, mint_check: Option<&str>, definitions: &str) -> String {
    let mut source = SOURCE.replace("action common() { require true; }", &format!("action common() {{ {common_body} }}"));
    if let Some(mint_check) = mint_check {
        // Replace this fixture's mint predicate with the explicit tested call.
        // A swallowed failure would otherwise mint the requested bad amount.
        source = source.replace("    require amount == 7;", mint_check);
    }
    source.push_str(definitions);
    source
}

fn compile_callable_policy(source: &str, edition: CellScriptEdition, diagnostics: crate::CompilerDiagnostics) -> CompileResult {
    let compiled = compile_artifact(
        source,
        CompileOptions { edition, diagnostics, ..options() },
        declaration(),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_or_else(|error| panic!("callable policy: {edition:?}, opt={diagnostics}: {error}\n{source}"));
    compiled.validate().expect("callable policy has consistent independent structural evidence");
    compiled
}

fn valid_cases() -> [Case<'static>; 4] {
    [Case::new(MINT, &[], &[7]), Case::new(TRANSFER, &[7], &[7]), Case::new(MERGE, &[7, 5], &[12]), Case::new(BURN, &[7], &[])]
}

fn discarded_calls(call: &str) -> [String; 4] {
    [format!("{call};"), format!("let unused = {call};"), format!("let _ = {call};"), format!("let _ = ignore({call});")]
}

const DIVISION_HELPERS: &str = r#"
fn checked(value: u64) -> u64 { 100 / value }
fn outer(value: u64) -> u64 { checked(value) }
fn ignore(value: u64) -> u64 { 0 }
"#;

const CAST_HELPERS: &str = r#"
fn checked(value: u64) -> u8 { value as u8 }
fn outer(value: u64) -> u8 { checked(value) }
fn ignore(value: u8) -> u64 { 0 }
"#;

const UNIT_ACTION_HELPERS: &str = r#"
action checked(witness value: u64) { require value == 7; }
fn outer(value: u64) -> u64 { checked(value);
49 }
fn ignore(value: u64) -> u64 { 0 }
"#;

#[test]
fn policy_exported_callable_failures_remain_fatal_when_results_are_discarded() {
    for (name, definitions, bad_amount, expected) in
        [("division", DIVISION_HELPERS, 0, 20), ("cast", CAST_HELPERS, 256, 20), ("unit_action", UNIT_ACTION_HELPERS, 8, 5)]
    {
        for invocation in discarded_calls("outer(amount)") {
            let source = callable_policy_source("require true;", Some(&invocation), definitions);
            {
                let edition = CellScriptEdition::Edition2027;
                for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
                    let compiled = compile_callable_policy(&source, edition, diagnostics);
                    for case in valid_cases() {
                        execute(&compiled, case, unchanged)
                            .unwrap_or_else(|error| panic!("valid {name}/{invocation}, {edition:?}, opt={diagnostics}: {error}"));
                    }
                    let error = execute(&compiled, Case::new(MINT, &[], &[bad_amount]), |bundle, _, recipient| {
                        let mut records = decode_policy_witness_bundle(&bundle).unwrap();
                        records[0].args = compiled
                            .metadata
                            .actions
                            .iter()
                            .find(|action| action.name == "mint")
                            .unwrap()
                            .entry_witness_args(&[
                                EntryWitnessArg::U64(bad_amount),
                                EntryWitnessArg::Address(recipient.calc_script_hash().unpack()),
                            ])
                            .unwrap();
                        encode_policy_witness_bundle(&records).unwrap()
                    })
                    .err()
                    .unwrap_or_else(|| {
                        panic!("failed {name}/{invocation}, {edition:?}, opt={diagnostics} accepted mint amount {bad_amount}")
                    });
                    assert_exit(format!("{name}/{invocation}, {edition:?}, opt={diagnostics}: {error}"), expected);
                }
            }
        }
    }
}

#[test]
fn policy_common_callable_failure_rejects_every_tag_in_the_same_elf() {
    let cases = [
        ("division", DIVISION_HELPERS, "let _ = ignore(outer(7));", "let _ = ignore(outer(0));", 20),
        ("cast", CAST_HELPERS, "let unused = outer(7);", "let unused = outer(256);", 20),
        ("unit_direct", UNIT_ACTION_HELPERS, "checked(7);", "checked(8);", 5),
        ("unit_wrapped", UNIT_ACTION_HELPERS, "let _ = ignore(outer(7));", "let _ = ignore(outer(8));", 5),
    ];
    for (name, definitions, good, bad, expected) in cases {
        {
            let edition = CellScriptEdition::Edition2027;
            for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
                let successful = compile_callable_policy(&callable_policy_source(good, None, definitions), edition, diagnostics);
                let failing = compile_callable_policy(&callable_policy_source(bad, None, definitions), edition, diagnostics);
                for case in valid_cases() {
                    execute(&successful, case, unchanged)
                        .unwrap_or_else(|error| panic!("successful common {name}, {edition:?}, opt={diagnostics}: {error}"));
                }
                for case in valid_cases() {
                    let tag = case.tag;
                    let error = execute(&failing, case, unchanged).err().unwrap_or_else(|| {
                        panic!("common {name}, tag={tag}, {edition:?}, opt={diagnostics}: nested failure accepted")
                    });
                    // All tags are evaluated against this one failing artifact.
                    // Returning normally from a nested failed check is unsound.
                    assert_exit(format!("common {name}, tag={tag}, {edition:?}, opt={diagnostics}: {error}"), expected);
                }
            }
        }
    }
}

#[test]
fn policy_common_and_export_calls_keep_error_shaped_values_as_values() {
    let definitions = r#"
fn scalar(value: u64) -> u64 { value }
fn no() -> bool { false }
fn unit() -> () { () }
action status() -> u64 { return 49; }
"#;
    let common = "require scalar(5) == 5;\nrequire scalar(20) == 20;\nrequire status() == 49;\nrequire !no();\nunit();";
    let mint = "require amount == 7;\nrequire scalar(49) == 49;\nrequire status() == 49;\nunit();";
    let source = callable_policy_source(common, Some(mint), definitions);
    {
        let edition = CellScriptEdition::Edition2027;
        for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let compiled = compile_callable_policy(&source, edition, diagnostics);
            for case in valid_cases() {
                execute(&compiled, case, unchanged)
                    .unwrap_or_else(|error| panic!("normal callable values, {edition:?}, opt={diagnostics}: {error}"));
            }
        }
    }
}
