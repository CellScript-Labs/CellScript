//! Complete capacity-field scans shared by source cardinality and bounded
//! selection lowering. A missing Type field must never terminate this scan.

use super::*;

// Six SourceView tags, each with a published length and four capacities.
// The header-dep lane is never populated. A way evicted by ordinary reads
// must be reinitialized before the next complete scan.
const CAPACITY_KIND: u64 = 5;
const PREFIX: usize = 4;
const STRIDE: usize = (1 + PREFIX) * 8;
const LANES: usize = CKB_SOURCE_VIEW_GROUP_OUTPUT as usize;
const _: () = assert!(STRIDE * LANES <= RUNTIME_EXACT_READ_CACHE_CAPACITY);

/// Caller-owned, disjoint eight-byte slots; `source` contains a validated CKB
/// Cell source. The caller owns the frame and terminal failure labels.
pub(super) struct CellScanFrame {
    pub source: usize,
    pub index: usize,
    pub length: usize,
    pub buffer: usize,
}

impl CodeGenerator {
    /// Address a lane in a6. The producer has already checked the tag in
    /// a0. The consumer checks it before accessing any lane.
    fn capacity_lane(&mut self, miss: Option<&str>) {
        self.emit_add_immediate("a6", "s11", self.exact_read_cache_header_size() + RUNTIME_EXACT_READ_CACHE_ENTRY_SIZE);
        let reset = self.fresh_label("capacity_reset");
        let ready = self.fresh_label("capacity_ready");
        self.emit_load(LoadOp::Double, "t0", "a6", 24);
        self.emit(format!("beqz t0, {}", miss.unwrap_or(&reset)));
        self.emit_load(LoadOp::Double, "t0", "a6", 32);
        self.emit(format!("li t1, {CAPACITY_KIND}"));
        if let Some(miss) = miss {
            self.emit(format!("bne t0, t1, {miss}"));
        } else {
            self.emit(format!("beq t0, t1, {ready}"));
            self.emit_label(&reset);
            if self.module_uses_exact_read_hot_cache {
                let keep = self.fresh_label("capacity_keep_hot");
                self.emit(format!("bne s10, a6, {keep}"));
                self.emit("li s10, 0");
                self.emit_label(&keep);
            }
            for i in 0..LANES {
                self.emit_store(StoreOp::Double, "zero", "a6", 56 + i * STRIDE);
            }
            self.emit(format!("li t0, {CAPACITY_KIND}"));
            self.emit_store(StoreOp::Double, "t0", "a6", 32);
            self.emit("li t0, 1");
            self.emit_store(StoreOp::Double, "t0", "a6", 24);
            self.emit_label(&ready);
        }
        self.emit("srli t0, a0, 32");
        self.emit_add_immediate("t0", "t0", -1);
        if let Some(miss) = miss {
            self.emit(format!("li t1, {LANES}"));
            self.emit(format!("bgeu t0, t1, {miss}"));
        }
        self.emit(format!("li t1, {STRIDE}"));
        self.emit("mul t0, t0, t1");
        self.emit("add a6, a6, t0");
    }

    pub(super) fn emit_scanned_capacity_hit(&mut self) {
        let miss = self.fresh_label("capacity_miss");
        self.capacity_lane(Some(&miss));
        self.emit("slli t0, a0, 32");
        self.emit("srli t0, t0, 32");
        self.emit_load(LoadOp::Double, "t1", "a6", 56);
        self.emit(format!("bgeu t0, t1, {miss}"));
        self.emit("slli t0, t0, 3");
        self.emit("add t0, a6, t0");
        self.emit_load(LoadOp::Double, "a0", "t0", 64);
        self.emit("li a1, 0");
        self.emit("ret");
        self.emit_label(&miss);
    }

    /// Start at global/source index zero and return the exact count in a0.
    /// Only INDEX_OUT_OF_BOUND terminates successfully. With a bound, the
    /// capacity probe at that bound is mandatory: an existing Cell rejects.
    /// Clobbers caller-saved registers; all live scan state is in `frame`.
    /// The optional bound does not change the existing unbounded cell_count API.
    pub(super) fn emit_cell_source_count_scan(&mut self, frame: CellScanFrame, bound: Option<usize>, invalid: &str, over_bound: &str) {
        if let Some(bound) = bound {
            assert!((1..=64).contains(&bound), "exact-role scan bounds must be validated before codegen");
        }
        let scan = self.fresh_label("cell_source_scan");
        let end = self.fresh_label("cell_source_scan_end");
        let capacities = bound.is_none() && self.context_reads.capacities;
        if capacities {
            self.capacity_lane(None);
        }
        self.emit_stack_store("zero", frame.index);
        self.emit_label(&scan);
        self.emit("li t0, 8");
        self.emit_stack_store("t0", frame.length);
        self.emit_sp_addi("a0", frame.buffer);
        self.emit_sp_addi("a1", frame.length);
        self.emit("li a2, 0");
        self.emit_stack_load("a3", frame.index);
        self.emit_stack_load("a4", frame.source);
        self.emit(format!("li a5, {CKB_CELL_FIELD_CAPACITY}"));
        self.emit(format!("li a7, {}", self.runtime_abi().load_cell_by_field));
        self.emit("ecall");
        self.emit(format!("li t0, {CKB_INDEX_OUT_OF_BOUND}"));
        self.emit(format!("beq a0, t0, {end}"));
        self.emit(format!("bnez a0, {invalid}"));
        self.emit_stack_load("t0", frame.length);
        self.emit("li t1, 8");
        self.emit(format!("bne t0, t1, {invalid}"));
        self.emit_stack_load("t0", frame.index);
        if capacities {
            let skip = self.fresh_label("capacity_skip");
            self.emit(format!("li t1, {PREFIX}"));
            self.emit(format!("bgeu t0, t1, {skip}"));
            self.emit("slli t1, t0, 3");
            self.emit("add t1, a6, t1");
            self.emit_stack_load("t2", frame.buffer);
            self.emit_store(StoreOp::Double, "t2", "t1", 64);
            self.emit_label(&skip);
        }
        if let Some(bound) = bound {
            self.emit(format!("li t1, {bound}"));
            self.emit(format!("bgeu t0, t1, {over_bound}"));
        }
        self.emit_add_immediate("t0", "t0", 1);
        self.emit(format!("beqz t0, {invalid}"));
        self.emit_stack_store("t0", frame.index);
        self.emit(format!("j {scan}"));
        self.emit_label(&end);
        self.emit_stack_load("a0", frame.index);
        if capacities {
            let publish = self.fresh_label("capacity_publish");
            self.emit(format!("li t0, {PREFIX}"));
            self.emit(format!("bgeu a0, t0, {publish}"));
            self.emit("mv t0, a0");
            self.emit_label(&publish);
            self.emit_store(StoreOp::Double, "t0", "a6", 56);
        }
    }
}

#[cfg(test)]
mod tests;
