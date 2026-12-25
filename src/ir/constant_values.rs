use super::{BlockId, IrBlock, IrConst, IrGenerator, IrInstruction, IrOperand, IrType, IrVar, LoweredExpr};
use crate::ast::Expr;
use crate::error::Span;
use crate::resolve::ConstantDef;
use std::collections::{HashMap, HashSet};

impl IrGenerator<'_> {
    pub(super) fn lower_constant(&mut self, name: &str, span: Span, block: &mut IrBlock) -> Option<IrOperand> {
        let (mut owner, mut constant) = self.constant_definition(&self.module.name, name)?;
        let mut active = HashSet::new();
        while let Expr::Identifier(path) = &constant.value {
            if !active.insert((owner.clone(), constant.name.clone())) {
                self.record_error(format!("cyclic constant reference to '{owner}::{}'", constant.name), span);
                return None;
            }
            let Some(resolved) = self.constant_definition(&owner, path) else {
                self.record_error(format!("constant '{owner}::{}' references an unresolved constant '{path}'", constant.name), span);
                return None;
            };
            (owner, constant) = resolved;
        }
        let expected_ty = self.convert_type(&constant.ty);
        match constant.value {
            Expr::Integer(n) => Self::integer_const_for_expected_type(n, &expected_ty)
                .map(|value| self.typed_integer_operand(name, value, &expected_ty, block))
                .or_else(|| {
                    self.record_error(
                        format!("constant '{name}' integer literal does not fit declared IR type {expected_ty:?}"),
                        span,
                    );
                    None
                }),
            Expr::Binary(_) if matches!(expected_ty, IrType::U8 | IrType::U16 | IrType::U32 | IrType::U64 | IrType::U128) => {
                match crate::source_bounds::unsigned_constant(name, &self.module.name, span, |scope, path| {
                    self.constant_definition(scope, path)
                }) {
                    Ok(value) => self.integer_operand_for_expected_type(value, &expected_ty, block),
                    Err(error) => {
                        self.errors.borrow_mut().push(error);
                        None
                    }
                }
            }
            Expr::Bool(b) => Some(IrOperand::Const(IrConst::Bool(b))),
            Expr::ByteString(bytes) => {
                let items = bytes.into_iter().map(IrConst::U8).collect::<Vec<_>>();
                Some(IrOperand::Const(IrConst::Array(items)))
            }
            // A Hash constant stays a compile-time value, so it can name a
            // trusted verifier exactly as an inline hash literal does.
            value if matches!(expected_ty, IrType::Hash) => {
                match crate::source_bounds::compile_time_hash(
                    &value,
                    &format!("constant '{name}'"),
                    &self.module.name,
                    self.nested_resolver,
                    &self.constants,
                    |_| false,
                ) {
                    Ok(bytes) => Some(IrOperand::Const(IrConst::Hash(bytes))),
                    Err(error) => {
                        self.errors.borrow_mut().push(error);
                        None
                    }
                }
            }
            value => self.contextual_integer_operand(&value, &expected_ty, block).or_else(|| {
                self.record_error(format!("constant '{name}' uses an expression IR lowering does not support"), span);
                None
            }),
        }
    }

    fn constant_definition(&self, scope: &str, name: &str) -> Option<(String, ConstantDef)> {
        crate::source_bounds::constant_definition(&self.module.name, self.nested_resolver, &self.constants, scope, name)
    }

    pub(super) fn lower_zero_value(&self, name: &str) -> Option<IrOperand> {
        match name {
            "Address::zero" => Some(IrOperand::Const(IrConst::Address([0; 32]))),
            "Hash::zero" => Some(IrOperand::Const(IrConst::Hash([0; 32]))),
            _ => None,
        }
    }

    pub(super) fn lower_enum_variant(&self, name: &str) -> Option<(IrType, IrOperand)> {
        let (enum_name, variant_name) = name.rsplit_once("::")?;
        let ordinal = self.enum_variants.get(enum_name)?.get(variant_name).copied()?;
        Some((IrType::Named(enum_name.to_string()), IrOperand::Const(IrConst::U64(ordinal))))
    }

    pub(super) fn try_lower_enum_constructor_path(
        &mut self,
        path: &str,
        args: &[Expr],
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
        span: Span,
    ) -> Option<LoweredExpr> {
        let (enum_name, variant_name) = path.rsplit_once("::")?;
        let layout = self.module.enum_layouts.get(enum_name)?.clone();
        if !layout.has_payload() {
            return None;
        }
        let Some(variant) = layout.variants.iter().find(|variant| variant.name == variant_name).cloned() else {
            self.record_error(format!("unknown enum variant '{}::{}' during IR lowering", enum_name, variant_name), span);
            return Some(LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: Some(current) });
        };
        if variant.fields.len() != args.len() {
            self.record_error(
                format!(
                    "enum constructor '{}::{}' expects {} payload value(s), got {}",
                    enum_name,
                    variant_name,
                    variant.fields.len(),
                    args.len()
                ),
                span,
            );
            return Some(LoweredExpr { operand: IrOperand::Const(IrConst::U64(0)), current: Some(current) });
        }

        let mut active = current;
        let mut fields = Vec::with_capacity(args.len());
        for (argument, field) in args.iter().zip(&variant.fields) {
            let lowered = self.lower_expr_with_expected_type(argument, &field.ty, active, blocks, vars);
            let Some(next) = lowered.current else {
                return Some(lowered);
            };
            active = next;
            fields.push(lowered.operand);
        }
        let dest = self.new_var(format!("{}_{}_payload", enum_name, variant_name), IrType::Named(enum_name.to_string()));
        self.block_mut(blocks, active).instructions.push(IrInstruction::EnumConstruct {
            dest: dest.clone(),
            enum_name: enum_name.to_string(),
            variant: variant_name.to_string(),
            fields,
        });
        Some(LoweredExpr { operand: IrOperand::Var(dest), current: Some(active) })
    }
}
