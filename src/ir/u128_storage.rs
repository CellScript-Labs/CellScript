//! Fixed-width producers that write both limbs into their local value buffer.

use std::{collections::HashSet, convert::Infallible};

use super::{type_visit::visit_instruction_variable_accesses, BinaryOp, IrBody, IrInstruction, IrParam, IrType, IrVar, ParamSource};

pub(crate) fn readonly_witness_u128(param: &IrParam) -> bool {
    param.ty == IrType::U128 && readonly_witness_integer(param)
}

pub(super) fn readonly_witness_integer(param: &IrParam) -> bool {
    (param.ty == IrType::U128 || narrow_unsigned(&param.ty))
        && matches!(param.source, ParamSource::Default | ParamSource::Witness)
        && !param.is_mut
        && !param.is_ref
        && !param.is_read_ref
}

pub(super) fn narrow_unsigned(ty: &IrType) -> bool {
    matches!(ty, IrType::U8 | IrType::U16 | IrType::U32 | IrType::U64)
}

pub(crate) fn exclude_written_u128_locals(body: &IrBody, locals: &mut HashSet<usize>) {
    if locals.is_empty() {
        return;
    }
    visit_written_u128_locals(body, |id| {
        locals.remove(&id);
    });
}

pub(crate) fn visit_written_u128_locals(body: &IrBody, mut visit: impl FnMut(usize)) {
    for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
        visit_instruction_variable_accesses(instruction, |var, written| {
            if written && var.ty == IrType::U128 {
                visit(var.id);
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
    }
}

pub(super) fn u128_pair_result_type(op: BinaryOp) -> Option<IrType> {
    match op {
        BinaryOp::Add
        | BinaryOp::Sub
        | BinaryOp::Mul
        | BinaryOp::Div
        | BinaryOp::Mod
        | BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor => Some(IrType::U128),
        BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => Some(IrType::Bool),
        BinaryOp::Shl | BinaryOp::Shr | BinaryOp::And | BinaryOp::Or => None,
    }
}

pub(crate) fn materialized_u128_destination(instruction: &IrInstruction) -> Option<&IrVar> {
    let dest = match instruction {
        IrInstruction::LoadConst { dest, .. } | IrInstruction::Move { dest, .. } => dest,
        IrInstruction::Binary { dest, op, .. }
            if u128_pair_result_type(*op) == Some(IrType::U128) || matches!(op, BinaryOp::Shl | BinaryOp::Shr) =>
        {
            dest
        }
        _ => return None,
    };
    (dest.ty == IrType::U128).then_some(dest)
}

pub(crate) fn owned_u128_locals(body: &IrBody, params: &[IrParam]) -> HashSet<usize> {
    owned_u128_locals_with(body, params, |_| None)
}

pub(super) fn owned_u128_locals_with(
    body: &IrBody,
    params: &[IrParam],
    additional: impl for<'a> Fn(&'a IrInstruction) -> Option<&'a IrVar>,
) -> HashSet<usize> {
    let mut owned = HashSet::new();
    let mut other = params.iter().filter(|param| param.ty == IrType::U128).map(|param| param.binding.id).collect::<HashSet<_>>();
    for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
        if let Some(dest) = materialized_u128_destination(instruction).or_else(|| additional(instruction)) {
            owned.insert(dest.id);
        } else {
            visit_instruction_variable_accesses(instruction, |var, written| {
                if written && var.ty == IrType::U128 {
                    other.insert(var.id);
                }
                Ok::<_, Infallible>(())
            })
            .unwrap();
        }
    }
    owned.retain(|id| !other.contains(id));
    owned
}
