//! Compare the selected source, exact runtime calls and returned number
//! for checked little-endian windows, including a retained library.
use super::{ckb_script_runner, compile_checked_bytes, cost_trace, Bytes, CompilerDiagnostics};
use cellscript::ckb_abi::{decode_source_view, source, syscall};
use ckb_testtool::{
    ckb_script::ScriptGroupType,
    ckb_types::{packed, prelude::*},
};
use ckb_vm::{CoreMachine, Memory};
use std::{cell::RefCell, rc::Rc};

fn check_program(field: &str, bytes: &[u8], diagnostics: CompilerDiagnostics) -> cellscript::CompileResult {
    let mut checks = String::new();
    for (offset, width) in [(4, 4), (0, 8), (2, 16)] {
        let mut expected = [0; 16];
        expected[..width].copy_from_slice(&bytes[1 + offset..1 + offset + width]);
        checks.push_str(&format!(
            "let part{width} = read_word(slot, field, window, {offset}, {width}, false);
             let good{width} = match part{width}.result {{ Number::Value(n) => n == {}, _ => false, }};
             require good{width} else Invalid::Value;\n",
            u128::from_le_bytes(expected)
        ));
    }
    let program = format!(
        "module checked_numbers;
         error Invalid {{ Value = 91, Bounds = 92, Width = 93, }}
         use cellscript::checked_bytes::{{ByteField, ByteStatus, Number, Region, Window, read_word}};
         pub action verify() {{
             let slot = source::group_input_view(0);
             let field = ByteField::{field};
             let window = new Window {{ region: Region::From(1), length: 18, }};
             let outside = read_word(slot, field, window, 3, 16, false);
             let bounds = match outside.result {{ Number::Error(e) => e == ByteStatus::OutOfBounds, _ => false, }};
             require bounds else Invalid::Bounds;
             let wide = read_word(slot, field, window, 18446744073709551615, 17, false);
             let width = match wide.result {{ Number::Error(e) => e == ByteStatus::WrongLength, _ => false, }};
             require width else Invalid::Width;
             {checks}
         }}"
    );
    compile_checked_bytes(&program, diagnostics)
}

#[test]
fn words_use_only_the_selected_group_and_validated_extent() {
    let bytes = Bytes::from((0..23).map(|i| 0x80 + i).collect::<Vec<u8>>());
    // Each preceding optional Bytes includes its own four-byte length.
    for (field, payload_start) in [("Data", 0), ("RawWitness", 0), ("Lock", 20), ("InputType", 29), ("OutputType", 40)] {
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
        fixture.current_type_script_input_indices = vec![1];
        let wrap = |payload: Bytes| {
            if payload_start == 0 {
                return payload;
            }
            let lock = if field == "Lock" { payload.clone() } else { Bytes::from(vec![1; 5]) };
            let input = if field == "InputType" { payload.clone() } else { Bytes::from(vec![2; 7]) };
            let output = if field == "OutputType" { payload } else { Bytes::from(vec![3; 9]) };
            packed::WitnessArgs::new_builder()
                .lock(Some(lock).pack())
                .input_type(Some(input).pack())
                .output_type(Some(output).pack())
                .build()
                .as_bytes()
        };
        let decoy = Bytes::from(vec![0x55; bytes.len()]);
        fixture.inputs[0].data = decoy.clone();
        fixture.inputs[1].data = if field == "Data" { bytes.clone() } else { decoy.clone() };
        fixture.witnesses = vec![wrap(decoy.clone()), wrap(if field == "Data" { decoy } else { bytes.clone() })];
        let (family, call, source_bytes) = if field == "Data" {
            ("cell_data", syscall::LOAD_CELL_DATA, &fixture.inputs[1].data)
        } else {
            ("witness", syscall::LOAD_WITNESS, &fixture.witnesses[1])
        };
        let mut framing = Vec::new();
        if payload_start != 0 {
            framing.extend([0, 4, 8, 12]);
            for offset in source_bytes[4..16].chunks_exact(4) {
                framing.push(u64::from(u32::from_le_bytes(offset.try_into().unwrap())));
            }
        }
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let program = check_program(field, &bytes, diagnostics);
            let record = program.verified_lowering_record.as_ref().unwrap();
            let mut entries = Vec::new();
            for family in ["cell_data", "witness"] {
                for (suffix, width) in [("u8", 1), ("u32_le", 4), ("u64_le", 8)] {
                    let name = format!("runtime:__ckb_{family}_{suffix}");
                    if let Some(start) = record.blocks.iter().filter(|b| b.owner_entry == name).map(|b| b.range.start).min() {
                        entries.push((start, family, width));
                    }
                }
            }
            let seen = Rc::new(RefCell::new(Vec::new()));
            let log = seen.clone();
            let raw = source_bytes.clone();
            let header = framing.clone();
            let mut pending_load: Option<(u64, u64, u64, u64)> = None;
            let mut pending_word: Option<(u64, u64, usize)> = None;
            let mut windows = Vec::<std::ops::Range<u64>>::new();
            let (execution, trace) = ckb_script_runner::execute_cellscript_script_with_observer(
                &program.artifact_bytes,
                &fixture,
                |tx, _| tx,
                |ctx, tx, script| {
                    cost_trace::with_root_observer(
                        Box::new(move |vm, pc| {
                            let r: [u64; 32] = vm.registers().try_into().unwrap();
                            // Cache fills can include more bytes than the selected scalar.
                            // Validate the complete copy and its source before admitting it.
                            if let Some((dest, length, offset, requested)) = pending_load.take() {
                                assert_eq!(r[10], 0);
                                let count = vm.memory_mut().load_bytes(length, 8).unwrap();
                                let remaining = u64::from_le_bytes(count.as_ref().try_into().unwrap());
                                let tail = &raw[offset as usize..];
                                assert_eq!(remaining, tail.len() as u64);
                                let n = requested.min(remaining);
                                if n != 0 {
                                    let copied = vm.memory_mut().load_bytes(dest, n).unwrap();
                                    assert_eq!(copied.as_ref(), &tail[..n as usize]);
                                    windows.push(offset..offset + n);
                                }
                            }
                            if let Some((resume, offset, width)) = pending_word
                                && pc == resume
                            {
                                pending_word = None;
                                assert_eq!(r[11], 0);
                                let end = offset + width as u64;
                                assert!(windows.iter().any(|w| w.start <= offset && end <= w.end));
                                let mut value = [0; 8];
                                value[..width].copy_from_slice(&raw[offset as usize..end as usize]);
                                assert_eq!(r[10], u64::from_le_bytes(value));
                                if width != 4 || !header.contains(&offset) {
                                    log.borrow_mut().push((width, offset));
                                }
                            }
                            for &(entry, actual_family, width) in &entries {
                                if pc != entry {
                                    continue;
                                }
                                assert_eq!(actual_family, family);
                                assert_eq!(decode_source_view(r[10]), Some((source::GROUP_INPUT, 0)));
                                assert!(pending_word.replace((r[1], r[11], width)).is_none());
                            }
                            if matches!(r[17], syscall::LOAD_CELL_DATA | syscall::LOAD_WITNESS)
                                && vm.memory_mut().load_bytes(pc, 4).unwrap().as_ref() == 0x73u32.to_le_bytes()
                            {
                                assert_eq!((r[17], r[14], r[13]), (call, source::GROUP_INPUT, 0));
                                let count = vm.memory_mut().load_bytes(r[11], 8).unwrap();
                                let requested = u64::from_le_bytes(count.as_ref().try_into().unwrap());
                                pending_load = Some((r[10], r[11], r[12], requested));
                            }
                        }),
                        || cost_trace::measure(ctx, tx, script, ScriptGroupType::Type, 100_000_000),
                    )
                },
            );
            assert_eq!(execution.exit_code, 0, "{field}: {execution:?}");
            assert_eq!(trace.status, "measured", "{:?}", trace.unavailable_reason);
            assert_eq!(trace.exit_code, Some(0));
            assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
            let start = payload_start + 1;
            let expected = [(4, start + 4), (8, start), (8, start + 10), (8, start + 2)];
            assert_eq!(*seen.borrow(), expected, "{field}, {diagnostics}");
        }
    }
}
