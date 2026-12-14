// SPDX-License-Identifier: MIT
use super::*;
use cellscript_artifact_checker::{
    code_origin::SuppliedInputCell,
    transcript::{
        execution::{Capture, Expected, Program},
        message::{Frame, Mode, Part, SigningTranscript},
        Operation, Personalization, Span,
    },
    CheckerBudgets, EvidenceState,
};
use ckb_testtool::ckb_script::ScriptGroupType;
use ckb_vm::{CoreMachine, Memory};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, rc::Rc, sync::Arc};

const SOURCE: &str = r#"
module ordered_calls;
pub action verify(witness mode: u64, witness expected: Hash) {
    if mode == 0 {
        require ckb::raw_transaction_hash_without_cell_deps() == expected;
    } else if mode == 1 {
        require ckb::transaction_blake2b_gather([(16, 4)], b"P", b"S") == expected;
    } else if mode == 2 {
        for i in 0..2 {
            require ckb::transaction_blake2b_personalized(
                [(16, 4), (i, 0)], b"P", b"S", b"lane",
            ) == expected;
        }
    } else {
        require ckb::transaction_blake2b_personalized(
            [(16, 130, "u32-le"), (0, 0, "u64-le"), (16, 4, "u64-le")], b"P", b"S", b"lane",
        ) == expected;
    }
}
"#;

fn compile_program(diagnostics: CompilerDiagnostics) -> (cellscript::CompileResult, Arc<Program>) {
    let result = cellscript::compile_with_executable_surface_policy(
        SOURCE,
        CompileOptions { diagnostics, target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();

    let (report, program) = Program::admit(
        &result.artifact_bytes,
        &serde_json::to_vec(&result.metadata).unwrap(),
        &serde_json::to_vec(result.verified_lowering_record.as_ref().unwrap()).unwrap(),
        &serde_json::to_vec(result.source_artifact_map.as_ref().unwrap()).unwrap(),
        &CheckerBudgets::default(),
    )
    .unwrap();
    assert_eq!(report.ckb_vm_evidence, EvidenceState::NotExecuted);
    assert_eq!(program.sites(), result.metadata.runtime.signing_transcripts);
    assert_eq!(program.locations().len(), 4);
    (result, Arc::new(program))
}

fn mode_of(op: &Operation) -> u64 {
    match op {
        Operation::RawWithoutCellDeps(_) => 0,
        Operation::Packed(s) if s.personalization == Personalization::CkbDefaultHash => 1,
        Operation::Packed(s) if s.frames.is_empty() => 2,
        Operation::Packed(_) => 3,
    }
}

fn message(mode: u64, offset: u32) -> SigningTranscript {
    let frame = if mode == 3 { Frame::U32Le } else { Frame::Raw };
    let mut parts = vec![Part { span: Span { offset: 16, length: if mode == 3 { 130 } else { 4 } }, frame }];
    if mode != 1 {
        parts.push(Part { span: Span { offset, length: 0 }, frame: if mode == 3 { Frame::U64Le } else { Frame::Raw } });
    }
    if mode == 3 {
        parts.push(Part { span: Span { offset: 16, length: 4 }, frame: Frame::U64Le });
    }
    let personalization = if mode == 1 { b"ckb-default-hash".to_vec() } else { b"lane".to_vec() };
    SigningTranscript { mode: Mode::Blake2b256 { personalization }, prefix: b"P".to_vec(), suffix: b"S".to_vec(), parts }
}

fn reference(mode: u64, tx: &ckb_testtool::ckb_types::core::TransactionView) -> [u8; 32] {
    if mode == 0 {
        let raw = tx.data().raw().as_builder().cell_deps(packed::CellDepVec::default()).build();
        return cellscript::ckb_blake2b256(raw.as_slice());
    }
    let domain: &[u8] = if mode == 1 { b"ckb-default-hash" } else { b"lane" };
    let mut state = blake2b_simd::Params::new().hash_length(32).personal(domain).to_state();
    state.update(b"P");
    if mode == 3 {
        state.update(&130u32.to_le_bytes());
        state.update(&tx.data().as_slice()[16..146]);
        state.update(&0u64.to_le_bytes());
        state.update(&4u64.to_le_bytes());
    }
    state.update(&tx.data().as_slice()[16..20]);
    state.update(b"S");
    state.finalize().as_bytes().try_into().unwrap()
}

#[derive(Clone, Copy, Debug)]
enum Case {
    Correct,
    WrongSite,
    Reversed,
    Truncated,
    Padded,
    AnotherTransaction,
    WrongDigest,
    TooMany,
    WrongOffset,
    WrongSyscall,
    WrongSize,
    WrongRemaining,
    WrongBytes,
    BadStatus,
    MissingRead,
    MissingReply,
}

fn check_path(result: &cellscript::CompileResult, program: &Arc<Program>, mode: u64, case: Case) {
    let site = program.sites().iter().position(|op| mode_of(op) == mode).unwrap();
    let witness = |value| {
        let payload =
            result.metadata.actions[0].entry_witness_args(&[EntryWitnessArg::U64(mode), EntryWitnessArg::Hash(value)]).unwrap();
        packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()
    };
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.witnesses = vec![witness([0; 32])];
    let (execution, checked) = ckb_script_runner::execute_cellscript_script_with_observer(
        &result.artifact_bytes,
        &fixture,
        |tx, _| tx.as_advanced_builder().set_witnesses(vec![witness(reference(mode, &tx)).pack()]).build(),
        |ctx, tx, script| {
            let raw = tx.data();
            let mut packed = raw.as_slice().to_vec();
            let limit = if matches!(case, Case::TooMany) { 1 } else { 2 };
            let capture = Rc::new(RefCell::new(program.capture(&result.artifact_bytes, &packed, limit).unwrap()));
            let observer = capture.clone();
            let resume = program.locations()[site].resume;
            // Change only what the independent observer sees. The real
            // transaction, VM result and returned digest stay identical.
            let mut reply = None;
            let trace = cost_trace::with_root_observer(
                Box::new(move |vm, pc| {
                    let mut regs: [u64; 32] = vm.registers().try_into().unwrap();
                    let returned = reply.take();
                    if returned.is_some() {
                        match case {
                            Case::MissingReply => return,
                            Case::BadStatus => regs[10] = 1,
                            _ => {}
                        }
                    }
                    let request = regs[17] == 2051
                        && regs[12] == 16
                        && vm.memory_mut().load_bytes(pc, 4).unwrap().as_ref() == 0x73u32.to_le_bytes();
                    if request {
                        reply = Some((regs[10], regs[11]));
                        match case {
                            Case::MissingRead => return,
                            Case::WrongSyscall => regs[17] = 2074,
                            Case::WrongOffset => regs[12] += 1,
                            _ => {}
                        }
                    }
                    let ok = observer.borrow_mut().step(pc, &regs, |ptr, out| {
                        let bytes = vm.memory_mut().load_bytes(ptr, out.len() as u64).unwrap();
                        out.copy_from_slice(&bytes);
                        if (pc == resume && matches!(case, Case::WrongDigest))
                            || (request && matches!(case, Case::WrongSize))
                            || (returned.is_some_and(|(_, size)| ptr == size) && matches!(case, Case::WrongRemaining))
                            || (returned.is_some_and(|(dest, _)| ptr == dest) && matches!(case, Case::WrongBytes))
                        {
                            out[0] ^= 1;
                        }
                        true
                    });
                    if matches!(
                        case,
                        Case::Correct
                            | Case::Reversed
                            | Case::WrongSite
                            | Case::Truncated
                            | Case::Padded
                            | Case::AnotherTransaction
                            | Case::WrongDigest
                    ) {
                        ok.unwrap();
                    }
                }),
                || cost_trace::measure(ctx, tx, script, ScriptGroupType::Type, 100_000_000),
            );
            assert_eq!(trace.status, "measured", "{:?}", trace.unavailable_reason);
            assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
            assert_eq!(trace.exit_code, Some(0));
            assert_eq!(trace.vms.len(), 1);
            assert_eq!(trace.vms[0].program_sha256, hex::encode(Sha256::digest(&result.artifact_bytes)));
            let capture: Capture = Rc::into_inner(capture).unwrap().into_inner();
            let point = tx.inputs().get(0).unwrap().previous_output();
            let (output, data) = ctx.get_cell(&point).unwrap();
            let supplied =
                [SuppliedInputCell { out_point: point.as_slice().try_into().unwrap(), output: output.as_slice(), data: &data }];
            let mut first = message(mode, 0);
            let second = message(mode, 1);
            if matches!(case, Case::Padded) {
                let Mode::Blake2b256 { personalization } = &mut first.mode else { unreachable!() };
                personalization.push(0);
                assert_eq!(first.evaluate(&packed).unwrap(), message(mode, 0).evaluate(&packed).unwrap());
            }
            let selected = if matches!(case, Case::WrongSite) { (site + 1) % 4 } else { site };
            let mut expected = if mode == 0 {
                vec![Expected::RawWithoutCellDeps {
                    site: selected,
                    supplied: &supplied,
                    lock_hash: output.lock().calc_script_hash().unpack(),
                }]
            } else {
                vec![Expected::Packed { site: selected, transcript: &first }]
            };
            if mode == 2 {
                expected.push(Expected::Packed { site, transcript: &second });
            }
            match case {
                Case::Reversed => expected.reverse(),
                Case::Truncated | Case::TooMany => expected.truncate(1),
                Case::AnotherTransaction => *packed.last_mut().unwrap() ^= 1,
                _ => {}
            }
            let review = capture.finish(&packed, &expected);
            if matches!(case, Case::Correct) {
                let review = review.unwrap();
                assert_eq!(review.artifact_hash, program.artifact_hash());
                assert_eq!(review.calls.len(), expected.len());
                assert!(review.calls.iter().all(|call| call.site == site && call.digest == reference(mode, tx)));
                for call in &review.calls {
                    let counts = (call.transaction_reads, call.transaction_bytes);
                    match mode {
                        0 => {
                            let tail = tx.data().raw().as_slice().len() - 36 - 37 * tx.cell_deps().len();
                            assert_eq!(counts, (1 + (36 + tail).div_ceil(128), 48 + tail));
                        }
                        // Probe, first 123 bytes, next seven and a repeated four.
                        3 => assert_eq!(counts, (4, 134)),
                        _ => assert_eq!(counts, (2, 4)),
                    }
                }
                if mode == 2 {
                    assert_ne!(review.calls[0].descriptor, review.calls[1].descriptor);
                }
                true
            } else {
                review.is_err()
            }
        },
    );
    assert_eq!(execution.exit_code, 0, "{execution:?}");
    assert!(checked, "{mode} {case:?}");
}

#[test]
fn personalized_observation_replays_all_branches_and_repeated_sites() {
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let (result, program) = compile_program(diagnostics);
        for mode in 0..4 {
            check_path(&result, &program, mode, Case::Correct);
            check_path(&result, &program, mode, Case::WrongSite);
        }
        for case in [
            Case::WrongOffset,
            Case::WrongSyscall,
            Case::WrongSize,
            Case::WrongRemaining,
            Case::WrongBytes,
            Case::BadStatus,
            Case::MissingRead,
            Case::MissingReply,
        ] {
            check_path(&result, &program, 3, case);
        }
        for case in [Case::Reversed, Case::Truncated, Case::Padded, Case::AnotherTransaction, Case::WrongDigest, Case::TooMany] {
            check_path(&result, &program, 2, case);
        }
    }
}

#[test]
fn personalized_observation_rejects_unbound_or_interrupted_vm_events() {
    let (result, program) = compile_program(CompilerDiagnostics::default());
    let elf = &result.artifact_bytes;
    let packed = b"measured transaction";
    let mut other = elf.clone();
    *other.last_mut().unwrap() ^= 1;
    assert!(program.capture(&other, packed, 1).is_err());
    for limit in [0, cellscript_artifact_checker::transcript::execution::MAX_CALLS + 1] {
        assert!(program.capture(elf, packed, limit).is_err());
    }
    let capture = || program.capture(elf, packed, 1).unwrap();
    let index = |mode| program.sites().iter().position(|op| mode_of(op) == mode).unwrap();
    let raw = program.locations()[index(0)];
    let gather = program.locations()[index(1)];
    let mut regs = [0; 32];
    assert!(capture().finish(packed, &[]).is_err());
    // A return inside a valid caller block is insufficient. It must be
    // the first instruction after the corresponding checked call.
    for address in [raw.resume - 4, raw.resume + 4, gather.resume] {
        regs[1] = address;
        let mut stream = capture();
        assert!(stream.step(raw.entry, &regs, |_, _| panic!()).is_err());
        regs[1] = raw.resume;
        assert!(stream.step(raw.entry, &regs, |_, _| panic!()).is_err());
    }
    let mut stream = capture();
    stream.step(raw.entry, &regs, |_, _| panic!()).unwrap();
    assert!(stream.step(raw.entry, &regs, |_, _| panic!()).is_err());
    let mut stream = capture();
    stream.step(raw.entry, &regs, |_, _| panic!()).unwrap();
    regs[10] = 1;
    assert!(stream.step(raw.resume, &regs, |_, _| panic!()).is_err());
    let mut stream = capture();
    regs[10] = 0;
    stream.step(raw.entry, &regs, |_, _| panic!()).unwrap();
    assert!(stream.step(raw.resume, &regs, |_, _| false).is_err());
    regs[1] = gather.resume;
    regs[10] = 16;
    let mut stream = capture();
    let mut reads = 0;
    assert!(stream
        .step(gather.entry, &regs, |address, out| {
            reads += 1;
            assert_eq!(address, 8);
            out.copy_from_slice(&33u64.to_le_bytes());
            true
        })
        .is_err());
    assert_eq!(reads, 1);
}
