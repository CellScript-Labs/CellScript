//! Eliminate scalar copies using equality at joins and liveness on the CFG.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;

use super::condition_fusion::{local_rewrite_anchors, AcyclicGraph};
use super::type_visit::visit_instruction_variable_accesses;
use super::u128_storage::{exclude_written_u128_locals, materialized_u128_destination, owned_u128_locals, readonly_witness_u128};
use super::{scalar, BlockId, IrBody, IrInstruction, IrOperand, IrParam, IrTerminator, IrType, IrVar};
use crate::ast::{ParamSource, UnaryOp};

const MAX_FACT_WORK: usize = 262_144;
type Values = Vec<Option<usize>>;

pub(super) fn eliminate_scalar_copies(body: &mut IrBody, params: &[IrParam], witness_entry: bool, lifecycle: &HashSet<BlockId>) {
    let Some(locals) = Locals::collect(body, params, witness_entry) else { return };
    let Some(AcyclicGraph { edges, order, .. }) = AcyclicGraph::new(&body.blocks) else { return };
    let protected = local_rewrite_anchors(body, lifecycle);
    let size = locals.vars.len();
    let mut incoming: Vec<Option<Values>> = vec![None; body.blocks.len()];
    let mut initial = vec![None; size];
    for param in params.iter().filter_map(|param| locals.index(&param.binding)) {
        initial[param] = Some(param);
    }
    incoming[0] = Some(initial);
    let mut blocks = body.blocks.clone();
    let mut erasable = vec![Vec::new(); blocks.len()];
    let mut version = size;
    for &index in &order {
        let Some(mut values) = incoming[index].take() else { continue };
        let block = &mut blocks[index];
        let rewrite = !protected.contains(&block.id) && block.runtime_error.is_none();
        for instruction in &mut block.instructions {
            if rewrite {
                let (destination, operands) = match instruction {
                    IrInstruction::Move { dest, src }
                    | IrInstruction::Unary { dest, op: UnaryOp::Neg | UnaryOp::Not, operand: src } => {
                        (Some(dest.id), [Some(src), None])
                    }
                    IrInstruction::Binary { dest, left, right, .. } => (Some(dest.id), [Some(left), Some(right)]),
                    _ => (None, [None, None]),
                };
                for operand in operands.into_iter().flatten() {
                    locals.reuse(operand, &values, destination);
                }
            }
            version += 1;
            let result = locals.result(instruction, &values, version);
            erasable[index].push(rewrite && result.is_some() && matches!(instruction, IrInstruction::Move { .. }));
            visit_instruction_variable_accesses(instruction, |var, write| {
                if write && let Some(slot) = locals.index(var) {
                    values[slot] = None;
                }
                Ok::<_, Infallible>(())
            })
            .unwrap();
            if let Some((slot, value)) = result {
                values[slot] = Some(value);
            }
        }
        for successor in edges[index].into_iter().flatten() {
            if let Some(previous) = &mut incoming[successor] {
                intersect(previous, &values);
            } else {
                incoming[successor] = Some(values.clone());
            }
        }
    }

    let mut live_in = vec![vec![false; size]; blocks.len()];
    let mut reads = Vec::new();
    let mut changed = false;
    for &index in order.iter().rev() {
        let mut live = vec![false; size];
        for successor in edges[index].into_iter().flatten() {
            for (bit, successor_bit) in live.iter_mut().zip(&live_in[successor]) {
                *bit |= successor_bit;
            }
        }
        let block = &mut blocks[index];
        if let IrTerminator::Return(Some(IrOperand::Var(var))) | IrTerminator::Branch { cond: IrOperand::Var(var), .. } =
            &block.terminator
            && let Some(slot) = locals.index(var)
        {
            live[slot] = true;
        }
        for (position, instruction) in block.instructions.iter().enumerate().rev() {
            if erasable[index].get(position) == Some(&true)
                && let IrInstruction::Move { dest, .. } = instruction
                && !live[locals.index(dest).expect("tracked copy destination")]
            {
                changed = true;
                continue;
            }
            if let Some(erase) = erasable[index].get_mut(position) {
                *erase = false;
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
        live_in[index] = live;
        if !erasable[index].is_empty() {
            let mut position = 0;
            block.instructions.retain(|_| {
                let keep = !erasable[index][position];
                position += 1;
                keep
            });
        }
    }
    if changed {
        body.blocks = blocks;
    }
}

// Two locals remain equal when they belong to the same class on every
// predecessor. The class labels can differ between predecessors.
fn intersect(previous: &mut [Option<usize>], incoming: &[Option<usize>]) {
    let mut classes = HashMap::new();
    for (slot, (left, right)) in previous.iter_mut().zip(incoming).enumerate() {
        *left = left.zip(*right).map(|pair| *classes.entry(pair).or_insert(slot));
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
