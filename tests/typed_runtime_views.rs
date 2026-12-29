//! Executable evidence for the bounded typed CKB transaction-view surface.

use cellscript::{
    artifact::{
        compile_artifact, encode_policy_action_record, ArtifactAction, ArtifactContext, ArtifactDeclaration, ArtifactDispatch,
    },
    compile_with_executable_surface_policy, strip_vm_abi_trailer, CellScriptEdition, CompileOptions, EntryWitnessArg,
    ExecutableSurfacePolicy,
};
use cellscript_ckb_adapter::policy_witness::{encode_policy_witness_bundle, PolicyScriptRole, PolicyWitnessRecord};
use ckb_testtool::{
    ckb_hash::blake2b_256,
    ckb_types::{bytes::Bytes, packed, prelude::*},
};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

use ckb_script_runner::{
    build_simple_fixture, deterministic_always_success_lock_hash, deterministic_always_success_script, execute_cellscript_script,
    execute_cellscript_script_with_transaction_transform, FixtureCell, FixtureHeaderContext,
};

const SOURCE: &str = r#"
module runtime_views::header;

pub resource Token has store { amount: u64, }

pub fn preserve_epoch_since(value: AbsoluteEpochSince) -> AbsoluteEpochSince {
    return value;
}

pub action inspect(witness expected_data_hash: Hash) -> u64 {
    let input = ckb::input::<Token>(0);
    let dep = ckb::cell_dep(0);
    let header = ckb::header_dep(0);
    let transaction_hash = ckb::transaction_hash();
    let earlier = preserve_epoch_since(ckb::since_absolute_epoch(42, 3, 10));
    let later = ckb::since_absolute_epoch(43, 0, 10);
    let half = ckb::since_absolute_epoch(42, 1, 2);
    let two_fifths = ckb::since_absolute_epoch(42, 2, 5);
    let equivalent_half = ckb::since_absolute_epoch(42, 2, 4);
    let relative = ckb::since_relative_epoch(2, 1, 4);
    let absolute_block = ckb::since_absolute_block(123);
    let later_absolute_block = ckb::since_absolute_block(124);
    let relative_block = ckb::since_relative_block(7);
    let absolute_timestamp = ckb::since_absolute_timestamp(1700000000);
    let later_absolute_timestamp = ckb::since_absolute_timestamp(1700000001);
    let relative_timestamp = ckb::since_relative_timestamp(3600);
    let disabled = ckb::since_decode(input.since);
    let five_epochs = ckb::epoch_duration(5);
    let seven_epochs = ckb::epoch_duration(7);
    let epoch_after = ckb::epoch_add(header.epoch_number, five_epochs);
    let epoch_before = ckb::epoch_sub(header.epoch_number, five_epochs);
    let decoded_epoch = ckb::since_from_raw_checked(2305854004380303402);
    let decoded_zero_fraction = ckb::since_from_raw_checked(2305843009213693994);
    let decoded_relative_timestamp = ckb::since_from_raw_checked(13835058055282167312);
    require ckb::since_to_raw(earlier) == 2305854004380303402;
    require earlier < later;
    require earlier <= later;
    require later > earlier;
    require later >= earlier;
    require half > two_fifths;
    require half == equivalent_half;
    require half != two_fifths;
    require ckb::since_to_raw(relative) == 11529219444131758082;
    require ckb::since_to_raw(absolute_block) == 123;
    require ckb::since_to_raw(relative_block) == 9223372036854775815;
    require absolute_block < later_absolute_block;
    require ckb::since_to_raw(absolute_timestamp) == 4611686020127387904;
    require ckb::since_to_raw(relative_timestamp) == 13835058055282167312;
    require absolute_timestamp < later_absolute_timestamp;
    require ckb::since_is_disabled(disabled);
    require !ckb::since_is_relative(disabled);
    require ckb::since_metric(disabled) == 0;
    require ckb::since_value(disabled) == 0;
    require ckb::since_metric(decoded_epoch) == 1;
    require ckb::since_value(decoded_epoch) == 10995166609450;
    require ckb::since_as_absolute_epoch(decoded_epoch) == earlier;
    require ckb::since_as_absolute_epoch(decoded_zero_fraction) == ckb::since_absolute_epoch(42, 0, 1);
    require ckb::since_is_relative(decoded_relative_timestamp);
    require ckb::since_metric(decoded_relative_timestamp) == 2;
    require ckb::since_value(decoded_relative_timestamp) == 3600;
    require ckb::since_as_relative_timestamp(decoded_relative_timestamp) == relative_timestamp;
    require five_epochs < seven_epochs;
    require ckb::epoch_duration_to_u64(five_epochs) == 5;
    require ckb::epoch_number_to_u64(epoch_after) == 47;
    require ckb::epoch_number_to_u64(epoch_before) == 37;
    require ckb::since_to_raw(input.since) == 0;
    require input.occupied_capacity <= input.capacity;
    require input.unoccupied_capacity + input.occupied_capacity == input.capacity;
    require dep.data_hash == expected_data_hash;
    require transaction_hash != Hash::zero();
    require ckb::epoch_number_to_u64(header.epoch_number) == 42;
    require ckb::block_number_to_u64(header.epoch_start_block_number) == 97;
    require ckb::epoch_length_to_u64(header.epoch_length) == 10;
    require ckb::block_number_to_u64(header.block_number) == 100;
    require ckb::timestamp_millis_to_u64(header.timestamp) == 1700000000123;
    return 0;
}
"#;

const DYNAMIC_INDEX_SOURCE: &str = r#"
module runtime_views::dynamic_index;

pub resource Token has store { amount: u64, }

pub action inspect(witness source_index: u64, witness expected_data_hash: Hash) -> u64 {
    let input = ckb::input::<Token>(source_index);
    let dep = ckb::cell_dep(source_index);
    let witness_args = witness::args(source_index);
    require input.capacity > 0;
    require dep.data_hash == expected_data_hash;
    require witness_args.size > 0;
    return 0;
}
"#;

const OUTPUT_SCRIPT_SOURCE: &str = r#"
module runtime_views::output_script;

pub resource Token has store { amount: u64, }

pub action inspect() -> u64 {
    let input = ckb::input::<Token>(0);
    let output = ckb::output::<Token>(0);
    let group_output = ckb::group_output::<Token>(0);
    let output_lock = output.lock;
    let group_lock = group_output.lock;
    let output_type = output.type_script;
    let group_type = group_output.type_script;
    if ckb::cell_has_type(input) || !ckb::cell_has_type(output) || !ckb::cell_has_type(group_output) {
        return 80;
    }
    if (output.output_index != 0) || (group_output.output_index != 0) {
        return 81;
    }
    if (output.capacity != 200000000000) || (group_output.capacity != 200000000000) {
        return 82;
    }
    if (output.occupied_capacity > output.capacity) || (group_output.occupied_capacity > group_output.capacity) {
        return 83;
    }
    if (output.unoccupied_capacity + output.occupied_capacity != output.capacity) || (group_output.unoccupied_capacity + group_output.occupied_capacity != group_output.capacity) {
        return 84;
    }
    if (output.data_size != 257) || (group_output.data_size != 513) {
        return 85;
    }
    if (output.data_hash == group_output.data_hash) || (output.lock_hash != group_output.lock_hash) {
        return 86;
    }
    if (output_lock.hash != group_lock.hash) || (output_lock.code_hash != group_lock.code_hash) || (output_lock.hash_type != group_lock.hash_type) || !output_lock.args_empty || !group_lock.args_empty {
        return 87;
    }
    if (output.type_hash != output_type.hash) || (group_output.type_hash != group_type.hash) || (output_type.hash == group_type.hash) {
        return 88;
    }
    if (output_type.code_hash == group_type.code_hash) || (output_type.hash_type != group_type.hash_type) || output_type.args_empty || group_type.args_empty || (output_type.args32 == Hash::zero().0) {
        return 89;
    }
    return 0;
}
"#;

const INPUT_GROUP_DEP_WITNESS_SOURCE: &str = r#"
module runtime_views::input_group_dep_witness;

pub resource Token has store { amount: u64, }

pub action inspect() -> u64 {
    let input = ckb::input::<Token>(0);
    let group_input = ckb::group_input::<Token>(0);
    let dep = ckb::cell_dep(0);
    let witness_args = witness::args(0);
    let input_lock = input.lock;
    let group_lock = group_input.lock;
    let input_type = input.type_script;
    let group_type = group_input.type_script;
    let dep_lock = dep.lock;
    let dep_type = dep.type_script;
    let input_out_point = input.out_point;
    let group_out_point = group_input.out_point;
    if (input.capacity != group_input.capacity) || (input.data_size != group_input.data_size) {
        return 80;
    }
    if (input.occupied_capacity != group_input.occupied_capacity) || (input.unoccupied_capacity != group_input.unoccupied_capacity) {
        return 81;
    }
    if (input.unoccupied_capacity + input.occupied_capacity != input.capacity) {
        return 82;
    }
    if (input.data_hash != group_input.data_hash) || (input.lock_hash != group_input.lock_hash) || (input.type_hash != group_input.type_hash) {
        return 83;
    }
    if (input_lock.hash != group_lock.hash) || (input_lock.code_hash != group_lock.code_hash) || (input_lock.hash_type != group_lock.hash_type) || !input_lock.args_empty || !group_lock.args_empty {
        return 84;
    }
    if (input_type.hash != group_type.hash) || (input_type.code_hash != group_type.code_hash) || (input_type.hash_type != group_type.hash_type) || input_type.args_empty || group_type.args_empty || (input_type.args32 != group_type.args32) {
        return 85;
    }
    if (input_out_point.tx_hash != group_out_point.tx_hash) || (input_out_point.index != group_out_point.index) || (ckb::since_to_raw(input.since) != ckb::since_to_raw(group_input.since)) {
        return 86;
    }
    if (dep.capacity == 0) || (dep.data_size != 73) || (dep.occupied_capacity > dep.capacity) || (dep.unoccupied_capacity + dep.occupied_capacity != dep.capacity) {
        return 87;
    }
    if (dep.data_hash == input.data_hash) || (dep.lock_hash != dep_lock.hash) || (dep.type_hash != dep_type.hash) {
        return 88;
    }
    if (dep_lock.code_hash != input_lock.code_hash) || (dep_lock.hash_type != input_lock.hash_type) || !dep_lock.args_empty {
        return 89;
    }
    if (dep_type.code_hash == input_type.code_hash) || (dep_type.hash_type != input_type.hash_type) || dep_type.args_empty || (dep_type.args32 == input_type.args32) {
        return 90;
    }
    if (witness_args.size == 0) || (witness::lock_exact32(witness_args) == Hash::zero().0) || (witness::input_type_exact32(witness_args) == Hash::zero().0) || (witness::output_type_exact32(witness_args) == Hash::zero().0) {
        return 91;
    }
    if (witness::lock_exact32(witness_args) == witness::input_type_exact32(witness_args)) || (witness::input_type_exact32(witness_args) == witness::output_type_exact32(witness_args)) {
        return 92;
    }
    return 0;
}
"#;

const PERSISTENT_RUNTIME_VIEW_SOURCE: &str = r#"
module runtime_views::persistent_complete;

pub resource Token has store, consume { amount: u64, }

pub action inspect(
    input before: Token,
    witness expected_dep_size: u64,
    witness owner: Address,
  output after: Token) {
    let input = ckb::group_input::<Token>(0);
    let output = ckb::group_output::<Token>(0);
    let dep = ckb::cell_dep(0);
    let header = ckb::header_dep(0);
    let witness_args = witness::args(0);
    let entry = witness::bounded_entry(witness_args, 256);
    let input_lock = input.lock;
    let output_lock = output.lock;
    let input_type = input.type_script;
    let output_type = output.type_script;
    let dep_lock = dep.lock;
    let dep_type = dep.type_script;
    let out_point = input.out_point;
    let transaction_hash = ckb::transaction_hash();
    require input.capacity == output.capacity;
    require input.data_size == output.data_size;
    require input.data_hash == output.data_hash;
    require input.occupied_capacity <= input.capacity;
    require output.occupied_capacity <= output.capacity;
    require input.unoccupied_capacity + input.occupied_capacity == input.capacity;
    require output.unoccupied_capacity + output.occupied_capacity == output.capacity;
    require input.lock_hash == output.lock_hash;
    require input.type_hash == output.type_hash;
    require output.output_index == 0;
    require input_lock.hash == output_lock.hash;
    require input_lock.code_hash == output_lock.code_hash;
    require input_lock.hash_type == output_lock.hash_type;
    require input_lock.args_empty;
    require output_lock.args_empty;
    require input_type.hash == output_type.hash;
    require input_type.code_hash == output_type.code_hash;
    require input_type.hash_type == output_type.hash_type;
    require !input_type.args_empty;
    require !output_type.args_empty;
    require input_type.args32 == output_type.args32;
    require out_point.tx_hash != Hash::zero();
    require out_point.index == 0;
    require ckb::since_to_raw(input.since) == 0;
    require dep.capacity > 0;
    require dep.data_size == expected_dep_size;
    require dep.occupied_capacity <= dep.capacity;
    require dep.unoccupied_capacity + dep.occupied_capacity == dep.capacity;
    require dep.data_hash != input.data_hash;
    require dep.lock_hash == dep_lock.hash;
    require dep.type_hash == dep_type.hash;
    require dep_lock.code_hash == input_lock.code_hash;
    require dep_lock.hash_type == input_lock.hash_type;
    require dep_lock.args_empty;
    require dep_type.code_hash != input_type.code_hash;
    require dep_type.hash_type == input_type.hash_type;
    require !dep_type.args_empty;
    require dep_type.args32 != input_type.args32;
    require ckb::epoch_number_to_u64(header.epoch_number) == 42;
    require ckb::block_number_to_u64(header.epoch_start_block_number) == 97;
    require ckb::epoch_length_to_u64(header.epoch_length) == 10;
    require ckb::block_number_to_u64(header.block_number) == 100;
    require ckb::timestamp_millis_to_u64(header.timestamp) == 1700000000123;
    require witness_args.size > 0;
    require entry.size > 0;
    require witness::byte(entry, 0) > 0;
    require transaction_hash != Hash::zero();
    consume before;
    create after = Token { amount: before.amount, } with_lock(owner)
}
"#;

const OUT_POINT_INDEX_SOURCE: &str = r#"
module runtime_views::out_point_index;

pub struct OutPoint {
    tx_hash: Hash,
    index: u32,
}

pub action inspect(witness expected: OutPoint) -> u64 {
    let actual_index = ckb::input_out_point_index(source::group_input(0));
    require expected.index == actual_index;
    return 0;
}
"#;

fn compile(source: &str) -> cellscript::CompileResult {
    compile_with_executable_surface_policy(
        source,
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            target: Some("riscv64-elf".to_string()),
            target_profile: Some("ckb".to_string()),
            ..Default::default()
        },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_or_else(|error| panic!("typed runtime-view source must compile: {error}\n{source}"))
}

fn compile_persistent_runtime_view_policy() -> cellscript::CompileResult {
    compile_artifact(
        PERSISTENT_RUNTIME_VIEW_SOURCE,
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            target: Some("riscv64-elf".to_string()),
            target_profile: Some("ckb".to_string()),
            ..Default::default()
        },
        ArtifactDeclaration {
            name: "PersistentRuntimeView".to_string(),
            context: ArtifactContext::TypeGroup {},
            bindings: cellscript::artifact::EntryCellBindings::GroupRelative,
            coverage: cellscript::artifact::EntryCoverage::FixedGroup,
            layout: Some("Token".to_string()),
            dispatch: ArtifactDispatch::PolicyWitnessV1,
            entry: None,
            actions: vec![ArtifactAction { tag: 10, action: "inspect".to_string() }],
            common_checks: Vec::new(),
        },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_or_else(|error| panic!("persistent runtime-view policy must compile: {error}"))
}

#[test]
fn input_out_point_index_retains_its_u32_type_through_verified_lowering() {
    let result = compile(OUT_POINT_INDEX_SOURCE);
    let call = result
        .verified_lowering_record
        .as_ref()
        .expect("verified lowering")
        .typed_semantics
        .entries
        .iter()
        .flat_map(|entry| &entry.blocks)
        .flat_map(|block| &block.operations)
        .find_map(|operation| operation.call.as_ref().filter(|call| call.target == "__ckb_input_out_point_index"));
    assert_eq!(call.expect("input OutPoint index runtime call").return_type, "u32");
}

#[test]
fn packed_record_hash_admits_widened_dynamic_unsigned_values() {
    let source = r#"module runtime_views::widened_record;
        private struct Filled has fixed, serializable { amount: u128, tick: u64, }

        pub action inspect(witness value: u64, witness tick: u64, witness expected: Hash) {
            let record = new Filled { amount: value as u128, tick: tick };
            require ckb::hash_data_packed(record) == expected;
        }"#;
    const TICK: u64 = 4130;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_with_executable_surface_policy(
            source,
            CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        for (value, high) in [(0, 0u64), (1, 0), (u64::MAX, 0), (u64::MAX, 1)] {
            let digest = blake2b_256([value.to_le_bytes(), high.to_le_bytes(), TICK.to_le_bytes()].concat());
            let payload = result.metadata.actions[0]
                .entry_witness_args(&[EntryWitnessArg::U64(value), EntryWitnessArg::U64(TICK), EntryWitnessArg::Hash(digest)])
                .unwrap();
            let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes();
            let execution = execute_cellscript_script(&result.artifact_bytes, &bounded_witness_fixture(witness));
            let expected = if high == 0 { 0 } else { cellscript::runtime_errors::CellScriptRuntimeError::AssertionFailed as i64 };
            assert_eq!(execution.exit_code, expected, "{diagnostics}, value {value}, expected high limb {high}");
        }
    }
}

#[test]
fn fixed_pair_and_packed_hashes_compose_in_one_verified_entry() {
    let source = r#"module runtime_views::pair_and_packed;
        private struct Pair has fixed, serializable { left: Hash, right: Hash, }

        pub action inspect(witness left: Hash, witness right: Hash, witness expected: Hash) {
            let actual = hash_pair(left, right);
            let packed = ckb::hash_data_packed(new Pair { left: left, right: right });
            require actual == expected;
            require packed == expected;
        }"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_with_executable_surface_policy(
            source,
            CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        let a = [0x68; 32];
        let b = [0x05; 32];
        assert_ne!(blake2b_256([a, b].concat()), blake2b_256([b, a].concat()));
        for (left, right, reverse_expected) in [(a, b, false), (b, a, false), (a, b, true)] {
            let preimage = if reverse_expected { [right, left] } else { [left, right] };
            let expected = blake2b_256(preimage.concat());
            let args = [EntryWitnessArg::Hash(left), EntryWitnessArg::Hash(right), EntryWitnessArg::Hash(expected)];
            let payload = result.metadata.actions[0].entry_witness_args(&args).unwrap();
            let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes();
            let execution = execute_cellscript_script(&result.artifact_bytes, &bounded_witness_fixture(witness));
            let exit = if reverse_expected { cellscript::runtime_errors::CellScriptRuntimeError::AssertionFailed as i64 } else { 0 };
            assert_eq!(execution.exit_code, exit, "{diagnostics}, reversed expected {reverse_expected}");
        }
    }
}

#[test]
fn rv64_usize_witness_and_helper_parameters_use_one_unsigned_word() {
    let source = r#"module runtime_views::index_witness;
        private fn checked_index(index: usize, mask: u64) -> u64 {
            return (index as u64) ^ mask;
        }
        pub action inspect(witness index: usize, witness mask: u64, witness expected: u64) {
            require checked_index(index, mask) == expected;
        }"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_with_executable_surface_policy(
            source,
            CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        compiled.validate().unwrap();
        let action = &compiled.metadata.actions[0];
        assert_eq!(action.params[0].ty, "usize");
        assert!(!action.params[0].schema_pointer_abi);
        assert!(!action.params[0].schema_length_abi);
        let mask = 0x2345_6801_0203_8110;
        for (index, expected) in [(0, mask), (3, 3 ^ mask), (u64::MAX, u64::MAX ^ mask), (3, 4 ^ mask)] {
            let args = [EntryWitnessArg::U64(index), EntryWitnessArg::U64(mask), EntryWitnessArg::U64(expected)];
            let payload = action.entry_witness_args(&args).unwrap();
            assert_eq!(&payload[8..], [index, mask, expected].map(u64::to_le_bytes).concat());
            let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes();
            let execution = execute_cellscript_script(&compiled.artifact_bytes, &bounded_witness_fixture(witness));
            let exit =
                if index ^ mask == expected { 0 } else { cellscript::runtime_errors::CellScriptRuntimeError::AssertionFailed as i64 };
            assert_eq!(execution.exit_code, exit, "{diagnostics}, index {index}, expected {expected}");
        }
    }
}

fn witness(result: &cellscript::CompileResult, expected_data_hash: [u8; 32]) -> Bytes {
    let payload = result.metadata.actions[0]
        .entry_witness_args(&[EntryWitnessArg::Hash(expected_data_hash)])
        .expect("encode expected CellDep data hash");
    packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()
}

fn dynamic_index_witness(result: &cellscript::CompileResult, source_index: u64, expected_data_hash: [u8; 32]) -> Bytes {
    let payload = result.metadata.actions[0]
        .entry_witness_args(&[EntryWitnessArg::U64(source_index), EntryWitnessArg::Hash(expected_data_hash)])
        .expect("encode dynamic source index and expected CellDep data hash");
    packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()
}

fn fixture(dep_data: Bytes, witness: Bytes) -> ckb_script_runner::CkbVmFixture {
    let mut fixture = build_simple_fixture(Bytes::default(), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.cell_deps.push(FixtureCell { capacity: 100_000_000_000, type_script: None, data: dep_data });
    fixture.witnesses = vec![witness];
    fixture.header_dao_fields = vec![[0; 32]];
    fixture.header_contexts =
        vec![FixtureHeaderContext { number: 100, timestamp: 1_700_000_000_123, epoch_number: 42, epoch_index: 3, epoch_length: 10 }];
    fixture
}

fn output_script_fixture() -> ckb_script_runner::CkbVmFixture {
    let mut fixture = build_simple_fixture(Bytes::from(vec![0x22; cellscript::CKB_SCRIPT_HASH_MAX_ARGS_BYTES]), 1, 2);
    fixture.inputs[0].capacity = 500_000_000_000;
    fixture.inputs[0].data = Bytes::from(vec![0x44; 17]);
    fixture.outputs[0] = FixtureCell {
        capacity: 200_000_000_000,
        type_script: Some(deterministic_always_success_script(Bytes::from(vec![0x33; 32]))),
        data: Bytes::from(vec![0x55; 257]),
    };
    fixture.outputs[1].capacity = 200_000_000_000;
    fixture.outputs[1].data = Bytes::from(vec![0x66; 513]);
    fixture
}

#[test]
fn complete_cell_count_preserves_global_group_and_legacy_unbounded_semantics() {
    for count in [3, 65] {
        let source = format!(
            r#"
module runtime_views::complete_count;
pub resource Token has store {{ amount: u64, }}
pub action inspect() -> u64 {{
    require ckb::cell_count(ckb::input::<Token>(55)) == {count};
    require ckb::cell_count(ckb::group_input::<Token>(55)) == 1;
    require ckb::cell_count(ckb::output::<Token>(55)) == 2;
    require ckb::cell_count(ckb::group_output::<Token>(55)) == 1;
    require !ckb::cell_has_type(ckb::input::<Token>(1));
    return 0;
}}
"#
        );
        let result = compile(&source);
        let mut fixture = build_simple_fixture(Bytes::new(), count, 2);
        fixture.current_type_script_input_indices = vec![0];
        fixture.outputs[0].type_script = Some(deterministic_always_success_script(Bytes::from_static(b"foreign")));
        let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
        assert_eq!(execution.exit_code, 0, "count={count}: {execution:?}");
    }
}

fn input_group_dep_witness_fixture() -> ckb_script_runner::CkbVmFixture {
    let mut fixture = build_simple_fixture(Bytes::from(vec![0x21; 32]), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.inputs[0].capacity = 300_000_000_000;
    fixture.inputs[0].data = Bytes::from(vec![0x31; 64]);
    fixture.outputs[0].capacity = 300_000_000_000;
    fixture.outputs[0].data = Bytes::from(vec![0x41; 64]);
    fixture.cell_deps.push(FixtureCell {
        capacity: 200_000_000_000,
        type_script: Some(deterministic_always_success_script(Bytes::from(vec![0x51; 32]))),
        data: Bytes::from(vec![0x61; 73]),
    });
    fixture.witnesses = vec![packed::WitnessArgs::new_builder()
        .lock(Some(Bytes::from(vec![0xa1; 32])).pack())
        .input_type(Some(Bytes::from(vec![0xb2; 32])).pack())
        .output_type(Some(Bytes::from(vec![0xc3; 32])).pack())
        .build()
        .as_bytes()];
    fixture
}

fn persistent_runtime_view_fixture() -> ckb_script_runner::CkbVmFixture {
    let mut fixture = input_group_dep_witness_fixture();
    fixture.inputs[0].data = Bytes::copy_from_slice(&7u64.to_le_bytes());
    fixture.outputs[0].data = Bytes::copy_from_slice(&7u64.to_le_bytes());
    fixture.header_dao_fields = vec![[0; 32]];
    fixture.header_contexts =
        vec![FixtureHeaderContext { number: 100, timestamp: 1_700_000_000_123, epoch_number: 42, epoch_index: 3, epoch_length: 10 }];
    fixture.witnesses = vec![packed::WitnessArgs::new_builder().build().as_bytes()];
    fixture
}

#[test]
fn mapped_required_variant_preserves_producer_failure_and_binds_once() {
    let source = r#"
module runtime_views::checked_variant;
error Read { Failed = 11, Missing = -128, WrongValue = 9, }
enum Reading { Missing, Found(u64), }
fn read(n: u64) -> Reading {
    require n != 0 else Read::Failed;
    if n == 1 { return Reading::Missing; }
    return Reading::Found(n);
}
pub action inspect() {
    require let Reading::Found(value) = read(2) else Read::Missing;
    require value == 2 else Read::WrongValue;
}
"#;
    let formatted = cellscript::fmt::format_source(source, CellScriptEdition::Edition2027, Default::default()).unwrap();
    assert!(formatted.contains("require let Reading::Found(value) = read(2) else Read::Missing;"), "{formatted}");
    let fixture = ckb_script_runner::build_dao_fixture(Bytes::new(), 123, 1, 1);
    for (value, expected) in [(0, 11), (1, -128), (2, 0), (3, 9)] {
        let program = formatted.replace("read(2)", &format!("read({value})"));
        let checked = compile(&program);
        checked.validate().unwrap();
        let run = execute_cellscript_script(&checked.artifact_bytes, &fixture);
        assert_eq!(run.exit_code, expected, "{value}: {run:?}");
    }
    let plain = compile(&source.replace("read(2) else Read::Missing", "read(1)"));
    assert_eq!(execute_cellscript_script(&plain.artifact_bytes, &fixture).exit_code, 5);
    let invalid = source.replace("else Read::Missing", "else Read::Unknown");
    let error = cellscript::compile(&invalid, CompileOptions::default()).unwrap_err();
    assert!(error.message.contains("unknown failure") && error.span.line > 0, "{error:?}");
}

#[test]
fn optional_dao_rate_preserves_64_bits_and_maps_only_absence() {
    let source = r#"
module runtime_views::option_rate;
error History { Missing = 2, Unexpected = 21, }
fn rate(input: u64) -> u64 {
    require let Option::Some(value) = dao::try_input_accumulated_rate(input) else History::Missing;
    return value;
}
pub action inspect() {
    require !ckb::input_has_header(source::input(0)) else History::Unexpected;
    require rate(source::group_input(0)) == 18364758544493064720 else History::Unexpected;
}
"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let options = CompileOptions {
            target: Some("riscv64-elf".into()),
            target_profile: Some("ckb".into()),
            diagnostics,
            ..Default::default()
        };
        for (input, expected) in [
            ("source::group_input(0)", 0),
            ("source::input(1)", 0),
            ("source::input(2)", 44),
            ("source::group_input(1)", 44),
            ("source::output(0)", 44),
        ] {
            let program = source.replace("rate(source::group_input(0))", &format!("rate({input})"));
            let result =
                compile_with_executable_surface_policy(&program, options.clone(), ExecutableSurfacePolicy::DenyFailClosed).unwrap();
            result.validate().unwrap();
            let elf = strip_vm_abi_trailer(&result.artifact_bytes);
            for (rate, present, want) in [(0xfedc_ba98_7654_3210, true, 0), (0, true, 21), (123, false, 2)] {
                let mut fixture = ckb_script_runner::build_dao_fixture(Bytes::new(), rate, 2, 1);
                fixture.header_dao_fields.insert(0, [17; 32]);
                fixture.current_type_script_input_indices = vec![1];
                let run = execute_cellscript_script_with_transaction_transform(elf, &fixture, |tx, _| {
                    let deps = if present { vec![tx.header_deps().get(1).unwrap()] } else { vec![] };
                    tx.as_advanced_builder().set_header_deps(deps).build()
                });
                assert_eq!(run.exit_code, if expected == 0 { want } else { expected }, "{input}: {run:?}");
            }
        }
        let err = cellscript::compile(&source.replace("rate(source::group_input(0))", "rate(0)"), options).unwrap_err();
        assert_eq!(err.code.as_deref(), Some("E1016"), "{err:?}");
    }
}

#[test]
fn optional_dao_rate_matches_directly_and_via_a_typed_input() {
    let source = r#"
module runtime_views::optional_match;
resource State has store { value: u64, }
pub action inspect() -> u64 {
    let selected = ckb::input::<State>(0);
    match dao::try_input_accumulated_rate(selected) {
        Option::Some(rate) => { if rate == 0 { 0 } else { 19 } },
        Option::None => { 2 },
    }
}
"#;
    let result = compile(source);
    result.validate().unwrap();
    for (value, exit) in [(0, 0), (123, 19)] {
        let fixture = ckb_script_runner::build_dao_fixture(Bytes::new(), value, 1, 1);
        assert_eq!(execute_cellscript_script(&result.artifact_bytes, &fixture).exit_code, exit);
    }
    assert!(
        cellscript::compile(&source.replace("ckb::input::<State>(0)", "ckb::output::<State>(0)"), CompileOptions::default()).is_err()
    );
}

#[test]
fn input_header_presence_distinguishes_missing_headers_from_invalid_coordinates() {
    let source = r#"
module runtime_views::header_presence;
error History { Missing = 2, WrongHeader = 18, }
fn present(input: u64) -> bool { return ckb::input_has_header(input); }
pub action inspect() {
    require !present(source::input(0)) else History::WrongHeader;
    require present(source::group_input(0)) else History::Missing;
    require dao::input_accumulated_rate(source::group_input(0)) == 123;
}
"#;
    let mut fixture = ckb_script_runner::build_dao_fixture(Bytes::new(), 123, 2, 1);
    fixture.header_dao_fields.insert(0, [17; 32]);
    fixture.current_type_script_input_indices = vec![1];
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let options = CompileOptions {
            target: Some("riscv64-elf".into()),
            target_profile: Some("ckb".into()),
            diagnostics,
            ..Default::default()
        };
        let checked =
            compile_with_executable_surface_policy(source, options.clone(), ExecutableSurfacePolicy::DenyFailClosed).unwrap();
        checked.validate().unwrap();
        assert!(checked
            .metadata
            .runtime
            .ckb_runtime_accesses
            .iter()
            .any(|a| a.operation == "input-has-header" && a.syscall == "LOAD_HEADER"));
        let elf = strip_vm_abi_trailer(&checked.artifact_bytes);
        for (indices, expected) in [(vec![1], 0), (vec![], 2), (vec![0], 18), (vec![0, 1], 18)] {
            let run = execute_cellscript_script_with_transaction_transform(elf, &fixture, |tx, _| {
                let deps = indices.iter().map(|&i| tx.header_deps().get(i).unwrap()).collect();
                tx.as_advanced_builder().set_header_deps(deps).build()
            });
            assert_eq!(run.exit_code, expected, "{indices:?}: {run:?}");
        }
        for invalid in ["source::input(2)", "source::group_input(1)", "source::output(0)"] {
            let program = source.replace("!present(source::input(0))", &format!("!present({invalid})"));
            let result = cellscript::compile(&program, options.clone()).unwrap();
            let run = execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(run.exit_code, 44, "{invalid}: {run:?}");
        }
        let forged = source.replace("source::input(0)", "0");
        let err = cellscript::compile(&forged, options).unwrap_err();
        assert_eq!(err.code.as_deref(), Some("E1016"), "{err:?}");
    }
}

#[test]
fn input_header_presence_accepts_typed_inputs_and_short_circuits_the_rate_read() {
    let source = r#"
module runtime_views::typed_history;
error History { WrongRate = 19, }
resource State has store { value: u64, }
pub action inspect() {
    let selected = ckb::input::<State>(0);
    require !ckb::input_has_header(selected) || dao::input_accumulated_rate(selected) == 123
        else History::WrongRate;
}
"#;
    let checked = compile(source);
    checked.validate().unwrap();
    let fixture = ckb_script_runner::build_dao_fixture(Bytes::new(), 124, 1, 1);
    let run = execute_cellscript_script(&checked.artifact_bytes, &fixture);
    assert_eq!(run.exit_code, 19, "{run:?}");
    let missing = execute_cellscript_script_with_transaction_transform(&checked.artifact_bytes, &fixture, |tx, _| {
        tx.as_advanced_builder().set_header_deps(Vec::new()).build()
    });
    assert_eq!(missing.exit_code, 0, "{missing:?}");
    let wrong = source.replace("ckb::input::<State>(0)", "ckb::output::<State>(0)");
    let err = cellscript::compile(&wrong, Default::default()).unwrap_err();
    assert!(err.message.contains("input_has_header") && err.span.line > 0, "{err:?}");
}

#[test]
fn typed_header_hash_uses_the_complete_selected_packed_header() {
    let result = compile(
        r#"
module runtime_views::header_digest;
pub action inspect(witness index: u64, witness expected: Hash) -> u64 {
    let header = ckb::header_dep(index);
    require header.hash == expected;
    return 0;
}
"#,
    );
    assert!(result.metadata.runtime.ckb_runtime_accesses.iter().any(|access| {
        access.operation == "header-dep-hash"
            && access.syscall == "LOAD_HEADER"
            && access.source == "HeaderDep"
            && access.provenance.range.length.value == Some(208)
    }));
    let mut fixture = build_simple_fixture(Bytes::new(), 1, 1);
    fixture.header_dao_fields = vec![[0x12; 32], [0x34; 32]];
    let expected = ckb_testtool::ckb_types::core::HeaderBuilder::default()
        .number(0u64)
        .dao([0x34u8; 32].pack())
        .build()
        .data()
        .calc_header_hash()
        .unpack();
    for (index, exit_code) in [(1, 0), (0, 5), (2, 45)] {
        fixture.witnesses = vec![dynamic_index_witness(&result, index, expected)];
        let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
        assert_eq!(execution.exit_code, exit_code, "header index {index}: {execution:?}");
    }
}

#[test]
fn cell_creation_header_hash_binds_input_group_and_dependency_to_exact_packed_headers() {
    use ckb_testtool::{
        builtin::ALWAYS_SUCCESS,
        ckb_types::core::{EpochNumberWithFraction, HeaderBuilder, ScriptHashType, TransactionBuilder},
        context::Context,
    };

    let result = compile(
        r#"
module runtime_views::creation_header;
pub resource Token has store { amount: u64, }
pub action inspect() -> u64 {
    let input = ckb::input::<Token>(1);
    let group = ckb::group_input::<Token>(0);
    let dep = ckb::cell_dep(0);
    let input_header = ckb::header_dep(0);
    let dep_header = ckb::header_dep(1);
    require input.creation_header_hash == input_header.hash;
    require group.creation_header_hash == input_header.hash;
    require dep.creation_header_hash == dep_header.hash;
    return 0;
}
"#,
    );
    let accesses = result
        .metadata
        .runtime
        .ckb_runtime_accesses
        .iter()
        .filter(|access| access.operation == "cell-creation-header-hash")
        .collect::<Vec<_>>();
    assert_eq!(accesses.len(), 3);
    for source in ["Input", "GroupInput", "CellDep"] {
        assert!(accesses
            .iter()
            .any(|access| access.provenance.source.resolved_source == source && access.provenance.range.length.value == Some(208)));
    }
    let mut context = Context::default();
    let code = context.deploy_cell(Bytes::copy_from_slice(strip_vm_abi_trailer(&result.artifact_bytes)));
    let success = context.deploy_cell(ALWAYS_SUCCESS.clone());
    let lock = context.build_script(&success, Bytes::new()).unwrap();
    let script = context.build_script_with_hash_type(&code, ScriptHashType::Data2, Bytes::new()).unwrap();
    let capacity = 100_000_000_000u64;
    let plain = packed::CellOutput::new_builder().capacity(capacity).lock(lock).build();
    let typed = plain.clone().as_builder().type_(Some(script).pack()).build();
    let unrelated = context.create_cell(plain.clone(), Bytes::new());
    let input = context.create_cell(typed.clone(), Bytes::new());
    let dep = context.create_cell(plain, Bytes::new());
    let header = |number, timestamp| {
        HeaderBuilder::default().number(number).timestamp(timestamp).epoch(EpochNumberWithFraction::new(1, 0, 10)).build()
    };
    let a = header(90u64, 1_700_000_000_000u64);
    let b = header(91u64, 1_700_000_000_001u64);
    context.insert_header(a.clone());
    context.insert_header(b.clone());
    context.link_cell_with_block(input.clone(), a.hash(), 0);
    context.link_cell_with_block(unrelated.clone(), b.hash(), 0);
    context.link_cell_with_block(dep.clone(), b.hash(), 1);
    let fixture = |headers: Vec<packed::Byte32>| {
        TransactionBuilder::default()
            .inputs([unrelated.clone(), input.clone()].map(|point| packed::CellInput::new_builder().previous_output(point).build()))
            .output(typed.clone())
            .output_data(Bytes::new().pack())
            .cell_dep(packed::CellDep::new_builder().out_point(dep.clone()).build())
            .header_deps(headers)
            .build()
    };
    let valid = context.complete_tx(fixture(vec![a.hash(), b.hash()]));
    context.verify_tx(&valid, 10_000_000).unwrap();
    for (headers, code) in [(vec![b.hash(), a.hash()], 5), (vec![b.hash()], 45)] {
        let transaction = context.complete_tx(fixture(headers));
        let rejected = format!("{:?}", context.verify_tx(&transaction, 10_000_000).unwrap_err());
        assert!(rejected.contains(&format!("error code {code}")) || rejected.contains(&format!("error code: {code}")), "{rejected}");
    }
}

#[test]
fn fixed_cell_dep_data_reads_the_selected_dependency_and_exact_layout() {
    let result = compile(
        r#"
module runtime_views::dependency_data;
pub struct Sample has fixed, serializable { height: u64, price: u128, }
pub resource Checkpoint has store { revision: u64, samples: [Sample; 2], }
pub action inspect(witness dep_index: u64) -> u64 {
    let data = ckb::cell_dep_data::<Checkpoint>(dep_index);
    let alias = data;
    require alias.revision == 9;
    let samples = alias.samples;
    let head = samples[1];
    let expected_price: u128 = 18446744073709551623;
    require head.height == 101;
    require head.price == expected_price;
    return 0;
}
"#,
    );
    let accesses = result
        .metadata
        .runtime
        .ckb_runtime_accesses
        .iter()
        .filter(|access| access.operation == "typed-cell-dep-data")
        .collect::<Vec<_>>();
    assert_eq!(accesses.len(), 2);
    assert!(accesses
        .iter()
        .all(|access| access.provenance.source.resolved_source == "CellDep" && access.provenance.range.length.value == Some(56)));
    let mut bytes = 9u64.to_le_bytes().to_vec();
    for (height, price) in [(100u64, 7u128), (101, 18446744073709551623)] {
        bytes.extend(height.to_le_bytes());
        bytes.extend(price.to_le_bytes());
    }
    let width = bytes.len();
    let run = |value: Vec<u8>, index| {
        let witness = result.metadata.actions[0].entry_witness_args(&[EntryWitnessArg::U64(index)]).unwrap();
        let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(witness)).pack()).build().as_bytes();
        let mut fixture = fixture(Bytes::from(vec![0; width]), witness);
        fixture.cell_deps.push(FixtureCell { capacity: 100_000_000_000, type_script: None, data: Bytes::from(value) });
        execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture)
    };
    let accepted = run(bytes.clone(), 1);
    assert_eq!(accepted.exit_code, 0, "{accepted:?}");
    let mut excess = bytes.clone();
    excess.push(0);
    for (data, index) in [(bytes.clone(), 0), (bytes[..55].to_vec(), 1), (excess, 1), (bytes, u64::from(u32::MAX) + 1)] {
        assert_ne!(run(data, index).exit_code, 0);
    }
}

#[test]
fn fixed_named_cell_fields_match_single_element_arrays_in_all_transaction_views() {
    let source = r#"
module runtime_views::fixed_record_fields;
pub struct Tag has fixed, serializable { revision: u8, }
pub struct Sample has fixed, serializable { height: u64, price: u128, }
pub resource Checkpoint has store { prefix: u8, tag: Tag, sample: Sample, suffix: u8, }
pub fn read_price(sample: Sample) -> u128 {
    if sample.height != 101 {
        return 0;
    }
    return sample.price;
}
pub action inspect(witness dep_index: u64) -> u64 {
    let tag = ckb::input::<Checkpoint>(0).data.tag;
    let head = ckb::cell_dep_data::<Checkpoint>(dep_index).sample;
    let tail = ckb::output::<Checkpoint>(0).data.sample;
    let expected_head: u128 = 18446744073709551623;
    let expected_tail: u128 = 18446744073709551624;
    require tag.revision == 9;
    require read_price(head) == expected_head;
    require read_price(tail) == expected_tail;
    return 0;
}
"#;
    let array_source = source
        .replace("tag: Tag, sample: Sample", "tag: [Tag; 1], sample: [Sample; 1]")
        .replace(".data.tag;", ".data.tag[0];")
        .replace(".sample;", ".sample[0];");
    let sample = |price: u128| [101u64.to_le_bytes().as_slice(), price.to_le_bytes().as_slice()].concat();
    let input = [b"\x12\x09".as_slice(), &sample(1), b"\x34".as_slice()].concat();
    let dep = [b"\x12\x03".as_slice(), &sample(18446744073709551623), b"\x34".as_slice()].concat();
    let output = [b"\x12\x02".as_slice(), &sample(18446744073709551624), b"\x34".as_slice()].concat();
    for implementation in [source, &array_source] {
        let result = compile(implementation);
        let contracts = cellscript::fixed_cell_builder::fixed_cell_contracts(&result.metadata).unwrap();
        let contract = &contracts["Checkpoint"];
        assert_eq!(contract.encoded_bytes, 27);
        assert_eq!(contract.fields.iter().map(|field| field.width).collect::<Vec<_>>(), [1, 1, 24, 1]);
        let fields =
            [("prefix".into(), &dep[..1]), ("tag".into(), &dep[1..2]), ("sample".into(), &dep[2..26]), ("suffix".into(), &dep[26..])]
                .into_iter()
                .collect();
        assert_eq!(cellscript::fixed_cell_builder::encode_fixed_cell_data(&result.metadata, "Checkpoint", &fields).unwrap(), dep);
        assert_eq!(contract.decode_fields(&dep).unwrap()["sample"], &dep[2..26]);

        let witness = result.metadata.actions[0].entry_witness_args(&[EntryWitnessArg::U64(0)]).unwrap();
        let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(witness)).pack()).build().as_bytes();
        let run = |input: &[u8], dep: &[u8], output: &[u8]| {
            let mut fixture = fixture(Bytes::copy_from_slice(dep), witness.clone());
            fixture.inputs[0].data = Bytes::copy_from_slice(input);
            fixture.outputs[0].data = Bytes::copy_from_slice(output);
            execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &fixture).exit_code
        };
        assert_eq!(run(&input, &dep, &output), 0);
        assert_ne!(run(&input, &output, &dep), 0);
        assert_ne!(run(&input, &dep[..26], &output), 0);
        assert_ne!(run(&input[..26], &dep, &output), 0);
        assert_ne!(run(&input, &dep, &output[..26]), 0);
    }
}

#[test]
fn fixed_cell_dep_data_rejects_non_cell_and_oversize_schemas_even_without_reads() {
    let program = |declaration: &str| {
        format!("module dep_data_schema;\n{declaration}\npub action inspect() {{ let data = ckb::cell_dep_data::<Token>(0); }}")
    };
    let wrong_kind = compile_failure(&program("struct Token has fixed, serializable { amount: u64, }"));
    assert!(wrong_kind.to_string().contains("is not a cell-backed"));
    let large = compile_failure(&program("resource Token has store { a: [u8; 256], b: [u8; 256], c: u8, }"));
    assert!(large.to_string().contains("fixed 1–512 byte Cell schema"));
    let records_over_limit = compile_failure(&program(
        "struct Part has fixed, serializable { bytes: [u8; 256], }\nresource Token has store { first: Part, second: Part, tail: u8, }",
    ));
    assert!(records_over_limit.to_string().contains("fixed 1–512 byte Cell schema"));
}

#[test]
fn typed_cell_input_and_header_views_execute_and_fail_closed() {
    let result = compile(SOURCE);
    let dep_data = Bytes::from_static(b"cellscript-0.30-runtime-view");
    let expected_hash = blake2b_256(&dep_data);

    let valid = fixture(dep_data.clone(), witness(&result, expected_hash));
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &valid);
    assert_eq!(execution.exit_code, 0, "all typed runtime-view fields must match: {:?}", execution.captured_debug);
    assert!(result.metadata.runtime.ckb_runtime_features.contains(&"ckb-epoch-checked-arithmetic".to_string()));
    assert!(result.metadata.runtime.ckb_runtime_features.contains(&"ckb-header-full-decode".to_string()));
    assert!(result.metadata.runtime.ckb_runtime_features.contains(&"ckb-header-block-number".to_string()));
    assert!(result.metadata.runtime.ckb_runtime_features.contains(&"ckb-header-timestamp-millis".to_string()));
    assert!(result.metadata.runtime.ckb_runtime_features.contains(&"ckb-transaction-hash".to_string()));
    assert!(result.metadata.runtime.ckb_runtime_accesses.iter().any(|access| {
        access.syscall == "LOAD_HEADER" && access.source == "HeaderDep" && access.operation == "header-dep-timestamp-millis"
    }));
    assert!(result.metadata.runtime.ckb_runtime_accesses.iter().any(|access| {
        access.syscall == "LOAD_TX_HASH"
            && access.source == "Transaction"
            && access.operation == "transaction-hash"
            && access.provenance.range.kind == "fixed-width"
            && access.provenance.range.length.value == Some(32)
    }));

    let mut wrong_hash = expected_hash;
    wrong_hash[0] ^= 0xff;
    let invalid = fixture(dep_data.clone(), witness(&result, wrong_hash));
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &invalid);
    assert_ne!(execution.exit_code, 0, "a substituted CellDep data hash must reject");

    let missing_header_result = compile(&SOURCE.replace("ckb::header_dep(0)", "ckb::header_dep(1)"));
    let missing_header = fixture(dep_data, witness(&missing_header_result, expected_hash));
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&missing_header_result.artifact_bytes), &missing_header);
    assert_eq!(execution.exit_code, 45, "a one-past-last HeaderDep must use the stable header-dep-missing error");

    let malformed_since_result =
        compile(&SOURCE.replace("ckb::since_absolute_epoch(42, 3, 10)", "ckb::since_absolute_epoch(42, 0, 0)"));
    let malformed_since =
        fixture(Bytes::from_static(b"cellscript-0.30-runtime-view"), witness(&malformed_since_result, expected_hash));
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&malformed_since_result.artifact_bytes), &malformed_since);
    assert_eq!(execution.exit_code, 37, "a zero-length epoch fraction must use ckb-since-malformed");

    for source in [
        SOURCE.replace("ckb::since_absolute_block(123)", "ckb::since_absolute_block(72057594037927936)"),
        SOURCE.replace("ckb::since_absolute_timestamp(1700000000)", "ckb::since_absolute_timestamp(18446744073709552)"),
        SOURCE.replace("ckb::since_from_raw_checked(2305854004380303402)", "ckb::since_from_raw_checked(72057594037927936)"),
        SOURCE.replace("ckb::since_from_raw_checked(2305854004380303402)", "ckb::since_from_raw_checked(6917529027641081856)"),
        SOURCE.replace("ckb::since_from_raw_checked(2305854004380303402)", "ckb::since_from_raw_checked(2305844108742098986)"),
        SOURCE.replace("ckb::since_from_raw_checked(2305854004380303402)", "ckb::since_from_raw_checked(4630132762501097456)"),
        SOURCE.replace(
            "require ckb::since_as_absolute_epoch(decoded_epoch) == earlier;",
            "require ckb::since_to_raw(ckb::since_as_relative_epoch(decoded_epoch)) >= 0;",
        ),
    ] {
        let result = compile(&source);
        let invalid = fixture(Bytes::from_static(b"cellscript-0.30-runtime-view"), witness(&result, expected_hash));
        let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &invalid);
        assert_eq!(execution.exit_code, 37, "malformed or mismatched typed Since values must fail closed");
    }

    for source in [
        SOURCE.replace("ckb::epoch_duration(5)", "ckb::epoch_duration(16777216)"),
        SOURCE.replace(
            "let epoch_after = ckb::epoch_add(header.epoch_number, five_epochs);",
            "let epoch_after = ckb::epoch_add(header.epoch_number, ckb::epoch_duration(16777215));",
        ),
        SOURCE.replace(
            "let epoch_before = ckb::epoch_sub(header.epoch_number, five_epochs);",
            "let epoch_before = ckb::epoch_sub(header.epoch_number, ckb::epoch_duration(43));",
        ),
    ] {
        let result = compile(&source);
        let invalid = fixture(Bytes::from_static(b"cellscript-0.30-runtime-view"), witness(&result, expected_hash));
        let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &invalid);
        assert_eq!(execution.exit_code, 20, "invalid EpochDuration arithmetic must use numeric-or-discriminant-invalid");
    }
}

#[test]
fn fixed_transaction_header_temporal_view_resource_profile_is_exact_and_bounded() {
    let result = compile(SOURCE);
    let dep_data = Bytes::from_static(b"cellscript-0.30-runtime-view");
    let expected_hash = blake2b_256(&dep_data);
    let valid = fixture(dep_data, witness(&result, expected_hash));
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &valid);
    assert_eq!(execution.exit_code, 0, "resource profile failed: {:?}", execution.captured_debug);
    let max_stack_frame_bytes =
        result.verified_lowering_record.as_ref().unwrap().entries.iter().map(|entry| entry.frame_size_bytes).max().unwrap();
    let actual = serde_json::json!({
        "cycles": execution.cycles,
        "elf_bytes": strip_vm_abi_trailer(&result.artifact_bytes).len(),
        "max_stack_frame_bytes": max_stack_frame_bytes,
        "witness_bytes": execution.witness_bytes,
        "transaction_bytes": execution.transaction_bytes,
        "dependency_bytes": execution.dependency_bytes,
    });
    let manifest: serde_json::Value = serde_json::from_str(include_str!("fixtures/runtime_view_resource_budgets.json")).unwrap();
    let profile = &manifest["profiles"][0];
    record_runtime_profile(profile, &actual, None);
    assert_eq!(actual, profile["measured"], "recorded runtime-view resource measurement is stale: {actual}");
    for field in ["cycles", "elf_bytes", "max_stack_frame_bytes", "witness_bytes", "transaction_bytes", "dependency_bytes"] {
        assert!(actual[field].as_u64().unwrap() <= profile["budgets"][field].as_u64().unwrap(), "{field} exceeded budget");
    }
}

#[test]
fn dynamic_source_indexes_execute_and_emit_checked_provenance() {
    let result = compile(DYNAMIC_INDEX_SOURCE);
    let dep_data = Bytes::from_static(b"cellscript-0.30-dynamic-index");
    let expected_hash = blake2b_256(&dep_data);

    let valid = fixture(dep_data.clone(), dynamic_index_witness(&result, 0, expected_hash));
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &valid);
    assert_eq!(execution.exit_code, 0, "dynamic index zero must select the first Input, CellDep, and Witness");

    let dynamic_accesses = result
        .metadata
        .runtime
        .ckb_runtime_accesses
        .iter()
        .filter(|access| access.provenance.index.kind == "dynamic")
        .collect::<Vec<_>>();
    assert!(!dynamic_accesses.is_empty(), "runtime metadata must preserve dynamic source-index provenance");
    for access in &dynamic_accesses {
        let feature = format!("{}:{}#$source_index", access.operation, access.source);
        assert!(result.metadata.runtime.proof_plan.iter().any(|plan| plan.feature == feature), "{feature}");
    }
    assert!(dynamic_accesses.iter().all(|access| {
        access.provenance.contract == cellscript::CKB_RUNTIME_ACCESS_PROVENANCE_CONTRACT
            && access.provenance.index.binding.as_deref() == Some("source_index")
            && access.provenance.index.max_inclusive == Some(u64::from(u32::MAX))
            && access.provenance.index.value.is_none()
    }));
    assert!(dynamic_accesses.iter().any(|access| {
        access.operation == "cell-data-hash-field"
            && access.provenance.source.resolved_source == "CellDep"
            && access.provenance.source.origin == "inherited-source-view"
            && access.provenance.range.kind == "fixed-width"
            && access.provenance.range.length.value == Some(32)
    }));
    assert!(result.metadata.runtime.transaction_view_handles.iter().any(|handle| {
        handle.handle_type == "InputView<Token>"
            && handle.provenance.index.kind == "dynamic"
            && handle.provenance.index.binding.as_deref() == Some("source_index")
    }));

    let record = serde_json::to_value(dynamic_accesses[0]).unwrap();
    assert!(record.get("index").is_none());
    assert!(record["provenance"]["index"].get("value").is_none());
    let mut duplicate = record.clone();
    duplicate["index"] = serde_json::json!(0);
    assert!(serde_json::from_value::<cellscript::CkbRuntimeAccessMetadata>(duplicate).is_err());
    let mut missing = record;
    missing["provenance"].as_object_mut().unwrap().remove("index");
    assert!(serde_json::from_value::<cellscript::CkbRuntimeAccessMetadata>(missing).is_err());

    let invalid = fixture(dep_data, dynamic_index_witness(&result, u64::from(u32::MAX) + 1, expected_hash));
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &invalid);
    assert_eq!(execution.exit_code, 44, "a dynamic source index outside the packed 32-bit view domain must fail closed");

    let mut tampered = result.metadata.clone();
    let access = tampered
        .runtime
        .ckb_runtime_accesses
        .iter_mut()
        .find(|access| access.provenance.index.kind == "dynamic")
        .expect("dynamic runtime access");
    access.provenance.index.max_inclusive = Some(u64::from(u32::MAX) - 1);
    let error = cellscript::validate_compile_metadata(&tampered, result.artifact_format)
        .expect_err("a narrowed source-view index contract must not validate");
    assert!(error.message.contains("32-bit source-view index"), "unexpected validation error: {error}");
}

#[test]
fn output_group_output_and_maximum_script_views_execute_and_fail_closed() {
    let result = compile(OUTPUT_SCRIPT_SOURCE);
    let valid = output_script_fixture();
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &valid);
    assert_eq!(execution.exit_code, 0, "Output/GroupOutput and maximum Script fields must execute: {:?}", execution.captured_debug);
    for (handle_type, source) in [("OutputView<Token>", "Output"), ("OutputView<Token>", "GroupOutput")] {
        assert!(result.metadata.runtime.transaction_view_handles.iter().any(|handle| {
            handle.handle_type == handle_type
                && handle.source == source
                && handle.provenance.source.resolved_source == source
                && handle.provenance.index.kind == "static"
        }));
    }
    assert!(result.metadata.runtime.transaction_view_handles.iter().filter(|handle| handle.handle_type == "ScriptView").count() >= 4);

    for source in [
        OUTPUT_SCRIPT_SOURCE.replace("ckb::output::<Token>(0)", "ckb::output::<Token>(2)"),
        OUTPUT_SCRIPT_SOURCE.replace("ckb::group_output::<Token>(0)", "ckb::group_output::<Token>(1)"),
    ] {
        let missing = compile(&source);
        let execution = execute_cellscript_script(strip_vm_abi_trailer(&missing.artifact_bytes), &valid);
        assert_eq!(execution.exit_code, 44, "a one-past-last Output view must fail with ckb-source-view-invalid");
    }

    let invalid = compile_failure(&OUTPUT_SCRIPT_SOURCE.replace("ckb::output::<Token>(0)", "ckb::input::<Token>(0)"));
    assert!(invalid.message.contains("output_index"), "unexpected invalid-view diagnostic: {invalid}");
}

#[test]
fn output_group_output_and_maximum_script_view_resource_profile_is_exact_and_bounded() {
    let result = compile(OUTPUT_SCRIPT_SOURCE);
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &output_script_fixture());
    assert_eq!(execution.exit_code, 0, "resource profile failed: {:?}", execution.captured_debug);
    let max_stack_frame_bytes =
        result.verified_lowering_record.as_ref().unwrap().entries.iter().map(|entry| entry.frame_size_bytes).max().unwrap();
    let actual = serde_json::json!({
        "cycles": execution.cycles,
        "elf_bytes": strip_vm_abi_trailer(&result.artifact_bytes).len(),
        "max_stack_frame_bytes": max_stack_frame_bytes,
        "witness_bytes": execution.witness_bytes,
        "transaction_bytes": execution.transaction_bytes,
        "dependency_bytes": execution.dependency_bytes,
    });
    let identities = serde_json::json!({
        "artifact_hash": format!("0x{}", result.metadata.artifact_hash.as_deref().unwrap()),
        "lowering_record_hash": format!("0x{}", result.metadata.verified_artifact.lowering_record_hash.as_deref().unwrap()),
        "source_map_hash": format!("0x{}", result.metadata.verified_artifact.source_map_hash.as_deref().unwrap()),
        "verified_bundle_id": format!("0x{}", result.metadata.verified_artifact.verified_bundle_id.as_deref().unwrap()),
        "raw_transaction_hash": execution.raw_transaction_hash,
        "serialized_transaction_hash": execution.serialized_transaction_hash,
    });
    let manifest: serde_json::Value = serde_json::from_str(include_str!("fixtures/runtime_view_resource_budgets.json")).unwrap();
    let profile = manifest["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["id"] == "output-group-output-maximum-script-view")
        .expect("output/Script resource profile");
    record_runtime_profile(profile, &actual, Some(&identities));
    assert_eq!(actual, profile["measured"], "recorded runtime-view resource measurement is stale: {actual}");
    assert_eq!(identities, profile["identities"], "recorded runtime-view identities are stale: {identities}");
    for field in ["cycles", "elf_bytes", "max_stack_frame_bytes", "witness_bytes", "transaction_bytes", "dependency_bytes"] {
        assert!(actual[field].as_u64().unwrap() <= profile["budgets"][field].as_u64().unwrap(), "{field} exceeded budget");
    }
}

#[test]
fn input_group_input_cell_dep_and_witness_view_resource_profile_is_exact_and_bounded() {
    let result = compile(INPUT_GROUP_DEP_WITNESS_SOURCE);
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &input_group_dep_witness_fixture());
    assert_eq!(execution.exit_code, 0, "resource profile failed: {:?}", execution.captured_debug);
    let max_stack_frame_bytes =
        result.verified_lowering_record.as_ref().unwrap().entries.iter().map(|entry| entry.frame_size_bytes).max().unwrap();
    let actual = serde_json::json!({
        "cycles": execution.cycles,
        "elf_bytes": strip_vm_abi_trailer(&result.artifact_bytes).len(),
        "max_stack_frame_bytes": max_stack_frame_bytes,
        "witness_bytes": execution.witness_bytes,
        "transaction_bytes": execution.transaction_bytes,
        "dependency_bytes": execution.dependency_bytes,
    });
    let identities = serde_json::json!({
        "artifact_hash": format!("0x{}", result.metadata.artifact_hash.as_deref().unwrap()),
        "lowering_record_hash": format!("0x{}", result.metadata.verified_artifact.lowering_record_hash.as_deref().unwrap()),
        "source_map_hash": format!("0x{}", result.metadata.verified_artifact.source_map_hash.as_deref().unwrap()),
        "verified_bundle_id": format!("0x{}", result.metadata.verified_artifact.verified_bundle_id.as_deref().unwrap()),
        "raw_transaction_hash": execution.raw_transaction_hash,
        "serialized_transaction_hash": execution.serialized_transaction_hash,
    });
    let manifest: serde_json::Value = serde_json::from_str(include_str!("fixtures/runtime_view_resource_budgets.json")).unwrap();
    let profile = manifest["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["id"] == "input-group-input-cell-dep-witness-view")
        .expect("Input/GroupInput/CellDep/WitnessArgs resource profile");
    record_runtime_profile(profile, &actual, Some(&identities));
    assert_eq!(actual, profile["measured"], "recorded runtime-view resource measurement is stale: {actual}");
    assert_eq!(identities, profile["identities"], "recorded runtime-view identities are stale: {identities}");
    for field in ["cycles", "elf_bytes", "max_stack_frame_bytes", "witness_bytes", "transaction_bytes", "dependency_bytes"] {
        assert!(actual[field].as_u64().unwrap() <= profile["budgets"][field].as_u64().unwrap(), "{field} exceeded budget");
    }
}

#[test]
fn persistent_policy_and_generated_builder_cover_complete_runtime_view_profile() {
    let result = compile_persistent_runtime_view_policy();
    let metadata = result.metadata.clone();
    let execution = execute_cellscript_script_with_transaction_transform(
        strip_vm_abi_trailer(&result.artifact_bytes),
        &persistent_runtime_view_fixture(),
        move |transaction, type_script| {
            let selected = encode_policy_action_record(
                &metadata,
                &type_script.calc_script_hash().unpack(),
                "inspect",
                &[EntryWitnessArg::U64(73), EntryWitnessArg::Address(deterministic_always_success_lock_hash())],
            )
            .expect("generated persistent-policy action record");
            let bundle = encode_policy_witness_bundle(&[PolicyWitnessRecord {
                role: PolicyScriptRole::Type,
                script_hash: selected.script_hash,
                tag: selected.tag,
                args: selected.args,
            }])
            .expect("persistent runtime-view policy witness bundle");
            let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(bundle)).pack()).build();
            let mut witnesses = transaction.witnesses().into_iter().collect::<Vec<_>>();
            witnesses[0] = witness.as_bytes().pack();
            transaction.as_advanced_builder().set_witnesses(witnesses).build()
        },
    );
    assert_eq!(execution.exit_code, 0, "persistent runtime-view profile failed: {:?}", execution.captured_debug);
    let max_stack_frame_bytes =
        result.verified_lowering_record.as_ref().unwrap().entries.iter().map(|entry| entry.frame_size_bytes).max().unwrap();
    let actual = serde_json::json!({
        "cycles": execution.cycles,
        "elf_bytes": strip_vm_abi_trailer(&result.artifact_bytes).len(),
        "max_stack_frame_bytes": max_stack_frame_bytes,
        "witness_bytes": execution.witness_bytes,
        "transaction_bytes": execution.transaction_bytes,
        "dependency_bytes": execution.dependency_bytes,
    });
    let identities = serde_json::json!({
        "artifact_hash": format!("0x{}", result.metadata.artifact_hash.as_deref().unwrap()),
        "lowering_record_hash": format!("0x{}", result.metadata.verified_artifact.lowering_record_hash.as_deref().unwrap()),
        "source_map_hash": format!("0x{}", result.metadata.verified_artifact.source_map_hash.as_deref().unwrap()),
        "verified_bundle_id": format!("0x{}", result.metadata.verified_artifact.verified_bundle_id.as_deref().unwrap()),
        "raw_transaction_hash": execution.raw_transaction_hash,
        "serialized_transaction_hash": execution.serialized_transaction_hash,
    });
    let manifest: serde_json::Value = serde_json::from_str(include_str!("fixtures/runtime_view_resource_budgets.json")).unwrap();
    let profile = manifest["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["id"] == "persistent-policy-complete-runtime-view")
        .expect("persistent-policy complete runtime-view resource profile");
    record_runtime_profile(profile, &actual, Some(&identities));
    assert_eq!(actual, profile["measured"], "recorded persistent runtime-view measurement is stale: {actual}");
    assert_eq!(identities, profile["identities"], "recorded persistent runtime-view identities are stale: {identities}");
    for field in ["cycles", "elf_bytes", "max_stack_frame_bytes", "witness_bytes", "transaction_bytes", "dependency_bytes"] {
        assert!(actual[field].as_u64().unwrap() <= profile["budgets"][field].as_u64().unwrap(), "{field} exceeded budget");
    }
}

fn byte_string_literal(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("\\x{byte:02x}")).collect()
}

fn bounded_witness_fixture(witness: Bytes) -> ckb_script_runner::CkbVmFixture {
    let mut fixture = build_simple_fixture(Bytes::default(), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.witnesses = vec![witness];
    fixture
}

fn bounded_read_source(raw: &[u8], lock: &[u8], entry: &[u8], output_type: &[u8]) -> String {
    let entry_u32 = u32::from_le_bytes(entry[501..505].try_into().expect("entry u32 bytes"));
    let output_u64 = u64::from_le_bytes(output_type[777..785].try_into().expect("output u64 bytes"));
    format!(
        r#"module runtime_views::bounded_witness;

pub action inspect() -> u64 {{

        let witness_args = witness::args(0);
        let raw = witness::bounded_raw(witness_args, 4096);
        let lock = witness::bounded_lock(witness_args, 700);
        let entry = witness::bounded_entry(witness_args, 900);
        let output_type = witness::bounded_output_type(witness_args, 1024);
        require raw.size == {raw_size};
        require lock.size == 700;
        require entry.size == 900;
        require output_type.size == 1024;
        require witness::byte(lock, 0) == {lock_first};
        require witness::byte(lock, 699) == {lock_last};
        require witness::u32_le(entry, 501) == {entry_u32};
        require witness::u64_le(output_type, 777) == {output_u64};
        require witness::bytes32(raw, 16) == b"{raw_bytes}";
        require witness::bytes32(lock, 668) == b"{lock_bytes}";
        require witness::bytes32(entry, 501) == b"{entry_bytes}";
        require witness::bytes32(output_type, 992) == b"{output_bytes}";
        require witness::blake2b(raw) == Hash::from_bytes(b"{raw_hash}");
        require witness::blake2b(lock) == Hash::from_bytes(b"{lock_hash}");
        require witness::blake2b(entry) == Hash::from_bytes(b"{entry_hash}");
        require witness::blake2b(output_type) == Hash::from_bytes(b"{output_hash}");
        return 0;
}}
"#,
        raw_size = raw.len(),
        lock_first = lock[0],
        lock_last = lock[699],
        raw_bytes = byte_string_literal(&raw[16..48]),
        lock_bytes = byte_string_literal(&lock[668..]),
        entry_bytes = byte_string_literal(&entry[501..533]),
        output_bytes = byte_string_literal(&output_type[992..]),
        raw_hash = byte_string_literal(&blake2b_256(raw)),
        lock_hash = byte_string_literal(&blake2b_256(lock)),
        entry_hash = byte_string_literal(&blake2b_256(entry)),
        output_hash = byte_string_literal(&blake2b_256(output_type)),
    )
}

fn bounded_probe_source(constructor: &str, maximum: u64, expression: &str) -> String {
    format!(
        r#"module runtime_views::bounded_witness_probe;

pub action inspect() -> u64 {{

        let witness_args = witness::args(0);
        let bytes = witness::{constructor}(witness_args, {maximum});
        let observed = {expression};
        return 0;
}}
"#
    )
}

fn compile_failure(source: &str) -> cellscript::error::CompileError {
    match compile_with_executable_surface_policy(
        source,
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            target: Some("riscv64-elf".to_string()),
            target_profile: Some("ckb".to_string()),
            ..Default::default()
        },
        ExecutableSurfacePolicy::DenyFailClosed,
    ) {
        Ok(_) => panic!("source unexpectedly compiled:\n{source}"),
        Err(error) => error,
    }
}

#[test]
fn bounded_witness_owners_stream_large_fields_and_preserve_provenance() {
    let lock = (0..700).map(|index| ((index * 3 + 1) & 0xff) as u8).collect::<Vec<_>>();
    let entry = (0..900).map(|index| ((index * 5 + 2) & 0xff) as u8).collect::<Vec<_>>();
    let output_type = (0..1024).map(|index| ((index * 7 + 3) & 0xff) as u8).collect::<Vec<_>>();
    let witness = packed::WitnessArgs::new_builder()
        .lock(Some(Bytes::copy_from_slice(&lock)).pack())
        .input_type(Some(Bytes::copy_from_slice(&entry)).pack())
        .output_type(Some(Bytes::copy_from_slice(&output_type)).pack())
        .build()
        .as_bytes();
    assert!(witness.len() > 512, "fixture must exercise the streaming path beyond the legacy fixed buffer");

    let result = compile(&bounded_read_source(&witness, &lock, &entry, &output_type));
    result.validate().unwrap();
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &bounded_witness_fixture(witness.clone()));
    assert_eq!(execution.exit_code, 0, "all bounded witness owners and hashes must execute: {:?}", execution.captured_debug);
    assert!(result.metadata.runtime.ckb_runtime_features.contains(&"ckb-bounded-witness-view".to_string()));
    assert!(result.metadata.runtime.ckb_runtime_features.contains(&"ckb-blake2b".to_string()));
    assert!(result.metadata.runtime.ckb_runtime_accesses.iter().any(|access| {
        access.operation == "witness-bounded-output_type-bytes32"
            && access.provenance.range.offset.value == Some(992)
            && access.provenance.range.length.value == Some(32)
    }));

    for (owner, maximum) in [("raw", 4096), ("lock", 700), ("entry", 900), ("output_type", 1024)] {
        assert!(result.metadata.runtime.transaction_view_handles.iter().any(|handle| {
            handle.handle_type == format!("WitnessBytesView<{owner},{maximum}>")
                && handle.witness_owner.as_deref() == Some(owner)
                && handle.max_bytes == Some(maximum)
                && handle.provenance.source.resolved_source == "Input"
                && handle.provenance.range.kind == "bounded-range"
                && handle.provenance.range.length.max_inclusive == Some(maximum)
        }));
        assert!(result.metadata.runtime.ckb_runtime_accesses.iter().any(|access| {
            access.operation == format!("witness-bounded-{owner}-blake2b")
                && access.provenance.source.resolved_source == "Input"
                && access.provenance.range.kind == "bounded-range"
                && access.provenance.range.length.max_inclusive == Some(maximum)
        }));
    }

    let mut tampered = result.metadata.clone();
    for access in tampered
        .runtime
        .ckb_runtime_accesses
        .iter_mut()
        .chain(tampered.actions.iter_mut().flat_map(|action| action.ckb_runtime_accesses.iter_mut()))
        .filter(|access| access.operation == "witness-bounded-lock-blake2b")
    {
        access.operation = "witness-bounded-lock-unknown".to_string();
    }
    let error = cellscript::validate_compile_metadata(&tampered, result.artifact_format)
        .expect_err("a non-canonical bounded witness runtime operation must not validate");
    assert!(error.message.contains("not canonical"), "unexpected bounded witness metadata error: {error}");

    let mut tampered = result.metadata.clone();
    let handle = tampered
        .runtime
        .transaction_view_handles
        .iter_mut()
        .find(|handle| handle.handle_type == "WitnessBytesView<lock,700>")
        .expect("bounded lock handle");
    handle.provenance.range.length.max_inclusive = Some(699);
    let error = cellscript::validate_compile_metadata(&tampered, result.artifact_format)
        .expect_err("a bounded witness handle range must remain tied to its declared maximum");
    assert!(error.message.contains("bounded witness range"), "unexpected bounded witness handle error: {error}");

    let group_output_source = format!(
        r#"module runtime_views::bounded_group_output;

pub action inspect() -> u64 {{

        let output_type = witness::bounded_output_type(source::group_output(0), 1024);
        require output_type.size == 1024;
        require witness::byte(output_type, 1023) == {last_byte};
        return 0;
}}
"#,
        last_byte = output_type[1023],
    );
    let group_output = compile(&group_output_source);
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&group_output.artifact_bytes), &bounded_witness_fixture(witness));
    assert_eq!(execution.exit_code, 0, "GroupOutput witness provenance must remain executable");
    assert!(group_output.metadata.runtime.transaction_view_handles.iter().any(|handle| {
        handle.handle_type == "WitnessBytesView<output_type,1024>"
            && handle.source == "GroupOutput"
            && handle.provenance.source.resolved_source == "GroupOutput"
    }));
}

#[test]
fn bounded_witness_bytes32_cannot_read_into_an_adjacent_field() {
    let result = compile(
        "module bounded_witness_slice;
         action inspect(witness offset: u64) {
             let lock = witness::bounded_lock(source::input(0), 32);
             let _ = witness::bytes32(lock, offset);
         }",
    );
    result.validate().unwrap();
    for offset in [1, u64::MAX] {
        let entry = result.metadata.actions[0].entry_witness_args(&[EntryWitnessArg::U64(offset)]).unwrap();
        let witness = packed::WitnessArgs::new_builder()
            .lock(Some(Bytes::from(vec![13; 32])).pack())
            .input_type(Some(Bytes::from(entry)).pack())
            .build()
            .as_bytes();
        let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &bounded_witness_fixture(witness));
        assert_eq!(
            execution.exit_code,
            cellscript::runtime_errors::CellScriptRuntimeError::BoundsCheckFailed.code() as i64,
            "offset {offset} must fail within the lock payload"
        );
    }
}

#[test]
fn bounded_witness_empty_absent_bound_and_range_semantics_fail_closed() {
    let empty = packed::WitnessArgs::new_builder()
        .lock(Some(Bytes::default()).pack())
        .input_type(Some(Bytes::default()).pack())
        .output_type(Some(Bytes::default()).pack())
        .build()
        .as_bytes();
    let empty_hash = byte_string_literal(&blake2b_256([]));
    let empty_source = format!(
        r#"module runtime_views::bounded_witness_empty;

pub action inspect() -> u64 {{

        let witness_args = witness::args(0);
        let lock = witness::bounded_lock(witness_args, 0);
        let entry = witness::bounded_entry(witness_args, 0);
        let output_type = witness::bounded_output_type(witness_args, 0);
        require lock.size == 0;
        require entry.size == 0;
        require output_type.size == 0;
        require witness::blake2b(lock) == Hash::from_bytes(b"{empty_hash}");
        require witness::blake2b(entry) == Hash::from_bytes(b"{empty_hash}");
        require witness::blake2b(output_type) == Hash::from_bytes(b"{empty_hash}");
        return 0;
}}
"#
    );
    let result = compile(&empty_source);
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &bounded_witness_fixture(empty));
    assert_eq!(execution.exit_code, 0, "Some(empty) must remain distinct from an absent WitnessArgs field");

    let absent = packed::WitnessArgs::new_builder().build().as_bytes();
    for constructor in ["bounded_lock", "bounded_entry", "bounded_output_type"] {
        let result = compile(&bounded_probe_source(constructor, 16, "bytes.size"));
        let execution =
            execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &bounded_witness_fixture(absent.clone()));
        assert_eq!(
            execution.exit_code,
            cellscript::runtime_errors::CellScriptRuntimeError::WitnessFieldAbsent.code() as i64,
            "{constructor} must reject an absent field"
        );
    }

    let long_lock = packed::WitnessArgs::new_builder().lock(Some(Bytes::from(vec![7u8; 65])).pack()).build().as_bytes();
    let result = compile(&bounded_probe_source("bounded_lock", 64, "bytes.size"));
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &bounded_witness_fixture(long_lock));
    assert_eq!(
        execution.exit_code,
        cellscript::runtime_errors::CellScriptRuntimeError::WitnessBoundExceeded.code() as i64,
        "a field one byte above its declared bound must reject"
    );

    let short_lock = packed::WitnessArgs::new_builder().lock(Some(Bytes::from(vec![1u8; 7])).pack()).build().as_bytes();
    let result = compile(&bounded_probe_source("bounded_lock", 7, "witness::u64_le(bytes, 0)"));
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &bounded_witness_fixture(short_lock));
    assert_eq!(
        execution.exit_code,
        cellscript::runtime_errors::CellScriptRuntimeError::BoundsCheckFailed.code() as i64,
        "an exact read beyond the logical field view must reject"
    );
}

#[test]
fn bounded_witness_rejects_malformed_tables_and_invalid_static_bounds() {
    let result = compile(&bounded_probe_source("bounded_lock", 32, "bytes.size"));
    let malformed_total = Bytes::from(vec![17, 0, 0, 0, 16, 0, 0, 0, 16, 0, 0, 0, 16, 0, 0, 0]);
    let execution = execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &bounded_witness_fixture(malformed_total));
    assert_eq!(
        execution.exit_code,
        cellscript::runtime_errors::CellScriptRuntimeError::WitnessMalformed.code() as i64,
        "a mismatched WitnessArgs total_size must reject"
    );

    let truncated_offset = Bytes::from(vec![16, 0, 0, 0, 16, 0, 0, 0, 16, 0, 0, 0, 17, 0, 0, 0]);
    let execution =
        execute_cellscript_script(strip_vm_abi_trailer(&result.artifact_bytes), &bounded_witness_fixture(truncated_offset));
    assert_eq!(
        execution.exit_code,
        cellscript::runtime_errors::CellScriptRuntimeError::WitnessFieldTruncated.code() as i64,
        "a WitnessArgs field offset beyond total_size must reject"
    );

    for source in [
        bounded_probe_source("bounded_raw", 65537, "bytes.size"),
        r#"module runtime_views::bounded_dynamic_limit;

pub action inspect(witness maximum: u64) -> u64 {

        let witness_args = witness::args(0);
        let bytes = witness::bounded_raw(witness_args, maximum);
        return bytes.size;
}
"#
        .to_string(),
    ] {
        let error = compile_failure(&source);
        assert!(error.message.contains("maximum_bytes"), "unexpected bounded-witness diagnostic: {error}");
    }

    let computed = "module computed_bound; const LIMIT: u64 = 32 + 32;
        pub action inspect() -> u64 {
            let bytes = witness::bounded_raw(witness::args(0), LIMIT);
            return bytes.size;
        }";
    cellscript::compile_metadata(computed, CellScriptEdition::Edition2027, None).unwrap();

    for (declarations, prelude, bound, message) in [
        ("const LIMIT: u64 = 65537;", "", "LIMIT", "0..=65536"),
        ("const LIMIT: u64 = 18446744073709551616;", "", "LIMIT", "declared scalar type"),
        ("const LIMIT: u64 = 65536 + 1;", "", "LIMIT", "0..=65536"),
        ("const LIMIT: u64 = OTHER; const OTHER: u64 = LIMIT;", "", "LIMIT", "cyclic unsigned bound"),
        ("", "let maximum = 64;", "maximum", "u64 module constant"),
        ("const LIMIT: u32 = 64;", "", "LIMIT", "maximum_bytes: u64"),
    ] {
        let source = format!(
            "module invalid_bound; {declarations}
            pub action inspect() -> u64 {{
                {prelude}
                let bytes = witness::bounded_raw(witness::args(0), {bound});
                return bytes.size;
            }}"
        );
        let report = cellscript::compile_metadata_with_diagnostics(&source, CellScriptEdition::Edition2027, None);
        assert!(report.metadata.is_none(), "{source}");
        assert!(report.diagnostics.iter().any(|error| error.message.contains(message)), "{source}: {:?}", report.diagnostics);
    }

    let error = compile_failure(
        r#"module runtime_views::unbounded_witness_hash;

pub action inspect() -> u64 {

        let witness_args = witness::args(0);
        let digest = witness::blake2b(witness_args);
        return 0;
}
"#,
    );
    assert!(error.message.contains("bounded witness byte view"), "unexpected unbounded hash diagnostic: {error}");
}

fn record_runtime_profile(profile: &serde_json::Value, actual: &serde_json::Value, identities: Option<&serde_json::Value>) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/runtime-view-measurements");
    std::fs::create_dir_all(&path).unwrap();
    let report = serde_json::json!({"id": profile["id"], "measured": actual, "identities": identities});
    std::fs::write(path.join(format!("{}.json", profile["id"].as_str().unwrap())), serde_json::to_vec_pretty(&report).unwrap())
        .unwrap();
}
