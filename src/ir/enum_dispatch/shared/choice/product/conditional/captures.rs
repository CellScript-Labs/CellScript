//! Track the scalar versions read by original tests and constructors.

use super::*;

pub(super) struct Captures<'a, 'b> {
    pub(super) entry: EntryCaptures<'a, 'b>,
    traced: &'b HashSet<BlockId>,
    saved: HashMap<(BlockId, usize), IrOperand>,
    joined: HashMap<usize, IrVar>,
    pub(super) join_snapshots: Vec<IrInstruction>,
}

impl<'a, 'b> Captures<'a, 'b> {
    pub(super) fn new(entry: EntryCaptures<'a, 'b>, traced: &'b HashSet<BlockId>) -> Self {
        Self { entry, traced, saved: HashMap::new(), joined: HashMap::new(), join_snapshots: Vec::new() }
    }

    pub(super) fn condition(
        &mut self,
        block: BlockId,
        evaluation: &mut Evaluation,
        prefix: &mut Vec<IrInstruction>,
        ids: &mut FreshIds,
    ) -> Option<IrOperand> {
        let IrTerminator::Branch { cond, .. } = &self.entry.analysis.blocks.get(&block)?.terminator else { return None };
        self.capture(block, cond, evaluation, prefix, ids)
    }

    pub(super) fn capture(
        &mut self,
        block: BlockId,
        operand: &IrOperand,
        evaluation: &mut Evaluation,
        prefix: &mut Vec<IrInstruction>,
        ids: &mut FreshIds,
    ) -> Option<IrOperand> {
        let IrOperand::Var(source) = operand else { return Some(operand.clone()) };
        let key = (block, source.id);
        if let Some(previous) = self.saved.get(&key) {
            return Some(previous.clone());
        }
        let mut result = operand.clone();
        let available_at_entry = self.entry.available(operand);
        if available_at_entry && (!evaluation.modifies(operand) || !self.written_before(block, source)) {
            self.entry.capture(&mut result, prefix, ids)?;
        } else if available_at_entry && !self.entry.sites.address_taken.contains(&source.id) && !self.written_after(block, source) {
            // The join sees the same value as this site on every path
            // that reaches it. The entry definition covers the bypass.
            if written_in(self.entry.sites, source, |id| self.entry.region.contains(&id) && !self.traced.contains(&id)) {
                let mut saved = source.clone();
                products::snapshot(&mut saved, &mut self.joined, &mut self.join_snapshots, ids)?;
                result = IrOperand::Var(saved);
            }
        } else {
            // Read the original version at the same point as the test or
            // constructor. Paths that bypass it still initialize the slot.
            let saved = IrVar { id: ids.local()?, name: "enum_capture".to_owned(), ty: source.ty.clone() };
            let snapshot = IrInstruction::Move { dest: saved.clone(), src: operand.clone() };
            if block == self.entry.entry.id {
                prefix.push(snapshot);
            } else {
                let initial = if let Some(zero) = evaluation::zero(&source.ty) {
                    IrOperand::Const(zero)
                } else if available_at_entry {
                    operand.clone()
                } else {
                    return None;
                };
                prefix.push(IrInstruction::Move { dest: saved.clone(), src: initial });
                evaluation.blocks.entry(block).or_default().push(snapshot);
            }
            result = IrOperand::Var(saved);
        }
        self.saved.insert(key, result.clone());
        Some(result)
    }

    fn written_before(&self, block: BlockId, source: &IrVar) -> bool {
        let Some(writes) = self.entry.sites.writes.get(&source.id) else { return false };
        let mut pending = vec![block];
        let mut visited = HashSet::new();
        while let Some(id) = pending.pop() {
            if id == self.entry.entry.id || !self.traced.contains(&id) || !visited.insert(id) {
                continue;
            }
            if writes.iter().any(|&(write, _)| write == id) {
                return true;
            }
            pending.extend(self.entry.analysis.predecessors(id));
        }
        false
    }

    fn written_after(&self, block: BlockId, source: &IrVar) -> bool {
        let Some(writes) = self.entry.sites.writes.get(&source.id) else { return false };
        let mut pending = targets(&self.entry.analysis.blocks[&block].terminator).into_iter().flatten().collect::<Vec<_>>();
        let mut visited = HashSet::new();
        while let Some(id) = pending.pop() {
            if !self.traced.contains(&id) || !visited.insert(id) {
                continue;
            }
            if writes.iter().any(|&(write, _)| write == id) {
                return true;
            }
            pending.extend(targets(&self.entry.analysis.blocks[&id].terminator).into_iter().flatten());
        }
        false
    }
}
