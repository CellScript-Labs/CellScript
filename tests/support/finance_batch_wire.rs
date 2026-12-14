//! The SDK supplies the bytes. The Type VM supplies both the logical exact
//! reads and the physical LOAD_WITNESS windows (which can include prefetch).
use super::{
    concentrated_multi_batch as multi, concentrated_ordered_batch as ordered, price_at_tick, FundingChange, PoolBalances,
    RangeLiquidityChange, TickIndex, TickRange,
};
use cellscript::{
    ckb_abi::{decode_source_view, source, syscall},
    runtime_errors::CellScriptRuntimeError,
    witness_payload::{WitnessBytesOwner, WitnessBytesViewType},
    CompileOptions, CompileResult, CompilerDiagnostics, ExecutableSurfacePolicy,
};
use cellscript_artifact_checker::ProtocolFailureIdentity;
use ckb_testtool::{
    ckb_script::ScriptGroupType,
    ckb_types::{bytes::Bytes, packed, prelude::*},
};
use ckb_vm::{CoreMachine, Memory};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, fs, path::Path, rc::Rc};

#[allow(dead_code)]
#[path = "ckb_script_runner.rs"]
mod ckb_script_runner;
#[allow(dead_code)]
#[path = "cost_measurement.rs"]
mod cost_measurement;
#[allow(dead_code)]
#[path = "cost_trace.rs"]
mod cost_trace;
#[path = "finance_batch_wire_failures.rs"]
mod failures;
#[path = "finance_batch_wire_payload.rs"]
mod payload;
#[path = "finance_batch_wire_sdk.rs"]
mod sdk;

const WIRE: &str = include_str!("finance_batch_wire_schema.inc");

const HAND: &str = r#"new BatchOperationWire {
    kind: witness::u64_le(tape, base),
    owner: witness::u64_le(tape, base + 8),
    selector: witness::u64_le(tape, base + 16),
    recipient: witness::u64_le(tape, base + 24),
    amount: witness::u64_le(tape, base + 32),
    bound: witness::u64_le(tape, base + 40),
    price_limit: (witness::u64_le(tape, base + 48) as u128)
        + (witness::u64_le(tape, base + 56) as u128) * 18446744073709551616,
    closing_tick: witness::u64_le(tape, base + 64),
    steps: witness::u64_le(tape, base + 72),
    gross: witness::u64_le(tape, base + 80),
    payout: witness::u64_le(tape, base + 88),
}"#;

fn market(id: u8) -> multi::Market {
    let pool = [id; 32];
    let ticks = TickIndex::reconstruct(pool, [0; 32], []).unwrap();
    let change = ticks
        .range_liquidity_update(RangeLiquidityChange {
            range: TickRange::new(4036, 4156, 1).unwrap(),
            current: 4096,
            amount: 7000,
            funding: FundingChange::Add,
            active_before: 0,
            growth: [0; 2],
        })
        .unwrap();
    let balances = PoolBalances {
        price: price_at_tick(4096).unwrap(),
        tick: 4096,
        liquidity: 7000,
        root: change.next_root,
        principal: [100; 2],
        position_fees: [0; 2],
        protocol_fees: [0; 2],
        growth: [0; 2],
        surplus: [0; 2],
        revision: 1,
    };
    multi::Market {
        pool,
        assets: [[1; 32], [2; 32]],
        fee: 30,
        spacing: 1,
        deployment: [3; 32],
        balances,
        index: ticks.apply_range_update(&change).unwrap(),
    }
}

fn sdk_rows() -> [Vec<u8>; 2] {
    let amounts = [23, 41];
    let m = market(9);
    let ordered = ordered::prepare(
        m.pool,
        m.balances,
        m.index,
        m.fee,
        &[[100; 2]],
        &[ordered::Operation { owner: 0, action: ordered::Action::Donate(amounts) }],
    )
    .unwrap();
    let multi = multi::prepare(
        vec![market(8), market(9)],
        vec![vec![100; 2]],
        &[0, 1].map(|pool| multi::Operation { owner: 0, action: multi::Action::Donate { pool, amounts } }),
    )
    .unwrap();
    // Donations append no proofs. The final Multi row names pool one.
    assert_eq!((ordered::OPERATION_BYTES, multi::ROW_BYTES), (96, 104));
    let short = &ordered.tape[ordered.tape.len() - 96..];
    let long = &multi.tape[multi.tape.len() - 104..];
    assert_eq!(short, &long[..96]);
    assert_eq!(&long[96..], &1u64.to_le_bytes());
    [short.to_vec(), long.to_vec()]
}

fn compile(body: &str, diagnostics: CompilerDiagnostics) -> CompileResult {
    compile_with_declarations("", body, diagnostics)
}

fn compile_with_declarations(declarations: &str, body: &str, diagnostics: CompilerDiagnostics) -> CompileResult {
    compile_at(declarations, body, diagnostics, 0, 3)
}

fn compile_at(declarations: &str, body: &str, diagnostics: CompilerDiagnostics, index: usize, base: usize) -> CompileResult {
    let source = format!(
        "module witness_wire;
error Decode {{ Short = 111, First = 112, }}
{WIRE}
{declarations}
pub action verify() {{
    let tape = source::input({index});
    let base: u64 = {base};
    {body}
}}"
    );
    compile_program(&source, diagnostics)
}

fn compile_program(source: &str, diagnostics: CompilerDiagnostics) -> CompileResult {
    let result = cellscript::compile_with_executable_surface_policy(
        source,
        CompileOptions { diagnostics, target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    inspect(&result);
    result
}

fn inspect(result: &CompileResult) {
    result.validate().unwrap();
    cellscript_artifact_checker::interface::inspect_bundle(
        &result.artifact_bytes,
        &serde_json::to_vec(&result.metadata).unwrap(),
        &serde_json::to_vec(result.verified_lowering_record.as_ref().unwrap()).unwrap(),
        &serde_json::to_vec(result.source_artifact_map.as_ref().unwrap()).unwrap(),
        &cellscript_artifact_checker::CheckerBudgets::default(),
    )
    .unwrap();
}

fn fixture(row: &[u8]) -> ckb_script_runner::CkbVmFixture {
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.witnesses = vec![Bytes::from([&[0xfa, 0xfb, 0xfc][..], row].concat())];
    fixture
}

fn exit(result: &CompileResult, row: &[u8]) -> i64 {
    ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture(row)).exit_code
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Reads {
    offsets: Vec<u64>,
    words: Vec<u64>,
    // Successful word count at the return boundary and the caller's bytes.
    records: Vec<(usize, Vec<u8>)>,
    requests: usize,
    windows: Vec<WitnessWindow>,
    // Bounded readers return the status before the caller propagates it.
    rejected: Option<(u64, u64)>,
    protocol_exit: Option<ProtocolFailureIdentity>,
    // EXIT while a reader is active distinguishes an exact read failure
    // from a later policy check with the same numeric status.
    termination: Option<(i8, Option<u64>)>,
}

#[derive(Debug, PartialEq, Eq)]
struct WitnessWindow {
    start: u64,
    requested: u64,
    remaining: u64,
}

impl WitnessWindow {
    fn copied(&self) -> u64 {
        self.requested.min(self.remaining)
    }

    fn covers_word(&self, offset: u64) -> bool {
        self.start <= offset && offset + 8 <= self.start + self.copied()
    }
}

#[derive(Clone, Copy)]
enum Outcome {
    Returned(i8),
    ShortWord(u64),
    RejectedWord(u64, CellScriptRuntimeError),
}

#[derive(Clone, Copy)]
enum WordReader {
    Raw,
    Bounded { view: WitnessBytesViewType, start: u64 },
}

impl WordReader {
    const LOCK: Self =
        Self::Bounded { view: WitnessBytesViewType { owner: WitnessBytesOwner::Lock, maximum: multi::ROW_BYTES as u64 }, start: 20 };

    fn entry(self) -> &'static str {
        match self {
            Self::Raw => "runtime:__ckb_witness_u64_le",
            Self::Bounded { .. } => "runtime:__ckb_witness_bounded_u64_le",
        }
    }

    fn offset(self, regs: &[u64; 32]) -> u64 {
        match self {
            Self::Raw => regs[11],
            Self::Bounded { view, .. } => {
                assert_eq!((regs[11], regs[12]), (view.owner.tag(), view.maximum));
                regs[13]
            }
        }
    }

    fn absolute(self, offset: u64) -> u64 {
        match self {
            Self::Raw => offset,
            Self::Bounded { start, .. } => start + offset,
        }
    }

    // Use Molecule independently of the SDK's witness payload selector.
    fn payload(self, witness: &Bytes) -> Option<Bytes> {
        let Self::Bounded { view, .. } = self else { return Some(witness.clone()) };
        let bytes = if view.owner == WitnessBytesOwner::Raw {
            witness.clone()
        } else {
            let args = packed::WitnessArgs::from_slice(witness).ok()?;
            match view.owner {
                WitnessBytesOwner::Lock => args.lock(),
                WitnessBytesOwner::Entry => args.input_type(),
                WitnessBytesOwner::OutputType => args.output_type(),
                WitnessBytesOwner::Raw => unreachable!(),
            }
            .to_opt()?
            .raw_data()
        };
        (bytes.len() as u64 <= view.maximum).then_some(bytes)
    }

    fn is_payload_load(self, offset: u64, bytes: u64) -> bool {
        let Self::Bounded { view, start } = self else { return false };
        if (offset, bytes) == (0, 0) {
            return false;
        }
        if view.owner == WitnessBytesOwner::Raw {
            return true;
        }
        (offset, bytes) != (0, 16) && (offset, bytes) != (start - 4, 4)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct PathObservation {
    reads: Reads,
    cycles: u64,
    instructions: u64,
    stack: u64,
}

fn observe(result: &CompileResult, row: &[u8], offsets: &[u64]) -> PathObservation {
    observe_path(result, row, offsets, Outcome::Returned(0))
}

fn observe_path(result: &CompileResult, row: &[u8], offsets: &[u64], outcome: Outcome) -> PathObservation {
    observe_witness(result, &fixture(row), Coordinate::Input(0), WordReader::Raw, offsets, outcome)
}

#[derive(Clone, Copy)]
enum Coordinate {
    Input(usize),
    GroupInput(usize),
}

impl Coordinate {
    fn resolve(self, fixture: &ckb_script_runner::CkbVmFixture) -> (usize, (u64, u64)) {
        match self {
            Self::Input(index) => (index, (source::INPUT, index as u64)),
            Self::GroupInput(index) => {
                // Membership is defined by the fixture. The VM indexes a
                // group in transaction order, independent of insertion order.
                let absolute = (0..fixture.inputs.len())
                    .filter(|i| fixture.current_type_script_input_indices.contains(i))
                    .nth(index)
                    .expect("missing fixture group member");
                (absolute, (source::GROUP_INPUT, index as u64))
            }
        }
    }
}

fn observe_witness(
    result: &CompileResult,
    fixture: &ckb_script_runner::CkbVmFixture,
    coordinate: Coordinate,
    reader: WordReader,
    offsets: &[u64],
    outcome: Outcome,
) -> PathObservation {
    let (exit, failed, rejected) = match outcome {
        Outcome::Returned(status) => (status, None, None),
        Outcome::ShortWord(offset) => (i8::try_from(CellScriptRuntimeError::SyscallFailed.code()).unwrap(), Some(offset), None),
        Outcome::RejectedWord(offset, error) => (i8::try_from(error.code()).unwrap(), None, Some((offset, error.code()))),
    };
    let record = result.verified_lowering_record.as_ref().unwrap();
    // Resolve machine locations through the checked owner and typed block.
    // A numeric exit can also originate in a reader or runtime check.
    let protocol_exits = record
        .verifier_failure_exits
        .iter()
        .filter_map(|exit| {
            let block = record.blocks.iter().find(|b| b.id == exit.block_id)?;
            let owner = record.typed_semantics.entries.iter().find(|e| e.id == block.owner_entry)?;
            let typed = owner.blocks.iter().find(|b| Some(b.id) == block.lowering_block_id)?;
            let identity = typed.runtime_error.as_ref()?.protocol.as_ref()?;
            assert_eq!(exit.code, i32::from(identity.exit as u8));
            Some((exit.address, identity.clone()))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let entry = record.blocks.iter().filter(|block| block.owner_entry == reader.entry()).map(|block| block.range.start).min().unwrap();
    // The independent artifact checker has verified the call, restored sp
    // and buffer extent. Observe the result before the caller projects it.
    let returns = record
        .entries
        .iter()
        .filter(|entry| entry.id == "action:verify")
        .flat_map(|entry| &entry.fixed_result_calls)
        .map(|call| (call.receive_range.start, u64::from(call.buffer_offset), u64::from(call.width_bytes)))
        .collect::<Vec<_>>();
    let reads = Rc::new(RefCell::new(Reads::default()));
    let log = reads.clone();
    let (index, expected) = coordinate.resolve(fixture);
    let witness = fixture.witnesses[index].clone();
    let payload = reader.payload(&witness);
    let mut pending_load: Option<(u64, u64, u64, u64)> = None;
    let mut pending_word: Option<(u64, u64)> = None;
    let (execution, trace) = ckb_script_runner::execute_cellscript_script_with_observer(
        &result.artifact_bytes,
        fixture,
        |tx, _| tx,
        |ctx, tx, script| {
            assert_eq!(tx.witnesses().get(index).unwrap().raw_data(), witness);
            cost_trace::with_root_observer(
                Box::new(move |vm, pc| {
                    let regs: [u64; 32] = vm.registers().try_into().unwrap();
                    if let Some(identity) = protocol_exits.get(&pc) {
                        assert!(log.borrow_mut().protocol_exit.replace(identity.clone()).is_none());
                    }
                    for &(receive, offset, width) in &returns {
                        if pc == receive {
                            assert_eq!(regs[10], 0, "fixed record return status");
                            assert!(pending_load.is_none() && pending_word.is_none());
                            let address = regs[2].checked_add(offset).unwrap();
                            let bytes = vm.memory_mut().load_bytes(address, width).unwrap();
                            let mut reads = log.borrow_mut();
                            let completed = reads.words.len();
                            reads.records.push((completed, bytes.to_vec()));
                        }
                    }
                    // The instruction after LOAD_WITNESS sees the status,
                    // remaining length and the bytes actually copied.
                    if let Some((dest, length, start, requested)) = pending_load.take() {
                        assert_eq!(regs[10], 0, "LOAD_WITNESS status");
                        let bytes = vm.memory_mut().load_bytes(length, 8).unwrap();
                        let remaining = u64::from_le_bytes(bytes.as_ref().try_into().unwrap());
                        let start_index = usize::try_from(start).unwrap();
                        let tail = &witness[start_index.min(witness.len())..];
                        assert_eq!(remaining, tail.len() as u64);
                        let window = WitnessWindow { start, requested, remaining };
                        if window.copied() > 0 {
                            let copied = vm.memory_mut().load_bytes(dest, window.copied()).unwrap();
                            assert_eq!(copied.as_ref(), &tail[..window.copied() as usize]);
                        }
                        log.borrow_mut().windows.push(window);
                    }
                    // Cache hits have no syscall of their own. Inspect the
                    // return from the checked wrapper for every logical word.
                    if let Some((resume, offset)) = pending_word
                        && pc == resume
                    {
                        pending_word = None;
                        let mut reads = log.borrow_mut();
                        if regs[11] == 0 {
                            let bytes = payload.as_deref().expect("read from absent, oversized or malformed field");
                            assert_eq!(regs[10], word(bytes, offset as usize), "word at {offset}");
                            assert!(reads.windows.iter().any(|window| window.covers_word(reader.absolute(offset))));
                            reads.words.push(regs[10]);
                        } else {
                            assert!(matches!(reader, WordReader::Bounded { .. }));
                            assert_eq!(regs[10], 0, "rejected word returned a value");
                            assert!(reads.rejected.replace((offset, regs[11])).is_none());
                        }
                    }
                    if pc == entry {
                        assert_eq!(decode_source_view(regs[10]), Some(expected), "logical witness coordinate");
                        let offset = reader.offset(&regs);
                        assert!(pending_word.replace((regs[1], offset)).is_none());
                        log.borrow_mut().offsets.push(offset);
                    }
                    if matches!(regs[17], syscall::LOAD_WITNESS | syscall::EXIT)
                        && vm.memory_mut().load_bytes(pc, 4).unwrap().as_ref() == 0x73u32.to_le_bytes()
                    {
                        if regs[17] == syscall::EXIT {
                            let termination = (regs[10] as i8, pending_word.map(|(_, offset)| offset));
                            assert!(log.borrow_mut().termination.replace(termination).is_none());
                            return;
                        }
                        assert_eq!((regs[14], regs[13]), expected, "physical witness coordinate");
                        let bytes = vm.memory_mut().load_bytes(regs[11], 8).unwrap();
                        let count = u64::from_le_bytes(bytes.as_ref().try_into().unwrap());
                        if reader.is_payload_load(regs[12], count) {
                            let (_, offset) = pending_word.expect("unexpected payload read outside the bounded reader");
                            assert_eq!((regs[12], count), (reader.absolute(offset), 8));
                            let bytes = payload.as_deref().expect("attempted read without a valid payload");
                            assert!(offset + count <= bytes.len() as u64, "load crosses the selected payload boundary");
                        }
                        pending_load = Some((regs[10], regs[11], regs[12], count));
                        log.borrow_mut().requests += 1;
                    }
                }),
                || cost_trace::measure(ctx, tx, script, ScriptGroupType::Type, 100_000_000),
            )
        },
    );
    assert_eq!(execution.exit_code, i64::from(exit));
    assert_eq!(trace.status, "measured", "{:?}", trace.unavailable_reason);
    assert_eq!(trace.exit_code, Some(exit));
    assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
    assert_eq!(trace.vms.len(), 1);
    let root = &trace.vms[0];
    assert_eq!(root.program_sha256, hex::encode(Sha256::digest(&result.artifact_bytes)));
    let reads = Rc::into_inner(reads).unwrap().into_inner();
    assert_eq!(reads.termination, Some((exit, failed)));
    if let Some(identity) = &reads.protocol_exit {
        assert_eq!(identity.exit, exit);
    }
    assert_eq!(reads.rejected, rejected);
    let attempted = failed.or(rejected.map(|(offset, _)| offset));
    assert!(reads.offsets.iter().copied().eq(offsets.iter().copied().chain(attempted)), "{reads:?}");
    assert_eq!(reads.words.len(), offsets.len());
    assert!(!reads.windows.is_empty());
    if let Some(start) = failed {
        let window = reads.windows.last().expect("short word requires an attempted load");
        assert_eq!(window.start, start);
        assert!(window.requested >= 8 && window.remaining < 8);
        assert!(!reads.windows.iter().any(|window| window.covers_word(start)));
    }
    assert_eq!(reads.requests, reads.windows.len());
    assert_eq!(root.syscalls.get(&syscall::LOAD_WITNESS).copied().unwrap_or_default(), reads.requests as u64);
    assert_eq!(root.syscalls.get(&syscall::EXIT), Some(&1));
    PathObservation {
        reads,
        cycles: trace.authoritative_cycles.unwrap(),
        instructions: root.instructions.values().sum(),
        stack: root.observed_stack_bytes,
    }
}

// The finance helper has an extra call for the two price limbs. A direct
// projection can eliminate it. Compare returned values and logical order
// exactly, and allow fewer loads and lower cost in the shipping compiler.
fn compare_business(before: &PathObservation, after: &PathObservation, diagnostics: CompilerDiagnostics) {
    assert_eq!(before.reads.offsets, after.reads.offsets);
    assert_eq!(before.reads.words, after.reads.words);
    assert_eq!(before.reads.termination, after.reads.termination);
    if diagnostics == CompilerDiagnostics::default() {
        let bytes = |reads: &Reads| reads.windows.iter().map(WitnessWindow::copied).sum::<u64>();
        assert!(
            after.reads.requests <= before.reads.requests
                && bytes(&after.reads) <= bytes(&before.reads)
                && after.cycles <= before.cycles
                && after.instructions <= before.instructions
                && after.stack <= before.stack,
            "finance {before:?}, projected {after:?}"
        );
    }
}

fn compare_short_words(
    original: &CompileResult,
    typed: &CompileResult,
    row: &[u8],
    offsets: &[u64],
    compare: impl Fn(&PathObservation, &PathObservation),
) {
    for (index, offset) in offsets.iter().copied().enumerate() {
        // Exactly absent and one byte short. In particular, a complete
        // Ordered record is missing precisely the final Multi pool word.
        for available in [0, 7] {
            let prefix = &row[..index * 8 + available];
            let read = |result| observe_path(result, prefix, &offsets[..index], Outcome::ShortWord(offset));
            compare(&read(original), &read(typed));
        }
    }
}

fn check_row(row: &[u8], manual: bool) -> String {
    let base = if manual { HAND } else { "witness::decode_at::<BatchOperationWire>(tape, base)" };
    let mut body = String::from("require BASE == 96; require EXTENDED == 104;\n");
    let projected = if row.len() == 104 {
        let full = if manual {
            format!("new MultiBatchOperationWire {{ operation: {HAND}, pool: witness::u64_le(tape, base + 96), }}")
        } else {
            "witness::decode_at::<MultiBatchOperationWire>(tape, base)".to_owned()
        };
        body.push_str(&format!("let decoded = {full}; require decoded.pool == {};\n", word(row, 96)));
        "decoded.operation"
    } else {
        body.push_str(&format!("let decoded = {base};\n"));
        "decoded"
    };
    check_fields(&mut body, row, projected);
    for (name, offset) in [("amount", 32), ("bound", 40)] {
        body.push_str(&format!("require ({projected}.{name} as u128) == {};\n", word(row, offset)));
    }
    body
}

fn check_fields(body: &mut String, row: &[u8], projected: &str) {
    for (name, start) in [
        ("kind", 0),
        ("owner", 8),
        ("selector", 16),
        ("recipient", 24),
        ("amount", 32),
        ("bound", 40),
        ("closing_tick", 64),
        ("steps", 72),
        ("gross", 80),
        ("payout", 88),
    ] {
        body.push_str(&format!("require {projected}.{name} == {};\n", word(row, start)));
    }
    let limit = u128::from_le_bytes(row[48..64].try_into().unwrap());
    body.push_str(&format!("require {projected}.price_limit == {limit};\n"));
}

#[derive(Debug, Clone, Copy)]
enum BusinessReader {
    Finance,
    Projected,
    Decoded,
}

// Compare the real business reader (including its Q64 helper and u128
// amounts) with two ways of producing the same business type.
// Keep the separate raw wire control above to isolate abstraction cost.
fn business_reader(row: &[u8], reader: BusinessReader, diagnostics: CompilerDiagnostics, index: usize, base: usize) -> CompileResult {
    let root = tempfile::tempdir().unwrap();
    let finance = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/finance");
    for (module, file) in [
        ("finance_concentrated_batch", "concentrated-batch/src/lib.cell"),
        ("finance_layouts", "layouts/src/lib.cell"),
        ("finance_concentrated_fee_policy", "concentrated-fee-policy/src/main.cell"),
    ] {
        fs::copy(finance.join(file), root.path().join(format!("{module}.cell"))).unwrap();
    }
    let (imports, helper, read, pool) = match reader {
        BusinessReader::Finance => {
            ("read_batch_operation", "", "read_batch_operation", "witness::u64_le(source::input(proof_index), base + 96)")
        }
        BusinessReader::Decoded => (
            "BatchOperation",
            r#"fn convert(proof_index: u64, offset: u64) -> BatchOperation {
                let tape = source::input(proof_index);
                let row = witness::decode_at::<BatchOperationWire>(tape, offset);
                return new BatchOperation {
                    kind: row.kind,
                    owner: row.owner,
                    selector: row.selector,
                    recipient: row.recipient,
                    amount: row.amount as u128,
                    bound: row.bound as u128,
                    price_limit: row.price_limit,
                    closing_tick: row.closing_tick,
                    steps: row.steps,
                    gross: row.gross,
                    payout: row.payout,
                };
            }"#,
            "convert",
            "witness::view_at::<MultiBatchOperationWire>(source::input(proof_index), base).pool",
        ),
        BusinessReader::Projected => (
            "BatchOperation",
            r#"fn project(proof_index: u64, offset: u64) -> BatchOperation {
                let tape = source::input(proof_index);
                return new BatchOperation {
                    kind: witness::view_at::<BatchOperationWire>(tape, offset).kind,
                    owner: witness::view_at::<BatchOperationWire>(tape, offset).owner,
                    selector: witness::view_at::<BatchOperationWire>(tape, offset).selector,
                    recipient: witness::view_at::<BatchOperationWire>(tape, offset).recipient,
                    amount: witness::view_at::<BatchOperationWire>(tape, offset).amount as u128,
                    bound: witness::view_at::<BatchOperationWire>(tape, offset).bound as u128,
                    price_limit: witness::view_at::<BatchOperationWire>(tape, offset).price_limit,
                    closing_tick: witness::view_at::<BatchOperationWire>(tape, offset).closing_tick,
                    steps: witness::view_at::<BatchOperationWire>(tape, offset).steps,
                    gross: witness::view_at::<BatchOperationWire>(tape, offset).gross,
                    payout: witness::view_at::<BatchOperationWire>(tape, offset).payout,
                };
            }"#,
            "project",
            "witness::view_at::<MultiBatchOperationWire>(source::input(proof_index), base).pool",
        ),
    };
    let mut body = format!("let proof_index: u64 = {index}; let operation = {read}(proof_index, base);\n");
    if row.len() == 104 {
        body.push_str(&format!("let selected = {pool}; require selected == {};\n", word(row, 96)));
    }
    check_fields(&mut body, row, "operation");
    let entry = root.path().join("main.cell");
    fs::write(
        &entry,
        format!(
            "module wire_business;
             use finance_concentrated_batch::{imports};
             {WIRE}
             {helper}
             pub action verify() {{ let base: u64 = {base}; {body} }}"
        ),
    )
    .unwrap();
    compile_linked(&entry, diagnostics)
}

fn compile_linked(entry: &Path, diagnostics: CompilerDiagnostics) -> CompileResult {
    let result = cellscript::compile_path_with_executable_surface_policy(
        entry.to_str().unwrap(),
        CompileOptions { diagnostics, target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
        None,
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    inspect(&result);
    result
}

// Derive the business layout independently from the SDK row. Only two
// fields widen. The price already occupies two words. Pool is a later read.
fn check_business_return(result: &CompileResult, path: &PathObservation, row: &[u8], diagnostics: CompilerDiagnostics) {
    let reads = &path.reads;
    let caller = result.verified_lowering_record.as_ref().unwrap().entries.iter().find(|e| e.id == "action:verify").unwrap();
    if caller.fixed_result_calls.is_empty() {
        // Inlining can remove the call and the materialized result.
        assert_eq!(diagnostics, CompilerDiagnostics::default());
        assert!(reads.records.is_empty());
        return;
    }
    assert_eq!(caller.fixed_result_calls.len(), 1);
    assert_eq!(caller.fixed_result_calls[0].width_bytes, 112);
    if reads.words.len() < 12 {
        assert!(reads.records.is_empty(), "partial operation escaped its helper");
        return;
    }
    let mut expected = row[..32].to_vec();
    for offset in [32, 40] {
        expected.extend_from_slice(&u128::from(word(row, offset)).to_le_bytes());
    }
    expected.extend_from_slice(&row[48..96]);
    assert_eq!(expected.len(), 112);
    assert_eq!(reads.records, [(12, expected)]);
}

#[test]
fn business_conversion_matches_the_finance_reader() {
    let [ordered, multi] = sdk_rows();
    let mut high = multi.clone();
    // Exercise zero extension independently of the SDK's business limits.
    high[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
    high[40..48].copy_from_slice(&(1u64 << 63).to_le_bytes());
    high[48..64].copy_from_slice(&0xfedc_ba98_7654_3210_0123_4567_89ab_cdef_u128.to_le_bytes());
    for row in [ordered, multi, high] {
        let offsets: Vec<_> = (3..3 + row.len() as u64).step_by(8).collect();
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let original = business_reader(&row, BusinessReader::Finance, diagnostics, 0, 3);
            let before = observe(&original, &row, &offsets);
            check_business_return(&original, &before, &row, diagnostics);
            for reader in [BusinessReader::Projected, BusinessReader::Decoded] {
                let typed = business_reader(&row, reader, diagnostics, 0, 3);
                let after = observe(&typed, &row, &offsets);
                check_business_return(&typed, &after, &row, diagnostics);
                compare_business(&before, &after, diagnostics);
                eprintln!(
                    "wire {} bytes {diagnostics}, finance vs {reader:?} (reads, cycles, instructions, stack) {before:?} {after:?}, ELF {} {}",
                    row.len(),
                    original.artifact_bytes.len(),
                    typed.artifact_bytes.len(),
                );
                compare_short_words(&original, &typed, &row, &offsets, |before, after| {
                    check_business_return(&original, before, &row, diagnostics);
                    check_business_return(&typed, after, &row, diagnostics);
                    compare_business(before, after, diagnostics);
                });
            }
        }
    }
}

fn word(row: &[u8], start: usize) -> u64 {
    u64::from_le_bytes(row[start..start + 8].try_into().unwrap())
}

#[test]
fn returned_wire_records_match_the_sdk_bytes_before_any_field_comparison() {
    let [ordered, multi] = sdk_rows();
    for diagnostics in
        [CompilerDiagnostics::default().without(cellscript::OptimizationPass::Inlining), CompilerDiagnostics::without_optimizations()]
    {
        for (ty, row, kind) in
            [("BatchOperationWire", &ordered, "decoded.kind"), ("MultiBatchOperationWire", &multi, "decoded.operation.kind")]
        {
            let declaration = format!(
                "fn read_row(offset: u64) -> {ty} {{
                    return witness::decode_at::<{ty}>(source::input(0), offset);
                }}"
            );
            let body = format!("let decoded = read_row(base); require {kind} == {};", word(row, 0));
            let program = compile_with_declarations(&declaration, &body, diagnostics);
            let offsets: Vec<_> = (3..3 + row.len() as u64).step_by(8).collect();
            // Run the very same ELF again with a distinct pattern in every
            // word after kind. No source expression inspects those fields.
            let mut varied = row.to_vec();
            for (index, byte) in varied.iter_mut().enumerate().skip(8) {
                *byte = 0x80 | index as u8;
            }
            for input in [row, &varied] {
                let completed = observe(&program, input, &offsets);
                assert_eq!(completed.reads.records, [(offsets.len(), input.to_vec())]);
            }
            let (&last, prior) = offsets.split_last().unwrap();
            for missing in [1, 8] {
                let short = observe_path(&program, &row[..row.len() - missing], prior, Outcome::ShortWord(last));
                assert!(short.reads.records.is_empty(), "incomplete {ty} returned a record");
            }
        }
    }
}

#[test]
fn wire_rows_match_sdk_and_handwritten_machine_reads() {
    let [short, long] = sdk_rows();
    // Distinct, high-bit words make swapped fields and a lost high limb visible.
    let sentinel: Vec<_> = (0..13u64).flat_map(|i| (0x8000_0000_0000_0000 + i).to_le_bytes()).collect();
    for row in [short, long, sentinel] {
        let offsets: Vec<_> = (3..3 + row.len() as u64).step_by(8).collect();
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let hand = compile(&check_row(&row, true), diagnostics);
            let typed = compile(&check_row(&row, false), diagnostics);
            assert_eq!(hand.artifact_bytes.len(), typed.artifact_bytes.len(), "wire ELF size for {} bytes", row.len());
            assert_eq!(observe(&hand, &row, &offsets), observe(&typed, &row, &offsets));
            compare_short_words(&hand, &typed, &row, &offsets, |before, after| assert_eq!(before, after));
        }
    }
}

fn swap_tapes() -> [(Vec<u8>, usize, usize); 2] {
    use super::concentrated_swaps::{Amount, Direction, Request};

    let request = Request {
        direction: Direction::BToA,
        amount: Amount::ExactInput { gross: 12, minimum_output: 1 },
        price_limit: price_at_tick(4140).unwrap(),
        fee_bps: 30,
        step_limit: 1,
    };
    let m = market(9);
    let single = ordered::prepare(
        m.pool,
        m.balances,
        m.index,
        m.fee,
        &[[100; 2]; 2],
        &[
            ordered::Operation { owner: 0, action: ordered::Action::Pay { recipient: 1, asset: ordered::AssetSide::B, amount: 7 } },
            ordered::Operation { owner: 1, action: ordered::Action::Swap(request) },
        ],
    )
    .unwrap();
    let multiple = multi::prepare(
        vec![market(8), market(9)],
        vec![vec![100; 2]; 2],
        &[
            multi::Operation { owner: 0, action: multi::Action::Donate { pool: 0, amounts: [23, 41] } },
            multi::Operation { owner: 1, action: multi::Action::Swap { pool: 1, request } },
        ],
    )
    .unwrap();
    // Two wallets with two u128 balances each. Multi also encodes two
    // asset hashes and the two asset indices of each of two pools.
    let wallets = 2 * 2 * 16;
    let ordered_base = 8 + wallets + ordered::OPERATION_BYTES;
    let multi_base = multi::HEADER_BYTES + 2 * 32 + 2 * 2 * 8 + wallets + multi::ROW_BYTES;
    assert_eq!(&single.tape[..8], b"CSBATCH1");
    assert_eq!(&multiple.tape[..8], b"CSBATCH2");
    let shared = &single.tape[ordered_base..ordered_base + ordered::OPERATION_BYTES];
    assert_eq!(&multiple.tape[multi_base..multi_base + ordered::OPERATION_BYTES], shared);
    assert_eq!(word(&multiple.tape, multi_base + 96), 1);
    assert_eq!([word(shared, 0), word(shared, 8), word(shared, 16)], [0, 1, 1]);
    assert_eq!([word(shared, 32), word(shared, 40)], [12, 1]);
    assert_eq!(&shared[48..64], &request.price_limit.to_le_bytes());
    assert_eq!(word(shared, 64), single.successor.tick);
    assert_eq!(word(shared, 72), 1);
    assert_eq!([word(shared, 80), word(shared, 88)], single.trades[0]);

    [(single.tape, ordered_base, ordered::OPERATION_BYTES), (multiple.tape, multi_base, multi::ROW_BYTES)]
}

#[test]
fn second_swap_in_full_sdk_tapes_uses_the_trailing_witness_and_stops_before_proofs() {
    for (tape, base, width) in swap_tapes() {
        assert_eq!(tape.len(), base + width + super::concentrated_settlement::STEP_BYTES);
        let row = &tape[base..base + width];
        let offsets: Vec<_> = (base as u64..(base + width) as u64).step_by(8).collect();
        // Absolute witness 2 is outside the input list. Neither ordinary
        // input's witness may satisfy a read from the trailing tape.
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
        fixture.witnesses = vec![Bytes::from(vec![0; tape.len()]), Bytes::from(vec![1; tape.len()]), Bytes::copy_from_slice(&tape)];
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let measure = |manual| {
                let reader = compile_at("", &check_row(row, manual), diagnostics, 2, base);
                let path = observe_witness(&reader, &fixture, Coordinate::Input(2), WordReader::Raw, &offsets, Outcome::Returned(0));
                (reader.artifact_bytes.len(), path)
            };
            assert_eq!(measure(true), measure(false), "full {width}-byte row at {base} {diagnostics}");
            compare_swap_business(&fixture, row, base, &offsets, diagnostics);
        }
    }
}

// Match the business ABI on the actual second swap. Keep the two complete
// decoy witnesses while cutting the real one inside the price and at the
// last byte of each record. A short pool must follow the common return.
fn compare_swap_business(
    fixture: &ckb_script_runner::CkbVmFixture,
    row: &[u8],
    base: usize,
    offsets: &[u64],
    diagnostics: CompilerDiagnostics,
) {
    let readers = [BusinessReader::Finance, BusinessReader::Projected, BusinessReader::Decoded]
        .map(|reader| business_reader(row, reader, diagnostics, 2, base));
    let tape = &fixture.witnesses[2];
    let mut ends = vec![tape.len(), base + row.len(), base + 55, base + 63, base + 95];
    if row.len() == multi::ROW_BYTES {
        ends.extend([base + 96, base + 103]);
    }
    for end in ends {
        let mut input = fixture.clone();
        input.witnesses[2] = tape.slice(..end);
        let count = ((end - base) / 8).min(offsets.len());
        let outcome = offsets.get(count).map_or(Outcome::Returned(0), |&at| Outcome::ShortWord(at));
        let run = |program: &CompileResult| {
            let path = observe_witness(program, &input, Coordinate::Input(2), WordReader::Raw, &offsets[..count], outcome);
            check_business_return(program, &path, row, diagnostics);
            path
        };
        let before = run(&readers[0]);
        for program in &readers[1..] {
            compare_business(&before, &run(program), diagnostics);
        }
    }
}

#[test]
fn wire_projection_skips_unrequested_fields_and_preserves_first_failure() {
    let row = [0u8; 104];
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let first = compile(
            "let n = witness::view_at::<MultiBatchOperationWire>(tape, base).operation.amount;
             require n == 0;",
            diagnostics,
        );
        let manual = compile("let n = witness::u64_le(tape, base + 32); require n == 0;", diagnostics);
        assert_eq!(observe(&first, &row[..40], &[35]), observe(&manual, &row[..40], &[35]));
        for end in [0, 32, 39] {
            let read = |result| observe_path(result, &row[..end], &[], Outcome::ShortWord(35));
            assert_eq!(read(&first), read(&manual));
        }
        let pool = compile("require witness::view_at::<MultiBatchOperationWire>(tape, base).pool == 0;", diagnostics);
        observe(&pool, &row, &[99]);
        observe_path(&pool, &row[..96], &[], Outcome::ShortWord(99));
        let guarded = compile(
            "require witness::view_at::<MultiBatchOperationWire>(tape, base).operation.kind == 0 else Decode::First;
             require wire::fits_at::<MultiBatchOperationWire>(witness::size(tape), base) else Decode::Short;
             require !wire::fits_at::<BatchOperationWire>(96, 18446744073709551615);",
            diagnostics,
        );
        assert_eq!(exit(&guarded, &row), 0);
        observe_path(&guarded, &row[..96], &[3], Outcome::Returned(111));
        observe_path(&guarded, &[1; 8], &[3], Outcome::Returned(112));
        let raw = compile("require witness::u64_le(tape, base) == 0 else Decode::First;", diagnostics);
        assert_eq!(exit(&guarded, &[1; 7]), exit(&raw, &[1; 7]));
    }
}

#[test]
fn selected_word_record_and_full_decode_stop_at_different_boundaries() {
    // An invalid kind must not implicitly ask for the next byte. A
    // materialized enclosing record does ask for the rest of that record
    // even if the program subsequently inspects only the first field.
    let mut row = [0u8; 104];
    row[0] = 1;
    let offsets: Vec<u64> = (3..107).step_by(8).collect();
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let scalar = compile(
            "let kind = witness::view_at::<MultiBatchOperationWire>(tape, base).operation.kind;
             require kind == 0 else Decode::First;",
            diagnostics,
        );
        let record = compile(
            "let op = witness::view_at::<MultiBatchOperationWire>(tape, base).operation;
             require op.kind == 0 else Decode::First;",
            diagnostics,
        );
        let full = compile(
            "let op = witness::decode_at::<MultiBatchOperationWire>(tape, base);
             require op.operation.kind == 0 else Decode::First;",
            diagnostics,
        );
        for end in [8, 48, 56, 96, 104] {
            let prefix = &row[..end];
            for (reader, words) in [(&scalar, 1usize), (&record, 12), (&full, 13)] {
                let completed = words.min(end / 8);
                let stop = if completed == words { Outcome::Returned(112) } else { Outcome::ShortWord(offsets[completed]) };
                observe_path(reader, prefix, &offsets[..completed], stop);
            }
        }
    }
}

#[test]
fn projected_guards_map_only_the_selected_end_before_reading() {
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let typed = compile(
            "let size = witness::size(tape);
             require wire::fits_at::<MultiBatchOperationWire>(size, base).operation.amount else Decode::Short;
             require witness::view_at::<MultiBatchOperationWire>(tape, base).operation.amount == 23 else Decode::First;
             require wire::fits_at::<MultiBatchOperationWire>(size, base).operation.price_limit else Decode::Short;
             require !wire::fits_at::<MultiBatchOperationWire>(size, 18446744073709551615).operation.amount;
             require wire::fits_at::<MultiBatchOperationWire>(size, base).operation == (size >= 99);
             require wire::fits_at::<MultiBatchOperationWire>(203, size).pool == (size <= 99);
             require wire::fits_at::<MultiBatchOperationWire>(size, base).pool == (size >= 107);",
            diagnostics,
        );
        let manual = compile(
            "let size = witness::size(tape);
             require size >= 40 && base <= size - 40 else Decode::Short;
             require witness::u64_le(tape, base + 32) == 23 else Decode::First;
             require size >= 64 && base <= size - 64 else Decode::Short;",
            diagnostics,
        );
        let mut row = [0; 104];
        for (amount, end, expected) in [
            (99, 0, 111),
            (99, 39, 111),
            (99, 40, 112),
            (23, 40, 111),
            (23, 63, 111),
            (23, 64, 0),
            (23, 95, 0),
            (23, 96, 0),
            (23, 103, 0),
            (23, 104, 0),
        ] {
            row[32] = amount;
            let offsets: &[u64] = if end < 40 { &[] } else { &[35] };
            let check = |result| observe_path(result, &row[..end], offsets, Outcome::Returned(expected));
            assert_eq!(check(&manual).reads, check(&typed).reads, "amount {amount}, length {end}");
        }
    }
}

// The following field has enough bytes to satisfy even a full Multi
// decode. Only reads within the lock itself may return a payload word.
fn lock_witness(lock: Option<Bytes>) -> Bytes {
    packed::WitnessArgs::new_builder().lock(lock.pack()).input_type(Some(Bytes::from(vec![0xa5; 112])).pack()).build().as_bytes()
}

fn compare_lock(manual: &CompileResult, typed: &CompileResult, bytes: Bytes, offsets: &[u64], outcome: Outcome) {
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.witnesses = vec![bytes];
    let run = |result: &CompileResult| {
        let path = observe_witness(result, &fixture, Coordinate::Input(0), WordReader::LOCK, offsets, outcome);
        let payload = path.reads.windows.iter().filter(|window| window.start >= 20);
        assert!(payload.map(|window| window.start).eq(offsets.iter().map(|&offset| 20 + offset)));
        (result.artifact_bytes.len(), path)
    };
    assert_eq!(run(manual), run(typed));
}

#[test]
fn bounded_projections_keep_the_lock_owner_and_the_first_failure() {
    use CellScriptRuntimeError::{
        BoundsCheckFailed, WitnessBoundExceeded, WitnessFieldAbsent, WitnessFieldTruncated, WitnessMalformed,
    };
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let reader = |expression: &str| {
            compile_with_declarations(
                &format!("fn amount(field: WitnessBytesView<lock, EXTENDED>) -> u64 {{ return {expression}; }}"),
                "let field = witness::bounded_lock(tape, EXTENDED);
                 require amount(field) == 23 else Decode::First;
                 require wire::fits_at::<BatchOperationWire>(field.size, 0) else Decode::Short;",
                diagnostics,
            )
        };
        let manual = reader("witness::u64_le(field, 32)");
        let typed = reader("witness::view_at::<MultiBatchOperationWire>(field, 0).operation.amount");
        let payload = |size, amount| {
            let mut bytes = vec![0u8; size];
            bytes[32] = amount;
            lock_witness(Some(Bytes::from(bytes)))
        };
        for (bytes, expected) in [(payload(96, 23), 0), (payload(104, 23), 0), (payload(40, 23), 111), (payload(40, 99), 112)] {
            compare_lock(&manual, &typed, bytes, &[32], Outcome::Returned(expected));
        }
        let mut truncated = payload(104, 23).to_vec();
        let end = truncated.len() as u32 + 1;
        truncated[12..16].copy_from_slice(&end.to_le_bytes());
        for (bytes, error) in [
            (payload(39, 23), BoundsCheckFailed),
            (payload(105, 23), WitnessBoundExceeded),
            (lock_witness(None), WitnessFieldAbsent),
            (lock_witness(Some(Bytes::new())), BoundsCheckFailed),
            (Bytes::from(vec![0; 16]), WitnessMalformed),
            (Bytes::from(truncated), WitnessFieldTruncated),
        ] {
            compare_lock(&manual, &typed, bytes, &[], Outcome::RejectedWord(32, error));
        }
    }
}

#[test]
fn bounded_price_reads_the_low_word_before_a_short_high_word() {
    let mut row = [0u8; 104];
    let price = 0xfedcba9876543210_0123456789abcdefu128;
    row[48..64].copy_from_slice(&price.to_le_bytes());
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let reader = |expression: &str| {
            compile(
                &format!(
                    "let field = witness::bounded_lock(tape, EXTENDED);
                      let price = {expression};
                      require price == {price} else Decode::First;"
                ),
                diagnostics,
            )
        };
        let manual = reader("(witness::u64_le(field, 48) as u128) + (witness::u64_le(field, 56) as u128) * 18446744073709551616");
        let typed = reader("witness::view_at::<MultiBatchOperationWire>(field, 0).operation.price_limit");
        for size in [48, 55, 56, 63, 64, 96, 104] {
            let bytes = lock_witness(Some(Bytes::copy_from_slice(&row[..size])));
            let short = |offset| Outcome::RejectedWord(offset, CellScriptRuntimeError::BoundsCheckFailed);
            let (offsets, outcome): (&[u64], _) = match size {
                ..56 => (&[], short(48)),
                56..64 => (&[48], short(56)),
                _ => (&[48, 56], Outcome::Returned(0)),
            };
            compare_lock(&manual, &typed, bytes, offsets, outcome);
        }
    }
}

#[test]
fn literal_field_guard_matches_the_exact_end_and_never_skips_a_failing_size_query() {
    let mut row = [0u8; 104];
    row[32] = 17;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let hand = compile(
            "let size: u64 = witness::size(tape);
             require size >= 43 else Decode::Short;
             require witness::u64_le(tape, 35) == 17 else Decode::First;",
            diagnostics,
        );
        let typed = compile(
            "require wire::fits_at::<MultiBatchOperationWire>(witness::size(tape), 3).operation.amount else Decode::Short;
             require witness::view_at::<MultiBatchOperationWire>(tape, 3).operation.amount == 17 else Decode::First;",
            diagnostics,
        );
        assert_eq!(hand.artifact_bytes.len(), typed.artifact_bytes.len());
        for n in [0, 39, 40, 96, 104] {
            let (offsets, status): (&[u64], _) = if n < 40 { (&[], 111) } else { (&[35], 0) };
            let measure = |program| observe_path(program, &row[..n], offsets, Outcome::Returned(status));
            assert_eq!(measure(&hand), measure(&typed), "{diagnostics} at length {n}");
        }
        let overflow = compile(
            "require wire::fits_at::<MultiBatchOperationWire>(witness::size(source::input(1)), 18446744073709551615).operation.amount
                else Decode::Short;",
            diagnostics,
        );
        assert_eq!(exit(&overflow, &row), i64::try_from(CellScriptRuntimeError::SyscallFailed.code()).unwrap());
    }
}

#[test]
fn literal_projection_matches_a_handwritten_absolute_offset() {
    let mut row = [0u8; 104];
    row[32] = 17;
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let hand = compile("require witness::u64_le(tape, 35) == 17;", diagnostics);
        let typed = compile("require witness::view_at::<MultiBatchOperationWire>(tape, 3).operation.amount == 17;", diagnostics);
        assert_eq!(hand.artifact_bytes.len(), typed.artifact_bytes.len());
        assert_eq!(observe(&hand, &row, &[35]), observe(&typed, &row, &[35]));
    }
}

// The importing action chooses the SourceView. The linked module owns the
// wire schema, turns the coordinate into a Lock loan, and passes it to a
// private reader. Neither index one nor the field name is enough to choose
// the correct byte range without the source tag and owner.
fn linked_amount(selector: &str, expression: &str, diagnostics: CompilerDiagnostics) -> CompileResult {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("batch_wire.cell"),
        format!(
            "module batch_wire;
            {WIRE}
            fn amount(field: WitnessBytesView<lock, EXTENDED>) -> u64 {{
                return {expression};
            }}
            pub fn projected_amount(slot: SourceView) -> u64 {{
                let field = witness::bounded_lock(slot, EXTENDED);
                return amount(field);
            }}"
        ),
    )
    .unwrap();
    let entry = root.path().join("main.cell");
    fs::write(
        &entry,
        format!(
            "module consumer;
        error Decode {{ First = 112, }}
        use batch_wire::projected_amount;
        pub action verify() {{
            require projected_amount(source::{selector}(1)) == 23 else Decode::First;
        }}"
        ),
    )
    .unwrap();
    compile_linked(&entry, diagnostics)
}

#[test]
fn linked_projection_retains_a_noncontiguous_group_coordinate_and_lock_extent() {
    let lock = |value: u64, available: usize| {
        let mut payload = vec![0u8; 32];
        payload.extend_from_slice(&value.to_le_bytes()[..available]);
        lock_witness(Some(Bytes::from(payload)))
    };
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 4, 1);
    fixture.current_type_script_input_indices = vec![1, 3];
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        for (selector, coordinate, selected, other) in
            [("input_view", Coordinate::Input(1), 1, 3), ("group_input_view", Coordinate::GroupInput(1), 3, 1)]
        {
            let manual = linked_amount(selector, "witness::u64_le(field, 32)", diagnostics);
            let typed = linked_amount(selector, "witness::view_at::<MultiBatchOperationWire>(field, 0).operation.amount", diagnostics);
            for (bytes, outcome) in [
                (lock(23, 8), Outcome::Returned(0)),
                (lock(24, 8), Outcome::Returned(112)),
                (lock(23, 7), Outcome::RejectedWord(32, CellScriptRuntimeError::BoundsCheckFailed)),
                (lock_witness(None), Outcome::RejectedWord(32, CellScriptRuntimeError::WitnessFieldAbsent)),
            ] {
                fixture.witnesses = vec![lock(99, 8); 4];
                fixture.witnesses[other] = lock(23, 8);
                fixture.witnesses[selected] = bytes;
                let offsets: &[u64] = if matches!(outcome, Outcome::Returned(_)) { &[32] } else { &[] };
                let run = |program: &CompileResult| {
                    let path = observe_witness(program, &fixture, coordinate, WordReader::LOCK, offsets, outcome);
                    (program.artifact_bytes.len(), path)
                };
                assert_eq!(run(&manual), run(&typed), "{selector} {diagnostics}");
            }
        }
    }
}

#[test]
fn packed_widths_and_projections_follow_the_selected_input() {
    // Place a u64 at an unaligned offset and use the computed width as
    // another declaration's bound. The group starts at input one.
    let schema = "
        struct Header has fixed, serializable { tag: u8, value: u64, }
        const WIDTH: u64 = encoded_size::<Header>();
        struct Frame has fixed, serializable { header: [u8; WIDTH], tail: u16, }
        const FRAME_WIDTH: u64 = encoded_size::<Frame>();
        fn value(field: WitnessBytesView<raw, WIDTH>) -> u64 {
            return witness::view_at::<Header>(field, 0).value;
        }";
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
    fixture.current_type_script_input_indices = vec![1];
    fixture.witnesses = [42u64, 91].map(|value| Bytes::from([&[0xff][..], &value.to_le_bytes()].concat())).to_vec();
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let result = compile_with_declarations(
            schema,
            "require WIDTH == 9;
             require encoded_size::<Frame>() == 11;
             require !wire::fits_at::<Frame>(witness::size(tape), 0);
             let partial = witness::bounded_raw(tape, FRAME_WIDTH);
             require partial.size == WIDTH;
             let absolute = witness::bounded_raw(tape, WIDTH);
             let grouped = witness::bounded_raw(source::group_input(0), WIDTH);
             require value(absolute) == 42;
             require value(grouped) == 91;",
            diagnostics,
        );
        assert_eq!(ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture).exit_code, 0);
    }
}

#[test]
fn wire_captures_preserve_require_purity() {
    for condition in [
        "({ let n = 96; n == 96 })",
        "({ true })",
        "wire::fits_at::<BatchOperationWire>({ let n = 96; n }, 0)",
        "wire::fits_at::<BatchOperationWire>(96, { let n = 0; n })",
    ] {
        let source = format!("module witness_wire;\n{WIRE}\npub action verify() {{ require {condition}; }}");
        let error = cellscript::compile(&source, CompileOptions::default()).unwrap_err();
        assert!(error.to_string().contains("require condition contains control flow"), "{condition}: {error}");
    }
}

#[test]
fn fixed_wire_width_rejects_dynamic_or_escaping_values() {
    for statement in [
        "let n = encoded_size::<Vec<u8>>();",
        "let n = encoded_size::<WitnessBytesView<raw, 104>>();",
        "let n = witness::view_at::<BatchOperationWire>(source::input(0), 0);",
        "let n = witness::view_at::<BatchOperationWire>(source::input(0), 0).pool;",
        "let n = wire::fits_at::<MultiBatchOperationWire>(96, 0).operation.pool;",
        "let n = wire::fits_at::<BatchOperationWire>(96, 0).amount.value;",
        "let n = wire::fits_at::<BatchOperationWire>(96, 18446744073709551616).amount;",
        "let n = wire::fits_at::<BatchOperationWire>(false, 3).amount;",
        "let n = witness::decode_at::<BatchOperationWire>(source::input(0));",
    ] {
        let source = format!("module witness_wire;\n{WIRE}\npub action verify() {{ {statement} }}");
        assert!(cellscript::compile(&source, CompileOptions::default()).is_err(), "{statement}");
    }
}
