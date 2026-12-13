use super::{BlockId, IrBlock, IrConst, IrGenerator, IrInstruction, IrOperand, IrType, IrVar, LoweredExpr};
use crate::ast::Expr;
use std::collections::HashMap;

impl IrGenerator<'_> {
    /// Build the two columns consumed by the existing checked gather. Inline
    /// pairs evaluate offset then length for each range, including empty and
    /// repeated ranges. A vector pair supplies already computed columns.
    fn lower_transaction_spans(
        &mut self,
        ranges: &Expr,
        mut active: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<(BlockId, Vec<IrOperand>)> {
        let mut columns = Vec::with_capacity(2);
        match ranges {
            Expr::Tuple(values) if values.len() == 2 => {
                for value in values {
                    let lowered = self.lower_expr(value, active, blocks, vars);
                    active = lowered.current?;
                    columns.push(lowered.operand);
                }
            }
            Expr::Array(pairs) => {
                // Keep each new column next to its first push so codegen can
                // reuse the pointer. Do not transpose expression evaluation.
                let initializers = ["span_offsets", "span_lengths"].map(|name| {
                    let dest = self.new_var(name, IrType::vector(IrType::U64));
                    columns.push(IrOperand::Var(dest.clone()));
                    IrInstruction::CollectionNew {
                        dest,
                        ty: IrType::Vector(None),
                        capacity: (!pairs.is_empty()).then_some(IrOperand::Const(IrConst::U64(pairs.len() as u64))),
                    }
                });
                let mut pending = initializers.into_iter();
                for pair in pairs {
                    let Expr::Tuple(fields) = pair else { return None };
                    if fields.len() != columns.len() && pair.transaction_span_frame().is_none() {
                        return None;
                    }
                    for (value, column) in fields.iter().zip(&columns) {
                        if let Some(init) = pending.next() {
                            self.block_mut(blocks, active).instructions.push(init);
                        }
                        let lowered = self.lower_expr_with_expected_type(value, &IrType::U64, active, blocks, vars);
                        active = lowered.current?;
                        self.block_mut(blocks, active)
                            .instructions
                            .push(IrInstruction::CollectionPush { collection: column.clone(), value: lowered.operand });
                    }
                }
                // An empty span list still supplies two initialized vectors.
                self.block_mut(blocks, active).instructions.extend(pending);
            }
            _ => return None,
        }
        Some((active, columns))
    }

    pub(super) fn lower_simple_runtime_call(
        &mut self,
        func: &str,
        dest_name: &str,
        return_ty: IrType,
        args: &[Expr],
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<LoweredExpr> {
        let transcript = matches!(func, "__ckb_transaction_blake2b_personalized" | "__ckb_transaction_blake2b_gather");
        let (mut active, mut lowered_args, rest) = if transcript {
            let (spans, rest) = args.split_first()?;
            let (active, columns) = self.lower_transaction_spans(spans, current, blocks, vars)?;
            (active, columns, rest)
        } else {
            (current, Vec::with_capacity(args.len()), args)
        };
        for arg in rest {
            let lowered = self.lower_expr(arg, active, blocks, vars);
            active = lowered.current?;
            // Materialize a private bounded vector only at the gather ABI.
            // Preserve left-to-right evaluation and take a single snapshot of each array.
            if transcript && let IrType::Array(_, width) = self.operand_type(&lowered.operand) {
                let dest = self.new_var("gather_bytes", IrType::vector(IrType::U8));
                let block = self.block_mut(blocks, active);
                let collection = IrOperand::Var(dest.clone());
                block.instructions.push(IrInstruction::CollectionNew {
                    dest,
                    ty: IrType::Vector(None),
                    capacity: (width > 0).then_some(IrOperand::Const(IrConst::U64(width as u64))),
                });
                match lowered.operand {
                    IrOperand::Const(IrConst::Array(values)) if width < 8 => {
                        for byte in values {
                            block
                                .instructions
                                .push(IrInstruction::CollectionPush { collection: collection.clone(), value: IrOperand::Const(byte) });
                        }
                    }
                    slice => block.instructions.push(IrInstruction::CollectionExtend { collection: collection.clone(), slice }),
                }
                lowered_args.push(collection);
            } else {
                lowered_args.push(lowered.operand);
            }
        }
        // A framed gather passes one immediate after its five vectors.
        // Two bits per read fit every admitted list. The low bits are first.
        // Explicit all-raw lists take the same path as unframed pairs.
        let mut func = func;
        if func == "__ckb_transaction_blake2b_personalized"
            && let Expr::Array(spans) = &args[0]
            && spans.iter().any(|s| matches!(s.transaction_span_frame(), Some(2 | 3)))
        {
            let mut formats = 0u64;
            for (index, span) in spans.iter().enumerate() {
                formats |= span.transaction_span_frame()?.checked_shl((index * 2) as u32)?;
            }
            func = "__ckb_transaction_blake2b_framed";
            lowered_args.push(IrOperand::Const(IrConst::U64(formats)));
        }
        let dest = self.new_var(dest_name, return_ty);
        self.block_mut(blocks, active).instructions.push(IrInstruction::Call {
            dest: Some(dest.clone()),
            func: crate::ir::IrCallTarget::runtime_symbol(func),
            args: lowered_args,
        });
        Some(LoweredExpr { operand: IrOperand::Var(dest), current: Some(active) })
    }

    pub(super) fn lower_void_runtime_call(
        &mut self,
        func: &str,
        args: &[Expr],
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<LoweredExpr> {
        let mut active = current;
        let mut lowered_args = Vec::with_capacity(args.len());
        for arg in args {
            let lowered = self.lower_expr(arg, active, blocks, vars);
            active = lowered.current?;
            lowered_args.push(lowered.operand);
        }
        self.block_mut(blocks, active).instructions.push(IrInstruction::Call {
            dest: None,
            func: crate::ir::IrCallTarget::runtime_symbol(func),
            args: lowered_args,
        });
        Some(LoweredExpr { operand: IrOperand::Const(IrConst::Unit), current: Some(active) })
    }

    pub(super) fn lower_call_target_name(&self, name: &str) -> String {
        if let Some(label) = self.call_target_labels.get(name) {
            return label.clone();
        }
        if let Some((module, symbol)) = name.rsplit_once("::")
            && module == self.module.name
        {
            return symbol.to_string();
        }
        name.to_string()
    }

    pub(super) fn call_param_types(&self, source_name: &str, lowered_name: &str) -> Option<Vec<IrType>> {
        self.function_param_types
            .get(source_name)
            .or_else(|| self.function_param_types.get(lowered_name))
            .or_else(|| self.external_function_param_types.get(source_name))
            .or_else(|| self.external_function_param_types.get(lowered_name))
            .cloned()
    }

    pub(super) fn call_return_type(&self, source_name: &str, lowered_name: &str) -> Option<Option<IrType>> {
        self.function_return_types
            .get(source_name)
            .or_else(|| self.function_return_types.get(lowered_name))
            .or_else(|| self.external_function_return_types.get(source_name))
            .or_else(|| self.external_function_return_types.get(lowered_name))
            .cloned()
    }
}
