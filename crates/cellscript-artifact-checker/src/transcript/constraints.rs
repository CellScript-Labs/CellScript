// SPDX-License-Identifier: MIT
//! Recover a bounded subset of call arguments from typed operations. Only
//! track vectors created in this block. Discard a vector at the first
//! escape or unrecognized use, including passing it through a helper.
use super::{invalid, CheckerError, Span, MAX_LOCAL_BYTES, MAX_SPANS};
use crate::{
    TypedSemanticConstant as Constant, TypedSemanticOperand as Operand, TypedSemanticOperation as Operation,
    TypedSemanticOperationDetail as Detail,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ByteConstraint {
    Dynamic,
    Literal { bytes: Vec<u8> },
    Width { length: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Coordinate {
    Dynamic,
    Literal { value: u32 },
    PackedU32Le { offset: u32, subtract: u32, add: u32 },
    OutOfRange,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ColumnConstraint {
    Dynamic,
    Ordered { values: Vec<Coordinate> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Constraints {
    pub offsets: ColumnConstraint,
    pub lengths: ColumnConstraint,
    pub prefix: ByteConstraint,
    pub suffix: ByteConstraint,
    pub personalization: ByteConstraint,
}

impl ByteConstraint {
    fn accepts(&self, input: &[u8]) -> bool {
        match self {
            Self::Dynamic => true,
            Self::Literal { bytes } => bytes == input,
            Self::Width { length } => *length as usize == input.len(),
        }
    }
}

impl Coordinate {
    fn accepts(self, input: u32, packed: &[u8]) -> bool {
        match self {
            Self::Dynamic => true,
            Self::Literal { value } => input == value,
            Self::OutOfRange => false,
            Self::PackedU32Le { offset, subtract, add } => {
                packed
                    .get(offset as usize..)
                    .and_then(|b| b.first_chunk::<4>())
                    .and_then(|n| u32::from_le_bytes(*n).checked_sub(subtract))
                    .and_then(|n| n.checked_add(add))
                    == Some(input)
            }
        }
    }
}

impl ColumnConstraint {
    fn admits_count(&self, count: usize) -> bool {
        match self {
            Self::Dynamic => true,
            Self::Ordered { values } => values.len() == count && !values.contains(&Coordinate::OutOfRange),
        }
    }

    fn accepts(&self, input: impl ExactSizeIterator<Item = u32>, packed: &[u8]) -> bool {
        match self {
            Self::Dynamic => true,
            Self::Ordered { values } => {
                values.len() == input.len() && values.iter().zip(input).all(|(rule, n)| rule.accepts(n, packed))
            }
        }
    }
}

impl Constraints {
    pub(super) fn check_shape(&self, personalization: &[u8], prefix: &[u8], suffix: &[u8], count: usize) -> Result<(), CheckerError> {
        if !self.personalization.accepts(personalization)
            || !self.prefix.accepts(prefix)
            || !self.suffix.accepts(suffix)
            || !self.offsets.admits_count(count)
            || !self.lengths.admits_count(count)
        {
            return Err(invalid("signing argument shape differs from the typed hash operation"));
        }
        Ok(())
    }

    pub(super) fn check_spans<'a>(
        &self,
        spans: impl ExactSizeIterator<Item = &'a Span> + Clone,
        packed: &[u8],
    ) -> Result<(), CheckerError> {
        if !self.offsets.accepts(spans.clone().map(|s| s.offset), packed) || !self.lengths.accepts(spans.map(|s| s.length), packed) {
            return Err(invalid("resolved transcript arguments differ from the typed hash operation"));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Vector {
    bytes: Vec<u8>,
    width: usize,
    words: Vec<Coordinate>,
}

impl Vector {
    fn append(&mut self, op: &str, target: &Operand, part: &Operand, coordinate: Coordinate) -> Option<()> {
        match (op, target.ty.as_str()) {
            ("collection-push", "Vec<u64>") if self.words.len() < MAX_SPANS => self.words.push(coordinate),
            ("collection-push", "Vec<u8>") if self.width < MAX_LOCAL_BYTES => {
                self.width += 1;
                if let Some(Constant::U8(n)) = &part.constant {
                    self.bytes.push(n.parse().ok()?);
                }
            }
            ("collection-extend", "Vec<u8>") => {
                let width: usize = part.ty.strip_prefix("[u8;")?.strip_suffix(']')?.trim().parse().ok()?;
                self.width = self.width.checked_add(width)?;
                if self.width > MAX_LOCAL_BYTES {
                    return None;
                }
                if let Some(Constant::Array(bytes)) = &part.constant {
                    if bytes.len() != width {
                        return None;
                    }
                    for byte in bytes {
                        let Constant::U8(n) = byte else { return None };
                        self.bytes.push(n.parse().ok()?);
                    }
                }
            }
            _ => return None,
        }
        Some(())
    }
}

#[derive(Default)]
pub(super) struct Block {
    vectors: BTreeMap<u32, Vector>,
    words: BTreeMap<u32, Coordinate>,
}

fn literal(value: &Operand) -> Option<u64> {
    let Constant::U64(n) = value.constant.as_ref()? else { return None };
    n.parse().ok()
}

impl Block {
    fn coordinate(&self, operand: &Operand) -> Coordinate {
        if let Some(n) = literal(operand) {
            return u32::try_from(n).map_or(Coordinate::OutOfRange, |value| Coordinate::Literal { value });
        }
        operand.local.and_then(|id| self.words.get(&id)).copied().unwrap_or(Coordinate::Dynamic)
    }

    fn packed_coordinate(&self, op: &Operation) -> Option<Coordinate> {
        match (op.opcode.as_str(), op.operands.as_slice(), &op.detail) {
            ("call", [at], _) => {
                let call = op.call.as_ref()?;
                if call.target != "__ckb_transaction_u32_le" || call.contract != "versioned-runtime-helper" {
                    return None;
                }
                Some(Coordinate::PackedU32Le { offset: literal(at)?.try_into().ok()?, subtract: 0, add: 0 })
            }
            ("binary", [lhs, rhs], Detail::BinaryOperator { operator }) if operator == "sub" => {
                let Coordinate::PackedU32Le { offset, subtract, add: 0 } = self.coordinate(lhs) else { return None };
                Some(Coordinate::PackedU32Le { offset, subtract: subtract.checked_add(literal(rhs)?.try_into().ok()?)?, add: 0 })
            }
            // Retain the intermediate subtraction. Cancelling it with the
            // later addition could turn a failed read into a valid offset.
            ("binary", [lhs, rhs], Detail::BinaryOperator { operator }) if operator == "add" => {
                let Coordinate::PackedU32Le { offset, subtract, add } = self.coordinate(lhs) else { return None };
                Some(Coordinate::PackedU32Le { offset, subtract, add: add.checked_add(literal(rhs)?.try_into().ok()?)? })
            }
            _ => None,
        }
    }

    pub(super) fn observe(&mut self, op: &Operation) {
        let word = self.packed_coordinate(op);
        for id in &op.destinations {
            self.vectors.remove(id);
            self.words.remove(id);
        }
        match (op.opcode.as_str(), op.destinations.as_slice(), op.operands.as_slice()) {
            ("collection-new", [id], _) => {
                self.vectors.insert(*id, Vector::default());
            }
            ("collection-push" | "collection-extend", [], [target, part]) => {
                let coordinate = self.coordinate(part);
                if let Some(id) = target.local
                    && self.vectors.get_mut(&id).is_some_and(|v| v.append(&op.opcode, target, part, coordinate).is_none())
                {
                    self.vectors.remove(&id);
                }
            }
            _ => {
                for operand in &op.operands {
                    if let Some(id) = operand.local {
                        self.vectors.remove(&id);
                    }
                }
            }
        }
        if let ([id], Some(word)) = (op.destinations.as_slice(), word) {
            self.words.insert(*id, word);
        }
    }

    pub(super) fn constraints(&self, ids: [u32; 5], fixed: bool) -> Constraints {
        let column = |id| match self.vectors.get(&id) {
            None => ColumnConstraint::Dynamic,
            Some(v) => ColumnConstraint::Ordered { values: v.words.clone() },
        };
        let bytes = |id| match self.vectors.get(&id) {
            None => ByteConstraint::Dynamic,
            Some(v) if v.bytes.len() == v.width => ByteConstraint::Literal { bytes: v.bytes.clone() },
            Some(v) => ByteConstraint::Width { length: v.width as u32 },
        };
        Constraints {
            offsets: column(ids[0]),
            lengths: column(ids[1]),
            prefix: bytes(ids[2]),
            suffix: bytes(ids[3]),
            personalization: if fixed { ByteConstraint::Literal { bytes: b"ckb-default-hash".to_vec() } } else { bytes(ids[4]) },
        }
    }
}
