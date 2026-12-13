use super::*;

const PREFIX: &str = ".Lallocated_scalar_";

fn erase_markers(fixture: &mut Fixture) {
    for block in &mut fixture.record.blocks {
        block.allocated_lifecycle_labels.retain(|label| !label.starts_with(PREFIX));
    }
    fixture.rebind_sidecars();
}

#[test]
fn bounded_scalar_arithmetic_binds_cell_fields_and_named_nested_helpers() {
    let cell = r#"module scalar_cell_view;
pub resource Token has store { amount: u64, }
pub fn adjusted(before: InputView<Token>, delta: u64) -> u64 {
    let value = before.data.amount;
    if delta == 0 { return value; }
    return value + delta;
}
pub action inspect() -> u64 {

    require adjusted(ckb::input::<Token>(0), 4) == 7;
    return 0;
}"#;
    let nested = r#"module scalar_nested_view;
data_shape Messages { element: Vec<u8>, limits { items: 2, payload_bytes: 8, encoded_bytes: 32 } }
pub fn adjusted(message: Messages::Item, delta: u64) -> u64 {
    let value = message.len();
    if delta == 0 { return value; }
    return value + delta;
}
pub fn forward(messages: Messages) -> u64 { return adjusted(messages[0], 4); }
pub action inspect(witness messages: Messages) -> u64 {
    require forward(messages) == 7;
    return 0;
}"#;
    for (source, nested) in [(cell, false), (nested, true)] {
        for diagnostics in ordinary_call_variants() {
            let compiled = compile(
                source,
                CompileOptions { edition: CURRENT_EDITION, diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            )
            .unwrap_or_else(|error| panic!("nested={nested}/{diagnostics}: {error}"));
            let valid = Fixture::from_result(compiled.clone());
            assert!(!valid
                .record
                .typed_semantics
                .entries
                .iter()
                .flat_map(|entry| &entry.blocks)
                .flat_map(|block| &block.operations)
                .any(|op| matches!(op.detail, TypedSemanticOperationDetail::AllocatedValue { .. })));
            use cellscript::EntryWitnessArg as A;
            use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};
            let mut transaction = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            transaction.current_type_script_input_indices = vec![0];
            transaction.inputs[0].data = 3u64.to_le_bytes().to_vec().into();
            if nested {
                // Independent one-item Molecule DynVec containing Bytes[1,2,3].
                let value = [15u32.to_le_bytes().as_slice(), &8u32.to_le_bytes(), &3u32.to_le_bytes(), &[1, 2, 3]].concat();
                let payload = compiled.metadata.actions[0].entry_witness_args(&[A::Bytes(value)]).unwrap();
                transaction.witnesses =
                    vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
            }
            assert_eq!(ckb_script_runner::execute_cellscript_script(&valid.artifact, &transaction).exit_code, 0);
            let entry = valid.record.typed_semantics.entries.iter().find(|entry| entry.name.ends_with("adjusted")).unwrap();
            let (block, op) = entry
                .blocks
                .iter()
                .flat_map(|block| block.operations.iter().map(move |op| (block, op)))
                .find(|(_, op)| matches!(&op.detail, TypedSemanticOperationDetail::BinaryOperator { operator } if operator == "add"))
                .unwrap();
            let prefix = format!("{PREFIX}{}_{}_", block.id, op.index);
            let begin = valid
                .record
                .blocks
                .iter()
                .find(|block| {
                    block.owner_entry == entry.id
                        && block.allocated_lifecycle_labels.iter().any(|label| label.starts_with(&prefix) && label.ends_with("_begin"))
                })
                .unwrap();
            let label =
                begin.allocated_lifecycle_labels.iter().find(|label| label.starts_with(&prefix) && label.ends_with("_begin")).unwrap();
            let end_label = format!("{}_end", label.strip_suffix("_begin").unwrap());
            let end = valid
                .record
                .blocks
                .iter()
                .find(|block| block.owner_entry == entry.id && block.allocated_lifecycle_labels.contains(&end_label))
                .unwrap()
                .range
                .start;
            let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
            let add = elf
                .instructions
                .iter()
                .find(|instruction| (begin.range.start..end).contains(&instruction.address) && instruction.word == 0x006282b3)
                .unwrap();
            let mut changed = valid.clone();
            changed.replace_machine_word(add.address, add.word | 1 << 30);
            assert_ne!(ckb_script_runner::execute_cellscript_script(&changed.artifact, &transaction).exit_code, 0);
            assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
            let branch = elf
                .instructions
                .iter()
                .rev()
                .find(|instruction| instruction.address < begin.range.start && instruction.word & 0x7f == 0x63)
                .unwrap();
            let mut bypass = valid.clone();
            bypass.redirect_conditional_branch(branch.address, end);
            assert_ne!(ckb_script_runner::execute_cellscript_script(&bypass.artifact, &transaction).exit_code, 0);
            assert_code(&bypass, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
            let mut erased = valid.clone();
            erase_markers(&mut erased);
            assert_code(&erased, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
        }
    }
}

#[test]
fn bounded_scalar_inventory_covers_named_catalogs_and_complete_programs() {
    for source in [
        include_str!("../syntax_combo/seeds/named-data-shapes.cell"),
        include_str!("../syntax_combo/seeds/named-role-selection.cell"),
        include_str!("../../examples/language/batches/mixed_settlement.cell"),
        include_str!("../../examples/language/batches/nested_migration.cell"),
        include_str!("../../examples/language/batches/record_migration.cell"),
        NESTED_CELL_CODEC_SOURCE,
    ] {
        for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
            let valid = Fixture::from_result(
                compile(
                    source,
                    CompileOptions { edition: CURRENT_EDITION, diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
                )
                .unwrap_or_else(|error| {
                    panic!("{diagnostics} {}: {error}", source.lines().find(|line| line.starts_with("module ")).unwrap_or("fixture"))
                }),
            );
            assert!(
                valid.record.blocks.iter().flat_map(|block| &block.allocated_lifecycle_labels).any(|label| label.starts_with(PREFIX)),
                "{} {diagnostics}",
                valid.record.module
            );
            let mut erased = valid.clone();
            erase_markers(&mut erased);
            assert_code(&erased, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
        }
    }
}

#[test]
fn selected_entry_preserves_checked_narrowing_with_known_call_bound() {
    let root = tempfile::tempdir().unwrap();
    let source = camino::Utf8Path::from_path(root.path()).unwrap().join("main.cell");
    std::fs::write(
        &source,
        r#"
module known_call_bound;

private fn indexed_amount(tag: u64) -> u64 {
    let amount = ckb::cell_capacity(source::output(0));
    let narrow = tag as u8;
    return amount + (narrow as u64);
}

pub action verify(witness first: bool, witness expected: u64) -> u64 {
    let tag: u64 = if first { 2 } else { 3 };
    let first_amount = indexed_amount(tag);
    let second_amount = indexed_amount(4);
    require first_amount + second_amount == expected;
    return 0;
}
"#,
    )
    .unwrap();
    let compile = |assurance| {
        cellscript::compile_file_with_entry_action(
            &source,
            CompileOptions { target: Some("riscv64-elf".into()), artifact_assurance: assurance, ..Default::default() },
            "verify",
        )
        .unwrap()
    };
    let compiled = compile(cellscript::ArtifactAssurance::Compiled);
    let independent = compile(cellscript::ArtifactAssurance::Independent);
    assert_eq!(compiled.artifact_bytes, independent.artifact_bytes);
    let valid = Fixture::from_result(independent);
    let helper = valid.record.typed_semantics.entries.iter().find(|entry| entry.name.ends_with("indexed_amount")).unwrap();
    assert!(helper
        .blocks
        .iter()
        .any(|block| { block.runtime_error.as_ref().is_some_and(|error| error.name == "numeric-or-discriminant-invalid") }));
    valid.check().unwrap();
}

#[test]
fn selected_entry_removes_helpers_only_called_by_pruned_branches() {
    use cellscript::EntryWitnessArg;
    use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

    let root = tempfile::tempdir().unwrap();
    let source = camino::Utf8Path::from_path(root.path()).unwrap().join("main.cell");
    std::fs::write(
        &source,
        r#"
module projected_optional_read;

private fn optional_matches(start: u64, expected: u64) -> bool {
    for index in 0..2 {
        if ckb::cell_capacity(source::input(start + index)) != expected { return false; }
    }
    return true;
}

private fn matches(enabled: bool, index: u64, expected: u64) -> bool {
    if ckb::cell_capacity(source::input(index)) != expected { return false; }
    if enabled { return optional_matches(2, expected) && optional_matches(4, expected); }
    return true;
}

pub action basic(witness expected: u64) -> u64 {
    require matches(false, 0, expected);
    require matches(false, 1, expected);
    return 0;
}

pub action polling(witness expected: u64) -> u64 {
    require matches(true, 0, expected);
    require matches(true, 1, expected);
    return 0;
}
"#,
    )
    .unwrap();
    for (entry, optional) in [("basic", false), ("polling", true)] {
        let compile = |artifact_assurance| {
            cellscript::compile_file_with_entry_action(
                &source,
                CompileOptions { target: Some("riscv64-elf".into()), artifact_assurance, ..Default::default() },
                entry,
            )
            .unwrap()
        };
        let compiled = compile(cellscript::ArtifactAssurance::Compiled);
        let independent = compile(cellscript::ArtifactAssurance::Independent);
        assert_eq!(compiled.artifact_bytes, independent.artifact_bytes);
        let mut transaction = ckb_script_runner::build_simple_fixture(Bytes::new(), 6, 1);
        transaction.current_type_script_input_indices = vec![0];
        let expected = transaction.inputs[0].capacity;
        let witness = independent.metadata.actions[0].entry_witness_args(&[EntryWitnessArg::U64(expected)]).unwrap();
        transaction.witnesses =
            vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(witness)).pack()).build().as_bytes()];
        let valid = Fixture::from_result(independent);
        assert_eq!(valid.record.typed_semantics.entries.iter().any(|entry| entry.name == "optional_matches"), optional);
        valid.check().unwrap();
        let execute =
            |tx: &ckb_script_runner::CkbVmFixture| ckb_script_runner::execute_cellscript_script(&valid.artifact, tx).exit_code;
        assert_eq!(execute(&transaction), 0);
        transaction.inputs[2].capacity -= 1;
        assert_eq!(execute(&transaction) == 0, !optional);
        transaction.inputs[2].capacity += 1;
        transaction.inputs[1].capacity -= 1;
        assert_ne!(execute(&transaction), 0);
    }
}
