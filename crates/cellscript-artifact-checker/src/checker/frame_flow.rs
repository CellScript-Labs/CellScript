//! Path-sensitive facts about each function's machine code: where the stack
//! pointer is, which registers hold a constant or an address inside the
//! current frame, and which frame slots hold a saved return address. A fact
//! holds at an instruction only when every path to it establishes the same
//! fact. An address-order sweep cannot tell a definition a branch bypassed
//! from one that executed, nor a slot an `addi sp` moved from the one that
//! was saved.
use super::*;

/// What one register holds at one point: nothing known, a constant, or an
/// address `Frame(offset)` relative to the frame's incoming stack pointer.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Value {
    #[default]
    Unknown,
    /// The caller's return address on entry to this function.
    ReturnAddress,
    Const(i64),
    Frame(i64),
}

/// The facts that hold on entry to one lowering block. `x2` is `Frame(delta)`,
/// the stack-pointer delta from the frame's incoming `sp`.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(super) struct State {
    regs: [Value; 32],
    /// Frame offsets whose eight bytes were last written by `sd ra`.
    saved: BTreeSet<i64>,
}

impl State {
    /// On entry nothing is known except `sp` itself: the caller's return
    /// address arrives in `ra`, and no frame slot exists yet.
    fn entry() -> Self {
        Self {
            regs: std::array::from_fn(|register| match register {
                1 => Value::ReturnAddress,
                2 => Value::Frame(0),
                _ => Value::Unknown,
            }),
            saved: BTreeSet::new(),
        }
    }

    fn read(&self, register: u8) -> Value {
        if register == 0 {
            Value::Const(0)
        } else {
            self.regs[usize::from(register)]
        }
    }

    fn write(&mut self, register: u8, value: Value) {
        if register != 0 {
            self.regs[usize::from(register)] = value;
        }
    }

    /// Keep only what this state and `other` agree on. Returns whether this
    /// state lost a fact.
    fn meet(&mut self, other: &State) -> bool {
        let mut changed = false;
        for (mine, theirs) in self.regs.iter_mut().zip(other.regs) {
            if *mine != theirs && *mine != Value::Unknown {
                *mine = Value::Unknown;
                changed = true;
            }
        }
        let before = self.saved.len();
        self.saved.retain(|offset| other.saved.contains(offset));
        changed || self.saved.len() != before
    }
}

/// The analysis of one artifact. Register values are queried per
/// instruction; return-address violations are reported by
/// [`Self::validate_return_addresses`], so a caller keeps its rejection order.
pub(crate) struct FrameFlow<'a> {
    instructions: &'a [crate::elf::DecodedInstruction],
    /// The facts on entry to each block, as agreed by every way in, by the
    /// block's first address.
    at_entry: BTreeMap<u64, State>,
    /// The first violation at each instruction address.
    violations: BTreeMap<u64, CheckerError>,
}

impl<'a> FrameFlow<'a> {
    /// Each function is analyzed from its own entry. A function reached by a
    /// tail jump keeps the jumping function's frame, but the stack discipline
    /// admits such a jump only when the stack pointer is where the function's
    /// own entry puts it (or into the non-returning exit sink), and the
    /// registers a caller leaves are unknown, which is the fewest facts any
    /// way in can have. Nothing a tail jump adds can make an unproven restore
    /// or stack adjustment look proven.
    pub(crate) fn analyze(record: &'a VerifiedLoweringRecord, elf: &'a ParsedElf) -> Self {
        let blocks = record.blocks.iter().map(|block| (block.id.as_str(), block)).collect::<BTreeMap<_, _>>();
        let mut outgoing = BTreeMap::<&str, Vec<&LoweringEdge>>::new();
        for edge in &record.edges {
            outgoing.entry(edge.from.as_str()).or_default().push(edge);
        }
        Self::run(
            elf.instructions.as_slice(),
            &blocks,
            &outgoing,
            record.entries.iter().map(|entry| entry.entry_block.as_str()).collect(),
        )
    }

    /// What no entry reaches keeps no facts: nothing is claimed about it, and
    /// nothing is checked beyond the ELF instruction rules.
    fn run(
        instructions: &'a [crate::elf::DecodedInstruction],
        blocks: &BTreeMap<&'a str, &'a LoweringBlock>,
        outgoing: &BTreeMap<&str, Vec<&'a LoweringEdge>>,
        entries: Vec<&'a str>,
    ) -> Self {
        let mut flow = Self { instructions, at_entry: BTreeMap::new(), violations: BTreeMap::new() };
        for entry in entries {
            flow.follow(entry, State::entry(), blocks, outgoing);
        }
        flow
    }

    /// Forward each block's facts to its successors until they settle. Each
    /// step only drops a fact, so this terminates.
    fn follow(
        &mut self,
        first: &'a str,
        state: State,
        blocks: &BTreeMap<&'a str, &'a LoweringBlock>,
        outgoing: &BTreeMap<&str, Vec<&'a LoweringEdge>>,
    ) {
        let mut pending = vec![(first, state)];
        while let Some((block_id, incoming)) = pending.pop() {
            let Some(block) = blocks.get(block_id) else { continue };
            // Several paths can reach one block: keep what this path and the
            // earlier ones agree on, and go on only when that dropped a fact
            // the block no longer has. A path that merely adds facts changes
            // nothing, so it must not send the block's successors around again.
            let mut state = if let Some(known) = self.at_entry.get(&block.range.start) {
                let mut merged = known.clone();
                if !merged.meet(&incoming) {
                    continue;
                }
                merged
            } else {
                incoming
            };
            self.at_entry.insert(block.range.start, state.clone());
            let instructions = self.block_instructions(block).collect::<Vec<_>>();
            for instruction in instructions {
                if let Some(message) = step(&mut state, instruction.address, instruction.word) {
                    self.violations.entry(instruction.address).or_insert_with(|| {
                        CheckerError::new(
                            CheckerRejectionCode::V2414ControlFlowInvalid,
                            format!("{message} in '{}'", block.owner_entry),
                        )
                    });
                }
            }
            for target in successors(block, outgoing.get(block_id).map(Vec::as_slice).unwrap_or(&[])) {
                // A call is analyzed from the callee's own entry; a tail
                // jump leaves this function the same way.
                if blocks.get(target).is_some_and(|next| next.owner_entry == block.owner_entry) {
                    pending.push((target, state.clone()));
                }
            }
        }
    }

    fn block_instructions(&self, block: &LoweringBlock) -> impl Iterator<Item = &'a crate::elf::DecodedInstruction> {
        let first = self.instructions.partition_point(|instruction| instruction.address < block.range.start);
        self.instructions[first..].iter().take_while(move |instruction| instruction.address < block.range.end)
    }

    /// The first violation in address order.
    pub(super) fn validate_return_addresses(&self) -> Result<(), CheckerError> {
        match self.violations.values().next() {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }

    /// The constant `register` holds just before `address` in `block`, or
    /// `None` when any way there may hold something else.
    pub(super) fn constant_before(&self, block: &LoweringBlock, address: u64, register: u8) -> Option<u64> {
        let mut state = self.at_entry.get(&block.range.start)?.clone();
        for instruction in self.block_instructions(block).take_while(|instruction| instruction.address < address) {
            step(&mut state, instruction.address, instruction.word);
        }
        match state.read(register) {
            Value::Const(value) => Some(value as u64),
            _ => None,
        }
    }
}

/// Apply one instruction to the facts. Returns why the instruction writes the
/// return address or the stack pointer without a proof that holds here.
fn step(state: &mut State, address: u64, word: u32) -> Option<String> {
    use crate::machine::{Alu, Operand, Operation, Width};
    let Some(decoded) = crate::machine::decode(word) else {
        // Nothing is claimed after an instruction the model cannot read.
        *state = State::default();
        return None;
    };
    match decoded.operation() {
        Operation::Alu { op, width, rd, rs1, right: operand } => {
            let left = state.read(rs1);
            let right = match operand {
                Operand::Register(register) => state.read(register),
                Operand::Immediate(value) => Value::Const(value),
            };
            // Only `xlen` addition and subtraction keep a frame address
            // exact. The word forms truncate, and every other operation
            // leaves the value unknown.
            let frame = if width != Width::Xlen {
                None
            } else {
                match (op, left, right) {
                    (Alu::Add, Value::Frame(a), Value::Const(b)) | (Alu::Add, Value::Const(b), Value::Frame(a)) => {
                        Some(Value::Frame(a.wrapping_add(b)))
                    }
                    (Alu::Sub, Value::Frame(a), Value::Const(b)) => Some(Value::Frame(a.wrapping_sub(b))),
                    (Alu::Sub, Value::Frame(a), Value::Frame(b)) => Some(Value::Const(a.wrapping_sub(b))),
                    _ => None,
                }
            };
            let interpreted = matches!(op, Alu::Add)
                || matches!((op, &operand), (Alu::Sub, Operand::Register(_)))
                || matches!((op, width, &operand), (Alu::ShiftLeft | Alu::ShiftRight, Width::Xlen, Operand::Immediate(_)))
                || matches!((op, width, &operand), (Alu::Or | Alu::And, Width::Xlen, Operand::Register(_)));
            let value = match frame {
                Some(value) => value,
                // The same arithmetic the linear constant sweep evaluated.
                None if interpreted && matches!((left, right), (Value::Const(_), Value::Const(_))) => decoded
                    .constant_result(0, |register| match state.read(register) {
                        Value::Const(value) => Some(value as u64),
                        _ => None,
                    })
                    .map_or(Value::Unknown, |value| Value::Const(value as i64)),
                None => Value::Unknown,
            };
            // `add sp, sp, rs2` moves the frame by a known amount only when
            // `rs2` is a constant on every path: a jump into the sequence
            // skips the materialization that precedes it.
            let unproven = (rd == 2 && matches!(left, Value::Frame(_)) && value == Value::Unknown)
                .then(|| format!("stack adjustment at {address:#x} adds a value that is not a constant on every path into its block"));
            state.write(rd, value);
            unproven
        }
        Operation::Lui { rd, value } => {
            state.write(rd, Value::Const(value));
            None
        }
        Operation::Load { rd, base, offset, bytes } => {
            let unproven = (rd == 1).then(|| match (bytes, state.read(base)) {
                (8, Value::Frame(at)) => match at.checked_add(offset) {
                    Some(slot) if state.saved.contains(&slot) => None,
                    Some(slot) => Some(format!(
                        "ld ra at {address:#x} restores frame slot {slot}, which no `sd ra` on every path into its block wrote last"
                    )),
                    None => Some(format!("ld ra at {address:#x} addresses a frame slot outside the signed range")),
                },
                (8, _) => Some(format!(
                    "ld ra at {address:#x} restores the return address through a register that holds no proven frame address"
                )),
                _ => Some(format!("ld ra at {address:#x} does not load all eight bytes of a saved return address")),
            });
            let restored = matches!(unproven, Some(None));
            state.write(rd, if restored { Value::ReturnAddress } else { Value::Unknown });
            unproven.flatten()
        }
        Operation::Store { source, base, offset, bytes } => {
            if let Value::Frame(at) = state.read(base) {
                // RV64 addresses wrap. Either start lies inside the other
                // range exactly when their unsigned distance is below its width.
                let at = at.wrapping_add(offset);
                state.saved.retain(|slot| at.wrapping_sub(*slot) as u64 >= 8 && slot.wrapping_sub(at) as u64 >= u64::from(bytes));
                if bytes == 8 && source == 1 && state.read(1) == Value::ReturnAddress {
                    state.saved.insert(at);
                }
            }
            None
        }
        Operation::Jal { rd, .. } | Operation::Jalr { rd, .. } => {
            if word == RET && state.read(1) != Value::ReturnAddress {
                return Some(format!("ret at {address:#x} does not restore the incoming return address on every path"));
            }
            if rd == 1 {
                // The callee owns the caller-saved registers from here on.
                for register in 0u8..32 {
                    if crate::machine::caller_saved(u32::from(register)) {
                        state.write(register, Value::Unknown);
                    }
                }
            } else if rd != 0 {
                state.write(rd, Value::Unknown);
            }
            None
        }
        Operation::Ecall => {
            // A CKB syscall returns its status in a0 and preserves the rest.
            state.write(10, Value::Unknown);
            None
        }
        Operation::Auipc { rd, .. } => {
            // The ELF layer admits `auipc ra` only as the first half of a
            // call, so no further rule applies to the return address.
            state.write(rd, Value::Unknown);
            None
        }
        Operation::Branch { .. } => None,
    }
}

const RET: u32 = 0x0000_8067;

/// The blocks control reaches after `block`, by its declared terminator. A
/// call is not a block exit: the callee's blocks belong to another entry and
/// are analyzed from that entry's own facts.
fn successors<'e>(block: &LoweringBlock, edges: &[&'e LoweringEdge]) -> Vec<&'e str> {
    let target = |kind: EdgeKind| edges.iter().find(|edge| edge.kind == kind).map(|edge| edge.to.as_str());
    match block.terminator {
        MachineTerminator::Fallthrough => vec![target(EdgeKind::Fallthrough)],
        MachineTerminator::Jump => vec![target(EdgeKind::Jump)],
        MachineTerminator::ConditionalBranch => vec![target(EdgeKind::ConditionalTaken), target(EdgeKind::ConditionalFallthrough)],
        MachineTerminator::Return => Vec::new(),
    }
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// I-type (`addi`, `slli`, ...). The value must fit twelve signed bits.
    fn immediate(rd: u8, rs1: u8, value: i32, funct3: u32) -> u32 {
        assert!((-2048..2048).contains(&value), "{value}");
        ((value as u32) << 20) | (u32::from(rs1) << 15) | (funct3 << 12) | (u32::from(rd) << 7) | 0x13
    }
    fn upper(rd: u8, value: u32) -> u32 {
        (value << 12) | (u32::from(rd) << 7) | 0x37
    }
    /// `li rd, value` above the twelve-bit range, as the assembler emits it.
    fn materialize(rd: u8, value: i64) -> [u32; 2] {
        let high = (value + 2048) >> 12;
        [upper(rd, high as u32 & 0xfffff), immediate(rd, rd, i32::try_from(value - (high << 12)).unwrap(), 0)]
    }
    /// R-type ALU operation (`add`, `sub`, ...): opcode 0x33, or 0x3b for the word forms.
    fn register(rd: u8, rs1: u8, rs2: u8, funct3: u32, funct7: u32, opcode: u32) -> u32 {
        (funct7 << 25) | (u32::from(rs2) << 20) | (u32::from(rs1) << 15) | (funct3 << 12) | (u32::from(rd) << 7) | opcode
    }
    fn store(source: u8, base: u8, offset: i32, bytes: u64) -> u32 {
        let offset = offset as u32;
        (((offset >> 5) & 0x7f) << 25)
            | (u32::from(source) << 20)
            | (u32::from(base) << 15)
            | (bytes.trailing_zeros() << 12)
            | ((offset & 0x1f) << 7)
            | 0x23
    }
    /// `ld` (8) or `lbu` (1): the only load widths the instruction allowlist has.
    fn load(rd: u8, base: u8, offset: i32, bytes: u64) -> u32 {
        let width = match bytes {
            8 => 3,
            1 => 4,
            _ => unreachable!("{bytes}"),
        };
        ((offset as u32) << 20) | (u32::from(base) << 15) | (width << 12) | (u32::from(rd) << 7) | 0x03
    }
    fn jalr(rd: u8, rs1: u8, value: i32) -> u32 {
        ((value as u32) << 20) | (u32::from(rs1) << 15) | (u32::from(rd) << 7) | 0x67
    }

    #[test]
    fn every_store_width_overlaps_a_saved_slot_and_only_a_full_resave_restores_it() {
        for saved in [-2040, -8, 0, 8, 2032] {
            for bytes in [1, 2, 4, 8] {
                // A partial store of ra establishes nothing.
                let mut state = State::entry();
                assert!(step(&mut state, 0, store(1, 2, saved, bytes)).is_none());
                assert_eq!(step(&mut state, 4, load(1, 2, saved, 8)).is_none(), bytes == 8, "width {bytes} at slot {saved}");
            }
            for width in [1, 2, 4] {
                for delta in -8i32..=8 {
                    let mut state = State::entry();
                    step(&mut state, 0, store(1, 2, saved, 8));
                    step(&mut state, 4, store(5, 2, saved + delta, width));
                    let overlaps = delta < 8 && delta + i32::try_from(width).unwrap() > 0;
                    assert_eq!(
                        step(&mut state, 8, load(1, 2, saved, 8)).is_none(),
                        !overlaps,
                        "width {width} at {delta:+} around slot {saved}"
                    );
                }
            }
            // A store of some other register through the frame beside the
            // slot leaves the slot alone.
            let mut state = State::entry();
            step(&mut state, 0, store(1, 2, saved, 8));
            step(&mut state, 4, store(5, 2, saved + 8, 8));
            step(&mut state, 8, store(5, 2, saved - 8, 8));
            assert!(step(&mut state, 12, load(1, 2, saved, 8)).is_none());
        }
    }

    #[test]
    fn a_stack_adjustment_moves_the_slot_a_restore_reads() {
        let mut state = State::entry();
        step(&mut state, 0, store(1, 2, 8, 8));
        step(&mut state, 4, immediate(2, 2, -16, 0));
        assert_eq!(state.read(2), Value::Frame(-16));
        // `24(sp)` is the saved slot now; `8(sp)` is sixteen bytes below it.
        assert!(step(&mut state, 8, load(1, 2, 24, 8)).is_none());
        let message = step(&mut state, 12, load(1, 2, 8, 8)).expect("a slot below the saved one holds no return address");
        assert!(message.contains("restores frame slot -8"), "{message}");
    }

    #[test]
    fn a_frame_address_in_another_register_names_slots_from_the_same_frame() {
        // The compiler addresses large frames through `t6 = sp + K`.
        let mut state = State::entry();
        step(&mut state, 0, immediate(31, 2, 0, 0));
        step(&mut state, 4, immediate(2, 2, -48, 0));
        assert!(step(&mut state, 8, store(1, 31, 0, 8)).is_none());
        assert!(step(&mut state, 12, load(1, 31, 0, 8)).is_none());
        assert!(step(&mut state, 16, load(1, 2, 48, 8)).is_none());
        assert!(step(&mut state, 20, load(1, 2, 0, 8)).is_some(), "`0(sp)` is below the saved slot");
        // A register whose value is no frame address cannot name a slot.
        step(&mut state, 24, load(5, 2, 0, 8));
        assert!(step(&mut state, 28, store(1, 5, 0, 8)).is_none());
        assert!(step(&mut state, 32, load(1, 5, 0, 8)).is_some());
        assert!(step(&mut state, 36, load(1, 2, 48, 8)).is_none(), "a store through an unknown register changes no frame fact");
    }

    #[test]
    fn a_stack_adjustment_needs_a_constant_on_every_path() {
        let mut state = State::entry();
        step(&mut state, 0, immediate(5, 0, 32, 0));
        assert!(step(&mut state, 4, register(2, 2, 5, 0, 0, 0x33)).is_none());
        assert_eq!(state.read(2), Value::Frame(32));
        step(&mut state, 8, load(5, 2, 0, 8));
        let message = step(&mut state, 12, register(2, 2, 5, 0, 0, 0x33)).expect("an amount loaded from memory is not a constant");
        assert!(message.contains("adds a value that is not a constant"), "{message}");
        // After the unproven adjustment nothing is known about `sp`.
        assert_eq!(state.read(2), Value::Unknown);
    }

    #[test]
    fn only_a_full_eight_byte_load_can_restore_the_return_address() {
        // `lbu` reads one byte of the slot; the other seven are not the saved
        // address. (`lh` and `lw` are outside the instruction allowlist.)
        let mut state = State::entry();
        step(&mut state, 0, store(1, 2, 8, 8));
        let message = step(&mut state, 4, load(1, 2, 8, 1)).expect("a narrow load leaves part of ra unchanged");
        assert!(message.contains("does not load all eight bytes"), "{message}");
        // A slot no `sd ra` wrote, on a path that skipped the save.
        let message = step(&mut State::entry(), 0, load(1, 2, 8, 8)).expect("nothing was saved");
        assert!(message.contains("which no `sd ra`"), "{message}");
        // With no known frame address at all.
        let message = step(&mut State::default(), 0, load(1, 2, 8, 8)).expect("sp holds no proven frame address");
        assert!(message.contains("no proven frame address"), "{message}");
    }

    #[test]
    fn constants_and_frame_addresses_follow_the_arithmetic_the_compiler_emits() {
        let mut state = State::entry();
        // `li a7, 2061`: `lui a7, 1; addi a7, a7, -2035`.
        step(&mut state, 0, upper(17, 1));
        assert_eq!(state.read(17), Value::Const(4096));
        step(&mut state, 4, immediate(17, 17, -2035, 0));
        assert_eq!(state.read(17), Value::Const(2061));
        step(&mut state, 8, immediate(6, 17, 1, 0));
        step(&mut state, 12, register(7, 6, 17, 0, 0x20 /* sub */, 0x33));
        assert_eq!(state.read(7), Value::Const(1));
        step(&mut state, 16, immediate(7, 7, 4, 1 /* slli */));
        assert_eq!(state.read(7), Value::Const(16));
        step(&mut state, 20, immediate(7, 7, 2, 5 /* srli */));
        assert_eq!(state.read(7), Value::Const(4));
        step(&mut state, 24, register(28, 17, 6, 6, 0 /* or */, 0x33));
        assert_eq!(state.read(28), Value::Const(2063));
        step(&mut state, 28, register(29, 28, 6, 7, 0 /* and */, 0x33));
        assert_eq!(state.read(29), Value::Const(2062));
        // A shift by an unknown amount and a comparison are not constants.
        step(&mut state, 32, load(5, 2, 0, 8));
        step(&mut state, 36, register(30, 17, 5, 1, 0, 0x33));
        assert_eq!(state.read(30), Value::Unknown);
        step(&mut state, 40, register(30, 17, 5, 2, 0, 0x33));
        assert_eq!(state.read(30), Value::Unknown);
        // An address in the frame moves with the frame, not into a constant.
        step(&mut state, 44, immediate(31, 2, 2047, 0));
        assert_eq!(state.read(31), Value::Frame(2047));
        step(&mut state, 48, immediate(2, 2, -2048, 0));
        assert_eq!(state.read(2), Value::Frame(-2048));
        step(&mut state, 52, register(30, 31, 2, 0, 0x20, 0x33));
        assert_eq!(state.read(30), Value::Const(4095));
        // The word forms truncate: they keep no frame fact.
        step(&mut state, 56, register(30, 31, 0, 0, 0, 0x3b) /* addw t5, t6, zero */);
        assert_eq!(state.read(30), Value::Unknown);
        // A constant keeps its low 32 bits, sign-extended, under a word add.
        step(&mut state, 60, register(30, 17, 0, 0, 0, 0x3b) /* addw t5, a7, zero */);
        assert_eq!(state.read(30), Value::Const(2061));
    }

    #[test]
    fn a_call_forgets_caller_saved_values_and_keeps_the_frame() {
        let mut state = State::entry();
        let [lui, addi] = materialize(17, 2061);
        step(&mut state, 0, lui);
        step(&mut state, 4, addi);
        assert_eq!(state.read(17), Value::Const(2061));
        // `mv s0, sp` keeps the frame base while `sp` moves into the frame.
        step(&mut state, 8, immediate(8, 2, 0, 0));
        step(&mut state, 12, immediate(2, 2, -32, 0));
        assert!(step(&mut state, 16, store(1, 2, 24, 8)).is_none());
        assert!(step(&mut state, 20, jalr(1, 1, 63)).is_none(), "jalr ra, 63(ra) is a call");
        assert_eq!(state.read(17), Value::Unknown);
        assert_eq!(state.read(8), Value::Frame(0), "the callee preserves s0");
        assert_eq!(state.read(2), Value::Frame(-32));
        assert!(step(&mut state, 24, load(1, 2, 24, 8)).is_none(), "the saved slot survives the call");
        // A restore is required before returning after a call.
        assert!(step(&mut state, 28, RET).is_none());
        // A syscall result is not a constant.
        step(&mut state, 32, immediate(10, 0, 5, 0));
        assert!(step(&mut state, 36, 0x0000_0073).is_none());
        assert_eq!(state.read(10), Value::Unknown);
    }

    #[test]
    fn a_nested_call_link_cannot_replace_the_incoming_return_address() {
        let mut state = State::entry();
        step(&mut state, 0, store(1, 2, 8, 8));
        step(&mut state, 4, jalr(1, 1, 63));
        assert!(step(&mut state, 8, RET).is_some());
        step(&mut state, 12, store(1, 2, 8, 8));
        assert!(step(&mut state, 16, load(1, 2, 8, 8)).is_some());
    }

    #[test]
    fn a_partial_store_across_the_signed_boundary_invalidates_the_slot() {
        let mut state = State::entry();
        state.write(5, Value::Frame(i64::MAX - 3));
        step(&mut state, 0, store(1, 5, 0, 8));
        step(&mut state, 4, store(0, 5, 7, 1));
        assert!(step(&mut state, 8, load(1, 5, 0, 8)).is_some());
    }

    #[test]
    fn a_meet_keeps_only_what_both_paths_establish() {
        let [lui, addi] = materialize(17, 2061);
        let mut left = State::entry();
        step(&mut left, 0, lui);
        step(&mut left, 4, addi);
        step(&mut left, 8, store(1, 2, 8, 8));
        let mut right = State::entry();
        step(&mut right, 0, lui);
        step(&mut right, 4, addi);
        step(&mut right, 8, immediate(6, 0, 1, 0));
        assert!(left.meet(&right));
        assert_eq!(left.read(17), Value::Const(2061), "both paths agree");
        assert_eq!(left.read(6), Value::Unknown, "one path wrote t1");
        assert!(left.saved.is_empty(), "one path skipped the save");
        assert!(!left.meet(&right), "a second meet changes nothing");
        // A path that established nothing takes every fact away.
        assert!(left.meet(&State::default()));
        assert_eq!(left.read(17), Value::Unknown);
    }

    fn block(id: &str, owner: &str, start: u64, words: &[u32], terminator: &str) -> LoweringBlock {
        serde_json::from_value(serde_json::json!({
            "id": id, "owner_entry": owner, "reachable": true,
            "terminator": terminator, "range": {"start": start, "end": start + 4 * words.len() as u64}, "byte_digest": "",
            "frame_size_bytes": 32, "outgoing_argument_bytes": 0, "stack_slots": [], "scratch_register_avoid": [],
            "capabilities": [], "proof_ids": []
        }))
        .unwrap()
    }
    fn edge(from: &str, to: &str, kind: &str) -> LoweringEdge {
        serde_json::from_value(serde_json::json!({ "from": from, "to": to, "kind": kind })).unwrap()
    }
    fn branch(funct3: u32, rs1: u8, rs2: u8, address: u64, target: u64) -> u32 {
        let immediate = (target as i64 - address as i64) as u32;
        (((immediate >> 12) & 1) << 31)
            | (((immediate >> 5) & 0x3f) << 25)
            | (u32::from(rs2) << 20)
            | (u32::from(rs1) << 15)
            | (funct3 << 12)
            | (((immediate >> 1) & 15) << 8)
            | (((immediate >> 11) & 1) << 7)
            | 0x63
    }
    fn jump(address: u64, target: u64) -> u32 {
        let immediate = (target as i64 - address as i64) as u32;
        (((immediate >> 20) & 1) << 31)
            | (((immediate >> 1) & 0x3ff) << 21)
            | (((immediate >> 11) & 1) << 20)
            | (((immediate >> 12) & 0xff) << 12)
            | 0x6f
    }

    /// Lowering blocks with the words of each laid out at its address.
    #[derive(Default)]
    struct Laid {
        blocks: Vec<LoweringBlock>,
        instructions: Vec<crate::elf::DecodedInstruction>,
    }

    impl Laid {
        fn push(&mut self, id: &str, start: u64, words: &[u32], terminator: &str) -> &mut Self {
            self.blocks.push(block(id, "f", start, words, terminator));
            self.instructions.extend(
                words
                    .iter()
                    .enumerate()
                    .map(|(index, word)| crate::elf::DecodedInstruction { address: start + 4 * index as u64, word: *word }),
            );
            self
        }
        fn block(&self, id: &str) -> &LoweringBlock {
            self.blocks.iter().find(|block| block.id == id).unwrap()
        }
        fn analyze<'a>(&'a self, edges: &'a [LoweringEdge], entries: &[&'a str]) -> FrameFlow<'a> {
            let blocks = self.blocks.iter().map(|block| (block.id.as_str(), block)).collect::<BTreeMap<_, _>>();
            let mut outgoing = BTreeMap::<&str, Vec<&LoweringEdge>>::new();
            for edge in edges {
                outgoing.entry(edge.from.as_str()).or_default().push(edge);
            }
            FrameFlow::run(&self.instructions, &blocks, &outgoing, entries.to_vec())
        }
    }

    /// entry --(fallthrough)--> save --+--> join
    ///        \\--(taken)------> skip ------+
    fn diamond(saved_on_skip: bool) -> (Laid, Vec<LoweringEdge>) {
        let mut laid = Laid::default();
        laid.push("entry", 0x10000, &[immediate(2, 2, -32, 0), branch(0, 10, 0, 0x10004, 0x10010)], "conditional-branch");
        laid.push("save", 0x10008, &[store(1, 2, 24, 8), jump(0x1000c, 0x10018)], "jump");
        if saved_on_skip {
            laid.push("skip", 0x10010, &[store(1, 2, 24, 8), jump(0x10014, 0x10018)], "jump");
        } else {
            laid.push("skip", 0x10010, &[jump(0x10010, 0x10018)], "jump");
        }
        laid.push("join", 0x10018, &[load(1, 2, 24, 8), immediate(2, 2, 32, 0), RET], "return");
        let edges = vec![
            edge("entry", "save", "conditional-fallthrough"),
            edge("entry", "skip", "conditional-taken"),
            edge("save", "join", "jump"),
            edge("skip", "join", "jump"),
        ];
        (laid, edges)
    }

    #[test]
    fn a_restore_needs_a_save_on_every_path_into_its_block() {
        let (laid, edges) = diamond(false);
        let error = laid.analyze(&edges, &["entry"]).validate_return_addresses().expect_err("one path into `join` never saved");
        assert!(
            error.message.contains("ld ra at 0x10018 restores frame slot -8, which no `sd ra` on every path"),
            "{}",
            error.message
        );
        // Saving on the other path too is what the restore needs.
        let (laid, edges) = diamond(true);
        laid.analyze(&edges, &["entry"]).validate_return_addresses().unwrap();
    }

    #[test]
    fn a_register_is_a_constant_only_where_every_path_makes_it_one() {
        let arms = |right: &[u32]| {
            let mut laid = Laid::default();
            laid.push("entry", 0x10000, &[branch(0, 10, 0, 0x10000, 0x10008), jump(0x10004, 0x10014)], "conditional-branch");
            laid.push("left", 0x10008, &[immediate(17, 0, 2000, 0), jump(0x1000c, 0x10014)], "jump");
            let mut words = right.to_vec();
            words.push(jump(0x10010 + 4 * right.len() as u64, 0x1001c));
            laid.push("right", 0x10010, &words, "jump");
            laid.push("join", 0x1001c, &[0x0000_0073], "fallthrough");
            let edges = vec![
                edge("entry", "left", "conditional-taken"),
                edge("entry", "right", "conditional-fallthrough"),
                edge("left", "join", "jump"),
                edge("right", "join", "jump"),
            ];
            (laid, edges)
        };
        // Both arms load the same syscall number: the join may rely on it.
        let (laid, edges) = arms(&[immediate(17, 0, 2000, 0)]);
        assert_eq!(laid.analyze(&edges, &["entry"]).constant_before(laid.block("join"), 0x1001c, 17), Some(2000));
        // When the arms disagree nothing may rely on the register...
        let (laid, edges) = arms(&[immediate(17, 0, 2001, 0)]);
        assert_eq!(laid.analyze(&edges, &["entry"]).constant_before(laid.block("join"), 0x1001c, 17), None);
        // ...and what one arm set on its own is no fact at the join either.
        let (laid, edges) = arms(&[]);
        assert_eq!(laid.analyze(&edges, &["entry"]).constant_before(laid.block("join"), 0x1001c, 17), None);
    }

    #[test]
    fn facts_settle_through_loops() {
        // entry: t0 = 3; head: t1 = 7; if a0 == 0 goto exit; body: t0 -= 1; goto head.
        let mut laid = Laid::default();
        laid.push("entry", 0x10000, &[immediate(5, 0, 3, 0), jump(0x10004, 0x10008)], "jump");
        laid.push(
            "head",
            0x10008,
            &[immediate(6, 0, 7, 0), branch(0, 10, 0, 0x1000c, 0x1001c), jump(0x10010, 0x10014)],
            "conditional-branch",
        );
        laid.push("body", 0x10014, &[immediate(5, 5, -1, 0), jump(0x10018, 0x10008)], "jump");
        laid.push("exit", 0x1001c, &[0x0000_0073], "fallthrough");
        let edges = vec![
            edge("entry", "head", "jump"),
            edge("head", "exit", "conditional-fallthrough"),
            edge("head", "body", "conditional-taken"),
            edge("body", "head", "jump"),
        ];
        let flow = laid.analyze(&edges, &["entry"]);
        // The loop body changes t0, so at the branch that guards the loop t0
        // is no longer a constant, while t1 is set on every iteration before it.
        assert_eq!(flow.constant_before(laid.block("head"), 0x1000c, 5), None);
        assert_eq!(flow.constant_before(laid.block("head"), 0x1000c, 6), Some(7));
        flow.validate_return_addresses().unwrap();
    }

    #[test]
    fn a_stack_adjustment_moves_the_slot_and_needs_a_constant_on_every_path() {
        // `sd ra, 8(sp)` then `addi sp, sp, -16`: the slot is `24(sp)` afterwards.
        let mut laid = Laid::default();
        laid.push(
            "entry",
            0x10000,
            &[immediate(2, 2, -32, 0), store(1, 2, 8, 8), immediate(2, 2, -16, 0), jump(0x1000c, 0x10010)],
            "jump",
        );
        laid.push("rest", 0x10010, &[load(1, 2, 24, 8), immediate(2, 2, 48, 0), RET], "return");
        let edges = vec![edge("entry", "rest", "jump")];
        laid.analyze(&edges, &["entry"]).validate_return_addresses().unwrap();
        let mut other = Laid::default();
        other.push(
            "entry",
            0x10000,
            &[immediate(2, 2, -32, 0), store(1, 2, 8, 8), immediate(2, 2, -16, 0), jump(0x1000c, 0x10010)],
            "jump",
        );
        other.push("rest", 0x10010, &[load(1, 2, 8, 8), immediate(2, 2, 48, 0), RET], "return");
        let error = other.analyze(&edges, &["entry"]).validate_return_addresses().expect_err("`8(sp)` is below the saved slot");
        assert!(error.message.contains("restores frame slot -40"), "{}", error.message);

        // `add sp, sp, t0` is reached with t0 = 32 and without any t0 at all.
        let mut laid = Laid::default();
        laid.push("entry", 0x10000, &[branch(0, 10, 0, 0x10000, 0x10008), jump(0x10004, 0x10014)], "conditional-branch");
        laid.push("set", 0x10008, &[upper(5, 0), immediate(5, 5, 32, 0), jump(0x10010, 0x10014)], "jump");
        laid.push("adjust", 0x10014, &[register(2, 2, 5, 0, 0, 0x33), jump(0x10018, 0x1001c)], "jump");
        laid.push("rest", 0x1001c, &[RET], "return");
        let edges = vec![
            edge("entry", "set", "conditional-taken"),
            edge("entry", "adjust", "conditional-fallthrough"),
            edge("set", "adjust", "jump"),
            edge("adjust", "rest", "jump"),
        ];
        let error = laid.analyze(&edges, &["entry"]).validate_return_addresses().expect_err("one path has no t0");
        assert!(
            error.message.contains("stack adjustment at 0x10014 adds a value that is not a constant on every path"),
            "{}",
            error.message
        );
        // A single path that materializes the amount first is enough.
        let mut laid = Laid::default();
        laid.push("entry", 0x10000, &[upper(5, 0), immediate(5, 5, 32, 0), jump(0x10008, 0x1000c)], "jump");
        laid.push("adjust", 0x1000c, &[register(2, 2, 5, 0, 0, 0x33), RET], "return");
        let edges = vec![edge("entry", "adjust", "jump")];
        laid.analyze(&edges, &["entry"]).validate_return_addresses().unwrap();
    }
}
