//! Route matches over independently produced fields, retaining their evaluation order.

use super::*;

pub(super) mod conditional;
mod replay;
use replay::Replay;

struct Input<'a> {
    id: usize,
    join: &'a IrBlock,
    tree: Tree<'a>,
    forwards: HashSet<BlockId>,
    paths: Vec<ConstructorPath<'a>>,
    decisions: Decisions,
}

struct Alternatives<'a> {
    values: Vec<(usize, KnownEnum<'a>)>,
    strides: Vec<usize>,
}

pub(in crate::ir::enum_dispatch::shared) fn plan<'a>(
    mut wrapper: WrappedPack<'a>,
    analysis: &Analysis<'a>,
    layouts: &'a HashMap<String, IrEnumLayout>,
    ids: &mut FreshIds,
    sites: &Sites<'a>,
) -> Option<Rewrite> {
    let mut anchors = HashSet::from([wrapper.pack.block]);
    let mut inputs = trace_inputs(&mut wrapper, sites, analysis, layouts, ids, &mut anchors)?;
    let WrappedPack { pack, value, prefix, group, heads, aliases, mut discarded } = wrapper;
    let region = walk_back(analysis, heads.iter().map(|(head, _)| head.block), Some(inputs.first()?.tree.entry));
    let removed_selectors = forward_selector_moves(&mut inputs, analysis, sites, &region);
    let Alternatives { values, strides } = combinations(&value, &inputs)?;
    let producer = analysis.blocks[&pack.block];
    let mut rewrite = Rewrite::default();
    let mut changed = HashSet::new();
    let mut dominated = HashMap::new();
    let mut matches = 0;
    for (head, binding) in heads {
        if changed.contains(&head.block) {
            continue;
        }
        if analysis.anchors_metadata(head.block) || !precedes(analysis, binding, head, &mut dominated) {
            return None;
        }
        let block = analysis.blocks[&head.block];
        let instructions = if head.block == pack.block {
            let mut instructions = prefix.clone();
            instructions.extend_from_slice(&block.instructions[pack.index + 1..head.index]);
            instructions
        } else {
            block.instructions[..head.index].to_vec()
        };
        let alternatives = values.iter().map(|(key, value)| (*key, value));
        let (mut route, selected) = route_match(analysis, layouts, head, alternatives, &anchors, &mut discarded)?;
        let head = IrBlock { id: block.id, instructions, terminator: block.terminator.clone(), runtime_error: None };
        Replay::best(&inputs, &strides, &selected)?.emit(head, analysis, ids, &mut route)?;
        rewrite.merge(route, &mut changed)?;
        matches += 1;
    }
    if matches < 2 || !discarded.confined_to_region(analysis) || !anchors.is_disjoint(&rewrite.remove_blocks) {
        return None;
    }
    if rewrite.replacements.keys().any(|id| *id != pack.block && anchors.contains(id)) {
        return None;
    }
    rewrite.replacements.entry(pack.block).or_insert_with(|| {
        let mut producer = producer.clone();
        producer.instructions.splice(..=pack.index, prefix);
        producer
    });
    // Install the last field first so a pure earlier choice can flow
    // directly into the already rewritten continuation of the next one.
    for input in inputs.into_iter().rev() {
        rewrite.remove_locals.extend(input.decisions.removed);
        install_choice(&input.tree, input.join, input.decisions.branches, input.paths, None, &mut rewrite)?;
        rewrite.remove_blocks.extend(input.forwards);
    }
    for &(copy, _) in group.iter().skip(1) {
        if !rewrite.remove_blocks.contains(&copy.block) {
            rewrite.replacements.entry(copy.block).or_insert_with(|| (*analysis.blocks[&copy.block]).clone());
        }
    }
    for block in rewrite.replacements.values_mut() {
        remove_copies(&mut block.instructions, &aliases);
    }
    fold_scalar_joins(analysis, &mut rewrite);
    rewrite.remove_locals.extend(removed_selectors);
    rewrite.remove_locals.extend(discarded.writes.into_keys());
    Some(rewrite)
}

fn forward_selector_moves(
    inputs: &mut [Input<'_>],
    analysis: &Analysis<'_>,
    sites: &Sites<'_>,
    region: &HashSet<BlockId>,
) -> impl Iterator<Item = usize> + use<> {
    let mut uses = HashMap::<usize, usize>::new();
    for condition in inputs.iter().flat_map(|input| input.decisions.conditions.values()) {
        if let IrOperand::Var(value) = condition {
            *uses.entry(value.id).or_default() += 1;
        }
    }
    let mut forwarded = HashMap::new();
    inputs[0].decisions.branches[0].instructions.retain(|instruction| {
        let IrInstruction::Move { dest, src } = instruction else { return true };
        let Some(&reads) = uses.get(&dest.id) else { return true };
        if dest.ty != IrType::Bool
            || sites.address_taken.contains(&dest.id)
            || !analysis.temporary(dest, reads)
            || may_change(sites, region, src)
            || matches!(src, IrOperand::Var(source) if source.id == dest.id || analysis.writes.get(&source.id) != Some(&1))
        {
            return true;
        }
        // This single-definition binding is read only by the proven
        // producer selectors, and the source stays stable through replay.
        forwarded.insert(dest.id, src.clone());
        false
    });
    for input in inputs {
        let decisions = &mut input.decisions;
        for condition in decisions.conditions.values_mut() {
            if let IrOperand::Var(value) = condition
                && let Some(source) = forwarded.get(&value.id)
            {
                *condition = source.clone();
            }
        }
        for branch in &mut decisions.branches {
            if let IrTerminator::Branch { cond, .. } = &mut branch.terminator {
                *cond = decisions.conditions[&branch.id].clone();
            }
        }
    }
    forwarded.into_keys()
}

fn trace_inputs<'a>(
    wrapper: &mut WrappedPack<'a>,
    sites: &Sites<'a>,
    analysis: &Analysis<'a>,
    layouts: &'a HashMap<String, IrEnumLayout>,
    ids: &mut FreshIds,
    anchors: &mut HashSet<BlockId>,
) -> Option<Vec<Input<'a>>> {
    let mut inputs = Vec::new();
    let mut join = wrapper.pack.block;
    let mut combinations = 1usize;
    for (id, value) in wrapper.value.collect_inputs().into_iter().rev() {
        let end = *analysis.blocks.get(&join)?;
        if analysis.pinned(join) || end.runtime_error.is_some() {
            return None;
        }
        let mut trace = ConstructorTrace {
            analysis,
            layouts,
            visited: HashSet::new(),
            intermediate: HashSet::new(),
            product: ProductRewrite::new(ids),
        };
        let mut paths = trace.trace(join, value, &mut wrapper.discarded)?;
        if !trace.product.branches.is_empty() || paths.len() + trace.intermediate.len() != trace.visited.len() {
            return None;
        }
        combinations = combinations.checked_mul(paths.len())?;
        if combinations > products::MAX_DUPLICATED_STEPS {
            return None;
        }
        let forwards = trace.intermediate;
        let tree = Tree::find(analysis, paths.iter().map(|path| path.exit), join, false)?;
        if tree.blocks().chain(forwards.iter().copied()).any(|id| !anchors.insert(id)) {
            return None;
        }
        let rank = tree.blocks().enumerate().map(|(index, id)| (id, index)).collect::<HashMap<_, _>>();
        paths.sort_by_key(|path| rank[&path.exit]);
        let region = walk_back(analysis, wrapper.heads.iter().map(|(head, _)| head.block), Some(tree.entry));
        let mut decisions = prepare_decisions(&tree, analysis, sites, &region, &mut paths, ids)?;
        promote_payloads(
            &mut paths,
            sites,
            &region,
            &mut decisions.entry_captures,
            &mut decisions.branches.first_mut()?.instructions,
            ids,
            &tree,
        )?;
        join = tree.entry;
        inputs.push(Input { id, join: end, tree, forwards, paths, decisions });
    }
    inputs.reverse();
    Some(inputs)
}

fn combinations<'a>(template: &KnownEnum<'a>, inputs: &[Input<'a>]) -> Option<Alternatives<'a>> {
    let mut count = 1usize;
    let mut strides = vec![0; inputs.len()];
    for (index, input) in inputs.iter().enumerate().rev() {
        strides[index] = count;
        count = count.checked_mul(input.paths.len())?;
    }
    let payloads =
        inputs.iter().map(|input| input.paths.iter().map(|path| Rc::new(path.value.clone())).collect::<Vec<_>>()).collect::<Vec<_>>();
    let mut values = Vec::new();
    for index in 0..count {
        let selected = inputs.iter().enumerate().map(|(i, input)| index / strides[i] % input.paths.len()).collect::<Vec<_>>();
        let mut tests = HashMap::new();
        let reachable = inputs.iter().zip(&selected).all(|(input, &choice)| {
            let leaf = input.paths[choice].exit;
            input.tree.leaf_tests(leaf, &input.decisions.conditions).all(|(condition, selected)| {
                // A capture can choose several fields. Paths that require
                // opposite values from one capture cannot run.
                match condition {
                    IrOperand::Const(IrConst::Bool(value)) => *value == selected,
                    _ => *tests.entry(condition).or_insert(selected) == selected,
                }
            })
        });
        if reachable {
            let bindings = inputs
                .iter()
                .zip(&selected)
                .enumerate()
                .map(|(i, (input, &choice))| (input.id, Rc::clone(&payloads[i][choice])))
                .collect();
            values.push((index, template.bind_inputs(&bindings)?));
        }
    }
    Some(Alternatives { values, strides })
}
