//! Control flow shared by resource accounting proofs.
use crate::ir::{self, IrBlock, IrBody, IrConst, IrOperand, IrTerminator};
use std::collections::{BTreeSet, HashMap};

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
