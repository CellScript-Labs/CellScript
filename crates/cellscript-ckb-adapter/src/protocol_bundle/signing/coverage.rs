// SPDX-License-Identifier: MIT
//! Read-only coverage for an exactly materialized external transaction.
//! Application policy authenticates the bundle, observations and chosen
//! profile. No writer, signature, VM or live-node claim follows from review.
use super::super::{
    canonical_hash, validate_materialized_transaction, ProtocolBundleLiveCellObservation, ProtocolBundleMaterializationEvidence,
};
use anyhow::{ensure, Result};
use cellscript_artifact_checker::{code_origin::SuppliedInputCell, transcript::resolved};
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
    ensure!(
        cells.len() <= resolved::MAX_INPUTS && cells.len() == materialization.live_input_expectations.len(),
        "incomplete or oversized signing input set"
    );
    ensure!(tx.data().as_slice().len() <= resolved::MAX_BYTES, "oversized signing transaction");
    validate_materialized_transaction(tx, materialization, "signing coverage")?;
    ensure!(tx.data().calc_tx_hash() == tx.hash(), "cached transaction hash differs from packed bytes");
    let inputs = cells
        .iter()
        .map(|cell| {
            Ok(SuppliedInputCell {
                out_point: cell.out_point.as_slice().try_into()?,
                output: cell.output.as_slice(),
                data: &cell.data,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let message = resolved::review(tx.data().as_slice(), &inputs, lock_hash, profile)?;
    for (i, ((cell, input), expected)) in
        cells.iter().zip(&message.coverage.inputs).zip(&materialization.live_input_expectations).enumerate()
    {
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
