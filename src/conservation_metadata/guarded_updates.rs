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
    if result.ty != IrType::U64 || x.ty != IrType::U64 || y.ty != IrType::U64 || body.blocks.first()?.id == success {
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
    let (block, Inst::Binary { op: BinaryOp::Gt | BinaryOp::Ge, left: Var(left), right: Var(right), .. }) = definition(body, cond.id)?
    else {
        return None;
    };
    (block == guard.id && left.id == x.id && right.id == y.id).then_some((x, y))
}

pub(super) fn checked(body: &IrBody, params: &[IrParam], input: usize, field: &str, result: &IrVar) -> bool {
    match definition(body, result.id) {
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
            current.id == prior.id && input_field(body, input, current) == Some(field) && input_field(body, input, limit).is_some()
        }
        _ => false,
    }
}
