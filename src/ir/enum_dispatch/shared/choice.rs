//! Preserve a binary choice and its scalar captures across all matches.

use super::*;

struct Choice<'a> {
    edges: [&'a IrBlock; 2],
    join: &'a IrBlock,
    condition: &'a IrOperand,
    root: &'a IrVar,
}

impl<'a> Choice<'a> {
    fn find(analysis: &Analysis<'a>, branch: &'a IrBlock) -> Option<Self> {
        let IrTerminator::Branch { cond, then_block, else_block } = &branch.terminator else { return None };
        if cond.ty() != IrType::Bool
            || then_block == else_block
            || branch.runtime_error.is_some()
            || analysis.anchors_metadata(branch.id)
        {
            return None;
        }
        let edges = [*analysis.blocks.get(then_block)?, *analysis.blocks.get(else_block)?];
        let [left, right] = edges;
        let IrTerminator::Jump(join_id) = left.terminator else { return None };
        let join = *analysis.blocks.get(&join_id)?;
        let IrInstruction::Move { dest: root, .. } = left.instructions.last()? else { return None };
        if join.id == branch.id
            || analysis.pinned(join.id)
            || join.runtime_error.is_some()
            || !matches!(&root.ty, IrType::Named(_))
            || analysis.writes.get(&root.id) != Some(&2)
            || !matches!(right.terminator, IrTerminator::Jump(target) if target == join.id)
            || edges.iter().any(|edge| analysis.predecessors(edge.id) != [branch.id])
            || analysis.predecessors(join.id).len() != 2
        {
            return None;
        }
        Some(Self { edges, join, condition: cond, root })
    }
}

pub(super) fn plan<'a>(
    analysis: &Analysis<'a>,
    layouts: &'a HashMap<String, IrEnumLayout>,
    ids: &mut FreshIds,
    sites: &Sites<'a>,
    branch: &'a IrBlock,
) -> Option<Rewrite> {
    let choice = Choice::find(analysis, branch)?;
    let root = Site { block: choice.join.id, index: 0, value: choice.root };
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
        // The joined binding is defined on both incoming edges, before
        // the first instruction in the join block.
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
    let mut trace = ConstructorTrace {
        analysis,
        layouts,
        visited: HashSet::new(),
        intermediate: HashSet::new(),
        product: ProductRewrite::new(ids),
    };
    let mut paths: [ConstructorPath<'a>; 2] = trace.trace(root.block, root.value, &mut discarded)?.try_into().ok()?;
    if !trace.intermediate.is_empty() || trace.visited.len() != 2 {
        return None;
    }
    if paths[0].exit != choice.edges[0].id {
        paths.swap(0, 1);
    }
    if paths.each_ref().map(|path| path.exit) != choice.edges.map(|edge| edge.id) {
        return None;
    }
    let before_heads = walk_back(analysis, heads.iter().map(|(head, _)| head.block), Some(branch.id));
    let mut producer = branch.clone();
    let mut captured = HashMap::new();
    let mut condition = choice.condition.clone();
    capture(&mut condition, sites, &before_heads, &mut captured, &mut producer.instructions, ids)?;
    promote_payloads(&mut paths, sites, &before_heads, &mut captured, &mut producer.instructions, ids, root.value)?;
    let values = paths.each_ref().map(|path| &path.value);
    let anchors = HashSet::from([branch.id, choice.edges[0].id, choice.edges[1].id, root.block]);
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
        let (route, selected) = route_match(analysis, layouts, head, &condition, values, &anchors, &mut discarded)?;
        rewrite.merge(route, &mut changed)?;
        if head.block == root.block
            && rewrite.replacements[&root.block]
                .instructions
                .iter()
                .all(|step| matches!(step, IrInstruction::Move { dest, .. } if aliases.contains(&dest.id)))
        {
            first_arms = Some(selected);
        }
        count += 1;
    }
    if count < 2 || !discarded.confined_to_region(analysis) || !rewrite.remove_blocks.is_disjoint(&anchors) {
        return None;
    }
    install_choice(&choice, producer, paths, first_arms, &mut rewrite)?;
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

fn written_in(sites: &Sites<'_>, source: &IrVar, contains: impl Fn(BlockId) -> bool) -> bool {
    sites.writes.get(&source.id).is_some_and(|writes| writes.iter().any(|&(block, _)| contains(block)))
}

fn capture(
    value: &mut IrOperand,
    sites: &Sites<'_>,
    region: &HashSet<BlockId>,
    captured: &mut HashMap<usize, IrVar>,
    prefix: &mut Vec<IrInstruction>,
    ids: &mut FreshIds,
) -> Option<()> {
    if let IrOperand::Var(source) = value
        && (sites.address_taken.contains(&source.id) || written_in(sites, source, |block| region.contains(&block)))
    {
        products::snapshot(source, captured, prefix, ids)?;
    }
    Some(())
}

fn promote_payloads(
    paths: &mut [ConstructorPath<'_>; 2],
    sites: &Sites<'_>,
    region: &HashSet<BlockId>,
    captured: &mut HashMap<usize, IrVar>,
    prefix: &mut Vec<IrInstruction>,
    ids: &mut FreshIds,
    root: &IrVar,
) -> Option<()> {
    let [left, right] = paths;
    let edges = [left.exit, right.exit];
    let has_initializers = !left.prefix.is_empty() || !right.prefix.is_empty();
    let distinct_variants = left.value.variant.tag != right.value.variant.tag;
    let direct = |field: &Field<'_>| match field {
        Field::Scalar(IrOperand::Var(source)) => {
            !sites.address_taken.contains(&source.id) && !written_in(sites, source, |block| region.contains(&block))
        }
        Field::Scalar(IrOperand::Const(_)) => true,
        _ => false,
    };
    let paired = left.value.fields.len().min(right.value.fields.len());
    if !left.value.fields[paired..].iter().chain(&right.value.fields[paired..]).all(direct) {
        return None;
    }
    for (left_field, right_field) in left.value.fields.iter_mut().zip(&mut right.value.fields) {
        let keep_distinct = distinct_variants && direct(left_field) && direct(right_field);
        let (Field::Scalar(left_value), Field::Scalar(right_value)) = (left_field, right_field) else { return None };
        if keep_distinct && left_value != right_value {
            // These operands already live long enough to read in the
            // selected arm, even when their types are different.
            continue;
        }
        if left_value.ty() != right_value.ty() {
            return None;
        }
        let shared = left_value == right_value
            && !matches!(left_value, IrOperand::Var(source) if written_in(sites, source, |block| edges.contains(&block))
                || (has_initializers && sites.address_taken.contains(&source.id)));
        let mut value = left_value.clone();
        if shared {
            capture(&mut value, sites, region, captured, prefix, ids)?;
        } else {
            // A branch-specific initializer still runs and captures its
            // value before either arm of a match can execute.
            let slot = IrVar { id: ids.local()?, name: root.name.clone(), ty: value.ty() };
            left.prefix.push(IrInstruction::Move { dest: slot.clone(), src: left_value.clone() });
            right.prefix.push(IrInstruction::Move { dest: slot.clone(), src: right_value.clone() });
            value = IrOperand::Var(slot);
        }
        *left_value = value.clone();
        *right_value = value;
    }
    Some(())
}

fn route_match<'a>(
    analysis: &Analysis<'a>,
    layouts: &HashMap<String, IrEnumLayout>,
    site: Site<'a>,
    condition: &IrOperand,
    values: [&KnownEnum<'a>; 2],
    anchors: &HashSet<BlockId>,
    discarded: &mut Discarded,
) -> Option<(Rewrite, [BlockId; 2])> {
    let head = analysis.blocks[&site.block];
    let dispatch =
        Dispatch { head, checks: &head.instructions[site.index..], root: site.value, retains_head: true, allow_unselected: true };
    let mut rewrite = Rewrite::default();
    let arms = dispatch.inspect(analysis, &mut rewrite.remove_blocks, discarded)?;
    let selected = [selected_arm(&arms, site.value, values[0], layouts)?, selected_arm(&arms, site.value, values[1], layouts)?];
    if selected.iter().any(|arm| anchors.contains(arm)) {
        return None;
    }
    let unused = arms.iter().map(|arm| arm.body).filter(|arm| !selected.contains(arm));
    discard_unselected_arms(analysis, unused, anchors, &mut rewrite.remove_blocks, discarded)?;
    rewrite.remove_blocks.remove(&head.id);
    let mut destinations = selected;
    if analysis.layout_order[&selected[0]] > analysis.layout_order[&selected[1]] {
        // Inspection proved these entrances had no predecessors outside
        // the rewritten checks. Match source order can now give way to
        // the same fallthrough as the original Boolean choice.
        destinations.swap(0, 1);
    }
    for ((original, id), value) in selected.into_iter().zip(destinations).zip(values) {
        let original = analysis.blocks[&original];
        if original.runtime_error.is_some() {
            return None;
        }
        let (prefix, fields) = projected_payloads(original, site.value, value, layouts)?;
        if rewrite.replacements.contains_key(&id) {
            // Both variants can use a shared wildcard arm.
            if projected_payloads(original, site.value, values[0], layouts)? != (prefix, fields) {
                return None;
            }
        } else {
            let mut arm = original.clone();
            arm.id = id;
            drop_payload_projections(&mut arm, prefix, discarded);
            forward_payloads(analysis, &mut arm, fields, &mut rewrite.remove_locals);
            rewrite.replacements.insert(id, arm);
        }
    }
    let [then_block, else_block] = destinations;
    let terminator = if then_block == else_block {
        IrTerminator::Jump(then_block)
    } else {
        IrTerminator::Branch { cond: condition.clone(), then_block, else_block }
    };
    rewrite.replacements.insert(
        head.id,
        IrBlock { id: head.id, instructions: head.instructions[..site.index].to_vec(), terminator, runtime_error: None },
    );
    Some((rewrite, destinations))
}

fn install_choice(
    choice: &Choice<'_>,
    mut producer: IrBlock,
    paths: [ConstructorPath<'_>; 2],
    first_arms: Option<[BlockId; 2]>,
    rewrite: &mut Rewrite,
) -> Option<()> {
    if rewrite.replacements.contains_key(&producer.id) || paths.iter().any(|path| rewrite.replacements.contains_key(&path.exit)) {
        return None;
    }
    let join = choice.join.id;
    if paths.iter().all(|path| path.prefix.is_empty()) {
        // With no edge-local work the condition already branches to the
        // first useful continuation. Keep its capture in the header.
        let continuation = rewrite.replacements.remove(&join).unwrap_or_else(|| choice.join.clone());
        producer.instructions.extend(continuation.instructions);
        producer.terminator = continuation.terminator;
        producer.runtime_error = continuation.runtime_error;
        rewrite.remove_blocks.extend(paths.map(|path| path.exit));
        rewrite.remove_blocks.insert(join);
    } else {
        // Reuse the original branch for a match immediately after the
        // construction. Otherwise preserve the shared continuation.
        let targets = if let Some(arms) = first_arms {
            rewrite.replacements.remove(&join)?;
            rewrite.remove_blocks.insert(join);
            arms
        } else {
            [join; 2]
        };
        for (path, target) in paths.into_iter().zip(targets) {
            rewrite.replacements.insert(
                path.exit,
                IrBlock { id: path.exit, instructions: path.prefix, terminator: IrTerminator::Jump(target), runtime_error: None },
            );
        }
    }
    rewrite.replacements.insert(producer.id, producer);
    Some(())
}
