//! Reuse Boolean facts along existing edges without copying blocks.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    convert::Infallible,
};

use super::condition_fusion::targets;
use super::type_visit::visit_instruction_variable_accesses;
use super::{BlockId, IrBlock, IrBody, IrInstruction, IrOperand, IrParam, IrTerminator, IrType};
use crate::ast::UnaryOp;

const MAX_SELECTORS: usize = 5;
const SEARCH_BUDGET: usize = 16;

pub(super) fn thread_known_branches(body: &mut IrBody, params: &[IrParam], lifecycle: &HashSet<BlockId>) {
    let selectors = Selectors::collect(body, params);
    if selectors.truth.is_empty() {
        return;
    }
    let indices = body.blocks.iter().enumerate().map(|(index, block)| (block.id, index)).collect::<HashMap<_, _>>();
    let edges = body.blocks.iter().map(|block| targets(&block.terminator).map(|id| id.map(|id| indices[&id]))).collect::<Vec<_>>();
    let Some(order) = acyclic_order(&edges) else { return };
    let mut protected = lifecycle.clone();
    protected.extend(body.enforced_claims.iter().flat_map(|claim| {
        [claim.condition_block, claim.success_block, claim.failure_block].into_iter().chain(claim.following_conditions.iter().copied())
    }));
    protected.extend(body.borrow_regions.iter().flat_map(|loan| [Some(loan.start_block), loan.end_block].into_iter().flatten()));
    let graph = Decisions { blocks: &body.blocks, protected: &protected, selectors: &selectors };
    let mut incoming = vec![0; body.blocks.len()];
    let mut redirects = edges.clone();
    incoming[0] = selectors.all;
    for &index in &order {
        let block = &body.blocks[index];
        let mut possible = incoming[index];
        if possible == 0 {
            continue;
        }
        for instruction in &block.instructions {
            visit_instruction_variable_accesses(instruction, |local, write| {
                if write && let Some((bit, truth)) = selectors.truth.get(&local.id) {
                    // A new value can have either polarity, independent of
                    // all other selectors known at this point.
                    possible |= ((possible & truth) >> bit) | ((possible & !truth) << bit);
                }
                Ok::<_, Infallible>(())
            })
            .unwrap();
        }
        let outcomes = selectors.outcomes(&block.terminator, possible);
        for (edge, target) in edges[index].into_iter().enumerate() {
            let Some(target) = target else { continue };
            let possible = outcomes[edge];
            // A union keeps paths with different selector assignments
            // distinct even after their control flow rejoins.
            incoming[target] |= possible;
            if possible == 0 || protected.contains(&block.id) || block.runtime_error.is_some() {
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
    let before = reachable(&edges, &order, vec![false; edges.len()]);
    let after = reachable(&redirects, &order, vec![false; edges.len()]);
    if (0..edges.len()).any(|index| before[index] && !after[index] && !graph.transparent(index)) {
        return;
    }
    // Retain detached blocks and their targets, since this pass only removes
    // decision blocks made unreachable by the new edges.
    let retained =
        if before.iter().all(|live| *live) { after } else { reachable(&redirects, &order, before.iter().map(|live| !live).collect()) };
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

    fn outcomes(&self, term: &IrTerminator, possible: u32) -> [u32; 2] {
        if let IrTerminator::Branch { cond: IrOperand::Var(var), .. } = term
            && let Some((_, mask)) = self.truth.get(&var.id)
        {
            return [possible & mask, possible & !mask];
        }
        [possible, possible]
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

fn acyclic_order(edges: &[[Option<usize>; 2]]) -> Option<Vec<usize>> {
    let mut predecessors = vec![0; edges.len()];
    for &target in edges.iter().flatten().flatten() {
        predecessors[target] += 1;
    }
    let mut ready = predecessors.iter().enumerate().filter_map(|(id, count)| (*count == 0).then_some(id)).collect::<Vec<_>>();
    let mut order = Vec::new();
    while let Some(index) = ready.pop() {
        order.push(index);
        for target in edges[index].into_iter().flatten() {
            predecessors[target] -= 1;
            if predecessors[target] == 0 {
                ready.push(target);
            }
        }
    }
    (order.len() == edges.len()).then_some(order)
}

fn reachable(edges: &[[Option<usize>; 2]], order: &[usize], mut reached: Vec<bool>) -> Vec<bool> {
    reached[0] = true;
    for &index in order {
        if reached[index] {
            for target in edges[index].into_iter().flatten() {
                reached[target] = true;
            }
        }
    }
    reached
}
