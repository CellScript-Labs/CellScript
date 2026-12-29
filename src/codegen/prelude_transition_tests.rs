use super::*;
use crate::ir::MutateTransitionOp;

/// [HIGH-04] An additive transition of a numeric field is checked: a sum that
/// wraps or exceeds the field is rejected, and a delta larger than the input is
/// rejected before anything is subtracted. Neither wraps in silence.
#[test]
fn mutate_transition_arithmetic_rejects_wrap_and_underflow() {
    let emitted = |op, width| {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.emit_checked_mutate_transition_arithmetic(op, width);
        generator.assembly.join("\n")
    };
    let numeric = CellScriptRuntimeError::NumericOrDiscriminantInvalid.code();
    for (width, bound) in [(8, None), (4, Some(u64::MAX >> 32)), (2, Some(u64::MAX >> 48)), (1, Some(u64::MAX >> 56))] {
        let add = emitted(MutateTransitionOp::Add, width);
        assert!(add.contains("add t1, t0, t1"), "{add}");
        match bound {
            Some(bound) => assert!(add.contains(&format!("li t3, {bound}")) && add.contains("sltu t3, t3, t1"), "{add}"),
            None => assert!(add.contains("sltu t3, t1, t0"), "{add}"),
        }
        assert!(add.contains("bnez t3, .Lmutate_transition_overflow_0"), "{add}");
        assert!(add.contains(&format!("li a0, {numeric}")), "the overflow exit is the numeric failure: {add}");
        assert!(
            add.find("bnez t3, .Lmutate_transition_overflow_0").unwrap() < add.find(&format!("li a0, {numeric}")).unwrap(),
            "{add}"
        );
    }
    let sub = emitted(MutateTransitionOp::Sub, 8);
    assert!(sub.contains("sltu t3, t0, t1") && sub.contains("sub t1, t0, t1"), "{sub}");
    assert!(
        sub.find("bnez t3, .Lmutate_transition_overflow_0").unwrap() < sub.find("sub t1, t0, t1").unwrap(),
        "a delta past the input is rejected before the subtraction: {sub}"
    );
    assert!(sub.contains(&format!("li a0, {numeric}")), "{sub}");
}

/// [HIGH-04] The minimum of two `u64` values compares them unsigned. An
/// operand at or above 2^63 is the larger one: it is never read as a negative
/// minimum, so the expected value stays the smaller operand.
#[test]
fn an_expected_output_minimum_compares_unsigned() {
    let body = IrBody {
        parameter_spans: Vec::new(),
        runtime_source_spans: Vec::new(),
        source_bindings: Vec::new(),
        cell_bindings: Vec::new(),
        consume_set: Vec::new(),
        read_refs: Vec::new(),
        create_set: Vec::new(),
        mutate_set: Vec::new(),
        write_intents: Vec::new(),
        bounded_collection_ops: Vec::new(),
        borrow_regions: Vec::new(),
        trusted_external_calls: Vec::new(),
        enforced_claims: Vec::new(),
        materialized_branches: Vec::new(),
        zk_origins: Vec::new(),
        blocks: Vec::new(),
    };
    let emitted = |left: u64, right: u64| {
        let minimum = PreludeU64ValueSource::Min {
            left: Box::new(PreludeU64ValueSource::Const(left)),
            right: PreludeU64OperandSource::Const(right),
        };
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.current_function = Some("expected".to_string());
        generator.prepare_function_layout(&body, &[]).unwrap();
        generator.emit_prelude_u64_value_source_to_t1(&minimum);
        generator.assembly.join("\n")
    };
    let text = emitted(5, u64::MAX);
    assert!(text.contains("# cellscript abi: expected expression u64 min"), "{text}");
    // t3 is the left operand and t1 the right one: the right operand wins
    // only when it is the smaller unsigned value.
    assert!(text.contains("sltu t2, t3, t1") && !text.contains("slt t2, t3, t1"), "the operands are unsigned:\n{text}");
    let select = text.split("sltu t2, t3, t1").nth(1).expect("the comparison");
    assert!(
        select.contains("beqz t2, .Lprelude_min_right_ok_0") && select.contains("add t1, t3, zero"),
        "the left operand is the default:\n{text}"
    );
    assert!(
        select.find("beqz t2, .Lprelude_min_right_ok_0").unwrap() < select.find("add t1, t3, zero").unwrap(),
        "the left operand is selected only when the right one is not smaller:\n{text}"
    );
}

#[cfg(feature = "vm-runner")]
#[test]
fn checked_mutations_execute_carry_borrow_and_failure_exits() {
    use ckb_vm::{
        cost_model::estimate_cycles, machine::VERSION2, Bytes, DefaultCoreMachine, DefaultMachineBuilder, DefaultMachineRunner,
        SparseMemory, SupportMachine, TraceMachine, WXorXMemory, ISA_B, ISA_IMC, ISA_MOP,
    };
    let run = |op, width, before: u128, delta: u64, after: u128| {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.assembly.extend([".section .text".into(), ".global entry".into(), "entry:".into()]);
        generator.emit_stack_adjustment(-16);
        generator.emit(format!("li t0, {}", before as u64));
        generator.emit(format!("li t1, {delta}"));
        if width == 16 {
            generator.emit(format!("li t3, {}", before >> 64));
            generator.emit(format!("li t4, {}", after as u64));
            generator.emit_stack_store("t4", 0);
            generator.emit(format!("li t4, {}", after >> 64));
            generator.emit_stack_store("t4", 8);
            generator.emit_checked_u128_transition(op, 0);
        } else {
            generator.emit_checked_mutate_transition_arithmetic(op, width);
        }
        generator.emit_stack_adjustment(16);
        generator.emit("li a0, 0");
        generator.emit("ret");
        generator.emit_process_failure_helper();
        let elf = assembler::assemble_elf_internal(&generator.assembly).unwrap();
        type Machine = TraceMachine<DefaultCoreMachine<u64, WXorXMemory<SparseMemory<u64>>>>;
        let core = <<Machine as DefaultMachineRunner>::Inner as SupportMachine>::new(ISA_IMC | ISA_B | ISA_MOP, VERSION2, 100_000);
        let mut machine = Machine::new(DefaultMachineBuilder::new(core).instruction_cycle_func(Box::new(estimate_cycles)).build());
        machine.load_program(&Bytes::from(elf), std::iter::empty::<std::result::Result<Bytes, ckb_vm::Error>>()).unwrap();
        machine.run().unwrap()
    };
    use MutateTransitionOp::{Add, Sub};
    let boundary = 1u128 << 64;
    let invalid = CellScriptRuntimeError::NumericOrDiscriminantInvalid.code() as i8;
    assert_eq!(run(Add, 16, boundary - 1, 1, boundary), 0);
    assert_eq!(run(Sub, 16, boundary, 1, boundary - 1), 0);
    assert_eq!(run(Add, 16, u128::MAX, 1, 0), invalid);
    assert_eq!(run(Sub, 16, 0, 1, u128::MAX), invalid);
    assert_eq!(run(Add, 16, boundary, 1, 1), CellScriptRuntimeError::MutateTransitionMismatch.code() as i8);
    for width in [1, 2, 4, 8] {
        assert_eq!(run(Add, width, 1, u64::MAX, 0), invalid);
        assert_eq!(run(Add, width, 1, 2, 3), 0);
        assert_eq!(run(Sub, width, 1, 2, 0), invalid);
    }
}
