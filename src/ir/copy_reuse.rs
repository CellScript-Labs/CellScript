//! Eliminate scalar copies using equality at joins and liveness on the CFG.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;

use super::branch_threading::reachable;
use super::condition_fusion::{local_rewrite_anchors, BlockWorklist, ControlFlowGraph};
use super::type_visit::visit_instruction_variable_accesses;
use super::u128_storage::{exclude_written_u128_locals, materialized_u128_destination, owned_u128_locals, readonly_witness_u128};
use super::{scalar, BlockId, IrBlock, IrBody, IrConst, IrInstruction, IrOperand, IrParam, IrTerminator, IrType, IrVar};
use crate::ast::{BinaryOp, ParamSource, UnaryOp};

const MAX_FACT_WORK: usize = 262_144;
type Values = Vec<Option<usize>>;

const MAX_SOLVER_WORK: usize = MAX_FACT_WORK * 8;

pub(super) fn eliminate_scalar_copies(body: &mut IrBody, params: &[IrParam], witness_entry: bool, lifecycle: &HashSet<BlockId>) {
    let Some(locals) = Locals::collect(body, params, witness_entry) else { return };
    let ControlFlowGraph { mut edges, .. } = ControlFlowGraph::new(&body.blocks);
    let mut initial = vec![None; locals.vars.len()];
    for param in params.iter().filter_map(|param| locals.index(&param.binding)) {
        initial[param] = Some(param);
    }
    let Some(incoming) = reaching_values(&body.blocks, &edges, &locals, initial) else { return };
    let protected = local_rewrite_anchors(body, lifecycle);
    let mut blocks = body.blocks.clone();
    let mut copies = vec![Vec::new(); blocks.len()];
    let mut decisions = Vec::new();
    let mut changed = false;
    for (index, (block, values)) in blocks.iter_mut().zip(incoming).enumerate() {
        let Some(mut values) = values else { continue };
        if protected.contains(&block.id) || block.runtime_error.is_some() {
            continue;
        }
        for (position, instruction) in block.instructions.iter_mut().enumerate() {
            if let Some(constant) = locals.fold_comparison(instruction, &values) {
                *instruction = constant;
                changed = true;
            }
            let (destination, operands) = match instruction {
                IrInstruction::Move { dest, src } | IrInstruction::Unary { dest, op: UnaryOp::Neg | UnaryOp::Not, operand: src } => {
                    (Some(dest.id), [Some(src), None])
                }
                IrInstruction::Binary { dest, left, right, .. } => (Some(dest.id), [Some(left), Some(right)]),
                _ => (None, [None, None]),
            };
            for operand in operands.into_iter().flatten() {
                locals.reuse(operand, &values, destination);
            }
            let result = locals.transfer(instruction, &mut values, locals.vars.len() + position);
            copies[index].push(if matches!(instruction, IrInstruction::Move { .. }) { result } else { None });
        }
        if let IrTerminator::Branch { cond: IrOperand::Var(var), .. } = &block.terminator
            && let Some(IrInstruction::Move { dest, src: IrOperand::Const(IrConst::Bool(value)) }) = block.instructions.last()
            && var.id == dest.id
        {
            decisions.push((index, usize::from(!value)));
        }
    }

    let retained = prune_decided_copy_paths(&mut blocks, &mut edges, &copies, &decisions, &protected);
    let Some(outgoing) = live_exits(&blocks, &edges, &copies, &locals) else { return };
    let mut reads = Vec::new();
    for ((block, mut live), copies) in blocks.iter_mut().zip(outgoing).zip(copies) {
        if copies.is_empty() {
            continue;
        }
        let mut erase = vec![false; copies.len()];
        live_before(block, &locals, &copies, &mut live, &mut reads, |position| erase[position] = true);
        if erase.contains(&true) {
            changed = true;
            let mut erase = erase.into_iter();
            block.instructions.retain(|_| !erase.next().expect("one entry per instruction"));
        }
    }
    if let Some(retained) = retained {
        blocks = blocks.into_iter().zip(retained).filter_map(|(block, keep)| keep.then_some(block)).collect();
        changed = true;
    }
    if changed {
        body.blocks = blocks;
    }
    propagate_scalar_destinations(&mut body.blocks, &locals, &protected);
}

fn prune_decided_copy_paths(
    blocks: &mut [IrBlock],
    edges: &mut Vec<[Option<usize>; 2]>,
    copies: &[Vec<Option<usize>>],
    decisions: &[(usize, usize)],
    protected: &HashSet<BlockId>,
) -> Option<Vec<bool>> {
    if decisions.is_empty() {
        return None;
    }
    let before = reachable(edges, [0]);
    let mut selected = edges.clone();
    for &(index, edge) in decisions {
        selected[index] = [selected[index][edge], None];
    }
    // Existing detached blocks retain their successors. Newly detached paths
    // may disappear only when they contain proven copies and no proof anchors.
    let retained =
        reachable(&selected, std::iter::once(0).chain(before.iter().enumerate().filter_map(|(index, live)| (!live).then_some(index))));
    for (index, block) in blocks.iter().enumerate() {
        if !retained[index]
            && (protected.contains(&block.id)
                || block.runtime_error.is_some()
                || matches!(block.terminator, IrTerminator::Return(_))
                || copies[index].len() != block.instructions.len()
                || copies[index].iter().any(Option::is_none))
        {
            return None;
        }
    }
    for &(index, edge) in decisions {
        let target = edges[index][edge].expect("known decision has a selected successor");
        blocks[index].terminator = IrTerminator::Jump(blocks[target].id);
    }
    *edges = selected;
    Some(retained)
}

// An adjacent copy of a single-use result can write directly to its final
// slot. Keep the producer at its original point, including its failure check.
fn propagate_scalar_destinations(blocks: &mut [IrBlock], locals: &Locals, protected: &HashSet<BlockId>) {
    let mut uses = vec![[0usize; 2]; locals.vars.len()];
    for block in blocks.iter() {
        for instruction in &block.instructions {
            visit_instruction_variable_accesses(instruction, |var, write| {
                if let Some(slot) = locals.index(var) {
                    uses[slot][usize::from(write)] += 1;
                }
                Ok::<_, Infallible>(())
            })
            .unwrap();
        }
        if let IrTerminator::Return(Some(IrOperand::Var(var))) | IrTerminator::Branch { cond: IrOperand::Var(var), .. } =
            &block.terminator
            && let Some(slot) = locals.index(var)
        {
            uses[slot][0] += 1;
        }
    }
    for block in blocks.iter_mut().filter(|block| !protected.contains(&block.id) && block.runtime_error.is_none()) {
        let mut removed = Vec::new();
        for index in 1..block.instructions.len() {
            let (before, after) = block.instructions.split_at_mut(index);
            let IrInstruction::Move { dest, src: IrOperand::Var(source) } = &after[0] else { continue };
            let Some(source_slot) = locals.index(source) else { continue };
            if uses[source_slot] != [1, 1] || locals.index(dest).is_none() || source.ty != dest.ty {
                continue;
            }
            let producer = before.last_mut().unwrap();
            if source.ty == IrType::U128 && materialized_u128_destination(producer).is_none() {
                continue;
            }
            let (IrInstruction::Binary { dest: temporary, .. }
            | IrInstruction::Unary { dest: temporary, op: UnaryOp::Neg | UnaryOp::Not, .. }) = producer
            else {
                continue;
            };
            if temporary.id == source.id {
                *temporary = dest.clone();
                removed.push(index);
            }
        }
        if !removed.is_empty() {
            let mut removed = removed.into_iter().peekable();
            let mut index = 0;
            block.instructions.retain(|_| {
                let keep = removed.next_if_eq(&index).is_none();
                index += 1;
                keep
            });
        }
    }
}

fn reaching_values(blocks: &[IrBlock], edges: &[[Option<usize>; 2]], locals: &Locals, initial: Values) -> Option<Vec<Option<Values>>> {
    let size = initial.len();
    let mut incoming = vec![None; blocks.len()];
    let mut pending = BlockWorklist::new(blocks.len(), [0]);
    let mut budget = MAX_SOLVER_WORK;
    incoming[0] = Some(initial);
    while let Some(index) = pending.pop() {
        let block = &blocks[index];
        budget = budget.checked_sub(size * (block.instructions.len() + 3))?;
        let mut output = incoming[index].as_ref()?.clone();
        for (position, instruction) in block.instructions.iter().enumerate() {
            // Incoming labels are canonical slot indices. A result written
            // here gets a fresh class even when this block is revisited.
            locals.transfer(instruction, &mut output, size + position);
        }
        canonicalize(&mut output);
        for successor in edges[index].into_iter().flatten() {
            let changed = if let Some(previous) = &mut incoming[successor] {
                intersect(previous, &output)
            } else {
                incoming[successor] = Some(output.clone());
                true
            };
            if changed {
                pending.push(successor);
            }
        }
    }
    Some(incoming)
}

fn canonicalize(values: &mut [Option<usize>]) {
    let mut classes = HashMap::new();
    for (slot, value) in values.iter_mut().enumerate() {
        *value = value.map(|label| *classes.entry(label).or_insert(slot));
    }
}

// Two locals remain equal when they belong to the same class on every
// predecessor. The class labels can differ between predecessors.
fn intersect(previous: &mut [Option<usize>], incoming: &[Option<usize>]) -> bool {
    let mut classes = HashMap::new();
    let mut changed = false;
    for (slot, (left, right)) in previous.iter_mut().zip(incoming).enumerate() {
        let common = left.zip(*right).map(|pair| *classes.entry(pair).or_insert(slot));
        changed |= *left != common;
        *left = common;
    }
    changed
}

fn live_exits(
    blocks: &[IrBlock],
    edges: &[[Option<usize>; 2]],
    copies: &[Vec<Option<usize>>],
    locals: &Locals,
) -> Option<Vec<Vec<bool>>> {
    let size = locals.vars.len();
    let mut predecessors = vec![Vec::new(); blocks.len()];
    for (index, successors) in edges.iter().enumerate() {
        for successor in successors.iter().flatten() {
            predecessors[*successor].push(index);
        }
    }
    let mut outgoing = vec![vec![false; size]; blocks.len()];
    let mut pending = BlockWorklist::new(blocks.len(), (0..blocks.len()).rev());
    let mut budget = MAX_SOLVER_WORK;
    let mut reads = Vec::new();
    while let Some(index) = pending.pop() {
        let block = &blocks[index];
        budget = budget.checked_sub(size * (block.instructions.len() + predecessors[index].len() + 1))?;
        let mut live = outgoing[index].clone();
        live_before(block, locals, &copies[index], &mut live, &mut reads, |_| {});
        for &predecessor in &predecessors[index] {
            let mut changed = false;
            for (previous, required) in outgoing[predecessor].iter_mut().zip(&live) {
                changed |= *required && !*previous;
                *previous |= *required;
            }
            if changed {
                pending.push(predecessor);
            }
        }
    }
    Some(outgoing)
}

fn live_before(
    block: &IrBlock,
    locals: &Locals,
    copies: &[Option<usize>],
    live: &mut [bool],
    reads: &mut Vec<usize>,
    mut erase: impl FnMut(usize),
) {
    if let IrTerminator::Return(Some(IrOperand::Var(var))) | IrTerminator::Branch { cond: IrOperand::Var(var), .. } = &block.terminator
        && let Some(slot) = locals.index(var)
    {
        live[slot] = true;
    }
    for (position, instruction) in block.instructions.iter().enumerate().rev() {
        // A removable copy makes its input live only when its result is live.
        if copies.get(position).is_some_and(|dest| dest.is_some_and(|slot| !live[slot])) {
            erase(position);
            continue;
        }
        visit_instruction_variable_accesses(instruction, |var, write| {
            if let Some(slot) = locals.index(var) {
                if write {
                    live[slot] = false;
                } else {
                    reads.push(slot);
                }
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
        for slot in reads.drain(..) {
            live[slot] = true;
        }
    }
}

struct Locals {
    vars: Vec<IrVar>,
    indices: HashMap<usize, usize>,
    witnesses: HashSet<usize>,
}

impl Locals {
    fn collect(body: &IrBody, params: &[IrParam], witness_entry: bool) -> Option<Self> {
        let mut wide = owned_u128_locals(body, params);
        let mut witnesses = params
            .iter()
            .filter(|param| witness_entry && readonly_witness_u128(param))
            .map(|param| param.binding.id)
            .collect::<HashSet<_>>();
        exclude_written_u128_locals(body, &mut witnesses);
        wide.extend(&witnesses);
        let mut pinned = params
            .iter()
            .filter(|param| param.is_ref || param.is_read_ref || !matches!(param.source, ParamSource::Default | ParamSource::Witness))
            .map(|param| param.binding.id)
            .collect::<HashSet<_>>();
        pinned.extend(body.cell_bindings.iter().filter_map(|binding| binding.local_id));
        pinned.extend(body.borrow_regions.iter().map(|loan| loan.view_binding.id));
        let mut candidates = HashMap::<usize, (IrVar, usize)>::new();
        let mut steps = body.blocks.len();
        let mut has_copy = false;
        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            steps += 1;
            match instruction {
                IrInstruction::Unary { op: UnaryOp::Ref, operand: IrOperand::Var(var), .. } => {
                    pinned.insert(var.id);
                }
                IrInstruction::StoreVar { .. } | IrInstruction::LoadVar { .. } => return None,
                IrInstruction::Move { dest, .. } if scalar(&dest.ty) => has_copy = true,
                _ => {}
            }
            visit_instruction_variable_accesses(instruction, |var, write| {
                if scalar(&var.ty) && (var.ty != IrType::U128 || wide.contains(&var.id)) {
                    candidates.entry(var.id).or_insert_with(|| (var.clone(), 0)).1 += usize::from(write);
                }
                Ok::<_, Infallible>(())
            })
            .unwrap();
        }
        let mut candidates = candidates.into_values().filter(|(var, _)| !pinned.contains(&var.id)).collect::<Vec<_>>();
        if !has_copy || candidates.len().saturating_mul(steps) > MAX_FACT_WORK || candidates.is_empty() {
            return None;
        }
        // Prefer copies that stay valid after a more frequently written local changes.
        candidates.sort_unstable_by_key(|(var, writes)| (*writes, var.id));
        let vars = candidates.into_iter().map(|(var, _)| var).collect::<Vec<_>>();
        let indices = vars.iter().enumerate().map(|(slot, var)| (var.id, slot)).collect();
        Some(Self { vars, indices, witnesses })
    }

    fn index(&self, var: &IrVar) -> Option<usize> {
        self.indices.get(&var.id).copied()
    }

    fn fold_comparison(&self, instruction: &IrInstruction, values: &[Option<usize>]) -> Option<IrInstruction> {
        let IrInstruction::Binary { dest, op, left: IrOperand::Var(left), right: IrOperand::Var(right) } = instruction else {
            return None;
        };
        let value = match op {
            BinaryOp::Eq | BinaryOp::Le | BinaryOp::Ge => true,
            BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Gt => false,
            _ => return None,
        };
        // A present class proves both operands are initialized scalars.
        // Wide values must have owned storage or a validated witness extent.
        let left_value = values[self.index(left)?]?;
        let right_value = values[self.index(right)?]?;
        (left.ty == right.ty && left_value == right_value && dest.ty == IrType::Bool)
            .then(|| IrInstruction::Move { dest: dest.clone(), src: IrOperand::Const(IrConst::Bool(value)) })
    }

    fn reuse(&self, operand: &mut IrOperand, values: &[Option<usize>], destination: Option<usize>) {
        let IrOperand::Var(var) = operand else { return };
        let Some(value) = self.index(var).and_then(|index| values[index]) else { return };
        // Keep computations on materialized words. A witness may
        // require unaligned byte loads for each use.
        if let Some((candidate, _)) = self.vars.iter().zip(values).find(|(candidate, available)| {
            **available == Some(value)
                && candidate.ty == var.ty
                && Some(candidate.id) != destination
                && !self.witnesses.contains(&candidate.id)
        }) && candidate.id != var.id
        {
            *operand = IrOperand::Var(candidate.clone());
        }
    }

    fn transfer(&self, instruction: &IrInstruction, values: &mut [Option<usize>], fresh: usize) -> Option<usize> {
        let result = self.result(instruction, values, fresh);
        visit_instruction_variable_accesses(instruction, |var, write| {
            if write && let Some(slot) = self.index(var) {
                values[slot] = None;
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
        if let Some((slot, value)) = result {
            values[slot] = Some(value);
            Some(slot)
        } else {
            None
        }
    }

    fn result(&self, instruction: &IrInstruction, values: &[Option<usize>], version: usize) -> Option<(usize, usize)> {
        match instruction {
            IrInstruction::Move { dest, src } if dest.ty == src.ty() => {
                let value = match src {
                    IrOperand::Var(source) => values[self.index(source)?]?,
                    IrOperand::Const(_) => version,
                };
                Some((self.index(dest)?, value))
            }
            IrInstruction::LoadConst { dest, .. } => Some((self.index(dest)?, version)),
            IrInstruction::Binary { dest, .. } | IrInstruction::Unary { dest, op: UnaryOp::Neg | UnaryOp::Not, .. }
                if dest.ty != IrType::U128 || materialized_u128_destination(instruction).is_some() =>
            {
                Some((self.index(dest)?, version))
            }
            _ => None,
        }
    }
}
