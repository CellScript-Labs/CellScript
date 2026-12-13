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
    /// Rebuild the maximal import on an isolated candidate. The verification
    /// hooks must be repeatable. No signer or final verifier is invoked.
    pub fn preview_extension(&self, previous: &Self) -> Result<ExtensionPlan> {
        self.check_extension_context(previous)?;
        let mut trial = Session::with_inputs(self.authority, self.preparation, self.unsigned, self.cells, self.writers.clone())?;
        previous.authority.authorize(previous.preparation, previous.unsigned, previous.writers())?;
        let mut writers = self
            .writers
            .iter()
            .enumerate()
            .map(|(i, writer)| WriterReview {
                writer: i,
                owner: writer.owner,
                verifier: writer.verifier,
                seal: writer.seal.clone(),
                predecessors: self.dependencies[i].clone(),
                status: if previous.writer(i).is_none() { ApprovalStatus::NewWriter } else { ApprovalStatus::Unsigned },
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
        let i = old.request.writer;
        let writer = &self.writers[i];
        if matches!(writer.transcript, SigningPlan::Lock { profile: Profile::ResolvedSegment { .. }, .. }) {
            return Ok(ApprovalStatus::SegmentReviewRequired);
        }
        if writer.seal != previous.writers[i].seal {
            return Ok(ApprovalStatus::SealChanged);
        }
        if writer != &previous.writers[i] {
            return Ok(ApprovalStatus::WriterChanged);
        }
        if self.dependencies[i] != previous.dependencies[i] {
            return Ok(ApprovalStatus::PredecessorsChanged);
        }
        if self.dependencies[i].iter().any(|&j| self.response(j).is_none()) {
            return Ok(ApprovalStatus::WaitingForPredecessors);
        }
        let request = self.request(i, self.candidate())?;
        if request.predecessors != old.request.predecessors {
            return Ok(ApprovalStatus::PredecessorsChanged);
        }
        if request.transcript != old.request.transcript || request.descriptor != old.request.descriptor {
            return Ok(ApprovalStatus::CoverageChanged);
        }
        if request.message != old.request.message {
            return Ok(ApprovalStatus::MessageChanged);
        }
        self.submit(Response { request, seal: old.seal.clone() })?;
        Ok(ApprovalStatus::Eligible)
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
        for &i in &selected {
            ensure!(plan.writers.get(i).is_some_and(|w| w.status == ApprovalStatus::Eligible), "writer {i} requires a fresh approval");
            ensure!(self.dependencies[i].is_subset(&selected), "writer {i} missing approved predecessor");
        }
        for old in previous.responses().iter().filter(|old| selected.contains(&old.request.writer)) {
            ensure!(self.try_import(previous, old)? == ApprovalStatus::Eligible, "approved response changed during import");
        }
        Ok(self)
    }
}
