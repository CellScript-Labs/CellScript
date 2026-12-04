//! Route a short-circuit result directly into its only consuming branch.

use std::collections::{HashMap, HashSet};

use super::{BlockId, IrBlock, IrBody, IrConst, IrInstruction, IrItem, IrMaterializedBranch, IrModule, IrOperand, IrTerminator};

pub(crate) fn fuse_condition_branches(module: &mut IrModule) {
    for item in &mut module.items {
        let (body, protected) = match item {
            IrItem::Action(action) => {
                let anchors = lifecycle_anchors(action).collect();
                (&mut action.body, anchors)
            }
            IrItem::Function(function) => (&mut function.body, HashSet::new()),
            IrItem::Lock(lock) => (&mut lock.body, HashSet::new()),
            IrItem::Invariant(_) | IrItem::TypeDef(_) => continue,
        };
        // A consumer can itself materialize a Boolean. Fuse it first so the
        // earlier result can feed the resulting decision graph directly.
        for materialization in std::mem::take(&mut body.materialized_branches).into_iter().rev() {
            if let Some(rewrite) = plan(body, materialization, &protected) {
                rewrite.apply(body, materialization);
            }
        }
    }
}

pub(super) fn lifecycle_anchors(action: &super::IrAction) -> impl Iterator<Item = BlockId> + '_ {
    action
        .source_dispositions
        .iter()
        .filter_map(|disposition| disposition.execution.as_ref())
        .flat_map(|execution| [execution.entry_block, execution.operation_block, execution.success_block])
        .chain(
            action
                .successor_relations
                .iter()
                .flat_map(|relation| [relation.consume_block, relation.create_block, relation.success_block]),
        )
}

struct Rewrite {
    condition: BlockId,
    following: Vec<BlockId>,
    success: BlockId,
    failure: BlockId,
    claim: Option<usize>,
    erased_locals: Vec<usize>,
}

fn plan(body: &IrBody, value: IrMaterializedBranch, protected: &HashSet<BlockId>) -> Option<Rewrite> {
    let claim = body.enforced_claims.iter().position(|claim| claim.condition_block == value.join);
    let existing = claim.map_or(&[][..], |index| body.enforced_claims[index].following_conditions.as_slice());
    let blocks = body.blocks.iter().map(|block| (block.id, block)).collect::<HashMap<_, _>>();
    let join = blocks.get(&value.join)?;
    let IrTerminator::Branch { cond: IrOperand::Var(ref condition), then_block: success, else_block: failure } = join.terminator
    else {
        return None;
    };
    let mut erased_locals = vec![value.result];
    for instruction in &join.instructions {
        let IrInstruction::Move { dest, src: IrOperand::Var(src) } = instruction else { return None };
        if Some(&src.id) != erased_locals.last() || src.ty != super::IrType::Bool || dest.ty != src.ty {
            return None;
        }
        erased_locals.push(dest.id);
    }
    if Some(&condition.id) != erased_locals.last()
        || erased_locals.iter().any(|id| super::body_var_use_count(body, *id) != 1)
        || !materializes(blocks.get(&value.on_true)?, value, true)
        || !materializes(blocks.get(&value.on_false)?, value, false)
    {
        return None;
    }

    let removed = [value.on_true, value.on_false, value.join];
    if removed.iter().any(|id| protected.contains(id))
        || body
            .borrow_regions
            .iter()
            .any(|borrow| removed.contains(&borrow.start_block) || borrow.end_block.is_some_and(|end| removed.contains(&end)))
        || body.enforced_claims.iter().enumerate().any(|(index, other)| {
            Some(index) != claim
                && (removed.contains(&other.condition_block)
                    || removed.contains(&other.success_block)
                    || removed.contains(&other.failure_block)
                    || other.following_conditions.iter().any(|block| removed.contains(block)))
        })
    {
        return None;
    }

    let mut region = evaluation_region(&blocks, value)?;
    // The first decision can follow a linear evaluation prelude. Leave those
    // blocks in place and bind the claim at the first actual typed branch.
    let mut root = value.start;
    while let IrTerminator::Jump(next) = blocks[&root].terminator {
        region.remove(&root);
        root = next;
    }
    let mut following = region
        .iter()
        .copied()
        .filter(|id| *id != root && matches!(blocks[id].terminator, IrTerminator::Branch { .. }))
        .collect::<Vec<_>>();
    if claim.is_some() && following.is_empty() {
        return None;
    }

    // Every ingress to the fused region must still reach its first decision.
    // For a single checked branch the original predecessor owns both exits.
    // An existing decision graph can also reach them from its later branches.
    for block in &body.blocks {
        for target in targets(&block.terminator).into_iter().flatten() {
            if (target == value.join && ![value.on_true, value.on_false].contains(&block.id))
                || (claim.is_some() && existing.is_empty() && [success, failure].contains(&target) && block.id != value.join)
                || (target != root && region.contains(&target) && !region.contains(&block.id))
            {
                return None;
            }
        }
    }
    following.extend_from_slice(existing);
    following.sort_unstable_by_key(|id| id.0);
    Some(Rewrite { condition: root, following, success, failure, claim, erased_locals })
}

fn materializes(block: &IrBlock, value: IrMaterializedBranch, expected: bool) -> bool {
    matches!(&block.instructions[..], [IrInstruction::Move { dest, src: IrOperand::Const(IrConst::Bool(actual)) }]
        if dest.id == value.result && *actual == expected)
        && matches!(block.terminator, IrTerminator::Jump(target) if target == value.join)
}

fn evaluation_region(blocks: &HashMap<BlockId, &IrBlock>, value: IrMaterializedBranch) -> Option<HashSet<BlockId>> {
    let exits = [value.on_true, value.on_false];
    let mut pending = vec![(value.start, false)];
    let mut active = HashSet::new();
    let mut region = HashSet::new();
    while let Some((id, finishing)) = pending.pop() {
        if region.contains(&id) {
            continue;
        }
        if finishing {
            active.remove(&id);
            region.insert(id);
        } else if exits.contains(&id) {
            region.insert(id);
        } else {
            let block = blocks.get(&id)?;
            if id == value.join
                || block.runtime_error.is_some()
                || !active.insert(id)
                || matches!(block.terminator, IrTerminator::Return(_))
            {
                return None;
            }
            pending.push((id, true));
            pending.extend(targets(&block.terminator).into_iter().flatten().map(|target| (target, false)));
        }
    }
    exits.iter().all(|exit| region.contains(exit)).then_some(region)
}

pub(super) fn targets(term: &IrTerminator) -> [Option<BlockId>; 2] {
    match term {
        IrTerminator::Jump(target) => [Some(*target), None],
        IrTerminator::Branch { then_block, else_block, .. } => [Some(*then_block), Some(*else_block)],
        IrTerminator::Return(_) => [None, None],
    }
}

pub(super) struct ControlFlowGraph {
    pub(super) indices: HashMap<BlockId, usize>,
    pub(super) edges: Vec<[Option<usize>; 2]>,
}

impl ControlFlowGraph {
    pub(super) fn new(blocks: &[IrBlock]) -> Self {
        let indices = blocks.iter().enumerate().map(|(index, block)| (block.id, index)).collect::<HashMap<_, _>>();
        let edges = blocks.iter().map(|block| targets(&block.terminator).map(|id| id.map(|id| indices[&id]))).collect();
        Self { indices, edges }
    }
}

pub(super) struct AcyclicGraph {
    pub(super) indices: HashMap<BlockId, usize>,
    pub(super) edges: Vec<[Option<usize>; 2]>,
    pub(super) order: Vec<usize>,
}

impl AcyclicGraph {
    pub(super) fn new(blocks: &[IrBlock]) -> Option<Self> {
        let ControlFlowGraph { indices, edges } = ControlFlowGraph::new(blocks);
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
        (!blocks.is_empty() && order.len() == blocks.len()).then_some(Self { indices, edges, order })
    }
}

pub(super) fn local_rewrite_anchors(body: &IrBody, lifecycle: &HashSet<BlockId>) -> HashSet<BlockId> {
    let mut protected = lifecycle.clone();
    protected.extend(body.enforced_claims.iter().flat_map(|claim| {
        [claim.condition_block, claim.success_block, claim.failure_block].into_iter().chain(claim.following_conditions.iter().copied())
    }));
    protected.extend(body.borrow_regions.iter().flat_map(|loan| [Some(loan.start_block), loan.end_block].into_iter().flatten()));
    protected
}

impl Rewrite {
    fn apply(self, body: &mut IrBody, value: IrMaterializedBranch) {
        let redirect = |target: &mut BlockId| {
            if *target == value.on_true {
                *target = self.success;
            } else if *target == value.on_false {
                *target = self.failure;
            }
        };
        body.blocks.retain(|block| ![value.on_true, value.on_false, value.join].contains(&block.id));
        for block in &mut body.blocks {
            match &mut block.terminator {
                IrTerminator::Jump(target) => redirect(target),
                IrTerminator::Branch { then_block, else_block, .. } => {
                    redirect(then_block);
                    redirect(else_block);
                }
                IrTerminator::Return(_) => {}
            }
        }
        if let Some(index) = self.claim {
            let claim = &mut body.enforced_claims[index];
            claim.condition_block = self.condition;
            claim.following_conditions = self.following;
        }
        body.source_bindings.retain(|binding| !self.erased_locals.contains(&binding.value.id));
    }
}
