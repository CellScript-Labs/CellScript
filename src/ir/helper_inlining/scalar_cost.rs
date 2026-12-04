//! Compare a native scalar operation with the local-call instructions it replaces.

use super::*;

// The internal RV64 assembler lowers an ordinary call to AUIPC and JALR.
const DIRECT_CALL_WORDS: usize = 2;
const ARGUMENT_REGISTERS: usize = 8;

pub(super) fn fits_call_site(parameters: &[IrParam], body: &InlineBody, forwarded: Option<&[ForwardArgument]>) -> bool {
    if parameters.len() > ARGUMENT_REGISTERS || parameters.iter().any(|param| !register_scalar(&param.ty)) {
        return false;
    }
    let InlineBody::Value { steps, output: InlineOperand::Result(0), borrows } = body else { return false };
    if !borrows.is_empty() {
        return false;
    }
    let [step] = steps.as_slice() else { return false };
    if !register_scalar(&step.ty) {
        return false;
    }

    let words = |operand: &InlineOperand| match operand {
        InlineOperand::Parameter(index) => match forwarded {
            None => Some(1),
            Some(arguments) => match arguments.get(*index)? {
                ForwardArgument::Parameter(_) => Some(1),
                ForwardArgument::Const(value) => immediate_words(value),
            },
        },
        InlineOperand::Const(value) => immediate_words(value),
        InlineOperand::Result(_) | InlineOperand::LexicalBorrow(_) => None,
    };
    let normalization = 2 * usize::from(matches!(step.ty, IrType::U8 | IrType::U16 | IrType::U32 | IrType::I32));
    let site_words = match &step.operation {
        InlineOperation::LoadConst(value) => immediate_words(value),
        InlineOperation::Move(operand) => words(operand),
        InlineOperation::Binary { op, left, right } => binary_words(*op)
            .zip(words(left))
            .zip(words(right))
            .map(|((operation, left), right)| operation + left + right + normalization),
        InlineOperation::Unary { op: UnaryOp::Not, operand } => words(operand).map(|operand| operand + 1),
        InlineOperation::Unary { op: UnaryOp::Neg, operand } => words(operand).map(|operand| operand + 2 + normalization),
        _ => None,
    };

    // Both paths store the result. Count every use after composing the
    // argument mapping, including repeated parameters and rematerialized literals.
    site_words.is_some_and(|words| words <= parameters.len() + DIRECT_CALL_WORDS)
}

fn register_scalar(ty: &IrType) -> bool {
    matches!(ty, IrType::Bool | IrType::U8 | IrType::U16 | IrType::U32 | IrType::I32 | IrType::U64)
}

fn binary_words(op: BinaryOp) -> Option<usize> {
    match op {
        BinaryOp::Add
        | BinaryOp::Sub
        | BinaryOp::Mul
        | BinaryOp::Lt
        | BinaryOp::Gt
        | BinaryOp::And
        | BinaryOp::Or
        | BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor => Some(1),
        BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Le | BinaryOp::Ge => Some(2),
        BinaryOp::Div | BinaryOp::Mod | BinaryOp::Shl | BinaryOp::Shr => None,
    }
}

fn immediate_words(value: &IrConst) -> Option<usize> {
    let value = match value {
        IrConst::Bool(value) => i64::from(*value),
        IrConst::U8(value) => i64::from(*value),
        IrConst::U16(value) => i64::from(*value),
        IrConst::U32(value) => i64::from(*value),
        IrConst::U64(value) => *value as i64,
        _ => return None,
    };
    (-2048..=2047).contains(&value).then_some(1)
}
