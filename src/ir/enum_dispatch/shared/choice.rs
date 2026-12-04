//! Preserve a local choice and its scalar captures across all matches.

use super::*;

pub(super) mod product;
mod tree;
use tree::Tree;

pub(super) fn plan<'a>(
    analysis: &Analysis<'a>,
    layouts: &'a HashMap<String, IrEnumLayout>,
    ids: &mut FreshIds,
    sites: &Sites<'a>,
    root: Site<'a>,
) -> Option<Rewrite> {
    let join = *analysis.blocks.get(&root.block)?;
    if analysis.pinned(join.id) || join.runtime_error.is_some() || analysis.predecessors(join.id).len() < 2 {
        return None;
    }
    let group = follow_copies(sites, root);
    let heads = match_sites(sites, &group);
    if heads.len() < 2
        || (group.len() > 1 && walk_back(analysis, analysis.predecessors(root.block).iter().copied(), None).contains(&root.block))
    {
        return None;
    }
    let mut discarded = Discarded::default();
    let mut dominated = HashMap::new();
    let mut available = |before: Site<'a>, after: Site<'a>| {
        // Both a direct and a forwarded leaf define the joined binding
        // before the first instruction in the join block.
        (before.value.id == root.value.id && before.block == after.block) || precedes(analysis, before, after, &mut dominated)
    };
    let mut aliases = HashSet::new();
    for &(copy, source) in &group {
        if let Some(source) = source {
            if analysis.anchors_metadata(copy.block) || !available(source, copy) {
                return None;
            }
            aliases.insert(copy.value.id);
            discarded.instruction(&analysis.blocks[&copy.block].instructions[copy.index], true);
        }
    }
    let before_constructors = discarded.clone();
    let mut trace = ConstructorTrace {
        analysis,
        layouts,
        visited: HashSet::new(),
        intermediate: HashSet::new(),
        product: ProductRewrite::new(ids),
    };
    let simple = trace.trace(root.block, root.value, &mut discarded).and_then(|paths| {
        if !trace.product.branches.is_empty() || paths.len() + trace.intermediate.len() != trace.visited.len() {
            return None;
        }
        let tree = Tree::find(analysis, paths.iter().map(|path| path.exit), join.id, false)?;
        Some((paths, tree))
    });
    let Some((mut paths, tree)) = simple else {
        let matches = ChoiceMatches { group, heads, aliases, discarded: before_constructors };
        return product::conditional::plan(analysis, layouts, ids, sites, root, matches);
    };
    let forwards = trace.intermediate;
    let rank = tree.blocks().enumerate().map(|(index, id)| (id, index)).collect::<HashMap<_, _>>();
    if forwards.iter().any(|id| rank.contains_key(id)) {
        return None;
    }
    paths.sort_by_key(|path| rank[&path.exit]);
    let region = walk_back(analysis, heads.iter().map(|(head, _)| head.block), Some(tree.entry));
    let mut decisions = prepare_decisions(&tree, analysis, sites, &region, &mut paths, ids)?;
    let Decisions { conditions, ref mut branches, ref mut entry_captures, .. } = decisions;
    promote_payloads(&mut paths, sites, &region, entry_captures, &mut branches.first_mut()?.instructions, ids, &tree)?;
    let anchors = tree.blocks().chain(forwards.iter().copied()).chain([root.block]).collect::<HashSet<_>>();
    let mut rewrite = Rewrite::default();
    let mut changed = HashSet::new();
    let mut count = 0;
    let mut first_arms = None;
    for (head, binding) in heads {
        if changed.contains(&head.block) {
            continue;
        }
        if analysis.anchors_metadata(head.block) || !available(binding, head) {
            return None;
        }
        let alternatives = paths.iter().map(|path| (path.exit, &path.value));
        let (mut route, destinations) = route_match(analysis, layouts, head, alternatives, &anchors, &mut discarded)?;
        let block = analysis.blocks[&head.block];
        let prefix = &block.instructions[..head.index];
        if head.block == root.block
            && prefix.iter().all(|step| matches!(step, IrInstruction::Move { dest, .. } if aliases.contains(&dest.id)))
        {
            first_arms = Some(destinations);
            changed.insert(head.block);
        } else {
            let replay =
                IrBlock { id: head.block, instructions: prefix.to_vec(), terminator: block.terminator.clone(), runtime_error: None };
            tree.replay(replay, &destinations, &conditions, ids, &mut route)?;
        }
        rewrite.merge(route, &mut changed)?;
        count += 1;
    }
    if count < 2 || !discarded.confined_to_region(analysis) || !rewrite.remove_blocks.is_disjoint(&anchors) {
        return None;
    }
    install_choice(&tree, join, decisions.branches, paths, first_arms, &mut rewrite)?;
    rewrite.remove_blocks.extend(forwards);
    for &(copy, _) in group.iter().skip(1) {
        if !rewrite.remove_blocks.contains(&copy.block) {
            rewrite.replacements.entry(copy.block).or_insert_with(|| (*analysis.blocks[&copy.block]).clone());
        }
    }
    for block in rewrite.replacements.values_mut() {
        remove_copies(&mut block.instructions, &aliases);
    }
    fold_scalar_joins(analysis, &mut rewrite);
    rewrite.remove_locals.extend(decisions.removed);
    rewrite.remove_locals.extend(discarded.writes.into_keys());
    Some(rewrite)
}

struct ChoiceMatches<'a> {
    group: Vec<(Site<'a>, Option<Site<'a>>)>,
    heads: Vec<(Site<'a>, Site<'a>)>,
    aliases: HashSet<usize>,
    discarded: Discarded,
}

struct Decisions {
    branches: Vec<IrBlock>,
    conditions: HashMap<BlockId, IrOperand>,
    entry_captures: HashMap<usize, IrVar>,
    removed: HashSet<usize>,
}

fn prepare_decisions(
    tree: &Tree<'_>,
    analysis: &Analysis<'_>,
    sites: &Sites<'_>,
    region: &HashSet<BlockId>,
    paths: &mut [ConstructorPath<'_>],
    ids: &mut FreshIds,
) -> Option<Decisions> {
    let mut originals = tree.branches();
    let mut entry = originals.next()?.clone();
    let IrTerminator::Branch { cond, .. } = &mut entry.terminator else { return None };
    let mut entry_captures = HashMap::new();
    capture(cond, sites, region, &mut entry_captures, &mut entry.instructions, ids)?;
    let mut conditions = HashMap::from([(entry.id, cond.clone())]);
    let mut branches = Vec::new();
    let mut defaults = HashMap::<BlockId, Vec<IrInstruction>>::new();
    let mut removed = HashSet::new();
    let inside = tree.blocks().filter(|&id| id != entry.id).collect::<HashSet<_>>();
    for original in originals {
        let mut branch = original.clone();
        let IrTerminator::Branch { cond, .. } = &mut branch.terminator else { return None };
        if may_change(sites, region, cond)
            && let IrOperand::Var(source) = cond
        {
            if !sites.address_taken.contains(&source.id) && !written_in(sites, source, |id| inside.contains(&id)) {
                // No work between the entry and this test can change the
                // operand, so an entry snapshot can serve other tests too.
                products::snapshot(source, &mut entry_captures, &mut entry.instructions, ids)?;
            } else {
                products::snapshot(source, &mut HashMap::new(), &mut branch.instructions, ids)?;
                forward_arm_result(analysis, &mut branch.instructions, &mut removed);
                // Later matches enter this test only if the original tree
                // visited it. Define its slot on the bypassing edges too so
                // the merged typed CFG has a definition on every path.
                for id in tree.outside_roots(branch.id) {
                    defaults
                        .entry(id)
                        .or_default()
                        .push(IrInstruction::Move { dest: source.clone(), src: IrOperand::Const(IrConst::Bool(false)) });
                }
            }
        }
        conditions.insert(branch.id, cond.clone());
        branches.push(branch);
    }
    for branch in &mut branches {
        if let Some(prefix) = defaults.remove(&branch.id) {
            branch.instructions.extend(prefix);
        }
    }
    for path in paths {
        if let Some(prefix) = defaults.remove(&path.exit) {
            path.prefix.extend(prefix);
        }
    }
    if !defaults.is_empty() {
        return None;
    }
    branches.insert(0, entry);
    Some(Decisions { branches, conditions, entry_captures, removed })
}

fn written_in(sites: &Sites<'_>, source: &IrVar, contains: impl Fn(BlockId) -> bool) -> bool {
    sites.writes.get(&source.id).is_some_and(|writes| writes.iter().any(|&(block, _)| contains(block)))
}

fn may_change(sites: &Sites<'_>, region: &HashSet<BlockId>, operand: &IrOperand) -> bool {
    matches!(operand, IrOperand::Var(source)
        if sites.address_taken.contains(&source.id) || written_in(sites, source, |block| region.contains(&block)))
}

fn capture(
    value: &mut IrOperand,
    sites: &Sites<'_>,
    region: &HashSet<BlockId>,
    captured: &mut HashMap<usize, IrVar>,
    prefix: &mut Vec<IrInstruction>,
    ids: &mut FreshIds,
) -> Option<()> {
    if may_change(sites, region, value)
        && let IrOperand::Var(source) = value
    {
        products::snapshot(source, captured, prefix, ids)?;
    }
    Some(())
}

fn promote_payloads(
    paths: &mut [ConstructorPath<'_>],
    sites: &Sites<'_>,
    region: &HashSet<BlockId>,
    captured: &mut HashMap<usize, IrVar>,
    prefix: &mut Vec<IrInstruction>,
    ids: &mut FreshIds,
    tree: &Tree<'_>,
) -> Option<()> {
    let alternatives = tree.blocks().filter(|&id| id != tree.entry).collect::<HashSet<_>>();
    let has_initializers =
        paths.iter().any(|path| !path.prefix.is_empty()) || tree.branches().skip(1).any(|branch| !branch.instructions.is_empty());
    let path_count = paths.len();
    let fields = paths.iter().map(|path| path.value.fields.len()).max()?;
    for index in 0..fields {
        let mut entries = Vec::new();
        let mut per_variant = HashMap::new();
        let mut forward_directly = true;
        for path in paths.iter_mut() {
            match path.value.fields.get_mut(index) {
                Some(Field::Scalar(operand)) => {
                    let variant = path.value.variant.tag;
                    let previous = per_variant.entry(variant).or_insert_with(|| operand.clone());
                    forward_directly &= !may_change(sites, region, operand) && *previous == *operand;
                    entries.push((operand, &mut path.prefix));
                }
                Some(_) => return None,
                None => continue,
            }
        }
        if forward_directly {
            continue;
        }
        if entries.len() != path_count {
            return None;
        }
        let mut value = entries.first()?.0.clone();
        if entries.iter().any(|(operand, _)| operand.ty() != value.ty()) {
            return None;
        }
        let shared = entries.iter().all(|(operand, _)| **operand == value)
            && !matches!(&value, IrOperand::Var(source) if written_in(sites, source, |block| alternatives.contains(&block))
                || (has_initializers && sites.address_taken.contains(&source.id)));
        if shared {
            capture(&mut value, sites, region, captured, prefix, ids)?;
        } else {
            // Share one scalar storage location across all edges while
            // evaluating each initializer at its original point.
            let slot = IrVar { id: ids.local()?, name: "enum_payload".to_owned(), ty: value.ty() };
            for (operand, prefix) in &mut entries {
                prefix.push(IrInstruction::Move { dest: slot.clone(), src: (**operand).clone() });
            }
            value = IrOperand::Var(slot);
        }
        for (operand, _) in entries {
            *operand = value.clone();
        }
    }
    Some(())
}

fn route_match<'a, 'v, K: Copy + Eq + std::hash::Hash>(
    analysis: &Analysis<'a>,
    layouts: &HashMap<String, IrEnumLayout>,
    site: Site<'a>,
    alternatives: impl IntoIterator<Item = (K, &'v KnownEnum<'a>)>,
    anchors: &HashSet<BlockId>,
    discarded: &mut Discarded,
) -> Option<(Rewrite, HashMap<K, BlockId>)>
where
    'a: 'v,
{
    let head = analysis.blocks[&site.block];
    let dispatch =
        Dispatch { head, checks: &head.instructions[site.index..], root: site.value, retains_head: true, allow_unselected: true };
    let mut rewrite = Rewrite::default();
    let arms = dispatch.inspect(analysis, &mut rewrite.remove_blocks, discarded)?;
    let mut ordered = Vec::new();
    let mut projections = HashMap::new();
    let mut selected = Vec::new();
    for (key, value) in alternatives {
        let arm = selected_arm(&arms, site.value, value, layouts)?;
        if anchors.contains(&arm) {
            return None;
        }
        let original = analysis.blocks[&arm];
        if original.runtime_error.is_some() {
            return None;
        }
        let fields = projected_payloads(original, site.value, value, layouts)?;
        match projections.entry(arm) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                ordered.push(arm);
                entry.insert(fields);
            }
            // A shared arm must see the same scalar operands on every path.
            std::collections::hash_map::Entry::Occupied(entry) if *entry.get() != fields => return None,
            _ => {}
        }
        selected.push((key, arm));
    }
    let unused = arms.iter().map(|arm| arm.body).filter(|arm| !projections.contains_key(arm));
    discard_unselected_arms(analysis, unused, anchors, &mut rewrite.remove_blocks, discarded)?;
    rewrite.remove_blocks.remove(&head.id);
    let mut transfers = HashMap::new();
    let mut representatives = HashMap::new();
    let mut kept = Vec::new();
    for original in ordered {
        let (prefix, fields) = projections.remove(&original)?;
        let mut arm = (*analysis.blocks[&original]).clone();
        drop_payload_projections(&mut arm, prefix, discarded);
        forward_payloads(analysis, &mut arm, fields, &mut rewrite.remove_locals);
        let target = match (arm.instructions.as_slice(), &arm.terminator) {
            ([IrInstruction::Move { dest, src }], IrTerminator::Jump(next)) if scalar(&dest.ty) => {
                *transfers.entry((dest.id, src.clone(), *next)).or_insert(arm.id)
            }
            _ => arm.id,
        };
        representatives.insert(original, target);
        if target == arm.id {
            kept.push(arm);
        } else {
            rewrite.remove_blocks.insert(original);
        }
    }
    let mut slots = kept.iter().map(|arm| arm.id).collect::<Vec<_>>();
    slots.sort_by_key(|id| analysis.layout_order[id]);
    let mapping = kept.iter().map(|arm| arm.id).zip(slots).collect::<HashMap<_, _>>();
    for mut arm in kept {
        // The original checks owned every entrance. Emit the remaining
        // arms in producer branch order even when patterns were reordered.
        arm.id = mapping[&arm.id];
        rewrite.replacements.insert(arm.id, arm);
    }
    Some((rewrite, selected.into_iter().map(|(leaf, arm)| (leaf, mapping[&representatives[&arm]])).collect()))
}

fn install_choice(
    tree: &Tree<'_>,
    join: &IrBlock,
    mut branches: Vec<IrBlock>,
    paths: Vec<ConstructorPath<'_>>,
    first_arms: Option<HashMap<BlockId, BlockId>>,
    rewrite: &mut Rewrite,
) -> Option<()> {
    if tree.blocks().any(|id| rewrite.replacements.contains_key(&id)) {
        return None;
    }
    let mut arm_counts = HashMap::<_, usize>::new();
    let mut skip_leaves = HashMap::new();
    if let Some(destinations) = &first_arms {
        rewrite.remove_blocks.insert(join.id);
        for &arm in destinations.values() {
            *arm_counts.entry(arm).or_default() += 1;
        }
    } else if paths.iter().all(|path| path.prefix.is_empty()) && branches.iter().skip(1).all(|branch| branch.instructions.is_empty()) {
        // An unused choice with no edge-local work can go straight to the
        // join. The original decisions remain available for later matches.
        let mut producer = branches.remove(0);
        let continuation = rewrite.replacements.remove(&join.id).unwrap_or_else(|| join.clone());
        producer.instructions.extend(continuation.instructions);
        producer.terminator = continuation.terminator;
        if let Some(insertions) = rewrite.insertions.remove(&join.id) {
            rewrite.insertions.entry(producer.id).or_default().extend(insertions);
        }
        rewrite.remove_blocks.extend(tree.blocks().filter(|&id| id != producer.id));
        rewrite.remove_blocks.insert(join.id);
        rewrite.replacements.insert(producer.id, producer);
        return Some(());
    }
    for path in paths {
        let target = first_arms.as_ref().map_or(join.id, |arms| arms[&path.exit]);
        let mut leaf =
            IrBlock { id: path.exit, instructions: path.prefix, terminator: IrTerminator::Jump(target), runtime_error: None };
        if arm_counts.get(&target) == Some(&1) {
            let arm = rewrite.replacements.remove(&target)?;
            rewrite.remove_blocks.insert(target);
            leaf.instructions.extend(arm.instructions);
            leaf.terminator = arm.terminator;
        } else if leaf.instructions.is_empty() {
            skip_leaves.insert(leaf.id, target);
            rewrite.remove_blocks.insert(leaf.id);
            continue;
        }
        rewrite.replacements.insert(leaf.id, leaf);
    }
    for mut branch in branches {
        tree.redirect_leaves(&mut branch, &skip_leaves);
        rewrite.replacements.insert(branch.id, branch);
    }
    Some(())
}
