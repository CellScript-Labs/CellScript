//! Combine consecutive checked unsigned adjustments without duplicating a helper.

use super::*;
use crate::ir::type_visit::visit_instruction_variable_accesses;
use std::convert::Infallible;

#[derive(Clone, Copy)]
enum KernelOperand {
    Parameter(usize),
    Literal(u128),
}

#[derive(Clone, Copy)]
enum Operand<'a> {
    Local(&'a IrVar),
    Literal(u128),
}

impl KernelOperand {
    fn in_definition(value: &IrOperand, parameters: &[IrParam]) -> Option<Self> {
        match operand(value)? {
            Operand::Local(var) => parameters.iter().position(|param| param.binding.id == var.id).map(Self::Parameter),
            Operand::Literal(value) => Some(Self::Literal(value)),
        }
    }

    fn in_call(self, arguments: &[IrOperand]) -> Option<Operand<'_>> {
        match self {
            Self::Parameter(index) => operand(arguments.get(index)?),
            Self::Literal(value) => Some(Operand::Literal(value)),
        }
    }
}

fn operand(value: &IrOperand) -> Option<Operand<'_>> {
    match value {
        IrOperand::Var(var) if var.ty == IrType::U128 => Some(Operand::Local(var)),
        IrOperand::Const(IrConst::U128(value)) => Some(Operand::Literal(*value)),
        _ => None,
    }
}

struct CheckedKernel {
    op: BinaryOp,
    left: KernelOperand,
    right: KernelOperand,
    parameters: usize,
}

impl CheckedKernel {
    fn identify(function: &IrFunction) -> Option<Self> {
        let [block] = function.body.blocks.as_slice() else { return None };
        let [IrInstruction::Binary { dest, op, left, right }] = block.instructions.as_slice() else { return None };
        let IrTerminator::Return(Some(IrOperand::Var(result))) = &block.terminator else { return None };
        if block.runtime_error.is_some()
            || !matches!(op, BinaryOp::Add | BinaryOp::Sub)
            || dest.ty != IrType::U128
            || result.id != dest.id
            || function.return_type != Some(IrType::U128)
            || !function.effects.is_empty()
            || !function.body.borrow_regions.is_empty()
            || !function.body.enforced_claims.is_empty()
            || !function.body.trusted_external_calls.is_empty()
            || !function.body.zk_origins.is_empty()
            || function.params.iter().any(|param| {
                param.ty != IrType::U128 || param.is_mut || param.is_ref || param.is_read_ref || param.source != ParamSource::Default
            })
        {
            return None;
        }
        let left = KernelOperand::in_definition(left, &function.params)?;
        let right = KernelOperand::in_definition(right, &function.params)?;
        // The kernel must read every argument.
        match (left, right, function.params.len()) {
            (KernelOperand::Parameter(0), KernelOperand::Parameter(1), 2)
            | (KernelOperand::Parameter(1), KernelOperand::Parameter(0), 2)
            | (KernelOperand::Parameter(0), KernelOperand::Literal(_), 1)
            | (KernelOperand::Literal(_), KernelOperand::Parameter(0), 1) => {
                Some(Self { op: *op, left, right, parameters: function.params.len() })
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Step<'a> {
    op: BinaryOp,
    left: Operand<'a>,
    right: Operand<'a>,
    dest: &'a IrVar,
    helper: Option<&'a str>,
}

impl<'a> Step<'a> {
    fn after(self, previous: &IrVar) -> Option<Operand<'a>> {
        match (self.left, self.right) {
            (Operand::Local(left), right) if left.id == previous.id => Some(right),
            (left, Operand::Local(right)) if self.op == BinaryOp::Add && right.id == previous.id => Some(left),
            _ => None,
        }
    }

    fn initial_operands(self, following: Self) -> Option<(&'a IrVar, Operand<'a>)> {
        match (self.left, self.right) {
            (Operand::Local(input), amount @ Operand::Literal(_)) => Some((input, amount)),
            (amount @ Operand::Literal(_), Operand::Local(input)) if self.op == BinaryOp::Add => Some((input, amount)),
            (Operand::Local(left), Operand::Local(right)) => {
                let amount @ Operand::Local(repeated) = following.after(self.dest)? else { return None };
                if right.id == repeated.id {
                    Some((left, amount))
                } else if self.op == BinaryOp::Add && left.id == repeated.id {
                    Some((right, amount))
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

fn step<'a>(instruction: &'a IrInstruction, kernels: &HashMap<String, CheckedKernel>) -> Option<Step<'a>> {
    let (dest, op, left, right, helper) = match instruction {
        IrInstruction::Binary { dest, op, left, right } => (dest, *op, operand(left)?, operand(right)?, None),
        IrInstruction::Call { dest: Some(dest), func: IrCallTarget::Function(name), args } => {
            let kernel = kernels.get(name)?;
            if args.len() != kernel.parameters {
                return None;
            }
            (dest, kernel.op, kernel.left.in_call(args)?, kernel.right.in_call(args)?, Some(name.as_str()))
        }
        _ => return None,
    };
    if dest.ty != IrType::U128 || !matches!(op, BinaryOp::Add | BinaryOp::Sub) {
        return None;
    }
    Some(Step { op, left, right, dest, helper })
}

fn accumulate<'a>(amount: Operand<'a>, next: Operand<'a>) -> Option<Operand<'a>> {
    match (amount, next) {
        (Operand::Literal(amount), Operand::Literal(next)) => amount.checked_add(next).map(Operand::Literal),
        (Operand::Local(amount), Operand::Local(next)) if amount.id == next.id => Some(Operand::Local(amount)),
        _ => None,
    }
}

pub(in crate::ir) fn fuse_checked_adjustments(module: &mut IrModule) -> HashSet<String> {
    let kernels = module
        .items
        .iter()
        .filter_map(|item| match item {
            IrItem::Function(function) => CheckedKernel::identify(function).map(|kernel| (function.name.clone(), kernel)),
            _ => None,
        })
        .collect::<HashMap<_, _>>();
    let mut fused_helpers = HashSet::new();
    for item in &mut module.items {
        let (body, params) = match item {
            IrItem::Function(function) => (&mut function.body, &function.params),
            IrItem::Action(action) => (&mut action.body, &action.params),
            IrItem::Lock(lock) => (&mut lock.body, &lock.params),
            _ => continue,
        };
        fuse_body(body, params, &kernels, &mut fused_helpers);
    }
    fused_helpers
}

fn fuse_body(body: &mut IrBody, params: &[IrParam], kernels: &HashMap<String, CheckedKernel>, fused_helpers: &mut HashSet<String>) {
    if !body
        .blocks
        .iter()
        .any(|block| block.instructions.windows(2).any(|pair| pair.iter().all(|instruction| step(instruction, kernels).is_some())))
    {
        return;
    }
    let mut mentions = HashMap::<usize, usize>::new();
    let mut writes = params.iter().map(|param| (param.binding.id, 1)).collect::<HashMap<_, usize>>();
    let mut aliased = HashSet::new();
    for block in &body.blocks {
        for instruction in &block.instructions {
            visit_instruction_variable_accesses(instruction, |var, written| {
                *mentions.entry(var.id).or_default() += 1;
                if written && var.ty == IrType::U128 {
                    *writes.entry(var.id).or_default() += 1;
                }
                Ok::<_, Infallible>(())
            })
            .unwrap();
            if let IrInstruction::Unary { op: UnaryOp::Ref, operand: IrOperand::Var(var), .. }
            | IrInstruction::StoreVar { src: IrOperand::Var(var), .. } = instruction
                && var.ty == IrType::U128
            {
                aliased.insert(var.id);
            }
        }
        if let IrTerminator::Return(Some(IrOperand::Var(var))) | IrTerminator::Branch { cond: IrOperand::Var(var), .. } =
            &block.terminator
        {
            *mentions.entry(var.id).or_default() += 1;
        }
    }
    for region in &body.borrow_regions {
        *mentions.entry(region.view_binding.id).or_default() += 1;
    }
    for binding in &body.cell_bindings {
        if let Some(id) = binding.local_id {
            *mentions.entry(id).or_default() += 1;
        }
    }
    let mut boundaries = HashMap::<BlockId, HashSet<usize>>::new();
    for region in &body.borrow_regions {
        boundaries.entry(region.start_block).or_default().insert(region.start_instruction);
        if let (Some(block), Some(end)) = (region.end_block, region.end_instruction) {
            boundaries.entry(block).or_default().insert(end);
        }
    }

    let mut remapped = HashMap::new();
    let mut erased_locals = HashSet::new();
    for block in &mut body.blocks {
        let original = &block.instructions;
        let materialized = original
            .iter()
            .enumerate()
            .filter_map(|(position, instruction)| match instruction {
                IrInstruction::Move { dest, .. } | IrInstruction::LoadConst { dest, .. }
                    if dest.ty == IrType::U128 && writes.get(&dest.id) == Some(&1) && !aliased.contains(&dest.id) =>
                {
                    Some((dest.id, position))
                }
                _ => None,
            })
            .collect::<HashMap<_, _>>();
        let mut replacements = Vec::new();
        let mut start = 0;
        while start < original.len() {
            let Some(first) = step(&original[start], kernels) else {
                start += 1;
                continue;
            };
            let Some(second) = original.get(start + 1).and_then(|instruction| step(instruction, kernels)) else {
                start += 1;
                continue;
            };
            let Some((input, mut amount)) = first.initial_operands(second) else {
                start += 1;
                continue;
            };
            // A dynamic product can trap before the combined add/sub reads
            // the initial value. Require both inputs to have already been
            // copied into owned wide storage, with no intervening writes.
            if let Operand::Local(repeated) = amount
                && ![input, repeated].iter().all(|var| materialized.get(&var.id).is_some_and(|position| *position < start))
            {
                start += 1;
                continue;
            }
            let mut dest = first.dest;
            let mut steps = vec![first];
            while let Some(next) = original.get(start + steps.len()).and_then(|instruction| step(instruction, kernels)) {
                if next.op != first.op
                    || mentions.get(&dest.id) != Some(&2)
                    || boundaries.get(&block.id).is_some_and(|boundaries| boundaries.contains(&(start + steps.len())))
                {
                    break;
                }
                let Some(total) = next.after(dest).and_then(|next| accumulate(amount, next)) else { break };
                amount = total;
                dest = next.dest;
                steps.push(next);
            }
            // Leave short dynamic runs as adds/subs. Scaling adds another
            // checked operation, and needs an extra pair of wide operands.
            let minimum = if matches!(amount, Operand::Local(_)) { 4 } else { 2 };
            if steps.len() < minimum {
                start += 1;
                continue;
            }
            fused_helpers.extend(steps.iter().filter_map(|step| step.helper).map(str::to_owned));
            erased_locals.extend(steps[..steps.len() - 1].iter().map(|step| step.dest.id));
            let end = start + steps.len();
            let (scale, right) = match amount {
                Operand::Literal(value) => (None, IrOperand::Const(IrConst::U128(value))),
                Operand::Local(value) => {
                    // An unsigned product outside u128 necessarily implies
                    // overflow or underflow in the original monotone run.
                    // Both checks carry AggregateAmountMismatch.
                    let mut total = first.dest.clone();
                    total.name = "checked_adjustment_total".to_string();
                    let scale = IrInstruction::Binary {
                        dest: total.clone(),
                        op: BinaryOp::Mul,
                        left: IrOperand::Var(value.clone()),
                        right: IrOperand::Const(IrConst::U128(steps.len() as u128)),
                    };
                    (Some(scale), IrOperand::Var(total))
                }
            };
            let adjustment = IrInstruction::Binary { dest: dest.clone(), op: first.op, left: IrOperand::Var(input.clone()), right };
            replacements.push((start, end, scale, adjustment));
            start = end;
        }
        if replacements.is_empty() {
            continue;
        }
        let original = std::mem::take(&mut block.instructions);
        let mut instructions = Vec::with_capacity(original.len());
        let mut positions = Vec::with_capacity(original.len() + 1);
        let mut replacements = replacements.into_iter().peekable();
        let mut skip_until = 0;
        for (position, instruction) in original.into_iter().enumerate() {
            positions.push(instructions.len());
            if position < skip_until {
                continue;
            }
            if replacements.peek().is_some_and(|(start, ..)| *start == position) {
                let (_, end, scale, replacement) = replacements.next().expect("peeked replacement");
                skip_until = end;
                instructions.extend(scale);
                instructions.push(replacement);
            } else {
                instructions.push(instruction);
            }
        }
        positions.push(instructions.len());
        remapped.insert(block.id, positions);
        block.instructions = instructions;
    }
    for region in &mut body.borrow_regions {
        if let Some(positions) = remapped.get(&region.start_block) {
            region.start_instruction = positions[region.start_instruction];
        }
        if let (Some(block), Some(end)) = (region.end_block, &mut region.end_instruction)
            && let Some(positions) = remapped.get(&block)
        {
            *end = positions[*end];
        }
    }
    body.source_bindings.retain(|binding| !erased_locals.contains(&binding.value.id));
}
