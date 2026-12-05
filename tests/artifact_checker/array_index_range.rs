use super::*;

const MARKER: &str = ".Lchecked_array_range_";

fn marker(block: &cellscript_artifact_checker::LoweringBlock) -> bool {
    block.allocated_lifecycle_labels.iter().any(|label| label.starts_with(MARKER))
}

#[test]
fn array_index_range_binds_the_actual_unsigned_guard_and_retained_span() {
    let source = r#"module array_edges;
public action verify(witness index: u64, witness expected: u128, witness masks: [u128; 8]) {
    if index < 8 {
        let selected = masks[index];
        require selected == expected;
    } else {
        require expected == 0;
    }
}"#;
    let options = CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() };
    let result = compile(source, options.clone()).unwrap();
    use cellscript::EntryWitnessArg as Arg;
    use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};
    let values = (0..8u128).map(|i| (1 << (68 + i)) | i).collect::<Vec<_>>();
    let bytes = values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
    let check_inputs = |result: &CompileResult, expect_bounds| {
        for (index, expected, exit) in
            [(0, values[0], 0), (7, values[7], 0), (8, 0, if expect_bounds { 2 } else { 0 }), (u64::MAX, 0, 0), (7, values[7] ^ 1, 5)]
        {
            let witness = result.metadata.actions[0]
                .entry_witness_args(&[Arg::U64(index), Arg::U128(expected), Arg::Bytes(bytes.clone())])
                .unwrap();
            let mut transaction = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            transaction.current_type_script_input_indices = vec![0];
            transaction.witnesses =
                vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(witness)).pack()).build().as_bytes()];
            let outcome = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &transaction);
            assert_eq!(outcome.exit_code, exit, "index {index}");
        }
    };
    check_inputs(&result, false);
    let valid = Fixture::from_result(result);
    assert_eq!(valid.check(), Ok(()));
    let head = valid.record.blocks.iter().find(|block| marker(block)).unwrap().range.start;
    let parsed = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
    let word = |pc| parsed.instructions.iter().find(|i| i.address == pc).unwrap().word;
    let guard = parsed
        .control_flow
        .iter()
        .find(|edge| edge.target == head && word(edge.address) & 0x707f == 0x6063)
        .map_or(head - 4, |edge| edge.address);
    assert!(matches!(word(guard) & 0x707f, 0x6063 | 0x7063), "guard {guard:x}");
    let check_proof = |fixture: &Fixture| {
        let error = check_bundle_values(
            &fixture.artifact,
            &fixture.metadata,
            &fixture.record,
            &fixture.source_map,
            &CheckerBudgets::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
        assert!(error.message.contains("fixed array index"), "{error}");
    };
    for (address, replacement) in [
        (guard - 4, (word(guard - 4) & 0xfff) | (9 << 20)),
        (guard, word(guard) ^ (1 << 13)),
        (head, word(head) & 0x000f_ffff),
        (head + 24, word(head + 24) ^ (1 << 15)),
        (head + 28, word(head + 28) ^ (1 << 20)),
    ] {
        let mut changed = valid.clone();
        changed.replace_machine_word(address, replacement);
        check_proof(&changed);
    }
    // The exact-size guard still reads its original slot. Changing that slot's
    // incoming ABI source must also invalidate the range proof.
    let extent_offset = word(head) >> 20;
    let spill = parsed
        .instructions
        .iter()
        .find(|instruction| {
            let word = instruction.word;
            let offset = (word >> 25) << 5 | (word >> 7 & 31);
            instruction.address < head && word & 0x01ff_f07f == 0x00e1_3023 && offset == extent_offset
        })
        .unwrap()
        .address;
    let mut changed = valid.clone();
    changed.replace_machine_word(spill, (word(spill) & !(31 << 20)) | (12 << 20));
    check_proof(&changed);
    let mut stripped = valid.clone();
    for block in &mut stripped.record.blocks {
        block.allocated_lifecycle_labels.retain(|label| !label.starts_with(MARKER));
    }
    stripped.rebind_sidecars();
    check_proof(&stripped);
    stripped.replace_machine_word(head + 24, word(head + 24) ^ (1 << 15));
    check_proof(&stripped);

    let insufficient = compile(&source.replace("index < 8", "index < 9"), options.clone()).unwrap();
    assert!(!insufficient.verified_lowering_record.as_ref().unwrap().blocks.iter().any(marker));
    check_inputs(&insufficient, true);

    let larger = source.replace("index < 8", "index < 128").replace("[u128; 8]", "[u128; 128]");
    let larger = compile(&larger, options).unwrap();
    assert!(larger.verified_lowering_record.as_ref().unwrap().blocks.iter().any(marker));
    larger.validate().unwrap();
}
