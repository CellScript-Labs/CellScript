// SPDX-License-Identifier: MIT
//! Resolve a Lock writer from the exact input observations and derive the
//! dependencies of its ordered updates. A review never authenticates a signer.
use super::{coverage, overlaps, MessageBounds, Writer};
use crate::protocol_bundle::{ProtocolBundleLiveCellObservation, ProtocolBundleReadyToSignEvidence};
use anyhow::{ensure, Context, Result};
use cellscript_artifact_checker::transcript::resolved::{self, Coverage, Profile, Review, Source};
use ckb_types::{core::TransactionView, prelude::*};
use std::{collections::BTreeSet, ops::Range};

pub(super) fn resolve(
    tx: &TransactionView,
    preparation: &ProtocolBundleReadyToSignEvidence,
    cells: &[ProtocolBundleLiveCellObservation],
    lock_hash: [u8; 32],
    profile: &Profile,
) -> Result<Review> {
    coverage::checked_message(tx, &preparation.signing_inputs, cells, |packed, inputs| {
        Ok(resolved::review(packed, inputs, lock_hash, profile.clone())?)
    })
}

pub(super) fn dependencies(
    tx: &TransactionView,
    writer: &Writer,
    writers: &[Writer],
    positions: &[Range<usize>],
    coverage: &Coverage,
    reads: &mut BTreeSet<usize>,
) -> Result<()> {
    let seal = &writer.seal;
    ensure!(coverage.group_inputs.first() == Some(&(seal.slot as usize)), "seal must belong to the first input of this Lock group");
    if matches!(coverage.profile, Profile::SecpSighash {}) {
        ensure!(seal.offset == 0 && seal.placeholder == 65 && !seal.can_resize(), "secp256k1 requires one fixed 65-byte seal");
    }
    let packed = tx.data();
    let witnesses = packed.as_reader().witnesses();
    for update in &coverage.updates {
        match &update.source {
            Source::GroupWitness { slot } | Source::Extra { slot } => {
                reads.extend(writers.iter().enumerate().filter_map(|(i, w)| (w.seal.slot as usize == *slot).then_some(i)));
            }
            Source::WitnessRange { range } => {
                // Offsets are relative to the current witness. Resizing a lock
                // can change its table header, its extent and later fields.
                // A size change in an earlier slot cannot move this selector.
                let raw = witnesses.get(range.slot as usize).context("missing selected witness")?.raw_data();
                let extent = MessageBounds::witness(range.slot as usize, raw.len(), writers)?;
                let limit = range.offset.checked_add(range.length).context("witness range overflow")?;
                ensure!(limit as usize <= extent.minimum, "selected range exceeds minimum final witness size");
                let base = raw.as_ptr() as usize - packed.as_slice().as_ptr() as usize;
                let start = base.checked_add(range.offset as usize).context("witness range overflow")?;
                let end = start.checked_add(range.length as usize).context("witness range overflow")?;
                for (i, w) in writers.iter().enumerate() {
                    if w.seal.slot != range.slot {
                        continue;
                    }
                    // All resizers in this slot must finish first. A fixed
                    // seal can move into the range after earlier replacements.
                    if w.seal.can_resize() || overlaps(&(start..end), &fixed_positions(&positions[i], w, writers)?) {
                        reads.insert(i);
                    }
                }
            }
            // GroupHead zeros the complete fixed seal. The two typed fields
            // are reselected after each edit and exclude the table header.
            Source::GroupHead { .. }
            | Source::InputType { .. }
            | Source::OutputType { .. }
            | Source::TransactionHash {}
            | Source::RawWithoutCellDeps {}
            | Source::LockArgs { .. }
            | Source::Count { .. }
            | Source::Input { .. }
            | Source::Output { .. }
            | Source::OutputData { .. }
            | Source::CellDep { .. }
            | Source::HeaderDep { .. }
            | Source::ResolvedCell { .. }
            | Source::InputData { .. } => {}
        }
    }
    Ok(())
}

fn fixed_positions(original: &Range<usize>, writer: &Writer, writers: &[Writer]) -> Result<Range<usize>> {
    let mut start = original.start;
    let mut end = original.end;
    for seal in writers.iter().map(|w| &w.seal) {
        if seal.slot == writer.seal.slot && seal.offset < writer.seal.offset && seal.can_resize() {
            let shifted = |n: usize, width: u32| {
                n.checked_sub(seal.placeholder as usize)
                    .and_then(|v| v.checked_add(width as usize))
                    .context("witness range displacement overflow")
            };
            start = shifted(start, seal.minimum)?;
            end = shifted(end, seal.maximum)?;
        }
    }
    Ok(start..end)
}
