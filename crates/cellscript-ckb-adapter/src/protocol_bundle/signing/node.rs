// SPDX-License-Identifier: MIT
//! Keep the node, admitted materialization and finalized bytes together.
//! A serialized observation cannot advance an RPC stage.
use super::Finalized;
use crate::protocol_bundle::{pool_execution, signed_group_execution, submission_for_bytes};
use crate::recovery::{ProtocolBundleRecovery, RecoverySubmissionSnapshot};
use crate::{
    CkbSdkAcceptance, ProtocolBundleMaterializationEvidence, ProtocolBundleSignedDryRunEvidence, ProtocolBundleSubmissionEvidence,
    ProtocolBundleTxPoolEvidence,
};
use anyhow::{ensure, Result};
use ckb_jsonrpc_types::{EntryCompleted, EstimateCycles};
use ckb_sdk::CkbRpcClient;
use ckb_types::{core::TransactionView, H256};

// The adapter supplies the client. Tests can model a node changing its
// network between calls without exposing a public receipt constructor.
pub(crate) trait SigningNode {
    fn network(&self) -> Result<(String, String)>;
    fn estimate(&self, tx: &TransactionView) -> Result<EstimateCycles>;
    fn pool(&self, tx: &TransactionView) -> Result<EntryCompleted>;
    fn send(&self, tx: &TransactionView) -> Result<H256>;
}

impl SigningNode for CkbRpcClient {
    fn network(&self) -> Result<(String, String)> {
        let consensus = self.get_consensus()?;
        Ok((consensus.id, format!("0x{}", hex::encode(consensus.genesis_hash.as_bytes()))))
    }

    fn estimate(&self, tx: &TransactionView) -> Result<EstimateCycles> {
        Ok(CkbSdkAcceptance::new(self).estimate_cycles(tx)?)
    }

    fn pool(&self, tx: &TransactionView) -> Result<EntryCompleted> {
        Ok(CkbSdkAcceptance::new(self).test_tx_pool_accept(tx)?)
    }

    fn send(&self, tx: &TransactionView) -> Result<H256> {
        Ok(CkbSdkAcceptance::new(self).send_transaction(tx)?)
    }
}

struct BoundTransaction<'a> {
    signed: &'a Finalized,
    materialization: &'a ProtocolBundleMaterializationEvidence,
    node: &'a dyn SigningNode,
}

impl BoundTransaction<'_> {
    fn check_network(&self) -> Result<()> {
        let (chain, genesis) = self.node.network()?;
        ensure!(
            chain == self.materialization.network_chain_id && genesis == self.materialization.network_genesis_hash,
            "signing session and connected CKB network differ"
        );
        Ok(())
    }
}

/// Successful aggregate execution on this node. Pool admission is pending.
pub struct Executed<'a> {
    bound: BoundTransaction<'a>,
    evidence: ProtocolBundleSignedDryRunEvidence,
}

/// The node accepted the exact signed transaction in test_tx_pool_accept.
/// Submission requires an explicit call and consumes this value.
pub struct PoolAccepted<'a> {
    execution: Executed<'a>,
    evidence: ProtocolBundleTxPoolEvidence,
}

impl Finalized {
    pub(crate) fn dry_run<'a>(
        &'a self,
        materialization: &'a ProtocolBundleMaterializationEvidence,
        node: &'a dyn SigningNode,
    ) -> Result<Executed<'a>> {
        self.check_materialization(materialization)?;
        ensure!(materialization.script_groups.iter().any(|g| g.direct_script_group), "no direct Script Group for signed dry-run");
        let bound = BoundTransaction { signed: self, materialization, node };
        bound.check_network()?;
        let estimate = node.estimate(self.transaction())?;
        let r = self.receipt();
        let evidence = signed_group_execution(
            materialization,
            &r.signed_serialized_transaction_hash,
            r.signed_serialized_transaction_size_bytes,
            &estimate,
        )?;
        Ok(Executed { bound, evidence })
    }
}

impl<'a> Executed<'a> {
    pub fn evidence(&self) -> &ProtocolBundleSignedDryRunEvidence {
        &self.evidence
    }

    pub fn signed(&self) -> &Finalized {
        self.bound.signed
    }

    pub fn test_tx_pool_accept(self) -> Result<PoolAccepted<'a>> {
        self.bound.check_network()?;
        let reply = self.bound.node.pool(self.signed().transaction())?;
        let evidence = pool_execution(self.bound.materialization, &self.evidence, &reply)?;
        Ok(PoolAccepted { execution: self, evidence })
    }
}

impl<'a> PoolAccepted<'a> {
    pub fn evidence(&self) -> &ProtocolBundleTxPoolEvidence {
        &self.evidence
    }

    pub fn execution(&self) -> &Executed<'a> {
        &self.execution
    }

    /// Persist the original attempt before sending. The callback must
    /// durably install the snapshot and return the independently protected
    /// snapshot commitment. An error before dispatch leaves the signed
    /// attempt available for an exact persistence retry. Once dispatch
    /// begins any uncertain result requires observation of this transaction.
    pub fn submit_with_recovery(
        self,
        recovery: &mut ProtocolBundleRecovery,
        persist: impl FnOnce(&RecoverySubmissionSnapshot) -> Result<String>,
    ) -> Result<ProtocolBundleSubmissionEvidence> {
        recovery.bind_signing_admission(&self)?;
        let snapshot = recovery.submission_snapshot(self.evidence())?;
        let expected = snapshot.commitment()?;
        ensure!(persist(&snapshot)? == expected, "persistence acknowledged another signing attempt");
        recovery.begin_submission(self.evidence())?;
        let result = self.submit().and_then(|ack| {
            recovery.submitted(&ack)?;
            Ok(ack)
        });
        if result.is_err() {
            recovery.submission_unknown()?;
        }
        result
    }

    /// Persist the transaction and receipt before this call. A transport
    /// failure can leave submission unresolved. Follow the original hash.
    pub fn submit(self) -> Result<ProtocolBundleSubmissionEvidence> {
        let bound = self.execution.bound;
        bound.check_network()?;
        let signed = bound.signed.transaction();
        let reported = bound.node.send(signed)?;
        submission_for_bytes(signed, &bound.materialization.bundle_hash, &self.evidence, &reported)
    }
}
