// SPDX-License-Identifier: MIT
//! Compare a trusted local execution of a CPC Type with the current session.
//! The observer must derive its report from actual execution. This read-only
//! check never installs a probe witness or supplies signature or chain evidence.
use super::super::{verifier::Child, Authority, ProofRejection, Request, RequestTranscript, Session, SigningPlan, VerifierTrace};
use super::*;
use cellscript_artifact_checker::{
    code_origin::SuppliedInputCell,
    transcript::{
        execution::{Expected, Invocation, Program},
        resolved,
    },
};
use ckb_types::bytes::Bytes;
use std::sync::Arc;

/// Select from the authenticated program using the actual probe bytes,
/// before the observer runs. Recompute the index after every seal change.
pub struct PolicySite<'a> {
    pub program: &'a Arc<Program>,
    pub loaded: &'a [u8],
    pub index: usize,
}

/// A serial execution probe follows the Type's verifier order even when the
/// underlying signatures are independent. Pin both rejection codes locally.
pub enum ReviewStage<'a> {
    Approval { request: &'a Request, rejection: ProofRejection },
    SecpWallet(&'a Request),
    Signed,
}

/// Values observed at one child invocation. Hash the proof payload without
/// its outer framing. Map key bytes with the deployed verifier's exact codec.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifierCall {
    pub verifier: [u8; 32],
    pub algorithm: u32,
    pub key: [u8; 32],
    pub digest: [u8; 32],
    pub proof_bytes: u32,
    pub proof_hash: [u8; 32],
}

/// The complete ordered calls and the one executed policy hash operation.
/// packed_hash covers every transaction byte, including all witness bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeExecution {
    pub packed_hash: [u8; 32],
    pub script_hash: [u8; 32],
    pub executable: [u8; 32],
    pub transcript: PackedTranscript,
    pub digest: [u8; 32],
    pub calls: Vec<VerifierCall>,
    pub exit: i8,
}

impl Transition<'_> {
    /// Re-resolve the deployed plan, recheck every accepted seal, then
    /// observe exactly one disposable probe or the complete candidate.
    /// The caller authenticates the observer, rejection codes, decoder,
    /// hex4 verifier deployments, and the standard input Lock.
    pub fn review_execution<'p, A: Authority>(
        &self,
        session: &Session<'_, A>,
        stage: ReviewStage<'_>,
        decode: impl Fn(&[u8]) -> Result<Policy>,
        select: impl FnOnce(&TransactionView) -> Result<PolicySite<'p>>,
        observe: impl FnOnce(&TransactionView, &Script, VerifierTrace) -> Result<TypeExecution>,
    ) -> Result<Invocation> {
        let plan = self.resolve(session.preparation(), session.unsigned(), &decode)?;
        let count = plan.approvals.len();
        let [wallet] = session.writers().strip_prefix(plan.writers.as_slice()).context("CPC writer plan changed")? else {
            anyhow::bail!("expected one CPC wallet after the policy writers")
        };
        let lock_hash = self.input.output.lock().calc_script_hash().unpack();
        ensure!(
            wallet.policy == lock_hash
                && wallet.transcript == secp_wallet_plan(session.unsigned(), lock_hash)?
                && wallet.seal
                    == (Seal {
                        field: crate::signing::SealField::Lock {},
                        slot: 0,
                        offset: 0,
                        placeholder: 65,
                        minimum: 65,
                        maximum: 65
                    }),
            "CPC wallet coverage or placement changed"
        );

        let ready = session.ready()?;
        let (approved, rejection, wallet_request) = match stage {
            ReviewStage::Approval { request, rejection } => {
                ensure!(request.writer < count && ready.contains(request), "stale CPC approval request");
                (request.writer, Some(rejection), None)
            }
            ReviewStage::SecpWallet(request) => {
                ensure!(request.writer == count && ready.contains(request), "stale CPC wallet request");
                (count, None, Some(request))
            }
            ReviewStage::Signed => {
                ensure!(session.responses().len() == count + 1 && ready.is_empty(), "incomplete signed CPC candidate");
                (count, None, Some(&session.response(count).context("missing CPC wallet")?.request))
            }
        };
        let approvals = (0..count).map(|i| session.response(i).map(|r| r.seal.as_slice()));
        let probe = probe_transaction(session.candidate(), &plan.approvals, self.placeholders, approved, approvals)?;
        if let Some(request) = wallet_request {
            let cell = SuppliedInputCell {
                out_point: self.input.out_point.as_slice().try_into()?,
                output: self.input.output.as_slice(),
                data: &self.input.data,
            };
            let review = resolved::review(probe.data().as_slice(), &[cell], lock_hash, resolved::Profile::SecpSighash {})?;
            ensure!(
                review.digest == request.message.digest()?
                    && review.descriptor == request.descriptor
                    && matches!(&request.transcript, RequestTranscript::Lock(coverage) if **coverage == review.coverage),
                "CPC wallet digest or coverage changed"
            );
        }
        // The last request belongs to the wallet, whose message is different.
        // Every policy member explicitly signs the same prehash as writer 0.
        let request = if approved == 0 {
            ready.iter().find(|request| request.writer == 0).context("missing first CPC request")?
        } else {
            &session.response(0).context("missing first CPC approval")?.request
        };
        let PolicySite { program, loaded, index } = select(&probe)?;
        let site = self.signing_sites.sites().get(index).and_then(|op| op.packed()).context("unknown CPC signing site")?;
        request.check_packed_site(site, &probe)?;
        let group = crate::ScriptRef { role: crate::ScriptRole::Type, script: self.policy_type.clone() };
        let capture = self.signing_sites.capture_execution(program, &group, loaded, &probe, 1)?;
        let children = verifier_plan(&plan, &probe, request.message.digest()?, approved, rejection)?;
        let trace = VerifierTrace::new(capture, children);
        let observed = observe(&probe, self.policy_type, trace.clone())?;
        observed.check(&probe, self.policy_type, &plan, approved, rejection.map_or(0, |r| r.policy.get()))?;
        let capture = trace.finish()?;
        let review =
            capture.finish(probe.data().as_slice(), &[Expected::Packed { site: index, transcript: request.packed_transcript()? }])?;
        let mut calls = review.calls.into_iter();
        let call = calls.next().context("missing CPC signing call")?;
        ensure!(
            calls.next().is_none() && call.site == index && call.descriptor == request.descriptor && call.digest == observed.digest,
            "CPC execution differs from the policy request"
        );
        ensure!(
            self.resolve(session.preparation(), session.unsigned(), decode)? == plan && session.ready()? == ready,
            "CPC plan or signing authority changed during execution"
        );
        Ok(call)
    }
}

// One shared hash precedes all approvals. A rejected probe only runs the
// approved prefix and its first outstanding member. Validate the entire
// framing before selecting the payloads that reach the child VMs.
fn verifier_plan(
    plan: &Plan,
    probe: &TransactionView,
    digest: [u8; 32],
    approved: usize,
    rejection: Option<ProofRejection>,
) -> Result<Vec<Child>> {
    let (_, lock) = lock_at(probe, 1)?;
    let proofs = plan.proofs(&lock)?;
    ensure!(approved <= proofs.len() && rejection.is_some() == (approved < proofs.len()), "invalid CPC rejection position");
    let mut children = Vec::with_capacity(approved + usize::from(rejection.is_some()));
    for (i, (member, payload)) in plan.approvals.iter().zip(proofs).enumerate() {
        if i > approved {
            Child::selector(member)?;
            continue;
        }
        let exit = if i == approved { rejection.context("missing CPC rejection")?.verifier.get() } else { 0 };
        children.push(Child::hex4(1, member, payload, digest, exit)?);
    }
    Ok(children)
}

/// Build the ordinary secp256k1 transcript for the single-input CPC profile.
/// The wallet covers the actual final length and bytes of the extra witness.
/// The application must authenticate the wallet and its code deployment.
pub fn secp_wallet_plan(unsigned: &TransactionView, lock_hash: [u8; 32]) -> Result<SigningPlan> {
    ensure!(unsigned.inputs().len() == 1 && unsigned.witnesses().len() == 2, "expected a CPC input and one extra witness");
    ensure!(unsigned.data().calc_tx_hash() == unsigned.hash(), "stale CPC transaction hash");
    let (_, lock) = lock_at(unsigned, 0)?;
    ensure!(lock.as_ref() == [0; 65], "expected a zeroed secp256k1 wallet lock");
    Ok(SigningPlan::Lock { lock_hash, profile: resolved::Profile::SecpSighash {} })
}

fn probe_transaction<'a>(
    candidate: &TransactionView,
    members: &[Member],
    placeholders: &[u32],
    approved: usize,
    seals: impl ExactSizeIterator<Item = Option<&'a [u8]>>,
) -> Result<TransactionView> {
    ensure!(
        seals.len() == members.len() && placeholders.len() == members.len() && approved <= members.len(),
        "invalid CPC probe bounds"
    );
    let (args, current) = lock_at(candidate, 1)?;
    ensure!(args.input_type().is_none() && args.output_type().is_none(), "CPC requires a dedicated seal slot");
    let mut remaining = current.as_ref();
    let mut lock = Vec::new();
    // The verifier stops at the first gap. Parallel replies beyond that gap
    // still contribute to the actual bytes inspected by the policy selector.
    for (i, ((member, &width), seal)) in members.iter().zip(placeholders).zip(seals).enumerate() {
        ensure!(i > approved || seal.is_some() == (i < approved), "CPC probe must target the first missing approval");
        if let Some(seal) = seal {
            member.encoding.decode(seal)?;
            remaining = remaining.strip_prefix(seal).context("CPC candidate differs from approved proofs")?;
            lock.extend_from_slice(seal);
        } else {
            let (reserved, rest) = remaining.split_at_checked(width as usize).context("truncated CPC reservation")?;
            ensure!(width > 0 && reserved.iter().all(|&b| b == 0), "invalid CPC reservation");
            remaining = rest;
            let maximum = match member.encoding {
                SealEncoding::Fixed { bytes } => bytes,
                SealEncoding::U32Le { maximum, .. } => maximum,
            };
            member.encoding.encoded_bounds()?;
            lock.extend(member.encoding.encode(&vec![0; maximum as usize])?);
        }
    }
    ensure!(remaining.is_empty(), "trailing CPC seal bytes");
    if approved == members.len() {
        return Ok(candidate.clone());
    }
    let mut witnesses: Vec<_> = candidate.witnesses().into_iter().collect();
    witnesses[1] = args.as_builder().lock(Some(Bytes::from(lock)).pack()).build().as_bytes().pack();
    Ok(candidate.as_advanced_builder().set_witnesses(witnesses).build())
}

impl TypeExecution {
    fn check(&self, probe: &TransactionView, script: &Script, plan: &Plan, approved: usize, exit: i8) -> Result<()> {
        ensure!(
            self.packed_hash == blake2b_256(probe.data().as_slice())
                && self.script_hash.as_slice() == script.calc_script_hash().as_slice()
                && self.executable.as_slice() == script.code_hash().as_slice(),
            "CPC execution belongs to another transaction or deployment"
        );
        ensure!(
            self.transcript == policy_transcript(self.script_hash, probe)?
                && self.digest == self.transcript.digest(probe.data().as_slice())?,
            "CPC executed message differs from the admitted transcript"
        );
        ensure!(self.exit == exit, "unexpected CPC Type exit");
        ensure!(self.calls.len() == (approved + 1).min(plan.approvals.len()), "wrong CPC verifier count");
        let (_, lock) = lock_at(probe, 1)?;
        let proofs = plan.proofs(&lock)?;
        for (i, call) in self.calls.iter().enumerate() {
            let member = &plan.approvals[i];
            ensure!(
                call.algorithm == member.algorithm
                    && call.key == member.key
                    && call.verifier == member.verifier
                    && call.digest == self.digest
                    && call.proof_bytes as usize == proofs[i].len()
                    && call.proof_hash == blake2b_256(proofs[i]),
                "CPC verifier call {i} differs from the resolved approval"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
