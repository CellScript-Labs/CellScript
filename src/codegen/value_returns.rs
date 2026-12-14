//! Fixed ordinary records, wide tuples and bounded byte values use a caller-owned output buffer.
//! The hidden pointer follows all ordinary machine arguments (including their
//! lengths/type hashes), so normal outgoing-stack ownership applies. No pointer
//! into a callee frame escapes in the result.

use super::*;

impl CodeGenerator {
    /// A returned struct forwarded through a named local still owns exact-width
    /// storage. Require every store to have matching proven nominal storage;
    /// never replace a borrowed/schema parameter's actual length with its type.
    pub(super) fn set_fixed_struct_local_widths(&mut self, body: &IrBody) {
        loop {
            let mut named = HashMap::<String, Option<(IrType, usize)>>::new();
            for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
                if let IrInstruction::StoreVar { name, src } = instruction {
                    let proven = match src {
                        IrOperand::Var(var) => self
                            .local_schema_value_widths
                            .get(&var.id)
                            .copied()
                            .filter(|width| self.fixed_result_width(&var.ty) == Some(*width))
                            .map(|width| (var.ty.clone(), width)),
                        _ => None,
                    };
                    named
                        .entry(name.clone())
                        .and_modify(|current| {
                            let same = current.as_ref().zip(proven.as_ref()).is_some_and(|((left, a), (right, b))| {
                                a == b && crate::ir::resolved_types_equal(left, right, &self.nominal_identities)
                            });
                            if !same {
                                *current = None;
                            }
                        })
                        .or_insert(proven);
                }
            }
            let mut changed = false;
            for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
                let proven = match instruction {
                    IrInstruction::LoadVar { dest, name } => named
                        .get(name)
                        .and_then(|proven| proven.as_ref())
                        .filter(|(ty, width)| {
                            crate::ir::resolved_types_equal(ty, &dest.ty, &self.nominal_identities)
                                && self.fixed_result_width(&dest.ty) == Some(*width)
                        })
                        .map(|(_, width)| (dest.id, *width)),
                    IrInstruction::Move { dest, src: IrOperand::Var(src) }
                        if crate::ir::resolved_types_equal(&dest.ty, &src.ty, &self.nominal_identities) =>
                    {
                        self.local_schema_value_widths
                            .get(&src.id)
                            .filter(|width| self.fixed_result_width(&dest.ty) == Some(**width))
                            .map(|width| (dest.id, *width))
                    }
                    _ => None,
                };
                if let Some((id, width)) = proven {
                    changed |= self.local_schema_value_widths.insert(id, width) != Some(width);
                }
            }
            if !changed {
                break;
            }
        }
    }

    pub(super) fn fixed_result_width(&self, ty: &IrType) -> Option<usize> {
        match ty {
            IrType::Hash | IrType::Address | IrType::Commitment(_) => return Some(32),
            IrType::Named(name) if is_ckb_fixed_hash_domain_name(name) => return Some(32),
            IrType::Array(inner, count) if **inner == IrType::U8 && (9..=64).contains(count) => return Some(*count),
            IrType::Tuple(fields) if fields.len() > 8 => return fixed_aggregate_pointer_param_width(ty),
            _ => {}
        }
        let IrType::Named(name) = ty else { return None };
        // Above two XLEN words the caller owns the complete encoded
        // variant, including its tag and the inactive payload suffix.
        if let Some(width) = self.payload_enum_width(ty) {
            return (width > 16).then_some(width);
        }
        if self.cell_type_names.contains(name) || self.enum_fixed_sizes.contains_key(name) || !self.type_layouts.contains_key(name) {
            return None;
        }
        self.type_fixed_sizes.get(name).copied()
    }

    pub(super) fn current_return_buffer_bytes(&self) -> Option<usize> {
        self.current_function.as_ref().and_then(|name| self.callable_abis.get(name)).and_then(|abi| abi.layout.result.buffer_bytes())
    }

    /// Short byte arrays retain the one-word argument/result ABI. Their local
    /// representation may nevertheless be a copied collection element or a
    /// schema field, so pack the bytes rather than passing that local pointer.
    /// The destination is an ABI register or t0; t3/t4 are scratch. Other
    /// argument registers remain live across this conversion.
    pub(super) fn emit_small_byte_array_register(&mut self, register: &str, operand: &IrOperand) -> bool {
        let width = match operand {
            IrOperand::Var(var) => match &var.ty {
                IrType::Array(inner, count) if **inner == IrType::U8 && (1..=8).contains(count) => *count,
                _ => return false,
            },
            IrOperand::Const(IrConst::Array(items))
                if (1..=8).contains(&items.len()) && items.iter().all(|item| matches!(item, IrConst::U8(_))) =>
            {
                items.len()
            }
            _ => return false,
        };
        let Some(mut source) = self.expected_fixed_byte_source(operand, width) else {
            self.emit_fail(CellScriptRuntimeError::FixedByteComparisonUnresolved);
            return true;
        };
        // FieldAccess already checked and saved this field's pointer. Replaying
        // its parent decoder here would clobber earlier ABI arguments.
        if matches!(source, ExpectedFixedByteSource::SchemaField(_))
            && let IrOperand::Var(var) = operand
        {
            source = ExpectedFixedByteSource::PointerBytes { var_id: var.id, width };
        }
        if let ExpectedFixedByteSource::LoadedBytes { size_offset, .. } | ExpectedFixedByteSource::ParamBytes { size_offset, .. } =
            &source
        {
            self.emit_stack_load("t5", *size_offset);
            self.emit(format!("li t6, {width}"));
            let valid = self.fresh_label("short_bytes_size_ok");
            self.emit(format!("beq t5, t6, {valid}"));
            self.emit_fail(CellScriptRuntimeError::ExactSizeMismatch);
            self.emit_label(&valid);
        }
        self.emit(format!("li {register}, 0"));
        for index in 0..width {
            self.emit_fixed_byte_source_byte_to("t3", "t4", &source, index);
            if index != 0 {
                self.emit(format!("slli t3, t3, {}", index * 8));
            }
            self.emit(format!("or {register}, {register}, t3"));
        }
        true
    }

    pub(super) fn emit_value_return(&mut self, operand: &IrOperand) -> Result<bool> {
        let Some(width) = self.current_return_buffer_bytes() else { return Ok(false) };
        let offset = self
            .storage
            .return_buffer_pointer_offset
            .ok_or_else(|| CompileError::without_span("fixed result return lacks its saved output pointer"))?;
        self.emit(format!("# cellscript abi: fixed result return copies {width} bytes into caller-owned storage"));
        let marker = self.fresh_label(&format!("result_v1_copy_{offset}_{width}"));
        if width != 0 {
            let source = self
                .expected_fixed_byte_source(operand, width)
                .ok_or_else(|| CompileError::without_span("fixed result return source has no bounded storage"))?;
            self.emit_prepare_fixed_byte_source(&source, width, "fixed result return");
            let IrOperand::Var(value) = operand else {
                return Err(CompileError::without_span("fixed result return requires a typed storage local"));
            };
            let (base, field_offset) = match &source {
                ExpectedFixedByteSource::PointerBytes { var_id, .. }
                | ExpectedFixedByteSource::ParamBytes { var_id, .. }
                | ExpectedFixedByteSource::LoadedBytes { var_id, .. } => (*var_id, 0),
                // IR materializes returned byte constants as typed locals;
                // LoadConst stores their rodata pointer in the ordinary slot.
                ExpectedFixedByteSource::Const(_) => (value.id, 0),
                ExpectedFixedByteSource::SchemaField(field)
                    if self.type_fixed_sizes.contains_key(&field.type_name) || field.type_name == CKB_SCRIPT_HASH_TYPE =>
                {
                    (field.obj_var_id, field.layout.offset)
                }
                _ => return Err(CompileError::without_span("fixed result return source needs fixed pointer storage")),
            };
            let source_marker = self.fresh_label(&format!("result_v1_source_{}_{}_{}", value.id, base, field_offset));
            self.emit_label(&source_marker);
            self.emit_stack_load("a0", self.scalar_slot_offset(base));
            if field_offset != 0 {
                self.emit_large_addi("a0", "a0", field_offset as i64);
            }
            self.emit_label(&format!("{source_marker}_end"));
            self.emit_label(&marker);
            // a0 is live while the saved destination is loaded; memcpy then
            // owns a0/a1/a2.
            self.emit_stack_load_with_avoid("a1", offset, &["a0"]);
            self.emit(format!("li a2, {width}"));
            self.emit("call __cellscript_memcpy_fixed");
        } else {
            self.emit_label(&marker);
        }
        self.emit("li a0, 0");
        self.emit_epilogue();
        self.emit_label(&format!("{marker}_end"));
        Ok(true)
    }
}
