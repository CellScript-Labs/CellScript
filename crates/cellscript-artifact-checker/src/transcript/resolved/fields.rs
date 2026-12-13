// SPDX-License-Identifier: MIT
//! Ordered projections. The raw projection replaces only the CellDepVec,
//! retaining the version and the other four vectors in canonical wire form.
use super::{invalid, molecule, CheckerError, Frame, Source, Stream, WitnessRange, MAX_BYTES, MAX_INPUTS};
use crate::transcript::MAX_SPANS;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Field {
    RawWithoutCellDeps {},
    Output {
        index: u32,
    },
    /// Includes the canonical u32 byte count.
    OutputData {
        index: u32,
    },
    /// Relative to the payload of the selected group's Script args.
    LockArgs {
        offset: u32,
        length: u32,
    },
    WitnessRange {
        range: WitnessRange,
    },
}

fn select(bytes: &[u8], offset: u32, length: u32) -> Result<&[u8], CheckerError> {
    let end = offset.checked_add(length).ok_or_else(|| invalid("field offset overflow"))?;
    bytes.get(offset as usize..end as usize).ok_or_else(|| invalid("range outside field"))
}

impl Stream<'_> {
    pub(super) fn fields(
        &mut self,
        raw: &[u8],
        (head, output): (usize, &[u8]),
        witnesses: &[&[u8]],
        omitted: &mut Vec<usize>,
        fields: &[Field],
    ) -> Result<(), CheckerError> {
        if !(1..=MAX_SPANS).contains(&fields.len()) {
            return Err(invalid("invalid ordered field count"));
        }
        // The caller validated every raw field and resolved the Lock by hash.
        let parts = molecule::fields(raw, 6)?;
        let outputs = molecule::dynamic(parts[4], MAX_INPUTS)?;
        let data = molecule::dynamic(parts[5], MAX_INPUTS)?;
        let args = molecule::fixed(molecule::fields(molecule::output_lock(output)?, 3)?[2], 1, 4096)?;
        let mut remaining = MAX_BYTES;
        let mut charge = |bytes: usize| -> Result<(), CheckerError> {
            remaining = remaining.checked_sub(bytes).ok_or_else(|| invalid("ordered field bytes exceed signing budget"))?;
            Ok(())
        };
        for field in fields {
            match *field {
                Field::RawWithoutCellDeps {} => {
                    // Build the table header independently from the guest, using
                    // the lengths of the retained canonical fields. The 16 MiB
                    // transaction cap bounds all offsets and their sum.
                    let empty = 0u32.to_le_bytes();
                    let columns = [parts[0], &empty, parts[2], parts[3], parts[4], parts[5]];
                    let mut header = [0u8; 28];
                    let mut size = header.len();
                    for (word, value) in header[4..].chunks_exact_mut(4).zip(columns) {
                        word.copy_from_slice(&(size as u32).to_le_bytes());
                        size += value.len();
                    }
                    charge(size)?;
                    header[..4].copy_from_slice(&(size as u32).to_le_bytes());
                    let [version, deps, headers, inputs, outputs, data] = columns;
                    self.update_parts(
                        Source::RawWithoutCellDeps {},
                        Frame::None,
                        &[&header, version, deps, headers, inputs, outputs, data],
                    )?;
                }
                Field::Output { index } => {
                    let index = index as usize;
                    let cell = outputs.get(index).ok_or_else(|| invalid("output index out of range"))?;
                    charge(cell.len())?;
                    self.update(Source::Output { index }, Frame::None, cell)?;
                }
                Field::OutputData { index } => {
                    let index = index as usize;
                    let bytes = data.get(index).ok_or_else(|| invalid("output data index out of range"))?;
                    charge(bytes.len())?;
                    self.update(Source::OutputData { index }, Frame::U32Le, &bytes[4..])?;
                }
                Field::LockArgs { offset, length } => {
                    let value = select(args, offset, length)?;
                    charge(value.len())?;
                    self.update(Source::LockArgs { index: head, offset, length }, Frame::None, value)?;
                }
                Field::WitnessRange { range } => {
                    let slot = range.slot as usize;
                    let bytes = witnesses.get(slot).ok_or_else(|| invalid("missing witness for field"))?;
                    let value = select(bytes, range.offset, range.length)?;
                    charge(value.len())?;
                    self.update(Source::WitnessRange { range }, Frame::None, value)?;
                    if !value.is_empty() {
                        omitted.retain(|i| *i != slot);
                    }
                }
            }
        }
        Ok(())
    }
}
