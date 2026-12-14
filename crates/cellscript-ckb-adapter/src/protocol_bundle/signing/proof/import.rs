// SPDX-License-Identifier: MIT
//! A prior decision can constrain a transfer. Only a newly verified proof
//! on the new transaction can select its destination.
use super::{hash_hex, ProofAuthority, ProofSession};
use crate::signing::{
    import::{check_selection, Transfer},
    ApprovalStatus, WriterReview,
};
use anyhow::{ensure, Context, Result};
use ckb_types::prelude::*;
use serde::Serialize;
use std::collections::BTreeSet;

/// A preview of the maximal reusable set. If the first proof needs renewal,
/// only its writer is visible and no branch has been selected. An explicit
/// permit may retain a smaller, dependency-closed subset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProofExtensionPlan {
    pub prior_session: String,
    pub prior_route: usize,
    pub prior_candidate: String,
    pub next_common_session: String,
    pub next_unsigned: String,
    pub selected_session: Option<String>,
    pub proposed_candidate: String,
    pub writers: Vec<WriterReview>,
}

impl<A: ProofAuthority> ProofSession<'_, A> {
    fn same_plans(&self, previous: &Self) -> bool {
        self.routes.iter().map(|s| s.writers()).eq(previous.routes.iter().map(|s| s.writers()))
    }

    /// Reauthorize both contexts and stage the old approvals in acceptance
    /// order. A change to any alternative changes the common authorization.
    /// Signer, verifier and selection hooks must support repeated checks.
    pub fn preview_extension(&self, previous: &Self) -> Result<ProofExtensionPlan> {
        let prior_route = previous.selected.context("extension requires a verified proof")?;
        let destination = self.active();
        let source = previous.active();
        destination.check_extension_context(source)?;
        previous.ready()?;
        let common = self.ready()?;
        let [first] = common.as_slice() else { anyhow::bail!("expected one common proof request") };
        let unsigned_hash = hash_hex(destination.unsigned.data().as_slice());
        let mut plan = ProofExtensionPlan {
            prior_session: source.id.clone(),
            prior_route,
            prior_candidate: hash_hex(source.candidate.data().as_slice()),
            next_common_session: first.session.clone(),
            next_unsigned: unsigned_hash.clone(),
            selected_session: None,
            proposed_candidate: unsigned_hash,
            writers: vec![destination.writer_review(0, ApprovalStatus::ProofPolicyChanged)],
        };
        if !self.same_plans(previous) {
            return Ok(plan);
        }

        let mut trial = Self::new(destination.authority, destination.preparation, destination.unsigned, destination.cells)?;
        ensure!(trial.ready()? == common, "common proof request changed during review");
        for old in source.responses() {
            let i = old.request.writer;
            match trial.active().transfer(source, old)? {
                Transfer::Renew(reason) => {
                    plan.writers[i].status = reason;
                    if i == 0 {
                        return Ok(plan);
                    }
                }
                Transfer::Retain(response) => {
                    // Never install an approval directly on an inner Session.
                    // This verifies the seal and resolves the decision again.
                    trial.submit(*response)?;
                    if i == 0 {
                        if trial.selected != Some(prior_route) {
                            plan.writers[0].status = ApprovalStatus::ProofRouteChanged;
                            return Ok(plan);
                        }
                        let route = trial.active();
                        plan.selected_session = Some(route.id.clone());
                        plan.writers = (0..route.writers.len()).map(|j| route.writer_review(j, ApprovalStatus::Unsigned)).collect();
                    }
                    plan.writers[i].status = ApprovalStatus::Eligible;
                }
            }
        }
        trial.ready()?;
        plan.proposed_candidate = hash_hex(trial.candidate().data().as_slice());
        Ok(plan)
    }

    /// Import only approvals explicitly permitted for the reviewed change.
    /// A stale review, changed decision or failed verification discards all
    /// tentative writes. Returning an empty selection leaves the proof open.
    pub fn extend_from(
        mut self,
        previous: &Self,
        reviewed: &ProofExtensionPlan,
        permit: impl FnOnce(&Self, &Self, &ProofExtensionPlan) -> Result<BTreeSet<usize>>,
    ) -> Result<Self> {
        let plan = self.preview_extension(previous)?;
        ensure!(plan == *reviewed, "stale proof extension review");
        let selected = permit(previous, &self, &plan)?;
        check_selection(&plan.writers, &selected)?;
        previous.ready()?;
        self.ready()?;
        for old in previous.responses().iter().filter(|r| selected.contains(&r.request.writer)) {
            let Transfer::Retain(response) = self.active().transfer(previous.active(), old)? else {
                anyhow::bail!("approved proof response changed during import")
            };
            self.submit(*response)?;
            ensure!(
                self.selected == Some(plan.prior_route) && plan.selected_session.as_ref() == Some(&self.active().id),
                "imported proof changed the selected signing route"
            );
        }
        ensure!(self.responses().len() == selected.len(), "incomplete proof transfer");
        self.ready()?;
        Ok(self)
    }
}
