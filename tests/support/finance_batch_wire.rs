//! The SDK supplies the bytes. The Type VM supplies both the logical exact
//! reads and the physical LOAD_WITNESS windows (which can include prefetch).
use super::{
    concentrated_multi_batch as multi, concentrated_ordered_batch as ordered, price_at_tick, FundingChange, PoolBalances,
    RangeLiquidityChange, TickIndex, TickRange,
};
use cellscript::{CompileOptions, CompileResult, CompilerDiagnostics, ExecutableSurfacePolicy};
use ckb_testtool::{ckb_script::ScriptGroupType, ckb_types::bytes::Bytes};
use ckb_vm::{CoreMachine, Memory};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, rc::Rc};

#[allow(dead_code)]
#[path = "ckb_script_runner.rs"]
mod ckb_script_runner;
#[allow(dead_code)]
#[path = "cost_measurement.rs"]
mod cost_measurement;
#[allow(dead_code)]
#[path = "cost_trace.rs"]
mod cost_trace;

const WIRE: &str = r#"
module witness_wire;
error Decode { Short = 43, First = 44, }
struct BatchOperationWire has fixed, serializable {
    kind: u64, owner: u64, selector: u64, recipient: u64,
    amount: u64, bound: u64, price_limit: u128, closing_tick: u64,
    steps: u64, gross: u64, payout: u64,
}
struct MultiBatchOperationWire has fixed, serializable {
    operation: BatchOperationWire, pool: u64,
}
const BASE: u64 = encoded_size::<BatchOperationWire>();
const EXTENDED: u64 = encoded_size::<MultiBatchOperationWire>();
"#;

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
    let source = format!(
        "{WIRE}
pub action verify() {{
    let tape = source::input(0);
    let base: u64 = 3;
    {body}
}}"
    );
    let result = cellscript::compile_with_executable_surface_policy(
        &source,
        CompileOptions { diagnostics, target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    result.validate().unwrap();
    cellscript_artifact_checker::interface::inspect_bundle(
        &result.artifact_bytes,
        &serde_json::to_vec(&result.metadata).unwrap(),
        &serde_json::to_vec(result.verified_lowering_record.as_ref().unwrap()).unwrap(),
        &serde_json::to_vec(result.source_artifact_map.as_ref().unwrap()).unwrap(),
        &cellscript_artifact_checker::CheckerBudgets::default(),
    )
    .unwrap();
    result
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
    windows: Vec<(u64, u64, u64, u64)>,
}

fn observe(result: &CompileResult, row: &[u8], offsets: &[u64]) -> (Reads, u64, u64, u64) {
    let entry = result
        .verified_lowering_record
        .as_ref()
        .unwrap()
        .blocks
        .iter()
        .filter(|block| block.owner_entry == "runtime:__ckb_witness_u64_le")
        .map(|block| block.range.start)
        .min()
        .unwrap();
    let reads = Rc::new(RefCell::new(Reads::default()));
    let log = reads.clone();
    let (execution, trace) = ckb_script_runner::execute_cellscript_script_with_observer(
        &result.artifact_bytes,
        &fixture(row),
        |tx, _| tx,
        |ctx, tx, script| {
            cost_trace::with_root_observer(
                Box::new(move |vm, pc| {
                    let regs: [u64; 32] = vm.registers().try_into().unwrap();
                    if pc == entry {
                        log.borrow_mut().offsets.push(regs[11]);
                    }
                    if regs[17] == 2074 && vm.memory_mut().load_bytes(pc, 4).unwrap().as_ref() == 0x73u32.to_le_bytes() {
                        let bytes = vm.memory_mut().load_bytes(regs[11], 8).unwrap();
                        let count = u64::from_le_bytes(bytes.as_ref().try_into().unwrap());
                        log.borrow_mut().windows.push((regs[14], regs[13], regs[12], count));
                    }
                }),
                || cost_trace::measure(ctx, tx, script, ScriptGroupType::Type, 100_000_000),
            )
        },
    );
    assert_eq!(execution.exit_code, 0);
    assert_eq!(trace.status, "measured", "{:?}", trace.unavailable_reason);
    assert_eq!(trace.exit_code, Some(0));
    assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
    assert_eq!(trace.vms.len(), 1);
    let root = &trace.vms[0];
    assert_eq!(root.program_sha256, hex::encode(Sha256::digest(&result.artifact_bytes)));
    let reads = Rc::into_inner(reads).unwrap().into_inner();
    assert_eq!(reads.offsets, offsets);
    assert!(!reads.windows.is_empty());
    for &(source, index, _, _) in &reads.windows {
        assert_eq!((source, index), (1, 0));
    }
    for &offset in offsets {
        assert!(reads
            .windows
            .iter()
            .any(|&(_, _, start, count)| { start <= offset && offset + 8 <= start + count && offset + 8 <= row.len() as u64 + 3 }));
    }
    (reads, trace.authoritative_cycles.unwrap(), root.instructions.values().sum(), root.observed_stack_bytes)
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
    body.push_str(&format!("require ({projected}.amount as u128) == {};\n", word(row, 32)));
    body
}

fn word(row: &[u8], start: usize) -> u64 {
    u64::from_le_bytes(row[start..start + 8].try_into().unwrap())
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
            assert_eq!(observe(&hand, &row, &offsets), observe(&typed, &row, &offsets));
            for end in (7..row.len()).step_by(8) {
                let original = exit(&hand, &row[..end]);
                assert_ne!(original, 0);
                assert_eq!(original, exit(&typed, &row[..end]), "length {end}");
            }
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
        assert_ne!(exit(&first, &row[..39]), 0);
        let pool = compile("require witness::view_at::<MultiBatchOperationWire>(tape, base).pool == 0;", diagnostics);
        observe(&pool, &row, &[99]);
        assert_ne!(exit(&pool, &row[..96]), 0);
        let guarded = compile(
            "require witness::view_at::<MultiBatchOperationWire>(tape, base).operation.kind == 0 else Decode::First;
             require wire::fits_at::<MultiBatchOperationWire>(witness::size(tape), base) else Decode::Short;
             require !wire::fits_at::<BatchOperationWire>(96, 18446744073709551615);",
            diagnostics,
        );
        assert_eq!(exit(&guarded, &row), 0);
        assert_eq!(exit(&guarded, &row[..96]), 43);
        assert_eq!(exit(&guarded, &[1; 8]), 44);
        let raw = compile("require witness::u64_le(tape, base) == 0 else Decode::First;", diagnostics);
        assert_eq!(exit(&guarded, &[1; 7]), exit(&raw, &[1; 7]));
    }
}

#[test]
fn fixed_wire_width_rejects_dynamic_or_escaping_values() {
    for statement in [
        "let n = encoded_size::<Vec<u8>>();",
        "let n = encoded_size::<WitnessBytesView<raw, 104>>();",
        "let n = witness::view_at::<BatchOperationWire>(source::input(0), 0);",
        "let n = witness::view_at::<BatchOperationWire>(source::input(0), 0).pool;",
        "let n = witness::decode_at::<BatchOperationWire>(source::input(0));",
    ] {
        let source = format!("{WIRE}\npub action verify() {{ {statement} }}");
        assert!(cellscript::compile(&source, CompileOptions::default()).is_err(), "{statement}");
    }
}
