//! Inline value-only control flow into the caller's existing continuation.

use super::replay::ReplayProgress;
use super::*;
use crate::ir::aggregate_storage::{fixed_aggregate_value, literal_has_fixed_storage, FixedNominalLayouts};
use crate::ir::allocated::AllocatedOperation;
use crate::ir::type_visit::{visit_instruction_types, visit_instruction_variable_accesses};
use crate::ir::u128_storage::{materialized_u128_destination, readonly_witness_u128, readonly_witness_u128_array_width};
use lexical_borrow::BorrowReplay;
use std::convert::Infallible;

// A small scalar region can use the same control flow as the caller that
// spells it directly. Count its terminators as well as its instructions.
const MAX_SHARED_SCALAR_STEPS: usize = 16;

struct CompactScalarBody<'a> {
    steps: usize,
    callees: Vec<&'a str>,
    shared: bool,
}

pub(super) fn shared_scalar_limits<'a>(
    module: &'a IrModule,
    functions: &BTreeMap<&'a str, &'a IrFunction>,
    call_counts: &HashMap<&str, usize>,
    planning_order: &[&'a str],
) -> HashMap<&'a str, usize> {
    if !call_counts.values().any(|&calls| calls > 1) {
        return HashMap::new();
    }
    let layouts = crate::ir::fixed_nominal_layouts(module);
    let mut candidates = HashMap::new();
    for &name in planning_order {
        if let Some(body) = compact_scalar_body(functions[name], &candidates, &layouts) {
            candidates.insert(name, body);
        }
    }
    let shared = |name: &str| call_counts.get(name).is_some_and(|&calls| calls > 1) && candidates[name].shared;
    if !candidates.keys().copied().any(shared) {
        return HashMap::new();
    }
    let unvalidated =
        if candidates.keys().all(|name| functions[name].params.iter().all(|param| !needs_storage_proof(&param.ty, &layouts))) {
            HashSet::new()
        } else {
            unvalidated_inputs(module, functions, call_counts, &layouts)
        };
    let mut eligible = HashSet::new();
    for &name in planning_order {
        if let Some(body) = candidates.get(name)
            && body.callees.iter().all(|callee| eligible.contains(callee))
            && functions[name]
                .params
                .iter()
                .enumerate()
                .all(|(index, param)| !needs_storage_proof(&param.ty, &layouts) || !unvalidated.contains(&(name, index)))
        {
            eligible.insert(name);
        }
    }
    let mut pending = eligible.into_iter().filter(|&name| shared(name)).collect::<Vec<_>>();
    let mut limits = HashMap::new();
    while let Some(name) = pending.pop() {
        let body = &candidates[name];
        if limits.insert(name, body.steps).is_none() {
            pending.extend(body.callees.iter().copied());
        }
    }
    limits
}

// A value carries the caller's parameter indices that must already be
// readable. An empty list is unconditional proof and a missing entry is unknown.
type StorageInput<'a> = (&'a str, usize);
type ReadableStorage = HashMap<usize, BTreeSet<usize>>;

// Cap propagation work in large callers. Exhaustion falls back to proofs
// established within each block.
const MAX_STORAGE_FLOW_WORK: usize = 1 << 18;

fn unvalidated_inputs<'a>(
    module: &'a IrModule,
    functions: &BTreeMap<&'a str, &'a IrFunction>,
    call_counts: &HashMap<&str, usize>,
    layouts: &FixedNominalLayouts,
) -> HashSet<StorageInput<'a>> {
    let implicit_roots = validity_call_targets(module);
    let mut unvalidated = HashSet::new();
    let mut dependents = HashMap::<StorageInput<'a>, Vec<StorageInput<'a>>>::new();
    let storage = StorageFlow { functions, layouts };
    for item in &module.items {
        let (body, params, caller, entry) = match item {
            IrItem::Function(function) => (&function.body, &function.params, function.name.as_str(), false),
            IrItem::Action(action) => (&action.body, &action.params, action.name.as_str(), true),
            IrItem::Lock(lock) => (&lock.body, &lock.params, lock.name.as_str(), true),
            _ => continue,
        };
        let mut stable = params
            .iter()
            .filter(|param| {
                needs_storage_proof(&param.ty, layouts)
                    && !param.is_mut
                    && !param.is_ref
                    && !param.is_read_ref
                    && body.cell_binding_for_local(param.binding.id).is_none()
            })
            .map(|param| param.binding.id)
            .collect::<HashSet<_>>();
        if !stable.is_empty() {
            for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
                visit_instruction_variable_accesses(instruction, |var, written| {
                    if written {
                        stable.remove(&var.id);
                    }
                    Ok::<_, Infallible>(())
                })
                .unwrap();
            }
        }
        let entry_is_witness_only = entry && !call_counts.contains_key(caller);
        // Validity predicates can call outside the explicit ordinary IR edges.
        let explicit_only = !entry && !implicit_roots.contains(caller) && call_counts.contains_key(caller);
        let initial = params
            .iter()
            .enumerate()
            .filter_map(|(index, param)| {
                if !needs_storage_proof(&param.ty, layouts) {
                    return None;
                }
                if stable.contains(&param.binding.id)
                    && entry_is_witness_only
                    && (readonly_witness_u128(param) || readonly_witness_u128_array_width(param).is_some())
                {
                    Some((param.binding.id, BTreeSet::new()))
                } else if stable.contains(&param.binding.id) && explicit_only && param.source == ParamSource::Default {
                    Some((param.binding.id, BTreeSet::from([index])))
                } else {
                    unvalidated.insert((caller, index));
                    None
                }
            })
            .collect::<HashMap<_, _>>();
        if !call_targets(body).any(|name| {
            functions.get(name).is_some_and(|function| function.params.iter().any(|param| needs_storage_proof(&param.ty, layouts)))
        }) {
            continue;
        }
        let block_inputs = storage.block_inputs(body, &initial);
        for block in &body.blocks {
            let mut proven = match &block_inputs {
                Some(inputs) => {
                    let Some(input) = inputs.get(&block.id) else { continue };
                    input.clone()
                }
                None => initial.clone(),
            };
            for instruction in &block.instructions {
                storage.transfer(instruction, &mut proven, |input, evidence| {
                    if let Some(evidence) = evidence {
                        for &dependency in evidence {
                            dependents.entry((caller, dependency)).or_default().push(input);
                        }
                    } else {
                        unvalidated.insert(input);
                    }
                });
            }
        }
    }
    let mut pending = unvalidated.iter().copied().collect::<Vec<_>>();
    while let Some(input) = pending.pop() {
        pending.extend(dependents.remove(&input).into_iter().flatten().filter(|dependent| unvalidated.insert(*dependent)));
    }
    unvalidated
}

fn fixed_nominal(ty: &IrType, layouts: &FixedNominalLayouts) -> bool {
    let owned = match ty {
        IrType::Ref(inner) => inner.as_ref(),
        _ => ty,
    };
    layouts.contains(owned)
}

fn needs_storage_proof(ty: &IrType, layouts: &FixedNominalLayouts) -> bool {
    *ty == IrType::U128 || fixed_nominal(ty, layouts) || fixed_aggregate_value(ty)
}

fn materialized_destination<'a>(instruction: &'a IrInstruction, layouts: &FixedNominalLayouts) -> Option<&'a IrVar> {
    match instruction {
        IrInstruction::Tuple { dest, .. } if layouts.contains(&dest.ty) || fixed_aggregate_value(&dest.ty) => Some(dest),
        IrInstruction::EnumConstruct { dest, enum_name, .. } if matches!(&dest.ty, IrType::Named(name) if name == enum_name && layouts.enums.contains(name)) => {
            Some(dest)
        }
        IrInstruction::AllocatedValue(operation)
            if matches!(
                operation.operation,
                AllocatedOperation::Get
                    | AllocatedOperation::GetOr
                    | AllocatedOperation::Pop
                    | AllocatedOperation::Remove
                    | AllocatedOperation::EntryKey
                    | AllocatedOperation::EntryValue
            ) =>
        {
            // A successful wide scalar result owns both words. Restrict this
            // materialization rule to scalar ABI transport.
            operation.dest.as_ref().filter(|dest| dest.ty == IrType::U128)
        }
        _ => materialized_u128_destination(instruction),
    }
}

fn projected_storage<'a>(instruction: &'a IrInstruction, layouts: &FixedNominalLayouts) -> Option<(&'a IrVar, &'a IrOperand)> {
    match instruction {
        IrInstruction::Move { dest, src }
            if (fixed_nominal(&dest.ty, layouts) || fixed_aggregate_value(&dest.ty)) && dest.ty == src.ty() =>
        {
            Some((dest, src))
        }
        IrInstruction::Unary { dest, op: UnaryOp::Ref, operand }
            if matches!(&dest.ty, IrType::Ref(inner) if **inner == operand.ty()) && fixed_nominal(&dest.ty, layouts) =>
        {
            Some((dest, operand))
        }
        IrInstruction::FieldAccess { dest, obj, .. }
            if needs_storage_proof(&dest.ty, layouts) && (fixed_nominal(&obj.ty(), layouts) || fixed_aggregate_value(&obj.ty())) =>
        {
            Some((dest, obj))
        }
        IrInstruction::Index { dest, arr, .. }
            if needs_storage_proof(&dest.ty, layouts)
                && matches!(arr.ty(), IrType::Array(_, _))
                && fixed_aggregate_value(&arr.ty()) =>
        {
            Some((dest, arr))
        }
        IrInstruction::EnumPayload { dest, operand, enum_name, .. }
            if needs_storage_proof(&dest.ty, layouts) && layouts.enums.contains(enum_name) =>
        {
            Some((dest, operand))
        }
        _ => None,
    }
}

struct StorageFlow<'m, 'a> {
    functions: &'m BTreeMap<&'a str, &'a IrFunction>,
    layouts: &'m FixedNominalLayouts,
}

impl<'a> StorageFlow<'_, 'a> {
    fn transfer(
        &self,
        instruction: &IrInstruction,
        proven: &mut ReadableStorage,
        mut check_input: impl FnMut(StorageInput<'a>, Option<&BTreeSet<usize>>),
    ) {
        let mut fresh = materialized_destination(instruction, self.layouts).map(|dest| (dest.id, BTreeSet::new()));
        if let Some((dest, IrOperand::Var(source))) = projected_storage(instruction, self.layouts)
            && let Some(evidence) = proven.get(&source.id)
        {
            fresh = Some((dest.id, evidence.clone()));
        }
        if let IrInstruction::Call { dest, func: IrCallTarget::Function(name), args } = instruction
            && let Some((&name, function)) = self.functions.get_key_value(name.as_str())
        {
            let empty = BTreeSet::new();
            let mut result_inputs = Some(BTreeSet::new());
            for (index, param) in function.params.iter().enumerate().filter(|(_, param)| needs_storage_proof(&param.ty, self.layouts))
            {
                let evidence = match args.get(index) {
                    Some(IrOperand::Const(value)) if value.ty() == param.ty && literal_has_fixed_storage(value) => Some(&empty),
                    Some(IrOperand::Var(var)) if var.ty == param.ty => proven.get(&var.id),
                    _ => None,
                };
                check_input((name, index), evidence);
                if let Some(evidence) = evidence {
                    if let Some(result_inputs) = &mut result_inputs {
                        result_inputs.extend(evidence.iter().copied());
                    }
                } else {
                    result_inputs = None;
                }
            }
            if let Some(dest) = dest.as_ref().filter(|dest| dest.ty == IrType::U128)
                && function.return_type == Some(IrType::U128)
                && let Some(result_inputs) = result_inputs
            {
                // An ordinary successful u128 return initializes both words
                // in caller-owned storage. Replay preserves the same value.
                fresh = Some((dest.id, result_inputs));
            }
        }
        visit_instruction_variable_accesses(instruction, |var, written| {
            if written {
                proven.remove(&var.id);
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
        if let Some((id, evidence)) = fresh {
            proven.insert(id, evidence);
        }
    }

    fn block_inputs(&self, body: &IrBody, initial: &ReadableStorage) -> Option<HashMap<BlockId, ReadableStorage>> {
        let [entry, _, ..] = body.blocks.as_slice() else { return None };
        let blocks = body.blocks.iter().map(|block| (block.id, block)).collect::<HashMap<_, _>>();
        let mut inputs = HashMap::from([(entry.id, initial.clone())]);
        let mut pending = VecDeque::from([entry.id]);
        let mut queued = HashSet::from([entry.id]);
        let mut budget = MAX_STORAGE_FLOW_WORK;
        while let Some(id) = pending.pop_front() {
            queued.remove(&id);
            let block = blocks[&id];
            if block.failure.is_some() {
                continue;
            }
            let mut output = inputs[&id].clone();
            budget = budget.checked_sub(block.instructions.len() + 1)?;
            for instruction in &block.instructions {
                self.transfer(instruction, &mut output, |_, _| {});
            }
            let successors = match &block.terminator {
                IrTerminator::Return(_) => [None, None],
                IrTerminator::Jump(target) => [Some(*target), None],
                IrTerminator::Branch { cond: IrOperand::Const(IrConst::Bool(test)), then_block, else_block } => {
                    [Some(if *test { *then_block } else { *else_block }), None]
                }
                IrTerminator::Branch { then_block, else_block, .. } => [Some(*then_block), Some(*else_block)],
            };
            for successor in successors.into_iter().flatten() {
                budget = budget.checked_sub(output.values().map(|dependencies| dependencies.len() + 1).sum())?;
                let changed = match inputs.entry(successor) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(output.clone());
                        true
                    }
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        budget = budget.checked_sub(entry.get().len())?;
                        join_readable_storage(entry.get_mut(), &output)
                    }
                };
                if changed && queued.insert(successor) {
                    pending.push_back(successor);
                }
            }
        }
        Some(inputs)
    }
}

// Every reachable predecessor must initialize the local. Each predecessor's
// parameter requirements still apply, even if the stored values differ.
fn join_readable_storage(incoming: &mut ReadableStorage, output: &ReadableStorage) -> bool {
    let mut changed = false;
    incoming.retain(|id, dependencies| {
        let Some(incoming_dependencies) = output.get(id) else {
            changed = true;
            return false;
        };
        let before = dependencies.len();
        dependencies.extend(incoming_dependencies);
        changed |= dependencies.len() != before;
        true
    });
    changed
}

fn compact_scalar_body<'a>(
    function: &'a IrFunction,
    candidates: &HashMap<&str, CompactScalarBody<'_>>,
    layouts: &FixedNominalLayouts,
) -> Option<CompactScalarBody<'a>> {
    let body = &function.body;
    if body.blocks.len() > MAX_SHARED_SCALAR_STEPS
        || !function.effects.is_empty()
        || !body.borrow_regions.is_empty()
        || !body.enforced_claims.is_empty()
        || !body.trusted_external_calls.is_empty()
        || !body.zk_origins.is_empty()
        || !function.return_type.as_ref().is_some_and(scalar)
        || function.params.iter().any(|param| {
            !(scalar(&param.ty) || fixed_nominal(&param.ty, layouts) || fixed_aggregate_value(&param.ty))
                || param.is_mut
                || param.is_ref
                || param.is_read_ref
                || param.source != ParamSource::Default
        })
    {
        return None;
    }
    if let [block] = body.blocks.as_slice()
        && block.failure.is_none()
        && let IrTerminator::Return(returned) = &block.terminator
        && let Some((_, IrCallTarget::Function(name), args)) = forwarding_call(block, returned.as_ref())
        && forwarding_arguments(&function.params, args).is_some()
    {
        let callee = candidates.get(name.as_str())?;
        return Some(CompactScalarBody { steps: callee.steps, callees: vec![name.as_str()], shared: true });
    }
    let reachable = effective_reachable_blocks(body);
    let mut steps = 0;
    let mut callees = Vec::new();
    let mut has_branch = false;
    let mut has_projection = false;
    let mut uses_wide = function.return_type == Some(IrType::U128) || function.params.iter().any(|param| param.ty == IrType::U128);
    for block in body.blocks.iter().filter(|block| reachable.contains(&block.id)) {
        steps += block.instructions.len() + 1;
        if steps > MAX_SHARED_SCALAR_STEPS || (block.failure.is_some() && !block.instructions.is_empty()) {
            return None;
        }
        for instruction in &block.instructions {
            visit_instruction_types(instruction, |ty| {
                uses_wide |= *ty == IrType::U128;
                (scalar(ty) || fixed_nominal(ty, layouts) || fixed_aggregate_value(ty)).then_some(()).ok_or(())
            })
            .ok()?;
            if let IrInstruction::Call { func: IrCallTarget::Function(name), dest: Some(_), .. } = instruction {
                // Reserve the child's expanded cost before picking either
                // plan. A repeated edge pays for each copy of the callee.
                steps += candidates.get(name.as_str())?.steps;
                if steps > MAX_SHARED_SCALAR_STEPS {
                    return None;
                }
                callees.push(name.as_str());
                continue;
            }
            if let IrInstruction::FieldAccess { dest, obj, .. } = instruction
                && (scalar(&dest.ty) || fixed_nominal(&dest.ty, layouts) || fixed_aggregate_value(&dest.ty))
                && (fixed_nominal(&obj.ty(), layouts) || fixed_aggregate_value(&obj.ty()))
            {
                has_projection = true;
                continue;
            }
            if let IrInstruction::Index { arr, .. } = instruction
                && matches!(arr.ty(), IrType::Array(_, _))
                && fixed_aggregate_value(&arr.ty())
            {
                has_projection = true;
                continue;
            }
            if let IrInstruction::EnumTag { enum_name, .. } | IrInstruction::EnumPayload { enum_name, .. } = instruction
                && layouts.enums.contains(enum_name)
            {
                has_projection = true;
                continue;
            }
            if !matches!(
                instruction,
                IrInstruction::LoadConst { .. }
                    | IrInstruction::Move { .. }
                    | IrInstruction::Binary { .. }
                    | IrInstruction::Unary { op: UnaryOp::Neg | UnaryOp::Not, .. }
            ) {
                return None;
            }
            if let IrInstruction::Move { dest, src } = instruction
                && (!scalar(&dest.ty) || checked_cast_range(&src.ty(), &dest.ty).is_some())
            {
                return None;
            }
        }
        has_branch |=
            matches!(&block.terminator, IrTerminator::Branch { cond, .. } if !matches!(cond, IrOperand::Const(IrConst::Bool(_))));
    }
    // Standalone wide leaves and single native operations use their existing
    // cost paths until they are needed by a shared compact caller.
    let shared = has_branch || has_projection || !callees.is_empty() || (reachable.len() == 1 && !uses_wide && steps > 2);
    Some(CompactScalarBody { steps, callees, shared })
}

pub(super) struct InlineTypes<'a> {
    pub(super) records: &'a HashSet<&'a str>,
    pub(super) allocated_owners: &'a HashSet<&'a str>,
    pub(super) owns_arena: bool,
}

impl InlineTypes<'_> {
    fn private_owner_type(&self, ty: &IrType) -> bool {
        self.owns_arena && matches!(ty, IrType::Named(name) if self.allocated_owners.contains(name.as_str()))
    }

    fn allows_private_arena_instruction(&self, instruction: &IrInstruction) -> bool {
        match instruction {
            IrInstruction::AllocatedValue(op) if op.operation == allocated::AllocatedOperation::New => {
                op.dest.as_ref().is_some_and(|dest| self.private_owner_type(&dest.ty))
            }
            IrInstruction::AllocatedValue(op) => op.owner.as_ref().is_some_and(|owner| self.private_owner_type(&owner.ty())),
            IrInstruction::Unary { op: UnaryOp::Ref, operand, .. } => self.private_owner_type(&operand.ty()),
            _ => false,
        }
    }
}

pub(super) struct InlineControlFlow {
    materialized_branches: Vec<IrMaterializedBranch>,
    blocks: Vec<IrBlock>,
    parameters: Vec<IrParam>,
    locals: BTreeMap<usize, IrVar>,
    mutable_locals: HashSet<usize>,
    cast_sources: HashSet<usize>,
    expanded_calls: HashSet<(BlockId, usize)>,
    call_aliases: HashSet<usize>,
    tail_result: Option<usize>,
    projection_aliases: HashSet<usize>,
    borrows: InlineBorrows,
    returns: usize,
    reenters: bool,
}

impl InlineControlFlow {
    pub(super) fn plan(
        function: &IrFunction,
        types: InlineTypes<'_>,
        result: &IrType,
        helpers: &InlineHelpers,
        limit: usize,
    ) -> Option<(Self, InlineCost)> {
        let body = &function.body;
        let records = types.records;

        let entry = body.blocks.first()?.id;
        let reachable = effective_reachable_blocks(body);
        let parameters = &function.params;
        let mut locals = BTreeMap::new();
        let mut mutable_locals = parameters.iter().filter(|param| param.is_mut).map(|param| param.binding.id).collect::<HashSet<_>>();
        let mut written = HashSet::new();
        let mut blocks = Vec::new();
        let mut cast_sources = HashSet::new();
        let mut expanded_calls = HashSet::new();
        let mut call_aliases = HashSet::new();
        let mut projection_aliases = HashSet::new();
        let mut cost = InlineCost::default();
        cost.add_steps(parameters.iter().filter(|param| param.is_mut).count(), limit)?;
        let mut returns = 0;
        let mut reenters = false;
        let visit = |var: &IrVar, locals: &mut BTreeMap<usize, IrVar>| {
            let parameter = parameters.iter().any(|param| param.binding.id == var.id);
            let allowed = replay_type(&var.ty, records)
                || types.private_owner_type(&var.ty)
                || matches!(&var.ty, IrType::Ref(inner) if parameter || types.private_owner_type(inner));
            if !allowed {
                return Err(());
            }
            if !parameter {
                locals.entry(var.id).or_insert_with(|| var.clone());
            }
            Ok(())
        };
        for block in body.blocks.iter().filter(|block| reachable.contains(&block.id)) {
            cost.add_steps(block.instructions.len() + 1, limit)?;
            for (index, instruction) in block.instructions.iter().enumerate() {
                if !reference_uses_are_read_only(instruction) && !types.allows_private_arena_instruction(instruction) {
                    return None;
                }
                if let IrInstruction::Call { func: IrCallTarget::Runtime(helper), args, .. } = instruction
                    && !inline_runtime_call(*helper, args, records)
                {
                    return None;
                }
                let dest = match instruction {
                    IrInstruction::Call { dest, func: IrCallTarget::Runtime(_) | IrCallTarget::Function(_), .. } => dest.as_ref(),
                    IrInstruction::AllocatedValue(op) => op.dest.as_ref(),
                    _ => Some(value_destination(instruction)?),
                };
                if let IrInstruction::Call { func: IrCallTarget::Function(target), args, .. } = instruction
                    && helpers.nested_call(target, call_result_type(dest), args, records, &mut cost, limit)? == CallInlining::Expand
                {
                    expanded_calls.insert((block.id, index));
                }
                if let Some(dest) = dest {
                    if !written.insert(dest.id) {
                        mutable_locals.insert(dest.id);
                    }
                    if matches!(instruction, IrInstruction::FieldAccess { obj: IrOperand::Var(object), .. }
                        if parameters.iter().any(|param| param.binding.id == object.id && !param.is_mut))
                        && !locals.contains_key(&dest.id)
                        && parameters.iter().all(|param| param.binding.id != dest.id)
                    {
                        projection_aliases.insert(dest.id);
                    }
                    // Substitute a call result only when this is its first
                    // definition and no earlier instruction observes it.
                    if expanded_calls.contains(&(block.id, index))
                        && !locals.contains_key(&dest.id)
                        && parameters.iter().all(|param| param.binding.id != dest.id)
                    {
                        call_aliases.insert(dest.id);
                    } else {
                        call_aliases.remove(&dest.id);
                    }
                    if let IrInstruction::Move { src: IrOperand::Var(source), .. } = instruction
                        && checked_cast_range(&source.ty, &dest.ty).is_some()
                        && parameters.iter().any(|param| param.binding.id == source.id && !param.is_mut)
                    {
                        cast_sources.insert(source.id);
                    }
                    if parameters.iter().any(|param| param.binding.id == dest.id && !param.is_mut) {
                        return None;
                    }
                }
                visit_instruction_variables(instruction, |var| visit(var, &mut locals)).ok()?;
            }
            let mut block = block.clone();
            if block.failure.is_some() {
                block.terminator = IrTerminator::Return(None);
            } else {
                if let IrTerminator::Branch { cond: IrOperand::Const(IrConst::Bool(value)), then_block, else_block } =
                    &block.terminator
                {
                    block.terminator = IrTerminator::Jump(if *value { *then_block } else { *else_block });
                }
                match &block.terminator {
                    IrTerminator::Jump(target) => reenters |= *target == entry,
                    IrTerminator::Branch { cond, then_block, else_block } => {
                        reenters |= *then_block == entry || *else_block == entry;
                        if let IrOperand::Var(var) = cond {
                            visit(var, &mut locals).ok()?;
                        }
                    }
                    IrTerminator::Return(value) => {
                        if value.as_ref().map_or(IrType::Unit, IrOperand::ty) != *result {
                            return None;
                        }
                        if let Some(IrOperand::Var(var)) = value {
                            visit(var, &mut locals).ok()?;
                        }
                        returns += 1;
                    }
                }
            }
            blocks.push(block);
        }
        cost.add_steps(cast_sources.len(), limit)?;
        let owned_locals = types.owns_arena.then_some(&locals);
        let borrows = InlineBorrows::plan(function, &blocks, types.allocated_owners, owned_locals)?;
        projection_aliases.retain(|id| !mutable_locals.contains(id) && borrows.is_empty());
        // An expanded multi-return child produces a fresh Boolean join
        // slot. When its only definition is a tail call, the enclosing
        // returns are disjoint from the child's execution and can share
        // that slot. Replay installs the alias before binding the return.
        let tail_result = if returns > 1 && *result == IrType::Bool && borrows.is_empty() {
            blocks.iter().find_map(|block| {
                let IrTerminator::Return(Some(IrOperand::Var(value))) = &block.terminator else { return None };
                let IrInstruction::Call { dest: Some(dest), func: IrCallTarget::Function(target), .. } = block.instructions.last()?
                else {
                    return None;
                };
                (value.id == dest.id
                    && call_aliases.contains(&dest.id)
                    && matches!(&helpers.plans.get(target)?.body, InlineBody::ControlFlow(child) if child.returns > 1))
                .then_some(dest.id)
            })
        } else {
            None
        };
        if let Some(id) = tail_result {
            locals.remove(&id);
        }
        (returns > 0).then_some((
            Self {
                materialized_branches: body.materialized_branches.clone(),
                blocks,
                parameters: parameters.clone(),
                locals,
                mutable_locals,
                cast_sources,
                expanded_calls,
                call_aliases,
                tail_result,
                projection_aliases,
                borrows,
                returns,
                reenters,
            },
            cost,
        ))
    }
}

fn value_destination(instruction: &IrInstruction) -> Option<&IrVar> {
    match instruction {
        IrInstruction::LoadConst { dest, .. }
        | IrInstruction::Move { dest, .. }
        | IrInstruction::Binary { dest, .. }
        | IrInstruction::Unary { dest, op: UnaryOp::Neg | UnaryOp::Not | UnaryOp::Deref | UnaryOp::Ref, .. }
        | IrInstruction::FieldAccess { dest, .. }
        | IrInstruction::Tuple { dest, .. }
        | IrInstruction::EnumConstruct { dest, .. }
        | IrInstruction::EnumTag { dest, .. }
        | IrInstruction::Call { dest: Some(dest), func: IrCallTarget::Runtime(_) | IrCallTarget::Function(_), .. }
        | IrInstruction::EnumPayload { dest, .. } => Some(dest),
        IrInstruction::AllocatedValue(op) => op.dest.as_ref(),
        IrInstruction::Index { dest, arr, .. } if matches!(arr.ty(), IrType::Array(_, _)) => Some(dest),
        _ => None,
    }
}

/// A suspended CFG replay owns its variable map and its unresolved exits.
/// The caller resumes at the block returned by its nested replay.
pub(super) struct ControlFlowReplay {
    helper: Arc<InlineHelper>,
    parameters: HashMap<usize, IrOperand>,
    locals: HashMap<usize, IrVar>,
    mutable_locals: Vec<usize>,
    entry: BlockId,
    mapped: HashMap<BlockId, BlockId>,
    exits: Vec<(BlockId, usize)>,
    block_index: usize,
    next_instruction: usize,
    pending_call: Option<(Option<usize>, usize)>,
    borrows: BorrowReplay,
}

impl ControlFlowReplay {
    pub(super) fn new(
        generator: &mut IrGenerator<'_>,
        invocation: InlineInvocation,
        active: &mut BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> Self {
        let InlineBody::ControlFlow(plan) = &invocation.plan.body else { unreachable!("CFG replay owns a control-flow plan") };
        let mut locals =
            plan.locals.iter().map(|(id, var)| (*id, generator.new_var(&var.name, var.ty.clone()))).collect::<HashMap<_, _>>();
        let borrows = BorrowReplay::new(&plan.borrows, &invocation.arguments, Some(&locals), generator);
        let mut parameters = HashMap::new();
        for (index, (param, argument)) in plan.parameters.iter().zip(invocation.arguments).enumerate() {
            let id = param.binding.id;
            // The typed narrowing proof binds the tested local to the move
            // in the success block, including when the caller supplied a literal.
            if param.is_mut || (plan.cast_sources.contains(&id) && matches!(argument, IrOperand::Const(_))) {
                let local = if invocation.owned_arguments.contains(&index)
                    && let IrOperand::Var(value) = &argument
                {
                    value.clone()
                } else {
                    generator.materialize_owned_operand(&param.name, argument, generator.block_mut(blocks, *active))
                };
                locals.insert(id, local);
            } else {
                parameters.insert(id, argument);
            }
        }
        let mutable_locals = plan.mutable_locals.iter().map(|id| locals[id].id).collect::<Vec<_>>();
        generator.mutable_local_ids.extend(mutable_locals.iter().copied());
        if plan.reenters {
            let entry = generator.push_block(blocks);
            generator.block_mut(blocks, *active).terminator = IrTerminator::Jump(entry);
            *active = entry;
        }
        let exits = Vec::with_capacity(plan.blocks.len());
        Self {
            helper: invocation.plan,
            parameters,
            locals,
            mutable_locals,
            entry: *active,
            mapped: HashMap::new(),
            exits,
            block_index: 0,
            next_instruction: 0,
            pending_call: None,
            borrows,
        }
    }

    fn bind(&self, operand: &IrOperand) -> IrOperand {
        match operand {
            IrOperand::Var(var) => {
                self.parameters.get(&var.id).cloned().unwrap_or_else(|| IrOperand::Var(self.locals[&var.id].clone()))
            }
            IrOperand::Const(value) => IrOperand::Const(value.clone()),
        }
    }

    pub(super) fn resume(
        &mut self,
        generator: &mut IrGenerator<'_>,
        active: &mut BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> ReplayProgress {
        let InlineBody::ControlFlow(plan) = &self.helper.body else { unreachable!("CFG replay owns a control-flow plan") };
        // Lay out nested continuations next to their call sites. Resolve
        // the enclosing branches only after allocating their targets.
        while let Some(original) = plan.blocks.get(self.block_index) {
            if self.next_instruction == 0 {
                *active = if self.block_index == 0 { self.entry } else { generator.push_block(blocks) };
                self.mapped.insert(original.id, *active);
            }
            loop {
                let index = self.next_instruction;
                let source = (original.id, index);
                if !plan.borrows.is_empty() {
                    let target = (*active, generator.block_mut(blocks, *active).instructions.len());
                    self.borrows.apply(&plan.borrows, source, target, generator);
                }
                let Some(instruction) = original.instructions.get(index) else { break };
                self.next_instruction += 1;
                let bind = |arg: &IrOperand| {
                    if let IrOperand::Var(var) = arg
                        && let Some(loan) = plan.borrows.operand(var, source)
                    {
                        return self.borrows.operands[loan].clone();
                    }
                    self.bind(arg)
                };
                match instruction {
                    IrInstruction::Call { dest, func: IrCallTarget::Function(target), args }
                        if plan.expanded_calls.contains(&(original.id, index)) =>
                    {
                        let call = InlineInvocation {
                            plan: generator.inline_helpers.plans[target].clone(),
                            arguments: args.iter().map(bind).collect(),
                            owned_arguments: Vec::new(),
                        };
                        self.pending_call = Some((dest.as_ref().map(|dest| dest.id), generator.var_counter));
                        return ReplayProgress::Invoke(call);
                    }
                    IrInstruction::Call { dest, func, args } => {
                        let arguments = args
                            .iter()
                            .map(|arg| {
                                generator.materialize_retained_argument(bind(arg), &arg.ty(), generator.block_mut(blocks, *active))
                            })
                            .collect();
                        generator.block_mut(blocks, *active).instructions.push(IrInstruction::Call {
                            dest: dest.as_ref().map(|dest| self.locals[&dest.id].clone()),
                            func: func.clone(),
                            args: arguments,
                        });
                    }
                    IrInstruction::AllocatedValue(op) => {
                        let mut replayed = op.clone();
                        replayed.dest = op.dest.as_ref().map(|dest| self.locals[&dest.id].clone());
                        replayed.owner = op.owner.as_ref().map(&bind);
                        let block = generator.block_mut(blocks, *active);
                        replayed.args = generator.inline_allocated_arguments(op.args.iter().map(|arg| (bind(arg), arg.ty())), block);
                        block.instructions.push(IrInstruction::AllocatedValue(replayed));
                    }
                    IrInstruction::FieldAccess { dest, obj, field } if plan.projection_aliases.contains(&dest.id) => {
                        let object = bind(obj);
                        if let Some(projected) = generator.known_immutable_field(&object, field, &dest.ty) {
                            self.locals.insert(dest.id, projected.clone());
                        } else {
                            generator.block_mut(blocks, *active).instructions.push(IrInstruction::FieldAccess {
                                dest: self.locals[&dest.id].clone(),
                                obj: object,
                                field: field.clone(),
                            });
                        }
                    }
                    IrInstruction::Index { dest, arr, idx } => generator.emit_array_index(
                        self.locals[&dest.id].clone(),
                        bind(arr),
                        bind(idx),
                        generator.block_mut(blocks, *active),
                    ),
                    _ => generator.block_mut(blocks, *active).instructions.push(remap(instruction, &self.locals, &bind)),
                }
            }
            generator.block_mut(blocks, *active).failure = original.failure.clone();
            if original.failure.is_none() {
                self.exits.push((*active, self.block_index));
            }
            self.block_index += 1;
            self.next_instruction = 0;
        }
        let (value, continuation) = self.finish(generator, blocks);
        *active = continuation;
        ReplayProgress::Return(value)
    }

    pub(super) fn accept(&mut self, generator: &IrGenerator<'_>, value: IrOperand, active: BlockId, blocks: &mut [IrBlock]) {
        let (dest, first_callee_local) = self.pending_call.take().expect("CFG replay suspended at a call");
        let Some(dest) = dest else { return };
        let InlineBody::ControlFlow(plan) = &self.helper.body else { unreachable!("CFG replay owns a control-flow plan") };
        if let IrOperand::Var(var) = &value
            && var.id >= first_callee_local
            && plan.call_aliases.contains(&dest)
        {
            self.locals.insert(dest, var.clone());
        } else {
            generator
                .block_mut(blocks, active)
                .instructions
                .push(IrInstruction::Move { dest: self.locals[&dest].clone(), src: value });
        }
    }

    fn finish(&mut self, generator: &mut IrGenerator<'_>, blocks: &mut Vec<IrBlock>) -> (IrOperand, BlockId) {
        let InlineBody::ControlFlow(plan) = &self.helper.body else { unreachable!("CFG replay owns a control-flow plan") };
        let result = &self.helper.result;
        let join = (plan.returns > 1).then(|| generator.push_block(blocks));
        let output = join.filter(|_| *result != IrType::Unit).map(|_| {
            plan.tail_result.map_or_else(|| generator.new_var("inline_return", result.clone()), |id| self.locals[&id].clone())
        });
        let mut returned = (output.clone().map_or(IrOperand::Const(IrConst::Unit), IrOperand::Var), join.unwrap_or(self.entry));
        for &(id, index) in &self.exits {
            let block = generator.block_mut(blocks, id);
            block.terminator = match &plan.blocks[index].terminator {
                IrTerminator::Jump(target) => IrTerminator::Jump(self.mapped[target]),
                IrTerminator::Branch { cond, then_block, else_block } => IrTerminator::Branch {
                    cond: self.bind(cond),
                    then_block: self.mapped[then_block],
                    else_block: self.mapped[else_block],
                },
                IrTerminator::Return(value) => {
                    let value = value.as_ref().map_or(IrOperand::Const(IrConst::Unit), |operand| self.bind(operand));
                    if let Some(join) = join {
                        if let Some(dest) = &output
                            && !matches!(&value, IrOperand::Var(var) if var.id == dest.id)
                        {
                            block.instructions.push(IrInstruction::Move { dest: dest.clone(), src: value });
                        }
                        IrTerminator::Jump(join)
                    } else {
                        returned = (value, id);
                        continue;
                    }
                }
            };
        }
        // Keep the decision graph attached to a replayed Boolean. The
        // caller can fuse its sole consumer only after it has been lowered.
        // Literal branch pruning may have removed part of the original graph.
        generator.materialized_branches.extend(plan.materialized_branches.iter().filter_map(|branch| {
            Some(IrMaterializedBranch {
                start: *self.mapped.get(&branch.start)?,
                on_true: *self.mapped.get(&branch.on_true)?,
                on_false: *self.mapped.get(&branch.on_false)?,
                join: *self.mapped.get(&branch.join)?,
                result: self.locals.get(&branch.result)?.id,
            })
        }));
        if !plan.borrows.is_empty() {
            let continuation = (returned.1, generator.block_mut(blocks, returned.1).instructions.len());
            self.borrows.finish(&plan.borrows, continuation, generator);
        }
        // The caller can keep the result, but facts from before a private
        // local's mutation no longer describe it.
        for id in self.mutable_locals.drain(..) {
            generator.mutable_local_ids.remove(&id);
            generator.invalidate_local_value_projections(id);
            generator.record_update_copied_fields.remove(&id);
        }
        returned
    }
}

fn remap(instruction: &IrInstruction, locals: &HashMap<usize, IrVar>, bind: &impl Fn(&IrOperand) -> IrOperand) -> IrInstruction {
    let dest = locals[&value_destination(instruction).expect("admitted inline instruction").id].clone();
    match instruction {
        IrInstruction::LoadConst { value, .. } => IrInstruction::LoadConst { dest, value: value.clone() },
        IrInstruction::Move { src, .. } => IrInstruction::Move { dest, src: bind(src) },
        IrInstruction::Binary { op, left, right, .. } => IrInstruction::Binary { dest, op: *op, left: bind(left), right: bind(right) },
        IrInstruction::Unary { op, operand, .. } => {
            let operand = bind(operand);
            if *op == UnaryOp::Deref && operand.ty() == dest.ty {
                IrInstruction::Move { dest, src: operand }
            } else {
                IrInstruction::Unary { dest, op: *op, operand }
            }
        }
        IrInstruction::FieldAccess { obj, field, .. } => IrInstruction::FieldAccess { dest, obj: bind(obj), field: field.clone() },
        IrInstruction::Tuple { fields, .. } => IrInstruction::Tuple { dest, fields: fields.iter().map(bind).collect() },
        IrInstruction::EnumConstruct { enum_name, variant, fields, .. } => IrInstruction::EnumConstruct {
            dest,
            enum_name: enum_name.clone(),
            variant: variant.clone(),
            fields: fields.iter().map(bind).collect(),
        },
        IrInstruction::EnumTag { operand, enum_name, .. } => {
            IrInstruction::EnumTag { dest, operand: bind(operand), enum_name: enum_name.clone() }
        }
        IrInstruction::EnumPayload { operand, enum_name, variant, field_index, .. } => IrInstruction::EnumPayload {
            dest,
            operand: bind(operand),
            enum_name: enum_name.clone(),
            variant: variant.clone(),
            field_index: *field_index,
        },
        _ => unreachable!("checked by value_destination"),
    }
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[test]
    fn storage_join_requires_all_incoming_edges_and_parameter_proofs() {
        let mut incoming = ReadableStorage::from([(1, BTreeSet::from([0])), (2, BTreeSet::new()), (3, BTreeSet::new())]);
        let other = ReadableStorage::from([(1, BTreeSet::from([1])), (3, BTreeSet::from([2])), (4, BTreeSet::new())]);

        assert!(join_readable_storage(&mut incoming, &other));
        assert_eq!(incoming, ReadableStorage::from([(1, BTreeSet::from([0, 1])), (3, BTreeSet::from([2]))]));
        assert!(!join_readable_storage(&mut incoming, &other));
    }
}
