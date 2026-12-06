use super::*;

// CKB reports either SUCCESS with zero bytes or OTHER_END_CLOSED when the
// remaining endpoint sees EOF, according to when the child closes its end.
const OTHER_END_CLOSED: u64 = 7;

impl CodeGenerator {
    pub(super) fn emit_runtime_spawn_read_cell_dep_u64(&mut self, enabled: bool) {
        let symbol = RuntimeHelper::CkbSpawnReadCellDepU64.symbol();
        self.emit_global(symbol);
        self.emit_label(symbol);
        if !enabled {
            self.emit_process_failure(CellScriptRuntimeError::SyscallFailed);
            return;
        }

        const DEP: usize = 0;
        const EXPECTED: usize = 8;
        const READ_END: usize = 16;
        const WRITE_END: usize = 24;
        const CHILD: usize = 32;
        const LENGTH: usize = 40;
        const RESULT: usize = 48;
        const SCRATCH: usize = 56;
        const HASH: usize = 64;
        const SAVED_RA: usize = 104;
        const FRAME: i64 = 112;
        let failed = self.fresh_label("ckb_child_read_failed");
        let eof = self.fresh_label("ckb_child_read_eof");
        let compare = self.fresh_label("ckb_child_read_compare_data_hash");

        self.emit_stack_adjustment(-FRAME);
        self.emit_stack_store("ra", SAVED_RA);
        self.emit_stack_store("a0", DEP);
        self.emit_stack_store("a1", EXPECTED);
        self.emit("li t0, 32");
        self.emit_stack_store("t0", LENGTH);
        self.emit_sp_addi("a0", HASH);
        self.emit_sp_addi("a1", LENGTH);
        self.emit("li a2, 0");
        self.emit_stack_load("a3", DEP);
        self.emit(format!("li a4, {CKB_SOURCE_CELL_DEP}"));
        self.emit(format!("li a5, {CKB_CELL_FIELD_DATA_HASH}"));
        self.emit_ipc_syscall(ckb_abi::syscall::LOAD_CELL_BY_FIELD);
        self.emit(format!("bnez a0, {failed}"));
        self.emit_stack_load("t0", LENGTH);
        self.emit("li t1, 32");
        self.emit(format!("bne t0, t1, {failed}"));
        self.emit_sp_addi("t2", HASH);
        self.emit_stack_load("t3", EXPECTED);
        self.emit_label(&compare);
        self.emit_load(LoadOp::ByteUnsigned, "t4", "t2", 0);
        self.emit_load(LoadOp::ByteUnsigned, "t5", "t3", 0);
        self.emit(format!("bne t4, t5, {failed}"));
        self.emit_add_immediate("t2", "t2", 1);
        self.emit_add_immediate("t3", "t3", 1);
        self.emit_add_immediate("t1", "t1", -1);
        self.emit(format!("bnez t1, {compare}"));

        self.emit_sp_addi("a0", READ_END);
        self.emit_ipc_syscall(ckb_abi::syscall::PIPE);
        self.emit(format!("bnez a0, {failed}"));
        self.emit_stack_load("a0", DEP);
        self.emit_stack_load("a1", WRITE_END);
        self.emit("call __ckb_spawn_with_fd1");
        self.emit(format!("bnez a0, {failed}"));
        self.emit_stack_store("a1", CHILD);

        self.emit("li t0, 8");
        self.emit_stack_store("t0", LENGTH);
        self.emit_stack_load("a0", READ_END);
        self.emit_sp_addi("a1", RESULT);
        self.emit_sp_addi("a2", LENGTH);
        self.emit_ipc_syscall(ckb_abi::syscall::READ);
        self.emit(format!("bnez a0, {failed}"));
        self.emit_stack_load("t0", LENGTH);
        self.emit("li t1, 8");
        self.emit(format!("bne t0, t1, {failed}"));

        self.emit("li t0, 1");
        self.emit_stack_store("t0", LENGTH);
        self.emit_stack_load("a0", READ_END);
        self.emit_sp_addi("a1", SCRATCH);
        self.emit_sp_addi("a2", LENGTH);
        self.emit_ipc_syscall(ckb_abi::syscall::READ);
        self.emit(format!("li t0, {OTHER_END_CLOSED}"));
        self.emit(format!("beq a0, t0, {eof}"));
        self.emit(format!("bnez a0, {failed}"));
        self.emit_stack_load("t0", LENGTH);
        self.emit(format!("bnez t0, {failed}"));
        self.emit_label(&eof);

        self.emit_stack_load("a0", READ_END);
        self.emit_ipc_syscall(ckb_abi::syscall::CLOSE);
        self.emit(format!("bnez a0, {failed}"));
        self.emit_stack_store("zero", SCRATCH);
        self.emit_stack_load("a0", CHILD);
        self.emit_sp_addi("a1", SCRATCH);
        self.emit_ipc_syscall(ckb_abi::syscall::WAIT);
        self.emit(format!("bnez a0, {failed}"));
        self.emit_stack_load_byte("t0", SCRATCH);
        self.emit(format!("bnez t0, {failed}"));
        self.emit_stack_load("a0", RESULT);
        self.emit_stack_load("ra", SAVED_RA);
        self.emit_stack_adjustment(FRAME);
        self.emit("ret");

        self.emit_label(&failed);
        self.emit_process_failure(CellScriptRuntimeError::SyscallFailed);
    }

    fn emit_ipc_syscall(&mut self, number: u64) {
        self.emit(format!("li a7, {number}"));
        self.emit("ecall");
    }
}
