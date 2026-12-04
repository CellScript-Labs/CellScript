//! Backward liveness for private scalar storage.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;

use super::condition_fusion::{lifecycle_anchors, BlockWorklist, ControlFlowGraph};
use super::type_visit::visit_instruction_variable_accesses;
use super::u128_storage::owned_u128_locals;
use super::{
    scalar, BlockId, IrBlock, IrBody, IrConst, IrInstruction, IrItem, IrModule, IrOperand, IrParam, IrTerminator, IrType, IrVar,
};
use crate::ast::UnaryOp;

pub(super) const MAX_FACT_WORK: usize = 262_144;
pub(super) const MAX_SOLVER_WORK: usize = MAX_FACT_WORK * 8;

pub(crate) fn eliminate_dead_literal_writes(module: &mut IrModule) {
    for item in &mut module.items {
        let (body, params, lifecycle) = match item {
            IrItem::Action(action) => {
                let lifecycle = lifecycle_anchors(action).collect();
                (&mut action.body, &action.params, lifecycle)
            }
            IrItem::Function(function) => (&mut function.body, &function.params, HashSet::new()),
            IrItem::Lock(lock) => (&mut lock.body, &lock.params, HashSet::new()),
            _ => continue,
        };
        prune_literal_writes(body, params, &lifecycle);
    }
}

fn prune_literal_writes(body: &mut IrBody, params: &[IrParam], lifecycle: &HashSet<BlockId>) {
    if !body.zk_origins.is_empty() {
        return;
    }
    let mut pinned = params
        .iter()
        .map(|param| param.binding.id)
        .chain(body.cell_bindings.iter().filter_map(|binding| binding.local_id))
        .chain(body.borrow_regions.iter().map(|region| region.view_binding.id))
        .chain(body.materialized_branches.iter().map(|branch| branch.result))
        .collect::<HashSet<_>>();
    // Entry and lifecycle metadata can use operands outside an IR statement.
    for operand in body
        .consume_set
        .iter()
        .chain(&body.read_refs)
        .flat_map(|pattern| pattern.fields.iter().map(|(_, operand)| operand))
        .chain(body.create_set.iter().flat_map(|pattern| pattern.fields.iter().map(|(_, operand)| operand).chain(&pattern.lock)))
        .chain(body.mutate_set.iter().flat_map(|pattern| pattern.transitions.iter().map(|transition| &transition.operand)))
    {
        if let IrOperand::Var(var) = operand {
            pinned.insert(var.id);
        }
    }
    let mut literal_types = HashMap::new();
    let mut steps = body.blocks.len();
    for block in &body.blocks {
        let eligible = !lifecycle.contains(&block.id) && block.runtime_error.is_none();
        steps += block.instructions.len();
        for instruction in &block.instructions {
            match instruction {
                IrInstruction::Unary { op: UnaryOp::Ref, operand: IrOperand::Var(var), .. } => {
                    pinned.insert(var.id);
                }
                IrInstruction::StoreVar { .. } | IrInstruction::LoadVar { .. } => return,
                _ => {}
            }
            if eligible && let Some(dest) = literal_destination(instruction) {
                literal_types.insert(dest.id, &dest.ty);
            }
        }
    }
    literal_types.retain(|id, _| !pinned.contains(id));
    if literal_types.is_empty() || literal_types.len().saturating_mul(steps) > MAX_FACT_WORK {
        return;
    }
    if literal_types.values().any(|ty| **ty == IrType::U128) {
        let owned_wide = owned_u128_locals(body, params);
        literal_types.retain(|id, ty| **ty != IrType::U128 || owned_wide.contains(id));
    }
    if literal_types.is_empty() {
        return;
    }
    let indices = literal_types.into_keys().enumerate().map(|(index, id)| (id, index)).collect::<HashMap<_, _>>();
    let candidates = body
        .blocks
        .iter()
        .map(|block| {
            if lifecycle.contains(&block.id) || block.runtime_error.is_some() {
                return Vec::new();
            }
            block
                .instructions
                .iter()
                .map(|instruction| literal_destination(instruction).and_then(|dest| indices.get(&dest.id).copied()))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let ControlFlowGraph { edges, .. } = ControlFlowGraph::new(&body.blocks);
    let Some(outgoing) = live_exits(&body.blocks, &edges, &candidates, &indices) else { return };
    let mut reads = Vec::new();
    let mut remapped = HashMap::new();
    let mut removed = HashSet::new();
    for ((block, mut live), candidates) in body.blocks.iter_mut().zip(outgoing).zip(candidates) {
        if !candidates.iter().any(Option::is_some) {
            continue;
        }
        let mut erase = vec![false; candidates.len()];
        live_before(block, &indices, &candidates, &mut live, &mut reads, |position| erase[position] = true);
        if !erase.contains(&true) {
            continue;
        }
        let mut positions = Vec::with_capacity(erase.len() + 1);
        let mut kept = 0;
        let mut erase = erase.into_iter();
        block.instructions.retain(|instruction| {
            positions.push(kept);
            if erase.next().expect("one entry per instruction") {
                removed.insert(literal_destination(instruction).expect("a removable literal write").id);
                return false;
            }
            kept += 1;
            true
        });
        positions.push(kept);
        remapped.insert(block.id, positions);
    }
    if !removed.is_empty() {
        body.remap_borrow_positions(&remapped);
        for block in &body.blocks {
            for instruction in &block.instructions {
                super::visit_instruction_variables(instruction, |var| {
                    removed.remove(&var.id);
                    Ok::<_, Infallible>(())
                })
                .unwrap();
            }
            if let IrTerminator::Return(Some(IrOperand::Var(var))) | IrTerminator::Branch { cond: IrOperand::Var(var), .. } =
                &block.terminator
            {
                removed.remove(&var.id);
            }
        }
        body.source_bindings.retain(|binding| !removed.contains(&binding.value.id));
    }
}

fn literal_destination(instruction: &IrInstruction) -> Option<&IrVar> {
    let (dest, value) = match instruction {
        IrInstruction::LoadConst { dest, value } | IrInstruction::Move { dest, src: IrOperand::Const(value) } => (dest, value),
        _ => return None,
    };
    (scalar(&dest.ty) && (dest.ty == value.ty() || (dest.ty == IrType::I32 && matches!(value, IrConst::U32(_))))).then_some(dest)
}

pub(super) fn live_exits(
    blocks: &[IrBlock],
    edges: &[[Option<usize>; 2]],
    copies: &[Vec<Option<usize>>],
    indices: &HashMap<usize, usize>,
) -> Option<Vec<Vec<bool>>> {
    let size = indices.len();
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
        live_before(block, indices, &copies[index], &mut live, &mut reads, |_| {});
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

pub(super) fn live_before(
    block: &IrBlock,
    indices: &HashMap<usize, usize>,
    copies: &[Option<usize>],
    live: &mut [bool],
    reads: &mut Vec<usize>,
    mut erase: impl FnMut(usize),
) {
    if let IrTerminator::Return(Some(IrOperand::Var(var))) | IrTerminator::Branch { cond: IrOperand::Var(var), .. } = &block.terminator
        && let Some(slot) = indices.get(&var.id).copied()
    {
        live[slot] = true;
    }
    for (position, instruction) in block.instructions.iter().enumerate().rev() {
        // A removable definition makes its inputs live only when its result is live.
        if copies.get(position).is_some_and(|dest| dest.is_some_and(|slot| !live[slot])) {
            erase(position);
            continue;
        }
        visit_instruction_variable_accesses(instruction, |var, write| {
            if let Some(slot) = indices.get(&var.id).copied() {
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
