//! Replay conditionally evaluated products after retaining their ordered
//! scalar initializers and captures.

use super::*;

mod captures;
mod evaluation;
use captures::Captures;
use evaluation::Evaluation;

struct Alternative<'a> {
    tests: Vec<(BlockId, bool)>,
    evaluation: Vec<BlockId>,
    value: KnownEnum<'a>,
}

struct Choice<'a> {
    entry: BlockId,
    alternatives: Vec<Alternative<'a>>,
}

struct Trace<'a, 'b> {
    analysis: &'b Analysis<'a>,
    layouts: &'a HashMap<String, IrEnumLayout>,
    ids: &'b mut FreshIds,
    discarded: &'b mut Discarded,
    blocks: HashSet<BlockId>,
    initializers: HashMap<BlockId, Vec<IrInstruction>>,
    preparation: HashSet<BlockId>,
    retained_edges: HashSet<BlockId>,
    preserved_exits: HashSet<BlockId>,
}

struct PreparationRegion {
    converging: Vec<BlockId>,
    exits: HashSet<BlockId>,
}

struct ProducerGraph<'a> {
    traced: &'a HashSet<BlockId>,
    retained_edges: &'a HashSet<BlockId>,
    preserved_exits: &'a HashSet<BlockId>,
}

pub(in crate::ir::enum_dispatch::shared::choice) fn plan<'a>(
    analysis: &Analysis<'a>,
    layouts: &'a HashMap<String, IrEnumLayout>,
    ids: &mut FreshIds,
    sites: &Sites<'a>,
    root: Site<'a>,
    matches: ChoiceMatches<'a>,
) -> Option<Rewrite> {
    let ChoiceMatches { heads, group, aliases, mut discarded } = matches;
    let mut trace = Trace {
        analysis,
        layouts,
        ids,
        discarded: &mut discarded,
        blocks: HashSet::new(),
        initializers: HashMap::new(),
        preparation: HashSet::new(),
        retained_edges: HashSet::new(),
        preserved_exits: HashSet::new(),
    };
    let Choice { entry, alternatives } = trace.choice(root.block, root.value, false)?;
    let blocks = trace.blocks;
    let retained_edges = trace.retained_edges;
    let preserved_exits = trace.preserved_exits;
    (!preserved_exits.contains(&root.block)).then_some(())?;
    let mut evaluation = Evaluation::new(trace.initializers, analysis, sites, &retained_edges)?;
    let mut producer = (*analysis.blocks[&entry]).clone();
    let retains_borrows = evaluation.preserves_borrows(analysis, &blocks, &producer)?;
    let region = walk_back(analysis, heads.iter().map(|(head, _)| head.block), Some(entry));
    let mut captures = EntryCaptures {
        analysis,
        sites,
        entry: analysis.blocks[&entry],
        region: &region,
        snapshots: HashMap::new(),
        dominated: HashMap::new(),
    };
    evaluation.prepare(&alternatives, &trace.preparation, &mut captures, &mut producer.instructions, ids)?;
    let mut captures = Captures::new(captures, &blocks);
    let mut conditions = Vec::new();
    let mut selectors = HashMap::new();
    let mut cases = Vec::new();
    for Alternative { tests, value, evaluation: executed } in alternatives {
        let mut predicate = HashMap::new();
        let mut reachable = true;
        for (test, selected) in tests {
            let condition = captures.condition(test, &mut evaluation, &mut producer.instructions, ids)?;
            if let IrOperand::Const(IrConst::Bool(value)) = condition {
                reachable &= value == selected;
                continue;
            }
            let id = *selectors.entry(condition.clone()).or_insert_with(|| {
                let id = conditions.len();
                conditions.push(condition);
                id
            });
            reachable &= predicate.insert(id, selected).is_none_or(|previous| previous == selected);
        }
        if !reachable {
            continue;
        }
        let value = value.map_leaves(
            &mut |field| match field {
                Field::AtConstructor(operand, block) => {
                    let operand = if let Some(slot) = evaluation.payload(operand, &executed)? {
                        IrOperand::Var(slot.clone())
                    } else {
                        captures.capture(*block, operand, &mut evaluation, &mut producer.instructions, ids)?
                    };
                    Some(Field::Scalar(operand))
                }
                _ => None,
            },
            &mut HashMap::new(),
        )?;
        cases.push((predicate, value));
    }

    let has_evaluation = retains_borrows || !evaluation.blocks.is_empty() || !retained_edges.is_empty() || !preserved_exits.is_empty();
    let join_snapshots = captures.join_snapshots;
    let mut rewrite = Rewrite::default();
    let mut changed = HashSet::new();
    let mut count = 0;
    let mut entry_routes_match = false;
    let anchors = blocks.iter().chain(&preserved_exits).copied().chain([root.block]).collect::<HashSet<_>>();
    for (head, binding) in heads {
        if changed.contains(&head.block) {
            continue;
        }
        let from_join = binding.block == root.block && binding.block == head.block && binding.value.id == root.value.id;
        if analysis.anchors_metadata(head.block) || !(from_join || precedes(analysis, binding, head, &mut captures.entry.dominated)) {
            return None;
        }
        let alternatives = cases.iter().enumerate().map(|(index, (_, value))| (index, value));
        let (mut route, selected) = route_match(analysis, layouts, head, alternatives, &anchors, &mut discarded)?;
        let predicates = cases.iter().enumerate().map(|(index, (tests, _))| (tests.clone(), selected[&index])).collect::<Vec<_>>();
        let mut replay_head = (*analysis.blocks[&head.block]).clone();
        replay_head.instructions.truncate(head.index);
        let replay = Replay::predicates(&conditions, &predicates)?;
        if head.block == root.block && !has_evaluation {
            entry_routes_match = true;
            changed.insert(head.block);
            let mut first = producer.clone();
            first.instructions.extend(replay_head.instructions);
            replay.emit(first, analysis, ids, &mut route)?;
        } else {
            replay.emit(replay_head, analysis, ids, &mut route)?;
        }
        rewrite.merge(route, &mut changed)?;
        count += 1;
    }
    if count < 2 || !discarded.confined_to_region(analysis) || !anchors.is_disjoint(&rewrite.remove_blocks) {
        return None;
    }
    if rewrite.replacements.keys().any(|id| blocks.contains(id) && *id != entry) {
        return None;
    }
    if has_evaluation {
        if !join_snapshots.is_empty() {
            let join = rewrite.replacements.entry(root.block).or_insert_with(|| (*analysis.blocks[&root.block]).clone());
            join.instructions.splice(..0, join_snapshots);
        }
        let retains_exit_storage = preserved_exits.iter().any(|id| {
            analysis.borrow_anchors.contains(id)
                || analysis.blocks[id]
                    .instructions
                    .iter()
                    .any(|step| matches!(step, IrInstruction::AllocatedValue(_) | IrInstruction::Call { .. }))
        });
        rewrite.compact_replayed_locals |= evaluation.retains_typed_locals || retains_borrows || retains_exit_storage;
        let graph = ProducerGraph { traced: &blocks, retained_edges: &retained_edges, preserved_exits: &preserved_exits };
        evaluation.defer_defaults(analysis, &graph, sites, &mut producer, root.block);
        evaluation.install(analysis, graph, producer, root.block, &mut rewrite)?;
    } else {
        if entry_routes_match {
            rewrite.remove_blocks.insert(root.block);
        } else {
            producer.terminator = IrTerminator::Jump(root.block);
            rewrite.replacements.insert(entry, producer);
        }
        rewrite.remove_blocks.extend(blocks.into_iter().filter(|&id| id != entry));
    }
    rewrite.remove_locals.extend(evaluation.renamed);
    for &(copy, _) in group.iter().skip(1) {
        if !rewrite.remove_blocks.contains(&copy.block) {
            rewrite.replacements.entry(copy.block).or_insert_with(|| (*analysis.blocks[&copy.block]).clone());
        }
    }
    for block in rewrite.replacements.values_mut() {
        remove_copies(&mut block.instructions, &aliases);
    }
    fold_scalar_joins(analysis, &mut rewrite);
    if !preserved_exits.is_disjoint(&rewrite.remove_blocks) || rewrite.replacements.keys().any(|id| preserved_exits.contains(id)) {
        return None;
    }
    rewrite.remove_locals.extend(discarded.writes.into_keys());
    Some(rewrite)
}

struct EntryCaptures<'a, 'b> {
    analysis: &'b Analysis<'a>,
    sites: &'b Sites<'a>,
    entry: &'a IrBlock,
    region: &'b HashSet<BlockId>,
    snapshots: HashMap<usize, IrVar>,
    dominated: HashMap<BlockId, HashSet<BlockId>>,
}

impl EntryCaptures<'_, '_> {
    fn available(&mut self, operand: &IrOperand) -> bool {
        let IrOperand::Var(var) = operand else { return true };
        if self.analysis.parameters.contains(&var.id) {
            return true;
        }
        let before = Site { block: self.entry.id, index: self.entry.instructions.len(), value: var };
        self.sites.writes.get(&var.id).is_some_and(|writes| {
            writes
                .iter()
                .any(|&(block, index)| precedes(self.analysis, Site { block, index, value: var }, before, &mut self.dominated))
        })
    }

    fn capture(&mut self, operand: &mut IrOperand, instructions: &mut Vec<IrInstruction>, ids: &mut FreshIds) -> Option<()> {
        // Replay can read this operand on a path which skipped its original
        // test. It must already be initialized when constructor evaluation starts.
        self.available(operand).then_some(())?;
        capture(operand, self.sites, self.region, &mut self.snapshots, instructions, ids)
    }
}

impl<'a> Trace<'a, '_> {
    fn choice(&mut self, join: BlockId, joined: &IrVar, nested: bool) -> Option<Choice<'a>> {
        let mut trace = ConstructorTrace {
            analysis: self.analysis,
            layouts: self.layouts,
            visited: HashSet::new(),
            intermediate: HashSet::new(),
            product: ProductRewrite::new(self.ids),
        };
        let paths = trace.trace_constructors(join, joined, self.discarded, true)?;
        if trace.visited.into_iter().any(|id| !self.add(id)) {
            return None;
        }
        let mut leaves = Vec::new();
        let mut has_inputs = false;
        for path in paths {
            let mut evaluated = Vec::new();
            if !path.prefix.is_empty() {
                self.initializers.insert(path.exit, path.prefix);
                evaluated.push(path.exit);
            }
            let mut entry = path.exit;
            let mut fields = Vec::new();
            // Each field finishes where the following field begins.
            for (id, input) in path.value.collect_inputs().into_iter().rev() {
                let child = self.choice(entry, input, true)?;
                entry = child.entry;
                fields.push((id, child.alternatives));
                has_inputs = true;
            }
            fields.reverse();
            let value = path.value.map_leaves(
                &mut |field| {
                    Some(match field {
                        Field::Scalar(operand) => Field::AtConstructor(operand.clone(), path.exit),
                        _ => field.clone(),
                    })
                },
                &mut HashMap::new(),
            )?;
            leaves.push((entry, value, fields, evaluated));
        }
        if !nested && !has_inputs {
            return None;
        }
        let entries = self.preparation_entries(leaves.iter().map(|leaf| leaf.0), join)?;
        for leaf in &mut leaves {
            leaf.0 = entries[&leaf.0];
        }
        let tree = Tree::find(self.analysis, leaves.iter().map(|leaf| leaf.0), join, true)?;
        for branch in tree.branches() {
            if !self.add(branch.id) {
                return None;
            }
            if (nested || branch.id != tree.entry) && !branch.instructions.is_empty() {
                self.initializers.insert(branch.id, branch.instructions.clone());
            }
        }
        let rank = tree.blocks().enumerate().map(|(index, id)| (id, index)).collect::<HashMap<_, _>>();
        leaves.sort_by_key(|leaf| rank[&leaf.0]);
        let mut alternatives = Vec::new();
        for (leaf, value, fields, mut evaluated) in leaves {
            let mut tests = tree.leaf_branches(leaf).collect::<Vec<_>>();
            tests.reverse();
            evaluated.extend(tests.iter().map(|&(block, _)| block).filter(|id| self.initializers.contains_key(id)));
            let mut bound = vec![(tests, HashMap::new(), evaluated)];
            for (id, choices) in fields {
                if alternatives.len() + bound.len().checked_mul(choices.len())? > products::MAX_DUPLICATED_STEPS {
                    return None;
                }
                let mut next = Vec::new();
                for (prefix, fields, evaluated) in bound {
                    for child in &choices {
                        let mut tests = prefix.clone();
                        tests.extend(child.tests.iter().cloned());
                        let mut fields = fields.clone();
                        fields.insert(id, Rc::new(child.value.clone()));
                        let mut evaluated = evaluated.clone();
                        evaluated.extend(&child.evaluation);
                        next.push((tests, fields, evaluated));
                    }
                }
                bound = next;
            }
            for (tests, bindings, evaluation) in bound {
                alternatives.push(Alternative { tests, evaluation, value: value.bind_inputs(&bindings)? });
            }
            if alternatives.len() > products::MAX_DUPLICATED_STEPS {
                return None;
            }
        }
        Some(Choice { entry: tree.entry, alternatives })
    }

    fn preparation_entries(&mut self, leaves: impl Iterator<Item = BlockId>, join: BlockId) -> Option<HashMap<BlockId, BlockId>> {
        let mut pending = leaves.collect::<Vec<_>>();
        let mut labels = pending.iter().map(|&leaf| (leaf, leaf)).collect::<HashMap<_, _>>();
        if labels.len() != pending.len() {
            return None;
        }
        let mut new_blocks = Vec::new();
        let mut frontier = HashMap::new();
        loop {
            while let Some(child) = pending.pop() {
                let label = labels[&child];
                for &id in self.analysis.predecessors(child) {
                    if labels.contains_key(&id) {
                        continue;
                    }
                    let Some(block) = self.preparation_block(id, join) else { continue };
                    let successors = targets(&block.terminator).into_iter().flatten();
                    if successors.clone().any(|next| match labels.get(&next) {
                        Some(&destination) => destination != label,
                        None => !self.preserves_exit(next, join),
                    }) {
                        frontier.insert(id, label);
                        continue;
                    }
                    if self.blocks.len() + new_blocks.len() >= products::MAX_DUPLICATED_STEPS {
                        return None;
                    }
                    self.preserved_exits.extend(successors.filter(|next| !labels.contains_key(next)));
                    labels.insert(id, label);
                    frontier.remove(&id);
                    new_blocks.push(id);
                    pending.push(id);
                }
            }
            // Backedges and paths that leave the choice can keep their
            // predecessors unlabelled. Classify the reachable graph together.
            let room = products::MAX_DUPLICATED_STEPS - self.blocks.len() - new_blocks.len();
            let mut candidates = frontier.iter().map(|(&id, &label)| (id, label)).collect::<Vec<_>>();
            candidates.sort_by_key(|&(id, _)| self.analysis.layout_order[&id]);
            let Some((label, region)) = candidates
                .into_iter()
                .find_map(|(id, label)| self.preparation_region(id, label, join, &labels, room).map(|region| (label, region)))
            else {
                break;
            };
            self.preserved_exits.extend(region.exits);
            for id in region.converging {
                labels.insert(id, label);
                frontier.remove(&id);
                new_blocks.push(id);
                pending.push(id);
                self.retained_edges.insert(id);
            }
        }
        let mut entries = HashMap::new();
        for (&id, &label) in &labels {
            let predecessors = self.analysis.predecessors(id);
            if (predecessors.is_empty() || predecessors.iter().any(|parent| labels.get(parent) != Some(&label)))
                && entries.insert(label, id).is_some()
            {
                return None;
            }
        }
        if labels.values().any(|label| !entries.contains_key(label)) {
            return None;
        }
        for id in new_blocks {
            self.add(id).then_some(())?;
            self.preparation.insert(id);
            let instructions = &self.analysis.blocks[&id].instructions;
            if !instructions.is_empty() {
                self.initializers.insert(id, instructions.clone());
            }
        }
        Some(entries)
    }

    fn preparation_block(&self, id: BlockId, join: BlockId) -> Option<&IrBlock> {
        let block = *self.analysis.blocks.get(&id)?;
        (id != join
            && !self.blocks.contains(&id)
            && !self.preserved_exits.contains(&id)
            && !self.analysis.lifecycle_blocks.contains(&id)
            && block.runtime_error.is_none())
        .then_some(block)
    }

    fn preserves_exit(&self, id: BlockId, join: BlockId) -> bool {
        self.preserved_exits.contains(&id)
            || (id != join
                && !self.blocks.contains(&id)
                && self.analysis.blocks.get(&id).is_some_and(|block| matches!(block.terminator, IrTerminator::Return(_))))
    }

    fn preparation_region(
        &self,
        start: BlockId,
        label: BlockId,
        join: BlockId,
        labels: &HashMap<BlockId, BlockId>,
        room: usize,
    ) -> Option<PreparationRegion> {
        let mut region = HashSet::new();
        let mut exits = Vec::new();
        let mut pending = vec![start];
        while let Some(id) = pending.pop() {
            if let Some(&destination) = labels.get(&id) {
                (destination == label).then_some(())?;
                exits.push(id);
            } else if !self.preserved_exits.contains(&id) && region.insert(id) {
                (region.len() <= room && id != join && !self.blocks.contains(&id)).then_some(())?;
                let block = self.analysis.blocks.get(&id)?;
                pending.extend(targets(&block.terminator).into_iter().flatten());
            }
        }
        // Only the blocks that can reach this constructor participate in
        // preparation. The rest form a closed subgraph that stays untouched,
        // including successful returns, checked errors and non-returning loops.
        let mut converging = Vec::new();
        while let Some(id) = exits.pop() {
            for &parent in self.analysis.predecessors(id) {
                if region.remove(&parent) {
                    self.preparation_block(parent, join)?;
                    converging.push(parent);
                    exits.push(parent);
                }
            }
        }
        (!converging.is_empty()).then_some(PreparationRegion { converging, exits: region })
    }

    fn add(&mut self, block: BlockId) -> bool {
        self.blocks.len() < products::MAX_DUPLICATED_STEPS && !self.preserved_exits.contains(&block) && self.blocks.insert(block)
    }
}
