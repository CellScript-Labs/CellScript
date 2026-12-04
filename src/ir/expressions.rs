use super::call_target::IrCallTarget;
use super::helper_inlining::InlineArgument;
use super::{BlockId, IrBlock, IrConst, IrGenerator, IrInstruction, IrOperand, IrType, IrTypeKind, IrVar, LoweredExpr};
use crate::ast::{BinaryExpr, BinaryOp, Expr};
use crate::error::Span;
use std::collections::HashMap;

impl IrGenerator<'_> {
    pub(super) fn lower_expr(
        &mut self,
        expr: &Expr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> LoweredExpr {
        match expr {
            Expr::Integer(value) => {
                LoweredExpr { operand: IrOperand::Const(Self::default_integer_const(*value)), current: Some(current) }
            }
            Expr::Bool(value) => LoweredExpr { operand: IrOperand::Const(IrConst::Bool(*value)), current: Some(current) },
            Expr::Identifier(name) => {
                if let Some(var) = vars.get(name).cloned() {
                    LoweredExpr { operand: IrOperand::Var(var), current: Some(current) }
                } else if let Some(constant) = self.lower_constant(name, Span::default()) {
                    let operand = if self.constants.get(name).is_some_and(|(_, ty)| *ty == IrType::I32) {
                        IrOperand::Var(self.materialize_operand_with_type(
                            name,
                            constant,
                            IrType::I32,
                            self.block_mut(blocks, current),
                        ))
                    } else {
                        constant
                    };
                    LoweredExpr { operand, current: Some(current) }
                } else if let Some(zero) = self.lower_zero_value(name) {
                    LoweredExpr { operand: zero, current: Some(current) }
                } else if let Some(lowered) = self.try_lower_enum_constructor_path(name, &[], current, blocks, vars, Span::default()) {
                    lowered
                } else if let Some((ty, enum_variant)) = self.lower_enum_variant(name) {
                    // An ordinal is not an enum identity. Keep its resolved
                    // owner on the SSA value for matches and typed consumers.
                    let var = self.materialize_operand_with_type(name, enum_variant, ty, self.block_mut(blocks, current));
                    LoweredExpr { operand: IrOperand::Var(var), current: Some(current) }
                } else if let Some(flow_state) = self.lower_flow_state_name(name) {
                    LoweredExpr { operand: flow_state, current: Some(current) }
                } else {
                    self.record_error(format!("IR lowering encountered unresolved identifier '{}'", name), Span::default());
                    LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: Some(current) }
                }
            }
            Expr::Assign(assign) => self.lower_assign_expr(assign, current, blocks, vars),
            Expr::Binary(binary) if binary.op.short_circuit_value().is_some() => {
                self.lower_branch_value(expr, (&Expr::Bool(true), &Expr::Bool(false)), current, blocks, vars)
            }
            Expr::Binary(binary) => self.lower_binary_expr(binary, current, blocks, vars, None),
            Expr::Unary(unary) => {
                let operand = self.lower_expr(&unary.expr, current, blocks, vars);
                let Some(active) = operand.current else {
                    return operand;
                };
                let Some(result_type) = self.unary_result_type(unary.op, &operand.operand) else {
                    self.record_error("cannot lower dereference of a non-reference value", unary.span);
                    return operand;
                };
                let dest = self.new_var("tmp", result_type);
                let block = self.block_mut(blocks, active);
                block.instructions.push(IrInstruction::Unary { dest: dest.clone(), op: unary.op, operand: operand.operand });
                LoweredExpr { operand: IrOperand::Var(dest), current: Some(active) }
            }
            Expr::Call(call) => {
                let source_binding = match call.func.as_ref() {
                    Expr::Identifier(name) => self.call_param_types(name, &self.lower_call_target_name(name)).is_some(),
                    _ => false,
                };
                if !source_binding {
                    if let Some(lowered) = self.lower_allocated_call(call, current, blocks, vars) {
                        return lowered;
                    }
                    if let Expr::Identifier(path) = call.func.as_ref()
                        && let Some(lowered) = self.try_lower_enum_constructor_path(path, &call.args, current, blocks, vars, call.span)
                    {
                        return lowered;
                    }
                    if let Some(lowered) = self.try_lower_builtin_call(call, current, blocks, vars) {
                        return lowered;
                    }
                }
                let func = match call.func.as_ref() {
                    Expr::Identifier(name) => self.lower_call_target_name(name),
                    Expr::FieldAccess(field) => field.field.clone(),
                    _ => "__expr_call".to_string(),
                };
                let source_func = match call.func.as_ref() {
                    Expr::Identifier(name) => name.as_str(),
                    Expr::FieldAccess(field) => field.field.as_str(),
                    _ => "__expr_call",
                };
                let param_types = self.call_param_types(source_func, &func);
                let last_possible_assignment = call.args.iter().rposition(may_change_local);
                let mut active = current;
                let mut args = Vec::with_capacity(call.args.len());
                for (index, arg) in call.args.iter().enumerate() {
                    let later_arguments_can_write = last_possible_assignment.is_some_and(|last| last > index);
                    if let Some(argument) = self.inline_borrowed_argument(&func, index, arg, vars, later_arguments_can_write) {
                        args.push(argument);
                        continue;
                    }
                    let expected_type = param_types.as_ref().and_then(|params| params.get(index));
                    let lowered = if let Some(expected_ty) = expected_type {
                        self.lower_expr_with_expected_type(arg, expected_ty, active, blocks, vars)
                    } else {
                        self.lower_expr(arg, active, blocks, vars)
                    };
                    let Some(next) = lowered.current else {
                        return lowered;
                    };
                    active = next;
                    let operand = lowered.operand;
                    // A later argument can reassign a local before the call
                    // reads its slot. Capture the current by-value argument
                    // before lowering the next one. A scalar forwarding plan
                    // may discard the value after the argument is evaluated.
                    if later_arguments_can_write
                        && expected_type.is_some_and(|ty| !matches!(ty, IrType::Ref(_) | IrType::MutRef(_)))
                        && matches!(&operand, IrOperand::Var(var) if self.mutable_local_ids.contains(&var.id))
                        && !self.forwarding_discards_scalar_argument(&func, index)
                    {
                        let snapshot = self.materialize_owned_operand("argument_value", operand, self.block_mut(blocks, active));
                        args.push(InlineArgument::Owned(snapshot));
                        continue;
                    }
                    args.push(InlineArgument::Value(operand));
                }
                match self.call_return_type(source_func, &func) {
                    Some(Some(return_type)) => {
                        if let Some(inlined) = self.inline_helper_call(&func, &return_type, &args, active, blocks) {
                            return inlined;
                        }
                        let dest = self.new_var("call_tmp", return_type);
                        let args = self.materialize_call_arguments(args, &mut blocks[active.0]);
                        self.block_mut(blocks, active).instructions.push(IrInstruction::Call {
                            dest: Some(dest.clone()),
                            func: IrCallTarget::Function(func),
                            args,
                        });
                        LoweredExpr { operand: IrOperand::Var(dest), current: Some(active) }
                    }
                    Some(None) => {
                        if let Some(inlined) = self.inline_helper_call(&func, &IrType::Unit, &args, active, blocks) {
                            return inlined;
                        }
                        let args = self.materialize_call_arguments(args, &mut blocks[active.0]);
                        self.block_mut(blocks, active).instructions.push(IrInstruction::Call {
                            dest: None,
                            func: IrCallTarget::Function(func),
                            args,
                        });
                        LoweredExpr { operand: IrOperand::Const(IrConst::Unit), current: Some(active) }
                    }
                    None => {
                        self.record_error(format!("call '{}' has no known return type during IR lowering", source_func), call.span);
                        LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: Some(active) }
                    }
                }
            }
            Expr::ReadRef(read_ref) => self.lower_read_ref_expr(read_ref, current, blocks),
            Expr::Create(create) => self.lower_create_expr(create, current, blocks, vars),
            Expr::Consume(consume) => {
                let lowered = self.lower_consumed_cell(&consume.expr, current, blocks, vars);
                LoweredExpr { operand: IrOperand::Const(IrConst::Unit), current: lowered.current }
            }
            Expr::Destroy(destroy) => self.lower_destroy_expr(destroy, current, blocks, vars),
            Expr::Claim(claim) => self.lower_claim_expr(claim, current, blocks, vars),
            Expr::Settle(settle) => self.lower_settle_expr(settle, current, blocks, vars),
            Expr::CreateUnique(cu) => self.lower_create_unique_expr(cu, current, blocks, vars),
            Expr::ReplaceUnique(ru) => self.lower_replace_unique_expr(ru, current, blocks, vars),
            Expr::Assert(assert_expr) => self.lower_assert_expr(assert_expr, current, blocks, vars),
            Expr::Require(require_expr) => self.lower_require_expr(require_expr, current, blocks, vars),
            Expr::RequireBlock(require_block) => self.lower_require_block_expr(require_block, current, blocks, vars),
            Expr::Preserve(preserve_expr) => self.lower_preserve_expr(preserve_expr, current, blocks, vars),
            Expr::ReplaceRelation(relation) => self.lower_replace_relation(relation, current, blocks, vars),
            Expr::StructInit(init) => self.lower_struct_init(init, current, blocks, vars),
            Expr::FieldAccess(field) => self.lower_field_access(field, current, blocks, vars),
            Expr::Index(index) => {
                if let Some(lowered) = self.lower_allocated_index(index, current, blocks, vars) {
                    lowered
                } else {
                    self.lower_index_expr(index, current, blocks, vars)
                }
            }
            Expr::Block(stmts) => self.lower_tail_block_value(stmts, current, blocks, vars),
            Expr::If(if_expr) => self.lower_if_expr(if_expr, current, blocks, vars),
            Expr::Match(match_expr) => self.lower_match_expr(match_expr, current, blocks, vars),
            Expr::Cast(cast) => self.lower_cast_expr(cast, current, blocks, vars),
            Expr::Array(items) => self.lower_array_expr(items, current, blocks, vars),
            Expr::Tuple(items) => self.lower_tuple_expr(items, current, blocks, vars),
            Expr::String(_) => {
                self.record_error("string literals are only supported in metadata positions such as assert messages", Span::default());
                LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: Some(current) }
            }
            Expr::ByteString(bytes) => LoweredExpr {
                operand: IrOperand::Const(IrConst::Array(bytes.iter().copied().map(IrConst::U8).collect())),
                current: Some(current),
            },
            Expr::Range(_) => {
                self.record_error("range expressions are only supported as for-loop iterables", Span::default());
                LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: Some(current) }
            }
            Expr::StdlibCall(call) => self.lower_stdlib_call(call, current, blocks, vars),
        }
    }

    pub(super) fn lower_vec_constructor_expr(
        &mut self,
        collection_type: IrType,
        current: BlockId,
        blocks: &mut [IrBlock],
    ) -> LoweredExpr {
        let dest = self.new_var("vec_new_tmp", collection_type.clone());
        self.block_mut(blocks, current).instructions.push(IrInstruction::CollectionNew {
            dest: dest.clone(),
            ty: collection_type,
            capacity: None,
        });
        LoweredExpr { operand: IrOperand::Var(dest), current: Some(current) }
    }

    pub(super) fn lower_binary_expr(
        &mut self,
        binary: &BinaryExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
        requirement: Option<Span>,
    ) -> LoweredExpr {
        let (left, right, mut active) = match self.lower_binary_operands(binary, current, blocks, vars) {
            Ok(values) => values,
            Err(terminated) => return terminated,
        };
        let left_record = self.comparison_record_name(&self.operand_type(&left));
        let right_record = self.comparison_record_name(&self.operand_type(&right));
        let equality = matches!(binary.op, BinaryOp::Eq | BinaryOp::Ne);
        let mut combined = IrOperand::Const(IrConst::Bool(true));

        if equality && let (Some(name), Some(_)) = (left_record, right_record) {
            let Some(fields) = self.lower_record_equalities(&name, &left, &right, active, blocks, binary.span) else {
                return LoweredExpr { operand: IrOperand::Const(IrConst::Unit), current: None };
            };
            if let Some(span) = requirement.filter(|_| !fields.is_empty()) {
                let left_text = crate::fmt::format_expression(&binary.left);
                let right_text = crate::fmt::format_expression(&binary.right);
                for (field, condition) in fields {
                    let statement = format!("{left_text}.{field} == {right_text}.{field}");
                    active = self.lower_requirement(condition, active, blocks, statement, span);
                    let root = field.split('.').next().expect("field path has a root");
                    if [&left, &right].into_iter().any(|operand| {
                        matches!(operand, IrOperand::Var(var) if !self.is_mutable_value_aggregate(var)
                            && self.record_update_copied_fields.get(&var.id).is_some_and(|fields| fields.contains(root)))
                    }) {
                        self.enforced_claims.last_mut().expect("require records a claim").preserved_record_field = Some(field);
                    }
                }
                return LoweredExpr { operand: IrOperand::Const(IrConst::Bool(true)), current: Some(active) };
            }
            for (_, condition) in fields {
                combined = if matches!(combined, IrOperand::Const(IrConst::Bool(true))) {
                    condition
                } else {
                    self.emit_binary_value(BinaryOp::And, combined, condition, active, blocks)
                };
            }
            if binary.op == BinaryOp::Ne {
                combined = self.emit_binary_value(BinaryOp::Eq, combined, IrOperand::Const(IrConst::Bool(false)), active, blocks);
            }
        } else {
            combined = self.emit_binary_value(binary.op, left, right, active, blocks);
        }

        if let Some(span) = requirement {
            let statement = crate::fmt::format_expression(&Expr::Binary(binary.clone()));
            active = self.lower_requirement(combined, active, blocks, statement, span);
            combined = IrOperand::Const(IrConst::Bool(true));
        }
        LoweredExpr { operand: combined, current: Some(active) }
    }

    fn comparison_record_name(&self, ty: &IrType) -> Option<String> {
        if let Some(schema) = crate::cell_data_view::ir_schema(ty) {
            return Some(schema.to_owned());
        }
        let IrType::Named(name) = ty else { return None };
        (self.type_kinds.get(name) == Some(&IrTypeKind::Struct)).then(|| name.clone())
    }

    fn lower_record_equalities(
        &mut self,
        name: &str,
        left: &IrOperand,
        right: &IrOperand,
        active: BlockId,
        blocks: &mut [IrBlock],
        span: Span,
    ) -> Option<Vec<(String, IrOperand)>> {
        let mut equalities = Vec::new();
        let Some(fields) = self.type_field_order.get(name).cloned() else {
            self.record_error("record equality requires a resolved field layout", span);
            return None;
        };
        for field in fields {
            if self.type_fields.get(name).and_then(|fields| fields.get(&field)) == Some(&IrType::Unit) {
                continue;
            }
            let left = self.lower_match_field(left, &field, active, blocks, span)?;
            let right = self.lower_match_field(right, &field, active, blocks, span)?;
            if let Some(record) = self.comparison_record_name(&self.operand_type(&left)) {
                let nested = self.lower_record_equalities(&record, &left, &right, active, blocks, span)?;
                equalities.extend(nested.into_iter().map(|(path, condition)| (format!("{field}.{path}"), condition)));
            } else {
                equalities.push((field, self.emit_binary_value(BinaryOp::Eq, left, right, active, blocks)));
            }
        }
        Some(equalities)
    }

    fn emit_binary_value(
        &mut self,
        op: BinaryOp,
        left: IrOperand,
        right: IrOperand,
        active: BlockId,
        blocks: &mut [IrBlock],
    ) -> IrOperand {
        let dest = self.new_var("tmp", self.binary_result_type_for_operands(op, &left, &right));
        self.block_mut(blocks, active).instructions.push(IrInstruction::Binary { dest: dest.clone(), op, left, right });
        IrOperand::Var(dest)
    }

    pub(super) fn snapshot_binary_left(
        &mut self,
        operand: IrOperand,
        right: &Expr,
        active: BlockId,
        blocks: &mut [IrBlock],
    ) -> IrOperand {
        // A mutable local operand names a slot. Read its current value before
        // evaluating a right operand that may change the slot.
        if matches!(&operand, IrOperand::Var(var) if self.mutable_local_ids.contains(&var.id)) && may_change_local(right) {
            let snapshot = self.materialize_owned_operand("binary_left", operand, self.block_mut(blocks, active));
            return IrOperand::Var(snapshot);
        }
        operand
    }

    fn lower_binary_operands(
        &mut self,
        binary: &BinaryExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Result<(IrOperand, IrOperand, BlockId), LoweredExpr> {
        if let Expr::Integer(left_value) = binary.left.as_ref() {
            let right = self.lower_expr(&binary.right, current, blocks, vars);
            let Some(active) = right.current else {
                return Err(right);
            };
            let right_ty = self.operand_type(&right.operand);
            let left = if matches!(binary.op, BinaryOp::Shl | BinaryOp::Shr) {
                LoweredExpr { operand: IrOperand::Const(Self::default_integer_const(*left_value)), current: Some(active) }
            } else {
                self.integer_operand_for_expected_type(*left_value, &right_ty, self.block_mut(blocks, active))
                    .map(|operand| LoweredExpr { operand, current: Some(active) })
                    .unwrap_or_else(|| LoweredExpr {
                        operand: IrOperand::Const(Self::default_integer_const(*left_value)),
                        current: Some(active),
                    })
            };
            Ok((left.operand, right.operand, active))
        } else {
            let left = self.lower_expr(&binary.left, current, blocks, vars);
            let Some(active) = left.current else {
                return Err(left);
            };
            let left = self.snapshot_binary_left(left.operand, &binary.right, active, blocks);
            let right = if let Expr::Integer(right_value) = binary.right.as_ref() {
                let left_ty = self.operand_type(&left);
                if matches!(binary.op, BinaryOp::Shl | BinaryOp::Shr) {
                    LoweredExpr { operand: IrOperand::Const(Self::default_integer_const(*right_value)), current: Some(active) }
                } else {
                    self.integer_operand_for_expected_type(*right_value, &left_ty, self.block_mut(blocks, active))
                        .map(|operand| LoweredExpr { operand, current: Some(active) })
                        .unwrap_or_else(|| LoweredExpr {
                            operand: IrOperand::Const(Self::default_integer_const(*right_value)),
                            current: Some(active),
                        })
                }
            } else {
                self.lower_expr(&binary.right, active, blocks, vars)
            };
            let Some(active) = right.current else {
                return Err(right);
            };
            Ok((left, right.operand, active))
        }
    }
}

fn may_change_local(expr: &Expr) -> bool {
    match expr {
        Expr::Integer(_) | Expr::Bool(_) | Expr::String(_) | Expr::ByteString(_) | Expr::Identifier(_) => false,
        Expr::Binary(value) => may_change_local(&value.left) || may_change_local(&value.right),
        Expr::Unary(value) => may_change_local(&value.expr),
        Expr::Cast(value) => may_change_local(&value.expr),
        Expr::FieldAccess(value) => may_change_local(&value.expr),
        Expr::Index(value) => may_change_local(&value.expr) || may_change_local(&value.index),
        Expr::Array(values) | Expr::Tuple(values) => values.iter().any(may_change_local),
        _ => true,
    }
}
