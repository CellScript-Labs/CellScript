// SPDX-License-Identifier: MIT
//! Coordination for a prepared ProtocolBundle and explicit bounded witness writers.
//! Only the application can authenticate a signer or authorize a transition.
//! Application verification, aggregate execution and pool admission have
//! separate owners. Only an explicit submission sends the transaction.
use super::{
    canonical_hash, hash_hex, validate_prepared_unsigned_transaction, ProtocolBundleLiveCellObservation,
    ProtocolBundleReadyToSignEvidence,
};
use anyhow::{ensure, Context, Result};
use cellscript_artifact_checker::transcript::message::PROFILE;
pub use cellscript_artifact_checker::transcript::message::{Frame, Mode, SigningMessage, SigningTranscript};
use ckb_types::{bytes::Bytes, core::TransactionView, packed::WitnessArgs, prelude::*};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, ops::Range};

mod builders;
mod checkpoint;
pub use builders::SigningSites;
pub(super) use builders::{builder_bindings, BuilderBinding};
pub use checkpoint::{Checkpoint, Progress, Stage, WriterStage, CHECKPOINT_PROFILE};
pub mod coverage;
pub mod cpc;
mod extension;
mod finalization;
mod import;
pub use extension::{RetainedSegment, SegmentExtensionPlan};
pub use finalization::{Finalized, RouteSelection, SealPlacement, SealReceipt, SigningReceipt, RECEIPT_PROFILE};
pub use import::{ApprovalStatus, ExtensionPlan, WriterReview};
mod lock;
mod node;
#[cfg(test)]
pub(crate) use node::SigningNode;
pub use node::{Executed, PoolAccepted};
mod parallel;
mod proof;
mod verifier;
pub use proof::{
    ProofAuthority, ProofCall, ProofDeployment, ProofExecution, ProofExtensionPlan, ProofPreflight, ProofProbe, ProofSession,
    ProofStage, ProofWalletBinding,
};
pub use verifier::{ProofRejection, VerifierTrace};
mod raw;
pub use raw::raw_seal_schema;
mod reads;
pub use reads::{Read, Transcript};
mod schedule;
pub use schedule::{MessageBounds, SigningSchedule, SigningStep};

pub const SESSION_PROFILE: &str = "cellscript-signing-session-v9";

/// A packed byte program or a checker-defined projection of the resolved transaction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SigningPlan {
    Packed(Transcript),
    Lock { lock_hash: [u8; 32], profile: coverage::Profile },
}

/// A Lock request commits to ordered coverage. The complete packed candidate
/// is checked separately because other authorized seals can still change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RequestTranscript {
    Packed(SigningTranscript),
    Lock(Box<coverage::Coverage>),
}

const MAX_WRITERS: usize = 32;
const MAX_SEAL: u32 = 65536;

/// The owner authorizes a specific interpretation. Never infer it from
/// witness bytes. Raw commitments refer to the complete unsigned slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SealField {
    Lock {},
    Raw { artifact: String, schema_hash: String, signing_domain: String, commitment: String },
}

/// Offsets start at the original lock payload or at byte zero of the raw
/// slot, excluding its outer Bytes count. Placeholders are entirely zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seal {
    pub field: SealField,
    pub slot: u32,
    pub offset: u32,
    pub placeholder: u32,
    pub minimum: u32,
    pub maximum: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Writer {
    pub owner: [u8; 32],
    pub verifier: [u8; 32],
    pub policy: [u8; 32],
    pub replay_context: [u8; 32],
    pub interface: [u8; 32],
    pub executable: [u8; 32],
    pub transcript: SigningPlan,
    pub seal: Seal,
    /// Additional protocol ordering constraints, indexed by writer position.
    pub after: BTreeSet<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub session: String,
    pub writer: usize,
    pub transcript: RequestTranscript,
    pub descriptor: String,
    pub message: SigningMessage,
    pub predecessors: Vec<(usize, String)>,
}

impl Request {
    /// Commit the complete tagged request, including direct messages.
    pub fn commitment(&self) -> Result<String> {
        Ok(canonical_hash("cellscript-checkpoint-request-v1", self)?)
    }

    pub fn packed_transcript(&self) -> Result<&SigningTranscript> {
        match &self.transcript {
            RequestTranscript::Packed(value) => Ok(value),
            RequestTranscript::Lock(_) => anyhow::bail!("resolved Lock request is not a packed signing operation"),
        }
    }

    /// Compare a plain or framed hash request to a site from the admitted executable.
    /// The caller authenticates the site, session and remaining dynamic
    /// arguments. This check does not authorize a signer or seal.
    pub fn check_packed_site(&self, site: &cellscript_artifact_checker::transcript::Site, candidate: &TransactionView) -> Result<()> {
        ensure!(self.descriptor == self.packed_transcript()?.descriptor_hash()?, "stale signing transcript descriptor");
        ensure!(
            self.message.digest()? == site.signing_digest(self.packed_transcript()?, candidate.data().as_slice())?,
            "stale packed signing digest"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub request: Request,
    pub seal: Vec<u8>,
}

/// Trusted application boundary. Check the actual participant set, deployment,
/// operation arguments, coverage and replay policy before exposing requests.
/// Signature verification must use the protocol's exact message and key.
pub trait Authority {
    fn authorize(&self, preparation: &ProtocolBundleReadyToSignEvidence, unsigned: &TransactionView, writers: &[Writer])
        -> Result<()>;
    fn verify(&self, writer: &Writer, response: &Response, candidate: &TransactionView) -> Result<()>;
    fn verify_final(&self, preparation: &ProtocolBundleReadyToSignEvidence, candidate: &TransactionView) -> Result<()>;
}

pub struct Session<'a, A: Authority> {
    authority: &'a A,
    preparation: &'a ProtocolBundleReadyToSignEvidence,
    unsigned: &'a TransactionView,
    cells: &'a [ProtocolBundleLiveCellObservation],
    writers: Vec<Writer>,
    steps: Vec<SigningStep>,
    id: String,
    // Only a ProofSession can install the common initial request identity.
    proof_session: Option<String>,
    candidate: TransactionView,
    accepted: Vec<Response>,
}

impl SealField {
    fn payload<'b>(&self, raw: &'b [u8]) -> Result<&'b [u8]> {
        match self {
            Self::Raw { .. } => Ok(raw),
            Self::Lock {} => {
                let args = ckb_types::packed::WitnessArgsReader::from_slice(raw).context("expected canonical WitnessArgs")?;
                Ok(args.lock().to_opt().context("missing lock payload")?.raw_data())
            }
        }
    }
}

impl Seal {
    fn can_resize(&self) -> bool {
        self.minimum != self.placeholder || self.maximum != self.placeholder
    }

    fn check_length(&self, bytes: &[u8]) -> Result<()> {
        ensure!((self.minimum as usize..=self.maximum as usize).contains(&bytes.len()), "seal length outside bounds");
        Ok(())
    }
}

fn lock_at(tx: &TransactionView, slot: usize) -> Result<(WitnessArgs, Bytes)> {
    let witness = tx.witnesses().get(slot).context("missing witness slot")?;
    let args = WitnessArgs::from_slice(&witness.raw_data()).context("expected canonical WitnessArgs")?;
    let lock = args.lock().to_opt().context("missing lock payload")?.raw_data();
    Ok((args, lock))
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start.max(b.start) < a.end.min(b.end)
}

fn dependencies(
    tx: &TransactionView,
    prep: &ProtocolBundleReadyToSignEvidence,
    cells: &[ProtocolBundleLiveCellObservation],
    writers: &[Writer],
) -> Result<Vec<SigningStep>> {
    ensure!((1..=MAX_WRITERS).contains(&writers.len()), "invalid writer count");
    let packed = tx.data();
    let bytes = packed.as_slice();
    // Witnesses are the last field of Transaction. Derive offsets from
    // validated Molecule readers over the same slice, without copying.
    let reader = packed.as_reader().witnesses();
    let base = reader.as_slice().as_ptr() as usize;
    let witness_start = base - bytes.as_ptr() as usize;
    let mut raw_schemas = std::collections::BTreeMap::new();
    let mut positions = Vec::new();
    let mut variable = BTreeSet::new();
    let mut maximum_size = bytes.len();
    for (index, writer) in writers.iter().enumerate() {
        let seal = &writer.seal;
        let slot = seal.slot as usize;
        let frozen = prep.frozen_witness_indexes.contains(&slot);
        match seal.field {
            SealField::Lock {} => ensure!(!frozen, "frozen protocol witness"),
            SealField::Raw { .. } => {
                ensure!(frozen && !seal.can_resize(), "raw seal requires a fixed-width whole-slot reservation");
                let schema = match raw_schemas.entry(seal.slot) {
                    std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::btree_map::Entry::Vacant(e) => e.insert(raw_seal_schema(seal.slot, writers)?),
                };
                builders::check_raw_writer(prep, writer, schema)?;
            }
        }
        ensure!(
            seal.minimum > 0 && seal.minimum <= seal.maximum && seal.maximum <= MAX_SEAL && (1..=MAX_SEAL).contains(&seal.placeholder),
            "invalid seal bounds"
        );
        maximum_size =
            maximum_size.checked_add(seal.maximum.saturating_sub(seal.placeholder) as usize).context("packed size overflow")?;
        ensure!(u32::try_from(maximum_size).is_ok(), "packed size exceeds Molecule limits");
        let end = seal.offset.checked_add(seal.placeholder).context("seal range overflow")?;
        let raw = reader.get(slot).context("missing witness slot")?.raw_data();
        let payload = seal.field.payload(raw)?;
        let placeholder = payload.get(seal.offset as usize..end as usize).context("seal outside declared payload")?;
        ensure!(placeholder.iter().all(|b| *b == 0), "expected zero placeholder");
        let start = placeholder.as_ptr() as usize - bytes.as_ptr() as usize;
        let range = start..start + placeholder.len();
        ensure!(!positions.iter().any(|other| overlaps(other, &range)), "overlapping signing authority");
        positions.push(range);
        if seal.can_resize() {
            variable.insert(index);
        }
    }
    // A partial transaction can contain expanded seals while others still
    // occupy their full placeholder widths. Reserve that intermediate size.
    if writers.iter().any(|w| matches!(w.transcript, SigningPlan::Lock { .. })) {
        let budget = cellscript_artifact_checker::transcript::resolved::MAX_BYTES;
        let mut remaining = budget.checked_sub(maximum_size).context("transaction exceeds resolved signing budget")?;
        for cell in cells {
            remaining = remaining
                .checked_sub(cell.output.as_slice().len())
                .and_then(|n| n.checked_sub(cell.data.len()))
                .context("resolved Cells exceed signing budget")?;
        }
    }
    let mut steps = Vec::with_capacity(writers.len());
    for (index, writer) in writers.iter().enumerate() {
        let mut reads = writer.after.clone();
        ensure!(reads.iter().all(|&id| id < writers.len()), "unknown predecessor");
        let transcript = match &writer.transcript {
            SigningPlan::Lock { lock_hash, profile } => {
                let review = lock::resolve(tx, prep, cells, *lock_hash, profile)?;
                lock::dependencies(tx, writer, writers, &positions, &review.coverage, &mut reads)?;
                let input_bytes = MessageBounds::lock(&review.coverage, writers)?;
                steps.push(SigningStep { predecessors: reads, wave: 0, input_bytes });
                continue;
            }
            SigningPlan::Packed(transcript) => transcript,
        };
        let initial = transcript.initial(&packed, writers)?;
        for (read, part) in transcript.reads.iter().zip(&initial.parts) {
            let span = &part.span;
            let range = span.offset as usize..span.offset as usize + span.length as usize;
            match read {
                Read::Packed { .. } if !variable.is_empty() => {
                    ensure!(range.end <= witness_start, "use a logical witness or seal read when a seal can resize");
                    if overlaps(&range, &(0..4)) {
                        reads.extend(&variable);
                    }
                }
                Read::Witness { slot, .. } => {
                    // Earlier variable slots affect this descriptor's coordinates.
                    reads.extend(variable.iter().filter(|&&i| writers[i].seal.slot < *slot));
                }
                Read::Seal { writer, .. } => {
                    // The initial resolution checked that the named writer exists.
                    let target = &writers[*writer].seal;
                    reads.extend(variable.iter().filter(|&&i| {
                        let seal = &writers[i].seal;
                        (seal.slot, seal.offset) < (target.slot, target.offset)
                    }));
                }
                Read::Packed { .. } => {}
            }
            // Initial overlap identifies the owner of each selected seal, even
            // if an earlier writer later shifts the owner's packed position.
            for (i, position) in positions.iter().enumerate() {
                if overlaps(&range, position) {
                    reads.insert(i);
                }
            }
        }
        let input_bytes =
            MessageBounds::packed(transcript, &initial, writers).with_context(|| format!("signing input for writer {index}"))?;
        steps.push(SigningStep { predecessors: reads, wave: 0, input_bytes });
    }
    schedule::order(steps)
}

impl<'a, A: Authority> Session<'a, A> {
    pub fn new(
        authority: &'a A,
        preparation: &'a ProtocolBundleReadyToSignEvidence,
        unsigned: &'a TransactionView,
        writers: Vec<Writer>,
    ) -> Result<Self> {
        Self::with_inputs(authority, preparation, unsigned, &[], writers)
    }

    /// Supply all live input Cells in transaction order for any Lock plan.
    /// Packed-only plans can omit observations using Self::new.
    pub fn with_inputs(
        authority: &'a A,
        preparation: &'a ProtocolBundleReadyToSignEvidence,
        unsigned: &'a TransactionView,
        cells: &'a [ProtocolBundleLiveCellObservation],
        writers: Vec<Writer>,
    ) -> Result<Self> {
        validate_prepared_unsigned_transaction(unsigned, preparation)?;
        ensure!(
            cells.is_empty() || writers.iter().any(|w| matches!(w.transcript, SigningPlan::Lock { .. })),
            "unused signing observations"
        );
        let steps = dependencies(unsigned, preparation, cells, &writers)?;
        authority.authorize(preparation, unsigned, &writers)?;
        let id = canonical_hash(
            SESSION_PROFILE,
            &(
                PROFILE,
                cellscript_artifact_checker::transcript::resolved::PROFILE,
                preparation,
                &preparation.signing_materialization,
                &writers,
                &steps,
            ),
        )?;
        Ok(Self {
            authority,
            preparation,
            unsigned,
            cells,
            writers,
            steps,
            id,
            proof_session: None,
            candidate: unsigned.clone(),
            accepted: Vec::new(),
        })
    }

    fn response(&self, index: usize) -> Option<&Response> {
        self.accepted.iter().find(|r| r.request.writer == index)
    }

    fn request(&self, i: usize, tx: &TransactionView) -> Result<Request> {
        let writer = self.writers.get(i).context("unknown writer")?;
        let mut predecessors = Vec::new();
        let step = &self.steps[i];
        for &j in &step.predecessors {
            let predecessor = self.response(j).context("predecessor missing")?;
            predecessors.push((j, hash_hex(&predecessor.seal)));
        }
        let (transcript, descriptor, message) = match &writer.transcript {
            SigningPlan::Packed(plan) => {
                let data = tx.data();
                let transcript =
                    plan.resolve(&data, &self.writers, |j| Ok(self.response(j).context("unresolved seal width")?.seal.len()))?;
                step.input_bytes.check(transcript.input_bytes()?)?;
                let descriptor = transcript.descriptor_hash()?;
                let message = transcript.evaluate(data.as_slice())?;
                (RequestTranscript::Packed(transcript), descriptor, message)
            }
            SigningPlan::Lock { lock_hash, profile } => {
                let review = lock::resolve(tx, self.preparation, self.cells, *lock_hash, profile)?;
                step.input_bytes.check(MessageBounds::lock(&review.coverage, &[])?.minimum)?;
                (
                    RequestTranscript::Lock(Box::new(review.coverage)),
                    review.descriptor,
                    SigningMessage::Blake2b256 { digest: review.digest },
                )
            }
        };
        let session = if i == 0 { self.proof_session.as_ref().unwrap_or(&self.id) } else { &self.id };
        Ok(Request { session: session.clone(), writer: i, descriptor, message, transcript, predecessors })
    }

    /// Requests in a wave may be fulfilled in any order.
    pub fn ready(&self) -> Result<Vec<Request>> {
        self.authority.authorize(self.preparation, self.unsigned, &self.writers)?;
        for response in &self.accepted {
            self.recheck(&self.candidate, response)?;
        }
        self.steps
            .iter()
            .enumerate()
            .filter(|(i, step)| self.response(*i).is_none() && step.predecessors.iter().all(|&j| self.response(j).is_some()))
            .map(|(i, _)| self.request(i, &self.candidate))
            .collect()
    }

    pub fn preparation(&self) -> &ProtocolBundleReadyToSignEvidence {
        self.preparation
    }

    pub fn unsigned(&self) -> &TransactionView {
        self.unsigned
    }

    pub fn writers(&self) -> &[Writer] {
        &self.writers
    }

    pub fn writer(&self, index: usize) -> Option<&Writer> {
        self.writers.get(index)
    }

    /// A partial candidate has no chain or authorization evidence.
    pub fn candidate(&self) -> &TransactionView {
        &self.candidate
    }

    pub fn responses(&self) -> &[Response] {
        &self.accepted
    }

    fn rebuild(&self, additional: &Response) -> Result<TransactionView> {
        let mut witnesses: Vec<_> = self.unsigned.witnesses().into_iter().collect();
        let mut edits =
            self.accepted.iter().chain([additional]).map(|r| (&self.writers[r.request.writer].seal, &r.seal)).collect::<Vec<_>>();
        // Apply from the end so earlier positions keep their original coordinates.
        edits.sort_by_key(|(s, _)| (s.slot, std::cmp::Reverse(s.offset)));
        for group in edits.chunk_by(|a, b| a.0.slot == b.0.slot) {
            let slot = group[0].0.slot as usize;
            let field = &group[0].0.field;
            let raw = self.unsigned.witnesses().get(slot).context("missing witness slot")?.raw_data();
            let mut payload = field.payload(&raw)?.to_vec();
            for (seal, value) in group {
                let start = seal.offset as usize;
                payload.splice(start..start + seal.placeholder as usize, value.iter().copied());
            }
            witnesses[slot] = match field {
                SealField::Raw { .. } => Bytes::from(payload).pack(),
                SealField::Lock {} => {
                    WitnessArgs::from_slice(&raw)?.as_builder().lock(Some(Bytes::from(payload)).pack()).build().as_bytes().pack()
                }
            };
        }
        Ok(self.unsigned.as_advanced_builder().set_witnesses(witnesses).build())
    }

    fn recheck(&self, candidate: &TransactionView, response: &Response) -> Result<()> {
        let i = response.request.writer;
        ensure!(self.request(i, candidate)? == response.request, "changed signing request");
        self.authority.verify(&self.writers[i], response, candidate)
    }

    fn proposed(&self, response: &Response) -> Result<TransactionView> {
        self.authority.authorize(self.preparation, self.unsigned, &self.writers)?;
        let i = response.request.writer;
        ensure!(self.response(i).is_none(), "writer already filled");
        ensure!(self.request(i, &self.candidate)? == response.request, "stale signing request");
        self.writers[i].seal.check_length(&response.seal)?;
        let next = self.rebuild(response)?;
        for r in self.accepted.iter().chain([response]) {
            self.recheck(&next, r)?;
        }
        Ok(next)
    }

    /// An unsuccessful stage leaves all accepted bytes and requests intact.
    pub fn submit(&mut self, response: Response) -> Result<()> {
        let next = self.proposed(&response)?;
        self.candidate = next;
        self.accepted.push(response);
        Ok(())
    }

    /// Final application verification and a layout receipt for these exact bytes.
    pub fn finish(self) -> Result<Finalized> {
        self.finalize(None)
    }
}
