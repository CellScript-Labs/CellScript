//! Reuse Boolean facts along existing edges without copying blocks.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    convert::Infallible,
};

use super::condition_fusion::{local_rewrite_anchors, BlockWorklist, ControlFlowGraph};
use super::type_visit::visit_instruction_variable_accesses;
use super::{BlockId, IrBlock, IrBody, IrConst, IrInstruction, IrOperand, IrParam, IrTerminator, IrType};
use crate::ast::UnaryOp;

const MAX_SELECTORS: usize = 5;
const SEARCH_BUDGET: usize = 16;

pub(super) fn thread_known_branches(body: &mut IrBody, params: &[IrParam], lifecycle: &HashSet<BlockId>) {
    let selectors = Selectors::collect(body, params);
    if selectors.truth.is_empty() {
        return;
    }
    let ControlFlowGraph { indices, edges } = ControlFlowGraph::new(&body.blocks);
    let mut protected = local_rewrite_anchors(body, lifecycle);
    protected.extend(backedge_targets(&edges).into_iter().map(|index| body.blocks[index].id));
    let graph = Decisions { blocks: &body.blocks, protected: &protected, selectors: &selectors };
    let assignments = selectors.edge_assignments(&body.blocks, &edges);
    let mut redirects = edges.clone();
    for (index, outcomes) in assignments.into_iter().enumerate() {
        let block = &body.blocks[index];
        if protected.contains(&block.id) || block.runtime_error.is_some() {
            continue;
        }
        for (edge, target) in edges[index].into_iter().enumerate() {
            let Some(target) = target else { continue };
            let possible = outcomes[edge];
            if possible == 0 {
                continue;
            }
            let mut remaining = SEARCH_BUDGET;
            let destination = graph.destination(target, possible, &edges, &mut remaining);
            if !protected.contains(&body.blocks[destination].id) {
                redirects[index][edge] = Some(destination);
            }
        }
    }
    if redirects == edges {
        return;
    }
    let before = reachable(&edges, [0]);
    let after = reachable(&redirects, [0]);
    if (0..edges.len()).any(|index| before[index] && !after[index] && !graph.transparent(index)) {
        return;
    }
    // Retain detached blocks and their targets, since this pass only removes
    // decision blocks made unreachable by the new edges.
    let retained = if before.iter().all(|live| *live) {
        after
    } else {
        reachable(&redirects, std::iter::once(0).chain(before.iter().enumerate().filter_map(|(index, live)| (!live).then_some(index))))
    };
    let ids = body.blocks.iter().map(|block| block.id).collect::<Vec<_>>();
    body.blocks.retain_mut(|block| {
        let index = indices[&block.id];
        match &mut block.terminator {
            IrTerminator::Jump(target) => *target = ids[redirects[index][0].unwrap()],
            IrTerminator::Branch { then_block, else_block, .. } => {
                *then_block = ids[redirects[index][0].unwrap()];
                *else_block = ids[redirects[index][1].unwrap()];
            }
            IrTerminator::Return(_) => {}
        }
        retained[index]
    });
}

struct Selectors {
    /// Each bit in a fact set represents one complete Boolean assignment.
    /// For each ID, store the shift that flips that selector's value and
    /// the set of assignments where the selector is true.
    truth: HashMap<usize, (usize, u32)>,
    all: u32,
}

impl Selectors {
    fn collect(body: &IrBody, params: &[IrParam]) -> Self {
        let mut counts = HashMap::<usize, usize>::new();
        let mut addressed =
            params.iter().filter(|param| param.is_ref || param.is_read_ref).map(|param| param.binding.id).collect::<HashSet<_>>();
        addressed.extend(body.borrow_regions.iter().map(|loan| loan.view_binding.id));
        for block in &body.blocks {
            if let IrTerminator::Branch { cond: IrOperand::Var(local), .. } = &block.terminator
                && local.ty == IrType::Bool
            {
                *counts.entry(local.id).or_default() += 1;
            }
            for instruction in &block.instructions {
                match instruction {
                    IrInstruction::Unary { op: UnaryOp::Ref, operand: IrOperand::Var(var), .. } => {
                        addressed.insert(var.id);
                    }
                    IrInstruction::StoreVar { .. } => return Self { truth: HashMap::new(), all: 0 },
                    _ => {}
                }
            }
        }
        let mut repeated = counts.into_iter().filter(|(id, count)| *count > 1 && !addressed.contains(id)).collect::<Vec<_>>();
        repeated.sort_unstable_by_key(|&(id, count)| (Reverse(count), id));
        repeated.truncate(MAX_SELECTORS);
        let assignments = 1 << repeated.len();
        let truth = repeated
            .into_iter()
            .enumerate()
            .map(|(index, (id, _))| {
                let bit = 1 << index;
                let mask =
                    (0..assignments).filter(|assignment| assignment & bit != 0).fold(0, |mask, assignment| mask | 1 << assignment);
                (id, (bit, mask))
            })
            .collect();
        Self { truth, all: u32::MAX >> (u32::BITS as usize - assignments) }
    }

    fn edge_assignments(&self, blocks: &[IrBlock], edges: &[[Option<usize>; 2]]) -> Vec<[u32; 2]> {
        let written = blocks.iter().map(|block| self.writes(block)).collect::<Vec<_>>();
        let mut incoming = vec![0; blocks.len()];
        incoming[0] = self.all;
        let mut outputs = vec![[0; 2]; blocks.len()];
        let mut pending = BlockWorklist::new(blocks.len(), [0]);
        while let Some(index) = pending.pop() {
            let mut possible = incoming[index];
            for write in &written[index] {
                possible = write.apply(possible);
            }
            let outcomes = self.outcomes(&blocks[index].terminator, possible);
            outputs[index] = outcomes;
            for (edge, target) in edges[index].into_iter().enumerate() {
                let Some(target) = target else { continue };
                let joined = incoming[target] | outcomes[edge];
                if incoming[target] != joined {
                    // Each requeue adds at least one assignment, so this
                    // visit count is bounded by the available mask bits.
                    incoming[target] = joined;
                    pending.push(target);
                }
            }
        }
        outputs
    }

    fn writes(&self, block: &IrBlock) -> Vec<SelectorWrite> {
        let mut writes = Vec::new();
        for instruction in &block.instructions {
            let input = match instruction {
                IrInstruction::LoadConst { value: IrConst::Bool(value), .. } => {
                    let mut masks = [0; 2];
                    masks[usize::from(*value)] = u32::MAX;
                    masks
                }
                IrInstruction::Move { src, .. } => self.inputs(src),
                IrInstruction::Unary { op: UnaryOp::Not, operand, .. } => {
                    let [no, yes] = self.inputs(operand);
                    [yes, no]
                }
                _ => [u32::MAX; 2],
            };
            visit_instruction_variable_accesses(instruction, |local, write| {
                if write && let Some(&(bit, truth)) = self.truth.get(&local.id) {
                    writes.push(SelectorWrite { bit, truth, input });
                }
                Ok::<_, Infallible>(())
            })
            .unwrap();
        }
        writes
    }

    fn inputs(&self, operand: &IrOperand) -> [u32; 2] {
        match operand {
            IrOperand::Var(value) => self.truth.get(&value.id).map_or([u32::MAX; 2], |&(_, mask)| [!mask, mask]),
            IrOperand::Const(IrConst::Bool(false)) => [u32::MAX, 0],
            IrOperand::Const(IrConst::Bool(true)) => [0, u32::MAX],
            _ => [u32::MAX; 2],
        }
    }

    fn outcomes(&self, term: &IrTerminator, possible: u32) -> [u32; 2] {
        if let IrTerminator::Branch { cond: IrOperand::Var(var), .. } = term
            && let Some((_, mask)) = self.truth.get(&var.id)
        {
            return [possible & mask, possible & !mask];
        }
        [possible, possible]
    }
}

struct SelectorWrite {
    bit: usize,
    truth: u32,
    input: [u32; 2],
}

impl SelectorWrite {
    fn apply(&self, possible: u32) -> u32 {
        // Partition by the input before overwriting the destination bit.
        // Unknown writes admit both values for each incoming assignment.
        let [no, yes] = self.input.map(|mask| possible & mask);
        (no & !self.truth) | ((no & self.truth) >> self.bit) | (yes & self.truth) | ((yes & !self.truth) << self.bit)
    }
}

struct Decisions<'a> {
    blocks: &'a [IrBlock],
    protected: &'a HashSet<BlockId>,
    selectors: &'a Selectors,
}

impl Decisions<'_> {
    fn transparent(&self, index: usize) -> bool {
        let block = &self.blocks[index];
        block.instructions.is_empty() && block.runtime_error.is_none() && !self.protected.contains(&block.id)
    }

    fn destination(&self, index: usize, possible: u32, edges: &[[Option<usize>; 2]], budget: &mut usize) -> usize {
        if *budget == 0 || !self.transparent(index) {
            return index;
        }
        *budget -= 1;
        match edges[index] {
            [Some(target), None] => self.destination(target, possible, edges, budget),
            [Some(then_block), Some(else_block)] => match self.selectors.outcomes(&self.blocks[index].terminator, possible) {
                [0, no] => self.destination(else_block, no, edges, budget),
                [yes, 0] => self.destination(then_block, yes, edges, budget),
                [yes, no] => {
                    let destination = self.destination(then_block, yes, edges, budget);
                    if destination == self.destination(else_block, no, edges, budget) {
                        destination
                    } else {
                        index
                    }
                }
            },
            _ => index,
        }
    }
}

// Each cycle crosses a DFS backedge target. Keeping those targets and their
// incident edges prevents the search from jumping around an iteration.
fn backedge_targets(edges: &[[Option<usize>; 2]]) -> HashSet<usize> {
    let mut seen = vec![false; edges.len()];
    let mut active = vec![false; edges.len()];
    let mut targets = HashSet::new();
    let mut pending = Vec::new();
    for start in 0..edges.len() {
        if seen[start] {
            continue;
        }
        pending.push((start, false));
        while let Some((index, exiting)) = pending.pop() {
            if exiting {
                active[index] = false;
            } else if active[index] {
                targets.insert(index);
            } else if !seen[index] {
                seen[index] = true;
                active[index] = true;
                pending.push((index, true));
                pending.extend(edges[index].into_iter().flatten().map(|target| (target, false)));
            }
        }
    }
    targets
}

pub(super) fn reachable(edges: &[[Option<usize>; 2]], roots: impl IntoIterator<Item = usize>) -> Vec<bool> {
    let mut reached = vec![false; edges.len()];
    let mut pending = roots.into_iter().collect::<Vec<_>>();
    while let Some(index) = pending.pop() {
        if !reached[index] {
            reached[index] = true;
            pending.extend(edges[index].into_iter().flatten());
        }
    }
    reached
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::IrVar;

    #[test]
    fn assignments_include_rewritten_selectors_on_backedges() {
        let flag = IrVar { id: 0, name: "flag".into(), ty: IrType::Bool };
        let saved = IrVar { id: 1, name: "saved".into(), ty: IrType::Bool };
        let branch = |then_block, else_block| IrTerminator::Branch {
            cond: IrOperand::Var(flag.clone()),
            then_block: BlockId(then_block),
            else_block: BlockId(else_block),
        };
        let block = |index, instructions, terminator| IrBlock { id: BlockId(index), instructions, terminator, runtime_error: None };
        let blocks = [
            block(0, vec![], branch(1, 3)),
            block(1, vec![], branch(2, 3)),
            block(
                2,
                vec![
                    IrInstruction::Move { dest: saved.clone(), src: IrOperand::Var(flag.clone()) },
                    IrInstruction::Unary { dest: flag.clone(), op: UnaryOp::Not, operand: IrOperand::Var(flag.clone()) },
                ],
                IrTerminator::Jump(BlockId(1)),
            ),
            block(3, vec![], IrTerminator::Return(None)),
        ];
        let graph = ControlFlowGraph::new(&blocks);
        let selectors = Selectors { truth: HashMap::from([(flag.id, (1, 0b1010)), (saved.id, (2, 0b1100))]), all: 0b1111 };
        let outputs = selectors.edge_assignments(&blocks, &graph.edges);
        assert_eq!(backedge_targets(&graph.edges), HashSet::from([1]));
        // Entry reaches the header with a true flag. The backedge retains that
        // value in the snapshot and returns to the header with a false flag.
        assert_eq!(outputs[0], [0b1010, 0b0101]);
        assert_eq!(outputs[1], [0b1010, 0b0100]);
        assert_eq!(outputs[2][0], 0b0100);
    }
}
