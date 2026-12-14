// SPDX-License-Identifier: MIT
//! Bind a prepared recovery attempt to the witness writer that produced it.
//! A session uses its local pool acceptance, never SDK unlocker evidence.
use super::*;
use crate::signing::PoolAccepted;
use anyhow::ensure;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Approval {
    Sdk(ProtocolBundleSignedTransactionEvidence),
    Session { receipt: String, pool: ProtocolBundleTxPoolEvidence },
}

#[derive(Debug, Clone)]
pub(super) struct SignedAttempt {
    pub(super) transaction: TransactionView,
    approval: Approval,
}

impl SignedAttempt {
    pub(super) fn sdk(transaction: &TransactionView, evidence: &ProtocolBundleSignedTransactionEvidence) -> Self {
        Self { transaction: transaction.clone(), approval: Approval::Sdk(evidence.clone()) }
    }

    pub(super) fn expected_submission(&self, pool: &ProtocolBundleTxPoolEvidence) -> Result<ProtocolBundleSubmissionEvidence> {
        let hash = H256::from_slice(self.transaction.hash().as_slice())?;
        match &self.approval {
            Approval::Sdk(evidence) => protocol_bundle_submission_evidence(&self.transaction, evidence, pool, &hash),
            Approval::Session { pool: bound, .. } => {
                ensure!(bound == pool, "recovery pool evidence differs from the admitted signing session");
                crate::protocol_bundle::submission_for_bytes(&self.transaction, &bound.bundle_hash, pool, &hash)
            }
        }
    }

    pub(super) fn journal_signing(&self, materialization: &ProtocolBundleMaterializationEvidence) -> JournalSigning {
        match &self.approval {
            Approval::Sdk(_) => JournalSigning::Sdk { frozen: materialization.frozen_witness_indexes.clone() },
            Approval::Session { receipt, .. } => JournalSigning::SigningSession { receipt: receipt.clone() },
        }
    }
}

impl ProtocolBundleRecovery {
    /// Called on a local admission before persisting the write-ahead record.
    /// Persistence may be retried with the same receipt and admitted bytes.
    pub(crate) fn bind_signing_admission(&mut self, accepted: &PoolAccepted<'_>) -> Result<()> {
        ensure!(
            matches!(self.state, RecoveryState::Prepared | RecoveryState::Signed),
            "recovery signing admission requires a prepared attempt or an exact persistence retry"
        );
        let attempt = self.attempt.as_mut().expect("prepared attempt");
        let finalized = accepted.execution().signed();
        finalized.check_materialization(&attempt.materialization)?;
        finalized.check_preparation(&attempt.preparation)?;
        let receipt = finalized.receipt();
        ensure!(
            receipt.unsigned_serialized_transaction_hash == transaction_bytes_hash(&attempt.unsigned)
                && finalized.transaction().data().raw().as_slice() == attempt.unsigned.data().raw().as_slice(),
            "recovery admission differs from the original transaction"
        );
        let pool = accepted.evidence();
        let signed = SignedAttempt {
            transaction: finalized.transaction().clone(),
            approval: Approval::Session { receipt: receipt.commitment()?, pool: pool.clone() },
        };
        signed.expected_submission(pool)?;
        if let Some(prior) = &attempt.signed {
            ensure!(
                prior.approval == signed.approval && prior.transaction.data().as_slice() == signed.transaction.data().as_slice(),
                "recovery cannot replace the original signing approval"
            );
        } else {
            attempt.signed = Some(signed);
        }
        self.state = RecoveryState::Signed;
        Ok(())
    }
}
