//! Inline value-only control flow into the caller's existing continuation.

use super::*;

#[derive(Clone)]
pub(super) struct InlineControlFlow {
    blocks: Vec<IrBlock>,
    parameters: Vec<IrParam>,
    locals: BTreeMap<usize, IrVar>,
    mutable_locals: HashSet<usize>,
    cast_sources: HashSet<usize>,
    expanded_calls: HashSet<(BlockId, usize)>,
    call_aliases: HashSet<usize>,
    returns: usize,
    reenters: bool,
}

impl InlineControlFlow {
    pub(super) fn plan(
        function: &IrFunction,
        records: &HashSet<&str>,
        result: &IrType,
        helpers: &InlineHelpers,
        limit: usize,
    ) -> Option<(Self, InlineCost)> {
        let body = &function.body;

        let entry = body.blocks.first()?.id;
        let reachable = effective_reachable_blocks(body);
        let parameters = &function.params;
        let mut locals = BTreeMap::new();
        let mut mutable_locals = parameters.iter().filter(|param| param.is_mut).map(|param| param.binding.id).collect::<HashSet<_>>();
        let mut written = HashSet::new();
        let mut blocks = Vec::new();
        let mut cast_sources = HashSet::new();
        let mut expanded_calls = HashSet::new();
        let mut call_aliases = HashSet::new();
        let mut cost = InlineCost::default();
        cost.add_steps(parameters.iter().filter(|param| param.is_mut).count(), limit)?;
        let mut returns = 0;
        let mut reenters = false;
        let visit = |var: &IrVar, locals: &mut BTreeMap<usize, IrVar>| {
            let parameter = parameters.iter().any(|param| param.binding.id == var.id);
            if !replay_type(&var.ty, records) && !(parameter && matches!(&var.ty, IrType::Ref(_))) {
                return Err(());
            }
            if !parameter {
                locals.entry(var.id).or_insert_with(|| var.clone());
            }
            Ok(())
        };
        for block in body.blocks.iter().filter(|block| reachable.contains(&block.id)) {
            cost.add_steps(block.instructions.len() + 1, limit)?;
            for (index, instruction) in block.instructions.iter().enumerate() {
                if !reference_uses_are_read_only(instruction) {
                    return None;
                }
                if let IrInstruction::Call { func: IrCallTarget::Runtime(helper), args, .. } = instruction
                    && !inline_runtime_call(*helper, args, records)
                {
                    return None;
                }
                let dest = value_destination(instruction)?;
                if !written.insert(dest.id) {
                    mutable_locals.insert(dest.id);
                }
                if let IrInstruction::Call { func: IrCallTarget::Function(target), args, .. } = instruction
                    && helpers.nested_call(target, dest, args, records, &mut cost, limit)? == CallInlining::Expand
                {
                    expanded_calls.insert((block.id, index));
                    // Substitute a call result only when it is a local with
                    // a single definition and no use before this instruction
                    // in the replay order.
                    if !locals.contains_key(&dest.id) && parameters.iter().all(|param| param.binding.id != dest.id) {
                        call_aliases.insert(dest.id);
                    } else {
                        call_aliases.remove(&dest.id);
                    }
                } else {
                    call_aliases.remove(&dest.id);
                }
                if let IrInstruction::Move { src: IrOperand::Var(source), .. } = instruction
                    && checked_cast_maximum(&source.ty, &dest.ty).is_some()
                    && parameters.iter().any(|param| param.binding.id == source.id && !param.is_mut)
                {
                    cast_sources.insert(source.id);
                }
                if parameters.iter().any(|param| param.binding.id == dest.id && !param.is_mut) {
                    return None;
                }
                visit_instruction_variables(instruction, |var| visit(var, &mut locals)).ok()?;
            }
            let mut block = block.clone();
            if block.runtime_error.is_some() {
                block.terminator = IrTerminator::Return(None);
            } else {
                if let IrTerminator::Branch { cond: IrOperand::Const(IrConst::Bool(value)), then_block, else_block } =
                    &block.terminator
                {
                    block.terminator = IrTerminator::Jump(if *value { *then_block } else { *else_block });
                }
                match &block.terminator {
                    IrTerminator::Jump(target) => reenters |= *target == entry,
                    IrTerminator::Branch { cond, then_block, else_block } => {
                        reenters |= *then_block == entry || *else_block == entry;
                        if let IrOperand::Var(var) = cond {
                            visit(var, &mut locals).ok()?;
                        }
                    }
                    IrTerminator::Return(value) => {
                        if value.as_ref().map_or(IrType::Unit, IrOperand::ty) != *result {
                            return None;
                        }
                        if let Some(IrOperand::Var(var)) = value {
                            visit(var, &mut locals).ok()?;
                        }
                        returns += 1;
                    }
                }
            }
            blocks.push(block);
        }
        cost.add_steps(cast_sources.len(), limit)?;
        (returns > 0).then_some((
            Self {
                blocks,
                parameters: parameters.clone(),
                locals,
                mutable_locals,
                cast_sources,
                expanded_calls,
                call_aliases,
                returns,
                reenters,
            },
            cost,
        ))
    }
}

fn value_destination(instruction: &IrInstruction) -> Option<&IrVar> {
    match instruction {
        IrInstruction::LoadConst { dest, .. }
        | IrInstruction::Move { dest, .. }
        | IrInstruction::Binary { dest, .. }
        | IrInstruction::Unary { dest, op: UnaryOp::Neg | UnaryOp::Not | UnaryOp::Deref, .. }
        | IrInstruction::FieldAccess { dest, .. }
        | IrInstruction::Tuple { dest, .. }
        | IrInstruction::EnumConstruct { dest, .. }
        | IrInstruction::EnumTag { dest, .. }
        | IrInstruction::Call { dest: Some(dest), func: IrCallTarget::Runtime(_) | IrCallTarget::Function(_), .. }
        | IrInstruction::EnumPayload { dest, .. } => Some(dest),
        IrInstruction::Index { dest, arr, .. } if matches!(arr.ty(), IrType::Array(_, _)) => Some(dest),
        _ => None,
    }
}

impl IrGenerator<'_> {
    pub(super) fn replay_inline_control_flow(
        &mut self,
        plan: &InlineControlFlow,
        result: &IrType,
        args: &[IrOperand],
        owned_arguments: &[usize],
        active: BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> (IrOperand, BlockId) {
        let mut local_values =
            plan.locals.iter().map(|(id, var)| (*id, self.new_var(&var.name, var.ty.clone()))).collect::<HashMap<_, _>>();
        let mut parameters = HashMap::new();
        for (index, (param, argument)) in plan.parameters.iter().zip(args).enumerate() {
            let id = param.binding.id;
            // The typed narrowing proof binds the tested local to the move
            // in the success block, including when the caller supplied a literal.
            if param.is_mut || (plan.cast_sources.contains(&id) && matches!(argument, IrOperand::Const(_))) {
                let local = if owned_arguments.contains(&index)
                    && let IrOperand::Var(value) = argument
                {
                    value.clone()
                } else {
                    self.materialize_owned_operand(&param.name, argument.clone(), self.block_mut(blocks, active))
                };
                local_values.insert(id, local);
            } else {
                parameters.insert(id, argument);
            }
        }
        let mutable_locals = plan.mutable_locals.iter().map(|id| local_values[id].id).collect::<Vec<_>>();
        self.mutable_local_ids.extend(mutable_locals.iter().copied());
        let bind = |operand: &IrOperand, locals: &HashMap<usize, IrVar>| match operand {
            IrOperand::Var(var) => {
                parameters.get(&var.id).map_or_else(|| IrOperand::Var(locals[&var.id].clone()), |value| (*value).clone())
            }
            IrOperand::Const(value) => IrOperand::Const(value.clone()),
        };

        let entry = if plan.reenters {
            let entry = self.push_block(blocks);
            self.block_mut(blocks, active).terminator = IrTerminator::Jump(entry);
            entry
        } else {
            active
        };
        let mut mapped = HashMap::new();
        let mut exits = Vec::with_capacity(plan.blocks.len());
        // Lay out nested continuations adjacent to the instructions that call
        // them. Resolve the enclosing branches after allocating their targets.
        for (index, original) in plan.blocks.iter().enumerate() {
            let mut active = if index == 0 { entry } else { self.push_block(blocks) };
            mapped.insert(original.id, active);
            for (index, instruction) in original.instructions.iter().enumerate() {
                if let IrInstruction::Call { dest: Some(dest), func: IrCallTarget::Function(target), args } = instruction
                    && plan.expanded_calls.contains(&(original.id, index))
                {
                    let callee = self.inline_helpers.0[target].clone();
                    let arguments = args.iter().map(|arg| bind(arg, &local_values)).collect::<Vec<_>>();
                    let first_callee_local = self.var_counter;
                    let (value, continuation) = self.replay_inline_helper(&callee, &arguments, &[], active, blocks);
                    active = continuation;
                    if let IrOperand::Var(var) = &value
                        && var.id >= first_callee_local
                        && plan.call_aliases.contains(&dest.id)
                    {
                        local_values.insert(dest.id, var.clone());
                        continue;
                    }
                    self.block_mut(blocks, active)
                        .instructions
                        .push(IrInstruction::Move { dest: local_values[&dest.id].clone(), src: value });
                } else if let IrInstruction::Call { dest: Some(dest), func, args } = instruction {
                    let arguments = args
                        .iter()
                        .map(|arg| {
                            self.materialize_retained_argument(bind(arg, &local_values), &arg.ty(), self.block_mut(blocks, active))
                        })
                        .collect();
                    self.block_mut(blocks, active).instructions.push(IrInstruction::Call {
                        dest: Some(local_values[&dest.id].clone()),
                        func: func.clone(),
                        args: arguments,
                    });
                } else {
                    self.block_mut(blocks, active)
                        .instructions
                        .push(remap(instruction, &local_values, &|operand| bind(operand, &local_values)));
                }
            }
            let block = self.block_mut(blocks, active);
            block.runtime_error = original.runtime_error;
            if block.runtime_error.is_none() {
                exits.push((active, &original.terminator));
            }
        }
        let join = (plan.returns > 1).then(|| self.push_block(blocks));
        let output = join.filter(|_| *result != IrType::Unit).map(|_| self.new_var("inline_return", result.clone()));
        let mut returned = (output.clone().map_or(IrOperand::Const(IrConst::Unit), IrOperand::Var), join.unwrap_or(entry));

        for (id, terminator) in exits {
            let block = self.block_mut(blocks, id);
            block.terminator = match terminator {
                IrTerminator::Jump(target) => IrTerminator::Jump(mapped[target]),
                IrTerminator::Branch { cond, then_block, else_block } => IrTerminator::Branch {
                    cond: bind(cond, &local_values),
                    then_block: mapped[then_block],
                    else_block: mapped[else_block],
                },
                IrTerminator::Return(value) => {
                    let value = value.as_ref().map_or(IrOperand::Const(IrConst::Unit), |operand| bind(operand, &local_values));
                    if let Some(join) = join {
                        if let Some(dest) = &output {
                            block.instructions.push(IrInstruction::Move { dest: dest.clone(), src: value });
                        }
                        IrTerminator::Jump(join)
                    } else {
                        returned = (value, id);
                        continue;
                    }
                }
            };
        }
        // These locals are private to the replay. The caller can keep its
        // result without copying it again, but pre-mutation projections and
        // preservation facts no longer describe that result.
        for id in mutable_locals {
            self.mutable_local_ids.remove(&id);
            self.invalidate_local_value_projections(id);
            self.record_update_copied_fields.remove(&id);
        }
        returned
    }
}

fn remap(instruction: &IrInstruction, locals: &HashMap<usize, IrVar>, bind: &impl Fn(&IrOperand) -> IrOperand) -> IrInstruction {
    let dest = locals[&value_destination(instruction).expect("admitted inline instruction").id].clone();
    match instruction {
        IrInstruction::LoadConst { value, .. } => IrInstruction::LoadConst { dest, value: value.clone() },
        IrInstruction::Move { src, .. } => IrInstruction::Move { dest, src: bind(src) },
        IrInstruction::Binary { op, left, right, .. } => IrInstruction::Binary { dest, op: *op, left: bind(left), right: bind(right) },
        IrInstruction::Unary { op, operand, .. } => {
            let operand = bind(operand);
            if *op == UnaryOp::Deref && operand.ty() == dest.ty {
                IrInstruction::Move { dest, src: operand }
            } else {
                IrInstruction::Unary { dest, op: *op, operand }
            }
        }
        IrInstruction::FieldAccess { obj, field, .. } => IrInstruction::FieldAccess { dest, obj: bind(obj), field: field.clone() },
        IrInstruction::Index { arr, idx, .. } => IrInstruction::Index { dest, arr: bind(arr), idx: bind(idx) },
        IrInstruction::Tuple { fields, .. } => IrInstruction::Tuple { dest, fields: fields.iter().map(bind).collect() },
        IrInstruction::EnumConstruct { enum_name, variant, fields, .. } => IrInstruction::EnumConstruct {
            dest,
            enum_name: enum_name.clone(),
            variant: variant.clone(),
            fields: fields.iter().map(bind).collect(),
        },
        IrInstruction::EnumTag { operand, enum_name, .. } => {
            IrInstruction::EnumTag { dest, operand: bind(operand), enum_name: enum_name.clone() }
        }
        IrInstruction::EnumPayload { operand, enum_name, variant, field_index, .. } => IrInstruction::EnumPayload {
            dest,
            operand: bind(operand),
            enum_name: enum_name.clone(),
            variant: variant.clone(),
            field_index: *field_index,
        },
        _ => unreachable!("checked by value_destination"),
    }
}
