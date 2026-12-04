//! Replay conditionally evaluated products when their constructor regions
//! contain only decisions and readable scalar captures.

use super::*;

struct Alternative<'a> {
    tests: Vec<(IrOperand, bool)>,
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
    let mut trace = Trace { analysis, layouts, ids, discarded: &mut discarded, blocks: HashSet::new() };
    let Choice { entry, alternatives } = trace.choice(root.block, root.value, false)?;
    let blocks = trace.blocks;
    let mut producer = (*analysis.blocks[&entry]).clone();
    let region = walk_back(analysis, heads.iter().map(|(head, _)| head.block), Some(entry));
    let mut snapshots = HashMap::new();
    let mut dominated = HashMap::new();
    let mut conditions = Vec::new();
    let mut selectors = HashMap::new();
    let mut cases = Vec::new();
    for Alternative { tests, value } in alternatives {
        let mut capture_at_entry = |operand: &mut IrOperand| {
            if let IrOperand::Var(var) = operand {
                let writes = sites.writes.get(&var.id).map_or(&[][..], Vec::as_slice);
                let before = Site { block: entry, index: analysis.blocks[&entry].instructions.len(), value: var };
                // A reordered test can execute on a path which skipped the
                // original test, so its input must be available at entry.
                if !analysis.parameters.contains(&var.id)
                    && !writes
                        .iter()
                        .any(|&(block, index)| precedes(analysis, Site { block, index, value: var }, before, &mut dominated))
                {
                    return None;
                }
            }
            capture(operand, sites, &region, &mut snapshots, &mut producer.instructions, ids)
        };
        let mut predicate = HashMap::new();
        let mut reachable = true;
        for (mut condition, selected) in tests {
            if let IrOperand::Const(IrConst::Bool(value)) = condition {
                reachable &= value == selected;
                continue;
            }
            capture_at_entry(&mut condition)?;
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
                Field::Scalar(operand) => {
                    let mut operand = operand.clone();
                    capture_at_entry(&mut operand)?;
                    Some(Field::Scalar(operand))
                }
                _ => None,
            },
            &mut HashMap::new(),
        )?;
        cases.push((predicate, value));
    }

    let mut rewrite = Rewrite::default();
    let mut changed = HashSet::new();
    let mut count = 0;
    let mut entry_routes_match = false;
    let anchors = blocks.iter().copied().chain([root.block]).collect::<HashSet<_>>();
    for (head, binding) in heads {
        if changed.contains(&head.block) {
            continue;
        }
        let from_join = binding.block == root.block && binding.block == head.block && binding.value.id == root.value.id;
        if analysis.anchors_metadata(head.block) || !(from_join || precedes(analysis, binding, head, &mut dominated)) {
            return None;
        }
        let alternatives = cases.iter().enumerate().map(|(index, (_, value))| (index, value));
        let (mut route, selected) = route_match(analysis, layouts, head, alternatives, &anchors, &mut discarded)?;
        let predicates = cases.iter().enumerate().map(|(index, (tests, _))| (tests.clone(), selected[&index])).collect::<Vec<_>>();
        let mut replay_head = (*analysis.blocks[&head.block]).clone();
        replay_head.instructions.truncate(head.index);
        let replay = Replay::predicates(&conditions, &predicates)?;
        if head.block == root.block {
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
    if rewrite.replacements.keys().any(|id| anchors.contains(id) && *id != entry) {
        return None;
    }
    if entry_routes_match {
        rewrite.remove_blocks.insert(root.block);
    } else {
        producer.terminator = IrTerminator::Jump(root.block);
        rewrite.replacements.insert(entry, producer);
    }
    rewrite.remove_blocks.extend(blocks.into_iter().filter(|&id| id != entry));
    for &(copy, _) in group.iter().skip(1) {
        if !rewrite.remove_blocks.contains(&copy.block) {
            rewrite.replacements.entry(copy.block).or_insert_with(|| (*analysis.blocks[&copy.block]).clone());
        }
    }
    for block in rewrite.replacements.values_mut() {
        remove_copies(&mut block.instructions, &aliases);
    }
    fold_scalar_joins(analysis, &mut rewrite);
    rewrite.remove_locals.extend(discarded.writes.into_keys());
    Some(rewrite)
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
            if !path.prefix.is_empty() {
                return None;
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
            leaves.push((entry, path.value, fields));
        }
        if !nested && !has_inputs {
            return None;
        }
        let tree = Tree::find(self.analysis, leaves.iter().map(|leaf| leaf.0), join)?;
        for branch in tree.branches() {
            if !self.add(branch.id) || ((nested || branch.id != tree.entry) && !branch.instructions.is_empty()) {
                return None;
            }
        }
        let conditions = tree
            .branches()
            .map(|branch| match &branch.terminator {
                IrTerminator::Branch { cond, .. } => (branch.id, cond.clone()),
                _ => unreachable!("choice tree branches"),
            })
            .collect();
        let rank = tree.blocks().enumerate().map(|(index, id)| (id, index)).collect::<HashMap<_, _>>();
        leaves.sort_by_key(|leaf| rank[&leaf.0]);
        let mut alternatives = Vec::new();
        for (leaf, value, fields) in leaves {
            let tests = tree.leaf_tests(leaf, &conditions).map(|(test, selected)| (test.clone(), selected)).collect::<Vec<_>>();
            let mut bound = vec![(tests.into_iter().rev().collect::<Vec<_>>(), HashMap::new())];
            for (id, choices) in fields {
                if alternatives.len() + bound.len().checked_mul(choices.len())? > products::MAX_DUPLICATED_STEPS {
                    return None;
                }
                let mut next = Vec::new();
                for (prefix, fields) in bound {
                    for child in &choices {
                        let mut tests = prefix.clone();
                        tests.extend(child.tests.iter().cloned());
                        let mut fields = fields.clone();
                        fields.insert(id, Rc::new(child.value.clone()));
                        next.push((tests, fields));
                    }
                }
                bound = next;
            }
            for (tests, bindings) in bound {
                alternatives.push(Alternative { tests, value: value.bind_inputs(&bindings)? });
            }
            if alternatives.len() > products::MAX_DUPLICATED_STEPS {
                return None;
            }
        }
        Some(Choice { entry: tree.entry, alternatives })
    }

    fn add(&mut self, block: BlockId) -> bool {
        self.blocks.len() < products::MAX_DUPLICATED_STEPS && self.blocks.insert(block)
    }
}
