use std::collections::{BTreeSet, HashMap, HashSet};
use std::convert::Infallible;

use super::scalar;
use super::type_visit::visit_instruction_variable_accesses;
use super::u128_storage::{exclude_written_u128_locals, materialized_u128_destination, readonly_witness_u128};
use super::{
    BlockId, IrBlock, IrBody, IrCallTarget, IrGenerator, IrInstruction, IrItem, IrModule, IrOperand, IrParam, IrTerminator, IrType,
    IrTypeKind, IrVar,
};
use crate::ast::UnaryOp;

pub(crate) fn scalar_record_fields(module: &IrModule) -> HashMap<&str, Vec<IrType>> {
    module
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
                && definition.fields.iter().all(|field| field.fixed_size.is_some() && scalar(&field.ty))
        })
        .map(|definition| (definition.name.as_str(), definition.fields.iter().map(|field| field.ty.clone()).collect()))
        .collect()
}

pub(super) fn eliminate_dead_scalar_records(module: &mut IrModule) {
    let layouts = scalar_record_fields(module).into_iter().map(|(name, fields)| (name.to_owned(), fields)).collect::<HashMap<_, _>>();
    if layouts.is_empty() {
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
        prune_dead_scalar_records(body, params, witness_entry, &layouts);
    }
}

fn prune_dead_scalar_records(body: &mut IrBody, params: &[IrParam], witness_entry: bool, layouts: &HashMap<String, Vec<IrType>>) {
    if !body.blocks.iter().flat_map(|block| &block.instructions).any(|instruction| {
        matches!(instruction, IrInstruction::Tuple { dest, .. } if matches!(&dest.ty, IrType::Named(name) if layouts.contains_key(name)))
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
    let mut erased = HashSet::new();
    let mut positions = HashMap::new();
    for block in &mut body.blocks {
        let mut proven = witnesses.clone();
        let mut packs = HashSet::new();
        let mut packed_sources = HashSet::new();
        let mut snapshots = HashMap::new();
        let mut binary_reads = HashMap::<usize, (usize, usize)>::new();
        for (position, instruction) in block.instructions.iter().enumerate() {
            match instruction {
                IrInstruction::Tuple { dest, fields }
                    if !reads.contains_key(&dest.id)
                        && !retained.contains(&dest.id)
                        && writes.get(&dest.id) == Some(&1)
                        && matches!(&dest.ty, IrType::Named(name) if layouts.get(name).is_some_and(|types| {
                            fields.len() == types.len() && fields.iter().zip(types).all(|(field, ty)| {
                                field.ty() == *ty && !matches!(field, IrOperand::Var(var) if var.ty == IrType::U128 && !proven.contains(&var.id))
                            })
                        })) =>
                {
                    packs.insert(position);
                    erased.insert(dest.id);
                    packed_sources.extend(fields.iter().filter_map(|field| match field {
                        IrOperand::Var(var) => Some(var.id),
                        IrOperand::Const(_) => None,
                    }));
                }
                IrInstruction::Move { dest, src: IrOperand::Var(source) }
                    if dest.ty == IrType::U128
                        && source.ty == dest.ty
                        && proven.contains(&source.id)
                        && [dest.id, source.id]
                            .into_iter()
                            .all(|id| writes.get(&id) == Some(&1) && !borrowed.contains(&id) && !retained.contains(&id)) =>
                {
                    snapshots.insert(dest.id, (position, source.clone()));
                }
                IrInstruction::Binary { left, right, .. } => {
                    for operand in [left, right] {
                        if let IrOperand::Var(var) = operand {
                            binary_reads.entry(var.id).or_insert((position, 0)).1 += 1;
                        }
                    }
                }
                _ => {}
            }
            if let Some(dest) = materialized_u128_destination(instruction)
                && writes.get(&dest.id) == Some(&1)
                && !borrowed.contains(&dest.id)
            {
                proven.insert(dest.id);
            }
        }
        if packs.is_empty() {
            continue;
        }
        snapshots.retain(|id, (position, source)| {
            packed_sources.contains(&source.id)
                && binary_reads.get(id).is_some_and(|(first, count)| first > position && reads.get(id) == Some(count))
        });
        let mut remapped = Vec::with_capacity(block.instructions.len() + 1);
        let mut kept = 0;
        block.instructions.retain_mut(|instruction| {
            let position = remapped.len();
            remapped.push(kept);
            if packs.contains(&position) {
                return false;
            }
            if let IrInstruction::Move { dest, .. } = instruction
                && snapshots.contains_key(&dest.id)
            {
                erased.insert(dest.id);
                return false;
            }
            if let IrInstruction::Binary { left, right, .. } = instruction {
                for operand in [left, right] {
                    if let IrOperand::Var(var) = operand
                        && let Some((_, source)) = snapshots.get(&var.id)
                    {
                        *operand = IrOperand::Var(source.clone());
                    }
                }
            }
            kept += 1;
            true
        });
        remapped.push(kept);
        positions.insert(block.id, remapped);
    }
    body.remap_borrow_positions(&positions);
    body.source_bindings.retain(|binding| !erased.contains(&binding.value.id));
    if !erased.is_empty() {
        compact_scalar_locals(body, params);
    }
}

// The wide-value ABI maps source locals to distinct slots. Compact the IR
// after removing storage, while preserving parameter identities and order.
fn compact_scalar_locals(body: &mut IrBody, params: &[IrParam]) {
    let Some(live) = scalar_locals(body, params) else { return };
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
                IrInstruction::Move { dest, src } | IrInstruction::Unary { dest, operand: src, .. } => {
                    renumber(dest);
                    operand(src);
                }
                IrInstruction::Binary { dest, left, right, .. } => {
                    renumber(dest);
                    operand(left);
                    operand(right);
                }
                _ => unreachable!("scalar compaction checks every instruction before remapping"),
            }
        }
        if let IrTerminator::Return(Some(value)) | IrTerminator::Branch { cond: value, .. } = &mut block.terminator {
            operand(value);
        }
    }
    body.source_bindings.retain_mut(|binding| {
        if let Some(id) = mapping.get(&binding.value.id) {
            binding.value.id = *id;
            true
        } else {
            false
        }
    });
}

pub(crate) fn scalar_only_module(module: &IrModule) -> bool {
    module.external_callable_abis.is_empty()
        && module.items.iter().all(|item| {
            let (body, params, output) = match item {
                IrItem::Action(action) => (&action.body, &action.params, action.return_type.as_ref()),
                IrItem::Lock(lock) => (&lock.body, &lock.params, None),
                IrItem::Function(function) => (&function.body, &function.params, function.return_type.as_ref()),
                _ => return true,
            };
            output.is_none_or(|ty| *ty == IrType::Unit || scalar(ty)) && scalar_locals(body, params).is_some()
        })
}

fn scalar_locals(body: &IrBody, params: &[IrParam]) -> Option<BTreeSet<usize>> {
    if !body.borrow_regions.is_empty()
        || !body.cell_bindings.is_empty()
        || !body.consume_set.is_empty()
        || !body.read_refs.is_empty()
        || !body.create_set.is_empty()
        || !body.mutate_set.is_empty()
        || !body.write_intents.is_empty()
        || !body.materialized_branches.is_empty()
        || !body.bounded_collection_ops.is_empty()
        || !body.trusted_external_calls.is_empty()
        || !body.zk_origins.is_empty()
        || params.iter().enumerate().any(|(index, param)| param.binding.id != index || !scalar(&param.ty))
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
