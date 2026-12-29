use super::*;

#[test]
fn wide_sum_results_bind_the_tagged_extent_and_owned_destination() {
    for width in [17, 33, 66] {
        let size = width - 1;
        let payload = "x".repeat(size);
        let source = format!(
            r#"module quote_result;
enum Quote {{ Empty, Accepted([u8; {size}]), }}
fn make(amount: u64) -> Quote {{
    if amount == 0 {{ return Quote::Empty; }}
    return Quote::Accepted(b"{payload}");
}}
action verify(witness amount: u64) {{
    let quote = make(amount);
    let valid = match quote {{
        Quote::Empty => amount == 0,
        Quote::Accepted(raw) => raw[{last}] == 120,
    }};
    require valid;
}}"#,
            last = size - 1
        );
        for diagnostics in ordinary_call_variants() {
            let valid = Fixture::from_result(
                compile(&source, CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() }).unwrap(),
            );
            valid.check().unwrap();
            let abi = valid.record.entries.iter().find(|entry| entry.name == "make").unwrap().fixed_result_abi.as_ref().unwrap();
            assert_eq!(abi.width_bytes as usize, width);
            for mutation in 0..5 {
                let mut changed = valid.clone();
                let layout = &mut changed.metadata["enum_layouts"][0];
                match mutation {
                    0 => layout["abi"] = "fixed-bytes-pointer-v1".into(),
                    1 => layout["variants"][1]["tag"] = 2.into(),
                    2 => layout["variants"][1]["fields"][0]["offset_bytes"] = 2.into(),
                    3 => layout["variants"][1]["fields"][0]["ownership"] = "linear-cell-handle".into(),
                    _ => changed.metadata["enum_layouts"] = Value::Array(Vec::new()),
                }
                assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
            }
            // Read the discriminant before the caller has received the result.
            let mut early = valid.clone();
            let caller = early.record.typed_semantics.entries.iter_mut().find(|entry| entry.name == "verify").unwrap();
            let block = caller.blocks.iter_mut().find(|block| block.id == caller.entry_block).unwrap();
            let ops = &mut block.operations;
            assert_eq!((ops[0].opcode.as_str(), ops[1].opcode.as_str()), ("call", "enum-tag"));
            assert_eq!(ops[1].operands[0].local, Some(ops[0].destinations[0]));
            ops.swap(0, 1);
            ops[0].index = 0;
            ops[1].index = 1;
            early.rebind_layered_identities();
            assert_code(&early, CheckerRejectionCode::V2419TypedSemanticsInvalid);

            // Increase the actual memcpy length by one byte on each return.
            let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
            for range in &abi.copy_ranges {
                let extent = elf
                    .instructions
                    .iter()
                    .find(|instruction| range.contains(instruction.address) && instruction.word == ((width as u32) << 20 | 0x613))
                    .unwrap();
                let mut changed = valid.clone();
                changed.replace_machine_word(extent.address, extent.word + (1 << 20));
                assert_code(&changed, CheckerRejectionCode::V2407AbiOrStackInvalid);
            }
            for mutation in 0..5 {
                let mut changed = valid.clone();
                let sum = changed.record.typed_semantics.types.iter_mut().find(|ty| ty.kind == "enum").unwrap();
                match mutation {
                    0 => sum.variants[1].tag = 3,
                    1 => sum.variants[1].fields[0].offset = 0,
                    2 => sum.variants[0].payload_width_bytes = 1,
                    3 => sum.tag_width_bytes = Some(2),
                    _ => sum.encoded_size = Some(width as u32 + 1),
                }
                sum.layout_hash = canonical_hash(
                    "cellscript-typed-layout-v2",
                    &(
                        sum.kind.as_str(),
                        sum.encoded_size,
                        &sum.fields,
                        sum.tag_width_bytes,
                        &sum.variants,
                        &sum.capabilities,
                        &sum.identity_policy,
                    ),
                )
                .unwrap();
                changed.rebind_layered_identities();
                assert_code(&changed, CheckerRejectionCode::V2419TypedSemanticsInvalid);
            }
            for mutation in 0..6 {
                let mut changed = valid.clone();
                let callee = changed.record.entries.iter_mut().find(|entry| entry.name == "make").unwrap();
                match mutation {
                    0 => callee.fixed_result_abi = None,
                    1 => callee.fixed_result_abi.as_mut().unwrap().width_bytes -= 1,
                    2 => callee.fixed_result_abi.as_mut().unwrap().copy_sources.clear(),
                    3 => callee.fixed_result_abi.as_mut().unwrap().type_name = format!("[u8; {width}]"),
                    4 => callee.fixed_result_abi.as_mut().unwrap().copy_sources[0].field_offset = 1,
                    _ => {
                        let caller = changed.record.entries.iter_mut().find(|entry| entry.name == "verify").unwrap();
                        caller.fixed_result_calls[0].buffer_offset += 1;
                    }
                }
                changed.rebind_sidecars();
                assert_code(&changed, CheckerRejectionCode::V2407AbiOrStackInvalid);
            }
        }
    }
}

#[test]
fn wide_tuple_results_bind_copy_extent_and_caller_buffer_type() {
    let source = "module tuple_result;
fn make(value: u64) -> (u64, bool, i32, u8, u16, u32, u64, u64, (u64, u128)) {
    (value, true, 3, 4, 5, 6, 7, 8, (9, 18446744073709551617))
}
action verify(witness value: u64) { let result = make(value); require result.8.0 == 9; }";
    let valid = Fixture::from_result(
        compile(
            source,
            CompileOptions {
                diagnostics: cellscript::CompilerDiagnostics::without_optimizations(),
                target: Some("riscv64-elf".into()),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    valid.check().unwrap();
    let abi = valid.record.entries.iter().find(|entry| entry.name == "make").unwrap().fixed_result_abi.as_ref().unwrap();
    assert_eq!(abi.width_bytes, 60);
    for mutation in 0..5 {
        let mut changed = valid.clone();
        let entry = changed.record.entries.iter_mut().find(|entry| entry.name == "make").unwrap();
        match mutation {
            0 => entry.fixed_result_abi = None,
            1 => entry.fixed_result_abi.as_mut().unwrap().width_bytes -= 1,
            2 => entry.fixed_result_abi.as_mut().unwrap().copy_sources.clear(),
            3 => {
                // Swap equal-width fields. An equal extent cannot justify a different tuple type.
                entry.fixed_result_abi.as_mut().unwrap().type_name = "(u64,bool,u32,u8,u16,i32,u64,u64,(u64,u128))".into();
            }
            _ => {
                let caller = changed.record.entries.iter_mut().find(|entry| entry.name == "verify").unwrap();
                let call = &mut caller.fixed_result_calls[0];
                call.buffers.iter_mut().find(|buffer| buffer.offset == call.buffer_offset).unwrap().width_bytes -= 1;
            }
        }
        changed.rebind_sidecars();
        assert_code(&changed, CheckerRejectionCode::V2407AbiOrStackInvalid);
    }
}

#[test]
fn commitment_helper_results_require_owned_copy_extent_source_and_domain() {
    let source = "module owned_commitment;\npub fn build(value: u64) -> Commitment<u64> { return commitment::commit(value); }\npub action verify(witness opening: Opening<u64>) -> u64 {  let expected = build(7); let value = commitment::open(expected, opening); require value == 7; return 0; }";
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let valid = Fixture::from_result(
            compile(source, CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() }).unwrap(),
        );
        valid.check().unwrap();
        for mutation in 0..4 {
            let mut changed = valid.clone();
            let entry = changed.record.entries.iter_mut().find(|entry| entry.name == "build").unwrap();
            match mutation {
                0 => entry.fixed_result_abi = None,
                1 => entry.fixed_result_abi.as_mut().unwrap().width_bytes = 31,
                2 => entry.fixed_result_abi.as_mut().unwrap().copy_sources.clear(),
                _ => entry.fixed_result_abi.as_mut().unwrap().type_name = "Commitment<u32>".into(),
            }
            changed.rebind_sidecars();
            assert_code(&changed, CheckerRejectionCode::V2407AbiOrStackInvalid);
        }
        let abi = valid.record.entries.iter().find(|entry| entry.name == "build").unwrap().fixed_result_abi.as_ref().unwrap();
        let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
        let extent = elf
            .instructions
            .iter()
            .find(|instruction| {
                abi.copy_ranges.iter().any(|range| range.contains(instruction.address)) && instruction.word == 0x0200_0613
            })
            .unwrap();
        let mut changed = valid.clone();
        changed.replace_machine_word(extent.address, 0x01f0_0613);
        assert_code(&changed, CheckerRejectionCode::V2407AbiOrStackInvalid);
    }
}

#[test]
fn packed_hash_case_is_independently_bound_after_all_sidecar_hashes_are_rebound() {
    fn replace(value: &mut Value, from: &str, to: &str) {
        match value {
            Value::String(text) if text == from => *text = to.into(),
            Value::Array(values) => values.iter_mut().for_each(|value| replace(value, from, to)),
            Value::Object(values) => values.values_mut().for_each(|value| replace(value, from, to)),
            _ => {}
        }
    }
    for ty in ["Hash", "Address", "[Hash; 1]", "(Hash, ())"] {
        let source = format!("module packed_case_binding;\npub action verify(witness expected: Commitment<{ty}>, witness opening: Opening<{ty}>) -> u64 {{  let value = commitment::open(expected, opening); let actual = commitment::commit(value); require actual == expected; return 0; }}");
        let valid = Fixture::from_source(&source);
        valid.check().unwrap();
        let mut changed = valid.clone();
        let mut typed = serde_json::to_value(&changed.record.typed_semantics).unwrap();
        for wrapper in ["Commitment", "Opening"] {
            replace(&mut typed, &format!("{wrapper}<{ty}>"), &format!("{wrapper}<{}>", ty.to_lowercase()));
        }
        changed.record.typed_semantics = serde_json::from_value(typed).unwrap();
        changed.rebind_layered_identities();
        let error = check_bundle_values(
            &changed.artifact,
            &changed.metadata,
            &changed.record,
            &changed.source_map,
            &CheckerBudgets::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, CheckerRejectionCode::V2420TypedMachineBindingInvalid, "{ty}: {error:?}");
    }
}

#[test]
fn authenticated_i32_openings_require_both_sign_extension_instructions() {
    let valid = Fixture::from_source(
        r#"module signed_opening;
pub action verify(witness expected: Commitment<i32>, witness opening: Opening<i32>) -> u64 {
    let value = commitment::open(expected, opening);
    require value < 0;
    return 0;
}"#,
    );
    valid.check().unwrap();
    let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
    let verified = valid
        .record
        .blocks
        .iter()
        .find(|block| block.machine_label.as_deref().is_some_and(|label| label.starts_with(".Lcommitment_opening_verified_")))
        .unwrap();
    let shift = elf
        .instructions
        .iter()
        .find(|instruction| verified.range.contains(instruction.address) && instruction.word == 0x4202_d293)
        .expect("srai t0, t0, 32 after authenticating the opening");
    // Remove either shift, then replace arithmetic shift with a logical one.
    for (address, word) in [(shift.address - 4, 0x13), (shift.address, 0x13), (shift.address, shift.word ^ (1 << 30))] {
        let mut changed = valid.clone();
        changed.replace_machine_word(address, word);
        assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
    }
}

#[test]
fn committed_aggregates_bind_width_domain_authentication_and_materialized_source() {
    for (ty, width, predicate) in [("[u8; 16]", 16u32, "value[0] == 7"), ("(u64, [u8; 2])", 10u32, "value.0 == 7")] {
        let source = format!("module checked_committed_aggregate;\npub action verify(witness expected: Commitment<{ty}>, witness opening: Opening<{ty}>) -> u64 {{  let value = commitment::open(expected, opening); require {predicate}; return 0; }}");
        let valid = Fixture::from_source(&source);
        assert!(valid.check().is_ok());
        let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
        let marker = |prefix: &str| {
            valid
                .record
                .blocks
                .iter()
                .find(|block| {
                    block.owner_entry == "action:verify"
                        && block.machine_label.as_deref().is_some_and(|label| label.starts_with(prefix))
                })
                .unwrap()
        };
        let opening = marker(".Lcommitment_opening_header_ready_");
        let verified = marker(".Lcommitment_opening_verified_");
        let guard = elf
            .instructions
            .iter()
            .find(|instruction| {
                opening.range.start <= instruction.address
                    && instruction.address < verified.range.start
                    && instruction.word & 0x000f_ffff == 0x0000_0593
                    && instruction.word >> 20 == width
            })
            .expect("fixed-width size guard");
        let mut changed = valid.clone();
        changed.replace_machine_word(guard.address, (guard.word & 0x000f_ffff) | ((width + 1) << 20));
        assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);

        let domain = elf
            .instructions
            .iter()
            .find(|instruction| instruction.address < opening.range.start && instruction.word == 0x0430_0293)
            .expect("first packed domain byte");
        let mut changed = valid.clone();
        changed.replace_machine_word(domain.address, domain.word ^ (1 << 20));
        assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);

        let compare = elf
            .control_flow
            .iter()
            .find(|flow| {
                opening.range.start <= flow.address && flow.address < verified.range.start && flow.target == verified.range.start
            })
            .unwrap();
        let branch = elf.instructions.iter().find(|instruction| instruction.address == compare.address).unwrap();
        let mut changed = valid.clone();
        changed.replace_machine_word(branch.address, branch.word ^ (1 << 12));
        assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);

        let source_pointer = elf
            .instructions
            .iter()
            .find(|instruction| {
                verified.range.start <= instruction.address
                    && instruction.address < verified.range.end
                    && instruction.word & 0x000f_ffff == if ty == "u64" { 0x0001_3e83 } else { 0x0001_3503 }
            })
            .expect("post-authentication opening pointer load");
        let mut changed = valid.clone();
        changed.replace_machine_word(source_pointer.address, source_pointer.word & !(31 << 15));
        assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
        if ty == "u64" {
            let byte = elf
                .instructions
                .iter()
                .find(|instruction| {
                    verified.range.start <= instruction.address
                        && instruction.address < verified.range.end
                        && instruction.word == 0x000e_c303
                })
                .expect("scalar opening first byte");
            let mut changed = valid.clone();
            changed.replace_machine_word(byte.address, byte.word | (1 << 20));
            assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
        } else {
            let extent = elf
                .instructions
                .iter()
                .find(|instruction| {
                    verified.range.start <= instruction.address
                        && instruction.address < verified.range.end
                        && instruction.word & 0x000f_ffff == 0x0000_0613
                        && instruction.word >> 20 == width
                })
                .expect("authenticated result copy width");
            let mut changed = valid.clone();
            changed.replace_machine_word(extent.address, (extent.word & 0x000f_ffff) | ((width + 1) << 20));
            assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
        }
    }
}

#[test]
fn authenticated_array_copy_cannot_substitute_digest_bytes_for_the_opening() {
    use ckb_testtool::{
        ckb_hash::blake2b_256,
        ckb_types::{bytes::Bytes, packed, prelude::*},
    };
    let source = "module committed_payload_binding;\npub action verify(witness expected: Commitment<[u8; 16]>, witness opening: Opening<[u8; 16]>) -> u64 {  let value = commitment::open(expected, opening); require value[0] == 7; return 0; }";
    let valid = Fixture::from_source(source);
    let opening = hex::decode("08000000000000004800000000000000").unwrap();
    let mut preimage = b"CellScriptPackedHashV0\0[u8; 16]\0".to_vec();
    preimage.extend_from_slice(&16u32.to_le_bytes());
    preimage.extend_from_slice(&opening);
    let expected = blake2b_256(&preimage);
    assert_eq!(opening[0], 8);
    assert_eq!(expected[0], 7);
    let mut payload = b"CSARGv1\0".to_vec();
    payload.extend_from_slice(&expected);
    payload.extend_from_slice(&16u32.to_le_bytes());
    payload.extend_from_slice(&opening);
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
    assert!(valid.check().is_ok());
    assert_eq!(ckb_script_runner::execute_cellscript_script(&valid.artifact, &fixture).exit_code, 5);
    let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
    let verified = valid
        .record
        .blocks
        .iter()
        .find(|block| block.machine_label.as_deref().is_some_and(|label| label.starts_with(".Lcommitment_opening_verified_")))
        .unwrap();
    let pointer = elf
        .instructions
        .iter()
        .find(|instruction| verified.range.contains(instruction.address) && instruction.word & 0x000f_ffff == 0x0001_3503)
        .unwrap();
    let mut changed = valid.clone();
    // Both pointers are valid. Redirect the materialization load to the first
    // parameter's digest, while authenticating the original opening unchanged.
    changed.replace_machine_word(pointer.address, pointer.word & 0x000f_ffff);
    assert_eq!(ckb_script_runner::execute_cellscript_script(&changed.artifact, &fixture).exit_code, 0);
    assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
    if let Some(output) = std::env::var_os("CELLSCRIPT_MATERIALIZATION_POC_OUTPUT") {
        let output = std::path::PathBuf::from(output);
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(output.join("main.cell"), source).unwrap();
        std::fs::write(output.join("main.elf"), &changed.artifact).unwrap();
        std::fs::write(output.join("main.elf.meta.json"), canonical_bytes(&changed.metadata).unwrap()).unwrap();
        std::fs::write(output.join("main.elf.lowering.json"), canonical_bytes(&changed.record).unwrap()).unwrap();
        std::fs::write(output.join("main.elf.sourcemap.json"), canonical_bytes(&changed.source_map).unwrap()).unwrap();
    }
}

#[test]
fn a_type_spelling_beyond_the_nesting_bound_is_rejected_without_being_followed() {
    let valid = Fixture::new();
    valid.check().unwrap();
    // The compiler admits 31 nested type brackets. A record that claims more
    // is rejected before any layout traversal, and one deep enough to exhaust
    // the host stack is rejected the same way instead of being followed.
    for depth in [33usize, 200_000] {
        let mut changed = valid.clone();
        let entry = changed.record.typed_semantics.entries.iter_mut().find(|entry| entry.id == "action:main").unwrap();
        entry.params[0].ty = format!("{}u64{}", "(".repeat(depth), ")".repeat(depth));
        changed.rebind_layered_identities();
        assert_eq!(changed.check(), Err(CheckerRejectionCode::V2419TypedSemanticsInvalid), "a parameter type {depth} brackets deep");
    }
}
