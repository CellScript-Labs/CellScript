//! Counts uses of typed SSA operands without inspecting instruction destinations.

use super::{CreatePattern, IrBody, IrInstruction, IrOperand, IrTerminator};

pub(crate) fn body_var_use_count(body: &IrBody, var_id: usize) -> usize {
    body.blocks
        .iter()
        .map(|block| {
            block.instructions.iter().map(|instruction| instruction_var_use_count(instruction, var_id)).sum::<usize>()
                + terminator_var_use_count(&block.terminator, var_id)
        })
        .sum()
}

fn operand_var_use_count(operand: &IrOperand, var_id: usize) -> usize {
    usize::from(matches!(operand, IrOperand::Var(var) if var.id == var_id))
}

fn operands_var_use_count<'a>(operands: impl IntoIterator<Item = &'a IrOperand>, var_id: usize) -> usize {
    operands.into_iter().map(|operand| operand_var_use_count(operand, var_id)).sum()
}

fn create_pattern_var_use_count(pattern: &CreatePattern, var_id: usize) -> usize {
    operands_var_use_count(pattern.fields.iter().map(|(_, operand)| operand), var_id)
        + pattern.lock.as_ref().map_or(0, |operand| operand_var_use_count(operand, var_id))
}

fn instruction_var_use_count(instruction: &IrInstruction, var_id: usize) -> usize {
    match instruction {
        IrInstruction::AllocatedValue(op) => {
            op.owner.iter().chain(&op.args).map(|operand| operand_var_use_count(operand, var_id)).sum()
        }
        IrInstruction::LoadConst { .. } | IrInstruction::LoadVar { .. } | IrInstruction::ReadRef { .. } => 0,
        IrInstruction::StoreVar { src, .. }
        | IrInstruction::Unary { operand: src, .. }
        | IrInstruction::FieldAccess { obj: src, .. }
        | IrInstruction::Length { operand: src, .. }
        | IrInstruction::TypeHash { operand: src, .. }
        | IrInstruction::CollectionCapacity { collection: src, .. }
        | IrInstruction::CollectionClear { collection: src }
        | IrInstruction::CollectionReverse { collection: src }
        | IrInstruction::CollectionPop { collection: src, .. }
        | IrInstruction::EnumTag { operand: src, .. }
        | IrInstruction::EnumPayload { operand: src, .. }
        | IrInstruction::Consume { operand: src }
        | IrInstruction::Destroy { operand: src, .. }
        | IrInstruction::Claim { receipt: src, .. }
        | IrInstruction::Settle { operand: src, .. }
        | IrInstruction::Move { src, .. } => operand_var_use_count(src, var_id),
        IrInstruction::Binary { left, right, .. }
        | IrInstruction::Index { arr: left, idx: right, .. }
        | IrInstruction::CollectionPush { collection: left, value: right }
        | IrInstruction::CollectionExtend { collection: left, slice: right }
        | IrInstruction::CollectionContains { collection: left, value: right, .. }
        | IrInstruction::CollectionRemove { collection: left, index: right, .. }
        | IrInstruction::CollectionInsert { collection: left, index: right, .. }
        | IrInstruction::CollectionSet { collection: left, index: right, .. }
        | IrInstruction::CollectionTruncate { collection: left, len: right }
        | IrInstruction::CellMetadataEquality { left, right, .. } => {
            operand_var_use_count(left, var_id) + operand_var_use_count(right, var_id)
        }
        IrInstruction::CollectionNew { capacity, .. } => capacity.as_ref().map_or(0, |operand| operand_var_use_count(operand, var_id)),
        IrInstruction::CollectionSwap { collection, left, right } => {
            operand_var_use_count(collection, var_id) + operand_var_use_count(left, var_id) + operand_var_use_count(right, var_id)
        }
        IrInstruction::BoundedCellLoad { index, .. } => operand_var_use_count(index, var_id),
        IrInstruction::BoundedPlanLoad { plan, index, .. } => {
            operand_var_use_count(plan, var_id) + operand_var_use_count(index, var_id)
        }
        IrInstruction::BoundedOutputVerify { index, pattern, .. } => {
            operand_var_use_count(index, var_id) + create_pattern_var_use_count(pattern, var_id)
        }
        IrInstruction::Call { args, .. } => operands_var_use_count(args, var_id),
        IrInstruction::Tuple { fields, .. } | IrInstruction::EnumConstruct { fields, .. } => operands_var_use_count(fields, var_id),
        IrInstruction::Create { pattern, .. } | IrInstruction::CreateUnique { pattern, .. } => {
            create_pattern_var_use_count(pattern, var_id)
        }
        IrInstruction::Transfer { operand, to, .. } => operand_var_use_count(operand, var_id) + operand_var_use_count(to, var_id),
        IrInstruction::ReplaceUnique { operand, pattern, .. } => {
            operand_var_use_count(operand, var_id) + create_pattern_var_use_count(pattern, var_id)
        }
        IrInstruction::BoundedOutputEnd { index } => operand_var_use_count(index, var_id),
        IrInstruction::VerifyExactCellRoles { .. } => 0,
        IrInstruction::ReadExactCellRole { selection, index, .. } => {
            operand_var_use_count(selection, var_id) + index.as_ref().map_or(0, |index| operand_var_use_count(index, var_id))
        }
    }
}

fn terminator_var_use_count(terminator: &IrTerminator, var_id: usize) -> usize {
    match terminator {
        IrTerminator::Return(Some(operand)) | IrTerminator::Branch { cond: operand, .. } => operand_var_use_count(operand, var_id),
        IrTerminator::Return(None) | IrTerminator::Jump(_) => 0,
    }
}
