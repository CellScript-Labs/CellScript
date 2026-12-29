//! Packed CKB transaction materialization for checked ProtocolBundle reports.
//!
//! The compiler owns artifact admission and deterministic conflict checking.
//! This adapter module independently rechecks the resolved bundle hash, turns
//! the concrete portion of its transaction skeleton into Molecule values, and
//! attributes the resulting byte-identical transaction to each selected Script
//! Group. It performs no signing, RPC, or CKB-VM execution.

use anyhow::{bail, Context, Result};
use cellscript_artifact_checker::canonical_hash;
use ckb_hash::blake2b_256;
use ckb_jsonrpc_types::{EntryCompleted, EstimateCycles};
use ckb_sdk::core::TransactionBuilder;
use ckb_types::{
    bytes::Bytes,
    core::{Capacity, DepType, ScriptHashType, TransactionView},
    packed::{CellDep, CellInput, CellOutput, OutPoint, OutPointVec, Script, WitnessArgs},
    prelude::*,
    H256,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

mod selection;
pub mod signing;
mod witness;
use std::collections::BTreeSet;
use witness::WitnessWire;

const PROTOCOL_BUNDLE_SELECTION_SCHEMA: &str = "cellscript-protocol-bundle-v2";
const PROTOCOL_BUNDLE_SELECTION_REPORT_SCHEMA: &str = "cellscript-protocol-bundle-report-v2";
const PROTOCOL_BUNDLE_REPORT_SCHEMA: &str = "cellscript-protocol-bundle-report-v1";
const PROTOCOL_BUNDLE_SCHEMA: &str = "cellscript-protocol-bundle-v1";
const PROTOCOL_COMPILED_BUNDLE_SCHEMA: &str = "cellscript-protocol-bundle-compiled-v1";
const PROTOCOL_COMPILED_BUNDLE_REPORT_SCHEMA: &str = "cellscript-protocol-bundle-compiled-report-v1";
#[cfg(test)]
const PROTOCOL_BUNDLE_HASH_DOMAIN: &str = "cellscript-protocol-bundle-v1";
const PROTOCOL_BUNDLE_MATERIALIZATION_SCHEMA: &str = "cellscript-protocol-bundle-materialization-v1";
const DEPLOYMENT_LINE_ADMISSION_EVIDENCE_SCHEMA: &str = "cellscript-deployment-line-admission-evidence-v1";
const DEPLOYMENT_LINE_RECEIPT_SCHEMA: &str = "cellscript-deployment-line-receipt-v3";
const DEPLOYMENT_LINE_RECEIPT_VERSION: u32 = 3;
const DEPLOYMENT_LINE_VALUE_SCHEMA: &str = "cellscript-deployment-line-handle-value-v1";
const DEPLOYMENT_LINE_HANDLE_ENCODING: &str = "CSLINv1-fixed-386";
const DEPLOYMENT_LINE_HANDLE_BYTES: usize = 386;
const DEPLOYMENT_LINE_HANDLE_MAGIC: &[u8; 8] = b"CSLINv1\0";
const DEPLOYMENT_LINE_HANDLE_STATUS_OFFSET: usize = 10;
const DEPLOYMENT_LINE_HANDLE_STATUS_ACTIVE: u8 = 0;
const DEPLOYMENT_LINE_HANDLE_CLASS_OFFSET: usize = 8;
const DEPLOYMENT_LINE_HANDLE_ROLE_OFFSET: usize = 9;
const DEPLOYMENT_LINE_HANDLE_RESERVED_OFFSET: usize = 11;
const DEPLOYMENT_LINE_HANDLE_RESERVED_BYTES: usize = 5;
const DEPLOYMENT_LINE_HANDLE_SEQUENCE_OFFSET: usize = 16;
/// A line ends with the exact Script handle of the version it admits. The
/// runtime commits to those 202 bytes as much as to the header before them.
const DEPLOYMENT_LINE_HANDLE_EXACT_HANDLE_OFFSET: usize =
    DEPLOYMENT_LINE_HANDLE_BYTES - cellscript::script_handle::EXACT_SCRIPT_HANDLE_BYTES;
/// `CSHDLv1\0`, then the class byte and the role byte of the exact handle.
const EXACT_HANDLE_CLASS_OFFSET: usize = 8;
const EXACT_HANDLE_ROLE_OFFSET: usize = 9;
const DEPLOYMENT_LINE_HANDLE_ADMISSION_TYPE_HASH_OFFSET: usize = 152;
const DEPLOYMENT_LINE_COMMITMENT_MAGIC: &[u8; 7] = b"CSREGv1";
const CKB_TYPE_ID_CODE_HASH: [u8; 32] =
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, b'T', b'Y', b'P', b'E', b'_', b'I', b'D'];
const MAX_PROTOCOL_BUNDLE_REPORT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleIndexBinding {
    pub global_index: u32,
    pub group_index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleScriptGroupEvidence {
    pub artifact: String,
    pub entry_kind: String,
    pub entry: String,
    pub script_role: String,
    pub script_hash: String,
    pub direct_script_group: bool,
    pub input_indexes: Vec<ProtocolBundleIndexBinding>,
    pub output_indexes: Vec<ProtocolBundleIndexBinding>,
    pub code_cell_dep_index: u32,
    pub transaction_bytes_hash: String,
    pub execution: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleLiveInputExpectation {
    pub index: u32,
    pub out_point_tx_hash: String,
    pub out_point_index: u32,
    pub capacity_shannons: u64,
    pub cell_output_hash: String,
    pub data_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleCodeCellDepExpectation {
    pub artifact: String,
    pub transaction_cell_dep_index: u32,
    pub out_point_tx_hash: String,
    pub out_point_index: u32,
    pub dep_type: String,
    pub artifact_hash: String,
    pub script_code_hash: String,
    pub script_hash_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleDeploymentLineCellExpectation {
    pub artifact: String,
    pub cell_role: String,
    pub transaction_cell_dep_index: u32,
    pub out_point_tx_hash: String,
    pub out_point_index: u32,
    pub lock_script_hash: String,
    pub type_script_hash: String,
    pub data_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleMaterializationEvidence {
    // Captured from the report projection before exposing any public fields.
    #[serde(skip)]
    signing_materialization: String,
    // Private projection of the bundle hash preimage. Never accept these
    // identities from a serialized preparation or a wallet response.
    #[serde(skip)]
    signing_builders: Vec<signing::BuilderBinding>,
    /// Whole-slot protocol bytes must survive SDK signing unchanged.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) frozen_witness_indexes: BTreeSet<usize>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub exact_role_selections:
        std::collections::BTreeMap<String, Vec<cellscript_artifact_checker::cell_selection::transaction::Selection>>,
    pub schema: &'static str,
    pub state: &'static str,
    pub artifact_assurance: &'static str,
    pub bundle_hash: String,
    pub network_chain_id: String,
    pub network_genesis_hash: String,
    pub raw_transaction_hash: String,
    pub serialized_transaction_hash: String,
    pub serialized_transaction_size_bytes: usize,
    pub input_capacity_shannons: u64,
    pub output_capacity_shannons: u64,
    pub occupied_output_capacity_shannons: u64,
    pub fee_shannons: u64,
    pub capacity_source: &'static str,
    pub live_input_expectations: Vec<ProtocolBundleLiveInputExpectation>,
    pub code_cell_dep_expectations: Vec<ProtocolBundleCodeCellDepExpectation>,
    pub deployment_line_cell_expectations: Vec<ProtocolBundleDeploymentLineCellExpectation>,
    pub transaction_serialization: &'static str,
    pub script_groups: Vec<ProtocolBundleScriptGroupEvidence>,
    pub ckb_vm_execution: &'static str,
    pub chain_evidence: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleGroupDryRunEvidence {
    pub artifact: String,
    pub script_role: String,
    pub script_hash: String,
    pub transaction_bytes_hash: String,
    pub acceptance: String,
    pub cycles: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleDryRunEvidence {
    pub schema: &'static str,
    pub state: &'static str,
    pub bundle_hash: String,
    pub raw_transaction_hash: String,
    pub serialized_transaction_hash: String,
    pub serialized_transaction_size_bytes: usize,
    pub aggregate_cycles: u64,
    pub direct_script_group_count: usize,
    pub groups: Vec<ProtocolBundleGroupDryRunEvidence>,
    pub ckb_vm_execution: &'static str,
    pub cycle_attribution: &'static str,
    pub tx_pool_acceptance: bool,
    pub chain_evidence: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleLiveInputEvidence {
    pub index: u32,
    pub out_point_tx_hash: String,
    pub out_point_index: u32,
    pub capacity_shannons: u64,
    pub cell_output_hash: String,
    pub data_hash: String,
    pub status: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleLiveResolutionEvidence {
    pub schema: &'static str,
    pub state: &'static str,
    pub bundle_hash: String,
    pub raw_transaction_hash: String,
    pub serialized_transaction_hash: String,
    pub serialized_transaction_size_bytes: usize,
    pub network_chain_id: String,
    pub network_genesis_hash: String,
    pub inputs: Vec<ProtocolBundleLiveInputEvidence>,
    pub input_capacity_shannons: u64,
    pub output_capacity_shannons: u64,
    pub fee_shannons: u64,
    pub capacity_source: &'static str,
    pub chain_evidence: &'static str,
}

#[derive(Debug, Clone)]
pub struct ProtocolBundleLiveCellObservation {
    pub out_point: OutPoint,
    pub output: CellOutput,
    pub data: Bytes,
}

#[derive(Debug, Clone)]
pub struct ProtocolBundleCellDepObservation {
    pub transaction_cell_dep_index: u32,
    pub root: ProtocolBundleLiveCellObservation,
    pub dep_group_members: Vec<ProtocolBundleLiveCellObservation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleCodeCellEvidence {
    pub artifact: String,
    pub transaction_cell_dep_index: u32,
    pub dep_type: String,
    pub root_out_point_tx_hash: String,
    pub root_out_point_index: u32,
    pub root_data_hash: String,
    pub resolved_code_out_point_tx_hash: String,
    pub resolved_code_out_point_index: u32,
    pub artifact_hash: String,
    pub code_data_hash: String,
    pub script_code_hash: String,
    pub script_hash_type: String,
    pub status: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleDeploymentLineCellEvidence {
    pub artifact: String,
    pub cell_role: String,
    pub transaction_cell_dep_index: u32,
    pub out_point_tx_hash: String,
    pub out_point_index: u32,
    pub lock_script_hash: String,
    pub type_script_hash: String,
    pub data_hash: String,
    pub status: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleDependencyResolutionEvidence {
    pub schema: &'static str,
    pub state: &'static str,
    pub bundle_hash: String,
    pub raw_transaction_hash: String,
    pub serialized_transaction_hash: String,
    pub serialized_transaction_size_bytes: usize,
    pub network_chain_id: String,
    pub network_genesis_hash: String,
    pub cell_deps: Vec<ProtocolBundleCodeCellEvidence>,
    pub deployment_line_cells: Vec<ProtocolBundleDeploymentLineCellEvidence>,
    pub artifact_count: usize,
    pub deployment_line_count: usize,
    pub unique_cell_dep_count: usize,
    pub chain_evidence: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleReadyToSignEvidence {
    /// Private comparison against the state admitted before wallet dispatch.
    #[serde(skip)]
    signing_identity: String,
    /// Freeze the admitted groups, exact roles and chain alongside the
    /// unsigned bytes for transcript signing and subsequent node execution.
    #[serde(skip)]
    signing_materialization: String,
    /// Input commitments retained from the exact materialization for resolved signing.
    #[serde(skip)]
    signing_inputs: Vec<ProtocolBundleLiveInputExpectation>,
    #[serde(skip)]
    signing_builders: Vec<signing::BuilderBinding>,
    /// Whole-slot protocol bytes must survive SDK signing unchanged.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    frozen_witness_indexes: BTreeSet<usize>,
    pub schema: &'static str,
    pub state: &'static str,
    pub artifact_assurance: &'static str,
    pub bundle_hash: String,
    pub raw_transaction_hash: String,
    pub unsigned_serialized_transaction_hash: String,
    pub unsigned_serialized_transaction_size_bytes: usize,
    pub network_chain_id: String,
    pub network_genesis_hash: String,
    pub live_input_count: usize,
    pub verified_artifact_dependency_count: usize,
    pub verified_deployment_line_cell_count: usize,
    pub signing_authority: &'static str,
    pub chain_evidence: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleSignedTransactionEvidence {
    pub schema: &'static str,
    pub state: &'static str,
    pub artifact_assurance: &'static str,
    pub bundle_hash: String,
    pub raw_transaction_hash: String,
    pub unsigned_serialized_transaction_hash: String,
    pub signed_serialized_transaction_hash: String,
    pub signed_serialized_transaction_size_bytes: usize,
    pub witness_count: usize,
    pub changed_lock_witness_indexes: Vec<u32>,
    pub entry_witness_fields_preserved: bool,
    pub sdk_unlocker_count: usize,
    pub all_lock_groups_processed: bool,
    pub signature_verification: &'static str,
    pub chain_evidence: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleSignedDryRunEvidence {
    pub schema: &'static str,
    pub state: &'static str,
    pub bundle_hash: String,
    pub raw_transaction_hash: String,
    pub signed_serialized_transaction_hash: String,
    pub signed_serialized_transaction_size_bytes: usize,
    pub aggregate_cycles: u64,
    pub groups: Vec<ProtocolBundleGroupDryRunEvidence>,
    pub ckb_vm_execution: &'static str,
    pub cycle_attribution: &'static str,
    pub signature_verification: &'static str,
    pub tx_pool_acceptance: bool,
    pub chain_evidence: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleTxPoolEvidence {
    pub schema: &'static str,
    pub state: &'static str,
    pub bundle_hash: String,
    pub raw_transaction_hash: String,
    pub signed_serialized_transaction_hash: String,
    pub aggregate_dry_run_cycles: u64,
    pub tx_pool_cycles: u64,
    pub fee_shannons: u64,
    pub tx_pool_accepted: bool,
    pub chain_evidence: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleSubmissionEvidence {
    pub schema: &'static str,
    pub state: &'static str,
    pub bundle_hash: String,
    pub raw_transaction_hash: String,
    pub signed_serialized_transaction_hash: String,
    pub submitted_transaction_hash: String,
    pub tx_pool_accepted: bool,
    pub committed: bool,
    pub chain_evidence: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProtocolBundleConfirmationEvidence {
    pub schema: &'static str,
    pub state: &'static str,
    pub bundle_hash: String,
    pub raw_transaction_hash: String,
    pub signed_serialized_transaction_hash: String,
    pub submitted_transaction_hash: String,
    pub network_chain_id: String,
    pub network_genesis_hash: String,
    pub block_hash: String,
    pub block_number: u64,
    pub transaction_index: u32,
    pub observed_tip_hash: String,
    pub observed_tip_number: u64,
    pub confirmation_count: u64,
    pub required_confirmation_count: u64,
    pub reorgs_observed: u32,
    pub canonical_status: &'static str,
    pub confirmation_status: &'static str,
    pub finality_claim: &'static str,
    pub committed: bool,
    pub chain_evidence: &'static str,
}

#[derive(Debug, Deserialize)]
struct ReportWire {
    schema: String,
    status: String,
    bundle_hash: String,
    bundle: Value,
    #[serde(default)]
    conflicts: Vec<Value>,
    evidence: Value,
}

#[derive(Debug, Deserialize)]
struct BundleWire {
    schema: String,
    network: NetworkWire,
    artifacts: Vec<ArtifactWire>,
    #[serde(default)]
    deployment_lines: Vec<DeploymentLineAdmissionWire>,
    #[serde(default)]
    open_handles: Vec<cellscript_artifact_checker::code_origin::ResolvedOpenHandle>,
    transaction: TransactionWire,
    #[serde(default)]
    witnesses: Vec<witness::Claim>,
    #[serde(default)]
    roles: Vec<RoleWire>,
}

#[derive(Debug, Deserialize)]
struct DeploymentLineAdmissionWire {
    schema: String,
    version: u32,
    artifact: String,
    receipt: DeploymentLineReceiptWire,
    handle: DeploymentLineHandleWire,
    admission_cell: DeploymentLineCellWire,
    admission_cell_data: String,
    admission_cell_dep_index: u32,
    code_cell: DeploymentLineCellWire,
    code_cell_dep_index: u32,
}

#[derive(Debug, Deserialize)]
struct DeploymentLineReceiptWire {
    schema: String,
    version: u32,
    status: String,
    sequence: u64,
    admission_cell_type_hash: String,
    stable_script: ScriptWire,
    /// The exact version the line admits, as the compiler issued it.
    current_exact_receipt: cellscript::script_handle::ExactScriptHandleReceipt,
}

#[derive(Debug, Deserialize)]
struct DeploymentLineHandleWire {
    schema: String,
    version: u32,
    encoding: String,
    encoded: String,
}

#[derive(Debug, Deserialize)]
struct DeploymentLineCellWire {
    out_point: OutPointWire,
    lock: ScriptWire,
    type_script: ScriptWire,
    data_hash: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkWire {
    chain_id: String,
    genesis_hash: String,
}

#[derive(Debug, Deserialize)]
struct ArtifactWire {
    #[serde(default)]
    exact_role_contracts: Option<cellscript_artifact_checker::cell_selection::transaction::Catalog>,
    #[serde(default)]
    compiled_source_context: Option<String>,
    id: String,
    entry: EntryWire,
    script_role: ScriptRoleWire,
    deployment: DeploymentWire,
    artifact_hash: String,
    interface_hash: String,
    typed_semantics_hash: String,
    builder_manifest_hash: Option<String>,
    target_profile: String,
}

#[derive(Debug, Deserialize)]
struct EntryWire {
    kind: String,
    name: String,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ScriptRoleWire {
    Lock,
    Type,
    SpawnedVerifier,
}

#[derive(Debug, Deserialize)]
struct DeploymentWire {
    artifact_hash: String,
    script: ScriptWire,
    code_cell_dep: CellDepWire,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TransactionWire {
    version: u32,
    inputs: Vec<CellWire>,
    outputs: Vec<CellWire>,
    witnesses: Vec<WitnessWire>,
    cell_deps: Vec<CellDepWire>,
    header_deps: Vec<String>,
    fee_policy_hash: String,
    change_policy_hash: String,
    #[serde(default)]
    bounded_output_plan_evidence: Value,
    #[serde(default)]
    builder_assumption_evidence: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CellWire {
    cell_commitment: String,
    capacity: u64,
    lock: ScriptWire,
    #[serde(rename = "type", default)]
    type_script: Option<ScriptWire>,
    #[serde(default)]
    out_point: Option<OutPointWire>,
    #[serde(default)]
    since: Option<u64>,
    #[serde(default)]
    data: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WitnessArgsWire {
    #[serde(default)]
    lock: Option<String>,
    #[serde(default)]
    input_type: Option<String>,
    #[serde(default)]
    output_type: Option<String>,
    #[serde(default)]
    lock_bytes: Option<String>,
    #[serde(default)]
    input_type_bytes: Option<String>,
    #[serde(default)]
    output_type_bytes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptWire {
    code_hash: String,
    hash_type: String,
    args: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct OutPointWire {
    tx_hash: String,
    index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct CellDepWire {
    out_point: OutPointWire,
    dep_type: String,
}

#[derive(Debug, Deserialize)]
struct RoleWire {
    artifact: String,
    location: CellLocationWire,
    index: u32,
    #[serde(default)]
    ownership: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CellLocationWire {
    Input,
    Output,
}

/// Materialize a successful offline ProtocolBundle report into one packed CKB
/// transaction and a serialization evidence record.
///
/// The report must still carry `not-executed` runtime evidence. This function
/// verifies its canonical bundle hash, requires concrete input OutPoints and
/// output data, verifies every supplied witness commitment, preserves the
/// exact dependency/header/witness ordering, and proves that each selected
/// Lock or Type artifact belongs to a concrete Script Group in the transaction.
pub fn materialize_protocol_bundle_report(bytes: &[u8]) -> Result<(TransactionView, ProtocolBundleMaterializationEvidence)> {
    materialize_bundle_report(bytes, None)
}

/// Materialize ordinary composition using the expected bundle hash returned
/// by a trusted local source admission. The report cannot supply its own trust root.
pub fn materialize_compiled_protocol_bundle_report(
    bytes: &[u8],
    expected_compiled_hash: &str,
) -> Result<(TransactionView, ProtocolBundleMaterializationEvidence)> {
    materialize_bundle_report(bytes, Some(expected_compiled_hash))
}

fn materialize_bundle_report(
    bytes: &[u8],
    expected_compiled_hash: Option<&str>,
) -> Result<(TransactionView, ProtocolBundleMaterializationEvidence)> {
    if bytes.len() > MAX_PROTOCOL_BUNDLE_REPORT_BYTES {
        bail!("ProtocolBundle report exceeds {MAX_PROTOCOL_BUNDLE_REPORT_BYTES} bytes");
    }
    let report: ReportWire = serde_json::from_slice(bytes).context("failed to parse ProtocolBundle report")?;
    let compiled = expected_compiled_hash.is_some();
    validate_report_boundary(&report, compiled)?;
    let bundle_schema = if compiled {
        PROTOCOL_COMPILED_BUNDLE_SCHEMA
    } else if report.schema == PROTOCOL_BUNDLE_SELECTION_REPORT_SCHEMA {
        PROTOCOL_BUNDLE_SELECTION_SCHEMA
    } else {
        PROTOCOL_BUNDLE_SCHEMA
    };
    let expected_hash = canonical_hash(bundle_schema, &report.bundle)
        .map_err(|error| anyhow::anyhow!("failed to recompute ProtocolBundle hash: {error}"))?;
    if expected_hash != report.bundle_hash {
        bail!("ProtocolBundle report bundle_hash does not match the canonical resolved bundle");
    }
    if let Some(trusted_hash) = expected_compiled_hash {
        if expected_hash != trusted_hash {
            bail!("compiled ProtocolBundle report differs from the trusted source admission");
        }
        let artifacts = report.bundle["artifacts"].as_array().context("compiled ProtocolBundle has no artifacts")?;
        if artifacts.iter().any(|artifact| {
            [
                "verified_bundle_id",
                "exact_handle_receipt",
                "exact_handle",
                "exact_handle_hash",
                "lowering_record_hash",
                "source_map_hash",
            ]
            .iter()
            .any(|&key| artifact.get(key).is_some())
        }) || report.bundle.get("closed_roles").is_some()
        {
            bail!("compiled ProtocolBundle cannot claim independent admission or closed roles");
        }
    }

    let bundle: BundleWire = serde_json::from_value(report.bundle.clone()).context("failed to parse resolved ProtocolBundle")?;
    if bundle.schema != bundle_schema {
        bail!("unsupported resolved ProtocolBundle schema {}", bundle.schema);
    }
    if bundle.artifacts.is_empty() {
        bail!("ProtocolBundle materialization requires an authored artifact");
    }
    if matches!(bundle.artifacts.as_slice(), [only] if matches!(only.script_role, ScriptRoleWire::SpawnedVerifier)) {
        bail!("a one-artifact ProtocolBundle requires a direct Lock or Type group");
    }
    if compiled {
        validate_compiled_admission(&report.evidence, &bundle)?;
    } else {
        validate_evidence_coverage(&report.evidence, &bundle)?;
    }
    if bundle.transaction.version != 0 {
        bail!("ProtocolBundle materialization supports only transaction version 0");
    }

    if bundle.network.chain_id.trim().is_empty() {
        bail!("ProtocolBundle network chain_id must not be empty");
    }
    require_hash32("ProtocolBundle network genesis_hash", &bundle.network.genesis_hash)?;
    // The digest covers the bundle alone, so a report can state `ok` above a
    // bundle that conflicts. The compiler's own composition checks are re-run
    // on the complete bundle: a constraint this adapter does not read itself,
    // or a field it does not know, refuses the report.
    // Deployment lines take no part in the composition checks; the adapter
    // binds each of them to its artifact, Cell and CellDep below.
    let mut composition = report.bundle.clone();
    if let Some(object) = composition.as_object_mut() {
        object.remove("deployment_lines");
    }
    let resolved = serde_json::from_value::<cellscript::protocol_bundle::ResolvedProtocolBundle>(composition)
        .context("resolved ProtocolBundle is not one the compiler defines")?;
    let conflicts = cellscript::protocol_bundle::protocol_bundle_conflicts(&resolved)
        .map_err(|error| anyhow::anyhow!("ProtocolBundle composition conflicts could not be re-checked: {error}"))?;
    if let Some(conflict) = conflicts.first() {
        bail!("ProtocolBundle report omits composition conflict {} ({}): {}", conflict.code, conflict.class, conflict.detail);
    }
    let frozen_witness_indexes = witness::frozen_slots(&bundle)?;
    let (tx, capacities) = materialize_transaction(&bundle.transaction)?;
    let exact_role_selections = selection::verify(&bundle, &report.evidence, &tx)?;
    let packed_transaction = tx.data();
    let serialized = packed_transaction.as_slice();
    let serialized_transaction_hash = hash_hex(serialized);
    let raw_transaction_hash = format!("0x{}", hex::encode(tx.hash().as_slice()));
    validate_open_materialization(&bundle, &tx)?;
    let script_groups = resolve_script_groups(&bundle, &serialized_transaction_hash)?;
    let code_cell_dep_expectations = resolve_code_cell_dep_expectations(&bundle)?;
    let deployment_line_cell_expectations = resolve_deployment_line_admission_expectations(&bundle, &code_cell_dep_expectations)?;

    let mut materialization = ProtocolBundleMaterializationEvidence {
        signing_materialization: String::new(),
        signing_builders: signing::builder_bindings(&report.bundle_hash, &bundle, &script_groups)?,
        frozen_witness_indexes,
        exact_role_selections,
        schema: PROTOCOL_BUNDLE_MATERIALIZATION_SCHEMA,
        state: "MaterializedProtocolBundleTx",
        artifact_assurance: if compiled { "compiled-source" } else { "independent" },
        bundle_hash: report.bundle_hash,
        network_chain_id: bundle.network.chain_id,
        network_genesis_hash: bundle.network.genesis_hash,
        raw_transaction_hash,
        serialized_transaction_hash,
        serialized_transaction_size_bytes: serialized.len(),
        input_capacity_shannons: capacities.input,
        output_capacity_shannons: capacities.output,
        occupied_output_capacity_shannons: capacities.occupied_output,
        fee_shannons: capacities.fee,
        capacity_source: "bundle-skeleton-not-live-resolved",
        live_input_expectations: capacities.live_input_expectations,
        code_cell_dep_expectations,
        deployment_line_cell_expectations,
        transaction_serialization: "verified",
        script_groups,
        ckb_vm_execution: "not-executed",
        chain_evidence: "not-executed",
    };
    materialization.signing_materialization = signing_materialization_hash(&materialization)?;
    Ok((tx, materialization))
}

/// Recheck selection/root, participant and complete builder bytes after the
/// existing SDK serializer. Source compatibility is admitted by the native
/// private receipt API; these serialized records cannot manufacture that proof.
fn validate_open_materialization(bundle: &BundleWire, tx: &TransactionView) -> Result<()> {
    use cellscript_artifact_checker::open_handle_policy::{verify_selection, HandleClass, ScriptRole};
    if bundle.open_handles.len() > 32 {
        bail!("open receipt count exceeds 32");
    }
    let mut seen = HashSet::new();
    for binding in &bundle.open_handles {
        let verifier = binding.verifier_invocation.is_some();
        if binding.claim_boundaries
            != if verifier {
                cellscript_artifact_checker::code_origin::OpenHandleClaimBoundaries::for_verifier()
            } else {
                cellscript_artifact_checker::code_origin::OpenHandleClaimBoundaries::for_observation(binding.observation.is_some())
            }
        {
            bail!("open receipt cannot promote peer, execution or consensus claims into local authority");
        }
        let expected_schema =
            if binding.instance.is_some() { "cellscript-protocol-instance-handle-v1" } else { "cellscript-protocol-open-handle-v1" };
        if binding.schema != expected_schema
            || !seen.insert((&binding.consumer, &binding.parameter))
            || binding.consumer == binding.participant
            || binding.witness_field != "input_type"
            || binding.raw_transaction_hash != hex::encode(tx.hash().as_slice())
            || binding.serialized_transaction_hash != hex::encode(blake2b_256(tx.data().as_slice()))
        {
            bail!("open receipt schema, uniqueness or final transaction binding differs");
        }
        let consumer =
            bundle.artifacts.iter().find(|a| a.id == binding.consumer).ok_or_else(|| anyhow::anyhow!("open consumer is absent"))?;
        let provider = bundle
            .artifacts
            .iter()
            .find(|a| a.id == binding.participant)
            .ok_or_else(|| anyhow::anyhow!("open participant is absent"))?;
        if !matches!(consumer.script_role, ScriptRoleWire::Type | ScriptRoleWire::Lock)
            || verifier != matches!(provider.script_role, ScriptRoleWire::SpawnedVerifier)
        {
            bail!("open receipt requires admitted Script consumer and participant groups");
        }
        let root = parse_byte32("open authorization root", &binding.authorization_root)?;
        let selection = parse_hex("open selection", &binding.selection)?;
        let provider_script = parse_script("open participant", &provider.deployment.script)?;
        let consumer_script = parse_script("open consumer", &consumer.deployment.script)?;
        let instance_membership = binding
            .instance
            .as_ref()
            .map(|record| -> Result<_> {
                use cellscript_artifact_checker::instance_policy::{self, InstanceMode};
                let admitted = instance_policy::verify_selection(&consumer_script.args().raw_data(), &selection)
                    .map_err(|error| anyhow::anyhow!("invalid instance selection: {error}"))?;
                let policy = admitted.policy();
                if verifier
                    || binding.observation.is_none()
                    || record.schema != "cellscript-protocol-instance-admission-v1"
                    || record.consumer_args != consumer.deployment.script.args
                    || policy.implementation_root != root
                    || policy.root().map_err(|error| anyhow::anyhow!("invalid instance root: {error}"))?
                        != parse_byte32("instance policy root", &record.policy_root)?
                    || policy.args_schema().map_err(|error| anyhow::anyhow!("invalid instance schema: {error}"))?
                        != parse_raw_hash32("instance args schema", &record.args_schema)?
                    || record.instance_mode
                        != match policy.mode {
                            InstanceMode::Exact => "exact",
                            InstanceMode::Constrained => "constrained",
                        }
                    || admitted.script() != provider_script.as_slice()
                    || admitted.script_hash() != parse_raw_hash32("selected instance", &binding.selected_script_hash)?
                {
                    bail!("instance policy, actual configuration or concrete participant changed after admission");
                }
                for identity in [&record.source_policy, &record.selection_identity, &binding.selected_receipt] {
                    parse_raw_hash32("private instance admission identity", identity)?;
                }
                Ok(admitted)
            })
            .transpose()?;
        let old_membership = if binding.instance.is_none() {
            Some(verify_selection(&root, &selection).map_err(|error| anyhow::anyhow!("invalid open selection: {error:?}"))?)
        } else {
            None
        };
        let membership = instance_membership
            .as_ref()
            .map(|value| value.implementation())
            .or(old_membership.as_ref())
            .ok_or_else(|| anyhow::anyhow!("missing selection membership"))?;
        let member = membership.member();
        let implementation_receipt =
            binding.instance.as_ref().map_or(binding.selected_receipt.as_str(), |value| value.implementation_receipt.as_str());
        if membership.header().class != if verifier { HandleClass::Verifier } else { HandleClass::Script }
            || membership.header().role
                != match provider.script_role {
                    ScriptRoleWire::Lock => ScriptRole::Lock,
                    ScriptRoleWire::Type => ScriptRole::Type,
                    ScriptRoleWire::SpawnedVerifier => ScriptRole::SpawnedVerifier,
                }
            || membership.header().network_genesis != parse_byte32("network", &bundle.network.genesis_hash)?
            || (binding.instance.is_none()
                && (consumer_script.args().raw_data().as_ref() != root
                    || member.script != parse_raw_hash32("selected Script", &binding.selected_script_hash)?
                    || member.script.as_slice() != provider_script.calc_script_hash().as_slice()))
            || member.receipt != parse_raw_hash32("implementation receipt", implementation_receipt)?
            || member.artifact != parse_raw_hash32("selected artifact", &binding.selected_artifact_hash)?
            || member.artifact != parse_raw_hash32("provider artifact", &provider.artifact_hash)?
        {
            bail!("open receipt root, member, participant or network was substituted");
        }
        for id in [&binding.source_policy, &binding.checked_dependency] {
            parse_raw_hash32("private admission identity", id)?;
        }
        if let Some(invocation) = &binding.verifier_invocation {
            parse_raw_hash32("private verifier invocation", &invocation.identity)?;
            if invocation.schema != "cellscript-open-verifier-invocation-v1"
                || invocation.consumer_entry != consumer.entry.name
                || invocation.child_entry.is_empty()
                || invocation.dependency_index != binding.code_dependency_index
                || invocation.operation != "spawn-wait-hex4-v1"
                || invocation.context != "inherited-consumer-script-group"
                || invocation.vm_execution_claimed
                || !binding.checked_type_group.is_empty()
                || !binding.peer_input_indices.is_empty()
                || !binding.peer_output_indices.is_empty()
                || binding.observation.is_some()
            {
                bail!("open verifier invocation cannot substitute its dependency, context or claim a peer group");
            }
        } else {
            parse_raw_hash32("private group admission", &binding.checked_type_group)?;
        }
        let first = bundle.transaction.inputs.iter().position(|cell| match consumer.script_role {
            ScriptRoleWire::Lock => parse_script("input Lock", &cell.lock).is_ok_and(|s| s == consumer_script),
            _ => {
                cell.type_script.as_ref().is_some_and(|script| parse_script("input Type", script).is_ok_and(|s| s == consumer_script))
            }
        });
        if first != Some(binding.witness_index as usize) {
            bail!("open root is not committed by the consumer's first input group Cell");
        }
        if !matches!(bundle.transaction.witnesses.get(binding.witness_index as usize), Some(WitnessWire::WitnessArgs(_))) {
            bail!("open selection requires a WitnessArgs slot");
        }
        let witness = tx.witnesses().get(binding.witness_index as usize).ok_or_else(|| anyhow::anyhow!("open witness is absent"))?;
        let args = WitnessArgs::from_slice(&witness.raw_data()).context("invalid open WitnessArgs")?;
        let payload = args.input_type().to_opt().ok_or_else(|| anyhow::anyhow!("open selection witness is absent"))?.raw_data();
        if payload.len() != selection.len() + 8 || !payload.starts_with(b"CSARGv1\0") || payload[8..] != selection {
            bail!("open selection witness changed after receipt admission");
        }
        let dep = tx
            .cell_deps()
            .get(binding.code_dependency_index as usize)
            .ok_or_else(|| anyhow::anyhow!("open code dependency is absent"))?;
        if dep != parse_cell_dep("open code dependency", &provider.deployment.code_cell_dep)?
            || dep.dep_type().as_slice()[0] != 0
            || dep.out_point().tx_hash().as_slice() != member.code_tx_hash
            || dep.out_point().index().as_slice() != member.code_output_index.to_le_bytes()
            || tx.cell_deps().into_iter().any(|dep| dep.dep_type().as_slice()[0] != 0)
            || tx.cell_deps().len() > 64
        {
            bail!("open direct code dependency was substituted");
        }
        let matching_indices = |cells: &[CellWire], selected: &Script, lock: bool, input: bool| -> Vec<u32> {
            cells
                .iter()
                .enumerate()
                .filter_map(|(index, cell)| {
                    (if lock {
                        input && parse_script("Lock group", &cell.lock).is_ok_and(|s| &s == selected)
                    } else {
                        cell.type_script
                            .as_ref()
                            .is_some_and(|script| parse_script("Type group", script).is_ok_and(|s| &s == selected))
                    })
                    .then_some(index as u32)
                })
                .collect()
        };
        let provider_lock = matches!(provider.script_role, ScriptRoleWire::Lock);
        let peer_inputs =
            if verifier { Vec::new() } else { matching_indices(&bundle.transaction.inputs, &provider_script, provider_lock, true) };
        let peer_outputs =
            if verifier { Vec::new() } else { matching_indices(&bundle.transaction.outputs, &provider_script, provider_lock, false) };
        if !verifier && peer_inputs.is_empty() && peer_outputs.is_empty() {
            bail!("selected open participant has no required peer Script group");
        }
        if peer_inputs != binding.peer_input_indices || peer_outputs != binding.peer_output_indices {
            bail!("open participant cardinality or complete Script group changed");
        }
        for role in bundle.roles.iter().filter(|role| role.artifact == binding.consumer) {
            let indices = match role.location {
                CellLocationWire::Input => &peer_inputs,
                CellLocationWire::Output => &peer_outputs,
            };
            if indices.contains(&role.index) && role.ownership.as_deref() != Some("shared-read") {
                bail!("open foreign observation cannot grant lifecycle ownership to the consumer");
            }
        }
        if let Some(observation) = &binding.observation {
            use cellscript_artifact_checker::code_origin::OpenCellSource;
            let input = matches!(observation.source, OpenCellSource::Input | OpenCellSource::GroupInput);
            let cells = if input { &bundle.transaction.inputs } else { &bundle.transaction.outputs };
            let transaction_index = if matches!(observation.source, OpenCellSource::GroupInput | OpenCellSource::GroupOutput) {
                *matching_indices(cells, &consumer_script, matches!(consumer.script_role, ScriptRoleWire::Lock), input)
                    .get(observation.index as usize)
                    .ok_or_else(|| anyhow::anyhow!("open group-relative observation is absent"))?
            } else {
                observation.index
            };
            let peers = if input { &peer_inputs } else { &peer_outputs };
            if transaction_index != observation.transaction_index || !peers.contains(&transaction_index) {
                bail!("open observation was rebound to another source, index or participant");
            }
            parse_raw_hash32("observed schema", &observation.schema_hash)?;
        }
    }
    Ok(())
}

/// Verify materialized ProtocolBundle input expectations against live Cell
/// outputs already fetched from a node with data included.
///
/// The caller is responsible for rejecting non-live RPC statuses. This pure
/// boundary verifies the connected chain identity, exact transaction identity,
/// input ordering, packed CellOutput/data hashes, capacities, and resulting
/// fee before it emits live-resolution evidence.
pub fn protocol_bundle_live_resolution_evidence(
    tx: &TransactionView,
    materialization: &ProtocolBundleMaterializationEvidence,
    observed_chain_id: &str,
    observed_genesis_hash: &str,
    live_inputs: &[(CellOutput, Bytes)],
) -> Result<ProtocolBundleLiveResolutionEvidence> {
    validate_materialized_transaction(tx, materialization, "live resolution")?;
    if observed_chain_id != materialization.network_chain_id || observed_genesis_hash != materialization.network_genesis_hash {
        bail!("connected CKB network identity does not match the ProtocolBundle materialization");
    }
    if live_inputs.len() != materialization.live_input_expectations.len() || live_inputs.len() != tx.inputs().len() {
        bail!("live input evidence does not cover every transaction input exactly once");
    }
    let transaction_inputs = tx.inputs();
    let mut inputs = Vec::with_capacity(live_inputs.len());
    let mut input_capacity_shannons = 0u64;
    for (position, ((output, data), expected)) in live_inputs.iter().zip(materialization.live_input_expectations.iter()).enumerate() {
        let index = u32::try_from(position).context("live input index does not fit in u32")?;
        if expected.index != index {
            bail!("live input expectation order is not canonical at index {index}");
        }
        let out_point = transaction_inputs
            .get(position)
            .ok_or_else(|| anyhow::anyhow!("transaction input {position} disappeared during live resolution"))?
            .previous_output();
        let out_point_tx_hash = format!("0x{}", hex::encode(out_point.tx_hash().as_slice()));
        let out_point_index: u32 = out_point.index().unpack();
        if out_point_tx_hash != expected.out_point_tx_hash || out_point_index != expected.out_point_index {
            bail!("live input expectation at index {index} is bound to another OutPoint");
        }
        let capacity_shannons: u64 = output.capacity().unpack();
        let cell_output_hash = hash_hex(output.as_slice());
        let data_hash = hash_hex(data);
        if capacity_shannons != expected.capacity_shannons
            || cell_output_hash != expected.cell_output_hash
            || data_hash != expected.data_hash
        {
            bail!("live Cell at input index {index} differs from the ProtocolBundle expectation");
        }
        input_capacity_shannons = input_capacity_shannons
            .checked_add(capacity_shannons)
            .ok_or_else(|| anyhow::anyhow!("live input capacity total overflow"))?;
        inputs.push(ProtocolBundleLiveInputEvidence {
            index,
            out_point_tx_hash,
            out_point_index,
            capacity_shannons,
            cell_output_hash,
            data_hash,
            status: "live-verified",
        });
    }
    let fee_shannons = input_capacity_shannons
        .checked_sub(materialization.output_capacity_shannons)
        .ok_or_else(|| anyhow::anyhow!("live input capacity is below materialized output capacity"))?;
    if fee_shannons != materialization.fee_shannons {
        bail!("live input capacities produce a different fee from the materialized ProtocolBundle");
    }
    Ok(ProtocolBundleLiveResolutionEvidence {
        schema: "cellscript-protocol-bundle-live-resolution-v1",
        state: "LiveResolvedProtocolBundleTx",
        bundle_hash: materialization.bundle_hash.clone(),
        raw_transaction_hash: materialization.raw_transaction_hash.clone(),
        serialized_transaction_hash: materialization.serialized_transaction_hash.clone(),
        serialized_transaction_size_bytes: materialization.serialized_transaction_size_bytes,
        network_chain_id: observed_chain_id.to_string(),
        network_genesis_hash: observed_genesis_hash.to_string(),
        inputs,
        input_capacity_shannons,
        output_capacity_shannons: materialization.output_capacity_shannons,
        fee_shannons,
        capacity_source: "live-node",
        chain_evidence: "live-cell-resolution-uncommitted",
    })
}

/// Verify every artifact's deployed code CellDep against live node Cells.
///
/// Direct code deps must resolve to an exact admitted ELF data hash. Dep-group
/// deps must resolve their canonical Molecule OutPointVec and provide every
/// referenced live member before the selected code identity is accepted. The
/// result is bound to both the materialized transaction and its live-input
/// resolution evidence.
pub fn protocol_bundle_dependency_resolution_evidence(
    tx: &TransactionView,
    materialization: &ProtocolBundleMaterializationEvidence,
    live_resolution: &ProtocolBundleLiveResolutionEvidence,
    observations: &[ProtocolBundleCellDepObservation],
) -> Result<ProtocolBundleDependencyResolutionEvidence> {
    validate_materialized_transaction(tx, materialization, "dependency resolution")?;
    validate_live_resolution_binding(materialization, live_resolution)?;

    let expected_indexes = materialization
        .code_cell_dep_expectations
        .iter()
        .map(|expected| expected.transaction_cell_dep_index)
        .chain(materialization.deployment_line_cell_expectations.iter().map(|expected| expected.transaction_cell_dep_index))
        .collect::<HashSet<_>>();
    let mut observed_by_index = HashMap::with_capacity(observations.len());
    for observation in observations {
        if observed_by_index.insert(observation.transaction_cell_dep_index, observation).is_some() {
            bail!("duplicate live CellDep observation for transaction index {}", observation.transaction_cell_dep_index);
        }
    }
    if expected_indexes.len() != observed_by_index.len() || expected_indexes.iter().any(|index| !observed_by_index.contains_key(index))
    {
        bail!("live CellDep observations do not cover every artifact code CellDep exactly once");
    }

    let transaction_cell_deps = tx.cell_deps();
    let mut cell_deps = Vec::with_capacity(materialization.code_cell_dep_expectations.len());
    for expected in &materialization.code_cell_dep_expectations {
        let observation = observed_by_index
            .get(&expected.transaction_cell_dep_index)
            .ok_or_else(|| anyhow::anyhow!("missing live CellDep observation for artifact '{}'", expected.artifact))?;
        let transaction_dep = transaction_cell_deps.get(expected.transaction_cell_dep_index as usize).ok_or_else(|| {
            anyhow::anyhow!("artifact '{}' CellDep index is outside the materialized transaction", expected.artifact)
        })?;
        let transaction_dep_type = dep_type_name(transaction_dep.dep_type())?;
        let (transaction_tx_hash, transaction_index) = out_point_identity(&transaction_dep.out_point());
        if transaction_dep_type != expected.dep_type
            || transaction_tx_hash != expected.out_point_tx_hash
            || transaction_index != expected.out_point_index
        {
            bail!("artifact '{}' CellDep expectation differs from the materialized transaction", expected.artifact);
        }
        let (root_tx_hash, root_index) = out_point_identity(&observation.root.out_point);
        if root_tx_hash != expected.out_point_tx_hash || root_index != expected.out_point_index {
            bail!("artifact '{}' live CellDep root is bound to another OutPoint", expected.artifact);
        }

        let resolved_code = match expected.dep_type.as_str() {
            "code" => {
                if !observation.dep_group_members.is_empty() {
                    bail!(
                        "direct code CellDep {} must not contain dep-group member observations",
                        expected.transaction_cell_dep_index
                    );
                }
                &observation.root
            }
            "dep_group" => {
                let declared_members = OutPointVec::from_slice(observation.root.data.as_ref()).map_err(|error| {
                    anyhow::anyhow!("CellDep {} has malformed dep-group data: {error}", expected.transaction_cell_dep_index)
                })?;
                if declared_members.len() != observation.dep_group_members.len() {
                    bail!(
                        "CellDep {} dep-group observation does not cover every declared member",
                        expected.transaction_cell_dep_index
                    );
                }
                for (member_index, (declared, observed)) in
                    declared_members.into_iter().zip(&observation.dep_group_members).enumerate()
                {
                    if declared.as_slice() != observed.out_point.as_slice() {
                        bail!(
                            "CellDep {} dep-group member {member_index} is bound to another OutPoint",
                            expected.transaction_cell_dep_index
                        );
                    }
                }
                observation.dep_group_members.iter().find(|member| code_cell_matches_expectation(member, expected)).ok_or_else(
                    || anyhow::anyhow!("artifact '{}' admitted ELF is absent from its live dep group", expected.artifact),
                )?
            }
            other => bail!("unsupported ProtocolBundle CellDep type '{other}'"),
        };
        if !code_cell_matches_expectation(resolved_code, expected) {
            bail!("artifact '{}' live code Cell does not match its admitted ELF and Script identity", expected.artifact);
        }
        let (resolved_tx_hash, resolved_index) = out_point_identity(&resolved_code.out_point);
        cell_deps.push(ProtocolBundleCodeCellEvidence {
            artifact: expected.artifact.clone(),
            transaction_cell_dep_index: expected.transaction_cell_dep_index,
            dep_type: expected.dep_type.clone(),
            root_out_point_tx_hash: root_tx_hash,
            root_out_point_index: root_index,
            root_data_hash: hash_hex(&observation.root.data),
            resolved_code_out_point_tx_hash: resolved_tx_hash,
            resolved_code_out_point_index: resolved_index,
            artifact_hash: expected.artifact_hash.clone(),
            code_data_hash: hash_hex(&resolved_code.data),
            script_code_hash: expected.script_code_hash.clone(),
            script_hash_type: expected.script_hash_type.clone(),
            status: "live-code-verified",
        });
    }
    cell_deps.sort_by(|left, right| left.artifact.cmp(&right.artifact));
    let mut deployment_line_cells = Vec::with_capacity(materialization.deployment_line_cell_expectations.len());
    for expected in &materialization.deployment_line_cell_expectations {
        let observation = observed_by_index.get(&expected.transaction_cell_dep_index).ok_or_else(|| {
            anyhow::anyhow!(
                "missing live CellDep observation for deployment-line artifact '{}' {} Cell",
                expected.artifact,
                expected.cell_role
            )
        })?;
        if !observation.dep_group_members.is_empty() {
            bail!("deployment-line artifact '{}' {} Cell must be a direct CellDep", expected.artifact, expected.cell_role);
        }
        let transaction_dep = transaction_cell_deps.get(expected.transaction_cell_dep_index as usize).ok_or_else(|| {
            anyhow::anyhow!(
                "deployment-line artifact '{}' {} CellDep index is outside the materialized transaction",
                expected.artifact,
                expected.cell_role
            )
        })?;
        let (transaction_tx_hash, transaction_index) = out_point_identity(&transaction_dep.out_point());
        if dep_type_name(transaction_dep.dep_type())? != "code"
            || transaction_tx_hash != expected.out_point_tx_hash
            || transaction_index != expected.out_point_index
        {
            bail!(
                "deployment-line artifact '{}' {} CellDep expectation differs from the materialized transaction",
                expected.artifact,
                expected.cell_role
            );
        }
        let (observed_tx_hash, observed_index) = out_point_identity(&observation.root.out_point);
        let observed_lock_hash = format!("0x{}", hex::encode(observation.root.output.lock().calc_script_hash().as_slice()));
        let observed_type_hash =
            observation.root.output.type_().to_opt().map(|script| format!("0x{}", hex::encode(script.calc_script_hash().as_slice())));
        let observed_data_hash = hash_hex(&observation.root.data);
        if observed_tx_hash != expected.out_point_tx_hash
            || observed_index != expected.out_point_index
            || observed_lock_hash != expected.lock_script_hash
            || observed_type_hash.as_deref() != Some(expected.type_script_hash.as_str())
            || observed_data_hash != expected.data_hash
        {
            bail!(
                "deployment-line artifact '{}' live {} Cell differs from the bound admission evidence",
                expected.artifact,
                expected.cell_role
            );
        }
        deployment_line_cells.push(ProtocolBundleDeploymentLineCellEvidence {
            artifact: expected.artifact.clone(),
            cell_role: expected.cell_role.clone(),
            transaction_cell_dep_index: expected.transaction_cell_dep_index,
            out_point_tx_hash: observed_tx_hash,
            out_point_index: observed_index,
            lock_script_hash: observed_lock_hash,
            type_script_hash: observed_type_hash.expect("checked deployment-line Type Script"),
            data_hash: observed_data_hash,
            status: "live-deployment-line-cell-verified",
        });
    }
    deployment_line_cells.sort_by(|left, right| {
        (left.artifact.as_str(), left.cell_role.as_str()).cmp(&(right.artifact.as_str(), right.cell_role.as_str()))
    });
    let deployment_line_count = deployment_line_cells.iter().map(|cell| cell.artifact.as_str()).collect::<HashSet<_>>().len();
    Ok(ProtocolBundleDependencyResolutionEvidence {
        schema: "cellscript-protocol-bundle-dependency-resolution-v1",
        state: "LiveDependenciesResolvedProtocolBundleTx",
        bundle_hash: materialization.bundle_hash.clone(),
        raw_transaction_hash: materialization.raw_transaction_hash.clone(),
        serialized_transaction_hash: materialization.serialized_transaction_hash.clone(),
        serialized_transaction_size_bytes: materialization.serialized_transaction_size_bytes,
        network_chain_id: live_resolution.network_chain_id.clone(),
        network_genesis_hash: live_resolution.network_genesis_hash.clone(),
        artifact_count: cell_deps.len(),
        deployment_line_count,
        unique_cell_dep_count: expected_indexes.len(),
        cell_deps,
        deployment_line_cells,
        chain_evidence: "live-input-code-and-deployment-line-cell-resolution-uncommitted",
    })
}

fn signing_materialization_hash(materialization: &ProtocolBundleMaterializationEvidence) -> Result<String> {
    Ok(canonical_hash("cellscript-signing-materialization-v1", materialization)?)
}

impl ProtocolBundleReadyToSignEvidence {
    fn preparation_commitment(&self) -> Result<String> {
        Ok(canonical_hash("cellscript-signing-preparation-v1", &(self, &self.signing_materialization))?)
    }

    fn validate_identity(&self) -> Result<()> {
        if self.preparation_commitment()? != self.signing_identity {
            bail!("ProtocolBundle signing preparation changed after admission");
        }
        Ok(())
    }
}

/// Advance an exact transaction to the adapter-owned signing boundary only
/// after live inputs and artifact code dependencies have both been verified.
pub fn protocol_bundle_ready_to_sign_evidence(
    tx: &TransactionView,
    materialization: &ProtocolBundleMaterializationEvidence,
    live_resolution: &ProtocolBundleLiveResolutionEvidence,
    dependency_resolution: &ProtocolBundleDependencyResolutionEvidence,
) -> Result<ProtocolBundleReadyToSignEvidence> {
    validate_materialized_transaction(tx, materialization, "signing preparation")?;
    validate_live_resolution_binding(materialization, live_resolution)?;
    validate_dependency_resolution_binding(materialization, dependency_resolution)?;
    if signing_materialization_hash(materialization)? != materialization.signing_materialization {
        bail!("ProtocolBundle signing materialization changed after admission");
    }
    let mut preparation = ProtocolBundleReadyToSignEvidence {
        signing_identity: String::new(),
        signing_materialization: materialization.signing_materialization.clone(),
        signing_inputs: materialization.live_input_expectations.clone(),
        signing_builders: materialization.signing_builders.clone(),
        frozen_witness_indexes: materialization.frozen_witness_indexes.clone(),
        schema: "cellscript-protocol-bundle-ready-to-sign-v1",
        state: "ReadyToSignProtocolBundleTx",
        artifact_assurance: materialization.artifact_assurance,
        bundle_hash: materialization.bundle_hash.clone(),
        raw_transaction_hash: materialization.raw_transaction_hash.clone(),
        unsigned_serialized_transaction_hash: materialization.serialized_transaction_hash.clone(),
        unsigned_serialized_transaction_size_bytes: materialization.serialized_transaction_size_bytes,
        network_chain_id: materialization.network_chain_id.clone(),
        network_genesis_hash: materialization.network_genesis_hash.clone(),
        live_input_count: live_resolution.inputs.len(),
        verified_artifact_dependency_count: dependency_resolution.cell_deps.len(),
        verified_deployment_line_cell_count: dependency_resolution.deployment_line_cells.len(),
        signing_authority: "adapter-supplied-sdk-unlockers",
        chain_evidence: "live-input-code-and-deployment-line-cell-resolution-uncommitted",
    };
    preparation.signing_identity = preparation.preparation_commitment()?;
    Ok(preparation)
}

/// Bind the result of SDK unlockers to the prepared raw transaction while
/// requiring frozen raw slots and compiler-owned WitnessArgs fields to remain byte-identical.
/// Lock fields may change; inputs, outputs, deps, headers, and the raw
/// transaction hash may not.
pub(crate) fn protocol_bundle_signed_transaction_evidence(
    unsigned_tx: &TransactionView,
    signed_tx: &TransactionView,
    preparation: &ProtocolBundleReadyToSignEvidence,
    sdk_unlocker_count: usize,
) -> Result<ProtocolBundleSignedTransactionEvidence> {
    validate_prepared_unsigned_transaction(unsigned_tx, preparation)?;
    let signed_raw_hash = format!("0x{}", hex::encode(signed_tx.hash().as_slice()));
    if signed_raw_hash != preparation.raw_transaction_hash || signed_tx.data().raw().as_slice() != unsigned_tx.data().raw().as_slice()
    {
        bail!("ProtocolBundle signing changed the raw transaction");
    }
    let changed_lock_witness_indexes = sdk_witness_changes(unsigned_tx, signed_tx, &preparation.frozen_witness_indexes)?;
    let signed_serialized = signed_tx.data();
    Ok(ProtocolBundleSignedTransactionEvidence {
        schema: "cellscript-protocol-bundle-signed-transaction-v1",
        state: "SignedProtocolBundleTx",
        artifact_assurance: preparation.artifact_assurance,
        bundle_hash: preparation.bundle_hash.clone(),
        raw_transaction_hash: preparation.raw_transaction_hash.clone(),
        unsigned_serialized_transaction_hash: preparation.unsigned_serialized_transaction_hash.clone(),
        signed_serialized_transaction_hash: hash_hex(signed_serialized.as_slice()),
        signed_serialized_transaction_size_bytes: signed_serialized.as_slice().len(),
        witness_count: signed_tx.witnesses().len(),
        changed_lock_witness_indexes,
        entry_witness_fields_preserved: true,
        sdk_unlocker_count,
        all_lock_groups_processed: true,
        signature_verification: "pending-node-execution",
        chain_evidence: "signed-uncommitted",
    })
}

// At restart the exact same frozen slots must remain byte-identical.
// They may contain arbitrary protocol bytes, including a valid WitnessArgs.
pub(super) fn sdk_witness_changes(
    unsigned_tx: &TransactionView,
    signed_tx: &TransactionView,
    frozen: &BTreeSet<usize>,
) -> Result<Vec<u32>> {
    if frozen.last().is_some_and(|index| *index >= unsigned_tx.witnesses().len()) {
        bail!("frozen witness index exceeds transaction witness count");
    }
    let unsigned_witnesses = unsigned_tx.witnesses();
    let signed_witnesses = signed_tx.witnesses();
    if unsigned_witnesses.len() != signed_witnesses.len() {
        bail!("ProtocolBundle signing changed the witness count");
    }
    let mut changed_lock_witness_indexes = Vec::new();
    for index in 0..unsigned_witnesses.len() {
        if frozen.contains(&index) {
            if unsigned_witnesses.get(index) != signed_witnesses.get(index) {
                bail!("ProtocolBundle signing changed frozen raw witness at index {index}");
            }
            continue;
        }
        let unsigned = WitnessArgs::from_slice(unsigned_witnesses.get(index).expect("bounded witness index").raw_data().as_ref())
            .map_err(|error| anyhow::anyhow!("unsigned ProtocolBundle witness {index} is not canonical WitnessArgs: {error}"))?;
        let signed = WitnessArgs::from_slice(signed_witnesses.get(index).expect("bounded witness index").raw_data().as_ref())
            .map_err(|error| anyhow::anyhow!("signed ProtocolBundle witness {index} is not canonical WitnessArgs: {error}"))?;
        if unsigned.input_type().as_slice() != signed.input_type().as_slice()
            || unsigned.output_type().as_slice() != signed.output_type().as_slice()
        {
            bail!("ProtocolBundle signing changed compiler-owned witness fields at index {index}");
        }
        if unsigned.lock().as_slice() != signed.lock().as_slice() {
            changed_lock_witness_indexes
                .push(u32::try_from(index).context("changed ProtocolBundle witness index does not fit in u32")?);
        }
    }
    Ok(changed_lock_witness_indexes)
}

/// Bind successful node execution of the signed transaction to all direct
/// Script Groups. This is the first evidence tier that verifies signatures.
pub fn protocol_bundle_signed_dry_run_evidence(
    signed_tx: &TransactionView,
    materialization: &ProtocolBundleMaterializationEvidence,
    signing: &ProtocolBundleSignedTransactionEvidence,
    estimate: &EstimateCycles,
) -> Result<ProtocolBundleSignedDryRunEvidence> {
    validate_signed_transaction(signed_tx, materialization, signing, "signed dry-run")?;
    signed_group_execution(
        materialization,
        &signing.signed_serialized_transaction_hash,
        signing.signed_serialized_transaction_size_bytes,
        estimate,
    )
}

// Only the aggregate execution is common to SDK unlockers and authorized
// transcript edits. Each caller validates its own signing boundary first.
fn signed_group_execution(
    materialization: &ProtocolBundleMaterializationEvidence,
    signed_hash: &str,
    signed_size: usize,
    estimate: &EstimateCycles,
) -> Result<ProtocolBundleSignedDryRunEvidence> {
    let mut groups = Vec::with_capacity(materialization.script_groups.len());
    for group in &materialization.script_groups {
        groups.push(ProtocolBundleGroupDryRunEvidence {
            artifact: group.artifact.clone(),
            script_role: group.script_role.clone(),
            script_hash: group.script_hash.clone(),
            transaction_bytes_hash: signed_hash.to_owned(),
            acceptance: if group.direct_script_group {
                "accepted-by-signed-aggregate-estimate-cycles".to_string()
            } else {
                "not-independently-observed".to_string()
            },
            cycles: None,
        });
    }
    if !groups.iter().any(|group| group.acceptance == "accepted-by-signed-aggregate-estimate-cycles") {
        bail!("ProtocolBundle signed dry-run evidence contains no direct Script Group");
    }
    Ok(ProtocolBundleSignedDryRunEvidence {
        schema: "cellscript-protocol-bundle-signed-dry-run-v1",
        state: "SignedDryRunProtocolBundleTx",
        bundle_hash: materialization.bundle_hash.clone(),
        raw_transaction_hash: materialization.raw_transaction_hash.clone(),
        signed_serialized_transaction_hash: signed_hash.to_owned(),
        signed_serialized_transaction_size_bytes: signed_size,
        aggregate_cycles: estimate.cycles.value(),
        groups,
        ckb_vm_execution: "accepted-by-node-estimate-cycles",
        cycle_attribution: "aggregate-only-rpc-does-not-report-per-group-cycles",
        signature_verification: "verified-by-node-execution",
        tx_pool_acceptance: false,
        chain_evidence: "node-signed-dry-run-uncommitted",
    })
}

/// Bind a successful `test_tx_pool_accept` result to the exact signed and
/// dry-run transaction. The node-computed fee must equal the live input fee.
pub fn protocol_bundle_tx_pool_evidence(
    signed_tx: &TransactionView,
    materialization: &ProtocolBundleMaterializationEvidence,
    signing: &ProtocolBundleSignedTransactionEvidence,
    dry_run: &ProtocolBundleSignedDryRunEvidence,
    accepted: &EntryCompleted,
) -> Result<ProtocolBundleTxPoolEvidence> {
    validate_signed_transaction(signed_tx, materialization, signing, "tx-pool acceptance")?;
    if dry_run.schema != "cellscript-protocol-bundle-signed-dry-run-v1"
        || dry_run.state != "SignedDryRunProtocolBundleTx"
        || dry_run.bundle_hash != signing.bundle_hash
        || dry_run.raw_transaction_hash != signing.raw_transaction_hash
        || dry_run.signed_serialized_transaction_hash != signing.signed_serialized_transaction_hash
        || dry_run.signed_serialized_transaction_size_bytes != signing.signed_serialized_transaction_size_bytes
        || dry_run.signature_verification != "verified-by-node-execution"
        || dry_run.groups.iter().any(|group| group.transaction_bytes_hash != signing.signed_serialized_transaction_hash)
    {
        bail!("ProtocolBundle signed dry-run evidence is not bound to the signed transaction");
    }
    pool_execution(materialization, dry_run, accepted)
}

fn pool_execution(
    materialization: &ProtocolBundleMaterializationEvidence,
    dry_run: &ProtocolBundleSignedDryRunEvidence,
    accepted: &EntryCompleted,
) -> Result<ProtocolBundleTxPoolEvidence> {
    let fee_shannons = accepted.fee.value();
    if fee_shannons != materialization.fee_shannons {
        bail!("ProtocolBundle tx-pool fee differs from the live-resolved transaction fee");
    }
    Ok(ProtocolBundleTxPoolEvidence {
        schema: "cellscript-protocol-bundle-tx-pool-v1",
        state: "TxPoolAcceptedProtocolBundleTx",
        bundle_hash: dry_run.bundle_hash.clone(),
        raw_transaction_hash: dry_run.raw_transaction_hash.clone(),
        signed_serialized_transaction_hash: dry_run.signed_serialized_transaction_hash.clone(),
        aggregate_dry_run_cycles: dry_run.aggregate_cycles,
        tx_pool_cycles: accepted.cycles.value(),
        fee_shannons,
        tx_pool_accepted: true,
        chain_evidence: "tx-pool-accepted-uncommitted",
    })
}

/// Bind the node-returned submission hash to the exact tx-pool-accepted
/// ProtocolBundle transaction. This record does not claim commitment.
pub fn protocol_bundle_submission_evidence(
    signed_tx: &TransactionView,
    signing: &ProtocolBundleSignedTransactionEvidence,
    tx_pool: &ProtocolBundleTxPoolEvidence,
    submitted_hash: &H256,
) -> Result<ProtocolBundleSubmissionEvidence> {
    if signing.schema != "cellscript-protocol-bundle-signed-transaction-v1"
        || signing.state != "SignedProtocolBundleTx"
        || !signing.entry_witness_fields_preserved
        || !signing.all_lock_groups_processed
        || signing.raw_transaction_hash != tx_pool.raw_transaction_hash
        || signing.signed_serialized_transaction_hash != tx_pool.signed_serialized_transaction_hash
        || signing.signed_serialized_transaction_size_bytes != signed_tx.data().as_slice().len()
        || signing.witness_count != signed_tx.witnesses().len()
    {
        bail!("ProtocolBundle submission differs from SDK signing evidence");
    }
    submission_for_bytes(signed_tx, &signing.bundle_hash, tx_pool, submitted_hash)
}

// Both signing paths may submit only the exact serialization that entered
// the pool check. Keep this check independent of the witness writer model.
pub(crate) fn submission_for_bytes(
    signed_tx: &TransactionView,
    bundle_hash: &str,
    tx_pool: &ProtocolBundleTxPoolEvidence,
    submitted_hash: &H256,
) -> Result<ProtocolBundleSubmissionEvidence> {
    let raw_transaction_hash = format!("0x{}", hex::encode(signed_tx.data().calc_tx_hash().as_slice()));
    let submitted_transaction_hash = format!("0x{}", hex::encode(submitted_hash.as_bytes()));
    if tx_pool.schema != "cellscript-protocol-bundle-tx-pool-v1"
        || tx_pool.state != "TxPoolAcceptedProtocolBundleTx"
        || tx_pool.bundle_hash != bundle_hash
        || tx_pool.raw_transaction_hash != raw_transaction_hash
        || tx_pool.signed_serialized_transaction_hash != hash_hex(signed_tx.data().as_slice())
        || !tx_pool.tx_pool_accepted
        || submitted_transaction_hash != raw_transaction_hash
    {
        bail!("ProtocolBundle submission result is not bound to the tx-pool-accepted signed transaction");
    }
    Ok(ProtocolBundleSubmissionEvidence {
        schema: "cellscript-protocol-bundle-submission-v1",
        state: "SubmittedProtocolBundleTx",
        bundle_hash: bundle_hash.to_owned(),
        raw_transaction_hash: raw_transaction_hash.clone(),
        signed_serialized_transaction_hash: tx_pool.signed_serialized_transaction_hash.clone(),
        submitted_transaction_hash: raw_transaction_hash,
        tx_pool_accepted: true,
        committed: false,
        chain_evidence: "submitted-uncommitted",
    })
}

/// Bind a canonical-chain inclusion and bounded confirmation-depth observation
/// to one exact submitted ProtocolBundle transaction.
///
/// This is an observation at `observed_tip_hash`, not a claim of absolute
/// finality. The RPC-facing adapter rechecks `get_transaction` after observing
/// the required depth and restarts the depth count when a reorg changes or
/// removes an earlier inclusion.
#[allow(clippy::too_many_arguments)]
pub fn protocol_bundle_confirmation_evidence(
    submission: &ProtocolBundleSubmissionEvidence,
    materialization: &ProtocolBundleMaterializationEvidence,
    observed_chain_id: &str,
    observed_genesis_hash: &str,
    block_hash: &str,
    block_number: u64,
    transaction_index: u32,
    observed_tip_hash: &str,
    observed_tip_number: u64,
    required_confirmation_count: u64,
    reorgs_observed: u32,
) -> Result<ProtocolBundleConfirmationEvidence> {
    if submission.schema != "cellscript-protocol-bundle-submission-v1"
        || submission.state != "SubmittedProtocolBundleTx"
        || submission.bundle_hash != materialization.bundle_hash
        || submission.raw_transaction_hash != materialization.raw_transaction_hash
        || submission.submitted_transaction_hash != submission.raw_transaction_hash
        || !submission.tx_pool_accepted
        || submission.committed
        || submission.chain_evidence != "submitted-uncommitted"
        || materialization.schema != PROTOCOL_BUNDLE_MATERIALIZATION_SCHEMA
        || materialization.state != "MaterializedProtocolBundleTx"
    {
        bail!("ProtocolBundle confirmation is not bound to the submitted materialized transaction");
    }
    if observed_chain_id != materialization.network_chain_id || observed_genesis_hash != materialization.network_genesis_hash {
        bail!("connected CKB network identity does not match the submitted ProtocolBundle");
    }
    require_hash32("ProtocolBundle submitted transaction hash", &submission.submitted_transaction_hash)?;
    require_hash32("ProtocolBundle signed transaction bytes", &submission.signed_serialized_transaction_hash)?;
    require_hash32("ProtocolBundle confirmation block hash", block_hash)?;
    require_hash32("ProtocolBundle confirmation tip hash", observed_tip_hash)?;
    if required_confirmation_count == 0 {
        bail!("ProtocolBundle required confirmation count must be at least one");
    }
    let confirmation_count = observed_tip_number
        .checked_sub(block_number)
        .and_then(|distance| distance.checked_add(1))
        .ok_or_else(|| anyhow::anyhow!("ProtocolBundle confirmation tip precedes its inclusion block"))?;
    if confirmation_count < required_confirmation_count {
        bail!("ProtocolBundle confirmation depth {confirmation_count} is below required depth {required_confirmation_count}");
    }
    Ok(ProtocolBundleConfirmationEvidence {
        schema: "cellscript-protocol-bundle-confirmation-v1",
        state: "ConfirmedProtocolBundleTx",
        bundle_hash: submission.bundle_hash.clone(),
        raw_transaction_hash: submission.raw_transaction_hash.clone(),
        signed_serialized_transaction_hash: submission.signed_serialized_transaction_hash.clone(),
        submitted_transaction_hash: submission.submitted_transaction_hash.clone(),
        network_chain_id: observed_chain_id.to_string(),
        network_genesis_hash: observed_genesis_hash.to_string(),
        block_hash: block_hash.to_string(),
        block_number,
        transaction_index,
        observed_tip_hash: observed_tip_hash.to_string(),
        observed_tip_number,
        confirmation_count,
        required_confirmation_count,
        reorgs_observed,
        canonical_status: "committed-in-canonical-chain",
        confirmation_status: "required-depth-observed",
        finality_claim: "bounded-observation-not-absolute-finality",
        committed: true,
        chain_evidence: "node-committed-confirmation-depth-observed",
    })
}

/// Bind a successful node `estimate_cycles` response to the exact packed
/// transaction and its ProtocolBundle materialization evidence.
///
/// CKB's RPC result proves aggregate execution of all direct Script Groups in
/// the transaction but does not expose per-group cycles. This report therefore
/// records per-artifact acceptance against one byte hash while leaving each
/// group's `cycles` value empty. Spawned-verifier entries remain separately
/// unresolved because transaction-level success does not prove that a
/// particular spawn path executed.
pub fn protocol_bundle_dry_run_evidence(
    tx: &TransactionView,
    materialization: &ProtocolBundleMaterializationEvidence,
    estimate: &EstimateCycles,
) -> Result<ProtocolBundleDryRunEvidence> {
    validate_materialized_transaction(tx, materialization, "dry-run")?;
    let packed_transaction = tx.data();
    let serialized = packed_transaction.as_slice();
    let serialized_hash = materialization.serialized_transaction_hash.clone();
    let raw_hash = materialization.raw_transaction_hash.clone();
    if materialization.transaction_serialization != "verified" {
        bail!("ProtocolBundle transaction serialization is not verified");
    }
    let mut groups = Vec::with_capacity(materialization.script_groups.len());
    let mut direct_script_group_count = 0usize;
    for group in &materialization.script_groups {
        if group.transaction_bytes_hash != serialized_hash {
            bail!("ProtocolBundle Script Group '{}' is bound to another transaction byte hash", group.artifact);
        }
        let acceptance = if group.direct_script_group {
            direct_script_group_count += 1;
            "accepted-by-aggregate-estimate-cycles"
        } else {
            "not-independently-observed"
        };
        groups.push(ProtocolBundleGroupDryRunEvidence {
            artifact: group.artifact.clone(),
            script_role: group.script_role.clone(),
            script_hash: group.script_hash.clone(),
            transaction_bytes_hash: serialized_hash.clone(),
            acceptance: acceptance.to_string(),
            cycles: None,
        });
    }
    if direct_script_group_count == 0 {
        bail!("ProtocolBundle dry-run evidence contains no direct Script Group");
    }
    Ok(ProtocolBundleDryRunEvidence {
        schema: "cellscript-protocol-bundle-dry-run-v1",
        state: "DryRunProtocolBundleTx",
        bundle_hash: materialization.bundle_hash.clone(),
        raw_transaction_hash: raw_hash,
        serialized_transaction_hash: serialized_hash,
        serialized_transaction_size_bytes: serialized.len(),
        aggregate_cycles: estimate.cycles.value(),
        direct_script_group_count,
        groups,
        ckb_vm_execution: "verified-aggregate",
        cycle_attribution: "aggregate-only-rpc-does-not-report-per-group-cycles",
        tx_pool_acceptance: false,
        chain_evidence: "node-dry-run-uncommitted",
    })
}

fn validate_materialized_transaction(
    tx: &TransactionView,
    materialization: &ProtocolBundleMaterializationEvidence,
    operation: &str,
) -> Result<()> {
    let packed_transaction = tx.data();
    let serialized = packed_transaction.as_slice();
    let serialized_hash = hash_hex(serialized);
    let raw_hash = format!("0x{}", hex::encode(tx.hash().as_slice()));
    if serialized_hash != materialization.serialized_transaction_hash
        || raw_hash != materialization.raw_transaction_hash
        || serialized.len() != materialization.serialized_transaction_size_bytes
    {
        bail!("ProtocolBundle {operation} transaction does not match materialization evidence");
    }
    Ok(())
}

fn validate_live_resolution_binding(
    materialization: &ProtocolBundleMaterializationEvidence,
    live_resolution: &ProtocolBundleLiveResolutionEvidence,
) -> Result<()> {
    if live_resolution.schema != "cellscript-protocol-bundle-live-resolution-v1"
        || live_resolution.state != "LiveResolvedProtocolBundleTx"
        || live_resolution.bundle_hash != materialization.bundle_hash
        || live_resolution.raw_transaction_hash != materialization.raw_transaction_hash
        || live_resolution.serialized_transaction_hash != materialization.serialized_transaction_hash
        || live_resolution.serialized_transaction_size_bytes != materialization.serialized_transaction_size_bytes
        || live_resolution.network_chain_id != materialization.network_chain_id
        || live_resolution.network_genesis_hash != materialization.network_genesis_hash
        || live_resolution.input_capacity_shannons != materialization.input_capacity_shannons
        || live_resolution.output_capacity_shannons != materialization.output_capacity_shannons
        || live_resolution.fee_shannons != materialization.fee_shannons
        || live_resolution.capacity_source != "live-node"
        || live_resolution.inputs.iter().any(|input| input.status != "live-verified")
    {
        bail!("ProtocolBundle live-input evidence is not bound to the materialized transaction");
    }
    if live_resolution.inputs.len() != materialization.live_input_expectations.len()
        || live_resolution.inputs.iter().zip(&materialization.live_input_expectations).any(|(observed, expected)| {
            observed.index != expected.index
                || observed.out_point_tx_hash != expected.out_point_tx_hash
                || observed.out_point_index != expected.out_point_index
                || observed.capacity_shannons != expected.capacity_shannons
                || observed.cell_output_hash != expected.cell_output_hash
                || observed.data_hash != expected.data_hash
        })
    {
        bail!("ProtocolBundle live-input evidence does not preserve every exact input observation");
    }
    Ok(())
}

fn validate_dependency_resolution_binding(
    materialization: &ProtocolBundleMaterializationEvidence,
    dependency_resolution: &ProtocolBundleDependencyResolutionEvidence,
) -> Result<()> {
    let expected_unique_count = materialization
        .code_cell_dep_expectations
        .iter()
        .map(|expected| expected.transaction_cell_dep_index)
        .chain(materialization.deployment_line_cell_expectations.iter().map(|expected| expected.transaction_cell_dep_index))
        .collect::<HashSet<_>>()
        .len();
    let expected_line_count = materialization
        .deployment_line_cell_expectations
        .iter()
        .map(|expected| expected.artifact.as_str())
        .collect::<HashSet<_>>()
        .len();
    if dependency_resolution.schema != "cellscript-protocol-bundle-dependency-resolution-v1"
        || dependency_resolution.state != "LiveDependenciesResolvedProtocolBundleTx"
        || dependency_resolution.bundle_hash != materialization.bundle_hash
        || dependency_resolution.raw_transaction_hash != materialization.raw_transaction_hash
        || dependency_resolution.serialized_transaction_hash != materialization.serialized_transaction_hash
        || dependency_resolution.serialized_transaction_size_bytes != materialization.serialized_transaction_size_bytes
        || dependency_resolution.network_chain_id != materialization.network_chain_id
        || dependency_resolution.network_genesis_hash != materialization.network_genesis_hash
        || dependency_resolution.artifact_count != materialization.code_cell_dep_expectations.len()
        || dependency_resolution.deployment_line_count != expected_line_count
        || dependency_resolution.unique_cell_dep_count != expected_unique_count
        || dependency_resolution.cell_deps.len() != materialization.code_cell_dep_expectations.len()
        || dependency_resolution.deployment_line_cells.len() != materialization.deployment_line_cell_expectations.len()
    {
        bail!("ProtocolBundle dependency evidence is not bound to the materialized transaction");
    }
    for expected in &materialization.code_cell_dep_expectations {
        let Some(observed) = dependency_resolution.cell_deps.iter().find(|observed| observed.artifact == expected.artifact) else {
            bail!("ProtocolBundle dependency evidence is missing artifact '{}'", expected.artifact);
        };
        if observed.transaction_cell_dep_index != expected.transaction_cell_dep_index
            || observed.dep_type != expected.dep_type
            || observed.root_out_point_tx_hash != expected.out_point_tx_hash
            || observed.root_out_point_index != expected.out_point_index
            || observed.artifact_hash != expected.artifact_hash
            || observed.code_data_hash != expected.artifact_hash
            || observed.script_code_hash != expected.script_code_hash
            || observed.script_hash_type != expected.script_hash_type
            || observed.status != "live-code-verified"
            || (observed.dep_type == "code"
                && (observed.resolved_code_out_point_tx_hash != observed.root_out_point_tx_hash
                    || observed.resolved_code_out_point_index != observed.root_out_point_index))
        {
            bail!("ProtocolBundle dependency evidence for artifact '{}' is inconsistent", expected.artifact);
        }
    }
    for expected in &materialization.deployment_line_cell_expectations {
        let Some(observed) = dependency_resolution
            .deployment_line_cells
            .iter()
            .find(|observed| observed.artifact == expected.artifact && observed.cell_role == expected.cell_role)
        else {
            bail!(
                "ProtocolBundle dependency evidence is missing deployment-line artifact '{}' {} Cell",
                expected.artifact,
                expected.cell_role
            );
        };
        if observed.transaction_cell_dep_index != expected.transaction_cell_dep_index
            || observed.out_point_tx_hash != expected.out_point_tx_hash
            || observed.out_point_index != expected.out_point_index
            || observed.lock_script_hash != expected.lock_script_hash
            || observed.type_script_hash != expected.type_script_hash
            || observed.data_hash != expected.data_hash
            || observed.status != "live-deployment-line-cell-verified"
        {
            bail!(
                "ProtocolBundle dependency evidence for deployment-line artifact '{}' {} Cell is inconsistent",
                expected.artifact,
                expected.cell_role
            );
        }
    }
    Ok(())
}

pub(super) fn validate_prepared_unsigned_transaction(
    tx: &TransactionView,
    preparation: &ProtocolBundleReadyToSignEvidence,
) -> Result<()> {
    preparation.validate_identity()?;
    let serialized = tx.data();
    if preparation.schema != "cellscript-protocol-bundle-ready-to-sign-v1"
        || preparation.state != "ReadyToSignProtocolBundleTx"
        || serialized.calc_tx_hash() != tx.hash()
        || format!("0x{}", hex::encode(tx.hash().as_slice())) != preparation.raw_transaction_hash
        || hash_hex(serialized.as_slice()) != preparation.unsigned_serialized_transaction_hash
        || serialized.as_slice().len() != preparation.unsigned_serialized_transaction_size_bytes
        || preparation.signing_authority != "adapter-supplied-sdk-unlockers"
    {
        bail!("ProtocolBundle signing preparation is not bound to the unsigned transaction");
    }
    Ok(())
}

fn validate_signed_transaction(
    signed_tx: &TransactionView,
    materialization: &ProtocolBundleMaterializationEvidence,
    signing: &ProtocolBundleSignedTransactionEvidence,
    operation: &str,
) -> Result<()> {
    let serialized = signed_tx.data();
    if signing.schema != "cellscript-protocol-bundle-signed-transaction-v1"
        || signing.state != "SignedProtocolBundleTx"
        || signing.bundle_hash != materialization.bundle_hash
        || signing.raw_transaction_hash != materialization.raw_transaction_hash
        || signing.unsigned_serialized_transaction_hash != materialization.serialized_transaction_hash
        || format!("0x{}", hex::encode(signed_tx.hash().as_slice())) != signing.raw_transaction_hash
        || hash_hex(serialized.as_slice()) != signing.signed_serialized_transaction_hash
        || serialized.as_slice().len() != signing.signed_serialized_transaction_size_bytes
        || signed_tx.witnesses().len() != signing.witness_count
        || !signing.entry_witness_fields_preserved
        || !signing.all_lock_groups_processed
    {
        bail!("ProtocolBundle {operation} transaction does not match signing evidence");
    }
    Ok(())
}

fn code_cell_matches_expectation(
    observation: &ProtocolBundleLiveCellObservation,
    expected: &ProtocolBundleCodeCellDepExpectation,
) -> bool {
    let data_hash = hash_hex(&observation.data);
    if data_hash != expected.artifact_hash {
        return false;
    }
    match expected.script_hash_type.as_str() {
        "data" | "data1" | "data2" => data_hash == expected.script_code_hash,
        "type" => observation.output.type_().to_opt().is_some_and(|type_script| {
            format!("0x{}", hex::encode(type_script.calc_script_hash().as_slice())) == expected.script_code_hash
        }),
        _ => false,
    }
}

fn out_point_identity(out_point: &OutPoint) -> (String, u32) {
    (format!("0x{}", hex::encode(out_point.tx_hash().as_slice())), out_point.index().unpack())
}

fn dep_type_name(dep_type: ckb_types::packed::Byte) -> Result<&'static str> {
    match dep_type.as_slice().first().copied() {
        Some(0) => Ok("code"),
        Some(1) => Ok("dep_group"),
        _ => bail!("materialized transaction contains an unsupported CellDep type"),
    }
}

fn validate_report_boundary(report: &ReportWire, compiled: bool) -> Result<()> {
    let schema_matches = if compiled {
        report.schema == PROTOCOL_COMPILED_BUNDLE_REPORT_SCHEMA
    } else {
        report.schema == PROTOCOL_BUNDLE_REPORT_SCHEMA || report.schema == PROTOCOL_BUNDLE_SELECTION_REPORT_SCHEMA
    };
    if !schema_matches {
        bail!("unsupported ProtocolBundle report schema {}", report.schema);
    }
    if report.status != "ok" || !report.conflicts.is_empty() {
        bail!("ProtocolBundle must pass offline conflict checking before materialization");
    }
    let structural_status = if compiled { "not-provided" } else { "verified" };
    if report.evidence.get("structural_verification").and_then(Value::as_str) != Some(structural_status) {
        bail!("ProtocolBundle structural verification does not match its admission policy");
    }
    if report.evidence.get("transaction_serialization").and_then(Value::as_str) != Some("not-executed") {
        bail!("ProtocolBundle report is not at the offline pre-materialization boundary");
    }
    let validations = report
        .evidence
        .get("metadata_transaction_validation")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("ProtocolBundle report is missing per-artifact metadata transaction validation"))?;
    if validations.is_empty() || validations.values().any(|validation| validation.get("status").and_then(Value::as_str) != Some("ok"))
    {
        bail!("ProtocolBundle contains a failed or missing metadata transaction validation");
    }
    Ok(())
}

fn validate_compiled_admission(evidence: &Value, bundle: &BundleWire) -> Result<()> {
    if !bundle.open_handles.is_empty() || !bundle.deployment_lines.is_empty() {
        bail!("compiled ProtocolBundle cannot authorize open handles or deployment lines");
    }
    let compiled = evidence["compiled_source_admission"].as_object().context("compiled bundle has no source admission records")?;
    let checks = evidence["metadata_transaction_validation"].as_object().context("compiled bundle has no metadata validation")?;
    let independent = evidence["artifact_admission"].as_object().context("compiled bundle has no artifact admission inventory")?;
    if !independent.is_empty() || compiled.len() != bundle.artifacts.len() || checks.len() != bundle.artifacts.len() {
        bail!("compiled ProtocolBundle source admission does not cover exactly the authored artifacts");
    }
    let mut ids = HashSet::new();
    for artifact in &bundle.artifacts {
        let context = artifact.compiled_source_context.as_deref().context("missing frozen source context identity")?;
        parse_raw_hash32("compiled source context", context)?;
        if !ids.insert(&artifact.id)
            || artifact.exact_role_contracts.is_some()
            || matches!(artifact.script_role, ScriptRoleWire::SpawnedVerifier)
            || artifact.target_profile != "ckb"
            || artifact.deployment.script.hash_type == "type"
            || compiled.get(&artifact.id).and_then(Value::as_str) != Some(context)
            || checks.get(&artifact.id).and_then(|value| value["status"].as_str()) != Some("ok")
        {
            bail!("compiled ProtocolBundle artifact has invalid or contradictory source admission");
        }
    }
    Ok(())
}

fn validate_evidence_coverage(evidence: &Value, bundle: &BundleWire) -> Result<()> {
    if evidence.get("compiled_source_admission").is_some()
        || bundle.artifacts.iter().any(|artifact| artifact.compiled_source_context.is_some())
    {
        bail!("independent ProtocolBundle cannot use compiled-source admission");
    }
    let artifact_ids = bundle.artifacts.iter().map(|artifact| artifact.id.as_str()).collect::<HashSet<_>>();
    if artifact_ids.len() != bundle.artifacts.len() {
        bail!("resolved ProtocolBundle contains duplicate artifact identities");
    }
    let admissions = evidence
        .get("artifact_admission")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("ProtocolBundle report is missing artifact admission evidence"))?;
    let validations = evidence
        .get("metadata_transaction_validation")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("ProtocolBundle report is missing metadata transaction validation evidence"))?;
    if admissions.len() != bundle.artifacts.len() || validations.len() != bundle.artifacts.len() {
        bail!("ProtocolBundle evidence does not cover every selected artifact exactly once");
    }
    for artifact in &bundle.artifacts {
        let admission = admissions
            .get(&artifact.id)
            .ok_or_else(|| anyhow::anyhow!("artifact '{}' is missing standalone admission evidence", artifact.id))?;
        for field in
            ["binding_verification", "structural_verification", "lowering_record_verification", "typed_semantics_verification"]
        {
            if admission.get(field).and_then(Value::as_str) != Some("verified") {
                bail!("artifact '{}' admission field '{}' is not verified", artifact.id, field);
            }
        }
        if validations.get(&artifact.id).and_then(|validation| validation.get("status")).and_then(Value::as_str) != Some("ok") {
            bail!("artifact '{}' metadata transaction validation is not ok", artifact.id);
        }
    }
    if admissions.keys().any(|id| !artifact_ids.contains(id.as_str()))
        || validations.keys().any(|id| !artifact_ids.contains(id.as_str()))
    {
        bail!("ProtocolBundle evidence contains an unknown artifact identity");
    }
    let expected_lines = bundle.deployment_lines.iter().map(|line| line.artifact.as_str()).collect::<HashSet<_>>();
    let line_admissions = evidence.get("deployment_line_admission").and_then(Value::as_object);
    if expected_lines.is_empty() {
        if line_admissions.is_some_and(|admissions| !admissions.is_empty()) {
            bail!("ProtocolBundle evidence contains deployment-line admission without a bound line");
        }
    } else {
        let line_admissions = line_admissions
            .ok_or_else(|| anyhow::anyhow!("ProtocolBundle report is missing deployment-line admission verification"))?;
        if line_admissions.len() != expected_lines.len()
            || expected_lines.iter().any(|artifact| line_admissions.get(*artifact).and_then(Value::as_str) != Some("verified"))
            || line_admissions.keys().any(|artifact| !expected_lines.contains(artifact.as_str()))
        {
            bail!("ProtocolBundle deployment-line evidence does not cover every selected line exactly once");
        }
    }
    Ok(())
}

struct CapacityEvidence {
    input: u64,
    output: u64,
    occupied_output: u64,
    fee: u64,
    live_input_expectations: Vec<ProtocolBundleLiveInputExpectation>,
}

fn materialize_transaction(transaction: &TransactionWire) -> Result<(TransactionView, CapacityEvidence)> {
    let _policy_bindings = (
        require_hash32("fee_policy_hash", &transaction.fee_policy_hash)?,
        require_hash32("change_policy_hash", &transaction.change_policy_hash)?,
        &transaction.bounded_output_plan_evidence,
        &transaction.builder_assumption_evidence,
    );
    if transaction.inputs.is_empty() {
        bail!("ProtocolBundle materialization requires at least one input");
    }
    let mut builder = TransactionBuilder::default();
    let mut seen_inputs = HashSet::new();
    let mut input_capacity = 0u64;
    let mut live_input_expectations = Vec::with_capacity(transaction.inputs.len());
    for (index, cell) in transaction.inputs.iter().enumerate() {
        require_hash32(&format!("inputs[{index}].cell_commitment"), &cell.cell_commitment)?;
        let out_point = cell.out_point.as_ref().ok_or_else(|| anyhow::anyhow!("inputs[{index}] is missing concrete out_point"))?;
        let packed_out_point = parse_out_point(&format!("inputs[{index}].out_point"), out_point)?;
        if !seen_inputs.insert(packed_out_point.as_slice().to_vec()) {
            bail!("ProtocolBundle contains duplicate input OutPoint at inputs[{index}]");
        }
        let input = CellInput::new_builder().previous_output(packed_out_point).since(cell.since.unwrap_or(0)).build();
        builder.input(input);
        let input_data = Bytes::from(parse_hex(
            &format!("inputs[{index}].data"),
            cell.data.as_deref().ok_or_else(|| anyhow::anyhow!("inputs[{index}] is missing exact live Cell data"))?,
        )?);
        let mut expected_output =
            CellOutput::new_builder().capacity(cell.capacity).lock(parse_script(&format!("inputs[{index}].lock"), &cell.lock)?);
        if let Some(type_script) = &cell.type_script {
            expected_output = expected_output.type_(Some(parse_script(&format!("inputs[{index}].type"), type_script)?).pack());
        }
        let expected_output = expected_output.build();
        live_input_expectations.push(ProtocolBundleLiveInputExpectation {
            index: u32::try_from(index).context("ProtocolBundle input index does not fit in u32")?,
            out_point_tx_hash: out_point.tx_hash.clone(),
            out_point_index: out_point.index,
            capacity_shannons: cell.capacity,
            cell_output_hash: hash_hex(expected_output.as_slice()),
            data_hash: hash_hex(&input_data),
        });
        input_capacity = input_capacity
            .checked_add(cell.capacity)
            .ok_or_else(|| anyhow::anyhow!("ProtocolBundle input capacity total overflow"))?;
    }

    let mut output_capacity = 0u64;
    let mut occupied_output_capacity = 0u64;
    for (index, cell) in transaction.outputs.iter().enumerate() {
        require_hash32(&format!("outputs[{index}].cell_commitment"), &cell.cell_commitment)?;
        if cell.out_point.is_some() || cell.since.is_some() {
            bail!("outputs[{index}] must not contain input-only out_point or since fields");
        }
        let data_hex = cell.data.as_deref().ok_or_else(|| anyhow::anyhow!("outputs[{index}] is missing concrete data bytes"))?;
        let data = Bytes::from(parse_hex(&format!("outputs[{index}].data"), data_hex)?);
        let mut output_builder =
            CellOutput::new_builder().capacity(cell.capacity).lock(parse_script(&format!("outputs[{index}].lock"), &cell.lock)?);
        if let Some(type_script) = &cell.type_script {
            output_builder = output_builder.type_(Some(parse_script(&format!("outputs[{index}].type"), type_script)?).pack());
        }
        let output = output_builder.build();
        let occupied = output.occupied_capacity(Capacity::bytes(data.len())?)?.as_u64();
        if cell.capacity < occupied {
            bail!("outputs[{index}] capacity {} is below occupied capacity {occupied}", cell.capacity);
        }
        output_capacity = output_capacity
            .checked_add(cell.capacity)
            .ok_or_else(|| anyhow::anyhow!("ProtocolBundle output capacity total overflow"))?;
        occupied_output_capacity = occupied_output_capacity
            .checked_add(occupied)
            .ok_or_else(|| anyhow::anyhow!("ProtocolBundle occupied output capacity total overflow"))?;
        builder.output(output);
        builder.output_data(data.pack());
    }

    for (index, witness) in transaction.witnesses.iter().enumerate() {
        builder.witness(witness::pack_slot(index, witness)?.pack());
    }
    for (index, dep) in transaction.cell_deps.iter().enumerate() {
        builder.cell_dep(parse_cell_dep(&format!("cell_deps[{index}]"), dep)?);
    }
    for (index, header) in transaction.header_deps.iter().enumerate() {
        builder.header_dep(parse_byte32(&format!("header_deps[{index}]"), header)?.pack());
    }

    let fee = input_capacity
        .checked_sub(output_capacity)
        .ok_or_else(|| anyhow::anyhow!("ProtocolBundle output capacity {output_capacity} exceeds input capacity {input_capacity}"))?;
    Ok((
        builder.build(),
        CapacityEvidence {
            input: input_capacity,
            output: output_capacity,
            occupied_output: occupied_output_capacity,
            fee,
            live_input_expectations,
        },
    ))
}

fn resolve_code_cell_dep_expectations(bundle: &BundleWire) -> Result<Vec<ProtocolBundleCodeCellDepExpectation>> {
    let mut expectations = Vec::with_capacity(bundle.artifacts.len());
    for artifact in &bundle.artifacts {
        let artifact_hash = parse_raw_hash32(&format!("artifact '{}'.artifact_hash", artifact.id), &artifact.artifact_hash)?;
        let deployment_hash =
            parse_raw_hash32(&format!("artifact '{}'.deployment.artifact_hash", artifact.id), &artifact.deployment.artifact_hash)?;
        if artifact_hash != deployment_hash {
            bail!("artifact '{}' deployment hash differs from its admitted artifact hash", artifact.id);
        }
        let script = parse_script(&format!("artifact '{}'.deployment.script", artifact.id), &artifact.deployment.script)?;
        let expected_hash_type = match artifact.target_profile.as_str() {
            "ckb" => "data2",
            "ckb-type-hash" => "type",
            other => bail!("artifact '{}' has unsupported CKB target profile '{other}'", artifact.id),
        };
        if artifact.deployment.script.hash_type != expected_hash_type {
            bail!(
                "artifact '{}' target profile '{}' requires deployment hash_type '{}'",
                artifact.id,
                artifact.target_profile,
                expected_hash_type
            );
        }
        let script_code_hash = format!("0x{}", hex::encode(script.code_hash().as_slice()));
        let artifact_hash = format!("0x{}", hex::encode(artifact_hash));
        if artifact.deployment.script.hash_type != "type" && script_code_hash != artifact_hash {
            bail!("artifact '{}' data-hash Script identity differs from its admitted ELF hash", artifact.id);
        }
        let transaction_cell_dep_index =
            bundle.transaction.cell_deps.iter().position(|dep| dep == &artifact.deployment.code_cell_dep).ok_or_else(|| {
                anyhow::anyhow!("artifact '{}' deployment code CellDep is absent from the concrete transaction", artifact.id)
            })?;
        expectations.push(ProtocolBundleCodeCellDepExpectation {
            artifact: artifact.id.clone(),
            transaction_cell_dep_index: u32::try_from(transaction_cell_dep_index)
                .map_err(|_| anyhow::anyhow!("artifact '{}' code CellDep index does not fit in u32", artifact.id))?,
            out_point_tx_hash: artifact.deployment.code_cell_dep.out_point.tx_hash.clone(),
            out_point_index: artifact.deployment.code_cell_dep.out_point.index,
            dep_type: artifact.deployment.code_cell_dep.dep_type.clone(),
            artifact_hash,
            script_code_hash,
            script_hash_type: artifact.deployment.script.hash_type.clone(),
        });
    }
    expectations.sort_by(|left, right| left.artifact.cmp(&right.artifact));
    Ok(expectations)
}

fn resolve_deployment_line_admission_expectations(
    bundle: &BundleWire,
    code_expectations: &[ProtocolBundleCodeCellDepExpectation],
) -> Result<Vec<ProtocolBundleDeploymentLineCellExpectation>> {
    let required_artifacts = bundle
        .artifacts
        .iter()
        .filter(|artifact| artifact.target_profile == "ckb-type-hash")
        .map(|artifact| artifact.id.as_str())
        .collect::<HashSet<_>>();
    let supplied_artifacts = bundle.deployment_lines.iter().map(|line| line.artifact.as_str()).collect::<HashSet<_>>();
    if required_artifacts != supplied_artifacts || supplied_artifacts.len() != bundle.deployment_lines.len() {
        bail!("resolved ProtocolBundle must carry exactly one deployment-line admission for every ckb-type-hash artifact");
    }
    let mut expectations = Vec::with_capacity(bundle.deployment_lines.len() * 2);
    let mut artifacts = HashSet::new();
    for line in &bundle.deployment_lines {
        if line.schema != DEPLOYMENT_LINE_ADMISSION_EVIDENCE_SCHEMA || line.version != 1 {
            bail!("deployment-line artifact '{}' has an unsupported admission evidence schema/version", line.artifact);
        }
        if !artifacts.insert(line.artifact.as_str()) {
            bail!("deployment-line artifact '{}' has duplicate admission evidence", line.artifact);
        }
        if line.receipt.schema != DEPLOYMENT_LINE_RECEIPT_SCHEMA
            || line.receipt.version != DEPLOYMENT_LINE_RECEIPT_VERSION
            || line.receipt.status != "active"
        {
            bail!("deployment-line artifact '{}' does not carry an active supported receipt", line.artifact);
        }
        if line.handle.schema != DEPLOYMENT_LINE_VALUE_SCHEMA
            || line.handle.version != 1
            || line.handle.encoding != DEPLOYMENT_LINE_HANDLE_ENCODING
        {
            bail!("deployment-line artifact '{}' has an unsupported handle schema/version/encoding", line.artifact);
        }
        let handle = parse_hex(&format!("deployment-line artifact '{}'.handle", line.artifact), &line.handle.encoded)?;
        if handle.len() != DEPLOYMENT_LINE_HANDLE_BYTES {
            bail!("deployment-line artifact '{}' handle must contain exactly {DEPLOYMENT_LINE_HANDLE_BYTES} bytes", line.artifact);
        }
        let admission_type_hash = require_hash32(
            &format!("deployment-line artifact '{}'.receipt.admission_cell_type_hash", line.artifact),
            &line.receipt.admission_cell_type_hash,
        )?;
        if &handle[..DEPLOYMENT_LINE_HANDLE_MAGIC.len()] != DEPLOYMENT_LINE_HANDLE_MAGIC
            || handle[DEPLOYMENT_LINE_HANDLE_STATUS_OFFSET] != DEPLOYMENT_LINE_HANDLE_STATUS_ACTIVE
            || handle[DEPLOYMENT_LINE_HANDLE_ADMISSION_TYPE_HASH_OFFSET..DEPLOYMENT_LINE_HANDLE_ADMISSION_TYPE_HASH_OFFSET + 32]
                != admission_type_hash
        {
            bail!("deployment-line artifact '{}' fixed handle header disagrees with its active admission receipt", line.artifact);
        }
        let exact_bytes = &handle[DEPLOYMENT_LINE_HANDLE_EXACT_HANDLE_OFFSET..];
        if handle[DEPLOYMENT_LINE_HANDLE_CLASS_OFFSET] != exact_bytes[EXACT_HANDLE_CLASS_OFFSET]
            || handle[DEPLOYMENT_LINE_HANDLE_ROLE_OFFSET] != exact_bytes[EXACT_HANDLE_ROLE_OFFSET]
            || handle[DEPLOYMENT_LINE_HANDLE_RESERVED_OFFSET
                ..DEPLOYMENT_LINE_HANDLE_RESERVED_OFFSET + DEPLOYMENT_LINE_HANDLE_RESERVED_BYTES]
                .iter()
                .any(|byte| *byte != 0)
            || handle[DEPLOYMENT_LINE_HANDLE_SEQUENCE_OFFSET..DEPLOYMENT_LINE_HANDLE_SEQUENCE_OFFSET + 8]
                != line.receipt.sequence.to_le_bytes()
        {
            bail!(
                "deployment-line artifact '{}' line class, role, reserved bytes or sequence disagree with its receipt and exact version",
                line.artifact
            );
        }
        // The embedded exact version is rebuilt from the receipt the line
        // carries: its class, role and reserved bytes, and the Script,
        // interface, artifact, target-profile and runtime-ABI hashes it names.
        let expected_exact = cellscript::script_handle::exact_script_handle_value_from_receipt(&line.receipt.current_exact_receipt)
            .map_err(|error| {
                anyhow::anyhow!("deployment-line artifact '{}' carries no exact version the compiler defines: {error}", line.artifact)
            })?;
        if expected_exact.encoded.trim_start_matches("0x") != hex::encode(exact_bytes) {
            bail!("deployment-line artifact '{}' line embeds another exact version than its receipt states", line.artifact);
        }
        let admission_data =
            parse_hex(&format!("deployment-line artifact '{}'.admission_cell_data", line.artifact), &line.admission_cell_data)?;
        let mut expected_admission_data = Vec::with_capacity(DEPLOYMENT_LINE_COMMITMENT_MAGIC.len() + 32);
        expected_admission_data.extend_from_slice(DEPLOYMENT_LINE_COMMITMENT_MAGIC);
        expected_admission_data.extend_from_slice(&blake2b_256(&handle));
        if admission_data != expected_admission_data {
            bail!("deployment-line artifact '{}' admission data does not commit the full line handle", line.artifact);
        }

        let artifact = bundle
            .artifacts
            .iter()
            .find(|artifact| artifact.id == line.artifact)
            .ok_or_else(|| anyhow::anyhow!("deployment-line admission references unknown artifact '{}'", line.artifact))?;
        if artifact.deployment.script != line.receipt.stable_script {
            bail!("deployment-line artifact '{}' stable Script differs from the admitted deployment", line.artifact);
        }
        // The exact version the line admits is this bundle's artifact: an
        // active admission Cell of another revision selects none of this ELF.
        let exact = &line.receipt.current_exact_receipt;
        if exact.artifact_hash.trim_start_matches("0x") != artifact.artifact_hash.trim_start_matches("0x") {
            bail!("deployment-line artifact '{}' admits the exact version of another artifact", line.artifact);
        }
        // The exact version's deployment, read as this report spells one.
        let exact_script: ScriptWire = serde_json::from_value(serde_json::to_value(&exact.deployment.script)?).map_err(|error| {
            anyhow::anyhow!("deployment-line artifact '{}' exact version has no Script identity: {error}", line.artifact)
        })?;
        let exact_code_out_point: OutPointWire =
            serde_json::from_value(serde_json::to_value(&exact.deployment.code_cell_dep.out_point)?).map_err(|error| {
                anyhow::anyhow!("deployment-line artifact '{}' exact version has no code Cell out point: {error}", line.artifact)
            })?;
        if exact_script != artifact.deployment.script || exact_code_out_point != artifact.deployment.code_cell_dep.out_point {
            bail!("deployment-line artifact '{}' exact version names another deployment", line.artifact);
        }
        let code_expectation = code_expectations
            .iter()
            .find(|expected| expected.artifact == line.artifact)
            .ok_or_else(|| anyhow::anyhow!("deployment-line artifact '{}' has no code CellDep expectation", line.artifact))?;
        if code_expectation.dep_type != "code"
            || code_expectation.transaction_cell_dep_index != line.code_cell_dep_index
            || line.code_cell.out_point != artifact.deployment.code_cell_dep.out_point
            || line.code_cell.data_hash != artifact.artifact_hash
        {
            bail!("deployment-line artifact '{}' code Cell evidence differs from the admitted direct code CellDep", line.artifact);
        }

        let admission = deployment_line_cell_expectation(
            bundle,
            &line.artifact,
            "admission",
            line.admission_cell_dep_index,
            &line.admission_cell,
        )?;
        if admission.type_script_hash != line.receipt.admission_cell_type_hash || admission.data_hash != hash_hex(&admission_data) {
            bail!("deployment-line artifact '{}' admission Cell identity or data differs from its receipt", line.artifact);
        }
        let code = deployment_line_cell_expectation(bundle, &line.artifact, "code", line.code_cell_dep_index, &line.code_cell)?;
        if code.type_script_hash != code_expectation.script_code_hash || code.data_hash != code_expectation.artifact_hash {
            bail!("deployment-line artifact '{}' code Cell identity or data differs from its checked ELF", line.artifact);
        }
        if admission.transaction_cell_dep_index == code.transaction_cell_dep_index
            || admission.type_script_hash == code.type_script_hash
            || line.admission_cell.out_point == line.code_cell.out_point
        {
            bail!("deployment-line artifact '{}' admission and code Cells are not distinct", line.artifact);
        }
        expectations.push(admission);
        expectations.push(code);
    }
    expectations.sort_by(|left, right| {
        (left.artifact.as_str(), left.cell_role.as_str()).cmp(&(right.artifact.as_str(), right.cell_role.as_str()))
    });
    Ok(expectations)
}

fn deployment_line_cell_expectation(
    bundle: &BundleWire,
    artifact: &str,
    cell_role: &str,
    transaction_cell_dep_index: u32,
    cell: &DeploymentLineCellWire,
) -> Result<ProtocolBundleDeploymentLineCellExpectation> {
    let cell_dep = bundle.transaction.cell_deps.get(transaction_cell_dep_index as usize).ok_or_else(|| {
        anyhow::anyhow!("deployment-line artifact '{artifact}' {cell_role} CellDep index is outside the transaction")
    })?;
    if cell_dep.dep_type != "code" || cell_dep.out_point != cell.out_point {
        bail!("deployment-line artifact '{artifact}' {cell_role} Cell evidence differs from its direct transaction CellDep");
    }
    let lock = parse_script(&format!("deployment-line artifact '{artifact}'.{cell_role}_cell.lock"), &cell.lock)?;
    let type_script = parse_script(&format!("deployment-line artifact '{artifact}'.{cell_role}_cell.type_script"), &cell.type_script)?;
    let type_args =
        parse_hex(&format!("deployment-line artifact '{artifact}'.{cell_role}_cell.type_script.args"), &cell.type_script.args)?;
    if cell.type_script.code_hash != format!("0x{}", hex::encode(CKB_TYPE_ID_CODE_HASH))
        || cell.type_script.hash_type != "type"
        || type_args.len() != 32
    {
        bail!("deployment-line artifact '{artifact}' {cell_role} Cell must use the built-in CKB TYPE_ID Script");
    }
    let data_hash = parse_raw_hash32(&format!("deployment-line artifact '{artifact}'.{cell_role}_cell.data_hash"), &cell.data_hash)?;
    Ok(ProtocolBundleDeploymentLineCellExpectation {
        artifact: artifact.to_string(),
        cell_role: cell_role.to_string(),
        transaction_cell_dep_index,
        out_point_tx_hash: cell.out_point.tx_hash.clone(),
        out_point_index: cell.out_point.index,
        lock_script_hash: format!("0x{}", hex::encode(lock.calc_script_hash().as_slice())),
        type_script_hash: format!("0x{}", hex::encode(type_script.calc_script_hash().as_slice())),
        data_hash: format!("0x{}", hex::encode(data_hash)),
    })
}

fn resolve_script_groups(bundle: &BundleWire, transaction_bytes_hash: &str) -> Result<Vec<ProtocolBundleScriptGroupEvidence>> {
    let input_locks = bundle
        .transaction
        .inputs
        .iter()
        .enumerate()
        .map(|(index, cell)| parse_script(&format!("inputs[{index}].lock"), &cell.lock).map(|script| (index, script)))
        .collect::<Result<Vec<_>>>()?;
    let input_types = bundle
        .transaction
        .inputs
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            cell.type_script
                .as_ref()
                .map(|script| parse_script(&format!("inputs[{index}].type"), script))
                .transpose()
                .map(|script| (index, script))
        })
        .collect::<Result<Vec<_>>>()?;
    let output_types = bundle
        .transaction
        .outputs
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            cell.type_script
                .as_ref()
                .map(|script| parse_script(&format!("outputs[{index}].type"), script))
                .transpose()
                .map(|script| (index, script))
        })
        .collect::<Result<Vec<_>>>()?;

    let mut groups = Vec::with_capacity(bundle.artifacts.len());
    for artifact in &bundle.artifacts {
        let selected = parse_script(&format!("artifact '{}'.deployment.script", artifact.id), &artifact.deployment.script)?;
        let selected_bytes = selected.as_slice();
        let input_indexes = match artifact.script_role {
            ScriptRoleWire::Lock => input_locks
                .iter()
                .filter(|(_, script)| script.as_slice() == selected_bytes)
                .map(|(index, _)| *index)
                .collect::<Vec<_>>(),
            ScriptRoleWire::Type => input_types
                .iter()
                .filter_map(|(index, script)| script.as_ref().filter(|script| script.as_slice() == selected_bytes).map(|_| *index))
                .collect::<Vec<_>>(),
            ScriptRoleWire::SpawnedVerifier => Vec::new(),
        };
        let output_indexes = match artifact.script_role {
            ScriptRoleWire::Type => output_types
                .iter()
                .filter_map(|(index, script)| script.as_ref().filter(|script| script.as_slice() == selected_bytes).map(|_| *index))
                .collect::<Vec<_>>(),
            ScriptRoleWire::Lock | ScriptRoleWire::SpawnedVerifier => Vec::new(),
        };
        let direct_script_group = !matches!(artifact.script_role, ScriptRoleWire::SpawnedVerifier);
        if direct_script_group && input_indexes.is_empty() && output_indexes.is_empty() {
            bail!("artifact '{}' selected Script does not occur in a concrete transaction Script Group", artifact.id);
        }
        if direct_script_group && !artifact_has_matching_role_claim(artifact, &bundle.roles, &input_indexes, &output_indexes) {
            bail!("artifact '{}' has no role claim bound to its selected Script Group", artifact.id);
        }
        let code_cell_dep_index =
            bundle.transaction.cell_deps.iter().position(|dep| dep == &artifact.deployment.code_cell_dep).ok_or_else(|| {
                anyhow::anyhow!("artifact '{}' deployment code CellDep is absent from the concrete transaction", artifact.id)
            })?;
        let code_cell_dep_index = u32::try_from(code_cell_dep_index)
            .map_err(|_| anyhow::anyhow!("artifact '{}' code CellDep index does not fit in u32", artifact.id))?;
        groups.push(ProtocolBundleScriptGroupEvidence {
            artifact: artifact.id.clone(),
            entry_kind: artifact.entry.kind.clone(),
            entry: artifact.entry.name.clone(),
            script_role: script_role_name(artifact.script_role).to_string(),
            script_hash: format!("0x{}", hex::encode(selected.calc_script_hash().as_slice())),
            direct_script_group,
            input_indexes: index_bindings(&input_indexes)?,
            output_indexes: index_bindings(&output_indexes)?,
            code_cell_dep_index,
            transaction_bytes_hash: transaction_bytes_hash.to_string(),
            execution: "not-executed".to_string(),
        });
    }
    groups.sort_by(|left, right| left.artifact.cmp(&right.artifact));
    Ok(groups)
}

fn artifact_has_matching_role_claim(
    artifact: &ArtifactWire,
    roles: &[RoleWire],
    input_indexes: &[usize],
    output_indexes: &[usize],
) -> bool {
    roles.iter().any(|role| {
        if role.artifact != artifact.id {
            return false;
        }
        let Ok(index) = usize::try_from(role.index) else {
            return false;
        };
        match role.location {
            CellLocationWire::Input => input_indexes.contains(&index),
            CellLocationWire::Output => output_indexes.contains(&index),
        }
    })
}

fn index_bindings(indexes: &[usize]) -> Result<Vec<ProtocolBundleIndexBinding>> {
    indexes
        .iter()
        .enumerate()
        .map(|(group_index, global_index)| {
            Ok(ProtocolBundleIndexBinding {
                global_index: u32::try_from(*global_index).context("global Script Group index does not fit in u32")?,
                group_index: u32::try_from(group_index).context("group-relative Script index does not fit in u32")?,
            })
        })
        .collect()
}

fn parse_witness(index: usize, witness: &WitnessArgsWire) -> Result<WitnessArgs> {
    let mut builder = WitnessArgs::new_builder();
    for (field, commitment, bytes) in [
        ("lock", witness.lock.as_deref(), witness.lock_bytes.as_deref()),
        ("input_type", witness.input_type.as_deref(), witness.input_type_bytes.as_deref()),
        ("output_type", witness.output_type.as_deref(), witness.output_type_bytes.as_deref()),
    ] {
        let materialized = match (commitment, bytes) {
            (Some(_), None) => bail!("witnesses[{index}].{field} is committed but has no materialized bytes"),
            // Bytes are packed as they are: nothing here states what bytes
            // without a commitment are, so none are packed.
            (None, Some(_)) => bail!("witnesses[{index}].{field}_bytes has no {field} commitment"),
            (Some(commitment), Some(bytes)) => {
                let raw = parse_hex(&format!("witnesses[{index}].{field}_bytes"), bytes)?;
                require_hash32(&format!("witnesses[{index}].{field}"), commitment)?;
                if hash_hex(&raw) != commitment {
                    bail!("witnesses[{index}].{field}_bytes does not match its commitment");
                }
                Some(Bytes::from(raw))
            }
            (None, None) => None,
        };
        match field {
            "lock" => builder = builder.lock(materialized.pack()),
            "input_type" => builder = builder.input_type(materialized.pack()),
            "output_type" => builder = builder.output_type(materialized.pack()),
            _ => unreachable!(),
        }
    }
    Ok(builder.build())
}

fn parse_script(label: &str, script: &ScriptWire) -> Result<Script> {
    let code_hash = parse_byte32(&format!("{label}.code_hash"), &script.code_hash)?;
    let hash_type = match script.hash_type.as_str() {
        "data" => ScriptHashType::Data,
        "type" => ScriptHashType::Type,
        "data1" => ScriptHashType::Data1,
        "data2" => ScriptHashType::Data2,
        other => bail!("unsupported {label}.hash_type '{other}'"),
    };
    let args = Bytes::from(parse_hex(&format!("{label}.args"), &script.args)?);
    Ok(Script::new_builder().code_hash(code_hash.pack()).hash_type(hash_type).args(args.pack()).build())
}

fn parse_out_point(label: &str, out_point: &OutPointWire) -> Result<OutPoint> {
    Ok(OutPoint::new_builder()
        .tx_hash(parse_byte32(&format!("{label}.tx_hash"), &out_point.tx_hash)?.pack())
        .index(out_point.index)
        .build())
}

fn parse_cell_dep(label: &str, dep: &CellDepWire) -> Result<CellDep> {
    let dep_type = match dep.dep_type.as_str() {
        "code" => DepType::Code,
        "dep_group" => DepType::DepGroup,
        other => bail!("unsupported {label}.dep_type '{other}'"),
    };
    Ok(CellDep::new_builder().out_point(parse_out_point(&format!("{label}.out_point"), &dep.out_point)?).dep_type(dep_type).build())
}

fn parse_byte32(label: &str, value: &str) -> Result<[u8; 32]> {
    let bytes = parse_hex(label, value)?;
    if bytes.len() != 32 {
        bail!("{label} must be exactly 32 bytes");
    }
    let mut result = [0u8; 32];
    result.copy_from_slice(&bytes);
    Ok(result)
}

fn parse_raw_hash32(label: &str, value: &str) -> Result<[u8; 32]> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
        bail!("{label} must use canonical 32-byte lowercase hex without a prefix");
    }
    let bytes = hex::decode(value).with_context(|| format!("failed to decode {label}"))?;
    let mut result = [0u8; 32];
    result.copy_from_slice(&bytes);
    Ok(result)
}

fn parse_hex(label: &str, value: &str) -> Result<Vec<u8>> {
    let Some(raw) = value.strip_prefix("0x") else {
        bail!("{label} must use canonical 0x-prefixed lowercase hex");
    };
    if !raw.len().is_multiple_of(2) || !raw.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
        bail!("{label} must use canonical even-length lowercase hex");
    }
    hex::decode(raw).with_context(|| format!("failed to decode {label}"))
}

fn require_hash32(label: &str, value: &str) -> Result<[u8; 32]> {
    parse_byte32(label, value)
}

fn hash_hex(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(blake2b_256(bytes)))
}

fn script_role_name(role: ScriptRoleWire) -> &'static str {
    match role {
        ScriptRoleWire::Lock => "lock",
        ScriptRoleWire::Type => "type",
        ScriptRoleWire::SpawnedVerifier => "spawned-verifier",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod recovery;

    fn script(byte: &str) -> Value {
        serde_json::json!({
            "code_hash": format!("0x{}", byte.repeat(64)),
            "hash_type": "data2",
            "args": "0x",
        })
    }

    fn cell_dep(byte: &str) -> Value {
        serde_json::json!({
            "out_point": { "tx_hash": format!("0x{}", byte.repeat(64)), "index": 0 },
            "dep_type": "code",
        })
    }

    fn report() -> Value {
        let lock = script("1");
        let type_script = script("2");
        let lock_dep = cell_dep("3");
        let type_dep = cell_dep("4");
        let witness_bytes = "0x0102";
        let witness_commitment = hash_hex(&[1, 2]);
        let bundle = serde_json::json!({
            "schema": PROTOCOL_BUNDLE_SCHEMA,
            "network": { "chain_id": "ckb-testnet", "genesis_hash": format!("0x{}", "0".repeat(64)) },
            "artifacts": [
                {
                    "id": "auth",
                    "package_coordinate": "example/auth@1.0.0",
                    "lock_node_id": "auth-node",
                    "entry": { "kind": "lock", "name": "authorize" },
                    "script_role": "lock",
                    "deployment": {
                        "network": { "chain_id": "ckb-testnet", "genesis_hash": format!("0x{}", "0".repeat(64)) },
                        "artifact_hash": "1".repeat(64),
                        "script": lock.clone(),
                        "code_cell_dep": lock_dep.clone(),
                    },
                    "compiler_version": "0.26.0",
                    "edition": "2027",
                    "metadata_schema_version": 71,
                    "artifact_hash": "1".repeat(64),
                    "metadata_hash": "2".repeat(64),
                    "typed_semantics_hash": "3".repeat(64),
                    "lowering_record_hash": "4".repeat(64),
                    "source_map_hash": "5".repeat(64),
                    "interface_hash": "6".repeat(64),
                    "target_profile": "ckb",
                    "target_profile_hash": "7".repeat(64),
                    "runtime_abi_hash": "9".repeat(64),
                    "verified_bundle_id": "8".repeat(64),
                },
                {
                    "id": "token",
                    "package_coordinate": "example/token@1.0.0",
                    "lock_node_id": "token-node",
                    "entry": { "kind": "action", "name": "transfer" },
                    "script_role": "type",
                    "deployment": {
                        "network": { "chain_id": "ckb-testnet", "genesis_hash": format!("0x{}", "0".repeat(64)) },
                        "artifact_hash": "2".repeat(64),
                        "script": type_script.clone(),
                        "code_cell_dep": type_dep.clone(),
                    },
                    "compiler_version": "0.26.0",
                    "edition": "2027",
                    "metadata_schema_version": 71,
                    "artifact_hash": "2".repeat(64),
                    "metadata_hash": "a".repeat(64),
                    "typed_semantics_hash": "b".repeat(64),
                    "lowering_record_hash": "c".repeat(64),
                    "source_map_hash": "d".repeat(64),
                    "interface_hash": "e".repeat(64),
                    "target_profile": "ckb",
                    "target_profile_hash": "7".repeat(64),
                    "runtime_abi_hash": "9".repeat(64),
                    "builder_manifest_hash": "f".repeat(64),
                    "verified_bundle_id": "0".repeat(64),
                },
            ],
            "transaction": {
                "version": 0,
                "inputs": [{
                    "cell_commitment": format!("0x{}", "5".repeat(64)),
                    "capacity": 120_000_000_000u64,
                    "lock": lock,
                    "type": type_script.clone(),
                    "out_point": { "tx_hash": format!("0x{}", "6".repeat(64)), "index": 0 },
                    "since": 0,
                    "data": "0x",
                }],
                "outputs": [{
                    "cell_commitment": format!("0x{}", "7".repeat(64)),
                    "capacity": 100_000_000_000u64,
                    "lock": script("1"),
                    "type": type_script,
                    "data": "0x0102",
                }],
                "witnesses": [{ "lock": witness_commitment, "lock_bytes": witness_bytes }],
                "cell_deps": [lock_dep, type_dep],
                "header_deps": [],
                "fee_policy_hash": format!("0x{}", "8".repeat(64)),
                "change_policy_hash": format!("0x{}", "9".repeat(64)),
                "builder_assumption_evidence": {},
            },
            "roles": [
                { "artifact": "auth", "name": "auth-input", "location": "input", "index": 0, "ownership": "shared-read" },
                { "artifact": "token", "name": "token-input", "location": "input", "index": 0, "ownership": "exclusive" },
            ],
            "witnesses": [],
            "cell_deps": [],
            "header_deps": [],
            "policies": [],
        });
        let bundle_hash = canonical_hash(PROTOCOL_BUNDLE_HASH_DOMAIN, &bundle).unwrap();
        serde_json::json!({
            "schema": PROTOCOL_BUNDLE_REPORT_SCHEMA,
            "status": "ok",
            "bundle_hash": bundle_hash,
            "bundle": bundle,
            "conflicts": [],
            "evidence": {
                "schema": "cellscript-protocol-bundle-evidence-v1",
                "structural_verification": "verified",
                "artifact_admission": {
                    "auth": {
                        "binding_verification": "verified",
                        "structural_verification": "verified",
                        "lowering_record_verification": "verified",
                        "typed_semantics_verification": "verified",
                    },
                    "token": {
                        "binding_verification": "verified",
                        "structural_verification": "verified",
                        "lowering_record_verification": "verified",
                        "typed_semantics_verification": "verified",
                    },
                },
                "metadata_transaction_validation": {
                    "auth": { "status": "ok" },
                    "token": { "status": "ok" },
                },
                "transaction_serialization": "not-executed",
                "ckb_vm_execution": "not-executed",
                "chain_evidence": "not-executed",
                "exact_transaction_hash": null,
                "note": "offline",
            },
        })
    }

    /// The digest the compiler gives a target profile, as a checked artifact
    /// identity carries it.
    fn target_profile_hash(profile: &str) -> String {
        let compiled = cellscript::compile(
            "module profile; pub action run() -> u64 { return 0; }",
            cellscript::CompileOptions {
                target: Some("riscv64-elf".to_string()),
                target_profile: Some(profile.to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        canonical_hash("cellscript-target-profile", &compiled.metadata.target_profile).unwrap()
    }

    fn rebind_bundle_hash(report: &mut Value) {
        report["bundle_hash"] = Value::String(canonical_hash(PROTOCOL_BUNDLE_HASH_DOMAIN, &report["bundle"]).unwrap());
    }

    fn bind_artifact_to_code_data(report: &mut Value, artifact_index: usize, data: &[u8]) {
        let code_hash = hash_hex(data);
        let raw_hash = code_hash.trim_start_matches("0x").to_string();
        report["bundle"]["artifacts"][artifact_index]["artifact_hash"] = Value::String(raw_hash.clone());
        report["bundle"]["artifacts"][artifact_index]["deployment"]["artifact_hash"] = Value::String(raw_hash);
        report["bundle"]["artifacts"][artifact_index]["deployment"]["script"]["code_hash"] = Value::String(code_hash.clone());
        match artifact_index {
            0 => {
                report["bundle"]["transaction"]["inputs"][0]["lock"]["code_hash"] = Value::String(code_hash.clone());
                report["bundle"]["transaction"]["outputs"][0]["lock"]["code_hash"] = Value::String(code_hash);
            }
            1 => {
                report["bundle"]["transaction"]["inputs"][0]["type"]["code_hash"] = Value::String(code_hash.clone());
                report["bundle"]["transaction"]["outputs"][0]["type"]["code_hash"] = Value::String(code_hash);
            }
            _ => panic!("test helper only supports the two-artifact fixture"),
        }
    }

    fn packed_script_value(script: &Script, hash_type: &str) -> Value {
        serde_json::json!({
            "code_hash": format!("0x{}", hex::encode(script.code_hash().as_slice())),
            "hash_type": hash_type,
            "args": format!("0x{}", hex::encode(script.args().raw_data())),
        })
    }

    #[test]
    fn materializes_exact_bytes_and_group_relative_indexes() {
        let report = report();
        let (transaction, evidence) = materialize_protocol_bundle_report(&serde_json::to_vec(&report).unwrap()).unwrap();

        assert_eq!(transaction.inputs().len(), 1);
        assert_eq!(transaction.outputs().len(), 1);
        assert_eq!(evidence.fee_shannons, 20_000_000_000);
        assert_eq!(evidence.script_groups.len(), 2);
        assert!(evidence.script_groups.iter().all(|group| group.transaction_bytes_hash == evidence.serialized_transaction_hash));
        assert!(evidence
            .script_groups
            .iter()
            .all(|group| group.input_indexes == vec![ProtocolBundleIndexBinding { global_index: 0, group_index: 0 }]));
        assert_eq!(evidence.transaction_serialization, "verified");
        assert_eq!(evidence.ckb_vm_execution, "not-executed");
    }

    #[test]
    fn one_authored_group_materializes_identical_transaction_bytes() {
        let original = report();
        let (baseline, _) = materialize_protocol_bundle_report(&serde_json::to_vec(&original).unwrap()).unwrap();
        for id in ["auth", "token"] {
            let mut single = original.clone();
            single["bundle"]["artifacts"].as_array_mut().unwrap().retain(|artifact| artifact["id"] == id);
            single["bundle"]["roles"].as_array_mut().unwrap().retain(|role| role["artifact"] == id);
            for key in ["artifact_admission", "metadata_transaction_validation"] {
                single["evidence"][key].as_object_mut().unwrap().retain(|artifact, _| artifact == id);
            }
            rebind_bundle_hash(&mut single);
            let materialize = |value: &Value| materialize_protocol_bundle_report(&serde_json::to_vec(value).unwrap());
            let (transaction, evidence) = materialize(&single).unwrap();
            assert_eq!(transaction.data().as_slice(), baseline.data().as_slice());
            assert_eq!(evidence.script_groups.len(), 1);
            assert_eq!(evidence.script_groups[0].artifact, id);
            assert!(evidence.script_groups[0].direct_script_group);
            assert_eq!(evidence.code_cell_dep_expectations.len(), 1);
            assert_eq!(evidence.ckb_vm_execution, "not-executed");

            let mut missing_admission = single.clone();
            missing_admission["evidence"]["artifact_admission"] = serde_json::json!({});
            assert!(materialize(&missing_admission).unwrap_err().to_string().contains("does not cover every selected artifact"));

            let mut source_only = single.clone();
            source_only["evidence"]["artifact_admission"][id]["lowering_record_verification"] = Value::String("not-provided".into());
            assert!(materialize(&source_only).unwrap_err().to_string().contains("lowering_record_verification"));

            let mut missing_role = single.clone();
            missing_role["bundle"]["roles"] = serde_json::json!([]);
            rebind_bundle_hash(&mut missing_role);
            assert!(materialize(&missing_role).unwrap_err().to_string().contains("no role claim"));

            let mut missing_dep = single.clone();
            let dep = single["bundle"]["artifacts"][0]["deployment"]["code_cell_dep"].clone();
            missing_dep["bundle"]["transaction"]["cell_deps"].as_array_mut().unwrap().retain(|candidate| *candidate != dep);
            rebind_bundle_hash(&mut missing_dep);
            assert!(materialize(&missing_dep).unwrap_err().to_string().contains("code CellDep is absent"));

            let mut child = single;
            child["bundle"]["artifacts"][0]["script_role"] = Value::String("spawned-verifier".into());
            rebind_bundle_hash(&mut child);
            assert!(materialize(&child).unwrap_err().to_string().contains("direct Lock or Type"));
        }
    }

    fn append_raw_slot(report: &mut Value, bytes: &[u8]) {
        let schema = hash_hex(b"layout-v1");
        let commitment = hash_hex(bytes);
        report["bundle"]["transaction"]["witnesses"].as_array_mut().unwrap().push(serde_json::json!({
            "raw":{"schema_hash":schema, "commitment":commitment, "bytes":format!("0x{}",hex::encode(bytes))}
        }));
        report["bundle"]["witnesses"] = serde_json::json!([{
            "artifact":"auth", "name":"payload", "index":1,"field":"raw","ownership":"exclusive-write",
            "abi":schema, "value_commitment":commitment, "signing_domain":"committed-extra"
        }]);
        rebind_bundle_hash(report);
    }

    #[test]
    fn rechecks_raw_slots_before_packing_rebound_reports() {
        let mut valid = report();
        append_raw_slot(&mut valid, b"");
        let mut reader = valid["bundle"]["witnesses"][0].clone();
        reader["artifact"] = "token".into();
        reader["ownership"] = "shared-read".into();
        valid["bundle"]["witnesses"].as_array_mut().unwrap().push(reader);
        rebind_bundle_hash(&mut valid);
        let (tx, _) = materialize_protocol_bundle_report(&serde_json::to_vec(&valid).unwrap()).unwrap();
        assert!(tx.witnesses().get(1).unwrap().raw_data().is_empty());
        for (pointer, value) in [
            ("/witnesses/0/ownership", "shared-read"),
            ("/witnesses/1/ownership", "exclusive-write"),
            ("/witnesses/1/field", "input_type"),
            ("/witnesses/1/artifact", "absent"),
            ("/witnesses/1/artifact", "auth"),
            ("/witnesses/1/signing_domain", "different"),
            ("/witnesses/0/signing_domain", " "),
            ("/witnesses/1/abi", "unknown"),
            ("/witnesses/0/value_commitment", "0x"),
            ("/transaction/witnesses/1/raw/schema_hash", "0xab"),
            ("/transaction/witnesses/1/raw/bytes", "0x00"),
        ] {
            let mut altered = valid.clone();
            *altered["bundle"].pointer_mut(pointer).unwrap() = value.into();
            rebind_bundle_hash(&mut altered);
            assert!(materialize_protocol_bundle_report(&serde_json::to_vec(&altered).unwrap()).is_err(), "{pointer}");
        }
        valid["bundle"]["transaction"]["witnesses"][1]["lock"] = Value::Null;
        rebind_bundle_hash(&mut valid);
        assert!(materialize_protocol_bundle_report(&serde_json::to_vec(&valid).unwrap()).is_err());
    }

    #[test]
    fn a_report_cannot_state_ok_above_a_bundle_that_conflicts() {
        // Each digest below is recomputed, so the digest alone admits them.
        for (pointer, value, code) in [
            // Two artifacts own one exclusive input role.
            ("/bundle/roles/0/ownership", serde_json::json!("exclusive"), "PB200"),
            // A role constraint this adapter does not read itself.
            ("/bundle/roles/0/expected_lock", script("9"), "PB204"),
            // A deployment on another network than the bundle declares.
            ("/bundle/artifacts/1/deployment/network/chain_id", serde_json::json!("ckb-mainnet"), "PB208"),
            // A role outside the transaction skeleton.
            ("/bundle/roles/1/index", serde_json::json!(3), "PB211"),
        ] {
            let mut forged = report();
            let (parent, field) = pointer.rsplit_once('/').unwrap();
            forged.pointer_mut(parent).unwrap()[field] = value;
            rebind_bundle_hash(&mut forged);
            let error = materialize_protocol_bundle_report(&serde_json::to_vec(&forged).unwrap()).unwrap_err().to_string();
            assert!(error.contains(&format!("omits composition conflict {code}")), "{pointer}: {error}");
        }

        // A field the compiler does not define is refused, not dropped.
        let mut unknown = report();
        unknown["bundle"]["roles"][0]["recipient"] = script("9");
        rebind_bundle_hash(&mut unknown);
        let error = materialize_protocol_bundle_report(&serde_json::to_vec(&unknown).unwrap()).unwrap_err();
        assert!(format!("{error:#}").contains("unknown field `recipient`"), "{error:#}");
    }

    /// The fixture as the compiler's source admission reports it: no
    /// independent evidence, every artifact bound to a frozen source context.
    fn compiled_report() -> Value {
        let mut compiled = report();
        compiled["schema"] = Value::String(PROTOCOL_COMPILED_BUNDLE_REPORT_SCHEMA.into());
        compiled["bundle"]["schema"] = Value::String(PROTOCOL_COMPILED_BUNDLE_SCHEMA.into());
        compiled["evidence"]["structural_verification"] = Value::String("not-provided".into());
        compiled["evidence"]["artifact_admission"] = serde_json::json!({});
        let contexts = serde_json::json!({ "auth": "a".repeat(64), "token": "b".repeat(64) });
        compiled["evidence"]["compiled_source_admission"] = contexts.clone();
        for (index, context) in ["a", "b"].iter().enumerate() {
            let artifact = &mut compiled["bundle"]["artifacts"][index];
            for key in ["verified_bundle_id", "lowering_record_hash", "source_map_hash"] {
                artifact.as_object_mut().unwrap().remove(key);
            }
            artifact["compiled_source_context"] = Value::String(context.repeat(64));
        }
        compiled["bundle_hash"] = Value::String(canonical_hash(PROTOCOL_COMPILED_BUNDLE_SCHEMA, &compiled["bundle"]).unwrap());
        compiled
    }

    #[test]
    fn a_compiled_report_cannot_state_ok_above_a_bundle_that_conflicts() {
        let valid = compiled_report();
        let trusted = valid["bundle_hash"].as_str().unwrap().to_string();
        materialize_compiled_protocol_bundle_report(&serde_json::to_vec(&valid).unwrap(), &trusted).unwrap();

        let mut forged = valid.clone();
        forged["bundle"]["roles"][0]["ownership"] = serde_json::json!("exclusive");
        forged["bundle_hash"] = Value::String(canonical_hash(PROTOCOL_COMPILED_BUNDLE_SCHEMA, &forged["bundle"]).unwrap());
        // Even a caller that trusts this bundle's own digest is refused.
        let error = materialize_compiled_protocol_bundle_report(
            &serde_json::to_vec(&forged).unwrap(),
            forged["bundle_hash"].as_str().unwrap(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("omits composition conflict PB200"), "{error}");
    }

    #[test]
    fn rejects_report_and_witness_mutations_at_separate_boundaries() {
        let mut report = report();
        report["bundle"]["transaction"]["outputs"][0]["data"] = Value::String("0x03".to_string());
        let error = materialize_protocol_bundle_report(&serde_json::to_vec(&report).unwrap()).unwrap_err().to_string();
        assert!(error.contains("bundle_hash"), "{error}");

        rebind_bundle_hash(&mut report);
        report["bundle"]["transaction"]["witnesses"][0]["lock_bytes"] = Value::String("0x03".to_string());
        rebind_bundle_hash(&mut report);
        let error = materialize_protocol_bundle_report(&serde_json::to_vec(&report).unwrap()).unwrap_err().to_string();
        assert!(error.contains("does not match its commitment"), "{error}");

        // [MED-16] The commitment removed, the same bytes have nothing that
        // states what they are: they are not packed.
        let mut uncommitted = report.clone();
        uncommitted["bundle"]["transaction"]["witnesses"][0].as_object_mut().unwrap().remove("lock");
        rebind_bundle_hash(&mut uncommitted);
        let error = materialize_protocol_bundle_report(&serde_json::to_vec(&uncommitted).unwrap()).unwrap_err().to_string();
        assert!(error.contains("lock_bytes has no lock commitment"), "{error}");
    }

    #[test]
    fn aggregate_dry_run_preserves_each_group_and_rejects_another_transaction() {
        let report = report();
        let (transaction, materialization) = materialize_protocol_bundle_report(&serde_json::to_vec(&report).unwrap()).unwrap();
        let estimate = EstimateCycles { cycles: 45_000u64.into() };
        let dry_run = protocol_bundle_dry_run_evidence(&transaction, &materialization, &estimate).unwrap();

        assert_eq!(dry_run.aggregate_cycles, 45_000);
        assert_eq!(dry_run.direct_script_group_count, 2);
        assert!(dry_run.groups.iter().all(|group| group.acceptance == "accepted-by-aggregate-estimate-cycles"));
        assert!(dry_run.groups.iter().all(|group| group.cycles.is_none()));

        let changed = transaction.as_advanced_builder().set_witnesses(vec![Bytes::from_static(b"changed").pack()]).build();
        let error = protocol_bundle_dry_run_evidence(&changed, &materialization, &estimate).unwrap_err().to_string();
        assert!(error.contains("does not match materialization evidence"), "{error}");
    }

    #[test]
    fn live_resolution_replaces_skeleton_capacity_with_exact_node_cells() {
        let report = report();
        let (transaction, materialization) = materialize_protocol_bundle_report(&serde_json::to_vec(&report).unwrap()).unwrap();
        let lock: ScriptWire = serde_json::from_value(report["bundle"]["transaction"]["inputs"][0]["lock"].clone()).unwrap();
        let type_script: ScriptWire = serde_json::from_value(report["bundle"]["transaction"]["inputs"][0]["type"].clone()).unwrap();
        let live_output = CellOutput::new_builder()
            .capacity(120_000_000_000u64)
            .lock(parse_script("live.lock", &lock).unwrap())
            .type_(Some(parse_script("live.type", &type_script).unwrap()).pack())
            .build();
        let live_inputs = vec![(live_output.clone(), Bytes::new())];
        let genesis_hash = format!("0x{}", "0".repeat(64));

        let evidence =
            protocol_bundle_live_resolution_evidence(&transaction, &materialization, "ckb-testnet", &genesis_hash, &live_inputs)
                .unwrap();
        assert_eq!(evidence.capacity_source, "live-node");
        assert_eq!(evidence.fee_shannons, 20_000_000_000);
        assert_eq!(evidence.inputs[0].status, "live-verified");

        let error =
            protocol_bundle_live_resolution_evidence(&transaction, &materialization, "ckb-mainnet", &genesis_hash, &live_inputs)
                .unwrap_err()
                .to_string();
        assert!(error.contains("network identity"), "{error}");

        let changed_inputs = vec![(live_output, Bytes::from_static(b"changed"))];
        let error =
            protocol_bundle_live_resolution_evidence(&transaction, &materialization, "ckb-testnet", &genesis_hash, &changed_inputs)
                .unwrap_err()
                .to_string();
        assert!(error.contains("differs from the ProtocolBundle expectation"), "{error}");
    }

    #[test]
    fn live_dependency_resolution_checks_direct_and_dep_group_code_cells() {
        let auth_code = Bytes::from_static(b"auth-elf");
        let token_code = Bytes::from_static(b"token-elf");
        let mut report = report();
        bind_artifact_to_code_data(&mut report, 0, &auth_code);
        bind_artifact_to_code_data(&mut report, 1, &token_code);
        report["bundle"]["artifacts"][1]["deployment"]["code_cell_dep"]["dep_type"] = Value::String("dep_group".to_string());
        report["bundle"]["transaction"]["cell_deps"][1]["dep_type"] = Value::String("dep_group".to_string());
        rebind_bundle_hash(&mut report);

        let (transaction, materialization) = materialize_protocol_bundle_report(&serde_json::to_vec(&report).unwrap()).unwrap();
        let lock: ScriptWire = serde_json::from_value(report["bundle"]["transaction"]["inputs"][0]["lock"].clone()).unwrap();
        let type_script: ScriptWire = serde_json::from_value(report["bundle"]["transaction"]["inputs"][0]["type"].clone()).unwrap();
        let live_input = CellOutput::new_builder()
            .capacity(120_000_000_000u64)
            .lock(parse_script("live.lock", &lock).unwrap())
            .type_(Some(parse_script("live.type", &type_script).unwrap()).pack())
            .build();
        let live_resolution = protocol_bundle_live_resolution_evidence(
            &transaction,
            &materialization,
            "ckb-testnet",
            &format!("0x{}", "0".repeat(64)),
            &[(live_input.clone(), Bytes::new())],
        )
        .unwrap();

        let code_cell_output =
            CellOutput::new_builder().capacity(10_000_000_000u64).lock(parse_script("code.lock", &lock).unwrap()).build();
        let deps = transaction.cell_deps();
        let dep_group_member_out_point = OutPoint::new_builder().tx_hash([0x55u8; 32].pack()).index(1u32).build();
        let dep_group_data = vec![dep_group_member_out_point.clone()].pack().as_bytes();
        let observations = vec![
            ProtocolBundleCellDepObservation {
                transaction_cell_dep_index: 0,
                root: ProtocolBundleLiveCellObservation {
                    out_point: deps.get(0).unwrap().out_point(),
                    output: code_cell_output.clone(),
                    data: auth_code,
                },
                dep_group_members: Vec::new(),
            },
            ProtocolBundleCellDepObservation {
                transaction_cell_dep_index: 1,
                root: ProtocolBundleLiveCellObservation {
                    out_point: deps.get(1).unwrap().out_point(),
                    output: code_cell_output.clone(),
                    data: dep_group_data,
                },
                dep_group_members: vec![ProtocolBundleLiveCellObservation {
                    out_point: dep_group_member_out_point,
                    output: code_cell_output,
                    data: token_code,
                }],
            },
        ];
        let evidence =
            protocol_bundle_dependency_resolution_evidence(&transaction, &materialization, &live_resolution, &observations).unwrap();
        assert_eq!(evidence.artifact_count, 2);
        assert_eq!(evidence.unique_cell_dep_count, 2);
        assert!(evidence.cell_deps.iter().all(|dep| dep.status == "live-code-verified"));

        let preparation = protocol_bundle_ready_to_sign_evidence(&transaction, &materialization, &live_resolution, &evidence).unwrap();
        let unsigned_witness = WitnessArgs::from_slice(transaction.witnesses().get(0).unwrap().raw_data().as_ref()).unwrap();
        let signed_witness = unsigned_witness.clone().as_builder().lock(Some(Bytes::from(vec![0xabu8; 65])).pack()).build();
        // Even a valid WitnessArgs encoding can be opaque protocol data.
        // The manifest, never a successful decode, selects signing authority.
        let mut with_extra = report.clone();
        append_raw_slot(&mut with_extra, unsigned_witness.as_slice());
        let (opaque, materialized) = materialize_protocol_bundle_report(&serde_json::to_vec(&with_extra).unwrap()).unwrap();
        let resolved = protocol_bundle_live_resolution_evidence(
            &opaque,
            &materialized,
            "ckb-testnet",
            &format!("0x{}", "0".repeat(64)),
            &[(live_input, Bytes::new())],
        )
        .unwrap();
        let deps = protocol_bundle_dependency_resolution_evidence(&opaque, &materialized, &resolved, &observations).unwrap();
        let ready = protocol_bundle_ready_to_sign_evidence(&opaque, &materialized, &resolved, &deps).unwrap();
        let change_locks = |extra: &WitnessArgs| {
            opaque.as_advanced_builder().set_witnesses(vec![signed_witness.as_bytes().pack(), extra.as_bytes().pack()]).build()
        };
        protocol_bundle_signed_transaction_evidence(&opaque, &change_locks(&unsigned_witness), &ready, 1).unwrap();
        let error =
            protocol_bundle_signed_transaction_evidence(&opaque, &change_locks(&signed_witness), &ready, 1).unwrap_err().to_string();
        assert!(error.contains("frozen raw witness at index 1"), "{error}");

        let signed_transaction = transaction.as_advanced_builder().set_witnesses(vec![signed_witness.as_bytes().pack()]).build();
        let signing = protocol_bundle_signed_transaction_evidence(&transaction, &signed_transaction, &preparation, 1).unwrap();
        assert_eq!(signing.changed_lock_witness_indexes, vec![0]);
        assert_eq!(signing.signature_verification, "pending-node-execution");
        let dry_run = protocol_bundle_signed_dry_run_evidence(
            &signed_transaction,
            &materialization,
            &signing,
            &EstimateCycles { cycles: 45_000u64.into() },
        )
        .unwrap();
        assert_eq!(dry_run.signature_verification, "verified-by-node-execution");
        let tx_pool = protocol_bundle_tx_pool_evidence(
            &signed_transaction,
            &materialization,
            &signing,
            &dry_run,
            &EntryCompleted { cycles: 45_100u64.into(), fee: materialization.fee_shannons.into() },
        )
        .unwrap();
        assert!(tx_pool.tx_pool_accepted);
        let mut submitted_hash = [0u8; 32];
        submitted_hash.copy_from_slice(signed_transaction.hash().as_slice());
        let submission =
            protocol_bundle_submission_evidence(&signed_transaction, &signing, &tx_pool, &H256::from(submitted_hash)).unwrap();
        assert_eq!(submission.state, "SubmittedProtocolBundleTx");
        assert!(!submission.committed);
        let changed_lock = unsigned_witness.clone().as_builder().lock(Some(Bytes::from(vec![0xcdu8; 65])).pack()).build();
        let changed = transaction.as_advanced_builder().set_witnesses(vec![changed_lock.as_bytes().pack()]).build();
        assert_eq!(changed.hash(), signed_transaction.hash());
        assert_eq!(changed.data().as_slice().len(), signed_transaction.data().as_slice().len());
        assert!(protocol_bundle_submission_evidence(&changed, &signing, &tx_pool, &H256::from(submitted_hash)).is_err());
        let confirmation = protocol_bundle_confirmation_evidence(
            &submission,
            &materialization,
            &materialization.network_chain_id,
            &materialization.network_genesis_hash,
            &format!("0x{}", "6".repeat(64)),
            100,
            2,
            &format!("0x{}", "7".repeat(64)),
            104,
            5,
            1,
        )
        .unwrap();
        assert_eq!(confirmation.state, "ConfirmedProtocolBundleTx");
        assert_eq!(confirmation.confirmation_count, 5);
        assert_eq!(confirmation.reorgs_observed, 1);
        assert!(confirmation.committed);
        assert_eq!(confirmation.finality_claim, "bounded-observation-not-absolute-finality");

        let error = protocol_bundle_confirmation_evidence(
            &submission,
            &materialization,
            &materialization.network_chain_id,
            &materialization.network_genesis_hash,
            &format!("0x{}", "6".repeat(64)),
            100,
            2,
            &format!("0x{}", "7".repeat(64)),
            103,
            5,
            0,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("below required depth"), "{error}");

        let error = protocol_bundle_confirmation_evidence(
            &submission,
            &materialization,
            "another-chain",
            &materialization.network_genesis_hash,
            &format!("0x{}", "6".repeat(64)),
            100,
            2,
            &format!("0x{}", "7".repeat(64)),
            104,
            5,
            0,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("network identity"), "{error}");

        let error = protocol_bundle_submission_evidence(&signed_transaction, &signing, &tx_pool, &H256::from([0xffu8; 32]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("not bound"), "{error}");

        let changed_payload = unsigned_witness
            .as_builder()
            .lock(Some(Bytes::from(vec![0xabu8; 65])).pack())
            .input_type(Some(Bytes::from_static(b"changed-entry-payload")).pack())
            .build();
        let changed_payload_transaction =
            transaction.as_advanced_builder().set_witnesses(vec![changed_payload.as_bytes().pack()]).build();
        let error = protocol_bundle_signed_transaction_evidence(&transaction, &changed_payload_transaction, &preparation, 1)
            .unwrap_err()
            .to_string();
        assert!(error.contains("compiler-owned witness fields"), "{error}");

        let mut changed_live_resolution = live_resolution.clone();
        changed_live_resolution.inputs[0].data_hash = format!("0x{}", "f".repeat(64));
        let error =
            protocol_bundle_dependency_resolution_evidence(&transaction, &materialization, &changed_live_resolution, &observations)
                .unwrap_err()
                .to_string();
        assert!(error.contains("does not preserve every exact input observation"), "{error}");

        let mut changed = observations;
        changed[1].dep_group_members[0].data = Bytes::from_static(b"changed-token-elf");
        let error = protocol_bundle_dependency_resolution_evidence(&transaction, &materialization, &live_resolution, &changed)
            .unwrap_err()
            .to_string();
        assert!(error.contains("admitted ELF is absent"), "{error}");
    }

    /// The compiler's exact version of `deployment`: its receipt and the 202
    /// bytes a deployment line ends with.
    fn exact_version(deployment: &Value) -> (cellscript::script_handle::ExactScriptHandleReceipt, Vec<u8>) {
        use cellscript::protocol_bundle::{ProtocolDeploymentIdentity, ProtocolEntryIdentity, ProtocolEntryKind, ProtocolScriptRole};
        use cellscript::script_handle::{build_exact_script_handle, ExactScriptHandleReceiptInput};
        let deployment: ProtocolDeploymentIdentity = serde_json::from_value(deployment.clone()).unwrap();
        let (receipt, value) = build_exact_script_handle(ExactScriptHandleReceiptInput {
            package_coordinate: "adapter-test",
            lock_node_id: "test.lock",
            entry: &ProtocolEntryIdentity { kind: ProtocolEntryKind::Action, name: "run".to_string() },
            script_role: ProtocolScriptRole::Type,
            interface_hash: &"1".repeat(64),
            typed_semantics_hash: &"2".repeat(64),
            artifact_hash: &deployment.artifact_hash,
            target_profile_hash: &"4".repeat(64),
            runtime_abi_hash: &"5".repeat(64),
            verified_bundle_id: &"6".repeat(64),
            deployment: &deployment,
        })
        .unwrap();
        (receipt, hex::decode(value.encoded.trim_start_matches("0x")).unwrap())
    }

    /// An active line for `exact_bytes`: header, zero reserved bytes and
    /// sequence, the admission Type Script hash, then the exact version.
    fn line_handle(admission_type_hash: &[u8], exact_bytes: &[u8]) -> Vec<u8> {
        let mut handle = vec![0u8; DEPLOYMENT_LINE_HANDLE_BYTES];
        handle[..DEPLOYMENT_LINE_HANDLE_MAGIC.len()].copy_from_slice(DEPLOYMENT_LINE_HANDLE_MAGIC);
        handle[DEPLOYMENT_LINE_HANDLE_CLASS_OFFSET] = exact_bytes[EXACT_HANDLE_CLASS_OFFSET];
        handle[DEPLOYMENT_LINE_HANDLE_ROLE_OFFSET] = exact_bytes[EXACT_HANDLE_ROLE_OFFSET];
        handle[DEPLOYMENT_LINE_HANDLE_STATUS_OFFSET] = DEPLOYMENT_LINE_HANDLE_STATUS_ACTIVE;
        handle[DEPLOYMENT_LINE_HANDLE_ADMISSION_TYPE_HASH_OFFSET..DEPLOYMENT_LINE_HANDLE_ADMISSION_TYPE_HASH_OFFSET + 32]
            .copy_from_slice(admission_type_hash);
        handle[DEPLOYMENT_LINE_HANDLE_EXACT_HANDLE_OFFSET..].copy_from_slice(exact_bytes);
        handle
    }

    fn decode_handle(encoded: &Value) -> Vec<u8> {
        hex::decode(encoded.as_str().unwrap().trim_start_matches("0x")).unwrap()
    }

    fn line_admission_data(handle: &[u8]) -> Vec<u8> {
        let mut admission_data = Vec::from(DEPLOYMENT_LINE_COMMITMENT_MAGIC);
        admission_data.extend_from_slice(&blake2b_256(handle));
        admission_data
    }

    /// State `handle` in a line and commit exactly it from the admission Cell.
    fn commit_line_handle(line: &mut Value, handle: &[u8]) {
        let admission_data = line_admission_data(handle);
        line["handle"]["encoded"] = Value::String(format!("0x{}", hex::encode(handle)));
        line["admission_cell_data"] = Value::String(format!("0x{}", hex::encode(&admission_data)));
        line["admission_cell"]["data_hash"] = Value::String(hex::encode(blake2b_256(&admission_data)));
    }

    #[test]
    fn live_dependency_resolution_binds_type_id_admission_and_code_cells_before_signing() {
        let auth_code = Bytes::from_static(b"auth-elf");
        let token_code = Bytes::from_static(b"token-type-hash-elf");
        let mut report = report();
        bind_artifact_to_code_data(&mut report, 0, &auth_code);
        bind_artifact_to_code_data(&mut report, 1, &token_code);

        let code_type_script = Script::new_builder()
            .code_hash(CKB_TYPE_ID_CODE_HASH.pack())
            .hash_type(ScriptHashType::Type)
            .args(Bytes::from(vec![0x41u8; 32]).pack())
            .build();
        let admission_type_script = Script::new_builder()
            .code_hash(CKB_TYPE_ID_CODE_HASH.pack())
            .hash_type(ScriptHashType::Type)
            .args(Bytes::from(vec![0x42u8; 32]).pack())
            .build();
        let code_type_hash = format!("0x{}", hex::encode(code_type_script.calc_script_hash().as_slice()));
        let admission_type_hash = format!("0x{}", hex::encode(admission_type_script.calc_script_hash().as_slice()));
        report["bundle"]["artifacts"][1]["deployment"]["script"]["code_hash"] = Value::String(code_type_hash.clone());
        report["bundle"]["artifacts"][1]["deployment"]["script"]["hash_type"] = Value::String("type".to_string());
        report["bundle"]["artifacts"][1]["target_profile"] = Value::String("ckb-type-hash".to_string());
        for index in 0..2 {
            let profile = report["bundle"]["artifacts"][index]["target_profile"].as_str().unwrap().to_string();
            report["bundle"]["artifacts"][index]["target_profile_hash"] = Value::String(target_profile_hash(&profile));
        }
        for location in ["inputs", "outputs"] {
            report["bundle"]["transaction"][location][0]["type"]["code_hash"] = Value::String(code_type_hash.clone());
            report["bundle"]["transaction"][location][0]["type"]["hash_type"] = Value::String("type".to_string());
        }

        let admission_dep = serde_json::json!({
            "out_point": { "tx_hash": format!("0x{}", "5a".repeat(32)), "index": 1 },
            "dep_type": "code",
        });
        report["bundle"]["transaction"]["cell_deps"].as_array_mut().unwrap().push(admission_dep.clone());
        let (exact_receipt, exact_bytes) = exact_version(&report["bundle"]["artifacts"][1]["deployment"]);
        let handle = line_handle(admission_type_script.calc_script_hash().as_slice(), &exact_bytes);
        let admission_data = line_admission_data(&handle);
        let code_lock = script("a");
        let admission_lock = script("b");
        let token_dep = report["bundle"]["artifacts"][1]["deployment"]["code_cell_dep"].clone();
        report["bundle"]["deployment_lines"] = serde_json::json!([{
            "schema": DEPLOYMENT_LINE_ADMISSION_EVIDENCE_SCHEMA,
            "version": 1,
            "artifact": "token",
            "receipt": {
                "schema": DEPLOYMENT_LINE_RECEIPT_SCHEMA,
                "version": DEPLOYMENT_LINE_RECEIPT_VERSION,
                "status": "active",
                "sequence": 0,
                "admission_cell_type_hash": admission_type_hash,
                "stable_script": report["bundle"]["artifacts"][1]["deployment"]["script"].clone(),
                "current_exact_receipt": serde_json::to_value(&exact_receipt).unwrap(),
            },
            "handle": {
                "schema": DEPLOYMENT_LINE_VALUE_SCHEMA,
                "version": 1,
                "encoding": DEPLOYMENT_LINE_HANDLE_ENCODING,
                "encoded": format!("0x{}", hex::encode(&handle)),
            },
            "admission_cell": {
                "out_point": admission_dep["out_point"].clone(),
                "lock": admission_lock.clone(),
                "type_script": packed_script_value(&admission_type_script, "type"),
                "data_hash": hex::encode(blake2b_256(&admission_data)),
            },
            "admission_cell_data": format!("0x{}", hex::encode(&admission_data)),
            "admission_cell_dep_index": 2,
            "code_cell": {
                "out_point": token_dep["out_point"].clone(),
                "lock": code_lock.clone(),
                "type_script": packed_script_value(&code_type_script, "type"),
                "data_hash": hex::encode(blake2b_256(&token_code)),
            },
            "code_cell_dep_index": 1,
        }]);
        report["evidence"]["deployment_line_admission"] = serde_json::json!({ "token": "verified" });
        rebind_bundle_hash(&mut report);

        let (transaction, materialization) = materialize_protocol_bundle_report(&serde_json::to_vec(&report).unwrap()).unwrap();
        assert_eq!(materialization.deployment_line_cell_expectations.len(), 2);

        // [MED-15] The line ends with the exact version it admits. One edited
        // byte there, with the admission commitment recomputed over it, is
        // another exact version than the receipt states or another class or
        // role than the line's own header says.
        let embedded = DEPLOYMENT_LINE_HANDLE_EXACT_HANDLE_OFFSET;
        for (offset, expected) in [
            (embedded + 42, "embeds another exact version"),
            (embedded + 74, "embeds another exact version"),
            (embedded + 106, "embeds another exact version"),
            (embedded + EXACT_HANDLE_CLASS_OFFSET, "class, role, reserved bytes or sequence"),
            (DEPLOYMENT_LINE_HANDLE_CLASS_OFFSET, "class, role, reserved bytes or sequence"),
            (DEPLOYMENT_LINE_HANDLE_ROLE_OFFSET, "class, role, reserved bytes or sequence"),
            (DEPLOYMENT_LINE_HANDLE_RESERVED_OFFSET, "class, role, reserved bytes or sequence"),
            (DEPLOYMENT_LINE_HANDLE_SEQUENCE_OFFSET, "class, role, reserved bytes or sequence"),
        ] {
            let mut edited = report.clone();
            let line = &mut edited["bundle"]["deployment_lines"][0];
            let mut handle = decode_handle(&line["handle"]["encoded"]);
            handle[offset] ^= 1;
            commit_line_handle(line, &handle);
            rebind_bundle_hash(&mut edited);
            let error = materialize_protocol_bundle_report(&serde_json::to_vec(&edited).unwrap()).unwrap_err().to_string();
            assert!(error.contains(expected), "{offset}: {error:#}");
        }

        // A well-formed exact version of another artifact, receipt, handle
        // and commitment all consistent, selects none of this bundle's ELF.
        let mut other_artifact = report.clone();
        {
            let mut other_deployment = report["bundle"]["artifacts"][1]["deployment"].clone();
            other_deployment["artifact_hash"] = Value::String("f".repeat(64));
            let (other_receipt, other_exact) = exact_version(&other_deployment);
            let line = &mut other_artifact["bundle"]["deployment_lines"][0];
            line["receipt"]["current_exact_receipt"] = serde_json::to_value(&other_receipt).unwrap();
            let handle = line_handle(admission_type_script.calc_script_hash().as_slice(), &other_exact);
            commit_line_handle(line, &handle);
        }
        rebind_bundle_hash(&mut other_artifact);
        let error = materialize_protocol_bundle_report(&serde_json::to_vec(&other_artifact).unwrap()).unwrap_err().to_string();
        assert!(error.contains("admits the exact version of another artifact"), "{error:#}");
        for version in [1, 2, 4] {
            let mut unsupported = report.clone();
            unsupported["bundle"]["deployment_lines"][0]["receipt"]["version"] = serde_json::json!(version);
            rebind_bundle_hash(&mut unsupported);
            let error = materialize_protocol_bundle_report(&serde_json::to_vec(&unsupported).unwrap()).unwrap_err().to_string();
            assert!(error.contains("active supported receipt"), "{version}: {error}");
        }
        let input_lock: ScriptWire = serde_json::from_value(report["bundle"]["transaction"]["inputs"][0]["lock"].clone()).unwrap();
        let input_type: ScriptWire = serde_json::from_value(report["bundle"]["transaction"]["inputs"][0]["type"].clone()).unwrap();
        let live_input = CellOutput::new_builder()
            .capacity(120_000_000_000u64)
            .lock(parse_script("live.lock", &input_lock).unwrap())
            .type_(Some(parse_script("live.type", &input_type).unwrap()).pack())
            .build();
        let live_resolution = protocol_bundle_live_resolution_evidence(
            &transaction,
            &materialization,
            "ckb-testnet",
            &format!("0x{}", "0".repeat(64)),
            &[(live_input, Bytes::new())],
        )
        .unwrap();
        let auth_lock: ScriptWire = serde_json::from_value(report["bundle"]["transaction"]["inputs"][0]["lock"].clone()).unwrap();
        let code_lock: ScriptWire = serde_json::from_value(code_lock).unwrap();
        let admission_lock: ScriptWire = serde_json::from_value(admission_lock).unwrap();
        let deps = transaction.cell_deps();
        let observations = vec![
            ProtocolBundleCellDepObservation {
                transaction_cell_dep_index: 0,
                root: ProtocolBundleLiveCellObservation {
                    out_point: deps.get(0).unwrap().out_point(),
                    output: CellOutput::new_builder().capacity(1_000u64).lock(parse_script("auth.lock", &auth_lock).unwrap()).build(),
                    data: auth_code,
                },
                dep_group_members: Vec::new(),
            },
            ProtocolBundleCellDepObservation {
                transaction_cell_dep_index: 1,
                root: ProtocolBundleLiveCellObservation {
                    out_point: deps.get(1).unwrap().out_point(),
                    output: CellOutput::new_builder()
                        .capacity(1_000u64)
                        .lock(parse_script("code.lock", &code_lock).unwrap())
                        .type_(Some(code_type_script).pack())
                        .build(),
                    data: token_code,
                },
                dep_group_members: Vec::new(),
            },
            ProtocolBundleCellDepObservation {
                transaction_cell_dep_index: 2,
                root: ProtocolBundleLiveCellObservation {
                    out_point: deps.get(2).unwrap().out_point(),
                    output: CellOutput::new_builder()
                        .capacity(1_000u64)
                        .lock(parse_script("admission.lock", &admission_lock).unwrap())
                        .type_(Some(admission_type_script).pack())
                        .build(),
                    data: Bytes::from(admission_data),
                },
                dep_group_members: Vec::new(),
            },
        ];
        let evidence =
            protocol_bundle_dependency_resolution_evidence(&transaction, &materialization, &live_resolution, &observations).unwrap();
        assert_eq!(evidence.deployment_line_count, 1);
        assert_eq!(evidence.deployment_line_cells.len(), 2);
        assert!(evidence.deployment_line_cells.iter().all(|cell| cell.status == "live-deployment-line-cell-verified"));
        let ready = protocol_bundle_ready_to_sign_evidence(&transaction, &materialization, &live_resolution, &evidence).unwrap();
        assert_eq!(ready.verified_deployment_line_cell_count, 2);

        let mut changed = observations.clone();
        changed[2].root.data = Bytes::from_static(b"stale-admission");
        let error = protocol_bundle_dependency_resolution_evidence(&transaction, &materialization, &live_resolution, &changed)
            .unwrap_err()
            .to_string();
        assert!(error.contains("live admission Cell differs"), "{error}");

        changed = observations;
        changed[1].root.output =
            changed[1].root.output.clone().as_builder().lock(parse_script("changed.lock", &auth_lock).unwrap()).build();
        let error = protocol_bundle_dependency_resolution_evidence(&transaction, &materialization, &live_resolution, &changed)
            .unwrap_err()
            .to_string();
        assert!(error.contains("live code Cell differs"), "{error}");
    }
}
