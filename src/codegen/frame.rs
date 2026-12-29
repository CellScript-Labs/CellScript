use super::*;

impl CodeGenerator {
    /// One address calculation for scalar VarIds, including pointer formation.
    /// Unclassified functions retain identity mapping.
    pub(super) fn scalar_slot_offset(&self, id: impl std::borrow::Borrow<usize>) -> usize {
        self.storage.scalar_offset(*id.borrow())
    }
    pub(super) fn emit_prologue(&mut self) {
        self.emit_large_addi("sp", "sp", -(self.storage.frame_size as i64));
        self.emit_stack_store("ra", self.storage.frame_size - 8);
        self.emit_stack_store("fp", self.storage.frame_size - 16);
        self.emit_sp_addi("fp", self.storage.frame_size);
        if let Some(cache_offset) = self.storage.exact_read_cache_offset {
            self.emit_stack_store("zero", cache_offset);
            self.emit_stack_store("zero", cache_offset + 8);
            self.emit_stack_store("s11", cache_offset + 16);
            if self.module_uses_exact_read_hot_cache {
                for (index, register) in ["s10", "s9", "s8", "s7", "s6", "s5"].iter().enumerate() {
                    self.emit_stack_store(register, cache_offset + 24 + index * 8);
                }
            }
            let header_size = self.exact_read_cache_header_size();
            for way in 0..RUNTIME_EXACT_READ_CACHE_WAYS {
                self.emit_stack_store("zero", cache_offset + header_size + way * RUNTIME_EXACT_READ_CACHE_ENTRY_SIZE + 24);
            }
            self.emit_sp_addi("s11", cache_offset);
            if self.module_uses_exact_read_hot_cache {
                self.emit("li s10, 0");
            }
        }
    }

    pub(super) fn emit_epilogue(&mut self) {
        if let Some(function) = &self.current_function {
            self.emit(format!("j .L{}_epilogue", function));
            return;
        }
        self.emit_epilogue_body();
    }

    pub(super) fn emit_fail(&mut self, error: CellScriptRuntimeError) {
        if let Some(label) = self.shared_failure_label(error) {
            self.emit(format!("j {label}"));
            return;
        }
        self.emit_process_failure(error);
    }

    pub(super) fn shared_failure_label(&mut self, error: CellScriptRuntimeError) -> Option<String> {
        let function = self.current_function.as_ref()?;
        self.fail_handler_codes.insert(error);
        Some(format!(".L{function}_fail_{}", error.code()))
    }

    /// Terminate the VM process even inside a value-returning helper. Returning
    /// an error in a0 would let a caller mistake it for a scalar or byte pointer.
    /// A fresh label makes the exact error constant independently addressable
    /// in machine evidence. No frame/RA or caller-live registers must survive.
    pub(super) fn emit_process_failure(&mut self, error: CellScriptRuntimeError) {
        let failure = self.fresh_label(&format!("verifier_failure_{}", error.code()));
        self.emit_label(&failure);
        self.emit_runtime_error_comment(error);
        self.emit(format!("li a0, {}", error.code()));
        self.emit_process_failure_status();
    }

    /// a0 holds a nonzero verifier status already checked by the caller. This
    /// does not apply to ordinary scalar returns or deliberate raw status APIs.
    pub(super) fn emit_process_failure_status(&mut self) {
        self.needs_process_failure_helper = true;
        self.emit("j __cellscript_abort");
    }

    pub(super) fn emit_process_failure_helper(&mut self) {
        if !self.needs_process_failure_helper {
            return;
        }
        self.entry_frame_sizes.insert("__cellscript_abort".to_string(), 0);
        self.emit_global("__cellscript_abort");
        self.emit_label("__cellscript_abort");
        self.emit("# cellscript verifier failure: terminate current VM process; a0 is the nonzero error");
        self.emit(format!("li a7, {}", ckb_abi::syscall::EXIT));
        self.emit("ecall");
        // The VM EXIT ABI never returns. Retain a terminal fallback even under
        // a nonstandard syscall runner; never manufacture a normal value.
        self.emit("j __cellscript_abort");
    }

    pub(super) fn emit_shared_epilogue(&mut self) {
        let Some(function) = self.current_function.clone() else {
            return;
        };
        let fail_codes = self.fail_handler_codes.iter().copied().collect::<Vec<_>>();
        for error in fail_codes {
            self.emit_label(&format!(".L{}_fail_{}", function, error.code()));
            self.emit_process_failure(error);
        }
        self.emit_label(&format!(".L{}_epilogue", function));
        self.emit_epilogue_body();
    }

    pub(super) fn emit_runtime_error_comment(&mut self, error: CellScriptRuntimeError) {
        self.emit(format!("# cellscript runtime error {} {}", error.code(), error.name()));
    }

    pub(super) fn emit_epilogue_body(&mut self) {
        if let Some(cache_offset) = self.storage.exact_read_cache_offset {
            if self.module_uses_exact_read_hot_cache {
                for (index, register) in ["s10", "s9", "s8", "s7", "s6", "s5"].iter().enumerate().rev() {
                    self.emit_stack_load(register, cache_offset + 24 + index * 8);
                }
            }
            self.emit_stack_load("s11", cache_offset + 16);
        }
        self.emit_stack_load("ra", self.storage.frame_size - 8);
        self.emit_stack_load("fp", self.storage.frame_size - 16);
        self.emit_large_addi("sp", "sp", self.storage.frame_size as i64);
        self.emit("ret");
    }

    /// Emit `addi rd, rs1, imm` handling immediates that don't fit in 12 bits.
    pub(super) fn emit_large_addi(&mut self, rd: &str, rs1: &str, imm: i64) {
        self.emit_large_addi_with_avoid(rd, rs1, imm, &[]);
    }

    pub(super) fn emit_large_addi_with_avoid(&mut self, rd: &str, rs1: &str, imm: i64, avoid: &[&str]) {
        if parse_register(rd).ok() == Some(2) {
            assert_eq!(parse_register(rs1).ok(), Some(2), "stack adjustments must retain the current frame base");
            assert_eq!(imm % 16, 0, "stack adjustments must preserve 16-byte alignment");
        }
        if (-2048..=2047).contains(&imm) {
            self.emit_add_immediate(rd, rs1, imm);
        } else if parse_register(rd).ok() != parse_register(rs1).ok() && !matches!(parse_register(rd), Ok(0 | 2)) {
            // The destination is overwritten by this operation anyway. Keeping
            // address materialization there preserves every other live value.
            self.emit(format!("li {}, {}", rd, imm));
            self.emit(format!("add {}, {}, {}", rd, rs1, rd));
        } else {
            let mut live = vec![rs1];
            live.extend_from_slice(avoid);
            let Some(scratch) = self.reserve_scratch(&live) else {
                return;
            };
            self.emit(format!("li {}, {}", scratch, imm));
            self.emit(format!("add {}, {}, {}", rd, rs1, scratch));
        }
    }

    /// Runtime frames, outgoing arguments and temporary frame rebasing all
    /// preserve the same alignment, including materialized large adjustments.
    /// This does not round silently: the layout and its offsets must agree.
    pub(super) fn emit_stack_adjustment(&mut self, delta: i64) {
        self.emit_large_addi("sp", "sp", delta);
    }

    pub(super) fn emit_memory_load_with_avoid(&mut self, opcode: LoadOp, dst: &str, base: &str, offset: usize, avoid: &[&str]) {
        let offset = i64::try_from(offset).expect("memory offset should fit in i64");
        if small_signed_immediate(offset) {
            self.emit_load(opcode, dst, base, offset);
        } else {
            let mut registers = Vec::with_capacity(2 + avoid.len());
            registers.push(dst);
            registers.push(base);
            registers.extend_from_slice(avoid);
            let Some(scratch) = self.reserve_scratch(&registers) else {
                return;
            };
            self.emit(format!("li {}, {}", scratch, offset));
            self.emit(format!("add {}, {}, {}", scratch, base, scratch));
            self.emit_load(opcode, dst, scratch, 0);
        }
    }

    pub(super) fn emit_memory_store_with_avoid(&mut self, opcode: StoreOp, src: &str, base: &str, offset: usize, avoid: &[&str]) {
        let offset = i64::try_from(offset).expect("memory offset should fit in i64");
        if small_signed_immediate(offset) {
            self.emit_store(opcode, src, base, offset);
        } else {
            let mut registers = Vec::with_capacity(2 + avoid.len());
            registers.push(src);
            registers.push(base);
            registers.extend_from_slice(avoid);
            let Some(scratch) = self.reserve_scratch(&registers) else {
                return;
            };
            self.emit(format!("li {}, {}", scratch, offset));
            self.emit(format!("add {}, {}, {}", scratch, base, scratch));
            self.emit_store(opcode, src, scratch, 0);
        }
    }

    /// Emit `ld rd, offset(sp)` through the centralized stack-offset gate.
    pub(super) fn emit_stack_load(&mut self, rd: &str, offset: usize) {
        self.emit_stack_access_with_avoid(LoadOp::Double, rd, offset, &[]);
    }

    /// Emit `ld rd, offset(sp)` without clobbering explicitly live registers.
    pub(super) fn emit_stack_load_with_avoid(&mut self, rd: &str, offset: usize, avoid: &[&str]) {
        self.emit_stack_access_with_avoid(LoadOp::Double, rd, offset, avoid);
    }

    /// Emit `lbu rd, offset(sp)` through the centralized stack-offset gate.
    pub(super) fn emit_stack_load_byte(&mut self, rd: &str, offset: usize) {
        self.emit_stack_load_byte_with_avoid(rd, offset, &[]);
    }

    /// Load one byte without using the live registers for address materialization.
    pub(super) fn emit_stack_load_byte_with_avoid(&mut self, rd: &str, offset: usize, avoid: &[&str]) {
        self.emit_stack_access_with_avoid(LoadOp::ByteUnsigned, rd, offset, avoid);
    }

    /// Emit `sd rs2, offset(sp)` through the centralized stack-offset gate.
    pub(super) fn emit_stack_store(&mut self, rs2: &str, offset: usize) {
        self.emit_stack_access_with_avoid(StoreOp::Double, rs2, offset, &[]);
    }

    /// Emit `sd rs2, offset(sp)` without clobbering explicitly live registers.
    pub(super) fn emit_stack_store_with_avoid(&mut self, rs2: &str, offset: usize, avoid: &[&str]) {
        self.emit_stack_access_with_avoid(StoreOp::Double, rs2, offset, avoid);
    }

    /// Emit `sb rs2, offset(sp)` through the centralized stack-offset gate.
    pub(super) fn emit_stack_store_byte(&mut self, rs2: &str, offset: usize) {
        self.emit_stack_access(StoreOp::Byte, rs2, offset);
    }

    /// Emit `sb rs2, offset(sp)` while retaining explicitly live registers.
    pub(super) fn emit_stack_store_byte_with_avoid(&mut self, rs2: &str, offset: usize, avoid: &[&str]) {
        self.emit_stack_access_with_avoid(StoreOp::Byte, rs2, offset, avoid);
    }

    pub(super) fn emit_stack_access(&mut self, opcode: impl Into<MemoryOp>, register: &str, offset: usize) {
        self.emit_stack_access_with_avoid(opcode, register, offset, &[]);
    }

    pub(super) fn emit_stack_access_with_avoid(&mut self, opcode: impl Into<MemoryOp>, register: &str, offset: usize, avoid: &[&str]) {
        let guard = self.allocated_write_guard.take();
        let offset = i64::try_from(offset).expect("stack offset should fit in i64");
        if small_signed_immediate(offset) {
            self.emit_memory(opcode, register, "sp", offset);
        } else {
            let mut live_registers = Vec::with_capacity(1 + avoid.len());
            live_registers.push(register);
            live_registers.extend_from_slice(avoid);
            let Some(scratch) = self.reserve_scratch(&live_registers) else {
                self.allocated_write_guard = guard;
                return;
            };
            self.emit(format!("li {}, {}", scratch, offset));
            self.emit(format!("add {}, sp, {}", scratch, scratch));
            self.emit_memory(opcode, register, scratch, 0);
        }
        self.allocated_write_guard = guard;
    }

    /// Emit `addi rd, sp, offset` handling offsets that don't fit in 12 bits.
    pub(super) fn emit_sp_addi(&mut self, rd: &str, offset: usize) {
        if rd == "sp" {
            self.emit_stack_adjustment(offset as i64);
        } else if offset <= 2047 {
            self.emit_add_immediate(rd, "sp", offset);
        } else {
            self.emit(format!("li {}, {}", rd, offset));
            self.emit(format!("add {}, sp, {}", rd, rd));
        }
    }

    pub(super) fn prepare_function_layout(&mut self, body: &IrBody, params: &[IrParam]) -> Result<layout::StorageBoundaries> {
        if let Some(name) = &self.current_function
            && let Some(displacements) = self.witness_u128_displacements.get_mut(name)
            && !displacements.is_empty()
        {
            crate::ir::visit_written_u128_locals(body, |id| {
                displacements.remove(&id);
            });
            crate::ir::extend_witness_index_displacements(body, params, displacements);
        }
        self.checked_scalar_values = super::scalar_values::covers_body(body, params);
        self.cell_bindings.clone_from(&body.cell_bindings);
        self.nested_cell_buffers.clear();
        for binding in &body.cell_bindings {
            if let Some(id) = binding.local_id
                && let Some(layout) = self.nested_cell_layout(&binding.ty)?
            {
                self.nested_cell_buffers.insert(id, layout);
            }
        }
        self.cell_locations_by_local = body
            .cell_bindings
            .iter()
            .filter_map(|binding| binding.local_id.map(|id| (id, (cell_source_value(binding.source), binding.ordinal))))
            .collect();
        let mut scalar_ids = BTreeSet::new();
        let mut fixed_byte_locals = HashMap::<usize, usize>::new();
        let mut named_vars = BTreeSet::<String>::new();
        for param in params {
            self.record_var(&param.binding, &mut scalar_ids);
        }
        for block in &body.blocks {
            for instruction in &block.instructions {
                self.record_instruction_var(instruction, &mut scalar_ids);
                self.record_instruction_fixed_byte_local(instruction, &mut fixed_byte_locals);
                if let IrInstruction::StoreVar { name, .. } = instruction {
                    named_vars.insert(name.clone());
                }
            }
            self.record_terminator_var(&block.terminator, &mut scalar_ids);
        }

        let scalar_slots = scalar_slots::allocate(body, params, &self.callable_abis, &self.local_callable_names);
        let scalar_slots = match scalar_slots {
            Some(slots) => slots,
            None => scalar_ids
                .iter()
                .map(|id| crate::ir::checked_fixed_size(id.checked_mul(8)).map(|offset| (*id, offset)))
                .collect::<Result<BTreeMap<_, _>>>()?,
        };
        let locals_size = crate::ir::checked_fixed_size(scalar_slots.values().max().map_or(Some(0), |offset| offset.checked_add(8)))?;
        self.storage.scalar_slot_offsets = scalar_slots;
        self.storage.scalar_region_bytes = locals_size;
        self.storage.reset_layout_records();
        self.storage.validate_scalar_ids(scalar_ids.iter().copied())?;
        self.storage.named_var_offsets.clear();
        self.cell_buffer_offsets.clear();
        self.cell_buffer_size_offsets.clear();
        self.cell_load_capacities.clear();
        self.storage.exact_read_cache_offset = None;
        self.dynamic_value_size_offsets.clear();
        self.cell_data_view_buffers.clear();
        self.empty_molecule_vector_vars.clear();
        self.constructed_byte_vectors.clear();
        self.constructed_byte_vector_roots.clear();
        self.verified_collection_construction_vectors.clear();
        self.output_type_hash_sources.clear();
        self.consume_order.clear();
        self.consume_indices.clear();
        self.consume_type_names.clear();
        self.consume_binding_ids.clear();
        self.read_ref_indices.clear();
        self.read_ref_param_ids.clear();
        self.read_ref_param_input_indices.clear();
        self.read_ref_param_dep_indices.clear();
        self.output_param_ids.clear();
        self.mutate_param_ids.clear();
        self.schema_pointer_size_offsets.clear();
        self.dominant_schema_exact_sizes.clear();
        self.block_schema_exact_sizes.clear();
        self.block_schema_min_sizes.clear();
        self.block_schema_max_sizes.clear();
        self.block_schema_offset_layouts.clear();
        self.local_schema_value_widths.clear();
        self.stack_vector_argument_buffers.clear();
        self.branch_only_vars = body
            .blocks
            .iter()
            .filter_map(|block| match (block.instructions.last(), &block.terminator) {
                (Some(IrInstruction::Binary { dest, .. }), IrTerminator::Branch { cond: IrOperand::Var(cond), .. })
                    if dest.id == cond.id && crate::ir::body_var_use_count(body, dest.id) == 1 =>
                {
                    Some(dest.id)
                }
                _ => None,
            })
            .collect();
        self.fixed_byte_param_size_offsets.clear();
        self.param_type_hash_pointer_offsets.clear();
        self.param_type_hash_size_offsets.clear();
        self.param_type_hash_sources.clear();
        self.u128_value_offsets.clear();
        self.storage.collection_region_start = 0;
        self.storage.next_collection_slot = 0;

        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            if let IrInstruction::Tuple { dest, .. } = instruction
                && let IrType::Named(name) = &dest.ty
                && !self.cell_type_names.contains(name)
                && let Some(width) = self.type_fixed_sizes.get(name).copied()
            {
                self.local_schema_value_widths.insert(dest.id, width);
            }
            if let IrInstruction::Call { dest: Some(dest), func, .. } = instruction
                && let Some(width) = func
                    .function_symbol()
                    .and_then(|symbol| self.callable_abis.get(symbol))
                    .and_then(|abi| abi.layout.result.buffer_bytes())
                && self.fixed_result_width(&dest.ty) == Some(width)
            {
                self.local_schema_value_widths.insert(dest.id, width);
            }
            if let IrInstruction::FieldAccess { dest, obj: IrOperand::Var(parent), field } = instruction
                && let Some(schema) = crate::cell_data_view::ir_schema(&parent.ty)
                && let Some(layout) = self.type_layouts.get(schema).and_then(|fields| fields.get(field))
                && let Some(width) = self.fixed_cell_record_width(&layout.ty)
                && crate::ir::resolved_types_equal(&layout.ty, &dest.ty, &self.nominal_identities)
                && fixed_byte_locals.get(&dest.id) == Some(&width)
            {
                // A checked Cell field read copies the record into its owned buffer.
                self.local_schema_value_widths.insert(dest.id, width);
            }
            if let IrInstruction::FieldAccess { dest, obj: IrOperand::Var(parent), field } = instruction
                && let Some(parent_width) = self.fixed_result_width(&parent.ty)
                && let Some(width) = self.fixed_result_width(&dest.ty)
                && fixed_byte_locals.get(&dest.id) == Some(&width)
                && let Some(layout) = self.value_field_layout(&parent.ty, field)
                && crate::ir::resolved_types_equal(&layout.ty, &dest.ty, &self.nominal_identities)
                && self.fixed_byte_like_width(&layout.ty) == Some(width)
                && layout.offset.checked_add(width).is_some_and(|end| end <= parent_width)
            {
                // The fixed field emitter copies this entire projection into
                // its local buffer before any helper can consume the span.
                self.local_schema_value_widths.insert(dest.id, width);
            }
            if let IrInstruction::Index { dest, arr: IrOperand::Var(array), .. } = instruction
                && let Some((width, _)) = self.fixed_record_array_layout(&array.ty)
                && self.fixed_result_width(&dest.ty) == Some(width)
                && fixed_byte_locals.get(&dest.id) == Some(&width)
            {
                // A successful fixed record array index copies the complete
                // element into the caller's local buffer.
                self.local_schema_value_widths.insert(dest.id, width);
            }
            if let IrInstruction::AllocatedValue(op) = instruction
                && let Some(dest) = &op.dest
                && let Some(width) = self.fixed_result_width(&dest.ty)
            {
                // Collection reads copy into caller-local storage. Preserve
                // that exact extent for record fields and ordinary helper ABI.
                self.local_schema_value_widths.insert(dest.id, width);
            }
        }
        self.set_fixed_struct_local_widths(body);

        let schema_param_ids = params
            .iter()
            .filter(|param| named_type_name(&param.ty).is_some_and(|name| !self.specialized_type_names.contains(name)))
            .map(|param| param.binding.id)
            .collect::<BTreeSet<_>>();
        let mut param_type_hash_ids = BTreeSet::new();
        for block in &body.blocks {
            for instruction in &block.instructions {
                if let IrInstruction::TypeHash { dest, operand: IrOperand::Var(var) } = instruction
                    && schema_param_ids.contains(&var.id)
                {
                    param_type_hash_ids.insert(var.id);
                    self.param_type_hash_sources.insert(dest.id, var.id);
                }
            }
        }

        let mut next_cell_slot = locals_size;
        let mut fixed_byte_locals = fixed_byte_locals.into_iter().collect::<Vec<_>>();
        fixed_byte_locals.sort_unstable_by_key(|(var_id, _)| *var_id);
        let mut buffers = Vec::new();
        for (var_id, width) in fixed_byte_locals {
            next_cell_slot = align_up(next_cell_slot, 8);
            self.storage.record_fixed_buffer(var_id, next_cell_slot, width)?;
            buffers.push(cellscript_artifact_checker::FixedResultBuffer {
                source_local: var_id as u64,
                offset: next_cell_slot as u32,
                width_bytes: width as u32,
            });
            next_cell_slot += align_up(width, 8);
        }
        if let Some(name) = &self.current_function {
            self.fixed_result_frames.insert(
                name.clone(),
                FixedResultFrameEvidence {
                    scalar_region_bytes: locals_size as u32,
                    buffer_region_end: next_cell_slot as u32,
                    buffers,
                },
            );
        }
        for name in named_vars {
            next_cell_slot = align_up(next_cell_slot, 8);
            self.storage.named_var_offsets.insert(name, next_cell_slot);
            next_cell_slot += 8;
        }
        for param in params {
            if param.source == ParamSource::Output {
                self.output_param_ids.insert(param.name.clone(), param.binding.id);
                self.schema_pointer_size_offsets.insert(param.binding.id, next_cell_slot);
                self.cell_buffer_size_offsets.insert(param.binding.id, next_cell_slot);
                self.cell_buffer_offsets.insert(param.binding.id, next_cell_slot + 8);
                next_cell_slot += 8 + align_up(self.cell_buffer_capacity(param.binding.id), 8);
                continue;
            }
            if is_ckb_temporal_scalar_ir_type(&param.ty) || self.fieldless_enum_width(&param.ty).is_some() {
                continue;
            } else if named_type_name(&param.ty).is_some_and(|name| self.cell_type_names.contains(name)) {
                self.schema_pointer_size_offsets.insert(param.binding.id, next_cell_slot);
                next_cell_slot += 8;
            } else if self.fixed_named_parameter_width(&param.ty).is_some()
                || fixed_byte_pointer_param_width(&param.ty).is_some()
                || self.fixed_aggregate_parameter_width(&param.ty).is_some()
            {
                self.fixed_byte_param_size_offsets.insert(param.binding.id, next_cell_slot);
                next_cell_slot += 8;
            } else if uses_schema_span_abi(&param.ty) {
                self.schema_pointer_size_offsets.insert(param.binding.id, next_cell_slot);
                next_cell_slot += 8;
            }
        }
        for param in params {
            if param_type_hash_ids.contains(&param.binding.id) {
                self.param_type_hash_pointer_offsets.insert(param.binding.id, next_cell_slot);
                next_cell_slot += 8;
                self.param_type_hash_size_offsets.insert(param.binding.id, next_cell_slot);
                next_cell_slot += 8;
            }
        }

        if self.bind_readonly_schema_params {
            let consumed_param_names = body.consume_set.iter().map(|pattern| pattern.binding.as_str()).collect::<BTreeSet<_>>();
            let mutate_param_names = body.mutate_set.iter().map(|pattern| pattern.binding.as_str()).collect::<BTreeSet<_>>();
            for param in params {
                if matches!(param.source, ParamSource::Output | ParamSource::LockArgs) {
                    continue;
                }
                if !self.param_is_runtime_bound(param) {
                    continue;
                }
                if mutate_param_names.contains(param.name.as_str()) || consumed_param_names.contains(param.name.as_str()) {
                    continue;
                }
                self.read_ref_param_ids.insert(param.name.clone(), param.binding.id);
                if let Some(binding) = body.cell_binding_for_local(param.binding.id) {
                    match binding.source {
                        IrCellSource::CellDep => {
                            self.read_ref_param_dep_indices.insert(param.binding.id, binding.ordinal);
                        }
                        IrCellSource::Input | IrCellSource::GroupInput => {
                            self.read_ref_param_input_indices.insert(param.binding.id, binding.ordinal);
                        }
                        IrCellSource::Output | IrCellSource::GroupOutput => {}
                    }
                }
                self.schema_pointer_size_offsets.insert(param.binding.id, next_cell_slot);
                self.cell_buffer_size_offsets.insert(param.binding.id, next_cell_slot);
                self.cell_buffer_offsets.insert(param.binding.id, next_cell_slot + 8);
                next_cell_slot += 8 + align_up(self.cell_buffer_capacity(param.binding.id), 8);
            }
        }

        for pattern in &body.mutate_set {
            let Some(param) = params.iter().find(|param| param.name == pattern.binding) else {
                continue;
            };
            self.mutate_param_ids.insert(pattern.binding.clone(), param.binding.id);
            self.consume_type_names.insert(param.binding.id, pattern.ty.clone());
            self.consume_binding_ids.insert(pattern.binding.clone(), param.binding.id);
            if let Some(binding) = body.cell_binding(IrCellBindingRole::Input, &pattern.binding) {
                self.consume_indices.insert(param.binding.id, binding.ordinal);
            }
            self.schema_pointer_size_offsets.insert(param.binding.id, next_cell_slot);
            self.cell_buffer_size_offsets.insert(param.binding.id, next_cell_slot);
            self.cell_buffer_offsets.insert(param.binding.id, next_cell_slot + 8);
            next_cell_slot += 8 + align_up(self.cell_buffer_capacity(param.binding.id), 8);
        }

        let consume_pattern_indices = body
            .cell_bindings
            .iter()
            .filter(|binding| binding.role == IrCellBindingRole::Input)
            .map(|binding| (binding.binding.as_str(), binding.ordinal))
            .collect::<HashMap<_, _>>();
        for pattern in &body.consume_set {
            let Some(param) = params.iter().find(|param| param.name == pattern.binding) else {
                continue;
            };
            if self.consume_binding_ids.contains_key(&pattern.binding) {
                continue;
            }
            if let Some(type_name) = named_type_name(&param.ty) {
                self.consume_type_names.insert(param.binding.id, type_name.to_string());
            }
            self.consume_binding_ids.insert(pattern.binding.clone(), param.binding.id);
            self.schema_pointer_size_offsets.insert(param.binding.id, next_cell_slot);
            self.cell_buffer_size_offsets.insert(param.binding.id, next_cell_slot);
            self.cell_buffer_offsets.insert(param.binding.id, next_cell_slot + 8);
            self.consume_order.push(param.binding.id);
            if let Some(&ordinal) = consume_pattern_indices.get(pattern.binding.as_str()) {
                self.consume_indices.insert(param.binding.id, ordinal);
            }
            next_cell_slot += 8 + align_up(self.cell_buffer_capacity(param.binding.id), 8);
        }
        for block in &body.blocks {
            for instruction in &block.instructions {
                if let Some(var) = consumed_operand_var(instruction) {
                    if self.consume_binding_ids.contains_key(&var.name) {
                        continue;
                    }
                    if let Some(type_name) = named_type_name(&var.ty) {
                        self.consume_type_names.insert(var.id, type_name.to_string());
                    }
                    self.consume_binding_ids.insert(var.name.clone(), var.id);
                    self.schema_pointer_size_offsets.insert(var.id, next_cell_slot);
                    self.cell_buffer_size_offsets.insert(var.id, next_cell_slot);
                    self.cell_buffer_offsets.insert(var.id, next_cell_slot + 8);
                    self.consume_order.push(var.id);
                    if let Some(&ordinal) = consume_pattern_indices.get(var.name.as_str()) {
                        self.consume_indices.insert(var.id, ordinal);
                    }
                    next_cell_slot += 8 + align_up(self.cell_buffer_capacity(var.id), 8);
                }
            }
        }

        for block in &body.blocks {
            for instruction in &block.instructions {
                if let IrInstruction::ReadRef { dest, .. } = instruction {
                    self.cell_buffer_size_offsets.insert(dest.id, next_cell_slot);
                    self.cell_buffer_offsets.insert(dest.id, next_cell_slot + 8);
                    if let Some(binding) = body.cell_binding_for_local(dest.id)
                        && binding.source == IrCellSource::CellDep
                    {
                        self.read_ref_indices.insert(dest.id, binding.ordinal);
                    }
                    next_cell_slot += 8 + align_up(self.cell_buffer_capacity(dest.id), 8);
                }
            }
        }

        for block in &body.blocks {
            for instruction in &block.instructions {
                let IrInstruction::BoundedCellLoad { dest, .. } = instruction else {
                    continue;
                };
                if self.cell_buffer_offsets.contains_key(&dest.id) {
                    continue;
                }
                self.schema_pointer_size_offsets.insert(dest.id, next_cell_slot);
                self.cell_buffer_size_offsets.insert(dest.id, next_cell_slot);
                self.cell_buffer_offsets.insert(dest.id, next_cell_slot + 8);
                next_cell_slot += 8 + align_up(self.cell_buffer_capacity(dest.id), 8);
            }
        }

        for block in &body.blocks {
            for instruction in &block.instructions {
                let IrInstruction::BoundedPlanLoad { dest, .. } = instruction else {
                    continue;
                };
                if self.schema_pointer_size_offsets.contains_key(&dest.id) {
                    continue;
                }
                self.schema_pointer_size_offsets.insert(dest.id, next_cell_slot);
                next_cell_slot += 8;
            }
        }

        let mut create_dest_outputs = HashMap::new();
        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            if let IrInstruction::Index { dest, .. } | IrInstruction::FieldAccess { dest, .. } = instruction
                && matches!(
                    Self::nested_type(&dest.ty),
                    Some(
                        crate::nested_values::NestedType::Values(_)
                            | crate::nested_values::NestedType::BytesView { .. }
                            | crate::nested_values::NestedType::RecordView { .. }
                    )
                )
            {
                self.dynamic_value_size_offsets.insert(dest.id, next_cell_slot);
                next_cell_slot += 8;
            }
        }
        for block in &body.blocks {
            for instruction in &block.instructions {
                match instruction {
                    IrInstruction::FieldAccess { dest, obj: IrOperand::Var(obj), field } => {
                        // Structural vectors need the same checked byte-length
                        // slot as named schema spans, including String fields.
                        if uses_schema_span_abi(&dest.ty)
                            && named_type_name(&obj.ty)
                                .and_then(|type_name| self.type_layouts.get(type_name))
                                .and_then(|fields| fields.get(field))
                                .is_some_and(|layout| {
                                    layout_fixed_byte_width(layout).is_none()
                                        && molecule_vector_element_fixed_width(
                                            &layout.ty,
                                            &self.type_fixed_sizes,
                                            &self.enum_fixed_sizes,
                                        )
                                        .is_some()
                                })
                        {
                            self.dynamic_value_size_offsets.insert(dest.id, next_cell_slot);
                            next_cell_slot += 8;
                        }
                    }
                    IrInstruction::Create { dest, pattern } => {
                        if let Some(binding) = body
                            .cell_binding_for_local(dest.id)
                            .or_else(|| body.cell_binding(IrCellBindingRole::Output, &pattern.binding))
                        {
                            let output_index = binding.ordinal;
                            self.cell_locations_by_local.insert(dest.id, (cell_source_value(binding.source), output_index));
                            create_dest_outputs.insert(dest.id, output_index);
                        }
                    }
                    IrInstruction::CreateUnique { dest, pattern, .. } | IrInstruction::ReplaceUnique { dest, pattern, .. } => {
                        if let Some(binding) = body
                            .cell_binding_for_local(dest.id)
                            .or_else(|| body.cell_binding(IrCellBindingRole::Output, &pattern.binding))
                        {
                            let output_index = binding.ordinal;
                            self.cell_locations_by_local.insert(dest.id, (cell_source_value(binding.source), output_index));
                            create_dest_outputs.insert(dest.id, output_index);
                        }
                    }
                    IrInstruction::Transfer { dest, .. } => {
                        if let Some(output_index) = Self::create_output_index_for_dest(body, "transfer", dest) {
                            create_dest_outputs.insert(dest.id, output_index);
                        }
                    }
                    IrInstruction::Claim { dest, .. } => {
                        if let Some(output_index) = Self::create_output_index_for_dest(body, "claim", dest) {
                            create_dest_outputs.insert(dest.id, output_index);
                        }
                    }
                    IrInstruction::Settle { dest, .. } => {
                        if let Some(output_index) = Self::create_output_index_for_dest(body, "settle", dest) {
                            create_dest_outputs.insert(dest.id, output_index);
                        }
                    }
                    IrInstruction::TypeHash { dest, operand: IrOperand::Var(var) } => {
                        if create_dest_outputs.contains_key(&var.id) {
                            if let Some(location) = self.cell_locations_by_local.get(&var.id).copied() {
                                self.output_type_hash_sources.insert(dest.id, location);
                            }
                            self.cell_buffer_size_offsets.insert(dest.id, next_cell_slot);
                            self.cell_buffer_offsets.insert(dest.id, next_cell_slot + 8);
                            next_cell_slot += 8 + align_up(self.cell_buffer_capacity(dest.id), 8);
                        } else if self.consume_indices.contains_key(&var.id)
                            || self.read_ref_indices.contains_key(&var.id)
                            || self.read_ref_param_input_indices.contains_key(&var.id)
                        {
                            self.cell_buffer_size_offsets.insert(dest.id, next_cell_slot);
                            self.cell_buffer_offsets.insert(dest.id, next_cell_slot + 8);
                            next_cell_slot += 8 + align_up(self.cell_buffer_capacity(dest.id), 8);
                        }
                    }
                    IrInstruction::Call { dest: Some(dest), func, args }
                        if matches!(
                            func.runtime_helper(),
                            Some(
                                cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCurrentScriptHash
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbTransactionHash
                            )
                        ) && args.is_empty()
                            && dest.ty == IrType::Hash =>
                    {
                        self.reserve_exact_result(dest, args, &mut next_cell_slot)?;
                    }
                    IrInstruction::Call { dest: Some(dest), func, args }
                        if func.runtime_helper().is_some_and(|helper| crate::ir::is_ckb_sighash_all_result(helper, &dest.ty))
                            && args.len() == 4 =>
                    {
                        self.reserve_exact_result(dest, args, &mut next_cell_slot)?;
                    }
                    IrInstruction::Call { dest: Some(dest), func, args }
                        if matches!(
                            func.runtime_helper(),
                            Some(
                                cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbInputOutPointTxHash
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellLockHash
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellTypeHash
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellDataHashField
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbHeaderDepHash
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellCreationHeaderHash
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellDataBytes32
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellLockCodeHash
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellTypeCodeHash
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellLockArgs32
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellTypeArgs32
                            )
                        ) && (args.len() == 1
                            || (func.runtime_helper()
                                == Some(cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellDataBytes32)
                                && args.len() == 2))
                            && (func
                                .runtime_helper()
                                .is_some_and(|helper| crate::ir::is_raw_bytes32_runtime_result(helper, &dest.ty))
                                || (dest.ty == IrType::Hash
                                    && !matches!(
                                        func.runtime_helper(),
                                        Some(
                                            cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellDataBytes32
                                                | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellLockArgs32
                                                | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellTypeArgs32
                                        )
                                    ))
                                || func
                                    .runtime_helper()
                                    .is_some_and(|helper| crate::ir::is_ckb_script_hash_property_result(helper, &dest.ty))) =>
                    {
                        self.reserve_exact_result(dest, args, &mut next_cell_slot)?;
                    }
                    IrInstruction::Call { dest: Some(dest), func, args }
                        if matches!(
                            func.runtime_helper(),
                            Some(
                                cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessLockExact32
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessInputTypeExact32
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessOutputTypeExact32
                            )
                        ) && args.len() == 1
                            && func
                                .runtime_helper()
                                .is_some_and(|helper| crate::ir::is_raw_bytes32_runtime_result(helper, &dest.ty)) =>
                    {
                        self.reserve_exact_result(dest, args, &mut next_cell_slot)?;
                    }
                    IrInstruction::Call { dest: Some(dest), func, args }
                        if match func.runtime_helper() {
                            Some(helper @ cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessBytes32) => {
                                args.len() == 2 && crate::ir::is_raw_bytes32_runtime_result(helper, &dest.ty)
                            }
                            Some(helper @ cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessBoundedBytes32) => {
                                args.len() == 4 && crate::ir::is_raw_bytes32_runtime_result(helper, &dest.ty)
                            }
                            _ => false,
                        } =>
                    {
                        self.reserve_exact_result(dest, args, &mut next_cell_slot)?;
                    }
                    IrInstruction::Call { dest: Some(dest), func, args }
                        if ((matches!(
                            func.runtime_helper(),
                            Some(
                                cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCellDataBlake2bSpan
                                    | cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessBlake2bSpan
                            )
                        ) && args.len() == 3)
                            || (func.runtime_helper()
                                == Some(
                                    cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbRawTransactionHashWithoutCellDeps,
                                )
                                && args.is_empty())
                            || (func.runtime_helper()
                                == Some(
                                    cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbTransactionBlake2bGather,
                                )
                                && args.len() == 4)
                            || (func.runtime_helper()
                                == Some(
                                    cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbTransactionBlake2bPersonalized,
                                )
                                && args.len() == 5)
                            || (func.runtime_helper() == Some(cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbTransactionBlake2bFramed) && args.len() == 6)
                            || (func.runtime_helper()
                                == Some(cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessBoundedBlake2b)
                                && args.len() == 3)
                            || (func.runtime_helper()
                                == Some(cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessBoundedTypePolicyArgsBlake2b)
                                && args.len() == 4)
                            || (func.runtime_helper()
                                == Some(
                                    cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessBlake2bSelectChunks,
                                )
                                && args.len() == 6))
                            && dest.ty == IrType::Hash =>
                    {
                        self.reserve_exact_result(dest, args, &mut next_cell_slot)?;
                    }
                    _ => {}
                }
            }
        }

        // Standalone creates do not have an output parameter slot. Reserve a
        // dedicated bounded Cell buffer so their checks never use the legacy
        // shared 512-byte scratch area or overwrite an input view.
        let mut nested_ids = self.nested_cell_buffers.keys().copied().collect::<Vec<_>>();
        nested_ids.sort_unstable();
        for id in nested_ids {
            if !self.cell_buffer_offsets.contains_key(&id) {
                self.cell_buffer_size_offsets.insert(id, next_cell_slot);
                self.cell_buffer_offsets.insert(id, next_cell_slot + 8);
                self.schema_pointer_size_offsets.insert(id, next_cell_slot);
                next_cell_slot += 8 + align_up(self.cell_buffer_capacity(id), 8);
            }
        }

        let u128_parameter_ids =
            params.iter().filter(|param| param.ty == IrType::U128).map(|param| param.binding.id).collect::<BTreeSet<_>>();
        let mut u128_value_ids = u128_parameter_ids.clone();
        for block in &body.blocks {
            for instruction in &block.instructions {
                self.collect_u128_instruction_vars(instruction, &mut u128_value_ids);
            }
            self.collect_u128_terminator_vars(&block.terminator, &mut u128_value_ids);
        }
        if u128_value_ids.is_empty() {
            self.owned_u128_locals.clear();
        } else {
            self.owned_u128_locals = crate::ir::owned_u128_locals(body, params);
        }
        for var_id in u128_value_ids {
            if let Some(offset) = self.storage.fixed_byte_local_offsets.get(&var_id).copied() {
                // Both emitters materialize the same logical 16-byte value.
                // Keep one owned buffer instead of reserving a second bank.
                self.u128_value_offsets.insert(var_id, offset);
            } else if !u128_parameter_ids.contains(&var_id) {
                self.u128_value_offsets.insert(var_id, next_cell_slot);
                self.storage.record_owned_value_buffer(var_id, next_cell_slot, 16)?;
                next_cell_slot += 16;
            }
            // Unwritten parameters keep their incoming pointer and checked
            // length. A parameter assigned in the body has an owned buffer
            // above, so changing it cannot overwrite the caller's storage.
        }

        if self.current_function_owns_exact_read_cache && self.module_uses_exact_read_cache {
            next_cell_slot = align_up(next_cell_slot, 8);
            // Liveness can pack several source IDs into one physical slot.
            // For a cache shared across a retained call, the lifetime
            // checker can prove a smaller physical extent only for scalar
            // forwarders. Count any intervening buffers towards the bound.
            let calls_helper = body
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .any(|instruction| matches!(instruction, IrInstruction::Call { func: IrCallTarget::Function(_), .. }));
            if calls_helper
                && !scalar_slots::cache_forwarder(body, params)
                && let Some(last) = scalar_ids.last()
            {
                let extent = crate::ir::checked_fixed_size(last.checked_add(1).and_then(|n| n.checked_mul(8)))?;
                next_cell_slot = next_cell_slot.max(extent);
            }
            self.storage.exact_read_cache_offset = Some(next_cell_slot);
            let bytes = self.exact_read_cache_header_size() + RUNTIME_EXACT_READ_CACHE_WAYS * RUNTIME_EXACT_READ_CACHE_ENTRY_SIZE;
            next_cell_slot = crate::ir::checked_fixed_size(next_cell_slot.checked_add(bytes))?;
        }

        let collection_slot_size = 8 + RUNTIME_COLLECTION_BUFFER_SIZE;
        let collection_count = body
            .blocks
            .iter()
            .flat_map(|block| block.instructions.iter())
            .filter(|instruction| matches!(instruction, IrInstruction::CollectionNew { .. }))
            .count();
        self.storage.collection_region_start = next_cell_slot;
        let collection_bytes = crate::ir::checked_fixed_size(collection_count.checked_mul(collection_slot_size))?;
        next_cell_slot = crate::ir::checked_fixed_size(next_cell_slot.checked_add(collection_bytes))?;
        let vector_arguments = body
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .filter_map(|instruction| match instruction {
                IrInstruction::Call { func: IrCallTarget::Function(_), args, .. } => Some(args),
                _ => None,
            })
            .flatten()
            .filter_map(|arg| match arg {
                IrOperand::Var(var) if matches!(var.ty, IrType::Vector(_)) => Some(var.id),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        for id in vector_arguments {
            next_cell_slot = align_up(next_cell_slot, 8);
            self.stack_vector_argument_buffers.insert(id, next_cell_slot);
            next_cell_slot += align_up(4 + RUNTIME_COLLECTION_BUFFER_SIZE, 8);
        }
        self.reserve_allocated_owner_frames(body, &mut next_cell_slot)?;

        self.storage.return_buffer_pointer_offset = self.current_return_buffer_bytes().map(|_| {
            next_cell_slot = align_up(next_cell_slot, 8);
            let offset = next_cell_slot;
            next_cell_slot += 8;
            offset
        });

        self.exact_selection_offset = None;
        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            if let IrInstruction::FieldAccess { dest, obj: IrOperand::Var(obj), .. } = instruction
                && let Some(schema) = crate::cell_data_view::ir_schema(&obj.ty)
                && let Some(layout) = self.nested_cell_layout(schema)?
            {
                if layout.capacity > 32768 {
                    return Err(CompileError::without_span("Cell data table capacity exceeds 32768 bytes"));
                }
                next_cell_slot = align_up(next_cell_slot, 8);
                self.cell_data_view_buffers.insert(dest.id, next_cell_slot);
                next_cell_slot += 8 + align_up(layout.capacity, 8);
            }
        }
        self.exact_selection_offsets.clear();
        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            if let IrInstruction::VerifyExactCellRoles { dest: Some(dest), contract } = instruction {
                next_cell_slot = align_up(next_cell_slot, 16);
                self.exact_selection_offsets.insert(dest.id, next_cell_slot);
                next_cell_slot += self.source_selection_contract(contract)?.frame_bytes();
            }
        }
        let mut shared_selection_bytes = 0;
        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            if let IrInstruction::VerifyExactCellRoles { dest: None, contract } = instruction {
                shared_selection_bytes = shared_selection_bytes.max(self.source_selection_contract(contract)?.frame_bytes());
            }
        }
        if shared_selection_bytes != 0 {
            next_cell_slot = align_up(next_cell_slot, 16);
            self.exact_selection_offset = Some(next_cell_slot);
            next_cell_slot += shared_selection_bytes;
        }
        // Only the tail after the aligned locals is provisional. Spill addresses,
        // incoming FP arguments and outgoing SP arguments do not depend on its length.
        self.storage.runtime_tail_bytes = 0;
        let unaligned = crate::ir::checked_fixed_size(next_cell_slot.checked_add(RUNTIME_EXPR_TEMP_SIZE + RUNTIME_SCRATCH_SIZE + 16))?;
        self.storage.frame_size = crate::ir::checked_fixed_size(unaligned.checked_add(15).map(|size| size & !15))?;
        self.bounded_index_heads = self.bounded_index_heads_for(body, params);
        // A loop header or join can merge different lengths. Straight-line
        // bodies retain exact stack offsets throughout lifetime checking.
        let mut targets = HashSet::new();
        targets.extend(body.blocks.first().map(|entry| entry.id));
        self.collection_length_may_merge = body.blocks.iter().any(|block| match block.terminator {
            IrTerminator::Jump(next) => !targets.insert(next),
            IrTerminator::Branch { then_block, else_block, .. } => !targets.insert(then_block) || !targets.insert(else_block),
            IrTerminator::Return(_) => false,
        });
        let outgoing_bytes = body
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .filter_map(|instruction| {
                let IrInstruction::Call { func: IrCallTarget::Function(function), .. } = instruction else { return None };
                self.callable_abis.get(function).map(|abi| abi.layout.outgoing_stack_bytes)
            })
            .max()
            .unwrap_or(0);
        let cache = self.storage.exact_read_cache_offset.map(|offset| {
            (offset, self.exact_read_cache_header_size() + RUNTIME_EXACT_READ_CACHE_WAYS * RUNTIME_EXACT_READ_CACHE_ENTRY_SIZE)
        });
        Ok(layout::StorageBoundaries {
            local_end: next_cell_slot,
            cache,
            collection_bytes,
            expression_temporary_bytes: RUNTIME_EXPR_TEMP_SIZE,
            scratch_bytes: RUNTIME_SCRATCH_SIZE,
            outgoing_bytes,
        })
    }

    /// Emit the prologue after the body has requested its last temporary.
    /// Keep the complete prefix through the highest region used. In particular,
    /// scratch addresses retain both bounded slots and the full expression area.
    pub(super) fn finish_function_frame(
        &mut self,
        name: &str,
        body_start: usize,
        mut bounds: layout::StorageBoundaries,
    ) -> Result<()> {
        let reserved = bounds.expression_temporary_bytes + bounds.scratch_bytes;
        let used = self.storage.runtime_tail_bytes;
        self.storage.frame_size -= reserved - used;
        bounds.expression_temporary_bytes = used.min(RUNTIME_EXPR_TEMP_SIZE);
        bounds.scratch_bytes = used - bounds.expression_temporary_bytes;
        self.storage.finish(bounds)?;
        let size = self.storage.frame_size as u32;
        self.entry_frame_sizes.entry(name.to_owned()).and_modify(|bytes| *bytes = (*bytes).max(size)).or_insert(size);

        let prologue = self.assembly.len();
        self.emit_prologue();
        let lines = self.assembly.len() - prologue;
        self.assembly[body_start..].rotate_right(lines);
        self.emit_shared_epilogue();
        Ok(())
    }

    fn reserve_exact_result(&mut self, dest: &IrVar, args: &[IrOperand], next: &mut usize) -> Result<()> {
        const RESULT_BYTES: usize = 32;
        let local = dest.id;
        if self.cell_buffer_offsets.contains_key(&local) {
            return Ok(());
        }
        self.cell_buffer_size_offsets.insert(local, *next);
        *next += 8;
        // Typed Cell-view hash properties own a single checked extent that
        // includes both the size word and the digest.
        let property = matches!(&dest.ty, IrType::Named(name) if name == crate::ir::CKB_SCRIPT_HASH_TYPE)
            || matches!(args, [IrOperand::Var(source)] if matches!(&source.ty,
                IrType::Context(crate::ast::ContextView::Input(_) | crate::ast::ContextView::Output(_))));
        let owned_buffer = self.storage.fixed_buffer_offset(local, RESULT_BYTES).filter(|_| !property);
        let offset = if let Some(offset) = owned_buffer {
            offset
        } else {
            let offset = *next;
            self.storage.record_owned_value_buffer(local, offset, RESULT_BYTES)?;
            *next += RESULT_BYTES;
            offset
        };
        self.cell_buffer_offsets.insert(local, offset);
        Ok(())
    }

    pub(super) fn exact_read_cache_header_size(&self) -> usize {
        if self.module_uses_exact_read_hot_cache {
            RUNTIME_EXACT_READ_CACHE_HOT_HEADER_SIZE
        } else {
            RUNTIME_EXACT_READ_CACHE_BASE_HEADER_SIZE
        }
    }

    pub(super) fn runtime_expr_temp_offset(&mut self, depth: usize) -> usize {
        assert!(depth < RUNTIME_EXPR_TEMP_SLOTS);
        self.storage.runtime_tail_bytes = self.storage.runtime_tail_bytes.max(RUNTIME_EXPR_TEMP_SIZE);
        self.storage.frame_size - 16 - RUNTIME_SCRATCH_SIZE - RUNTIME_EXPR_TEMP_SIZE + depth * 8
    }

    pub(super) fn checked_runtime_expr_temp_offset(&mut self, depth: usize) -> Option<usize> {
        (depth < RUNTIME_EXPR_TEMP_SLOTS).then(|| self.runtime_expr_temp_offset(depth))
    }

    pub(super) fn reserve_runtime_scratch(&mut self) {
        self.storage.runtime_tail_bytes = RUNTIME_EXPR_TEMP_SIZE + RUNTIME_SCRATCH_SIZE;
    }

    pub(super) fn runtime_scratch_size_offset(&mut self) -> usize {
        self.reserve_runtime_scratch();
        self.storage.frame_size - 16 - RUNTIME_SCRATCH_SIZE
    }

    pub(super) fn runtime_scratch_buffer_offset(&mut self) -> usize {
        self.runtime_scratch_size_offset() + 8
    }

    pub(super) fn runtime_scratch2_size_offset(&mut self) -> usize {
        self.runtime_scratch_size_offset() + RUNTIME_SCRATCH_SLOT_SIZE
    }

    pub(super) fn runtime_scratch2_buffer_offset(&mut self) -> usize {
        self.runtime_scratch2_size_offset() + 8
    }

    pub(super) fn emit_store_data_args_at(&mut self, max_bytes: usize, size_offset: usize, buffer_offset: usize) {
        self.emit(format!("li t0, {}", max_bytes));
        self.emit_schema_size_store("t0", size_offset);
        self.emit_sp_addi("a0", buffer_offset);
        self.emit_sp_addi("a1", size_offset);
        self.emit("li a2, 0");
    }

    pub(super) fn emit_schema_size_store(&mut self, src: &str, size_offset: usize) {
        self.invalidate_schema_size_facts(size_offset);
        self.cell_load_capacities.remove(&size_offset);
        self.emit_stack_store(src, size_offset);
    }

    pub(super) fn emit_load_cell_data_syscall(&mut self, reason: &str, source: u64, index: usize) {
        let size_offset = self.runtime_scratch_size_offset();
        let buffer_offset = self.runtime_scratch_buffer_offset();
        self.emit_load_cell_data_syscall_to_offsets(reason, source, index, size_offset, buffer_offset, RUNTIME_SCRATCH_BUFFER_SIZE);
    }

    pub(super) fn emit_load_cell_data_syscall_to_offsets(
        &mut self,
        reason: &str,
        source: u64,
        index: usize,
        size_offset: usize,
        buffer_offset: usize,
        max_bytes: usize,
    ) {
        self.emit(format!("# cellscript abi: LOAD_CELL_DATA reason={} source={} index={}", reason, ckb_source_name(source), index));
        let nested = self.nested_cell_buffer_layout(buffer_offset);
        let max_bytes = nested.as_ref().map_or(max_bytes, |layout| layout.capacity);
        let marker = nested.as_ref().map(|_| self.nested_cell_load_marker(size_offset, buffer_offset));
        self.emit_store_data_args_at(max_bytes, size_offset, buffer_offset);
        self.emit(format!("li a3, {}", index));
        self.emit(format!("li a4, {}", source));
        self.emit(format!("li a7, {}", self.runtime_abi().load_cell_data));
        self.emit("ecall");
        self.emit("# a0 = CKB syscall return code");
        if let Some(layout) = nested {
            self.emit_nested_loaded_cell_validation(
                size_offset,
                buffer_offset,
                &layout,
                marker.as_deref().expect("typed load marker"),
            );
        } else {
            self.cell_load_capacities.insert(size_offset, max_bytes);
        }
    }

    pub(super) fn emit_load_cell_data_syscall_to_offsets_dynamic_index(
        &mut self,
        reason: &str,
        source: u64,
        index_reg: &str,
        size_offset: usize,
        buffer_offset: usize,
        max_bytes: usize,
    ) {
        let nested = self.nested_cell_buffer_layout(buffer_offset);
        let max_bytes = nested.as_ref().map_or(max_bytes, |layout| layout.capacity);
        let marker = nested.as_ref().map(|_| self.nested_cell_load_marker(size_offset, buffer_offset));
        self.emit(format!(
            "# cellscript abi: LOAD_CELL_DATA reason={} source={} index={}",
            reason,
            ckb_source_name(source),
            index_reg
        ));
        self.emit_add_immediate("a3", index_reg, 0);
        // Frame-address helpers may use the caller's index register (notably
        // t6 beyond the immediate offset range). Capture the ABI argument first.
        self.emit_store_data_args_at(max_bytes, size_offset, buffer_offset);
        self.emit(format!("li a4, {}", source));
        self.emit(format!("li a7, {}", self.runtime_abi().load_cell_data));
        self.emit("ecall");
        self.emit("# a0 = CKB syscall return code");
        if let Some(layout) = nested {
            self.emit_nested_loaded_cell_validation(
                size_offset,
                buffer_offset,
                &layout,
                marker.as_deref().expect("typed load marker"),
            );
        } else {
            self.cell_load_capacities.insert(size_offset, max_bytes);
        }
    }

    pub(super) fn emit_load_witness_syscall_to_offsets(
        &mut self,
        reason: &str,
        source: u64,
        index: usize,
        size_offset: usize,
        buffer_offset: usize,
        max_bytes: usize,
    ) {
        self.emit(format!("# cellscript abi: LOAD_WITNESS reason={} source={} index={}", reason, ckb_source_name(source), index));
        self.emit_store_data_args_at(max_bytes, size_offset, buffer_offset);
        self.emit(format!("li a3, {}", index));
        self.emit(format!("li a4, {}", source));
        self.emit(format!("li a7, {}", self.runtime_abi().load_witness));
        self.emit("ecall");
        self.emit("# a0 = CKB syscall return code");
    }

    pub(super) fn emit_load_script_syscall_to_offsets(
        &mut self,
        reason: &str,
        size_offset: usize,
        buffer_offset: usize,
        max_bytes: usize,
    ) {
        self.emit(format!("# cellscript abi: LOAD_SCRIPT reason={}", reason));
        self.emit_store_data_args_at(max_bytes, size_offset, buffer_offset);
        self.emit(format!("li a7, {}", self.runtime_abi().load_script));
        self.emit("ecall");
        self.emit("# a0 = CKB syscall return code");
    }

    pub(super) fn emit_load_cell_by_field_syscall_to_offsets(
        &mut self,
        reason: &str,
        source: u64,
        index: usize,
        field: u64,
        size_offset: usize,
        buffer_offset: usize,
        max_bytes: usize,
    ) {
        self.emit(format!(
            "# cellscript abi: LOAD_CELL_BY_FIELD reason={} source={} index={} field={}",
            reason,
            ckb_source_name(source),
            index,
            field
        ));
        self.emit_store_data_args_at(max_bytes, size_offset, buffer_offset);
        self.emit(format!("li a3, {}", index));
        self.emit(format!("li a4, {}", source));
        self.emit(format!("li a5, {}", field));
        self.emit(format!("li a7, {}", self.runtime_abi().load_cell_by_field));
        self.emit("ecall");
        self.emit("# a0 = CKB syscall return code");
    }

    pub(super) fn emit_load_cell_by_field_syscall_to_offsets_dynamic_index(
        &mut self,
        reason: &str,
        source: u64,
        index_reg: &str,
        field: u64,
        size_offset: usize,
        buffer_offset: usize,
        max_bytes: usize,
    ) {
        self.emit(format!(
            "# cellscript abi: LOAD_CELL_BY_FIELD reason={} source={} index={} field={}",
            reason,
            ckb_source_name(source),
            index_reg,
            field
        ));
        self.emit_add_immediate("a3", index_reg, 0);
        self.emit_store_data_args_at(max_bytes, size_offset, buffer_offset);
        self.emit(format!("li a4, {}", source));
        self.emit(format!("li a5, {}", field));
        self.emit(format!("li a7, {}", self.runtime_abi().load_cell_by_field));
        self.emit("ecall");
        self.emit("# a0 = CKB syscall return code");
    }

    pub(super) fn emit_return_on_syscall_error(&mut self, error: CellScriptRuntimeError) {
        let ok_label = self.fresh_label("ckb_syscall_ok");
        self.emit(format!("beqz a0, {}", ok_label));
        self.emit_fail(error);
        self.emit_label(&ok_label);
    }

    pub(super) fn emit_param_spills(&mut self, params: &[IrParam]) -> Result<()> {
        let function = self.current_function.as_deref().unwrap_or("<unknown>");
        let layout = self.callable_abis.get(function).map(|abi| abi.layout.clone()).ok_or_else(|| {
            CompileError::without_span(format!("compiler callee-layout mismatch for {function}: no classified callable ABI"))
        })?;
        if layout.parameters.len() != params.len() {
            return Err(CompileError::without_span(format!(
                "compiler callee-layout mismatch for {function}: source parameter count differs from the callable plan"
            )));
        }
        let mut abi_index = 0usize;
        for (param, parameter) in params.iter().zip(&layout.parameters) {
            if abi_index != parameter.first_word {
                return Err(CompileError::without_span(format!(
                    "compiler callee-layout mismatch for parameter {}: expected machine word {}, reached {abi_index}",
                    param.name, parameter.first_word
                )));
            }
            let representation = parameter.representation;
            if representation == ParameterRepresentation::TemporalScalar {
                self.emit(format!("# cellscript abi: temporal scalar param {} value={}", param.name, abi_arg_label(abi_index)));
                self.emit_spill_abi_arg(abi_index, self.scalar_slot_offset(param.binding.id));
                abi_index += 1;
            } else if let ParameterRepresentation::FieldlessEnum { bytes: width } = representation {
                self.emit(format!(
                    "# cellscript abi: fieldless enum param {} value={} width={}",
                    param.name,
                    abi_arg_label(abi_index),
                    width
                ));
                self.emit_spill_abi_arg(abi_index, self.scalar_slot_offset(param.binding.id));
                abi_index += 2;
            } else if let ParameterRepresentation::FixedNamed { bytes: width } = representation {
                self.emit(format!(
                    "# cellscript abi: fixed named-value param {} pointer={} length={} size={}",
                    param.name,
                    abi_arg_label(abi_index),
                    abi_arg_label(abi_index + 1),
                    width
                ));
                self.emit_spill_abi_arg(abi_index, self.scalar_slot_offset(param.binding.id));
                if let Some(size_offset) = self.fixed_byte_param_size_offsets.get(&param.binding.id).copied() {
                    self.emit_spill_abi_arg(abi_index + 1, size_offset);
                }
                abi_index += 2;
            } else if representation == ParameterRepresentation::Commitment {
                // The existing commitment ABI occupies pointer/length slots,
                // but its validated type fixes the digest extent at 32 bytes.
                // Preserve pointer-only spilling; opening spans below retain
                // their actual witness lengths and exact-size checks.
                self.emit(format!("# cellscript abi: commitment param {} pointer={} size=32", param.name, abi_arg_label(abi_index)));
                self.emit_spill_abi_arg(abi_index, self.scalar_slot_offset(param.binding.id));
                abi_index += 2;
            } else if matches!(
                representation,
                ParameterRepresentation::SchemaSpan { .. }
                    | ParameterRepresentation::PayloadEnum { .. }
                    | ParameterRepresentation::ExactHandle
                    | ParameterRepresentation::DeploymentLineHandle
            ) {
                self.emit(format!(
                    "# cellscript abi: schema param {} pointer={} length={}",
                    param.name,
                    abi_arg_label(abi_index),
                    abi_arg_label(abi_index + 1)
                ));
                self.emit_spill_abi_arg(abi_index, self.scalar_slot_offset(param.binding.id));
                if let Some(size_offset) = self.schema_pointer_size_offsets.get(&param.binding.id).copied() {
                    self.emit_spill_abi_arg(abi_index + 1, size_offset);
                }
                abi_index += 2;
                if representation == (ParameterRepresentation::SchemaSpan { type_hash: true }) {
                    let pointer_offset = self.param_type_hash_pointer_offsets.get(&param.binding.id).copied().ok_or_else(|| {
                        CompileError::without_span(format!(
                            "compiler callee-layout mismatch for {}: missing TypeHash pointer storage",
                            param.name
                        ))
                    })?;
                    let size_offset = self.param_type_hash_size_offsets.get(&param.binding.id).copied().ok_or_else(|| {
                        CompileError::without_span(format!(
                            "compiler callee-layout mismatch for {}: missing TypeHash length storage",
                            param.name
                        ))
                    })?;
                    self.emit(format!(
                        "# cellscript abi: schema param {} type_hash pointer={} length={} size=32",
                        param.name,
                        abi_arg_label(abi_index),
                        abi_arg_label(abi_index + 1)
                    ));
                    self.emit_spill_abi_arg(abi_index, pointer_offset);
                    self.emit_spill_abi_arg(abi_index + 1, size_offset);
                    abi_index += 2;
                }
            } else if let ParameterRepresentation::FixedBytes { bytes: width }
            | ParameterRepresentation::FixedAggregate { bytes: width } = representation
            {
                let kind = if matches!(representation, ParameterRepresentation::FixedAggregate { .. }) {
                    "fixed-aggregate"
                } else {
                    "fixed-byte"
                };
                self.emit(format!(
                    "# cellscript abi: {kind} param {} pointer={} length={} size={}",
                    param.name,
                    abi_arg_label(abi_index),
                    abi_arg_label(abi_index + 1),
                    width
                ));
                self.emit_spill_abi_arg(abi_index, self.scalar_slot_offset(param.binding.id));
                if let Some(size_offset) = self.fixed_byte_param_size_offsets.get(&param.binding.id).copied() {
                    self.emit_spill_abi_arg(abi_index + 1, size_offset);
                }
                abi_index += 2;
            } else {
                self.emit_spill_abi_arg(abi_index, self.scalar_slot_offset(param.binding.id));
                abi_index += 1;
            }
            if abi_index != parameter.first_word + representation.words() {
                return Err(CompileError::without_span(format!(
                    "compiler callee-layout mismatch for parameter {}: spill transport differs from its classified machine words",
                    param.name
                )));
            }
        }

        if let Some(offset) = self.storage.return_buffer_pointer_offset {
            let width = self.current_return_buffer_bytes().expect("saved result pointer has a fixed result ABI");
            let marker = self.fresh_label(&format!("result_v1_save_{abi_index}_{offset}_{width}"));
            self.emit_label(&marker);
            self.emit(format!("# cellscript abi: caller-owned struct return pointer={}", abi_arg_label(abi_index)));
            self.emit_spill_abi_arg(abi_index, offset);
            self.emit_label(&format!("{marker}_end"));
        }
        self.emit_nested_param_validation(params)?;
        Ok(())
    }

    pub(super) fn emit_spill_abi_arg(&mut self, abi_index: usize, stack_offset: usize) {
        if abi_index < 8 {
            self.emit_stack_store(&format!("a{}", abi_index), stack_offset);
        } else {
            let caller_stack_offset = (abi_index - 8) * 8;
            self.emit(format!("# cellscript abi: arg{} loaded from caller stack +{}", abi_index, caller_stack_offset));
            // Register arguments have already been spilled; t0 is consumed by
            // the next store and no other temporary is live in this prefix.
            self.emit_memory_load_with_avoid(LoadOp::Double, "t0", "fp", caller_stack_offset, &[]);
            self.emit_stack_store("t0", stack_offset);
        }
    }

    pub(super) fn record_instruction_var(&self, instruction: &IrInstruction, scalar_ids: &mut BTreeSet<usize>) {
        match instruction {
            IrInstruction::AllocatedValue(op) => {
                if let Some(dest) = &op.dest {
                    self.record_var(dest, scalar_ids);
                }
                for operand in op.owner.iter().chain(&op.args) {
                    self.record_operand(operand, scalar_ids);
                }
            }
            IrInstruction::LoadConst { dest, .. }
            | IrInstruction::LoadVar { dest, .. }
            | IrInstruction::Unary { dest, .. }
            | IrInstruction::FieldAccess { dest, .. }
            | IrInstruction::Index { dest, .. }
            | IrInstruction::Length { dest, .. }
            | IrInstruction::TypeHash { dest, .. }
            | IrInstruction::Create { dest, .. }
            | IrInstruction::CreateUnique { dest, .. }
            | IrInstruction::ReadRef { dest, .. } => self.record_var(dest, scalar_ids),
            IrInstruction::CollectionNew { dest, capacity, .. } => {
                self.record_var(dest, scalar_ids);
                if let Some(capacity) = capacity {
                    self.record_operand(capacity, scalar_ids);
                }
            }
            IrInstruction::Move { dest, src } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(src, scalar_ids);
            }
            IrInstruction::Tuple { dest, fields } => {
                self.record_var(dest, scalar_ids);
                for field in fields {
                    self.record_operand(field, scalar_ids);
                }
            }
            IrInstruction::EnumConstruct { dest, fields, .. } => {
                self.record_var(dest, scalar_ids);
                for field in fields {
                    self.record_operand(field, scalar_ids);
                }
            }
            IrInstruction::EnumTag { dest, operand, .. } | IrInstruction::EnumPayload { dest, operand, .. } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(operand, scalar_ids);
            }
            IrInstruction::Binary { dest, left, right, .. } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(left, scalar_ids);
                self.record_operand(right, scalar_ids);
            }
            IrInstruction::StoreVar { src, .. } => self.record_operand(src, scalar_ids),
            IrInstruction::Call { dest, args, .. } => {
                if let Some(dest) = dest {
                    self.record_var(dest, scalar_ids);
                }
                for arg in args {
                    self.record_operand(arg, scalar_ids);
                }
            }
            IrInstruction::Consume { operand } | IrInstruction::Destroy { operand, policy: _ } => {
                self.record_operand(operand, scalar_ids)
            }
            IrInstruction::Transfer { dest, operand, to } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(operand, scalar_ids);
                self.record_operand(to, scalar_ids);
            }
            IrInstruction::Claim { dest, receipt } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(receipt, scalar_ids);
            }
            IrInstruction::Settle { dest, operand } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(operand, scalar_ids)
            }
            IrInstruction::ReplaceUnique { dest, operand, .. } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(operand, scalar_ids)
            }
            IrInstruction::CellMetadataEquality { left, right, .. } => {
                self.record_operand(left, scalar_ids);
                self.record_operand(right, scalar_ids);
            }
            IrInstruction::CollectionPush { collection, value } => {
                self.record_operand(collection, scalar_ids);
                self.record_operand(value, scalar_ids);
            }
            IrInstruction::CollectionCapacity { dest, collection } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(collection, scalar_ids);
            }
            IrInstruction::CollectionExtend { collection, slice } => {
                self.record_operand(collection, scalar_ids);
                self.record_operand(slice, scalar_ids);
            }
            IrInstruction::CollectionClear { collection } => {
                self.record_operand(collection, scalar_ids);
            }
            IrInstruction::CollectionReverse { collection } => {
                self.record_operand(collection, scalar_ids);
            }
            IrInstruction::CollectionTruncate { collection, len } => {
                self.record_operand(collection, scalar_ids);
                self.record_operand(len, scalar_ids);
            }
            IrInstruction::CollectionSwap { collection, left, right } => {
                self.record_operand(collection, scalar_ids);
                self.record_operand(left, scalar_ids);
                self.record_operand(right, scalar_ids);
            }
            IrInstruction::CollectionContains { dest, collection, value } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(collection, scalar_ids);
                self.record_operand(value, scalar_ids);
            }
            IrInstruction::CollectionRemove { dest, collection, index } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(collection, scalar_ids);
                self.record_operand(index, scalar_ids);
            }
            IrInstruction::CollectionInsert { collection, index, value } => {
                self.record_operand(collection, scalar_ids);
                self.record_operand(index, scalar_ids);
                self.record_operand(value, scalar_ids);
            }
            IrInstruction::CollectionSet { collection, index, value } => {
                self.record_operand(collection, scalar_ids);
                self.record_operand(index, scalar_ids);
                self.record_operand(value, scalar_ids);
            }
            IrInstruction::CollectionPop { dest, collection } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(collection, scalar_ids);
            }
            IrInstruction::BoundedCellLoad { dest, found, index, .. } => {
                self.record_var(dest, scalar_ids);
                self.record_var(found, scalar_ids);
                self.record_operand(index, scalar_ids);
            }
            IrInstruction::BoundedPlanLoad { dest, found, plan, index, .. } => {
                self.record_var(dest, scalar_ids);
                self.record_var(found, scalar_ids);
                self.record_operand(plan, scalar_ids);
                self.record_operand(index, scalar_ids);
            }
            IrInstruction::BoundedOutputVerify { index, pattern, .. } => {
                self.record_operand(index, scalar_ids);
                for (_, value) in &pattern.fields {
                    self.record_operand(value, scalar_ids);
                }
                if let Some(lock) = &pattern.lock {
                    self.record_operand(lock, scalar_ids);
                }
            }
            IrInstruction::BoundedOutputEnd { index } => self.record_operand(index, scalar_ids),
            IrInstruction::VerifyExactCellRoles { dest, .. } => {
                if let Some(dest) = dest {
                    self.record_var(dest, scalar_ids);
                }
            }
            IrInstruction::ReadExactCellRole { dest, selection, index, .. } => {
                self.record_var(dest, scalar_ids);
                self.record_operand(selection, scalar_ids);
                if let Some(index) = index {
                    self.record_operand(index, scalar_ids);
                }
            }
        }
    }

    pub(super) fn record_instruction_fixed_byte_local(&self, instruction: &IrInstruction, offsets: &mut HashMap<usize, usize>) {
        let record = |offsets: &mut HashMap<usize, usize>, var: &IrVar| {
            // A fieldless enum is its scalar tag for ordinary and specialized
            // declarations. Its encoded width does not imply pointer storage.
            if self.fieldless_enum_width(&var.ty).is_some() {
                return;
            }
            if var.ty == IrType::U128 {
                offsets.insert(var.id, 16);
            }
            if let Some(width) = fixed_byte_width(&var.ty, type_static_length(&var.ty)).filter(|width| *width > 8) {
                offsets.insert(var.id, width);
            }
            if let Some(width) = fixed_aggregate_pointer_param_width(&var.ty).filter(|width| *width > 8) {
                offsets.insert(var.id, width);
            }
            if let Some(width) = self.fixed_named_type_width(&var.ty) {
                offsets.insert(var.id, width);
            }
            if let Some((_, width)) = self.fixed_record_array_layout(&var.ty) {
                offsets.insert(var.id, width);
            }
        };

        match instruction {
            IrInstruction::AllocatedValue(op) => {
                if let Some(dest) = &op.dest {
                    record(offsets, dest);
                    if !is_fixed_scalar_ir_type(&dest.ty)
                        && let Some(width) = type_static_length(&dest.ty).filter(|width| *width > 0)
                    {
                        offsets.insert(dest.id, width);
                    }
                }
            }
            IrInstruction::FieldAccess { dest, obj, .. } => {
                record(offsets, dest);
                // An aggregate field is addressed storage even when its value
                // fits in one word. Copy it just like a wider field so a local
                // record/tuple field pointer is never mistaken for scalar bytes.
                if matches!(dest.ty, IrType::Array(_, _) | IrType::Tuple(_))
                    && let Some(width) = type_static_length(&dest.ty).filter(|width| (1..=8).contains(width))
                    && matches!(obj, IrOperand::Var(object) if matches!(object.ty, IrType::Tuple(_) | IrType::Array(_, _))
                        || named_type_name(&object.ty).is_some_and(|name|
                            self.type_layouts.contains_key(name) && !self.cell_type_names.contains(name)))
                {
                    offsets.insert(dest.id, width);
                }
            }
            IrInstruction::Index { dest, arr: source, .. }
            | IrInstruction::CollectionRemove { dest, collection: source, .. }
            | IrInstruction::CollectionPop { dest, collection: source } => {
                record(offsets, dest);
                if matches!(dest.ty, IrType::Array(_, _) | IrType::Tuple(_))
                    && matches!(source, IrOperand::Var(var) if var.ty.vector_element().is_some())
                    && let Some(width) = type_static_length(&dest.ty).filter(|width| *width > 0)
                {
                    offsets.insert(dest.id, width);
                }
            }
            IrInstruction::LoadConst { dest, .. }
            | IrInstruction::LoadVar { dest, .. }
            | IrInstruction::Unary { dest, .. }
            | IrInstruction::Length { dest, .. }
            | IrInstruction::TypeHash { dest, .. }
            | IrInstruction::Create { dest, .. }
            | IrInstruction::CreateUnique { dest, .. }
            | IrInstruction::ReplaceUnique { dest, .. }
            | IrInstruction::Transfer { dest, .. }
            | IrInstruction::Claim { dest, .. }
            | IrInstruction::Settle { dest, .. }
            | IrInstruction::ReadRef { dest, .. }
            | IrInstruction::CollectionCapacity { dest, .. }
            | IrInstruction::CollectionContains { dest, .. }
            | IrInstruction::CollectionNew { dest, .. }
            | IrInstruction::Move { dest, .. }
            | IrInstruction::Tuple { dest, .. }
            | IrInstruction::EnumConstruct { dest, .. }
            | IrInstruction::EnumTag { dest, .. }
            | IrInstruction::Binary { dest, .. } => record(offsets, dest),
            IrInstruction::EnumPayload { dest, enum_name, variant, field_index, .. } => {
                record(offsets, dest);
                if let Some(field) = self
                    .enum_layouts
                    .get(enum_name)
                    .and_then(|layout| layout.variants.iter().find(|candidate| candidate.name == *variant))
                    .and_then(|variant| variant.fields.get(*field_index))
                    && !field.has_scalar_storage(&self.enum_layouts)
                    && field.width > 0
                {
                    offsets.insert(dest.id, field.width);
                }
            }
            IrInstruction::Call { dest, func, .. } => {
                if let Some(dest) = dest {
                    if func.runtime_helper()
                        == Some(cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbSpawnReadCellDepBytes)
                        && let IrType::Array(element, width) = &dest.ty
                        && **element == IrType::U8
                    {
                        offsets.insert(dest.id, *width);
                    }
                    if func.runtime_helper().is_some_and(is_ckb_fixed_hash_helper) && dest.ty == IrType::Hash {
                        offsets.insert(dest.id, 32);
                    }
                    record(offsets, dest);
                    if let Some(width) = func
                        .function_symbol()
                        .and_then(|symbol| self.callable_abis.get(symbol))
                        .and_then(|abi| abi.layout.result.buffer_bytes())
                    {
                        offsets.insert(dest.id, width);
                    }
                }
            }
            IrInstruction::StoreVar { .. }
            | IrInstruction::Consume { .. }
            | IrInstruction::Destroy { .. }
            | IrInstruction::CellMetadataEquality { .. }
            | IrInstruction::CollectionPush { .. }
            | IrInstruction::CollectionExtend { .. }
            | IrInstruction::CollectionClear { .. }
            | IrInstruction::CollectionReverse { .. }
            | IrInstruction::CollectionTruncate { .. }
            | IrInstruction::CollectionSwap { .. }
            | IrInstruction::CollectionInsert { .. }
            | IrInstruction::CollectionSet { .. } => {}
            IrInstruction::BoundedCellLoad { .. }
            | IrInstruction::BoundedPlanLoad { .. }
            | IrInstruction::BoundedOutputVerify { .. }
            | IrInstruction::BoundedOutputEnd { .. }
            | IrInstruction::VerifyExactCellRoles { .. }
            | IrInstruction::ReadExactCellRole { .. } => {}
        }
    }

    pub(super) fn record_terminator_var(&self, terminator: &IrTerminator, scalar_ids: &mut BTreeSet<usize>) {
        match terminator {
            IrTerminator::Return(Some(operand)) | IrTerminator::Branch { cond: operand, .. } => {
                self.record_operand(operand, scalar_ids)
            }
            IrTerminator::Return(None) | IrTerminator::Jump(_) => {}
        }
    }

    pub(super) fn collect_u128_instruction_vars(&self, instruction: &IrInstruction, out: &mut BTreeSet<usize>) {
        match instruction {
            IrInstruction::AllocatedValue(op) => {
                if let Some(dest) = &op.dest
                    && dest.ty == IrType::U128
                {
                    out.insert(dest.id);
                }
            }
            IrInstruction::LoadConst { dest, .. }
            | IrInstruction::LoadVar { dest, .. }
            | IrInstruction::Unary { dest, .. }
            | IrInstruction::FieldAccess { dest, .. }
            | IrInstruction::Index { dest, .. }
            | IrInstruction::Length { dest, .. }
            | IrInstruction::TypeHash { dest, .. }
            | IrInstruction::Create { dest, .. }
            | IrInstruction::CreateUnique { dest, .. }
            | IrInstruction::ReplaceUnique { dest, .. }
            | IrInstruction::Claim { dest, .. }
            | IrInstruction::ReadRef { dest, .. }
            | IrInstruction::CollectionCapacity { dest, .. }
            | IrInstruction::CollectionContains { dest, .. }
            | IrInstruction::CollectionRemove { dest, .. }
            | IrInstruction::CollectionPop { dest, .. }
            | IrInstruction::Settle { dest, .. }
            | IrInstruction::Transfer { dest, .. }
            | IrInstruction::Move { dest, .. }
            | IrInstruction::Tuple { dest, .. }
            | IrInstruction::EnumConstruct { dest, .. }
            | IrInstruction::EnumTag { dest, .. }
            | IrInstruction::EnumPayload { dest, .. }
            | IrInstruction::Binary { dest, .. }
            | IrInstruction::Call { dest: Some(dest), .. } => {
                if dest.ty == IrType::U128 {
                    out.insert(dest.id);
                }
            }
            IrInstruction::CollectionNew { dest, .. } => {
                if dest.ty == IrType::U128 {
                    out.insert(dest.id);
                }
            }
            IrInstruction::StoreVar { .. }
            | IrInstruction::Call { dest: None, .. }
            | IrInstruction::Consume { .. }
            | IrInstruction::Destroy { .. }
            | IrInstruction::CellMetadataEquality { .. }
            | IrInstruction::CollectionPush { .. }
            | IrInstruction::CollectionExtend { .. }
            | IrInstruction::CollectionClear { .. }
            | IrInstruction::CollectionReverse { .. }
            | IrInstruction::CollectionTruncate { .. }
            | IrInstruction::CollectionSwap { .. }
            | IrInstruction::CollectionInsert { .. }
            | IrInstruction::CollectionSet { .. }
            | IrInstruction::BoundedCellLoad { .. }
            | IrInstruction::BoundedPlanLoad { .. }
            | IrInstruction::BoundedOutputVerify { .. }
            | IrInstruction::BoundedOutputEnd { .. }
            | IrInstruction::VerifyExactCellRoles { .. }
            | IrInstruction::ReadExactCellRole { .. } => {}
        }
    }

    pub(super) fn collect_u128_terminator_vars(&self, terminator: &IrTerminator, out: &mut BTreeSet<usize>) {
        if let IrTerminator::Return(Some(IrOperand::Var(var))) = terminator
            && var.ty == IrType::U128
        {
            out.insert(var.id);
        }
    }

    pub(super) fn record_operand(&self, operand: &IrOperand, scalar_ids: &mut BTreeSet<usize>) {
        if let IrOperand::Var(var) = operand {
            self.record_var(var, scalar_ids);
        }
    }

    pub(super) fn record_var(&self, var: &IrVar, scalar_ids: &mut BTreeSet<usize>) {
        scalar_ids.insert(var.id);
    }

    pub(super) fn const_as_u128(value: &IrConst) -> Option<u128> {
        match value {
            IrConst::U8(value) => Some((*value).into()),
            IrConst::U16(value) => Some((*value).into()),
            IrConst::U32(value) => Some((*value).into()),
            IrConst::U64(value) => Some((*value).into()),
            IrConst::U128(value) => Some(*value),
            _ => None,
        }
    }

    pub(super) fn expected_u128_source(&self, operand: &IrOperand) -> Option<ExpectedFixedByteSource> {
        match operand {
            IrOperand::Const(value) => {
                Self::const_as_u128(value).map(|value| ExpectedFixedByteSource::Const(value.to_le_bytes().to_vec()))
            }
            _ => self.expected_fixed_byte_source(operand, 16),
        }
    }

    pub(super) fn emit_store_u128_pointer_for_var(&mut self, var_id: usize, offset: usize) {
        self.emit_sp_addi("t0", offset);
        self.emit_stack_store("t0", self.scalar_slot_offset(var_id));
    }

    pub(super) fn emit_materialize_u128_operand_to_var(&mut self, dest: &IrVar, src: &IrOperand) -> bool {
        let Some(dest_offset) = self.u128_value_offsets.get(&dest.id).copied() else {
            self.emit("# cellscript abi: u128 destination has no 16-byte storage; fail closed");
            self.emit_fail(CellScriptRuntimeError::FixedByteComparisonUnresolved);
            return true;
        };
        if let IrOperand::Const(value) = src
            && let Some(value) = Self::const_as_u128(value)
        {
            self.emit_store_const_bytes_to_stack(&value.to_le_bytes(), dest_offset);
            self.emit_store_u128_pointer_for_var(dest.id, dest_offset);
            return true;
        }
        if let IrOperand::Var(var) = src
            && (var.ty == IrType::I32 || crate::ir::unsigned_ir_bits(&var.ty).is_some_and(|width| width <= 64))
        {
            self.emit("# cellscript abi: zero-extend unsigned scalar into u128 storage");
            self.emit_operand_to_register("t0", src);
            self.emit_stack_store("t0", dest_offset);
            self.emit_stack_store("zero", dest_offset + 8);
            self.emit_store_u128_pointer_for_var(dest.id, dest_offset);
            return true;
        }
        self.emit(format!("# cellscript abi: materialize u128 operand into var{}", dest.id));
        if !self.emit_u128_operand_limbs("t0", "t1", "t6", "t4", src, "u128 materialize") {
            return true;
        }
        self.emit_stack_store("t0", dest_offset);
        self.emit_stack_store("t1", dest_offset + 8);
        self.emit_store_u128_pointer_for_var(dest.id, dest_offset);
        true
    }

    pub(super) fn emit_u64_le_from_fixed_byte_source(
        &mut self,
        dest_reg: &str,
        scratch_reg: &str,
        base_reg: &str,
        source: &ExpectedFixedByteSource,
        start: usize,
    ) {
        self.emit(format!("li {}, 0", dest_reg));
        for byte_offset in 0..8 {
            self.emit_fixed_byte_source_byte_to(scratch_reg, base_reg, source, start + byte_offset);
            if byte_offset != 0 {
                self.emit(format!("slli {}, {}, {}", scratch_reg, scratch_reg, byte_offset * 8));
            }
            self.emit(format!("or {}, {}, {}", dest_reg, dest_reg, scratch_reg));
        }
    }

    pub(super) fn emit_u128_operand_limbs(
        &mut self,
        low_reg: &str,
        high_reg: &str,
        scratch_reg: &str,
        base_reg: &str,
        operand: &IrOperand,
        context: &str,
    ) -> bool {
        let Some(source) = self.expected_u128_source(operand) else {
            self.emit(format!("# cellscript abi: {} u128 operand is not addressable; fail closed", context));
            self.emit_fail(CellScriptRuntimeError::FixedByteComparisonUnresolved);
            return false;
        };
        if let Some(offset) = self.aligned_u128_slot(&source) {
            // Keep both left limbs live when loading an owned right operand.
            self.emit_stack_load_with_avoid(low_reg, offset, &[high_reg, "t0", "t1"]);
            self.emit_stack_load_with_avoid(high_reg, offset + 8, &[low_reg, "t0", "t1"]);
            return true;
        }
        if let Some((var_id, displacement)) = self.entry_witness_u128_words(&source) {
            // The wrapper proved these aligned words readable. Keep the
            // other operand live and reuse the base after the last load.
            self.emit_stack_load_with_avoid(base_reg, self.scalar_slot_offset(var_id), &[low_reg, high_reg, "t0", "t1"]);
            let displacement = displacement as i64;
            self.emit_load(LoadOp::Double, low_reg, base_reg, -displacement);
            self.emit_load(LoadOp::Double, high_reg, base_reg, 8 - displacement);
            if displacement != 0 {
                self.emit_load(LoadOp::Double, scratch_reg, base_reg, 16 - displacement);
                let low_bits = displacement * 8;
                let high_bits = 64 - low_bits;
                self.emit(format!("srli {low_reg}, {low_reg}, {low_bits}"));
                self.emit(format!("slli {base_reg}, {high_reg}, {high_bits}"));
                self.emit(format!("or {low_reg}, {low_reg}, {base_reg}"));
                self.emit(format!("srli {high_reg}, {high_reg}, {low_bits}"));
                self.emit(format!("slli {scratch_reg}, {scratch_reg}, {high_bits}"));
                self.emit(format!("or {high_reg}, {high_reg}, {scratch_reg}"));
            }
            return true;
        }
        if let ExpectedFixedByteSource::PointerBytes { var_id, width: 16 } = &source {
            // A fixed-width pointer already denotes the complete value. CKB-VM
            // reads both little-endian limbs without touching adjacent bytes,
            // including for a borrowed value with an unaligned address.
            self.emit_stack_load_with_avoid(base_reg, self.scalar_slot_offset(var_id), &[low_reg, high_reg, "t0", "t1"]);
            self.emit_load(LoadOp::Double, low_reg, base_reg, 0);
            self.emit_load(LoadOp::Double, high_reg, base_reg, 8);
            return true;
        }
        if let ExpectedFixedByteSource::Const(bytes) = &source
            && let Ok(bytes) = <[u8; 16]>::try_from(bytes.as_slice())
        {
            let value = u128::from_le_bytes(bytes);
            self.emit(format!("li {low_reg}, {}", value as u64));
            self.emit(format!("li {high_reg}, {}", (value >> 64) as u64));
            return true;
        }
        self.emit_prepare_fixed_byte_source(&source, 16, context);
        if self.emit_fixed_byte_source_pointer_to(base_reg, &source) {
            // Resolve schema-backed pointers before either accumulator is
            // live. Dynamic Molecule bounds checks use t0..t5 internally, so
            // resolving the pointer for every byte would overwrite the limb
            // being assembled.
            self.emit_unaligned_scalar_load(base_reg, low_reg, scratch_reg, 0, 8);
            self.emit_unaligned_scalar_load(base_reg, high_reg, scratch_reg, 8, 8);
        } else {
            // Preserve byte-source validation when a pointer was unavailable.
            self.emit_u64_le_from_fixed_byte_source(low_reg, scratch_reg, base_reg, &source, 0);
            self.emit_u64_le_from_fixed_byte_source(high_reg, scratch_reg, base_reg, &source, 8);
        }
        true
    }

    /// These sources need no address validation and use only the explicitly
    /// selected output registers and temporary registers.
    pub(super) fn u128_operand_has_direct_load(&self, operand: &IrOperand) -> bool {
        self.expected_u128_source(operand).is_some_and(|source| {
            matches!(source, ExpectedFixedByteSource::Const(_))
                || matches!(source, ExpectedFixedByteSource::PointerBytes { width: 16, .. })
                || self.entry_witness_u128_words(&source).is_some()
        })
    }

    pub(super) fn emit_u128_binary_operand_limbs(&mut self, left: &IrOperand, right: &IrOperand, context: &str) -> bool {
        let right_preserves_left = self.u128_operand_has_direct_load(right);
        if !right_preserves_left && matches!(left, IrOperand::Const(value) if Self::const_as_u128(value).is_some()) {
            // Resolve the possibly checked address before loading the
            // immediate. The literal has no validation or runtime reads.
            return self.emit_u128_operand_limbs("t2", "t3", "t6", "t5", right, &format!("{context} right"))
                && self.emit_u128_operand_limbs("t0", "t1", "t6", "t4", left, &format!("{context} left"));
        }
        if !self.emit_u128_operand_limbs("t0", "t1", "t6", "t4", left, &format!("{} left", context)) {
            return false;
        }
        if right_preserves_left {
            return self.emit_u128_operand_limbs("t2", "t3", "t6", "t5", right, &format!("{context} right"));
        }
        let left_low_offset = self.runtime_expr_temp_offset(0);
        let left_high_offset = self.runtime_expr_temp_offset(1);
        self.emit_stack_store("t0", left_low_offset);
        self.emit_stack_store("t1", left_high_offset);
        if !self.emit_u128_operand_limbs("t2", "t3", "t6", "t5", right, &format!("{} right", context)) {
            return false;
        }
        // Loading a dynamic schema field runs Molecule validation that uses
        // t0/t1. Restore the left limbs only after the right operand is fully
        // materialized.
        self.emit_stack_load("t0", left_low_offset);
        self.emit_stack_load("t1", left_high_offset);
        true
    }

    fn aligned_u128_slot(&self, source: &ExpectedFixedByteSource) -> Option<usize> {
        let ExpectedFixedByteSource::PointerBytes { var_id, width: 16 } = source else { return None };
        if !self.owned_u128_locals.contains(var_id) {
            return None;
        }
        self.u128_value_offsets.get(var_id).copied().filter(|offset| offset.is_multiple_of(8))
    }

    fn entry_witness_u128_words(&self, source: &ExpectedFixedByteSource) -> Option<(usize, usize)> {
        let (ExpectedFixedByteSource::ParamBytes { var_id, width: 16, .. }
        | ExpectedFixedByteSource::PointerBytes { var_id, width: 16 }) = source
        else {
            return None;
        };
        let name = self.current_function.as_ref()?;
        let displacement = self.witness_u128_displacements.get(name)?.get(var_id)?;
        Some((*var_id, *displacement))
    }

    pub(super) fn operand_is_u128_like(&self, operand: &IrOperand) -> bool {
        match operand {
            IrOperand::Var(var) => var.ty == IrType::U128,
            IrOperand::Const(IrConst::U128(_)) => true,
            _ => false,
        }
    }

    pub(super) fn emit_store_const_bytes_to_stack(&mut self, bytes: &[u8], mut offset: usize) {
        // The stack pointer is aligned. Store only complete words within the
        // destination, leaving unaligned regions and short tails bytewise.
        let tail = if offset.is_multiple_of(4) {
            let mut words = bytes.chunks_exact(4);
            for word in words.by_ref() {
                let value = i32::from_le_bytes(word.try_into().expect("one stack word"));
                if value == 0 {
                    self.emit_stack_access(StoreOp::Word, "zero", offset);
                } else {
                    self.emit(format!("li t0, {value}"));
                    self.emit_stack_access(StoreOp::Word, "t0", offset);
                }
                offset += 4;
            }
            words.remainder()
        } else {
            bytes
        };
        for (index, byte) in tail.iter().enumerate() {
            self.emit(format!("li t0, {}", byte));
            self.emit_stack_store_byte("t0", offset + index);
        }
    }
}

#[cfg(test)]
mod verifier_failure_tests {
    use super::*;

    fn generator() -> CodeGenerator {
        CodeGenerator::new(CodegenOptions::default())
    }

    #[test]
    fn abort_helper_is_demand_driven_frame_free_and_non_returning() {
        let mut codegen = generator();
        codegen.emit_process_failure_helper();
        assert!(codegen.assembly.is_empty());

        codegen.emit_process_failure(CellScriptRuntimeError::AssertionFailed);
        codegen.emit_process_failure_helper();
        let assembly = codegen.assembly.join("\n");
        assert!(assembly.contains(
            ".Lverifier_failure_5_0:\n    # cellscript runtime error 5 assertion-failed\n    li a0, 5\n    j __cellscript_abort"
        ));
        assert!(assembly.ends_with("    li a7, 93\n    ecall\n    j __cellscript_abort"));
        assert!(!assembly.contains("ret"));
        assert!(!assembly.contains("(sp)"));
        assert_eq!(codegen.entry_frame_sizes.get("__cellscript_abort"), Some(&0));
    }

    #[test]
    fn scalar_context_helpers_are_demand_driven_and_keep_load_checks() {
        for (statement, expected) in [
            ("", None),
            ("let number = ckb::header_epoch_number();", Some("__ckb_header_epoch_number")),
            ("let since = ckb::input_since();", Some("__ckb_input_since")),
        ] {
            let source = format!("module scalar_context;\npub action main() -> u64 {{ \n{statement}\nreturn 0; }}");
            let ast = crate::frontend::parse(&source, crate::CellScriptEdition::Edition2027).unwrap();
            let ir = crate::ir::generate(&ast).unwrap();
            let generated = generator().generate(&ir, ArtifactFormat::RiscvAssembly).unwrap();
            let assembly = String::from_utf8(generated).unwrap();
            for name in [
                "__env_current_timepoint",
                "__ckb_header_epoch_number",
                "__ckb_header_epoch_start_block_number",
                "__ckb_header_epoch_length",
                "__ckb_input_since",
            ] {
                assert_eq!(assembly.contains(&format!("\n{name}:")), expected == Some(name));
            }
            if expected.is_some() {
                assert!(assembly.contains(".Lverifier_failure_1_"), "value getter must check syscall status");
                assert!(assembly.contains(".Lverifier_failure_4_"), "value getter must check exact returned width");
            } else {
                assert!(!assembly.contains("__cellscript_abort:"), "unused getters must not demand a terminal helper");
            }
        }
    }

    #[test]
    fn cold_error_handler_exits_instead_of_returning_a_value() {
        let mut codegen = generator();
        codegen.current_function = Some("checked".to_string());
        codegen.emit_fail(CellScriptRuntimeError::NumericOrDiscriminantInvalid);
        codegen.emit_shared_epilogue();
        let assembly = codegen.assembly.join("\n");
        let (failure, ordinary_return) = assembly.split_once(".Lchecked_epilogue:").unwrap();
        assert!(failure.contains("j .Lchecked_fail_20"));
        assert!(failure.contains(".Lverifier_failure_20_0:"));
        assert!(failure.contains("li a0, 20\n    j __cellscript_abort"));
        assert!(!failure.contains("j .Lchecked_epilogue"));
        assert!(ordinary_return.contains("ret"));
    }

    #[test]
    fn structured_failure_marker_overrides_value_return() {
        for operand in [IrOperand::Const(IrConst::U64(5)), IrOperand::Const(IrConst::Bool(false))] {
            let mut codegen = generator();
            codegen.current_function = Some("check".to_string());
            let block = IrBlock {
                id: BlockId(3),
                instructions: Vec::new(),
                terminator: IrTerminator::Return(Some(operand)),
                failure: Some(CellScriptRuntimeError::AssertionFailed.into()),
            };
            codegen.generate_block(&block, None, true, None).unwrap();
            let assembly = codegen.assembly.join("\n");
            assert!(assembly.contains("li a0, 5\n    j __cellscript_abort"));
            assert!(!assembly.contains("epilogue"));
        }
    }

    #[test]
    fn ordinary_error_shaped_scalars_and_false_still_return_normally() {
        for value in [IrConst::U64(5), IrConst::U64(20), IrConst::U64(49), IrConst::Bool(false), IrConst::Unit] {
            let mut codegen = generator();
            codegen.current_function = Some("value".to_string());
            codegen.generate_terminator(&IrTerminator::Return(Some(IrOperand::Const(value))), None, true).unwrap();
            let assembly = codegen.assembly.join("\n");
            assert!(assembly.contains("j .Lvalue_epilogue"));
            assert!(!codegen.needs_process_failure_helper);
            assert!(!assembly.contains("verifier_failure"));
        }
    }

    #[test]
    fn ordinary_calls_cannot_acquire_bip340_or_deferred_semantics_from_their_label() {
        for helper in [
            cellscript_artifact_checker::runtime_contract::RuntimeHelper::Bip340RequireSignature,
            cellscript_artifact_checker::runtime_contract::RuntimeHelper::Bip340RequireSignatureFromCellDep,
            cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbSighashAll,
        ] {
            let mut codegen = generator();
            codegen.current_function = Some("caller".into());
            codegen.emit_call(None, &IrCallTarget::Function(helper.symbol().into()), &[]).unwrap();
            let assembly = codegen.assembly.join("\n");
            assert!(assembly.lines().any(|line| line.trim() == format!("call {}", helper.symbol())));
            assert!(!assembly.contains("call __ckb_pipe"));
            assert!(!assembly.contains("deferred runtime contract"));
            assert!(!codegen.needs_process_failure_helper);
        }
    }

    #[test]
    fn selected_runtime_owner_rejects_invalid_operands_without_generic_abi_fallback() {
        let mut codegen = generator();
        let target = IrCallTarget::Runtime(cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbCurrentScriptHash);
        let error = codegen.emit_call(None, &target, &[]).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("E2100"));
        assert!(!codegen.assembly.iter().any(|line| line.trim() == "call __ckb_current_script_hash"));
    }

    #[test]
    fn deliberate_status_apis_do_not_acquire_implicit_failure_checks() {
        for name in ["__ckb_close", "__ckb_wait"] {
            let mut codegen = generator();
            codegen.current_function = Some("caller".to_string());
            codegen.emit_call(None, &IrCallTarget::runtime_symbol(name), &[IrOperand::Const(IrConst::U64(99))]).unwrap();
            assert!(!codegen.needs_process_failure_helper, "{name}");
            assert!(!codegen.assembly.join("\n").contains("__cellscript_abort"));
        }
    }

    #[test]
    fn wide_value_return_keeps_both_payload_registers() {
        let mut codegen = generator();
        codegen.current_function = Some("wide".to_string());
        let value = (49u128 << 64) | 20;
        codegen.generate_terminator(&IrTerminator::Return(Some(IrOperand::Const(IrConst::U128(value)))), None, true).unwrap();
        let assembly = codegen.assembly.join("\n");
        assert!(assembly.contains("li a0, 20\n    li a1, 49"));
        assert!(assembly.contains("j .Lwide_epilogue"));
        assert!(!codegen.needs_process_failure_helper);
    }

    #[test]
    fn runtime_requirements_and_scalar_status_failures_exit_before_continuation() {
        // __ckb_require_time is deferred-fail-closed now (emits its own
        // static error 86); keep this caller-side check on a helper whose
        // status is still produced dynamically.
        for name in ["__ckb_require_witness_size_at_least", "__ckb_cell_capacity"] {
            let mut codegen = generator();
            codegen.current_function = Some("caller".to_string());
            codegen.emit_call(None, &IrCallTarget::runtime_symbol(name), &[IrOperand::Const(IrConst::U64(99))]).unwrap();
            let assembly = codegen.assembly.join("\n");
            assert!(codegen.needs_process_failure_helper, "{name}");
            assert!(assembly.contains("j __cellscript_abort"));
            assert!(!assembly.contains("j .Lcaller_epilogue"));
            assert!(!assembly.contains(".Lverifier_failure_"), "dynamic status must not fabricate a static error code");
        }
    }
}
