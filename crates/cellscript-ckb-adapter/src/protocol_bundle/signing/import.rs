// SPDX-License-Identifier: MIT
//! Review imports from a previously prepared transaction before signer dispatch.
use super::{coverage::Profile, hash_hex, Authority, Response, Seal, Session, SigningPlan};
use anyhow::{ensure, Result};
use ckb_types::prelude::*;
use serde::Serialize;
use std::collections::BTreeSet;

/// The first reason a prior response would need to be collected again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalStatus {
    Eligible,
    NewWriter,
    Unsigned,
    WriterChanged,
    SealChanged,
    SegmentReviewRequired,
    WaitingForPredecessors,
    PredecessorsChanged,
    CoverageChanged,
    MessageChanged,
    ProofPolicyChanged,
    ProofRouteChanged,
}

// Rebuild the request in the destination session before deciding whether
// the old bytes can be proposed. Each coordinator must submit through its
// own validation path, including proof selection where applicable.
pub(super) enum Transfer {
    Renew(ApprovalStatus),
    Retain(Box<Response>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WriterReview {
    pub writer: usize,
    pub owner: [u8; 32],
    pub verifier: [u8; 32],
    pub seal: Seal,
    pub predecessors: BTreeSet<usize>,
    pub status: ApprovalStatus,
}

/// Local proposal for the maximal import. Hashes include the packed witnesses.
/// Neither these fields nor a serialized copy authorize reuse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExtensionPlan {
    pub prior_session: String,
    pub next_session: String,
    pub prior_candidate: String,
    pub next_unsigned: String,
    pub proposed_candidate: String,
    pub writers: Vec<WriterReview>,
    pub removed: Vec<usize>,
}

impl<A: Authority> Session<'_, A> {
    pub(super) fn writer_review(&self, writer: usize, status: ApprovalStatus) -> WriterReview {
        let descriptor = &self.writers[writer];
        WriterReview {
            writer,
            owner: descriptor.owner,
            verifier: descriptor.verifier,
            seal: descriptor.seal.clone(),
            predecessors: self.steps[writer].predecessors.clone(),
            status,
        }
    }

    /// Rebuild the maximal import on an isolated candidate. The verification
    /// hooks must be repeatable. No signer or final verifier is invoked.
    pub fn preview_extension(&self, previous: &Self) -> Result<ExtensionPlan> {
        self.check_extension_context(previous)?;
        let mut trial = Session::with_inputs(self.authority, self.preparation, self.unsigned, self.cells, self.writers.clone())?;
        previous.authority.authorize(previous.preparation, previous.unsigned, previous.writers())?;
        let mut writers = (0..self.writers.len())
            .map(|i| {
                let status = if previous.writer(i).is_none() { ApprovalStatus::NewWriter } else { ApprovalStatus::Unsigned };
                self.writer_review(i, status)
            })
            .collect::<Vec<_>>();
        // Acceptance order is topological for any transferable response.
        // An added or missing predecessor already precludes an exact match.
        for old in previous.responses() {
            previous.recheck(previous.candidate(), old)?;
            let i = old.request.writer;
            if let Some(review) = writers.get_mut(i) {
                review.status = trial.try_import(previous, old)?;
            }
        }
        Ok(ExtensionPlan {
            prior_session: previous.id.clone(),
            next_session: self.id.clone(),
            prior_candidate: hash_hex(previous.candidate().data().as_slice()),
            next_unsigned: hash_hex(self.unsigned.data().as_slice()),
            proposed_candidate: hash_hex(trial.candidate().data().as_slice()),
            writers,
            removed: (self.writers.len()..previous.writers.len()).collect(),
        })
    }

    fn try_import(&mut self, previous: &Self, old: &Response) -> Result<ApprovalStatus> {
        match self.transfer(previous, old)? {
            Transfer::Renew(status) => Ok(status),
            Transfer::Retain(response) => {
                self.submit(*response)?;
                Ok(ApprovalStatus::Eligible)
            }
        }
    }

    pub(super) fn transfer(&self, previous: &Self, old: &Response) -> Result<Transfer> {
        let i = old.request.writer;
        let writer = &self.writers[i];
        if matches!(writer.transcript, SigningPlan::Lock { profile: Profile::ResolvedSegment { .. }, .. }) {
            return Ok(Transfer::Renew(ApprovalStatus::SegmentReviewRequired));
        }
        if writer.seal != previous.writers[i].seal {
            return Ok(Transfer::Renew(ApprovalStatus::SealChanged));
        }
        if writer != &previous.writers[i] {
            return Ok(Transfer::Renew(ApprovalStatus::WriterChanged));
        }
        if self.steps[i].predecessors != previous.steps[i].predecessors {
            return Ok(Transfer::Renew(ApprovalStatus::PredecessorsChanged));
        }
        if self.steps[i].predecessors.iter().any(|&j| self.response(j).is_none()) {
            return Ok(Transfer::Renew(ApprovalStatus::WaitingForPredecessors));
        }
        let request = self.request(i, self.candidate())?;
        if request.predecessors != old.request.predecessors {
            return Ok(Transfer::Renew(ApprovalStatus::PredecessorsChanged));
        }
        if request.transcript != old.request.transcript || request.descriptor != old.request.descriptor {
            return Ok(Transfer::Renew(ApprovalStatus::CoverageChanged));
        }
        if request.message != old.request.message {
            return Ok(Transfer::Renew(ApprovalStatus::MessageChanged));
        }
        Ok(Transfer::Retain(Box::new(Response { request, seal: old.seal.clone() })))
    }

    /// Repeat the reviewed proposal and ask the application for the exact set
    /// of authorized responses. A subset must include every predecessor.
    /// An invalid selection discards the entire import.
    pub fn extend_from(
        mut self,
        previous: &Self,
        reviewed: &ExtensionPlan,
        permit: impl FnOnce(&Self, &Self, &ExtensionPlan) -> Result<BTreeSet<usize>>,
    ) -> Result<Self> {
        let plan = self.preview_extension(previous)?;
        ensure!(plan == *reviewed, "stale signing extension review");
        let selected = permit(previous, &self, &plan)?;
        check_selection(&plan.writers, &selected)?;
        for old in previous.responses().iter().filter(|old| selected.contains(&old.request.writer)) {
            ensure!(self.try_import(previous, old)? == ApprovalStatus::Eligible, "approved response changed during import");
        }
        Ok(self)
    }
}

pub(super) fn check_selection(writers: &[WriterReview], selected: &BTreeSet<usize>) -> Result<()> {
    for &i in selected {
        let writer = writers.get(i).filter(|w| w.status == ApprovalStatus::Eligible);
        let Some(review) = writer else { anyhow::bail!("writer {i} requires a fresh approval") };
        ensure!(review.predecessors.is_subset(selected), "writer {i} missing approved predecessor");
    }
    Ok(())
}
