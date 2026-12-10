//! Propagate by-value Boolean constants and unsigned bounds across the direct
//! call graph of one selected entry. Entry arguments start unconstrained.

use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
};

use super::{
    condition_fusion::{local_rewrite_anchors, BlockWorklist, ControlFlowGraph},
    effective_reachable_blocks,
    type_visit::visit_instruction_variable_accesses,
    BlockId, IrBody, IrConst, IrInstruction, IrItem, IrModule, IrOperand, IrParam, IrTerminator, IrType,
};
use crate::{
    ast::{BinaryOp, UnaryOp},
    runtime_errors::CellScriptRuntimeError,
};

const PASSES: usize = 8;
const WORK_BUDGET: usize = 250_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    first: u64,
    last: u64,
}

impl Range {
    const ALL: Self = Self { first: 0, last: u64::MAX };

    fn exact(value: u64) -> Self {
        Self { first: value, last: value }
    }

    fn hull(self, other: Self) -> Self {
        Self { first: self.first.min(other.first), last: self.last.max(other.last) }
    }

    fn restrict(self, comparison: Comparison, yes: bool) -> Option<Self> {
        let bound = comparison.bound;
        let mut range = self;
        match (comparison.op, yes) {
            (BinaryOp::Lt, true) | (BinaryOp::Ge, false) => range.last = range.last.min(bound.checked_sub(1)?),
            (BinaryOp::Le, true) | (BinaryOp::Gt, false) => range.last = range.last.min(bound),
            (BinaryOp::Gt, true) | (BinaryOp::Le, false) => range.first = range.first.max(bound.checked_add(1)?),
            (BinaryOp::Ge, true) | (BinaryOp::Lt, false) => range.first = range.first.max(bound),
            (BinaryOp::Eq, true) | (BinaryOp::Ne, false) => {
                range.first = range.first.max(bound);
                range.last = range.last.min(bound);
            }
            (BinaryOp::Eq, false) | (BinaryOp::Ne, true) if bound == range.first => range.first = bound.checked_add(1)?,
            (BinaryOp::Eq, false) | (BinaryOp::Ne, true) if bound == range.last => range.last = bound.checked_sub(1)?,
            _ => {}
        }
        (range.first <= range.last).then_some(range)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Comparison {
    local: usize,
    op: BinaryOp,
    bound: u64,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Facts {
    ranges: HashMap<usize, Range>,
    booleans: HashMap<usize, bool>,
    comparisons: HashMap<usize, Comparison>,
}

impl Facts {
    fn range(&self, operand: &IrOperand) -> Range {
        match operand {
            IrOperand::Const(IrConst::U64(value)) => Range::exact(*value),
            IrOperand::Var(var) if var.ty == IrType::U64 => self.ranges.get(&var.id).copied().unwrap_or(Range::ALL),
            _ => Range::ALL,
        }
    }

    fn boolean(&self, operand: &IrOperand) -> Option<bool> {
        match operand {
            IrOperand::Const(IrConst::Bool(value)) => Some(*value),
            IrOperand::Var(var) if var.ty == IrType::Bool => self.booleans.get(&var.id).copied().or_else(|| {
                let comparison = *self.comparisons.get(&var.id)?;
                let range = self.ranges.get(&comparison.local).copied().unwrap_or(Range::ALL);
                if range.restrict(comparison, true).is_none() {
                    Some(false)
                } else {
                    range.restrict(comparison, false).is_none().then_some(true)
                }
            }),
            _ => None,
        }
    }

    fn merge(&mut self, other: &Self) -> bool {
        let before = self.clone();
        self.ranges.retain(|id, range| {
            let Some(incoming) = other.ranges.get(id) else { return false };
            *range = range.hull(*incoming);
            *range != Range::ALL
        });
        self.booleans.retain(|id, value| other.booleans.get(id) == Some(value));
        self.comparisons.retain(|id, value| other.comparisons.get(id) == Some(value));
        *self != before
    }

    fn forget(&mut self, id: usize) {
        self.ranges.remove(&id);
        self.booleans.remove(&id);
        self.comparisons.retain(|result, predicate| *result != id && predicate.local != id);
    }

    fn comparison(&self, operand: &IrOperand) -> Option<Comparison> {
        let IrOperand::Var(var) = operand else { return None };
        self.comparisons.get(&var.id).copied()
    }

    fn compare(&self, left: &IrOperand, op: BinaryOp, right: &IrOperand) -> Option<Comparison> {
        let Range { first, last } = self.range(right);
        if let IrOperand::Var(local) = left
            && local.ty == IrType::U64
            && first == last
            && matches!(op, BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge | BinaryOp::Eq | BinaryOp::Ne)
        {
            // Store the value used when evaluating this comparison. An
            // assignment to the right operand cannot change that snapshot.
            return Some(Comparison { local: local.id, op, bound: first });
        }
        None
    }

    fn apply(&mut self, instruction: &IrInstruction, aliases: &HashSet<usize>) {
        let value = match instruction {
            IrInstruction::Move { dest, src } if dest.ty == IrType::Bool || dest.ty == IrType::U64 => {
                Some((dest.id, self.range(src), self.boolean(src), self.comparison(src)))
            }
            IrInstruction::LoadConst { dest, value } => match value {
                IrConst::U64(value) => Some((dest.id, Range::exact(*value), None, None)),
                IrConst::Bool(value) => Some((dest.id, Range::ALL, Some(*value), None)),
                _ => None,
            },
            IrInstruction::Unary { dest, op: UnaryOp::Not, operand } => {
                Some((dest.id, Range::ALL, self.boolean(operand).map(|value| !value), None))
            }
            IrInstruction::Binary { dest, op, left, right } if dest.ty == IrType::Bool => {
                Some((dest.id, Range::ALL, None, self.compare(left, *op, right)))
            }
            _ => None,
        };
        visit_instruction_variable_accesses(instruction, |var, write| {
            if write && matches!(var.ty, IrType::U64 | IrType::Bool) {
                self.forget(var.id);
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
        if let Some((id, range, boolean, comparison)) = value
            && !aliases.contains(&id)
        {
            if range != Range::ALL {
                self.ranges.insert(id, range);
            }
            if let Some(boolean) = boolean {
                self.booleans.insert(id, boolean);
            }
            if let Some(comparison) = comparison.filter(|comparison| comparison.local != id && !aliases.contains(&comparison.local)) {
                self.comparisons.insert(id, comparison);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Arg {
    range: Range,
    boolean: Option<bool>,
}

type Arguments = HashMap<String, Vec<Arg>>;

fn body(item: &IrItem) -> Option<(&str, &[IrParam], &IrBody)> {
    match item {
        IrItem::Action(item) => Some((&item.name, &item.params, &item.body)),
        IrItem::Lock(item) => Some((&item.name, &item.params, &item.body)),
        IrItem::Function(item) => Some((&item.name, &item.params, &item.body)),
        _ => None,
    }
}

fn collect_call(calls: &mut Arguments, instruction: &IrInstruction, facts: &Facts) -> Option<()> {
    if let IrInstruction::Call { func, args, .. } = instruction
        && let Some(symbol) = func.function_symbol()
    {
        let supplied = args.iter().map(|arg| Arg { range: facts.range(arg), boolean: facts.boolean(arg) });
        if let Some(prior) = calls.get_mut(symbol) {
            if prior.len() != args.len() {
                return None;
            }
            for (old, new) in prior.iter_mut().zip(supplied) {
                old.range = old.range.hull(new.range);
                if old.boolean != new.boolean {
                    old.boolean = None;
                }
            }
        } else {
            calls.insert(symbol.to_owned(), supplied.collect());
        }
    }
    Some(())
}

fn propagate(
    body: &IrBody,
    params: &[IrParam],
    args: &[Arg],
    calls: &mut Arguments,
    budget: &mut usize,
) -> Option<HashMap<BlockId, bool>> {
    if body.blocks.is_empty() {
        return Some(HashMap::new());
    }
    let mut aliases =
        params.iter().filter(|param| param.is_ref || param.is_read_ref).map(|param| param.binding.id).collect::<HashSet<_>>();
    for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
        match instruction {
            IrInstruction::Unary { op: UnaryOp::Ref, operand: IrOperand::Var(var), .. } => {
                aliases.insert(var.id);
            }
            IrInstruction::ReadRef { .. } | IrInstruction::StoreVar { .. } | IrInstruction::LoadVar { .. } => {
                for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
                    collect_call(calls, instruction, &Facts::default())?;
                }
                return Some(HashMap::new());
            }
            _ => {}
        }
    }
    let mut entry = Facts::default();
    for (param, arg) in params.iter().zip(args) {
        if aliases.contains(&param.binding.id) {
            continue;
        }
        if param.ty == IrType::U64 && arg.range != Range::ALL {
            entry.ranges.insert(param.binding.id, arg.range);
        }
        if param.ty == IrType::Bool
            && let Some(boolean) = arg.boolean
        {
            entry.booleans.insert(param.binding.id, boolean);
        }
    }
    let graph = ControlFlowGraph::new(&body.blocks);
    let mut incoming = vec![None; body.blocks.len()];
    incoming[0] = Some(entry);
    let mut work = BlockWorklist::new(body.blocks.len(), [0]);
    while let Some(index) = work.pop() {
        let block = &body.blocks[index];
        *budget = budget.checked_sub(block.instructions.len() + 1)?;
        if block.runtime_error.is_some() {
            continue;
        }
        let mut facts = incoming[index].clone()?;
        for instruction in &block.instructions {
            facts.apply(instruction, &aliases);
        }
        for (edge, target) in graph.edges[index].into_iter().enumerate().filter_map(|(edge, target)| Some((edge, target?))) {
            let mut edge_facts = facts.clone();
            if let IrTerminator::Branch { cond, .. } = &block.terminator {
                let yes = edge == 0;
                if facts.boolean(cond).is_some_and(|value| value != yes) {
                    continue;
                }
                if let Some(test) = facts.comparison(cond) {
                    let range = facts.ranges.get(&test.local).copied().unwrap_or(Range::ALL);
                    let Some(narrowed) = range.restrict(test, yes) else { continue };
                    if narrowed != Range::ALL {
                        edge_facts.ranges.insert(test.local, narrowed);
                    }
                }
            }
            let changed = if let Some(previous) = &mut incoming[target] {
                previous.merge(&edge_facts)
            } else {
                incoming[target] = Some(edge_facts);
                true
            };
            if changed {
                work.push(target);
            }
        }
    }
    let mut branches = HashMap::new();
    for (block, facts) in body.blocks.iter().zip(incoming) {
        let Some(mut facts) = facts else { continue };
        for instruction in &block.instructions {
            collect_call(calls, instruction, &facts)?;
            facts.apply(instruction, &aliases);
        }
        if let IrTerminator::Branch { cond: cond @ IrOperand::Var(_), .. } = &block.terminator
            && let Some(value) = facts.boolean(cond)
        {
            branches.insert(block.id, value);
        }
    }
    Some(branches)
}

pub(crate) fn specialize_direct_branches(module: &mut IrModule) -> bool {
    let mut args = Arguments::new();
    let mut budget = WORK_BUDGET;
    let mut branches = HashMap::new();
    // Every round starts with an overapproximation of all calls from the
    // selected entry. Each subsequent round joins its callers before using
    // their facts, so stopping early never requires assuming convergence.
    for _ in 0..PASSES {
        let mut incoming = Arguments::new();
        branches.clear();
        for item in &module.items {
            if let Some((name, params, body)) = body(item) {
                let bounds = match args.get(name) {
                    Some(bounds) if matches!(item, IrItem::Function(_)) => {
                        if bounds.len() != params.len() {
                            return false;
                        }
                        bounds.as_slice()
                    }
                    _ => &[],
                };
                let Some(result) = propagate(body, params, bounds, &mut incoming, &mut budget) else { return false };
                if !result.is_empty() {
                    branches.insert(name.to_owned(), result);
                }
            }
        }
        if args == incoming {
            break;
        }
        args = incoming;
    }

    let mut changed = false;
    for item in &mut module.items {
        let (name, body) = match item {
            IrItem::Function(function) => (&function.name, &mut function.body),
            _ => continue,
        };
        let Some(known) = branches.get(name) else { continue };
        // These separate inventories can generate prelude code or carry
        // independent bindings even when a body block is unreachable.
        if !body.cell_bindings.is_empty()
            || !body.consume_set.is_empty()
            || !body.read_refs.is_empty()
            || !body.create_set.is_empty()
            || !body.mutate_set.is_empty()
            || !body.write_intents.is_empty()
            || !body.bounded_collection_ops.is_empty()
            || !body.trusted_external_calls.is_empty()
            || !body.zk_origins.is_empty()
        {
            continue;
        }
        let protected = local_rewrite_anchors(body, &HashSet::new());
        let numeric_failures = body
            .blocks
            .iter()
            .filter(|block| block.runtime_error == Some(CellScriptRuntimeError::NumericOrDiscriminantInvalid))
            .map(|block| block.id)
            .collect::<HashSet<_>>();
        let mut candidate = body.clone();
        for block in &mut candidate.blocks {
            if !protected.contains(&block.id)
                && let Some(&value) = known.get(&block.id)
                && let IrTerminator::Branch { cond, else_block, .. } = &mut block.terminator
                // The independent checker proves a surviving narrowing move from its
                // executable range guard. Caller facts are not part of that record.
                && !(value && numeric_failures.contains(else_block))
            {
                *cond = IrOperand::Const(IrConst::Bool(value));
            }
        }
        let previous = effective_reachable_blocks(body);
        let next = effective_reachable_blocks(&candidate);
        if next != previous && protected.iter().all(|id| next.contains(id)) {
            candidate.blocks.retain(|block| next.contains(&block.id));
            for block in &mut candidate.blocks {
                if block.runtime_error.is_some() {
                    block.terminator = IrTerminator::Return(None);
                } else if let IrTerminator::Branch { cond: IrOperand::Const(IrConst::Bool(value)), then_block, else_block } =
                    block.terminator
                {
                    block.terminator = IrTerminator::Jump(if value { then_block } else { else_block });
                }
            }
            candidate
                .materialized_branches
                .retain(|branch| [branch.start, branch.on_true, branch.on_false, branch.join].iter().all(|id| next.contains(id)));
            *body = candidate;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::IrVar;

    #[test]
    fn exact_comparison_operand_is_snapshotted_at_evaluation() {
        let variable = |id, name: &str, ty| IrVar { id, name: name.into(), ty };
        let value = variable(0, "value", IrType::U64);
        let maximum = variable(1, "maximum", IrType::U64);
        let exceeds = variable(2, "exceeds", IrType::Bool);
        let comparison = IrInstruction::Binary {
            dest: exceeds.clone(),
            op: BinaryOp::Gt,
            left: IrOperand::Var(value.clone()),
            right: IrOperand::Var(maximum.clone()),
        };
        let aliases = HashSet::new();
        let mut facts = Facts::default();
        facts.ranges.insert(maximum.id, Range { first: 22, last: 23 });
        facts.apply(&comparison, &aliases);
        assert!(facts.comparisons.is_empty());

        facts.ranges.insert(maximum.id, Range::exact(23));
        facts.apply(&comparison, &aliases);
        facts.apply(&IrInstruction::LoadConst { dest: maximum, value: IrConst::U64(31) }, &aliases);
        facts.ranges.insert(value.id, Range::exact(24));
        assert_eq!(facts.boolean(&IrOperand::Var(exceeds)), Some(true));
    }
}
