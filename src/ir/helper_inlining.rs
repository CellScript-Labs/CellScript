//! Replay checked value programs after their operands are evaluated.

use super::*;
use cellscript_artifact_checker::effect_facts::runtime::RuntimeEffectContract;
use cellscript_artifact_checker::runtime_contract::{RuntimeAvailability, RuntimeReturnAbi};
use std::collections::VecDeque;
use std::sync::Arc;

mod checked_adjustments;
mod control_flow;
mod lexical_borrow;
mod replay;
mod scalar_cost;
pub(super) use checked_adjustments::fuse_checked_adjustments;
use control_flow::InlineControlFlow;
use lexical_borrow::InlineBorrows;
use replay::InlineInvocation;

// Replay uses a heap continuation stack. Moving a body into a single
// caller still changes its frame and storage allocation. Bound that growth
// when planning a selected artifact independently of the rest of its module.
const MAX_SCOPED_SINGLE_USE_STEPS: usize = 96;
const MAX_DUPLICATED_STEPS: usize = 16;
const MAX_TRANSACTION_VIEW_STEPS: usize = 32;
const MIN_WIDE_CHAIN_BODY_STEPS: usize = 7;

#[derive(Clone, Default)]
pub(super) struct InlineHelpers {
    plans: HashMap<String, Arc<InlineHelper>>,
    callers: Option<Arc<HashSet<String>>>,
}

pub(super) enum InlineArgument {
    Value(IrOperand),
    /// Private caller storage whose identity cannot be observed after the call.
    Owned(IrVar),
    Borrow(IrVar),
}

impl InlineArgument {
    fn ty(&self) -> IrType {
        match self {
            Self::Value(operand) => operand.ty(),
            Self::Owned(value) => value.ty.clone(),
            Self::Borrow(owner) => IrType::Ref(Box::new(owner.ty.clone())),
        }
    }
}

struct InlineHelper {
    parameters: Vec<IrType>,
    result: IrType,
    body: InlineBody,
    cost: InlineCost,
    shared_wide_chain: bool,
}

#[derive(Clone, Copy, Default)]
struct InlineCost {
    steps: usize,
}

impl InlineCost {
    fn add_steps(&mut self, steps: usize, limit: usize) -> Option<()> {
        self.steps = self.steps.checked_add(steps)?;
        (self.steps <= limit).then_some(())
    }
}

enum InlineBody {
    Value { steps: Vec<InlineStep>, output: InlineOperand, borrows: InlineBorrows },
    ControlFlow(Box<InlineControlFlow>),
    Forward(InlineForward),
}

impl InlineBody {
    fn discards_single_runtime_scalar(&self) -> bool {
        matches!(self, Self::Value { steps, output: InlineOperand::Const(IrConst::Unit), .. }
            if matches!(steps.as_slice(), [InlineStep { ty, operation: InlineOperation::RetainedCall { target: IrCallTarget::Runtime(_), .. } }]
                if *ty != IrType::U128 && scalar(ty)))
    }
}

/// A tail call whose arguments are only parameter uses or typed constants.
/// The route already points to its terminal callable.
struct InlineForward {
    target: IrCallTarget,
    parameter_types: Vec<IrType>,
    arguments: Vec<ForwardArgument>,
    replay: bool,
    has_result: bool,
}

impl InlineForward {
    fn replay_target(&self) -> Option<&str> {
        self.replay.then(|| self.target.function_symbol().expect("only ordinary functions have inline plans"))
    }
}

#[derive(Clone)]
enum ForwardArgument {
    Parameter(usize),
    Const(IrConst),
}

impl ForwardArgument {
    fn substitute(&self, arguments: &[Self]) -> Self {
        match self {
            Self::Parameter(index) => arguments[*index].clone(),
            Self::Const(_) => self.clone(),
        }
    }

    fn bind(&self, arguments: &[IrOperand]) -> IrOperand {
        match self {
            Self::Parameter(index) => arguments[*index].clone(),
            Self::Const(value) => IrOperand::Const(value.clone()),
        }
    }
}

impl From<ForwardArgument> for InlineOperand {
    fn from(argument: ForwardArgument) -> Self {
        match argument {
            ForwardArgument::Parameter(index) => Self::Parameter(index),
            ForwardArgument::Const(value) => Self::Const(value),
        }
    }
}

#[derive(Clone)]
enum InlineOperand {
    Parameter(usize),
    Result(usize),
    LexicalBorrow(usize),
    Const(IrConst),
}

impl InlineOperand {
    fn bind(&self, parameters: &[IrOperand], results: &[IrOperand], borrows: &[IrOperand]) -> IrOperand {
        match self {
            Self::Parameter(index) => parameters[*index].clone(),
            Self::Result(index) => results[*index].clone(),
            Self::LexicalBorrow(index) => borrows[*index].clone(),
            Self::Const(value) => IrOperand::Const(value.clone()),
        }
    }
}

struct InlineStep {
    ty: IrType,
    operation: InlineOperation,
}

enum InlineOperation {
    LoadConst(IrConst),
    Move(InlineOperand),
    Binary { op: BinaryOp, left: InlineOperand, right: InlineOperand },
    Unary { op: UnaryOp, operand: InlineOperand },
    Deref(InlineOperand),
    Field { object: InlineOperand, field: String },
    Index { array: InlineOperand, index: InlineOperand },
    Tuple(Vec<InlineOperand>),
    EnumConstruct { owner: String, variant: String, fields: Vec<InlineOperand> },
    EnumTag { owner: String, operand: InlineOperand },
    EnumPayload { owner: String, operand: InlineOperand, variant: String, field_index: usize },
    AllocatedRead(Box<InlineAllocatedRead>),
    InlineCall { target: String, arguments: Vec<InlineOperand> },
    RetainedCall { target: IrCallTarget, arguments: Vec<(InlineOperand, IrType)>, has_result: bool },
}

struct InlineAllocatedRead {
    owner: InlineOperand,
    declaration: CollectionsDef,
    member: usize,
    operation: allocated::AllocatedOperation,
    arguments: Vec<(InlineOperand, IrType)>,
}

#[derive(PartialEq, Eq)]
enum CallInlining {
    Expand,
    Retain,
}

impl InlineHelpers {
    pub(super) fn collect(
        source: &IrModule,
        selected_callers: Option<HashSet<String>>,
        inline_owned_arenas: bool,
        diagnostics: crate::CompilerDiagnostics,
    ) -> Self {
        let single_use_limit = if selected_callers.is_some() { MAX_SCOPED_SINGLE_USE_STEPS } else { usize::MAX };
        let records = source
            .items
            .iter()
            .filter_map(|item| match item {
                IrItem::TypeDef(definition) => Some(definition),
                _ => None,
            })
            .chain(&source.external_type_defs)
            .filter(|definition| definition.kind == IrTypeKind::Struct && definition.validity_predicates.is_empty())
            .collect::<Vec<_>>();
        let mut values = HashSet::new();
        loop {
            let count = values.len();
            for definition in &records {
                if definition.fields.iter().all(|field| value_type(&field.ty, &values)) {
                    values.insert(definition.name.as_str());
                }
            }
            for (name, layout) in &source.enum_layouts {
                if !layout.contains_linear_payload
                    && layout.variants.iter().flat_map(|variant| &variant.fields).all(|field| value_type(&field.ty, &values))
                {
                    values.insert(name.as_str());
                }
            }
            if values.len() == count {
                break;
            }
        }
        let mut call_counts = HashMap::new();
        let allocated_owners = source
            .items
            .iter()
            .filter_map(callable_body)
            .flat_map(|body| &body.blocks)
            .flat_map(|block| &block.instructions)
            .filter_map(|instruction| match instruction {
                IrInstruction::AllocatedValue(op) => Some(op.declaration.name.as_str()),
                _ => None,
            })
            .collect::<HashSet<_>>();
        for body in source.items.iter().filter_map(callable_body) {
            for name in call_targets(body) {
                *call_counts.entry(name).or_insert(0usize) += 1;
            }
        }
        let functions = source
            .items
            .iter()
            .filter_map(|item| match item {
                IrItem::Function(function) => Some((function.name.as_str(), function)),
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();
        let mut outstanding = HashMap::new();
        let mut callers = HashMap::<&str, Vec<&str>>::new();
        let mut ready = VecDeque::new();
        for (&name, function) in &functions {
            let reachable = effective_reachable_blocks(&function.body);
            let mut dependencies = 0;
            for block in function.body.blocks.iter().filter(|block| reachable.contains(&block.id)) {
                for callee in block_call_targets(block).filter(|target| functions.contains_key(target)) {
                    callers.entry(callee).or_default().push(name);
                    dependencies += 1;
                }
            }
            outstanding.insert(name, dependencies);
            if dependencies == 0 {
                ready.push_back(name);
            }
        }

        // Choose callee plans before their callers. Recursive dependencies
        // remain ordinary, and upstream callers keep their original edges.
        let mut planning_order = Vec::with_capacity(functions.len());
        while let Some(name) = ready.pop_front() {
            planning_order.push(name);
            for caller in callers.remove(name).into_iter().flatten() {
                let remaining = outstanding.get_mut(caller).expect("typed call has a caller");
                *remaining -= 1;
                if *remaining == 0 {
                    ready.push_back(caller);
                }
            }
        }
        let compact_scalar_limits = control_flow::shared_scalar_limits(source, &functions, &call_counts, &planning_order);
        // Only the native planner can prove that a previously over-quota
        // leaf fits the original call at *all* sites. Normal replay admission,
        // effect checks, substitution and pruning remain authoritative.
        let resource_leaves = if diagnostics.enabled(crate::OptimizationPass::ResourceSelection)
            && call_counts.values().any(|n| *n > MAX_DUPLICATED_STEPS)
        {
            crate::codegen::selection::shared_leaves(source, &call_counts, MAX_DUPLICATED_STEPS)
        } else {
            HashSet::new()
        };
        let mut plans = Self { callers: selected_callers.map(Arc::new), ..Self::default() };
        for name in planning_order {
            let limit = match call_counts.get(name).copied().unwrap_or_default() {
                0 => 0,
                1 => single_use_limit,
                sites => (MAX_DUPLICATED_STEPS / sites).max(compact_scalar_limits.get(name).copied().unwrap_or_default()),
            };
            let limit = limit.max(usize::from(resource_leaves.contains(name)));
            if let Some(mut plan) = plans.plan(functions[name], &values, &allocated_owners, limit, inline_owned_arenas) {
                plan.shared_wide_chain = compact_scalar_limits.contains_key(name)
                    && plan.result == IrType::U128
                    && matches!(plan.body, InlineBody::ControlFlow(_))
                    && plan.cost.steps >= MIN_WIDE_CHAIN_BODY_STEPS
                    && plan.parameters.iter().all(scalar);
                plans.plans.insert(name.to_string(), Arc::new(plan));
            }
        }
        plans
    }

    pub(super) fn applies_to(&self, name: Option<&str>) -> bool {
        self.callers.as_ref().is_none_or(|callers| name.is_some_and(|name| callers.contains(name)))
    }

    pub(super) fn repeated_wide_parameters(&self, name: &str) -> Option<&[IrType]> {
        let plan = self.plans.get(name)?;
        plan.shared_wide_chain.then_some(plan.parameters.as_slice())
    }

    fn call_plan(&self, target: &str, result: &IrType, args: &[IrOperand]) -> Option<&InlineHelper> {
        let plan = self.plans.get(target)?;
        (*result == plan.result
            && args.len() == plan.parameters.len()
            && args.iter().zip(&plan.parameters).all(|(argument, ty)| argument.ty() == *ty))
        .then_some(plan.as_ref())
    }

    fn nested_call(
        &self,
        target: &str,
        result: &IrType,
        args: &[IrOperand],
        records: &HashSet<&str>,
        cost: &mut InlineCost,
        limit: usize,
    ) -> Option<CallInlining> {
        let mut expanded = *cost;
        if let Some(callee) = self.call_plan(target, result, args)
            && expanded.add_steps(callee.cost.steps, limit).is_some()
        {
            *cost = expanded;
            return Some(CallInlining::Expand);
        }
        args.iter()
            .all(|operand| {
                let ty = operand.ty();
                replay_type(&ty, records) || matches!(ty, IrType::Ref(inner) if value_type(&inner, records))
            })
            .then_some(CallInlining::Retain)
    }

    fn plan(
        &self,
        function: &IrFunction,
        records: &HashSet<&str>,
        allocated_owners: &HashSet<&str>,
        limit: usize,
        inline_owned_arenas: bool,
    ) -> Option<InlineHelper> {
        let result = function.return_type.clone().unwrap_or(IrType::Unit);
        if !function.body.enforced_claims.is_empty()
            || !function.effects.allows_observation()
            || !function.body.trusted_external_calls.is_empty()
            || !function.body.zk_origins.is_empty()
            || !(value_type(&result, records) || matches!(result, IrType::WitnessBytes(_)))
            || function.params.iter().any(|param| {
                (param.is_mut && !value_type(&param.ty, records))
                    || param.is_ref
                    || param.is_read_ref
                    || param.source != ParamSource::Default
                    || !replay_type(&param.ty, records)
                        && !matches!(&param.ty, IrType::Ref(inner)
                            if value_type(inner, records)
                                || matches!(&**inner, IrType::Named(name) if allocated_owners.contains(name.as_str())))
            })
        {
            return None;
        }
        let owns_arena = function.body.blocks.iter().flat_map(|block| &block.instructions).any(|instruction| {
            matches!(instruction, IrInstruction::AllocatedValue(op) if op.operation == allocated::AllocatedOperation::New)
        });
        if owns_arena && !inline_owned_arenas {
            return None;
        }
        // Projected Cell data and fixed-byte fields reserve storage for the
        // caller's whole invocation after replay. Bound view-heavy bodies
        // even at single-use sites where code duplication has no cost.
        let limit =
            if function.params.iter().any(|param| matches!(param.ty, IrType::Context(ContextView::Input(_) | ContextView::Output(_))))
            {
                limit.min(MAX_TRANSACTION_VIEW_STEPS)
            } else {
                limit
            };
        let parameters = function.params.iter().map(|param| param.ty.clone()).collect();
        let block = match function.body.blocks.as_slice() {
            [block] if !owns_arena && function.params.iter().all(|param| !param.is_mut) => block,
            _ => {
                let types = control_flow::InlineTypes { records, allocated_owners, owns_arena };
                let (control_flow, cost) = InlineControlFlow::plan(function, types, &result, self, limit)?;
                return Some(InlineHelper {
                    parameters,
                    result,
                    body: InlineBody::ControlFlow(Box::new(control_flow)),
                    cost,
                    shared_wide_chain: false,
                });
            }
        };
        let IrTerminator::Return(returned) = &block.terminator else { return None };
        if block.failure.is_some() || returned.as_ref().map_or(IrType::Unit, IrOperand::ty) != result {
            return None;
        }
        let borrows = InlineBorrows::plan(function, std::slice::from_ref(block), allocated_owners, None)?;
        if borrows.is_empty()
            && let Some((body, cost)) = self.plan_forward(block, returned.as_ref(), &function.params, records, limit)
        {
            return Some(InlineHelper { parameters, result, body, cost, shared_wide_chain: false });
        }
        let mut values = function
            .params
            .iter()
            .enumerate()
            .map(|(index, param)| (param.binding.id, InlineOperand::Parameter(index)))
            .collect::<HashMap<_, _>>();
        let mut steps = Vec::new();
        let mut cost = InlineCost::default();
        // A one-operation scalar leaf can replace the call setup even when
        // the aggregate expansion quota is zero.
        let inspection_limit = if block.instructions.len() == 1 { limit.max(1) } else { limit };
        for (position, instruction) in block.instructions.iter().enumerate() {
            cost.add_steps(1, inspection_limit)?;
            if !reference_uses_are_read_only(instruction) {
                return None;
            }
            let read = |operand: &IrOperand| match operand {
                IrOperand::Var(var) => borrows
                    .operand(var, (block.id, position))
                    .map(InlineOperand::LexicalBorrow)
                    .or_else(|| values.get(&var.id).cloned()),
                IrOperand::Const(value) => Some(InlineOperand::Const(value.clone())),
            };
            if let IrInstruction::Call { dest, func, args } = instruction {
                let arguments = args.iter().map(read).collect::<Option<Vec<_>>>()?;
                let ty = call_result_type(dest.as_ref());
                let evaluate = match func {
                    IrCallTarget::Function(target) => self.nested_call(target, ty, args, records, &mut cost, limit)?,
                    IrCallTarget::Runtime(helper) if inline_runtime_call(*helper, args, records) => CallInlining::Retain,
                    _ => return None,
                };
                let operation = match evaluate {
                    CallInlining::Expand => InlineOperation::InlineCall { target: func.function_symbol()?.to_string(), arguments },
                    CallInlining::Retain => InlineOperation::RetainedCall {
                        target: func.clone(),
                        arguments: arguments.into_iter().zip(args.iter().map(IrOperand::ty)).collect(),
                        has_result: dest.is_some(),
                    },
                };
                if !replay_type(ty, records)
                    || dest.as_ref().is_some_and(|dest| values.insert(dest.id, InlineOperand::Result(steps.len())).is_some())
                {
                    return None;
                }
                steps.push(InlineStep { ty: ty.clone(), operation });
                continue;
            }
            let (dest, operation) = match instruction {
                IrInstruction::LoadConst { dest, value } => (dest, InlineOperation::LoadConst(value.clone())),
                IrInstruction::Move { dest, src } => (dest, InlineOperation::Move(read(src)?)),
                IrInstruction::Binary { dest, op, left, right } => {
                    (dest, InlineOperation::Binary { op: *op, left: read(left)?, right: read(right)? })
                }
                IrInstruction::Unary { dest, op: op @ (UnaryOp::Neg | UnaryOp::Not), operand } => {
                    (dest, InlineOperation::Unary { op: *op, operand: read(operand)? })
                }
                IrInstruction::Unary { dest, op: UnaryOp::Deref, operand } => (dest, InlineOperation::Deref(read(operand)?)),
                IrInstruction::FieldAccess { dest, obj, field } => {
                    (dest, InlineOperation::Field { object: read(obj)?, field: field.clone() })
                }
                IrInstruction::Index { dest, arr, idx } if matches!(arr.ty(), IrType::Array(_, _)) => {
                    (dest, InlineOperation::Index { array: read(arr)?, index: read(idx)? })
                }
                IrInstruction::Tuple { dest, fields } => {
                    (dest, InlineOperation::Tuple(fields.iter().map(read).collect::<Option<_>>()?))
                }
                IrInstruction::EnumConstruct { dest, enum_name, variant, fields } => (
                    dest,
                    InlineOperation::EnumConstruct {
                        owner: enum_name.clone(),
                        variant: variant.clone(),
                        fields: fields.iter().map(read).collect::<Option<_>>()?,
                    },
                ),
                IrInstruction::EnumTag { dest, operand, enum_name } => {
                    (dest, InlineOperation::EnumTag { owner: enum_name.clone(), operand: read(operand)? })
                }
                IrInstruction::EnumPayload { dest, operand, enum_name, variant, field_index } => (
                    dest,
                    InlineOperation::EnumPayload {
                        owner: enum_name.clone(),
                        operand: read(operand)?,
                        variant: variant.clone(),
                        field_index: *field_index,
                    },
                ),
                IrInstruction::AllocatedValue(op) => (
                    op.dest.as_ref()?,
                    InlineOperation::AllocatedRead(Box::new(InlineAllocatedRead {
                        owner: read(op.owner.as_ref()?)?,
                        declaration: op.declaration.clone(),
                        member: op.member?,
                        operation: op.operation,
                        arguments: op.args.iter().map(|arg| Some((read(arg)?, arg.ty()))).collect::<Option<_>>()?,
                    })),
                ),
                _ => return None,
            };
            if !replay_type(&dest.ty, records) || values.insert(dest.id, InlineOperand::Result(steps.len())).is_some() {
                return None;
            }
            steps.push(InlineStep { ty: dest.ty.clone(), operation });
        }
        let output = match returned {
            Some(IrOperand::Const(value)) => InlineOperand::Const(value.clone()),
            Some(IrOperand::Var(var)) => values.get(&var.id)?.clone(),
            None => InlineOperand::Const(IrConst::Unit),
        };
        let body = InlineBody::Value { steps, output, borrows };
        if cost.steps > limit && !body.discards_single_runtime_scalar() && !scalar_cost::fits_call_site(&function.params, &body, None)
        {
            return None;
        }
        Some(InlineHelper { parameters, result, body, cost, shared_wide_chain: false })
    }

    fn plan_forward(
        &self,
        block: &IrBlock,
        returned: Option<&IrOperand>,
        parameters: &[IrParam],
        records: &HashSet<&str>,
        limit: usize,
    ) -> Option<(InlineBody, InlineCost)> {
        let (dest, func, args) = forwarding_call(block, returned)?;
        let result = call_result_type(dest.as_ref());
        let mut arguments = forwarding_arguments(parameters, args)?;

        let callee = match func {
            IrCallTarget::Function(called) => self.call_plan(called, result, args),
            IrCallTarget::Runtime(helper) if inline_runtime_call(*helper, args, records) => None,
            _ => return None,
        };
        let (target, parameter_types, terminal, has_result) = match callee {
            Some(InlineHelper { body: InlineBody::Forward(forward), .. }) => {
                arguments = forward.arguments.iter().map(|argument| argument.substitute(&arguments)).collect();
                let terminal = forward.replay_target().map(|target| self.plans[target].as_ref());
                (forward.target.clone(), forward.parameter_types.clone(), terminal, forward.has_result)
            }
            terminal => (func.clone(), args.iter().map(IrOperand::ty).collect(), terminal, dest.is_some()),
        };
        if let Some(terminal) = terminal.filter(|plan| {
            plan.cost.steps <= limit
                || plan.body.discards_single_runtime_scalar()
                || scalar_cost::fits_call_site(parameters, &plan.body, Some(&arguments))
        }) {
            if let InlineBody::Value { steps, output, borrows } = &terminal.body
                && steps.is_empty()
                && borrows.is_empty()
            {
                // Preserve the existing dead-argument handling for scalar
                // functions that eventually just return an input or literal.
                let output = match output {
                    InlineOperand::Parameter(index) => arguments[*index].clone().into(),
                    InlineOperand::Const(_) => output.clone(),
                    InlineOperand::Result(_) | InlineOperand::LexicalBorrow(_) => {
                        unreachable!("a zero-step forwarding plan has no intermediate results or borrows")
                    }
                };
                return Some((InlineBody::Value { steps: Vec::new(), output, borrows: InlineBorrows::default() }, terminal.cost));
            }
            return Some((
                InlineBody::Forward(InlineForward { target, parameter_types, arguments, replay: true, has_result }),
                terminal.cost,
            ));
        }
        // This substitutes one ordinary call for another. Even at a heavily
        // shared site, it does not duplicate the pointed-to body.
        Some((
            InlineBody::Forward(InlineForward { target, parameter_types, arguments, replay: false, has_result }),
            InlineCost { steps: 1 },
        ))
    }

    pub(super) fn prune(&self, module: &mut IrModule, fused: &HashSet<String>) {
        if (self.plans.is_empty() && fused.is_empty())
            || !module.items.iter().any(|item| matches!(item, IrItem::Action(_) | IrItem::Lock(_)))
        {
            return;
        }
        let can_erase = |name: &str| self.plans.contains_key(name) || fused.contains(name);
        let validity_calls = validity_call_targets(module);
        let mut pending = validity_calls.iter().map(String::as_str).collect::<Vec<_>>();
        let mut functions = HashMap::new();
        for item in &module.items {
            if let IrItem::Function(function) = item
                && can_erase(&function.name)
            {
                functions.insert(function.name.as_str(), &function.body);
            } else if let Some(body) = callable_body(item) {
                pending.extend(call_targets(body));
            }
        }
        let mut used = HashSet::new();
        while let Some(name) = pending.pop() {
            if used.insert(name.to_string())
                && let Some(body) = functions.get(name)
            {
                pending.extend(call_targets(body));
            }
        }
        module.items.retain(|item| match item {
            IrItem::Function(function) => !can_erase(&function.name) || used.contains(&function.name),
            _ => true,
        });
    }
}

fn forwarding_call<'a>(
    block: &'a IrBlock,
    returned: Option<&IrOperand>,
) -> Option<(&'a Option<IrVar>, &'a IrCallTarget, &'a [IrOperand])> {
    let [IrInstruction::Call { dest, func, args }] = block.instructions.as_slice() else { return None };
    let forwards_return = matches!(returned, Some(IrOperand::Var(value)) if dest.as_ref().is_some_and(|dest| dest.id == value.id));
    let forwards_unit =
        *call_result_type(dest.as_ref()) == IrType::Unit && matches!(returned, None | Some(IrOperand::Const(IrConst::Unit)));
    (forwards_return || forwards_unit).then_some((dest, func, args))
}

fn forwarding_arguments(parameters: &[IrParam], args: &[IrOperand]) -> Option<Vec<ForwardArgument>> {
    args.iter()
        .map(|arg| match arg {
            IrOperand::Const(value) => Some(ForwardArgument::Const(value.clone())),
            IrOperand::Var(value) => parameters.iter().position(|param| param.binding.id == value.id).map(ForwardArgument::Parameter),
        })
        .collect()
}

fn validity_call_targets(module: &IrModule) -> HashSet<String> {
    let mut calls = HashSet::new();
    let definitions = module.items.iter().filter_map(|item| match item {
        IrItem::TypeDef(definition) => Some(definition),
        _ => None,
    });
    for definition in definitions.chain(&module.external_type_defs) {
        for predicate in &definition.validity_predicates {
            collect_call_names_from_expr(&predicate.expression, &mut calls);
        }
    }
    let local_prefix = format!("{}::", module.name);
    calls
        .into_iter()
        .map(|name| {
            module
                .source_callable_targets
                .get(&name)
                .map(String::as_str)
                .unwrap_or_else(|| name.strip_prefix(&local_prefix).unwrap_or(&name))
                .to_owned()
        })
        .collect()
}

fn callable_body(item: &IrItem) -> Option<&IrBody> {
    match item {
        IrItem::Function(function) => Some(&function.body),
        IrItem::Action(action) => Some(&action.body),
        IrItem::Lock(lock) => Some(&lock.body),
        IrItem::TypeDef(_) | IrItem::Invariant(_) => None,
    }
}

fn call_targets(body: &IrBody) -> impl Iterator<Item = &str> {
    body.blocks.iter().flat_map(block_call_targets)
}

fn block_call_targets(block: &IrBlock) -> impl Iterator<Item = &str> {
    block.instructions.iter().filter_map(|instruction| match instruction {
        IrInstruction::Call { func: IrCallTarget::Function(name), .. } => Some(name.as_str()),
        _ => None,
    })
}

fn scalar_or_unit(ty: &IrType) -> bool {
    *ty == IrType::Unit || scalar(ty)
}

fn call_result_type(dest: Option<&IrVar>) -> &IrType {
    dest.map_or(&IrType::Unit, |dest| &dest.ty)
}

// Reference parameters can be substituted with their immutable owner for
// value observations. A retained call receives the actual reference.
fn reference_uses_are_read_only(instruction: &IrInstruction) -> bool {
    if let IrInstruction::AllocatedValue(op) = instruction {
        return op.operation.is_read_only()
            && matches!(op.owner.as_ref().map(IrOperand::ty), Some(IrType::Ref(inner)) if *inner == IrType::Named(op.declaration.name.clone()));
    }
    matches!(
        instruction,
        IrInstruction::FieldAccess { .. }
            | IrInstruction::Unary { op: UnaryOp::Deref, .. }
            | IrInstruction::Call { func: IrCallTarget::Function(_), .. }
    ) || visit_instruction_variables(instruction, |var| match var.ty {
        IrType::Ref(_) | IrType::MutRef(_) => Err(()),
        _ => Ok(()),
    })
    .is_ok()
}

// Keep the actual runtime invocation and its failure ABI. This only removes
// the ordinary helper frame around an operation with a closed value result.
fn inline_runtime_call(helper: RuntimeHelper, args: &[IrOperand], records: &HashSet<&str>) -> bool {
    helper.availability() == RuntimeAvailability::Implemented
        && !matches!(helper.return_abi(), RuntimeReturnAbi::NoReturn | RuntimeReturnAbi::Void)
        && matches!(helper.fact_contract(), RuntimeEffectContract::Available(template) if template.processes.is_empty())
        && args.iter().all(|operand| replay_type(&operand.ty(), records))
}

fn replay_type(ty: &IrType, records: &HashSet<&str>) -> bool {
    // Read-only descriptors can flow between admitted operations. Their
    // pointer transport does not make them fields of an owned fixed value.
    value_type(ty, records) || matches!(ty, IrType::Context(_) | IrType::WitnessBytes(_))
}

fn value_type(ty: &IrType, records: &HashSet<&str>) -> bool {
    match ty {
        IrType::Unit | IrType::Address | IrType::Hash => true,
        IrType::Tuple(items) => items.iter().all(|item| value_type(item, records)),
        IrType::Array(item, _) => value_type(item, records),
        IrType::Named(name) => records.contains(name.as_str()) || is_ckb_temporal_scalar_name(name),
        _ => scalar(ty),
    }
}

impl IrGenerator<'_> {
    pub(super) fn active_inline_helpers(&self) -> Option<&InlineHelpers> {
        self.replay_inline_helpers.then_some(&self.inline_helpers)
    }

    pub(super) fn forwarding_discards_scalar_argument(&self, function: &str, index: usize) -> bool {
        self.active_inline_helpers().and_then(|helpers| helpers.plans.get(function)).is_some_and(|plan| {
            scalar_or_unit(&plan.result)
                && plan.parameters.iter().all(scalar)
                && match &plan.body {
                    InlineBody::Value { steps, output, borrows } => {
                        steps.is_empty() && borrows.is_empty() && !matches!(output, InlineOperand::Parameter(used) if *used == index)
                    }
                    InlineBody::Forward(forward) => {
                        !forward.arguments.iter().any(|arg| matches!(arg, ForwardArgument::Parameter(used) if *used == index))
                    }
                    InlineBody::ControlFlow(_) => false,
                }
        })
    }

    pub(super) fn inline_borrowed_argument(
        &self,
        function: &str,
        index: usize,
        argument: &Expr,
        vars: &HashMap<String, IrVar>,
        later_arguments_can_write: bool,
    ) -> Option<InlineArgument> {
        let plan = self.active_inline_helpers()?.plans.get(function)?;
        let IrType::Ref(inner) = plan.parameters.get(index)? else { return None };
        let Expr::Unary(unary) = argument else { return None };
        let (UnaryOp::Ref, Expr::Identifier(name)) = (unary.op, unary.expr.as_ref()) else { return None };
        let owner = vars.get(name)?;
        if owner.ty != **inner {
            return None;
        }
        // An immutable owner remains stable during argument evaluation. For
        // a mutable owner, preserve the reference evaluation point unless
        // the remaining arguments cannot write and replay returns at most a scalar.
        if self.mutable_local_ids.contains(&owner.id) && (!scalar_or_unit(&plan.result) || later_arguments_can_write) {
            return None;
        }
        Some(InlineArgument::Borrow(owner.clone()))
    }

    pub(super) fn materialize_call_arguments(&mut self, args: Vec<InlineArgument>, block: &mut IrBlock) -> Vec<IrOperand> {
        args.into_iter()
            .map(|arg| match arg {
                InlineArgument::Value(operand) => operand,
                InlineArgument::Owned(value) => IrOperand::Var(value),
                InlineArgument::Borrow(owner) => self.materialize_argument_reference(owner, block),
            })
            .collect()
    }

    fn materialize_argument_reference(&mut self, owner: IrVar, block: &mut IrBlock) -> IrOperand {
        let dest = self.new_var("argument_reference", IrType::Ref(Box::new(owner.ty.clone())));
        block.instructions.push(IrInstruction::Unary { dest: dest.clone(), op: UnaryOp::Ref, operand: IrOperand::Var(owner) });
        IrOperand::Var(dest)
    }

    fn materialize_retained_argument(&mut self, operand: IrOperand, original_type: &IrType, block: &mut IrBlock) -> IrOperand {
        if let IrType::Ref(expected) = original_type
            && let IrOperand::Var(owner) = &operand
            && owner.ty == **expected
        {
            // Recreate the reference only on paths that reach the ordinary
            // call. Replay substituted a stable owner for this borrow.
            return self.materialize_argument_reference(owner.clone(), block);
        }
        operand
    }

    pub(super) fn inline_helper_call(
        &mut self,
        function: &str,
        result: &IrType,
        args: &[InlineArgument],
        active: BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> Option<LoweredExpr> {
        let helper = self.active_inline_helpers()?.plans.get(function)?.clone();
        if &helper.result != result
            || helper.parameters.len() != args.len()
            || helper.parameters.iter().zip(args).any(|(ty, argument)| *ty != argument.ty())
            || !scalar_or_unit(result)
                && args
                    .iter()
                    .any(|argument| matches!(argument, InlineArgument::Value(operand) if matches!(operand.ty(), IrType::Ref(_))))
        {
            return None;
        }
        let mut owned_arguments = Vec::new();
        let operands = args
            .iter()
            .enumerate()
            .map(|(index, argument)| match argument {
                InlineArgument::Value(operand) => operand.clone(),
                InlineArgument::Owned(value) => {
                    owned_arguments.push(index);
                    IrOperand::Var(value.clone())
                }
                InlineArgument::Borrow(owner) => IrOperand::Var(owner.clone()),
            })
            .collect::<Vec<_>>();
        let invocation = InlineInvocation { plan: helper, arguments: operands, owned_arguments };
        let (operand, active) = self.replay_inline_helper(invocation, active, blocks);
        // The ordinary calling convention returns an owned value. Preserve
        // it if replay forwards a local the caller can change later.
        let operand = if matches!(&operand, IrOperand::Var(var) if self.mutable_local_ids.contains(&var.id)) {
            IrOperand::Var(self.materialize_owned_operand("inline_result", operand, self.block_mut(blocks, active)))
        } else {
            operand
        };
        Some(LoweredExpr { operand, current: Some(active) })
    }

    fn remember_inline_aggregate(&mut self, aggregate: &IrVar, fields: &[IrOperand]) {
        let variables = fields.iter().map(|field| match field {
            IrOperand::Var(var) if !self.mutable_local_ids.contains(&var.id) => Some(var.clone()),
            _ => None,
        });
        match &aggregate.ty {
            IrType::Array(_, _) => {
                if let Some(variables) = variables.collect::<Option<Vec<_>>>() {
                    self.aggregate_elements.insert(aggregate.id, variables);
                }
            }
            IrType::Tuple(_) => {
                let values = variables.enumerate().filter_map(|(index, var)| Some((index.to_string(), var?))).collect();
                self.aggregate_fields.insert(aggregate.id, values);
            }
            IrType::Named(name) => {
                if let Some(order) = self.type_field_order.get(name) {
                    let values = order.iter().zip(variables).filter_map(|(name, var)| Some((name.clone(), var?))).collect();
                    self.aggregate_fields.insert(aggregate.id, values);
                }
            }
            _ => {}
        }
    }
}
