use super::{
    ir_type_display, BlockId, IrBlock, IrConst, IrGenerator, IrInstruction, IrMaterializedBranch, IrOperand, IrTerminator, IrType,
    IrVar, LoweredExpr,
};
use crate::ast::{BinaryOp, Expr, IfExpr, MatchExpr, MatchPattern};
use crate::error::Span;
use crate::runtime_errors::CellScriptRuntimeError;
use std::cell::Cell;
use std::collections::HashMap;

/// A pattern test: `operand` holds at the end of `current`.
pub(super) struct PatternTest {
    pub(super) operand: IrOperand,
    pub(super) current: BlockId,
}

impl IrGenerator<'_> {
    pub(super) fn lower_condition_targets(
        &mut self,
        condition: &Expr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<(BlockId, BlockId)> {
        if matches!(condition, Expr::Binary(binary) if binary.op.short_circuit_value().is_some()) {
            let targets = (self.push_block(blocks), self.push_block(blocks));
            return self.lower_condition_to(condition, current, targets, blocks, vars).then_some(targets);
        }
        let lowered = self.lower_expr(condition, current, blocks, vars);
        let active = lowered.current?;
        let then_block = self.push_block(blocks);
        let else_block = self.push_block(blocks);
        self.block_mut(blocks, active).terminator = IrTerminator::Branch { cond: lowered.operand, then_block, else_block };
        Some((then_block, else_block))
    }

    fn lower_condition_to(
        &mut self,
        condition: &Expr,
        current: BlockId,
        (then_block, else_block): (BlockId, BlockId),
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> bool {
        if let Expr::Binary(binary) = condition
            && let Some(value) = binary.op.short_circuit_value()
        {
            let right_block = self.push_block(blocks);
            let left_targets = if value { (then_block, right_block) } else { (right_block, else_block) };
            if !self.lower_condition_to(&binary.left, current, left_targets, blocks, vars) {
                return false;
            }
            let mut right_vars = vars.clone();
            self.enter_branch_scope();
            self.lower_condition_to(&binary.right, right_block, (then_block, else_block), blocks, &mut right_vars);
            self.leave_branch_scope();
            return true;
        }
        let lowered = self.lower_expr(condition, current, blocks, vars);
        let Some(active) = lowered.current else { return false };
        self.block_mut(blocks, active).terminator = IrTerminator::Branch { cond: lowered.operand, then_block, else_block };
        true
    }

    pub(super) fn lower_if_expr(
        &mut self,
        if_expr: &IfExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> LoweredExpr {
        self.lower_branch_value(&if_expr.condition, (&if_expr.then_branch, &if_expr.else_branch), current, blocks, vars)
    }

    pub(super) fn lower_branch_value(
        &mut self,
        condition: &Expr,
        (then_value, else_value): (&Expr, &Expr),
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> LoweredExpr {
        let Some((then_block, else_block)) = self.lower_condition_targets(condition, current, blocks, vars) else {
            return LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: None };
        };

        let mut then_vars = vars.clone();
        self.enter_branch_scope();
        let then_lowered = self.lower_expr(then_value, then_block, blocks, &mut then_vars);
        self.leave_branch_scope();
        let mut else_vars = vars.clone();
        self.enter_branch_scope();
        let else_lowered = self.lower_expr(else_value, else_block, blocks, &mut else_vars);

        self.leave_branch_scope();
        if then_lowered.current.is_none() && else_lowered.current.is_none() {
            return LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: None };
        }

        let result_ty = match (then_lowered.current.is_some(), else_lowered.current.is_some()) {
            (true, _) => self.operand_type(&then_lowered.operand),
            (false, true) => self.operand_type(&else_lowered.operand),
            (false, false) => return LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: None },
        };
        let dest = self.new_var("if_tmp", result_ty);
        let join = self.push_block(blocks);

        if let (Some(on_true), Some(on_false)) = (then_lowered.current, else_lowered.current)
            && matches!(then_lowered.operand, IrOperand::Const(IrConst::Bool(true)))
            && matches!(else_lowered.operand, IrOperand::Const(IrConst::Bool(false)))
        {
            self.materialized_branches.push(IrMaterializedBranch { start: current, on_true, on_false, join, result: dest.id });
        }

        if let Some(exit) = then_lowered.current {
            let block = self.block_mut(blocks, exit);
            block.instructions.push(IrInstruction::Move { dest: dest.clone(), src: then_lowered.operand });
            block.terminator = IrTerminator::Jump(join);
        }

        if let Some(exit) = else_lowered.current {
            let block = self.block_mut(blocks, exit);
            block.instructions.push(IrInstruction::Move { dest: dest.clone(), src: else_lowered.operand });
            block.terminator = IrTerminator::Jump(join);
        }

        LoweredExpr { operand: IrOperand::Var(dest), current: Some(join) }
    }

    pub(super) fn lower_if_expr_with_expected_type(
        &mut self,
        if_expr: &IfExpr,
        expected_ty: IrType,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> LoweredExpr {
        let Some((then_block, else_block)) = self.lower_condition_targets(&if_expr.condition, current, blocks, vars) else {
            return LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: None };
        };

        let mut then_vars = vars.clone();
        self.enter_branch_scope();
        let then_lowered = self.lower_expr_with_expected_type(&if_expr.then_branch, &expected_ty, then_block, blocks, &mut then_vars);
        self.leave_branch_scope();
        let mut else_vars = vars.clone();
        self.enter_branch_scope();
        let else_lowered = self.lower_expr_with_expected_type(&if_expr.else_branch, &expected_ty, else_block, blocks, &mut else_vars);

        self.leave_branch_scope();
        if then_lowered.current.is_none() && else_lowered.current.is_none() {
            return LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: None };
        }

        let dest = self.new_var("if_tmp", expected_ty);
        let join = self.push_block(blocks);

        if let Some(exit) = then_lowered.current {
            let block = self.block_mut(blocks, exit);
            block.instructions.push(IrInstruction::Move { dest: dest.clone(), src: then_lowered.operand });
            block.terminator = IrTerminator::Jump(join);
        }

        if let Some(exit) = else_lowered.current {
            let block = self.block_mut(blocks, exit);
            block.instructions.push(IrInstruction::Move { dest: dest.clone(), src: else_lowered.operand });
            block.terminator = IrTerminator::Jump(join);
        }

        LoweredExpr { operand: IrOperand::Var(dest), current: Some(join) }
    }

    pub(super) fn lower_match_expr(
        &mut self,
        match_expr: &MatchExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> LoweredExpr {
        let lowered_scrutinee = self.lower_expr(&match_expr.expr, current, blocks, vars);
        let Some(mut check_block) = lowered_scrutinee.current else {
            return lowered_scrutinee;
        };

        if match_expr.arms.is_empty() {
            self.record_error("match expression reached IR lowering without arms", match_expr.span);
            return LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: Some(check_block) };
        }

        // Place literal tests in source order with their arm bodies. This
        // lets the backend use the same fallthroughs as an ordered if ladder.
        let arms = &match_expr.arms;
        let numeric = arms.last().is_some_and(|arm| matches!(arm.pattern, MatchPattern::Wildcard))
            && arms[..arms.len() - 1]
                .iter()
                .all(|arm| matches!(arm.pattern, MatchPattern::Integer(_) | MatchPattern::NegatedInteger(_)));
        let mut arm_entries = Vec::with_capacity(arms.len());
        let mut next_tests = Vec::new();
        for index in 0..arms.len() {
            arm_entries.push(self.push_block(blocks));
            if numeric && index + 2 < arms.len() {
                next_tests.push(self.push_block(blocks));
            }
        }
        let join = self.push_block(blocks);
        let mut result_dest: Option<IrVar> = None;

        for (index, arm) in match_expr.arms.iter().enumerate() {
            let arm_entry = arm_entries[index];
            // An arm that does not match continues with the next arm's test,
            // or fails when no arm is left. One pattern can leave there from
            // more than one place, so all of them continue in one block.
            let next_arm = Cell::new(None);
            let unmatched = |this: &mut Self, blocks: &mut Vec<IrBlock>| -> BlockId {
                if let Some(block) = next_arm.get() {
                    return block;
                }
                let block = if numeric && index + 1 < arms.len() {
                    // A final wildcard needs no test or jump of its own.
                    next_tests.get(index).copied().unwrap_or(arm_entries[index + 1])
                } else if index + 1 < arms.len() {
                    this.push_block(blocks)
                } else {
                    let fail_block = this.push_block(blocks);
                    let fail = this.block_mut(blocks, fail_block);
                    fail.terminator =
                        IrTerminator::Return(Some(IrOperand::Const(IrConst::U64(CellScriptRuntimeError::FlowNewStateInvalid.code()))));
                    fail.failure = Some(CellScriptRuntimeError::FlowNewStateInvalid.into());
                    fail_block
                };
                next_arm.set(Some(block));
                block
            };
            let test = self.lower_match_pattern_condition(
                &arm.pattern,
                lowered_scrutinee.operand.clone(),
                check_block,
                &unmatched,
                blocks,
                arm.span,
            );
            let Some(test) = test else {
                return LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: Some(check_block) };
            };
            if matches!(test.operand, IrOperand::Const(IrConst::Bool(true))) {
                if test.current != arm_entry {
                    self.block_mut(blocks, test.current).terminator = IrTerminator::Jump(arm_entry);
                }
                // An `or` pattern can match as a whole while one of its
                // alternatives failed: that failure already left for this
                // block, so the next arm is tested there.
                if let Some(else_block) = next_arm.get() {
                    check_block = else_block;
                }
            } else {
                let else_block = unmatched(self, blocks);
                self.block_mut(blocks, test.current).terminator =
                    IrTerminator::Branch { cond: test.operand, then_block: arm_entry, else_block };
                check_block = else_block;
            }

            let mut arm_vars = vars.clone();
            self.enter_branch_scope();
            if !self.bind_match_pattern(&arm.pattern, lowered_scrutinee.operand.clone(), arm_entry, blocks, &mut arm_vars, arm.span) {
                self.leave_branch_scope();
                return LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: Some(arm_entry) };
            }
            let lowered_value = self.lower_expr(&arm.value, arm_entry, blocks, &mut arm_vars);
            self.leave_branch_scope();
            let Some(arm_exit) = lowered_value.current else {
                continue;
            };

            if result_dest.is_none() {
                let ty = self.operand_type(&lowered_value.operand);
                result_dest = Some(self.new_var("match_tmp", ty));
            }
            let dest = result_dest.as_ref().expect("match result destination must be initialized");
            let block = self.block_mut(blocks, arm_exit);
            block.instructions.push(IrInstruction::Move { dest: dest.clone(), src: lowered_value.operand });
            block.terminator = IrTerminator::Jump(join);
        }

        let Some(dest) = result_dest else {
            return LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: Some(join) };
        };
        LoweredExpr { operand: IrOperand::Var(dest), current: Some(join) }
    }

    /// The tag test of a variant pattern. No payload is read before the tag
    /// has matched.
    pub(super) fn lower_match_variant_tag_condition(
        &mut self,
        path: &str,
        operand: IrOperand,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        span: Span,
    ) -> Option<IrOperand> {
        let tag = MatchPattern::Variant { path: path.to_string(), fields: Vec::new() };
        let unused = |this: &mut Self, blocks: &mut Vec<IrBlock>| this.push_block(blocks);
        let test = self.lower_match_pattern_condition(&tag, operand, current, &unused, blocks, span)?;
        debug_assert_eq!(test.current, current, "a tag test branches nowhere on its own");
        Some(test.operand)
    }

    /// Lowers the test of `pattern` against `operand`, which is live at the
    /// end of `current`. The result is settled at the end of the returned
    /// block.
    ///
    /// A variant pattern with field tests branches on the tag first and
    /// projects its payload only in the block the tag admits: an arm must not
    /// read the payload of a variant the runtime value does not have. A tag
    /// that does not match, and an `or` alternative that does not match,
    /// leave for `unmatched`.
    pub(super) fn lower_match_pattern_condition(
        &mut self,
        pattern: &MatchPattern,
        operand: IrOperand,
        current: BlockId,
        unmatched: &dyn Fn(&mut Self, &mut Vec<IrBlock>) -> BlockId,
        blocks: &mut Vec<IrBlock>,
        span: Span,
    ) -> Option<PatternTest> {
        match pattern {
            MatchPattern::NegatedInteger(magnitude) => {
                if self.operand_type(&operand) != IrType::I32 {
                    self.record_error("negative integer pattern requires i32", span);
                    return None;
                }
                let Some(literal) = self.negative_i32_operand(*magnitude, self.block_mut(blocks, current)) else {
                    self.record_error("negative integer pattern does not fit i32", span);
                    return None;
                };
                Some(PatternTest { operand: self.lower_match_equality(operand, literal, current, blocks), current })
            }
            MatchPattern::Integer(value) => {
                let ty = self.operand_type(&operand);
                let Some(literal) = self.integer_operand_for_expected_type(*value, &ty, self.block_mut(blocks, current)) else {
                    self.record_error("invalid integer pattern type or range", span);
                    return None;
                };
                Some(PatternTest { operand: self.lower_match_equality(operand, literal, current, blocks), current })
            }
            MatchPattern::Wildcard | MatchPattern::Binding(_) => {
                Some(PatternTest { operand: IrOperand::Const(IrConst::Bool(true)), current })
            }
            MatchPattern::Tuple(items) => self.lower_match_all(
                items.iter().enumerate().map(|(index, pattern)| (index.to_string(), pattern)),
                &operand,
                current,
                unmatched,
                blocks,
                span,
            ),
            MatchPattern::Struct { fields, .. } => self.lower_match_all(
                fields.iter().map(|(field, pattern)| (field.clone(), pattern)),
                &operand,
                current,
                unmatched,
                blocks,
                span,
            ),
            MatchPattern::Variant { path, fields } => {
                let IrType::Named(enum_name) = self.operand_type(&operand) else {
                    self.record_error(format!("enum pattern '{}' reached IR with a non-enum operand", path), span);
                    return None;
                };
                let variant_name = path.rsplit_once("::").map_or(path.as_str(), |(_, variant)| variant);
                let layout = self.module.enum_layouts.get(&enum_name).cloned();
                let tag_condition = if let Some(layout) = &layout {
                    let Some(variant) = layout.variants.iter().find(|variant| variant.name == variant_name) else {
                        self.record_error(format!("unknown match variant '{}'", path), span);
                        return None;
                    };
                    if layout.has_payload() {
                        let tag = self.new_var("match_enum_tag", IrType::U8);
                        self.block_mut(blocks, current).instructions.push(IrInstruction::EnumTag {
                            dest: tag.clone(),
                            operand: operand.clone(),
                            enum_name: enum_name.clone(),
                        });
                        self.lower_match_equality(IrOperand::Var(tag), IrOperand::Const(IrConst::U8(variant.tag)), current, blocks)
                    } else {
                        let pattern_operand = self.lower_match_pattern_operand(path, span, self.block_mut(blocks, current))?;
                        self.lower_match_equality(operand.clone(), pattern_operand, current, blocks)
                    }
                } else {
                    let pattern_operand = self.lower_match_pattern_operand(path, span, self.block_mut(blocks, current))?;
                    self.lower_match_equality(operand.clone(), pattern_operand, current, blocks)
                };
                let tests: Vec<(&MatchPattern, usize, IrType)> = if fields.is_empty() {
                    Vec::new()
                } else {
                    let Some(layout) = layout.filter(|layout| layout.has_payload()) else {
                        self.record_error(format!("enum pattern '{}' has payload fields but no payload layout", path), span);
                        return None;
                    };
                    let Some(variant) = layout.variants.iter().find(|variant| variant.name == variant_name) else {
                        self.record_error(format!("unknown match variant '{}'", path), span);
                        return None;
                    };
                    fields
                        .iter()
                        .zip(&variant.fields)
                        .filter(|(pattern, _)| {
                            // A binding or wildcard never tests the payload.
                            // Project bindings only in the selected arm.
                            !matches!(pattern, MatchPattern::Wildcard | MatchPattern::Binding(_))
                        })
                        .map(|(pattern, field)| (pattern, field.index, field.ty.clone()))
                        .collect()
                };
                if tests.is_empty() {
                    return Some(PatternTest { operand: tag_condition, current });
                }
                // Only a value of this variant reaches the projections below.
                let payload_block = self.push_block(blocks);
                let else_block = unmatched(self, blocks);
                self.block_mut(blocks, current).terminator =
                    IrTerminator::Branch { cond: tag_condition, then_block: payload_block, else_block };
                let mut cursor = payload_block;
                let mut conditions = Vec::with_capacity(tests.len());
                for (pattern, index, ty) in tests {
                    let dest = self.new_var(format!("match_{variant_name}_field_{index}"), ty);
                    self.block_mut(blocks, cursor).instructions.push(IrInstruction::EnumPayload {
                        dest: dest.clone(),
                        operand: operand.clone(),
                        enum_name: enum_name.clone(),
                        variant: variant_name.to_string(),
                        field_index: index,
                    });
                    let test = self.lower_match_pattern_condition(pattern, IrOperand::Var(dest), cursor, unmatched, blocks, span)?;
                    cursor = test.current;
                    conditions.push(test.operand);
                }
                let operand = self.combine_match_conditions(conditions, BinaryOp::And, cursor, blocks)?;
                Some(PatternTest { operand, current: cursor })
            }
            MatchPattern::Or(patterns) => {
                let matched = self.push_block(blocks);
                let mut cursor = current;
                for (index, pattern) in patterns.iter().enumerate() {
                    // An alternative that does not match continues with the
                    // next one. The last one leaves for `unmatched`.
                    let next = Cell::new(None);
                    let skip = |this: &mut Self, blocks: &mut Vec<IrBlock>| -> BlockId {
                        if let Some(block) = next.get() {
                            return block;
                        }
                        let block = if index + 1 < patterns.len() { this.push_block(blocks) } else { unmatched(this, blocks) };
                        next.set(Some(block));
                        block
                    };
                    let test = self.lower_match_pattern_condition(pattern, operand.clone(), cursor, &skip, blocks, span)?;
                    match test.operand {
                        IrOperand::Const(IrConst::Bool(true)) => {
                            // A successful nested alternative can still have
                            // a tag mismatch leading to the next alternative.
                            if test.current != matched {
                                self.block_mut(blocks, test.current).terminator = IrTerminator::Jump(matched);
                            }
                        }
                        condition => {
                            let else_block = skip(self, blocks);
                            self.block_mut(blocks, test.current).terminator =
                                IrTerminator::Branch { cond: condition, then_block: matched, else_block };
                        }
                    }
                    let Some(block) = next.get() else {
                        break;
                    };
                    cursor = block;
                }
                Some(PatternTest { operand: IrOperand::Const(IrConst::Bool(true)), current: matched })
            }
        }
    }

    /// Tests every field pattern in turn against its field of `operand`.
    fn lower_match_all<'a>(
        &mut self,
        fields: impl Iterator<Item = (String, &'a MatchPattern)>,
        operand: &IrOperand,
        current: BlockId,
        unmatched: &dyn Fn(&mut Self, &mut Vec<IrBlock>) -> BlockId,
        blocks: &mut Vec<IrBlock>,
        span: Span,
    ) -> Option<PatternTest> {
        let mut cursor = current;
        let mut conditions = Vec::new();
        for (field, pattern) in fields {
            let value = self.lower_match_field(operand, &field, cursor, blocks, span)?;
            let test = self.lower_match_pattern_condition(pattern, value, cursor, unmatched, blocks, span)?;
            cursor = test.current;
            conditions.push(test.operand);
        }
        let operand = self.combine_match_conditions(conditions, BinaryOp::And, cursor, blocks)?;
        Some(PatternTest { operand, current: cursor })
    }

    fn lower_match_equality(&mut self, left: IrOperand, right: IrOperand, current: BlockId, blocks: &mut [IrBlock]) -> IrOperand {
        let dest = self.new_var("match_cond", IrType::Bool);
        self.block_mut(blocks, current).instructions.push(IrInstruction::Binary { dest: dest.clone(), op: BinaryOp::Eq, left, right });
        IrOperand::Var(dest)
    }

    fn combine_match_conditions(
        &mut self,
        conditions: Vec<IrOperand>,
        op: BinaryOp,
        current: BlockId,
        blocks: &mut [IrBlock],
    ) -> Option<IrOperand> {
        let mut conditions = conditions.into_iter();
        let mut combined = conditions.next().unwrap_or(IrOperand::Const(IrConst::Bool(true)));
        for condition in conditions {
            if matches!(combined, IrOperand::Const(IrConst::Bool(true))) && op == BinaryOp::And {
                combined = condition;
                continue;
            }
            let dest = self.new_var("match_pattern_cond", IrType::Bool);
            self.block_mut(blocks, current).instructions.push(IrInstruction::Binary {
                dest: dest.clone(),
                op,
                left: combined,
                right: condition,
            });
            combined = IrOperand::Var(dest);
        }
        Some(combined)
    }

    pub(super) fn lower_match_field(
        &mut self,
        operand: &IrOperand,
        field: &str,
        current: BlockId,
        blocks: &mut [IrBlock],
        span: Span,
    ) -> Option<IrOperand> {
        let base = match operand {
            IrOperand::Var(var) => var.clone(),
            IrOperand::Const(value) => {
                let var = self.new_var("match_value", self.const_type(value));
                self.block_mut(blocks, current)
                    .instructions
                    .push(IrInstruction::LoadConst { dest: var.clone(), value: value.clone() });
                var
            }
        };
        if !self.is_mutable_value_aggregate(&base)
            && let Some(projected) = self.aggregate_fields.get(&base.id).and_then(|fields| fields.get(field)).cloned()
            && self.aggregate_field_read_dominates(projected.id)
        {
            return Some(IrOperand::Var(projected));
        }
        let Some(field_ty) = self.lookup_field_ir_type(&base.ty, field) else {
            self.record_error(format!("pattern field '{}' has no IR layout on type '{}'", field, ir_type_display(&base.ty)), span);
            return None;
        };
        let dest = self.new_var(format!("match_{}_{}", base.name, field), field_ty);
        self.block_mut(blocks, current).instructions.push(IrInstruction::FieldAccess {
            dest: dest.clone(),
            obj: IrOperand::Var(base),
            field: field.to_string(),
        });
        Some(IrOperand::Var(dest))
    }

    pub(super) fn bind_match_pattern(
        &mut self,
        pattern: &MatchPattern,
        operand: IrOperand,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
        span: Span,
    ) -> bool {
        match pattern {
            MatchPattern::Integer(_) | MatchPattern::NegatedInteger(_) | MatchPattern::Wildcard => true,
            MatchPattern::Binding(name) => {
                let var = match operand {
                    IrOperand::Var(var) => var,
                    IrOperand::Const(value) => {
                        let var = self.new_var(name, self.const_type(&value));
                        self.block_mut(blocks, current).instructions.push(IrInstruction::LoadConst { dest: var.clone(), value });
                        var
                    }
                };
                vars.insert(name.clone(), var);
                self.record_source_pattern(&crate::ast::BindingPattern::Name(name.clone()), span, vars);
                true
            }
            MatchPattern::Tuple(items) => items.iter().enumerate().all(|(index, pattern)| {
                self.lower_match_field(&operand, &index.to_string(), current, blocks, span)
                    .is_some_and(|field| self.bind_match_pattern(pattern, field, current, blocks, vars, span))
            }),
            MatchPattern::Struct { fields, .. } => fields.iter().all(|(field, pattern)| {
                self.lower_match_field(&operand, field, current, blocks, span)
                    .is_some_and(|field| self.bind_match_pattern(pattern, field, current, blocks, vars, span))
            }),
            MatchPattern::Variant { path, fields } => {
                if fields.is_empty() {
                    return true;
                }
                let IrType::Named(enum_name) = self.operand_type(&operand) else {
                    self.record_error(format!("enum pattern '{}' reached binding with a non-enum operand", path), span);
                    return false;
                };
                let variant_name = path.rsplit_once("::").map_or(path.as_str(), |(_, variant)| variant);
                let Some(layout) = self.module.enum_layouts.get(&enum_name).cloned() else {
                    self.record_error(format!("enum pattern '{}' has no IR payload layout", path), span);
                    return false;
                };
                let Some(variant) = layout.variants.iter().find(|variant| variant.name == variant_name) else {
                    self.record_error(format!("unknown match variant '{}'", path), span);
                    return false;
                };
                fields.iter().zip(&variant.fields).all(|(pattern, field)| {
                    if layout.encoded_size > 16 && !layout.contains_linear_payload && matches!(pattern, MatchPattern::Wildcard) {
                        return true;
                    }
                    let dest = self.new_var(format!("match_{}_field_{}", variant_name, field.index), field.ty.clone());
                    self.block_mut(blocks, current).instructions.push(IrInstruction::EnumPayload {
                        dest: dest.clone(),
                        operand: operand.clone(),
                        enum_name: enum_name.clone(),
                        variant: variant_name.to_string(),
                        field_index: field.index,
                    });
                    self.bind_match_pattern(pattern, IrOperand::Var(dest), current, blocks, vars, span)
                })
            }
            MatchPattern::Or(_) => true,
        }
    }
}
