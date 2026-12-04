//! Preserve the order of separate constructor choices while routing their
//! combinations to the final match.

use std::collections::{HashMap, HashSet};

use super::{scalar, targets, Analysis, ConstructorPath, ConstructorTrace, Discarded, Field, KnownEnum};
use crate::ast::UnaryOp;
use crate::ir::type_visit::visit_instruction_variable_accesses;
use crate::ir::{BlockId, IrBlock, IrBody, IrInstruction, IrOperand, IrTerminator, IrVar};

// Each remaining choice can multiply the number of paths. Limit additional
// scalar instructions and terminators before copying a region.
const MAX_DUPLICATED_STEPS: usize = 128;

pub(super) struct FreshIds {
    blocks: usize,
    locals: usize,
}

impl FreshIds {
    pub(super) fn new(body: &IrBody, analysis: &Analysis<'_>) -> Self {
        Self {
            blocks: analysis.blocks.keys().map(|id| id.0).max().unwrap_or_default(),
            locals: analysis
                .reads
                .keys()
                .chain(analysis.writes.keys())
                .copied()
                .chain(body.source_bindings.iter().map(|binding| binding.value.id))
                .chain(body.cell_bindings.iter().filter_map(|binding| binding.local_id))
                .max()
                .unwrap_or_default(),
        }
    }

    fn block(&mut self) -> Option<BlockId> {
        self.blocks = self.blocks.checked_add(1)?;
        Some(BlockId(self.blocks))
    }

    fn snapshot(&mut self, source: &IrVar) -> Option<IrVar> {
        self.locals = self.locals.checked_add(1)?;
        Some(IrVar { id: self.locals, name: source.name.clone(), ty: source.ty.clone() })
    }
}

pub(super) struct ProductRewrite<'a> {
    ids: &'a mut FreshIds,
    steps: usize,
    pub(super) branches: HashMap<BlockId, IrBlock>,
    pub(super) insertions: HashMap<BlockId, Vec<BlockId>>,
}

impl<'a> ProductRewrite<'a> {
    pub(super) fn new(ids: &'a mut FreshIds) -> Self {
        Self { ids, steps: 0, branches: HashMap::new(), insertions: HashMap::new() }
    }

    fn extend<'b>(&mut self, inputs: Vec<PartialPath<'b>>, choice: Choice<'b>) -> Option<Vec<PartialPath<'b>>> {
        let duplicated = choice.steps().checked_mul(inputs.len().saturating_sub(1))?;
        self.steps = self.steps.checked_add(duplicated)?;
        if self.steps > MAX_DUPLICATED_STEPS {
            return None;
        }
        let mut outputs = Vec::new();
        for (index, mut path) in inputs.into_iter().enumerate() {
            // The original outer value captured this payload before evaluating
            // the next choice. Keep that snapshot if either successor writes it.
            let mut snapshots = HashMap::new();
            for (_, earlier) in &mut path.values {
                keep_snapshots(earlier, &choice.writes, &mut snapshots, &mut path.prefix, self.ids)?;
            }
            self.steps = self.steps.checked_add(snapshots.len())?;
            if self.steps > MAX_DUPLICATED_STEPS {
                return None;
            }

            let mut ids = HashMap::from([(choice.root, path.exit)]);
            for template in choice.blocks.iter().map(|block| block.id).chain(choice.paths.iter().map(|path| path.exit)) {
                if template == choice.root {
                    continue;
                }
                let id = if index == 0 {
                    template
                } else {
                    let id = self.ids.block()?;
                    self.insertions.entry(template).or_default().push(id);
                    id
                };
                ids.insert(template, id);
            }
            for child in &choice.paths {
                let mut values = path.values.clone();
                values.push((choice.field, child.value.clone()));
                outputs.push(PartialPath { exit: ids[&child.exit], prefix: child.prefix.clone(), values });
            }
            for &source in &choice.blocks {
                let mut block = source.clone();
                if block.id == choice.root {
                    block.instructions.splice(..0, std::mem::take(&mut path.prefix));
                }
                block.id = ids[&source.id];
                match &mut block.terminator {
                    IrTerminator::Branch { then_block, else_block, .. } => {
                        *then_block = *ids.get(then_block)?;
                        *else_block = *ids.get(else_block)?;
                    }
                    IrTerminator::Jump(target) => *target = *ids.get(target)?,
                    IrTerminator::Return(_) => return None,
                }
                if self.branches.insert(block.id, block).is_some() {
                    return None;
                }
            }
        }
        Some(outputs)
    }
}

struct PartialPath<'a> {
    exit: BlockId,
    prefix: Vec<IrInstruction>,
    values: Vec<(usize, KnownEnum<'a>)>,
}

struct Choice<'a> {
    field: usize,
    root: BlockId,
    blocks: Vec<&'a IrBlock>,
    paths: Vec<ConstructorPath<'a>>,
    writes: HashSet<usize>,
}

impl<'a> Choice<'a> {
    fn trace(field: usize, analysis: &Analysis<'a>, paths: Vec<ConstructorPath<'a>>) -> Option<Self> {
        if !(2..=MAX_DUPLICATED_STEPS).contains(&paths.len()) {
            return None;
        }
        let mut frontier = paths.iter().map(|path| path.exit).collect::<Vec<_>>();
        let mut visited = frontier.iter().copied().collect::<HashSet<_>>();
        let mut blocks = Vec::new();
        // Fold siblings into their common predecessor. A closed tree ends
        // with one root and has exactly the traced constructors as leaves.
        while frontier.len() > 1 {
            if blocks.len() == MAX_DUPLICATED_STEPS {
                return None;
            }
            let (parent, successors) = frontier.iter().find_map(|child| {
                let [parent] = analysis.predecessors(*child) else { return None };
                let block = *analysis.blocks.get(parent)?;
                if visited.contains(parent) || analysis.protected.contains(parent) || block.runtime_error.is_some() {
                    return None;
                }
                let successors = targets(&block.terminator);
                successors
                    .into_iter()
                    .flatten()
                    .all(|target| frontier.contains(&target) && analysis.predecessors(target) == [*parent])
                    .then_some((block, successors))
            })?;
            frontier.retain(|id| !successors.contains(&Some(*id)));
            frontier.push(parent.id);
            visited.insert(parent.id);
            blocks.push(parent);
        }
        let writes =
            scalar_writes(blocks.iter().flat_map(|block| &block.instructions).chain(paths.iter().flat_map(|path| &path.prefix)))?;
        Some(Self { field, root: *frontier.first()?, blocks, paths, writes })
    }

    fn steps(&self) -> usize {
        self.blocks.iter().map(|block| block.instructions.len() + 1).sum::<usize>()
            + self.paths.iter().map(|path| path.prefix.len() + 1).sum::<usize>()
    }
}

impl<'a> ConstructorTrace<'a, '_> {
    pub(super) fn trace_product(
        &mut self,
        mut join: BlockId,
        outer: KnownEnum<'a>,
        fields: &[(usize, &'a IrOperand)],
        discarded: &mut Discarded,
    ) -> Option<Vec<ConstructorPath<'a>>> {
        let [(first, IrOperand::Var(value)), remaining @ ..] = fields else { return None };
        let mut choices = Vec::new();
        // The last field joins at the outer constructor. The previous field
        // joins before the last field's branch test, and so on.
        for &(field, operand) in remaining.iter().rev() {
            let IrOperand::Var(value) = operand else { return None };
            let choice = Choice::trace(field, self.analysis, self.trace(join, value, discarded)?)?;
            join = choice.root;
            if choice.blocks.iter().any(|block| !self.visited.insert(block.id)) {
                return None;
            }
            self.intermediate.insert(join);
            choices.push(choice);
        }
        let mut paths = self
            .trace(join, value, discarded)?
            .into_iter()
            .map(|path| PartialPath { exit: path.exit, prefix: path.prefix, values: vec![(*first, path.value)] })
            .collect();
        for choice in choices.into_iter().rev() {
            paths = self.product.extend(paths, choice)?;
        }
        Some(
            paths
                .into_iter()
                .map(|path| {
                    let mut value = outer.clone();
                    for (index, field) in path.values {
                        value.fields[index] = Field::Enum(Box::new(field));
                    }
                    ConstructorPath { exit: path.exit, prefix: path.prefix, value }
                })
                .collect(),
        )
    }
}

fn scalar_writes<'a>(instructions: impl Iterator<Item = &'a IrInstruction>) -> Option<HashSet<usize>> {
    let mut writes = HashSet::new();
    for instruction in instructions {
        if !matches!(
            instruction,
            IrInstruction::LoadConst { .. }
                | IrInstruction::Move { .. }
                | IrInstruction::Binary { .. }
                | IrInstruction::Unary { op: UnaryOp::Neg | UnaryOp::Not, .. }
        ) {
            return None;
        }
        visit_instruction_variable_accesses(instruction, |value, written| {
            if !scalar(&value.ty) {
                return Err(());
            }
            if written {
                writes.insert(value.id);
            }
            Ok(())
        })
        .ok()?;
    }
    Some(writes)
}

fn keep_snapshots(
    value: &mut KnownEnum<'_>,
    writes: &HashSet<usize>,
    snapshots: &mut HashMap<usize, IrVar>,
    instructions: &mut Vec<IrInstruction>,
    ids: &mut FreshIds,
) -> Option<()> {
    for field in &mut value.fields {
        match field {
            Field::Scalar(IrOperand::Var(source)) if writes.contains(&source.id) => {
                let snapshot = if let Some(snapshot) = snapshots.get(&source.id) {
                    snapshot.clone()
                } else {
                    let snapshot = ids.snapshot(source)?;
                    instructions.push(IrInstruction::Move { dest: snapshot.clone(), src: IrOperand::Var(source.clone()) });
                    snapshots.insert(source.id, snapshot.clone());
                    snapshot
                };
                *source = snapshot;
            }
            Field::Enum(child) => keep_snapshots(child, writes, snapshots, instructions, ids)?,
            Field::Scalar(_) => {}
        }
    }
    Some(())
}
