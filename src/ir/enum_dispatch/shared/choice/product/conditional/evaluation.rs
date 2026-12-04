//! Retain initializers and collection lifetimes on the original producer graph.

use super::*;

struct Capture {
    definitions: Vec<(BlockId, usize)>,
    fallback: IrOperand,
    slot: IrVar,
}

pub(super) struct Evaluation {
    pub(super) blocks: HashMap<BlockId, Vec<IrInstruction>>,
    pub(super) renamed: HashSet<usize>,
    pub(super) retains_collections: bool,
    captures: Vec<Capture>,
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
        let retains_collections = !collection_types.is_empty();
        let mut modified = HashSet::new();
        for (&id, block) in &blocks {
            for instruction in block {
                match instruction {
                    IrInstruction::AllocatedValue(op) if op.dest.as_ref().is_none_or(|dest| !scalar(&dest.ty)) => continue,
                    IrInstruction::Move { dest, src: IrOperand::Var(source) }
                        if dest.ty == source.ty
                            && matches!(&dest.ty, IrType::Named(name) if collection_types.contains(name.as_str())) =>
                    {
                        continue;
                    }
                    _ => {}
                }
                let (dest, _) = scalar_result(instruction)?;
                if !scalar(&dest.ty) || sites.address_taken.contains(&dest.id) {
                    return None;
                }
                if retained_edges.contains(&id) || analysis.writes.get(&dest.id) != Some(&1) || analysis.parameters.contains(&dest.id)
                {
                    modified.insert(dest.id);
                }
            }
        }
        Some(Self { blocks, renamed: HashSet::new(), retains_collections, captures: Vec::new(), modified })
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
        for alternative in alternatives {
            alternative.value.map_leaves(
                &mut |field| {
                    if let Field::AtConstructor(IrOperand::Var(source), _) = field
                        && !self.modified.contains(&source.id)
                    {
                        payloads.insert(source.id);
                    }
                    Some(field.clone())
                },
                &mut HashMap::new(),
            )?;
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
                let Some((source, preferred)) = scalar_result(instruction) else { continue };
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
                let fallback = match candidate {
                    Some(value) => value,
                    None => IrOperand::Const(zero(&source.ty)?),
                };
                let slot = reserve(&mut self.captures, block, source, fallback, alternatives, prefix, ids)?;
                transport.push(IrInstruction::Move { dest: slot, src: IrOperand::Var(source.clone()) });
            }
            for move_result in transport {
                instructions.push(move_result);
                if !entry.analysis.borrow_anchors.contains(&block) && !entry.analysis.claim_blocks.contains(&block) {
                    forward_arm_result(entry.analysis, instructions, &mut self.renamed);
                }
            }
        }
        Some(())
    }

    pub(super) fn payload(&self, operand: &IrOperand, evaluated: &[BlockId]) -> Option<Option<&IrVar>> {
        if let IrOperand::Var(source) = operand {
            for capture in &self.captures {
                if let Some(&(definition, _)) = capture.definitions.iter().find(|&&(_, id)| id == source.id) {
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

    pub(super) fn install(
        &mut self,
        analysis: &Analysis<'_>,
        traced: &HashSet<BlockId>,
        retained_edges: &HashSet<BlockId>,
        entry: IrBlock,
        join: BlockId,
        rewrite: &mut Rewrite,
    ) -> Option<()> {
        // Retained claims and cyclic regions keep their direct edges, even
        // when a successor is an empty jump.
        let fixed_successors = analysis
            .claim_blocks
            .intersection(traced)
            .chain(retained_edges)
            .flat_map(|id| targets(&analysis.blocks[id].terminator).into_iter().flatten())
            .collect();
        let mut producer = Producer {
            analysis,
            traced,
            retained_edges,
            fixed_successors,
            join,
            instructions: &mut self.blocks,
            remaining: traced.len(),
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

fn reserve(
    captures: &mut Vec<Capture>,
    block: BlockId,
    source: &IrVar,
    fallback: IrOperand,
    alternatives: &[Alternative<'_>],
    prefix: &mut Vec<IrInstruction>,
    ids: &mut FreshIds,
) -> Option<IrVar> {
    // Exclusive definitions may use one slot. Definitions that can execute
    // together keep distinct slots, even when they start with the same value.
    if let Some(capture) = captures.iter_mut().find(|capture| {
        capture.fallback == fallback
            && capture.slot.ty == source.ty
            && !alternatives.iter().any(|case| case.evaluation.contains(&block) && capture.was_written(&case.evaluation))
    }) {
        capture.definitions.push((block, source.id));
        return Some(capture.slot.clone());
    }

    let slot = IrVar { id: ids.local()?, name: "enum_capture".to_owned(), ty: source.ty.clone() };
    prefix.push(IrInstruction::Move { dest: slot.clone(), src: fallback.clone() });
    captures.push(Capture { definitions: vec![(block, source.id)], fallback, slot: slot.clone() });
    Some(slot)
}

impl Capture {
    fn was_written(&self, evaluated: &[BlockId]) -> bool {
        self.definitions.iter().any(|(block, _)| evaluated.contains(block))
    }
}

fn scalar_result(instruction: &IrInstruction) -> Option<(&IrVar, Option<&IrOperand>)> {
    match instruction {
        IrInstruction::AllocatedValue(op) => op.dest.as_ref().filter(|dest| scalar(&dest.ty)).map(|dest| (dest, None)),
        IrInstruction::LoadConst { dest, .. } => Some((dest, None)),
        IrInstruction::Binary { dest, left, .. } => Some((dest, Some(left))),
        IrInstruction::Move { dest, src } | IrInstruction::Unary { dest, op: UnaryOp::Neg | UnaryOp::Not, operand: src } => {
            Some((dest, Some(src)))
        }
        _ => None,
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
    traced: &'b HashSet<BlockId>,
    retained_edges: &'b HashSet<BlockId>,
    fixed_successors: HashSet<BlockId>,
    join: BlockId,
    instructions: &'b mut HashMap<BlockId, Vec<IrInstruction>>,
    remaining: usize,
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
        if !self.traced.contains(&id) {
            return standalone_failure(self.analysis, id).then_some(id);
        }
        self.remaining = self.remaining.checked_sub(1)?;
        let block = self.analysis.blocks.get(&id)?;
        let retains_edges = self.retained_edges.contains(&id);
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
        let target = if instructions.is_empty()
            && !fixed
            && !self.fixed_successors.contains(&id)
            && !self.analysis.borrow_anchors.contains(&id)
            && let IrTerminator::Jump(target) = terminator
        {
            target
        } else {
            self.replacements.insert(id, IrBlock { id, instructions, terminator, runtime_error: None });
            id
        };
        self.destinations.insert(id, target);
        Some(target)
    }
}
