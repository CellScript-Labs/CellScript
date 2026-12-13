use super::{
    checked_cast_range, unsigned_ir_bits, BlockId, CheckedCastRange, IrBlock, IrConst, IrGenerator, IrInstruction, IrOperand,
    IrTerminator, IrType, IrVar, LoweredExpr,
};
use crate::ast::{checked_negative_i32, BinaryOp, CastExpr, Expr, UnaryOp};
use crate::runtime_errors::CellScriptRuntimeError;
use std::collections::HashMap;

pub(super) fn scalar(ty: &IrType) -> bool {
    matches!(ty, IrType::U8 | IrType::U16 | IrType::U32 | IrType::I32 | IrType::U64 | IrType::U128 | IrType::Bool)
}

impl IrConst {
    pub(super) fn ty(&self) -> IrType {
        match self {
            IrConst::U8(_) => IrType::U8,
            IrConst::U16(_) => IrType::U16,
            IrConst::U32(_) => IrType::U32,
            IrConst::U64(_) => IrType::U64,
            IrConst::U128(_) => IrType::U128,
            IrConst::Unit => IrType::Unit,
            IrConst::Bool(_) => IrType::Bool,
            IrConst::Address(_) => IrType::Address,
            IrConst::Hash(_) => IrType::Hash,
            IrConst::Array(items) => IrType::Array(Box::new(IrType::U8), items.len()),
        }
    }
}

impl IrOperand {
    pub(super) fn ty(&self) -> IrType {
        match self {
            Self::Var(var) => var.ty.clone(),
            Self::Const(value) => value.ty(),
        }
    }
}

impl IrGenerator<'_> {
    pub(super) fn const_type(&self, value: &IrConst) -> IrType {
        value.ty()
    }

    pub(super) fn default_integer_const(value: u128) -> IrConst {
        u64::try_from(value).map(IrConst::U64).unwrap_or(IrConst::U128(value))
    }

    pub(super) fn integer_const_for_expected_type(value: u128, expected_ty: &IrType) -> Option<IrConst> {
        match expected_ty {
            IrType::U8 => u8::try_from(value).ok().map(IrConst::U8),
            IrType::U16 => u16::try_from(value).ok().map(IrConst::U16),
            IrType::U32 => u32::try_from(value).ok().map(IrConst::U32),
            IrType::I32 => i32::try_from(value).ok().map(|value| IrConst::U32(value as u32)),
            IrType::U64 => u64::try_from(value).ok().map(IrConst::U64),
            IrType::U128 => Some(IrConst::U128(value)),
            IrType::Named(name) if name == "usize" => u64::try_from(value).ok().map(IrConst::U64),
            IrType::Named(name) if name == "isize" => {
                i64::try_from(value).ok().and_then(|_| u64::try_from(value).ok()).map(IrConst::U64)
            }
            _ => None,
        }
    }

    pub(super) fn integer_operand_for_expected_type(
        &mut self,
        value: u128,
        expected_ty: &IrType,
        block: &mut IrBlock,
    ) -> Option<IrOperand> {
        let value = Self::integer_const_for_expected_type(value, expected_ty)?;
        Some(self.typed_integer_operand("i32_literal", value, expected_ty, block))
    }

    pub(super) fn contextual_integer_operand(&mut self, expr: &Expr, expected_ty: &IrType, block: &mut IrBlock) -> Option<IrOperand> {
        if let Expr::Integer(value) = expr {
            return self.integer_operand_for_expected_type(*value, expected_ty, block);
        }
        if *expected_ty != IrType::I32 {
            return None;
        }
        self.negative_i32_operand(expr.negated_integer_magnitude()?, block)
    }

    pub(super) fn negative_i32_operand(&mut self, magnitude: u128, block: &mut IrBlock) -> Option<IrOperand> {
        let expected_ty = &IrType::I32;
        let value = checked_negative_i32(magnitude)?;
        // The checked IR represents negative i32 values with signed
        // arithmetic. A LoadConst carrying an arbitrary U32 bit pattern
        // would leave the sign bit unextended and has no checker admission.
        let magnitude = self.typed_integer_operand("i32_literal", IrConst::U32(value.saturating_abs() as u32), expected_ty, block);
        let negative = self.new_var("negative_literal", IrType::I32);
        block.instructions.push(IrInstruction::Unary { dest: negative.clone(), op: UnaryOp::Neg, operand: magnitude });
        if value != i32::MIN {
            return Some(IrOperand::Var(negative));
        }

        let one = self.typed_integer_operand("i32_literal", IrConst::U32(1), expected_ty, block);
        let minimum = self.new_var("i32_minimum", IrType::I32);
        block.instructions.push(IrInstruction::Binary {
            dest: minimum.clone(),
            op: BinaryOp::Sub,
            left: IrOperand::Var(negative),
            right: one,
        });
        Some(IrOperand::Var(minimum))
    }

    pub(super) fn typed_integer_operand(
        &mut self,
        name: &str,
        value: IrConst,
        expected_ty: &IrType,
        block: &mut IrBlock,
    ) -> IrOperand {
        // The constant encoding has no signed variant. Preserve the contextual
        // i32 type in a LoadConst destination before assignment, arithmetic or
        // helper transport can mistake its U32 encoding for an unsigned value.
        let value = IrOperand::Const(value);
        if *expected_ty == IrType::I32 {
            IrOperand::Var(self.materialize_operand_with_type(name, value, IrType::I32, block))
        } else if matches!(expected_ty, IrType::Named(name) if name == "usize") {
            let literal = self.new_var("usize_literal", expected_ty.clone());
            block.instructions.push(IrInstruction::Move { dest: literal.clone(), src: value });
            IrOperand::Var(literal)
        } else {
            value
        }
    }

    pub(super) fn binary_result_type_for_operands(&self, op: BinaryOp, left: &IrOperand, right: &IrOperand) -> IrType {
        match op {
            BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => IrType::Bool,
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::Mod
            | BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor => {
                let left_ty = self.operand_type(left);
                let right_ty = self.operand_type(right);
                if left_ty == right_ty {
                    left_ty
                } else if let Some(ty) = Self::unsigned_widening_result_ir_type(&left_ty, &right_ty) {
                    ty
                } else {
                    IrType::U64
                }
            }
            BinaryOp::And | BinaryOp::Or => IrType::Bool,
            BinaryOp::Shl | BinaryOp::Shr => self.operand_type(left),
        }
    }

    fn unsigned_widening_rank_ir(ty: &IrType) -> Option<u8> {
        match ty {
            IrType::U8 => Some(0),
            IrType::U16 => Some(1),
            IrType::U32 => Some(2),
            IrType::U64 => Some(3),
            IrType::U128 => Some(4),
            IrType::Named(name) if name == "usize" => Some(3),
            _ => None,
        }
    }

    fn unsigned_ir_type_for_rank(rank: u8) -> IrType {
        match rank {
            0 => IrType::U8,
            1 => IrType::U16,
            2 => IrType::U32,
            3 => IrType::U64,
            _ => IrType::U128,
        }
    }

    fn unsigned_widening_result_ir_type(left_ty: &IrType, right_ty: &IrType) -> Option<IrType> {
        let left_rank = Self::unsigned_widening_rank_ir(left_ty)?;
        let right_rank = Self::unsigned_widening_rank_ir(right_ty)?;
        Some(Self::unsigned_ir_type_for_rank(left_rank.max(right_rank)))
    }

    pub(super) fn unary_result_type(&self, op: UnaryOp, operand: &IrOperand) -> Option<IrType> {
        let operand_type = match operand {
            IrOperand::Var(var) => var.ty.clone(),
            IrOperand::Const(value) => self.const_type(value),
        };
        Some(match op {
            UnaryOp::Not => IrType::Bool,
            UnaryOp::Neg => operand_type,
            UnaryOp::Ref => IrType::Ref(Box::new(operand_type)),
            UnaryOp::Deref => match operand_type {
                IrType::Ref(inner) | IrType::MutRef(inner) => *inner,
                _ => return None,
            },
        })
    }

    pub(super) fn lower_cast_expr(
        &mut self,
        cast: &CastExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> LoweredExpr {
        let target_ty = self.convert_type(&cast.ty);
        if let Some(operand) = self.contextual_integer_operand(&cast.expr, &target_ty, self.block_mut(blocks, current)) {
            return LoweredExpr { operand, current: Some(current) };
        }

        let lowered = self.lower_expr(&cast.expr, current, blocks, vars);
        let Some(mut active) = lowered.current else {
            return lowered;
        };
        let mut operand = lowered.operand;
        if operand.ty() == IrType::I32 && unsigned_ir_bits(&target_ty).is_some_and(|width| width < 32) {
            // Establish nonnegativity before applying the existing unsigned
            // upper-bound check for a target smaller than i32.
            (operand, active) = self.lower_checked_cast(operand, IrType::U64, CheckedCastRange::Nonnegative, active, blocks);
        }
        let source = operand.ty();
        if let Some(range) = checked_cast_range(&source, &target_ty) {
            (operand, active) = self.lower_checked_cast(operand, target_ty, range, active, blocks);
        } else if (source != target_ty
            && unsigned_ir_bits(&source).zip(unsigned_ir_bits(&target_ty)).is_some_and(|(source, target)| target >= source))
            || (target_ty == IrType::I32 && unsigned_ir_bits(&source).is_some_and(|width| width < 31))
        {
            // Widening retains the target type for subsequent operations.
            let cast_value = self.new_var("cast_value", target_ty);
            self.block_mut(blocks, active).instructions.push(IrInstruction::Move { dest: cast_value.clone(), src: operand });
            operand = IrOperand::Var(cast_value);
        }
        LoweredExpr { operand, current: Some(active) }
    }

    fn lower_checked_cast(
        &mut self,
        operand: IrOperand,
        target: IrType,
        range: CheckedCastRange,
        active: BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> (IrOperand, BlockId) {
        let source = operand.ty();
        let operand = if matches!(operand, IrOperand::Const(_)) {
            IrOperand::Var(self.materialize_operand_with_type("cast_source", operand, source, self.block_mut(blocks, active)))
        } else {
            operand
        };
        let (op, limit) = match range {
            CheckedCastRange::AtMost(maximum) => (BinaryOp::Le, IrOperand::Const(maximum)),
            CheckedCastRange::Nonnegative => {
                (BinaryOp::Ge, self.typed_integer_operand("cast_zero", IrConst::U32(0), &IrType::I32, self.block_mut(blocks, active)))
            }
        };
        let condition = self.new_var("cast_fits", IrType::Bool);
        self.block_mut(blocks, active).instructions.push(IrInstruction::Binary {
            dest: condition.clone(),
            op,
            left: operand.clone(),
            right: limit,
        });

        let ok_block = self.push_block(blocks);
        let fail_block = self.push_block(blocks);
        self.block_mut(blocks, active).terminator =
            IrTerminator::Branch { cond: IrOperand::Var(condition), then_block: ok_block, else_block: fail_block };
        self.block_mut(blocks, fail_block).terminator =
            IrTerminator::Return(Some(self.fail_closed_runtime_return_operand(CellScriptRuntimeError::NumericOrDiscriminantInvalid)));
        self.block_mut(blocks, fail_block).failure = Some(CellScriptRuntimeError::NumericOrDiscriminantInvalid.into());

        let cast_value = self.new_var("cast_value", target);
        self.block_mut(blocks, ok_block).instructions.push(IrInstruction::Move { dest: cast_value.clone(), src: operand });
        (IrOperand::Var(cast_value), ok_block)
    }
}
