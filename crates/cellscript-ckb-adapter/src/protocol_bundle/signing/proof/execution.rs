// SPDX-License-Identifier: MIT
//! Observe a proof-selected Type which computes one packed signing hash
//! and invokes one hex4 verifier per policy writer, in policy order.
use super::{ProofAuthority, ProofSession};
use crate::signing::{coverage::Profile, cpc::Member, Request, Response, Session, SigningPlan, SigningSites};
use crate::signing::{verifier::Child, ProofRejection, VerifierTrace};
use anyhow::{ensure, Context, Result};
use cellscript_artifact_checker::transcript::execution::{Expected, Program, Review};
use ckb_hash::blake2b_256;
use ckb_types::{core::TransactionView, packed::Script, prelude::*};
use std::sync::Arc;

mod wallet;
pub use wallet::ProofWalletBinding;

/// The application authenticates the program, its deployment and the
/// policy decision independently of the observer's execution report.
#[derive(Clone, Copy)]
pub struct ProofDeployment<'a> {
    pub sites: &'a SigningSites,
    pub program: &'a Arc<Program>,
    pub loaded: &'a [u8],
    pub script: &'a Script,
}

/// In writer order, including the actual key that authorized the branch.
/// The common proof owner can identify a set of keys. Every later owner
/// must equal the key of its individual policy member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProofCall {
    pub site: usize,
    pub member: Member,
}

/// The authenticated policy provides one control per route in policy
/// order. The first encoded seal must exercise its actual verifier and
/// cause the declared rejection. Never pass this value to a signer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProofProbe {
    pub calls: Vec<ProofCall>,
    pub seal: Vec<u8>,
    pub rejection: ProofRejection,
}

/// Local first-request review. Keep the admitted deployment and ordered
/// policy alternatives together with the exact common request. A list of
/// VM reports alone cannot authorize a later branch or a different bundle.
#[must_use = "retain the preflight for every subsequent Type review"]
pub struct ProofPreflight<'a> {
    deployment: ProofDeployment<'a>,
    request: Request,
    routes: Vec<Vec<ProofCall>>,
    reviews: Vec<Review>,
}

impl ProofPreflight<'_> {
    pub fn request(&self) -> &Request {
        &self.request
    }

    /// One rejected control per admitted route, in policy order.
    pub fn reviews(&self) -> &[Review] {
        &self.reviews
    }
}

/// The pending seal is an explicitly encoded, invalid control, including
/// its frame if applicable. The session never commits it.
pub enum ProofStage<'a> {
    Approval { request: &'a Request, seal: &'a [u8], rejection: ProofRejection },
    Wallet(&'a Request),
    Signed,
}

/// Values measured by the trusted VM observer. Hash the entire packed
/// transaction including every witness. Report the ordinary group exit.
pub struct ProofExecution {
    pub packed_hash: [u8; 32],
    pub script_hash: [u8; 32],
    pub executable: [u8; 32],
    pub exit: i8,
}

impl ProofDeployment<'_> {
    // Check the entire approved route before the first observation. A
    // successful prefix cannot authenticate a later site's execution.
    fn validate_route<A: ProofAuthority>(
        &self,
        session: &Session<'_, A>,
        calls: &[ProofCall],
    ) -> Result<Vec<&cellscript_artifact_checker::transcript::Site>> {
        let writers = session.writers();
        let wallet = writers.last().is_some_and(|writer| matches!(writer.transcript, SigningPlan::Lock { .. }));
        let count = writers.len() - usize::from(wallet);
        ensure!(count >= 2 && calls.len() == count, "incomplete proof-selected Type plan");
        if wallet {
            let SigningPlan::Lock { lock_hash, profile: Profile::SecpSighash {} } = &writers[count].transcript else {
                anyhow::bail!("expected the standard secp256k1 wallet")
            };
            ensure!(
                writers[count].policy == *lock_hash
                    && writers[..count].iter().all(|w| w.seal.slot as usize >= session.candidate().inputs().len())
                    && session.steps[count].predecessors.len() == count,
                "wallet must cover every policy proof in extra witnesses"
            );
        }
        let identity: [u8; 32] = self.script.calc_script_hash().unpack();
        let executable = blake2b_256(self.loaded);
        let interface = writers[0].interface;
        let sites = self.sites.packed_type_sites(session.preparation(), identity, executable, interface)?;
        for (index, call) in calls.iter().enumerate() {
            let writer = &writers[index];
            let member = &call.member;
            sites.get(call.site).context("unknown proof operation")?;
            ensure!(
                matches!(writer.transcript, SigningPlan::Packed(_))
                    && writer.policy == identity
                    && writer.executable == executable
                    && writer.interface == interface
                    && writer.verifier == member.verifier
                    && (index == 0 || writer.owner == member.key)
                    && member.encoding.encoded_bounds()? == (writer.seal.minimum, writer.seal.maximum),
                "proof writer differs from the deployed member"
            );
            Child::selector(member)?;
        }
        Ok(sites)
    }

    fn replay<A: ProofAuthority>(
        &self,
        session: &Session<'_, A>,
        calls: &[ProofCall],
        pending: Option<(&Request, &[u8], ProofRejection)>,
        observe: impl FnOnce(&TransactionView, &Script, VerifierTrace) -> Result<ProofExecution>,
    ) -> Result<Review> {
        let sites = self.validate_route(session, calls)?;
        let identity: [u8; 32] = self.script.calc_script_hash().unpack();
        let executable = blake2b_256(self.loaded);
        let probe;
        let (candidate, limit) = if let Some((request, seal, _)) = pending {
            let index = request.writer;
            ensure!(index < calls.len() && session.responses().len() == index, "approval probe requires an exact prefix");
            calls[index].member.encoding.decode(seal)?;
            // Use the real writer's original slot and offset. Rebuild the
            // enclosing lengths before resolving any previously signed spans.
            probe = session.rebuild(&Response { request: request.clone(), seal: seal.to_vec() })?;
            ensure!(session.request(index, &probe)? == *request, "probe changes the pending request");
            for prior in session.responses() {
                session.recheck(&probe, prior)?;
            }
            (&probe, index + 1)
        } else {
            (session.candidate(), calls.len())
        };
        let mut expected = Vec::with_capacity(limit);
        let mut children = Vec::with_capacity(limit);
        for (index, call) in calls.iter().take(limit).enumerate() {
            let site = sites[call.site];
            let member = &call.member;
            let (request, seal, exit) = if let Some(response) = session.response(index) {
                (&response.request, response.seal.as_slice(), 0)
            } else {
                let (request, seal, rejection) = pending.filter(|(r, _, _)| r.writer == index).context("missing earlier proof")?;
                (request, seal, rejection.verifier.get())
            };
            request.check_packed_site(site, candidate)?;
            expected.push(Expected::Packed { site: call.site, transcript: request.packed_transcript()? });
            children.push(Child::hex4(index + 1, member, member.encoding.decode(seal)?, request.message.digest()?, exit)?);
        }
        let group = crate::ScriptRef { role: crate::ScriptRole::Type, script: self.script.clone() };
        let capture = self.sites.capture_execution(self.program, &group, self.loaded, candidate, limit)?;
        let trace = VerifierTrace::new(capture, children);
        let execution = observe(candidate, self.script, trace.clone())?;
        let capture = trace.finish()?;
        ensure!(
            execution.packed_hash == blake2b_256(candidate.data().as_slice())
                && execution.script_hash == identity
                && execution.executable == executable
                && execution.exit == pending.map_or(0, |(_, _, rejection)| rejection.policy.get()),
            "wrong policy execution context or exit"
        );
        Ok(capture.finish(candidate.data().as_slice(), &expected)?)
    }
}

impl<A: ProofAuthority> ProofSession<'_, A> {
    /// Review the identical first request on every authorized alternative.
    /// The application resolves the controls independently of the observer.
    /// A rejected probe cannot select a route or supply an approval.
    pub fn review_first<'a>(
        &self,
        deployment: &ProofDeployment<'a>,
        request: &Request,
        resolve: impl Fn(&TransactionView) -> Result<Vec<ProofProbe>>,
        mut observe: impl FnMut(&TransactionView, &Script, VerifierTrace) -> Result<ProofExecution>,
    ) -> Result<ProofPreflight<'a>> {
        ensure!(self.selected.is_none(), "proof already accepted");
        let ready = self.ready()?;
        ensure!(request.writer == 0 && ready.as_slice() == std::slice::from_ref(request), "stale common proof request");
        let controls = resolve(self.candidate())?;
        ensure!(controls.len() == self.routes.len(), "expected a control for each proof route");
        let mut distinct = std::collections::BTreeSet::new();
        for (route, control) in self.routes.iter().zip(&controls) {
            let sites = deployment.validate_route(route, &control.calls)?;
            // Future requests cannot be issued until their predecessors
            // have signed. Their local bytes and framing are already fixed.
            for (call, writer) in control.calls.iter().zip(route.writers()).skip(1) {
                let SigningPlan::Packed(plan) = &writer.transcript else { anyhow::bail!("expected a packed proof writer") };
                let initial = plan.initial(&route.unsigned().data(), route.writers())?;
                sites[call.site].check_signing_shape(&initial)?;
            }
            let first = &control.calls[0];
            first.member.encoding.decode(&control.seal)?;
            ensure!(distinct.insert(control.seal.as_slice()), "duplicate first proof control");
            request.check_packed_site(sites[first.site], route.candidate())?;
        }
        let mut reviews = Vec::with_capacity(controls.len());
        for (route, control) in self.routes.iter().zip(&controls) {
            reviews.push(deployment.replay(route, &control.calls, Some((request, &control.seal, control.rejection)), &mut observe)?);
        }
        ensure!(
            self.ready()? == ready && resolve(self.candidate())? == controls,
            "proof authority or controls changed during execution"
        );
        Ok(ProofPreflight {
            deployment: *deployment,
            request: request.clone(),
            routes: controls.into_iter().map(|control| control.calls).collect(),
            reviews,
        })
    }

    /// Check the application decision against the preflight on both the
    /// live transaction and the exact bytes supplied to the Type VM.
    pub fn review_type(
        &self,
        preflight: &ProofPreflight<'_>,
        stage: ProofStage<'_>,
        resolve: impl Fn(&TransactionView, &super::Response) -> Result<Vec<ProofCall>>,
        observe: impl FnOnce(&TransactionView, &Script, VerifierTrace) -> Result<ProofExecution>,
    ) -> Result<Review> {
        let route = self.selected.context("verify the common proof before reviewing its branch")?;
        let ready = self.ready()?;
        let session = self.active();
        let candidate = session.candidate();
        let proof = &session.accepted[0];
        ensure!(proof.request == preflight.request, "preflight belongs to another common signing request");
        let calls = preflight.routes.get(route).context("missing preflight route")?;
        let check_decision = |tx: &TransactionView| -> Result<()> {
            self.resolve(tx, proof)?;
            ensure!(resolve(tx, proof)? == *calls, "proof execution differs from the preflight route");
            Ok(())
        };
        check_decision(candidate)?;
        let count = calls.len();
        let pending = match stage {
            ProofStage::Approval { request, seal, rejection } => {
                ensure!(request.writer > 0 && request.writer < count && ready.contains(request), "stale policy approval");
                Some((request, seal, rejection))
            }
            ProofStage::Wallet(request) => {
                ensure!(request.writer == count && ready.contains(request), "stale policy wallet request");
                ensure!(session.responses().len() == count, "missing policy approvals");
                None
            }
            ProofStage::Signed => {
                ensure!(session.responses().len() == session.writers().len() && ready.is_empty(), "incomplete signed policy");
                None
            }
        };
        let review = preflight.deployment.replay(session, calls, pending, |tx, script, trace| {
            // A variable-width control can change the frame, length and
            // bytes inspected by the selector without changing the digest.
            if pending.is_some() {
                check_decision(tx)?;
            }
            let observed = observe(tx, script, trace)?;
            if pending.is_some() {
                check_decision(tx)?;
            }
            Ok(observed)
        })?;
        ensure!(self.ready()? == ready, "signing authority changed during execution");
        check_decision(candidate)?;
        Ok(review)
    }
}
