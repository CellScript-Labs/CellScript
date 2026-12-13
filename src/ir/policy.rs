//! Type-group entry binding for an explicitly selected artifact policy.
//!
//! This pass does not change ordinary entry compilation. It validates the
//! retained callable graph before committing any export binding changes. A
//! called action is not an entry wrapper, and an ordinary helper does not carry
//! a physical Cell-origin ABI merely because it has a type. Supported
//! verification failures terminate execution rather than become return values.

use super::*;
use crate::artifact::{ArtifactContext, ArtifactDeclaration, ArtifactDispatch, EntryCellBindings, EntryCoverage};
use cellscript_artifact_checker::counted_loops::{self, Limit, Write};

const MAX_COMMON_CALL_DEPTH: usize = 256;
const MAX_COMMON_CALLEE_BLOCKS: usize = 262_144;

struct PolicyLayouts<'a> {
    fixed: aggregate_storage::FixedNominalLayouts,
    enums: &'a HashMap<String, IrEnumLayout>,
}

pub(super) fn validate_artifact_selection(module: &IrModule, declaration: &ArtifactDeclaration) -> Result<()> {
    if declaration.canonicalized()? != *declaration {
        return Err(policy_error("selected artifact declaration is not numerically canonical"));
    }
    for name in declaration.actions.iter().map(|export| &export.action).chain(&declaration.common_checks) {
        let count = module.items.iter().filter(|item| matches!(item, IrItem::Action(action) if action.name == *name)).count();
        if count != 1 {
            return Err(policy_error(format!("selected artifact action '{name}' must identify exactly one retained action")));
        }
    }
    // Revalidation never mutates the module and never invokes entry selection
    // recursively. A forged or stale artifact choice must not silently repair
    // an absolute Cell plan during metadata or machine-code generation.
    let mut validated = module.clone();
    bind_artifact_policy(&mut validated, declaration)?;
    for (original, rebound) in module.items.iter().zip(&validated.items) {
        if let (IrItem::Action(original), IrItem::Action(rebound)) = (original, rebound)
            && (original.body.cell_bindings != rebound.body.cell_bindings || original.entry_cells != rebound.entry_cells)
        {
            return Err(policy_error(format!(
                "selected artifact action '{}' has a stale physical binding plan or trigger",
                original.name
            )));
        }
    }
    Ok(())
}

pub(crate) fn bind_artifact_policy(module: &mut IrModule, declaration: &ArtifactDeclaration) -> Result<()> {
    declaration.validate()?;
    if declaration.dispatch != ArtifactDispatch::PolicyWitnessV1 {
        return Err(policy_error("the policy adapter requires policy-witness-v1 dispatch"));
    }
    let layout = declaration.layout.as_deref();
    let cell_types = cell_types_for_entry(module, layout)?;
    let actions = module
        .items
        .iter()
        .filter_map(|item| match item {
            IrItem::Action(action) => Some((action.name.as_str(), action)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let helpers = module
        .items
        .iter()
        .filter_map(|item| match item {
            IrItem::Function(helper) => Some((helper.name.as_str(), helper)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let mut exports = BTreeSet::new();
    let mut tags = BTreeSet::new();
    let mut staged = BTreeMap::new();
    for export in &declaration.actions {
        if !exports.insert(export.action.as_str()) || !tags.insert(export.tag) {
            return Err(policy_error("export action names and dispatch tags must be unique"));
        }
        let action = actions
            .get(export.action.as_str())
            .ok_or_else(|| policy_error(format!("export '{}' must name a retained action", export.action)))?;
        let bindings = if let Some(resource) = layout {
            fixed_group_bindings(action, resource, &cell_types)?
        } else {
            validate_unit_export(action)?;
            if action.body.cell_bindings.iter().any(|binding| binding.membership == IrCellMembership::CurrentTypeGroup) {
                return Err(policy_error(format!("action '{}' has fixed group roles under action-defined coverage", action.name)));
            }
            action.body.cell_bindings.clone()
        };
        staged.insert(export.action.clone(), bindings);
    }
    if exports.is_empty() {
        return Err(policy_error("a policy artifact requires at least one exported action"));
    }
    let mut common_checks = BTreeSet::new();
    let mut common_suffix_depths = BTreeMap::new();
    for name in &declaration.common_checks {
        if exports.contains(name.as_str()) || !common_checks.insert(name.as_str()) {
            return Err(policy_error(format!("common check '{name}' must be unique and must not also be exported")));
        }
        let action = actions.get(name.as_str()).ok_or_else(|| policy_error(format!("common check '{name}' must name an action")))?;
        validate_common_check(action)?;
        // Run before any recursive callable-ABI traversal. This is a common
        // policy restriction, not a new limit on ordinary/scoped exports.
        validate_common_call_depth(&action.body, &action.name, &actions, &helpers, &mut BTreeSet::new(), &mut common_suffix_depths)?;
    }
    let layouts = PolicyLayouts { fixed: fixed_nominal_layouts(module), enums: &module.enum_layouts };
    for (entries, fixed_values) in [(exports, Some(&layouts)), (common_checks, None)] {
        let mut visited = BTreeSet::new();
        let mut active = BTreeSet::new();
        for name in entries {
            validate_calls(
                &actions[name].body,
                name,
                fixed_values.is_some(),
                fixed_values,
                &actions,
                &helpers,
                &cell_types,
                module,
                &mut visited,
                &mut active,
            )?;
        }
    }
    // No partial rebinding on error: metadata and the emitter must observe the
    // same complete, validated plan.
    for item in &mut module.items {
        if let IrItem::Action(action) = item
            && let Some(bindings) = staged.remove(&action.name)
        {
            action.body.cell_bindings = bindings;
            action.entry_cells = Some(resolved_entry_cells(declaration));
        }
    }
    Ok(())
}

impl IrAction {
    pub(super) fn is_lock_and_type(&self) -> bool {
        self.entry_cells.as_ref().is_some_and(|cells| matches!(cells.context, ArtifactContext::LockAndType {}))
    }
}

// A shared status entry uses only transaction-wide state. The transitive
// effect set includes reads and process operations performed by helpers.
pub(super) fn validate_lock_and_type(module: &IrModule, action: &IrAction, cells: &IrEntryCells) -> Result<()> {
    use cellscript_artifact_checker::effect_facts::ContextSource;
    if !matches!(&module.entry_selection, IrEntrySelection::Action(name) if name == &action.name)
        || !matches!(
            cells,
            IrEntryCells {
                context: ArtifactContext::LockAndType {},
                bindings: EntryCellBindings::TransactionAbsolute,
                coverage: EntryCoverage::ActionDefined,
                layout: None,
            }
        )
        || !action.params.is_empty()
        || action.return_type != Some(IrType::U64)
        || !action.body.cell_bindings.is_empty()
        || !action.effects.lifecycle_ops().is_empty()
        || !action.effects.process_ops().is_empty()
        || action.effects.context_reads().iter().any(|read| {
            matches!(read.source, ContextSource::GroupInput | ContextSource::GroupOutput | ContextSource::Parameter { .. })
        })
    {
        return Err(policy_error("lock-and-type requires a parameterless u64 status action with transaction-wide reads only"));
    }
    Ok(())
}

pub(crate) fn bind_single_entry_cells(module: &mut IrModule, declaration: &ArtifactDeclaration) -> Result<()> {
    let name = declaration.entry.as_deref().ok_or_else(|| policy_error("single-entry requires an action"))?;
    let index = module
        .items
        .iter()
        .position(|item| matches!(item, IrItem::Action(action) if action.name == name))
        .ok_or_else(|| policy_error(format!("single-entry action '{name}' is missing")))?;
    let IrItem::Action(action) = &module.items[index] else { unreachable!("selected an action above") };
    let cells = resolved_entry_cells(declaration);
    if matches!(cells.context, ArtifactContext::LockAndType {}) {
        validate_lock_and_type(module, action, &cells)?;
    }
    let group_bindings = declaration
        .layout
        .as_deref()
        .map(|layout| fixed_group_bindings(action, layout, &cell_types_for_entry(module, Some(layout))?))
        .transpose()?;
    let IrItem::Action(action) = &mut module.items[index] else { unreachable!("selected an action above") };
    if let Some(bindings) = group_bindings {
        action.body.cell_bindings = bindings;
    }
    action.entry_cells = Some(cells);
    Ok(())
}

fn resolved_entry_cells(declaration: &ArtifactDeclaration) -> IrEntryCells {
    IrEntryCells {
        context: declaration.context.clone(),
        bindings: declaration.bindings,
        coverage: declaration.coverage,
        layout: declaration.layout.clone(),
    }
}

fn cell_types_for_entry<'a>(module: &'a IrModule, fixed_layout: Option<&str>) -> Result<BTreeSet<&'a str>> {
    let schemas = module
        .items
        .iter()
        .filter_map(|item| match item {
            IrItem::TypeDef(schema) => Some(schema),
            _ => None,
        })
        .chain(module.external_type_defs.iter());
    let mut matching = 0;
    let mut cell_types = BTreeSet::new();
    for schema in schemas {
        if cell_backed_kind(schema.kind) {
            cell_types.insert(schema.name.as_str());
            matching += usize::from(fixed_layout == Some(schema.name.as_str()));
        }
    }
    if let Some(resource) = fixed_layout
        && matching != 1
    {
        return Err(policy_error(format!("fixed-group layout '{resource}' must identify exactly one concrete Cell-backed schema")));
    }
    Ok(cell_types)
}

fn fixed_group_bindings(action: &IrAction, resource: &str, cell_types: &BTreeSet<&str>) -> Result<Vec<IrCellBinding>> {
    validate_fixed_action(action, resource, cell_types)?;
    let mut bindings = action.body.cell_bindings.clone();
    for binding in &mut bindings {
        binding.source = match binding.source {
            IrCellSource::Input | IrCellSource::GroupInput => IrCellSource::GroupInput,
            IrCellSource::Output | IrCellSource::GroupOutput => IrCellSource::GroupOutput,
            IrCellSource::CellDep => continue,
        };
        binding.membership = IrCellMembership::CurrentTypeGroup;
    }
    Ok(bindings)
}

fn policy_error(message: impl Into<String>) -> CompileError {
    CompileError::without_span(format!("Type group entry: {}", message.into())).with_code(crate::error::DiagnosticCode::E2101)
}

fn cell_backed_kind(kind: IrTypeKind) -> bool {
    matches!(kind, IrTypeKind::Resource)
}

fn named_schema(ty: &IrType) -> Option<&str> {
    match ty {
        IrType::Named(name) => Some(name),
        IrType::Ref(inner) | IrType::MutRef(inner) => named_schema(inner),
        _ => None,
    }
}

fn cell_parameter(param: &IrParam, cell_types: &BTreeSet<&str>) -> bool {
    named_schema(&param.ty).is_some_and(|name| cell_types.contains(name))
        || matches!(param.ty, IrType::Ref(_) | IrType::MutRef(_))
        || param.is_ref
        || param.is_read_ref
}

fn has_lifecycle(body: &IrBody) -> bool {
    !body.consume_set.is_empty() || !body.create_set.is_empty() || !body.mutate_set.is_empty() || !body.write_intents.is_empty()
}

fn lifecycle_instruction(instruction: &IrInstruction) -> bool {
    matches!(
        instruction,
        IrInstruction::Consume { .. }
            | IrInstruction::Create { .. }
            | IrInstruction::Transfer { .. }
            | IrInstruction::Destroy { .. }
            | IrInstruction::Claim { .. }
            | IrInstruction::Settle { .. }
            | IrInstruction::CreateUnique { .. }
            | IrInstruction::ReplaceUnique { .. }
    )
}

fn validate_unit_export(action: &IrAction) -> Result<()> {
    if action.return_type.as_ref().is_some_and(|ty| !matches!(ty, IrType::Unit)) {
        return Err(policy_error(format!("export action '{}' must use the Unit action status contract", action.name)));
    }
    Ok(())
}

fn validate_fixed_action(action: &IrAction, resource: &str, cell_types: &BTreeSet<&str>) -> Result<()> {
    validate_unit_export(action)?;
    if !action.body.bounded_collection_ops.is_empty() {
        return Err(policy_error(format!("action '{}' mixes a fixed group policy with bounded Cell operations", action.name)));
    }
    let mut inputs = BTreeMap::new();
    let mut outputs = BTreeMap::new();
    let mut local_locations = BTreeMap::new();
    for binding in &action.body.cell_bindings {
        let source_kind = match binding.source {
            IrCellSource::Input | IrCellSource::GroupInput => 0,
            IrCellSource::Output | IrCellSource::GroupOutput => 1,
            IrCellSource::CellDep => 2,
        };
        if let Some(local_id) = binding.local_id
            && let Some(previous) = local_locations.insert(local_id, (source_kind, binding.ordinal))
            && previous != (source_kind, binding.ordinal)
        {
            return Err(policy_error(format!("action '{}' reuses local {local_id} for distinct physical Cells", action.name)));
        }
        if binding.source == IrCellSource::CellDep {
            if binding.role != IrCellBindingRole::ReadOnly || binding.membership != IrCellMembership::Unproven {
                return Err(policy_error(format!("action '{}' has a non-read-only or implicitly authenticated CellDep", action.name)));
            }
            continue;
        }
        if binding.ty != resource {
            return Err(policy_error(format!(
                "action '{}' cannot rebind '{}' of schema '{}' into type-group<{resource}>",
                action.name, binding.binding, binding.ty
            )));
        }
        let is_output = match binding.source {
            IrCellSource::Input | IrCellSource::GroupInput if binding.role != IrCellBindingRole::Output => false,
            IrCellSource::Output | IrCellSource::GroupOutput if binding.role == IrCellBindingRole::Output => true,
            _ => {
                return Err(policy_error(format!(
                    "action '{}' has an inconsistent source/role for '{}'",
                    action.name, binding.binding
                )))
            }
        };
        let slots = if is_output { &mut outputs } else { &mut inputs };
        if slots.insert(binding.ordinal, binding).is_some() {
            return Err(policy_error(format!("action '{}' aliases distinct roles at group ordinal {}", action.name, binding.ordinal)));
        }
    }
    if inputs.is_empty() && outputs.is_empty() {
        return Err(policy_error(format!(
            "action '{}' has a 0-to-0 group and cannot establish current Script membership",
            action.name
        )));
    }
    for (side, slots) in [("input", inputs), ("output", outputs)] {
        if slots.keys().copied().ne(0..slots.len()) {
            return Err(policy_error(format!("action '{}' requires dense, explicitly accounted group-{side} roles", action.name)));
        }
    }
    for param in &action.params {
        if param.source != ParamSource::LockArgs
            && cell_parameter(param, cell_types)
            && action.body.cell_binding_for_local(param.binding.id).is_none()
        {
            return Err(policy_error(format!(
                "action '{}' Cell parameter '{}' has no resolved physical binding",
                action.name, param.name
            )));
        }
    }
    validate_fixed_role_paths(action)
}

fn successors(block: &IrBlock) -> Vec<BlockId> {
    match block.terminator {
        IrTerminator::Return(_) => Vec::new(),
        IrTerminator::Jump(target) => vec![target],
        IrTerminator::Branch { then_block, else_block, .. } => vec![then_block, else_block],
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LifecycleRole {
    Input(usize),
    Output(usize),
}

fn lifecycle_roles(instruction: &IrInstruction) -> [Option<LifecycleRole>; 2] {
    let input = |operand: &IrOperand| match operand {
        IrOperand::Var(var) => Some(LifecycleRole::Input(var.id)),
        _ => None,
    };
    let output = |dest: &IrVar| Some(LifecycleRole::Output(dest.id));
    match instruction {
        IrInstruction::Consume { operand } | IrInstruction::Destroy { operand, .. } => [input(operand), None],
        IrInstruction::Create { dest, .. } | IrInstruction::CreateUnique { dest, .. } => [None, output(dest)],
        IrInstruction::ReplaceUnique { dest, operand, .. } => [input(operand), output(dest)],
        IrInstruction::Transfer { dest, operand, .. } | IrInstruction::Settle { dest, operand } => [input(operand), output(dest)],
        IrInstruction::Claim { dest, receipt } => [input(receipt), output(dest)],
        _ => [None, None],
    }
}

fn validate_fixed_role_paths(action: &IrAction) -> Result<()> {
    let name = &action.name;
    let body = &action.body;
    let Some(entry) = body.blocks.first() else { return Err(policy_error(format!("action '{name}' has no entry block"))) };
    let blocks: BTreeMap<_, _> = body.blocks.iter().map(|block| (block.id.0, block)).collect();
    let mut operations = BTreeMap::<LifecycleRole, BTreeMap<usize, usize>>::new();
    for block in &body.blocks {
        for instruction in &block.instructions {
            for role in lifecycle_roles(instruction).into_iter().flatten() {
                *operations.entry(role).or_default().entry(block.id.0).or_default() += 1;
            }
        }
    }
    // Each role has two states, unseen and accounted. Paths with different
    // lifecycle blocks can meet after accounting for the same physical role.
    for sites in operations.values() {
        let mut pending = vec![(entry.id.0, false)];
        let mut visited = BTreeSet::new();
        while let Some((id, accounted)) = pending.pop() {
            if !visited.insert((id, accounted)) {
                continue;
            }
            let block = blocks.get(&id).ok_or_else(|| policy_error(format!("action '{name}' has a missing lifecycle successor")))?;
            if block.failure.is_some() {
                continue;
            }
            let count = usize::from(accounted) + sites.get(&id).copied().unwrap_or_default();
            if count > 1 {
                return Err(policy_error(format!("action '{name}' has a repeated Cell lifecycle role")));
            }
            if count == 0 && matches!(block.terminator, IrTerminator::Return(_)) {
                return Err(policy_error(format!("action '{name}' has a branch-varying lifecycle role missing on an accepting path")));
            }
            pending.extend(successors(block).into_iter().map(|next| (next.0, count == 1)));
        }
    }
    Ok(())
}

fn validate_common_check(action: &IrAction) -> Result<()> {
    if action.body.blocks.len() > MAX_COMMON_CALLEE_BLOCKS {
        return Err(policy_error("policy common check has excessive blocks"));
    }
    if !action.params.is_empty()
        || action.return_type.as_ref().is_some_and(|ty| !matches!(ty, IrType::Unit))
        || has_lifecycle(&action.body)
        || !action.body.bounded_collection_ops.is_empty()
        || action.body.cell_bindings.iter().any(|binding| {
            binding.source != IrCellSource::CellDep
                || binding.role != IrCellBindingRole::ReadOnly
                || binding.membership != IrCellMembership::Unproven
        })
        || action.body.blocks.iter().flat_map(|block| &block.instructions).any(lifecycle_instruction)
    {
        return Err(policy_error(format!(
            "common check '{}' must be a zero-parameter Unit action with no lifecycle or input/output Cells; explicit read_ref dependencies and retained bounded scalar calls are allowed",
            action.name
        )));
    }
    Ok(())
}

fn validate_common_call_depth<'a>(
    body: &'a IrBody,
    owner: &'a str,
    actions: &BTreeMap<&str, &'a IrAction>,
    helpers: &BTreeMap<&str, &'a IrFunction>,
    active: &mut BTreeSet<&'a str>,
    suffix_depths: &mut BTreeMap<&'a str, usize>,
) -> Result<usize> {
    if active.contains(owner) {
        return Err(policy_error(format!("recursive policy call '{owner}' has no bounded failure-propagation contract")));
    }
    if let Some(depth) = suffix_depths.get(owner).copied() {
        if active.len() + depth > MAX_COMMON_CALL_DEPTH {
            return Err(policy_error("policy common call graph exceeds the call-depth bound of 256, including the common action"));
        }
        return Ok(depth);
    }
    if active.len() >= MAX_COMMON_CALL_DEPTH {
        return Err(policy_error("policy common call graph exceeds the call-depth bound of 256, including the common action"));
    }
    if body.blocks.len() > MAX_COMMON_CALLEE_BLOCKS {
        return Err(policy_error("policy common callee has excessive blocks"));
    }
    active.insert(owner);
    let mut longest_suffix = 1;
    for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
        let IrInstruction::Call { func: IrCallTarget::Function(func), .. } = instruction else { continue };
        let callee =
            actions.get(func.as_str()).map(|action| &action.body).or_else(|| helpers.get(func.as_str()).map(|helper| &helper.body));
        let Some(callee) = callee else {
            // The retained-call ABI validator rejects these separately. This
            // preflight must not invent an external body's depth or contract.
            continue;
        };
        let depth = validate_common_call_depth(callee, func, actions, helpers, active, suffix_depths)?;
        longest_suffix = longest_suffix.max(1 + depth);
    }
    active.remove(owner);
    suffix_depths.insert(owner, longest_suffix);
    Ok(longest_suffix)
}

#[allow(clippy::too_many_arguments)]
fn validate_calls<'a>(
    body: &IrBody,
    owner: &str,
    allow_unretained: bool,
    fixed_values: Option<&PolicyLayouts<'_>>,
    actions: &BTreeMap<&'a str, &'a IrAction>,
    helpers: &BTreeMap<&'a str, &'a IrFunction>,
    cell_types: &BTreeSet<&str>,
    module: &IrModule,
    visited: &mut BTreeSet<String>,
    active: &mut BTreeSet<String>,
) -> Result<()> {
    for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
        let IrInstruction::Call { func: IrCallTarget::Function(func), .. } = instruction else { continue };
        if active.contains(func) {
            return Err(policy_error(format!("recursive policy call '{func}' has no bounded failure-propagation contract")));
        }
        if visited.contains(func) {
            continue;
        }
        let callee_body = if let Some(callee) = actions.get(func.as_str()) {
            if has_lifecycle(&callee.body)
                || !callee.body.cell_bindings.is_empty()
                || !callee.body.bounded_collection_ops.is_empty()
                || callee.params.iter().any(|param| cell_parameter(param, cell_types))
            {
                return Err(policy_error(format!(
                    "'{owner}' calls Cell-bearing/stateful action '{func}'; entry bindings cannot be reused as a caller-bound Cell ABI"
                )));
            }
            validate_bounded_signature(func, &callee.params, callee.return_type.as_ref(), None)?;
            validate_bounded_body(func, &callee.body, helpers, actions, None)?;
            &callee.body
        } else if let Some(callee) = helpers.get(func.as_str()) {
            validate_bounded_signature(func, &callee.params, callee.return_type.as_ref(), fixed_values)?;
            validate_bounded_body(func, &callee.body, helpers, actions, fixed_values)?;
            &callee.body
        } else {
            if !allow_unretained || module.external_callable_abis.iter().any(|callee| callee.name == *func) {
                return Err(policy_error(format!("'{owner}' calls external '{func}' without a retained, failure-auditable body")));
            }
            // Export-owned builtins remain subject to the existing executable
            // surface classifier. They do not introduce another entry wrapper.
            continue;
        };
        active.insert(func.clone());
        validate_calls(callee_body, func, false, fixed_values, actions, helpers, cell_types, module, visited, active)?;
        active.remove(func.as_str());
        visited.insert(func.clone());
    }
    Ok(())
}

fn bounded_value_type(ty: &IrType) -> bool {
    matches!(ty, IrType::U8 | IrType::U16 | IrType::U32 | IrType::I32 | IrType::U64 | IrType::Bool | IrType::Unit)
        || matches!(ty, IrType::Ref(inner) if matches!(inner.as_ref(), IrType::Named(_)))
        || matches!(ty, IrType::Tuple(items) if items.is_empty())
}

fn fixed_record(ty: &IrType, layouts: Option<&PolicyLayouts<'_>>) -> bool {
    matches!(ty, IrType::Named(name) if layouts.is_some_and(|layouts| layouts.fixed.records.contains_key(name)))
}

fn unit_enum<'a>(ty: &IrType, layouts: Option<&PolicyLayouts<'a>>) -> Option<&'a IrEnumLayout> {
    let IrType::Named(name) = ty else { return None };
    layouts?.enums.get(name).filter(|layout| {
        !layout.contains_linear_payload
            && layout.tag_width == 1
            && layout.encoded_size == 1
            && !layout.variants.is_empty()
            && layout.variants.iter().all(|variant| variant.fields.is_empty() && variant.payload_width == 0)
    })
}

fn caller_value_type(ty: &IrType, layouts: Option<&PolicyLayouts<'_>>) -> bool {
    bounded_value_type(ty)
        || (layouts.is_some() && (matches!(ty, IrType::U128 | IrType::Hash | IrType::Address) || fixed_call_array(ty)))
        || fixed_record(ty, layouts)
        || unit_enum(ty, layouts).is_some()
}

fn fixed_call_array(ty: &IrType) -> bool {
    let IrType::Array(element, _) = ty else { return false };
    matches!(
        element.as_ref(),
        IrType::Hash
            | IrType::Address
            | IrType::U128
            | IrType::U8
            | IrType::U16
            | IrType::U32
            | IrType::U64
            | IrType::I32
            | IrType::Bool
    ) && fixed_layout_width(ty).is_some()
}

fn caller_value(operand: &IrOperand, layouts: Option<&PolicyLayouts<'_>>) -> bool {
    match operand {
        IrOperand::Var(var) => caller_value_type(&var.ty, layouts),
        IrOperand::Const(IrConst::Unit) => true,
        IrOperand::Const(IrConst::U128(_) | IrConst::Hash(_) | IrConst::Address(_)) => layouts.is_some(),
        _ => bounded_scalar(operand),
    }
}

fn validate_bounded_signature(
    name: &str,
    params: &[IrParam],
    return_type: Option<&IrType>,
    layouts: Option<&PolicyLayouts<'_>>,
) -> Result<()> {
    if let Some(param) = params.iter().find(|param| param.is_mut || matches!(param.ty, IrType::MutRef(_))) {
        return Err(policy_error(format!("callee '{name}' has a mutable parameter '{}' outside the policy call ABI", param.name)));
    }
    if params.iter().any(|param| !caller_value_type(&param.ty, layouts))
        // Immutable data-view parameters use the existing caller-bound ABI.
        // Returning a view would additionally need a length/origin channel;
        // public source already prohibits references escaping a callable.
        || return_type.is_some_and(|ty| matches!(ty, IrType::Ref(_) | IrType::Array(_, _)) || !caller_value_type(ty, layouts))
    {
        return Err(policy_error(format!("callee '{name}' has a parameter or result outside the bounded caller-value policy ABI")));
    }
    Ok(())
}

fn validate_bounded_body(
    name: &str,
    body: &IrBody,
    helpers: &BTreeMap<&str, &IrFunction>,
    actions: &BTreeMap<&str, &IrAction>,
    layouts: Option<&PolicyLayouts<'_>>,
) -> Result<()> {
    use crate::ast::ContextView;
    use cellscript_artifact_checker::runtime_contract::RuntimeHelper;

    if has_lifecycle(body) || !body.cell_bindings.is_empty() || !body.bounded_collection_ops.is_empty() {
        return Err(policy_error(format!(
            "callee '{name}' owns physical Cell operations; policy calls currently support caller-bound values only"
        )));
    }
    let graph = body.blocks.iter().map(counted_block).collect::<Vec<_>>();
    if !counted_loops::validate(&graph, layouts.is_some()) {
        return Err(policy_error(format!("callee '{name}' may repeat without a bounded counter")));
    }
    for block in &body.blocks {
        if let Some(error) = &block.failure
            && (!matches!(
                error,
                super::IrFailure::Protocol(_)
                    | super::IrFailure::Runtime(
                        CellScriptRuntimeError::AssertionFailed
                            | CellScriptRuntimeError::NumericOrDiscriminantInvalid
                            | CellScriptRuntimeError::ShiftAmountInvalid
                    )
            ) || !matches!(block.terminator, IrTerminator::Return(_)))
        {
            return Err(policy_error(format!("callee '{name}' has a runtime failure outside the bounded verifier contract")));
        }
        if let IrTerminator::Return(Some(value)) = &block.terminator
            && !caller_value(value, layouts)
        {
            return Err(policy_error(format!("callee '{name}' returns a value outside the bounded policy call ABI")));
        }
        for instruction in &block.instructions {
            let ty = |ty: &IrType| {
                caller_value_type(ty, layouts)
                    || (layouts.is_some()
                        && (matches!(
                            ty,
                            IrType::Context(
                                ContextView::Input(_)
                                    | ContextView::Output(_)
                                    | ContextView::CellData(_)
                                    | ContextView::CellDepData(_)
                            )
                        ) || matches!(ty, IrType::WitnessBytes(view) if view.maximum <= 65_536)))
            };
            let value = |operand: &IrOperand| match operand {
                IrOperand::Var(var) => ty(&var.ty),
                _ => caller_value(operand, layouts),
            };
            let safe = match instruction {
                IrInstruction::LoadConst { dest, value: constant } => {
                    if let Some(layout) = unit_enum(&dest.ty, layouts) {
                        matches!(constant, IrConst::U64(tag) if layout.variants.iter().any(|variant| u64::from(variant.tag) == *tag))
                    } else {
                        ty(&dest.ty) && value(&IrOperand::Const(constant.clone()))
                    }
                }
                IrInstruction::LoadVar { dest, .. } => ty(&dest.ty),
                IrInstruction::StoreVar { src, .. } => value(src),
                IrInstruction::Move { dest, src } => ty(&dest.ty) && value(src),
                IrInstruction::Tuple { dest, fields } => {
                    (fields.is_empty() && (dest.ty == IrType::Unit || matches!(&dest.ty, IrType::Tuple(items) if items.is_empty())))
                        || (layouts.is_some()
                            && matches!(dest.ty, IrType::Hash | IrType::Address)
                            && matches!(fields.as_slice(), [IrOperand::Var(input)] if matches!(&input.ty, IrType::Array(element, 32) if **element == IrType::U8)))
                        || (fixed_record(&dest.ty, layouts) && fields.iter().all(|field| caller_value(field, layouts)))
                }
                IrInstruction::FieldAccess { dest, obj: IrOperand::Var(object), field } => {
                    let owner = &object.ty;
                    let projection = match (owner, &dest.ty) {
                        (
                            IrType::Context(ContextView::Input(schema) | ContextView::Output(schema)),
                            IrType::Context(ContextView::CellData(data)),
                        ) => field == "data" && schema == data,
                        (IrType::Context(ContextView::CellData(_) | ContextView::CellDepData(_)), _) => {
                            caller_value_type(&dest.ty, layouts)
                        }
                        (IrType::Hash | IrType::Address, IrType::Array(element, 32)) => field == "0" && **element == IrType::U8,
                        _ => false,
                    };
                    (fixed_record(owner, layouts) && caller_value_type(&dest.ty, layouts)) || (layouts.is_some() && projection)
                }
                IrInstruction::Index { dest, arr: IrOperand::Var(array), idx } => {
                    layouts.is_some()
                        && fixed_call_array(&array.ty)
                        && matches!(&array.ty, IrType::Array(element, _) if dest.ty == **element)
                        && bounded_scalar(idx)
                }
                IrInstruction::Binary { dest, op, left, right } => {
                    let number = |operand: &IrOperand| bounded_scalar(operand) || (layouts.is_some() && operand_is_u128(operand));
                    (number(&IrOperand::Var(dest.clone())) && number(left) && number(right))
                        || (dest.ty == IrType::Bool
                            && matches!(op, BinaryOp::Eq | BinaryOp::Ne)
                            && layouts.is_some()
                            && same_fixed_comparison_type(left, right, layouts))
                }
                IrInstruction::Unary { op: UnaryOp::Not, dest, operand } => ty(&dest.ty) && bounded_scalar(operand),
                IrInstruction::Call { dest, func, args } => match func.runtime_helper() {
                    Some(RuntimeHelper::CkbHashDataPacked) => {
                        dest.as_ref().is_some_and(|dest| dest.ty == IrType::Hash)
                            && matches!(args.as_slice(), [IrOperand::Var(input)] if fixed_record(&input.ty, layouts))
                    }
                    Some(helper) if layouts.is_some() && helper.is_policy_transaction_read() => {
                        dest.as_ref().is_none_or(|dest| ty(&dest.ty)) && args.iter().all(value)
                    }
                    _ => {
                        func.function_symbol().is_some_and(|name| helpers.contains_key(name) || actions.contains_key(name))
                            && dest.as_ref().is_none_or(|dest| caller_value_type(&dest.ty, layouts))
                            && args.iter().all(|arg| caller_value(arg, layouts))
                    }
                },
                _ => false,
            };
            if !safe {
                return Err(policy_error(format!("callee '{name}' uses an operation outside the bounded caller-value policy body")));
            }
        }
    }
    Ok(())
}

fn counted_block(block: &IrBlock) -> counted_loops::Block<usize> {
    let test = match (&block.terminator, block.instructions.as_slice()) {
        (
            IrTerminator::Branch { cond: IrOperand::Var(cond), .. },
            [IrInstruction::Binary { dest, op: BinaryOp::Lt, left: IrOperand::Var(index), right }],
        ) if dest.id == cond.id && dest.ty == IrType::Bool && index.ty == IrType::U64 => match right {
            IrOperand::Var(limit) if limit.ty == IrType::U64 => Some((index.id, Limit::Local(limit.id))),
            IrOperand::Const(IrConst::U64(limit)) => Some((index.id, Limit::Constant(*limit))),
            _ => None,
        },
        _ => None,
    };
    let mut writes = Vec::new();
    for instruction in &block.instructions {
        let write = match instruction {
            IrInstruction::LoadConst { dest, value: IrConst::U64(value) }
            | IrInstruction::Move { dest, src: IrOperand::Const(IrConst::U64(value)) }
                if dest.ty == IrType::U64 =>
            {
                Some(Write::Constant { dest: dest.id, value: *value })
            }
            IrInstruction::Move { dest, src: IrOperand::Var(src) } if dest.ty == IrType::U64 && src.ty == IrType::U64 => {
                Some(Write::Copy { dest: dest.id, from: src.id })
            }
            IrInstruction::Binary {
                dest,
                op: BinaryOp::Add,
                left: IrOperand::Var(index),
                right: IrOperand::Const(IrConst::U64(1)),
            } if dest.ty == IrType::U64 && index.ty == IrType::U64 => Some(Write::Increment { dest: dest.id, from: index.id }),
            _ => None,
        };
        if let Some(write) = write {
            writes.push(write);
        } else {
            let _: std::result::Result<(), std::convert::Infallible> =
                super::type_visit::visit_instruction_variable_accesses(instruction, |var, written| {
                    if written {
                        writes.push(Write::Other(var.id));
                    }
                    Ok(())
                });
        }
    }
    counted_loops::Block {
        id: block.id.0,
        successors: successors(block).iter().map(|id| id.0).collect(),
        test,
        writes,
        opaque_store: block.instructions.iter().any(|instruction| matches!(instruction, IrInstruction::StoreVar { .. })),
    }
}

fn same_fixed_comparison_type(left: &IrOperand, right: &IrOperand, layouts: Option<&PolicyLayouts<'_>>) -> bool {
    fn ty(operand: &IrOperand) -> Option<&IrType> {
        match operand {
            IrOperand::Var(var) => Some(&var.ty),
            IrOperand::Const(IrConst::Hash(_)) => Some(&IrType::Hash),
            IrOperand::Const(IrConst::Address(_)) => Some(&IrType::Address),
            _ => None,
        }
    }
    let matching_tag = |value: &IrOperand, tag: &IrOperand| {
        matches!(tag, IrOperand::Const(IrConst::U64(tag))
            if ty(value).and_then(|ty| unit_enum(ty, layouts)).is_some_and(|layout|
                layout.variants.iter().any(|variant| u64::from(variant.tag) == *tag)))
    };
    ty(left).is_some_and(|left| {
        Some(left) == ty(right)
            && (fixed_record(left, layouts) || unit_enum(left, layouts).is_some() || matches!(left, IrType::Hash | IrType::Address))
    }) || matching_tag(left, right)
        || matching_tag(right, left)
}

fn operand_is_u128(operand: &IrOperand) -> bool {
    matches!(operand, IrOperand::Var(var) if var.ty == IrType::U128) || matches!(operand, IrOperand::Const(IrConst::U128(_)))
}

fn bounded_scalar(operand: &IrOperand) -> bool {
    match operand {
        IrOperand::Var(var) => matches!(var.ty, IrType::U8 | IrType::U16 | IrType::U32 | IrType::I32 | IrType::U64 | IrType::Bool),
        IrOperand::Const(constant) => {
            matches!(constant, IrConst::U8(_) | IrConst::U16(_) | IrConst::U32(_) | IrConst::U64(_) | IrConst::Bool(_))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact::{ArtifactAction, ArtifactContext};

    fn declaration(names: &[&str]) -> ArtifactDeclaration {
        ArtifactDeclaration {
            name: "TokenPolicy".to_string(),
            context: ArtifactContext::TypeGroup {},
            bindings: crate::artifact::EntryCellBindings::GroupRelative,
            coverage: crate::artifact::EntryCoverage::FixedGroup,
            layout: Some("Token".to_string()),
            dispatch: ArtifactDispatch::PolicyWitnessV1,
            entry: None,
            actions: names
                .iter()
                .enumerate()
                .map(|(tag, name)| ArtifactAction { tag: tag as u32, action: (*name).to_string() })
                .collect(),
            common_checks: Vec::new(),
        }
    }

    fn module() -> IrModule {
        let source = r#"
module policy_binding;
pub resource Token { amount: u64, }
pub resource Config { limit: u64, }
pub action main() {  }
pub action auxiliary() {  }
pub fn safe(value: u64) -> bool { return (value > 0); }
pub fn checked(value: u64) -> u64 { return value + 1; }
pub fn divide(value: u64) -> u64 { return 8 / value; }
pub fn narrow(value: u64) -> u8 { return value as u8; }
pub fn shift(value: u64) -> u64 { return 1 << value; }
pub fn fields(value: &Token) -> u64 { return value.amount; }
pub fn view(value: &Token) -> &Token { return value; }
pub fn view_scalar(value: &Token) -> u64 { return 7; }
pub fn wide(value: Hash) -> Hash { return value; }
pub fn wide_number(value: u128) -> u128 { return value + 1; }
pub fn empty(value: ()) -> bool { return true; }
pub fn unit() -> () { return (); }
pub action checked_action(witness value: u64) {

    require (value > 0);
    let _ = divide(value);
    let _ = narrow(value);
}
pub action scalar_action(witness value: u64) -> u64 {

    require (value > 0);
    return checked(value);
}
pub action common_graph() {

    checked_action(1);
    let _ = scalar_action(1);
}
"#;
        let ast = crate::frontend::parse(source, crate::CellScriptEdition::Edition2027).unwrap();
        crate::ir::generate(&ast).unwrap()
    }

    fn action_mut<'a>(module: &'a mut IrModule, name: &str) -> &'a mut IrAction {
        module
            .items
            .iter_mut()
            .find_map(|item| match item {
                IrItem::Action(action) if action.name == name => Some(action),
                _ => None,
            })
            .unwrap()
    }

    fn role(binding: &str, source: IrCellSource, ordinal: usize, local_id: usize) -> IrCellBinding {
        IrCellBinding {
            binding: binding.to_string(),
            role: match source {
                IrCellSource::Input | IrCellSource::GroupInput => IrCellBindingRole::Input,
                IrCellSource::Output | IrCellSource::GroupOutput => IrCellBindingRole::Output,
                IrCellSource::CellDep => IrCellBindingRole::ReadOnly,
            },
            local_id: Some(local_id),
            ty: if source == IrCellSource::CellDep { "Config" } else { "Token" }.to_string(),
            source,
            ordinal,
            membership: IrCellMembership::Unproven,
        }
    }

    fn set_roles(module: &mut IrModule, name: &str, inputs: usize, outputs: usize) {
        action_mut(module, name).body.cell_bindings = (0..inputs)
            .map(|ordinal| role(&format!("before{ordinal}"), IrCellSource::Input, ordinal, ordinal))
            .chain((0..outputs).map(|ordinal| role(&format!("after{ordinal}"), IrCellSource::Output, ordinal, inputs + ordinal)))
            .collect();
    }

    #[test]
    fn fixed_mint_transfer_merge_and_burn_keep_independent_zero_sides() {
        for (inputs, outputs) in [(0, 1), (1, 1), (2, 1), (1, 0)] {
            let mut module = module();
            set_roles(&mut module, "main", inputs, outputs);
            let dependency = role("config", IrCellSource::CellDep, 2, inputs + outputs);
            action_mut(&mut module, "main").body.cell_bindings.push(dependency.clone());
            bind_artifact_policy(&mut module, &declaration(&["main"])).unwrap();
            let action = action_mut(&mut module, "main");
            assert_eq!(action.entry_cells.as_ref().and_then(|cells| cells.layout.as_deref()), Some("Token"));
            assert_eq!(action.body.cell_bindings.iter().filter(|binding| binding.source == IrCellSource::GroupInput).count(), inputs);
            assert_eq!(
                action.body.cell_bindings.iter().filter(|binding| binding.source == IrCellSource::GroupOutput).count(),
                outputs
            );
            assert_eq!(action.body.cell_bindings.last(), Some(&dependency));
            assert!(action
                .body
                .cell_bindings
                .iter()
                .filter(|binding| binding.source != IrCellSource::CellDep)
                .all(|binding| binding.membership == IrCellMembership::CurrentTypeGroup));
        }
    }

    #[test]
    fn invalid_roles_reject_without_partially_rebinding_an_earlier_export() {
        for invalid in ["cross-schema", "gap", "alias", "duplicate", "reused-local", "dep-local", "empty"] {
            let mut module = module();
            set_roles(&mut module, "main", 1, 1);
            set_roles(&mut module, "auxiliary", 1, 1);
            let invalid_action = action_mut(&mut module, "auxiliary");
            match invalid {
                "cross-schema" => invalid_action.body.cell_bindings[0].ty = "Config".to_string(),
                "gap" => invalid_action.body.cell_bindings[0].ordinal = 1,
                "alias" => invalid_action.body.cell_bindings.push(role("other", IrCellSource::Input, 0, 5)),
                "duplicate" => invalid_action.body.cell_bindings.push(invalid_action.body.cell_bindings[0].clone()),
                "reused-local" => invalid_action.body.cell_bindings[1].local_id = Some(0),
                "dep-local" => invalid_action.body.cell_bindings.push(role("config", IrCellSource::CellDep, 0, 0)),
                "empty" => invalid_action.body.cell_bindings.clear(),
                _ => unreachable!(),
            }
            assert!(bind_artifact_policy(&mut module, &declaration(&["main", "auxiliary"])).is_err(), "{invalid}");
            let unchanged = action_mut(&mut module, "main");
            assert!(unchanged.entry_cells.is_none(), "{invalid}");
            assert_eq!(unchanged.body.cell_bindings[0].source, IrCellSource::Input, "{invalid}");
            assert_eq!(unchanged.body.cell_bindings[0].membership, IrCellMembership::Unproven, "{invalid}");
        }
    }

    #[test]
    fn called_exports_cannot_rebind_the_callers_cells() {
        let mut module = module();
        set_roles(&mut module, "main", 1, 1);
        set_roles(&mut module, "auxiliary", 1, 1);
        action_mut(&mut module, "main").body.blocks[0].instructions.push(IrInstruction::Call {
            dest: None,
            func: crate::ir::IrCallTarget::Function("auxiliary".to_string()),
            args: Vec::new(),
        });
        let error = bind_artifact_policy(&mut module, &declaration(&["main", "auxiliary"])).unwrap_err();
        assert!(error.to_string().contains("caller-bound Cell ABI"));
    }

    #[test]
    fn bounded_scalar_failures_remain_legal_in_retained_policy_callees() {
        for callee in ["checked", "divide", "narrow", "shift", "checked_action", "scalar_action", "unit"] {
            let mut module = module();
            set_roles(&mut module, "main", 0, 1);
            action_mut(&mut module, "main").body.blocks[0].instructions.push(IrInstruction::Call {
                dest: None,
                func: crate::ir::IrCallTarget::Function(callee.to_string()),
                args: if callee == "unit" { Vec::new() } else { vec![IrOperand::Const(IrConst::U64(1))] },
            });
            bind_artifact_policy(&mut module, &declaration(&["main"])).unwrap_or_else(|error| panic!("{callee}: {error}"));
            let body = module
                .items
                .iter()
                .find_map(|item| match item {
                    IrItem::Function(helper) if helper.name == callee => Some(&helper.body),
                    IrItem::Action(action) if action.name == callee => Some(&action.body),
                    _ => None,
                })
                .unwrap();
            assert!(body.cell_bindings.is_empty());
            if callee == "narrow" {
                assert!(body
                    .blocks
                    .iter()
                    .any(|block| block.failure == Some(CellScriptRuntimeError::NumericOrDiscriminantInvalid.into())));
                assert!(body
                    .blocks
                    .iter()
                    .flat_map(|block| &block.instructions)
                    .any(|instruction| matches!(instruction, IrInstruction::Move { dest, .. } if dest.ty == IrType::U8)));
            }
            if callee.ends_with("action") {
                assert!(body.blocks.iter().any(|block| block.failure == Some(CellScriptRuntimeError::AssertionFailed.into())));
            }
        }
    }

    #[test]
    fn common_checks_validate_the_complete_retained_call_graph_before_binding() {
        let mut module = module();
        set_roles(&mut module, "main", 0, 1);
        let mut selected = declaration(&["main"]);
        selected.common_checks.push("common_graph".to_string());
        bind_artifact_policy(&mut module, &selected).unwrap();
        assert!(action_mut(&mut module, "common_graph").entry_cells.is_none());
        set_roles(&mut module, "auxiliary", 1, 1);
        action_mut(&mut module, "checked_action").body.blocks[0].instructions.push(IrInstruction::Call {
            dest: None,
            func: crate::ir::IrCallTarget::Function("auxiliary".to_string()),
            args: Vec::new(),
        });
        assert!(bind_artifact_policy(&mut module, &selected).unwrap_err().to_string().contains("caller-bound Cell ABI"));
    }

    #[test]
    fn export_validation_does_not_admit_wide_helpers_into_common_checks() {
        let mut module = module();
        set_roles(&mut module, "main", 0, 1);
        let call = IrInstruction::Call {
            dest: None,
            func: IrCallTarget::Function("wide_number".to_string()),
            args: vec![IrOperand::Const(IrConst::U128(1))],
        };
        action_mut(&mut module, "main").body.blocks[0].instructions.push(call.clone());
        let mut selected = declaration(&["main"]);
        bind_artifact_policy(&mut module, &selected).unwrap();

        action_mut(&mut module, "common_graph").body.blocks[0].instructions.push(call);
        selected.common_checks.push("common_graph".to_string());
        let error = bind_artifact_policy(&mut module, &selected).unwrap_err();
        assert!(error.message.contains("wide_number") && error.message.contains("bounded caller-value policy ABI"));
    }

    #[test]
    fn common_graphs_reject_recursion_and_unretained_calls() {
        for case in ["recursive", "unknown", "external"] {
            let mut module = module();
            set_roles(&mut module, "main", 0, 1);
            let mut selected = declaration(&["main"]);
            selected.common_checks.push("common_graph".to_string());
            let (owner, target) =
                if case == "recursive" { ("checked_action", "checked_action") } else { ("common_graph", "unretained") };
            action_mut(&mut module, owner).body.blocks[0].instructions.push(IrInstruction::Call {
                dest: None,
                func: crate::ir::IrCallTarget::Function(target.to_string()),
                args: vec![IrOperand::Const(IrConst::U64(1))],
            });
            if case == "external" {
                module.external_callable_abis.push(IrCallableAbi {
                    name: target.to_string(),
                    params: Vec::new(),
                    type_hash_param_indices: BTreeSet::new(),
                });
            }
            let error = bind_artifact_policy(&mut module, &selected).unwrap_err().to_string();
            assert!(
                error.contains(if case == "recursive" { "recursive policy call" } else { "without a retained" }),
                "{case}: {error}"
            );
            let export = action_mut(&mut module, "main");
            assert!(export.entry_cells.is_none(), "failed common graph must not partially bind exports");
            assert_eq!(export.body.cell_bindings[0].source, IrCellSource::Output);
        }
    }

    fn add_unit_chain(module: &mut IrModule, prefix: &str, length: usize, tail: Option<&str>) -> String {
        let template = module
            .items
            .iter()
            .find_map(|item| match item {
                IrItem::Function(helper) if helper.name == "unit" => Some(helper.clone()),
                _ => None,
            })
            .unwrap();
        for index in 1..=length {
            let mut helper = template.clone();
            helper.name = format!("{prefix}{index}");
            let next = if index < length { Some(format!("{prefix}{}", index + 1)) } else { tail.map(str::to_string) };
            if let Some(next) = next {
                helper.body.blocks[0].instructions.push(IrInstruction::Call {
                    dest: None,
                    func: IrCallTarget::Function(next),
                    args: Vec::new(),
                });
            }
            module.items.push(IrItem::Function(helper));
        }
        format!("{prefix}1")
    }

    #[test]
    fn common_call_depth_is_root_inclusive_and_counts_shared_suffixes_in_either_order() {
        for head_length in [200, 55, 56] {
            for tail_first in [true, false] {
                let mut module = module();
                set_roles(&mut module, "main", 0, 1);
                let tail = add_unit_chain(&mut module, "tail", 200, None);
                let head = add_unit_chain(&mut module, "head", head_length, Some(&tail));
                let calls = if tail_first { [tail, head] } else { [head, tail] };
                action_mut(&mut module, "auxiliary").body.blocks[0].instructions.extend(
                    calls.into_iter().map(|func| IrInstruction::Call {
                        dest: None,
                        func: IrCallTarget::Function(func),
                        args: Vec::new(),
                    }),
                );
                let mut selected = declaration(&["main"]);
                selected.common_checks.push("auxiliary".to_string());
                let result = bind_artifact_policy(&mut module, &selected);
                let actual_path = 1 + head_length + 200;
                if actual_path <= 256 {
                    result.unwrap();
                } else {
                    assert!(
                        result.unwrap_err().message.contains("call-depth bound"),
                        "actual path {actual_path}, tail_first={tail_first}"
                    );
                    assert!(action_mut(&mut module, "main").entry_cells.is_none(), "depth rejection must not partially bind exports");
                }
            }
        }
    }

    #[test]
    fn common_depth_limit_does_not_add_an_export_only_policy_restriction() {
        let mut module = module();
        set_roles(&mut module, "main", 0, 1);
        let head = add_unit_chain(&mut module, "chain", 256, None);
        action_mut(&mut module, "main").body.blocks[0].instructions.push(IrInstruction::Call {
            dest: None,
            func: IrCallTarget::Function(head),
            args: Vec::new(),
        });
        bind_artifact_policy(&mut module, &declaration(&["main"])).unwrap();
    }

    #[test]
    fn bounded_callees_keep_mutable_repetition_and_unsupported_failure_boundaries() {
        for case in ["mutable", "repeat", "unsupported-error"] {
            let mut module = module();
            set_roles(&mut module, "main", 0, 1);
            action_mut(&mut module, "main").body.blocks[0].instructions.push(IrInstruction::Call {
                dest: None,
                func: crate::ir::IrCallTarget::Function("checked".to_string()),
                args: vec![IrOperand::Const(IrConst::U64(1))],
            });
            let helper = module
                .items
                .iter_mut()
                .find_map(|item| match item {
                    IrItem::Function(helper) if helper.name == "checked" => Some(helper),
                    _ => None,
                })
                .unwrap();
            let expected = match case {
                "mutable" => {
                    helper.params[0].is_mut = true;
                    "mutable"
                }
                "repeat" => {
                    helper.body.blocks[0].terminator = IrTerminator::Jump(helper.body.blocks[0].id);
                    "may repeat"
                }
                "unsupported-error" => {
                    helper.body.blocks[0].failure = Some(CellScriptRuntimeError::SighashAllUnsupported.into());
                    "outside the bounded verifier contract"
                }
                _ => unreachable!(),
            };
            let error = bind_artifact_policy(&mut module, &declaration(&["main"])).unwrap_err().to_string();
            assert!(error.contains(expected), "{case}: {error}");
        }
    }

    #[test]
    fn common_checks_use_unit_action_status_and_cannot_hide_nested_failures() {
        let mut module = module();
        set_roles(&mut module, "main", 0, 1);
        let dependency = role("config", IrCellSource::CellDep, 0, 0);
        action_mut(&mut module, "auxiliary").body.cell_bindings.push(dependency.clone());
        let mut declaration = declaration(&["main"]);
        declaration.common_checks.push("auxiliary".to_string());
        bind_artifact_policy(&mut module, &declaration).unwrap();
        assert_eq!(action_mut(&mut module, "auxiliary").body.cell_bindings, vec![dependency]);
        assert!(action_mut(&mut module, "auxiliary").entry_cells.is_none());
        action_mut(&mut module, "auxiliary").body.blocks[0].instructions.push(IrInstruction::Call {
            dest: None,
            func: crate::ir::IrCallTarget::Function("safe".to_string()),
            args: vec![IrOperand::Const(IrConst::U64(1))],
        });
        bind_artifact_policy(&mut module, &declaration).unwrap();
    }

    #[test]
    fn export_helpers_admit_hash_values_and_exclude_cell_reference_fields() {
        for (helper, accepted) in [
            ("safe", true),
            ("view", false),
            ("view_scalar", true),
            ("empty", true),
            ("checked", true),
            ("fields", false),
            ("wide", true),
        ] {
            let mut module = module();
            set_roles(&mut module, "main", 0, 1);
            action_mut(&mut module, "main").body.blocks[0].instructions.push(IrInstruction::Call {
                dest: None,
                func: crate::ir::IrCallTarget::Function(helper.to_string()),
                args: vec![IrOperand::Const(IrConst::U64(1))],
            });
            assert_eq!(bind_artifact_policy(&mut module, &declaration(&["main"])).is_ok(), accepted, "{helper}");
        }
        // The raw IR fixture deliberately bypasses the source return-type
        // validator. Closing its unsupported return ABI loses no public
        // current language feature and does not ban immutable view parameters.
        let source =
            "module reference_boundary;\npub resource Token { amount: u64, }\npub fn view(value: &Token) -> &Token { return value; }\n";
        {
            let edition = crate::CellScriptEdition::Edition2027;
            let module = crate::frontend::parse(source, edition).unwrap();
            assert!(crate::types::check(&module).unwrap_err().message.contains("references cannot escape callable boundaries"));
            let scalar = source.replace("-> &Token { return value; }", "-> u64 { return 7; }");
            crate::types::check(&crate::frontend::parse(&scalar, edition).unwrap()).unwrap();
        }
    }

    #[test]
    fn explicit_artifact_selection_never_falls_back_or_repairs_stale_bindings() {
        let mut module = module();
        set_roles(&mut module, "main", 1, 1);
        let selected = declaration(&["main"]);
        module.entry_selection = IrEntrySelection::Artifact(selected.clone());
        assert!(module.resolved_entry().is_none());
        assert!(module.validate_entry_selection().unwrap_err().to_string().contains("stale"));
        assert_eq!(action_mut(&mut module, "main").body.cell_bindings[0].source, IrCellSource::Input);
        bind_artifact_policy(&mut module, &selected).unwrap();
        module.validate_entry_selection().unwrap();
        action_mut(&mut module, "main").entry_cells = None;
        assert!(module.validate_entry_selection().unwrap_err().to_string().contains("stale"));
        module.entry_selection = IrEntrySelection::Artifact(declaration(&["missing"]));
        assert!(module.validate_entry_selection().unwrap_err().to_string().contains("exactly one"));
    }

    #[test]
    fn policy_entry_reference_parameters_require_an_actual_physical_source() {
        for inner in [IrType::U64, IrType::Named("UnboundView".to_string())] {
            let mut module = module();
            set_roles(&mut module, "main", 0, 1);
            let ty = IrType::Ref(Box::new(inner));
            action_mut(&mut module, "main").params.push(IrParam {
                name: "view".to_string(),
                ty: ty.clone(),
                is_mut: false,
                is_ref: false,
                is_read_ref: false,
                source: ParamSource::Default,
                binding: IrVar { id: 55, name: "view".to_string(), ty },
            });
            assert!(bind_artifact_policy(&mut module, &declaration(&["main"]))
                .unwrap_err()
                .to_string()
                .contains("no resolved physical binding"));
        }
    }

    #[test]
    fn lifecycle_roles_must_dominate_normal_returns_and_not_repeat() {
        let mut module = module();
        set_roles(&mut module, "main", 1, 0);
        let action = action_mut(&mut module, "main");
        let consume = IrInstruction::Consume {
            operand: IrOperand::Var(IrVar { id: 0, name: "before0".to_string(), ty: IrType::Named("Token".to_string()) }),
        };
        action.body.blocks = vec![
            IrBlock {
                id: BlockId(0),
                instructions: Vec::new(),
                terminator: IrTerminator::Branch {
                    cond: IrOperand::Const(IrConst::Bool(true)),
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
                failure: None,
            },
            IrBlock { id: BlockId(1), instructions: vec![consume], terminator: IrTerminator::Return(None), failure: None },
            IrBlock { id: BlockId(2), instructions: Vec::new(), terminator: IrTerminator::Return(None), failure: None },
        ];
        assert!(bind_artifact_policy(&mut module, &declaration(&["main"])).unwrap_err().to_string().contains("branch-varying"));
        action_mut(&mut module, "main").body.blocks[2].failure = Some(CellScriptRuntimeError::AssertionFailed.into());
        bind_artifact_policy(&mut module, &declaration(&["main"])).unwrap();
        action_mut(&mut module, "main").body.blocks[1].terminator = IrTerminator::Jump(BlockId(1));
        assert!(bind_artifact_policy(&mut module, &declaration(&["main"])).unwrap_err().to_string().contains("repeated"));
    }
}
