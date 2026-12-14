// SPDX-License-Identifier: MIT
//! Admission and wallet review of a complete writer graph. Bounds refer to
//! ordered message bytes, including length words, before any digest.
use super::{coverage, Authority, Progress, Read, SealPlacement, Session, SigningTranscript, Transcript, Writer, SESSION_PROFILE};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MessageBounds {
    pub minimum: usize,
    pub maximum: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SigningStep {
    pub predecessors: BTreeSet<usize>,
    /// Earliest round with all predecessors available. No barrier between rounds.
    pub wave: usize,
    pub input_bytes: MessageBounds,
}

/// The same writer index applies to all lists. This is a review of
/// local authority state, never an input for importing approvals.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SigningSchedule<'a> {
    pub profile: &'static str,
    pub progress: Progress,
    pub writers: &'a [Writer],
    pub steps: &'a [SigningStep],
    /// Positions in the exact packed candidate committed by progress.
    pub placements: Vec<SealPlacement>,
}

impl MessageBounds {
    fn fixed(size: usize) -> Self {
        Self { minimum: size, maximum: size }
    }

    fn add(self, other: Self) -> Result<Self> {
        Ok(Self {
            minimum: self.minimum.checked_add(other.minimum).context("minimum signing size overflow")?,
            maximum: self.maximum.checked_add(other.maximum).context("maximum signing size overflow")?,
        })
    }

    // WitnessArgs edits replace only nonoverlapping, present lock payloads.
    // All header widths are invariant. Raw reservations are fixed width.
    pub(super) fn witness(slot: usize, initial: usize, writers: &[Writer]) -> Result<Self> {
        let mut untouched = initial;
        let mut seals = Self::fixed(0);
        for seal in writers.iter().map(|w| &w.seal).filter(|s| s.slot as usize == slot) {
            untouched = untouched.checked_sub(seal.placeholder as usize).context("invalid witness reservations")?;
            seals = seals.add(Self { minimum: seal.minimum as usize, maximum: seal.maximum as usize })?;
        }
        seals.add(Self::fixed(untouched))
    }

    pub(super) fn packed(plan: &Transcript, initial: &SigningTranscript, writers: &[Writer]) -> Result<Self> {
        let mut minimum = Vec::with_capacity(plan.reads.len());
        let mut maximum = Vec::with_capacity(plan.reads.len());
        for (read, part) in plan.reads.iter().zip(&initial.parts) {
            let width = match read {
                Read::Packed { .. } => Self::fixed(part.span.length as usize),
                Read::Witness { slot, .. } => Self::witness(*slot as usize, part.span.length as usize, writers)?,
                Read::Seal { writer, .. } => {
                    let seal = &writers[*writer].seal;
                    Self { minimum: seal.minimum as usize, maximum: seal.maximum as usize }
                }
            };
            minimum.push(width.minimum.try_into()?);
            maximum.push(width.maximum.try_into()?);
        }
        Ok(Self { minimum: initial.projected_input_bytes(&minimum)?, maximum: initial.projected_input_bytes(&maximum)? })
    }

    pub(super) fn lock(coverage: &coverage::Coverage, writers: &[Writer]) -> Result<Self> {
        use coverage::{Frame, Source};
        let mut total = Self::fixed(0);
        for update in &coverage.updates {
            let frame = match update.frame {
                Frame::None => 0,
                Frame::U32Le => 4,
                Frame::U64Le => 8,
            };
            let width = match &update.source {
                Source::Extra { slot } | Source::GroupWitness { slot } => Self::witness(*slot, update.bytes, writers)?,
                // All other updates have fixed extent, including selected
                // subranges and normalized or reselected WitnessArgs fields.
                _ => Self::fixed(update.bytes),
            };
            total = total.add(Self::fixed(frame))?.add(width)?;
        }
        Ok(total)
    }

    pub(super) fn check(self, size: usize) -> Result<()> {
        ensure!((self.minimum..=self.maximum).contains(&size), "request outside admitted signing size");
        Ok(())
    }
}

pub(super) fn order(mut steps: Vec<SigningStep>) -> Result<Vec<SigningStep>> {
    let mut done = BTreeSet::new();
    while done.len() < steps.len() {
        let next = (0..steps.len())
            .find(|i| !done.contains(i) && steps[*i].predecessors.is_subset(&done))
            .context("cyclic signing dependency or self-coverage")?;
        let wave = steps[next].predecessors.iter().map(|&i| steps[i].wave + 1).max().unwrap_or(0);
        steps[next].wave = wave;
        done.insert(next);
    }
    Ok(steps)
}

impl<A: Authority> Session<'_, A> {
    pub fn schedule(&self) -> Result<SigningSchedule<'_>> {
        self.schedule_for(self.progress()?)
    }

    pub(super) fn schedule_for(&self, progress: Progress) -> Result<SigningSchedule<'_>> {
        let visible = progress.writers.len();
        let placements = self.reconcile(visible)?;
        Ok(SigningSchedule {
            profile: SESSION_PROFILE,
            progress,
            writers: &self.writers[..visible],
            steps: &self.steps[..visible],
            placements,
        })
    }
}
