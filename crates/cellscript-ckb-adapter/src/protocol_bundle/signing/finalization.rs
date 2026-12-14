// SPDX-License-Identifier: MIT
//! Reconcile the original reservations with the final packed transaction.
//! Application verification and successful node execution are separate steps.
use super::{canonical_hash, hash_hex, Authority, ProtocolBundleReadyToSignEvidence, Seal, SealField, Session};
use crate::protocol_bundle::{signing_materialization_hash, ProtocolBundleMaterializationEvidence};
use anyhow::{ensure, Context, Result};
use ckb_types::{core::TransactionView, packed::WitnessArgsReader, prelude::*};
use serde::Serialize;

pub const RECEIPT_PROFILE: &str = "cellscript-signing-receipt-v1";

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct RouteSelection {
    pub proof_session: String,
    pub route: usize,
}

/// A writer's original reservation and the actual interval occupied by its
/// approval. The request commitment includes its message and predecessors.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SealReceipt {
    pub writer: usize,
    pub owner: [u8; 32],
    pub verifier: [u8; 32],
    pub executable: [u8; 32],
    pub request: String,
    pub descriptor: String,
    pub predecessors: Vec<(usize, String)>,
    pub reservation: Seal,
    pub payload_offset: u32,
    pub packed_offset: u32,
    pub length: u32,
    pub seal_hash: String,
}

/// Auditable host output. It contains neither the direct message nor any
/// signature bytes. Only the local Finalized value can advance to dry-run.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SigningReceipt {
    pub schema: &'static str,
    pub state: &'static str,
    pub session: String,
    pub selection: Option<RouteSelection>,
    pub materialization: String,
    pub artifact_assurance: &'static str,
    pub bundle_hash: String,
    pub network_chain_id: String,
    pub network_genesis_hash: String,
    pub raw_transaction_hash: String,
    pub unsigned_serialized_transaction_hash: String,
    pub signed_serialized_transaction_hash: String,
    pub signed_serialized_transaction_size_bytes: usize,
    /// In writer order, independent of slot order and submission order.
    pub approvals: Vec<SealReceipt>,
}

impl SigningReceipt {
    pub fn commitment(&self) -> Result<String> {
        Ok(canonical_hash(RECEIPT_PROFILE, self)?)
    }
}

pub struct Finalized {
    transaction: TransactionView,
    receipt: SigningReceipt,
    preparation: String,
}

impl Finalized {
    pub fn receipt(&self) -> &SigningReceipt {
        &self.receipt
    }

    pub fn transaction(&self) -> &TransactionView {
        &self.transaction
    }

    pub fn into_transaction(self) -> TransactionView {
        self.transaction
    }

    pub(crate) fn check_preparation(&self, preparation: &ProtocolBundleReadyToSignEvidence) -> Result<()> {
        preparation.validate_identity()?;
        ensure!(preparation.signing_identity == self.preparation, "recovery preparation differs from signing session");
        Ok(())
    }

    pub(crate) fn check_materialization(&self, materialization: &ProtocolBundleMaterializationEvidence) -> Result<()> {
        let r = &self.receipt;
        ensure!(
            materialization.signing_materialization == r.materialization
                && signing_materialization_hash(materialization)? == r.materialization
                && materialization.artifact_assurance == r.artifact_assurance
                && materialization.bundle_hash == r.bundle_hash
                && materialization.network_chain_id == r.network_chain_id
                && materialization.network_genesis_hash == r.network_genesis_hash
                && materialization.raw_transaction_hash == r.raw_transaction_hash
                && materialization.serialized_transaction_hash == r.unsigned_serialized_transaction_hash,
            "signing materialization changed after admission"
        );
        Ok(())
    }
}

impl<A: Authority> Session<'_, A> {
    pub(super) fn finalize(self, route: Option<usize>) -> Result<Finalized> {
        ensure!(self.accepted.len() == self.writers.len(), "partial signing session");
        let selection = match (&self.proof_session, route) {
            (Some(proof), Some(route)) => Some(RouteSelection { proof_session: proof.clone(), route }),
            (None, None) => None,
            _ => anyhow::bail!("inconsistent proof route"),
        };
        self.authority.authorize(self.preparation, self.unsigned, &self.writers)?;
        for response in &self.accepted {
            self.recheck(&self.candidate, response)?;
        }
        let approvals = self.reconcile()?;
        self.authority.verify_final(self.preparation, &self.candidate)?;
        let p = self.preparation;
        let signed = self.candidate.data();
        ensure!(
            format!("0x{}", hex::encode(signed.calc_tx_hash().as_slice())) == p.raw_transaction_hash,
            "signed transaction differs from the prepared raw hash"
        );
        let receipt = SigningReceipt {
            schema: RECEIPT_PROFILE,
            state: "application-verified",
            session: self.id,
            selection,
            materialization: p.signing_materialization.clone(),
            artifact_assurance: p.artifact_assurance,
            bundle_hash: p.bundle_hash.clone(),
            network_chain_id: p.network_chain_id.clone(),
            network_genesis_hash: p.network_genesis_hash.clone(),
            raw_transaction_hash: p.raw_transaction_hash.clone(),
            unsigned_serialized_transaction_hash: p.unsigned_serialized_transaction_hash.clone(),
            signed_serialized_transaction_hash: hash_hex(signed.as_slice()),
            signed_serialized_transaction_size_bytes: signed.as_slice().len(),
            approvals,
        };
        Ok(Finalized { transaction: self.candidate, receipt, preparation: p.signing_identity.clone() })
    }

    // Rebuild applies edits back to front. Independently walk both payloads
    // forwards so the actual displacement follows from the preserved gaps.
    fn reconcile(&self) -> Result<Vec<SealReceipt>> {
        let unsigned = self.unsigned.data();
        let signed = self.candidate.data();
        ensure!(unsigned.raw().as_slice() == signed.raw().as_slice(), "changed raw transaction");
        let before = unsigned.as_reader().witnesses();
        let after = signed.as_reader().witnesses();
        ensure!(before.len() == after.len(), "changed witness count");
        let mut writers: Vec<_> = self.writers.iter().enumerate().collect();
        writers.sort_by_key(|(_, w)| (w.seal.slot, w.seal.offset));
        let mut pending = writers.into_iter().peekable();
        let mut approvals = Vec::with_capacity(self.writers.len());
        for slot in 0..before.len() {
            let original = before.get(slot).context("missing original witness")?.raw_data();
            let current = after.get(slot).context("missing final witness")?.raw_data();
            let Some(&(_, first)) = pending.peek().filter(|(_, w)| w.seal.slot as usize == slot) else {
                ensure!(original == current, "changed unowned witness {slot}");
                continue;
            };
            let field = &first.seal.field;
            if matches!(field, SealField::Lock {}) {
                let a = WitnessArgsReader::from_slice(original)?;
                let b = WitnessArgsReader::from_slice(current)?;
                ensure!(
                    a.input_type().as_slice() == b.input_type().as_slice() && a.output_type().as_slice() == b.output_type().as_slice(),
                    "changed non-Lock fields at witness {slot}"
                );
            }
            let source = field.payload(original)?;
            let target = field.payload(current)?;
            let mut src = 0;
            let mut dst = 0usize;
            while let Some((i, writer)) = pending.next_if(|(_, w)| w.seal.slot as usize == slot) {
                let seal = &writer.seal;
                let response = self.response(i).context("missing writer response")?;
                let gap = source.get(src..seal.offset as usize).context("invalid reservation order")?;
                let start = dst.checked_add(gap.len()).context("seal offset overflow")?;
                let end = start.checked_add(response.seal.len()).context("seal length overflow")?;
                ensure!(target.get(dst..start) == Some(gap), "changed prefix before writer {i}");
                let bytes = target.get(start..end).context("short final seal")?;
                ensure!(bytes == response.seal.as_slice(), "changed seal for writer {i}");
                let packed =
                    (bytes.as_ptr() as usize).checked_sub(signed.as_slice().as_ptr() as usize).context("seal outside transaction")?;
                approvals.push(SealReceipt {
                    writer: i,
                    owner: writer.owner,
                    verifier: writer.verifier,
                    executable: writer.executable,
                    request: response.request.commitment()?,
                    descriptor: response.request.descriptor.clone(),
                    predecessors: response.request.predecessors.clone(),
                    reservation: seal.clone(),
                    payload_offset: start.try_into()?,
                    packed_offset: packed.try_into()?,
                    length: bytes.len().try_into()?,
                    seal_hash: hash_hex(bytes),
                });
                src = seal.offset.checked_add(seal.placeholder).context("reservation overflow")? as usize;
                dst = end;
            }
            ensure!(source.get(src..) == Some(&target[dst..]), "changed suffix at witness {slot}");
        }
        ensure!(pending.next().is_none(), "unplaced signing reservation");
        approvals.sort_by_key(|row| row.writer);
        Ok(approvals)
    }
}
