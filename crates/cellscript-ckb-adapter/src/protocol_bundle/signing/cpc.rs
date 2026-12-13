// SPDX-License-Identifier: MIT
//! Native Cryptographic Policy Cell rotation with unanimous approval.
//! The application authenticates the policy Type, live input and codec,
//! approves the requested transition and verifies each signature and Script.
//! All participants explicitly accept the same 32-byte prehash contract.
use super::{lock_at, validate_prepared_unsigned_transaction, ProtocolBundleReadyToSignEvidence, Seal, Writer, MAX_SEAL, MAX_WRITERS};
use crate::{protocol_bundle_live_resolution_evidence, ProtocolBundleLiveCellObservation, ProtocolBundleMaterializationEvidence};
use anyhow::{ensure, Context, Result};
use cellscript_artifact_checker::transcript::{
    ByteConstraint, ColumnConstraint, Constraints, Coordinate, PackedTranscript, Personalization, Site, Span, PROFILE,
};
use ckb_hash::blake2b_256;
use ckb_types::{
    core::{ScriptHashType, TransactionView},
    packed::Script,
    prelude::*,
};
use serde::Serialize;
use std::collections::BTreeSet;

mod encoding;
mod execution;
pub use encoding::SealEncoding;
pub use execution::{secp_wallet_plan, PolicySite, PolicyTrace, ReviewStage, TypeExecution, VerifierCall};

pub const DOMAIN: &[u8] = b"cs-cpc-auth-v1";

fn policy_transcript(identity: [u8; 32], tx: &TransactionView) -> Result<PackedTranscript> {
    let data = tx.data();
    let raw = data.raw();
    let transcript = PackedTranscript {
        personalization: DOMAIN.to_vec(),
        prefix: identity.to_vec(),
        spans: vec![Span { offset: 12, length: raw.as_slice().len().try_into()? }],
        suffix: vec![],
    };
    ensure!(transcript.chunks(data.as_slice())?[1] == raw.as_slice(), "CPC raw transaction placement changed");
    Ok(transcript)
}

// A dynamic Rust argument cannot establish the contract of the guest.
// The Type supplies the prefix value. All other arguments are fixed by
// the admitted operation, including the source of the end coordinate.
fn message_constraints() -> Constraints {
    Constraints {
        prefix: ByteConstraint::Width { length: 32 },
        suffix: ByteConstraint::Literal { bytes: vec![] },
        personalization: ByteConstraint::Literal { bytes: DOMAIN.to_vec() },
        offsets: ColumnConstraint::Ordered { values: vec![Coordinate::Literal { value: 12 }] },
        lengths: ColumnConstraint::Ordered { values: vec![Coordinate::PackedU32Le { offset: 8, subtract: 12, add: 0 }] },
    }
}

// A proof may change the executed caller. Before requesting any signature
// require the same message contract on every possible branch. Validate
// coordinates and hash the raw transaction once, independent of site count.
fn check_policy_sites(sites: &[&Site], input: &PackedTranscript, packed: &[u8]) -> Result<()> {
    let first = sites.first().context("missing CPC signing operation")?;
    let constraints = message_constraints();
    for site in sites {
        ensure!(
            site.profile == PROFILE
                && site.frames.is_empty()
                && matches!(site.personalization, Personalization::Local { .. })
                && site.constraints == constraints,
            "all CPC branches must use the exact typed raw transaction hash contract"
        );
    }
    first.digest(input, packed)?;
    Ok(())
}

/// An algorithm identifier is interpreted by the pinned verifier contract.
/// One key per algorithm. Order is significant and common to both versions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Member {
    pub algorithm: u32,
    pub key: [u8; 32],
    pub verifier: [u8; 32],
    pub encoding: SealEncoding,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Policy {
    pub revision: u64,
    pub members: Vec<Member>,
}

/// A one-way replacement between two single-algorithm policies, pinned
/// by the application to the deployed Type. Never take this rule from
/// the proposed transaction. Hybrid policies cannot lose an algorithm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Rotation {
    pub from: u32,
    pub to: u32,
}

impl Policy {
    fn validate(&self) -> Result<()> {
        ensure!((1..=MAX_WRITERS).contains(&self.members.len()), "invalid CPC member count");
        let mut keys = BTreeSet::new();
        for m in &self.members {
            ensure!(m.key != [0; 32] && keys.insert(m.key), "empty or repeated CPC key");
            ensure!(m.verifier != [0; 32], "invalid CPC verifier");
            m.encoding.encoded_bounds()?;
        }
        ensure!(self.members.windows(2).all(|p| p[0].algorithm < p[1].algorithm), "unordered or repeated CPC algorithm");
        Ok(())
    }

    /// Preserve verifier interfaces and require an explicit rule to retire a single algorithm. New
    /// algorithms require an explicit new member. A changed key requires
    /// both the old and new key. Unchanged members sign exactly once.
    pub fn approvals(&self, previous: Option<&Self>, rotation: Option<Rotation>) -> Result<Vec<Member>> {
        self.validate()?;
        let Some(old) = previous else {
            ensure!(self.revision == 0, "CPC creation requires revision zero");
            return Ok(self.members.clone());
        };
        old.validate()?;
        ensure!(old.revision.checked_add(1) == Some(self.revision), "stale or exhausted CPC revision");
        for member in &old.members {
            let Some(next) = self.members.iter().find(|m| m.algorithm == member.algorithm) else {
                ensure!(
                    old.members.len() == 1
                        && self.members.len() == 1
                        && rotation == Some(Rotation { from: member.algorithm, to: self.members[0].algorithm }),
                    "CPC algorithm downgrade"
                );
                continue;
            };
            ensure!(member.verifier == next.verifier && member.encoding == next.encoding, "changed CPC verifier interface");
        }
        let mut required = old.members.clone();
        for member in &self.members {
            if !old.members.contains(member) {
                ensure!(!old.members.iter().any(|m| m.key == member.key), "CPC key reassigned across algorithms");
                required.push(member.clone());
            }
        }
        ensure!(required.len() <= MAX_WRITERS, "CPC rotation exceeds signing capacity");
        Ok(required)
    }
}

/// A single policy Cell and a dedicated extra WitnessArgs. A separate input
/// Lock signer can cover the entire extra using its own signing contract.
pub struct Transition<'a> {
    pub policy_type: &'a Script,
    pub rotation: Option<Rotation>,
    /// Unsigned lock widths in approval order. Final widths come from the verifier contracts.
    pub placeholders: &'a [u32],
    pub materialization: &'a ProtocolBundleMaterializationEvidence,
    pub interface: [u8; 32],
    /// Builder sites recovered from this preparation's admitted Type.
    pub signing_sites: &'a super::SigningSites,
    pub input: &'a ProtocolBundleLiveCellObservation,
}

/// Exact signer order and coverage to review before Session::new.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub previous: Option<Policy>,
    pub next: Policy,
    pub approvals: Vec<Member>,
    pub writers: Vec<Writer>,
}

impl Transition<'_> {
    /// The trusted decoder enforces the application's state encoding and
    /// supported message version. It must reject unsupported verifier/key
    /// combinations. The application controls genesis issuance and liveness.
    pub fn resolve(
        &self,
        prep: &ProtocolBundleReadyToSignEvidence,
        tx: &TransactionView,
        decode: impl Fn(&[u8]) -> Result<Policy>,
    ) -> Result<Plan> {
        validate_prepared_unsigned_transaction(tx, prep)?;
        let materialization = self.materialization;
        ensure!(
            materialization.bundle_hash == prep.bundle_hash && materialization.artifact_assurance == prep.artifact_assurance,
            "CPC preparation belongs to another bundle or assurance mode"
        );
        protocol_bundle_live_resolution_evidence(
            tx,
            materialization,
            &prep.network_chain_id,
            &prep.network_genesis_hash,
            &[(self.input.output.clone(), self.input.data.clone())],
        )?;
        let script_hash = super::hash_hex(self.policy_type.as_slice());
        ensure!(
            materialization
                .script_groups
                .iter()
                .any(|g| g.direct_script_group && g.script_role == "type" && g.script_hash == script_hash),
            "CPC Type outside the admitted deployment"
        );
        ensure!(
            tx.inputs().len() == 1 && tx.outputs().len() == 1 && tx.outputs_data().len() == 1 && tx.witnesses().len() == 2,
            "invalid CPC transaction shape"
        );
        ensure!(tx.inputs().get(0).unwrap().previous_output() == self.input.out_point, "CPC input OutPoint changed");
        ensure!(self.policy_type.hash_type() == ScriptHashType::Data2.into(), "CPC requires a data2 deployment");
        let out = tx.outputs().get(0).unwrap();
        ensure!(out.type_().to_opt().as_ref() == Some(self.policy_type), "CPC successor identity changed");
        ensure!(
            out.lock() == self.input.output.lock() && out.capacity() == self.input.output.capacity(),
            "CPC custody or capacity changed"
        );
        let previous = match self.input.output.type_().to_opt() {
            None => {
                ensure!(self.input.data.is_empty(), "nonempty CPC origin");
                None
            }
            Some(script) => {
                ensure!(script == *self.policy_type, "CPC predecessor identity changed");
                Some(decode(&self.input.data)?)
            }
        };
        let next = decode(&tx.outputs_data().get(0).unwrap().raw_data())?;
        let approvals = next.approvals(previous.as_ref(), self.rotation)?;
        let identity: [u8; 32] = self.policy_type.calc_script_hash().unpack();
        let executable = self.policy_type.code_hash().unpack();
        let sites = self.signing_sites.packed_type_sites(prep, identity, executable, self.interface)?;
        let transcript = policy_transcript(identity, tx)?;
        check_policy_sites(&sites, &transcript, tx.data().as_slice())?;
        let state = super::canonical_hash(
            "cellscript-cpc-rotation-v2",
            &(
                &prep.network_genesis_hash,
                &prep.network_chain_id,
                identity,
                &self.interface,
                self.input.out_point.as_slice(),
                blake2b_256(self.input.output.as_slice()),
                blake2b_256(&self.input.data),
                self.rotation,
                &previous,
                &next,
                &prep.raw_transaction_hash,
                transcript.descriptor_hash()?,
            ),
        )?;
        let replay_context = super::super::parse_raw_hash32("CPC rotation", &state)?;
        let (args, lock) = lock_at(tx, 1)?;
        ensure!(
            args.input_type().is_none() && args.output_type().is_none() && !prep.frozen_witness_indexes.contains(&1),
            "CPC requires a dedicated writable seal slot"
        );
        let mut offset = 0u32;
        let mut writers = Vec::new();
        ensure!(self.placeholders.len() == approvals.len(), "CPC placeholder count mismatch");
        for (m, &placeholder) in approvals.iter().zip(self.placeholders) {
            ensure!((1..=MAX_SEAL).contains(&placeholder), "invalid CPC placeholder width");
            let (minimum, maximum) = m.encoding.encoded_bounds()?;
            writers.push(Writer {
                owner: m.key,
                verifier: m.verifier,
                policy: identity,
                replay_context,
                interface: self.interface,
                executable,
                transcript: super::SigningPlan::Packed(super::Transcript {
                    mode: super::Mode::Blake2b256 { personalization: transcript.personalization.clone() },
                    prefix: transcript.prefix.clone(),
                    reads: transcript
                        .spans
                        .iter()
                        .cloned()
                        .map(|span| super::Read::Packed { span, frame: super::Frame::Raw })
                        .collect(),
                    suffix: transcript.suffix.clone(),
                }),
                seal: Seal { field: crate::signing::SealField::Lock {}, slot: 1, offset, placeholder, minimum, maximum },
                after: BTreeSet::new(),
            });
            offset = offset.checked_add(placeholder).context("CPC seal overflow")?;
        }
        ensure!(lock.len() == offset as usize && lock.iter().all(|&b| b == 0), "CPC placeholder mismatch");
        Ok(Plan { previous, next, approvals, writers })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(algorithm: u32, key: u8) -> Member {
        Member { algorithm, key: [key; 32], verifier: [9; 32], encoding: SealEncoding::Fixed { bytes: 65 } }
    }

    #[test]
    fn cpc_all_incumbents_and_only_new_members_approve() {
        let a = member(1, 1);
        let b = member(7, 2);
        let c = member(1, 3);
        let d = member(7, 4);
        let single = Policy { revision: 0, members: vec![a.clone()] };
        let hybrid = Policy { revision: 1, members: vec![a.clone(), b.clone()] };
        let rotate = Policy { revision: 2, members: vec![c.clone(), d.clone()] };
        assert_eq!(single.approvals(None, None).unwrap(), single.members);
        assert_eq!(hybrid.approvals(Some(&single), None).unwrap(), hybrid.members);
        assert_eq!(rotate.approvals(Some(&hybrid), None).unwrap(), [a, b, c, d]);
        let stable = Policy { revision: 3, ..rotate.clone() };
        assert_eq!(stable.approvals(Some(&rotate), None).unwrap(), rotate.members);
        assert!(stable.approvals(None, None).is_err());
        assert!(rotate.approvals(Some(&rotate), None).is_err());
        assert!(rotate.approvals(Some(&single), None).is_err());
        let exhausted = Policy { revision: u64::MAX, ..single.clone() };
        assert!(single.approvals(Some(&exhausted), None).is_err());
    }

    #[test]
    fn cpc_rotation_is_explicit_directional_and_never_retires_a_hybrid_member() {
        let rule = Some(Rotation { from: 0, to: 7 });
        let e = member(0, 1);
        let s = member(7, 2);
        let old = Policy { revision: 0, members: vec![e.clone()] };
        let next = Policy { revision: 1, members: vec![s.clone()] };
        assert!(next.approvals(Some(&old), None).is_err());
        assert_eq!(next.approvals(Some(&old), rule).unwrap(), [e.clone(), s.clone()]);
        let reverse = Policy { revision: 2, members: vec![e.clone()] };
        assert!(reverse.approvals(Some(&next), rule).is_err());
        let hybrid = Policy { revision: 0, members: vec![e, s] };
        assert!(next.approvals(Some(&hybrid), rule).is_err());
    }

    #[test]
    fn cpc_downgrades_ambiguous_owners_and_verifier_changes_reject() {
        let a = member(1, 1);
        let b = member(7, 2);
        let old = Policy { revision: 9, members: vec![a.clone(), b.clone()] };
        for members in [
            vec![],
            vec![a.clone()],
            vec![b.clone(), a.clone()],
            vec![a.clone(), member(1, 3)],
            vec![a.clone(), member(7, 1)],
            vec![member(1, 2), member(7, 1)],
            vec![member(1, 0), b.clone()],
            vec![Member { verifier: [8; 32], ..a.clone() }, b.clone()],
            vec![Member { encoding: SealEncoding::Fixed { bytes: 96 }, ..a.clone() }, b.clone()],
            vec![a.clone(), Member { encoding: SealEncoding::Fixed { bytes: MAX_SEAL + 1 }, ..b.clone() }],
        ] {
            assert!(Policy { revision: 10, members }.approvals(Some(&old), None).is_err());
        }
        let full = |revision, start| Policy { revision, members: (1..=32).map(|i| member(i, start + i as u8)).collect() };
        assert!(full(1, 32).approvals(Some(&full(0, 0)), None).is_err());
    }

    #[test]
    fn cpc_mixed_approvals_frame_each_changed_key_independently() {
        let variable = SealEncoding::U32Le { minimum: 8, maximum: 71 };
        let short = vec![1; 70];
        let long = vec![2; 71];
        let fixed = vec![3; 65];
        let old_key = Member { encoding: variable, ..member(1, 1) };
        let new_key = Member { encoding: variable, ..member(1, 2) };
        let retained = member(7, 3);
        let old = Policy { revision: 1, members: vec![old_key.clone(), retained.clone()] };
        let next = Policy { revision: 2, members: vec![new_key.clone(), retained.clone()] };
        let approvals = next.approvals(Some(&old), None).unwrap();
        assert_eq!(approvals, [old_key, retained, new_key]);
        let plan = Plan { previous: Some(old.clone()), next: next.clone(), approvals, writers: Vec::new() };
        let first = variable.encode(&short).unwrap();
        let last = variable.encode(&long).unwrap();
        assert_eq!(first[..4], [70, 0, 0, 0]);
        assert_eq!(last[..4], [71, 0, 0, 0]);
        assert_eq!(variable.encoded_bounds().unwrap(), (12, 75));
        let unchanged = plan.approvals[1].encoding.encode(&fixed).unwrap();
        assert_eq!(unchanged, fixed);
        let encoded = [first.clone(), unchanged, last].concat();
        let proofs = plan.proofs(&encoded).unwrap();
        assert_eq!(proofs, [short.as_slice(), fixed.as_slice(), long.as_slice()]);
        assert_eq!(variable.decode(&first).unwrap(), short);
        assert!(variable.decode(&encoded).is_err());
        for i in 0..encoded.len() {
            assert!(plan.proofs(&encoded[..i]).is_err());
        }
        for length in [0u32, 7, 69, 71, 72, u32::MAX] {
            let mut changed = encoded.clone();
            changed[..4].copy_from_slice(&length.to_le_bytes());
            assert!(plan.proofs(&changed).is_err());
        }
        assert!(plan.proofs(&[encoded, vec![0]].concat()).is_err());
        for encoding in [
            SealEncoding::U32Le { minimum: 7, maximum: 71 },
            SealEncoding::U32Le { minimum: 8, maximum: 72 },
            SealEncoding::Fixed { bytes: 75 },
        ] {
            let mut changed = next.clone();
            changed.members[0].encoding = encoding;
            assert!(changed.approvals(Some(&old), None).is_err());
        }
    }

    #[test]
    fn cpc_length_checks_include_the_header_and_forbid_empty_proofs() {
        for encoding in [
            SealEncoding::Fixed { bytes: 0 },
            SealEncoding::U32Le { minimum: 0, maximum: 1 },
            SealEncoding::U32Le { minimum: 2, maximum: 1 },
            SealEncoding::U32Le { minimum: 1, maximum: MAX_SEAL - 3 },
            SealEncoding::U32Le { minimum: 1, maximum: u32::MAX },
        ] {
            let policy = Policy { revision: 0, members: vec![Member { encoding, ..member(1, 1) }] };
            assert!(policy.approvals(None, None).is_err());
            assert!(encoding.encode(&[1]).is_err());
            assert!(encoding.decode(&[1, 0, 0, 0, 1]).is_err());
        }
        let max = SealEncoding::U32Le { minimum: 1, maximum: MAX_SEAL - 4 };
        let proof = vec![5; (MAX_SEAL - 4) as usize];
        let encoded = max.encode(&proof).unwrap();
        assert_eq!(encoded.len(), MAX_SEAL as usize);
        assert_eq!(max.decode(&encoded).unwrap(), proof);
        assert!(max.encode(&[]).is_err());
        assert!(max.encode(&encoded).is_err());
        let fixed = SealEncoding::Fixed { bytes: 2 };
        assert!(fixed.encode(&[1]).is_err());
        assert!(fixed.decode(&[1, 2, 3]).is_err());
    }
}
