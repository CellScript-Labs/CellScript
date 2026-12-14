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

/// A writer's original reservation and its current location. A missing
/// hash denotes an unfilled reservation, including when a signature could
/// itself consist entirely of zero bytes. Offsets count from byte zero.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SealPlacement {
    pub writer: usize,
    pub reservation: Seal,
    pub unsigned_packed_offset: u32,
    pub payload_offset: u32,
    pub packed_offset: u32,
    pub length: u32,
    pub seal_hash: Option<String>,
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
        let mut approvals = Vec::with_capacity(self.writers.len());
        for position in self.reconcile(self.writers.len())? {
            let writer = &self.writers[position.writer];
            let response = self.response(position.writer).context("missing writer response")?;
            approvals.push(SealReceipt {
                writer: position.writer,
                owner: writer.owner,
                verifier: writer.verifier,
                executable: writer.executable,
                request: response.request.commitment()?,
                descriptor: response.request.descriptor.clone(),
                predecessors: response.request.predecessors.clone(),
                reservation: position.reservation,
                payload_offset: position.payload_offset,
                packed_offset: position.packed_offset,
                length: position.length,
                seal_hash: position.seal_hash.context("unfilled signing reservation")?,
            });
        }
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
    pub(super) fn reconcile(&self, visible: usize) -> Result<Vec<SealPlacement>> {
        // Before route selection only the common writer has authority.
        // Everything else must still match the original transaction.
        let visible_writers = self.writers.get(..visible).context("unknown signing writer")?;
        ensure!(self.accepted.iter().all(|r| r.request.writer < visible), "approval outside the selected route");
        let unsigned = self.unsigned.data();
        let signed = self.candidate.data();
        ensure!(unsigned.raw().as_slice() == signed.raw().as_slice(), "changed raw transaction");
        let before = unsigned.as_reader().witnesses();
        let after = signed.as_reader().witnesses();
        ensure!(before.len() == after.len(), "changed witness count");
        let mut writers: Vec<_> = visible_writers.iter().enumerate().collect();
        writers.sort_by_key(|(_, w)| (w.seal.slot, w.seal.offset));
        let mut pending = writers.into_iter().peekable();
        let mut placements = Vec::with_capacity(visible);
        for slot in 0..before.len() {
            let original = before.get(slot).context("missing original witness")?.raw_data();
            let current = after.get(slot).context("missing candidate witness")?.raw_data();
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
                ensure!(&seal.field == field, "inconsistent signing field at witness {slot}");
                let reserved_end = seal.offset.checked_add(seal.placeholder).context("reservation overflow")? as usize;
                let placeholder = source.get(seal.offset as usize..reserved_end).context("short signing reservation")?;
                let response = self.response(i);
                let expected = response.map_or(placeholder, |r| r.seal.as_slice());
                let gap = source.get(src..seal.offset as usize).context("invalid reservation order")?;
                let start = dst.checked_add(gap.len()).context("seal offset overflow")?;
                let end = start.checked_add(expected.len()).context("seal length overflow")?;
                ensure!(target.get(dst..start) == Some(gap), "changed prefix before writer {i}");
                let bytes = target.get(start..end).context("short candidate seal")?;
                ensure!(bytes == expected, "changed seal for writer {i}");
                placements.push(SealPlacement {
                    writer: i,
                    reservation: seal.clone(),
                    unsigned_packed_offset: packed_offset(unsigned.as_slice(), placeholder)?,
                    payload_offset: start.try_into()?,
                    packed_offset: packed_offset(signed.as_slice(), bytes)?,
                    length: bytes.len().try_into()?,
                    seal_hash: response.map(|_| hash_hex(bytes)),
                });
                src = reserved_end;
                dst = end;
            }
            ensure!(source.get(src..) == Some(&target[dst..]), "changed suffix at witness {slot}");
        }
        ensure!(pending.next().is_none(), "unplaced signing reservation");
        placements.sort_by_key(|row| row.writer);
        Ok(placements)
    }
}

fn packed_offset(transaction: &[u8], bytes: &[u8]) -> Result<u32> {
    let offset = (bytes.as_ptr() as usize).checked_sub(transaction.as_ptr() as usize).context("seal before transaction")?;
    ensure!(transaction.get(offset..).is_some_and(|tail| bytes.len() <= tail.len()), "seal outside transaction");
    Ok(offset.try_into()?)
}
