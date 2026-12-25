//! Route a locally constructed enum to its matching arm before packing it.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::rc::Rc;

use super::aggregate_storage::{compact_replayed_locals, compact_scalar_locals};
use super::condition_fusion::{lifecycle_anchors, targets};
use super::type_visit::visit_instruction_variable_accesses;
use super::u128_storage::{exclude_written_u128_locals, owned_u128_locals_with, readonly_witness_u128};
use super::{
    scalar, BinaryOp, BlockId, IrBlock, IrBody, IrBorrowRegion, IrConst, IrEnumLayout, IrInstruction, IrItem, IrModule, IrOperand,
    IrParam, IrTerminator, IrType, IrVar,
};
use crate::ast::UnaryOp;
use crate::effects::{self, InferredEffects};
use crate::runtime_errors::CellScriptRuntimeError;

mod guarded_results;
mod products;
mod shared;
use products::{Calls, FreshIds, ProductRewrite};

pub(crate) fn fuse_constructor_dispatch(module: &mut IrModule, expected_effects: &InferredEffects) {
    if !module.enum_layouts.values().any(IrEnumLayout::has_payload) {
        return;
    }
    let calls = Calls::collect(module);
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
    let mut originals = Vec::new();
    for (index, item) in module.items.iter_mut().enumerate() {
        let (body, params, witness, lifecycle_blocks) = match item {
            IrItem::Action(action) => {
                let anchors = lifecycle_anchors(action).collect::<HashSet<_>>();
                (&mut action.body, &action.params, !called.contains(&action.name), anchors)
            }
            IrItem::Function(value) => (&mut value.body, &value.params, false, HashSet::new()),
            IrItem::Lock(value) => (&mut value.body, &value.params, !called.contains(&value.name), HashSet::new()),
            _ => continue,
        };
        if !body.zk_origins.is_empty() || !body.blocks.iter().any(|block| dispatch_checks(block).is_some()) {
            continue;
        }
        let context =
            FusionContext { params, witness, layouts: &module.enum_layouts, lifecycle_blocks: &lifecycle_blocks, calls: &calls };
        fuse_body(body, &context, false);
        if let Some(original) = fuse_body(body, &context, true) {
            originals.push((index, original));
        }
    }
    // Even a scalar-only discarded arm can feed constants into later effect
    // inference. Keep the original effect contract, including caller facts.
    if !originals.is_empty() && !effects::infer_ir(module).is_ok_and(|actual| actual == *expected_effects) {
        for (index, original) in originals {
            let body = match &mut module.items[index] {
                IrItem::Action(action) => &mut action.body,
                IrItem::Function(function) => &mut function.body,
                IrItem::Lock(lock) => &mut lock.body,
                _ => unreachable!("enum fusion only rewrote a callable"),
            };
            *body = original;
        }
    }
}

fn dispatch_checks(block: &IrBlock) -> Option<(&[IrInstruction], &[IrInstruction])> {
    let index = block.instructions.iter().position(|instruction| matches!(instruction, IrInstruction::EnumTag { .. }))?;
    Some(block.instructions.split_at(index))
}

struct Analysis<'a> {
    blocks: HashMap<BlockId, &'a IrBlock>,
    layout_order: HashMap<BlockId, usize>,
    incoming: HashMap<BlockId, Vec<BlockId>>,
    reads: HashMap<usize, usize>,
    writes: HashMap<usize, usize>,
    parameters: HashSet<usize>,
    readable_wide: HashSet<usize>,
    borrow_bindings: HashSet<usize>,
    borrow_anchors: HashSet<BlockId>,
    borrow_regions: &'a [IrBorrowRegion],
    protected: HashSet<BlockId>,
    lifecycle_blocks: &'a HashSet<BlockId>,
    claim_blocks: HashSet<BlockId>,
    claim_checks: HashSet<BlockId>,
    entry: Option<BlockId>,
    calls: &'a Calls,
}

impl<'a> Analysis<'a> {
    fn new(body: &'a IrBody, params: &[IrParam], witness: bool, lifecycle_blocks: &'a HashSet<BlockId>, calls: &'a Calls) -> Self {
        let mut witnesses = params
            .iter()
            .filter(|param| witness && readonly_witness_u128(param) && body.cell_binding_for_local(param.binding.id).is_none())
            .map(|param| param.binding.id)
            .collect();
        exclude_written_u128_locals(body, &mut witnesses);
        let claim_checks = body
            .enforced_claims
            .iter()
            .flat_map(|claim| {
                [claim.condition_block, claim.failure_block].into_iter().chain(claim.following_conditions.iter().copied())
            })
            .collect::<HashSet<_>>();
        let mut claim_blocks = claim_checks.clone();
        claim_blocks.extend(body.enforced_claims.iter().map(|claim| claim.success_block));
        let protected = lifecycle_blocks.union(&claim_blocks).copied().collect();
        let mut result = Self {
            blocks: body.blocks.iter().map(|block| (block.id, block)).collect(),
            layout_order: body.blocks.iter().enumerate().map(|(index, block)| (block.id, index)).collect(),
            incoming: HashMap::new(),
            reads: HashMap::new(),
            writes: params.iter().map(|param| (param.binding.id, 1)).collect(),
            parameters: params.iter().map(|param| param.binding.id).collect(),
            readable_wide: owned_u128_locals_with(body, params, |instruction| calls.wide_destination(instruction)),
            borrow_bindings: body.borrow_regions.iter().map(|borrow| borrow.view_binding.id).collect(),
            borrow_anchors: body
                .borrow_regions
                .iter()
                .flat_map(|borrow| Some(borrow.start_block).into_iter().chain(borrow.end_block))
                .collect(),
            borrow_regions: &body.borrow_regions,
            protected,
            lifecycle_blocks,
            claim_blocks,
            claim_checks,
            entry: body.blocks.first().map(|block| block.id),
            calls,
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

    fn pinned(&self, id: BlockId) -> bool {
        Some(id) == self.entry || self.anchors_metadata(id)
    }

    fn anchors_metadata(&self, id: BlockId) -> bool {
        self.protected.contains(&id) || self.borrow_anchors.contains(&id)
    }

    fn use_count(&self, value: &IrVar) -> usize {
        self.reads.get(&value.id).copied().unwrap_or(0)
    }

    fn temporary(&self, value: &IrVar, reads: usize) -> bool {
        !self.borrow_bindings.contains(&value.id) && self.writes.get(&value.id) == Some(&1) && self.use_count(value) == reads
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
    insertions: HashMap<BlockId, Vec<BlockId>>,
    borrows: HashMap<usize, Vec<IrBorrowRegion>>,
    compact_replayed_locals: bool,
}

impl Rewrite {
    fn merge(&mut self, plan: Self, changed: &mut HashSet<BlockId>) -> Option<()> {
        let blocks = plan.remove_blocks.iter().chain(plan.replacements.keys());
        if blocks.clone().any(|block| changed.contains(block)) {
            return None;
        }
        changed.extend(blocks.copied());
        self.remove_blocks.extend(plan.remove_blocks);
        self.remove_locals.extend(plan.remove_locals);
        self.replacements.extend(plan.replacements);
        self.borrows.extend(plan.borrows);
        self.compact_replayed_locals |= plan.compact_replayed_locals;
        for (anchor, ids) in plan.insertions {
            self.insertions.entry(anchor).or_default().extend(ids);
        }
        Some(())
    }
}

struct FusionContext<'a> {
    params: &'a [IrParam],
    witness: bool,
    layouts: &'a HashMap<String, IrEnumLayout>,
    lifecycle_blocks: &'a HashSet<BlockId>,
    calls: &'a Calls,
}

fn fuse_body(body: &mut IrBody, context: &FusionContext<'_>, allow_unselected: bool) -> Option<IrBody> {
    if !body.blocks.iter().any(|block| dispatch_checks(block).is_some()) {
        return None;
    }
    let analysis = Analysis::new(body, context.params, context.witness, context.lifecycle_blocks, context.calls);
    let mut ids = FreshIds::new(body, &analysis);
    let mut rewrite = Rewrite::default();
    let mut changed = HashSet::new();
    if allow_unselected {
        shared::plan_groups(&analysis, context.layouts, &mut ids, &mut rewrite, &mut changed);
    }
    for head in &body.blocks {
        let Some(plan) = plan(&analysis, head, context.layouts, &mut ids, allow_unselected) else { continue };
        rewrite.merge(plan, &mut changed);
    }
    // Forwarded guards already produce the direct check sequence. Enabling
    // arm cleanup on their account would also rewrite unrelated loop copies.
    let cleanup_arms = allow_unselected && !changed.is_empty();
    let relocations =
        if allow_unselected { guarded_results::plan(body, &analysis, context, &mut rewrite, &mut changed) } else { Vec::new() };
    if changed.is_empty() {
        return None;
    }
    let original_body = allow_unselected.then(|| body.clone());
    for relocation in relocations {
        relocation.apply(body);
    }
    let original = std::mem::take(&mut body.blocks);
    for block in original {
        let id = block.id;
        if !rewrite.remove_blocks.contains(&id) {
            body.blocks.push(rewrite.replacements.remove(&id).unwrap_or(block));
        }
        if let Some(insertions) = rewrite.insertions.remove(&id) {
            body.blocks.extend(insertions.into_iter().map(|id| rewrite.replacements.remove(&id).expect("inserted dispatch block")));
        }
    }
    let relocated_borrows = !rewrite.borrows.is_empty();
    if relocated_borrows {
        let original = std::mem::take(&mut body.borrow_regions);
        for (index, borrow) in original.into_iter().enumerate() {
            if let Some(replacements) = rewrite.borrows.remove(&index) {
                body.borrow_regions.extend(replacements);
            } else {
                body.borrow_regions.push(borrow);
            }
        }
    }
    body.source_bindings.retain(|binding| !rewrite.remove_locals.contains(&binding.value.id));
    if cleanup_arms {
        super::branch_threading::thread_known_branches(body, context.params, context.lifecycle_blocks);
        super::copy_reuse::eliminate_scalar_copies(body, context.params, context.witness, context.lifecycle_blocks);
    }
    if relocated_borrows || rewrite.compact_replayed_locals {
        compact_replayed_locals(body, context.params);
    } else {
        compact_scalar_locals(body, context.params);
    }
    original_body
}

#[derive(Clone, Default)]
struct Discarded {
    reads: HashMap<usize, usize>,
    writes: HashMap<usize, usize>,
}

impl Discarded {
    fn instruction(&mut self, instruction: &IrInstruction, remove_output: bool) {
        visit_instruction_variable_accesses(instruction, |var, written| {
            if written {
                if remove_output {
                    *self.writes.entry(var.id).or_default() += 1;
                }
            } else {
                self.read(var);
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
    }

    fn read(&mut self, var: &IrVar) {
        *self.reads.entry(var.id).or_default() += 1;
    }

    fn confined_to_region(&self, analysis: &Analysis<'_>) -> bool {
        self.writes.iter().all(|(id, writes)| {
            !analysis.borrow_bindings.contains(id)
                && analysis.writes.get(id) == Some(writes)
                && analysis.reads.get(id).copied().unwrap_or_default() == self.reads.get(id).copied().unwrap_or_default()
        })
    }
}

#[derive(Clone)]
enum Field<'a> {
    Scalar(IrOperand),
    /// A scalar read at the end of a constructor's retained prefix.
    AtConstructor(IrOperand, BlockId),
    Enum(Rc<KnownEnum<'a>>),
    /// A nested value supplied by an earlier choice and linked before dispatch.
    Incoming(&'a IrVar),
}

#[derive(Clone)]
struct KnownEnum<'a> {
    owner: &'a str,
    variant: &'a super::IrEnumVariantLayout,
    fields: Vec<Field<'a>>,
}

impl<'a> KnownEnum<'a> {
    fn field(&self, variant: &str, index: usize) -> Option<&Field<'a>> {
        (self.variant.name == variant).then(|| self.fields.get(index)).flatten()
    }

    fn collect_inputs(&self) -> Vec<(usize, &'a IrVar)> {
        let mut inputs = Vec::new();
        let mut seen_inputs = HashSet::new();
        let mut seen_packs = HashSet::new();
        let mut pending = vec![self.fields.iter()];
        while let Some(fields) = pending.last_mut() {
            match fields.next() {
                Some(Field::Incoming(var)) if seen_inputs.insert(var.id) => inputs.push((var.id, *var)),
                Some(Field::Enum(child)) if seen_packs.insert(Rc::as_ptr(child)) => pending.push(child.fields.iter()),
                Some(_) => {}
                None => {
                    pending.pop();
                }
            }
        }
        inputs
    }

    // Transform each shared capture once. Copying the tree independently
    // at every use would expand a sequence of reused nested packs.
    fn map_leaves(
        &self,
        leaf: &mut impl FnMut(&Field<'a>) -> Option<Field<'a>>,
        mapped: &mut HashMap<*const Self, Rc<Self>>,
    ) -> Option<Self> {
        let mut fields = Vec::with_capacity(self.fields.len());
        for field in &self.fields {
            let field = match field {
                Field::Enum(child) => {
                    let key = Rc::as_ptr(child);
                    let value = if let Some(value) = mapped.get(&key) {
                        Rc::clone(value)
                    } else {
                        let value = Rc::new(child.map_leaves(leaf, mapped)?);
                        mapped.insert(key, Rc::clone(&value));
                        value
                    };
                    Field::Enum(value)
                }
                _ => leaf(field)?,
            };
            fields.push(field);
        }
        Some(Self { owner: self.owner, variant: self.variant, fields })
    }

    fn bind_inputs(&self, inputs: &HashMap<usize, Rc<Self>>) -> Option<Self> {
        self.map_leaves(
            &mut |field| match field {
                Field::Incoming(var) => Some(Field::Enum(Rc::clone(inputs.get(&var.id)?))),
                _ => Some(field.clone()),
            },
            &mut HashMap::new(),
        )
    }
}

struct ConstructorPath<'a> {
    exit: BlockId,
    prefix: Vec<IrInstruction>,
    value: KnownEnum<'a>,
}

struct ConstructorTrace<'a, 'b> {
    analysis: &'b Analysis<'a>,
    layouts: &'a HashMap<String, IrEnumLayout>,
    visited: HashSet<BlockId>,
    intermediate: HashSet<BlockId>,
    product: ProductRewrite<'b>,
}

impl<'a> ConstructorTrace<'a, '_> {
    fn trace(&mut self, destination: BlockId, joined: &IrVar, discarded: &mut Discarded) -> Option<Vec<ConstructorPath<'a>>> {
        self.trace_constructors(destination, joined, discarded, false)
    }

    fn trace_constructors(
        &mut self,
        destination: BlockId,
        joined: &IrVar,
        discarded: &mut Discarded,
        defer_inputs: bool,
    ) -> Option<Vec<ConstructorPath<'a>>> {
        let IrType::Named(owner) = &joined.ty else { return None };
        let layout = self.layouts.get(owner)?;
        if layout.contains_linear_payload || !layout.has_payload() {
            return None;
        }
        let incoming = self.analysis.predecessors(destination);
        if incoming.is_empty() || self.analysis.writes.get(&joined.id) != Some(&incoming.len()) {
            return None;
        }

        let mut paths = Vec::new();
        for &producer in incoming {
            let block = *self.analysis.blocks.get(&producer)?;
            // Deferred products retain the producer graph and check its
            // original loan positions before erasing constructor transport.
            let pinned = if defer_inputs {
                Some(producer) == self.analysis.entry
                    || self.analysis.lifecycle_blocks.contains(&producer)
                    || self.analysis.claim_checks.contains(&producer)
            } else {
                self.analysis.pinned(producer)
            };
            if !self.visited.insert(producer)
                || pinned
                || block.failure.is_some()
                || !matches!(block.terminator, IrTerminator::Jump(target) if target == destination)
            {
                return None;
            }
            if let [copy @ IrInstruction::Move { dest, src: IrOperand::Var(source) }] = block.instructions.as_slice()
                && dest.id == joined.id
                && source.ty == joined.ty
            {
                discarded.instruction(copy, true);
                self.intermediate.insert(producer);
                paths.extend(self.trace_constructors(producer, source, discarded, defer_inputs)?);
                continue;
            }
            let [prefix @ .., pack @ IrInstruction::EnumConstruct { dest: packed, enum_name, variant, fields }, copy @ IrInstruction::Move { dest: target, src: IrOperand::Var(source) }] =
                block.instructions.as_slice()
            else {
                return None;
            };
            let variant = layout.variants.iter().find(|item| &item.name == variant)?;
            if enum_name != owner
                || target.id != joined.id
                || source.id != packed.id
                || packed.ty != joined.ty
                || !self.analysis.temporary(packed, 1)
                || fields.len() != variant.fields.len()
                || fields.iter().zip(&variant.fields).any(|(value, field)| value.ty() != field.ty)
            {
                return None;
            }
            discarded.instruction(pack, true);
            discarded.instruction(copy, true);
            if defer_inputs {
                let (prefix_len, locals) = self.local_packs(prefix, discarded)?;
                let (_, value) = self.pack_value(pack, &locals, true)?;
                paths.push(ConstructorPath { exit: block.id, prefix: prefix[..prefix_len].to_vec(), value });
                continue;
            }
            if !prefix.is_empty() && fields.iter().any(|field| !self.analysis.scalar_payload(field)) {
                let (prefix_len, locals) = self.local_packs(prefix, discarded)?;
                let fields = self.local_fields(fields, &locals, false)?;
                paths.push(ConstructorPath {
                    exit: block.id,
                    prefix: prefix[..prefix_len].to_vec(),
                    value: KnownEnum { owner: enum_name, variant, fields },
                });
                continue;
            }
            let value = |inner: Option<(usize, KnownEnum<'a>)>| {
                let mut inner = inner;
                let fields = fields
                    .iter()
                    .enumerate()
                    .map(|(index, field)| {
                        if inner.as_ref().is_some_and(|(field, _)| *field == index) {
                            Field::Enum(Rc::new(inner.take().expect("nested field is present").1))
                        } else {
                            Field::Scalar(field.clone())
                        }
                    })
                    .collect();
                KnownEnum { owner: enum_name, variant, fields }
            };
            let nested = fields.iter().enumerate().filter(|(_, field)| !self.analysis.scalar_payload(field)).collect::<Vec<_>>();
            if let [(index, IrOperand::Var(nested_value))] = nested.as_slice() {
                if !prefix.is_empty() {
                    return None;
                }
                self.intermediate.insert(producer);
                let children = self.trace(producer, nested_value, discarded)?;
                paths.extend(children.into_iter().map(|child| ConstructorPath {
                    exit: child.exit,
                    prefix: child.prefix,
                    value: value(Some((*index, child.value))),
                }));
            } else if nested.is_empty() {
                paths.push(ConstructorPath { exit: block.id, prefix: prefix.to_vec(), value: value(None) });
            } else {
                self.intermediate.insert(producer);
                paths.extend(self.trace_product(producer, value(None), &nested, discarded)?);
            }
        }
        Some(paths)
    }

    fn local_packs(
        &self,
        prefix: &'a [IrInstruction],
        discarded: &mut Discarded,
    ) -> Option<(usize, HashMap<usize, Rc<KnownEnum<'a>>>)> {
        // A suffix of packs cannot write any captured scalar between the
        // inner constructor and its use as an outer payload.
        let start = prefix.iter().rposition(|step| !matches!(step, IrInstruction::EnumConstruct { .. })).map_or(0, |i| i + 1);
        let mut locals = HashMap::new();
        for pack in prefix.get(start..)? {
            let (id, value) = self.pack_value(pack, &locals, false)?;
            discarded.instruction(pack, true);
            locals.insert(id, Rc::new(value));
        }
        Some((start, locals))
    }

    fn pack_value(
        &self,
        pack: &'a IrInstruction,
        locals: &HashMap<usize, Rc<KnownEnum<'a>>>,
        allow_inputs: bool,
    ) -> Option<(usize, KnownEnum<'a>)> {
        let IrInstruction::EnumConstruct { dest, enum_name, variant, fields } = pack else { return None };
        let layout = self.layouts.get(enum_name)?;
        let variant = layout.variants.iter().find(|item| &item.name == variant)?;
        if !matches!(&dest.ty, IrType::Named(name) if name == enum_name)
            || !layout.has_payload()
            || layout.contains_linear_payload
            || fields.len() != variant.fields.len()
            || fields.iter().zip(&variant.fields).any(|(value, field)| value.ty() != field.ty)
        {
            return None;
        }
        let fields = self.local_fields(fields, locals, allow_inputs)?;
        Some((dest.id, KnownEnum { owner: enum_name, variant, fields }))
    }

    fn local_fields(
        &self,
        fields: &'a [IrOperand],
        locals: &HashMap<usize, Rc<KnownEnum<'a>>>,
        allow_inputs: bool,
    ) -> Option<Vec<Field<'a>>> {
        fields
            .iter()
            .map(|field| {
                if self.analysis.scalar_payload(field) {
                    Some(Field::Scalar(field.clone()))
                } else if let IrOperand::Var(var) = field {
                    if let Some(value) = locals.get(&var.id) {
                        Some(Field::Enum(Rc::clone(value)))
                    } else if allow_inputs && matches!(&var.ty, IrType::Named(owner) if self.layouts.contains_key(owner)) {
                        Some(Field::Incoming(var))
                    } else {
                        None
                    }
                } else {
                    None
                }
            })
            .collect()
    }
}

enum Probe<'a, 'b> {
    Enum(Option<&'b KnownEnum<'a>>),
    Scalar(&'b IrOperand),
    Tag(Option<u8>),
    Bool(Option<bool>),
    UnknownScalar,
}

fn projection<'a, 'b>(
    values: &HashMap<usize, Probe<'a, 'b>>,
    operand: &IrOperand,
    owner: &str,
    variant: &str,
    index: usize,
    layouts: &HashMap<String, IrEnumLayout>,
    ty: &IrType,
) -> Option<Probe<'a, 'b>> {
    let IrOperand::Var(var) = operand else { return None };
    if !matches!(&var.ty, IrType::Named(name) if name == owner) {
        return None;
    }
    let Probe::Enum(value) = values.get(&var.id)? else { return None };
    if value.is_some_and(|value| value.owner != owner) {
        return None;
    }
    let field = layouts.get(owner)?.variants.iter().find(|item| item.name == variant)?.fields.get(index)?;
    if field.ty != *ty {
        return None;
    }
    match value.and_then(|value| value.field(variant, index)) {
        Some(Field::Enum(value)) => Some(Probe::Enum(Some(value))),
        Some(Field::Scalar(value)) => Some(Probe::Scalar(value)),
        Some(Field::Incoming(_) | Field::AtConstructor(..)) => None,
        None if matches!(ty, IrType::Named(_)) => Some(Probe::Enum(None)),
        None => Some(Probe::UnknownScalar),
    }
}

fn decision<'a, 'b>(
    block: &IrBlock,
    instructions: &[IrInstruction],
    values: &mut HashMap<usize, Probe<'a, 'b>>,
    layouts: &HashMap<String, IrEnumLayout>,
) -> Option<bool> {
    fn bool_value(values: &HashMap<usize, Probe<'_, '_>>, operand: &IrOperand) -> Option<Option<bool>> {
        match operand {
            IrOperand::Const(IrConst::Bool(value)) => Some(Some(*value)),
            IrOperand::Var(var) => match values.get(&var.id)? {
                Probe::Bool(value) => Some(*value),
                _ => None,
            },
            _ => None,
        }
    }

    for instruction in instructions {
        let (dest, result) = match instruction {
            IrInstruction::EnumTag { dest, operand: IrOperand::Var(var), enum_name } if matches!(&var.ty, IrType::Named(name) if name == enum_name) =>
            {
                let Probe::Enum(value) = values.get(&var.id)? else { return None };
                if value.is_some_and(|value| value.owner != enum_name) {
                    return None;
                }
                (dest, Probe::Tag(value.map(|value| value.variant.tag)))
            }
            IrInstruction::EnumPayload { dest, operand, enum_name, variant, field_index } => {
                (dest, projection(values, operand, enum_name, variant, *field_index, layouts, &dest.ty)?)
            }
            IrInstruction::Binary { dest, op: BinaryOp::Eq, left: IrOperand::Var(var), right: IrOperand::Const(IrConst::U8(tag)) } => {
                let Probe::Tag(value) = values.get(&var.id)? else { return None };
                (dest, Probe::Bool(value.map(|value| value == *tag)))
            }
            IrInstruction::Binary { dest, op: op @ (BinaryOp::And | BinaryOp::Or), left, right } => {
                let (left, right) = (bool_value(values, left)?, bool_value(values, right)?);
                // An inactive variant can contain arbitrary bytes. Its tag
                // is unknown and can disappear only behind a decisive test.
                let decisive = *op == BinaryOp::Or;
                let result = match (left, right) {
                    (Some(a), Some(b)) => Some(if decisive { a || b } else { a && b }),
                    (Some(a), None) | (None, Some(a)) if a == decisive => Some(a),
                    _ => None,
                };
                (dest, Probe::Bool(result))
            }
            _ => return None,
        };
        if values.insert(dest.id, result).is_some() {
            return None;
        }
    }
    let IrTerminator::Branch { cond, .. } = &block.terminator else { return None };
    bool_value(values, cond)?
}

fn plan<'a>(
    analysis: &Analysis<'a>,
    head: &IrBlock,
    layouts: &'a HashMap<String, IrEnumLayout>,
    ids: &mut FreshIds,
    allow_unselected: bool,
) -> Option<Rewrite> {
    let (prelude, checks) = dispatch_checks(head)?;
    let Some(IrInstruction::EnumTag { operand: IrOperand::Var(root), enum_name, .. }) = checks.first() else {
        return None;
    };
    if !matches!(&root.ty, IrType::Named(name) if name == enum_name) {
        return None;
    }

    let mut discarded = Discarded::default();
    let mut trace = ConstructorTrace {
        analysis,
        layouts,
        visited: HashSet::from([head.id]),
        intermediate: HashSet::new(),
        product: ProductRewrite::new(ids),
    };
    let (retains_head, paths) = if prelude.is_empty() {
        (false, trace.trace(head.id, root, &mut discarded)?)
    } else if matches!(prelude.last(), Some(IrInstruction::EnumConstruct { dest, .. }) if dest.id == root.id) {
        trace.trace_direct(head.id, root, prelude, allow_unselected, &mut discarded)?
    } else {
        return None;
    };
    let dispatch = Dispatch { head, checks, root, retains_head, allow_unselected };
    let mut plan = route_dispatch(dispatch, analysis, layouts, paths, &trace.visited, &mut discarded)?;
    if trace.product.branches.keys().any(|id| plan.replacements.contains_key(id)) {
        return None;
    }
    plan.replacements.extend(trace.product.branches);
    plan.insertions = trace.product.insertions;
    plan.borrows = trace.product.borrows;
    plan.compact_replayed_locals = trace.product.replays_allocations;
    if !discarded.confined_to_region(analysis)
        || !trace.intermediate.is_disjoint(&plan.remove_blocks)
        || plan.replacements.keys().any(|id| plan.remove_blocks.contains(id) || trace.intermediate.contains(id))
    {
        return None;
    }
    plan.remove_blocks.extend(trace.intermediate);
    plan.remove_locals.extend(discarded.writes.into_keys());
    Some(plan)
}

struct Dispatch<'a> {
    head: &'a IrBlock,
    checks: &'a [IrInstruction],
    root: &'a IrVar,
    retains_head: bool,
    allow_unselected: bool,
}

struct MatchArm<'a> {
    decision: &'a IrBlock,
    checks: Vec<(&'a IrBlock, &'a [IrInstruction])>,
    body: BlockId,
}

impl<'a> Dispatch<'a> {
    fn inspect(
        &self,
        analysis: &Analysis<'a>,
        removed: &mut HashSet<BlockId>,
        discarded: &mut Discarded,
    ) -> Option<Vec<MatchArm<'a>>> {
        let mut cursor = self.head.id;
        let mut previous = HashSet::new();
        let mut arms = Vec::new();
        // The dispatch region has no outside ingress after its first decision.
        loop {
            let block = *analysis.blocks.get(&cursor)?;
            if !removed.insert(cursor)
                || (analysis.pinned(cursor) && !(self.retains_head && cursor == self.head.id))
                || (!previous.is_empty()
                    && (analysis.predecessors(cursor).len() != previous.len()
                        || analysis.predecessors(cursor).iter().any(|id| !previous.contains(id))))
            {
                return None;
            }
            if block.failure == Some(CellScriptRuntimeError::FlowNewStateInvalid.into()) && block.instructions.is_empty() {
                break;
            }
            if block.failure.is_some() {
                return None;
            }
            let checks = if cursor == self.head.id { self.checks } else { &block.instructions };
            match &block.terminator {
                IrTerminator::Branch { cond: IrOperand::Var(cond), then_block, else_block } => {
                    for instruction in checks {
                        discarded.instruction(instruction, true);
                    }
                    discarded.read(cond);
                    previous.clear();
                    previous.insert(cursor);
                    let mut guards = vec![(block, checks)];
                    let mut decision = block;
                    let mut body = *then_block;
                    // A nested variant is tested only after its enclosing tag
                    // passed. Every failed guard must select the same next arm.
                    while let Some(&guard) = analysis.blocks.get(&body) {
                        let IrTerminator::Branch { cond: IrOperand::Var(test), then_block: matched, else_block: failed } =
                            &guard.terminator
                        else {
                            break;
                        };
                        if failed != else_block || !matches!(guard.instructions.first(), Some(IrInstruction::EnumPayload { .. })) {
                            break;
                        }
                        if analysis.predecessors(body) != [decision.id]
                            || analysis.pinned(body)
                            || guard.failure.is_some()
                            || !removed.insert(body)
                        {
                            return None;
                        }
                        previous.insert(body);
                        for instruction in &guard.instructions {
                            discarded.instruction(instruction, true);
                        }
                        discarded.read(test);
                        guards.push((guard, &guard.instructions));
                        decision = guard;
                        body = *matched;
                    }
                    arms.push(MatchArm { decision, checks: guards, body });
                    cursor = *else_block;
                }
                IrTerminator::Jump(target) if block.instructions.is_empty() => {
                    arms.push(MatchArm { decision: block, checks: Vec::new(), body: *target });
                    break;
                }
                _ => return None,
            }
        }
        if arms.iter().any(|arm| {
            analysis.predecessors(arm.body) != [arm.decision.id] || analysis.pinned(arm.body) || removed.contains(&arm.body)
        }) {
            return None;
        }
        Some(arms)
    }
}

fn selected_arm(
    arms: &[MatchArm<'_>],
    root: &IrVar,
    value: &KnownEnum<'_>,
    layouts: &HashMap<String, IrEnumLayout>,
) -> Option<BlockId> {
    'arms: for arm in arms {
        let mut values = HashMap::from([(root.id, Probe::Enum(Some(value)))]);
        for &(block, checks) in &arm.checks {
            if !decision(block, checks, &mut values, layouts)? {
                continue 'arms;
            }
        }
        return Some(arm.body);
    }
    None
}

fn route_dispatch<'a>(
    dispatch: Dispatch<'a>,
    analysis: &Analysis<'a>,
    layouts: &HashMap<String, IrEnumLayout>,
    paths: Vec<ConstructorPath<'a>>,
    traced: &HashSet<BlockId>,
    discarded: &mut Discarded,
) -> Option<Rewrite> {
    let mut plan = Rewrite::default();
    let arms = dispatch.inspect(analysis, &mut plan.remove_blocks, discarded)?;
    let Dispatch { head, root, retains_head, allow_unselected, .. } = dispatch;
    let mut incoming_arms = HashMap::<BlockId, Vec<ConstructorPath<'_>>>::new();
    for path in paths {
        let arm = selected_arm(&arms, root, &path.value, layouts)?;
        incoming_arms.entry(arm).or_default().push(path);
    }
    if arms.iter().any(|arm| traced.contains(&arm.body) || (!allow_unselected && !incoming_arms.contains_key(&arm.body))) {
        return None;
    }
    let unselected = arms.iter().map(|arm| arm.body).filter(|arm| !incoming_arms.contains_key(arm));
    discard_unselected_arms(analysis, unselected, traced, &mut plan.remove_blocks, discarded)?;
    if retains_head {
        plan.remove_blocks.remove(&head.id);
    }
    for MatchArm { body: arm, .. } in arms {
        let Some(mut paths) = incoming_arms.remove(&arm) else { continue };
        let mut replacement = (*analysis.blocks.get(&arm)?).clone();
        if replacement.failure.is_some() {
            return None;
        }
        let (prefix, first) = projected_payloads(&replacement, root, &paths.first()?.value, layouts)?;
        if paths.len() == 1 {
            let path = paths.pop()?;
            drop_payload_projections(&mut replacement, prefix, discarded);
            forward_payloads(analysis, &mut replacement, first, &mut plan.remove_locals);
            if retains_head {
                forward_arm_result(analysis, &mut replacement.instructions, &mut plan.remove_locals);
            }
            replacement.id = path.exit;
            replacement.instructions.splice(..0, path.prefix);
            plan.replacements.insert(path.exit, replacement);
            plan.remove_blocks.insert(arm);
        } else {
            // Keep a shared arm once. Its scalar bindings are defined on each
            // producer edge so they keep their path-specific values.
            for path in paths {
                let (field_prefix, fields) = projected_payloads(&replacement, root, &path.value, layouts)?;
                if field_prefix != prefix {
                    return None;
                }
                let mut producer =
                    IrBlock { id: path.exit, instructions: path.prefix, terminator: IrTerminator::Jump(arm), failure: None };
                producer.instructions.extend(fields.into_iter().map(|(dest, src)| IrInstruction::Move { dest, src }));
                plan.replacements.insert(producer.id, producer);
            }
            drop_payload_projections(&mut replacement, prefix, discarded);
            plan.replacements.insert(arm, replacement);
        }
    }
    Some(plan)
}

fn forward_arm_result(analysis: &Analysis<'_>, instructions: &mut Vec<IrInstruction>, removed: &mut HashSet<usize>) {
    let [.., producer, IrInstruction::Move { dest, src: IrOperand::Var(temp) }] = instructions.as_mut_slice() else { return };
    if !scalar(&dest.ty) || dest.ty != temp.ty || !analysis.temporary(temp, 1) || analysis.borrow_bindings.contains(&dest.id) {
        return;
    }
    let uses_destination = |value: &IrOperand| matches!(value, IrOperand::Var(source) if source.id == dest.id);
    let result = match producer {
        IrInstruction::LoadConst { dest, .. } => dest,
        IrInstruction::Binary { dest, left, right, .. } if !uses_destination(left) && !uses_destination(right) => dest,
        IrInstruction::Unary { dest, op: UnaryOp::Neg | UnaryOp::Not, operand } if !uses_destination(operand) => dest,
        _ => return,
    };
    if result.id == temp.id && result.ty == temp.ty && result.id != dest.id {
        removed.insert(temp.id);
        *result = dest.clone();
        instructions.pop();
    }
}

fn discard_unselected_arms(
    analysis: &Analysis<'_>,
    arms: impl Iterator<Item = BlockId>,
    traced: &HashSet<BlockId>,
    removed: &mut HashSet<BlockId>,
    discarded: &mut Discarded,
) -> Option<()> {
    let mut pending = arms.collect::<Vec<_>>();
    let mut removed_predecessors = HashMap::<BlockId, usize>::new();
    while let Some(id) = pending.pop() {
        if !removed.insert(id) {
            continue;
        }
        if analysis.pinned(id) || traced.contains(&id) {
            return None;
        }
        let block = analysis.blocks.get(&id)?;
        for instruction in &block.instructions {
            if !matches!(
                instruction,
                IrInstruction::LoadConst { .. }
                    | IrInstruction::Move { .. }
                    | IrInstruction::Binary { .. }
                    | IrInstruction::Unary { op: UnaryOp::Neg | UnaryOp::Not, .. }
                    | IrInstruction::Tuple { .. }
                    | IrInstruction::EnumConstruct { .. }
                    | IrInstruction::EnumTag { .. }
                    | IrInstruction::EnumPayload { .. }
            ) {
                return None;
            }
            discarded.instruction(instruction, false);
        }
        if let IrTerminator::Branch { cond: IrOperand::Var(value), .. } | IrTerminator::Return(Some(IrOperand::Var(value))) =
            &block.terminator
        {
            discarded.read(value);
        }
        for target in targets(&block.terminator).into_iter().flatten() {
            let count = removed_predecessors.entry(target).or_default();
            *count += 1;
            if *count == analysis.predecessors(target).len() {
                pending.push(target);
            }
        }
    }
    Some(())
}

fn projected_payloads(
    block: &IrBlock,
    root: &IrVar,
    value: &KnownEnum<'_>,
    layouts: &HashMap<String, IrEnumLayout>,
) -> Option<(usize, Vec<(IrVar, IrOperand)>)> {
    let mut values = HashMap::from([(root.id, Probe::Enum(Some(value)))]);
    let mut replacements = Vec::new();
    let mut prefix = 0;
    for instruction in &block.instructions {
        let IrInstruction::EnumPayload { dest, operand, enum_name, variant, field_index } = instruction else { break };
        match projection(&values, operand, enum_name, variant, *field_index, layouts, &dest.ty)? {
            Probe::Enum(Some(value)) => {
                values.insert(dest.id, Probe::Enum(Some(value)));
            }
            Probe::Scalar(field) => replacements.push((dest.clone(), field.clone())),
            _ => return None,
        }
        prefix += 1;
    }
    Some((prefix, replacements))
}

fn drop_payload_projections(block: &mut IrBlock, prefix: usize, discarded: &mut Discarded) {
    for instruction in block.instructions.drain(..prefix) {
        let IrInstruction::EnumPayload { dest, .. } = &instruction else { unreachable!("validated enum payload prefix") };
        discarded.instruction(&instruction, matches!(dest.ty, IrType::Named(_)));
    }
}

fn forward_payloads(
    analysis: &Analysis<'_>,
    block: &mut IrBlock,
    replacements: Vec<(IrVar, IrOperand)>,
    drop_bindings: &mut HashSet<usize>,
) {
    let mut written = HashSet::new();
    for step in &block.instructions {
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
        let uses = block
            .instructions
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
            drop_bindings.insert(dest.id);
        } else {
            snapshot.push(IrInstruction::Move { dest, src: field });
        }
    }
    block.instructions.splice(..0, snapshot);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_pack_rewrites_each_capture_once() {
        let variant = super::super::IrEnumVariantLayout { name: "Pack".into(), tag: 0, payload_width: 0, fields: vec![] };
        let incoming = IrVar { id: 7, name: "incoming".into(), ty: IrType::Named("Part".into()) };
        let mut root = KnownEnum {
            owner: "Part",
            variant: &variant,
            fields: vec![Field::Incoming(&incoming), Field::Scalar(IrOperand::Const(IrConst::U64(6)))],
        };
        const LEVELS: usize = 16;
        for _ in 0..LEVELS {
            let shared = Rc::new(root);
            root = KnownEnum { owner: "Part", variant: &variant, fields: vec![Field::Enum(Rc::clone(&shared)), Field::Enum(shared)] };
        }
        let inputs = root.collect_inputs();
        assert_eq!(inputs.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![7]);

        let mut visits = 0;
        let mut mapped = HashMap::new();
        let rewritten = root
            .map_leaves(
                &mut |field| {
                    visits += 1;
                    Some(field.clone())
                },
                &mut mapped,
            )
            .unwrap();
        assert_eq!(visits, 2);
        assert_eq!(mapped.len(), LEVELS);

        let incoming_value = Rc::new(KnownEnum { owner: "Part", variant: &variant, fields: vec![] });
        let bound = rewritten.bind_inputs(&HashMap::from([(incoming.id, Rc::clone(&incoming_value))])).unwrap();
        let mut value = &bound;
        for _ in 0..LEVELS {
            let [Field::Enum(left), Field::Enum(right)] = value.fields.as_slice() else { panic!("expected a shared pair") };
            assert!(Rc::ptr_eq(left, right));
            value = left;
        }
        let [Field::Enum(input), Field::Scalar(IrOperand::Const(IrConst::U64(6)))] = value.fields.as_slice() else {
            panic!("expected the resolved field and scalar payload")
        };
        assert!(Rc::ptr_eq(input, &incoming_value));
    }
}
