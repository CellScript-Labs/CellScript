//! Wrapping `u64` arithmetic backs a `checked-runtime` conservation claim
//! only when an enforced comparison proves, on every path into the create,
//! that it did not wrap, or when the value was computed in `u128` and left
//! through a narrowing cast whose bound was checked.
use super::control_flow::{definition, dominates, exclusive_guard};
use super::MetadataU64Source;
use crate::ast::BinaryOp;
use crate::ir::{BlockId, IrBody, IrConst, IrInstruction, IrOperand, IrType, IrVar};
use std::collections::HashMap;

/// A u64 value named by what it holds rather than by the local holding it,
/// so a comparison may name a field read again, or a literal through a local.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Key {
    Const(u64),
    Field(usize, String),
    Sum(Box<Key>, Box<Key>),
    Difference(Box<Key>, Box<Key>),
    Local(usize),
}

impl Key {
    pub(super) fn of_operand(operand: &IrOperand, sources: &HashMap<usize, MetadataU64Source>) -> Key {
        match operand {
            IrOperand::Const(IrConst::U64(value)) => Key::Const(*value),
            IrOperand::Var(var) => sources.get(&var.id).map_or_else(|| Key::Local(var.id), |source| Key::of_source(source, sources)),
            _ => Key::Local(usize::MAX),
        }
    }

    pub(super) fn of_source(source: &MetadataU64Source, sources: &HashMap<usize, MetadataU64Source>) -> Key {
        match source {
            MetadataU64Source::Field(alias) => Key::Field(alias.root_id, alias.field.clone()),
            MetadataU64Source::Const(value) => Key::Const(*value),
            MetadataU64Source::Add(left, right) => {
                Key::Sum(Box::new(Key::of_source(left, sources)), Box::new(Key::of_source(right, sources)))
            }
            MetadataU64Source::Sub(left, right) => {
                Key::Difference(Box::new(Key::of_source(left, sources)), Box::new(Key::of_operand(right, sources)))
            }
        }
    }
}

/// The comparisons that hold on every path into one create block.
pub(super) struct Exactness {
    /// `greater >= lesser` where the create runs.
    bounds: Vec<(Key, Key)>,
    /// `u128` locals proven to fit `u64` where the create runs.
    narrowable: Vec<usize>,
}

/// Whether an unsigned comparison names u64 values on both sides.
fn compares_u64(left: &IrOperand, right: &IrOperand) -> bool {
    fn is_u64(operand: &IrOperand) -> bool {
        match operand {
            IrOperand::Const(IrConst::U64(_)) => true,
            IrOperand::Var(var) => var.ty == IrType::U64,
            _ => false,
        }
    }
    is_u64(left) && is_u64(right)
}

/// A `u128` local that a comparison bounds by a literal, with that literal.
fn narrowing_bound<'a>(left: &'a IrOperand, right: &'a IrOperand) -> Option<(&'a IrVar, u128)> {
    let (var, value) = match (left, right) {
        (IrOperand::Var(var), IrOperand::Const(value)) => (var, value),
        (IrOperand::Const(value), IrOperand::Var(var)) => (var, value),
        _ => return None,
    };
    match value {
        IrConst::U128(limit) if var.ty == IrType::U128 => Some((var, *limit)),
        _ => None,
    }
}

impl Exactness {
    pub(super) fn new(body: &IrBody, use_block: BlockId, sources: &HashMap<usize, MetadataU64Source>) -> Self {
        let blocks = body.blocks.iter().map(|block| (block.id.0, block)).collect::<HashMap<_, _>>();
        let mut bounds = Vec::new();
        let mut narrowable = Vec::new();
        for block in &body.blocks {
            // A check that only some paths into the create passed proves nothing.
            let Some((cond, success)) = exclusive_guard(body, block) else { continue };
            if !dominates(body, &blocks, success.0, use_block.0) {
                continue;
            }
            let Some((defined_in, IrInstruction::Binary { op, left, right, .. })) = definition(body, cond.id) else { continue };
            if defined_in != block.id {
                continue;
            }
            // Both orders of a required unsigned comparison. A strict one
            // implies the inclusive bound.
            if compares_u64(left, right) {
                match op {
                    BinaryOp::Ge | BinaryOp::Gt => bounds.push((Key::of_operand(left, sources), Key::of_operand(right, sources))),
                    BinaryOp::Le | BinaryOp::Lt => bounds.push((Key::of_operand(right, sources), Key::of_operand(left, sources))),
                    _ => {}
                }
            }
            // The cast guard of a `u128` value narrowed to `u64`.
            if let Some((wide, limit)) = narrowing_bound(left, right) {
                let fits = match op {
                    // `wide <= limit` proves the value fits when the limit does.
                    BinaryOp::Le => limit <= u64::MAX as u128,
                    // `wide < 2^64` admits `u64::MAX` itself.
                    BinaryOp::Lt => limit <= 1 << 64,
                    _ => false,
                };
                if fits {
                    narrowable.push(wide.id);
                }
            }
        }
        Self { bounds, narrowable }
    }

    /// `left + right` cannot wrap. `u64` wraps silently, so one of these must
    /// hold where the sum is used: the wrapped sum still bounds each addend;
    /// or an addend fits `u64::MAX - other`, which itself never wraps.
    pub(super) fn add_is_exact(&self, sum: &Key, left: &Key, right: &Key) -> bool {
        self.bounds.iter().any(|(greater, lesser)| {
            greater == sum && (lesser == left || lesser == right)
                || greater == left && Self::is_max_minus(lesser, right)
                || greater == right && Self::is_max_minus(lesser, left)
                || lesser == left && Self::is_max_minus(greater, right)
                || lesser == right && Self::is_max_minus(greater, left)
        })
    }

    fn is_max_minus(value: &Key, other: &Key) -> bool {
        matches!(value, Key::Difference(minuend, subtrahend) if **minuend == Key::Const(u64::MAX) && **subtrahend == *other)
    }

    /// `left - right` cannot wrap, which is `left >= right`.
    pub(super) fn sub_is_exact(&self, left: &Key, right: &Key) -> bool {
        self.bounds.iter().any(|(greater, lesser)| greater == left && lesser == right)
    }

    /// A `u128` value leaves through a cast that fails unless it fits `u64`.
    /// Every leaf was widened from `u64`, so a `u128` difference that wrapped
    /// lies far above `u64::MAX` and the cast would have failed.
    pub(super) fn narrowing_is_guarded(&self, wide: &IrVar) -> bool {
        self.narrowable.contains(&wide.id)
    }
}
