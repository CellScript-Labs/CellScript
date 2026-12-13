// SPDX-License-Identifier: MIT
//! Append signed transaction segments without treating a matching digest as
//! permission to reuse a signature. The prefix stays byte-exact after import.
use super::{coverage, Authority, Response, Session, SigningPlan};
use anyhow::{ensure, Result};
use cellscript_artifact_checker::transcript::resolved::{review_segment_extension, Profile};
use ckb_types::prelude::*;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RetainedSegment {
    pub writer: usize,
    pub prior_descriptor: String,
    pub next_descriptor: String,
    pub digest: [u8; 32],
}

/// A local decision aid. Neither the preview nor its serialization grants
/// permission. The application reviews the concrete preparations and rights.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SegmentExtensionPlan {
    pub prior_session: String,
    pub next_session: String,
    pub retained: Vec<RetainedSegment>,
    /// Includes blocked successors, not just the first signing wave.
    pub needs_approval: Vec<usize>,
}

impl<A: Authority> Session<'_, A> {
    pub(super) fn check_extension_context(&self, previous: &Self) -> Result<()> {
        ensure!(self.accepted.is_empty(), "extension requires a fresh preparation");
        ensure!(
            self.preparation.network_genesis_hash == previous.preparation.network_genesis_hash
                && self.preparation.network_chain_id == previous.preparation.network_chain_id
                && self.preparation.artifact_assurance == previous.preparation.artifact_assurance,
            "extension changed network or artifact assurance"
        );
        Ok(())
    }

    /// Validate a complete signed prefix without dispatching any new signer.
    /// Both authorities must support repeated validation without side effects.
    pub fn preview_segment_extension(&self, previous: &Self) -> Result<SegmentExtensionPlan> {
        ensure!(self.accepted.is_empty(), "extension requires a fresh preparation");
        let mut trial = Session::with_inputs(self.authority, self.preparation, self.unsigned, self.cells, self.writers.clone())?;
        trial.stage_segments(previous)
    }

    /// Recompute the preview, then ask for explicit permission to keep the
    /// entire prefix. A refusal discards the staged copy. The caller can
    /// retain the previous session and request fresh signatures separately.
    pub fn extend_segments_from(
        mut self,
        previous: &Self,
        permit: impl FnOnce(&Self, &Self, &SegmentExtensionPlan) -> Result<bool>,
    ) -> Result<Self> {
        let plan = self.stage_segments(previous)?;
        ensure!(permit(previous, &self, &plan)?, "segment extension not authorized");
        Ok(self)
    }

    fn stage_segments(&mut self, previous: &Self) -> Result<SegmentExtensionPlan> {
        self.check_extension_context(previous)?;
        let prior_count = previous.writers.len();
        let slots = previous.unsigned.witnesses().len();
        ensure!(previous.responses().len() == prior_count, "incomplete signed prefix");
        ensure!(
            self.writers.starts_with(&previous.writers)
                && self.writers.len() > prior_count
                && self.writers[prior_count..].iter().all(|w| w.seal.slot as usize >= slots),
            "segment extension changed prior authority or added a writer inside the prefix"
        );
        previous.authority.authorize(previous.preparation, previous.unsigned, previous.writers())?;
        let mut retained = Vec::with_capacity(prior_count);
        // Replay in acceptance order so every predecessor is present when a
        // request is rebuilt. Never use a saved descriptor as the new request.
        for old in previous.responses() {
            let writer = old.request.writer;
            ensure!(
                matches!(self.writers[writer].transcript, SigningPlan::Lock { profile: Profile::ResolvedSegment { .. }, .. }),
                "prior writer does not use a resolved segment"
            );
            previous.recheck(previous.candidate(), old)?;
            let request = self.request(writer, self.candidate())?;
            ensure!(
                request.message == old.request.message && request.predecessors == old.request.predecessors,
                "segment message or predecessors changed"
            );
            retained.push(RetainedSegment {
                writer,
                prior_descriptor: old.request.descriptor.clone(),
                next_descriptor: request.descriptor.clone(),
                digest: request.message.digest()?,
            });
            self.submit(Response { request, seal: old.seal.clone() })?;
        }

        // Compare the signed bytes, including all unselected fields and old
        // seals. No outstanding writer can edit any of these witness slots.
        let before = previous.candidate().data();
        let after = self.candidate().data();
        let prior_inputs = coverage::observations(previous.cells)?;
        let inputs = coverage::observations(self.cells)?;
        for entry in &retained {
            let SigningPlan::Lock { lock_hash, profile } = &self.writers[entry.writer].transcript else { unreachable!() };
            let checked =
                review_segment_extension(before.as_slice(), &prior_inputs, after.as_slice(), &inputs, *lock_hash, profile.clone())?;
            ensure!(
                checked.prior.descriptor == entry.prior_descriptor
                    && checked.extended.descriptor == entry.next_descriptor
                    && checked.extended.digest == entry.digest,
                "segment extension disagrees with signing requests"
            );
        }
        Ok(SegmentExtensionPlan {
            prior_session: previous.id.clone(),
            next_session: self.id.clone(),
            retained,
            needs_approval: (prior_count..self.writers.len()).collect(),
        })
    }
}
