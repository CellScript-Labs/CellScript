//! Inline small private helpers after their operands have been lowered in source order.

use super::*;

#[derive(Clone, Default)]
pub(super) struct InlineHelpers(HashMap<String, InlineHelper>);

#[derive(Clone)]
struct InlineHelper {
    parameters: Vec<IrType>,
    result: IrType,
    operation: InlineOperation,
}

#[derive(Clone, Copy)]
enum InlineOperation {
    Forward(usize),
    Binary { op: BinaryOp, left: usize, right: usize },
}

impl InlineHelpers {
    pub(super) fn collect(ast: &Module, source: &IrModule) -> Self {
        let private = ast
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Function(function) if private_local(ast, function) => Some(function.name.as_str()),
                _ => None,
            })
            .collect::<HashSet<_>>();
        let records = source
            .items
            .iter()
            .filter_map(|item| match item {
                IrItem::TypeDef(definition)
                    if definition.kind == IrTypeKind::Struct
                        && ValueAbility::FIXED_VALUE_PROFILE.iter().all(|ability| definition.value_abilities.contains(ability))
                        && definition.validity_predicates.is_empty()
                        && definition.fields.iter().all(|field| scalar(&field.ty)) =>
                {
                    Some(definition.name.as_str())
                }
                _ => None,
            })
            .collect::<HashSet<_>>();
        let value = |ty: &IrType| scalar(ty) || matches!(ty, IrType::Named(name) if records.contains(name.as_str()));
        let mut call_counts = HashMap::new();
        for body in source.items.iter().filter_map(callable_body) {
            for name in call_targets(body) {
                *call_counts.entry(name).or_insert(0usize) += 1;
            }
        }
        Self(
            source
                .items
                .iter()
                .filter_map(|item| {
                    let IrItem::Function(function) = item else { return None };
                    if !private.contains(function.name.as_str())
                        || function.effects != EffectFacts::empty()
                        || function.params.iter().any(|param| {
                            param.is_mut
                                || param.is_ref
                                || param.is_read_ref
                                || param.source != ParamSource::Default
                                || !value(&param.ty)
                        })
                    {
                        return None;
                    }
                    let result = function.return_type.as_ref()?.clone();
                    let operation = operation(function, &result)?;
                    // A wide operation can materialize several machine
                    // instructions. Preserve shared implementations.
                    if matches!(operation, InlineOperation::Binary { .. }) && call_counts.get(function.name.as_str()) != Some(&1) {
                        return None;
                    }
                    Some((
                        function.name.clone(),
                        InlineHelper { parameters: function.params.iter().map(|param| param.ty.clone()).collect(), result, operation },
                    ))
                })
                .collect(),
        )
    }

    pub(super) fn prune(&self, module: &mut IrModule) {
        if self.0.is_empty() || !module.items.iter().any(|item| matches!(item, IrItem::Action(_) | IrItem::Lock(_))) {
            return;
        }
        let mut used = HashSet::new();
        used.extend(module.items.iter().filter_map(callable_body).flat_map(call_targets).map(str::to_owned));
        let definitions = module.items.iter().filter_map(|item| match item {
            IrItem::TypeDef(definition) => Some(definition),
            _ => None,
        });
        for definition in definitions.chain(&module.external_type_defs) {
            for predicate in &definition.validity_predicates {
                collect_call_names_from_expr(&predicate.expression, &mut used);
            }
        }
        let local_prefix = format!("{}::", module.name);
        module.items.retain(|item| {
            !matches!(item, IrItem::Function(function) if self.0.contains_key(&function.name)
                && !used.contains(&function.name) && !used.contains(&format!("{local_prefix}{}", function.name)))
        });
    }
}

fn private_local(ast: &Module, function: &FnDef) -> bool {
    match function.origin {
        DefinitionOrigin::Source => ast.visibility_of(&function.name) == Visibility::Private,
        DefinitionOrigin::Specialization => ast.specializations.get(&function.name).is_some_and(|origin| {
            origin.template.module == ast.name && ast.visibility_of(&origin.template.name) == Visibility::Private
        }),
    }
}

fn callable_body(item: &IrItem) -> Option<&IrBody> {
    match item {
        IrItem::Function(function) => Some(&function.body),
        IrItem::Action(action) => Some(&action.body),
        IrItem::Lock(lock) => Some(&lock.body),
        IrItem::TypeDef(_) | IrItem::Invariant(_) => None,
    }
}

fn call_targets(body: &IrBody) -> impl Iterator<Item = &str> {
    body.blocks.iter().flat_map(|block| &block.instructions).filter_map(|instruction| match instruction {
        IrInstruction::Call { func: IrCallTarget::Function(name), .. } => Some(name.as_str()),
        _ => None,
    })
}

fn scalar(ty: &IrType) -> bool {
    matches!(ty, IrType::U64 | IrType::U128)
}

fn operation(function: &IrFunction, result: &IrType) -> Option<InlineOperation> {
    let [block] = function.body.blocks.as_slice() else { return None };
    let IrTerminator::Return(Some(IrOperand::Var(returned))) = &block.terminator else { return None };
    if block.runtime_error.is_some() || &returned.ty != result || !function.body.enforced_claims.is_empty() {
        return None;
    }
    let index = |var: &IrVar| function.params.iter().position(|param| &param.binding == var);
    match block.instructions.as_slice() {
        [] => Some(InlineOperation::Forward(index(returned)?)),
        [IrInstruction::Binary { dest, op, left: IrOperand::Var(left), right: IrOperand::Var(right) }]
            if dest == returned
                && *result == IrType::U128
                && left.ty == IrType::U128
                && right.ty == IrType::U128
                && matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod) =>
        {
            Some(InlineOperation::Binary { op: *op, left: index(left)?, right: index(right)? })
        }
        _ => None,
    }
}

impl IrGenerator<'_> {
    pub(super) fn inline_helper_call(
        &mut self,
        function: &str,
        result: &IrType,
        args: &[IrOperand],
        active: BlockId,
        blocks: &mut [IrBlock],
    ) -> Option<IrOperand> {
        let helper = self.inline_helpers.0.get(function)?;
        if &helper.result != result
            || helper.parameters.len() != args.len()
            || helper.parameters.iter().zip(args).any(|(ty, operand)| *ty != self.operand_type(operand))
        {
            return None;
        }
        match helper.operation {
            InlineOperation::Forward(index) => {
                let operand = &args[index];
                // A call result is a snapshot. A later expression in the
                // caller may overwrite a mutable input's backing storage.
                if matches!(operand, IrOperand::Var(var) if self.mutable_local_ids.contains(&var.id)) {
                    if !scalar(result) {
                        return None;
                    }
                    let snapshot = self.materialize_owned_operand("inline_result", operand.clone(), self.block_mut(blocks, active));
                    return Some(IrOperand::Var(snapshot));
                }
                Some(operand.clone())
            }
            InlineOperation::Binary { op, left, right } => {
                let dest = self.new_var("inline_result", result.clone());
                self.block_mut(blocks, active).instructions.push(IrInstruction::Binary {
                    dest: dest.clone(),
                    op,
                    left: args[left].clone(),
                    right: args[right].clone(),
                });
                Some(IrOperand::Var(dest))
            }
        }
    }
}
