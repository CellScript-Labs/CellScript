// SPDX-License-Identifier: MIT
//! Observe a proof-selected Type which computes one packed signing hash
//! and invokes one hex4 verifier per policy writer, in policy order.
use super::{ProofAuthority, ProofSession};
use crate::signing::{coverage::Profile, cpc::Member, Request, SigningPlan, SigningSites};
use anyhow::{ensure, Context, Result};
use cellscript_artifact_checker::transcript::execution::{Capture, Expected, Program, Review};
use ckb_hash::blake2b_256;
use ckb_types::{bytes::Bytes, core::TransactionView, packed::Script, prelude::*};
use std::{cell::RefCell, num::NonZeroI8, rc::Rc, sync::Arc};

/// The application authenticates the program, its deployment and the
/// policy decision independently of the observer's execution report.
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

/// Review a ready approval on its fixed zero placeholder, the final
/// wallet request, or all signed bytes. The expected rejection is pinned
/// by the application before the approval probe.
pub enum ProofStage<'a> {
    Approval { request: &'a Request, rejection: NonZeroI8 },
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

struct Child {
    executable: [u8; 32],
    args: [String; 4],
}

struct Trace {
    capture: Capture,
    children: Vec<Child>,
    next: usize,
    failed: bool,
}

/// Feed every pre-instruction state of the root Type and every successful
/// child program load. Clones share one observation and must all be dropped
/// before returning. Failed events invalidate the entire observation.
#[derive(Clone)]
pub struct ProofTrace(Rc<RefCell<Trace>>);

impl ProofTrace {
    pub fn step(&self, pc: u64, registers: &[u64], read: impl FnMut(u64, &mut [u8]) -> bool) -> Result<()> {
        self.0.borrow_mut().capture.step(pc, registers, read)?;
        Ok(())
    }

    /// Use the bytes and argv supplied to the child VM loader, before
    /// parsing or re-encoding any argument.
    pub fn child(&self, loaded: &[u8], argv: &[Bytes]) -> Result<()> {
        let mut trace = self.0.borrow_mut();
        ensure!(!trace.failed, "failed proof execution");
        trace.failed = true;
        let index = trace.next;
        let child = trace.children.get(index).context("unplanned proof verifier")?;
        ensure!(trace.capture.completed_at_boundary()? == index + 1, "proof verifier out of order");
        ensure!(blake2b_256(loaded) == child.executable, "proof verifier deployment changed");
        ensure!(
            argv.iter().map(|arg| arg.as_ref()).eq(child.args.iter().map(String::as_bytes)),
            "proof verifier arguments differ from the signed request"
        );
        trace.next += 1;
        trace.failed = false;
        Ok(())
    }
}

impl<A: ProofAuthority> ProofSession<'_, A> {
    /// Check one concrete Type execution. Resolve the expected ordered
    /// sites and members from authenticated policy and the actual proof
    /// before any VM observations. No probing bytes enter the session.
    pub fn review_type(
        &self,
        deployment: &ProofDeployment<'_>,
        stage: ProofStage<'_>,
        resolve: impl Fn(&TransactionView, &super::Response) -> Result<Vec<ProofCall>>,
        observe: impl FnOnce(&TransactionView, &Script, ProofTrace) -> Result<ProofExecution>,
    ) -> Result<Review> {
        ensure!(self.selected.is_some(), "verify the common proof before reviewing its branch");
        let ready = self.ready()?;
        let session = self.active();
        let candidate = session.candidate();
        let calls = resolve(candidate, &session.accepted[0])?;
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
                    && writers[..count].iter().all(|w| w.seal.slot as usize >= candidate.inputs().len())
                    && session.dependencies[count].len() == count,
                "wallet must cover every policy proof in extra witnesses"
            );
        }
        let (limit, pending, exit) = match stage {
            ProofStage::Approval { request, rejection } => {
                let i = request.writer;
                ensure!(i > 0 && i < count && ready.contains(request), "stale policy approval");
                ensure!(session.responses().len() == i, "approval probe requires an exact prefix");
                (i + 1, Some(request), rejection.get())
            }
            ProofStage::Wallet(request) => {
                ensure!(wallet && request.writer == count && ready.contains(request), "stale policy wallet request");
                ensure!(session.responses().len() == count, "missing policy approvals");
                (count, None, 0)
            }
            ProofStage::Signed => {
                ensure!(session.responses().len() == writers.len() && ready.is_empty(), "incomplete signed policy");
                (count, None, 0)
            }
        };
        let identity: [u8; 32] = deployment.script.calc_script_hash().unpack();
        let executable = blake2b_256(deployment.loaded);
        let interface = writers[0].interface;
        let sites = deployment.sites.packed_type_sites(session.preparation(), identity, executable, interface)?;
        let mut expected = Vec::with_capacity(limit);
        let mut children = Vec::with_capacity(limit);
        for (index, call) in calls.iter().enumerate() {
            let writer = &writers[index];
            let member = &call.member;
            let site = sites.get(call.site).context("unknown proof operation")?;
            ensure!(
                matches!(writer.transcript, SigningPlan::Packed(_))
                    && writer.policy == identity
                    && writer.executable == executable
                    && writer.interface == interface
                    && writer.verifier == member.verifier
                    && (index == 0 || writer.owner == member.key)
                    && member.key[..20] != [0; 20]
                    && member.key[20..] == [0; 12]
                    && member.encoding.encoded_bounds()? == (writer.seal.minimum, writer.seal.maximum),
                "proof writer differs from the deployed member"
            );
            let algorithm = u8::try_from(member.algorithm)?;
            if index >= limit {
                continue;
            }
            let placeholder;
            let (request, seal) = if let Some(response) = session.response(index) {
                (&response.request, response.seal.as_slice())
            } else {
                let request = pending.filter(|request| request.writer == index).context("missing earlier proof")?;
                ensure!(
                    writer.seal.placeholder == writer.seal.minimum && writer.seal.minimum == writer.seal.maximum,
                    "approval probe requires a fixed placeholder"
                );
                placeholder = vec![0; writer.seal.placeholder as usize];
                (request, placeholder.as_slice())
            };
            request.check_packed_site(site, candidate)?;
            expected.push(Expected::Packed { site: call.site, transcript: request.packed_transcript()? });
            children.push(Child {
                executable: member.verifier,
                args: [
                    hex::encode([algorithm]),
                    hex::encode(member.encoding.decode(seal)?),
                    hex::encode(request.message.digest()?),
                    hex::encode(&member.key[..20]),
                ],
            });
        }
        let group = crate::ScriptRef { role: crate::ScriptRole::Type, script: deployment.script.clone() };
        let capture = deployment.sites.capture_execution(deployment.program, &group, deployment.loaded, candidate, limit)?;
        let state = Rc::new(RefCell::new(Trace { capture, children, next: 0, failed: false }));
        let execution = observe(candidate, deployment.script, ProofTrace(state.clone()))?;
        let trace = Rc::into_inner(state).context("observer retained proof trace")?.into_inner();
        ensure!(!trace.failed && trace.next == limit, "missing or invalid proof verifier calls");
        ensure!(
            execution.packed_hash == blake2b_256(candidate.data().as_slice())
                && execution.script_hash == identity
                && execution.executable == executable
                && execution.exit == exit,
            "wrong policy execution context or exit"
        );
        let review = trace.capture.finish(candidate.data().as_slice(), &expected)?;
        // A callback cannot change the route while its observation is used.
        ensure!(
            self.ready()? == ready && resolve(candidate, &session.accepted[0])? == calls,
            "signing authority or execution path changed during execution"
        );
        Ok(review)
    }
}
