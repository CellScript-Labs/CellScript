//! Replay nested inline plans without using the compiler thread's call stack.

use super::*;
use control_flow::ControlFlowReplay;
use lexical_borrow::BorrowReplay;

pub(super) struct InlineInvocation {
    pub(super) plan: Arc<InlineHelper>,
    pub(super) arguments: Vec<IrOperand>,
    pub(super) owned_arguments: Vec<usize>,
}

pub(super) enum ReplayProgress {
    Invoke(InlineInvocation),
    Return(IrOperand),
}

enum ReplayFrame {
    Value(ValueReplay),
    ControlFlow(Box<ControlFlowReplay>),
}

enum OpenReplay {
    Frame(ReplayFrame),
    Immediate(IrOperand),
}

struct ValueReplay {
    plan: Arc<InlineHelper>,
    arguments: Vec<IrOperand>,
    results: Vec<IrOperand>,
    borrow_replay: BorrowReplay,
    next_step: usize,
}

impl ValueReplay {
    fn resume(&mut self, generator: &mut IrGenerator<'_>, active: BlockId, blocks: &mut [IrBlock]) -> ReplayProgress {
        let InlineBody::Value { steps, output, borrows } = &self.plan.body else { unreachable!("value replay owns a value plan") };
        loop {
            if let Some(source) = borrows.source_block() {
                let position = generator.block_mut(blocks, active).instructions.len();
                self.borrow_replay.apply(borrows, (source, self.next_step), (active, position), generator);
                if self.next_step == steps.len() {
                    self.borrow_replay.finish(borrows, (active, position), generator);
                }
            }
            let bind = |operand: &InlineOperand| operand.bind(&self.arguments, &self.results, &self.borrow_replay.operands);
            let Some(step) = steps.get(self.next_step) else { return ReplayProgress::Return(bind(output)) };
            self.next_step += 1;
            if let InlineOperation::InlineCall { target, arguments } = &step.operation {
                return ReplayProgress::Invoke(InlineInvocation {
                    plan: generator.inline_helpers.0[target].clone(),
                    arguments: arguments.iter().map(bind).collect(),
                    owned_arguments: Vec::new(),
                });
            }
            let result = generator.emit_inline_step(step, &bind, active, blocks);
            self.results.push(result);
        }
    }
}

impl IrGenerator<'_> {
    pub(super) fn inline_allocated_arguments(
        &mut self,
        arguments: impl Iterator<Item = (IrOperand, IrType)>,
        block: &mut IrBlock,
    ) -> Vec<IrOperand> {
        arguments
            .map(|(operand, ty)| {
                // The original IR already captured arguments whose value
                // must survive further evaluation. A replayed induction
                // variable can still be read from its slot at the operation.
                if matches!(&operand, IrOperand::Var(value) if value.ty == ty) {
                    operand
                } else {
                    IrOperand::Var(self.materialize_operand_with_type("allocated_argument", operand, ty, block))
                }
            })
            .collect()
    }

    pub(super) fn replay_inline_helper(
        &mut self,
        invocation: InlineInvocation,
        mut active: BlockId,
        blocks: &mut Vec<IrBlock>,
    ) -> (IrOperand, BlockId) {
        let mut frames = Vec::new();
        let mut progress = ReplayProgress::Invoke(invocation);
        loop {
            match progress {
                ReplayProgress::Invoke(invocation) => match self.open_inline_replay(invocation, &mut active, blocks) {
                    OpenReplay::Frame(frame) => frames.push(frame),
                    OpenReplay::Immediate(result) => {
                        progress = ReplayProgress::Return(result);
                        continue;
                    }
                },
                ReplayProgress::Return(result) => match frames.last_mut() {
                    None => return (result, active),
                    Some(ReplayFrame::Value(frame)) => frame.results.push(result),
                    Some(ReplayFrame::ControlFlow(frame)) => frame.accept(self, result, active, blocks),
                },
            }
            progress = match frames.last_mut().expect("the current replay has a continuation") {
                ReplayFrame::Value(frame) => frame.resume(self, active, blocks),
                ReplayFrame::ControlFlow(frame) => frame.resume(self, &mut active, blocks),
            };
            if matches!(progress, ReplayProgress::Return(_)) {
                frames.pop();
            }
        }
    }

    fn open_inline_replay(&mut self, mut invocation: InlineInvocation, active: &mut BlockId, blocks: &mut Vec<IrBlock>) -> OpenReplay {
        loop {
            match &invocation.plan.body {
                InlineBody::Value { steps, borrows, .. } => {
                    return OpenReplay::Frame(ReplayFrame::Value(ValueReplay {
                        results: Vec::with_capacity(steps.len()),
                        borrow_replay: BorrowReplay::new(borrows, &invocation.arguments, None, self),
                        plan: invocation.plan,
                        arguments: invocation.arguments,
                        next_step: 0,
                    }));
                }
                InlineBody::ControlFlow(_) => {
                    let frame = ControlFlowReplay::new(self, invocation, active, blocks);
                    return OpenReplay::Frame(ReplayFrame::ControlFlow(Box::new(frame)));
                }
                InlineBody::Forward(forward) => {
                    if let Some(target) = forward.replay_target() {
                        let arguments = forward.arguments.iter().map(|argument| argument.bind(&invocation.arguments)).collect();
                        let owned_arguments = forward.forwarded_owners(invocation.arguments.len(), &invocation.owned_arguments);
                        invocation = InlineInvocation { plan: self.inline_helpers.0[target].clone(), arguments, owned_arguments };
                        continue;
                    }
                    let block = self.block_mut(blocks, *active);
                    let args = forward
                        .arguments
                        .iter()
                        .zip(&forward.parameter_types)
                        .map(|(argument, ty)| self.materialize_retained_argument(argument.bind(&invocation.arguments), ty, block))
                        .collect();
                    let result = forward.has_result.then_some(&invocation.plan.result);
                    return OpenReplay::Immediate(self.emit_inline_retained_call(&forward.target, args, result, block));
                }
            }
        }
    }

    fn emit_inline_step(
        &mut self,
        step: &InlineStep,
        bind: &impl Fn(&InlineOperand) -> IrOperand,
        active: BlockId,
        blocks: &mut [IrBlock],
    ) -> IrOperand {
        match &step.operation {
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
            InlineOperation::InlineCall { .. } => unreachable!("expanded calls are scheduled by the replay stack"),
            InlineOperation::RetainedCall { target, arguments, has_result } => {
                let block = self.block_mut(blocks, active);
                let args = arguments
                    .iter()
                    .map(|(argument, original_type)| self.materialize_retained_argument(bind(argument), original_type, block))
                    .collect();
                self.emit_inline_retained_call(target, args, has_result.then_some(&step.ty), block)
            }
            InlineOperation::AllocatedRead(read) => {
                let args = self.inline_allocated_arguments(
                    read.arguments.iter().map(|(operand, ty)| (bind(operand), ty.clone())),
                    self.block_mut(blocks, active),
                );
                let dest = self.new_var("collection_result", step.ty.clone());
                self.block_mut(blocks, active).instructions.push(IrInstruction::AllocatedValue(IrAllocatedValue {
                    dest: Some(dest.clone()),
                    owner: Some(bind(&read.owner)),
                    declaration: read.declaration.clone(),
                    member: Some(read.member),
                    operation: read.operation,
                    args,
                }));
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
                    return IrOperand::Var(value.clone());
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
        }
    }

    fn emit_inline_retained_call(
        &mut self,
        target: &IrCallTarget,
        args: Vec<IrOperand>,
        result: Option<&IrType>,
        block: &mut IrBlock,
    ) -> IrOperand {
        let name = if target.runtime_helper().is_some() { "inline_runtime_value" } else { "call_tmp" };
        let dest = result.map(|ty| self.new_var(name, ty.clone()));
        block.instructions.push(IrInstruction::Call { dest: dest.clone(), func: target.clone(), args });
        dest.map_or(IrOperand::Const(IrConst::Unit), IrOperand::Var)
    }
}

impl InlineForward {
    fn forwarded_owners(&self, argument_count: usize, owned: &[usize]) -> Vec<usize> {
        if owned.is_empty() {
            return Vec::new();
        }
        // An owned snapshot can move into a mutable parameter only when the
        // same snapshot will not also be observed through another parameter.
        let mut uses = vec![0; argument_count];
        for argument in &self.arguments {
            if let ForwardArgument::Parameter(index) = argument {
                uses[*index] += 1;
            }
        }
        self.arguments
            .iter()
            .enumerate()
            .filter_map(|(index, argument)| match argument {
                ForwardArgument::Parameter(source) if uses[*source] == 1 && owned.contains(source) => Some(index),
                _ => None,
            })
            .collect()
    }
}
