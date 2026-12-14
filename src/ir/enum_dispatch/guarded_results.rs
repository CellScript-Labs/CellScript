//! Forward a local two-error result into its two ordered failure claims.
//!
//! ```text
//! if a { return Err(A) } if b { return Err(B) } Ok(read())
//! require result != Err(A) else X
//! require let Ok(value) = result else Y
//! ```
//!
//! With distinct constant statuses the two success conditions are exactly
//! !a and !b. Only the last path executes the read. Preserve its arguments,
//! diagnostic span and destination storage, and both original failure edges.

use super::super::{IrCallTarget, IrEnforcedClaim};
use super::{
    Analysis, BinaryOp, BlockId, Discarded, FusionContext, HashSet, IrBlock, IrBody, IrConst, IrInstruction, IrOperand, IrTerminator,
    IrType, IrVar, Rewrite,
};

pub(super) struct Relocation {
    claim: usize,
    condition: BlockId,
    read: usize,
    projection: usize,
}

impl Relocation {
    pub(super) fn apply(self, body: &mut IrBody) {
        body.enforced_claims[self.claim].condition_block = self.condition;
        for (dest, _, _) in &mut body.runtime_source_spans {
            if *dest == self.read {
                *dest = self.projection;
            }
        }
    }
}

pub(super) fn plan(
    body: &IrBody,
    analysis: &Analysis<'_>,
    context: &FusionContext<'_>,
    rewrite: &mut Rewrite,
    changed: &mut HashSet<BlockId>,
) -> Vec<Relocation> {
    if body.enforced_claims.len() < 2 || !body.materialized_branches.is_empty() || !body.borrow_regions.is_empty() {
        return vec![];
    }
    // Only the first claim is relocated. It cannot also be the target of
    // another enforcement or the anchor of a compound condition.
    let mut anchors = HashSet::new();
    let mut shared = HashSet::new();
    for claim in &body.enforced_claims {
        for id in [claim.condition_block, claim.success_block, claim.failure_block]
            .into_iter()
            .chain(claim.following_conditions.iter().copied())
        {
            if !anchors.insert(id) {
                shared.insert(id);
            }
        }
    }
    let mut relocations = Vec::new();
    for (index, claims) in body.enforced_claims.windows(2).enumerate() {
        let [first, second] = claims else { unreachable!() };
        if first.success_block != second.condition_block || shared.contains(&first.condition_block) {
            continue;
        }
        if let Some((plan, relocation)) = candidate(analysis, context, index, first, second)
            && rewrite.merge(plan, changed).is_some()
        {
            relocations.push(relocation);
        }
    }
    relocations
}

// Only simple claims with one check and one terminal failure are eligible.
fn checked_branch<'a>(analysis: &Analysis<'a>, claim: &IrEnforcedClaim) -> Option<(&'a IrBlock, &'a IrVar)> {
    let block = *analysis.blocks.get(&claim.condition_block)?;
    let IrTerminator::Branch { cond: IrOperand::Var(cond), then_block, else_block } = &block.terminator else { return None };
    (claim.preserved_record_field.is_none()
        && claim.following_conditions.is_empty()
        && claim.success_block == *then_block
        && claim.failure_block == *else_block
        && analysis.blocks.get(else_block)?.failure.is_some()
        && !analysis.lifecycle_blocks.contains(&block.id)
        && analysis.entry != Some(block.id)
        && block.failure.is_none()
        && analysis.temporary(cond, 1))
    .then_some((block, cond))
}

struct Guard<'a> {
    check: &'a IrBlock,
    next: BlockId,
    gap: BlockId,
    success: IrInstruction,
}

// Walk back from a constructor to its unique comparison. The empty
// fallthrough block must not carry a second entry, claim or lifetime.
fn guard<'a>(analysis: &Analysis<'a>, error: BlockId) -> Option<Guard<'a>> {
    let &[parent] = analysis.predecessors(error) else { return None };
    let check = *analysis.blocks.get(&parent)?;
    let IrTerminator::Branch { cond: IrOperand::Var(cond), then_block, else_block } = &check.terminator else { return None };
    let gap = *analysis.blocks.get(else_block)?;
    let IrTerminator::Jump(next) = gap.terminator else { return None };
    if *then_block != error
        || analysis.anchors_metadata(parent)
        || check.failure.is_some()
        || analysis.pinned(gap.id)
        || gap.failure.is_some()
        || !gap.instructions.is_empty()
        || analysis.predecessors(gap.id) != [parent]
        || analysis.predecessors(next) != [gap.id]
        || !analysis.temporary(cond, 1)
    {
        return None;
    }
    let mut success = check.instructions.last()?.clone();
    let IrInstruction::Binary { dest, op, left, .. } = &mut success else { return None };
    if dest != cond || !matches!(left.ty(), IrType::U8 | IrType::U16 | IrType::U32 | IrType::U64) {
        return None;
    }
    *op = match op {
        BinaryOp::Le => BinaryOp::Gt,
        BinaryOp::Lt => BinaryOp::Ge,
        BinaryOp::Ge => BinaryOp::Lt,
        BinaryOp::Gt => BinaryOp::Le,
        BinaryOp::Eq => BinaryOp::Ne,
        BinaryOp::Ne => BinaryOp::Eq,
        _ => return None,
    };
    Some(Guard { check, next, gap: gap.id, success })
}

fn status(context: &FusionContext<'_>, instructions: &[IrInstruction]) -> Option<u64> {
    let [IrInstruction::LoadConst { dest: code, value: IrConst::U64(value) }, IrInstruction::EnumConstruct { dest, fields, enum_name, variant }] =
        instructions
    else {
        return None;
    };
    let [IrOperand::Var(field)] = fields.as_slice() else { return None };
    let IrType::Named(name) = &code.ty else { return None };
    let codes = context.layouts.get(name)?;
    let case = context.layouts.get(enum_name)?.variants.iter().find(|case| case.name == *variant)?;
    let [slot] = case.fields.as_slice() else { return None };
    (matches!(&dest.ty, IrType::Named(name) if name == enum_name)
        && field == code
        && code.ty == slot.ty
        && !codes.has_payload()
        && codes.variants.iter().any(|item| u64::from(item.tag) == *value))
    .then_some(*value)
}

fn producer<'a>(analysis: &Analysis<'a>, id: BlockId, join: BlockId, root: &IrVar, case: &str) -> Option<&'a [IrInstruction]> {
    let block = analysis.blocks.get(&id)?;
    let [_, IrInstruction::EnumConstruct { dest: packed, enum_name, variant, .. }, IrInstruction::Move { dest, src: IrOperand::Var(source) }] =
        block.instructions.as_slice()
    else {
        return None;
    };
    (!analysis.pinned(id)
        && block.failure.is_none()
        && matches!(block.terminator, IrTerminator::Jump(target) if target == join)
        && dest == root
        && source == packed
        && packed.ty == root.ty
        && analysis.temporary(packed, 1)
        && matches!(&root.ty, IrType::Named(name) if name == enum_name)
        && variant == case)
        .then_some(&block.instructions)
}

fn candidate(
    analysis: &Analysis<'_>,
    context: &FusionContext<'_>,
    claim: usize,
    first: &IrEnforcedClaim,
    second: &IrEnforcedClaim,
) -> Option<(Rewrite, Relocation)> {
    let (test, cond) = checked_branch(analysis, first)?;
    let (tag, tag_cond) = checked_branch(analysis, second)?;
    let [_, IrInstruction::EnumConstruct { dest: compared, enum_name, variant: error, .. }, IrInstruction::Binary { dest, op: BinaryOp::Ne, left: IrOperand::Var(root), right: IrOperand::Var(literal) }] =
        test.instructions.as_slice()
    else {
        return None;
    };
    let [IrInstruction::EnumTag { dest: discriminant, operand: IrOperand::Var(tested), enum_name: owner }, IrInstruction::Binary {
        dest: ok,
        op: BinaryOp::Eq,
        left: IrOperand::Var(actual),
        right: IrOperand::Const(IrConst::U8(expected)),
    }] = tag.instructions.as_slice()
    else {
        return None;
    };
    let layout = context.layouts.get(enum_name)?;
    let success = layout.variants.iter().find(|item| item.tag == *expected)?;
    let [payload] = success.fields.as_slice() else { return None };
    let arm = *analysis.blocks.get(&second.success_block)?;
    let projection @ IrInstruction::EnumPayload {
        dest: binding,
        operand: IrOperand::Var(value),
        enum_name: projected,
        variant,
        field_index: 0,
    } = arm.instructions.first()?
    else {
        return None;
    };
    if dest != cond
        || ok != tag_cond
        || tested != root
        || root != value
        || actual != discriminant
        || enum_name != owner
        || enum_name != projected
        || compared != literal
        || literal.ty != root.ty
        || layout.contains_linear_payload
        || success.name != *variant
        || variant == error
        || binding.ty != payload.ty
        || !matches!(&binding.ty, IrType::Array(element, _) if **element == IrType::U8)
        || !analysis.temporary(binding, analysis.use_count(binding))
        || analysis.predecessors(tag.id) != [test.id]
        || analysis.predecessors(arm.id) != [tag.id]
        || analysis.entry == Some(arm.id)
        || analysis.lifecycle_blocks.contains(&arm.id)
    {
        return None;
    }

    // Incoming edges are collected in layout order. Check the actual CFG
    // and all three values independently before relying on that order.
    let &[a, b, read] = analysis.predecessors(test.id) else { return None };
    let left = guard(analysis, a)?;
    let right = guard(analysis, b)?;
    if left.next != right.check.id
        || right.next != read
        || right.check.instructions.len() != 1
        || analysis.entry == Some(right.check.id)
    {
        return None;
    }
    let early = producer(analysis, a, test.id, root, error)?;
    let late = producer(analysis, b, test.id, root, error)?;
    let result = producer(analysis, read, test.id, root, variant)?;
    let rejected = status(context, &test.instructions[..2])?;
    if status(context, &early[..2])? != rejected || status(context, &late[..2])? == rejected {
        return None;
    }
    let IrInstruction::Call { dest: Some(raw), func: IrCallTarget::Runtime(_), .. } = &result[0] else { return None };
    let IrInstruction::EnumConstruct { fields, .. } = &result[1] else { return None };
    if !matches!(fields.as_slice(), [IrOperand::Var(field)] if field == raw)
        || !analysis.temporary(raw, 1)
        || raw.ty != binding.ty
        || raw.id == binding.id
    {
        return None;
    }

    let mut discarded = Discarded::default();
    for instruction in early.iter().chain(late).chain(&result[1..]).chain(&test.instructions).chain(&tag.instructions) {
        discarded.instruction(instruction, true);
    }
    discarded.read(cond);
    discarded.read(tag_cond);
    discarded.instruction(projection, false);
    if !discarded.confined_to_region(analysis) {
        return None;
    }

    let mut head = left.check.clone();
    *head.instructions.last_mut()? = left.success;
    head.terminator = branch(left.check, first)?;
    let mut next = tag.clone();
    next.instructions = vec![right.success];
    next.terminator = branch(right.check, second)?;
    let mut continuation = arm.clone();
    let mut call = result[0].clone();
    let IrInstruction::Call { dest, .. } = &mut call else { return None };
    *dest = Some(binding.clone());
    continuation.instructions[0] = call;

    let mut rewrite = Rewrite { compact_replayed_locals: true, ..Rewrite::default() };
    rewrite.remove_blocks.extend([a, left.gap, right.check.id, b, right.gap, read, test.id]);
    rewrite.remove_locals.extend(discarded.writes.into_keys());
    rewrite.remove_locals.insert(raw.id);
    let relocation = Relocation { claim, condition: head.id, read: raw.id, projection: binding.id };
    for block in [head, next, continuation] {
        rewrite.replacements.insert(block.id, block);
    }
    Some((rewrite, relocation))
}

fn branch(check: &IrBlock, claim: &IrEnforcedClaim) -> Option<IrTerminator> {
    let IrTerminator::Branch { cond, .. } = &check.terminator else { return None };
    Some(IrTerminator::Branch { cond: cond.clone(), then_block: claim.success_block, else_block: claim.failure_block })
}
