//! Retain initializers and collection lifetimes on the original producer graph.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureSource {
    Definition(usize),
    ConstructorRead(usize),
}

struct Capture {
    definitions: Vec<(BlockId, CaptureSource)>,
    fallback: IrOperand,
    slot: IrVar,
}

pub(super) struct Evaluation {
    pub(super) blocks: HashMap<BlockId, Vec<IrInstruction>>,
    pub(super) renamed: HashSet<usize>,
    pub(super) retains_typed_locals: bool,
    captures: Vec<Capture>,
    deferred_defaults: HashMap<usize, IrOperand>,
    modified: HashSet<usize>,
}

impl Evaluation {
    pub(super) fn new(
        blocks: HashMap<BlockId, Vec<IrInstruction>>,
        analysis: &Analysis<'_>,
        sites: &Sites<'_>,
        retained_edges: &HashSet<BlockId>,
    ) -> Option<Self> {
        let collection_types = blocks
            .values()
            .flatten()
            .filter_map(|instruction| match instruction {
                IrInstruction::AllocatedValue(op) => Some(op.declaration.name.as_str()),
                _ => None,
            })
            .collect::<HashSet<_>>();
        let retains_typed_locals = !collection_types.is_empty()
            || blocks.values().flatten().any(|instruction| {
                matches!(instruction, IrInstruction::Call { .. })
                    || analysis.calls.fixed_value_destination(instruction).is_some_and(|dest| !scalar(&dest.ty))
            });
        let mut modified = HashSet::new();
        for (&id, block) in &blocks {
            for instruction in block {
                match instruction {
                    IrInstruction::Call { dest, .. }
                        if dest.as_ref().is_none_or(|dest| !scalar(&dest.ty)) && analysis.calls.can_retain(instruction) =>
                    {
                        continue;
                    }
                    instruction if Calls::shared_alias_destination(instruction).is_some() => continue,
                    instruction if analysis.calls.fixed_value_destination(instruction).is_some_and(|dest| !scalar(&dest.ty)) => {
                        continue;
                    }
                    IrInstruction::AllocatedValue(op) if op.dest.as_ref().is_none_or(|dest| !scalar(&dest.ty)) => continue,
                    IrInstruction::Move { dest, src: IrOperand::Var(source) }
                        if dest.ty == source.ty
                            && matches!(&dest.ty, IrType::Named(name) if collection_types.contains(name.as_str())) =>
                    {
                        continue;
                    }
                    _ => {}
                }
                let (dest, _) = scalar_result(instruction, analysis.calls)?;
                if !scalar(&dest.ty) || sites.address_taken.contains(&dest.id) {
                    return None;
                }
                if retained_edges.contains(&id) || analysis.writes.get(&dest.id) != Some(&1) || analysis.parameters.contains(&dest.id)
                {
                    modified.insert(dest.id);
                }
            }
        }
        Some(Self {
            blocks,
            renamed: HashSet::new(),
            retains_typed_locals,
            captures: Vec::new(),
            deferred_defaults: HashMap::new(),
            modified,
        })
    }

    pub(super) fn preserves_borrows(&self, analysis: &Analysis<'_>, traced: &HashSet<BlockId>, entry: &IrBlock) -> Option<bool> {
        let mut retains = false;
        let retained_prefix = |id| {
            if id == entry.id {
                entry.instructions.len()
            } else {
                self.blocks.get(&id).map_or(0, Vec::len)
            }
        };
        for loan in analysis.borrow_regions {
            let starts_inside = traced.contains(&loan.start_block);
            let ends_inside = loan.end_block.is_some_and(|id| traced.contains(&id));
            if starts_inside != ends_inside {
                return None;
            }
            if starts_inside {
                let end = loan.end_block?;
                if loan.start_instruction > retained_prefix(loan.start_block) || loan.end_instruction? > retained_prefix(end) {
                    return None;
                }
                retains = true;
            }
        }
        Some(retains)
    }

    pub(super) fn modifies(&self, operand: &IrOperand) -> bool {
        matches!(operand, IrOperand::Var(var) if self.modified.contains(&var.id))
    }

    pub(super) fn prepare(
        &mut self,
        alternatives: &[Alternative<'_>],
        preparation: &HashSet<BlockId>,
        entry: &mut EntryCaptures<'_, '_>,
        prefix: &mut Vec<IrInstruction>,
        ids: &mut FreshIds,
    ) -> Option<()> {
        if self.blocks.is_empty() {
            return Some(());
        }
        let mut payloads = HashSet::new();
        // Stable inputs can share a slot with path-specific results, even
        // when the input would otherwise need no snapshot. The replay can
        // then route both payloads through the same arm.
        let mut bypass_inputs = Vec::new();
        let mut constructor_reads = Vec::new();
        let mut seen_reads = HashSet::new();
        for alternative in alternatives {
            let mut inputs = Vec::new();
            alternative.value.map_leaves(
                &mut |field| {
                    if let Field::AtConstructor(operand @ IrOperand::Var(source), block) = field {
                        if !self.modified.contains(&source.id) {
                            payloads.insert(source.id);
                            if !entry.sites.address_taken.contains(&source.id)
                                && entry.analysis.scalar_payload(operand)
                                && entry.available(operand)
                                && !inputs.contains(operand)
                            {
                                inputs.push(operand.clone());
                            }
                        }
                        if *block != entry.entry.id
                            && !entry.analysis.claim_checks.contains(block)
                            && seen_reads.insert((*block, source.id))
                            && entry.analysis.scalar_payload(operand)
                            && !entry.available(operand)
                        {
                            constructor_reads.push((*block, source.clone()));
                        }
                    }
                    Some(field.clone())
                },
                &mut HashMap::new(),
            )?;
            bypass_inputs.push(inputs);
        }

        let mut order = self.blocks.keys().copied().collect::<Vec<_>>();
        order.sort_by_key(|id| entry.analysis.layout_order[id]);
        let mut entry_operands = HashMap::<usize, IrOperand>::new();
        for block in order {
            if entry.analysis.claim_checks.contains(&block) {
                continue;
            }
            let instructions = self.blocks.get_mut(&block)?;
            let mut transport = Vec::new();
            for instruction in instructions.iter() {
                let Some((source, preferred)) = scalar_result(instruction, entry.analysis.calls) else { continue };
                let candidate = preferred
                    .map(|value| match value {
                        IrOperand::Var(local) => entry_operands.get(&local.id).unwrap_or(value),
                        _ => value,
                    })
                    .filter(|value| {
                        value.ty() == source.ty
                            && !matches!(value, IrOperand::Var(var) if self.modified.contains(&var.id))
                            && entry.analysis.scalar_payload(value)
                            && entry.available(value)
                    })
                    .cloned();
                if !self.modified.contains(&source.id)
                    && let Some(value) = &candidate
                {
                    entry_operands.insert(source.id, value.clone());
                }
                // Internal preparation paths need not execute together.
                // A result read at the constructor can still be captured
                // there, after all the original paths have finished.
                if preparation.contains(&block) || !payloads.contains(&source.id) {
                    continue;
                }
                // A chain of initializers may start from a stable input.
                // Its slot can supply that input on paths that skip the chain.
                let fallback = candidate
                    .or_else(|| bypass_fallback(block, &source.ty, alternatives, &bypass_inputs))
                    .or_else(|| zero(&source.ty).map(IrOperand::Const))?;
                let slot = reserve(
                    &mut self.captures,
                    (block, CaptureSource::Definition(source.id)),
                    &source.ty,
                    fallback,
                    alternatives,
                    prefix,
                    ids,
                )?;
                transport.push(IrInstruction::Move { dest: slot, src: IrOperand::Var(source.clone()) });
            }
            for move_result in transport {
                instructions.push(move_result);
                if !entry.analysis.borrow_anchors.contains(&block) && !entry.analysis.claim_blocks.contains(&block) {
                    forward_arm_result(entry.analysis, instructions, &mut self.renamed);
                }
            }
        }
        for (block, source) in constructor_reads {
            if self
                .captures
                .iter()
                .any(|capture| capture.definitions.iter().any(|&(_, captured)| captured == CaptureSource::Definition(source.id)))
            {
                continue;
            }
            // A value produced on several paths can share the bypass slot
            // when captured where the constructor originally reads it.
            let Some(fallback) = bypass_fallback(block, &source.ty, alternatives, &bypass_inputs) else { continue };
            let site = (block, CaptureSource::ConstructorRead(source.id));
            let slot = reserve(&mut self.captures, site, &source.ty, fallback, alternatives, prefix, ids)?;
            self.blocks.entry(block).or_default().push(IrInstruction::Move { dest: slot, src: IrOperand::Var(source) });
        }
        Some(())
    }

    pub(super) fn payload(&self, block: BlockId, operand: &IrOperand, evaluated: &[BlockId]) -> Option<Option<&IrVar>> {
        if let IrOperand::Var(source) = operand {
            for capture in &self.captures {
                if let Some(&(definition, _)) = capture.definitions.iter().find(|&&(id, read)| match read {
                    CaptureSource::Definition(local) => source.id == local,
                    CaptureSource::ConstructorRead(local) => id == block && source.id == local,
                }) {
                    return evaluated.contains(&definition).then_some(Some(&capture.slot));
                }
            }
        }
        Some(
            self.captures
                .iter()
                .find(|capture| capture.fallback == *operand && !capture.was_written(evaluated))
                .map(|capture| &capture.slot),
        )
    }

    pub(super) fn defer_defaults(
        &mut self,
        analysis: &Analysis<'_>,
        graph: &ProducerGraph<'_>,
        sites: &Sites<'_>,
        entry: &mut IrBlock,
        join: BlockId,
    ) {
        if graph.preserved_exits.is_empty() {
            return;
        }
        for capture in &self.captures {
            if matches!(&capture.fallback, IrOperand::Var(var) if sites.address_taken.contains(&var.id))
                || capture.definitions.iter().any(|&(id, _)| id == entry.id)
            {
                continue;
            }
            let definitions = capture.definitions.iter().map(|&(id, _)| id).collect::<HashSet<_>>();
            let missing = reachable(analysis, graph.traced, [entry.id], |id| id != join && !definitions.contains(&id));
            let written = reachable(analysis, graph.traced, definitions.iter().copied(), |id| id != join);
            if written.contains(&entry.id) {
                continue;
            }
            // Write on the uninitialized edge before entering the join or a
            // block that merges written and unwritten paths. Exit-only paths
            // do not need the default, and the captured definitions still run
            // only at their original sites.
            let mut placement = Vec::new();
            let mut can_defer = true;
            for &id in missing.difference(&written) {
                let term = &analysis.blocks[&id].terminator;
                if targets(term)
                    .into_iter()
                    .flatten()
                    .any(|target| target == join || (missing.contains(&target) && written.contains(&target)))
                {
                    if !matches!(term, IrTerminator::Jump(_))
                        || id == entry.id
                        || analysis.anchors_metadata(id)
                        || analysis.borrow_anchors.contains(&id)
                    {
                        can_defer = false;
                        break;
                    }
                    placement.push(id);
                }
            }
            if !can_defer {
                continue;
            }
            entry.instructions.retain(|step| !matches!(step, IrInstruction::Move { dest, .. } if dest.id == capture.slot.id));
            self.deferred_defaults.insert(capture.slot.id, capture.fallback.clone());
            for id in placement {
                self.blocks
                    .entry(id)
                    .or_default()
                    .push(IrInstruction::Move { dest: capture.slot.clone(), src: capture.fallback.clone() });
            }
        }
    }

    pub(super) fn install(
        &mut self,
        analysis: &Analysis<'_>,
        graph: ProducerGraph<'_>,
        entry: IrBlock,
        join: BlockId,
        rewrite: &mut Rewrite,
    ) -> Option<()> {
        // Retained claims and cyclic regions keep their direct edges, even
        // when a successor is an empty jump.
        let fixed_successors = analysis
            .claim_blocks
            .intersection(graph.traced)
            .chain(graph.retained_edges)
            .flat_map(|id| targets(&analysis.blocks[id].terminator).into_iter().flatten())
            .collect();
        let traced = graph.traced;
        let mut producer = Producer {
            analysis,
            graph,
            fixed_successors,
            join,
            instructions: &mut self.blocks,
            remaining: traced.len(),
            deferred_defaults: &self.deferred_defaults,
            fallback_blocks: HashMap::new(),
            destinations: HashMap::new(),
            replacements: HashMap::new(),
        };
        producer.instructions.insert(entry.id, entry.instructions);
        if producer.target(entry.id)? != entry.id {
            return None;
        }
        for &id in traced {
            if let Some(block) = producer.replacements.remove(&id) {
                rewrite.replacements.insert(id, block);
            } else {
                rewrite.remove_blocks.insert(id);
            }
        }
        Some(())
    }
}

fn bypass_fallback(
    definition: BlockId,
    ty: &IrType,
    alternatives: &[Alternative<'_>],
    inputs: &[Vec<IrOperand>],
) -> Option<IrOperand> {
    let (overwritten, bypassed): (Vec<_>, Vec<_>) =
        alternatives.iter().zip(inputs).partition(|(case, _)| case.evaluation.contains(&definition));
    // Every payload use of the fallback must be on a path that skips
    // the definition, where the slot still holds the original input.
    bypassed
        .into_iter()
        .flat_map(|(_, inputs)| inputs)
        .find(|input| input.ty() == *ty && overwritten.iter().all(|(_, used)| !used.contains(input)))
        .cloned()
}

fn reachable(
    analysis: &Analysis<'_>,
    traced: &HashSet<BlockId>,
    starts: impl IntoIterator<Item = BlockId>,
    include: impl Fn(BlockId) -> bool,
) -> HashSet<BlockId> {
    let mut seen = HashSet::new();
    let mut pending = starts.into_iter().collect::<Vec<_>>();
    while let Some(id) = pending.pop() {
        if traced.contains(&id) && include(id) && seen.insert(id) {
            pending.extend(targets(&analysis.blocks[&id].terminator).into_iter().flatten());
        }
    }
    seen
}

fn reserve(
    captures: &mut Vec<Capture>,
    definition: (BlockId, CaptureSource),
    ty: &IrType,
    fallback: IrOperand,
    alternatives: &[Alternative<'_>],
    prefix: &mut Vec<IrInstruction>,
    ids: &mut FreshIds,
) -> Option<IrVar> {
    // Exclusive definitions may use one slot. Definitions that can execute
    // together keep distinct slots, even when they start with the same value.
    if let Some(capture) = captures.iter_mut().find(|capture| {
        capture.fallback == fallback
            && capture.slot.ty == *ty
            && !alternatives.iter().any(|case| case.evaluation.contains(&definition.0) && capture.was_written(&case.evaluation))
    }) {
        capture.definitions.push(definition);
        return Some(capture.slot.clone());
    }

    let slot = IrVar { id: ids.local()?, name: "enum_capture".to_owned(), ty: ty.clone() };
    prefix.push(IrInstruction::Move { dest: slot.clone(), src: fallback.clone() });
    captures.push(Capture { definitions: vec![definition], fallback, slot: slot.clone() });
    Some(slot)
}

impl Capture {
    fn was_written(&self, evaluated: &[BlockId]) -> bool {
        self.definitions.iter().any(|(block, _)| evaluated.contains(block))
    }
}

fn scalar_result<'a>(instruction: &'a IrInstruction, calls: &Calls) -> Option<(&'a IrVar, Option<&'a IrOperand>)> {
    match instruction {
        IrInstruction::Call { dest: Some(dest), .. } if scalar(&dest.ty) && calls.can_retain(instruction) => Some((dest, None)),
        IrInstruction::AllocatedValue(op) => op.dest.as_ref().filter(|dest| scalar(&dest.ty)).map(|dest| (dest, None)),
        IrInstruction::LoadConst { dest, .. } => Some((dest, None)),
        IrInstruction::Binary { dest, left, .. } => Some((dest, Some(left))),
        IrInstruction::Move { dest, src } | IrInstruction::Unary { dest, op: UnaryOp::Neg | UnaryOp::Not, operand: src } => {
            Some((dest, Some(src)))
        }
        _ => calls.fixed_value_destination(instruction).filter(|dest| scalar(&dest.ty)).map(|dest| (dest, None)),
    }
}

pub(super) fn zero(ty: &IrType) -> Option<IrConst> {
    Some(match ty {
        IrType::U8 => IrConst::U8(0),
        IrType::U16 => IrConst::U16(0),
        IrType::U32 => IrConst::U32(0),
        IrType::U64 => IrConst::U64(0),
        IrType::U128 => IrConst::U128(0),
        IrType::Bool => IrConst::Bool(false),
        _ => return None,
    })
}

struct Producer<'a, 'b> {
    analysis: &'b Analysis<'a>,
    graph: ProducerGraph<'b>,
    fixed_successors: HashSet<BlockId>,
    join: BlockId,
    instructions: &'b mut HashMap<BlockId, Vec<IrInstruction>>,
    remaining: usize,
    deferred_defaults: &'b HashMap<usize, IrOperand>,
    fallback_blocks: HashMap<(BlockId, Vec<usize>), BlockId>,
    destinations: HashMap<BlockId, BlockId>,
    replacements: HashMap<BlockId, IrBlock>,
}

impl Producer<'_, '_> {
    fn target(&mut self, id: BlockId) -> Option<BlockId> {
        if id == self.join {
            return Some(id);
        }
        if let Some(&target) = self.destinations.get(&id) {
            return Some(target);
        }
        if !self.graph.traced.contains(&id) {
            return self.graph.preserved_exits.contains(&id).then_some(id);
        }
        self.remaining = self.remaining.checked_sub(1)?;
        let block = self.analysis.blocks.get(&id)?;
        let retains_edges = self.graph.retained_edges.contains(&id);
        if retains_edges {
            // A recursive visit along a backedge must land on the original ID.
            self.destinations.insert(id, id);
        }
        let fixed = retains_edges || self.analysis.claim_blocks.contains(&id);
        let terminator = match &block.terminator {
            IrTerminator::Jump(target) => IrTerminator::Jump(self.target(*target)?),
            IrTerminator::Branch { cond, then_block, else_block } => {
                let then_block = self.target(*then_block)?;
                let else_block = self.target(*else_block)?;
                if !fixed && then_block == else_block {
                    IrTerminator::Jump(then_block)
                } else {
                    IrTerminator::Branch { cond: cond.clone(), then_block, else_block }
                }
            }
            _ => return None,
        };
        let instructions = self.instructions.remove(&id).unwrap_or_default();
        if (fixed && targets(&terminator) != targets(&block.terminator))
            || (self.analysis.claim_checks.contains(&id) && instructions.len() != block.instructions.len())
        {
            return None;
        }
        let target = if !fixed
            && !self.fixed_successors.contains(&id)
            && !self.analysis.borrow_anchors.contains(&id)
            && let IrTerminator::Jump(next) = terminator
        {
            if instructions.is_empty() {
                next
            } else {
                self.shared_default_block(id, next, &instructions).unwrap_or(id)
            }
        } else {
            id
        };
        if target == id {
            self.replacements.insert(id, IrBlock { id, instructions, terminator, runtime_error: None });
        }
        self.destinations.insert(id, target);
        Some(target)
    }

    fn shared_default_block(&mut self, id: BlockId, next: BlockId, instructions: &[IrInstruction]) -> Option<BlockId> {
        // Several bypass paths can use the same stores and continuation.
        let defaults = instructions
            .iter()
            .map(|step| match step {
                IrInstruction::Move { dest, src } if self.deferred_defaults.get(&dest.id) == Some(src) => Some(dest.id),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        Some(*self.fallback_blocks.entry((next, defaults)).or_insert(id))
    }
}
