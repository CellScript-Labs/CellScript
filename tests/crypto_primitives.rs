use cellscript_ckb_adapter::{place_entry_witness_payload_before_signing, EntryWitnessPlacementAbi};
use ckb_testtool::ckb_hash::blake2b_256;
use ckb_testtool::ckb_types::bytes::Bytes;
use ckb_testtool::ckb_types::packed;
use ckb_testtool::ckb_types::prelude::{Builder, Entity};
use sha2::{Digest, Sha256};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

use ckb_script_runner::{build_simple_fixture, compile_cellscript_source_to_elf, execute_cellscript_script, FixtureCell};

const SHA256_MERKLE_PROGRAM: &str = r#"
module sha256_merkle_vm;

pub action verify(
    witness leaf: Hash,
    witness other: Hash,
    witness siblings: [Hash; 16],
    witness expected_sha256: Hash,
    witness expected_sha256d: Hash,
    witness expected_pair: Hash,
    witness expected_sha256_pair: Hash,
    witness expected_merkle_root: Hash,
) -> u64 {

        require ckb::hash_sha256(leaf) == expected_sha256;
        require ckb::hash_sha256d(leaf) == expected_sha256d;
        require ckb::hash_sha256d_pair(leaf, other) == expected_pair;
        require ckb::hash_sha256_pair(leaf, other) == expected_sha256_pair;
        ckb::require_sha256d_merkle_root(leaf, siblings, 1, 0, expected_merkle_root);
        return 0;
}
"#;

const BOUNDED_CELL_DEP_PROGRAM: &str = r#"
module bounded_cell_dep_vm;

pub action verify(witness expected_data_hash: Hash) -> u64 {

        ckb::require_bounded_cell_dep_data_hash(8, expected_data_hash);
        ckb::require_cell_data_hash(source::cell_dep(0), expected_data_hash);
        return 0;
}
"#;

const BLAKE2B_SHARED_COMPRESSION_PROGRAM: &str = r#"
module blake2b_shared_compression_vm;

pub action verify(
    witness input: Hash,
    witness expected_hash32: Hash,
    witness expected_empty: Hash,
    witness expected_128: Hash,
    witness expected_129: Hash,
) -> u64 {

        require hash_blake2b(input) == expected_hash32;
        require ckb::cell_data_blake2b_span(source::input(0), 0, 0) == expected_empty;
        require ckb::cell_data_blake2b_span(source::input(0), 0, 128) == expected_128;
        require ckb::cell_data_blake2b_span(source::input(0), 0, 129) == expected_129;
        return 0;
}
"#;

const CACHED_EXACT_READ_PROGRAM: &str = r#"
module cached_exact_read_vm;

pub action verify() -> u64 {

        let input = source::input(0);
        require ckb::cell_data_u8(input, 0) == 11;
        require ckb::cell_data_u32_le(input, 1) == 2675594544;
        require ckb::cell_data_u64_le(input, 248) == 16627743335522306275;
        require ckb::cell_data_u8(input, 256) == 11;
        require ckb::cell_data_u64_le(input, 300) == 7657563007424236647;
        require witness::byte(input, 0) == 7;
        require witness::u32_le(input, 1) == 3685118268;
        require witness::u64_le(input, 248) == 15176400891835683935;
        require witness::byte(input, 256) == 7;
        require witness::u64_le(input, 300) == 10835991621062711331;
        require ckb::cell_lock_size(input) == 53;
        require ckb::cell_lock_u8(input, 0) == 53;
        require ckb::cell_lock_u8(input, 4) == 16;
        require ckb::cell_lock_u8(input, 48) == 1;
        let output = source::output(0);
        require ckb::cell_type_size(output) == 53;
        require ckb::cell_type_u8(output, 0) == 53;
        require ckb::cell_type_u8(output, 8) == 48;
        require ckb::cell_type_u8(output, 48) == 1;
        // Revisit both entries after alternating source kinds: the cache key
        // must include field kind and SourceView, not merely the byte offset.
        require ckb::cell_lock_u8(input, 48) == 1;
        require ckb::cell_type_u8(output, 48) == 1;
        return 0;
}
"#;

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn sha256d(bytes: &[u8]) -> [u8; 32] {
    sha256(&sha256(bytes))
}

fn canonical_entry_witness(payload: Vec<u8>) -> Bytes {
    let base = packed::WitnessArgs::new_builder().build();
    place_entry_witness_payload_before_signing(&base, EntryWitnessPlacementAbi::WitnessArgsInputTypeV2, Bytes::from(payload))
        .expect("place CellScript entry payload in WitnessArgs.input_type")
        .as_bytes()
}

fn sha256_merkle_witness(expected_root: [u8; 32]) -> Bytes {
    let leaf = std::array::from_fn::<_, 32, _>(|index| index as u8);
    let other = std::array::from_fn::<_, 32, _>(|index| (0xff - index) as u8);
    let expected_sha256 = sha256(&leaf);
    let expected_sha256d = sha256d(&leaf);
    let mut pair_preimage = Vec::with_capacity(64);
    pair_preimage.extend_from_slice(&leaf);
    pair_preimage.extend_from_slice(&other);
    let expected_pair = sha256d(&pair_preimage);

    let mut witness = b"CSARGv1\0".to_vec();
    witness.extend_from_slice(&leaf);
    witness.extend_from_slice(&other);
    witness.extend_from_slice(&other);
    witness.resize(8 + 32 + 32 + 16 * 32, 0);
    witness.extend_from_slice(&expected_sha256);
    witness.extend_from_slice(&expected_sha256d);
    witness.extend_from_slice(&expected_pair);
    witness.extend_from_slice(&sha256(&pair_preimage));
    witness.extend_from_slice(&expected_root);
    canonical_entry_witness(witness)
}

#[test]
fn bounded_sha256_sha256d_and_merkle_execute_in_ckb_vm() {
    let leaf = std::array::from_fn::<_, 32, _>(|index| index as u8);
    let other = std::array::from_fn::<_, 32, _>(|index| (0xff - index) as u8);
    let mut pair_preimage = Vec::with_capacity(64);
    pair_preimage.extend_from_slice(&leaf);
    pair_preimage.extend_from_slice(&other);
    let expected_pair = sha256d(&pair_preimage);

    let witness = sha256_merkle_witness(expected_pair);

    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let elf = compile_sha256_stack_fixture(diagnostics);
        let mut fixture = build_simple_fixture(Bytes::default(), 1, 1);
        fixture.witnesses = vec![witness.clone()];
        let result = execute_cellscript_script(&elf, &fixture);
        assert_eq!(result.exit_code, 0, "{diagnostics} SHA-256/SHA256d/Merkle helpers: {:?}", result.captured_debug);
        assert!(result.cycles > 0);
    }
}

#[test]
fn bounded_merkle_rejects_wrong_root_in_ckb_vm() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let elf = compile_sha256_stack_fixture(diagnostics);
        let mut fixture = build_simple_fixture(Bytes::default(), 1, 1);
        fixture.witnesses = vec![sha256_merkle_witness([0x5a; 32])];
        let result = execute_cellscript_script(&elf, &fixture);
        assert_eq!(result.exit_code, 64, "{diagnostics} wrong Merkle root: {:?}", result.captured_debug);
    }
}

fn compile_sha256_stack_fixture(diagnostics: cellscript::CompilerDiagnostics) -> Vec<u8> {
    cellscript::compile(
        SHA256_MERKLE_PROGRAM,
        cellscript::CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
    )
    .unwrap()
    .artifact_bytes
}

#[test]
fn bounded_cell_dep_scan_and_exact_identity_execute_in_ckb_vm() {
    let dep_data = Bytes::from_static(b"cellscript-verifier-package-v0");
    let expected_data_hash = blake2b_256(&dep_data);
    let mut witness = b"CSARGv1\0".to_vec();
    witness.extend_from_slice(&expected_data_hash);

    let elf = compile_cellscript_source_to_elf(BOUNDED_CELL_DEP_PROGRAM, "verify", None);
    let mut fixture = build_simple_fixture(Bytes::default(), 1, 1);
    fixture.witnesses = vec![canonical_entry_witness(witness)];
    fixture.cell_deps.push(FixtureCell { capacity: 0, type_script: None, data: dep_data });
    let result = execute_cellscript_script(&elf, &fixture);

    assert_eq!(result.exit_code, 0, "bounded CellDep scan/exact identity helpers failed in CKB VM: {:?}", result.captured_debug);
}

#[test]
fn bounded_cell_dep_scan_rejects_missing_dep_in_ckb_vm() {
    let expected_data_hash = blake2b_256(b"missing-cell-dep");
    let mut witness = b"CSARGv1\0".to_vec();
    witness.extend_from_slice(&expected_data_hash);

    let elf = compile_cellscript_source_to_elf(BOUNDED_CELL_DEP_PROGRAM, "verify", None);
    let mut fixture = build_simple_fixture(Bytes::default(), 1, 1);
    fixture.witnesses = vec![canonical_entry_witness(witness)];
    let result = execute_cellscript_script(&elf, &fixture);

    assert_eq!(result.exit_code, 63, "missing CellDep must fail closed with the stable runtime code: {:?}", result.captured_debug);
}

#[test]
fn shared_blake2b_compression_matches_host_vectors_in_ckb_vm() {
    let input = std::array::from_fn::<_, 32, _>(|index| (index * 17 + 3) as u8);
    let data = (0..129).map(|index| ((index * 131 + index / 17 + 0x80) & 255) as u8).collect::<Vec<_>>();
    let mut witness = b"CSARGv1\0".to_vec();
    for digest in [blake2b_256(input), blake2b_256([]), blake2b_256(&data[..128]), blake2b_256(&data)] {
        witness.extend_from_slice(&digest);
    }
    witness.splice(8..8, input);

    let elf = compile_cellscript_source_to_elf(BLAKE2B_SHARED_COMPRESSION_PROGRAM, "verify", None);
    let mut fixture = build_simple_fixture(Bytes::default(), 1, 1);
    fixture.inputs[0].data = Bytes::from(data);
    fixture.witnesses = vec![canonical_entry_witness(witness)];
    let result = execute_cellscript_script(&elf, &fixture);

    assert_eq!(result.exit_code, 0, "shared BLAKE2b compression disagreed with host vectors: {:?}", result.captured_debug);
    assert!(result.cycles > 0);
}

#[test]
fn blake2b_runtime_emits_one_shared_compression_body() {
    let result = cellscript::compile(
        BLAKE2B_SHARED_COMPRESSION_PROGRAM,
        cellscript::CompileOptions {
            target: Some("riscv64".to_string()),
            target_profile: Some("ckb".to_string()),
            ..Default::default()
        },
    )
    .expect("compile shared BLAKE2b assembly");
    let assembly = String::from_utf8(result.artifact_bytes).expect("RISC-V assembly is UTF-8");

    assert_eq!(assembly.matches("__cellscript_blake2b_compress:").count(), 1);
    assert!(assembly.matches("call __cellscript_blake2b_compress").count() >= 2);
}

#[test]
fn cached_exact_reads_preserve_data_witness_script_kind_and_window_boundaries() {
    let data = (0..320).map(|index| ((index * 37 + 11) & 255) as u8).collect::<Vec<_>>();
    let witness = (0..320).map(|index| ((index * 53 + 7) & 255) as u8).collect::<Vec<_>>();
    let elf = compile_cellscript_source_to_elf(CACHED_EXACT_READ_PROGRAM, "verify", None);
    let mut fixture = build_simple_fixture(Bytes::default(), 1, 1);
    fixture.inputs[0].data = Bytes::from(data);
    fixture.witnesses = vec![Bytes::from(witness)];
    let result = execute_cellscript_script(&elf, &fixture);

    assert_eq!(result.exit_code, 0, "cached exact reads changed source identity or byte order: {:?}", result.captured_debug);
    assert!(result.cycles > 0);
}

#[test]
fn byte_loop_prefix_offset_preserves_success_and_last_byte_rejection_in_ckb_vm() {
    let source = r#"
module byte_loop_prefix_vm;

pub fn same(start: u64, length: u64) -> bool {
    let input = source::input(0);
    let mut index: u64 = 0;
    while index < length {
        let base = start * 4;
        if ckb::cell_data_u8(input, base + index) != witness::byte(input, index) {
            return false;
        }
        index += 1;
    }
    return true;
}

pub action verify() -> u64 {

        require same(2, 20);
        return 0;
}
"#;
    let witness = (1..=20).collect::<Vec<u8>>();
    let mut data = vec![0xa5; 8];
    data.extend_from_slice(&witness);
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = cellscript::compile(
            source,
            cellscript::CompileOptions {
                diagnostics,
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .expect("compile loop with a prefix-defined non-add offset");
        let elf = cellscript::strip_vm_abi_trailer(&compiled.artifact_bytes);
        let mut fixture = build_simple_fixture(Bytes::default(), 1, 1);
        fixture.inputs[0].data = Bytes::from(data.clone());
        fixture.witnesses = vec![Bytes::from(witness.clone())];
        let valid = execute_cellscript_script(elf, &fixture);
        assert_eq!(valid.exit_code, 0, "opt level {diagnostics}: {:?}", valid.captured_debug);
        assert!(valid.cycles > 0);

        let mut changed = data.clone();
        *changed.last_mut().unwrap() ^= 1;
        fixture.inputs[0].data = Bytes::from(changed);
        let invalid = execute_cellscript_script(elf, &fixture);
        assert_eq!(
            invalid.exit_code,
            cellscript::runtime_errors::CellScriptRuntimeError::AssertionFailed as i64,
            "opt level {diagnostics}: final-byte mismatch must fail the source requirement"
        );
    }
}

#[test]
fn zero_byte_loop_keeps_division_failure() {
    let source = r#"module zero_prefix_audit;
pub fn zero(divisor: u64) -> bool {
    let input = source::input(0);
    let mut index: u64 = 0;
    while index < 1 {
        let dead = 1 / divisor;
        if witness::byte(input, index) != 0 { return false; }
        index += 1;
    }
    return true;
}
pub action verify() -> u64 {  require zero(0); return 0; }
"#;
    assert_byte_loop_trap_preserved(source);
}

#[test]
fn memory_byte_loop_keeps_division_failure() {
    let source = r#"module memory_prefix_audit;
pub fn same(divisor: u64, expected: [u8; 32]) -> bool {
    let input = source::input(0);
    let mut index: u64 = 0;
    while index < 1 {
        let dead = 1 / divisor;
        if witness::byte(input, index) != expected[index] as u64 { return false; }
        index += 1;
    }
    return true;
}
pub action verify() -> u64 {  require same(0, b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00"); return 0; }
"#;
    assert_byte_loop_trap_preserved(source);
}
fn assert_byte_loop_trap_preserved(source: &str) {
    use cellscript::{CompileOptions, CompilerDiagnostics};
    let mut exits = Vec::new();
    for diagnostics in [CompilerDiagnostics::without_optimizations(), CompilerDiagnostics::default()] {
        let result = cellscript::compile(
            source,
            CompileOptions { diagnostics, target: Some("riscv64-elf".into()), source_contracts: true, ..Default::default() },
        )
        .unwrap();
        cellscript_artifact_checker::check_bundle_values(
            &result.artifact_bytes,
            &serde_json::to_value(&result.metadata).unwrap(),
            result.verified_lowering_record.as_ref().unwrap(),
            result.source_artifact_map.as_ref().unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.witnesses = vec![vec![0; 32].into()];
        let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
        exits.push(execution.exit_code);
    }
    assert_eq!(exits[0], 20, "division by zero must retain its stable runtime error");
    assert_eq!(exits[0], exits[1], "standard optimization removed an observable failure");
}

fn context_variants(source: &str) -> [Vec<u8>; 2] {
    [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()].map(|diagnostics| {
        let program = cellscript::compile(
            source,
            cellscript::CompileOptions {
                diagnostics,
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                ..Default::default()
            },
        )
        .unwrap();
        cellscript::strip_vm_abi_trailer(&program.artifact_bytes).to_vec()
    })
}

#[test]
fn context_window_only_skips_complete_reads_and_preserves_the_first_failure() {
    let variants = context_variants(
        r#"
module checked_type_window;

fn equal_at(offset: u64, candidate: Hash) -> bool {
    let bytes = candidate.0;
    let out = source::output(0);
    for i in 0..32 {
        if ckb::cell_type_u8(out, 53 + offset + i) != bytes[i] as u64 { return false; }
    }
    return true;
}

fn word_at(offset: u64) -> u64 {
    let out = source::output(0);
    let mut word: u64 = 0;
    for i in 0..8 {
        word = word * 256 + ckb::cell_type_u8(out, 53 + offset + 7 - i);
    }
    return word;
}

pub action verify() -> u64 {
    let size = ckb::cell_type_size(source::output(0));
    require size >= 53;
    require equal_at(0, Hash::zero());
    require word_at(32) == 578437695752307201;
    if size > 256 {
        require equal_at(202, Hash::zero());
    }
    return 0;
}
"#,
    );
    let mut valid = vec![0; 32];
    valid.extend(1u8..=8);
    let mut long = valid.clone();
    long.resize(234, 0);
    let mut last = long.clone();
    last[233] = 1;
    // On a one-byte input the mismatch precedes EOF. If the first byte
    // matches, byte 1 instead produces the original syscall failure.
    for (args, expected) in [(valid, 0), (vec![1], 5), (vec![0], 1), (vec![0; 32], 1), (long, 0), (last, 5)] {
        let fixture = build_simple_fixture(Bytes::from(args), 1, 1);
        let runs = variants.each_ref().map(|elf| execute_cellscript_script(elf, &fixture));
        assert_eq!([runs[0].exit_code, runs[1].exit_code], [expected; 2], "args={:?}", fixture.script_args);
        if expected == 0 && fixture.script_args.len() == 40 {
            assert!(runs[0].cycles < runs[1].cycles);
        }
    }
}

#[test]
fn context_probes_bind_full_views_publish_only_success_and_retain_the_complete_count() {
    let variants = context_variants(
        r#"
module checked_probes;

pub action verify() -> u64 {
    let input = source::input(0);
    let out = source::output(0);
    require ckb::cell_count(input) == 6;
    require ckb::cell_count(out) == 1;
    require ckb::cell_capacity(input) == 100000000100;
    require ckb::cell_capacity(out) == 100000000200;
    require ckb::cell_capacity(source::input(5)) == 100000000300;
    require ckb::cell_has_type(out);
    let expected = ckb::cell_type_hash(out);
    require !ckb::cell_has_type(input);
    require ckb::cell_type_hash(out) == expected;
    require ckb::cell_data_size(input) == 280;
    require ckb::cell_data_u64_le(input, 1) == 578437695752307201;
    require ckb::cell_data_u64_le(input, 8) == 1084818905618843912;
    require ckb::cell_data_size(out) == 7;
    require ckb::cell_data_u64_le(input, 15) == 1591200115485380623;
    require ckb::cell_data_u64_le(out, 0) == 0;
    return 0;
}
"#,
    );
    let mut fixture = build_simple_fixture(Bytes::new(), 6, 1);
    fixture.inputs[0].capacity += 100;
    fixture.outputs[0].capacity += 200;
    fixture.inputs[5].capacity += 300;
    fixture.inputs[0].data = Bytes::from((0..280).map(|i| i as u8).collect::<Vec<_>>());
    fixture.outputs[0].data = Bytes::from(vec![0; 7]);
    for elf in variants {
        let run = execute_cellscript_script(&elf, &fixture);
        assert_eq!(
            run.exit_code,
            cellscript::runtime_errors::CellScriptRuntimeError::CellLoadFailed as i64,
            "{:?}",
            run.captured_debug
        );
    }
}

#[test]
fn counted_lock_hashes_distinguish_lanes_survive_eviction_and_preserve_live_values() {
    use ckb_testtool::{
        builtin::ALWAYS_SUCCESS,
        ckb_types::{core::TransactionBuilder, prelude::Pack},
        context::Context,
    };
    let variants = context_variants(
        r#"
module counted_hashes;
fn identity(view: u64) -> Hash { return ckb::cell_lock_hash(view); }
pub action verify() -> u64 {
    let first = source::input(0);
    let next = source::input(1);
    let before = ckb::cell_lock_hash(first);
    let before_next = ckb::cell_lock_hash(next);
    let count = ckb::cell_count(first);
    require count == 6;
    require before != before_next;
    require ckb::cell_count(source::group_input(0)) == 1;
    require ckb::cell_count(source::output(0)) == 1;
    require identity(first) == before;
    require identity(next) == before_next;
    require identity(source::input(2)) != before;
    require identity(source::group_input(0)) == before_next;
    require identity(source::output(0)) != before;
    require ckb::cell_capacity(first) == 100000000000;
    require ckb::cell_capacity(next) == 100000000001;
    let mut total: u128 = 0;
    for i in 0..count {
        let item = source::input(i);
        total += ckb::cell_capacity(item) as u128;
        require ckb::cell_data_u8(item, 0) == i;
    }
    require total == 600000000015;
    require identity(next) == before_next;
    require ckb::cell_count(next) == count;
    require identity(first) == before;
    require identity(next) == before_next;
    return 0;
}
"#,
    );
    for elf in variants {
        let mut context = Context::new_with_deterministic_rng();
        let code = context.deploy_cell(Bytes::from(elf));
        let script = context.build_script(&code, Bytes::new()).unwrap();
        let lock_code = context.deploy_cell(ALWAYS_SUCCESS.clone());
        let mut tx = TransactionBuilder::default();
        for i in 0u8..7 {
            let lock = context.build_script(&lock_code, Bytes::from(vec![i])).unwrap();
            let cell = packed::CellOutput::new_builder()
                .capacity(100_000_000_000u64 + u64::from(i))
                .lock(lock)
                .type_((i == 1).then(|| script.clone()).pack())
                .build();
            if i == 6 {
                tx = tx.output(cell).output_data(Bytes::new().pack());
            } else {
                let point = context.create_cell(cell, Bytes::from(vec![i]));
                tx = tx.input(packed::CellInput::new_builder().previous_output(point).build());
            }
        }
        let transaction = context.complete_tx(tx.build());
        context.verify_tx(&transaction, 10_000_000).unwrap();
    }
}
