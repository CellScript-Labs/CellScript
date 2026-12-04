//! Fixed-width producers that write both limbs into their local value buffer.

use std::{collections::HashSet, convert::Infallible};

use super::{type_visit::visit_instruction_variable_accesses, BinaryOp, IrBody, IrInstruction, IrParam, IrType, IrVar};

pub(crate) fn materialized_u128_destination(instruction: &IrInstruction) -> Option<&IrVar> {
    let dest = match instruction {
        IrInstruction::LoadConst { dest, .. }
        | IrInstruction::Move { dest, .. }
        | IrInstruction::Binary { dest, op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod, .. } => {
            dest
        }
        _ => return None,
    };
    (dest.ty == IrType::U128).then_some(dest)
}

pub(crate) fn owned_u128_locals(body: &IrBody, params: &[IrParam]) -> HashSet<usize> {
    let mut owned = HashSet::new();
    let mut other = params.iter().filter(|param| param.ty == IrType::U128).map(|param| param.binding.id).collect::<HashSet<_>>();
    for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
        if let Some(dest) = materialized_u128_destination(instruction) {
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
