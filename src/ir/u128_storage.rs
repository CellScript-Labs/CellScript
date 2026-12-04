//! Fixed-width producers that write both limbs into their local value buffer.

use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
};

use super::{
    type_visit::visit_instruction_variable_accesses, BinaryOp, IrBody, IrInstruction, IrOperand, IrParam, IrType, IrVar, ParamSource,
    UnaryOp,
};

pub(crate) fn readonly_witness_u128(param: &IrParam) -> bool {
    param.ty == IrType::U128 && readonly_witness_integer(param)
}

pub(super) fn readonly_witness_integer(param: &IrParam) -> bool {
    (param.ty == IrType::U128 || narrow_unsigned(&param.ty)) && readonly_witness_parameter(param)
}

fn readonly_witness_parameter(param: &IrParam) -> bool {
    matches!(param.source, ParamSource::Default | ParamSource::Witness) && !param.is_mut && !param.is_ref && !param.is_read_ref
}

pub(crate) fn readonly_witness_u128_array_width(param: &IrParam) -> Option<usize> {
    let IrType::Array(inner, count) = &param.ty else { return None };
    if **inner != IrType::U128 || *count == 0 || !readonly_witness_parameter(param) {
        return None;
    }
    count.checked_mul(16)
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

/// An indexed element has the same word displacement as its array. Only
/// parameter storage proved by the entry wrapper is eligible, and every
/// definition of a result must preserve the displacement.
pub(crate) fn extend_witness_index_displacements(body: &IrBody, params: &[IrParam], displacements: &mut HashMap<usize, usize>) {
    let mut arrays = params
        .iter()
        .filter(|param| readonly_witness_u128_array_width(param).is_some())
        .filter_map(|param| displacements.get(&param.binding.id).map(|&displacement| (param.binding.id, displacement)))
        .collect::<HashMap<_, _>>();
    if arrays.is_empty() {
        return;
    }
    let instructions = || body.blocks.iter().flat_map(|block| &block.instructions);
    let mut address_taken = body.borrow_regions.iter().map(|region| region.view_binding.id).collect::<HashSet<_>>();
    for instruction in instructions() {
        match instruction {
            IrInstruction::StoreVar { .. } | IrInstruction::LoadVar { .. } => return,
            IrInstruction::Unary { op: UnaryOp::Ref, operand: IrOperand::Var(var), .. } => {
                address_taken.insert(var.id);
                arrays.remove(&var.id);
            }
            _ => {}
        }
        visit_instruction_variable_accesses(instruction, |var, written| {
            if written {
                arrays.remove(&var.id);
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
    }
    let mut results = HashMap::<usize, Option<usize>>::new();
    for instruction in instructions() {
        let index = match instruction {
            IrInstruction::Index { dest, arr: IrOperand::Var(array), .. } => {
                arrays.get(&array.id).map(|&displacement| (dest.id, displacement))
            }
            _ => None,
        };
        visit_instruction_variable_accesses(instruction, |var, written| {
            if written && var.ty == IrType::U128 {
                let displacement = index.filter(|&(id, _)| id == var.id).map(|(_, displacement)| displacement);
                let result = results.entry(var.id).or_insert(displacement);
                if *result != displacement {
                    *result = None;
                }
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
    }
    let parameter_ids = params.iter().map(|param| param.binding.id).collect::<HashSet<_>>();
    displacements.extend(results.into_iter().filter_map(|(id, displacement)| {
        displacement.filter(|_| !parameter_ids.contains(&id) && !address_taken.contains(&id)).map(|value| (id, value))
    }));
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
