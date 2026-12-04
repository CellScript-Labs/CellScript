//! Prove that replayed collection constructors, aliases, and drops stay
//! within one choice before assigning each copy distinct source slots.

use std::collections::{hash_map::Entry, BTreeMap};

use super::*;

#[derive(Default)]
pub(super) struct ScopedOwners {
    roots: BTreeMap<usize, usize>,
}

impl ScopedOwners {
    pub(super) fn trace<'a>(
        root: BlockId,
        blocks: &[&IrBlock],
        paths: &[ConstructorPath<'_>],
        instructions: impl Iterator<Item = &'a IrInstruction>,
        borrows: &[(usize, &IrBorrowRegion)],
        analysis: &Analysis<'_>,
    ) -> Option<Self> {
        let instructions = instructions.collect::<Vec<_>>();
        let mut roots = BTreeMap::new();
        let mut transfers = HashMap::<_, Vec<_>>::new();
        for &instruction in &instructions {
            match instruction {
                IrInstruction::AllocatedValue(op) if op.operation == AllocatedOperation::New => {
                    let dest = op.dest.as_ref()?;
                    if !matches!(&dest.ty, IrType::Named(name) if *name == op.declaration.name)
                        || op.owner.is_some()
                        || op.member.is_some()
                        || !op.args.is_empty()
                    {
                        return None;
                    }
                    roots.insert(dest.id, dest.id);
                }
                IrInstruction::Move { dest, src: IrOperand::Var(source) }
                    if matches!(dest.ty, IrType::Named(_)) && dest.ty == source.ty =>
                {
                    transfers.entry(source.id).or_default().push(dest.id);
                }
                _ => {}
            }
        }
        if roots.is_empty() {
            return Some(Self::default());
        }
        let mut pending = roots.keys().copied().collect::<Vec<_>>();
        while let Some(source) = pending.pop() {
            let owner = roots[&source];
            for dest in transfers.remove(&source).into_iter().flatten() {
                match roots.insert(dest, owner) {
                    Some(other) if other != owner => return None,
                    Some(_) => {}
                    None => pending.push(dest),
                }
            }
        }
        let scoped = Self { roots };
        let mut reads = HashMap::<_, usize>::new();
        for instruction in instructions {
            visit_instruction_variable_accesses(instruction, |value, written| {
                if scoped.roots.contains_key(&value.id) {
                    // Only these instructions have an owner-aware replay mapping.
                    if !matches!(instruction, IrInstruction::AllocatedValue(_) | IrInstruction::Move { .. }) {
                        return Err(());
                    }
                    if !written {
                        *reads.entry(value.id).or_default() += 1;
                    }
                }
                Ok(())
            })
            .ok()?;
        }
        for local in scoped.roots.keys() {
            if analysis.writes.get(local) != Some(&1) || reads.get(local) != analysis.reads.get(local) {
                return None;
            }
        }
        for (key, loan) in analysis.borrow_regions.iter().enumerate() {
            if scoped.roots.contains_key(&loan.view_binding.id)
                && (!loan.path.is_empty() || !borrows.iter().any(|(index, _)| *index == key))
            {
                return None;
            }
        }
        scoped.closed_on_every_path(root, blocks, paths)?;
        Some(scoped)
    }

    fn closed_on_every_path(&self, root: BlockId, blocks: &[&IrBlock], paths: &[ConstructorPath<'_>]) -> Option<()> {
        let blocks = blocks.iter().map(|block| (block.id, *block)).collect::<HashMap<_, _>>();
        let exits = paths.iter().map(|path| (path.exit, &path.prefix)).collect::<HashMap<_, _>>();
        let mut active_at = HashMap::from([(root, HashSet::new())]);
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            let mut active = active_at[&id].clone();
            if let Some(prefix) = exits.get(&id) {
                self.apply_operations(prefix, &mut active)?;
                if !active.is_empty() {
                    return None;
                }
                continue;
            }
            let block = blocks.get(&id)?;
            self.apply_operations(&block.instructions, &mut active)?;
            for next in targets(&block.terminator).into_iter().flatten() {
                match active_at.entry(next) {
                    Entry::Vacant(entry) => {
                        entry.insert(active.clone());
                        pending.push(next);
                    }
                    Entry::Occupied(entry) if entry.get() != &active => return None,
                    Entry::Occupied(_) => {}
                }
            }
        }
        Some(())
    }

    fn apply_operations(&self, instructions: &[IrInstruction], active: &mut HashSet<usize>) -> Option<()> {
        for instruction in instructions {
            let IrInstruction::AllocatedValue(op) = instruction else { continue };
            if op.operation == AllocatedOperation::New {
                if !active.insert(op.dest.as_ref()?.id) {
                    return None;
                }
            } else if let Some(root) = self.operation_root(op) {
                let valid = if op.operation == AllocatedOperation::Drop { active.remove(&root) } else { active.contains(&root) };
                if !valid {
                    return None;
                }
            }
        }
        Some(())
    }

    fn operation_root(&self, op: &IrAllocatedValue) -> Option<usize> {
        let IrOperand::Var(owner) = op.owner.as_ref()? else { return None };
        self.roots.get(&owner.id).copied()
    }

    pub(super) fn is_lifetime_boundary(&self, op: &IrAllocatedValue) -> bool {
        match op.operation {
            AllocatedOperation::New => true,
            AllocatedOperation::Drop => self.operation_root(op).is_some(),
            _ => false,
        }
    }

    pub(super) fn is_transfer(&self, dest: &IrVar, source: &IrVar) -> bool {
        dest.ty == source.ty
            && matches!(dest.ty, IrType::Named(_))
            && self.roots.get(&dest.id).is_some_and(|root| Some(root) == self.roots.get(&source.id))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    pub(super) fn fresh_locals(&self, ids: &mut FreshIds) -> Option<HashMap<usize, usize>> {
        self.roots.keys().map(|&local| Some((local, ids.local()?))).collect()
    }
}

pub(super) fn remap_loan(loan: &mut IrBorrowRegion, owners: &HashMap<usize, usize>) {
    if let Some(&id) = owners.get(&loan.view_binding.id) {
        // A whole-owner borrow and its root use the same slot. The checker
        // resolves their typed names within that slot.
        loan.root = replayed_name(&loan.root, id);
        remap_local(&mut loan.view_binding, owners);
        loan.binding.clone_from(&loan.view_binding.name);
    }
}

pub(super) fn remap_instructions(instructions: &mut [IrInstruction], owners: &HashMap<usize, usize>) {
    if owners.is_empty() {
        return;
    }
    for instruction in instructions {
        match instruction {
            IrInstruction::AllocatedValue(op) => {
                if let Some(dest) = &mut op.dest {
                    remap_local(dest, owners);
                }
                if let Some(IrOperand::Var(owner)) = &mut op.owner {
                    remap_local(owner, owners);
                }
            }
            IrInstruction::Move { dest, src: IrOperand::Var(source) } => {
                remap_local(dest, owners);
                remap_local(source, owners);
            }
            _ => {}
        }
    }
}

fn remap_local(value: &mut IrVar, owners: &HashMap<usize, usize>) {
    if let Some(&id) = owners.get(&value.id) {
        value.name = replayed_name(&value.name, id);
        value.id = id;
    }
}

fn replayed_name(name: &str, id: usize) -> String {
    format!("{name}#dispatch{id}")
}
