//! Control flow shared by resource accounting proofs.
use super::block_returns_error;
use crate::ir::{self, BlockId, IrBlock, IrBody, IrConst, IrInstruction, IrOperand, IrTerminator, IrVar};
use std::collections::{BTreeSet, HashMap};

/// A local with multiple definitions may have arrived from another branch.
pub(super) fn definition(body: &IrBody, id: usize) -> Option<(BlockId, &IrInstruction)> {
    let mut definitions = body
        .blocks
        .iter()
        .flat_map(|block| block.instructions.iter().filter(move |inst| ir::defines_local(inst, id)).map(move |inst| (block.id, inst)));
    let first = definitions.next()?;
    definitions.next().is_none().then_some(first)
}

/// The locals exactly one instruction writes. A local that several
/// instructions or branches overwrite has no single provenance.
pub(super) fn singly_defined_locals(body: &IrBody) -> BTreeSet<usize> {
    let mut writes = HashMap::<usize, usize>::new();
    for dest in body.blocks.iter().flat_map(|block| &block.instructions).flat_map(ir::defined_locals).flatten() {
        *writes.entry(dest.id).or_default() += 1;
    }
    writes.into_iter().filter_map(|(id, count)| (count == 1).then_some(id)).collect()
}

/// Edges into a block. Both arms of a branch count, whether or not its
/// condition could be constant.
fn incoming_edges(body: &IrBody, target: usize) -> usize {
    body.blocks
        .iter()
        .filter(|block| match &block.terminator {
            IrTerminator::Return(_) => false,
            IrTerminator::Jump(next) => next.0 == target,
            IrTerminator::Branch { then_block, else_block, .. } => then_block.0 == target || else_block.0 == target,
        })
        .count()
}

/// The condition of a branch that is the only way into `success` and whose
/// other edge leaves with an error. Reaching `success` proves the condition;
/// an `||` alternative or a second predecessor voids the proof.
pub(super) fn exclusive_guard<'a>(body: &'a IrBody, block: &'a IrBlock) -> Option<(&'a IrVar, BlockId)> {
    let IrTerminator::Branch { cond: IrOperand::Var(cond), then_block, else_block } = &block.terminator else {
        return None;
    };
    (block.id != *then_block && block_returns_error(body, *else_block) && incoming_edges(body, then_block.0) == 1)
        .then_some((cond, *then_block))
}

fn successors(block: &IrBlock) -> Vec<usize> {
    if block.failure.is_some() {
        return Vec::new();
    }
    match &block.terminator {
        IrTerminator::Return(_) => Vec::new(),
        IrTerminator::Jump(next) => vec![next.0],
        IrTerminator::Branch { cond: IrOperand::Const(IrConst::Bool(value)), then_block, else_block } => {
            vec![if *value { then_block.0 } else { else_block.0 }]
        }
        IrTerminator::Branch { then_block, else_block, .. } => vec![then_block.0, else_block.0],
    }
}

pub(super) fn dominates(body: &IrBody, blocks: &HashMap<usize, &IrBlock>, parent: usize, child: usize) -> bool {
    if !blocks.contains_key(&parent) || !blocks.contains_key(&child) {
        return false;
    }
    let Some(entry) = body.blocks.first() else { return false };
    let mut pending = vec![entry.id.0];
    let mut seen = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if id == parent || !seen.insert(id) {
            continue;
        }
        if id == child {
            return false;
        }
        let Some(block) = blocks.get(&id) else { return false };
        pending.extend(successors(block));
    }
    ir::effective_reachable_blocks(body).iter().any(|block| block.0 == child)
}
