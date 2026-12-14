//! Plan bounded reuse from resolved IR. The plan never changes a logical read,
//! its source proof, or control flow. A producer can retain a prefix only inside
//! the entry-owned exact-read cache. Consumers still compare the full view,
//! field kind, offset and available length at the point of use.
use super::{IrConst, IrInstruction, IrItem, IrModule, IrOperand};
use cellscript_artifact_checker::runtime_contract::RuntimeHelper;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ContextReadPlan {
    pub data_prefix: bool,
    pub lock_prefix: bool,
    pub type_prefix: bool,
    pub type_hash: bool,
    pub input_hashes: bool,
    pub capacities: bool,
}

impl ContextReadPlan {
    pub(crate) fn analyze(module: &IrModule) -> Self {
        let mut data_size = false;
        let mut data_word = false;
        let mut data_property = false;
        let mut lock_byte = false;
        let mut type_byte = false;
        let mut lock_size = false;
        let mut type_size = false;
        let mut type_presence = false;
        let mut type_hash = false;
        let mut lock_hashes = 0;
        let mut count = false;
        let mut capacity = false;
        let mut capacity_property = false;
        for item in &module.items {
            let body = match item {
                IrItem::Action(entry) => &entry.body,
                IrItem::Lock(entry) => &entry.body,
                IrItem::Function(entry) => &entry.body,
                _ => continue,
            };
            for inst in body.blocks.iter().flat_map(|block| &block.instructions) {
                let IrInstruction::Call { func, args, .. } = inst else { continue };
                match func.runtime_helper() {
                    Some(RuntimeHelper::CkbCellDataSize) => {
                        data_size = true;
                        // Input/Output properties have their own exact machine contract.
                        data_property |= matches!(args.first(), Some(IrOperand::Var(v))
                            if crate::cell_data_view::ir_transaction_schema(&v.ty).is_some());
                    }
                    Some(RuntimeHelper::CkbCellDataU64Le) => {
                        data_word |= matches!(args.get(1), Some(IrOperand::Const(IrConst::U64(0..=8))));
                    }
                    Some(RuntimeHelper::CkbCellLockU8) => lock_byte = true,
                    Some(RuntimeHelper::CkbCellTypeU8) => type_byte = true,
                    Some(RuntimeHelper::CkbCellLockSize) => lock_size = true,
                    Some(RuntimeHelper::CkbCellTypeSize) => type_size = true,
                    Some(RuntimeHelper::CkbCellHasType) => type_presence = true,
                    Some(RuntimeHelper::CkbCellTypeHash) => type_hash = true,
                    Some(RuntimeHelper::CkbCellLockHash) => lock_hashes += 1,
                    Some(RuntimeHelper::CkbCellCount) => count = true,
                    Some(RuntimeHelper::CkbCellCapacity) => {
                        capacity = true;
                        capacity_property |= matches!(args.first(), Some(IrOperand::Var(v))
                            if crate::cell_data_view::ir_transaction_schema(&v.ty).is_some());
                    }
                    _ => {}
                }
            }
        }
        Self {
            data_prefix: data_size && data_word && !data_property,
            lock_prefix: lock_size && lock_byte,
            type_prefix: type_size && type_byte,
            type_hash: type_presence && type_hash,
            input_hashes: lock_hashes >= 2,
            capacities: count && capacity && !capacity_property && !(type_size && type_byte),
        }
    }
}

// Only elide a complete, side-effect-free loop on a proven cache hit. Keep
// the scalar CFG for the first mismatch before EOF and for arithmetic traps.
use super::{BinaryOp, BlockId, IrBlock, IrBody, IrTerminator, IrType, IrVar};
use IrConst::U64;
use IrInstruction::{Binary, Call, Index, Move};
use IrOperand::{Const, Var};

pub(crate) struct Window<'a> {
    pub view: &'a IrOperand,
    pub base: &'a IrOperand,
    pub displacement: u64,
    pub kind: u64,
    pub width: usize,
    pub operation: Operation<'a>,
}

pub(crate) enum Operation<'a> {
    Compare { bytes: &'a IrVar, equal: BlockId, different: BlockId },
    LittleEndian { number: &'a IrVar, done: BlockId },
}

impl ContextReadPlan {
    pub(crate) fn window<'a>(&self, body: &'a IrBody) -> Option<Window<'a>> {
        let [entry, test, body, done, tail @ ..] = body.blocks.as_slice() else { return None };
        let [.., Move { dest: index, src: Const(U64(0)) }, Move { dest: bound, src: Const(U64(width)) }] =
            entry.instructions.as_slice()
        else {
            return None;
        };
        let [Binary { dest: cond, op: BinaryOp::Lt, left: Var(i), right: Var(n) }] = test.instructions.as_slice() else { return None };
        if !matches!(entry.terminator, IrTerminator::Jump(target) if target == test.id)
            || !branches(test, cond, body, done)
            || index.id != i.id
            || bound.id != n.id
            || index.ty != IrType::U64
            || !(1..=256).contains(width)
            || [entry, test, body, done].into_iter().chain(tail).any(|b| b.failure.is_some())
        {
            return None;
        }
        if tail.is_empty() && *width == 8 {
            return self.little_endian(entry, test, body, done, index, bound);
        }
        let [different, next, step] = tail else { return None };
        let [offset @ .., Call { dest: Some(byte), func, args }, Index { dest: element, arr: Var(bytes), idx: Var(cursor) }, Move { dest: widened, src: Var(copy) }, Binary { dest: differs, op: BinaryOp::Ne, left: Var(a), right: Var(b) }] =
            body.instructions.as_slice()
        else {
            return None;
        };
        let [view, Var(at)] = args.as_slice() else { return None };
        let IrType::Array(inner, count) = &bytes.ty else { return None };
        if **inner != IrType::U8
            || *count <= 8
            || *width > *count as u64
            || byte.id != a.id
            || widened.id != b.id
            || widened.ty != IrType::U64
            || element.id != copy.id
            || cursor.id != index.id
            || !branches(body, differs, different, next)
            || !returns(done, true)
            || !returns(different, false)
            || !next.instructions.is_empty()
            || !matches!(next.terminator, IrTerminator::Jump(target) if target == step.id)
            || !increments(&step.instructions, &step.terminator, index, test.id)
        {
            return None;
        }
        let [base @ .., Binary { dest: address, op: BinaryOp::Add, left: start, right: Var(cursor) }] = offset else { return None };
        if address.id != at.id || address.ty != IrType::U64 || cursor.id != index.id {
            return None;
        }
        let (base, displacement) = affine(base, start)?;
        let kind = self.prefix_kind(func)?;
        // Reject mutable operands carried around the back edge, including
        // aliases of the induction variable, reference and offset.
        if !invariant(&[view, base, &Var(bytes.clone()), &Var(bound.clone())], body, index) {
            return None;
        }
        Some(Window {
            view,
            base,
            displacement,
            kind,
            width: *width as usize,
            operation: Operation::Compare { bytes, equal: done.id, different: different.id },
        })
    }

    // Eight reverse byte reads with an initially zero radix-256 accumulator.
    // All partial values fit u64. Require the original +7 before subtraction
    // so a complete hit also proves that every address calculation fits.
    fn little_endian<'a>(
        &self,
        entry: &'a IrBlock,
        test: &IrBlock,
        body: &'a IrBlock,
        done: &IrBlock,
        index: &IrVar,
        bound: &IrVar,
    ) -> Option<Window<'a>> {
        let [.., IrInstruction::LoadConst { dest: number, value: U64(0) }, _, _] = entry.instructions.as_slice() else { return None };
        let [Binary { dest: product, op: BinaryOp::Mul, left: Var(previous), right: Const(U64(256)) }, offset @ .., Binary { dest: last, op: BinaryOp::Add, left: start, right: Const(U64(7)) }, Binary { dest: address, op: BinaryOp::Sub, left: Var(end), right: Var(cursor) }, Call { dest: Some(byte), func, args }, Binary { dest: sum, op: BinaryOp::Add, left: Var(high), right: Var(low) }, Move { dest: acc, src: Var(value) }, _, _] =
            body.instructions.as_slice()
        else {
            return None;
        };
        let [view, Var(at)] = args.as_slice() else { return None };
        if !increments(&body.instructions[body.instructions.len() - 2..], &body.terminator, index, test.id)
            || !done.instructions.is_empty()
            || !matches!(&done.terminator,IrTerminator::Return(Some(Var(result))) if result.id==number.id)
            || [number, product, last, address, byte, sum].iter().any(|v| v.ty != IrType::U64)
            || acc.id != number.id
            || previous.id != number.id
            || last.id != end.id
            || cursor.id != index.id
            || address.id != at.id
            || high.id != product.id
            || low.id != byte.id
            || value.id != sum.id
        {
            return None;
        }
        let (base, displacement) = affine(offset, start)?;
        if !invariant(&[view, base, &Var(bound.clone())], body, index) {
            return None;
        }
        Some(Window {
            view,
            base,
            displacement,
            kind: self.prefix_kind(func)?,
            width: 8,
            operation: Operation::LittleEndian { number, done: done.id },
        })
    }

    fn prefix_kind(&self, func: &super::IrCallTarget) -> Option<u64> {
        match func.runtime_helper()? {
            RuntimeHelper::CkbCellLockU8 if self.lock_prefix => Some(2),
            RuntimeHelper::CkbCellTypeU8 if self.type_prefix => Some(3),
            RuntimeHelper::CkbCellDataU8 if self.data_prefix => Some(0),
            _ => None,
        }
    }
}

fn invariant(inputs: &[&IrOperand], body: &IrBlock, index: &IrVar) -> bool {
    inputs.iter().all(|input| match input {
        Var(v) => v.id != index.id && !body.instructions.iter().any(|inst| super::defines_local(inst, v.id)),
        Const(U64(_)) => true,
        _ => false,
    })
}

fn affine<'a>(instructions: &'a [IrInstruction], start: &'a IrOperand) -> Option<(&'a IrOperand, u64)> {
    match (instructions, start) {
        ([], value) => Some((value, 0)),
        (
            [Binary { dest, op: BinaryOp::Add, left: Const(U64(k)), right: base }
            | Binary { dest, op: BinaryOp::Add, left: base, right: Const(U64(k)) }],
            Var(v),
        ) if dest.id == v.id && dest.ty == IrType::U64 => Some((base, *k)),
        _ => None,
    }
}

fn increments(instructions: &[IrInstruction], terminator: &IrTerminator, index: &IrVar, test: BlockId) -> bool {
    matches!(terminator,IrTerminator::Jump(target) if *target==test)
        && matches!(instructions,[Binary{dest,op:BinaryOp::Add,left:Var(i),right:Const(U64(1))},Move{dest:cursor,src:Var(next)}]
        if i.id==index.id && cursor.id==index.id && next.id==dest.id && dest.ty==IrType::U64)
}

fn branches(block: &IrBlock, test: &IrVar, yes: &IrBlock, no: &IrBlock) -> bool {
    matches!(&block.terminator,IrTerminator::Branch{cond:Var(cond),then_block,else_block}
        if cond.id==test.id && *then_block==yes.id && *else_block==no.id)
}

fn returns(block: &IrBlock, value: bool) -> bool {
    block.instructions.is_empty() && matches!(&block.terminator,IrTerminator::Return(Some(Const(IrConst::Bool(v)))) if *v==value)
}
