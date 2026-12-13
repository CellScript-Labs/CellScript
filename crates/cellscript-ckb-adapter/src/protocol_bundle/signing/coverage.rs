// SPDX-License-Identifier: MIT
//! Resolve signing coverage for an exactly materialized transaction and its prepared session.
//! Application policy authenticates the bundle, observations and chosen
//! profile. No writer, signature, VM or live-node claim follows from review.
use super::super::{
    canonical_hash, validate_materialized_transaction, ProtocolBundleLiveCellObservation, ProtocolBundleMaterializationEvidence,
};
use super::{SigningSites, SigningTranscript};
use anyhow::{ensure, Result};
use cellscript_artifact_checker::{
    code_origin::SuppliedInputCell,
    transcript::{resolved, Operation},
};
use ckb_types::{core::TransactionView, prelude::*};
use serde::Serialize;

pub use resolved::{Column, Coverage, Field, Frame, IndexRange, Profile, Review, Segment, Source, Update, WitnessRange};

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct BundleReview {
    pub binding: String,
    pub message: Review,
}

/// Supply observations in raw input order. Always rebuild the review from the
/// final bytes and compare against a trusted materialization. This path can
/// inspect frozen raw slots but cannot reinterpret them as writable fields.
pub fn review(
    tx: &TransactionView,
    materialization: &ProtocolBundleMaterializationEvidence,
    cells: &[ProtocolBundleLiveCellObservation],
    lock_hash: [u8; 32],
    profile: Profile,
) -> Result<BundleReview> {
    checked_review(tx, materialization, cells, |packed, inputs| Ok(resolved::review(packed, inputs, lock_hash, profile)?))
}

/// The caller selects the branch and authenticates every dynamic operand.
/// The raw operation supplies its own projection and personalization.
pub enum LockInput<'a> {
    RawWithoutCellDeps,
    Packed { profile: Profile, arguments: &'a SigningTranscript },
}

/// The resolved descriptor describes field origins. The separate operation
/// descriptor records direct reads, framing and local values at the site.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct LockReview {
    pub binding: String,
    pub artifact: String,
    pub index: usize,
    pub operation_descriptor: String,
    pub resolved: BundleReview,
}

impl SigningSites {
    /// Recheck this exact materialization against an admitted Lock builder.
    /// The selected Script comes from the binding. No lookup by digest or
    /// fallback from a typed operation to an unbound message is allowed.
    pub fn review_lock(
        &self,
        index: usize,
        tx: &TransactionView,
        materialization: &ProtocolBundleMaterializationEvidence,
        cells: &[ProtocolBundleLiveCellObservation],
        input: LockInput<'_>,
    ) -> Result<LockReview> {
        let (operation, lock, artifact) = self.lock_site(materialization, index)?;
        let (resolved, operation_descriptor) = match (operation, input) {
            (Operation::RawWithoutCellDeps(site), LockInput::RawWithoutCellDeps) => {
                let resolved =
                    checked_review(tx, materialization, cells, |packed, inputs| Ok(site.review_lock(packed, inputs, lock)?))?;
                let descriptor = resolved.message.descriptor.clone();
                (resolved, descriptor)
            }
            (Operation::Packed(site), LockInput::Packed { profile, arguments }) => {
                let resolved = checked_review(tx, materialization, cells, |packed, inputs| {
                    Ok(resolved::review_packed_site(packed, inputs, lock, profile, site, arguments)?)
                })?;
                (resolved, arguments.descriptor_hash()?)
            }
            _ => anyhow::bail!("wrong message kind for selected Lock operation"),
        };
        let binding = canonical_hash(
            "cellscript-bundle-lock-operation-v1",
            &(&resolved.binding, artifact, index, operation, &operation_descriptor),
        )?;
        Ok(LockReview { binding, artifact: artifact.to_owned(), index, operation_descriptor, resolved })
    }
}

fn checked_review(
    tx: &TransactionView,
    materialization: &ProtocolBundleMaterializationEvidence,
    cells: &[ProtocolBundleLiveCellObservation],
    evaluate: impl FnOnce(&[u8], &[SuppliedInputCell<'_>]) -> Result<Review>,
) -> Result<BundleReview> {
    validate_materialized_transaction(tx, materialization, "signing coverage")?;
    let message = checked_message(tx, &materialization.live_input_expectations, cells, evaluate)?;
    let binding = canonical_hash(
        "cellscript-bundle-lock-review-v1",
        &(
            &materialization.bundle_hash,
            materialization.artifact_assurance,
            &materialization.network_chain_id,
            &materialization.network_genesis_hash,
            &message.packed_hash,
            &message.descriptor,
            message.digest,
        ),
    )?;
    Ok(BundleReview { binding, message })
}

// A session can change authorized seals after preparation. Recheck the live
// inputs and current message without claiming the signed bytes are unsigned.
pub(super) fn checked_message(
    tx: &TransactionView,
    expectations: &[super::super::ProtocolBundleLiveInputExpectation],
    cells: &[ProtocolBundleLiveCellObservation],
    evaluate: impl FnOnce(&[u8], &[SuppliedInputCell<'_>]) -> Result<Review>,
) -> Result<Review> {
    ensure!(cells.len() <= resolved::MAX_INPUTS && cells.len() == expectations.len(), "incomplete or oversized signing input set");
    ensure!(tx.data().as_slice().len() <= resolved::MAX_BYTES, "oversized signing transaction");
    ensure!(tx.data().calc_tx_hash() == tx.hash(), "cached transaction hash differs from packed bytes");
    let inputs = observations(cells)?;
    let message = evaluate(tx.data().as_slice(), &inputs)?;
    ensure!(message.coverage.inputs.len() == cells.len(), "incomplete resolved signing coverage");
    for (i, ((cell, input), expected)) in cells.iter().zip(&message.coverage.inputs).zip(expectations).enumerate() {
        let index: u32 = cell.out_point.index().unpack();
        let capacity: u64 = cell.output.capacity().unpack();
        ensure!(
            expected.index as usize == i
                && expected.out_point_index == index
                && expected.out_point_tx_hash == format!("0x{}", hex::encode(cell.out_point.tx_hash().as_slice()))
                && expected.capacity_shannons == capacity
                && expected.cell_output_hash == format!("0x{}", input.output_hash)
                && expected.data_hash == format!("0x{}", input.data_hash),
            "resolved signing input {i} differs from materialization"
        );
    }
    Ok(message)
}

pub(super) fn observations(cells: &[ProtocolBundleLiveCellObservation]) -> Result<Vec<SuppliedInputCell<'_>>> {
    cells
        .iter()
        .map(|cell| {
            Ok(SuppliedInputCell {
                out_point: cell.out_point.as_slice().try_into()?,
                output: cell.output.as_slice(),
                data: &cell.data,
            })
        })
        .collect()
}
