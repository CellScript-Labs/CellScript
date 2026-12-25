use super::*;

impl CodeGenerator {
    pub(super) fn bounded_index_heads_for(&self, body: &IrBody, params: &[IrParam]) -> HashSet<BlockId> {
        if !self.options.diagnostics.enabled(crate::OptimizationPass::BranchFusion) {
            return HashSet::new();
        }
        let witness_arrays = params
            .iter()
            .filter(|param| param.source == ParamSource::Witness && crate::ir::readonly_witness_u128_array_width(param).is_some())
            .map(|param| param.binding.id)
            .collect::<HashSet<_>>();
        if witness_arrays.is_empty() {
            return HashSet::new();
        }
        let mut predecessors = HashMap::<BlockId, Vec<&IrBlock>>::new();
        for source in &body.blocks {
            match &source.terminator {
                IrTerminator::Jump(next) => predecessors.entry(*next).or_default().push(source),
                IrTerminator::Branch { then_block, else_block, .. } => {
                    predecessors.entry(*then_block).or_default().push(source);
                    predecessors.entry(*else_block).or_default().push(source);
                }
                IrTerminator::Return(_) => {}
            }
        }
        body.blocks
            .iter()
            .skip(1)
            .filter_map(|head| {
                let Some(IrInstruction::Index { dest, arr: IrOperand::Var(array), idx: IrOperand::Var(index) }) =
                    head.instructions.first()
                else {
                    return None;
                };
                let IrType::Array(inner, length) = &array.ty else { return None };
                if **inner != IrType::U128
                    || index.ty != IrType::U64
                    || dest.ty != IrType::U128
                    || !(1..=2047).contains(length)
                    || head.failure.is_some()
                    || !witness_arrays.contains(&array.id)
                    || !self.fixed_byte_param_size_offsets.contains_key(&array.id)
                    || [array, index, dest].into_iter().any(|var| var.id > 255 || self.scalar_slot_offset(var.id) != var.id * 8)
                {
                    return None;
                }
                let all_bounded = predecessors.get(&head.id)?.iter().all(|source| {
                    if source.failure.is_some() {
                        return false;
                    }
                    match (source.instructions.last(), &source.terminator) {
                        (Some(IrInstruction::LoadConst { dest, value: IrConst::U64(start) }), IrTerminator::Jump(_)) => {
                            dest.id == index.id && *start < *length as u64
                        }
                        (
                            Some(
                                instruction @ IrInstruction::Binary {
                                    op: BinaryOp::Lt,
                                    left: IrOperand::Var(cursor),
                                    right: IrOperand::Const(IrConst::U64(end)),
                                    ..
                                },
                            ),
                            IrTerminator::Branch { then_block, else_block, .. },
                        ) => {
                            *then_block == head.id
                                && *else_block != head.id
                                && cursor.id == index.id
                                && (1..=*length as u64).contains(end)
                                && self.can_fuse_branch(instruction, &source.terminator)
                        }
                        _ => false,
                    }
                });
                all_bounded.then_some(head.id)
            })
            .collect()
    }

    pub(super) fn emit_index(&mut self, dest: &IrVar, arr: &IrOperand, idx: &IrOperand, bounded: bool) -> Result<()> {
        if self.emit_nested_index(dest, arr, idx) {
            return Ok(());
        }
        if self.emit_short_byte_array_index(dest, arr, idx) {
            return Ok(());
        }
        if self.emit_fixed_record_array_index(dest, arr, idx)? {
            return Ok(());
        }
        if self.emit_fixed_aggregate_index(dest, arr, idx) {
            return Ok(());
        }
        if self.emit_dynamic_molecule_vector_index(dest, arr, idx) {
            return Ok(());
        }
        if self.emit_stack_collection_index(dest, arr, idx) {
            return Ok(());
        }
        if self.emit_dynamic_index_access(dest, arr, idx, bounded) {
            return Ok(());
        }

        self.emit("# index access (unresolved)");
        self.emit("# cellscript abi: fail closed because element layout is not statically computable");
        self.emit_fail(CellScriptRuntimeError::TypeHashMismatch);
        Ok(())
    }

    fn emit_fixed_record_array_index(&mut self, dest: &IrVar, array: &IrOperand, index: &IrOperand) -> Result<bool> {
        let IrOperand::Var(array_var) = array else { return Ok(false) };
        let IrType::Array(_, count) = &array_var.ty else { return Ok(false) };
        let Some((width, bytes)) = self.fixed_record_array_layout(&array_var.ty) else { return Ok(false) };
        // validate_record_index proves the copied element ends before the
        // two scratch slots, even when this instruction only copies a local.
        self.reserve_runtime_scratch();
        if !matches!(self.expected_fixed_byte_source(array, bytes), Some(ExpectedFixedByteSource::PointerBytes { .. })) {
            return Err(CompileError::without_span("fixed record array requires materialized local storage"));
        }
        let output = *self
            .storage
            .fixed_byte_local_offsets
            .get(&dest.id)
            .ok_or_else(|| CompileError::without_span("fixed record array index has no result storage"))?;
        self.emit_stack_load("t4", self.scalar_slot_offset(array_var.id));
        self.emit_operand_to_register("t1", index);
        self.emit(format!("li t2, {count}"));
        let in_bounds = self.fresh_label("record_array_index_in_bounds");
        self.emit(format!("bltu t1, t2, {in_bounds}"));
        self.emit_process_failure(CellScriptRuntimeError::BoundsCheckFailed);
        self.emit_label(&in_bounds);
        self.emit(format!("li t2, {width}"));
        self.emit("mul t1, t1, t2");
        self.emit("add t4, t4, t1");
        // The local array buffer is eight-byte aligned. A word-sized stride
        // preserves that alignment for every index.
        if width.is_multiple_of(8) {
            for offset in (0..width).step_by(8) {
                self.emit_load(LoadOp::Double, "t0", "t4", offset);
                self.emit_stack_store("t0", output + offset);
            }
        } else {
            for byte in 0..width {
                self.emit_load(LoadOp::ByteUnsigned, "t0", "t4", byte);
                self.emit_stack_store_byte("t0", output + byte);
            }
        }
        self.emit_sp_addi("t0", output);
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        Ok(true)
    }

    fn emit_short_byte_array_index(&mut self, dest: &IrVar, arr: &IrOperand, idx: &IrOperand) -> bool {
        let width = match arr {
            IrOperand::Var(var) => match &var.ty {
                IrType::Array(inner, width) if **inner == IrType::U8 && (1..=8).contains(width) => *width,
                _ => return false,
            },
            IrOperand::Const(IrConst::Array(bytes))
                if (1..=8).contains(&bytes.len()) && bytes.iter().all(|byte| matches!(byte, IrConst::U8(_))) =>
            {
                bytes.len()
            }
            _ => return false,
        };
        // A local may hold packed bytes or a copied-buffer pointer. At higher
        // optimization levels the array may also be an immediate constant.
        let Some(source) = self.expected_fixed_byte_source(arr, width) else {
            self.emit_fail(CellScriptRuntimeError::FixedByteComparisonUnresolved);
            return true;
        };
        self.emit_prepare_fixed_byte_source(&source, width, "short byte-array index");
        if !self.emit_fixed_byte_source_pointer_or_const_to("t4", &source) {
            self.emit_fail(CellScriptRuntimeError::FixedByteComparisonUnresolved);
            return true;
        }
        self.emit_operand_to_register("t1", idx);
        self.emit(format!("li t2, {width}"));
        let valid = self.fresh_label("short_byte_index_valid");
        self.emit(format!("bltu t1, t2, {valid}"));
        self.emit_fail(CellScriptRuntimeError::BoundsCheckFailed);
        self.emit_label(&valid);
        self.emit("add t4, t4, t1");
        self.emit_load(LoadOp::ByteUnsigned, "t0", "t4", 0);
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        true
    }

    fn emit_fixed_aggregate_index(&mut self, dest: &IrVar, arr: &IrOperand, idx: &IrOperand) -> bool {
        let (IrOperand::Var(arr_var), Some(index)) = (arr, const_usize_operand(idx)) else {
            return false;
        };
        if !self.aggregate_pointer_sources.contains_key(&arr_var.id) {
            return false;
        }
        let IrType::Array(inner, len) = &arr_var.ty else {
            return false;
        };
        if index >= *len {
            return false;
        }
        let Some(element_width) = type_static_length(inner) else {
            return false;
        };
        let Some(total_width) = type_static_length(&arr_var.ty) else {
            return false;
        };
        let offset = index * element_width;
        self.emit(format!("# index access [{}]", index));
        self.emit(format!("# cellscript abi: fixed aggregate index element_offset={} element_size={}", offset, element_width));
        if let Some(size_offset) = self.fixed_byte_param_size_offsets.get(&arr_var.id).copied() {
            self.emit_loaded_schema_exact_size_check(size_offset, total_width, "fixed aggregate param");
            self.emit_loaded_schema_bounds_check(size_offset, offset + element_width, "fixed aggregate index");
        }
        self.emit_stack_load("t4", self.scalar_slot_offset(arr_var.id));
        if let Some(width) = fixed_scalar_width(inner, Some(element_width)) {
            self.emit_unaligned_scalar_load("t4", "t0", "t2", offset, width);
            if dest.ty == IrType::I32 {
                self.emit_sign_extend_i32("t0");
            }
        } else {
            self.emit_add_immediate("t0", "t4", offset);
        }
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        true
    }

    fn emit_dynamic_molecule_vector_index(&mut self, dest: &IrVar, arr: &IrOperand, idx: &IrOperand) -> bool {
        let IrOperand::Var(arr_var) = arr else {
            return false;
        };
        let Some(size_offset) = self
            .dynamic_value_size_offsets
            .get(&arr_var.id)
            .copied()
            .or_else(|| self.schema_pointer_size_offsets.get(&arr_var.id).copied())
        else {
            return false;
        };
        let Some(element_width) = molecule_vector_element_fixed_width(&arr_var.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes)
        else {
            return false;
        };

        self.emit("# index access");
        self.emit(format!(
            "# cellscript abi: dynamic Molecule vector index element_size={} size_offset={}",
            element_width, size_offset
        ));
        self.emit_loaded_schema_bounds_check(size_offset, 4, "dynamic Molecule vector index");
        self.emit_stack_load("t4", self.scalar_slot_offset(arr_var.id));
        self.emit_unaligned_scalar_load("t4", "t0", "t2", 0, 4);

        self.emit_stack_load("t3", size_offset);
        self.emit(format!("li t2, {}", element_width));
        self.emit("mul t5, t0, t2");
        self.emit_add_immediate("t5", "t5", 4);
        self.emit("sub t2, t3, t5");
        let size_ok = self.fresh_label("molecule_vector_index_size_ok");
        self.emit(format!("beqz t2, {}", size_ok));
        self.emit_fail(CellScriptRuntimeError::BoundsCheckFailed);
        self.emit_label(&size_ok);

        match idx {
            IrOperand::Var(v) => self.emit_stack_load("t1", self.scalar_slot_offset(v.id)),
            IrOperand::Const(IrConst::U8(n)) => self.emit(format!("li t1, {}", n)),
            IrOperand::Const(IrConst::U16(n)) => self.emit(format!("li t1, {}", n)),
            IrOperand::Const(IrConst::U32(n)) => self.emit(format!("li t1, {}", n)),
            IrOperand::Const(IrConst::U64(n)) => self.emit(format!("li t1, {}", n)),
            _ => self.emit("li t1, 0"),
        }

        let bounds_ok = self.fresh_label("molecule_vector_index_bounds_ok");
        self.emit("sltu t2, t1, t0");
        self.emit(format!("bnez t2, {}", bounds_ok));
        self.emit_fail(CellScriptRuntimeError::BoundsCheckFailed);
        self.emit_label(&bounds_ok);

        self.emit(format!("li t2, {}", element_width));
        self.emit("mul t1, t1, t2");
        self.emit_add_immediate("t1", "t1", 4);
        self.emit("add t4, t4, t1");
        if fixed_scalar_width(&dest.ty, Some(element_width)).is_some() {
            self.emit_unaligned_scalar_load("t4", "t0", "t2", 0, element_width.min(8));
            if dest.ty == IrType::I32 {
                self.emit_sign_extend_i32("t0");
            }
        } else {
            self.emit_add_immediate("t0", "t4", 0);
        }
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        true
    }

    /// Copy `width` bytes addressed by `src_reg` into the destination's
    /// dedicated fixed-byte local frame storage and leave that storage's
    /// address in `t0`. Collection reads must never expose the collection's
    /// own backing slots: a later push/set/remove would silently rewrite a
    /// value the source program already bound.
    fn emit_copy_fixed_bytes_to_local(&mut self, src_reg: &str, dest: &IrVar, width: usize) -> bool {
        let Some(dest_offset) = self.storage.fixed_byte_local_offsets.get(&dest.id).copied() else {
            return false;
        };
        for byte_index in 0..width {
            if byte_index <= 2047 {
                self.emit_load(LoadOp::ByteUnsigned, "t6", src_reg, byte_index);
            } else {
                self.emit_large_addi("t2", src_reg, byte_index as i64);
                self.emit_load(LoadOp::ByteUnsigned, "t6", "t2", 0);
            }
            self.emit_sp_addi("t2", dest_offset + byte_index);
            self.emit_store(StoreOp::Byte, "t6", "t2", 0);
        }
        self.emit_sp_addi("t0", dest_offset);
        true
    }

    fn emit_stack_collection_index(&mut self, dest: &IrVar, arr: &IrOperand, idx: &IrOperand) -> bool {
        let IrOperand::Var(arr_var) = arr else {
            return false;
        };
        if !self.stack_collection_vars.contains(&arr_var.id) {
            return false;
        }
        let Some(element_width) = molecule_vector_element_fixed_width(&arr_var.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes)
        else {
            return false;
        };
        let dest_scalar = fixed_scalar_width(&dest.ty, Some(element_width)).is_some();
        let dest_fixed_bytes = self.fixed_byte_like_width(&dest.ty).is_some_and(|width| width == element_width);
        if !dest_scalar && !dest_fixed_bytes {
            return false;
        }

        self.emit("# index access");
        self.emit(format!("# cellscript abi: stack collection index element_size={}", element_width));
        self.emit_stack_load("t4", self.scalar_slot_offset(arr_var.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit_operand_to_register("t1", idx);

        let bounds_ok = self.fresh_label("stack_collection_index_bounds_ok");
        self.emit("sltu t2, t1, t0");
        self.emit(format!("bnez t2, {}", bounds_ok));
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        self.emit_label(&bounds_ok);

        self.emit(format!("li t2, {}", element_width));
        self.emit("mul t1, t1, t2");
        self.emit("add t4, t4, t1");
        if dest_scalar {
            self.emit_unaligned_scalar_load("t4", "t0", "t2", 0, element_width);
            if dest.ty == IrType::I32 {
                self.emit_sign_extend_i32("t0");
            }
        } else {
            self.emit(format!("# cellscript abi: stack collection index snapshot fixed bytes size={}", element_width));
            if !self.emit_copy_fixed_bytes_to_local("t4", dest, element_width) {
                return false;
            }
        }
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        true
    }

    /// Dynamic index access: compute element offset from array type layout.
    /// Handles cases where the index is not a constant or the array is not in
    /// aggregate_pointer_sources, but the element size is still statically known.
    fn emit_dynamic_index_access(&mut self, dest: &IrVar, arr: &IrOperand, idx: &IrOperand, bounded: bool) -> bool {
        let IrOperand::Var(arr_var) = arr else {
            return false;
        };
        let IrType::Array(inner, len) = &arr_var.ty else {
            return false;
        };
        let Some(element_width) = type_static_length(inner) else {
            return false;
        };
        let Some(total_width) = type_static_length(&arr_var.ty) else {
            return false;
        };

        let size_offset = self.fixed_byte_param_size_offsets.get(&arr_var.id).copied();
        let bounded = bounded
            && size_offset.is_some_and(|size| {
                self.dominant_schema_exact_sizes.get(&size) != Some(&total_width)
                    && self.block_schema_exact_sizes.get(&size) != Some(&total_width)
            });
        if bounded {
            let marker = self.fresh_label("checked_array_range");
            self.emit_label(&marker);
        }
        self.emit("# index access");
        self.emit(format!("# cellscript abi: dynamic index element_size={}", element_width));

        // Bounds check: if we have a size offset, verify total data is large enough
        if let Some(size_offset) = size_offset {
            self.emit_loaded_schema_exact_size_check(size_offset, total_width, "dynamic index aggregate");
        }

        // Load array base pointer
        // Small parameters and ordinary aggregate locals contain packed bytes.
        // Field/index projections can instead retain addressed storage.
        if total_width <= 8
            && !self.aggregate_pointer_sources.contains_key(&arr_var.id)
            && !self.storage.fixed_byte_local_offsets.contains_key(&arr_var.id)
            && !self.schema_pointer_vars.contains(&arr_var.id)
            && !self.schema_field_value_sources.contains_key(&arr_var.id)
        {
            self.emit_sp_addi("t4", self.scalar_slot_offset(arr_var.id));
        } else {
            self.emit_stack_load("t4", self.scalar_slot_offset(arr_var.id));
        }

        if bounded {
            // Each admitted edge leaves the checked cursor in t0. The
            // retained extent gate and base load preserve that register.
            debug_assert_eq!(element_width, 16);
            self.emit("slli t1, t0, 4");
        } else {
            match idx {
                IrOperand::Var(v) => self.emit_stack_load("t1", self.scalar_slot_offset(v.id)),
                IrOperand::Const(IrConst::U8(n)) => self.emit(format!("li t1, {}", n)),
                IrOperand::Const(IrConst::U16(n)) => self.emit(format!("li t1, {}", n)),
                IrOperand::Const(IrConst::U32(n)) => self.emit(format!("li t1, {}", n)),
                IrOperand::Const(IrConst::U64(n)) => self.emit(format!("li t1, {}", n)),
                _ => self.emit("li t1, 0"),
            }
            // Indexes are unsigned, including when the high bit is set.
            let bounds_ok = self.fresh_label("idx_bounds_ok");
            self.emit(format!("li t2, {}", len));
            self.emit(format!("bltu t1, t2, {}", bounds_ok));
            self.emit_fail(CellScriptRuntimeError::BoundsCheckFailed);
            self.emit_label(&bounds_ok);

            match element_width {
                1 => {}
                width if width.is_power_of_two() => self.emit(format!("slli t1, t1, {}", width.trailing_zeros())),
                width => {
                    self.emit(format!("li t2, {}", width));
                    self.emit("mul t1, t1, t2");
                }
            }
        }

        if fixed_scalar_width(inner, Some(element_width)).is_some() {
            // Scalar element: load from base + offset
            self.emit("add t4, t4, t1");
            self.emit_unaligned_scalar_load("t4", "t0", "t2", 0, element_width.min(8));
            if dest.ty == IrType::I32 {
                self.emit_sign_extend_i32("t0");
            }
        } else {
            // Pointer-sized element: compute base + offset
            self.emit("add t0, t4, t1");
        }
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        true
    }

    pub(super) fn emit_length(&mut self, dest: &IrVar, operand: &IrOperand) -> Result<()> {
        self.emit("# length");
        if self.emit_nested_length_result(dest, operand) {
            return Ok(());
        }
        if let Some(static_len) = self.static_length(operand) {
            self.emit(format!("li t0, {}", static_len));
        } else if self.emit_stack_collection_length(operand) || self.emit_dynamic_molecule_vector_length(operand) {
        } else if matches!(operand, IrOperand::Var(var) if matches!(&var.ty, IrType::Vector(Some(_)))) {
            // A dynamic-element vector requires a checked DynVec decoder.
            // Its encoded byte length is never its element cardinality.
            self.emit("# cellscript abi: vector cardinality has no admitted codec; fail closed");
            self.emit_fail(CellScriptRuntimeError::CollectionRuntimeUnsupported);
            return Ok(());
        } else if let Some(size_offset) = self.dynamic_length_from_size_offset(operand) {
            // For schema-backed or fixed-byte params, the actual size word is already
            // stored at the size offset; load it directly.
            self.emit(format!("# cellscript abi: dynamic length from size word at offset={}", size_offset));
            self.emit_stack_load("t0", size_offset);
        } else {
            self.emit("# cellscript abi: fail closed because dynamic length is not available");
            self.emit_fail(CellScriptRuntimeError::CollectionRuntimeUnsupported);
            return Ok(());
        }
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        Ok(())
    }

    fn emit_stack_collection_length(&mut self, operand: &IrOperand) -> bool {
        let IrOperand::Var(var) = operand else {
            return false;
        };
        if !self.stack_collection_vars.contains(&var.id) {
            return false;
        }
        self.emit("# cellscript abi: stack collection length");
        self.emit_stack_load("t4", self.scalar_slot_offset(var.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        true
    }

    fn emit_dynamic_molecule_vector_length(&mut self, operand: &IrOperand) -> bool {
        let IrOperand::Var(var) = operand else {
            return false;
        };
        let Some(size_offset) =
            self.dynamic_value_size_offsets.get(&var.id).copied().or_else(|| self.schema_pointer_size_offsets.get(&var.id).copied())
        else {
            return false;
        };
        let Some(element_width) = molecule_vector_element_fixed_width(&var.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes) else {
            return false;
        };

        self.emit(format!(
            "# cellscript abi: dynamic Molecule vector length element_size={} size_offset={}",
            element_width, size_offset
        ));
        self.emit_loaded_schema_bounds_check(size_offset, 4, "dynamic Molecule vector length");
        self.emit_stack_load("t4", self.scalar_slot_offset(var.id));
        self.emit_unaligned_scalar_load("t4", "t0", "t2", 0, 4);

        self.emit_stack_load("t1", size_offset);
        self.emit(format!("li t2, {}", element_width));
        self.emit("mul t3, t0, t2");
        self.emit_add_immediate("t3", "t3", 4);
        self.emit("sub t2, t1, t3");
        let size_ok = self.fresh_label("molecule_vector_size_ok");
        self.emit(format!("beqz t2, {}", size_ok));
        self.emit_fail(CellScriptRuntimeError::BoundsCheckFailed);
        self.emit_label(&size_ok);
        true
    }

    /// Try to obtain the size offset for a dynamically-sized operand.
    pub(super) fn dynamic_length_from_size_offset(&self, operand: &IrOperand) -> Option<usize> {
        let IrOperand::Var(var) = operand else {
            return None;
        };
        // Check schema pointer size offsets (named-type params, consumed inputs, read_refs)
        if let Some(size_offset) = self.schema_pointer_size_offsets.get(&var.id).copied() {
            return Some(size_offset);
        }
        // Check fixed-byte param size offsets
        if let Some(size_offset) = self.fixed_byte_param_size_offsets.get(&var.id).copied() {
            return Some(size_offset);
        }
        // Check cell buffer size offsets (consumed inputs, read_refs, type_hash)
        if let Some(size_offset) = self.cell_buffer_size_offsets.get(&var.id).copied() {
            return Some(size_offset);
        }
        None
    }

    pub(super) fn emit_type_hash(&mut self, dest: &IrVar, operand: &IrOperand) -> Result<()> {
        if let Some((source, output_index)) = self.output_type_hash_sources.get(&dest.id).copied() {
            let Some(size_offset) = self.cell_buffer_size_offsets.get(&dest.id).copied() else {
                return Ok(());
            };
            let Some(buffer_offset) = self.cell_buffer_offsets.get(&dest.id).copied() else {
                return Ok(());
            };
            self.emit("# type_hash");
            self.emit_operand_comment("type_hash source", operand);
            self.emit_load_cell_by_field_syscall_to_offsets(
                "output_type_hash",
                source,
                output_index,
                CKB_CELL_FIELD_TYPE_HASH,
                size_offset,
                buffer_offset,
                32,
            );
            self.emit_return_on_syscall_error(CellScriptRuntimeError::SyscallFailed);
            self.emit_loaded_schema_exact_size_check(size_offset, 32, "output type hash");
            self.emit_sp_addi("t0", buffer_offset);
            self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
            return Ok(());
        }
        if self.emit_runtime_type_hash(dest, operand) {
            return Ok(());
        }
        if let Some(param_id) = self.param_type_hash_sources.get(&dest.id).copied() {
            let Some(pointer_offset) = self.param_type_hash_pointer_offsets.get(&param_id).copied() else {
                return Ok(());
            };
            let Some(size_offset) = self.param_type_hash_size_offsets.get(&param_id).copied() else {
                return Ok(());
            };
            self.emit("# type_hash");
            self.emit_operand_comment("type_hash source", operand);
            self.emit_loaded_schema_exact_size_check(size_offset, 32, "param type hash");
            self.emit_stack_load("t0", pointer_offset);
            self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
            return Ok(());
        }

        self.emit("# type_hash (unresolved)");
        self.emit("# cellscript abi: fail closed because type_hash source cell cannot be determined");
        self.emit_fail(CellScriptRuntimeError::NumericOrDiscriminantInvalid);
        Ok(())
    }

    /// Runtime type_hash: try to load the type hash from a cell identified by the operand's
    /// association with a consumed input, created output, or read_ref cell dep.
    fn emit_runtime_type_hash(&mut self, dest: &IrVar, operand: &IrOperand) -> bool {
        let Some((source, index)) = self.operand_cell_location(operand) else {
            return false;
        };

        let size_offset = self.cell_buffer_size_offsets.get(&dest.id).copied().unwrap_or_else(|| self.runtime_scratch_size_offset());
        let buffer_offset = self.cell_buffer_offsets.get(&dest.id).copied().unwrap_or_else(|| self.runtime_scratch_buffer_offset());

        self.emit("# type_hash");
        self.emit_operand_comment("type_hash source", operand);
        self.emit_load_cell_by_field_syscall_to_offsets(
            "runtime_type_hash",
            source,
            index,
            CKB_CELL_FIELD_TYPE_HASH,
            size_offset,
            buffer_offset,
            32,
        );
        self.emit_return_on_syscall_error(CellScriptRuntimeError::SyscallFailed);
        self.emit_loaded_schema_exact_size_check(size_offset, 32, "runtime type hash");
        self.emit_sp_addi("t0", buffer_offset);
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        true
    }

    pub(super) fn emit_collection_new(&mut self, dest: &IrVar, ty: &IrType, capacity: Option<&IrOperand>) -> Result<()> {
        // Stack-allocated collection: the stack slot stores a pointer to the
        // collection buffer area, with the length word immediately before the buffer.
        // Layout: [length: u64][buffer: RUNTIME_COLLECTION_BUFFER_SIZE bytes]
        // We allocate space in the stack frame and initialize length to 0.
        let collection_slot_size = 8 + RUNTIME_COLLECTION_BUFFER_SIZE;
        let length_offset = self.storage.collection_region_start + collection_slot_size * self.storage.next_collection_slot;
        let buffer_offset = length_offset + 8;

        self.emit(format!("# collection new {}", ty.source_text()));
        self.emit(format!(
            "# cellscript abi: stack collection buffer_offset={} max_size={}",
            buffer_offset, RUNTIME_COLLECTION_BUFFER_SIZE
        ));
        if let Some(capacity) = capacity {
            self.emit("# cellscript abi: stack collection with_capacity uses fixed backing buffer");
            self.emit_operand_comment("capacity", capacity);
        }

        // Initialize length to 0
        self.emit_stack_store("zero", length_offset);
        self.emit_sp_addi("t0", buffer_offset);
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        self.empty_molecule_vector_vars.insert(dest.id);
        self.stack_collection_vars.insert(dest.id);
        self.storage.next_collection_slot += 1;
        Ok(())
    }

    pub(super) fn emit_collection_capacity(&mut self, dest: &IrVar, collection: &IrOperand) -> Result<()> {
        self.emit("# collection capacity");
        self.emit_operand_comment("collection", collection);
        if self.emit_stack_collection_capacity(dest, collection) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection capacity is not available for this collection");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_capacity(&mut self, dest: &IrVar, collection: &IrOperand) -> bool {
        if dest.ty != IrType::U64 {
            return false;
        }
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        let Some(element_width) = molecule_vector_element_fixed_width(&collection.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes)
        else {
            return false;
        };
        if element_width == 0 {
            return false;
        }

        self.emit(format!("# cellscript abi: stack collection capacity element_size={}", element_width));
        self.emit(format!("li t0, {}", RUNTIME_COLLECTION_BUFFER_SIZE / element_width));
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        true
    }

    pub(super) fn emit_collection_push(&mut self, collection: &IrOperand, value: &IrOperand) -> Result<()> {
        self.emit("# collection push");
        self.emit_operand_comment("collection", collection);
        self.emit_operand_comment("value", value);
        if matches!(value, IrOperand::Var(var) if self.verified_collection_push_values.contains(&var.id)) {
            self.emit("# cellscript abi: collection push is covered by mutate append verifier");
            return Ok(());
        }
        if matches!(collection, IrOperand::Var(var) if self.verified_collection_construction_vectors.contains(&var.id)) {
            self.emit("# cellscript abi: collection push is covered by create-output vector verifier");
            return Ok(());
        }
        if self.emit_stack_collection_push(collection, value) {
            return Ok(());
        }
        // In the verifier context, collection push is used for building output data.
        // The verifier doesn't need to actually build the data; it needs to verify
        // that the output cell data matches expectations. The collection operations
        // in the verifier body are vestigial from the source-level specification.
        // For now, emit a fail-closed trap because runtime collection mutation is not
        // needed in the verifier path – the prelude already verified the output.
        self.emit("# cellscript abi: collection push is not needed for verifier execution");
        self.emit("# cellscript abi: if this path is reached, the source program uses dynamic collections");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_scalar_push(&mut self, collection: &IrVar, value: &IrOperand, width: usize) -> bool {
        let Some(failure) = self.shared_failure_label(CellScriptRuntimeError::CollectionBoundsInvalid) else { return false };
        let store = match width {
            1 => StoreOp::Byte,
            2 => StoreOp::Half,
            4 => StoreOp::Word,
            8 => StoreOp::Double,
            _ => return false,
        };
        // Load the value before the pointer so large offsets can use scratch.
        // t4 owns the start, t0 the count and t1 the new scalar.
        self.emit_operand_to_register("t1", value);
        self.emit_stack_load_with_avoid("t4", self.scalar_slot_offset(collection.id), &["t1"]);
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        if width == 1 {
            self.emit("add t5, t4, t0");
        } else {
            // Check the count before scaling to exclude wrapped offsets.
            self.emit(format!("li t3, {}", RUNTIME_COLLECTION_BUFFER_SIZE / width));
            self.emit(format!("bgeu t0, t3, {failure}"));
            self.emit(format!("slli t2, t0, {}", width.trailing_zeros()));
            self.emit("add t5, t4, t2");
        }
        // The checker can prove the entire write interval even when a
        // loop join has erased its knowledge of the current length.
        self.emit_add_immediate("t3", "t4", (RUNTIME_COLLECTION_BUFFER_SIZE - width) as i64);
        self.emit(format!("bltu t5, t4, {failure}"));
        self.emit(format!("bltu t3, t5, {failure}"));
        self.emit_store(store, "t1", "t5", 0);
        self.emit_add_immediate("t0", "t0", 1);
        self.emit_store(StoreOp::Double, "t0", "t4", -8);
        true
    }

    fn emit_stack_collection_push(&mut self, collection: &IrOperand, value: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        let Some(width) = self.constructed_byte_vector_part_width(value) else {
            return false;
        };
        if width > RUNTIME_COLLECTION_BUFFER_SIZE {
            return false;
        }

        self.emit(format!("# cellscript abi: stack collection push element_size={}", width));
        if self.collection_length_may_merge && fixed_scalar_operand_width(value) == Some(width) {
            return self.emit_stack_scalar_push(collection, value, width);
        }
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit(format!("li t1, {}", width));
        self.emit("mul t2, t0, t1");
        self.emit(format!("li t3, {}", RUNTIME_COLLECTION_BUFFER_SIZE));
        self.emit("sub t5, t3, t2");
        self.emit("sltu t5, t5, t1");
        let capacity_ok = self.fresh_label("stack_collection_push_capacity_ok");
        self.emit(format!("beqz t5, {}", capacity_ok));
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        self.emit_label(&capacity_ok);

        self.emit("add t5, t4, t2");
        if width <= 8 && fixed_scalar_operand_width(value).is_some() {
            self.emit_operand_to_register("t1", value);
            match width {
                1 => self.emit_store(StoreOp::Byte, "t1", "t5", 0),
                2 => self.emit_store(StoreOp::Half, "t1", "t5", 0),
                4 => self.emit_store(StoreOp::Word, "t1", "t5", 0),
                8 => self.emit_store(StoreOp::Double, "t1", "t5", 0),
                _ => return false,
            }
        } else {
            let Some(source) = self.expected_fixed_byte_source(value, width) else {
                return false;
            };
            self.emit_prepare_fixed_byte_source(&source, width, "stack collection push");
            self.emit(format!("# cellscript abi: stack collection copy fixed bytes size={}", width));
            for byte_index in 0..width {
                self.emit_fixed_byte_source_byte_to("t1", "t6", &source, byte_index);
                self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
                self.emit_load(LoadOp::Double, "t0", "t4", -8);
                self.emit(format!("li t2, {}", width));
                self.emit("mul t2, t0, t2");
                self.emit("add t4, t4, t2");
                if byte_index <= 2047 {
                    self.emit_store(StoreOp::Byte, "t1", "t4", byte_index);
                } else {
                    self.emit_large_addi("t0", "t4", byte_index as i64);
                    self.emit_store(StoreOp::Byte, "t1", "t0", 0);
                }
            }
        }
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit_add_immediate("t0", "t0", 1);
        self.emit_store(StoreOp::Double, "t0", "t4", -8);
        true
    }

    pub(super) fn emit_collection_extend(&mut self, collection: &IrOperand, slice: &IrOperand) -> Result<()> {
        self.emit("# collection extend_from_slice");
        self.emit_operand_comment("collection", collection);
        self.emit_operand_comment("slice", slice);
        if matches!(collection, IrOperand::Var(var) if self.verified_collection_construction_vectors.contains(&var.id)) {
            self.emit("# cellscript abi: collection extend is covered by create-output vector verifier");
            return Ok(());
        }
        if self.emit_stack_collection_extend(collection, slice) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection extend is not needed for verifier execution");
        self.emit("# cellscript abi: if this path is reached, the source program uses dynamic collections");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_extend(&mut self, collection: &IrOperand, slice: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        let Some(width) = (match slice {
            IrOperand::Var(var) => self.fixed_byte_like_width(&var.ty),
            IrOperand::Const(value) => fixed_byte_const_bytes(value).map(|bytes| bytes.len()),
        }) else {
            return false;
        };
        let element_width =
            molecule_vector_element_fixed_width(&collection.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes).unwrap_or(1);
        if element_width == 0 || width % element_width != 0 {
            return false;
        }
        let element_count = width / element_width;
        if width > RUNTIME_COLLECTION_BUFFER_SIZE {
            return false;
        }
        let Some(source) = self.expected_fixed_byte_source(slice, width) else {
            return false;
        };

        self.emit(format!(
            "# cellscript abi: stack collection extend bytes={} elements={} element_size={}",
            width, element_count, element_width
        ));
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit(format!("li t1, {}", element_width));
        self.emit("mul t2, t0, t1");
        self.emit(format!("li t3, {}", RUNTIME_COLLECTION_BUFFER_SIZE));
        self.emit("sub t5, t3, t2");
        self.emit(format!("li t1, {}", width));
        self.emit("sltu t5, t5, t1");
        let capacity_ok = self.fresh_label("stack_collection_extend_capacity_ok");
        self.emit(format!("beqz t5, {}", capacity_ok));
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        self.emit_label(&capacity_ok);

        self.emit_prepare_fixed_byte_source(&source, width, "stack collection extend");
        self.emit(format!("# cellscript abi: stack collection extend copy fixed bytes size={}", width));
        if width >= 8
            && element_width == 1
            && let Some(failure) = self.shared_failure_label(CellScriptRuntimeError::CollectionBoundsInvalid)
            && self.emit_fixed_byte_source_pointer_or_const_to("t3", &source)
        {
            // t3 addresses the validated fixed input. Keep it live across
            // large-frame pointer loads. t4 and t0 retain base and old length
            // until every byte is copied, t2 advances through the append area.
            self.emit_stack_load_with_avoid("t4", self.scalar_slot_offset(collection.id), &["t3"]);
            self.emit_load(LoadOp::Double, "t0", "t4", -8);
            self.emit("add t2, t4, t0");
            self.emit(format!("li t1, {}", width));
            // The caller may have built a dynamic prefix in a loop. The
            // length check covers the complete append. Keep an independent
            // address interval in t4..=t6 for each store at the loop join.
            self.emit_add_immediate("t6", "t4", (RUNTIME_COLLECTION_BUFFER_SIZE - 1) as i64);
            let copy = self.fresh_label("stack_collection_extend_bytes");
            self.emit_label(&copy);
            self.emit_load(LoadOp::ByteUnsigned, "t5", "t3", 0);
            self.emit(format!("bltu t2, t4, {failure}"));
            self.emit(format!("bltu t6, t2, {failure}"));
            self.emit_store(StoreOp::Byte, "t5", "t2", 0);
            self.emit_add_immediate("t3", "t3", 1);
            self.emit_add_immediate("t2", "t2", 1);
            self.emit_add_immediate("t1", "t1", -1);
            self.emit(format!("bnez t1, {}", copy));
            self.emit_add_immediate("t0", "t0", width as i64);
            self.emit_store(StoreOp::Double, "t0", "t4", -8);
            return true;
        }
        for byte_index in 0..width {
            self.emit_fixed_byte_source_byte_to("t1", "t6", &source, byte_index);
            self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
            self.emit_load(LoadOp::Double, "t0", "t4", -8);
            self.emit(format!("li t2, {}", element_width));
            self.emit("mul t2, t0, t2");
            self.emit("add t4, t4, t2");
            if byte_index <= 2047 {
                self.emit_store(StoreOp::Byte, "t1", "t4", byte_index);
            } else {
                self.emit_large_addi("t0", "t4", byte_index as i64);
                self.emit_store(StoreOp::Byte, "t1", "t0", 0);
            }
        }
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit_large_addi("t0", "t0", element_count as i64);
        self.emit_store(StoreOp::Double, "t0", "t4", -8);
        true
    }

    pub(super) fn emit_collection_clear(&mut self, collection: &IrOperand) -> Result<()> {
        self.emit("# collection clear");
        self.emit_operand_comment("collection", collection);
        if matches!(collection, IrOperand::Var(var) if self.verified_collection_construction_vectors.contains(&var.id)) {
            self.emit("# cellscript abi: collection clear is covered by create-output vector verifier");
            return Ok(());
        }
        if self.emit_stack_collection_clear(collection) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection clear is not needed for verifier execution");
        self.emit("# cellscript abi: if this path is reached, the source program uses dynamic collections");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_clear(&mut self, collection: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        self.emit("# cellscript abi: stack collection clear");
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_store(StoreOp::Double, "zero", "t4", -8);
        true
    }

    pub(super) fn emit_collection_reverse(&mut self, collection: &IrOperand) -> Result<()> {
        self.emit("# collection reverse");
        self.emit_operand_comment("collection", collection);
        if self.emit_stack_collection_reverse(collection) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection reverse is not available for this collection");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_reverse(&mut self, collection: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        let Some(element_width) = molecule_vector_element_fixed_width(&collection.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes)
        else {
            return false;
        };
        if element_width == 0 || element_width > RUNTIME_COLLECTION_BUFFER_SIZE {
            return false;
        }

        self.emit(format!("# cellscript abi: stack collection reverse element_size={}", element_width));
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        let done_label = self.fresh_label("stack_collection_reverse_done");
        self.emit("li t1, 2");
        self.emit("sltu t2, t0, t1");
        self.emit(format!("bnez t2, {}", done_label));

        let left_offset = self.runtime_expr_temp_offset(0);
        let right_offset = self.runtime_expr_temp_offset(1);
        self.emit_stack_store("zero", left_offset);
        self.emit_add_immediate("t0", "t0", -1);
        self.emit_stack_store("t0", right_offset);

        let loop_label = self.fresh_label("stack_collection_reverse_loop");
        self.emit_label(&loop_label);
        self.emit_stack_load("t0", left_offset);
        self.emit_stack_load("t1", right_offset);
        self.emit("sltu t2, t0, t1");
        self.emit(format!("beqz t2, {}", done_label));

        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit(format!("li t3, {}", element_width));
        self.emit("mul t5, t0, t3");
        self.emit("add t5, t4, t5");
        self.emit("mul t6, t1, t3");
        self.emit("add t6, t4, t6");
        self.emit(format!("# cellscript abi: stack collection reverse swap element_size={}", element_width));
        for byte_index in 0..element_width {
            if byte_index <= 2047 {
                self.emit_load(LoadOp::ByteUnsigned, "t0", "t5", byte_index);
                self.emit_load(LoadOp::ByteUnsigned, "t1", "t6", byte_index);
                self.emit_store(StoreOp::Byte, "t1", "t5", byte_index);
                self.emit_store(StoreOp::Byte, "t0", "t6", byte_index);
            } else {
                self.emit_large_addi("t2", "t5", byte_index as i64);
                self.emit_large_addi("t3", "t6", byte_index as i64);
                self.emit_load(LoadOp::ByteUnsigned, "t0", "t2", 0);
                self.emit_load(LoadOp::ByteUnsigned, "t1", "t3", 0);
                self.emit_store(StoreOp::Byte, "t1", "t2", 0);
                self.emit_store(StoreOp::Byte, "t0", "t3", 0);
            }
        }
        self.emit_stack_load("t0", left_offset);
        self.emit_add_immediate("t0", "t0", 1);
        self.emit_stack_store("t0", left_offset);
        self.emit_stack_load("t1", right_offset);
        self.emit_add_immediate("t1", "t1", -1);
        self.emit_stack_store("t1", right_offset);
        self.emit(format!("j {}", loop_label));
        self.emit_label(&done_label);
        true
    }

    pub(super) fn emit_collection_truncate(&mut self, collection: &IrOperand, len: &IrOperand) -> Result<()> {
        self.emit("# collection truncate");
        self.emit_operand_comment("collection", collection);
        self.emit_operand_comment("len", len);
        if self.emit_stack_collection_truncate(collection, len) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection truncate is not available for this collection");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_truncate(&mut self, collection: &IrOperand, len: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }

        self.emit("# cellscript abi: stack collection truncate");
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit_operand_to_register("t1", len);
        let done_label = self.fresh_label("stack_collection_truncate_done");
        self.emit("sltu t2, t0, t1");
        self.emit(format!("bnez t2, {}", done_label));
        self.emit_store(StoreOp::Double, "t1", "t4", -8);
        self.emit_label(&done_label);
        true
    }

    pub(super) fn emit_collection_swap(&mut self, collection: &IrOperand, left: &IrOperand, right: &IrOperand) -> Result<()> {
        self.emit("# collection swap");
        self.emit_operand_comment("collection", collection);
        self.emit_operand_comment("left", left);
        self.emit_operand_comment("right", right);
        if self.emit_stack_collection_swap(collection, left, right) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection swap is not available for this collection");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_swap(&mut self, collection: &IrOperand, left: &IrOperand, right: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        let Some(element_width) = molecule_vector_element_fixed_width(&collection.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes)
        else {
            return false;
        };
        if element_width == 0 || element_width > RUNTIME_COLLECTION_BUFFER_SIZE {
            return false;
        }

        self.emit(format!("# cellscript abi: stack collection swap element_size={}", element_width));
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit_operand_to_register("t1", left);
        self.emit_operand_to_register("t2", right);

        let left_ok = self.fresh_label("stack_collection_swap_left_ok");
        self.emit("sltu t3, t1, t0");
        self.emit(format!("bnez t3, {}", left_ok));
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        self.emit_label(&left_ok);

        let right_ok = self.fresh_label("stack_collection_swap_right_ok");
        self.emit("sltu t3, t2, t0");
        self.emit(format!("bnez t3, {}", right_ok));
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        self.emit_label(&right_ok);

        self.emit(format!("li t3, {}", element_width));
        self.emit("mul t5, t1, t3");
        self.emit("add t5, t4, t5");
        self.emit("mul t6, t2, t3");
        self.emit("add t6, t4, t6");
        self.emit(format!("# cellscript abi: stack collection swap bytes element_size={}", element_width));
        for byte_index in 0..element_width {
            if byte_index <= 2047 {
                self.emit_load(LoadOp::ByteUnsigned, "t0", "t5", byte_index);
                self.emit_load(LoadOp::ByteUnsigned, "t1", "t6", byte_index);
                self.emit_store(StoreOp::Byte, "t1", "t5", byte_index);
                self.emit_store(StoreOp::Byte, "t0", "t6", byte_index);
            } else {
                self.emit_large_addi("t2", "t5", byte_index as i64);
                self.emit_large_addi("t3", "t6", byte_index as i64);
                self.emit_load(LoadOp::ByteUnsigned, "t0", "t2", 0);
                self.emit_load(LoadOp::ByteUnsigned, "t1", "t3", 0);
                self.emit_store(StoreOp::Byte, "t1", "t2", 0);
                self.emit_store(StoreOp::Byte, "t0", "t3", 0);
            }
        }
        true
    }

    pub(super) fn emit_collection_contains(&mut self, dest: &IrVar, collection: &IrOperand, value: &IrOperand) -> Result<()> {
        self.emit("# collection contains");
        self.emit_operand_comment("collection", collection);
        self.emit_operand_comment("value", value);
        if self.emit_stack_collection_contains(dest, collection, value) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection contains is not available for this collection");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_contains(&mut self, dest: &IrVar, collection: &IrOperand, value: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        let Some(value_width) = self.constructed_byte_vector_part_width(value) else {
            return false;
        };
        let element_width =
            molecule_vector_element_fixed_width(&collection.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes).unwrap_or(value_width);
        if element_width == 0 || element_width != value_width {
            return false;
        }

        self.emit(format!("# cellscript abi: stack collection contains element_size={}", element_width));
        let index_offset = self.runtime_expr_temp_offset(0);
        self.emit_stack_store("zero", index_offset);
        self.emit_stack_store("zero", self.scalar_slot_offset(dest.id));
        let loop_label = self.fresh_label("stack_collection_contains_loop");
        let next_label = self.fresh_label("stack_collection_contains_next");
        let found_label = self.fresh_label("stack_collection_contains_found");
        let done_label = self.fresh_label("stack_collection_contains_done");
        self.emit_label(&loop_label);
        self.emit_stack_load("t1", index_offset);
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t2", "t4", -8);
        self.emit(format!("beq t1, t2, {}", done_label));

        if element_width <= 8 && fixed_scalar_operand_width(value).is_some() {
            // Only scalar variables and unsigned literals take this path.
            let value_ty = match value {
                IrOperand::Var(var) => var.ty.clone(),
                _ => IrType::Unit,
            };
            self.emit(format!("li t2, {}", element_width));
            self.emit("mul t3, t1, t2");
            self.emit("add t4, t4, t3");
            self.emit_typed_scalar_load("t4", "t0", "t2", 0, element_width, &value_ty);
            self.emit_operand_to_register("t5", value);
            self.emit("sub t6, t0, t5");
            self.emit(format!("beqz t6, {}", found_label));
        } else {
            let Some(source) = self.expected_fixed_byte_source(value, element_width) else {
                return false;
            };
            self.emit_prepare_fixed_byte_source(&source, element_width, "stack collection contains");
            // Reading the needle byte may run a dynamic table bounds check that
            // replaces every scratch register; the element byte waits in a slot.
            let Some(element_byte_offset) = self.checked_runtime_expr_temp_offset(1) else {
                return false;
            };
            for byte_index in 0..element_width {
                self.emit_stack_load("t1", index_offset);
                self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
                self.emit(format!("li t2, {}", element_width));
                self.emit("mul t3, t1, t2");
                self.emit("add t4, t4, t3");
                if byte_index <= 2047 {
                    self.emit_load(LoadOp::ByteUnsigned, "t0", "t4", byte_index);
                } else {
                    self.emit_large_addi("t2", "t4", byte_index as i64);
                    self.emit_load(LoadOp::ByteUnsigned, "t0", "t2", 0);
                }
                self.emit_stack_store("t0", element_byte_offset);
                self.emit_fixed_byte_source_byte_to("t5", "t6", &source, byte_index);
                self.emit_stack_load_with_avoid("t0", element_byte_offset, &["t5"]);
                self.emit("sub t0, t0, t5");
                self.emit(format!("bnez t0, {}", next_label));
            }
            self.emit(format!("j {}", found_label));
        }

        self.emit_label(&next_label);
        self.emit_stack_load("t1", index_offset);
        self.emit_add_immediate("t1", "t1", 1);
        self.emit_stack_store("t1", index_offset);
        self.emit(format!("j {}", loop_label));
        self.emit_label(&found_label);
        self.emit("li t0, 1");
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        self.emit_label(&done_label);
        true
    }

    pub(super) fn emit_collection_remove(&mut self, dest: &IrVar, collection: &IrOperand, index: &IrOperand) -> Result<()> {
        self.emit("# collection remove");
        self.emit_operand_comment("collection", collection);
        self.emit_operand_comment("index", index);
        if self.emit_stack_collection_remove(dest, collection, index) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection remove is not available for this collection");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_remove(&mut self, dest: &IrVar, collection: &IrOperand, index: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        let Some(element_width) = molecule_vector_element_fixed_width(&collection.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes)
        else {
            return false;
        };
        let dest_scalar = fixed_scalar_width(&dest.ty, Some(element_width)).is_some();
        let dest_fixed_bytes = self.fixed_byte_like_width(&dest.ty).is_some_and(|width| width == element_width);
        if !dest_scalar && !dest_fixed_bytes {
            return false;
        }
        let Some(index_offset) = self.checked_runtime_expr_temp_offset(0) else {
            return false;
        };

        self.emit(format!("# cellscript abi: stack collection remove element_size={}", element_width));
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit_operand_to_register("t1", index);

        let bounds_ok = self.fresh_label("stack_collection_remove_bounds_ok");
        self.emit("sltu t2, t1, t0");
        self.emit(format!("bnez t2, {}", bounds_ok));
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        self.emit_label(&bounds_ok);

        self.emit(format!("li t2, {}", element_width));
        self.emit("mul t3, t1, t2");
        self.emit("add t5, t4, t3");
        if dest_scalar {
            self.emit_typed_scalar_load("t5", "t6", "t2", 0, element_width, &dest.ty);
            self.emit_stack_store("t6", self.scalar_slot_offset(dest.id));
        } else {
            self.emit(format!("# cellscript abi: stack collection remove snapshot fixed bytes size={}", element_width));
            if !self.emit_copy_fixed_bytes_to_local("t5", dest, element_width) {
                return false;
            }
            self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        }

        self.emit_stack_store("t1", index_offset);
        let shift_loop = self.fresh_label("stack_collection_remove_shift_loop");
        let shift_done = self.fresh_label("stack_collection_remove_shift_done");
        self.emit(format!("# cellscript abi: stack collection remove shift element_size={}", element_width));
        self.emit_label(&shift_loop);
        self.emit_stack_load("t1", index_offset);
        self.emit_add_immediate("t2", "t1", 1);
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit("sltu t3, t2, t0");
        self.emit(format!("beqz t3, {}", shift_done));
        self.emit(format!("li t3, {}", element_width));
        self.emit("mul t5, t1, t3");
        self.emit("add t5, t4, t5");
        self.emit("mul t6, t2, t3");
        self.emit("add t6, t4, t6");
        for byte_index in 0..element_width {
            if byte_index <= 2047 {
                self.emit_load(LoadOp::ByteUnsigned, "t0", "t6", byte_index);
                self.emit_store(StoreOp::Byte, "t0", "t5", byte_index);
            } else {
                self.emit_large_addi("t0", "t6", byte_index as i64);
                self.emit_load(LoadOp::ByteUnsigned, "t0", "t0", 0);
                self.emit_large_addi("t2", "t5", byte_index as i64);
                self.emit_store(StoreOp::Byte, "t0", "t2", 0);
            }
        }
        self.emit_stack_load("t1", index_offset);
        self.emit_add_immediate("t1", "t1", 1);
        self.emit_stack_store("t1", index_offset);
        self.emit(format!("j {}", shift_loop));
        self.emit_label(&shift_done);
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit_add_immediate("t0", "t0", -1);
        self.emit_store(StoreOp::Double, "t0", "t4", -8);
        true
    }

    pub(super) fn emit_collection_pop(&mut self, dest: &IrVar, collection: &IrOperand) -> Result<()> {
        self.emit("# collection pop");
        self.emit_operand_comment("collection", collection);
        if self.emit_stack_collection_pop(dest, collection) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection pop is not available for this collection");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_pop(&mut self, dest: &IrVar, collection: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        let Some(element_width) = molecule_vector_element_fixed_width(&collection.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes)
        else {
            return false;
        };
        let dest_scalar = fixed_scalar_width(&dest.ty, Some(element_width)).is_some();
        let dest_fixed_bytes = self.fixed_byte_like_width(&dest.ty).is_some_and(|width| width == element_width);
        if !dest_scalar && !dest_fixed_bytes {
            return false;
        }

        self.emit(format!("# cellscript abi: stack collection pop element_size={}", element_width));
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        let bounds_ok = self.fresh_label("stack_collection_pop_bounds_ok");
        self.emit(format!("bnez t0, {}", bounds_ok));
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        self.emit_label(&bounds_ok);

        self.emit_add_immediate("t1", "t0", -1);
        self.emit(format!("li t2, {}", element_width));
        self.emit("mul t3, t1, t2");
        self.emit("add t5, t4, t3");
        if dest_scalar {
            self.emit_typed_scalar_load("t5", "t6", "t2", 0, element_width, &dest.ty);
            self.emit_stack_store("t6", self.scalar_slot_offset(dest.id));
        } else {
            self.emit(format!("# cellscript abi: stack collection pop snapshot fixed bytes size={}", element_width));
            if !self.emit_copy_fixed_bytes_to_local("t5", dest, element_width) {
                return false;
            }
            self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        }
        self.emit_store(StoreOp::Double, "t1", "t4", -8);
        true
    }

    pub(super) fn emit_collection_insert(&mut self, collection: &IrOperand, index: &IrOperand, value: &IrOperand) -> Result<()> {
        self.emit("# collection insert");
        self.emit_operand_comment("collection", collection);
        self.emit_operand_comment("index", index);
        self.emit_operand_comment("value", value);
        if self.emit_stack_collection_insert(collection, index, value) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection insert is not available for this collection");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_insert(&mut self, collection: &IrOperand, index: &IrOperand, value: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        let Some(value_width) = self.constructed_byte_vector_part_width(value) else {
            return false;
        };
        let Some(element_width) = molecule_vector_element_fixed_width(&collection.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes)
        else {
            return false;
        };
        if element_width != value_width {
            return false;
        }
        let value_scalar = element_width <= 8 && fixed_scalar_operand_width(value).is_some();
        let fixed_byte_source = if value_scalar {
            None
        } else {
            if element_width > (RUNTIME_EXPR_TEMP_SLOTS - 2) * 8 {
                return false;
            }
            let Some(source) = self.expected_fixed_byte_source(value, element_width) else {
                return false;
            };
            Some(source)
        };

        self.emit(format!("# cellscript abi: stack collection insert element_size={}", element_width));
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit_operand_to_register("t1", index);

        let bounds_ok = self.fresh_label("stack_collection_insert_bounds_ok");
        self.emit("sltu t2, t0, t1");
        self.emit(format!("beqz t2, {}", bounds_ok));
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        self.emit_label(&bounds_ok);

        self.emit(format!("li t2, {}", element_width));
        self.emit("mul t3, t0, t2");
        self.emit(format!("li t5, {}", RUNTIME_COLLECTION_BUFFER_SIZE));
        self.emit("sub t6, t5, t3");
        self.emit("sltu t6, t6, t2");
        let capacity_ok = self.fresh_label("stack_collection_insert_capacity_ok");
        self.emit(format!("beqz t6, {}", capacity_ok));
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        self.emit_label(&capacity_ok);

        let index_offset = self.runtime_expr_temp_offset(0);
        let current_offset = self.runtime_expr_temp_offset(1);
        self.emit_stack_store("t1", index_offset);
        self.emit_stack_store("t0", current_offset);
        if let Some(source) = fixed_byte_source.as_ref() {
            self.emit_prepare_fixed_byte_source(source, element_width, "stack collection insert");
            let value_offset = self.runtime_expr_temp_offset(2);
            self.emit(format!("# cellscript abi: stack collection insert snapshot fixed bytes size={}", element_width));
            for byte_index in 0..element_width {
                self.emit_fixed_byte_source_byte_to("t1", "t6", source, byte_index);
                self.emit_sp_addi("t6", value_offset + byte_index);
                self.emit_store(StoreOp::Byte, "t1", "t6", 0);
            }
        }
        let shift_loop = self.fresh_label("stack_collection_insert_shift_loop");
        let shift_done = self.fresh_label("stack_collection_insert_shift_done");
        self.emit(format!("# cellscript abi: stack collection insert shift element_size={}", element_width));
        self.emit_label(&shift_loop);
        self.emit_stack_load("t0", current_offset);
        self.emit_stack_load("t1", index_offset);
        self.emit(format!("beq t0, t1, {}", shift_done));
        self.emit_add_immediate("t2", "t0", -1);
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit(format!("li t3, {}", element_width));
        self.emit("mul t5, t0, t3");
        self.emit("add t5, t4, t5");
        self.emit("mul t6, t2, t3");
        self.emit("add t6, t4, t6");
        // Packed aggregates can be smaller than a word without having a
        // native store width (for example (u8, u16) occupies three bytes).
        // Select the complete shift path before emitting it; declining after
        // a forward branch would leave an undefined shift_done label.
        let scalar_shift_store = match element_width {
            1 => Some(StoreOp::Byte),
            2 => Some(StoreOp::Half),
            4 => Some(StoreOp::Word),
            8 => Some(StoreOp::Double),
            _ => None,
        };
        if let Some(store) = scalar_shift_store {
            self.emit_unaligned_scalar_load("t6", "t0", "t2", 0, element_width);
            self.emit_store(store, "t0", "t5", 0);
        } else {
            for byte_index in 0..element_width {
                if byte_index <= 2047 {
                    self.emit_load(LoadOp::ByteUnsigned, "t0", "t6", byte_index);
                    self.emit_store(StoreOp::Byte, "t0", "t5", byte_index);
                } else {
                    self.emit_large_addi("t0", "t6", byte_index as i64);
                    self.emit_load(LoadOp::ByteUnsigned, "t0", "t0", 0);
                    self.emit_large_addi("t2", "t5", byte_index as i64);
                    self.emit_store(StoreOp::Byte, "t0", "t2", 0);
                }
            }
        }
        self.emit_stack_load("t0", current_offset);
        self.emit_add_immediate("t0", "t0", -1);
        self.emit_stack_store("t0", current_offset);
        self.emit(format!("j {}", shift_loop));
        self.emit_label(&shift_done);

        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_stack_load("t0", index_offset);
        self.emit(format!("li t2, {}", element_width));
        self.emit("mul t3, t0, t2");
        self.emit("add t5, t4, t3");
        if value_scalar {
            self.emit_operand_to_register("t1", value);
            match element_width {
                1 => self.emit_store(StoreOp::Byte, "t1", "t5", 0),
                2 => self.emit_store(StoreOp::Half, "t1", "t5", 0),
                4 => self.emit_store(StoreOp::Word, "t1", "t5", 0),
                8 => self.emit_store(StoreOp::Double, "t1", "t5", 0),
                _ => return false,
            }
        } else {
            let value_offset = self.runtime_expr_temp_offset(2);
            self.emit(format!("# cellscript abi: stack collection insert copy fixed bytes size={}", element_width));
            for byte_index in 0..element_width {
                self.emit_sp_addi("t6", value_offset + byte_index);
                self.emit_load(LoadOp::ByteUnsigned, "t1", "t6", 0);
                if byte_index <= 2047 {
                    self.emit_store(StoreOp::Byte, "t1", "t5", byte_index);
                } else {
                    self.emit_large_addi("t0", "t5", byte_index as i64);
                    self.emit_store(StoreOp::Byte, "t1", "t0", 0);
                }
            }
        }
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit_add_immediate("t0", "t0", 1);
        self.emit_store(StoreOp::Double, "t0", "t4", -8);
        true
    }

    pub(super) fn emit_collection_set(&mut self, collection: &IrOperand, index: &IrOperand, value: &IrOperand) -> Result<()> {
        self.emit("# collection set");
        self.emit_operand_comment("collection", collection);
        self.emit_operand_comment("index", index);
        self.emit_operand_comment("value", value);
        if self.emit_stack_collection_set(collection, index, value) {
            return Ok(());
        }
        self.emit("# cellscript abi: collection set is not available for this collection");
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        Ok(())
    }

    fn emit_stack_collection_set(&mut self, collection: &IrOperand, index: &IrOperand, value: &IrOperand) -> bool {
        let IrOperand::Var(collection) = collection else {
            return false;
        };
        if !self.stack_collection_vars.contains(&collection.id) {
            return false;
        }
        let Some(value_width) = self.constructed_byte_vector_part_width(value) else {
            return false;
        };
        let Some(element_width) = molecule_vector_element_fixed_width(&collection.ty, &self.type_fixed_sizes, &self.enum_fixed_sizes)
        else {
            return false;
        };
        if element_width == 0 || element_width > RUNTIME_COLLECTION_BUFFER_SIZE || element_width != value_width {
            return false;
        }
        let value_scalar = element_width <= 8 && fixed_scalar_operand_width(value).is_some();
        let fixed_byte_source = if value_scalar {
            None
        } else {
            let Some(source) = self.expected_fixed_byte_source(value, element_width) else {
                return false;
            };
            Some(source)
        };

        self.emit(format!("# cellscript abi: stack collection set element_size={}", element_width));
        if let Some(source) = fixed_byte_source.as_ref() {
            self.emit_prepare_fixed_byte_source(source, element_width, "stack collection set");
        }
        self.emit_stack_load("t4", self.scalar_slot_offset(collection.id));
        self.emit_load(LoadOp::Double, "t0", "t4", -8);
        self.emit_operand_to_register("t1", index);

        let bounds_ok = self.fresh_label("stack_collection_set_bounds_ok");
        self.emit("sltu t2, t1, t0");
        self.emit(format!("bnez t2, {}", bounds_ok));
        self.emit_fail(CellScriptRuntimeError::CollectionBoundsInvalid);
        self.emit_label(&bounds_ok);

        self.emit(format!("li t2, {}", element_width));
        self.emit("mul t3, t1, t2");
        self.emit("add t5, t4, t3");
        // Loading the value may take t5 as its address scratch, or replace it
        // with a dynamic-table field offset. The element address waits in a
        // frame slot and comes back for every store.
        let Some(target_offset) = self.checked_runtime_expr_temp_offset(0) else {
            return false;
        };
        self.emit_stack_store("t5", target_offset);
        if value_scalar {
            self.emit_operand_to_register("t1", value);
            self.emit_stack_load_with_avoid("t5", target_offset, &["t1"]);
            match element_width {
                1 => self.emit_store(StoreOp::Byte, "t1", "t5", 0),
                2 => self.emit_store(StoreOp::Half, "t1", "t5", 0),
                4 => self.emit_store(StoreOp::Word, "t1", "t5", 0),
                8 => self.emit_store(StoreOp::Double, "t1", "t5", 0),
                _ => return false,
            }
        } else {
            let source = fixed_byte_source.as_ref().expect("fixed byte source");
            self.emit(format!("# cellscript abi: stack collection set copy fixed bytes size={}", element_width));
            for byte_index in 0..element_width {
                self.emit_fixed_byte_source_byte_to("t1", "t6", source, byte_index);
                self.emit_stack_load_with_avoid("t5", target_offset, &["t1"]);
                self.emit_memory_store_with_avoid(StoreOp::Byte, "t1", "t5", byte_index, &[]);
            }
        }
        true
    }
}
