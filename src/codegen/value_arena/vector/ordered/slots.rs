//! Find invocation-local arenas that can occupy the same physical slot.

use super::*;
use crate::ir::allocated::{AllocatedOperation, IrAllocatedValue};
use std::collections::{hash_map::Entry, HashSet, VecDeque};

pub(super) fn reusable_slots(body: &IrBody, owners: &[(usize, &IrAllocatedValue)]) -> Option<HashMap<usize, usize>> {
    let roots = owners.iter().map(|&(root, _)| root).collect::<HashSet<_>>();
    let mut aliases = HashMap::new();
    for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
        if let IrInstruction::Move { dest, src: IrOperand::Var(src) }
        | IrInstruction::Unary { dest, op: UnaryOp::Ref, operand: IrOperand::Var(src) } = instruction
        {
            aliases
                .entry(dest.id)
                .and_modify(|value| {
                    if *value != Some(src.id) {
                        *value = None;
                    }
                })
                .or_insert(Some(src.id));
        }
    }
    let blocks = body.blocks.iter().map(|block| (block.id, block)).collect::<HashMap<_, _>>();
    let mut events = HashMap::new();
    for block in &body.blocks {
        let events_at_block = block
            .instructions
            .iter()
            .filter_map(|instruction| {
                let IrInstruction::AllocatedValue(op) = instruction else { return None };
                match op.operation {
                    AllocatedOperation::New => Some((op.dest.as_ref()?.id, true)),
                    AllocatedOperation::Drop => {
                        let IrOperand::Var(owner) = op.owner.as_ref()? else { return None };
                        unique_root(owner.id, &roots, &aliases).map(|root| (root, false))
                    }
                    _ => None,
                }
            })
            .collect::<Vec<_>>();
        events.insert(block.id, events_at_block);
    }

    let entry = body.blocks.first()?.id;
    let mut incoming = HashMap::from([(entry, HashSet::<usize>::new())]);
    let mut pending = VecDeque::from([entry]);
    let mut queued = HashSet::from([entry]);
    let mut conflicts = HashSet::new();
    let mut work = 0;
    while let Some(id) = pending.pop_front() {
        queued.remove(&id);
        let mut live = incoming.get(&id)?.clone();
        work += 1 + live.len();
        for &(root, new) in &events[&id] {
            if new {
                work += 1 + live.len();
                if work > 4_000_000 {
                    return None;
                }
                conflicts.extend(live.iter().map(|&other| (root.min(other), root.max(other))));
                live.insert(root);
            } else {
                live.remove(&root);
            }
        }
        if work > 4_000_000 {
            return None;
        }
        let block = blocks[&id];
        if block.runtime_error.is_some() {
            continue;
        }
        let mut enqueue = |target| {
            let changed = match incoming.entry(target) {
                Entry::Occupied(mut entry) => {
                    let pending_live = entry.get_mut();
                    let old_len = pending_live.len();
                    pending_live.extend(&live);
                    pending_live.len() != old_len
                }
                Entry::Vacant(entry) => {
                    entry.insert(live.clone());
                    true
                }
            };
            if changed && queued.insert(target) {
                pending.push_back(target);
            }
        };
        match &block.terminator {
            IrTerminator::Return(_) => {}
            IrTerminator::Jump(target) => enqueue(*target),
            IrTerminator::Branch { then_block, else_block, .. } => {
                enqueue(*then_block);
                enqueue(*else_block);
            }
        }
    }

    let mut slots = Vec::<(cellscript_artifact_checker::allocated_values::Contract, Vec<usize>)>::new();
    let mut representatives = HashMap::new();
    for &(root, op) in owners {
        let contract = op.contract();
        let eligible = slots.iter_mut().find(|(placed, occupants)| {
            *placed == contract && occupants.iter().all(|&other| !conflicts.contains(&(root.min(other), root.max(other))))
        });
        if let Some((_, occupants)) = eligible {
            representatives.insert(root, occupants[0]);
            occupants.push(root);
        } else {
            slots.push((contract, vec![root]));
        }
    }
    Some(representatives)
}

fn unique_root(mut local: usize, roots: &HashSet<usize>, aliases: &HashMap<usize, Option<usize>>) -> Option<usize> {
    let mut seen = HashSet::new();
    while !roots.contains(&local) {
        if !seen.insert(local) {
            return None;
        }
        local = aliases.get(&local).copied().flatten()?;
    }
    Some(local)
}
