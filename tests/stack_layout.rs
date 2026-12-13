//! Behavioral stack-layout regressions: nested hashing/fixed results and large
//! collection frames with stack arguments, copied results and live Cell views.
use cellscript::{compile_with_executable_surface_policy, CellScriptEdition, CompileOptions, ExecutableSurfacePolicy};
use ckb_testtool::{ckb_hash::blake2b_256, ckb_types::bytes::Bytes};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

#[test]
fn scalar_leaf_requires_only_local_slots_and_linkage() {
    use cellscript::{runtime_errors::CellScriptRuntimeError as Error, EntryWitnessArg};
    use ckb_testtool::ckb_types::{packed, prelude::*};

    let source = "module scalar_leaf_frame;
        action inspect(witness value: u64, witness divisor: u64, witness expected: u64) {
            require value / divisor == expected;
        }";
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_with_executable_surface_policy(
            source,
            CompileOptions {
                edition: CellScriptEdition::Edition2027,
                diagnostics,
                target: Some("riscv64-elf".into()),
                ..Default::default()
            },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        compiled.validate().unwrap();
        let entry = compiled.verified_lowering_record.as_ref().unwrap().entries.iter().find(|entry| entry.name == "inspect").unwrap();
        assert!(entry.frame_size_bytes <= 64 && entry.frame_size_bytes % 16 == 0, "{diagnostics}: {entry:?}");
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        for (divisor, expected, exit) in
            [(4, 3, 0), (4, 4, Error::AssertionFailed as i64), (0, 3, Error::NumericOrDiscriminantInvalid as i64)]
        {
            let args = [12, divisor, expected].map(EntryWitnessArg::U64);
            let witness = compiled.metadata.actions[0].entry_witness_args(&args).unwrap();
            fixture.witnesses =
                vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(witness)).pack()).build().as_bytes()];
            assert_eq!(
                ckb_script_runner::execute_cellscript_script(&compiled.artifact_bytes, &fixture).exit_code,
                exit,
                "{diagnostics}"
            );
        }
    }
}

#[test]
fn retained_read_helpers_keep_their_own_results_without_syscall_scratch() {
    use cellscript::runtime_errors::CellScriptRuntimeError as Error;
    let source = r#"module retained_reads;
private fn matches_at(index: u64, identity: Hash) -> bool {
    let w = source::input(index);
    if witness::size(w) != 32 { return false; }
    return Hash::from_bytes(witness::bytes32(w, 0)) == identity;
}
pub action inspect() {
    let identity = Hash::zero();
    require matches_at(0, identity);
    require matches_at(1, identity);
    require matches_at(2, identity);
}"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_with_executable_surface_policy(
            source,
            CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        result.validate().unwrap();
        let record = result.verified_lowering_record.as_ref().unwrap();
        for (name, limit) in [("matches_at", 512), ("inspect", 1664)] {
            let entry = record.entries.iter().find(|entry| entry.name == name).unwrap();
            let bytes = entry.frame_size_bytes;
            assert!(bytes.is_multiple_of(16) && bytes <= limit, "{diagnostics} {name} frame {bytes}");
        }
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 3, 1);
        for (middle, exit) in [
            (vec![0; 32], 0),
            (vec![0; 31], Error::AssertionFailed as i64),
            (vec![1; 32], Error::AssertionFailed as i64),
            (vec![0; 33], Error::AssertionFailed as i64),
        ] {
            fixture.witnesses = vec![vec![0u8; 32].into(), middle.into(), vec![0u8; 32].into()];
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, exit, "{diagnostics}: {execution:?}");
        }
    }
}

#[test]
fn incoming_stack_arguments_cross_the_signed_immediate_boundary() {
    let parameters = (0..270).map(|index| format!("p{index}: u64")).collect::<Vec<_>>().join(", ");
    let arguments = (0..270).map(|index| (index + 100).to_string()).collect::<Vec<_>>().join(", ");
    // The first eight ABI words are registers: words 263/264 straddle
    // FP+2040/2048, the signed 12-bit load-immediate boundary.
    let source = format!(
        "module large_incoming_args;\npub fn last({parameters}) -> u64 {{ return p0 + p263 + p264 + p269; }}\npub action inspect() -> u64 {{ require last({arguments}) == 1196; return 0; }}"
    );
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_with_executable_surface_policy(
            &source,
            CompileOptions {
                edition: CellScriptEdition::Edition2027,
                diagnostics,
                target: Some("riscv64-elf".into()),
                ..Default::default()
            },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        let fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        let execution = ckb_script_runner::execute_cellscript_script(&compiled.artifact_bytes, &fixture);
        assert_eq!(execution.exit_code, 0, "{diagnostics}: {execution:?}");
    }
}

#[test]
fn exact_witness_frames_preserve_copies_and_reject_other_field_widths() {
    for width in [0usize, 1, 31, 32, 33, 492, 600] {
        let payload = (0..width).map(|index| (index + 1) as u8).collect::<Vec<_>>();
        let mut expected = [0u8; 32];
        let count = width.min(32);
        expected[..count].copy_from_slice(&payload[..count]);
        let literal = expected.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
        expected[0] ^= 0xff;
        let other = expected.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
        let source = format!(
            r#"module exact_witness_stack;
pub action inspect() -> u64 {{
    let first = witness::lock_exact32(source::input(0));
    let second = witness::lock_exact32(source::input(1));
    require first == b"{literal}";
    require second == b"{other}";
    return 0;
}}"#
        );
        let mut witness = Vec::new();
        for word in [20 + width as u32, 16, 20 + width as u32, 20 + width as u32, width as u32] {
            witness.extend_from_slice(&word.to_le_bytes());
        }
        witness.extend_from_slice(&payload);
        let mut other_witness = witness.clone();
        if let Some(first_payload_byte) = other_witness.get_mut(20) {
            *first_payload_byte ^= 0xff;
        }
        for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
            let compiled = compile_with_executable_surface_policy(
                &source,
                CompileOptions {
                    edition: CellScriptEdition::Edition2027,
                    diagnostics,
                    target: Some("riscv64-elf".into()),
                    ..Default::default()
                },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            let entry = compiled
                .verified_lowering_record
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .find(|entry| entry.name == "__ckb_witness_lock_exact32")
                .unwrap();
            assert_eq!(entry.frame_size_bytes % 16, 0);
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
            fixture.witnesses = vec![witness.clone().into(), other_witness.clone().into()];
            assert_eq!(ckb_script_runner::execute_cellscript_script(&compiled.artifact_bytes, &fixture).exit_code == 0, width == 32);
            let mut malformed = witness.clone();
            malformed[8..12].copy_from_slice(&15u32.to_le_bytes());
            fixture.witnesses = vec![malformed.into(), other_witness.clone().into()];
            assert_ne!(ckb_script_runner::execute_cellscript_script(&compiled.artifact_bytes, &fixture).exit_code, 0);
        }
    }
}

#[test]
fn compact_out_point_and_product_frames_preserve_success_and_rejection() {
    let source = r#"module stack_requirements;
pub fn products(a: u128, b: u128) -> u64 {
    c256::require_product_eq(a, b, a, b);
    c256::require_sum2_products_eq(a, b, b, a, a, b, b, a);
    return 0;
}
pub action inspect() -> u64 {
    let input = source::input(0);
    let hash = ckb::input_out_point_tx_hash(input);
    require ckb::input_out_point_index(input) == 0;
    ckb::require_input_out_point_tx_hash(input, hash);
    ckb::require_input_out_point(input, hash, 0);
    let a: u128 = 170141183460469231731687303715884105727;
    let b: u128 = 3;
    require products(a, b) == 0;
    return 0;
}"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        for (source, succeeds) in [
            (source.to_string(), true),
            (source.replace("require_input_out_point(input, hash, 0)", "require_input_out_point(input, hash, 1)"), false),
            (
                source.replace("require_input_out_point_tx_hash(input, hash)", "require_input_out_point_tx_hash(input, Hash::zero())"),
                false,
            ),
            (source.replace("require_product_eq(a, b, a, b)", "require_product_eq(a, b, a, a)"), false),
        ] {
            let compiled = compile_with_executable_surface_policy(
                &source,
                CompileOptions {
                    edition: CellScriptEdition::Edition2027,
                    diagnostics,
                    target: Some("riscv64-elf".into()),
                    ..Default::default()
                },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            let record = compiled.verified_lowering_record.as_ref().unwrap();
            for (name, size) in [
                ("__ckb_require_input_out_point_tx_hash", 64),
                ("__ckb_require_input_out_point", 80),
                ("__c256_require_u128_product_eq", 112),
                ("__c256_require_u128_sum2_products_eq", 272),
            ] {
                assert_eq!(record.entries.iter().find(|entry| entry.name == name).unwrap().frame_size_bytes, size);
            }
            let fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            let execution = ckb_script_runner::execute_cellscript_script(&compiled.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code == 0, succeeds, "{diagnostics}: {execution:?}");
        }
    }
}

#[test]
fn streaming_cell_data_hash_preserves_nested_calls_and_fixed_results() {
    for width in [0, 1, 512, 513, 600] {
        let data = vec![0x5au8; width];
        let expected = blake2b_256(&data).iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
        let source = format!(
            r#"module stack_hash_frames;
pub fn digest() -> Hash {{ return ckb::cell_data_blake2b_span(source::input(0), 0, {width}); }}
pub action inspect() -> u64 {{
    let saved = digest();
    let again = digest();
    require saved == Hash::from_bytes(b"{expected}");
    require saved == again;
    return 0;
}}"#
        );
        for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
            let result = compile_with_executable_surface_policy(
                &source,
                CompileOptions {
                    edition: CellScriptEdition::Edition2027,
                    diagnostics,
                    target: Some("riscv64-elf".into()),
                    ..Default::default()
                },
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap();
            let hash = result
                .verified_lowering_record
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .find(|entry| entry.name == "__ckb_cell_data_blake2b_span")
                .unwrap();
            assert_eq!(hash.frame_size_bytes % 16, 0);
            assert!(!result
                .verified_lowering_record
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .any(|entry| entry.name == "__ckb_cell_data_hash"));
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.inputs[0].data = data.clone().into();
            assert_eq!(ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture).exit_code, 0);
            fixture.inputs[0].data = vec![0; width + 1].into();
            assert_eq!(ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture).exit_code == 0, width == 0);
        }
    }
}

#[test]
fn large_owner_frames_keep_stack_arguments_copies_and_cell_views_disjoint() {
    let source = r#"module stack_composition;
pub resource Token has store { amount: u64, }
collections Work { limits { bytes: 8192, allocations: 4 },
    values: OrderedMap<u64, [u8; 32]> { items: 2 }
}
pub fn lookup(p0: u64, p1: u64, p2: u64, p3: u64, p4: u64, p5: u64, p6: u64, p7: u64,
    work: &Work, key: u64) -> [u8; 32] {
    return work.values.get_or(key, b"0123456789abcdef0123456789ABCDEF");
}
pub fn hashes(view: InputView<Token>) -> bool {
    let lock = view.lock_hash;
    let current = ckb::current_script_hash();
    let transaction = ckb::transaction_hash();
    return (view.capacity > 0) && (lock == view.lock_hash)
        && (ckb::script_hash(current) == view.type_hash)
        && (transaction == ckb::transaction_hash());
}
pub action inspect() -> u64 {
    let mut work = Work::new();
    work.values.insert(7, b"0123456789abcdef0123456789ABCDEF");
    let saved = lookup(0, 0, 0, 0, 0, 0, 0, 0, &work, 7);
    require hashes(ckb::input::<Token>(0));
    require (saved == b"0123456789abcdef0123456789ABCDEF");
    require (lookup(0, 0, 0, 0, 0, 0, 0, 0, &work, 9) == saved);
    return 0;
}"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result = compile_with_executable_surface_policy(
            source,
            CompileOptions {
                edition: CellScriptEdition::Edition2027,
                diagnostics,
                target: Some("riscv64-elf".into()),
                ..Default::default()
            },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        assert!(result.verified_lowering_record.as_ref().unwrap().entries.iter().any(|entry| entry.frame_size_bytes > 8192));
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.current_type_script_input_indices = vec![0];
        fixture.inputs[0].data = vec![0; 8].into();
        assert_eq!(ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture).exit_code, 0);
    }
}
