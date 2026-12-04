//! Erase one statically known enum only when all of its match sites can be
//! rewritten together. Scalar snapshots stay at the original constructor.

use super::*;

mod choice;

#[derive(Clone, Copy)]
struct Site<'a> {
    block: BlockId,
    index: usize,
    value: &'a IrVar,
}

struct Sites<'a> {
    packs: Vec<Site<'a>>,
    joins: Vec<Site<'a>>,
    copies: HashMap<usize, Vec<Site<'a>>>,
    heads: HashMap<usize, Vec<Site<'a>>>,
    writes: HashMap<usize, Vec<(BlockId, usize)>>,
    address_taken: HashSet<usize>,
    order: HashMap<BlockId, usize>,
}

impl<'a> Sites<'a> {
    fn collect(analysis: &Analysis<'a>) -> Self {
        let mut sites = Self {
            packs: Vec::new(),
            joins: Vec::new(),
            copies: HashMap::new(),
            heads: HashMap::new(),
            writes: HashMap::new(),
            address_taken: analysis.borrow_bindings.clone(),
            order: HashMap::new(),
        };
        let mut pending = analysis.entry.into_iter().collect::<Vec<_>>();
        let mut joins = HashSet::new();
        while let Some(id) = pending.pop() {
            let next = sites.order.len();
            if sites.order.contains_key(&id) {
                continue;
            }
            sites.order.insert(id, next);
            let block = analysis.blocks[&id];
            if let IrTerminator::Jump(target) = block.terminator
                && let Some(IrInstruction::Move { dest, .. }) = block.instructions.last()
                && matches!(dest.ty, IrType::Named(_))
                && analysis.writes.get(&dest.id).is_some_and(|&writes| writes > 1)
                && joins.insert((target, dest.id))
            {
                sites.joins.push(Site { block: target, index: 0, value: dest });
            }
            if let Some((prelude, [IrInstruction::EnumTag { operand: IrOperand::Var(value), .. }, ..])) = dispatch_checks(block)
                && !(prelude.is_empty() && continues_dispatch(analysis, id, value))
            {
                sites.heads.entry(value.id).or_default().push(Site { block: id, index: prelude.len(), value });
            }
            for (index, instruction) in block.instructions.iter().enumerate() {
                visit_instruction_variable_accesses(instruction, |value, written| {
                    if written && scalar(&value.ty) {
                        sites.writes.entry(value.id).or_default().push((id, index));
                    }
                    Ok::<_, Infallible>(())
                })
                .unwrap();
                match instruction {
                    IrInstruction::Unary { op: UnaryOp::Ref, operand: IrOperand::Var(value), .. } => {
                        sites.address_taken.insert(value.id);
                    }
                    IrInstruction::EnumConstruct { dest, .. } if analysis.writes.get(&dest.id) == Some(&1) => {
                        sites.packs.push(Site { block: id, index, value: dest });
                    }
                    IrInstruction::Move { dest, src: IrOperand::Var(source) }
                        if matches!(dest.ty, IrType::Named(_))
                            && dest.ty == source.ty
                            && analysis.writes.get(&dest.id) == Some(&1) =>
                    {
                        sites.copies.entry(source.id).or_default().push(Site { block: id, index, value: dest });
                    }
                    _ => {}
                }
            }
            pending.extend(targets(&block.terminator).into_iter().rev().flatten());
        }
        sites
    }
}

fn continues_dispatch(analysis: &Analysis<'_>, head: BlockId, root: &IrVar) -> bool {
    let [previous] = analysis.predecessors(head) else { return false };
    let previous = analysis.blocks[previous];
    matches!(previous.terminator, IrTerminator::Branch { else_block, .. } if else_block == head)
        && matches!(
            dispatch_checks(previous),
            Some((_, [IrInstruction::EnumTag { operand: IrOperand::Var(value), .. }, ..])) if value.id == root.id
        )
}

pub(super) fn plan_groups<'a>(
    analysis: &Analysis<'a>,
    layouts: &'a HashMap<String, IrEnumLayout>,
    ids: &mut FreshIds,
    rewrite: &mut Rewrite,
    changed: &mut HashSet<BlockId>,
) {
    let sites = Sites::collect(analysis);
    for &pack in &sites.packs {
        if changed.contains(&pack.block) || analysis.anchors_metadata(pack.block) {
            continue;
        }
        if let Some(plan) = plan_group(analysis, layouts, ids, &sites, pack) {
            rewrite.merge(plan, changed);
        }
    }
    for &join in &sites.joins {
        if !changed.contains(&join.block)
            && let Some(plan) = choice::plan(analysis, layouts, ids, &sites, join)
        {
            rewrite.merge(plan, changed);
        }
    }
}

fn follow_copies<'a>(sites: &Sites<'a>, pack: Site<'a>) -> Vec<(Site<'a>, Option<Site<'a>>)> {
    let mut group = vec![(pack, None)];
    let mut next = 0;
    while let Some(&(source, _)) = group.get(next) {
        next += 1;
        if let Some(copies) = sites.copies.get(&source.value.id) {
            // Every destination has one definition. A copy cycle cannot
            // join a chain rooted at a constructor.
            group.extend(copies.iter().map(|&copy| (copy, Some(source))));
        }
    }
    group
}

fn match_sites<'a>(sites: &Sites<'a>, group: &[(Site<'a>, Option<Site<'a>>)]) -> Vec<(Site<'a>, Site<'a>)> {
    let mut heads = group
        .iter()
        .flat_map(|&(binding, _)| sites.heads.get(&binding.value.id).into_iter().flatten().map(move |&head| (head, binding)))
        .collect::<Vec<_>>();
    heads.sort_by_key(|(head, _)| sites.order[&head.block]);
    heads
}

fn walk_back(analysis: &Analysis<'_>, start: impl IntoIterator<Item = BlockId>, stop: Option<BlockId>) -> HashSet<BlockId> {
    let mut pending = start.into_iter().collect::<Vec<_>>();
    let mut seen = HashSet::new();
    while let Some(id) = pending.pop() {
        if Some(id) != stop && seen.insert(id) {
            pending.extend(analysis.predecessors(id));
        }
    }
    seen
}

fn precedes(analysis: &Analysis<'_>, before: Site<'_>, after: Site<'_>, dominated: &mut HashMap<BlockId, HashSet<BlockId>>) -> bool {
    if before.block == after.block {
        return before.index < after.index;
    }
    let proven = dominated.entry(before.block).or_insert_with(|| HashSet::from([before.block]));
    let mut pending = vec![after.block];
    let mut seen = HashSet::new();
    while let Some(id) = pending.pop() {
        if proven.contains(&id) || !seen.insert(id) {
            continue;
        }
        let predecessors = analysis.predecessors(id);
        if Some(id) == analysis.entry || predecessors.is_empty() {
            return false;
        }
        pending.extend(predecessors);
    }
    proven.extend(seen);
    true
}

struct WrappedPack<'a> {
    pack: Site<'a>,
    value: KnownEnum<'a>,
    prefix: Vec<IrInstruction>,
    group: Vec<(Site<'a>, Option<Site<'a>>)>,
    heads: Vec<(Site<'a>, Site<'a>)>,
    aliases: HashSet<usize>,
    discarded: Discarded,
}

fn plan_group<'a>(
    analysis: &Analysis<'a>,
    layouts: &'a HashMap<String, IrEnumLayout>,
    ids: &mut FreshIds,
    sites: &Sites<'a>,
    pack: Site<'a>,
) -> Option<Rewrite> {
    let group = follow_copies(sites, pack);
    let heads = match_sites(sites, &group);
    if heads.len() < 2 {
        return None;
    }
    let mut dominated = HashMap::new();
    let producer = analysis.blocks[&pack.block];
    // Copies can outlive a later iteration of their source's constructor.
    // A direct read of the pack always sees the most recent capture.
    if group.len() > 1 && walk_back(analysis, analysis.predecessors(pack.block).iter().copied(), None).contains(&pack.block) {
        return None;
    }
    let before_heads = walk_back(analysis, heads.iter().map(|(head, _)| head.block), Some(pack.block));
    let mut discarded = Discarded::default();
    let mut aliases = HashSet::new();
    for &(copy, source) in &group {
        if let Some(source) = source {
            if analysis.anchors_metadata(copy.block) || !precedes(analysis, source, copy, &mut dominated) {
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
    let (value, prefix) = trace.direct_packs(
        pack.value,
        &producer.instructions[..=pack.index],
        |source| {
            sites.address_taken.contains(&source.id)
                || sites.writes.get(&source.id).is_some_and(|writes| {
                    writes.iter().any(
                        |&(block, index)| {
                            if block == pack.block {
                                index > pack.index
                            } else {
                                before_heads.contains(&block)
                            }
                        },
                    )
                })
        },
        &mut discarded,
    )?;
    if !value.collect_inputs().is_empty() {
        let wrapper = WrappedPack { pack, value, prefix, group, heads, aliases, discarded };
        return choice::product::plan(wrapper, analysis, layouts, ids, sites);
    }
    let mut plan = Rewrite::default();
    let mut changed = HashSet::new();
    let mut matches = 0;
    let mut producer_is_head = false;
    for (head, binding) in heads {
        if changed.contains(&head.block) {
            continue;
        }
        if analysis.anchors_metadata(head.block) || !precedes(analysis, binding, head, &mut dominated) {
            return None;
        }
        let block = analysis.blocks[&head.block];
        let mut instructions = if head.block == pack.block {
            producer_is_head = true;
            let mut instructions = prefix.clone();
            instructions.extend_from_slice(&block.instructions[pack.index + 1..head.index]);
            instructions
        } else {
            block.instructions[..head.index].to_vec()
        };
        remove_copies(&mut instructions, &aliases);
        let path = ConstructorPath { exit: head.block, prefix: instructions, value: value.clone() };
        let dispatch = Dispatch {
            head: block,
            checks: &block.instructions[head.index..],
            root: head.value,
            retains_head: true,
            allow_unselected: true,
        };
        let route = route_dispatch(dispatch, analysis, layouts, vec![path], &HashSet::from([head.block]), &mut discarded)?;
        plan.merge(route, &mut changed)?;
        matches += 1;
    }
    if matches < 2 || !discarded.confined_to_region(analysis) {
        return None;
    }
    if plan.remove_blocks.contains(&pack.block) || (!producer_is_head && plan.replacements.contains_key(&pack.block)) {
        // The constructor is still needed at its original execution point.
        return None;
    }
    if let std::collections::hash_map::Entry::Vacant(entry) = plan.replacements.entry(pack.block) {
        let mut block = (*producer).clone();
        block.instructions.splice(..=pack.index, prefix);
        entry.insert(block);
    }
    for &(copy, _) in group.iter().skip(1) {
        if !plan.remove_blocks.contains(&copy.block) {
            plan.replacements.entry(copy.block).or_insert_with(|| (*analysis.blocks[&copy.block]).clone());
        }
    }
    for block in plan.replacements.values_mut() {
        remove_copies(&mut block.instructions, &aliases);
    }
    fold_scalar_joins(analysis, &mut plan);
    plan.remove_locals.extend(discarded.writes.into_keys());
    Some(plan)
}

fn fold_scalar_joins(analysis: &Analysis<'_>, plan: &mut Rewrite) {
    let mut incoming = HashMap::<BlockId, usize>::new();
    for block in plan.replacements.values() {
        for target in targets(&block.terminator).into_iter().flatten() {
            *incoming.entry(target).or_default() += 1;
        }
    }
    let mut joins = Vec::new();
    for block in plan.replacements.values() {
        let IrTerminator::Jump(target) = block.terminator else { continue };
        if incoming.get(&target) != Some(&1)
            || analysis.pinned(target)
            || plan.replacements.contains_key(&target)
            || plan.remove_blocks.contains(&target)
            || !analysis.predecessors(target).iter().all(|parent| plan.remove_blocks.contains(parent))
        {
            continue;
        }
        let join = analysis.blocks[&target];
        if join.runtime_error.is_none()
            && let [step @ IrInstruction::Move { dest, .. }] = join.instructions.as_slice()
            && scalar(&dest.ty)
            && let IrTerminator::Jump(next) = join.terminator
            && next != target
        {
            joins.push((block.id, target, step, next));
        }
    }
    // Evaluate all candidates against the same edge set before redirecting
    // any of them. The chosen arm can then own the enclosing assignment.
    for (head, join, step, next) in joins {
        let block = plan.replacements.get_mut(&head).unwrap();
        block.instructions.push(step.clone());
        block.terminator = IrTerminator::Jump(next);
        plan.remove_blocks.insert(join);
    }
}

fn remove_copies(instructions: &mut Vec<IrInstruction>, aliases: &HashSet<usize>) {
    instructions.retain(|instruction| !matches!(instruction, IrInstruction::Move { dest, .. } if aliases.contains(&dest.id)));
}
