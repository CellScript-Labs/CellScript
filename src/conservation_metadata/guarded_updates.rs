//! Evidence for a checked, one-input field update. The caller also requires
//! complete output-field and Lock verification. No transfer, destination or
//! cross-Cell balance is inferred from the numerical relation.
use crate::ast::{BinaryOp, ParamSource};
use crate::ir::{self, BlockId, IrBody, IrInstruction as Inst, IrOperand::Var, IrParam, IrTerminator as Term, IrType, IrVar};

/// A local with multiple definitions may have arrived from another branch.
fn definition(body: &IrBody, id: usize) -> Option<(BlockId, &Inst)> {
    let mut definitions = body
        .blocks
        .iter()
        .flat_map(|block| block.instructions.iter().filter(move |inst| ir::defines_local(inst, id)).map(move |inst| (block.id, inst)));
    let first = definitions.next()?;
    definitions.next().is_none().then_some(first)
}

fn input_field<'a>(body: &'a IrBody, input: usize, value: &IrVar) -> Option<&'a str> {
    let (_, Inst::FieldAccess { obj: Var(cell), field, .. }) = definition(body, value.id)? else { return None };
    (cell.id == input && value.ty == IrType::U64).then_some(field)
}

// Require the positive edge of the comparison to be the only way into
// the subtraction block. An earlier comparison of another local, an OR,
// a reversed predicate or an alternate predecessor cannot prove the bound.
fn guarded_subtraction<'a>(body: &'a IrBody, result: &IrVar) -> Option<(&'a IrVar, &'a IrVar)> {
    let (success, Inst::Binary { op: BinaryOp::Sub, left: Var(x), right: Var(y), .. }) = definition(body, result.id)? else {
        return None;
    };
    if result.ty != IrType::U64 || x.ty != IrType::U64 || y.ty != IrType::U64 {
        return None;
    }
    let (high, low, _) = checked_guard(body, success)?;
    (high.id == x.id && low.id == y.id).then_some((x, y))
}

// Normalize both orders of a required unsigned comparison. The final
// component distinguishes a strict inequality from an inclusive bound.
fn checked_guard(body: &IrBody, success: BlockId) -> Option<(&IrVar, &IrVar, bool)> {
    if body.blocks.first()?.id == success {
        return None;
    }
    let mut incoming = body.blocks.iter().filter(|b| match b.terminator {
        Term::Jump(target) => target == success,
        Term::Branch { then_block, else_block, .. } => then_block == success || else_block == success,
        Term::Return(_) => false,
    });
    let guard = incoming.next()?;
    let Term::Branch { cond: Var(cond), then_block, else_block } = &guard.terminator else { return None };
    if incoming.next().is_some()
        || *then_block != success
        || *else_block == success
        || !body.blocks.iter().any(|b| b.id == *else_block && b.failure.is_some())
        || !body.enforced_claims.iter().any(|c| {
            c.condition_block == guard.id
                && c.following_conditions.is_empty()
                && c.success_block == success
                && c.failure_block == *else_block
        })
    {
        return None;
    }
    let (block, Inst::Binary { op, left: Var(left), right: Var(right), .. }) = definition(body, cond.id)? else {
        return None;
    };
    if block != guard.id || left.ty != IrType::U64 || right.ty != IrType::U64 {
        return None;
    }
    match op {
        BinaryOp::Ge | BinaryOp::Gt => Some((left, right, *op == BinaryOp::Gt)),
        BinaryOp::Le | BinaryOp::Lt => Some((right, left, *op == BinaryOp::Lt)),
        _ => None,
    }
}

fn preserved_bound(body: &IrBody, input: usize, field: &str, bound: &IrVar, output: &ir::CreatePattern) -> bool {
    let Some(name) = input_field(body, input, bound) else { return false };
    name != field
        && output
            .fields
            .iter()
            .any(|(dest, value)| dest == name && matches!(value, Var(var) if input_field(body, input, var) == Some(name)))
}

// For start <= point < end, the elapsed fraction is in [0,1).
// The unsigned quotient of the scaled numerator is bounded by the
// preserved limit. This proves the field bound only, not that the
// multiplication is exact or that another recipient was paid.
fn proportional_bound(body: &IrBody, input: usize, field: &str, value: &IrVar, output: &ir::CreatePattern) -> bool {
    let Some((_, Inst::Binary { op: BinaryOp::Div, left: Var(product), right: Var(period), .. })) = definition(body, value.id) else {
        return false;
    };
    let Some((_, Inst::Binary { op: BinaryOp::Mul, left: Var(limit), right: Var(elapsed), .. })) = definition(body, product.id) else {
        return false;
    };
    let Some((at, Inst::Binary { op: BinaryOp::Sub, left: Var(point), right: Var(start), .. })) = definition(body, elapsed.id) else {
        return false;
    };
    let Some((period_block, Inst::Binary { op: BinaryOp::Sub, left: Var(end), right: Var(origin), .. })) = definition(body, period.id)
    else {
        return false;
    };
    if at != period_block
        || start.id != origin.id
        || [product, elapsed, period].iter().any(|v| v.ty != IrType::U64)
        || !preserved_bound(body, input, field, limit, output)
        || !preserved_bound(body, input, field, start, output)
        || !preserved_bound(body, input, field, end, output)
        || definition(body, point.id).is_none()
    {
        return false;
    }
    let blocks = body.blocks.iter().map(|b| (b.id.0, b)).collect();
    let mut low = false;
    let mut high = false;
    for claim in &body.enforced_claims {
        let success = claim.success_block;
        let Some((greater, lesser, strict)) = checked_guard(body, success) else { continue };
        let lower = greater.id == point.id && lesser.id == start.id;
        let upper = strict && greater.id == end.id && lesser.id == point.id;
        if (lower || upper) && super::control_flow::dominates(body, &blocks, success.0, at.0) {
            low |= lower;
            high |= upper;
        }
    }
    low && high
}

pub(super) fn checked(
    body: &IrBody,
    params: &[IrParam],
    input: usize,
    field: &str,
    result: &IrVar,
    output: &ir::CreatePattern,
) -> bool {
    match definition(body, result.id) {
        // Direct completion to a preserved bound after before.used < before.limit.
        Some((_, Inst::FieldAccess { .. })) if preserved_bound(body, input, field, result, output) => body.blocks.iter().any(|b| {
            let Some((limit, prior, true)) = checked_guard(body, b.id) else { return false };
            limit.id == result.id
                && input_field(body, input, prior) == Some(field)
                && b.instructions.iter().any(|inst| {
                    matches!(inst, Inst::Create { pattern, .. }
                        if pattern.ty == output.ty && pattern.binding == output.binding
                        && pattern.fields.iter().any(|(name, value)| name == field && matches!(value, Var(v) if v.id == result.id)))
                })
        }),
        // remaining = before.remaining - quantity
        Some((_, Inst::Binary { op: BinaryOp::Sub, .. })) => {
            let Some((current, amount)) = guarded_subtraction(body, result) else { return false };
            input_field(body, input, current) == Some(field)
                && params.iter().any(|p| p.binding.id == amount.id && p.source == ParamSource::Witness && !p.is_mut)
                && !body.blocks.iter().flat_map(|block| &block.instructions).any(|inst| ir::defines_local(inst, amount.id))
        }
        // used = before.used + (before.limit - before.used). The guard
        // proves both that the difference fits and that the sum fits.
        Some((_, Inst::Binary { op: BinaryOp::Add, left: Var(current), right: Var(delta), .. })) => {
            let Some((limit, prior)) = guarded_subtraction(body, delta) else { return false };
            current.id == prior.id
                && input_field(body, input, current) == Some(field)
                && (input_field(body, input, limit).is_some() || proportional_bound(body, input, field, limit, output))
        }
        _ => false,
    }
}
