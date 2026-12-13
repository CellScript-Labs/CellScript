// SPDX-License-Identifier: MIT
//! Fold a private literal immediately before a packed transaction hash.
//! Reuse the existing fixed-domain runtime, including all span checks.
use crate::ir::type_visit::{lifecycle_template_locals, visit_instruction_variables};
use crate::ir::{IrBody, IrCallTarget, IrConst, IrInstruction, IrItem, IrModule, IrOperand, IrParam, IrTerminator, IrType};
use crate::CKB_DEFAULT_HASH_PERSONALIZATION as DOMAIN;
use cellscript_artifact_checker::runtime_contract::RuntimeHelper;
use std::collections::HashMap;
use std::convert::Infallible;

pub(super) fn fold(module: &mut IrModule) {
    for item in &mut module.items {
        match item {
            IrItem::Action(a) => fold_body(&mut a.body, &a.params),
            IrItem::Function(f) => fold_body(&mut f.body, &f.params),
            IrItem::Lock(l) => fold_body(&mut l.body, &l.params),
            _ => {}
        }
    }
}

const SETUP: usize = 1 + DOMAIN.len();

fn literal(setup: &[IrInstruction], call: &IrInstruction) -> Option<usize> {
    let IrInstruction::Call { func: IrCallTarget::Runtime(RuntimeHelper::CkbTransactionBlake2bPersonalized), args, .. } = call else {
        return None;
    };
    let [_, _, _, _, IrOperand::Var(domain)] = args.as_slice() else { return None };
    let [IrInstruction::CollectionNew { dest, ty: IrType::Vector(None), capacity: Some(IrOperand::Const(IrConst::U64(n))) }, pushes @ ..] =
        setup
    else {
        return None;
    };
    if dest != domain || dest.ty != IrType::vector(IrType::U8) || *n != DOMAIN.len() as u64 || pushes.len() != DOMAIN.len() {
        return None;
    }
    pushes
        .iter()
        .zip(DOMAIN)
        .all(|(inst, byte)| {
            matches!(inst,
                IrInstruction::CollectionPush { collection: IrOperand::Var(v), value: IrOperand::Const(IrConst::U8(b)) }
                if v == domain && b == byte
            )
        })
        .then_some(domain.id)
}

fn fold_body(body: &mut IrBody, params: &[IrParam]) {
    // Leave instruction-indexed regions and source-level collection plans intact.
    if !body.borrow_regions.is_empty() || !body.zk_origins.is_empty() || !body.bounded_collection_ops.is_empty() {
        return;
    }
    let mut uses = HashMap::new();
    let mut candidates = Vec::new();
    for (block_id, block) in body.blocks.iter().enumerate() {
        for (index, inst) in block.instructions.iter().enumerate().skip(SETUP) {
            if let Some(id) = literal(&block.instructions[index - SETUP..index], inst) {
                uses.insert(id, 0usize);
                candidates.push((block_id, index, id));
            }
        }
    }
    if uses.is_empty() {
        return;
    }
    // Mutable IR locations can be read or redefined in other blocks. Count
    // every access, including destination writes and non-instruction uses.
    for id in params
        .iter()
        .map(|p| p.binding.id)
        .chain(body.cell_bindings.iter().filter_map(|c| c.local_id))
        .chain(body.materialized_branches.iter().map(|b| b.result))
        .chain(lifecycle_template_locals(body))
    {
        uses.remove(&id);
    }
    for block in &body.blocks {
        for inst in &block.instructions {
            if matches!(inst, IrInstruction::LoadVar { .. } | IrInstruction::StoreVar { .. }) {
                return;
            }
            let Ok(()) = visit_instruction_variables::<Infallible>(inst, |v| {
                if let Some(count) = uses.get_mut(&v.id) {
                    *count += 1;
                }
                Ok(())
            });
        }
        if let IrTerminator::Return(Some(IrOperand::Var(v))) | IrTerminator::Branch { cond: IrOperand::Var(v), .. } = &block.terminator
        {
            uses.remove(&v.id);
        }
    }
    uses.retain(|_, n| *n == SETUP + 1);
    if uses.is_empty() {
        return;
    }
    // Keep the original indices until every call in a block has been
    // rewritten, then compact it once in instruction order.
    for group in candidates.chunk_by(|a, b| a.0 == b.0) {
        let instructions = &mut body.blocks[group[0].0].instructions;
        let mut erase = vec![false; instructions.len()];
        for &(_, index, id) in group {
            if !uses.contains_key(&id) {
                continue;
            }
            let IrInstruction::Call { func, args, .. } = &mut instructions[index] else { unreachable!() };
            *func = IrCallTarget::Runtime(RuntimeHelper::CkbTransactionBlake2bGather);
            args.pop();
            erase[index - SETUP..index].fill(true);
        }
        let mut erase = erase.into_iter();
        instructions.retain(|_| !erase.next().expect("one flag per instruction"));
    }
    body.source_bindings.retain(|binding| !uses.contains_key(&binding.value.id));
    crate::ir::aggregate_storage::compact_literal_locals(body, params);
}
