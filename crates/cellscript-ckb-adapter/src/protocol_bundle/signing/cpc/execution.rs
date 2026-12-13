// SPDX-License-Identifier: MIT
//! Compare a trusted local execution of a CPC Type with the current session.
//! The observer must derive its report from actual execution. This read-only
//! check never installs a probe witness or supplies signature or chain evidence.
use super::super::{Authority, Frame, Mode, Read, Request, Session, Transcript};
use super::*;
use cellscript_artifact_checker::{
    code_origin::SuppliedInputCell,
    transcript::{
        execution::{Capture, Expected, Invocation, Program},
        resolved,
    },
};
use ckb_types::bytes::Bytes;
use std::{cell::RefCell, num::NonZeroI8, rc::Rc, sync::Arc};

/// Select from the authenticated program using the actual probe bytes,
/// before the observer runs. Recompute the index after every seal change.
pub struct PolicySite<'a> {
    pub program: &'a Arc<Program>,
    pub loaded: &'a [u8],
    pub index: usize,
}

/// Feed the parent Type's pre-instruction states from one trusted VM
/// generation. Drop the trace when the observer returns. The SDK owns
/// completion, so the observer cannot substitute a different capture.
pub struct PolicyTrace(Rc<RefCell<Capture>>);

impl PolicyTrace {
    pub fn step(&mut self, pc: u64, registers: &[u64], read: impl FnMut(u64, &mut [u8]) -> bool) -> Result<()> {
        self.0.borrow_mut().step(pc, registers, read)?;
        Ok(())
    }
}

/// A serial execution probe follows the Type's verifier order even when the
/// underlying signatures are independent. Pin the rejection code locally.
pub enum ReviewStage<'a> {
    Approval { request: &'a Request, rejection: NonZeroI8 },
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
    /// The caller authenticates the observer, rejection code, decoder,
    /// verifier deployments, and the standard input Lock.
    pub fn review_execution<'p, A: Authority>(
        &self,
        session: &Session<'_, A>,
        stage: ReviewStage<'_>,
        decode: impl Fn(&[u8]) -> Result<Policy>,
        select: impl FnOnce(&TransactionView) -> Result<PolicySite<'p>>,
        observe: impl FnOnce(&TransactionView, &Script, PolicyTrace) -> Result<TypeExecution>,
    ) -> Result<Invocation> {
        let plan = self.resolve(session.preparation(), session.unsigned(), decode)?;
        let count = plan.approvals.len();
        let [wallet] = session.writers().strip_prefix(plan.writers.as_slice()).context("CPC writer plan changed")? else {
            anyhow::bail!("expected one CPC wallet after the policy writers")
        };
        let lock_hash = self.input.output.lock().calc_script_hash().unpack();
        ensure!(
            wallet.policy == lock_hash
                && wallet.transcript == secp_wallet_transcript(session.unsigned())?
                && wallet.seal == (Seal { slot: 0, offset: 0, placeholder: 65, minimum: 65, maximum: 65 }),
            "CPC wallet coverage or placement changed"
        );

        let ready = session.ready()?;
        let (approved, exit, wallet_request) = match stage {
            ReviewStage::Approval { request, rejection } => {
                ensure!(request.writer < count && ready.contains(request), "stale CPC approval request");
                (request.writer, rejection.get(), None)
            }
            ReviewStage::SecpWallet(request) => {
                ensure!(request.writer == count && ready.contains(request), "stale CPC wallet request");
                (count, 0, Some(request))
            }
            ReviewStage::Signed => {
                ensure!(session.responses().len() == count + 1 && ready.is_empty(), "incomplete signed CPC candidate");
                (count, 0, Some(&session.response(count).context("missing CPC wallet")?.request))
            }
        };
        let approvals = (0..count).map(|i| session.response(i).map(|r| r.seal.as_slice()));
        let probe = probe_transaction(session.candidate(), &plan.approvals, approved, approvals)?;
        if let Some(request) = wallet_request {
            let cell = SuppliedInputCell {
                out_point: self.input.out_point.as_slice().try_into()?,
                output: self.input.output.as_slice(),
                data: &self.input.data,
            };
            let review = resolved::review(probe.data().as_slice(), &[cell], lock_hash, resolved::Profile::SecpSighash {})?;
            ensure!(review.digest == request.message.digest()?, "CPC wallet digest changed");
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
        let shared = Rc::new(RefCell::new(capture));
        let observed = observe(&probe, self.policy_type, PolicyTrace(shared.clone()))?;
        observed.check(&probe, self.policy_type, &plan, approved, exit)?;
        let capture = Rc::into_inner(shared).context("CPC observer retained the execution trace")?.into_inner();
        let review = capture.finish(probe.data().as_slice(), &[Expected::Packed { site: index, transcript: &request.transcript }])?;
        let mut calls = review.calls.into_iter();
        let call = calls.next().context("missing CPC signing call")?;
        ensure!(
            calls.next().is_none() && call.site == index && call.descriptor == request.descriptor && call.digest == observed.digest,
            "CPC execution differs from the policy request"
        );
        Ok(call)
    }
}

/// Build the ordinary secp256k1 transcript for the single-input CPC profile.
/// The wallet covers the actual final length and bytes of the extra witness.
/// The application must authenticate the wallet and its code deployment.
pub fn secp_wallet_transcript(unsigned: &TransactionView) -> Result<Transcript> {
    ensure!(unsigned.inputs().len() == 1 && unsigned.witnesses().len() == 2, "expected a CPC input and one extra witness");
    ensure!(unsigned.data().calc_tx_hash() == unsigned.hash(), "stale CPC transaction hash");
    let (_, lock) = lock_at(unsigned, 0)?;
    ensure!(lock.as_ref() == [0; 65], "expected a zeroed secp256k1 wallet lock");
    let first = unsigned.witnesses().get(0).context("missing CPC wallet witness")?.raw_data();
    let tx_hash = unsigned.hash();
    let length = (first.len() as u64).to_le_bytes();
    let prefix = [tx_hash.as_slice(), &length, first.as_ref()];
    ensure!(
        prefix.iter().map(|part| part.len()).sum::<usize>() <= cellscript_artifact_checker::transcript::MAX_LOCAL_BYTES,
        "CPC wallet prefix exceeds the signing limit"
    );
    Ok(Transcript {
        mode: Mode::Blake2b256 { personalization: b"ckb-default-hash".to_vec() },
        prefix: prefix.concat(),
        reads: vec![Read::Witness { slot: 1, frame: Frame::U64Le }],
        suffix: vec![],
    })
}

fn probe_transaction<'a>(
    candidate: &TransactionView,
    members: &[Member],
    approved: usize,
    seals: impl ExactSizeIterator<Item = Option<&'a [u8]>>,
) -> Result<TransactionView> {
    ensure!(seals.len() == members.len() && approved <= members.len(), "invalid CPC probe bounds");
    let mut lock = Vec::new();
    for (i, (member, seal)) in members.iter().zip(seals).enumerate() {
        ensure!(seal.is_some() == (i < approved), "CPC probes require prior approvals in verifier order");
        if let Some(seal) = seal {
            member.encoding.decode(seal)?;
            lock.extend_from_slice(seal);
        } else {
            let maximum = match member.encoding {
                SealEncoding::Fixed { bytes } => bytes,
                SealEncoding::U32Le { maximum, .. } => maximum,
            };
            member.encoding.encoded_bounds()?;
            lock.extend(member.encoding.encode(&vec![0; maximum as usize])?);
        }
    }
    let (args, current) = lock_at(candidate, 1)?;
    if approved == members.len() {
        ensure!(current.as_ref() == lock, "CPC candidate differs from approved proofs");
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
