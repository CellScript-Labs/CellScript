use super::*;
use crate::ir::context_reads::{Operation, Window};

impl CodeGenerator {
    // Only take the shortcut when *all* the ordinary reads are known to
    // succeed. A miss re-enters the original loop with its stack untouched.
    pub(super) fn emit_context_window(&mut self, window: &Window<'_>) {
        let way = match window.kind {
            2 => 0,
            3 => 1,
            0 => 2,
            _ => return,
        };
        let width = window.width;
        if window.displacement > (RUNTIME_EXACT_READ_CACHE_CAPACITY - width) as u64 {
            return;
        }
        let miss = self.fresh_label("context_window_miss");
        self.emit("# context read: complete immutable range or original scalar loop");
        self.emit_operand_to_register("a0", window.view);
        self.emit_operand_to_register("a1", window.base);
        self.emit_add_immediate("t0", "s11", self.exact_read_cache_header_size() + way * RUNTIME_EXACT_READ_CACHE_ENTRY_SIZE);
        self.emit_load(LoadOp::Double, "t1", "t0", 24);
        self.emit(format!("beqz t1, {miss}"));
        self.emit_load(LoadOp::Double, "t1", "t0", 0);
        self.emit(format!("bne t1, a0, {miss}"));
        self.emit_load(LoadOp::Double, "t1", "t0", 32);
        self.emit(format!("li t2, {}", window.kind));
        self.emit(format!("bne t1, t2, {miss}"));
        self.emit_load(LoadOp::Double, "t1", "t0", 8);
        self.emit(format!("bnez t1, {miss}"));
        self.emit_load(LoadOp::Double, "t1", "t0", 16);
        self.emit(format!("bltu t1, a1, {miss}"));
        self.emit("sub t1, t1, a1");
        self.emit(format!("li t2, {}", window.displacement + width as u64));
        self.emit(format!("bltu t1, t2, {miss}"));
        self.emit("add t0, t0, a1");
        let start = 56 + window.displacement as usize;
        match window.operation {
            Operation::LittleEndian { number, done } => {
                self.emit_load(LoadOp::Double, "t1", "t0", start);
                self.emit_stack_store("t1", self.scalar_slot_offset(number.id));
                self.emit(format!("j {}", self.block_label(done)));
            }
            Operation::Compare { bytes, equal, different } => {
                // Dynamic indexing uses this same pointer and size check.
                if let Some(size) = self.fixed_byte_param_size_offsets.get(&bytes.id).copied() {
                    let IrType::Array(_, length) = bytes.ty else { unreachable!() };
                    self.emit_stack_load("t1", size);
                    self.emit(format!("li t2, {length}"));
                    self.emit(format!("bne t1, t2, {miss}"));
                }
                self.emit_stack_load("a2", self.scalar_slot_offset(bytes.id));
                for offset in (0..width).step_by(8) {
                    if offset + 8 <= width {
                        self.emit_load(LoadOp::Double, "t1", "t0", start + offset);
                        self.emit_load(LoadOp::Double, "t2", "a2", offset);
                        self.emit(format!("bne t1, t2, {}", self.block_label(different)));
                    } else {
                        for i in offset..width {
                            self.emit_load(LoadOp::ByteUnsigned, "t1", "t0", start + i);
                            self.emit_load(LoadOp::ByteUnsigned, "t2", "a2", i);
                            self.emit(format!("bne t1, t2, {}", self.block_label(different)));
                        }
                    }
                }
                self.emit(format!("j {}", self.block_label(equal)));
            }
        }
        self.emit_label(&miss);
    }
}
