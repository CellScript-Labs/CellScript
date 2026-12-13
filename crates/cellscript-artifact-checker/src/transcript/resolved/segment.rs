// SPDX-License-Identifier: MIT
//! Explicit, resolved transaction ranges. The application owns the external
//! witness decoder and must bind every interval and the selected domain.
use super::{invalid, molecule, CheckerError, Frame, Source, Stream, SuppliedInputCell, MAX_INPUTS};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexRange {
    pub start: u32,
    pub count: u32,
}

impl IndexRange {
    fn indices(self, length: usize) -> Result<Range<usize>, CheckerError> {
        let end = self.start.checked_add(self.count).ok_or_else(|| invalid("segment count overflow"))? as usize;
        if end > length {
            return Err(invalid("segment extends beyond the selected transaction list"));
        }
        Ok(self.start as usize..end)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub inputs: IndexRange,
    pub outputs: IndexRange,
    pub cell_deps: IndexRange,
    pub header_deps: IndexRange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Column {
    Inputs,
    Outputs,
    CellDeps,
    HeaderDeps,
}

impl Stream<'_> {
    fn count(&mut self, column: Column, selection: IndexRange) -> Result<(), CheckerError> {
        self.update(Source::Count { column }, Frame::None, &selection.count.to_le_bytes())
    }

    pub(super) fn segment(
        &mut self,
        raw: &[u8],
        supplied: &[SuppliedInputCell<'_>],
        group: &[usize],
        segment: Segment,
    ) -> Result<(), CheckerError> {
        // resolve_inputs already validated the entire RawTransaction,
        // including each Cell, every dependency and output/data cardinality.
        // Recover the original packed slices to preserve every wire byte.
        let fields = molecule::fields(raw, 6)?;
        let deps = molecule::fixed(fields[1], 37, molecule::MAX_DEPS)?;
        let headers = molecule::fixed(fields[2], 32, molecule::MAX_DEPS)?;
        let inputs = molecule::fixed(fields[3], 44, MAX_INPUTS)?;
        let outputs = molecule::dynamic(fields[4], MAX_INPUTS)?;
        let data = molecule::dynamic(fields[5], MAX_INPUTS)?;
        let input_range = segment.inputs.indices(supplied.len())?;
        let output_range = segment.outputs.indices(outputs.len())?;
        let dep_range = segment.cell_deps.indices(deps.len() / 37)?;
        let header_range = segment.header_deps.indices(headers.len() / 32)?;
        if !group.iter().all(|i| input_range.contains(i)) {
            return Err(invalid("segment must cover the complete selected Lock group"));
        }
        self.count(Column::Inputs, segment.inputs)?;
        for index in input_range {
            self.update(Source::Input { index }, Frame::None, &inputs[44 * index..44 * (index + 1)])?;
            self.update(Source::ResolvedCell { index }, Frame::None, supplied[index].output)?;
            self.update(Source::InputData { index }, Frame::U32Le, supplied[index].data)?;
        }
        self.count(Column::Outputs, segment.outputs)?;
        for index in output_range {
            self.update(Source::Output { index }, Frame::None, outputs[index])?;
            self.update(Source::OutputData { index }, Frame::U32Le, molecule::fixed(data[index], 1, super::MAX_BYTES)?)?;
        }
        self.count(Column::CellDeps, segment.cell_deps)?;
        for index in dep_range {
            self.update(Source::CellDep { index }, Frame::None, &deps[37 * index..37 * (index + 1)])?;
        }
        self.count(Column::HeaderDeps, segment.header_deps)?;
        for index in header_range {
            self.update(Source::HeaderDep { index }, Frame::None, &headers[32 * index..32 * (index + 1)])?;
        }
        Ok(())
    }
}

/// Two independently resolved views. A successful comparison permits
/// review of a retained external signature, never automatic acceptance.
#[derive(Debug, Serialize)]
pub struct SegmentExtension {
    pub prior: super::Review,
    pub extended: super::Review,
}

/// Check the exact append-only construction: retain every old input, output,
/// datum and witness in place (even items omitted from this message), keep
/// dependencies fixed and append new inputs, outputs and witnesses. Layout,
/// chain, deployment, signer policy and actual signatures remain caller checks.
pub fn review_segment_extension(
    prior: &[u8],
    prior_cells: &[SuppliedInputCell<'_>],
    extended: &[u8],
    extended_cells: &[SuppliedInputCell<'_>],
    lock_hash: [u8; 32],
    profile: super::Profile,
) -> Result<SegmentExtension, CheckerError> {
    if !matches!(profile, super::Profile::ResolvedSegment { .. }) {
        return Err(invalid("only a resolved segment permits this extension"));
    }
    let old = super::review(prior, prior_cells, lock_hash, profile.clone())?;
    let new = super::review(extended, extended_cells, lock_hash, profile)?;
    if old.coverage.group_inputs != new.coverage.group_inputs
        || !new.coverage.inputs.starts_with(&old.coverage.inputs)
        || old.coverage.updates != new.coverage.updates
        || old.digest != new.digest
    {
        return Err(invalid("extension changes prior observations, Lock group or message"));
    }
    let before = molecule::fields(prior, 2)?;
    let after = molecule::fields(extended, 2)?;
    let raw = molecule::fields(before[0], 6)?;
    let next = molecule::fields(after[0], 6)?;
    if raw[..3] != next[..3]
        || prior_cells.len() >= extended_cells.len()
        || !molecule::fixed(next[3], 44, MAX_INPUTS)?.starts_with(molecule::fixed(raw[3], 44, MAX_INPUTS)?)
    {
        return Err(invalid("extension changes transaction version, dependencies or input prefix"));
    }
    for (left, right) in [(raw[4], next[4]), (raw[5], next[5]), (before[1], after[1])] {
        let prefix = molecule::dynamic(left, MAX_INPUTS)?;
        let all = molecule::dynamic(right, MAX_INPUTS)?;
        if prefix.len() >= all.len() || !all.starts_with(&prefix) {
            return Err(invalid("expected an exact extension of outputs, output data and witnesses"));
        }
    }
    Ok(SegmentExtension { prior: old, extended: new })
}
