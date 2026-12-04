//! Route a locally constructed enum to its matching arm before packing it.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;

use super::aggregate_storage::compact_scalar_locals;
use super::condition_fusion::{lifecycle_anchors, targets};
use super::type_visit::visit_instruction_variable_accesses;
use super::u128_storage::{exclude_written_u128_locals, owned_u128_locals, readonly_witness_u128};
use super::{
    scalar, BinaryOp, BlockId, IrBlock, IrBody, IrConst, IrEnumLayout, IrInstruction, IrItem, IrModule, IrOperand, IrParam,
    IrTerminator, IrType, IrVar,
};
use crate::ast::UnaryOp;
use crate::runtime_errors::CellScriptRuntimeError;

pub(crate) fn fuse_constructor_dispatch(module: &mut IrModule) {
    if !module.enum_layouts.values().any(IrEnumLayout::has_payload) {
        return;
    }
    let called = module
        .items
        .iter()
        .filter_map(|item| match item {
            IrItem::Action(value) => Some(&value.body),
            IrItem::Function(value) => Some(&value.body),
            IrItem::Lock(value) => Some(&value.body),
            _ => None,
        })
        .flat_map(|body| &body.blocks)
        .flat_map(|block| &block.instructions)
        .filter_map(|instruction| match instruction {
            IrInstruction::Call { func, .. } => func.function_symbol().map(str::to_owned),
            _ => None,
        })
        .collect::<HashSet<_>>();
    for item in &mut module.items {
        let (body, params, witness, mut protected) = match item {
            IrItem::Action(action) => {
                let anchors = lifecycle_anchors(action).collect::<HashSet<_>>();
                (&mut action.body, &action.params, !called.contains(&action.name), anchors)
            }
            IrItem::Function(value) => (&mut value.body, &value.params, false, HashSet::new()),
            IrItem::Lock(value) => (&mut value.body, &value.params, !called.contains(&value.name), HashSet::new()),
            _ => continue,
        };
        if !body.borrow_regions.is_empty()
            || !body.zk_origins.is_empty()
            || !body.blocks.iter().any(|block| matches!(block.instructions.first(), Some(IrInstruction::EnumTag { .. })))
        {
            continue;
        }
        protected.extend(body.enforced_claims.iter().flat_map(|claim| {
            [claim.condition_block, claim.success_block, claim.failure_block]
                .into_iter()
                .chain(claim.following_conditions.iter().copied())
        }));
        protected.extend(body.blocks.first().map(|block| block.id));
        fuse_body(body, params, witness, &module.enum_layouts, &protected);
    }
}

struct Analysis<'a> {
    blocks: HashMap<BlockId, &'a IrBlock>,
    incoming: HashMap<BlockId, Vec<BlockId>>,
    reads: HashMap<usize, usize>,
    writes: HashMap<usize, usize>,
    readable_wide: HashSet<usize>,
    protected: &'a HashSet<BlockId>,
}

impl<'a> Analysis<'a> {
    fn new(body: &'a IrBody, params: &[IrParam], witness: bool, protected: &'a HashSet<BlockId>) -> Self {
        let mut witnesses = params
            .iter()
            .filter(|param| witness && readonly_witness_u128(param) && body.cell_binding_for_local(param.binding.id).is_none())
            .map(|param| param.binding.id)
            .collect();
        exclude_written_u128_locals(body, &mut witnesses);
        let mut result = Self {
            blocks: body.blocks.iter().map(|block| (block.id, block)).collect(),
            incoming: HashMap::new(),
            reads: HashMap::new(),
            writes: params.iter().map(|param| (param.binding.id, 1)).collect(),
            readable_wide: owned_u128_locals(body, params),
            protected,
        };
        result.readable_wide.extend(witnesses);
        for block in &body.blocks {
            for target in targets(&block.terminator).into_iter().flatten() {
                result.incoming.entry(target).or_default().push(block.id);
            }
            for instruction in &block.instructions {
                visit_instruction_variable_accesses(instruction, |value, write| {
                    let counts = if write { &mut result.writes } else { &mut result.reads };
                    *counts.entry(value.id).or_default() += 1;
                    Ok::<_, Infallible>(())
                })
                .unwrap();
            }
            if let IrTerminator::Branch { cond: IrOperand::Var(value), .. } | IrTerminator::Return(Some(IrOperand::Var(value))) =
                &block.terminator
            {
                *result.reads.entry(value.id).or_default() += 1;
            }
        }
        result
    }

    fn predecessors(&self, block: BlockId) -> &[BlockId] {
        self.incoming.get(&block).map_or(&[], Vec::as_slice)
    }

    fn use_count(&self, value: &IrVar) -> usize {
        self.reads.get(&value.id).copied().unwrap_or(0)
    }

    fn temporary(&self, value: &IrVar, reads: usize) -> bool {
        self.writes.get(&value.id) == Some(&1) && self.use_count(value) == reads
    }

    fn scalar_payload(&self, field: &IrOperand) -> bool {
        scalar(&field.ty())
            && !matches!(field, IrOperand::Var(value) if value.ty == IrType::U128 && !self.readable_wide.contains(&value.id))
    }
}

#[derive(Default)]
struct Rewrite {
    remove_blocks: HashSet<BlockId>,
    remove_locals: HashSet<usize>,
    replacements: HashMap<BlockId, IrBlock>,
}

fn fuse_body(
    body: &mut IrBody,
    params: &[IrParam],
    witness: bool,
    layouts: &HashMap<String, IrEnumLayout>,
    protected: &HashSet<BlockId>,
) {
    let analysis = Analysis::new(body, params, witness, protected);
    let mut rewrite = Rewrite::default();
    let mut changed = HashSet::new();
    for head in &body.blocks {
        let Some(plan) = plan(&analysis, head, layouts) else { continue };
        let blocks = plan.remove_blocks.iter().chain(plan.replacements.keys());
        if blocks.clone().any(|block| changed.contains(block)) {
            continue;
        }
        changed.extend(blocks.copied());
        rewrite.remove_blocks.extend(plan.remove_blocks);
        rewrite.remove_locals.extend(plan.remove_locals);
        rewrite.replacements.extend(plan.replacements);
    }
    if changed.is_empty() {
        return;
    }
    body.blocks.retain_mut(|block| {
        if let Some(replacement) = rewrite.replacements.remove(&block.id) {
            *block = replacement;
        }
        !rewrite.remove_blocks.contains(&block.id)
    });
    body.source_bindings.retain(|binding| !rewrite.remove_locals.contains(&binding.value.id));
    compact_scalar_locals(body, params);
}

fn plan(analysis: &Analysis<'_>, head: &IrBlock, layouts: &HashMap<String, IrEnumLayout>) -> Option<Rewrite> {
    let Some(IrInstruction::EnumTag { operand: IrOperand::Var(join), enum_name, .. }) = head.instructions.first() else {
        return None;
    };
    let layout = layouts.get(enum_name)?;
    if !matches!(&join.ty, IrType::Named(name) if name == enum_name) || layout.contains_linear_payload || !layout.has_payload() {
        return None;
    }
    let incoming = analysis.predecessors(head.id);
    if incoming.is_empty() || analysis.writes.get(&join.id) != Some(&incoming.len()) {
        return None;
    }
    let mut plan = Rewrite::default();
    plan.remove_locals.insert(join.id);
    let mut cursor = head.id;
    let mut previous = None;
    let mut enum_reads = 0;
    let mut routes = HashMap::new();
    let mut default = None;

    // The dispatch region has no outside ingress after its first decision.
    loop {
        let block = analysis.blocks.get(&cursor)?;
        if !plan.remove_blocks.insert(cursor)
            || analysis.protected.contains(&cursor)
            || previous.is_some_and(|previous| analysis.predecessors(cursor) != [previous])
        {
            return None;
        }
        if block.runtime_error == Some(CellScriptRuntimeError::FlowNewStateInvalid) && block.instructions.is_empty() {
            break;
        }
        if let IrTerminator::Jump(target) = block.terminator
            && block.instructions.is_empty()
            && block.runtime_error.is_none()
        {
            default = Some((cursor, target));
            break;
        }
        let (tag, target, rest, reads) = decision(analysis, block, join, enum_name, &mut plan.remove_locals)?;
        if routes.insert(tag, (cursor, target)).is_some() {
            return None;
        }
        enum_reads += reads;
        previous = Some(cursor);
        cursor = rest;
    }

    let mut chosen = HashSet::new();
    for producer in incoming {
        let block = analysis.blocks.get(producer)?;
        if block.runtime_error.is_some()
            || analysis.protected.contains(producer)
            || !matches!(block.terminator, IrTerminator::Jump(id) if id == head.id)
        {
            return None;
        }
        let [prefix @ .., IrInstruction::EnumConstruct { dest: packed, enum_name: constructor, variant, fields }, IrInstruction::Move { dest: target, src: IrOperand::Var(value) }] =
            block.instructions.as_slice()
        else {
            return None;
        };
        let variant = layout.variants.iter().find(|candidate| &candidate.name == variant)?;
        if constructor != enum_name
            || target.id != join.id
            || value.id != packed.id
            || packed.ty != join.ty
            || !analysis.temporary(packed, 1)
            || fields.len() != variant.fields.len()
            || fields.iter().zip(&variant.fields).any(|(value, field)| value.ty() != field.ty || !analysis.scalar_payload(value))
        {
            return None;
        }
        let (decision, arm) = routes.get(&variant.tag).copied().or(default)?;
        if !chosen.insert(arm) || analysis.predecessors(arm) != [decision] || analysis.protected.contains(&arm) {
            return None;
        }
        let arm_block = analysis.blocks.get(&arm)?;
        if arm_block.runtime_error.is_some() {
            return None;
        }
        let mut replacement = (*arm_block).clone();
        replacement.id = *producer;
        let reads = forward_payloads(analysis, &mut replacement, join, enum_name, &variant.name, fields, &mut plan.remove_locals)?;
        enum_reads += reads;
        replacement.instructions.splice(0..0, prefix.iter().cloned());
        plan.remove_locals.insert(packed.id);
        plan.replacements.insert(*producer, replacement);
    }
    if routes.values().chain(default.iter()).any(|(_, arm)| !chosen.contains(arm)) || enum_reads != analysis.use_count(join) {
        return None;
    }
    if !chosen.is_disjoint(&plan.remove_blocks)
        || plan.replacements.keys().any(|id| plan.remove_blocks.contains(id) || chosen.contains(id))
    {
        return None;
    }
    plan.remove_blocks.extend(chosen);
    Some(plan)
}

fn decision(
    analysis: &Analysis<'_>,
    block: &IrBlock,
    join: &IrVar,
    owner: &str,
    discarded: &mut HashSet<usize>,
) -> Option<(u8, BlockId, BlockId, usize)> {
    let [IrInstruction::EnumTag { dest: tag, operand: IrOperand::Var(value), enum_name }, IrInstruction::Binary {
        dest: test,
        op: BinaryOp::Eq,
        left: IrOperand::Var(tested),
        right: IrOperand::Const(IrConst::U8(wanted)),
    }, tail @ ..] = block.instructions.as_slice()
    else {
        return None;
    };
    if value.id != join.id || enum_name != owner || tag.id != tested.id || !analysis.temporary(tag, 1) || block.runtime_error.is_some()
    {
        return None;
    }
    let mut current = test;
    let mut reads = 1;
    discarded.insert(tag.id);
    for instruction in tail {
        match instruction {
            IrInstruction::EnumPayload { dest, operand: IrOperand::Var(value), enum_name, .. }
                if value.id == join.id && enum_name == owner && analysis.temporary(dest, 0) =>
            {
                discarded.insert(dest.id);
                reads += 1;
            }
            IrInstruction::Binary {
                dest,
                op: BinaryOp::And,
                left: IrOperand::Var(value),
                right: IrOperand::Const(IrConst::Bool(true)),
            } if value.id == current.id && analysis.temporary(current, 1) => {
                discarded.insert(current.id);
                current = dest;
            }
            _ => return None,
        }
    }
    let IrTerminator::Branch { cond: IrOperand::Var(condition), then_block, else_block } = &block.terminator else { return None };
    if condition.id != current.id || !analysis.temporary(current, 1) {
        return None;
    }
    discarded.insert(current.id);
    Some((*wanted, *then_block, *else_block, reads))
}

fn forward_payloads(
    analysis: &Analysis<'_>,
    block: &mut IrBlock,
    join: &IrVar,
    owner: &str,
    variant: &str,
    fields: &[IrOperand],
    discarded: &mut HashSet<usize>,
) -> Option<usize> {
    let mut replacements = Vec::new();
    for instruction in &block.instructions {
        let IrInstruction::EnumPayload { dest, operand: IrOperand::Var(value), enum_name, variant: field_variant, field_index } =
            instruction
        else {
            break;
        };
        if value.id != join.id || enum_name != owner || field_variant != variant {
            break;
        }
        let field = fields.get(*field_index)?;
        if field.ty() != dest.ty {
            return None;
        }
        replacements.push((dest.clone(), field.clone()));
    }
    let prefix = replacements.len();
    let rest = &mut block.instructions[prefix..];
    let mut written = HashSet::new();
    for step in rest.iter() {
        visit_instruction_variable_accesses(step, |value, write| {
            if write {
                written.insert(value.id);
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
    }
    let mut snapshot = Vec::new();
    for (dest, field) in replacements {
        let uses = rest
            .iter_mut()
            .flat_map(replaceable_operands)
            .flatten()
            .chain(match &mut block.terminator {
                IrTerminator::Branch { cond, .. } | IrTerminator::Return(Some(cond)) => Some(cond),
                _ => None,
            })
            .filter(|operand| matches!(operand, IrOperand::Var(var) if var.id == dest.id))
            .collect::<Vec<_>>();
        // Reuse the source only if every use stays inside this arm and no
        // intervening write can change the constructor's original snapshot.
        if analysis.temporary(&dest, uses.len()) && !matches!(&field, IrOperand::Var(source) if written.contains(&source.id)) {
            for operand in uses {
                *operand = field.clone();
            }
            discarded.insert(dest.id);
        } else {
            snapshot.push(IrInstruction::Move { dest, src: field });
        }
    }
    block.instructions.splice(..prefix, snapshot);
    Some(prefix)
}

fn replaceable_operands(instruction: &mut IrInstruction) -> [Option<&mut IrOperand>; 2] {
    match instruction {
        IrInstruction::Binary { left, right, .. } => [Some(left), Some(right)],
        IrInstruction::Move { src, .. } | IrInstruction::Unary { op: UnaryOp::Neg | UnaryOp::Not, operand: src, .. } => {
            [Some(src), None]
        }
        _ => [None, None],
    }
}
