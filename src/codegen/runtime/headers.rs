use super::super::{ckb_abi, CellScriptRuntimeError, CodeGenerator};

impl CodeGenerator {
    pub(super) fn emit_runtime_input_header(&mut self, enabled: bool, rate: bool) {
        let symbol = if rate { "__dao_try_input_accumulated_rate" } else { "__ckb_input_has_header" };
        self.emit_global(symbol);
        self.emit_label(symbol);
        if !enabled {
            self.emit_process_failure(CellScriptRuntimeError::SyscallFailed);
            return;
        }
        let invalid = self.fresh_label("input_header_invalid_source");
        let absent = self.fresh_label("input_header_absent");
        let malformed = self.fresh_label("input_header_malformed");
        let done = self.fresh_label("input_header_done");
        self.emit_stack_adjustment(-16);
        self.emit_decode_input_source_view_to_t1_t2(&invalid);
        // A zero-capacity probe asks only for the header length. Reading
        // the rate instead copies eight bytes and reports the entire suffix.
        let offset = if rate { super::super::CKB_DAO_HEADER_ACCUMULATED_RATE_ABSOLUTE_OFFSET } else { 0 };
        if rate {
            self.emit("li t0, 8");
            self.emit_stack_store("t0", 0);
        } else {
            self.emit_stack_store("zero", 0);
        }
        self.emit_sp_addi("a0", 8);
        self.emit_sp_addi("a1", 0);
        self.emit(format!("li a2, {offset}"));
        self.emit("mv a3, t1");
        self.emit("mv a4, t2");
        self.emit(format!("li a7, {}", self.runtime_abi().load_header));
        self.emit("ecall");
        self.emit(format!("li t0, {}", ckb_abi::syscall_error::ITEM_MISSING));
        self.emit(format!("beq a0, t0, {absent}"));
        self.emit(format!("li t0, {}", ckb_abi::syscall_error::INDEX_OUT_OF_BOUND));
        self.emit(format!("beq a0, t0, {invalid}"));
        self.emit_return_on_syscall_error(CellScriptRuntimeError::SyscallFailed);
        self.emit_stack_load("t0", 0);
        self.emit(format!("li t1, {}", ckb_abi::header::SERIALIZED_SIZE as u64 - offset));
        self.emit(format!("bne t0, t1, {malformed}"));
        if rate {
            // Option<u64> uses a one-byte tag followed by the LE payload.
            self.emit_stack_load("t0", 8);
            self.emit("srli a1, t0, 56");
            self.emit("slli a0, t0, 8");
            self.emit_add_immediate("a0", "a0", 1);
        } else {
            self.emit("li a0, 1");
        }
        self.emit(format!("j {done}"));
        self.emit_label(&absent);
        self.emit("li a0, 0");
        if rate {
            self.emit("li a1, 0");
        }
        self.emit_label(&done);
        self.emit_stack_adjustment(16);
        self.emit("ret");
        self.emit_label(&invalid);
        self.emit_process_failure(CellScriptRuntimeError::CkbSourceViewInvalid);
        self.emit_label(&malformed);
        self.emit_process_failure(CellScriptRuntimeError::ExactSizeMismatch);
    }

    pub(super) fn emit_runtime_header_field_u64(
        &mut self,
        symbol: &str,
        field_name: &str,
        field_id: u64,
        enabled: bool,
        disabled_reason: &str,
    ) {
        self.emit_global(symbol);
        self.emit_label(symbol);
        if !enabled {
            self.emit(format!("# cellscript abi: {}", disabled_reason));
            self.emit_process_failure(CellScriptRuntimeError::ConsumeInvalidOperand);
            return;
        }

        let abi = self.runtime_abi();
        self.emit_large_addi("sp", "sp", -32);
        self.emit_stack_store("ra", 24);
        self.emit(format!("# cellscript abi: LOAD_HEADER_BY_FIELD field={} source=HeaderDep index=0", field_name));
        self.emit("li t0, 8");
        self.emit_stack_store("t0", 8);
        self.emit_sp_addi("a0", 16);
        self.emit_sp_addi("a1", 8);
        self.emit("li a2, 0");
        self.emit("li a3, 0");
        self.emit(format!("li a4, {}", abi.source_header_dep));
        self.emit(format!("li a5, {}", field_id));
        self.emit(format!("li a7, {}", abi.load_header_by_field));
        self.emit("ecall");
        self.emit_return_on_syscall_error(CellScriptRuntimeError::SyscallFailed);
        self.emit_loaded_schema_exact_size_check(8, 8, "header scalar return");
        self.emit_stack_load("a0", 16);
        self.emit_stack_load("ra", 24);
        self.emit_large_addi("sp", "sp", 32);
        self.emit("ret");
    }

    pub(super) fn emit_runtime_header_dep_field_u64(
        &mut self,
        symbol: &str,
        field_name: &str,
        field_id: u64,
        enabled: bool,
        disabled_reason: &str,
    ) {
        self.emit_global(symbol);
        self.emit_label(symbol);
        if !enabled {
            self.emit(format!("# cellscript abi: {}", disabled_reason));
            self.emit_process_failure(CellScriptRuntimeError::ConsumeInvalidOperand);
            return;
        }

        let invalid = self.fresh_label("header_dep_view_invalid");
        let abi = self.runtime_abi();
        self.emit_large_addi("sp", "sp", -32);
        self.emit_stack_store("ra", 24);
        self.emit_decode_source_view_to_t1_t2(&invalid);
        self.emit(format!("li t0, {}", abi.source_header_dep));
        self.emit(format!("bne t2, t0, {}", invalid));
        self.emit(format!("# cellscript abi: LOAD_HEADER_BY_FIELD field={} source=HeaderDep index=SourceView", field_name));
        self.emit("li t0, 8");
        self.emit_stack_store("t0", 8);
        self.emit_sp_addi("a0", 16);
        self.emit_sp_addi("a1", 8);
        self.emit("li a2, 0");
        self.emit("mv a3, t1");
        self.emit("mv a4, t2");
        self.emit(format!("li a5, {}", field_id));
        self.emit(format!("li a7, {}", abi.load_header_by_field));
        self.emit("ecall");
        self.emit_return_on_syscall_error(CellScriptRuntimeError::HeaderDepMissing);
        self.emit_loaded_schema_exact_size_check(8, 8, "HeaderDep scalar return");
        self.emit_stack_load("a0", 16);
        self.emit_stack_load("ra", 24);
        self.emit_large_addi("sp", "sp", 32);
        self.emit("ret");

        self.emit_label(&invalid);
        self.emit_process_failure(CellScriptRuntimeError::CkbSourceViewInvalid);
    }

    pub(super) fn emit_runtime_header_dep_full_u64(
        &mut self,
        symbol: &str,
        field_name: &str,
        field_offset: usize,
        enabled: bool,
        disabled_reason: &str,
    ) {
        self.emit_global(symbol);
        self.emit_label(symbol);
        if !enabled {
            self.emit(format!("# cellscript abi: {disabled_reason}"));
            self.emit_process_failure(CellScriptRuntimeError::ConsumeInvalidOperand);
            return;
        }

        const SIZE_OFFSET: usize = 0;
        const HEADER_OFFSET: usize = 16;
        const FRAME_SIZE: usize = HEADER_OFFSET + ckb_abi::header::SERIALIZED_SIZE;
        const _: () = assert!(FRAME_SIZE.is_multiple_of(16));

        let invalid = self.fresh_label("header_dep_full_view_invalid");
        let malformed = self.fresh_label("header_dep_full_malformed");
        let abi = self.runtime_abi();
        self.emit_large_addi("sp", "sp", -(FRAME_SIZE as i64));
        self.emit_decode_source_view_to_t1_t2(&invalid);
        self.emit(format!("li t0, {}", abi.source_header_dep));
        self.emit(format!("bne t2, t0, {invalid}"));
        self.emit(format!(
            "# cellscript abi: LOAD_HEADER exact Molecule Header size={} source=HeaderDep index=SourceView; {} offset={} width={}",
            ckb_abi::header::SERIALIZED_SIZE,
            field_name,
            field_offset,
            ckb_abi::header::SCALAR_WIDTH
        ));
        self.emit(format!("li t0, {}", ckb_abi::header::SERIALIZED_SIZE));
        self.emit_stack_store("t0", SIZE_OFFSET);
        self.emit_sp_addi("a0", HEADER_OFFSET);
        self.emit_sp_addi("a1", SIZE_OFFSET);
        self.emit("li a2, 0");
        self.emit("mv a3, t1");
        self.emit("mv a4, t2");
        self.emit(format!("li a7, {}", abi.load_header));
        self.emit("ecall");
        self.emit_return_on_syscall_error(CellScriptRuntimeError::HeaderDepMissing);
        self.emit_stack_load("t0", SIZE_OFFSET);
        self.emit(format!("li t1, {}", ckb_abi::header::SERIALIZED_SIZE));
        self.emit(format!("bne t0, t1, {malformed}"));
        self.emit_stack_load("a0", HEADER_OFFSET + field_offset);
        self.emit_large_addi("sp", "sp", FRAME_SIZE as i64);
        self.emit("ret");

        self.emit_label(&malformed);
        self.emit_process_failure(CellScriptRuntimeError::ExactSizeMismatch);
        self.emit_label(&invalid);
        self.emit_process_failure(CellScriptRuntimeError::CkbSourceViewInvalid);
    }

    pub(super) fn emit_runtime_header_hash(&mut self, symbol: &str, creation: bool, enabled: bool) {
        self.emit_global(symbol);
        self.emit_label(symbol);
        if !enabled {
            self.emit_process_failure(CellScriptRuntimeError::ConsumeInvalidOperand);
            return;
        }

        const SIZE_OFFSET: usize = 0;
        const OUTPUT_OFFSET: usize = 8;
        const RETURN_OFFSET: usize = 16;
        const HEADER_OFFSET: usize = 32;
        const FRAME_SIZE: usize = HEADER_OFFSET + ckb_abi::header::SERIALIZED_SIZE;
        const _: () = assert!(FRAME_SIZE.is_multiple_of(16));

        let invalid = self.fresh_label("header_hash_view_invalid");
        let malformed = self.fresh_label("header_hash_malformed");
        let abi = self.runtime_abi();
        self.emit_stack_adjustment(-(FRAME_SIZE as i64));
        self.emit_stack_store("ra", RETURN_OFFSET);
        self.emit_stack_store("a1", OUTPUT_OFFSET);
        self.emit("srli t0, a0, 32");
        if creation {
            // Local view tags for ordinary sources equal their syscall values.
            let source_ready = self.fresh_label("creation_header_source_ready");
            self.emit(format!("li t2, {}", ckb_abi::source::INPUT));
            self.emit(format!("beq t0, t2, {source_ready}"));
            self.emit(format!("li t2, {}", ckb_abi::source::CELL_DEP));
            self.emit(format!("beq t0, t2, {source_ready}"));
            self.emit(format!("li t2, {}", ckb_abi::source_view::GROUP_INPUT));
            self.emit(format!("bne t0, t2, {invalid}"));
            self.emit(format!("li t2, {}", abi.source_group_input));
            self.emit_label(&source_ready);
        } else {
            self.emit(format!("li t2, {}", abi.source_header_dep));
            self.emit(format!("bne t0, t2, {invalid}"));
        }
        self.emit("slli a3, a0, 32");
        self.emit("srli a3, a3, 32");
        self.emit(format!("li t0, {}", ckb_abi::header::SERIALIZED_SIZE));
        self.emit_stack_store("t0", SIZE_OFFSET);
        self.emit_sp_addi("a0", HEADER_OFFSET);
        self.emit_sp_addi("a1", SIZE_OFFSET);
        self.emit("li a2, 0");
        self.emit("mv a4, t2");
        self.emit(format!("li a7, {}", abi.load_header));
        self.emit("ecall");
        self.emit_return_on_syscall_error(CellScriptRuntimeError::HeaderDepMissing);
        self.emit_stack_load("t0", SIZE_OFFSET);
        self.emit(format!("li a1, {}", ckb_abi::header::SERIALIZED_SIZE));
        self.emit(format!("bne t0, a1, {malformed}"));
        self.emit_sp_addi("a0", HEADER_OFFSET);
        self.emit_stack_load("a2", OUTPUT_OFFSET);
        self.emit("call __ckb_hash_blake2b_var");
        self.emit_stack_load("ra", RETURN_OFFSET);
        self.emit_stack_adjustment(FRAME_SIZE as i64);
        self.emit("ret");

        self.emit_label(&malformed);
        self.emit_process_failure(CellScriptRuntimeError::ExactSizeMismatch);
        self.emit_label(&invalid);
        self.emit_process_failure(CellScriptRuntimeError::CkbSourceViewInvalid);
    }

    pub(super) fn emit_runtime_input_field_u64(
        &mut self,
        symbol: &str,
        field_name: &str,
        field_id: u64,
        enabled: bool,
        disabled_reason: &str,
    ) {
        self.emit_global(symbol);
        self.emit_label(symbol);
        if !enabled {
            self.emit(format!("# cellscript abi: {}", disabled_reason));
            self.emit_process_failure(CellScriptRuntimeError::ConsumeInvalidOperand);
            return;
        }

        let abi = self.runtime_abi();
        self.emit_large_addi("sp", "sp", -32);
        self.emit_stack_store("ra", 24);
        self.emit(format!("# cellscript abi: LOAD_INPUT_BY_FIELD field={} source=GroupInput index=0", field_name));
        self.emit("li t0, 8");
        self.emit_stack_store("t0", 8);
        self.emit_sp_addi("a0", 16);
        self.emit_sp_addi("a1", 8);
        self.emit("li a2, 0");
        self.emit("li a3, 0");
        self.emit(format!("li a4, {}", abi.source_group_input));
        self.emit(format!("li a5, {}", field_id));
        self.emit(format!("li a7, {}", abi.load_input_by_field));
        self.emit("ecall");
        self.emit_return_on_syscall_error(CellScriptRuntimeError::SyscallFailed);
        self.emit_loaded_schema_exact_size_check(8, 8, "input scalar return");
        self.emit_stack_load("a0", 16);
        self.emit_stack_load("ra", 24);
        self.emit_large_addi("sp", "sp", 32);
        self.emit("ret");
    }
}
