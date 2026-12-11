use super::{witness_bytes_view_parts, BlockId, IrBlock, IrConst, IrGenerator, IrInstruction, IrOperand, IrType, IrVar, LoweredExpr};
use crate::ast::CallExpr;
use std::collections::HashMap;

impl IrGenerator<'_> {
    pub(super) fn lower_type_policy_args_blake2b(
        &mut self,
        call: &CallExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<LoweredExpr> {
        let view = self.lower_expr(&call.args[0], current, blocks, vars);
        let (_, owner, maximum) = witness_bytes_view_parts(&self.operand_type(&view.operand))?;
        let active = view.current?;
        let tag =
            match crate::source_bounds::witness_policy_tag(call, &self.module.name, self.nested_resolver, &self.constants, |path| {
                vars.contains_key(path)
            }) {
                Ok(tag) => tag,
                Err(error) => {
                    self.errors.borrow_mut().push(error);
                    return None;
                }
            };
        let dest = self.new_var("type_policy_args_blake2b", IrType::Hash);
        self.block_mut(blocks, active).instructions.push(IrInstruction::Call {
            dest: Some(dest.clone()),
            func: crate::ir::IrCallTarget::Runtime(
                cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessBoundedTypePolicyArgsBlake2b,
            ),
            args: vec![
                view.operand,
                IrOperand::Const(IrConst::U64(owner)),
                IrOperand::Const(IrConst::U64(maximum)),
                IrOperand::Const(IrConst::U64(tag)),
            ],
        });
        Some(LoweredExpr { operand: IrOperand::Var(dest), current: Some(active) })
    }

    pub(super) fn lower_bounded_witness_view(
        &mut self,
        name: &str,
        call: &CallExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<LoweredExpr> {
        use cellscript_artifact_checker::view_types::{WitnessBytesOwner, WitnessBytesViewType};
        let owner = match name {
            "witness::bounded_raw" => WitnessBytesOwner::Raw,
            "witness::bounded_lock" => WitnessBytesOwner::Lock,
            "witness::bounded_entry" => WitnessBytesOwner::Entry,
            "witness::bounded_output_type" => WitnessBytesOwner::OutputType,
            _ => return None,
        };
        let maximum =
            match crate::source_bounds::witness_maximum(name, call, &self.module.name, self.nested_resolver, &self.constants, |path| {
                vars.contains_key(path)
            }) {
                Ok(maximum) => maximum,
                Err(error) => {
                    self.errors.borrow_mut().push(error);
                    return None;
                }
            };
        let lowered = self.lower_expr(&call.args[0], current, blocks, vars);
        let active = lowered.current?;
        let dest =
            self.new_var(format!("bounded_witness_{}", owner.as_str()), IrType::WitnessBytes(WitnessBytesViewType { owner, maximum }));
        self.block_mut(blocks, active).instructions.push(IrInstruction::Move { dest: dest.clone(), src: lowered.operand });
        Some(LoweredExpr { operand: IrOperand::Var(dest), current: Some(active) })
    }

    pub(super) fn lower_witness_read(
        &mut self,
        name: &str,
        call: &CallExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<LoweredExpr> {
        let lowered_view = self.lower_expr(&call.args[0], current, blocks, vars);
        let active = lowered_view.current?;
        let view_type = self.operand_type(&lowered_view.operand);
        let lowered_offset = self.lower_expr(&call.args[1], active, blocks, vars);
        let active = lowered_offset.current?;
        let (legacy_func, dest_name) = match name {
            "witness::byte" => ("__ckb_witness_u8", "witness_u8"),
            "witness::u32_le" => ("__ckb_witness_u32_le", "witness_u32_le"),
            "witness::bytes32" => ("__ckb_witness_bytes32", "witness_bytes32"),
            _ => ("__ckb_witness_u64_le", "witness_u64_le"),
        };
        let (func, args) = if let Some((_, owner, maximum)) = witness_bytes_view_parts(&view_type) {
            let func = match name {
                "witness::byte" => "__ckb_witness_bounded_u8",
                "witness::u32_le" => "__ckb_witness_bounded_u32_le",
                "witness::bytes32" => "__ckb_witness_bounded_bytes32",
                _ => "__ckb_witness_bounded_u64_le",
            };
            (
                func,
                vec![
                    lowered_view.operand,
                    IrOperand::Const(IrConst::U64(owner)),
                    IrOperand::Const(IrConst::U64(maximum)),
                    lowered_offset.operand,
                ],
            )
        } else {
            (legacy_func, vec![lowered_view.operand, lowered_offset.operand])
        };
        let ty = if name == "witness::bytes32" { IrType::Array(Box::new(IrType::U8), 32) } else { IrType::U64 };
        let dest = self.new_var(dest_name, ty);
        self.block_mut(blocks, active).instructions.push(IrInstruction::Call {
            dest: Some(dest.clone()),
            func: crate::ir::IrCallTarget::runtime_symbol(func),
            args,
        });
        Some(LoweredExpr { operand: IrOperand::Var(dest), current: Some(active) })
    }

    pub(super) fn lower_bounded_witness_blake2b(
        &mut self,
        call: &CallExpr,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<LoweredExpr> {
        let lowered = self.lower_expr(&call.args[0], current, blocks, vars);
        let active = lowered.current?;
        let (_, owner, maximum) = witness_bytes_view_parts(&self.operand_type(&lowered.operand))?;
        let dest = self.new_var("bounded_witness_blake2b", IrType::Hash);
        self.block_mut(blocks, active).instructions.push(IrInstruction::Call {
            dest: Some(dest.clone()),
            func: crate::ir::IrCallTarget::Runtime(
                cellscript_artifact_checker::runtime_contract::RuntimeHelper::CkbWitnessBoundedBlake2b,
            ),
            args: vec![lowered.operand, IrOperand::Const(IrConst::U64(owner)), IrOperand::Const(IrConst::U64(maximum))],
        });
        Some(LoweredExpr { operand: IrOperand::Var(dest), current: Some(active) })
    }

    pub(super) fn lower_transparent_view_wrapper(
        &mut self,
        call: &CallExpr,
        wrapper_type: &str,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<LoweredExpr> {
        let lowered = self.lower_expr(&call.args[0], current, blocks, vars);
        let active = lowered.current?;
        let dest = self.new_var("typed_transaction_view", IrType::Named(wrapper_type.to_string()));
        self.block_mut(blocks, active).instructions.push(IrInstruction::Move { dest: dest.clone(), src: lowered.operand });
        Some(LoweredExpr { operand: IrOperand::Var(dest), current: Some(active) })
    }
}
