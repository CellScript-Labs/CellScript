//! Lower single wide operations and combine consecutive checked unsigned adjustments.

use super::*;
use crate::ir::type_visit::visit_instruction_variable_accesses;
use crate::ir::u128_storage::{materialized_u128_destination, narrow_unsigned, readonly_witness_integer, u128_pair_result_type};
use std::collections::BTreeMap;
use std::convert::Infallible;

enum KernelOperand {
    Parameter(usize),
    Literal(IrConst),
}

#[derive(Clone, Copy)]
enum Operand<'a> {
    Local(&'a IrVar),
    Literal(&'a IrConst),
}

impl Operand<'_> {
    fn into_ir(self) -> IrOperand {
        match self {
            Self::Local(var) => IrOperand::Var(var.clone()),
            Self::Literal(value) => IrOperand::Const(value.clone()),
        }
    }

    fn ty(self) -> IrType {
        match self {
            Self::Local(var) => var.ty.clone(),
            Self::Literal(value) => value.ty(),
        }
    }
}

impl KernelOperand {
    fn in_definition(value: &IrOperand, parameters: &[IrParam]) -> Option<Self> {
        match operand(value)? {
            Operand::Local(var) => parameters.iter().position(|param| param.binding.id == var.id).map(Self::Parameter),
            Operand::Literal(value) => Some(Self::Literal(value.clone())),
        }
    }

    fn in_call<'a>(&'a self, arguments: &'a [IrOperand]) -> Option<Operand<'a>> {
        match self {
            Self::Parameter(index) => operand(arguments.get(*index)?),
            Self::Literal(value) => Some(Operand::Literal(value)),
        }
    }
}

fn operand(value: &IrOperand) -> Option<Operand<'_>> {
    match value {
        IrOperand::Var(var) if var.ty == IrType::U128 || narrow_unsigned(&var.ty) => Some(Operand::Local(var)),
        IrOperand::Const(value @ (IrConst::U8(_) | IrConst::U16(_) | IrConst::U32(_) | IrConst::U64(_) | IrConst::U128(_))) => {
            Some(Operand::Literal(value))
        }
        _ => None,
    }
}

fn result_type(op: BinaryOp, left: Operand<'_>, right: Operand<'_>) -> Option<IrType> {
    if left.ty() != IrType::U128 {
        return None;
    }
    let right = right.ty();
    if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
        return narrow_unsigned(&right).then_some(IrType::U128);
    }
    if right == IrType::U128 {
        u128_pair_result_type(op)
    } else {
        None
    }
}

struct WideKernel {
    op: BinaryOp,
    left: KernelOperand,
    right: KernelOperand,
    parameters: usize,
}

impl WideKernel {
    fn identify(function: &IrFunction) -> Option<Self> {
        let [block] = function.body.blocks.as_slice() else { return None };
        let [IrInstruction::Binary { dest, op, left, right }] = block.instructions.as_slice() else { return None };
        let IrTerminator::Return(Some(IrOperand::Var(result))) = &block.terminator else { return None };
        if block.runtime_error.is_some()
            || result_type(*op, operand(left)?, operand(right)?).as_ref() != Some(&dest.ty)
            || result.id != dest.id
            || function.return_type.as_ref() != Some(&dest.ty)
            || !function.effects.is_empty()
            || !function.body.borrow_regions.is_empty()
            || !function.body.enforced_claims.is_empty()
            || !function.body.trusted_external_calls.is_empty()
            || !function.body.zk_origins.is_empty()
            || function
                .params
                .iter()
                .any(|param| param.is_mut || param.is_ref || param.is_read_ref || param.source != ParamSource::Default)
        {
            return None;
        }
        let left = KernelOperand::in_definition(left, &function.params)?;
        let right = KernelOperand::in_definition(right, &function.params)?;
        // The kernel must read every argument.
        match (&left, &right, function.params.len()) {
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
            (Operand::Local(left), Operand::Local(right)) if self.op == BinaryOp::Add => {
                // Prefer the next amount as the adjustment. Order unrelated
                // operands by binding so a commuted call generates the same
                // plan as its hand-written equivalent.
                let input_is_right = match following.after(self.dest) {
                    Some(Operand::Local(amount)) if amount.id == left.id || amount.id == right.id => amount.id == left.id,
                    _ => right.id < left.id,
                };
                if input_is_right {
                    Some((right, Operand::Local(left)))
                } else {
                    Some((left, Operand::Local(right)))
                }
            }
            (Operand::Local(input), amount @ Operand::Local(_)) => Some((input, amount)),
            _ => None,
        }
    }
}

fn step<'a>(instruction: &'a IrInstruction, kernels: &'a HashMap<String, WideKernel>) -> Option<Step<'a>> {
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
    if result_type(op, left, right).as_ref() != Some(&dest.ty) {
        return None;
    }
    Some(Step { op, left, right, dest, helper })
}

#[derive(Default)]
struct Amounts<'a> {
    literal: u128,
    uses: BTreeMap<usize, (&'a IrVar, usize)>,
}

impl<'a> Amounts<'a> {
    fn push(&mut self, amount: Operand<'a>) -> Option<()> {
        match amount {
            Operand::Literal(IrConst::U128(value)) => self.literal = self.literal.checked_add(*value)?,
            Operand::Literal(_) => return None,
            Operand::Local(var) => self.uses.entry(var.id).or_insert((var, 0)).1 += 1,
        }
        Some(())
    }

    fn lower(self, steps: &[Step<'_>]) -> Option<(Vec<IrInstruction>, IrOperand)> {
        if self.uses.is_empty() {
            return (steps.len() >= 2).then_some((Vec::new(), IrOperand::Const(IrConst::U128(self.literal))));
        }
        let mut factors = BTreeMap::<usize, Vec<_>>::new();
        let operands = self.uses.len() + usize::from(self.literal != 0);
        for (value, count) in self.uses.into_values() {
            factors.entry(count).or_default().push(value);
        }
        let multiplications = factors.keys().filter(|count| **count > 1).count();
        // Leave the original sequence when the regrouping would eliminate
        // fewer than two checks. The multiplication has its own runtime cost.
        if operands + multiplications + 2 > steps.len() {
            return None;
        }
        let mut instructions = Vec::new();
        let mut intermediates = steps.iter().take(steps.len() - 1).map(|step| step.dest);
        let mut checked = |op, left, right| {
            let mut dest = intermediates.next().expect("regrouping uses fewer checked results than the original chain").clone();
            dest.name = "checked_adjustment_total".to_string();
            instructions.push(IrInstruction::Binary { dest: dest.clone(), op, left, right });
            IrOperand::Var(dest)
        };
        let mut terms = Vec::new();
        for (count, values) in factors {
            let sum = values
                .into_iter()
                .map(|value| IrOperand::Var(value.clone()))
                .reduce(|left, right| checked(BinaryOp::Add, left, right))
                .expect("nonempty factor");
            let term = if count > 1 { checked(BinaryOp::Mul, sum, IrOperand::Const(IrConst::U128(count as u128))) } else { sum };
            terms.push(term);
        }
        if self.literal != 0 {
            terms.push(IrOperand::Const(IrConst::U128(self.literal)));
        }
        // Each partition is nonnegative, so failure in a partial sum or
        // product implies the original same-direction chain would fail. If
        // the amount fits, the final adjustment preserves its exact result
        // and overflow/underflow behavior.
        let total = terms.into_iter().reduce(|left, right| checked(BinaryOp::Add, left, right)).expect("nonempty checked sum");
        Some((instructions, total))
    }
}

pub(in crate::ir) fn fuse_checked_adjustments(module: &mut IrModule) -> HashSet<String> {
    let kernels = module
        .items
        .iter()
        .filter_map(|item| match item {
            IrItem::Function(function) => WideKernel::identify(function).map(|kernel| (function.name.clone(), kernel)),
            _ => None,
        })
        .collect::<HashMap<_, _>>();
    let mut fused_helpers = HashSet::new();
    let called = module.items.iter().filter_map(callable_body).flat_map(call_targets).map(str::to_owned).collect::<HashSet<_>>();
    for item in &mut module.items {
        let (body, params, witness_entry_only) = match item {
            IrItem::Function(function) => (&mut function.body, &function.params, false),
            IrItem::Action(action) => (&mut action.body, &action.params, !called.contains(&action.name)),
            IrItem::Lock(lock) => (&mut lock.body, &lock.params, !called.contains(&lock.name)),
            _ => continue,
        };
        fuse_body(body, params, witness_entry_only, &kernels, &mut fused_helpers);
    }
    fused_helpers
}

fn fuse_body(
    body: &mut IrBody,
    params: &[IrParam],
    witness_entry_only: bool,
    kernels: &HashMap<String, WideKernel>,
    fused_helpers: &mut HashSet<String>,
) {
    if !body.blocks.iter().flat_map(|block| &block.instructions).any(|instruction| step(instruction, kernels).is_some()) {
        return;
    }
    let mut mentions = HashMap::<usize, usize>::new();
    let mut writes = params.iter().map(|param| (param.binding.id, 1)).collect::<HashMap<_, usize>>();
    let mut aliased = HashSet::new();
    for block in &body.blocks {
        for instruction in &block.instructions {
            visit_instruction_variable_accesses(instruction, |var, written| {
                *mentions.entry(var.id).or_default() += 1;
                if written && (var.ty == IrType::U128 || narrow_unsigned(&var.ty)) {
                    *writes.entry(var.id).or_default() += 1;
                }
                Ok::<_, Infallible>(())
            })
            .unwrap();
            if let IrInstruction::Unary { op: UnaryOp::Ref, operand: IrOperand::Var(var), .. }
            | IrInstruction::StoreVar { src: IrOperand::Var(var), .. } = instruction
                && (var.ty == IrType::U128 || narrow_unsigned(&var.ty))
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
            let Some(first) = step(&original[start], kernels).filter(|step| matches!(step.op, BinaryOp::Add | BinaryOp::Sub)) else {
                start += 1;
                continue;
            };
            let Some(second) = original.get(start + 1).and_then(|instruction| step(instruction, kernels)) else {
                start += 1;
                continue;
            };
            let Some((input, amount)) = first.initial_operands(second) else {
                start += 1;
                continue;
            };
            // Regrouping can change which arithmetic traps first. A variable
            // input must have been materialized before the original chain so
            // that a lazy source validation cannot move past a trap.
            let available = |amount| match amount {
                Operand::Literal(_) => true,
                Operand::Local(value) => {
                    [input, value].iter().all(|var| materialized.get(&var.id).is_some_and(|position| *position < start))
                }
            };
            let mut amounts = Amounts::default();
            if !available(amount) || amounts.push(amount).is_none() {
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
                let Some(amount) = next.after(dest).filter(|amount| available(*amount)) else { break };
                if amounts.push(amount).is_none() {
                    break;
                }
                dest = next.dest;
                steps.push(next);
            }
            let Some((mut instructions, right)) = amounts.lower(&steps) else {
                // Skip the scanned chain rather than rescanning each suffix
                // of a long series of separate, unrepeated amounts.
                start += steps.len();
                continue;
            };
            fused_helpers.extend(steps.iter().filter_map(|step| step.helper).map(str::to_owned));
            erased_locals.extend(steps[..steps.len() - 1].iter().map(|step| step.dest.id));
            let end = start + steps.len();
            instructions.push(IrInstruction::Binary { dest: dest.clone(), op: first.op, left: IrOperand::Var(input.clone()), right });
            replacements.push((start, end, instructions));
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
                let (_, end, replacement) = replacements.next().expect("peeked replacement");
                skip_until = end;
                instructions.extend(replacement);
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
    // The entry codec validates fixed-width witness values before entering
    // the body. An ordinary caller does not confer this guarantee.
    let initial = params
        .iter()
        .filter(|param| {
            witness_entry_only
                && readonly_witness_integer(param)
                && writes.get(&param.binding.id) == Some(&1)
                && body.cell_binding_for_local(param.binding.id).is_none()
        })
        .map(|param| param.binding.id)
        .collect::<HashSet<_>>();
    for block in &mut body.blocks {
        let mut materialized = initial.clone();
        for instruction in &mut block.instructions {
            if let Some(Step { op, left, right, dest, helper: Some(helper) }) = step(instruction, kernels)
                && [left, right].iter().all(|operand| match operand {
                    Operand::Local(var) => materialized.contains(&var.id),
                    Operand::Literal(_) => true,
                })
            {
                // All variable inputs have an established extent. Replay at
                // the call site without moving input validation.
                fused_helpers.insert(helper.to_owned());
                *instruction = IrInstruction::Binary { dest: dest.clone(), op, left: left.into_ir(), right: right.into_ir() };
            }
            let stored = materialized_u128_destination(instruction).or(match &*instruction {
                IrInstruction::LoadConst { dest, .. } | IrInstruction::Move { dest, .. } if narrow_unsigned(&dest.ty) => Some(dest),
                _ => None,
            });
            if let Some(dest) = stored
                && writes.get(&dest.id) == Some(&1)
                && !aliased.contains(&dest.id)
            {
                materialized.insert(dest.id);
            }
        }
    }
}
