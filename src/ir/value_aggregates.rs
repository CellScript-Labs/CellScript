//! Rebuild local value aggregates after projected assignment. Every intermediate
//! has separate storage; Cell resource transitions use their existing lowering.
use super::*;
use crate::runtime_errors::CellScriptRuntimeError;

/// A projected assignment rebuilds every sibling component of every enclosing
/// aggregate. Both budgets are enforced before any component is materialized,
/// so a compact fixed-array type cannot amplify type-checking or lowering work
/// ahead of every post-lowering resource budget. The per-aggregate budget
/// matches the checker's block budget; the module budget matches its default
/// instruction budget because each component becomes at least one instruction.
const MAX_AGGREGATE_REBUILD_PARTS: usize = 65_536;
const MAX_MODULE_AGGREGATE_REBUILD_PARTS: usize = 1_048_576;

enum Projection<'a> {
    Field(&'a str),
    Index(&'a Expr),
}

#[derive(Clone, PartialEq, Eq)]
enum Part {
    Field(String),
    Index(usize),
    RuntimeIndex(IrOperand),
}

impl IrGenerator<'_> {
    pub(super) fn lower_local_projection_assign(
        &mut self,
        assign: &AssignExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<LoweredExpr> {
        let mut target = assign.target.as_ref();
        let mut path = Vec::new();
        let root = loop {
            match target {
                Expr::FieldAccess(field) => {
                    path.push(Projection::Field(&field.field));
                    target = &field.expr;
                }
                Expr::Index(index) => {
                    path.push(Projection::Index(&index.index));
                    target = &index.expr;
                }
                Expr::Identifier(name) => break vars.get(name)?.clone(),
                _ => return None,
            }
        };
        if path.is_empty() || !self.is_mutable_value_aggregate(&root) {
            return None;
        }
        path.reverse();
        let mut leaf_type = root.ty.clone();
        let mut containers = Vec::with_capacity(path.len());
        for projection in &path {
            let next = match projection {
                Projection::Field(field) => self.lookup_field_ir_type(&leaf_type, field),
                Projection::Index(_) => match &leaf_type {
                    IrType::Array(element, _) => Some((**element).clone()),
                    _ => None,
                },
            };
            let Some(next) = next else {
                self.record_error("local aggregate assignment has no declared projection type", assign.span);
                return Some(LoweredExpr { operand: IrOperand::Const(IrConst::Unit), current: Some(current) });
            };
            containers.push(leaf_type);
            leaf_type = next;
        }
        // Preserve assignment evaluation order and type literals against the
        // destination (e.g. u8), not the default u64 type.
        let value = self.lower_expr_with_expected_type(&assign.value, &leaf_type, current, blocks, vars);
        let Some(mut active) = value.current else { return Some(value) };
        let mut value = value.operand;
        let mut selected_parts = Vec::with_capacity(path.len());
        for (projection, container) in path.into_iter().zip(containers) {
            let part = match projection {
                Projection::Field(field) => Part::Field((*field).to_string()),
                Projection::Index(expr) => {
                    value = self.snapshot_binary_left(value, expr, active, blocks);
                    let index = self.lower_expr(expr, active, blocks, vars);
                    let Some(next) = index.current else { return Some(index) };
                    active = next;
                    let IrType::Array(_, len) = container else { unreachable!("checked projection type") };
                    if let Some(index) = const_usize_operand(&index.operand) {
                        if index >= len {
                            self.record_error(
                                format!("array index {index} is out of bounds for local fixed array of length {len}"),
                                assign.span,
                            );
                            return Some(LoweredExpr { operand: value, current: Some(active) });
                        }
                        Part::Index(index)
                    } else {
                        if !matches!(index.operand.ty(), IrType::U8 | IrType::U16 | IrType::U32 | IrType::U64) {
                            self.record_error("local fixed-array assignment requires an unsigned one-word index", expr.span());
                            return Some(LoweredExpr { operand: value, current: Some(active) });
                        }
                        let (index, checked) = self.checked_local_array_index(index.operand, len, active, blocks);
                        active = checked;
                        Part::RuntimeIndex(index)
                    }
                }
            };
            selected_parts.push(part);
        }
        let mut parents = Vec::with_capacity(selected_parts.len());
        let mut base = root.clone();
        for (ordinal, part) in selected_parts.iter().enumerate() {
            parents.push((base.clone(), part.clone()));
            if ordinal + 1 < selected_parts.len() || matches!(assign.op, AssignOp::AddAssign) {
                let Some(projected) = self.project_local_value(&base, part, active, blocks) else {
                    self.record_error("local aggregate assignment cannot read its projection", assign.span);
                    return Some(LoweredExpr { operand: value, current: Some(active) });
                };
                base = projected;
            }
        }
        let assigned = self.new_var("assigned_value", leaf_type);
        let instruction = match assign.op {
            AssignOp::Assign => IrInstruction::Move { dest: assigned.clone(), src: value },
            AssignOp::AddAssign => {
                IrInstruction::Binary { dest: assigned.clone(), op: BinaryOp::Add, left: IrOperand::Var(base), right: value }
            }
        };
        self.block_mut(blocks, active).instructions.push(instruction);
        let mut replacement = assigned.clone();
        for (parent, selected) in parents.into_iter().rev() {
            let Some(part_count) = self.local_value_part_count(&parent.ty) else {
                self.record_error("local aggregate assignment requires a fixed record, tuple or array", assign.span);
                return Some(LoweredExpr { operand: IrOperand::Var(assigned), current: Some(active) });
            };
            if part_count > MAX_AGGREGATE_REBUILD_PARTS {
                self.record_error(
                    format!(
                        "local aggregate assignment rebuilds {part_count} components of one fixed record, tuple or array; the compiler admits at most {MAX_AGGREGATE_REBUILD_PARTS}"
                    ),
                    assign.span,
                );
                return Some(LoweredExpr { operand: IrOperand::Var(assigned), current: Some(active) });
            }
            // Runtime selection adds two blocks per sibling to the ordinary
            // aggregate rebuild. Charge the expansion before creating it.
            let rebuild_parts = if matches!(selected, Part::RuntimeIndex(_)) { part_count.saturating_mul(3) } else { part_count };
            self.aggregate_rebuild_parts = self.aggregate_rebuild_parts.saturating_add(rebuild_parts);
            if self.aggregate_rebuild_parts > MAX_MODULE_AGGREGATE_REBUILD_PARTS {
                self.record_error(
                    format!(
                        "module aggregate assignments rebuild more than the {MAX_MODULE_AGGREGATE_REBUILD_PARTS}-component compiler budget"
                    ),
                    assign.span,
                );
                return Some(LoweredExpr { operand: IrOperand::Var(assigned), current: Some(active) });
            }
            let Some(parts) = self.local_value_parts(&parent.ty) else {
                self.record_error("local aggregate assignment requires a fixed record, tuple or array", assign.span);
                return Some(LoweredExpr { operand: IrOperand::Var(assigned), current: Some(active) });
            };
            let mut fields = Vec::with_capacity(parts.len());
            for part in parts {
                let value = if part == selected {
                    replacement.clone()
                } else {
                    let Some(value) = self.project_local_value(&parent, &part, active, blocks) else {
                        self.record_error("local aggregate assignment cannot read an unchanged component", assign.span);
                        return Some(LoweredExpr { operand: IrOperand::Var(assigned), current: Some(active) });
                    };
                    if let (Part::RuntimeIndex(index), Part::Index(position)) = (&selected, part) {
                        let (selected_value, joined) =
                            self.select_local_array_part(index, position, value, &replacement, active, blocks);
                        active = joined;
                        selected_value
                    } else {
                        value
                    }
                };
                fields.push(IrOperand::Var(value));
            }
            replacement = self.new_var("updated_value", parent.ty);
            self.block_mut(blocks, active).instructions.push(IrInstruction::Tuple { dest: replacement.clone(), fields });
        }
        self.block_mut(blocks, active).instructions.push(IrInstruction::Move { dest: root.clone(), src: IrOperand::Var(replacement) });
        self.invalidate_local_value_projections(root.id);
        Some(LoweredExpr { operand: IrOperand::Var(assigned), current: Some(active) })
    }

    fn checked_local_array_index(
        &mut self,
        operand: IrOperand,
        len: usize,
        active: BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> (IrOperand, BlockId) {
        // Keep the same checked value through any later selector evaluation.
        // Canonicalize unsigned indexes to one word before comparing bounds.
        let index = self.new_var("assignment_index", IrType::U64);
        let in_bounds = self.new_var("assignment_index_in_bounds", IrType::Bool);
        let block = self.block_mut(blocks, active);
        block.instructions.push(IrInstruction::Move { dest: index.clone(), src: operand });
        block.instructions.push(IrInstruction::Binary {
            dest: in_bounds.clone(),
            op: BinaryOp::Lt,
            left: IrOperand::Var(index.clone()),
            right: IrOperand::Const(IrConst::U64(len as u64)),
        });
        let success = self.push_block(blocks);
        let failure = self.push_block(blocks);
        self.block_mut(blocks, active).terminator =
            IrTerminator::Branch { cond: IrOperand::Var(in_bounds), then_block: success, else_block: failure };
        let error = CellScriptRuntimeError::BoundsCheckFailed;
        self.block_mut(blocks, failure).terminator = IrTerminator::Return(Some(self.fail_closed_runtime_return_operand(error)));
        self.block_mut(blocks, failure).failure = Some(error.into());
        (IrOperand::Var(index), success)
    }

    fn select_local_array_part(
        &mut self,
        index: &IrOperand,
        position: usize,
        unchanged: IrVar,
        replacement: &IrVar,
        active: BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> (IrVar, BlockId) {
        let selected = self.new_var("selected_array_component", unchanged.ty.clone());
        let matched = self.new_var("assignment_index_matches", IrType::Bool);
        let block = self.block_mut(blocks, active);
        block.instructions.push(IrInstruction::Move { dest: selected.clone(), src: IrOperand::Var(unchanged) });
        block.instructions.push(IrInstruction::Binary {
            dest: matched.clone(),
            op: BinaryOp::Eq,
            left: index.clone(),
            right: IrOperand::Const(IrConst::U64(position as u64)),
        });
        let replace = self.push_block(blocks);
        let joined = self.push_block(blocks);
        self.block_mut(blocks, active).terminator =
            IrTerminator::Branch { cond: IrOperand::Var(matched), then_block: replace, else_block: joined };
        let block = self.block_mut(blocks, replace);
        block.instructions.push(IrInstruction::Move { dest: selected.clone(), src: IrOperand::Var(replacement.clone()) });
        block.terminator = IrTerminator::Jump(joined);
        (selected, joined)
    }

    /// Component count of a rebuildable aggregate without materializing the
    /// parts. Array lengths arrive from source literals, so this is the last
    /// point where the expansion can stay O(1).
    fn local_value_part_count(&self, ty: &IrType) -> Option<usize> {
        match ty {
            IrType::Named(name) if self.type_kinds.get(name) == Some(&IrTypeKind::Struct) => {
                Some(self.type_field_order.get(name)?.len())
            }
            IrType::Tuple(fields) => Some(fields.len()),
            IrType::Array(_, len) => Some(*len),
            _ => None,
        }
    }

    fn local_value_parts(&self, ty: &IrType) -> Option<Vec<Part>> {
        match ty {
            IrType::Named(name) if self.type_kinds.get(name) == Some(&IrTypeKind::Struct) => {
                Some(self.type_field_order.get(name)?.iter().cloned().map(Part::Field).collect())
            }
            IrType::Tuple(fields) => Some((0..fields.len()).map(|index| Part::Field(index.to_string())).collect()),
            IrType::Array(_, len) => Some((0..*len).map(Part::Index).collect()),
            _ => None,
        }
    }

    fn project_local_value(&mut self, base: &IrVar, part: &Part, current: BlockId, blocks: &mut [IrBlock]) -> Option<IrVar> {
        let (ty, field, index) = match part {
            Part::Field(name) => (self.lookup_field_ir_type(&base.ty, name)?, Some(name), None),
            Part::Index(index) => match &base.ty {
                IrType::Array(element, len) if index < len => {
                    ((**element).clone(), None, Some(IrOperand::Const(IrConst::U64(*index as u64))))
                }
                _ => return None,
            },
            Part::RuntimeIndex(index) => match &base.ty {
                IrType::Array(element, _) => ((**element).clone(), None, Some(index.clone())),
                _ => return None,
            },
        };
        let dest = self.new_var("value_component", ty);
        let instruction = if let Some(field) = field {
            IrInstruction::FieldAccess { dest: dest.clone(), obj: IrOperand::Var(base.clone()), field: field.clone() }
        } else {
            IrInstruction::Index { dest: dest.clone(), arr: IrOperand::Var(base.clone()), idx: index? }
        };
        self.block_mut(blocks, current).instructions.push(instruction);
        Some(dest)
    }

    pub(super) fn invalidate_local_value_projections(&mut self, id: usize) {
        self.aggregate_fields.remove(&id);
        self.aggregate_elements.remove(&id);
        self.schema_field_roots.remove(&id);
        self.aggregate_field_contexts.remove(&id);
        self.mutated_fields.remove(&id);
        self.mutated_field_transitions.remove(&id);
    }
}
