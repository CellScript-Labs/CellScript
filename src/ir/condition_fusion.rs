//! Route a short-circuit result directly into its only consuming branch.

use std::collections::{HashMap, HashSet, VecDeque};

use super::{BlockId, IrBlock, IrBody, IrConst, IrInstruction, IrItem, IrMaterializedBranch, IrModule, IrOperand, IrTerminator};

pub(crate) fn fuse_condition_branches(module: &mut IrModule, fold_constants: bool) {
    for item in &mut module.items {
        let (body, params, protected) = match item {
            IrItem::Action(action) => {
                let anchors = lifecycle_anchors(action).collect();
                (&mut action.body, &action.params, anchors)
            }
            IrItem::Function(function) => (&mut function.body, &function.params, HashSet::new()),
            IrItem::Lock(lock) => (&mut lock.body, &lock.params, HashSet::new()),
            IrItem::Invariant(_) | IrItem::TypeDef(_) => continue,
        };
        // A consumer can itself materialize a Boolean. Fuse it first so the
        // earlier result can feed the resulting decision graph directly.
        let mut compact = false;
        for materialization in std::mem::take(&mut body.materialized_branches).into_iter().rev() {
            if let Some(mut rewrite) = plan(body, materialization, &protected) {
                if fold_constants {
                    let original = rewrite.erased_locals.len();
                    rewrite.fold_literal_bounds(body, materialization, &protected);
                    compact |= original != rewrite.erased_locals.len();
                }
                rewrite.apply(body, materialization);
            }
        }
        if compact {
            super::aggregate_storage::compact_condition_locals(body, params);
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
    bypass: HashMap<BlockId, BlockId>,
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
    Some(Rewrite { condition: root, following, success, failure, claim, erased_locals, bypass: HashMap::new() })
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
            if id == value.join || block.failure.is_some() || !active.insert(id) || matches!(block.terminator, IrTerminator::Return(_))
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

pub(super) struct BlockWorklist {
    pending: VecDeque<usize>,
    queued: Vec<bool>,
}

impl BlockWorklist {
    pub(super) fn new(size: usize, initial: impl IntoIterator<Item = usize>) -> Self {
        let mut work = Self { pending: VecDeque::new(), queued: vec![false; size] };
        for index in initial {
            work.push(index);
        }
        work
    }

    pub(super) fn push(&mut self, index: usize) {
        if !self.queued[index] {
            self.pending.push_back(index);
            self.queued[index] = true;
        }
    }

    pub(super) fn pop(&mut self) -> Option<usize> {
        let index = self.pending.pop_front()?;
        self.queued[index] = false;
        Some(index)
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
    // A helper can receive a literal width only at replay. In a chain of
    // checked guards, fold a proven bound and its adjacent constant sum
    // without moving any reads, traps, or exits across a decision.
    fn fold_literal_bounds(&mut self, body: &mut IrBody, value: IrMaterializedBranch, lifecycle: &HashSet<BlockId>) {
        use super::{BinaryOp, IrType};
        if self.following.is_empty() || !body.borrow_regions.is_empty() || !body.zk_origins.is_empty() {
            return;
        }
        let protected = local_rewrite_anchors(body, lifecycle);
        let decisions = self.following.iter().copied().collect::<HashSet<_>>();
        let shared_reject = body
            .blocks
            .iter()
            .filter_map(|block| {
                matches!(block.terminator, IrTerminator::Branch { else_block, .. } if else_block == value.on_false).then_some(block.id)
            })
            .collect::<HashSet<_>>();
        for index in 0..body.blocks.len() {
            let block = &body.blocks[index];
            if !decisions.contains(&block.id) || protected.contains(&block.id) || block.failure.is_some() {
                continue;
            }
            let IrTerminator::Branch { cond: IrOperand::Var(cond), then_block, else_block } = &block.terminator else { continue };
            // Bypass only a pure, always true test with the very same
            // rejection edge as the next decision. Both exits stay live.
            if let [IrInstruction::Binary {
                dest,
                op: BinaryOp::Le,
                left: IrOperand::Const(IrConst::U64(lhs)),
                right: IrOperand::Const(IrConst::U64(rhs)),
            }] = block.instructions.as_slice()
                && lhs <= rhs
                && dest.ty == IrType::Bool
                && dest.id == cond.id
                && *else_block == value.on_false
                && decisions.contains(then_block)
                && shared_reject.contains(then_block)
                && super::body_var_use_count(body, dest.id) == 1
            {
                self.bypass.insert(block.id, *then_block);
                self.erased_locals.push(dest.id);
                continue;
            }
            let [.., IrInstruction::Binary {
                dest: sum,
                op: BinaryOp::Add,
                left: IrOperand::Const(IrConst::U64(a)),
                right: IrOperand::Const(IrConst::U64(b)),
            }, IrInstruction::Binary { op: BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt, right: IrOperand::Var(rhs), .. }] =
                block.instructions.as_slice()
            else {
                continue;
            };
            if sum.ty != IrType::U64 || sum.id != rhs.id || super::body_var_use_count(body, sum.id) != 1 {
                continue;
            }
            let Some(n) = a.checked_add(*b) else { continue };
            self.erased_locals.push(sum.id);
            let instructions = &mut body.blocks[index].instructions;
            instructions.remove(instructions.len() - 2);
            if let Some(IrInstruction::Binary { right, .. }) = instructions.last_mut() {
                *right = IrOperand::Const(IrConst::U64(n));
            }
        }
        if !lifecycle.contains(&self.condition) {
            self.fold_leading_bounds(body, value, &protected);
        }
    }

    // Only a pure comparison can replace a proven short-circuit guard.
    // Keep the first block (including reads, failures and its claim identity)
    // and consume only private continuations with the same short-circuit exit.
    fn fold_leading_bounds(&mut self, body: &mut IrBody, value: IrMaterializedBranch, protected: &HashSet<BlockId>) {
        use super::{BinaryOp, IrType};
        if body.enforced_claims.iter().any(|c| {
            c.condition_block == self.condition
                || c.failure_block == self.condition
                || c.following_conditions.contains(&self.condition)
        }) {
            return;
        }
        let Some(root) = body.blocks.iter().position(|block| block.id == self.condition) else { return };
        let mut folded = false;
        loop {
            let block = &body.blocks[root];
            let IrTerminator::Branch { cond: IrOperand::Var(cond), then_block, else_block } = &block.terminator else { break };
            let Some(IrInstruction::Binary {
                dest,
                op,
                left: IrOperand::Const(IrConst::U64(lhs)),
                right: IrOperand::Const(IrConst::U64(rhs)),
            }) = block.instructions.last()
            else {
                break;
            };
            let result = match op {
                BinaryOp::Gt => lhs > rhs,
                BinaryOp::Ge => lhs >= rhs,
                BinaryOp::Lt => lhs < rhs,
                BinaryOp::Le => lhs <= rhs,
                BinaryOp::Eq => lhs == rhs,
                BinaryOp::Ne => lhs != rhs,
                _ => break,
            };
            let next_id = match result {
                true if *else_block == value.on_false => *then_block,
                false if *then_block == value.on_true => *else_block,
                _ => break,
            };
            if dest.ty != IrType::Bool
                || dest.id != cond.id
                || protected.contains(&next_id)
                || !self.following.contains(&next_id)
                || self.bypass.contains_key(&next_id)
                || self.bypass.values().any(|target| *target == next_id)
                || super::body_var_use_count(body, dest.id) != 1
            {
                break;
            }
            let Some(next) = body.blocks.iter().position(|b| b.id == next_id) else { break };
            let test = &body.blocks[next];
            let IrTerminator::Branch { then_block: yes, else_block: no, .. } = test.terminator else { break };
            let same_exit = if result { no == value.on_false } else { yes == value.on_true };
            if next <= root
                || test.failure.is_some()
                || !same_exit
                || !matches!(
                    test.instructions.as_slice(),
                    [IrInstruction::Binary {
                        op: BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge | BinaryOp::Ne | BinaryOp::Eq,
                        right: IrOperand::Const(IrConst::U64(_)),
                        ..
                    }]
                )
                || body.blocks.iter().any(|b| b.id != self.condition && targets(&b.terminator).contains(&Some(next_id)))
            {
                break;
            }
            self.erased_locals.push(dest.id);
            self.following.retain(|id| *id != next_id);
            let next = body.blocks.remove(next);
            let first = &mut body.blocks[root];
            first.instructions.pop();
            first.instructions.extend(next.instructions);
            first.terminator = next.terminator;
            folded = true;
        }
        if !folded || self.claim.is_some() {
            return;
        }
        let first = &body.blocks[root];
        // Short-circuit lowering allocates the last check first. When the
        // remaining checks are contiguous, make each continuation the
        // fallthrough. The last check keeps the same rejection edge. No
        // branch target, instruction order along a path or anchor changes.
        let IrTerminator::Branch { else_block: mut continuation, .. } = first.terminator else { return };
        let remaining = &mut body.blocks[root + 1..];
        let Some(last) = remaining.iter().position(|b| b.id == continuation) else { return };
        let mut start = last + 1;
        for block in remaining[..=last].iter().rev() {
            if [value.on_true, value.on_false, value.join].contains(&block.id) {
                break;
            }
            let IrTerminator::Branch { then_block, else_block, .. } = block.terminator else { return };
            if block.id != continuation || then_block != value.on_true || protected.contains(&block.id) {
                return;
            }
            start -= 1;
            continuation = else_block;
        }
        remaining[start..=last].reverse();
    }

    fn apply(mut self, body: &mut IrBody, value: IrMaterializedBranch) {
        // The decision region is acyclic. A proven guard can only bypass
        // to another decision that shares its rejection edge.
        self.following.retain(|id| !self.bypass.contains_key(id));
        let redirect = |target: &mut BlockId| {
            while let Some(next) = self.bypass.get(target) {
                *target = *next;
            }
            if *target == value.on_true {
                *target = self.success;
            } else if *target == value.on_false {
                *target = self.failure;
            }
        };
        body.blocks
            .retain(|block| !self.bypass.contains_key(&block.id) && ![value.on_true, value.on_false, value.join].contains(&block.id));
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
