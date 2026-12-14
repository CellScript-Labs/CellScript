//! Structural vector elements must survive checking, lowering, typed records
//! and actual execution; stack storage remains distinct from arena handles.
use cellscript::{CellScriptEdition, CompileOptions, CompilerDiagnostics, EntryWitnessArg, ExecutableSurfacePolicy};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

#[path = "support/cost_measurement.rs"]
#[allow(dead_code)]
mod cost_measurement;
#[path = "support/cost_trace.rs"]
#[allow(dead_code)]
mod cost_trace;
#[path = "structured_vectors/signing_execution.rs"]
mod signing_execution;

#[test]
fn stack_vector_constructor_uses_fixed_capacity() {
    let source = include_str!("syntax_combo/authoring/collection-stack-capacity.cell");
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = cellscript::compile_with_executable_surface_policy(
            source,
            CompileOptions { target: Some("riscv64-elf".into()), diagnostics, ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        for (expected, accept) in [(32, true), (4, false), (4096, false)] {
            let payload = result.metadata.actions[0].entry_witness_args(&[EntryWitnessArg::U64(expected)]).unwrap();
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.witnesses =
                vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code == 0, accept, "expected={expected}: {execution:?}");
        }
    }
}

fn execute(source: &str, arguments: &[EntryWitnessArg]) {
    {
        let edition = CellScriptEdition::Edition2027;
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let result = cellscript::compile_with_executable_surface_policy(
                source,
                CompileOptions {
                    edition,
                    diagnostics,
                    source_contracts: true,
                    target: Some("riscv64-elf".into()),
                    ..Default::default()
                },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap_or_else(|error| panic!("{edition:?}/{diagnostics:?}: {error}\n{source}"));
            result.validate().unwrap();
            for param in
                result.metadata.functions.iter().flat_map(|function| &function.params).filter(|param| param.ty.starts_with("Vec<"))
            {
                assert!(param.schema_pointer_abi && param.schema_length_abi, "{param:?}");
                assert!(!param.cell_bound_abi, "{param:?}");
            }
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            if !arguments.is_empty() {
                let params = &result.metadata.actions.iter().find(|action| action.name == "verify").unwrap().params;
                let payload = cellscript::encode_entry_witness_args_for_params(params, arguments).unwrap();
                fixture.witnesses =
                    vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
            }
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, 0, "{edition:?}/{diagnostics:?}: {execution:?}\n{source}");
        }
    }
}

#[test]
fn schema_vector_fields_preserve_length_and_elements_across_receipt_replacement() {
    let source = r#"
module vector_receipts;
pub resource Approval has create, consume, replace {
    approvers: Vec<Address>,
    state: u8,
}
pub action verify(input before: Approval, witness added: Address,  output after: Approval) {

    for existing in &before.approvers {
        require (*existing != added);
    }
    preserve after from before { state, }
    require (after.approvers.len() == before.approvers.len() + 1);
    for i in 0..before.approvers.len() {
        require (after.approvers[i] == before.approvers[i]);
    }
    require (after.approvers[before.approvers.len()] == added);
}
"#;
    fn cell(owners: &[[u8; 32]]) -> Vec<u8> {
        let mut vector = (owners.len() as u32).to_le_bytes().to_vec();
        for owner in owners {
            vector.extend(owner);
        }
        let size = 12 + vector.len() + 1;
        let mut table = (size as u32).to_le_bytes().to_vec();
        table.extend(12u32.to_le_bytes());
        table.extend(((12 + vector.len()) as u32).to_le_bytes());
        table.extend(vector);
        table.push(0);
        assert_eq!(table.len(), size);
        table
    }
    let first = [7; 32];
    let added = [9; 32];
    {
        let edition = CellScriptEdition::Edition2027;
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let result = cellscript::compile(
                source,
                CompileOptions { edition, diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            )
            .unwrap();
            let params = &result.metadata.actions.iter().find(|action| action.name == "verify").unwrap().params;
            let payload = cellscript::encode_entry_witness_args_for_params(params, &[EntryWitnessArg::Address(added)]).unwrap();
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.inputs[0].data = cell(&[first]).into();
            fixture.outputs[0].data = cell(&[first, added]).into();
            fixture.witnesses =
                vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, 0, "{edition:?}/{diagnostics:?}: {execution:?}");
            result.validate().unwrap();

            for owners in [vec![], vec![first, [8; 32]]] {
                let mut valid = fixture.clone();
                valid.inputs[0].data = cell(&owners).into();
                let mut next = owners;
                next.push(added);
                valid.outputs[0].data = cell(&next).into();
                let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &valid);
                assert_eq!(execution.exit_code, 0, "{edition:?}/{diagnostics:?}: {execution:?}");
            }

            let mut changed = fixture.clone();
            changed.outputs[0].data = cell(&[[8; 32], added]).into();
            assert_eq!(ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &changed).exit_code, 5);
            changed.outputs[0].data = cell(&[first, [8; 32]]).into();
            assert_eq!(ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &changed).exit_code, 5);
            let mut invalid_count = cell(&[first]);
            invalid_count[12..16].copy_from_slice(&2u32.to_le_bytes());
            changed.inputs[0].data = invalid_count.into();
            changed.outputs[0].data = fixture.outputs[0].data.clone();
            assert_eq!(ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &changed).exit_code, 2);
            let duplicate = cellscript::encode_entry_witness_args_for_params(params, &[EntryWitnessArg::Address(first)]).unwrap();
            changed = fixture.clone();
            changed.outputs[0].data = cell(&[first, first]).into();
            changed.witnesses =
                vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(duplicate)).pack()).build().as_bytes()];
            assert_eq!(ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &changed).exit_code, 5);
        }
    }
}

#[test]
fn schema_vector_fixed_record_and_scalar_elements_keep_their_wire_widths() {
    let source = r#"
module vector_field_widths;
pub resource Votes has consume, burn {
    approvals: Vec<Approval>,
    flags: Vec<u16>,
}
pub struct Approval { approver: Address, nonce: u16, }
pub action verify(input votes: Votes, witness expected: Address) -> u64 {

    require votes.approvals.len() == 2;
    let approval = votes.approvals[1];
    require approval.approver == expected;
    require approval.nonce == 513;
    require votes.flags.len() == 2;
    require votes.flags[0] == 7;
    require votes.flags[1] == 65535;
    destroy_singleton_type(votes);
    return 0;
}
"#;
    let expected = [9; 32];
    let mut records = 2u32.to_le_bytes().to_vec();
    for (owner, nonce) in [([7; 32], 1u16), (expected, 513u16)] {
        records.extend(owner);
        records.extend(nonce.to_le_bytes());
    }
    let mut flags = 2u32.to_le_bytes().to_vec();
    flags.extend(7u16.to_le_bytes());
    flags.extend(u16::MAX.to_le_bytes());
    let total = 12 + records.len() + flags.len();
    let mut table = (total as u32).to_le_bytes().to_vec();
    table.extend(12u32.to_le_bytes());
    table.extend(((12 + records.len()) as u32).to_le_bytes());
    table.extend(records);
    table.extend(flags);
    assert_eq!(table.len(), total);
    {
        let edition = CellScriptEdition::Edition2027;
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let result = cellscript::compile(
                source,
                CompileOptions { edition, diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            )
            .unwrap();
            let params = &result.metadata.actions[0].params;
            let payload = cellscript::encode_entry_witness_args_for_params(params, &[EntryWitnessArg::Address(expected)]).unwrap();
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 0);
            fixture.inputs[0].data = table.clone().into();
            fixture.witnesses =
                vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
            result.validate().unwrap();
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, 0, "{edition:?}/{diagnostics:?}: {execution:?}");
        }
    }
}

#[test]
fn schema_vector_timelock_approval_executes_the_recorded_cell_bytes() {
    let root = camino::Utf8Path::new(env!("CARGO_MANIFEST_DIR"));
    let recipe: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("crates/cellscript-tools/fixtures/ckb_acceptance/transactions-v0.23.json")).unwrap(),
    )
    .unwrap();
    let case = recipe["action_cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "timelock.cell:approve_emergency_release")
        .unwrap();
    let tx = &recipe["transactions"][case["valid_tx"].as_str().unwrap()];
    let previous = &tx["inputs"][0]["previous_output"];
    let index = usize::from_str_radix(previous["index"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
    let input = &recipe["transactions"][previous["tx_hash"].as_str().unwrap()]["outputs_data"][index];
    let decode = |value: &serde_json::Value| hex::decode(value.as_str().unwrap().trim_start_matches("0x")).unwrap();
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.inputs[0].data = decode(input).into();
    fixture.outputs[0].data = decode(&tx["outputs_data"][0]).into();
    fixture.witnesses = tx["witnesses"].as_array().unwrap().iter().map(|value| Bytes::from(decode(value))).collect();
    assert_eq!(fixture.inputs[0].data.len(), 158);
    assert_eq!(fixture.outputs[0].data.len(), 190);
    {
        let edition = CellScriptEdition::Edition2027;
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let result = cellscript::compile_file_with_entry_action(
                root.join("examples/timelock.cell"),
                CompileOptions {
                    edition,
                    diagnostics,
                    target: Some("riscv64-elf".into()),
                    primitive_assurance: Some("0.16".into()),
                    ..Default::default()
                },
                "approve_emergency_release",
            )
            .unwrap();
            assert_eq!(result.metadata.actions.len(), 1);
            result.validate().unwrap();
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, 0, "{edition:?}/{diagnostics:?}: {execution:?}");
        }
    }
}

#[test]
fn structured_vec_scalar_inference_and_annotations_execute_all_stack_operations() {
    execute(
        r#"
module vector_scalars;
pub action verify() -> u64 {

    let mut values = Vec::new();
    require values.is_empty();
    values.push(7);
    values.push(9);
    values.insert(1, 8);
    values.set(0, 6);
    require values.first() == 6;
    require values.last() == 9;
    require values.contains(8);
    values.swap(0, 2);
    require values[0] == 9;
    values.reverse();
    require values[0] == 6;
    require values.remove(1) == 8;
    require values.pop() == 9;
    values.extend_from_slice([10, 11]);
    require values.len() == 3;
    values.truncate(2);
    require values[1] == 10;
    values.clear();
    require values.is_empty();
    let declared: Vec<u64> = [7, 9];
    require declared[0] + declared[1] == 16;
    return 0;
}
"#,
        &[],
    );
}

#[test]
fn structured_vec_narrow_literals_reach_metadata_checker_and_vm() {
    for (ty, maximum) in [("u8", 255_u64), ("u16", 65_535), ("u32", 4_294_967_295)] {
        execute(
            &format!(
                "module narrow_push;\naction verify() -> u64 {{ \n\
                 let mut values: Vec<{ty}> = [];\nvalues.push({maximum});\n\
                 require values.first() == {maximum};\nreturn 0;\n}}"
            ),
            &[],
        );
        let source = format!(
            r#"
module narrow_vector;
pub action verify() -> u64 {{

    let mut values: Vec<{ty}> = [];
    values.push(5);
    values.insert(0, {maximum});
    values.set(1, {maximum});
    require values.contains({maximum});
    require values[0] == {maximum};
    require values[1] == {maximum};
    require values.pop() == {maximum};
    require values.remove(0) == {maximum};
    require values.is_empty();
    return 0;
}}
"#
        );
        {
            let edition = CellScriptEdition::Edition2027;
            cellscript::compile_with_executable_surface_policy(
                &source,
                CompileOptions { edition, source_contracts: true, ..Default::default() },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap_or_else(|error| panic!("{edition:?}: {error}\n{source}"))
            .validate()
            .unwrap();
        }
        execute(&source, &[]);
    }
}

#[test]
fn structured_vec_mutations_preserve_typed_aggregate_elements() {
    execute(
        r#"
module narrow_vector_aggregates;
pub action verify() -> u64 {

    let mut pairs: Vec<(u8, u16)> = [];
    pairs.push((255 as u8, 65535 as u16));
    pairs.insert(0, (1 as u8, 2 as u16));
    pairs.set(0, (254 as u8, 65534 as u16));
    let changed = pairs[0];
    require changed.0 == 254;
    require changed.1 == 65534;
    let pair = pairs.pop();
    require pair.0 == 255;
    require pair.1 == 65535;
    let mut arrays: Vec<[u8; 2]> = [];
    arrays.push([255 as u8, 1 as u8]);
    arrays.insert(0, [2 as u8, 254 as u8]);
    arrays.set(0, [253 as u8, 3 as u8]);
    let changed_array = arrays[0];
    require changed_array[0] == 253;
    require changed_array[1] == 3;
    let array = arrays.pop();
    require array[0] == 255;
    require array[1] == 1;
    return 0;
}
"#,
        &[],
    );
}

#[test]
fn structured_vec_insert_shifts_packed_fixed_bytes_without_native_store_widths() {
    for width in [3, 5, 6, 7, 9] {
        let original = "a".repeat(width);
        let inserted = "b".repeat(width);
        execute(
            &format!(
                r#"
module packed_vector_shift;
pub action verify() -> u64 {{

    let mut values: Vec<[u8; {width}]> = [b"{original}"];
    values.insert(0, b"{inserted}");
    let first = values[0];
    let shifted = values[1];
    require first[0] == 98;
    require first[{last}] == 98;
    require shifted[0] == 97;
    require shifted[{last}] == 97;
    values.insert(0, values[1]);
    let copied = values[0];
    require copied[0] == 97;
    require copied[{last}] == 97;
    let preserved = values[2];
    require preserved[{last}] == 97;
    return 0;
}}
"#,
                last = width - 1
            ),
            &[],
        );
    }
}

#[test]
fn structured_vec_narrow_literals_reject_overflow_before_artifact_generation() {
    for (ty, overflow) in [("u8", 256_u64), ("u16", 65_536), ("u32", 4_294_967_296)] {
        for expression in [
            format!("values.push({overflow})"),
            format!("values.insert(0, {overflow})"),
            format!("values.set(0, {overflow})"),
            format!("values.contains({overflow})"),
        ] {
            let source = format!(
                "module invalid_narrow_vector;\naction verify() -> u64 {{ \n\
                 let mut values: Vec<{ty}> = [0];\n{expression};\nreturn 0;\n}}"
            );
            {
                let edition = CellScriptEdition::Edition2027;
                for target in [None, Some("riscv64-elf".to_owned())] {
                    let error = cellscript::compile_with_executable_surface_policy(
                        &source,
                        CompileOptions { edition, target, ..Default::default() },
                        ExecutableSurfacePolicy::DenyFailClosed,
                    )
                    .expect_err(&source);
                    assert_eq!(error.message, format!("integer literal {overflow} does not fit expected type {ty}"));
                }
            }
        }
    }
}

#[test]
fn structured_vec_fixed_bytes_and_records_preserve_element_layouts() {
    execute(
        r#"
module vector_records;
pub struct Snapshot { owner: Address, amount: u64, }
pub action verify(witness owner: Address) -> u64 {

    let hash = ckb::current_script_hash();
    let mut hashes: Vec<Hash> = [];
    hashes.push(hash);
    require hashes[0] == hash;
    let mut owners: Vec<Address> = [owner];
    require owners.pop() == owner;
    let mut snapshots: Vec<Snapshot> = [];
    snapshots.push(new Snapshot { owner: owner, amount: 42, });
    let snapshot = snapshots.pop();
    require snapshot.owner == owner;
    require snapshot.amount == 42;
    let mut arrays: Vec<[u8; 2]> = [[1, 2], [3, 4]];
    let pair = arrays[1];
    require pair[0] == 3;
    require pair[1] == 4;
    let removed = arrays.remove(0);
    require removed[0] == 1;
    let popped = arrays.pop();
    require popped[1] == 4;
    let mut pairs: Vec<(u64, u64)> = [(7, 9), (11, 13)];
    let last = pairs.pop();
    require last.0 == 11;
    require last.1 == 13;
    return 0;
}
"#,
        &[EntryWitnessArg::Address([7; 32])],
    );
}

#[test]
fn declared_record_array_extensions_copy_retained_items_at_packed_and_maximum_widths() {
    for width in [1, 2, 3, 7, 8, 9, 12, 64] {
        let first = "\\x07".repeat(width);
        let second = "\\x09".repeat(width);
        execute(
            &format!(
                r#"
module record_array_extension;
pub struct Record {{ bytes: [u8; {width}] }}
pub action verify() -> u64 {{
    let first = new Record {{ bytes: b"{first}" }};
    let second = new Record {{ bytes: b"{second}" }};
    let extra: [Record; 2] = [first, second];
    let alias = extra;
    let empty: [Record; 0] = [];
    let mut values: Vec<Record> = [];
    values.extend_from_slice(empty);
    values.extend_from_slice(extra);
    values.extend_from_slice(alias);
    require values.len() == 4;
    require values[0].bytes[{last}] == 7;
    require values[1].bytes[0] == 9;
    require values[2].bytes[0] == 7;
    require values[3].bytes[{last}] == 9;
    return 0;
}}
"#,
                last = width - 1
            ),
            &[],
        );
    }
}

#[test]
fn structured_vec_function_parameters_keep_span_transport() {
    execute(
        r#"
module vector_parameters;
pub fn sum(values: Vec<u64>) -> u64 { return values[0] + values[1]; }
pub fn forwarded(values: Vec<u64>) -> u64 { return sum(values); }
pub fn duplicated(left: Vec<u64>, right: Vec<u64>) -> u64 { return left[0] + right[1]; }
pub fn spilled(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64,
           h: u64, values: Vec<u64>, tail: u64) -> u64 {
    return a + b + c + d + e + f + g + h + sum(values) + tail;
}
pub fn empty(values: Vec<u64>) -> bool { return values.is_empty(); }
pub fn five(a: Vec<u64>, b: Vec<u64>, c: Vec<u64>, d: Vec<u64>, e: Vec<u64>) -> u64 {
    return a[0] + b[0] + c[0] + d[0] + e[0];
}
pub action verify() -> u64 {

    let mut values: Vec<u64> = [7, 9];
    require sum(values) == 16;
    require forwarded(values) == 16;
    require duplicated(values, values) == 16;
    require spilled(1, 2, 3, 4, 5, 6, 7, 8, values, 10) == 62;
    require values.len() == 2;
    values.push(11);
    require values[2] == 11;
    let no_values: Vec<u64> = [];
    require empty(no_values);
    let one: Vec<u64> = [1];
    let two: Vec<u64> = [2];
    let three: Vec<u64> = [3];
    let four: Vec<u64> = [4];
    let five_values: Vec<u64> = [5];
    require five(one, two, three, four, five_values) == 15;
    return 0;
}
"#,
        &[],
    );
}

#[test]
fn structured_vec_gather_helpers_use_structural_byte_and_offset_elements() {
    execute(
        r#"
module vector_gather;
pub action verify(witness expected: Hash) -> u64 {

    let offsets: Vec<u64> = [];
    let lengths: Vec<u64> = [];
    let prefix: Vec<u8> = [97, 98];
    let suffix: Vec<u8> = [99, 100];
    require ckb::transaction_blake2b_gather((offsets, lengths), prefix, suffix) == expected;
    let selection: Vec<u8> = [];
    let view = witness::args(0);
    require witness::blake2b_select_chunks(view, 0, 1, selection, prefix, suffix) == expected;
    let mut inferred = Vec::new();
    inferred.extend_from_slice([7, 9]);
    require inferred.len() == 2;
    require inferred[1] == 9;
    return 0;
}
"#,
        &[EntryWitnessArg::Hash(ckb_testtool::ckb_hash::blake2b_256(b"abcd"))],
    );
}

#[test]
fn structured_vec_rejects_wrong_argument_roles_and_unowned_elements() {
    for (declaration, ty) in [
        ("", "Vec<16>"),
        ("", "Vec<u64, 16>"),
        ("", "Vec<&u64>"),
        ("resource Token has store { amount: u64 }", "Vec<Token>"),
        ("", "Vec<Unknown>"),
        ("struct Vec { amount: u64 }", "Vec<u64>"),
    ] {
        let source = format!("module invalid_vector;\n{declaration}\npub action verify(value: {ty}) -> u64 {{  return 0; }}");
        {
            let edition = CellScriptEdition::Edition2027;
            for target in [None, Some("riscv64-elf".to_owned())] {
                let result = cellscript::compile_with_executable_surface_policy(
                    &source,
                    CompileOptions { edition, target, ..Default::default() },
                    ExecutableSurfacePolicy::DenyFailClosed,
                );
                assert!(result.is_err(), "accepted {source}");
            }
        }
    }
}

#[test]
fn structured_vec_ckb_domains_keep_their_intrinsic_widths() {
    execute(
        r#"
module vector_domains;
pub fn first_block(values: Vec<BlockNumber>) -> BlockNumber { return values[0]; }
pub action verify(witness hash: ScriptHash, witness block: BlockNumber) -> u64 {

    let mut hashes: Vec<ScriptHash> = [];
    hashes.push(hash);
    require hashes[0] == hash;
    let blocks: Vec<BlockNumber> = [block];
    require first_block(blocks) == block;
    return 0;
}
"#,
        &[EntryWitnessArg::Bytes(vec![7; 32]), EntryWitnessArg::U64(42)],
    );
}

fn packed_operation_mut(
    operation: &mut cellscript_artifact_checker::transcript::Operation,
) -> &mut cellscript_artifact_checker::transcript::Site {
    let cellscript_artifact_checker::transcript::Operation::Packed(site) = operation else { panic!("expected packed gather") };
    site
}

fn personalized_source(personal: &[u8], prefix: &[u8], suffix: &[u8], offsets: &[u64], lengths: &[u64]) -> String {
    format!(
        r#"
module native_message;
pub action verify(witness expected: Hash) -> u64 {{
    let offsets: Vec<u64> = {offsets:?};
    let sizes: Vec<u64> = {lengths:?};
    let prefix: Vec<u8> = {prefix:?};
    let suffix: Vec<u8> = {suffix:?};
    let domain: Vec<u8> = {personal:?};
    let digest = ckb::transaction_blake2b_personalized((offsets, sizes), prefix, suffix, domain);
    require digest == expected;
    return 0;
}}
"#
    )
}

#[test]
fn personalized_transaction_accepts_loop_built_prefix_and_span_vectors() {
    let source = r#"
module dynamic_prefix;
pub action verify(witness expected: Hash) {
    let mut prefix: Vec<u8> = Vec::new();
    for i in 0..256 { prefix.push(i as u8); }
    let mut offsets: Vec<u64> = Vec::new();
    let mut lengths: Vec<u64> = Vec::new();
    for i in 0..32 {
        offsets.push(i);
        lengths.push(0);
    }
    let empty: Vec<u8> = [];
    require ckb::transaction_blake2b_personalized((offsets, lengths), prefix, empty, empty) == expected;
}
"#;
    let bytes = (0..=255u8).collect::<Vec<_>>();
    let expected = blake2b_simd::Params::new().hash_length(32).hash(&bytes);
    execute(source, &[EntryWitnessArg::Hash(expected.as_bytes().try_into().unwrap())]);
    use cellscript_artifact_checker::transcript::{ByteConstraint, ColumnConstraint};
    let compiled = cellscript::compile(source, CompileOptions::default()).unwrap();
    let rules = &compiled.metadata.runtime.signing_transcripts[0].packed().unwrap().constraints;
    assert_eq!(rules.prefix, ByteConstraint::Dynamic);
    assert_eq!(rules.offsets, ColumnConstraint::Dynamic);
    assert_eq!(rules.lengths, ColumnConstraint::Dynamic);
    assert_eq!(rules.suffix, ByteConstraint::Literal { bytes: vec![] });
}

#[test]
fn scalar_push_refuses_the_first_element_outside_its_private_buffer() {
    for (ty, count) in [("u8", 256), ("u16", 128), ("u32", 64), ("u64", 32)] {
        let source = format!(
            "module full; action verify() {{ let mut values: Vec<{ty}> = Vec::new();
             for i in 0..{count} {{ values.push(i as {ty}); }}
             require values.len() == {count};
             values.push(0 as {ty}); }}"
        );
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let result = cellscript::compile_with_executable_surface_policy(
                &source,
                CompileOptions { target: Some("riscv64-elf".into()), diagnostics, ..Default::default() },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            result.validate().unwrap();
            let fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, 21, "{ty}: {execution:?}");
        }
    }
}

#[test]
fn personalized_transaction_domains_match_independent_cobuild_vectors() {
    for (domain, expected) in [
        (b"ckb-tcob-sighash", "ab981f884d40f582e525d7ff161a581dadcfc766634c4ae410a63be993c99849"),
        (b"ckb-tcob-sgohash", "901055cb4214120737aad97e5bbb832ac9b7a2cd2841ea876881db277d71230b"),
        (b"ckb-tcob-otxhash", "966675753f4795dc6d01a2ac5cb9019e06806f4ea812adf16f38d7ca4588b00c"),
    ] {
        let source = personalized_source(domain, b"a", b"bc", &[], &[]);
        execute(&source, &[EntryWitnessArg::Hash(hex::decode(expected).unwrap().try_into().unwrap())]);
    }
}

#[test]
fn personalized_transaction_stream_preserves_padding_and_block_boundaries() {
    for (domain, size) in [
        (&b""[..], 0),
        (b"ckb-mldsa-msg", 127),
        (b"ckb-falcon-msg", 128),
        (b"ckb-sphincs+-msg", 129),
        (b"ckb-default-hash", 256),
        (b"x\0y", 257),
    ] {
        let message: Vec<u8> = (0..size).map(|i| i as u8).collect();
        let (prefix, suffix) = message.split_at(size.min(71));
        let source = personalized_source(domain, prefix, suffix, &[], &[]);
        let expected = blake2b_simd::Params::new().hash_length(32).personal(domain).hash(&message);
        execute(&source, &[EntryWitnessArg::Hash(expected.as_bytes().try_into().unwrap())]);
    }
}

#[test]
fn personalized_transaction_refuses_oversize_domains_mismatches_and_overruns() {
    for source in [
        personalized_source(&[0; 17], &[], &[], &[], &[]),
        personalized_source(b"domain", &[], &[], &[0], &[]),
        personalized_source(b"domain", &[], &[], &[0], &[u64::MAX]),
        personalized_source(b"domain", &[], &[], &[u64::MAX], &[1]),
    ] {
        let result = cellscript::compile_with_executable_surface_policy(
            &source,
            CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        let payload = result.metadata.actions[0].entry_witness_args(&[EntryWitnessArg::Hash([0; 32])]).unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
        let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
        assert_eq!(execution.exit_code, 1, "{execution:?}");
    }
}

#[test]
fn personalized_transaction_uses_packed_order_including_repeated_spans() {
    use cellscript_artifact_checker::transcript::{PackedTranscript, Span};
    let plan = PackedTranscript {
        personalization: b"CellScript-v1".to_vec(),
        prefix: b"request".to_vec(),
        spans: vec![
            Span { offset: 16, length: 131 },
            Span { offset: 0, length: 12 },
            Span { offset: 16, length: 131 },
            Span { offset: 37, length: 0 },
        ],
        suffix: b"end".to_vec(),
    };
    let source = r#"module message_pairs;
pub action verify(witness expected: Hash) {
    let digest = ckb::transaction_blake2b_personalized(
        [(16, 131), (0, 12), (16, 131), (37, 0)], b"request", b"end", b"CellScript-v1",
    );
    require digest == expected;
}"#;
    let result = cellscript::compile_with_executable_surface_policy(
        source,
        CompileOptions { target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    result.validate().unwrap();
    cellscript::proof_plan::soundness::validate_metadata(&result.metadata, true).unwrap();
    let runtime = &result.metadata.runtime;
    assert_eq!(runtime.signing_transcripts.len(), 1);
    assert_eq!(runtime.proof_plan.iter().filter(|r| r.category == "transaction-transcript").count(), 1);
    let mut changed = result.metadata.clone();
    packed_operation_mut(&mut changed.runtime.signing_transcripts[0]).prefix += 1;
    assert!(cellscript::validate_compile_metadata(&changed, result.artifact_format).is_err());
    let entry = &result.metadata.actions[0];
    let witness = |value| {
        let payload = entry.entry_witness_args(&[EntryWitnessArg::Hash(value)]).unwrap();
        packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()
    };
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.witnesses = vec![witness([0; 32]), Bytes::from_static(b"excluded")];
    for variation in 0..4 {
        let execution =
            ckb_script_runner::execute_cellscript_script_with_transaction_transform(&result.artifact_bytes, &fixture, |tx, _| {
                let packed = tx.data();
                let bytes = packed.as_slice();
                let ordered = [b"request".as_slice(), &bytes[16..147], &bytes[..12], &bytes[16..147], b"", b"end"].concat();
                assert_eq!(plan.chunks(bytes).unwrap().concat(), ordered);
                let mut modified = plan.clone();
                match variation {
                    1 => modified.spans.swap(0, 1),
                    2 => {
                        modified.spans.remove(2);
                    }
                    3 => modified.personalization[0] ^= 1,
                    _ => (),
                }
                assert_eq!(plan.descriptor_hash().unwrap() == modified.descriptor_hash().unwrap(), variation == 0);
                let expected = modified.digest(bytes).unwrap();
                let bound = runtime.signing_transcripts[0].packed().unwrap().digest(&modified, bytes);
                assert_eq!(bound.is_ok(), variation == 0);
                let mut witnesses: Vec<packed::Bytes> = tx.witnesses().into_iter().collect();
                witnesses[0] = witness(expected).pack();
                tx.as_advanced_builder().set_witnesses(witnesses).build()
            });
        assert_eq!(execution.exit_code, if variation == 0 { 0 } else { 5 }, "case {variation}: {execution:?}");
    }
}

#[test]
fn transcript_site_binds_typed_packed_lengths_and_preserves_declared_domain_length() {
    use cellscript_artifact_checker::transcript::{ByteConstraint, ColumnConstraint, Coordinate, PackedTranscript, Site, Span};
    let source = r#"module scoped;
pub action verify(witness identity: Hash, witness expected: Hash) {
    let digest = ckb::transaction_blake2b_personalized(
        [(12, ckb::transaction_u32_le(8) - 12)], identity.0, b"", b"test-domain",
    );
    require digest == expected;
}"#;
    let mut tx = vec![0; 100];
    tx[8] = 90;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = cellscript::compile_with_executable_surface_policy(
            source,
            CompileOptions {
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                diagnostics,
                ..Default::default()
            },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        let site = result.metadata.runtime.signing_transcripts[0].packed().unwrap();
        let mut old = serde_json::to_value(site).unwrap();
        old.as_object_mut().unwrap().remove("constraints");
        assert!(serde_json::from_value::<Site>(old).is_err());
        assert_eq!(site.constraints.prefix, ByteConstraint::Width { length: 32 });
        assert_eq!(
            site.constraints.lengths,
            ColumnConstraint::Ordered { values: vec![Coordinate::PackedU32Le { offset: 8, subtract: 12, add: 0 }] }
        );
        let mut request = PackedTranscript {
            personalization: b"test-domain".to_vec(),
            prefix: vec![11; 32],
            suffix: vec![],
            spans: vec![Span { offset: 12, length: 78 }],
        };
        let approved = site.digest(&request, &tx).unwrap();
        request.personalization.push(0);
        assert_eq!(approved, request.digest(&tx).unwrap());
        assert!(site.digest(&request, &tx).is_err());
        request.personalization.pop();
        request.spans[0].length -= 1;
        assert!(site.digest(&request, &tx).is_err());
        tx[8] -= 1;
        assert_eq!(site.digest(&request, &tx).unwrap(), request.digest(&tx).unwrap());
        request.prefix.pop();
        assert!(site.digest(&request, &tx).is_err());
        request.prefix.push(7);
        request.spans[0].length = 0;
        tx[8] = 11;
        assert!(site.digest(&request, &tx).is_err());
        tx[8] = 90;
    }
}

#[test]
fn empty_signing_reads_preserve_the_intermediate_subtraction() {
    use cellscript_artifact_checker::transcript::{PackedTranscript, Span};
    let source = r#"module split;
pub action verify(witness expected: Hash) {
    let start = ckb::transaction_u32_le(8) - 12;
    require ckb::transaction_blake2b_personalized([(start + 5, 0)], b"", b"", b"policy") == expected;
}"#;
    let result = cellscript::compile(source, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }).unwrap();
    result.validate().unwrap();
    let site = result.metadata.runtime.signing_transcripts[0].packed().unwrap();
    let mut tx = vec![0; 100];
    let request = |offset| PackedTranscript {
        personalization: b"policy".to_vec(),
        prefix: vec![],
        suffix: vec![],
        spans: vec![Span { offset, length: 0 }],
    };
    tx[8] = 90;
    assert!(site.digest(&request(83), &tx).is_ok());
    assert!(site.digest(&request(84), &tx).is_err());
    tx[8] = 11;
    assert!(site.digest(&request(4), &tx).is_err());
}

#[test]
fn personalized_default_hash_folds_only_a_private_complete_literal() {
    use cellscript_artifact_checker::transcript::{PackedTranscript, Personalization, Span};
    let domain = cellscript::CKB_DEFAULT_HASH_PERSONALIZATION;
    let source = personalized_source(domain, b"pre", b"post", &[16, 0, 16], &[3, 0, 3]);
    let fixed = source.lines().filter(|line| !line.contains("let domain:")).collect::<Vec<_>>().join("\n").replace(
        "transaction_blake2b_personalized((offsets, sizes), prefix, suffix, domain)",
        "transaction_blake2b_gather((offsets, sizes), prefix, suffix)",
    );
    let build = |text: &str, diagnostics| {
        let result = cellscript::compile_with_executable_surface_policy(
            text,
            CompileOptions {
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                diagnostics,
                ..Default::default()
            },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        cellscript::proof_plan::soundness::validate_metadata(&result.metadata, true).unwrap();
        result
    };
    let folded = build(&source, CompilerDiagnostics::default());
    let ordinary = build(&fixed, CompilerDiagnostics::default());
    let runtime = &folded.metadata.runtime;
    assert_eq!(runtime.signing_transcripts.len(), 1);
    let site = runtime.signing_transcripts[0].packed().unwrap();
    assert_eq!(site.personalization, Personalization::CkbDefaultHash);
    assert!(ordinary.artifact_bytes == folded.artifact_bytes, "{} vs {}", ordinary.artifact_bytes.len(), folded.artifact_bytes.len());
    assert_eq!(ordinary.metadata.runtime.signing_transcripts, runtime.signing_transcripts);
    assert!(runtime
        .proof_plan
        .iter()
        .any(|p| p.category == "transaction-transcript" && p.coverage[0] == "initialization:ckb-default-hash"));
    let mut changed = folded.metadata.clone();
    packed_operation_mut(&mut changed.runtime.signing_transcripts[0]).personalization = Personalization::Local { id: site.prefix };
    assert!(cellscript::validate_compile_metadata(&changed, folded.artifact_format).is_err());
    let packed = [7; 32];
    let mut input = PackedTranscript {
        personalization: domain.to_vec(),
        prefix: b"pre".to_vec(),
        spans: vec![Span { offset: 16, length: 3 }, Span { offset: 0, length: 0 }, Span { offset: 16, length: 3 }],
        suffix: b"post".to_vec(),
    };
    assert_eq!(site.digest(&input, &packed).unwrap(), input.digest(&packed).unwrap());
    input.personalization[15] ^= 1;
    assert!(site.digest(&input, &packed).is_err());
    let mut adjacent = *domain;
    adjacent[15] ^= 1;
    for (text, diagnostics) in [
        (source.clone(), CompilerDiagnostics::default().without(cellscript::OptimizationPass::ConstantFolding)),
        (source.clone(), CompilerDiagnostics::default().without(cellscript::OptimizationPass::DeadCode)),
        (personalized_source(&adjacent, &[], &[], &[], &[]), CompilerDiagnostics::default()),
        (personalized_source(&domain[..15], &[], &[], &[], &[]), CompilerDiagnostics::default()),
        (source.replace("prefix, suffix, domain", "domain, suffix, domain"), CompilerDiagnostics::default()),
        (source.replace("require digest", "require domain.len() == 16; require digest"), CompilerDiagnostics::default()),
    ] {
        let result = build(&text, diagnostics);
        assert!(
            matches!(result.metadata.runtime.signing_transcripts[0].packed().unwrap().personalization, Personalization::Local { .. }),
            "{text}"
        );
    }
}

#[test]
fn personalized_fixed_bytes_match_the_host_hash_and_keep_the_default_domain() {
    for domain in ["cs-cpc-auth-v1", "ckb-default-hash", ""] {
        let source = format!(
            r#"module fixed_bytes;
pub action verify(witness identity: Hash, witness expected: Hash) {{
    let digest = ckb::transaction_blake2b_personalized([], identity.0, b"\x00end", b"{domain}");
    require digest == expected;
}}"#
        );
        let id = [0xa5u8; 32];
        let mut hash = blake2b_simd::Params::new().hash_length(32).personal(domain.as_bytes()).to_state();
        let expected = hash.update(&id).update(b"\0end").finalize();
        execute(&source, &[EntryWitnessArg::Hash(id), EntryWitnessArg::Hash(expected.as_bytes().try_into().unwrap())]);
    }
}

#[test]
fn integer_patterns_check_signed_boundaries_and_alternatives() {
    let source = r#"module signed_switch;
pub action verify(witness mode:i32,witness expected:u64) {
    let result:u64 = match mode { -2147483648 => 1, -7 | -0x02 => 2, 0 => 3, 2147483647 => 4, _ => 5, };
    require result == expected;
}"#;
    let edition = CellScriptEdition::Edition2027;
    let formatted = cellscript::fmt::format_source(source, edition, Default::default()).unwrap();
    assert!(formatted.contains("-2147483648") && formatted.contains("-0x02"), "{formatted}");
    use cellscript::simulate::{SimValue, SimulateInterpreter};
    let module = cellscript::frontend::parse(&formatted, edition).unwrap();
    for (mode, expected) in [(i32::MIN, 1), (-7, 2), (-2, 2), (0, 3), (i32::MAX, 4), (7, 5), (-1, 5)] {
        execute(&formatted, &[EntryWitnessArg::I32(mode), EntryWitnessArg::U64(expected)]);
        let mut sim = SimulateInterpreter::new(&module, 1000);
        sim.simulate_action("verify", &[SimValue::I32(mode), SimValue::Integer(u128::from(expected))]).unwrap();
    }
    for (from, to, diagnostic) in [
        ("-2147483648", "-2147483649", "does not fit"),
        ("-7 | -0x02", "-2 | -0x02", "duplicate integer pattern"),
        ("-2147483648", "-0", "duplicate integer pattern"),
        ("-2147483648", "-mode", "integer literal after"),
        ("-7 | -0x02", "_ | -7", "unreachable alternative"),
        ("mode:i32", "mode:u32", "requires an i32"),
    ] {
        let error = cellscript::compile(&source.replace(from, to), CompileOptions::default()).unwrap_err();
        assert!(error.message.contains(diagnostic), "{error:?}");
    }
}

#[test]
fn integer_patterns_distinguish_high_bits_at_each_unsigned_width() {
    for (ty, maximum, argument) in [
        ("u16", u16::MAX as u128, EntryWitnessArg::U16(u16::MAX)),
        ("u32", u32::MAX as u128, EntryWitnessArg::U32(u32::MAX)),
        ("u64", u64::MAX as u128, EntryWitnessArg::U64(u64::MAX)),
        ("u128", u128::MAX, EntryWitnessArg::U128(u128::MAX)),
    ] {
        let source=format!("module full_width; pub action verify(witness x:{ty}) {{ let b = match x {{ {maximum} => true, _ => false, }}; require b; }}");
        execute(&source, &[argument]);
        if ty == "u128" {
            let lower = source.replace("require b;", "require !b;");
            execute(&lower, &[EntryWitnessArg::U128(u64::MAX as u128)]);
        }
    }
}

#[test]
fn integer_patterns_have_the_same_vm_cost_as_ordered_constant_returns() {
    let code = "module lengths;
        fn rate(n:u64) -> u64 { BODY }
        pub action verify(witness n:u64, witness wanted:u64) -> u64 {
            if rate(n) != wanted {return 17;}
            return 0;
        }";
    let compile = |body: &str| {
        let checked = cellscript::compile_with_executable_surface_policy(
            &code.replace("BODY", body),
            CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        checked.validate().unwrap();
        checked
    };
    let original = compile("if n==0{return 10;} if n==1{return 11;} if n==2{return 12;} return 13;");
    let dispatch = compile("match n {0=>10,1=>11,2=>12,_=>13,}");
    assert!(dispatch.artifact_bytes.len() <= original.artifact_bytes.len());
    for (n, wanted, exit) in [(0, 10, 0), (1, 11, 0), (2, 12, 0), (3, 13, 0), (u64::MAX, 13, 0), (1, 0, 17)] {
        let payload = cellscript::encode_entry_witness_args_for_params(
            &original.metadata.actions[0].params,
            &[EntryWitnessArg::U64(n), EntryWitnessArg::U64(wanted)],
        )
        .unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
        let control = ckb_script_runner::execute_cellscript_script(&original.artifact_bytes, &fixture);
        let candidate = ckb_script_runner::execute_cellscript_script(&dispatch.artifact_bytes, &fixture);
        assert_eq!((control.exit_code, candidate.exit_code), (exit, exit));
        assert!(candidate.cycles <= control.cycles, "case {n}: {} vs {}", candidate.cycles, control.cycles);
    }
}

#[test]
fn integer_patterns_dispatch_by_width_and_preserve_the_fallback() {
    let source = r#"module integer_switch;
pub action verify(witness mode: u8, witness expected: u64) {
    let result: u64 = match mode { 0 => 11, 1 | 0xff => 12, _ => 13, };
    require result == expected;
}"#;
    for (mode, expected) in [(0, 11), (1, 12), (255, 12), (2, 13)] {
        execute(source, &[EntryWitnessArg::U8(mode), EntryWitnessArg::U64(expected)]);
    }
    for (cases, diagnostic) in
        [("256 => 1, _ => 0,", "does not fit"), ("0 | 1 => 1, 1 => 2, _ => 0,", "duplicate integer"), ("0 => 1,", "irrefutable")]
    {
        let bad = source.replace("0 => 11, 1 | 0xff => 12, _ => 13,", cases);
        let error = cellscript::compile(&bad, CompileOptions::default()).unwrap_err();
        assert!(error.message.contains(diagnostic), "{error:?}");
    }
}

#[test]
fn byte_literal_indices_survive_direct_reads_and_inlined_helpers() {
    execute(
        r#"module words;
fn word(bytes: [u8; 4]) -> u64 {
    return bytes[0] as u64 + (bytes[1] as u64) * 256 +
           (bytes[2] as u64) * 65536 + (bytes[3] as u64) * 16777216;
}
fn choose(bytes: [u8; 4], high: bool) -> u64 {
    if high { return bytes[3] as u64; }
    return bytes[0] as u64;
}
pub action verify(witness high: bool) {
    require word(b"appl") == 0x6c707061;
    require word(b"\x00\xfe\x01\x80") == 0x8001fe00;
    require choose(b"\x81_B\xfa", high) == 250;
    require (b"das"[2] as u64) == 115;
    require (bytes::concat(b"ab", b"cd")[1] as u64) == 98;
}"#,
        &[EntryWitnessArg::Bool(true)],
    );
}

#[test]
fn dynamic_byte_literal_index_checks_the_true_extent() {
    let source = r#"module dynamic;
fn at(bytes: [u8; 4], index: u64) -> u64 { return bytes[index] as u64; }
pub action verify(witness index: u64, witness indirect: bool) -> u64 {
    let value = if indirect { at(b"abcd", index) } else { b"abcd"[index] as u64 };
    if index == 0 && value == 97 { return 0; }
    if index == 3 && value == 100 { return 0; }
    return 13;
}"#;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = cellscript::compile_with_executable_surface_policy(
            source,
            CompileOptions { target: Some("riscv64-elf".into()), diagnostics, ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        for (index, indirect) in [0, 3, 4, u64::MAX].into_iter().flat_map(|i| [(i, false), (i, true)]) {
            let payload = result.metadata.actions[0]
                .entry_witness_args(&[EntryWitnessArg::U64(index), EntryWitnessArg::Bool(indirect)])
                .unwrap();
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.witnesses =
                vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
            let result = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            if index < 4 {
                assert_eq!(result.exit_code, 0, "{index}: {result:?}");
            } else {
                assert_eq!(
                    result.exit_code,
                    cellscript::runtime_errors::CellScriptRuntimeError::BoundsCheckFailed as i64,
                    "{index}: {result:?}"
                );
            }
        }
    }
}

#[test]
fn fixed_byte_concat_has_the_same_checked_elf_as_explicit_indices() {
    let source = r#"module joined;
pub action verify(witness digest: Hash, witness expected: [u8; 36]) {
    let raw = digest.0;
    let payload: [u8; 36] = bytes::concat(raw, b"", b"\x00\x00\x00\x80");
    require payload == expected;
}"#;
    let indices = (0..32).map(|i| format!("raw[{i}], ")).collect::<String>();
    let control = source.replace(r#"bytes::concat(raw, b"", b"\x00\x00\x00\x80")"#, &format!("[{indices}0, 0, 0, 128]"));
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let build = |text| {
            let product = cellscript::compile_with_executable_surface_policy(
                text,
                CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            product.validate().unwrap();
            product.artifact_bytes
        };
        assert!(build(source) == build(&control), "concat emitted different instructions for {diagnostics:?}");
    }
    let id = std::array::from_fn(|i| i as u8);
    let mut expected = id.to_vec();
    expected.extend_from_slice(&[0, 0, 0, 128]);
    execute(source, &[EntryWitnessArg::Hash(id), EntryWitnessArg::Bytes(expected)]);
}

#[test]
fn fixed_byte_concat_enforces_piece_types_widths_and_snapshot_order() {
    let source = r#"module join_bytes;
const END: [u8; 1] = b"!";
pub action verify() {
    let mut raw: [u8; 2] = [65, 66];
    let before = bytes::concat(raw, END);
    raw[0] = 33 as u8;
    require before == b"AB!";
    require bytes::concat(raw, END) == b"!B!";
    require bytes::concat(b"", b"") == b"";
}"#;
    execute(source, &[]);
    let exact = format!(
        r#"module width;
pub action verify() {{
    let large: [u8; 256] = bytes::concat(b"{}", b"z");
    require large[255] == 122 as u8;
}}"#,
        "a".repeat(255)
    );
    execute(&exact, &[]);
    for (bad, reason) in [
        (exact.replace("b\"z\"", "b\"zz\""), "exceeds 256"),
        (source.replace("raw, END", "raw, 0"), "[u8; N]"),
        (source.replace("raw, END", "raw"), "at least two"),
        (source.replace("raw, END", "raw, [1, 2]"), "[u8; N]"),
        (source.replace("raw, END", "raw, Hash::from_bytes(b\"0123456789abcdef0123456789abcdef\")"), "digest.0"),
    ] {
        let error = cellscript::compile(&bad, CompileOptions::default()).unwrap_err();
        assert!(error.message.contains(reason), "{error:?}");
    }
}

#[test]
fn inline_transaction_span_has_the_same_elf_as_explicit_columns() {
    let source = r#"module replay;
pub action verify(witness start: u64, witness size: u64, witness expected: Hash) -> u64 {
    require ckb::transaction_blake2b_personalized([(start, size)], b"", b"", b"ckb-default-hash") == expected;
    return 0;
}"#;
    let expanded = source.replace(
        "    require ckb::transaction_blake2b_personalized([(start, size)],",
        "    let offsets: Vec<u64> = [start]; let lengths: Vec<u64> = [size];
    require ckb::transaction_blake2b_personalized((offsets, lengths),",
    );
    let build = |text| {
        let result = cellscript::compile_with_executable_surface_policy(
            text,
            CompileOptions { target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        result
    };
    let control = build(&expanded);
    let inline = build(source);
    assert_eq!(inline.metadata.runtime.signing_transcripts, control.metadata.runtime.signing_transcripts);
    assert!(inline.artifact_bytes == control.artifact_bytes, "extra span initialization work");
    let raw = build(&source.replace("(start, size)", r#"(start, size, "raw")"#));
    assert_eq!(raw.metadata.runtime.signing_transcripts, control.metadata.runtime.signing_transcripts);
    assert!(raw.artifact_bytes == control.artifact_bytes, "all-raw triples added framing code");
}

#[test]
fn transaction_span_pairs_require_explicit_columns_or_inline_u64_pairs() {
    let source = r#"module fixed_spans;
pub action verify(witness expected: Hash) {
    require ckb::transaction_blake2b_personalized(RANGES, b"", b"", b"") == expected;
}"#;
    let full = format!("[{}]", "(0, 0),".repeat(32));
    let digest = blake2b_simd::Params::new().hash_length(32).hash(&[]);
    execute(&source.replace("RANGES", &full), &[EntryWitnessArg::Hash(digest.as_bytes().try_into().unwrap())]);
    let excess = format!("[{}]", "(0, 0),".repeat(33));
    for invalid in ["[(0, 0, 1)]", "[(0, true)]", "[(false, 1)]", "[1]", "(0, 1)", "0, 1", &excess] {
        let error = cellscript::compile(&source.replace("RANGES", invalid), CompileOptions::default()).unwrap_err();
        assert!(error.span.line > 0, "{invalid}: {error:?}");
    }
}

#[test]
fn bounded_byte_bulk_append_copies_exactly_the_admitted_span() {
    let source = r#"module bulk_append;
pub action verify(witness digest: Hash) {
    let mut payload: Vec<u8> = Vec::new();
    payload.push(7 as u8);
    payload.extend_from_slice(digest.0);
    payload.extend_from_slice(b"abcdefgh");
    require payload.len() == 41;
    require payload[0] == 7 as u8;
    for i in 0..32 { require payload[i + 1] == i as u8; }
    require payload[33] == 97 as u8;
    require payload[40] == 104 as u8;
}"#;
    execute(source, &[EntryWitnessArg::Hash(std::array::from_fn(|i| i as u8))]);
}

#[test]
fn interleaved_frames_bind_zero_lengths_repeated_ranges_and_order() {
    use cellscript_artifact_checker::transcript::{
        message::{Frame, Mode, Part, SigningTranscript},
        Span, FRAMED_PROFILE,
    };
    let source = r#"module framed;
pub action verify(witness expected: Hash) {
    let digest = ckb::transaction_blake2b_personalized(
        [(16, 131, "u32-le"), (0, 12, "raw"), (16, 131, "u64-le"), (37, 0, "u32-le")],
        b"request", b"end", b"CellScript-v1",
    );
    require digest == expected;
}"#;
    let plan = SigningTranscript {
        mode: Mode::Blake2b256 { personalization: b"CellScript-v1".to_vec() },
        prefix: b"request".to_vec(),
        suffix: b"end".to_vec(),
        parts: [(16, 131, Frame::U32Le), (0, 12, Frame::Raw), (16, 131, Frame::U64Le), (37, 0, Frame::U32Le)]
            .into_iter()
            .map(|(offset, length, frame)| Part { frame, span: Span { offset, length } })
            .collect(),
    };
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = cellscript::compile_with_executable_surface_policy(
            source,
            CompileOptions {
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                diagnostics,
                ..Default::default()
            },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        cellscript::proof_plan::soundness::validate_metadata(&result.metadata, true).unwrap();
        let runtime = &result.metadata.runtime;
        let site = runtime.signing_transcripts[0].packed().unwrap();
        assert_eq!(site.profile, FRAMED_PROFILE);
        assert_eq!(site.frames, [Frame::U32Le, Frame::Raw, Frame::U64Le, Frame::U32Le]);
        site.check_signing_shape(&plan).unwrap();
        for change in ["direct", "domain", "prefix", "suffix", "frames", "count"] {
            let mut bad = plan.clone();
            match change {
                "direct" => bad.mode = Mode::Direct {},
                "domain" => bad.mode = Mode::Blake2b256 { personalization: b"CellScript-v1\0".to_vec() },
                "prefix" => bad.prefix.push(0),
                "suffix" => bad.suffix.clear(),
                "frames" => bad.parts.swap(0, 2),
                _ => {
                    bad.parts.pop();
                }
            }
            assert!(site.check_signing_shape(&bad).is_err(), "{change}");
        }
        // Coordinates still require the actual transaction and earlier
        // seals. Preflight cannot substitute for a concrete digest check.
        let mut moved = plan.clone();
        moved.parts[0].span.offset += 1;
        site.check_signing_shape(&moved).unwrap();
        assert!(site.signing_digest(&moved, &[0; 256]).is_err());
        assert!(runtime.proof_plan.iter().any(|p| p.feature == FRAMED_PROFILE));
        let mut changed = result.metadata.clone();
        packed_operation_mut(&mut changed.runtime.signing_transcripts[0]).frames.swap(0, 2);
        assert!(cellscript::validate_compile_metadata(&changed, result.artifact_format).is_err());
        let witness = |value| {
            let payload = result.metadata.actions[0].entry_witness_args(&[EntryWitnessArg::Hash(value)]).unwrap();
            packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()
        };
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![witness([0; 32])];
        for variation in 0..4 {
            let execution =
                ckb_script_runner::execute_cellscript_script_with_transaction_transform(&result.artifact_bytes, &fixture, |tx, _| {
                    let packed = tx.data();
                    let bytes = packed.as_slice();
                    let ordered = [
                        b"request".as_slice(),
                        &131u32.to_le_bytes(),
                        &bytes[16..147],
                        &bytes[..12],
                        &131u64.to_le_bytes(),
                        &bytes[16..147],
                        &0u32.to_le_bytes(),
                        b"end",
                    ]
                    .concat();
                    let independent = blake2b_simd::Params::new().hash_length(32).personal(b"CellScript-v1").hash(&ordered);
                    assert_eq!(site.signing_digest(&plan, bytes).unwrap().as_slice(), independent.as_bytes());
                    let mut proposed = plan.clone();
                    match variation {
                        1 => proposed.parts.swap(0, 2),
                        2 => proposed.parts[3].frame = Frame::Raw,
                        3 => proposed.parts[1].frame = Frame::U32Le,
                        _ => (),
                    }
                    assert_eq!(site.signing_digest(&proposed, bytes).is_ok(), variation == 0);
                    let expected = proposed.evaluate(bytes).unwrap().digest().unwrap();
                    let mut witnesses: Vec<packed::Bytes> = tx.witnesses().into_iter().collect();
                    witnesses[0] = witness(expected).pack();
                    tx.as_advanced_builder().set_witnesses(witnesses).build()
                });
            assert_eq!(execution.exit_code, if variation == 0 { 0 } else { 5 }, "{variation}: {execution:?}");
        }
    }
}

#[test]
fn interleaved_frames_require_closed_formats_and_cover_all_32_tags() {
    let source = r#"module framing;
pub action verify(witness expected: Hash) {
    require ckb::transaction_blake2b_personalized([READS], b"", b"", b"") == expected;
}"#;
    for bad in [r#"(0,0,"u16-le")"#, r#"(0,0,"raw"), (0,0)"#, r#"(true,0,"raw")"#, r#"(0,0,"u32-le"), (0,0,1)"#] {
        assert!(cellscript::compile(&source.replace("READS", bad), CompileOptions::default()).is_err());
    }
    let mixed = r#"(0, 0, "u64-le"), (0, 0, "u32-le"),"#.repeat(16);
    let digest = blake2b_simd::Params::new().hash_length(32).hash(&[0; 192]);
    execute(&source.replace("READS", &mixed), &[EntryWitnessArg::Hash(digest.as_bytes().try_into().unwrap())]);
    let reads = r#"(0, 0, "u64-le"),"#.repeat(32);
    let digest = blake2b_simd::Params::new().hash_length(32).hash(&[0; 256]);
    execute(&source.replace("READS", &reads), &[EntryWitnessArg::Hash(digest.as_bytes().try_into().unwrap())]);
}

#[test]
fn raw_transaction_projection_matches_ckb_builder_over_multiple_blocks() {
    let source = r#"
module raw_projection;
pub action verify(witness expected: Hash) {
    require ckb::raw_transaction_hash_without_cell_deps() == expected;
}
"#;
    let result = cellscript::compile_with_executable_surface_policy(
        source,
        CompileOptions { target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    result.validate().unwrap();
    use cellscript_artifact_checker::transcript::{Operation, RAW_PROFILE};
    let runtime = &result.metadata.runtime;
    let [Operation::RawWithoutCellDeps(site)] = runtime.signing_transcripts.as_slice() else { panic!("missing raw projection") };
    assert_eq!(site.profile, RAW_PROFILE);
    assert_eq!(runtime.proof_plan.iter().filter(|p| p.category == "transaction-transcript" && p.feature == RAW_PROFILE).count(), 1);
    let mut stale = result.metadata.clone();
    stale.runtime.signing_transcripts.clear();
    assert!(cellscript::validate_compile_metadata(&stale, result.artifact_format).is_err());
    let witness = |value| {
        let payload = result.metadata.actions[0].entry_witness_args(&[EntryWitnessArg::Hash(value)]).unwrap();
        packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()
    };
    for (size, count) in [(0, 0), (127, 1), (128, 2), (129, 3), (8193, 5)] {
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![witness([0; 32]), Bytes::from_static(b"outside")];
        fixture.outputs[0].data = Bytes::from(vec![0xa5; size]);
        for index in 0..count {
            fixture.cell_deps.push(ckb_script_runner::FixtureCell {
                capacity: 100_000_000_000,
                type_script: None,
                data: Bytes::from(vec![index; 16]),
            });
        }
        for correct in [true, false] {
            let execution =
                ckb_script_runner::execute_cellscript_script_with_transaction_transform(&result.artifact_bytes, &fixture, |tx, _| {
                    let raw = tx.data().raw().as_builder().cell_deps(packed::CellDepVec::default()).build();
                    let expected = if correct { cellscript::ckb_blake2b256(raw.as_slice()) } else { tx.hash().unpack() };
                    let mut witnesses: Vec<packed::Bytes> = tx.witnesses().into_iter().collect();
                    witnesses[0] = witness(expected).pack();
                    tx.as_advanced_builder().set_witnesses(witnesses).build()
                });
            assert_eq!(
                execution.exit_code,
                if correct { 0 } else { 5 },
                "output size {size} with {count} additional deps: {execution:?}"
            );
        }
    }
}
