use super::{BlockId, IrBlock, IrConst, IrEnforcedClaim, IrGenerator, IrOperand, IrTerminator, IrVar, LoweredExpr};
use crate::ast::{AssertExpr, BinaryOp, Expr, RequireExpr};
use crate::error::Span;
use crate::runtime_errors::CellScriptRuntimeError;
use std::collections::HashMap;

impl IrGenerator<'_> {
    pub(super) fn lower_assert_expr(
        &mut self,
        assert_expr: &AssertExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> LoweredExpr {
        let lowered_cond = self.lower_expr(&assert_expr.condition, current, blocks, vars);
        let Some(active) = lowered_cond.current else {
            return lowered_cond;
        };
        let cond = lowered_cond.operand;

        let ok_block = self.push_block(blocks);
        let fail_block = self.push_block(blocks);
        self.block_mut(blocks, active).terminator = IrTerminator::Branch { cond, then_block: ok_block, else_block: fail_block };
        self.block_mut(blocks, fail_block).terminator = IrTerminator::Return(Some(self.fail_closed_return_operand()));
        self.block_mut(blocks, fail_block).failure = Some(CellScriptRuntimeError::AssertionFailed.into());

        LoweredExpr { operand: IrOperand::Const(IrConst::Unit), current: Some(ok_block) }
    }

    pub(super) fn lower_require_expr(
        &mut self,
        require_expr: &RequireExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> LoweredExpr {
        let condition_span = require_expr.condition.span();
        let claim_span = if condition_span.end > require_expr.span.start {
            Span::new(require_expr.span.start, condition_span.end, require_expr.span.line, require_expr.span.column)
        } else {
            require_expr.span
        };
        // Predicate evaluation can itself fail. Attach the mapping only to
        // the final false edge, never to a failure raised during evaluation.
        if let Some(failure) = &require_expr.failure {
            let first_call = self.trusted_external_calls.len();
            let condition = self.lower_expr(&require_expr.condition, current, blocks, vars);
            if require_expr.child_verifier().is_some() {
                match &mut self.trusted_external_calls[first_call..] {
                    [call]
                        if call.operation == "spawn-wait"
                            && matches!(call.adapter.as_str(), "hex4-v1" | "no-args-v1")
                            && matches!(condition.operand, IrOperand::Const(IrConst::Unit)) =>
                    {
                        call.child_rejection = Some(failure.clone());
                    }
                    _ => self.record_error("expected one resolved, hash-bound returning verifier", require_expr.span),
                }
                return LoweredExpr { operand: IrOperand::Const(IrConst::Bool(true)), current: condition.current };
            }
            let Some(active) = condition.current else { return condition };
            let next = self.lower_requirement_with_failure(
                condition.operand,
                active,
                blocks,
                crate::fmt::format_expression(&require_expr.condition),
                claim_span,
                Some(failure),
            );
            return LoweredExpr { operand: IrOperand::Const(IrConst::Bool(true)), current: Some(next) };
        }
        self.lower_require_condition(&require_expr.condition, current, blocks, vars, claim_span)
    }

    pub(super) fn lower_require_condition(
        &mut self,
        condition: &Expr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
        claim_span: Span,
    ) -> LoweredExpr {
        if let Expr::Binary(binary) = condition
            && binary.op == BinaryOp::Eq
        {
            return self.lower_binary_expr(binary, current, blocks, vars, Some(claim_span));
        }
        let lowered_cond = self.lower_expr(condition, current, blocks, vars);
        let Some(active) = lowered_cond.current else {
            return lowered_cond;
        };
        let cond = lowered_cond.operand;
        let ok_block = self.lower_requirement(cond, active, blocks, crate::fmt::format_expression(condition), claim_span);
        LoweredExpr { operand: IrOperand::Const(IrConst::Bool(true)), current: Some(ok_block) }
    }

    pub(super) fn lower_requirement(
        &mut self,
        cond: IrOperand,
        active: BlockId,
        blocks: &mut Vec<IrBlock>,
        statement: String,
        span: Span,
    ) -> BlockId {
        self.lower_requirement_with_failure(cond, active, blocks, statement, span, None)
    }

    pub(super) fn lower_requirement_with_failure(
        &mut self,
        cond: IrOperand,
        active: BlockId,
        blocks: &mut Vec<IrBlock>,
        statement: String,
        span: Span,
        failure: Option<&crate::ast::ProtocolFailure>,
    ) -> BlockId {
        let ok_block = self.push_block(blocks);
        let fail_block = self.push_block(blocks);
        self.block_mut(blocks, active).terminator = IrTerminator::Branch { cond, then_block: ok_block, else_block: fail_block };
        let result = match failure {
            Some(value) if !self.lowering_lock_entry => IrOperand::Const(IrConst::U64(value.code())),
            _ => self.fail_closed_return_operand(),
        };
        let rejected = self.block_mut(blocks, fail_block);
        rejected.terminator = IrTerminator::Return(Some(result));
        rejected.failure = Some(match failure {
            Some(value) => super::IrFailure::Protocol(std::sync::Arc::new(value.clone())),
            None => CellScriptRuntimeError::AssertionFailed.into(),
        });
        self.enforced_claims.push(IrEnforcedClaim {
            statement,
            condition_block: active,
            following_conditions: Vec::new(),
            success_block: ok_block,
            failure_block: fail_block,
            span,
            preserved_record_field: None,
        });
        ok_block
    }

    pub(super) fn fail_closed_return_operand(&self) -> IrOperand {
        self.fail_closed_runtime_return_operand(CellScriptRuntimeError::AssertionFailed)
    }

    pub(super) fn fail_closed_runtime_return_operand(&self, error: CellScriptRuntimeError) -> IrOperand {
        if self.lowering_lock_entry {
            IrOperand::Const(IrConst::Bool(false))
        } else {
            IrOperand::Const(IrConst::U64(error.code()))
        }
    }
}
