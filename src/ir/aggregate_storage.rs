use std::collections::{BTreeSet, HashMap, HashSet};
use std::convert::Infallible;

use super::scalar;
use super::type_visit::visit_instruction_variable_accesses;
use super::u128_storage::{exclude_written_u128_locals, materialized_u128_destination, readonly_witness_u128};
use super::{
    BlockId, IrBlock, IrBody, IrCallTarget, IrEnumLayout, IrGenerator, IrInstruction, IrItem, IrModule, IrOperand, IrParam,
    IrTerminator, IrType, IrTypeKind, IrVar,
};
use crate::ast::UnaryOp;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(crate) struct FixedNominalLayouts {
    pub(crate) records: HashMap<String, Vec<IrType>>,
    pub(super) enums: HashSet<String>,
}

impl FixedNominalLayouts {
    pub(super) fn contains(&self, ty: &IrType) -> bool {
        matches!(ty, IrType::Named(name) if self.records.contains_key(name) || self.enums.contains(name))
    }
}

pub(crate) fn fixed_nominal_layouts(module: &IrModule) -> FixedNominalLayouts {
    let declarations = module
        .items
        .iter()
        .filter_map(|item| match item {
            IrItem::TypeDef(definition) => Some(definition),
            _ => None,
        })
        .chain(&module.external_type_defs)
        .filter(|definition| {
            definition.kind == IrTypeKind::Struct
                && definition.validity_predicates.is_empty()
                && definition.fields.iter().all(|field| field.fixed_size.is_some())
        })
        .collect::<Vec<_>>();
    let mut layouts = FixedNominalLayouts::default();
    loop {
        let previous = layouts.records.len() + layouts.enums.len();
        for declaration in &declarations {
            if !layouts.records.contains_key(&declaration.name)
                && declaration.fields.iter().all(|field| intrinsic_packed_value(&field.ty) || layouts.contains(&field.ty))
            {
                layouts.records.insert(declaration.name.clone(), declaration.fields.iter().map(|field| field.ty.clone()).collect());
            }
        }
        for layout in module.enum_layouts.values() {
            if !layout.contains_linear_payload
                && layout.has_payload()
                && !layouts.enums.contains(&layout.name)
                && layout
                    .variants
                    .iter()
                    .flat_map(|variant| &variant.fields)
                    .all(|field| intrinsic_packed_value(&field.ty) || layouts.contains(&field.ty))
            {
                layouts.enums.insert(layout.name.clone());
            }
        }
        if layouts.records.len() + layouts.enums.len() == previous {
            return layouts;
        }
    }
}

fn intrinsic_packed_value(ty: &IrType) -> bool {
    match ty {
        IrType::Array(element, _) => intrinsic_packed_value(element),
        IrType::Tuple(fields) => fields.iter().all(intrinsic_packed_value),
        IrType::Unit | IrType::Address | IrType::Hash => true,
        _ => scalar(ty),
    }
}

pub(super) fn fixed_aggregate_value(ty: &IrType) -> bool {
    matches!(ty, IrType::Array(_, _) | IrType::Tuple(_)) && intrinsic_packed_value(ty) && super::fixed_layout_width(ty).is_some()
}

pub(super) fn literal_has_fixed_storage(value: &super::IrConst) -> bool {
    match value {
        super::IrConst::Array(bytes) => bytes.iter().all(|byte| matches!(byte, super::IrConst::U8(_))),
        _ => true,
    }
}

pub(crate) fn eliminate_dead_record_storage(module: &mut IrModule) {
    let layouts = fixed_nominal_layouts(module);
    if layouts.records.is_empty() {
        return;
    }
    let ordinary = module
        .items
        .iter()
        .filter_map(|item| match item {
            IrItem::Action(action) => Some(&action.body),
            IrItem::Lock(lock) => Some(&lock.body),
            IrItem::Function(function) => Some(&function.body),
            _ => None,
        })
        .flat_map(|body| &body.blocks)
        .flat_map(|block| &block.instructions)
        .filter_map(|instruction| match instruction {
            IrInstruction::Call { func: IrCallTarget::Function(name), .. } => Some(name.clone()),
            _ => None,
        })
        .collect::<HashSet<_>>();
    for item in &mut module.items {
        let (body, params, witness_entry) = match item {
            IrItem::Action(action) => (&mut action.body, &action.params, !ordinary.contains(&action.name)),
            IrItem::Lock(lock) => (&mut lock.body, &lock.params, !ordinary.contains(&lock.name)),
            IrItem::Function(function) => (&mut function.body, &function.params, false),
            _ => continue,
        };
        prune_dead_record_storage(body, params, witness_entry, &layouts, &module.enum_layouts);
    }
}

fn prune_dead_record_storage(
    body: &mut IrBody,
    params: &[IrParam],
    witness_entry: bool,
    layouts: &FixedNominalLayouts,
    enum_layouts: &HashMap<String, IrEnumLayout>,
) {
    if !body.blocks.iter().flat_map(|block| &block.instructions).any(|instruction| {
        matches!(instruction, IrInstruction::Tuple { dest, .. } if matches!(&dest.ty, IrType::Named(name) if layouts.records.contains_key(name)))
    }) {
        return;
    }
    let mut reads = HashMap::<usize, usize>::new();
    let mut writes = params.iter().map(|param| (param.binding.id, 1usize)).collect::<HashMap<_, _>>();
    let mut borrowed = HashSet::new();
    let retained = body
        .borrow_regions
        .iter()
        .map(|region| region.view_binding.id)
        .chain(body.cell_bindings.iter().filter_map(|binding| binding.local_id))
        .chain(body.materialized_branches.iter().map(|branch| branch.result))
        .collect::<HashSet<_>>();
    for block in &body.blocks {
        for instruction in &block.instructions {
            visit_instruction_variable_accesses(instruction, |var, written| {
                let counts = if written { &mut writes } else { &mut reads };
                *counts.entry(var.id).or_default() += 1;
                Ok::<_, Infallible>(())
            })
            .unwrap();
            if let IrInstruction::Unary { op: UnaryOp::Ref, operand: IrOperand::Var(var), .. }
            | IrInstruction::StoreVar { src: IrOperand::Var(var), .. } = instruction
            {
                borrowed.insert(var.id);
            }
        }
        if let IrTerminator::Return(Some(IrOperand::Var(var))) | IrTerminator::Branch { cond: IrOperand::Var(var), .. } =
            &block.terminator
        {
            *reads.entry(var.id).or_default() += 1;
        }
    }
    let mut witnesses = params
        .iter()
        .filter(|param| {
            witness_entry
                && readonly_witness_u128(param)
                && body.cell_binding_for_local(param.binding.id).is_none()
                && !borrowed.contains(&param.binding.id)
        })
        .map(|param| param.binding.id)
        .collect::<HashSet<_>>();
    exclude_written_u128_locals(body, &mut witnesses);
    let storage = removable_storage(body, &witnesses, &writes, &borrowed, &retained, layouts, enum_layouts);
    let mut erased = dead_storage(body, &storage, &mut reads);
    if erased.is_empty() {
        return;
    }
    let mut positions = HashMap::new();
    let mut forwarded_record = false;
    for block in &mut body.blocks {
        let mut proven = witnesses.clone();
        let mut packed_sources = HashSet::new();
        let mut snapshots = HashMap::new();
        let mut consumers = HashMap::<usize, (usize, usize)>::new();
        for (position, instruction) in block.instructions.iter_mut().enumerate() {
            match instruction {
                IrInstruction::Tuple { dest, fields } if erased.contains(&dest.id) => {
                    packed_sources.extend(fields.iter().filter_map(|field| match field {
                        IrOperand::Var(var) => Some(var.id),
                        IrOperand::Const(_) => None,
                    }));
                }
                IrInstruction::Move { dest, src: IrOperand::Var(source) }
                    if scalar(&dest.ty)
                        && source.ty == dest.ty
                        && (dest.ty != IrType::U128 || proven.contains(&source.id))
                        && [dest.id, source.id]
                            .into_iter()
                            .all(|id| writes.get(&id) == Some(&1) && !borrowed.contains(&id) && !retained.contains(&id)) =>
                {
                    snapshots.insert(dest.id, (position, source.clone()));
                }
                _ => {}
            }
            // dead_storage already subtracted uses in removed packs. Count
            // precisely the surviving operands the rewrite can replace.
            if storage_destination(instruction).is_none_or(|dest| !erased.contains(&dest.id)) {
                visit_snapshot_consumers(instruction, layouts, |operand| {
                    if let IrOperand::Var(var) = operand {
                        consumers.entry(var.id).or_insert((position, 0)).1 += 1;
                    }
                });
            }
            if let Some(dest) = materialized_u128_destination(instruction)
                && writes.get(&dest.id) == Some(&1)
                && !borrowed.contains(&dest.id)
            {
                proven.insert(dest.id);
            }
        }
        snapshots.retain(|id, (position, source)| {
            packed_sources.contains(&source.id)
                && consumers.get(id).is_some_and(|(first, count)| first > position && reads.get(id) == Some(count))
        });
        let mut remapped = Vec::with_capacity(block.instructions.len() + 1);
        let mut kept = 0;
        block.instructions.retain_mut(|instruction| {
            remapped.push(kept);
            if storage_destination(instruction).is_some_and(|dest| erased.contains(&dest.id)) {
                return false;
            }
            if let IrInstruction::Move { dest, .. } = instruction
                && snapshots.contains_key(&dest.id)
            {
                erased.insert(dest.id);
                return false;
            }
            let conversion = !matches!(instruction, IrInstruction::Binary { .. });
            visit_snapshot_consumers(instruction, layouts, |operand| {
                if let IrOperand::Var(var) = operand
                    && let Some((_, source)) = snapshots.get(&var.id)
                {
                    *operand = IrOperand::Var(source.clone());
                    forwarded_record |= conversion;
                }
            });
            kept += 1;
            true
        });
        remapped.push(kept);
        positions.insert(block.id, remapped);
    }
    body.remap_borrow_positions(&positions);
    body.source_bindings.retain(|binding| !erased.contains(&binding.value.id));
    if forwarded_record {
        compact_replayed_locals(body, params);
    } else {
        compact_scalar_locals(body, params);
    }
}

// Replace a field snapshot only at a value use. A second record can
// consume the original scalar, including through an explicit widening.
// Keep that conversion at its authored position. An equal-width Move
// might define another snapshot, so it must remain a barrier here.
fn visit_snapshot_consumers(instruction: &mut IrInstruction, layouts: &FixedNominalLayouts, mut visit: impl FnMut(&mut IrOperand)) {
    match instruction {
        IrInstruction::Binary { left, right, .. } => {
            visit(left);
            visit(right);
        }
        IrInstruction::Tuple { dest, fields }
            if matches!(&dest.ty, IrType::Named(name) if layouts.records.contains_key(name))
                && tuple_matches(&dest.ty, fields, &layouts.records) =>
        {
            fields.iter_mut().for_each(visit);
        }
        IrInstruction::Move { dest, src }
            if super::unsigned_ir_bits(&src.ty()).zip(super::unsigned_ir_bits(&dest.ty)).is_some_and(|(from, to)| from < to) =>
        {
            visit(src);
        }
        _ => {}
    }
}

type StorageDefinitions = HashMap<usize, (BlockId, usize)>;

fn storage_destination(instruction: &IrInstruction) -> Option<&IrVar> {
    match instruction {
        IrInstruction::Tuple { dest, .. }
        | IrInstruction::EnumConstruct { dest, .. }
        | IrInstruction::Move { dest, .. }
        | IrInstruction::LoadConst { dest, .. } => Some(dest),
        _ => None,
    }
}

fn tuple_matches(ty: &IrType, fields: &[IrOperand], layouts: &HashMap<String, Vec<IrType>>) -> bool {
    let all_match = |types: &[IrType]| types.len() == fields.len() && fields.iter().zip(types).all(|(field, ty)| field.ty() == *ty);
    match ty {
        IrType::Named(name) => layouts.get(name).is_some_and(|types| all_match(types)),
        IrType::Tuple(types) if fixed_aggregate_value(ty) => all_match(types),
        IrType::Array(element, length) if fixed_aggregate_value(ty) => {
            fields.len() == *length && fields.iter().all(|field| field.ty() == **element)
        }
        _ => false,
    }
}

fn removable_storage(
    body: &IrBody,
    witnesses: &HashSet<usize>,
    writes: &HashMap<usize, usize>,
    borrowed: &HashSet<usize>,
    retained: &HashSet<usize>,
    layouts: &FixedNominalLayouts,
    enum_layouts: &HashMap<String, IrEnumLayout>,
) -> StorageDefinitions {
    let mut definitions = HashMap::new();
    for block in &body.blocks {
        let mut proven = witnesses.clone();
        for (index, instruction) in block.instructions.iter().enumerate() {
            let readable = |operand: &IrOperand| match operand {
                IrOperand::Var(var) => (scalar(&var.ty) && var.ty != IrType::U128) || proven.contains(&var.id),
                IrOperand::Const(value) => literal_has_fixed_storage(value),
            };
            let safe = match instruction {
                IrInstruction::Tuple { dest, fields } => {
                    tuple_matches(&dest.ty, fields, &layouts.records) && fields.iter().all(readable)
                }
                IrInstruction::EnumConstruct { dest, enum_name, variant, fields } => {
                    matches!(&dest.ty, IrType::Named(name) if name == enum_name && layouts.enums.contains(name))
                        && enum_layouts[enum_name].variants.iter().find(|layout| layout.name == *variant).is_some_and(|layout| {
                            layout.fields.len() == fields.len()
                                && layout.fields.iter().zip(fields).all(|(field, value)| field.ty == value.ty() && readable(value))
                        })
                }
                IrInstruction::Move { dest, src } => {
                    dest.ty == src.ty() && (intrinsic_packed_value(&dest.ty) || layouts.contains(&dest.ty)) && readable(src)
                }
                IrInstruction::LoadConst { dest, value } => dest.ty == value.ty() && literal_has_fixed_storage(value),
                _ => false,
            };
            if safe
                && let Some(dest) = storage_destination(instruction)
                && writes.get(&dest.id) == Some(&1)
                && !borrowed.contains(&dest.id)
                && !retained.contains(&dest.id)
            {
                proven.insert(dest.id);
                definitions.insert(dest.id, (block.id, index));
            }
            if let Some(dest) = materialized_u128_destination(instruction)
                && writes.get(&dest.id) == Some(&1)
                && !borrowed.contains(&dest.id)
            {
                proven.insert(dest.id);
            }
        }
    }
    definitions
}

// Erasing the last record pack can make field snapshots and the packs of
// nested fields unused. Walk those dependencies without deleting evaluation.
fn dead_storage(body: &IrBody, definitions: &StorageDefinitions, reads: &mut HashMap<usize, usize>) -> HashSet<usize> {
    let blocks = body.blocks.iter().map(|block| (block.id, block)).collect::<HashMap<_, _>>();
    let mut pending = definitions
        .iter()
        .filter_map(|(&id, &(block, index))| (!reads.contains_key(&id)).then_some((id, &blocks[&block].instructions[index])))
        .collect::<Vec<_>>();
    if !pending
        .iter()
        .any(|(_, instruction)| matches!(instruction, IrInstruction::Tuple { dest, .. } if matches!(dest.ty, IrType::Named(_))))
    {
        return HashSet::new();
    }
    let mut erased = HashSet::new();
    while let Some((id, instruction)) = pending.pop() {
        if !erased.insert(id) {
            continue;
        }
        visit_instruction_variable_accesses(instruction, |var, written| {
            if !written {
                let count = reads.get_mut(&var.id).expect("record storage operand has a recorded read");
                *count -= 1;
                if *count == 0
                    && let Some(&(block, index)) = definitions.get(&var.id)
                {
                    pending.push((var.id, &blocks[&block].instructions[index]));
                }
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
    }
    erased
}

// The wide-value ABI maps source locals to distinct slots. Compact the IR
// after removing storage, while preserving parameter identities and order.
pub(super) fn compact_scalar_locals(body: &mut IrBody, params: &[IrParam]) {
    let Some(live) = scalar_locals(body, params) else { return };
    renumber_locals(body, live);
}

pub(super) fn compact_replayed_locals(body: &mut IrBody, params: &[IrParam]) {
    compact_locals(body, params, Compaction::Replayed);
}

pub(super) fn compact_literal_locals(body: &mut IrBody, params: &[IrParam]) {
    compact_locals(body, params, Compaction::LiteralVectors);
}

// A fused decision removes only local scalar instructions. Trusted call
// declarations carry operation, adapter, code hash and optional rejection,
// with no local IDs. Remap the actual call operands in the body below.
pub(super) fn compact_condition_locals(body: &mut IrBody, params: &[IrParam]) {
    compact_locals(body, params, Compaction::FusedCondition);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Compaction {
    Replayed,
    LiteralVectors,
    FusedCondition,
}

fn compact_locals(body: &mut IrBody, params: &[IrParam], mode: Compaction) {
    if !compaction_preserves_positions(body, params) || (mode != Compaction::FusedCondition && !body.trusted_external_calls.is_empty())
    {
        return;
    }
    let mut live = (0..params.len()).collect::<BTreeSet<_>>();
    live.extend(body.borrow_regions.iter().map(|borrow| borrow.view_binding.id));
    for block in &body.blocks {
        for instruction in &block.instructions {
            if !matches!(
                instruction,
                IrInstruction::LoadConst { .. }
                    | IrInstruction::Move { .. }
                    | IrInstruction::Binary { .. }
                    | IrInstruction::Unary { .. }
                    | IrInstruction::FieldAccess { .. }
                    | IrInstruction::Index { .. }
                    | IrInstruction::Tuple { .. }
                    | IrInstruction::EnumConstruct { .. }
                    | IrInstruction::EnumTag { .. }
                    | IrInstruction::EnumPayload { .. }
                    | IrInstruction::Call { .. }
                    | IrInstruction::AllocatedValue(_)
            ) && !(mode == Compaction::LiteralVectors
                && matches!(instruction, IrInstruction::CollectionNew { .. } | IrInstruction::CollectionPush { .. }))
            {
                return;
            }
            super::visit_instruction_variables(instruction, |var| {
                live.insert(var.id);
                Ok::<_, Infallible>(())
            })
            .unwrap();
        }
        if let IrTerminator::Return(Some(IrOperand::Var(var))) | IrTerminator::Branch { cond: IrOperand::Var(var), .. } =
            &block.terminator
        {
            live.insert(var.id);
        }
    }
    renumber_locals(body, live);
}

fn renumber_locals(body: &mut IrBody, live: BTreeSet<usize>) {
    let mapping = live.into_iter().enumerate().map(|(new, old)| (old, new)).collect::<HashMap<_, _>>();
    let renumber = |var: &mut IrVar| var.id = mapping[&var.id];
    let operand = |operand: &mut IrOperand| {
        if let IrOperand::Var(var) = operand {
            renumber(var);
        }
    };
    for block in &mut body.blocks {
        for instruction in &mut block.instructions {
            match instruction {
                IrInstruction::LoadConst { dest, .. } => renumber(dest),
                IrInstruction::CollectionNew { dest, capacity, .. } => {
                    renumber(dest);
                    capacity.iter_mut().for_each(operand);
                }
                IrInstruction::CollectionPush { collection, value } => {
                    operand(collection);
                    operand(value);
                }
                IrInstruction::Move { dest, src }
                | IrInstruction::Unary { dest, operand: src, .. }
                | IrInstruction::FieldAccess { dest, obj: src, .. }
                | IrInstruction::EnumTag { dest, operand: src, .. }
                | IrInstruction::EnumPayload { dest, operand: src, .. } => {
                    renumber(dest);
                    operand(src);
                }
                IrInstruction::Binary { dest, left, right, .. } | IrInstruction::Index { dest, arr: left, idx: right } => {
                    renumber(dest);
                    operand(left);
                    operand(right);
                }
                IrInstruction::Tuple { dest, fields } | IrInstruction::EnumConstruct { dest, fields, .. } => {
                    renumber(dest);
                    fields.iter_mut().for_each(operand);
                }
                IrInstruction::Call { dest, args, .. } => {
                    dest.iter_mut().for_each(renumber);
                    args.iter_mut().for_each(operand);
                }
                IrInstruction::AllocatedValue(op) => {
                    op.dest.iter_mut().for_each(renumber);
                    op.owner.iter_mut().for_each(operand);
                    op.args.iter_mut().for_each(operand);
                }
                _ => unreachable!("local compaction checks every instruction before remapping"),
            }
        }
        if let IrTerminator::Return(Some(value)) | IrTerminator::Branch { cond: value, .. } = &mut block.terminator {
            operand(value);
        }
    }
    for borrow in &mut body.borrow_regions {
        renumber(&mut borrow.view_binding);
    }
    body.runtime_source_spans.retain_mut(|(result, _, _)| {
        let Some(&id) = mapping.get(result) else { return false };
        *result = id;
        true
    });
    body.source_bindings.retain_mut(|binding| {
        if let Some(id) = mapping.get(&binding.value.id) {
            binding.value.id = *id;
            true
        } else {
            false
        }
    });
}

fn scalar_locals(body: &IrBody, params: &[IrParam]) -> Option<BTreeSet<usize>> {
    if !body.borrow_regions.is_empty()
        || !compaction_preserves_positions(body, params)
        || !body.trusted_external_calls.is_empty()
        || params.iter().any(|param| !scalar(&param.ty))
    {
        return None;
    }
    let mut live = (0..params.len()).collect::<BTreeSet<_>>();
    for block in &body.blocks {
        for instruction in &block.instructions {
            if !matches!(
                instruction,
                IrInstruction::LoadConst { .. }
                    | IrInstruction::Move { .. }
                    | IrInstruction::Binary { .. }
                    | IrInstruction::Unary { op: UnaryOp::Not | UnaryOp::Neg, .. }
            ) || super::visit_instruction_variables(instruction, |var| {
                if !scalar(&var.ty) {
                    return Err(());
                }
                live.insert(var.id);
                Ok(())
            })
            .is_err()
            {
                return None;
            }
        }
        if let IrTerminator::Return(Some(IrOperand::Var(var))) | IrTerminator::Branch { cond: IrOperand::Var(var), .. } =
            &block.terminator
        {
            if !scalar(&var.ty) {
                return None;
            }
            live.insert(var.id);
        }
    }
    Some(live)
}

fn compaction_preserves_positions(body: &IrBody, params: &[IrParam]) -> bool {
    body.cell_bindings.is_empty()
        && body.consume_set.is_empty()
        && body.read_refs.is_empty()
        && body.create_set.is_empty()
        && body.mutate_set.is_empty()
        && body.write_intents.is_empty()
        && body.materialized_branches.is_empty()
        && body.bounded_collection_ops.is_empty()
        && body.zk_origins.is_empty()
        && params.iter().enumerate().all(|(index, param)| param.binding.id == index)
}

impl IrBody {
    pub(super) fn remap_borrow_positions(&mut self, remapped: &HashMap<BlockId, Vec<usize>>) {
        for region in &mut self.borrow_regions {
            if let Some(positions) = remapped.get(&region.start_block) {
                region.start_instruction = positions[region.start_instruction];
            }
            if let (Some(block), Some(end)) = (region.end_block, &mut region.end_instruction)
                && let Some(positions) = remapped.get(&block)
            {
                *end = positions[*end];
            }
        }
    }
}

impl IrGenerator<'_> {
    pub(super) fn is_mutable_value_aggregate(&self, var: &IrVar) -> bool {
        self.mutable_local_ids.contains(&var.id)
            && match &var.ty {
                IrType::Array(_, _) | IrType::Tuple(_) => true,
                IrType::Named(name) => self.type_kinds.get(name) == Some(&IrTypeKind::Struct),
                _ => false,
            }
    }

    pub(super) fn enter_branch_scope(&mut self) {
        self.branch_epoch += 1;
        self.branch_path.push(self.branch_epoch);
    }

    pub(super) fn leave_branch_scope(&mut self) {
        self.branch_path.pop();
    }

    /// A cached value can be reused only inside the lexical branch ancestry
    /// that defined it. This also excludes sibling descendants and reads after
    /// a join from reusing one branch's private initializer locals.
    pub(super) fn aggregate_field_read_dominates(&self, field_var_id: usize) -> bool {
        self.aggregate_field_contexts.get(&field_var_id).is_none_or(|path| self.branch_path.starts_with(path))
    }

    pub(super) fn known_immutable_field(&self, object: &IrOperand, field: &str, ty: &IrType) -> Option<&IrVar> {
        let IrOperand::Var(base) = object else { return None };
        if self.is_mutable_value_aggregate(base) {
            return None;
        }
        self.aggregate_fields
            .get(&base.id)?
            .get(field)
            .filter(|value| value.ty == *ty && self.aggregate_field_read_dominates(value.id))
    }

    pub(super) fn materialize_schema_field(
        &mut self,
        base_var: &IrVar,
        field: &str,
        current: BlockId,
        blocks: &mut [IrBlock],
    ) -> Option<IrVar> {
        let field_ty = self.lookup_field_ir_type(&base_var.ty, field)?;
        let field_var = self.new_var(format!("{}_{}", base_var.name, field), field_ty);
        self.block_mut(blocks, current).instructions.push(IrInstruction::FieldAccess {
            dest: field_var.clone(),
            obj: IrOperand::Var(base_var.clone()),
            field: field.to_string(),
        });
        self.aggregate_fields.entry(base_var.id).or_default().insert(field.to_string(), field_var.clone());
        self.schema_field_roots.insert(field_var.id, (base_var.id, field.to_string()));
        self.aggregate_field_contexts.insert(field_var.id, self.branch_path.clone());
        Some(field_var)
    }

    pub(super) fn copy_aggregate_metadata(&mut self, source: &IrOperand, dest_id: usize) {
        let IrOperand::Var(source_var) = source else {
            return;
        };
        if self.is_mutable_value_aggregate(source_var) {
            return;
        }
        if let Some(fields) = self.aggregate_fields.get(&source_var.id).cloned() {
            self.aggregate_fields.insert(dest_id, fields);
        }
        if let Some(fields) = self.record_update_copied_fields.get(&source_var.id).cloned() {
            self.record_update_copied_fields.insert(dest_id, fields);
        }
        if let Some(root) = self.schema_field_roots.get(&source_var.id).cloned() {
            self.schema_field_roots.insert(dest_id, root);
        }
        if let Some(context) = self.aggregate_field_contexts.get(&source_var.id).cloned() {
            self.aggregate_field_contexts.insert(dest_id, context);
        }
        if let Some(elements) = self.aggregate_elements.get(&source_var.id).cloned() {
            self.aggregate_elements.insert(dest_id, elements);
        }
    }
}
