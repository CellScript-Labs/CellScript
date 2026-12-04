//! Replay checked value programs after their operands are evaluated.

use super::*;
use cellscript_artifact_checker::effect_facts::runtime::RuntimeEffectContract;
use cellscript_artifact_checker::runtime_contract::{RuntimeAvailability, RuntimeReturnAbi};
use std::collections::VecDeque;
use std::sync::Arc;

mod control_flow;
use control_flow::InlineControlFlow;

// A body used once can move into its caller without duplicating its code.
// Budget copies across multiple sites and bound recursive replay separately.
const MAX_INLINE_DEPTH: usize = 128;
const MAX_DUPLICATED_STEPS: usize = 16;

#[derive(Clone, Default)]
pub(super) struct InlineHelpers(HashMap<String, Arc<InlineHelper>>);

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
}

#[derive(Clone, Copy, Default)]
struct InlineCost {
    steps: usize,
    depth: usize,
}

impl InlineCost {
    fn add_steps(&mut self, steps: usize, limit: usize) -> Option<()> {
        self.steps = self.steps.checked_add(steps)?;
        (self.steps <= limit).then_some(())
    }

    fn include(&mut self, callee: Self, limit: usize) -> Option<()> {
        self.depth = self.depth.max(callee.depth + 1);
        if self.depth > MAX_INLINE_DEPTH {
            return None;
        }
        self.add_steps(callee.steps, limit)
    }
}

enum InlineBody {
    Value { steps: Vec<InlineStep>, output: InlineOperand },
    ControlFlow(Box<InlineControlFlow>),
    Forward(InlineForward),
}

/// A tail call whose arguments are only parameter uses or typed constants.
/// The route already points to its terminal callable.
struct InlineForward {
    target: String,
    parameter_types: Vec<IrType>,
    arguments: Vec<ForwardArgument>,
    replay: bool,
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
    Const(IrConst),
}

impl InlineOperand {
    fn bind(&self, parameters: &[IrOperand], results: &[IrOperand]) -> IrOperand {
        match self {
            Self::Parameter(index) => parameters[*index].clone(),
            Self::Result(index) => results[*index].clone(),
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
    InlineCall { target: String, arguments: Vec<InlineOperand> },
    RetainedCall { target: IrCallTarget, arguments: Vec<(InlineOperand, IrType)> },
}

#[derive(PartialEq, Eq)]
enum CallInlining {
    Expand,
    Retain,
}

impl InlineHelpers {
    pub(super) fn collect(source: &IrModule) -> Self {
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
        let mut plans = Self::default();
        while let Some(name) = ready.pop_front() {
            let limit = match call_counts.get(name).copied().unwrap_or_default() {
                0 => 0,
                1 => usize::MAX,
                sites => MAX_DUPLICATED_STEPS / sites,
            };
            if let Some(plan) = plans.plan(functions[name], &values, limit) {
                plans.0.insert(name.to_string(), Arc::new(plan));
            }
            for caller in callers.remove(name).into_iter().flatten() {
                let remaining = outstanding.get_mut(caller).expect("typed call has a caller");
                *remaining -= 1;
                if *remaining == 0 {
                    ready.push_back(caller);
                }
            }
        }
        plans
    }

    fn call_plan(&self, target: &str, dest: &IrVar, args: &[IrOperand]) -> Option<&InlineHelper> {
        let plan = self.0.get(target)?;
        (dest.ty == plan.result
            && args.len() == plan.parameters.len()
            && args.iter().zip(&plan.parameters).all(|(argument, ty)| argument.ty() == *ty))
        .then_some(plan.as_ref())
    }

    fn nested_call(
        &self,
        target: &str,
        dest: &IrVar,
        args: &[IrOperand],
        records: &HashSet<&str>,
        cost: &mut InlineCost,
        limit: usize,
    ) -> Option<CallInlining> {
        let mut expanded = *cost;
        if let Some(callee) = self.call_plan(target, dest, args)
            && expanded.include(callee.cost, limit).is_some()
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

    fn plan(&self, function: &IrFunction, records: &HashSet<&str>, limit: usize) -> Option<InlineHelper> {
        let result = function.return_type.as_ref()?.clone();
        if !function.body.enforced_claims.is_empty()
            || !function.effects.allows_observation()
            || !function.body.borrow_regions.is_empty()
            || !function.body.trusted_external_calls.is_empty()
            || !function.body.zk_origins.is_empty()
            || !(value_type(&result, records) || matches!(result, IrType::WitnessBytes(_)))
            || function.params.iter().any(|param| {
                (param.is_mut && !value_type(&param.ty, records))
                    || param.is_ref
                    || param.is_read_ref
                    || param.source != ParamSource::Default
                    || !replay_type(&param.ty, records) && !matches!(&param.ty, IrType::Ref(inner) if value_type(inner, records))
            })
        {
            return None;
        }
        let parameters = function.params.iter().map(|param| param.ty.clone()).collect();
        let block = match function.body.blocks.as_slice() {
            [block] if function.params.iter().all(|param| !param.is_mut) => block,
            _ => {
                let (control_flow, cost) = InlineControlFlow::plan(function, records, &result, self, limit)?;
                return Some(InlineHelper { parameters, result, body: InlineBody::ControlFlow(Box::new(control_flow)), cost });
            }
        };
        let IrTerminator::Return(Some(returned)) = &block.terminator else { return None };
        if block.runtime_error.is_some() || returned.ty() != result {
            return None;
        }
        if let Some((body, cost)) = self.plan_forward(block, returned, &function.params, limit) {
            return Some(InlineHelper { parameters, result, body, cost });
        }
        let mut values = function
            .params
            .iter()
            .enumerate()
            .map(|(index, param)| (param.binding.id, InlineOperand::Parameter(index)))
            .collect::<HashMap<_, _>>();
        let mut steps = Vec::new();
        let mut cost = InlineCost::default();
        for instruction in &block.instructions {
            cost.add_steps(1, limit)?;
            if !reference_uses_are_read_only(instruction) {
                return None;
            }
            let read = |operand: &IrOperand| match operand {
                IrOperand::Var(var) => values.get(&var.id).cloned(),
                IrOperand::Const(value) => Some(InlineOperand::Const(value.clone())),
            };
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
                IrInstruction::Call { dest: Some(dest), func: IrCallTarget::Function(target), args } => {
                    let arguments = args.iter().map(read).collect::<Option<Vec<_>>>()?;
                    let operation = match self.nested_call(target, dest, args, records, &mut cost, limit)? {
                        CallInlining::Expand => InlineOperation::InlineCall { target: target.clone(), arguments },
                        CallInlining::Retain => InlineOperation::RetainedCall {
                            target: IrCallTarget::Function(target.clone()),
                            arguments: arguments.into_iter().zip(args.iter().map(IrOperand::ty)).collect(),
                        },
                    };
                    (dest, operation)
                }
                IrInstruction::Call { dest: Some(dest), func: IrCallTarget::Runtime(helper), args }
                    if inline_runtime_call(*helper, args, records) =>
                {
                    (
                        dest,
                        InlineOperation::RetainedCall {
                            target: IrCallTarget::Runtime(*helper),
                            arguments: args.iter().map(|arg| Some((read(arg)?, arg.ty()))).collect::<Option<_>>()?,
                        },
                    )
                }
                _ => return None,
            };
            if !replay_type(&dest.ty, records) || values.insert(dest.id, InlineOperand::Result(steps.len())).is_some() {
                return None;
            }
            steps.push(InlineStep { ty: dest.ty.clone(), operation });
        }
        let output = match returned {
            IrOperand::Const(value) => InlineOperand::Const(value.clone()),
            IrOperand::Var(var) => values.get(&var.id)?.clone(),
        };
        Some(InlineHelper { parameters, result, body: InlineBody::Value { steps, output }, cost })
    }

    fn plan_forward(
        &self,
        block: &IrBlock,
        returned: &IrOperand,
        parameters: &[IrParam],
        limit: usize,
    ) -> Option<(InlineBody, InlineCost)> {
        let [IrInstruction::Call { dest: Some(dest), func: IrCallTarget::Function(called), args }] = block.instructions.as_slice()
        else {
            return None;
        };
        if !matches!(returned, IrOperand::Var(value) if value.id == dest.id) {
            return None;
        }
        let mut arguments = args
            .iter()
            .map(|arg| match arg {
                IrOperand::Const(value) => Some(ForwardArgument::Const(value.clone())),
                IrOperand::Var(value) => {
                    parameters.iter().position(|param| param.binding.id == value.id).map(ForwardArgument::Parameter)
                }
            })
            .collect::<Option<Vec<_>>>()?;

        let (target, parameter_types, terminal) = match self.call_plan(called, dest, args) {
            Some(InlineHelper { body: InlineBody::Forward(forward), .. }) => {
                arguments = forward.arguments.iter().map(|argument| argument.substitute(&arguments)).collect();
                let terminal = forward.replay.then(|| self.0[&forward.target].as_ref());
                (forward.target.clone(), forward.parameter_types.clone(), terminal)
            }
            terminal => (called.clone(), args.iter().map(IrOperand::ty).collect(), terminal),
        };
        if let Some(terminal) = terminal.filter(|plan| plan.cost.steps <= limit) {
            if let InlineBody::Value { steps, output } = &terminal.body
                && steps.is_empty()
            {
                // Preserve the existing dead-argument handling for scalar
                // functions that eventually just return an input or literal.
                let output = match output {
                    InlineOperand::Parameter(index) => arguments[*index].clone().into(),
                    InlineOperand::Const(_) => output.clone(),
                    InlineOperand::Result(_) => unreachable!("a zero-step plan has no intermediate results"),
                };
                return Some((InlineBody::Value { steps: Vec::new(), output }, terminal.cost));
            }
            return Some((InlineBody::Forward(InlineForward { target, parameter_types, arguments, replay: true }), terminal.cost));
        }
        // This substitutes one ordinary call for another. Even at a heavily
        // shared site, it does not duplicate the pointed-to body.
        Some((
            InlineBody::Forward(InlineForward { target, parameter_types, arguments, replay: false }),
            InlineCost { steps: 1, depth: 0 },
        ))
    }

    pub(super) fn prune(&self, module: &mut IrModule) -> Vec<String> {
        if self.0.is_empty() || !module.items.iter().any(|item| matches!(item, IrItem::Action(_) | IrItem::Lock(_))) {
            return Vec::new();
        }
        let mut validity_calls = HashSet::new();
        let definitions = module.items.iter().filter_map(|item| match item {
            IrItem::TypeDef(definition) => Some(definition),
            _ => None,
        });
        for definition in definitions.chain(&module.external_type_defs) {
            for predicate in &definition.validity_predicates {
                collect_call_names_from_expr(&predicate.expression, &mut validity_calls);
            }
        }
        let local_prefix = format!("{}::", module.name);
        let mut pending = validity_calls
            .iter()
            .map(|name| {
                module
                    .source_callable_targets
                    .get(name)
                    .map_or_else(|| name.strip_prefix(&local_prefix).unwrap_or(name), String::as_str)
            })
            .collect::<Vec<_>>();
        let mut functions = HashMap::new();
        for item in &module.items {
            if let IrItem::Function(function) = item
                && self.0.contains_key(&function.name)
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
        let mut erased = Vec::new();
        module.items.retain(|item| match item {
            IrItem::Function(function) if self.0.contains_key(&function.name) && !used.contains(&function.name) => {
                erased.push(function.name.clone());
                false
            }
            _ => true,
        });
        erased
    }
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

fn scalar(ty: &IrType) -> bool {
    matches!(ty, IrType::U8 | IrType::U16 | IrType::U32 | IrType::I32 | IrType::U64 | IrType::U128 | IrType::Bool)
}

// Reference parameters can be substituted with their immutable owner for
// value observations. A retained call receives the actual reference.
fn reference_uses_are_read_only(instruction: &IrInstruction) -> bool {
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
    pub(super) fn forwarding_discards_scalar_argument(&self, function: &str, index: usize) -> bool {
        self.inline_helpers.0.get(function).is_some_and(|plan| {
            scalar(&plan.result)
                && plan.parameters.iter().all(scalar)
                && match &plan.body {
                    InlineBody::Value { steps, output } => {
                        steps.is_empty() && !matches!(output, InlineOperand::Parameter(used) if *used == index)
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
        let plan = self.inline_helpers.0.get(function)?;
        let IrType::Ref(inner) = plan.parameters.get(index)? else { return None };
        let Expr::Unary(unary) = argument else { return None };
        let (UnaryOp::Ref, Expr::Identifier(name)) = (unary.op, unary.expr.as_ref()) else { return None };
        let owner = vars.get(name)?;
        if owner.ty != **inner {
            return None;
        }
        // An immutable owner remains stable during argument evaluation. For
        // a mutable owner, preserve the reference evaluation point unless
        // the remaining arguments cannot write and replay returns a scalar.
        if self.mutable_local_ids.contains(&owner.id) && (!scalar(&plan.result) || later_arguments_can_write) {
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
        let helper = self.inline_helpers.0.get(function)?.clone();
        if &helper.result != result
            || helper.parameters.len() != args.len()
            || helper.parameters.iter().zip(args).any(|(ty, argument)| *ty != argument.ty())
            || !scalar(result)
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
        let (operand, active) = self.replay_inline_helper(&helper, &operands, &owned_arguments, active, blocks);
        // The ordinary calling convention returns an owned value. Preserve
        // it if replay forwards a local the caller can change later.
        let operand = if matches!(&operand, IrOperand::Var(var) if self.mutable_local_ids.contains(&var.id)) {
            IrOperand::Var(self.materialize_owned_operand("inline_result", operand, self.block_mut(blocks, active)))
        } else {
            operand
        };
        Some(LoweredExpr { operand, current: Some(active) })
    }

    fn replay_inline_helper(
        &mut self,
        plan: &InlineHelper,
        args: &[IrOperand],
        owned_arguments: &[usize],
        mut active: BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> (IrOperand, BlockId) {
        let (steps, output) = match &plan.body {
            InlineBody::Value { steps, output } => (steps, output),
            InlineBody::ControlFlow(body) => {
                return self.replay_inline_control_flow(body, &plan.result, args, owned_arguments, active, blocks);
            }
            InlineBody::Forward(forward) => {
                return self.replay_forward(forward, &plan.result, args, owned_arguments, active, blocks);
            }
        };
        let mut results = Vec::with_capacity(steps.len());
        for step in steps {
            let bind = |operand: &InlineOperand| operand.bind(args, &results);
            let result = match &step.operation {
                InlineOperation::LoadConst(value) => {
                    let dest = self.new_var("inline_constant", step.ty.clone());
                    self.block_mut(blocks, active)
                        .instructions
                        .push(IrInstruction::LoadConst { dest: dest.clone(), value: value.clone() });
                    IrOperand::Var(dest)
                }
                InlineOperation::Move(value) => {
                    let value = bind(value);
                    let dest = self.new_var("inline_value", step.ty.clone());
                    self.copy_aggregate_metadata(&value, dest.id);
                    self.block_mut(blocks, active).instructions.push(IrInstruction::Move { dest: dest.clone(), src: value });
                    IrOperand::Var(dest)
                }
                InlineOperation::InlineCall { target, arguments } => {
                    let callee = self.inline_helpers.0[target].clone();
                    let arguments = arguments.iter().map(bind).collect::<Vec<_>>();
                    let (result, continuation) = self.replay_inline_helper(&callee, &arguments, &[], active, blocks);
                    active = continuation;
                    result
                }
                InlineOperation::RetainedCall { target, arguments } => {
                    let name = if matches!(target, IrCallTarget::Runtime(_)) { "inline_runtime_value" } else { "call_tmp" };
                    let args = arguments
                        .iter()
                        .map(|(argument, original_type)| {
                            self.materialize_retained_argument(bind(argument), original_type, self.block_mut(blocks, active))
                        })
                        .collect();
                    let dest = self.new_var(name, step.ty.clone());
                    self.block_mut(blocks, active).instructions.push(IrInstruction::Call {
                        dest: Some(dest.clone()),
                        func: target.clone(),
                        args,
                    });
                    IrOperand::Var(dest)
                }
                InlineOperation::Field { object, field } => {
                    let object = bind(object);
                    if let IrOperand::Var(base) = &object
                        && !self.is_mutable_value_aggregate(base)
                        && let Some(projected) = self.aggregate_fields.get(&base.id).and_then(|fields| fields.get(field))
                        && projected.ty == step.ty
                        && self.aggregate_field_read_dominates(projected.id)
                    {
                        IrOperand::Var(projected.clone())
                    } else {
                        let dest = self.new_var("inline_field", step.ty.clone());
                        self.block_mut(blocks, active).instructions.push(IrInstruction::FieldAccess {
                            dest: dest.clone(),
                            obj: object,
                            field: field.clone(),
                        });
                        IrOperand::Var(dest)
                    }
                }
                InlineOperation::Binary { op, left, right } => {
                    let dest = self.new_var("inline_result", step.ty.clone());
                    self.block_mut(blocks, active).instructions.push(IrInstruction::Binary {
                        dest: dest.clone(),
                        op: *op,
                        left: bind(left),
                        right: bind(right),
                    });
                    IrOperand::Var(dest)
                }
                InlineOperation::Unary { op, operand } => {
                    let dest = self.new_var("inline_result", step.ty.clone());
                    self.block_mut(blocks, active).instructions.push(IrInstruction::Unary {
                        dest: dest.clone(),
                        op: *op,
                        operand: bind(operand),
                    });
                    IrOperand::Var(dest)
                }
                InlineOperation::Deref(operand) => {
                    let operand = bind(operand);
                    if operand.ty() == step.ty {
                        operand
                    } else {
                        let dest = self.new_var("inline_deref", step.ty.clone());
                        self.block_mut(blocks, active).instructions.push(IrInstruction::Unary {
                            dest: dest.clone(),
                            op: UnaryOp::Deref,
                            operand,
                        });
                        IrOperand::Var(dest)
                    }
                }
                InlineOperation::Index { array, index } => {
                    let (arr, idx) = (bind(array), bind(index));
                    if let IrOperand::Var(base) = &arr
                        && !self.is_mutable_value_aggregate(base)
                        && let Some(index) = const_usize_operand(&idx)
                        && let Some(value) = self.aggregate_elements.get(&base.id).and_then(|elements| elements.get(index))
                        && self.aggregate_field_read_dominates(value.id)
                    {
                        results.push(IrOperand::Var(value.clone()));
                        continue;
                    }
                    let dest = self.new_var("inline_element", step.ty.clone());
                    self.block_mut(blocks, active).instructions.push(IrInstruction::Index { dest: dest.clone(), arr, idx });
                    IrOperand::Var(dest)
                }
                InlineOperation::Tuple(fields) => {
                    let fields = fields.iter().map(bind).collect::<Vec<_>>();
                    let dest = self.new_var("inline_aggregate", step.ty.clone());
                    self.remember_inline_aggregate(&dest, &fields);
                    self.block_mut(blocks, active).instructions.push(IrInstruction::Tuple { dest: dest.clone(), fields });
                    IrOperand::Var(dest)
                }
                InlineOperation::EnumConstruct { owner, variant, fields } => {
                    let dest = self.new_var("inline_enum", step.ty.clone());
                    self.block_mut(blocks, active).instructions.push(IrInstruction::EnumConstruct {
                        dest: dest.clone(),
                        enum_name: owner.clone(),
                        variant: variant.clone(),
                        fields: fields.iter().map(bind).collect(),
                    });
                    IrOperand::Var(dest)
                }
                InlineOperation::EnumTag { owner, operand } => {
                    let dest = self.new_var("inline_tag", step.ty.clone());
                    self.block_mut(blocks, active).instructions.push(IrInstruction::EnumTag {
                        dest: dest.clone(),
                        operand: bind(operand),
                        enum_name: owner.clone(),
                    });
                    IrOperand::Var(dest)
                }
                InlineOperation::EnumPayload { owner, operand, variant, field_index } => {
                    let dest = self.new_var("inline_payload", step.ty.clone());
                    self.block_mut(blocks, active).instructions.push(IrInstruction::EnumPayload {
                        dest: dest.clone(),
                        operand: bind(operand),
                        enum_name: owner.clone(),
                        variant: variant.clone(),
                        field_index: *field_index,
                    });
                    IrOperand::Var(dest)
                }
            };
            results.push(result);
        }
        (output.bind(args, &results), active)
    }

    fn replay_forward(
        &mut self,
        forward: &InlineForward,
        result: &IrType,
        args: &[IrOperand],
        owned_arguments: &[usize],
        active: BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> (IrOperand, BlockId) {
        let arguments = forward.arguments.iter().map(|argument| argument.bind(args));
        if forward.replay {
            // An owned snapshot can move into a mutable parameter only if
            // no other parameter will still observe that same snapshot.
            let mut uses = vec![0; args.len()];
            for argument in &forward.arguments {
                if let ForwardArgument::Parameter(index) = argument {
                    uses[*index] += 1;
                }
            }
            let owned = forward
                .arguments
                .iter()
                .enumerate()
                .filter_map(|(index, argument)| match argument {
                    ForwardArgument::Parameter(source) if uses[*source] == 1 && owned_arguments.contains(source) => Some(index),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let callee = self.inline_helpers.0[&forward.target].clone();
            return self.replay_inline_helper(&callee, &arguments.collect::<Vec<_>>(), &owned, active, blocks);
        }

        let block = self.block_mut(blocks, active);
        let args =
            arguments.zip(&forward.parameter_types).map(|(value, ty)| self.materialize_retained_argument(value, ty, block)).collect();
        let dest = self.new_var("call_tmp", result.clone());
        block.instructions.push(IrInstruction::Call {
            dest: Some(dest.clone()),
            func: IrCallTarget::Function(forward.target.clone()),
            args,
        });
        (IrOperand::Var(dest), active)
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
