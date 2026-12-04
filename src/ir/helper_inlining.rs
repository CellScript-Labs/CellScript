//! Replay checked value programs after their operands are evaluated.

use super::*;
use cellscript_artifact_checker::effect_facts::runtime::RuntimeEffectContract;
use cellscript_artifact_checker::runtime_contract::{RuntimeAvailability, RuntimeReturnAbi};

mod control_flow;
use control_flow::InlineControlFlow;

// A body used once can move into its caller without duplicating its code.
// Budget copies across multiple sites and bound recursive replay separately.
const MAX_INLINE_DEPTH: usize = 128;
const MAX_DUPLICATED_STEPS: usize = 16;

#[derive(Clone, Default)]
pub(super) struct InlineHelpers(HashMap<String, InlineHelper>);

pub(super) enum InlineArgument {
    Value(IrOperand),
    Borrow(IrVar),
}

impl InlineArgument {
    fn ty(&self) -> IrType {
        match self {
            Self::Value(operand) => operand.ty(),
            Self::Borrow(owner) => IrType::Ref(Box::new(owner.ty.clone())),
        }
    }
}

#[derive(Clone)]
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

#[derive(Clone)]
enum InlineBody {
    Value { steps: Vec<InlineStep>, output: InlineOperand },
    ControlFlow(InlineControlFlow),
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

#[derive(Clone)]
struct InlineStep {
    ty: IrType,
    operation: InlineOperation,
}

#[derive(Clone)]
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
    Call { target: String, arguments: Vec<InlineOperand> },
    RuntimeCall { helper: RuntimeHelper, arguments: Vec<InlineOperand> },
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
        let mut plans = Self::default();
        for _ in 0..=MAX_INLINE_DEPTH {
            let previous_count = plans.0.len();
            for item in &source.items {
                let IrItem::Function(function) = item else { continue };
                if plans.0.contains_key(&function.name) {
                    continue;
                }
                let limit = match call_counts.get(function.name.as_str()).copied().unwrap_or_default() {
                    0 => 0,
                    1 => usize::MAX,
                    sites => MAX_DUPLICATED_STEPS / sites,
                };
                if let Some(plan) = plans.plan(function, &values, limit) {
                    plans.0.insert(function.name.clone(), plan);
                }
            }
            if plans.0.len() == previous_count {
                break;
            }
        }
        plans
    }

    fn call_plan(&self, target: &str, dest: &IrVar, args: &[IrOperand]) -> Option<&InlineHelper> {
        let plan = self.0.get(target)?;
        (dest.ty == plan.result
            && args.len() == plan.parameters.len()
            && args.iter().zip(&plan.parameters).all(|(argument, ty)| argument.ty() == *ty))
        .then_some(plan)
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
                (param.is_mut && !scalar(&param.ty))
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
                return Some(InlineHelper { parameters, result, body: InlineBody::ControlFlow(control_flow), cost });
            }
        };
        let IrTerminator::Return(Some(returned)) = &block.terminator else { return None };
        if block.runtime_error.is_some() || returned.ty() != result {
            return None;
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
                    let callee = self.call_plan(target, dest, args)?;
                    cost.include(callee.cost, limit)?;
                    (
                        dest,
                        InlineOperation::Call {
                            target: target.clone(),
                            arguments: args.iter().map(read).collect::<Option<Vec<_>>>()?,
                        },
                    )
                }
                IrInstruction::Call { dest: Some(dest), func: IrCallTarget::Runtime(helper), args }
                    if inline_runtime_call(*helper, args, records) =>
                {
                    (dest, InlineOperation::RuntimeCall { helper: *helper, arguments: args.iter().map(read).collect::<Option<_>>()? })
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
    body.blocks.iter().flat_map(|block| &block.instructions).filter_map(|instruction| match instruction {
        IrInstruction::Call { func: IrCallTarget::Function(name), .. } => Some(name.as_str()),
        _ => None,
    })
}

fn scalar(ty: &IrType) -> bool {
    matches!(ty, IrType::U8 | IrType::U16 | IrType::U32 | IrType::I32 | IrType::U64 | IrType::U128 | IrType::Bool)
}

// Reference parameters can be substituted with their immutable owner only
// when the typed program observes the value. A resolved call checks the same
// rule transitively through its admitted callee plan.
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
                && matches!(&plan.body, InlineBody::Value { steps, output }
                    if steps.is_empty() && !matches!(output, InlineOperand::Parameter(used) if *used == index))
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
                InlineArgument::Borrow(owner) => {
                    let dest = self.new_var("argument_reference", IrType::Ref(Box::new(owner.ty.clone())));
                    block.instructions.push(IrInstruction::Unary {
                        dest: dest.clone(),
                        op: UnaryOp::Ref,
                        operand: IrOperand::Var(owner),
                    });
                    IrOperand::Var(dest)
                }
            })
            .collect()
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
        let operands = args
            .iter()
            .map(|argument| match argument {
                InlineArgument::Value(operand) => operand.clone(),
                InlineArgument::Borrow(owner) => IrOperand::Var(owner.clone()),
            })
            .collect::<Vec<_>>();
        let (operand, active) = self.replay_inline_helper(&helper, &operands, active, blocks);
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
        mut active: BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> (IrOperand, BlockId) {
        let (steps, output) = match &plan.body {
            InlineBody::Value { steps, output } => (steps, output),
            InlineBody::ControlFlow(body) => return self.replay_inline_control_flow(body, &plan.result, args, active, blocks),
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
                InlineOperation::Call { target, arguments } => {
                    let callee = self.inline_helpers.0[target].clone();
                    let arguments = arguments.iter().map(bind).collect::<Vec<_>>();
                    let (result, continuation) = self.replay_inline_helper(&callee, &arguments, active, blocks);
                    active = continuation;
                    result
                }
                InlineOperation::RuntimeCall { helper, arguments } => {
                    let dest = self.new_var("inline_runtime_value", step.ty.clone());
                    self.block_mut(blocks, active).instructions.push(IrInstruction::Call {
                        dest: Some(dest.clone()),
                        func: IrCallTarget::Runtime(*helper),
                        args: arguments.iter().map(bind).collect(),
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
