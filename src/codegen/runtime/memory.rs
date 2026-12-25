use super::super::{CodeGenerator, LoadOp, StoreOp};

impl CodeGenerator {
    pub(super) fn emit_runtime_memcmp_fixed(&mut self) {
        self.emit_global("__cellscript_memcmp_fixed");
        self.emit_label("__cellscript_memcmp_fixed");
        self.emit("# cellscript abi: fixed-byte helper compares a0/a1 for a2 bytes; returns a0=0 when equal");
        let loop_label = ".L__cellscript_memcmp_fixed_loop";
        let mismatch_label = ".L__cellscript_memcmp_fixed_mismatch";
        let equal_label = ".L__cellscript_memcmp_fixed_equal";
        self.emit(format!("beqz a2, {}", equal_label));
        self.emit_label(loop_label);
        self.emit_load(LoadOp::ByteUnsigned, "t0", "a0", 0);
        self.emit_load(LoadOp::ByteUnsigned, "t1", "a1", 0);
        self.emit("sub t2, t0, t1");
        self.emit(format!("bnez t2, {}", mismatch_label));
        self.emit_add_immediate("a0", "a0", 1);
        self.emit_add_immediate("a1", "a1", 1);
        self.emit_add_immediate("a2", "a2", -1);
        self.emit(format!("bnez a2, {}", loop_label));
        self.emit_label(equal_label);
        self.emit("li a0, 0");
        self.emit("ret");
        self.emit_label(mismatch_label);
        self.emit("li a0, 1");
        self.emit("ret");
    }

    pub(super) fn emit_runtime_memzero_fixed(&mut self) {
        self.emit_global("__cellscript_memzero_fixed");
        self.emit_label("__cellscript_memzero_fixed");
        self.emit("# cellscript abi: fixed-byte helper checks a0 for a1 zero bytes; returns a0=0 when all zero");
        let loop_label = ".L__cellscript_memzero_fixed_loop";
        let mismatch_label = ".L__cellscript_memzero_fixed_mismatch";
        let equal_label = ".L__cellscript_memzero_fixed_equal";
        self.emit(format!("beqz a1, {}", equal_label));
        self.emit_label(loop_label);
        self.emit_load(LoadOp::ByteUnsigned, "t0", "a0", 0);
        self.emit(format!("bnez t0, {}", mismatch_label));
        self.emit_add_immediate("a0", "a0", 1);
        self.emit_add_immediate("a1", "a1", -1);
        self.emit(format!("bnez a1, {}", loop_label));
        self.emit_label(equal_label);
        self.emit("li a0, 0");
        self.emit("ret");
        self.emit_label(mismatch_label);
        self.emit("li a0, 1");
        self.emit("ret");
    }

    pub(super) fn emit_runtime_memcpy_fixed(&mut self) {
        self.emit_global("__cellscript_memcpy_fixed");
        self.emit_label("__cellscript_memcpy_fixed");
        self.emit("# cellscript abi: fixed-byte helper copies a0 to a1 for a2 bytes; returns a0=0");
        let loop_label = ".L__cellscript_memcpy_fixed_loop";
        let done_label = ".L__cellscript_memcpy_fixed_done";
        self.emit(format!("beqz a2, {}", done_label));
        self.emit_label(loop_label);
        self.emit_load(LoadOp::ByteUnsigned, "t0", "a0", 0);
        self.emit_store(StoreOp::Byte, "t0", "a1", 0);
        self.emit_add_immediate("a0", "a0", 1);
        self.emit_add_immediate("a1", "a1", 1);
        self.emit_add_immediate("a2", "a2", -1);
        self.emit(format!("bnez a2, {}", loop_label));
        self.emit_label(done_label);
        self.emit("li a0, 0");
        self.emit("ret");
    }

    pub(super) fn emit_runtime_size_guards(&mut self) {
        self.emit_global("__cellscript_require_min_size");
        self.emit_label("__cellscript_require_min_size");
        self.emit("# cellscript abi: returns a0=0 when actual size a0 is at least required size a1");
        self.emit("slt a0, a0, a1");
        self.emit("ret");

        self.emit_global("__cellscript_require_exact_size");
        self.emit_label("__cellscript_require_exact_size");
        self.emit("# cellscript abi: returns a0=0 when actual size a0 equals expected size a1");
        self.emit("sub a0, a0, a1");
        self.emit("ret");
    }

    /// Internal ABI: a0=total size of a loaded Molecule table, a1=address of
    /// its bytes, a2=field count. Returns a1=0 when the first field starts
    /// where the header ends and every field offset is ordered and inside
    /// the table, including those of fields the caller never reads; a1=1
    /// otherwise. a0 keeps the total size and t4..t6 are preserved; t0..t3,
    /// a1 and a2 are scratch. One loop replaces an unrolled copy in every
    /// block that loads a table. The 16-byte private frame is the only memory
    /// it writes. No nested calls.
    pub(super) fn emit_runtime_table_layout_guard(&mut self) {
        use super::super::align_frame;
        const STACK_FRAME_BYTES: i64 = align_frame(16) as i64;
        self.entry_frame_sizes.insert("__cellscript_require_table_layout".to_string(), 16);
        self.emit_global("__cellscript_require_table_layout");
        self.emit_label("__cellscript_require_table_layout");
        self.emit("# cellscript abi: a0=total a1=table a2=field_count; returns a1=0 when the layout is canonical");
        let next = self.fresh_label("table_layout_next");
        let ordered = self.fresh_label("table_layout_ordered");
        let in_table = self.fresh_label("table_layout_in_table");
        let ok = self.fresh_label("table_layout_ok");
        let bad = self.fresh_label("table_layout_bad");
        let done = self.fresh_label("table_layout_done");
        self.emit_stack_adjustment(-STACK_FRAME_BYTES);
        self.emit_stack_store("ra", 8);
        // The header holds the total size and one offset per field, so the
        // first field must start exactly at 4 + 4 * count.
        self.emit("slli t1, a2, 2");
        self.emit_add_immediate("t1", "t1", 4);
        self.emit_add_immediate("a1", "a1", 4);
        self.emit("li t2, 1");
        self.emit_label(&next);
        self.emit(format!("beqz a2, {ok}"));
        // Table bytes may sit at any stack alignment: load little-endian bytewise.
        self.emit_load(LoadOp::ByteUnsigned, "t3", "a1", 0);
        for byte_index in 1..4 {
            self.emit_load(LoadOp::ByteUnsigned, "t0", "a1", byte_index);
            self.emit(format!("slli t0, t0, {}", byte_index * 8));
            self.emit("or t3, t3, t0");
        }
        self.emit(format!("beqz t2, {ordered}"));
        // No bytes may hide between the header and the first field.
        self.emit("li t2, 0");
        self.emit(format!("bne t3, t1, {bad}"));
        self.emit(format!("j {in_table}"));
        self.emit_label(&ordered);
        self.emit(format!("bltu t3, t1, {bad}"));
        self.emit_label(&in_table);
        self.emit(format!("bltu a0, t3, {bad}"));
        self.emit("add t1, t3, zero");
        self.emit_add_immediate("a1", "a1", 4);
        self.emit_add_immediate("a2", "a2", -1);
        self.emit(format!("j {next}"));
        self.emit_label(&ok);
        self.emit("li a1, 0");
        self.emit(format!("j {done}"));
        self.emit_label(&bad);
        self.emit("li a1, 1");
        self.emit_label(&done);
        self.emit_stack_load("ra", 8);
        self.emit_stack_adjustment(STACK_FRAME_BYTES);
        self.emit("ret");
    }
}
