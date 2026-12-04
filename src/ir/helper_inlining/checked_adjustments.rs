//! Combine consecutive checked unsigned adjustments without duplicating a helper.

use super::*;
use std::convert::Infallible;

#[derive(Clone, Copy)]
enum KernelOperand {
    Parameter(usize),
    Literal(u128),
}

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
        // The kernel must read every argument. At a replacement site exactly
        // one operand will be a literal and the other a checked u128 value.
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

struct Adjustment<'a> {
    op: BinaryOp,
    input: &'a IrVar,
    amount: u128,
    dest: &'a IrVar,
    helper: Option<&'a str>,
}

fn adjustment<'a>(instruction: &'a IrInstruction, kernels: &HashMap<String, CheckedKernel>) -> Option<Adjustment<'a>> {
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
    if dest.ty != IrType::U128 {
        return None;
    }
    let (input, amount) = match (op, left, right) {
        (BinaryOp::Add | BinaryOp::Sub, Operand::Local(input), Operand::Literal(amount))
        | (BinaryOp::Add, Operand::Literal(amount), Operand::Local(input)) => (input, amount),
        _ => return None,
    };
    Some(Adjustment { op, input, amount, dest, helper })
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
        let body = match item {
            IrItem::Function(function) => &mut function.body,
            IrItem::Action(action) => &mut action.body,
            IrItem::Lock(lock) => &mut lock.body,
            _ => continue,
        };
        fuse_body(body, &kernels, &mut fused_helpers);
    }
    fused_helpers
}

fn fuse_body(body: &mut IrBody, kernels: &HashMap<String, CheckedKernel>, fused_helpers: &mut HashSet<String>) {
    if !body.blocks.iter().any(|block| {
        block.instructions.windows(2).any(|pair| pair.iter().all(|instruction| adjustment(instruction, kernels).is_some()))
    }) {
        return;
    }
    let mut mentions = HashMap::<usize, usize>::new();
    for block in &body.blocks {
        for instruction in &block.instructions {
            visit_instruction_variables(instruction, |var| {
                *mentions.entry(var.id).or_default() += 1;
                Ok::<_, Infallible>(())
            })
            .unwrap();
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
        let mut replacements = Vec::new();
        let mut start = 0;
        while start < original.len() {
            let Some(first) = adjustment(&original[start], kernels) else {
                start += 1;
                continue;
            };
            let mut amount = first.amount;
            let mut dest = first.dest;
            let mut end = start + 1;
            while let Some(next) = original.get(end).and_then(|instruction| adjustment(instruction, kernels)) {
                if next.op != first.op
                    || next.input.id != dest.id
                    || mentions.get(&dest.id) != Some(&2)
                    || boundaries.get(&block.id).is_some_and(|boundaries| boundaries.contains(&end))
                {
                    break;
                }
                let Some(total) = amount.checked_add(next.amount) else { break };
                // Both unsigned operands move the value monotonically. If
                // their sum fits a limb pair, the last check fails exactly
                // when at least one of the original checked steps fails.
                if end == start + 1
                    && let Some(name) = first.helper
                {
                    fused_helpers.insert(name.to_string());
                }
                if let Some(name) = next.helper {
                    fused_helpers.insert(name.to_string());
                }
                erased_locals.insert(dest.id);
                amount = total;
                dest = next.dest;
                end += 1;
            }
            if end > start + 1 {
                replacements.push((
                    start,
                    end,
                    IrInstruction::Binary {
                        dest: dest.clone(),
                        op: first.op,
                        left: IrOperand::Var(first.input.clone()),
                        right: IrOperand::Const(IrConst::U128(amount)),
                    },
                ));
            }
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
            if replacements.peek().is_some_and(|(start, _, _)| *start == position) {
                let (_, end, replacement) = replacements.next().expect("peeked replacement");
                skip_until = end;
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
