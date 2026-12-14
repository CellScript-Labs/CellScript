// SPDX-License-Identifier: MIT
//! A verified first seal can select one of a finite set of signing plans.
//! No unselected session or mutable signer list crosses this boundary.
use super::{
    canonical_hash, checkpoint::Record, hash_hex, Authority, Checkpoint, Progress, ProtocolBundleLiveCellObservation,
    ProtocolBundleReadyToSignEvidence, Request, Response, Session, Stage, Writer, WriterStage, MAX_WRITERS,
};
use anyhow::{ensure, Context, Result};
use ckb_types::{core::TransactionView, prelude::*};
use std::collections::BTreeSet;

mod execution;
mod import;
pub use execution::{ProofCall, ProofDeployment, ProofExecution, ProofPreflight, ProofProbe, ProofStage, ProofWalletBinding};
pub use import::ProofExtensionPlan;

const PROOF_DOMAIN: &str = "cellscript-signing-proof-routes-v1";
const ROUTE_DOMAIN: &str = "cellscript-signing-selected-route-v1";
const MAX_ROUTES: usize = 32;

/// Trusted application policy for the same deployment as Authority. Derive
/// all allowed routes in canonical order from authenticated policy inputs.
/// Verify the common proof in Authority::verify. Select from the verified
/// proof and candidate using the protocol's own deterministic rule. Reject
/// ambiguous results and unsupported branches. Recheck the complete on-chain
/// authorization, including any unused placeholders, in verify_final.
pub trait ProofAuthority: Authority {
    fn routes(&self, preparation: &ProtocolBundleReadyToSignEvidence, unsigned: &TransactionView) -> Result<Vec<Vec<Writer>>>;

    fn select(&self, preparation: &ProtocolBundleReadyToSignEvidence, candidate: &TransactionView, proof: &Response) -> Result<usize>;
}

/// Writer zero is common to all alternatives. Before its acceptance the
/// wallet sees only that writer. Later requests commit to the selected
/// route and have an explicit predecessor commitment to the proof.
pub struct ProofSession<'a, A: ProofAuthority> {
    routes: Vec<Session<'a, A>>,
    // Ordered commitments before binding each route to the common proof.
    route_ids: Vec<String>,
    selected: Option<usize>,
}

impl<'a, A: ProofAuthority> ProofSession<'a, A> {
    pub fn new(
        authority: &'a A,
        preparation: &'a ProtocolBundleReadyToSignEvidence,
        unsigned: &'a TransactionView,
        cells: &'a [ProtocolBundleLiveCellObservation],
    ) -> Result<Self> {
        super::validate_prepared_unsigned_transaction(unsigned, preparation)?;
        let plans = authority.routes(preparation, unsigned)?;
        ensure!((2..=MAX_ROUTES).contains(&plans.len()), "invalid number of proof routes");
        let mut routes = Vec::with_capacity(plans.len());
        let mut identities = BTreeSet::new();
        for plan in plans {
            ensure!((2..=MAX_WRITERS).contains(&plan.len()), "proof route requires a subsequent signer");
            let route = Session::with_inputs(authority, preparation, unsigned, cells, plan)?;
            ensure!(
                route.steps[0].predecessors.is_empty() && route.steps.iter().skip(1).all(|step| step.predecessors.contains(&0)),
                "every later signer must depend directly on the common proof"
            );
            ensure!(identities.insert(route.id.clone()), "duplicate proof route");
            routes.push(route);
        }
        let route_ids = routes.iter().map(|route| route.id.clone()).collect::<Vec<_>>();
        let common = canonical_hash(PROOF_DOMAIN, &route_ids)?;
        for route in &mut routes {
            route.proof_session = Some(common.clone());
            route.id = canonical_hash(ROUTE_DOMAIN, &(&common, &route.id))?;
        }
        // Writer equality includes owner, algorithm binding, executable,
        // replay context and storage. Also check the actual resolved request.
        let proof = routes[0].request(0, unsigned)?;
        for route in &routes[1..] {
            ensure!(
                route.writers[0] == routes[0].writers[0]
                    && route.steps[0] == routes[0].steps[0]
                    && route.request(0, unsigned)? == proof,
                "proof identity or resolved coverage differs across routes"
            );
        }
        Ok(Self { routes, route_ids, selected: None })
    }

    fn active(&self) -> &Session<'a, A> {
        // Before selection route zero supplies only the identical first request.
        &self.routes[self.selected.unwrap_or(0)]
    }

    fn check_routes(&self) -> Result<()> {
        let session = self.active();
        let current = session.authority.routes(session.preparation, session.unsigned)?;
        ensure!(
            current.iter().map(Vec::as_slice).eq(self.routes.iter().map(Session::writers)),
            "proof policy or route ordering changed"
        );
        Ok(())
    }

    fn resolve(&self, candidate: &TransactionView, proof: &Response) -> Result<usize> {
        let session = self.active();
        let index = session.authority.select(session.preparation, candidate, proof)?;
        ensure!(index < self.routes.len(), "unknown proof route");
        if let Some(prior) = self.selected {
            ensure!(prior == index, "proof selected a different signing route");
        }
        Ok(index)
    }

    pub fn ready(&self) -> Result<Vec<Request>> {
        self.check_routes()?;
        let session = self.active();
        let requests = session.ready()?;
        if self.selected.is_some() {
            self.resolve(&session.candidate, &session.accepted[0])?;
        } else {
            for alternative in &self.routes[1..] {
                ensure!(alternative.ready()? == requests, "inconsistent proof request");
            }
        }
        Ok(requests)
    }

    /// A fresh session has no selected route. Do not label it with the
    /// identity or signer count of the first alternative.
    pub fn progress(&self) -> Result<Progress> {
        let ready = self.ready()?;
        if self.selected.is_some() {
            return Ok(self.active().progress_for(ready));
        }
        let [first] = ready.as_slice() else { anyhow::bail!("expected one common proof request") };
        Ok(Progress {
            session: first.session.clone(),
            candidate: hash_hex(self.candidate().data().as_slice()),
            stage: Stage::Unsigned,
            writers: vec![WriterStage::Ready],
        })
    }

    /// Before proof acceptance only the common writer and its bounds are visible.
    pub fn schedule(&self) -> Result<super::SigningSchedule<'_>> {
        self.active().schedule_for(self.progress()?)
    }

    pub fn preparation(&self) -> &ProtocolBundleReadyToSignEvidence {
        self.active().preparation()
    }

    pub fn unsigned(&self) -> &TransactionView {
        self.active().unsigned()
    }

    /// Only the common writer is visible before the first seal.
    pub fn writers(&self) -> &[Writer] {
        let writers = self.active().writers();
        if self.selected.is_some() {
            writers
        } else {
            &writers[..1]
        }
    }

    pub fn candidate(&self) -> &TransactionView {
        self.active().candidate()
    }

    pub fn responses(&self) -> &[Response] {
        self.active().responses()
    }

    pub fn submit(&mut self, response: Response) -> Result<()> {
        ensure!(self.ready()?.contains(&response.request), "stale or unavailable proof-session request");
        let current = self.active();
        // proposed checks the request, writes in original coordinates and
        // verifies all seals before the selector can inspect the new bytes.
        let next = current.proposed(&response)?;
        let proof = current.accepted.first().unwrap_or(&response);
        let index = self.resolve(&next, proof)?;
        if self.selected.is_none() && index != 0 {
            let selected = self.routes[index].proposed(&response)?;
            ensure!(selected.data().as_slice() == next.data().as_slice(), "proof write differs across routes");
        }
        self.routes[index].candidate = next;
        self.routes[index].accepted.push(response);
        self.selected = Some(index);
        Ok(())
    }

    /// Accept a subset of the current ready set as one operation. Until
    /// the proof is verified the only possible batch is that proof alone.
    /// Re-evaluate the chosen route on each intermediate candidate.
    pub fn submit_parallel(&mut self, mut responses: Vec<Response>) -> Result<()> {
        let Some(index) = self.selected else {
            ensure!(responses.len() == 1, "the common proof must be submitted alone");
            return self.submit(responses.remove(0));
        };
        let ready = self.ready()?;
        let staged = self.active().stage_parallel(&ready, responses, |candidate| {
            self.check_routes()?;
            self.resolve(candidate, &self.active().accepted[0])?;
            Ok(())
        })?;
        self.routes[index] = staged;
        Ok(())
    }

    /// A checkpoint binds a selected route. Prior to the proof there are
    /// no approvals to persist and no such route.
    pub fn checkpoint(&self) -> Result<Checkpoint> {
        ensure!(self.selected.is_some(), "no verified proof to checkpoint");
        self.ready()?;
        self.active().checkpoint()
    }

    /// Re-derive the route from the first verified seal. Never use a saved
    /// route ID to choose an authority or to dispatch a signature.
    pub fn resume(mut self, bytes: &[u8], expected: &str) -> Result<Self> {
        ensure!(self.selected.is_none(), "resume requires a fresh proof session");
        let record = Record::admit(bytes, expected)?;
        ensure!(!record.approvals.is_empty(), "missing checkpoint proof");
        ensure!(self.routes.iter().any(|route| route.id == record.session), "unknown checkpoint route");
        for approval in record.approvals {
            let response = approval.reconstruct(self.active())?;
            self.submit(response)?;
            ensure!(self.active().id == record.session, "checkpoint route changed");
        }
        ensure!(hash_hex(self.candidate().data().as_slice()) == record.candidate, "changed checkpoint candidate");
        Ok(self)
    }

    pub fn finish(mut self) -> Result<super::Finalized> {
        let index = self.selected.context("missing signing proof")?;
        ensure!(self.ready()?.is_empty(), "incomplete proof route");
        self.routes.swap_remove(index).finalize(Some(index))
    }
}
