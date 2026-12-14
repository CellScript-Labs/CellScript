// SPDX-License-Identifier: MIT
//! Apply responses from independent signers without exposing a partial edit.
use super::{Authority, Request, Response, Session};
use anyhow::{ensure, Result};
use ckb_types::core::TransactionView;
use std::collections::BTreeSet;

impl<A: Authority> Session<'_, A> {
    /// Accept any nonempty subset of the current ready set, in delivery
    /// order. Newly unlocked requests belong to a subsequent submission.
    /// An error leaves this session and its checkpoint unchanged. External
    /// actions taken by an application callback cannot be rolled back.
    pub fn submit_parallel(&mut self, responses: Vec<Response>) -> Result<()> {
        let ready = self.ready()?;
        *self = self.stage_parallel(&ready, responses, |_| Ok(()))?;
        Ok(())
    }

    pub(super) fn stage_parallel(
        &self,
        ready: &[Request],
        responses: Vec<Response>,
        check_candidate: impl Fn(&TransactionView) -> Result<()>,
    ) -> Result<Self> {
        ensure!(!responses.is_empty() && responses.len() <= ready.len(), "invalid parallel signing response count");
        let mut seen = BTreeSet::new();
        for response in &responses {
            let i = response.request.writer;
            ensure!(seen.insert(i), "duplicate parallel signing writer {i}");
            ensure!(ready.contains(&response.request), "stale or unavailable parallel signing request for writer {i}");
            self.writers[i].seal.check_length(&response.seal)?;
        }

        // Preserve the route identity and the predecessor commitments of
        // resumed writers. A fresh Session would discard that context.
        let mut staged = Self {
            authority: self.authority,
            preparation: self.preparation,
            unsigned: self.unsigned,
            cells: self.cells,
            writers: self.writers.clone(),
            steps: self.steps.clone(),
            id: self.id.clone(),
            proof_session: self.proof_session.clone(),
            candidate: self.candidate.clone(),
            accepted: self.accepted.clone(),
        };
        for response in responses {
            // The ordinary writer re-materializes the transaction in original
            // coordinates and re-verifies earlier approvals on every edit.
            staged.submit(response)?;
            check_candidate(staged.candidate())?;
        }
        Ok(staged)
    }
}
