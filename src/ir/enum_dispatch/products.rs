//! Preserve the order of separate constructor choices while routing their
//! combinations to the final match.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::{scalar, targets, Analysis, ConstructorPath, ConstructorTrace, Discarded, Field, KnownEnum};
use crate::ast::{ParamSource, UnaryOp};
use crate::ir::aggregate_storage::{fixed_aggregate_value, fixed_nominal_layouts, FixedNominalLayouts};
use crate::ir::allocated::{AllocatedOperation, IrAllocatedValue};
use crate::ir::type_visit::{visit_instruction_types, visit_instruction_variable_accesses};
use crate::ir::{
    BlockId, IrBlock, IrBody, IrBorrowRegion, IrCallTarget, IrInstruction, IrItem, IrModule, IrOperand, IrTerminator, IrType, IrVar,
};

mod allocations;
use allocations::ScopedOwners;

// Each remaining choice can multiply the number of paths. Limit additional
// instructions and terminators before copying a region.
pub(super) const MAX_DUPLICATED_STEPS: usize = 128;

struct CallSignature {
    params: Vec<IrType>,
    result: IrType,
    replayable: bool,
}

pub(super) struct Calls {
    signatures: HashMap<String, CallSignature>,
    layouts: FixedNominalLayouts,
}

impl Calls {
    pub(super) fn collect(module: &IrModule) -> Self {
        let mut calls = Self { signatures: HashMap::new(), layouts: fixed_nominal_layouts(module) };
        calls.signatures = module
            .items
            .iter()
            .filter_map(|item| {
                let IrItem::Function(function) = item else { return None };
                let result = function.return_type.as_ref().unwrap_or(&IrType::Unit);
                if !calls.owned_value(result)
                    || function.params.iter().any(|param| {
                        (!calls.argument(&param.ty) && !matches!(param.ty, IrType::Ref(_)))
                            || param.source != ParamSource::Default
                            || param.is_ref
                            || param.is_read_ref
                            || function.body.cell_binding_for_local(param.binding.id).is_some()
                    })
                {
                    return None;
                }
                let replayable = function.params.iter().all(|param| calls.argument(&param.ty));
                let params = function.params.iter().map(|param| param.ty.clone()).collect();
                Some((function.name.clone(), CallSignature { params, result: result.clone(), replayable }))
            })
            .collect();
        calls
    }

    fn owned_value(&self, ty: &IrType) -> bool {
        scalar(ty)
            || matches!(ty, IrType::Unit | IrType::Hash | IrType::Address)
            || fixed_aggregate_value(ty)
            || self.layouts.contains(ty)
    }

    fn argument(&self, ty: &IrType) -> bool {
        self.owned_value(ty) || matches!(ty, IrType::Ref(inner) if self.owned_value(inner))
    }

    fn matching_signature(&self, instruction: &IrInstruction) -> Option<&CallSignature> {
        let IrInstruction::Call { dest, func: IrCallTarget::Function(target), args } = instruction else { return None };
        self.signatures.get(target).filter(|signature| {
            signature.params.len() == args.len()
                && signature.params.iter().zip(args).all(|(ty, value)| *ty == value.ty())
                && dest.as_ref().is_none_or(|dest| dest.ty == signature.result)
        })
    }

    fn can_replay(&self, instruction: &IrInstruction) -> bool {
        self.matching_signature(instruction).is_some_and(|signature| signature.replayable)
    }

    pub(super) fn can_retain(&self, instruction: &IrInstruction) -> bool {
        // Shared views can keep the original call and its argument locations.
        // Replaying a path requires the stronger fixed value contract.
        self.matching_signature(instruction).is_some()
    }

    pub(super) fn shared_alias_destination(instruction: &IrInstruction) -> Option<&IrVar> {
        match instruction {
            IrInstruction::Move { dest, src: IrOperand::Var(source) } if matches!(dest.ty, IrType::Ref(_)) && dest.ty == source.ty => {
                Some(dest)
            }
            IrInstruction::Unary { dest, op: UnaryOp::Ref, operand: IrOperand::Var(owner) } if matches!(&dest.ty, IrType::Ref(inner) if **inner == owner.ty) => {
                Some(dest)
            }
            _ => None,
        }
    }

    pub(super) fn fixed_value_destination<'a>(&self, instruction: &'a IrInstruction) -> Option<&'a IrVar> {
        match instruction {
            IrInstruction::Move { dest, src } if self.argument(&dest.ty) && dest.ty == src.ty() => Some(dest),
            IrInstruction::Unary { dest, op: UnaryOp::Deref, operand: IrOperand::Var(reference) }
                if self.owned_value(&dest.ty) && matches!(&reference.ty, IrType::Ref(ty) if **ty == dest.ty) =>
            {
                Some(dest)
            }
            IrInstruction::FieldAccess { dest, obj, .. } if self.owned_value(&dest.ty) && self.argument(&obj.ty()) => Some(dest),
            IrInstruction::Index { dest, arr, idx } if self.owned_value(&dest.ty) && self.argument(&arr.ty()) && scalar(&idx.ty()) => {
                Some(dest)
            }
            IrInstruction::Tuple { dest, .. }
                if visit_instruction_types(instruction, |ty| self.owned_value(ty).then_some(()).ok_or(())).is_ok() =>
            {
                Some(dest)
            }
            _ => Self::shared_alias_destination(instruction).filter(|dest| self.argument(&dest.ty)),
        }
    }

    fn admits_allocated_operation(&self, operation: &IrAllocatedValue) -> bool {
        // Each chosen path keeps the original operations in order. A drop
        // retires the same owner on that path, including an owner created
        // before the choice.
        let Some(IrOperand::Var(owner)) = &operation.owner else { return false };
        if operation.operation == AllocatedOperation::Drop {
            return matches!(&owner.ty, IrType::Named(name) if *name == operation.declaration.name)
                && operation.dest.is_none()
                && operation.member.is_none()
                && operation.args.is_empty();
        }
        let owner_matches = match &owner.ty {
            IrType::Named(name) => *name == operation.declaration.name,
            IrType::Ref(ty) if operation.operation.is_read_only() => {
                matches!(ty.as_ref(), IrType::Named(name) if *name == operation.declaration.name)
            }
            _ => false,
        };
        owner_matches
            && operation.operation != AllocatedOperation::New
            && operation.dest.as_ref().is_none_or(|dest| self.owned_value(&dest.ty))
            && operation.args.iter().all(|arg| self.owned_value(&arg.ty()))
    }

    pub(super) fn wide_destination<'a>(&self, instruction: &'a IrInstruction) -> Option<&'a IrVar> {
        let IrInstruction::Call { dest: Some(dest), .. } = instruction else { return None };
        // Ordinary u128 calls receive both limbs into caller-owned storage.
        (dest.ty == IrType::U128 && self.can_retain(instruction)).then_some(dest)
    }
}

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
                .chain(analysis.borrow_bindings.iter())
                .copied()
                .chain(body.source_bindings.iter().map(|binding| binding.value.id))
                .chain(body.cell_bindings.iter().filter_map(|binding| binding.local_id))
                .max()
                .unwrap_or_default(),
        }
    }

    pub(super) fn block(&mut self) -> Option<BlockId> {
        self.blocks = self.blocks.checked_add(1)?;
        Some(BlockId(self.blocks))
    }

    fn snapshot(&mut self, source: &IrVar) -> Option<IrVar> {
        Some(IrVar { id: self.local()?, name: source.name.clone(), ty: source.ty.clone() })
    }

    pub(super) fn local(&mut self) -> Option<usize> {
        self.locals = self.locals.checked_add(1)?;
        Some(self.locals)
    }
}

pub(super) struct ProductRewrite<'a> {
    ids: &'a mut FreshIds,
    steps: usize,
    pub(super) branches: HashMap<BlockId, IrBlock>,
    pub(super) insertions: HashMap<BlockId, Vec<BlockId>>,
    pub(super) borrows: HashMap<usize, Vec<IrBorrowRegion>>,
    pub(super) replays_allocations: bool,
}

impl<'a> ProductRewrite<'a> {
    pub(super) fn new(ids: &'a mut FreshIds) -> Self {
        Self {
            ids,
            steps: 0,
            branches: HashMap::new(),
            insertions: HashMap::new(),
            borrows: HashMap::new(),
            replays_allocations: false,
        }
    }

    fn extend<'b>(&mut self, inputs: Vec<PartialPath<'b>>, choice: Choice<'b>) -> Option<Vec<PartialPath<'b>>> {
        let duplicated = choice.steps().checked_mul(inputs.len().saturating_sub(1))?;
        self.steps = self.steps.checked_add(duplicated)?;
        if self.steps > MAX_DUPLICATED_STEPS {
            return None;
        }
        self.replays_allocations |= !choice.owners.is_empty();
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
            let owners = if index == 0 { HashMap::new() } else { choice.owners.fresh_locals(self.ids)? };
            for &(key, loan) in &choice.borrows {
                let mut relocated = loan.clone();
                allocations::remap_loan(&mut relocated, &owners);
                let prefix = |id| if id == choice.root { path.prefix.len() } else { 0 };
                relocated.start_block = *ids.get(&loan.start_block)?;
                relocated.start_instruction = loan.start_instruction.checked_add(prefix(loan.start_block))?;
                let end = loan.end_block?;
                relocated.end_block = Some(*ids.get(&end)?);
                relocated.end_instruction = Some(loan.end_instruction?.checked_add(prefix(end))?);
                self.borrows.entry(key).or_default().push(relocated);
            }
            for child in &choice.paths {
                let mut values = path.values.clone();
                values.push((choice.field, child.value.clone()));
                let mut prefix = child.prefix.clone();
                allocations::remap_instructions(&mut prefix, &owners);
                outputs.push(PartialPath { exit: ids[&child.exit], prefix, values });
            }
            for &source in &choice.blocks {
                let mut block = source.clone();
                allocations::remap_instructions(&mut block.instructions, &owners);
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

    fn replay_prefix(&mut self, paths: &mut [PartialPath<'_>], prefix: &[IrInstruction], calls: &Calls) -> Option<()> {
        if prefix.is_empty() {
            return Some(());
        }
        // An allocation introduced inside a choice has its own slot mapping.
        // This straight-line prefix can only use already bound owners.
        if prefix
            .iter()
            .any(|instruction| matches!(instruction, IrInstruction::AllocatedValue(op) if op.operation == AllocatedOperation::New))
        {
            return None;
        }
        let writes = local_writes(prefix.iter(), calls, &ScopedOwners::default())?;
        self.steps = self.steps.checked_add(prefix.len().checked_mul(paths.len().saturating_sub(1))?)?;
        if self.steps > MAX_DUPLICATED_STEPS {
            return None;
        }
        for path in paths {
            // Earlier variants captured their payloads before this prefix.
            // Scalars in the local pack suffix are read after it instead.
            let mut snapshots = HashMap::new();
            for (_, value) in &mut path.values {
                keep_snapshots(value, &writes, &mut snapshots, &mut path.prefix, self.ids)?;
            }
            self.steps = self.steps.checked_add(snapshots.len())?;
            if self.steps > MAX_DUPLICATED_STEPS {
                return None;
            }
            path.prefix.extend_from_slice(prefix);
        }
        Some(())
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
    borrows: Vec<(usize, &'a IrBorrowRegion)>,
    owners: ScopedOwners,
}

impl<'a> Choice<'a> {
    fn trace(field: usize, previous: &IrVar, analysis: &Analysis<'a>, paths: Vec<ConstructorPath<'a>>) -> Option<Self> {
        if !(2..=MAX_DUPLICATED_STEPS).contains(&paths.len()) {
            return None;
        }
        let mut pending = paths.iter().map(|path| path.exit).collect::<Vec<_>>();
        let mut visited = pending.iter().copied().collect::<HashSet<_>>();
        let mut blocks = Vec::new();
        let mut root = None;
        // Find the entry from the previous field's constructor edges. This
        // also admits joins inside the later choice, such as a short-circuit
        // test before its final branch.
        while let Some(child) = pending.pop() {
            let predecessors = analysis.predecessors(child);
            if predecessors.is_empty() {
                return None;
            }
            for parent in predecessors {
                let block = *analysis.blocks.get(parent)?;
                if matches!(block.instructions.last(), Some(IrInstruction::Move { dest, .. }) if dest.id == previous.id) {
                    if root.replace(child).is_some_and(|other| other != child) {
                        return None;
                    }
                } else if visited.insert(*parent) {
                    if blocks.len() == MAX_DUPLICATED_STEPS || analysis.protected.contains(parent) || block.runtime_error.is_some() {
                        return None;
                    }
                    blocks.push(block);
                    pending.push(*parent);
                }
            }
        }
        let root = root?;
        let internal = blocks.iter().map(|block| block.id).collect::<HashSet<_>>();
        if !internal.contains(&root) || !all_paths_end_at_constructors(&blocks, &paths) {
            return None;
        }
        let mut borrows = Vec::new();
        for (key, loan) in analysis.borrow_regions.iter().enumerate() {
            let starts_inside = internal.contains(&loan.start_block);
            let ends_inside = loan.end_block.is_some_and(|block| internal.contains(&block));
            if starts_inside != ends_inside {
                return None;
            }
            if starts_inside {
                borrows.push((key, loan));
            }
        }
        let instructions = || blocks.iter().flat_map(|block| &block.instructions).chain(paths.iter().flat_map(|path| &path.prefix));
        let owners = ScopedOwners::trace(root, &blocks, &paths, instructions(), &borrows, analysis)?;
        let writes = local_writes(instructions(), analysis.calls, &owners)?;
        Some(Self { field, root, blocks, paths, writes, borrows, owners })
    }

    fn steps(&self) -> usize {
        self.blocks.iter().map(|block| block.instructions.len() + 1).sum::<usize>()
            + self.paths.iter().map(|path| path.prefix.len() + 1).sum::<usize>()
            + self.borrows.len() * 2
    }
}

fn all_paths_end_at_constructors(blocks: &[&IrBlock], paths: &[ConstructorPath<'_>]) -> bool {
    let mut reached = paths.iter().map(|path| path.exit).collect::<HashSet<_>>();
    let mut remaining = blocks.to_vec();
    while !remaining.is_empty() {
        let previous = remaining.len();
        remaining.retain(|block| {
            if !matches!(block.terminator, IrTerminator::Return(_))
                && targets(&block.terminator).into_iter().flatten().all(|target| reached.contains(&target))
            {
                reached.insert(block.id);
                false
            } else {
                true
            }
        });
        if remaining.len() == previous {
            return false;
        }
    }
    true
}

impl<'a> ConstructorTrace<'a, '_> {
    pub(super) fn trace_direct(
        &mut self,
        head: BlockId,
        root: &IrVar,
        prelude: &'a [IrInstruction],
        allow_replay: bool,
        discarded: &mut Discarded,
    ) -> Option<(bool, Vec<ConstructorPath<'a>>)> {
        if !allow_replay && prelude.len() != 1 {
            return None;
        }
        let (template, prefix) = self.direct_packs(root, prelude, |_| false, discarded)?;
        let inputs = template.collect_inputs();
        if inputs.is_empty() {
            if !allow_replay || self.analysis.anchors_metadata(head) {
                return None;
            }
            return Some((true, vec![ConstructorPath { exit: head, prefix, value: template }]));
        }
        if self.analysis.pinned(head) {
            return None;
        }
        let mut paths = self.trace_inputs(head, &inputs, discarded)?;
        self.product.replay_prefix(&mut paths, &prefix, self.analysis.calls)?;
        let paths = paths
            .into_iter()
            .map(|path| {
                let inputs = path.values.into_iter().map(|(id, value)| (id, Rc::new(value))).collect();
                let value = template.bind_inputs(&inputs)?;
                Some(ConstructorPath { exit: path.exit, prefix: path.prefix, value })
            })
            .collect::<Option<_>>()?;
        Some((false, paths))
    }

    pub(super) fn direct_packs(
        &mut self,
        root: &IrVar,
        prelude: &'a [IrInstruction],
        writes_after: impl Fn(&IrVar) -> bool,
        discarded: &mut Discarded,
    ) -> Option<(KnownEnum<'a>, Vec<IrInstruction>)> {
        // Locate the immediate constructor's local ancestors even when
        // their evaluation interleaves with a later sibling's initializer.
        let mut needed = HashSet::from([root.id]);
        let mut packs = vec![false; prelude.len()];
        for (instruction, erase) in prelude.iter().zip(&mut packs).rev() {
            if let IrInstruction::EnumConstruct { dest, fields, .. } = instruction
                && needed.remove(&dest.id)
            {
                *erase = true;
                needed.extend(fields.iter().filter_map(|field| match field {
                    IrOperand::Var(var) if matches!(var.ty, IrType::Named(_)) => Some(var.id),
                    _ => None,
                }));
            }
        }
        let mut last_write = HashMap::new();
        for (index, instruction) in prelude.iter().enumerate() {
            visit_instruction_variable_accesses(instruction, |value, written| {
                if written {
                    last_write.insert(value.id, index);
                }
                Ok::<_, std::convert::Infallible>(())
            })
            .unwrap();
        }
        let mut locals = HashMap::new();
        let mut prefix = Vec::new();
        for (index, (instruction, erase)) in prelude.iter().zip(packs).enumerate() {
            if !erase {
                prefix.push(instruction.clone());
                continue;
            }
            let (id, mut value) = self.pack_value(instruction, &locals, true)?;
            // The local pack captured scalar values at this exact point.
            // Incoming enum leaves already captured theirs on their edges.
            let mut snapshots = HashMap::new();
            for field in &mut value.fields {
                if let Field::Scalar(IrOperand::Var(source)) = field
                    && (last_write.get(&source.id).is_some_and(|&write| write > index) || writes_after(source))
                {
                    snapshot(source, &mut snapshots, &mut prefix, self.product.ids)?;
                }
            }
            self.product.steps = self.product.steps.checked_add(snapshots.len())?;
            if self.product.steps > MAX_DUPLICATED_STEPS {
                return None;
            }
            locals.insert(id, Rc::new(value));
            discarded.instruction(instruction, true);
        }
        Some((Rc::unwrap_or_clone(locals.remove(&root.id)?), prefix))
    }

    pub(super) fn trace_product(
        &mut self,
        join: BlockId,
        outer: KnownEnum<'a>,
        fields: &[(usize, &'a IrOperand)],
        discarded: &mut Discarded,
    ) -> Option<Vec<ConstructorPath<'a>>> {
        let inputs = fields
            .iter()
            .map(|(index, operand)| match operand {
                IrOperand::Var(var) => Some((*index, var)),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        let paths = self.trace_inputs(join, &inputs, discarded)?;
        Some(
            paths
                .into_iter()
                .map(|path| {
                    let mut value = outer.clone();
                    for (index, field) in path.values {
                        value.fields[index] = Field::Enum(Rc::new(field));
                    }
                    ConstructorPath { exit: path.exit, prefix: path.prefix, value }
                })
                .collect(),
        )
    }

    fn trace_inputs(
        &mut self,
        mut join: BlockId,
        inputs: &[(usize, &'a IrVar)],
        discarded: &mut Discarded,
    ) -> Option<Vec<PartialPath<'a>>> {
        let [(first, value), ..] = inputs else { return None };
        let mut choices = Vec::new();
        // The last field joins at the outer constructor. The previous field
        // joins before the last field's branch test, and so on.
        for pair in inputs.windows(2).rev() {
            let [(_, previous), (field, value)] = pair else { return None };
            let choice = Choice::trace(*field, previous, self.analysis, self.trace(join, value, discarded)?)?;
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
        Some(paths)
    }
}

fn local_writes<'a>(
    instructions: impl Iterator<Item = &'a IrInstruction>,
    calls: &Calls,
    owners: &ScopedOwners,
) -> Option<HashSet<usize>> {
    let mut writes = HashSet::new();
    for instruction in instructions {
        match instruction {
            IrInstruction::Move { dest, src: IrOperand::Var(source) } if owners.is_transfer(dest, source) => {}
            instruction if calls.fixed_value_destination(instruction).is_some() => {}
            IrInstruction::LoadConst { .. }
            | IrInstruction::Move { .. }
            | IrInstruction::Binary { .. }
            | IrInstruction::EnumConstruct { .. }
            | IrInstruction::Unary { op: UnaryOp::Neg | UnaryOp::Not, .. }
            | IrInstruction::EnumTag { .. }
            | IrInstruction::EnumPayload { .. } => {
                visit_instruction_types(instruction, |ty| calls.owned_value(ty).then_some(()).ok_or(())).ok()?;
            }
            IrInstruction::Call { .. } if calls.can_replay(instruction) => {}
            IrInstruction::AllocatedValue(op) if op.operation == AllocatedOperation::New || calls.admits_allocated_operation(op) => {}
            _ => return None,
        }
        visit_instruction_variable_accesses(instruction, |value, written| {
            if written {
                writes.insert(value.id);
            }
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap();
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
    *value = value.map_leaves(
        &mut |field| match field {
            Field::Scalar(IrOperand::Var(source)) if writes.contains(&source.id) => {
                let mut source = source.clone();
                snapshot(&mut source, snapshots, instructions, ids)?;
                Some(Field::Scalar(IrOperand::Var(source)))
            }
            Field::Incoming(_) | Field::AtConstructor(..) => None,
            _ => Some(field.clone()),
        },
        &mut HashMap::new(),
    )?;
    Some(())
}

pub(super) fn snapshot(
    source: &mut IrVar,
    snapshots: &mut HashMap<usize, IrVar>,
    instructions: &mut Vec<IrInstruction>,
    ids: &mut FreshIds,
) -> Option<()> {
    *source = if let Some(saved) = snapshots.get(&source.id) {
        saved.clone()
    } else {
        let saved = ids.snapshot(source)?;
        instructions.push(IrInstruction::Move { dest: saved.clone(), src: IrOperand::Var(source.clone()) });
        snapshots.insert(source.id, saved.clone());
        saved
    };
    Some(())
}
