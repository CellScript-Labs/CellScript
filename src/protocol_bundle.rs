//! Deterministic, artifact-only composition for multiple CKB Script artifacts.
//!
//! This module owns the offline ProtocolBundle boundary. It verifies each artifact
//! with the standalone artifact checker, binds exact deployment identities,
//! and rejects conflicting transaction-role claims before any signing or RPC
//! work. It deliberately does not link ELF files or model calls between CKB
//! Scripts.

use crate::assumptions::validate_transaction_against_metadata;
use crate::deployment_line_handle::{validate_deployment_line_admission_evidence, DeploymentLineAdmissionEvidence};
use crate::error::{CompileError, Result};
use crate::script_handle::{
    build_exact_script_handle, compile_metadata_abi_hash, exact_script_handle_value_hash, ExactScriptHandleReceipt,
    ExactScriptHandleReceiptInput, ExactScriptHandleValue,
};
use crate::{ckb_blake2b256, hex_encode, validate_artifact_metadata, CompileMetadata, TxValidationReport};
use cellscript_artifact_checker::{canonical_hash, check_bundle, CheckerBudgets, CheckerReport, EvidenceState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[cfg(feature = "cli")]
mod open_handles;
pub use cellscript_artifact_checker::code_origin::ResolvedOpenHandle;
#[cfg(feature = "cli")]
pub use open_handles::{
    check_protocol_bundle_with_open_handles_file, ProtocolInstanceHandleBinding, ProtocolInstanceTransaction,
    ProtocolOpenHandleBinding, ProtocolOpenTransaction,
};

#[cfg(not(feature = "wasm"))]
mod compiled;
pub mod composition;
mod policy_entry;
pub mod recipe;
mod selection;
#[cfg(feature = "cli")]
pub(crate) use compiled::CompiledProtocolBundleReplay;
#[cfg(not(feature = "wasm"))]
pub use compiled::{check_compiled_protocol_bundle, check_compiled_protocol_bundle_file};
pub(crate) use selection::builder_contracts as builder_role_contracts;

pub const PROTOCOL_BUNDLE_SELECTION_SCHEMA: &str = "cellscript-protocol-bundle-v2";
pub const PROTOCOL_BUNDLE_SELECTION_REPORT_SCHEMA: &str = "cellscript-protocol-bundle-report-v2";
pub const PROTOCOL_BUNDLE_SCHEMA: &str = "cellscript-protocol-bundle-v1";
pub const PROTOCOL_BUNDLE_INPUT_SCHEMA: &str = "cellscript-protocol-bundle-input-v1";
pub const PROTOCOL_BUNDLE_REPORT_SCHEMA: &str = "cellscript-protocol-bundle-report-v1";
pub const PROTOCOL_COMPILED_BUNDLE_SCHEMA: &str = "cellscript-protocol-bundle-compiled-v1";
pub const PROTOCOL_COMPILED_BUNDLE_REPORT_SCHEMA: &str = "cellscript-protocol-bundle-compiled-report-v1";
pub const PROTOCOL_BUNDLE_EVIDENCE_SCHEMA: &str = "cellscript-protocol-bundle-evidence-v1";
pub const PROTOCOL_BUNDLE_HASH_DOMAIN: &str = "cellscript-protocol-bundle-v1";
pub const PROTOCOL_CLOSED_ROLE_SCHEMA: &str = "cellscript-protocol-closed-role-v1";
pub(crate) const PROTOCOL_BUNDLE_ARTIFACT_BINDING_SCHEMA: &str = "cellscript-protocol-bundle-artifact-binding-v1";
pub(crate) const PROTOCOL_BUNDLE_BOUNDED_OUTPUT_PLAN_EVIDENCE_SCHEMA: &str = "cellscript-bounded-output-plan-evidence-v1";
pub(crate) const PROTOCOL_BUNDLE_BOUNDED_OUTPUT_PLAN_EVIDENCE_VERSION: u32 = 1;
#[cfg(feature = "cli")]
pub(crate) const PROTOCOL_OPEN_HANDLE_SCHEMA: &str = "cellscript-protocol-open-handle-v1";
#[cfg(feature = "cli")]
pub(crate) const PROTOCOL_INSTANCE_HANDLE_SCHEMA: &str = "cellscript-protocol-instance-handle-v1";
#[cfg(feature = "cli")]
pub(crate) const PROTOCOL_INSTANCE_ADMISSION_SCHEMA: &str = "cellscript-protocol-instance-admission-v1";

const MAX_ARTIFACTS: usize = 64;
const MAX_ROLE_BINDINGS: usize = 4_096;
const MAX_CLOSED_ROLE_BINDINGS: usize = 1_024;
const MAX_WITNESS_CLAIMS: usize = 4_096;
const MAX_DEP_CLAIMS: usize = 4_096;
const MAX_POLICY_CLAIMS: usize = 256;
const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 16 * 1024 * 1024;
const MAX_RECORD_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolNetworkIdentity {
    pub chain_id: String,
    pub genesis_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolScriptRole {
    Lock,
    Type,
    SpawnedVerifier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolEntryKind {
    Action,
    Lock,
    Function,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolEntryIdentity {
    pub kind: ProtocolEntryKind,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolArtifactFiles {
    pub artifact: String,
    pub metadata: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowering_record: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_map: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_manifest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolOutPoint {
    pub tx_hash: String,
    pub index: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolDepType {
    Code,
    DepGroup,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolCellDep {
    pub out_point: ProtocolOutPoint,
    pub dep_type: ProtocolDepType,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolScriptIdentity {
    pub code_hash: String,
    pub hash_type: String,
    pub args: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolDeploymentIdentity {
    pub network: ProtocolNetworkIdentity,
    /// CKB default Blake2b-256 hash of the exact admitted ELF bytes, without
    /// a `0x` prefix. This is distinct from a Type-hash code identity.
    pub artifact_hash: String,
    pub script: ProtocolScriptIdentity,
    pub code_cell_dep: ProtocolCellDep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolArtifactInput {
    pub id: String,
    pub package_coordinate: String,
    pub lock_node_id: String,
    pub entry: ProtocolEntryIdentity,
    pub script_role: ProtocolScriptRole,
    pub files: ProtocolArtifactFiles,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compiled_source: Option<ProtocolCompiledSource>,
    pub deployment: ProtocolDeploymentIdentity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolCompiledSource {
    pub package: String,
    pub environment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolCellLocation {
    Input,
    Output,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolRoleOwnership {
    Exclusive,
    SharedRead,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolRoleBinding {
    pub artifact: String,
    pub name: String,
    pub location: ProtocolCellLocation,
    pub index: u32,
    pub ownership: ProtocolRoleOwnership,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_lock: Option<ProtocolScriptIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_type: Option<ProtocolScriptIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_commitment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact_capacity: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_capacity: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolRoleSchemaIdentity {
    pub type_name: String,
    /// Canonical Molecule schema hash from checked compile metadata.
    pub schema_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolClosedRoleKind {
    Cell,
    Witness,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolPhysicalRoleRef {
    pub artifact: String,
    pub claim: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolRoleCorrespondence {
    ExactPhysicalBinding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolRoleLocality {
    ClosedForeign,
}

/// Artifact-only declaration that one checked participant owns a typed Cell or
/// witness role and other checked participants consume the identical physical
/// value. Open/runtime-selected participants belong to the Script-handle
/// contract and are intentionally outside this closed-role record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolClosedRoleBinding {
    pub schema: String,
    pub role_id: String,
    pub kind: ProtocolClosedRoleKind,
    pub schema_identity: ProtocolRoleSchemaIdentity,
    pub provider: ProtocolPhysicalRoleRef,
    pub consumers: Vec<ProtocolPhysicalRoleRef>,
    pub correspondence: ProtocolRoleCorrespondence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolWitnessField {
    Raw,
    Lock,
    InputType,
    OutputType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolWitnessOwnership {
    ExclusiveWrite,
    SharedRead,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolWitnessClaim {
    pub artifact: String,
    pub name: String,
    pub index: u32,
    pub field: ProtocolWitnessField,
    pub ownership: ProtocolWitnessOwnership,
    pub abi: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_commitment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_domain: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolCellDepClaim {
    pub artifact: String,
    pub name: String,
    pub index: u32,
    pub cell_dep: ProtocolCellDep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolHeaderDepClaim {
    pub artifact: String,
    pub name: String,
    pub index: u32,
    pub header_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolPolicyKind {
    Fee,
    Change,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolPolicyOwnership {
    Exclusive,
    Shared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolPolicyClaim {
    pub artifact: String,
    pub kind: ProtocolPolicyKind,
    pub ownership: ProtocolPolicyOwnership,
    pub policy_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolCellSlot {
    pub cell_commitment: String,
    pub capacity: u64,
    pub lock: ProtocolScriptIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ProtocolScriptIdentity>,
    /// Concrete input identity for adapter materialization. Offline-only
    /// skeletons may omit it; the runtime adapter fails closed when it is
    /// absent from an input slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_point: Option<ProtocolOutPoint>,
    /// Concrete input `since` value. This is ignored for output slots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// Exact live-input or output data bytes. Output data is required by the
    /// runtime adapter before a packed transaction can be emitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

/// A complete slot has exactly one representation. Its payload is never
/// decoded to choose a representation, even for a zero-length witness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ProtocolWitnessSlot {
    Raw { raw: ProtocolRawWitness },
    WitnessArgs(ProtocolWitnessArgs),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolRawWitness {
    /// Digest of the protocol's ordered layout, shared by all claimants.
    pub schema_hash: String,
    /// CKB Blake2b-256 of every byte in the slot, excluding the outer Bytes framing.
    pub commitment: String,
    pub bytes: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolWitnessArgs {
    /// CKB Blake2b-256 commitment to the exact field bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<String>,
    /// CKB Blake2b-256 commitment to the exact field bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_type: Option<String>,
    /// CKB Blake2b-256 commitment to the exact field bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_type: Option<String>,
    /// Exact field bytes used by runtime transaction materialization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_bytes: Option<String>,
    /// Exact field bytes used by runtime transaction materialization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_type_bytes: Option<String>,
    /// Exact field bytes used by runtime transaction materialization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_type_bytes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolBoundedOutputPlanEvidence {
    pub schema: String,
    pub version: u32,
    pub action: String,
    pub binding: String,
    pub witness_index: u32,
    pub witness_field: ProtocolWitnessField,
    pub plan_payload: String,
    pub current_script_hash: String,
    pub group_output_indexes: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolTransactionSkeleton {
    pub version: u32,
    pub inputs: Vec<ProtocolCellSlot>,
    pub outputs: Vec<ProtocolCellSlot>,
    pub witnesses: Vec<ProtocolWitnessSlot>,
    pub cell_deps: Vec<ProtocolCellDep>,
    pub header_deps: Vec<String>,
    pub fee_policy_hash: String,
    pub change_policy_hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bounded_output_plan_evidence: Vec<ProtocolBoundedOutputPlanEvidence>,
    #[serde(default)]
    pub builder_assumption_evidence: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolBundleInput {
    pub schema: String,
    pub network: ProtocolNetworkIdentity,
    pub artifacts: Vec<ProtocolArtifactInput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deployment_lines: Vec<DeploymentLineAdmissionEvidence>,
    pub transaction: ProtocolTransactionSkeleton,
    #[serde(default)]
    pub roles: Vec<ProtocolRoleBinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed_roles: Vec<ProtocolClosedRoleBinding>,
    #[serde(default)]
    pub witnesses: Vec<ProtocolWitnessClaim>,
    #[serde(default)]
    pub cell_deps: Vec<ProtocolCellDepClaim>,
    #[serde(default)]
    pub header_deps: Vec<ProtocolHeaderDepClaim>,
    #[serde(default)]
    pub policies: Vec<ProtocolPolicyClaim>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolArtifactIdentity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact_role_contracts: Option<cellscript_artifact_checker::cell_selection::transaction::Catalog>,
    pub id: String,
    pub package_coordinate: String,
    pub lock_node_id: String,
    pub entry: ProtocolEntryIdentity,
    pub script_role: ProtocolScriptRole,
    pub deployment: ProtocolDeploymentIdentity,
    pub compiler_version: String,
    pub edition: String,
    pub metadata_schema_version: u32,
    pub artifact_hash: String,
    pub metadata_hash: String,
    pub typed_semantics_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowering_record_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_map_hash: Option<String>,
    pub interface_hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schema_contracts: Vec<ProtocolRoleSchemaIdentity>,
    pub target_profile: String,
    pub target_profile_hash: String,
    pub runtime_abi_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact_handle_receipt: Option<ExactScriptHandleReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact_handle: Option<ExactScriptHandleValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact_handle_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_manifest_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compiled_source_context: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolClosedRoleParticipant {
    pub artifact: String,
    pub package_coordinate: String,
    pub entry: ProtocolEntryIdentity,
    pub script_role: ProtocolScriptRole,
    pub claim: String,
    pub interface_hash: String,
    pub artifact_hash: String,
    pub deployment: ProtocolDeploymentIdentity,
    pub exact_handle: ExactScriptHandleValue,
    pub exact_handle_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "kebab-case")]
pub enum ProtocolClosedRoleSource {
    Cell { location: ProtocolCellLocation, index: u32 },
    Witness { index: u32, field: ProtocolWitnessField },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedProtocolClosedRoleBinding {
    pub schema: String,
    pub role_id: String,
    pub locality: ProtocolRoleLocality,
    pub kind: ProtocolClosedRoleKind,
    pub schema_identity: ProtocolRoleSchemaIdentity,
    pub source: ProtocolClosedRoleSource,
    pub provider: ProtocolClosedRoleParticipant,
    pub consumers: Vec<ProtocolClosedRoleParticipant>,
    pub correspondence: ProtocolRoleCorrespondence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedProtocolBundle {
    pub schema: String,
    pub network: ProtocolNetworkIdentity,
    pub artifacts: Vec<ProtocolArtifactIdentity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deployment_lines: Vec<DeploymentLineAdmissionEvidence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_handles: Vec<ResolvedOpenHandle>,
    pub transaction: ProtocolTransactionSkeleton,
    pub roles: Vec<ProtocolRoleBinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed_roles: Vec<ResolvedProtocolClosedRoleBinding>,
    pub witnesses: Vec<ProtocolWitnessClaim>,
    pub cell_deps: Vec<ProtocolCellDepClaim>,
    pub header_deps: Vec<ProtocolHeaderDepClaim>,
    pub policies: Vec<ProtocolPolicyClaim>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolBundleConflict {
    pub code: String,
    pub class: String,
    pub key: String,
    pub artifacts: Vec<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolBundleEvidenceTemplate {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exact_role_selections: BTreeMap<String, Vec<cellscript_artifact_checker::cell_selection::transaction::Selection>>,
    pub schema: String,
    pub structural_verification: EvidenceState,
    pub artifact_admission: BTreeMap<String, CheckerReport>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub compiled_source_admission: BTreeMap<String, String>,
    pub metadata_transaction_validation: BTreeMap<String, TxValidationReport>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub deployment_line_admission: BTreeMap<String, EvidenceState>,
    pub transaction_serialization: EvidenceState,
    pub ckb_vm_execution: EvidenceState,
    pub chain_evidence: EvidenceState,
    pub exact_transaction_hash: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolBundleReport {
    pub schema: String,
    pub status: String,
    pub bundle_hash: String,
    pub bundle: ResolvedProtocolBundle,
    pub conflicts: Vec<ProtocolBundleConflict>,
    pub evidence: ProtocolBundleEvidenceTemplate,
}

/// Load, independently check, and compose one artifact-only ProtocolBundle.
pub fn check_protocol_bundle_file(path: &Path) -> Result<ProtocolBundleReport> {
    let (input, base) = read_protocol_bundle_input(path)?;
    check_protocol_bundle(&input, base)
}

fn read_protocol_bundle_input(path: &Path) -> Result<(ProtocolBundleInput, &Path)> {
    let bytes = read_bounded_file(path, MAX_MANIFEST_BYTES, "ProtocolBundle manifest")?;
    let input: ProtocolBundleInput = serde_json::from_slice(&bytes)
        .map_err(|error| CompileError::without_span(format!("failed to parse ProtocolBundle '{}': {}", path.display(), error)))?;
    let base = path.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    Ok((input, base))
}

/// Check an already parsed bundle using file paths relative to `base`.
pub fn check_protocol_bundle(input: &ProtocolBundleInput, base: &Path) -> Result<ProtocolBundleReport> {
    check_direct_protocol_bundle(input, base, None)
}

/// Reuse successful standalone checks across direct bundles in one process.
/// Each check still reads every artifact and independently binds each group
/// to its deployment, entry, generated builder and transaction.
#[derive(Default)]
pub struct ProtocolBundleVerifier {
    checked: CheckedArtifactReports,
}

impl ProtocolBundleVerifier {
    /// Load and check a bundle under the standalone checker's default policy.
    pub fn check_file(&mut self, path: &Path) -> Result<ProtocolBundleReport> {
        let (input, base) = read_protocol_bundle_input(path)?;
        self.check(&input, base)
    }

    /// Check a parsed bundle with file paths relative to `base`.
    pub fn check(&mut self, input: &ProtocolBundleInput, base: &Path) -> Result<ProtocolBundleReport> {
        check_direct_protocol_bundle(input, base, Some(&mut self.checked))
    }
}

fn check_direct_protocol_bundle(
    input: &ProtocolBundleInput,
    base: &Path,
    checked: Option<&mut CheckedArtifactReports>,
) -> Result<ProtocolBundleReport> {
    check_protocol_bundle_inner(input, base, checked, direct_handles)
}

fn direct_handles(
    artifacts: &[ProtocolArtifactIdentity],
    metadata: &BTreeMap<String, CompileMetadata>,
) -> Result<Vec<ResolvedOpenHandle>> {
    if !open_handle_parameters(artifacts, metadata).is_empty() {
        return Err(CompileError::without_span("missing private receipt admission for an open handle; provide checked source policies and final bytes with the native cli feature").with_code(crate::error::DiagnosticCode::E2611));
    }
    Ok(Vec::new())
}

fn open_handle_parameters(
    artifacts: &[ProtocolArtifactIdentity],
    metadata: &BTreeMap<String, CompileMetadata>,
) -> BTreeSet<(String, String)> {
    let mut required = BTreeSet::new();
    for artifact in artifacts {
        // Locks and callable entries must not bypass private admission merely
        // because they are absent from the action-only builder metadata.
        for entry in metadata[&artifact.id].typed_semantics.entries.iter().filter(|entry| entry.name == artifact.entry.name) {
            for param in &entry.params {
                if param.ty.starts_with("ScriptHandle<")
                    || param.ty.starts_with("VerifierHandle<")
                    || param.ty.starts_with("InstanceScriptHandle<")
                {
                    required.insert((artifact.id.clone(), param.name.clone()));
                }
            }
        }
    }
    required
}

/// Admit private source policies and exactly the concrete transaction emitted
/// by the builder. Missing, duplicate or substituted bindings fail before the
/// adapter can materialize/sign a resolved open-participant report.
#[cfg(feature = "cli")]
pub fn check_protocol_bundle_with_open_handles(
    input: &ProtocolBundleInput,
    base: &Path,
    open: &ProtocolOpenTransaction<'_>,
) -> Result<ProtocolBundleReport> {
    check_protocol_bundle_inner(input, base, None, |artifacts, metadata| open_handles::admit(input, artifacts, metadata, open))
}

/// Admit versioned instance policies, optionally alongside unchanged open
/// handles, against the exact final transaction and authenticated input args.
#[cfg(feature = "cli")]
pub fn check_protocol_bundle_with_instance_handles(
    input: &ProtocolBundleInput,
    base: &Path,
    supplied: &ProtocolInstanceTransaction<'_>,
) -> Result<ProtocolBundleReport> {
    check_protocol_bundle_inner(input, base, None, |artifacts, metadata| {
        open_handles::admit_instances(input, artifacts, metadata, supplied)
    })
}

fn check_protocol_bundle_inner(
    input: &ProtocolBundleInput,
    base: &Path,
    mut checked: Option<&mut CheckedArtifactReports>,
    admit_open: impl FnOnce(&[ProtocolArtifactIdentity], &BTreeMap<String, CompileMetadata>) -> Result<Vec<ResolvedOpenHandle>>,
) -> Result<ProtocolBundleReport> {
    assemble_protocol_report(input, base, false, |artifact, base| admit_artifact(artifact, base, checked.as_deref_mut()), admit_open)
}

fn assemble_protocol_report(
    input: &ProtocolBundleInput,
    base: &Path,
    compiled: bool,
    mut admit: impl FnMut(&ProtocolArtifactInput, &Path) -> Result<(ProtocolArtifactIdentity, Option<CheckerReport>, CompileMetadata)>,
    admit_open: impl FnOnce(&[ProtocolArtifactIdentity], &BTreeMap<String, CompileMetadata>) -> Result<Vec<ResolvedOpenHandle>>,
) -> Result<ProtocolBundleReport> {
    validate_input_shape(input)?;
    let base = std::fs::canonicalize(base).map_err(|error| {
        CompileError::without_span(format!("failed to canonicalize ProtocolBundle base '{}': {}", base.display(), error))
    })?;

    let mut identities = Vec::with_capacity(input.artifacts.len());
    let mut reports = BTreeMap::new();
    let mut compiled_sources = BTreeMap::new();
    let mut metadata_validation = BTreeMap::new();
    let mut exact_role_selections = BTreeMap::new();
    let mut admitted_metadata = BTreeMap::new();
    let mut required_deployment_lines = BTreeSet::new();
    for artifact in &input.artifacts {
        let (identity, report, metadata) = admit(artifact, &base)?;
        policy_entry::verify_selection(artifact, &metadata, &input.transaction)?;
        if metadata.target_profile.name == "ckb-type-hash" {
            required_deployment_lines.insert(artifact.id.clone());
        }
        let transaction_value = transaction_validation_view(&input.transaction, &artifact.deployment.script)?;
        metadata_validation.insert(artifact.id.clone(), validate_transaction_against_metadata(&metadata, &transaction_value));
        if identity.exact_role_contracts.is_some() {
            exact_role_selections.insert(artifact.id.clone(), selection::verify(&identity, &input.transaction)?);
        }
        admitted_metadata.insert(artifact.id.clone(), metadata);
        if let Some(report) = report {
            reports.insert(artifact.id.clone(), report);
        }
        if let Some(context) = &identity.compiled_source_context {
            compiled_sources.insert(artifact.id.clone(), context.clone());
        }
        identities.push(identity);
    }
    identities.sort_by(|left, right| left.id.cmp(&right.id));
    let open_handles = admit_open(&identities, &admitted_metadata)?;
    let mut deployment_line_admission = BTreeMap::new();
    let mut bound_deployment_lines = BTreeSet::new();
    for evidence in &input.deployment_lines {
        if !bound_deployment_lines.insert(evidence.artifact.clone()) {
            return Err(CompileError::without_span(format!(
                "duplicate deployment-line admission evidence for ProtocolBundle artifact '{}'",
                evidence.artifact
            )));
        }
        if !required_deployment_lines.contains(&evidence.artifact) {
            return Err(CompileError::without_span(format!(
                "deployment-line admission evidence targets artifact '{}' outside the ckb-type-hash profile",
                evidence.artifact
            )));
        }
        let artifact = identities.iter().find(|artifact| artifact.id == evidence.artifact).ok_or_else(|| {
            CompileError::without_span(format!(
                "deployment-line admission evidence references unknown ProtocolBundle artifact '{}'",
                evidence.artifact
            ))
        })?;
        let receipt = artifact
            .exact_handle_receipt
            .as_ref()
            .ok_or_else(|| CompileError::without_span("deployment-line admission requires independent artifact evidence"))?;
        validate_deployment_line_admission_evidence(evidence, receipt, &input.transaction)?;
        deployment_line_admission.insert(evidence.artifact.clone(), EvidenceState::Verified);
    }
    if bound_deployment_lines != required_deployment_lines {
        let missing = required_deployment_lines.difference(&bound_deployment_lines).cloned().collect::<Vec<_>>().join(", ");
        return Err(CompileError::without_span(format!(
            "ckb-type-hash ProtocolBundle artifacts require exact active deployment-line admission evidence; missing: {missing}"
        )));
    }
    let closed_roles = resolve_closed_roles(&input.closed_roles, &identities, &input.roles, &input.witnesses)?;

    let selection_profile = !exact_role_selections.is_empty();
    let mut bundle = ResolvedProtocolBundle {
        schema: if compiled {
            PROTOCOL_COMPILED_BUNDLE_SCHEMA
        } else if selection_profile {
            PROTOCOL_BUNDLE_SELECTION_SCHEMA
        } else {
            PROTOCOL_BUNDLE_SCHEMA
        }
        .to_string(),
        network: normalized_network(&input.network)?,
        artifacts: identities,
        deployment_lines: input.deployment_lines.clone(),
        open_handles,
        transaction: input.transaction.clone(),
        roles: input.roles.clone(),
        closed_roles,
        witnesses: input.witnesses.clone(),
        cell_deps: input.cell_deps.clone(),
        header_deps: input.header_deps.clone(),
        policies: input.policies.clone(),
    };
    canonicalize_bundle(&mut bundle);
    let mut conflicts = protocol_bundle_conflicts(&bundle)?;
    for (artifact, validation) in &metadata_validation {
        if validation.status != "ok" {
            push_conflict(
                &mut conflicts,
                "PB212",
                "builder-validation",
                format!("artifact:{artifact}"),
                vec![artifact.clone()],
                format!("candidate transaction violates {} metadata builder assumption(s)", validation.violations.len()),
            );
        }
    }
    conflicts.sort();
    conflicts.dedup();
    let bundle_hash = report_bundle_hash(&bundle, &conflicts)?;
    let status = if conflicts.is_empty() { "ok" } else { "failed" };
    Ok(ProtocolBundleReport {
        schema: if compiled {
            PROTOCOL_COMPILED_BUNDLE_REPORT_SCHEMA
        } else if selection_profile {
            PROTOCOL_BUNDLE_SELECTION_REPORT_SCHEMA
        } else {
            PROTOCOL_BUNDLE_REPORT_SCHEMA
        }.to_string(),
        status: status.to_string(),
        bundle_hash,
        bundle,
        conflicts,
        evidence: ProtocolBundleEvidenceTemplate {
            exact_role_selections,
            schema: PROTOCOL_BUNDLE_EVIDENCE_SCHEMA.to_string(),
            structural_verification: if status == "ok" && !compiled { EvidenceState::Verified } else { EvidenceState::NotProvided },
            artifact_admission: reports,
            compiled_source_admission: compiled_sources,
            metadata_transaction_validation: metadata_validation,
            deployment_line_admission,
            transaction_serialization: EvidenceState::NotExecuted,
            ckb_vm_execution: EvidenceState::NotExecuted,
            chain_evidence: EvidenceState::NotExecuted,
            exact_transaction_hash: None,
            note: "offline composition only; the runtime adapter must materialize one transaction and execute every Script Group against identical bytes"
                .to_string(),
        },
    })
}

fn transaction_validation_view(
    transaction: &ProtocolTransactionSkeleton,
    current_script: &ProtocolScriptIdentity,
) -> Result<serde_json::Value> {
    let mut value = serde_json::to_value(transaction).map_err(|error| {
        CompileError::without_span(format!("failed to materialize ProtocolBundle transaction validation view: {error}"))
    })?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| CompileError::without_span("ProtocolBundle transaction validation view is not an object"))?;
    object
        .insert("current_script_hash".to_string(), serde_json::json!(crate::script_handle::ckb_script_identity_hash(current_script)?));
    for field in ["inputs", "outputs"] {
        let cells = object
            .get_mut(field)
            .and_then(serde_json::Value::as_array_mut)
            .ok_or_else(|| CompileError::without_span(format!("ProtocolBundle transaction validation view has no {field} array")))?;
        for cell in cells {
            let cell = cell.as_object_mut().ok_or_else(|| {
                CompileError::without_span(format!("ProtocolBundle transaction validation view {field} item is not an object"))
            })?;
            let capacity = cell.get("capacity").cloned().unwrap_or(serde_json::Value::Null);
            cell.insert("capacity_shannons".to_string(), capacity);
            let lock: ProtocolScriptIdentity = serde_json::from_value(cell.get("lock").cloned().unwrap_or(serde_json::Value::Null))
                .map_err(|error| {
                    CompileError::without_span(format!("ProtocolBundle transaction validation lock is invalid: {error}"))
                })?;
            cell.insert("lock_hash".to_string(), serde_json::json!(crate::script_handle::ckb_script_identity_hash(&lock)?));
            if let Some(type_script) = cell.get("type").filter(|value| !value.is_null()).cloned() {
                let type_script: ProtocolScriptIdentity = serde_json::from_value(type_script).map_err(|error| {
                    CompileError::without_span(format!("ProtocolBundle transaction validation Type Script is invalid: {error}"))
                })?;
                cell.insert("type_hash".to_string(), serde_json::json!(crate::script_handle::ckb_script_identity_hash(&type_script)?));
            }
        }
    }
    let witnesses = object
        .get_mut("witnesses")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or_else(|| CompileError::without_span("ProtocolBundle transaction validation view has no witnesses array"))?;
    for witness in witnesses {
        let witness = witness
            .as_object_mut()
            .ok_or_else(|| CompileError::without_span("ProtocolBundle transaction validation witness is not an object"))?;
        for field in ["lock", "input_type", "output_type"] {
            if let Some(bytes) = witness.get(&format!("{field}_bytes")).cloned() {
                witness.insert(field.to_string(), bytes);
            }
        }
    }
    Ok(value)
}

fn validate_input_shape(input: &ProtocolBundleInput) -> Result<()> {
    if input.schema != PROTOCOL_BUNDLE_INPUT_SCHEMA {
        return Err(CompileError::without_span(format!(
            "unsupported ProtocolBundle schema '{}'; expected '{}'",
            input.schema, PROTOCOL_BUNDLE_INPUT_SCHEMA
        )));
    }
    validate_network(&input.network, "bundle network")?;
    if !(1..=MAX_ARTIFACTS).contains(&input.artifacts.len()) {
        return Err(CompileError::without_span(format!("ProtocolBundle must contain between 1 and {MAX_ARTIFACTS} artifacts")));
    }
    if matches!(input.artifacts.as_slice(), [only] if only.script_role == ProtocolScriptRole::SpawnedVerifier) {
        return Err(CompileError::without_span("a one-artifact ProtocolBundle requires a direct Lock or Type group"));
    }
    bounded_count("deployment-line admissions", input.deployment_lines.len(), MAX_ARTIFACTS)?;
    bounded_count("role bindings", input.roles.len(), MAX_ROLE_BINDINGS)?;
    bounded_count("closed role bindings", input.closed_roles.len(), MAX_CLOSED_ROLE_BINDINGS)?;
    bounded_count("witness claims", input.witnesses.len(), MAX_WITNESS_CLAIMS)?;
    bounded_count("CellDep claims", input.cell_deps.len(), MAX_DEP_CLAIMS)?;
    bounded_count("HeaderDep claims", input.header_deps.len(), MAX_DEP_CLAIMS)?;
    bounded_count("policy claims", input.policies.len(), MAX_POLICY_CLAIMS)?;

    let mut ids = BTreeSet::new();
    for artifact in &input.artifacts {
        validate_name(&artifact.id, "artifact id")?;
        if !ids.insert(artifact.id.clone()) {
            return Err(CompileError::without_span(format!("duplicate ProtocolBundle artifact id '{}'", artifact.id)));
        }
        validate_name(&artifact.package_coordinate, "package coordinate")?;
        validate_name(&artifact.lock_node_id, "Cell.lock node identity")?;
        validate_name(&artifact.entry.name, "entry name")?;
        validate_deployment(&artifact.deployment)?;
    }
    validate_transaction(&input.transaction)?;
    Ok(())
}

fn bounded_count(label: &str, actual: usize, maximum: usize) -> Result<()> {
    if actual > maximum {
        Err(CompileError::without_span(format!("ProtocolBundle {label} count {actual} exceeds {maximum}")))
    } else {
        Ok(())
    }
}

fn validate_name(value: &str, label: &str) -> Result<()> {
    if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        Err(CompileError::without_span(format!("ProtocolBundle {label} must be a non-empty bounded string")))
    } else {
        Ok(())
    }
}

fn validate_network(network: &ProtocolNetworkIdentity, label: &str) -> Result<()> {
    validate_name(&network.chain_id, &format!("{label} chain_id"))?;
    canonical_hash32(&network.genesis_hash, &format!("{label} genesis_hash"))?;
    Ok(())
}

fn normalized_network(network: &ProtocolNetworkIdentity) -> Result<ProtocolNetworkIdentity> {
    Ok(ProtocolNetworkIdentity {
        chain_id: network.chain_id.clone(),
        genesis_hash: canonical_hash32(&network.genesis_hash, "network genesis_hash")?,
    })
}

pub(crate) fn validate_deployment(deployment: &ProtocolDeploymentIdentity) -> Result<()> {
    validate_network(&deployment.network, "artifact deployment network")?;
    canonical_raw_hash32(&deployment.artifact_hash, "deployment artifact_hash")?;
    validate_script(&deployment.script, "deployment script")?;
    validate_cell_dep(&deployment.code_cell_dep, "deployment code CellDep")?;
    Ok(())
}

fn validate_script(script: &ProtocolScriptIdentity, label: &str) -> Result<()> {
    canonical_hash32(&script.code_hash, &format!("{label} code_hash"))?;
    if !matches!(script.hash_type.as_str(), "data" | "data1" | "data2" | "type") {
        return Err(CompileError::without_span(format!("{label} hash_type must be data, data1, data2, or type")));
    }
    canonical_hex_bytes(&script.args, &format!("{label} args"))?;
    Ok(())
}

fn validate_cell_dep(cell_dep: &ProtocolCellDep, label: &str) -> Result<()> {
    canonical_hash32(&cell_dep.out_point.tx_hash, &format!("{label} tx_hash"))?;
    Ok(())
}

fn validate_transaction(transaction: &ProtocolTransactionSkeleton) -> Result<()> {
    if transaction.version != 0 {
        return Err(CompileError::without_span("ProtocolBundle transaction version must be 0"));
    }
    bounded_count("transaction inputs", transaction.inputs.len(), MAX_ROLE_BINDINGS)?;
    bounded_count("transaction outputs", transaction.outputs.len(), MAX_ROLE_BINDINGS)?;
    bounded_count("transaction witnesses", transaction.witnesses.len(), MAX_WITNESS_CLAIMS)?;
    bounded_count("transaction CellDeps", transaction.cell_deps.len(), MAX_DEP_CLAIMS)?;
    bounded_count("transaction HeaderDeps", transaction.header_deps.len(), MAX_DEP_CLAIMS)?;
    for (index, cell) in transaction.inputs.iter().enumerate() {
        validate_cell_slot(cell, &format!("input[{index}]"))?;
        if let Some(out_point) = &cell.out_point {
            canonical_hash32(&out_point.tx_hash, &format!("input[{index}].out_point.tx_hash"))?;
        }
    }
    for (index, cell) in transaction.outputs.iter().enumerate() {
        validate_cell_slot(cell, &format!("output[{index}]"))?;
    }
    for (index, witness) in transaction.witnesses.iter().enumerate() {
        let witness = match witness {
            ProtocolWitnessSlot::Raw { raw } => {
                canonical_hash32(&raw.schema_hash, "raw witness schema hash")?;
                if raw.bytes.len() as u64 > MAX_MANIFEST_BYTES {
                    return Err(CompileError::without_span("ProtocolBundle raw witness exceeds the input manifest budget"));
                }
                validate_witness_materialization(index, "raw", Some(&raw.commitment), Some(&raw.bytes))?;
                continue;
            }
            ProtocolWitnessSlot::WitnessArgs(args) => args,
        };
        for (field, commitment, bytes) in [
            ("lock", witness.lock.as_deref(), witness.lock_bytes.as_deref()),
            ("input_type", witness.input_type.as_deref(), witness.input_type_bytes.as_deref()),
            ("output_type", witness.output_type.as_deref(), witness.output_type_bytes.as_deref()),
        ] {
            validate_witness_materialization(index, field, commitment, bytes)?;
        }
    }
    bounded_count("bounded output plan evidence", transaction.bounded_output_plan_evidence.len(), MAX_WITNESS_CLAIMS)?;
    let mut bounded_plan_bindings = BTreeSet::new();
    for evidence in &transaction.bounded_output_plan_evidence {
        if evidence.schema != PROTOCOL_BUNDLE_BOUNDED_OUTPUT_PLAN_EVIDENCE_SCHEMA
            || evidence.version != PROTOCOL_BUNDLE_BOUNDED_OUTPUT_PLAN_EVIDENCE_VERSION
        {
            return Err(CompileError::without_span(
                "ProtocolBundle bounded output plan evidence has an unsupported schema or version",
            ));
        }
        validate_name(&evidence.action, "bounded output plan action")?;
        validate_name(&evidence.binding, "bounded output plan binding")?;
        if evidence.witness_field != ProtocolWitnessField::InputType {
            return Err(CompileError::without_span("ProtocolBundle bounded output plan evidence must bind WitnessArgs.input_type"));
        }
        if evidence.witness_index as usize >= transaction.witnesses.len() {
            return Err(CompileError::without_span(
                "ProtocolBundle bounded output plan evidence witness index is outside the transaction skeleton",
            ));
        }
        if !matches!(transaction.witnesses[evidence.witness_index as usize], ProtocolWitnessSlot::WitnessArgs(_)) {
            return Err(CompileError::without_span("ProtocolBundle bounded output plan requires a WitnessArgs slot"));
        }
        canonical_hex_bytes(&evidence.plan_payload, "bounded output plan payload")?;
        canonical_hash32(&evidence.current_script_hash, "bounded output plan current_script_hash")?;
        if evidence.group_output_indexes.is_empty()
            || evidence.group_output_indexes.windows(2).any(|pair| pair[0] >= pair[1])
            || evidence.group_output_indexes.iter().any(|index| *index as usize >= transaction.outputs.len())
        {
            return Err(CompileError::without_span(
                "ProtocolBundle bounded output plan indexes must be non-empty, strictly ordered, unique, and in range",
            ));
        }
        if !bounded_plan_bindings.insert((evidence.action.as_str(), evidence.binding.as_str())) {
            return Err(CompileError::without_span(
                "ProtocolBundle contains duplicate bounded output plan evidence for one action binding",
            ));
        }
    }
    for (index, cell_dep) in transaction.cell_deps.iter().enumerate() {
        validate_cell_dep(cell_dep, &format!("cell_deps[{index}]"))?;
    }
    for (index, header) in transaction.header_deps.iter().enumerate() {
        canonical_hash32(header, &format!("header_deps[{index}]"))?;
    }
    canonical_hash32(&transaction.fee_policy_hash, "fee_policy_hash")?;
    canonical_hash32(&transaction.change_policy_hash, "change_policy_hash")?;
    Ok(())
}

fn validate_cell_slot(cell: &ProtocolCellSlot, label: &str) -> Result<()> {
    canonical_hash32(&cell.cell_commitment, &format!("{label} cell_commitment"))?;
    validate_script(&cell.lock, &format!("{label} lock"))?;
    if let Some(script) = &cell.r#type {
        validate_script(script, &format!("{label} type"))?;
    }
    if let Some(data) = &cell.data {
        canonical_hex_bytes(data, &format!("{label} data"))?;
    }
    Ok(())
}

fn validate_witness_materialization(index: usize, field: &str, commitment: Option<&str>, bytes: Option<&str>) -> Result<()> {
    if let Some(commitment) = commitment {
        canonical_hash32(commitment, &format!("witness[{index}].{field}"))?;
    }
    let Some(bytes) = bytes else {
        return Ok(());
    };
    canonical_hex_bytes(bytes, &format!("witness[{index}].{field}_bytes"))?;
    // Concrete bytes are what materialization packs. Without a commitment the
    // skeleton states nothing about them, and no claim can be checked against
    // what the transaction then carries.
    let Some(commitment) = commitment else {
        return Err(CompileError::without_span(format!(
            "witness[{index}].{field}_bytes has no {field} commitment: the transaction would carry uncommitted bytes"
        )));
    };
    {
        let raw = hex::decode(&bytes[2..]).map_err(|error| {
            CompileError::without_span(format!("failed to decode witness[{index}].{field}_bytes after validation: {error}"))
        })?;
        let actual = format!("0x{}", hex_encode(&ckb_blake2b256(&raw)));
        if actual != commitment {
            return Err(CompileError::without_span(format!(
                "witness[{index}].{field}_bytes does not match its CKB Blake2b-256 commitment"
            )));
        }
    }
    Ok(())
}

fn canonical_raw_hash32(value: &str, label: &str) -> Result<String> {
    if value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
        Ok(value.to_string())
    } else {
        Err(CompileError::without_span(format!("{label} must be exactly 32 bytes of lowercase hex without 0x")))
    }
}

fn canonical_hash32(value: &str, label: &str) -> Result<String> {
    let Some(raw) = value.strip_prefix("0x") else {
        return Err(CompileError::without_span(format!("{label} must use canonical 0x-prefixed lowercase hex")));
    };
    canonical_raw_hash32(raw, label)?;
    Ok(value.to_string())
}

fn canonical_hex_bytes(value: &str, label: &str) -> Result<()> {
    let Some(raw) = value.strip_prefix("0x") else {
        return Err(CompileError::without_span(format!("{label} must use canonical 0x-prefixed lowercase hex")));
    };
    if raw.len() % 2 != 0 || !raw.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
        return Err(CompileError::without_span(format!("{label} must contain an even number of lowercase hex digits")));
    }
    Ok(())
}

fn read_bounded_file(path: &Path, maximum: u64, label: &str) -> Result<Vec<u8>> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| CompileError::without_span(format!("failed to inspect {label} '{}': {}", path.display(), error)))?;
    if !metadata.is_file() {
        return Err(CompileError::without_span(format!("{label} '{}' is not a regular file", path.display())));
    }
    if metadata.len() > maximum {
        return Err(CompileError::without_span(format!("{label} '{}' exceeds {} bytes", path.display(), maximum)));
    }
    std::fs::read(path).map_err(|error| CompileError::without_span(format!("failed to read {label} '{}': {}", path.display(), error)))
}

fn confined_path(base: &Path, value: &str, label: &str) -> Result<PathBuf> {
    let relative = Path::new(value);
    if relative.is_absolute() {
        return Err(CompileError::without_span(format!("ProtocolBundle {label} path must be relative")));
    }
    let path = std::fs::canonicalize(base.join(relative))
        .map_err(|error| CompileError::without_span(format!("failed to resolve ProtocolBundle {label} '{}': {}", value, error)))?;
    if !path.starts_with(base) {
        return Err(CompileError::without_span(format!("ProtocolBundle {label} path '{}' escapes the bundle directory", value)));
    }
    Ok(path)
}

type CheckedArtifactReports = BTreeMap<[[u8; 32]; 4], CheckerReport>;

fn admit_artifact(
    input: &ProtocolArtifactInput,
    base: &Path,
    checked: Option<&mut CheckedArtifactReports>,
) -> Result<(ProtocolArtifactIdentity, Option<CheckerReport>, CompileMetadata)> {
    if input.compiled_source.is_some() {
        return Err(CompileError::without_span("independent bundle admission requires independently verified artifacts"));
    }
    let artifact_path = confined_path(base, &input.files.artifact, "artifact")?;
    let metadata_path = confined_path(base, &input.files.metadata, "metadata")?;
    let lowering_path = confined_path(
        base,
        input
            .files
            .lowering_record
            .as_deref()
            .ok_or_else(|| CompileError::without_span("independent bundle requires a lowering record"))?,
        "lowering record",
    )?;
    let source_map_path = confined_path(
        base,
        input.files.source_map.as_deref().ok_or_else(|| CompileError::without_span("independent bundle requires a source map"))?,
        "source map",
    )?;
    let artifact_bytes = read_bounded_file(&artifact_path, MAX_ARTIFACT_BYTES, "artifact")?;
    let metadata_bytes = read_bounded_file(&metadata_path, MAX_METADATA_BYTES, "metadata")?;
    let lowering_bytes = read_bounded_file(&lowering_path, MAX_RECORD_BYTES, "lowering record")?;
    let source_map_bytes = read_bounded_file(&source_map_path, MAX_RECORD_BYTES, "source map")?;

    let evidence = [&artifact_bytes[..], &metadata_bytes[..], &lowering_bytes[..], &source_map_bytes[..]];
    let report = if let Some(checked) = checked {
        // Bind reuse to the bytes read for this group after path validation.
        let key = evidence.map(ckb_blake2b256);
        if let Some(report) = checked.get(&key) {
            report.clone()
        } else {
            let report = check_artifact_evidence(&input.id, evidence)?;
            if checked.len() == MAX_ARTIFACTS {
                checked.pop_first();
            }
            checked.insert(key, report.clone());
            report
        }
    } else {
        check_artifact_evidence(&input.id, evidence)?
    };

    let metadata: CompileMetadata = serde_json::from_slice(&metadata_bytes).map_err(|error| {
        CompileError::without_span(format!("failed to parse ProtocolBundle metadata '{}': {}", metadata_path.display(), error))
    })?;
    bind_report_to_metadata(&report, &metadata)?;
    if metadata.artifact_format != "RISC-V ELF" {
        return Err(CompileError::without_span(format!("ProtocolBundle artifact '{}' must be a RISC-V ELF", input.id)));
    }
    let validated = validate_artifact_metadata(artifact_bytes, metadata)?;
    let metadata = validated.metadata;
    if metadata.artifact_hash.as_deref() != Some(report.artifact_hash.as_str())
        || metadata.verified_artifact.verified_bundle_id.is_none()
    {
        return Err(CompileError::without_span("independent bundle artifact identity disagrees with checker report"));
    }
    let identity = resolve_artifact_identity(input, base, &metadata, Some(&report), None)?;
    Ok((identity, Some(report), metadata))
}

/// The checker binds its report to the compile metadata it read as JSON. The
/// compiler reads the same file with its typed reader: a file that reads
/// differently there is refused before any of its fields is trusted.
pub(crate) fn bind_report_to_metadata(report: &CheckerReport, metadata: &CompileMetadata) -> Result<()> {
    let mut value = serde_json::to_value(metadata)
        .map_err(|error| CompileError::without_span(format!("failed to encode ProtocolBundle metadata: {error}")))?;
    let digest = |value: &serde_json::Value| {
        canonical_hash(cellscript_artifact_checker::CHECKED_METADATA_DOMAIN, value)
            .map_err(|error| CompileError::without_span(format!("failed to hash ProtocolBundle metadata: {error}")))
    };
    if digest(&value)? == report.metadata_hash {
        return Ok(());
    }
    // Large projections use positional operation and operand rows. Rebuild
    // that wire form from the typed read, keeping every other field bound.
    cellscript_artifact_checker::compact_metadata_operations(&mut value)
        .map_err(|error| CompileError::without_span(format!("failed to pack ProtocolBundle operations: {error}")))?;
    if digest(&value)? != report.metadata_hash {
        return Err(CompileError::without_span(
            "compile metadata reads differently as compiler metadata than as the JSON the checker checked",
        ));
    }
    Ok(())
}

fn check_artifact_evidence(id: &str, [elf, metadata, lowering, source_map]: [&[u8]; 4]) -> Result<CheckerReport> {
    let report = check_bundle(elf, metadata, lowering, source_map, &CheckerBudgets::default())
        .map_err(|error| CompileError::without_span(format!("ProtocolBundle artifact '{id}' failed standalone checking: {error}")))?;
    if report.binding_verification != EvidenceState::Verified
        || report.structural_verification != EvidenceState::Verified
        || report.lowering_record_verification != EvidenceState::Verified
        || report.typed_semantics_verification != EvidenceState::Verified
    {
        return Err(CompileError::without_span(format!(
            "ProtocolBundle artifact '{id}' does not carry complete checked ELF evidence",
        )));
    }
    Ok(report)
}

fn resolve_artifact_identity(
    input: &ProtocolArtifactInput,
    base: &Path,
    metadata: &CompileMetadata,
    report: Option<&CheckerReport>,
    compiled_source_context: Option<String>,
) -> Result<ProtocolArtifactIdentity> {
    validate_entry(input, metadata)?;
    let artifact_hash = metadata
        .artifact_hash
        .as_deref()
        .ok_or_else(|| CompileError::without_span(format!("ProtocolBundle artifact '{}' metadata has no artifact_hash", input.id)))?;
    if artifact_hash != input.deployment.artifact_hash {
        return Err(CompileError::without_span(format!(
            "ProtocolBundle artifact '{}' deployment artifact_hash does not match the checked ELF",
            input.id
        )));
    }
    if input.deployment.script.hash_type != "type" && input.deployment.script.code_hash.strip_prefix("0x") != Some(artifact_hash) {
        return Err(CompileError::without_span(format!(
            "ProtocolBundle artifact '{}' data-hash deployment code_hash does not match the checked ELF",
            input.id
        )));
    }
    if !metadata.target_profile.deployment_hash_types.contains(&input.deployment.script.hash_type) {
        return Err(CompileError::without_span(format!(
            "ProtocolBundle artifact '{}' deployment hash_type '{}' is outside target profile '{}'",
            input.id, input.deployment.script.hash_type, metadata.target_profile.name
        )));
    }

    let metadata_hash = canonical_hash("cellscript-compile-metadata", metadata)
        .map_err(|error| CompileError::without_span(format!("failed to hash metadata for '{}': {error}", input.id)))?;
    let target_profile_hash = canonical_hash("cellscript-target-profile", &metadata.target_profile)
        .map_err(|error| CompileError::without_span(format!("failed to hash target profile for '{}': {error}", input.id)))?;
    let runtime_abi_hash = compile_metadata_abi_hash(metadata)?;
    let verified_bundle_id = metadata.verified_artifact.verified_bundle_id.clone();
    if input.entry.kind == ProtocolEntryKind::Action && input.files.builder_manifest.is_none() {
        return Err(CompileError::without_span(format!(
            "ProtocolBundle action artifact '{}' requires a generated builder manifest",
            input.id
        )));
    }
    let builder_manifest_hash =
        input.files.builder_manifest.as_deref().map(|path| validate_builder_manifest(input, metadata, base, path)).transpose()?;
    let mut schema_contracts = metadata
        .molecule_schema_manifest
        .entries
        .iter()
        .map(|entry| ProtocolRoleSchemaIdentity { type_name: entry.type_name.clone(), schema_hash: entry.schema_hash.clone() })
        .collect::<Vec<_>>();
    schema_contracts.sort();
    schema_contracts.dedup();
    let (exact_handle_receipt, exact_handle, exact_handle_hash) = if let Some(bundle_id) = verified_bundle_id.as_deref() {
        let (receipt, handle) = build_exact_script_handle(ExactScriptHandleReceiptInput {
            package_coordinate: &input.package_coordinate,
            lock_node_id: &input.lock_node_id,
            entry: &input.entry,
            script_role: input.script_role,
            interface_hash: &metadata.interface_hash,
            typed_semantics_hash: &metadata.typed_semantics_hash,
            artifact_hash,
            target_profile_hash: &target_profile_hash,
            runtime_abi_hash: &runtime_abi_hash,
            verified_bundle_id: bundle_id,
            deployment: &input.deployment,
        })?;
        let handle_hash = exact_script_handle_value_hash(&handle)?;
        (Some(receipt), Some(handle), Some(handle_hash))
    } else {
        (None, None, None)
    };
    Ok(ProtocolArtifactIdentity {
        exact_role_contracts: selection::project(metadata, &input.entry)?,
        id: input.id.clone(),
        package_coordinate: input.package_coordinate.clone(),
        lock_node_id: input.lock_node_id.clone(),
        entry: input.entry.clone(),
        script_role: input.script_role,
        deployment: input.deployment.clone(),
        compiler_version: metadata.compiler_version.clone(),
        edition: metadata.edition.to_string(),
        metadata_schema_version: metadata.metadata_schema_version,
        artifact_hash: artifact_hash.to_string(),
        metadata_hash,
        typed_semantics_hash: metadata.typed_semantics_hash.clone(),
        lowering_record_hash: report.map(|report| report.lowering_record_hash.clone()),
        source_map_hash: report.map(|report| report.source_map_hash.clone()),
        interface_hash: metadata.interface_hash.clone(),
        schema_contracts,
        target_profile: metadata.target_profile.name.clone(),
        target_profile_hash,
        runtime_abi_hash,
        exact_handle_receipt,
        exact_handle,
        exact_handle_hash,
        builder_manifest_hash,
        verified_bundle_id,
        compiled_source_context,
    })
}

pub(crate) fn builder_bundle_schemas(metadata: &CompileMetadata, selection_profile: bool) -> (&'static str, &'static str) {
    if metadata.verified_artifact.state == crate::VerifiedArtifactState::NotRequested {
        (PROTOCOL_COMPILED_BUNDLE_SCHEMA, PROTOCOL_COMPILED_BUNDLE_REPORT_SCHEMA)
    } else if selection_profile {
        (PROTOCOL_BUNDLE_SELECTION_SCHEMA, PROTOCOL_BUNDLE_SELECTION_REPORT_SCHEMA)
    } else {
        (PROTOCOL_BUNDLE_SCHEMA, PROTOCOL_BUNDLE_REPORT_SCHEMA)
    }
}

fn validate_builder_manifest(input: &ProtocolArtifactInput, metadata: &CompileMetadata, base: &Path, path: &str) -> Result<String> {
    let path = confined_path(base, path, "builder manifest")?;
    let bytes = read_bounded_file(&path, MAX_METADATA_BYTES, "builder manifest")?;
    let manifest: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
        CompileError::without_span(format!("failed to parse ProtocolBundle builder manifest '{}': {}", path.display(), error))
    })?;
    if manifest.get("schema").and_then(serde_json::Value::as_str) != Some("cellscript-generated-action-builder-v1") {
        return Err(CompileError::without_span(format!(
            "ProtocolBundle artifact '{}' builder manifest has an unsupported schema",
            input.id
        )));
    }
    let expected_metadata_hash = hex_encode(&ckb_blake2b256(
        &serde_json::to_vec(metadata)
            .map_err(|error| CompileError::without_span(format!("failed to hash metadata for builder validation: {error}")))?,
    ));
    let expected_runtime_abi_hash = compile_metadata_abi_hash(metadata)?;
    let expected_target_profile_hash = canonical_hash("cellscript-target-profile", &metadata.target_profile)
        .map_err(|error| CompileError::without_span(format!("failed to hash builder target profile: {error}")))?;
    let checks = [
        ("metadata_hash", Some(expected_metadata_hash.as_str())),
        ("artifact_hash", metadata.artifact_hash.as_deref()),
        ("compiler_version", Some(metadata.compiler_version.as_str())),
        ("target_profile", Some(metadata.target_profile.name.as_str())),
        ("target_profile_hash", Some(expected_target_profile_hash.as_str())),
        ("runtime_abi_hash", Some(expected_runtime_abi_hash.as_str())),
        ("interface_hash", Some(metadata.interface_hash.as_str())),
        ("typed_semantics_hash", Some(metadata.typed_semantics_hash.as_str())),
        ("verified_bundle_id", metadata.verified_artifact.verified_bundle_id.as_deref()),
        ("artifact_assurance", (metadata.verified_artifact.state == crate::VerifiedArtifactState::NotRequested).then_some("compiled")),
    ];
    for (field, expected) in checks {
        if manifest.get(field).and_then(serde_json::Value::as_str) != expected {
            return Err(CompileError::without_span(format!(
                "ProtocolBundle artifact '{}' builder manifest field '{}' does not match checked metadata",
                input.id, field
            )));
        }
    }
    let action_names = manifest
        .get("actions")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| CompileError::without_span("builder manifest requires action projections"))?
        .iter()
        .map(|action| {
            action
                .get("name")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| CompileError::without_span("builder action requires a name"))
        })
        .collect::<Result<Vec<_>>>()?;
    let role_contracts = builder_role_contracts(metadata, &action_names)?;
    let selection_profile = !role_contracts.is_empty();
    let (bundle_schema, report_schema) = builder_bundle_schemas(metadata, selection_profile);
    let expected_roles = selection_profile.then(|| serde_json::to_value(&role_contracts)).transpose()?;
    if manifest.get("exact_role_contracts") != expected_roles.as_ref() {
        return Err(CompileError::without_span("builder exact-role contracts differ from checked typed metadata"));
    }
    let structural_checks = [
        ("edition", serde_json::to_value(metadata.edition)),
        ("metadata_schema_version", serde_json::to_value(metadata.metadata_schema_version)),
        ("compatibility_profile", serde_json::to_value(&metadata.compatibility_profile)),
        ("molecule_schema_manifest", serde_json::to_value(&metadata.molecule_schema_manifest)),
        ("cell_data_codec_manifest", serde_json::to_value(&metadata.cell_data_codec_manifest)),
        ("transaction_view_handles", serde_json::to_value(&metadata.runtime.transaction_view_handles)),
        ("signing_message_domains", serde_json::to_value(&metadata.runtime.signing_message_domains)),
        (
            "protocol_bundle_contract",
            Ok(serde_json::json!({
                "schema": bundle_schema,
                "report_schema": report_schema,
                "artifact_binding_schema": PROTOCOL_BUNDLE_ARTIFACT_BINDING_SCHEMA,
                "closed_role_schema": PROTOCOL_CLOSED_ROLE_SCHEMA,
                "bounded_output_plan_evidence_schema": PROTOCOL_BUNDLE_BOUNDED_OUTPUT_PLAN_EVIDENCE_SCHEMA,
                "deployment_line_admission_evidence_schema": crate::deployment_line_handle::DEPLOYMENT_LINE_ADMISSION_EVIDENCE_SCHEMA,
                "deployment_line_admission_transition_schema": crate::deployment_line_handle::DEPLOYMENT_LINE_ADMISSION_TRANSITION_SCHEMA,
                "requires_deployment_line_admission": metadata.target_profile.name == "ckb-type-hash",
                "exact_handle_receipt_schema": crate::script_handle::EXACT_SCRIPT_HANDLE_RECEIPT_SCHEMA,
                "exact_handle_value_schema": crate::script_handle::EXACT_SCRIPT_HANDLE_VALUE_SCHEMA,
                "exact_handle_encoding": crate::script_handle::EXACT_SCRIPT_HANDLE_ENCODING,
                "exact_handle_hash_algorithm": "ckb-blake2b-256",
                "exact_handle_hash_personalization": "ckb-default-hash",
                "runtime_adapter": "cellscript-ckb-adapter",
                "states": [
                    "MaterializedProtocolBundleTx",
                    "LiveResolvedProtocolBundleTx",
                    "LiveDependenciesResolvedProtocolBundleTx",
                    "ReadyToSignProtocolBundleTx",
                    "SignedProtocolBundleTx",
                    "SignedDryRunProtocolBundleTx",
                    "TxPoolAcceptedProtocolBundleTx",
                    "SubmittedProtocolBundleTx",
                    "ConfirmedProtocolBundleTx"
                ],
                "private_keys": "never-in-bundle-or-evidence"
            })),
        ),
    ];
    let transcripts = &metadata.runtime.signing_transcripts;
    let expected = (!transcripts.is_empty()).then(|| serde_json::to_value(transcripts)).transpose()?;
    if manifest.get("signing_transcripts") != expected.as_ref() {
        return Err(CompileError::without_span("builder signing transcripts differ from checked typed metadata"));
    }
    let policy = metadata.runtime.policy_artifact.as_ref().map(serde_json::to_value).transpose()?;
    if manifest.get("policy_artifact") != policy.as_ref() {
        return Err(CompileError::without_span("builder policy dispatch differs from checked typed metadata"));
    }
    for (field, expected) in structural_checks {
        let expected = expected.map_err(|error| {
            CompileError::without_span(format!("failed to project metadata field '{field}' for builder validation: {error}"))
        })?;
        if manifest.get(field) != Some(&expected) {
            return Err(CompileError::without_span(format!(
                "ProtocolBundle artifact '{}' builder manifest field '{}' does not match checked metadata",
                input.id, field
            )));
        }
    }
    if manifest.pointer("/runtime_contract/runtime_access_provenance").and_then(serde_json::Value::as_str)
        != Some(metadata.runtime.ckb_runtime_access_provenance_contract.as_str())
    {
        return Err(CompileError::without_span(format!(
            "ProtocolBundle artifact '{}' builder runtime-access provenance does not match checked metadata",
            input.id
        )));
    }
    if input.entry.kind == ProtocolEntryKind::Action {
        let action = metadata.actions.iter().find(|action| action.name == input.entry.name).ok_or_else(|| {
            CompileError::without_span(format!("ProtocolBundle artifact '{}' selected action disappeared from metadata", input.id))
        })?;
        let projected = manifest
            .get("actions")
            .and_then(serde_json::Value::as_array)
            .and_then(|actions| {
                actions.iter().find(|candidate| candidate.get("name").and_then(serde_json::Value::as_str) == Some(&input.entry.name))
            })
            .ok_or_else(|| {
                CompileError::without_span(format!(
                    "ProtocolBundle artifact '{}' builder manifest does not expose selected action '{}'",
                    input.id, input.entry.name
                ))
            })?;
        if let Some(policy) = &metadata.runtime.policy_artifact {
            let tag = policy.declaration.action(&input.entry.name).map(|action| u64::from(action.tag));
            if tag.is_none()
                || projected.get("policy_tag").and_then(serde_json::Value::as_u64) != tag
                || projected.get("policy_witness_required").and_then(serde_json::Value::as_bool) != Some(true)
            {
                return Err(CompileError::without_span("builder policy action tag differs from the checked declaration"));
            }
        }
        let action_checks = [
            ("params", serde_json::to_value(&action.params)),
            ("created_outputs", serde_json::to_value(action.create_set.len())),
            ("mutated_outputs", serde_json::to_value(action.mutate_set.len())),
            ("runtime_input_requirements", serde_json::to_value(action.transaction_runtime_input_requirements.len())),
            ("runtime_accesses", serde_json::to_value(&action.ckb_runtime_accesses)),
        ];
        for (field, expected) in action_checks {
            let expected = expected.map_err(|error| {
                CompileError::without_span(format!("failed to project action field '{field}' for builder validation: {error}"))
            })?;
            if projected.get(field) != Some(&expected) {
                return Err(CompileError::without_span(format!(
                    "ProtocolBundle artifact '{}' builder action '{}' field '{}' does not match checked metadata",
                    input.id, input.entry.name, field
                )));
            }
        }
    }
    if input.entry.kind == ProtocolEntryKind::Lock && manifest.get("locks") != Some(&serde_json::to_value(&metadata.locks)?) {
        return Err(CompileError::without_span("generated Lock builder manifest differs from the checked Lock ABI"));
    }
    canonical_hash("cellscript-generated-action-builder-v1", &manifest)
        .map_err(|error| CompileError::without_span(format!("failed to hash builder manifest for '{}': {error}", input.id)))
}

fn validate_entry(input: &ProtocolArtifactInput, metadata: &CompileMetadata) -> Result<()> {
    let exists = match input.entry.kind {
        ProtocolEntryKind::Action => metadata.actions.iter().any(|entry| entry.name == input.entry.name),
        ProtocolEntryKind::Lock => metadata.locks.iter().any(|entry| entry.name == input.entry.name),
        ProtocolEntryKind::Function => metadata.functions.iter().any(|entry| entry.name == input.entry.name),
    };
    if !exists {
        return Err(CompileError::without_span(format!(
            "ProtocolBundle artifact '{}' metadata does not expose {:?} entry '{}'",
            input.id, input.entry.kind, input.entry.name
        )));
    }
    let contract = &metadata.typed_semantics.foundation.entry_contract;
    if contract.script_role == "lock-and-type" {
        if contract.trigger != "lock-or-type-group"
            || input.entry.kind != ProtocolEntryKind::Action
            || contract.exact_entry != format!("action:{}", input.entry.name)
            || !matches!(input.script_role, ProtocolScriptRole::Lock | ProtocolScriptRole::Type)
        {
            return Err(CompileError::without_span("lock-and-type requires its exact action and one concrete Lock or Type role"));
        }
        return Ok(());
    }
    let compatible = matches!(
        (input.script_role, input.entry.kind),
        (ProtocolScriptRole::Lock, ProtocolEntryKind::Lock)
            | (ProtocolScriptRole::Type, ProtocolEntryKind::Action)
            | (ProtocolScriptRole::SpawnedVerifier, _)
    );
    if !compatible {
        return Err(CompileError::without_span(format!(
            "ProtocolBundle artifact '{}' Script role {:?} is incompatible with {:?} entry '{}'",
            input.id, input.script_role, input.entry.kind, input.entry.name
        )));
    }
    Ok(())
}

fn resolve_closed_roles(
    bindings: &[ProtocolClosedRoleBinding],
    artifacts: &[ProtocolArtifactIdentity],
    roles: &[ProtocolRoleBinding],
    witnesses: &[ProtocolWitnessClaim],
) -> Result<Vec<ResolvedProtocolClosedRoleBinding>> {
    let mut role_ids = BTreeSet::new();
    let mut resolved = Vec::with_capacity(bindings.len());
    for binding in bindings {
        if binding.schema != PROTOCOL_CLOSED_ROLE_SCHEMA {
            return Err(CompileError::without_span(format!(
                "unsupported ProtocolBundle closed role schema '{}'; expected '{}'",
                binding.schema, PROTOCOL_CLOSED_ROLE_SCHEMA
            )));
        }
        validate_name(&binding.role_id, "closed role id")?;
        validate_name(&binding.schema_identity.type_name, "closed role schema type_name")?;
        canonical_raw_hash32(&binding.schema_identity.schema_hash, "closed role schema_hash")?;
        if !role_ids.insert(binding.role_id.clone()) {
            return Err(CompileError::without_span(format!("duplicate ProtocolBundle closed role id '{}'", binding.role_id)));
        }
        if binding.consumers.is_empty() {
            return Err(CompileError::without_span(format!(
                "ProtocolBundle closed role '{}' requires at least one consumer",
                binding.role_id
            )));
        }
        bounded_count(&format!("closed role '{}' consumers", binding.role_id), binding.consumers.len(), MAX_ARTIFACTS - 1)?;

        let (provider, source) =
            resolve_closed_role_participant(&binding.provider, binding.kind, artifacts, roles, witnesses, &binding.role_id)?;
        let mut consumers = Vec::with_capacity(binding.consumers.len());
        let mut participant_artifacts = BTreeSet::new();
        participant_artifacts.insert(binding.provider.artifact.as_str());
        for consumer_ref in &binding.consumers {
            if !participant_artifacts.insert(consumer_ref.artifact.as_str()) {
                return Err(CompileError::without_span(format!(
                    "ProtocolBundle closed role '{}' repeats participant artifact '{}'",
                    binding.role_id, consumer_ref.artifact
                )));
            }
            let (consumer, _) =
                resolve_closed_role_participant(consumer_ref, binding.kind, artifacts, roles, witnesses, &binding.role_id)?;
            consumers.push(consumer);
        }
        consumers.sort_by(|left, right| {
            (left.artifact.as_str(), left.claim.as_str()).cmp(&(right.artifact.as_str(), right.claim.as_str()))
        });
        resolved.push(ResolvedProtocolClosedRoleBinding {
            schema: binding.schema.clone(),
            role_id: binding.role_id.clone(),
            locality: ProtocolRoleLocality::ClosedForeign,
            kind: binding.kind,
            schema_identity: binding.schema_identity.clone(),
            source,
            provider,
            consumers,
            correspondence: binding.correspondence,
        });
    }
    resolved.sort_by(|left, right| left.role_id.cmp(&right.role_id));
    Ok(resolved)
}

fn resolve_closed_role_participant(
    reference: &ProtocolPhysicalRoleRef,
    kind: ProtocolClosedRoleKind,
    artifacts: &[ProtocolArtifactIdentity],
    roles: &[ProtocolRoleBinding],
    witnesses: &[ProtocolWitnessClaim],
    role_id: &str,
) -> Result<(ProtocolClosedRoleParticipant, ProtocolClosedRoleSource)> {
    validate_name(&reference.artifact, "closed role participant artifact")?;
    validate_name(&reference.claim, "closed role participant claim")?;
    let artifact = artifacts.iter().find(|artifact| artifact.id == reference.artifact).ok_or_else(|| {
        CompileError::without_span(format!(
            "ProtocolBundle closed role '{role_id}' references unknown artifact '{}'",
            reference.artifact
        ))
    })?;
    let source = match kind {
        ProtocolClosedRoleKind::Cell => {
            let matches =
                roles.iter().filter(|claim| claim.artifact == reference.artifact && claim.name == reference.claim).collect::<Vec<_>>();
            if matches.len() != 1 {
                return Err(CompileError::without_span(format!(
                    "ProtocolBundle closed role '{role_id}' requires exactly one cell claim '{}:{}'",
                    reference.artifact, reference.claim
                )));
            }
            ProtocolClosedRoleSource::Cell { location: matches[0].location, index: matches[0].index }
        }
        ProtocolClosedRoleKind::Witness => {
            let matches = witnesses
                .iter()
                .filter(|claim| claim.artifact == reference.artifact && claim.name == reference.claim)
                .collect::<Vec<_>>();
            if matches.len() != 1 {
                return Err(CompileError::without_span(format!(
                    "ProtocolBundle closed role '{role_id}' requires exactly one witness claim '{}:{}'",
                    reference.artifact, reference.claim
                )));
            }
            ProtocolClosedRoleSource::Witness { index: matches[0].index, field: matches[0].field }
        }
    };
    Ok((
        ProtocolClosedRoleParticipant {
            artifact: artifact.id.clone(),
            package_coordinate: artifact.package_coordinate.clone(),
            entry: artifact.entry.clone(),
            script_role: artifact.script_role,
            claim: reference.claim.clone(),
            interface_hash: artifact.interface_hash.clone(),
            artifact_hash: artifact.artifact_hash.clone(),
            deployment: artifact.deployment.clone(),
            exact_handle: artifact
                .exact_handle
                .clone()
                .ok_or_else(|| CompileError::without_span("closed role requires an independently verified exact handle"))?,
            exact_handle_hash: artifact
                .exact_handle_hash
                .clone()
                .ok_or_else(|| CompileError::without_span("closed role requires an independently verified handle hash"))?,
        },
        source,
    ))
}

/// The deterministic composition conflicts of a resolved bundle, exactly as
/// `cellc protocol bundle check` reports them.
///
/// A report's status and conflicts are not covered by its digest, so a runtime
/// adapter re-runs these checks on the bundle it received before it
/// materializes anything. Artifact admission and builder validation are not
/// repeated here: they need the artifacts themselves.
pub fn protocol_bundle_conflicts(bundle: &ResolvedProtocolBundle) -> Result<Vec<ProtocolBundleConflict>> {
    let mut bundle = bundle.clone();
    canonicalize_bundle(&mut bundle);
    detect_conflicts(&bundle)
}

/// The digest a report carries. Only a passed report carries the digest that
/// admits its bundle. A failed one carries, under another domain, a digest of
/// the bundle and of the conflicts that failed it, so it can never be taken
/// for the admission of the same bundle with its conflicts removed.
fn report_bundle_hash(bundle: &ResolvedProtocolBundle, conflicts: &[ProtocolBundleConflict]) -> Result<String> {
    let value = serde_json::to_value(bundle)
        .map_err(|error| CompileError::without_span(format!("failed to canonicalize ProtocolBundle for hashing: {error}")))?;
    let (domain, value) = if conflicts.is_empty() {
        (bundle.schema.clone(), value)
    } else {
        (format!("{}#failed", bundle.schema), serde_json::json!({ "bundle": value, "conflicts": conflicts }))
    };
    canonical_hash(&domain, &value).map_err(|error| CompileError::without_span(format!("failed to hash ProtocolBundle: {error}")))
}

fn canonicalize_bundle(bundle: &mut ResolvedProtocolBundle) {
    bundle.deployment_lines.sort_by(|left, right| left.artifact.cmp(&right.artifact));
    bundle.roles.sort_by(|left, right| {
        (left.location, left.index, left.artifact.as_str(), left.name.as_str()).cmp(&(
            right.location,
            right.index,
            right.artifact.as_str(),
            right.name.as_str(),
        ))
    });
    for role in &mut bundle.closed_roles {
        role.consumers.sort_by(|left, right| {
            (left.artifact.as_str(), left.claim.as_str()).cmp(&(right.artifact.as_str(), right.claim.as_str()))
        });
    }
    bundle.closed_roles.sort_by(|left, right| left.role_id.cmp(&right.role_id));
    bundle.witnesses.sort_by(|left, right| {
        (left.index, left.field, left.artifact.as_str(), left.name.as_str()).cmp(&(
            right.index,
            right.field,
            right.artifact.as_str(),
            right.name.as_str(),
        ))
    });
    bundle.cell_deps.sort_by(|left, right| {
        (left.index, left.artifact.as_str(), left.name.as_str()).cmp(&(right.index, right.artifact.as_str(), right.name.as_str()))
    });
    bundle.header_deps.sort_by(|left, right| {
        (left.index, left.artifact.as_str(), left.name.as_str()).cmp(&(right.index, right.artifact.as_str(), right.name.as_str()))
    });
    bundle.policies.sort_by(|left, right| {
        (left.kind, left.artifact.as_str(), left.policy_hash.as_str()).cmp(&(
            right.kind,
            right.artifact.as_str(),
            right.policy_hash.as_str(),
        ))
    });
}

fn detect_conflicts(bundle: &ResolvedProtocolBundle) -> Result<Vec<ProtocolBundleConflict>> {
    let artifact_ids = bundle.artifacts.iter().map(|artifact| artifact.id.as_str()).collect::<BTreeSet<_>>();
    validate_claim_references(bundle, &artifact_ids)?;
    let mut conflicts = Vec::new();
    detect_artifact_conflicts(bundle, &mut conflicts);
    detect_role_conflicts(bundle, &mut conflicts)?;
    detect_closed_role_conflicts(bundle, &mut conflicts);
    detect_witness_conflicts(bundle, &mut conflicts)?;
    detect_cell_dep_conflicts(bundle, &mut conflicts)?;
    detect_header_dep_conflicts(bundle, &mut conflicts)?;
    detect_policy_conflicts(bundle, &mut conflicts)?;
    conflicts.sort();
    conflicts.dedup();
    Ok(conflicts)
}

fn validate_claim_references(bundle: &ResolvedProtocolBundle, artifact_ids: &BTreeSet<&str>) -> Result<()> {
    let mut names = BTreeSet::new();
    for (kind, artifact, name) in bundle
        .roles
        .iter()
        .map(|claim| ("role", claim.artifact.as_str(), claim.name.as_str()))
        .chain(bundle.witnesses.iter().map(|claim| ("witness", claim.artifact.as_str(), claim.name.as_str())))
        .chain(bundle.cell_deps.iter().map(|claim| ("cell_dep", claim.artifact.as_str(), claim.name.as_str())))
        .chain(bundle.header_deps.iter().map(|claim| ("header_dep", claim.artifact.as_str(), claim.name.as_str())))
    {
        if !artifact_ids.contains(artifact) {
            return Err(CompileError::without_span(format!(
                "ProtocolBundle {kind} claim '{name}' references unknown artifact '{artifact}'"
            )));
        }
        validate_name(name, &format!("{kind} claim name"))?;
        if !names.insert((kind, artifact, name)) {
            return Err(CompileError::without_span(format!("duplicate ProtocolBundle {kind} claim '{artifact}:{name}'")));
        }
    }
    for claim in &bundle.policies {
        if !artifact_ids.contains(claim.artifact.as_str()) {
            return Err(CompileError::without_span(format!(
                "ProtocolBundle policy claim references unknown artifact '{}'",
                claim.artifact
            )));
        }
    }
    Ok(())
}

fn detect_closed_role_conflicts(bundle: &ResolvedProtocolBundle, conflicts: &mut Vec<ProtocolBundleConflict>) {
    for binding in &bundle.closed_roles {
        let mut participants = Vec::with_capacity(binding.consumers.len() + 1);
        participants.push((&binding.provider, true));
        participants.extend(binding.consumers.iter().map(|consumer| (consumer, false)));
        let artifacts = participants.iter().map(|(participant, _)| participant.artifact.clone()).collect::<Vec<_>>();

        for (participant, is_provider) in participants {
            let Some(artifact) = bundle.artifacts.iter().find(|artifact| artifact.id == participant.artifact) else {
                continue;
            };
            if !artifact.schema_contracts.contains(&binding.schema_identity) {
                push_conflict(
                    conflicts,
                    "PB213",
                    "closed-role-type",
                    format!("closed_role:{}.schema", binding.role_id),
                    vec![participant.artifact.clone()],
                    format!(
                        "participant metadata does not expose Molecule type '{}' with schema hash '{}'",
                        binding.schema_identity.type_name, binding.schema_identity.schema_hash
                    ),
                );
            }
            if !is_provider && participant.deployment.script == binding.provider.deployment.script {
                push_conflict(
                    conflicts,
                    "PB213",
                    "closed-role-identity",
                    format!("closed_role:{}.participant", binding.role_id),
                    vec![binding.provider.artifact.clone(), participant.artifact.clone()],
                    "closed-foreign participants resolve to the same deployed Script identity",
                );
            }

            match binding.kind {
                ProtocolClosedRoleKind::Cell => {
                    let Some(claim) =
                        bundle.roles.iter().find(|claim| claim.artifact == participant.artifact && claim.name == participant.claim)
                    else {
                        continue;
                    };
                    let source = ProtocolClosedRoleSource::Cell { location: claim.location, index: claim.index };
                    if source != binding.source {
                        push_conflict(
                            conflicts,
                            "PB213",
                            "closed-role-correspondence",
                            format!("closed_role:{}.source", binding.role_id),
                            artifacts.clone(),
                            "provider and consumers do not reference the identical Cell slot",
                        );
                    }
                    let ownership_ok = if is_provider {
                        claim.ownership == ProtocolRoleOwnership::Exclusive
                    } else {
                        claim.ownership == ProtocolRoleOwnership::SharedRead
                    };
                    if !ownership_ok {
                        push_conflict(
                            conflicts,
                            "PB213",
                            "closed-role-ownership",
                            format!("closed_role:{}.ownership", binding.role_id),
                            vec![participant.artifact.clone()],
                            if is_provider {
                                "closed Cell-role provider must hold the exclusive physical claim"
                            } else {
                                "closed Cell-role consumer must hold a shared-read physical claim"
                            },
                        );
                    }
                    if claim.resource_identity.as_deref() != Some(binding.schema_identity.type_name.as_str()) {
                        push_conflict(
                            conflicts,
                            "PB213",
                            "closed-role-type",
                            format!("closed_role:{}.resource", binding.role_id),
                            vec![participant.artifact.clone()],
                            "physical Cell claim resource_identity does not match the closed-role type name",
                        );
                    }
                }
                ProtocolClosedRoleKind::Witness => {
                    let Some(claim) = bundle
                        .witnesses
                        .iter()
                        .find(|claim| claim.artifact == participant.artifact && claim.name == participant.claim)
                    else {
                        continue;
                    };
                    let source = ProtocolClosedRoleSource::Witness { index: claim.index, field: claim.field };
                    if source != binding.source {
                        push_conflict(
                            conflicts,
                            "PB213",
                            "closed-role-correspondence",
                            format!("closed_role:{}.source", binding.role_id),
                            artifacts.clone(),
                            "provider and consumers do not reference the identical WitnessArgs field",
                        );
                    }
                    let ownership_ok = if is_provider {
                        claim.ownership == ProtocolWitnessOwnership::ExclusiveWrite
                    } else {
                        claim.ownership == ProtocolWitnessOwnership::SharedRead
                    };
                    if !ownership_ok {
                        push_conflict(
                            conflicts,
                            "PB213",
                            "closed-role-ownership",
                            format!("closed_role:{}.ownership", binding.role_id),
                            vec![participant.artifact.clone()],
                            if is_provider {
                                "closed witness-role provider must hold the exclusive-write physical claim"
                            } else {
                                "closed witness-role consumer must hold a shared-read physical claim"
                            },
                        );
                    }
                    if claim.abi != binding.schema_identity.type_name {
                        push_conflict(
                            conflicts,
                            "PB213",
                            "closed-role-type",
                            format!("closed_role:{}.abi", binding.role_id),
                            vec![participant.artifact.clone()],
                            "physical witness claim ABI does not match the closed-role type name",
                        );
                    }
                }
            }
        }
    }
}

// Full deployment profiles remain bound to each exact handle. When two
// different CKB profiles meet, reconstruct both canonical ELF profiles first.
// Only their selectors and permitted deployment hash types are local to each
// script. Every remaining execution field, including future fields, must agree.
fn execution_profile(artifact: &ProtocolArtifactIdentity) -> Option<serde_json::Value> {
    let profile = crate::TargetProfile::from_name(&artifact.target_profile).ok()?;
    let mut metadata = profile.metadata(crate::ArtifactFormat::RiscvElf);
    if metadata.name != artifact.target_profile
        || artifact.deployment.script.hash_type != profile.deployment_hash_type()
        || canonical_hash("cellscript-target-profile", &metadata).ok()? != artifact.target_profile_hash
    {
        return None;
    }
    metadata.name.clear();
    metadata.deployment_hash_types.clear();
    serde_json::to_value(metadata).ok()
}

fn compatible_profiles(left: &ProtocolArtifactIdentity, right: &ProtocolArtifactIdentity) -> bool {
    if left.target_profile == right.target_profile {
        return left.target_profile_hash == right.target_profile_hash;
    }
    matches!((execution_profile(left), execution_profile(right)), (Some(a), Some(b)) if a == b)
}

fn detect_artifact_conflicts(bundle: &ResolvedProtocolBundle, conflicts: &mut Vec<ProtocolBundleConflict>) {
    let Some(first) = bundle.artifacts.first() else { return };
    for artifact in &bundle.artifacts {
        if artifact.deployment.network != bundle.network {
            push_conflict(
                conflicts,
                "PB208",
                "network-deployment",
                format!("artifact:{}", artifact.id),
                vec![artifact.id.clone()],
                "artifact deployment network differs from the ProtocolBundle network",
            );
        }
        if !compatible_profiles(first, artifact) {
            push_conflict(
                conflicts,
                "PB209",
                "profile-version",
                "target-profile".to_string(),
                vec![first.id.clone(), artifact.id.clone()],
                "artifacts have incompatible target/VM/ABI profiles",
            );
        }
    }
}

fn detect_role_conflicts(bundle: &ResolvedProtocolBundle, conflicts: &mut Vec<ProtocolBundleConflict>) -> Result<()> {
    let mut groups: BTreeMap<(ProtocolCellLocation, u32), Vec<&ProtocolRoleBinding>> = BTreeMap::new();
    for claim in &bundle.roles {
        let cells = match claim.location {
            ProtocolCellLocation::Input => &bundle.transaction.inputs,
            ProtocolCellLocation::Output => &bundle.transaction.outputs,
        };
        let key = format!("{:?}[{}]", claim.location, claim.index).to_ascii_lowercase();
        let Some(cell) = cells.get(claim.index as usize) else {
            push_conflict(
                conflicts,
                "PB211",
                "skeleton-binding",
                key,
                vec![claim.artifact.clone()],
                "role index is outside the transaction skeleton",
            );
            continue;
        };
        if let Some(expected) = &claim.expected_lock {
            validate_script(expected, "role expected_lock")?;
            if expected != &cell.lock {
                push_conflict(
                    conflicts,
                    "PB204",
                    "script-identity",
                    format!("{key}.lock"),
                    vec![claim.artifact.clone()],
                    "role lock identity differs from the transaction skeleton",
                );
            }
        }
        if let Some(expected) = &claim.expected_type {
            validate_script(expected, "role expected_type")?;
            if cell.r#type.as_ref() != Some(expected) {
                push_conflict(
                    conflicts,
                    "PB204",
                    "script-identity",
                    format!("{key}.type"),
                    vec![claim.artifact.clone()],
                    "role type identity differs from the transaction skeleton",
                );
            }
        }
        if let Some(commitment) = &claim.cell_commitment {
            canonical_hash32(commitment, "role cell_commitment")?;
            if commitment != &cell.cell_commitment {
                push_conflict(
                    conflicts,
                    "PB201",
                    "output-placement",
                    key.clone(),
                    vec![claim.artifact.clone()],
                    "role cell commitment differs from the transaction skeleton",
                );
            }
        }
        if let Some(exact) = claim.exact_capacity
            && exact != cell.capacity
        {
            push_conflict(
                conflicts,
                "PB206",
                "capacity",
                key.clone(),
                vec![claim.artifact.clone()],
                format!("role requires exact capacity {exact}, skeleton contains {}", cell.capacity),
            );
        }
        if let Some(minimum) = claim.minimum_capacity
            && cell.capacity < minimum
        {
            push_conflict(
                conflicts,
                "PB206",
                "capacity",
                key.clone(),
                vec![claim.artifact.clone()],
                format!("role requires minimum capacity {minimum}, skeleton contains {}", cell.capacity),
            );
        }
        groups.entry((claim.location, claim.index)).or_default().push(claim);
    }

    for ((location, index), claims) in groups {
        let artifacts = claim_artifacts(claims.iter().map(|claim| claim.artifact.as_str()));
        if claims.iter().filter(|claim| claim.ownership == ProtocolRoleOwnership::Exclusive).count() > 1 {
            push_conflict(
                conflicts,
                "PB200",
                "input-ownership",
                format!("{:?}[{index}]", location).to_ascii_lowercase(),
                artifacts.clone(),
                "an exclusive cell role is also claimed by another artifact",
            );
        }
        detect_distinct_claim_values(
            conflicts,
            "PB204",
            "script-identity",
            format!("{:?}[{index}].lock", location).to_ascii_lowercase(),
            &claims,
            |claim| claim.expected_lock.as_ref(),
        );
        detect_distinct_claim_values(
            conflicts,
            "PB204",
            "script-identity",
            format!("{:?}[{index}].type", location).to_ascii_lowercase(),
            &claims,
            |claim| claim.expected_type.as_ref(),
        );
        detect_distinct_claim_values(
            conflicts,
            "PB205",
            "resource-identity",
            format!("{:?}[{index}].resource", location).to_ascii_lowercase(),
            &claims,
            |claim| claim.resource_identity.as_ref(),
        );
        detect_distinct_claim_values(
            conflicts,
            "PB201",
            "output-placement",
            format!("{:?}[{index}].cell", location).to_ascii_lowercase(),
            &claims,
            |claim| claim.cell_commitment.as_ref(),
        );
    }
    Ok(())
}

fn detect_witness_conflicts(bundle: &ResolvedProtocolBundle, conflicts: &mut Vec<ProtocolBundleConflict>) -> Result<()> {
    let mut groups: BTreeMap<(u32, ProtocolWitnessField), Vec<&ProtocolWitnessClaim>> = BTreeMap::new();
    for claim in &bundle.witnesses {
        validate_name(&claim.abi, "witness ABI")?;
        let key = format!("witness[{}].{:?}", claim.index, claim.field).to_ascii_lowercase();
        let Some(witness) = bundle.transaction.witnesses.get(claim.index as usize) else {
            push_conflict(
                conflicts,
                "PB211",
                "skeleton-binding",
                key,
                vec![claim.artifact.clone()],
                "witness index is outside the transaction skeleton",
            );
            continue;
        };
        let actual = match (witness, claim.field) {
            (ProtocolWitnessSlot::Raw { raw }, ProtocolWitnessField::Raw) => {
                if claim.abi != raw.schema_hash || claim.value_commitment.as_ref() != Some(&raw.commitment) {
                    return Err(CompileError::without_span(format!(
                        "raw witness {} requires matching schema and byte commitments",
                        claim.index
                    )));
                }
                let domain = claim.signing_domain.as_deref().unwrap_or_default();
                validate_name(domain, "raw witness signing domain")?;
                if domain.trim().is_empty() {
                    return Err(CompileError::without_span("empty raw witness signing domain"));
                }
                Some(&raw.commitment)
            }
            (ProtocolWitnessSlot::WitnessArgs(args), ProtocolWitnessField::Lock) => {
                validate_witness_materialization(claim.index as usize, "lock", args.lock.as_deref(), args.lock_bytes.as_deref())?;
                args.lock.as_ref()
            }
            (ProtocolWitnessSlot::WitnessArgs(args), ProtocolWitnessField::InputType) => {
                validate_witness_materialization(
                    claim.index as usize,
                    "input_type",
                    args.input_type.as_deref(),
                    args.input_type_bytes.as_deref(),
                )?;
                args.input_type.as_ref()
            }
            (ProtocolWitnessSlot::WitnessArgs(args), ProtocolWitnessField::OutputType) => {
                validate_witness_materialization(
                    claim.index as usize,
                    "output_type",
                    args.output_type.as_deref(),
                    args.output_type_bytes.as_deref(),
                )?;
                args.output_type.as_ref()
            }
            _ => return Err(CompileError::without_span(format!("witness {} mixes raw and WitnessArgs claims", claim.index))),
        };
        if let Some(commitment) = &claim.value_commitment {
            canonical_hash32(commitment, "witness value_commitment")?;
            if actual != Some(commitment) {
                push_conflict(
                    conflicts,
                    "PB202",
                    "witness-abi",
                    key.clone(),
                    vec![claim.artifact.clone()],
                    "witness field commitment differs from the transaction skeleton",
                );
            }
        }
        groups.entry((claim.index, claim.field)).or_default().push(claim);
    }
    for (index, slot) in bundle.transaction.witnesses.iter().enumerate() {
        if matches!(slot, ProtocolWitnessSlot::Raw { .. }) {
            let writers = groups
                .get(&(index as u32, ProtocolWitnessField::Raw))
                .into_iter()
                .flatten()
                .filter(|claim| claim.ownership == ProtocolWitnessOwnership::ExclusiveWrite)
                .count();
            if writers != 1 {
                return Err(CompileError::without_span(format!("raw witness {index} requires exactly one whole-slot writer")));
            }
        }
    }
    for ((index, field), claims) in groups {
        let artifacts = claim_artifacts(claims.iter().map(|claim| claim.artifact.as_str()));
        if artifacts.len() > 1 && claims.iter().filter(|claim| claim.ownership == ProtocolWitnessOwnership::ExclusiveWrite).count() > 1
        {
            push_conflict(
                conflicts,
                "PB202",
                "witness-abi",
                format!("witness[{index}].{:?}", field).to_ascii_lowercase(),
                artifacts.clone(),
                "multiple artifacts claim exclusive write ownership of one WitnessArgs field",
            );
        }
        detect_distinct_claim_values(
            conflicts,
            "PB202",
            "witness-abi",
            format!("witness[{index}].{:?}.abi", field).to_ascii_lowercase(),
            &claims,
            |claim| Some(&claim.abi),
        );
        detect_distinct_claim_values(
            conflicts,
            "PB202",
            "witness-abi",
            format!("witness[{index}].{:?}.value", field).to_ascii_lowercase(),
            &claims,
            |claim| claim.value_commitment.as_ref(),
        );
        detect_distinct_claim_values(
            conflicts,
            "PB210",
            "signature-policy",
            format!("witness[{index}].{:?}.signing-domain", field).to_ascii_lowercase(),
            &claims,
            |claim| claim.signing_domain.as_ref(),
        );
    }
    Ok(())
}

fn detect_cell_dep_conflicts(bundle: &ResolvedProtocolBundle, conflicts: &mut Vec<ProtocolBundleConflict>) -> Result<()> {
    let mut names: BTreeMap<&str, Vec<&ProtocolCellDepClaim>> = BTreeMap::new();
    for claim in &bundle.cell_deps {
        validate_cell_dep(&claim.cell_dep, "CellDep claim")?;
        let key = format!("cell_deps[{}]", claim.index);
        match bundle.transaction.cell_deps.get(claim.index as usize) {
            Some(actual) if actual == &claim.cell_dep => {}
            Some(_) => push_conflict(
                conflicts,
                "PB203",
                "celldep-ordering",
                key,
                vec![claim.artifact.clone()],
                "CellDep claim differs from the exact dependency at this position",
            ),
            None => push_conflict(
                conflicts,
                "PB211",
                "skeleton-binding",
                key,
                vec![claim.artifact.clone()],
                "CellDep index is outside the transaction skeleton",
            ),
        }
        names.entry(&claim.name).or_default().push(claim);
    }
    for (name, claims) in names {
        let indexes = claims.iter().map(|claim| claim.index).collect::<BTreeSet<_>>();
        if indexes.len() > 1 {
            push_conflict(
                conflicts,
                "PB203",
                "celldep-ordering",
                format!("cell_dep:{name}"),
                claim_artifacts(claims.iter().map(|claim| claim.artifact.as_str())),
                "the same logical CellDep name is assigned to different positions",
            );
        }
    }
    Ok(())
}

fn detect_header_dep_conflicts(bundle: &ResolvedProtocolBundle, conflicts: &mut Vec<ProtocolBundleConflict>) -> Result<()> {
    let mut names: BTreeMap<&str, Vec<&ProtocolHeaderDepClaim>> = BTreeMap::new();
    for claim in &bundle.header_deps {
        canonical_hash32(&claim.header_hash, "HeaderDep claim")?;
        let key = format!("header_deps[{}]", claim.index);
        match bundle.transaction.header_deps.get(claim.index as usize) {
            Some(actual) if actual == &claim.header_hash => {}
            Some(_) => push_conflict(
                conflicts,
                "PB203",
                "celldep-ordering",
                key,
                vec![claim.artifact.clone()],
                "HeaderDep claim differs from the exact header at this position",
            ),
            None => push_conflict(
                conflicts,
                "PB211",
                "skeleton-binding",
                key,
                vec![claim.artifact.clone()],
                "HeaderDep index is outside the transaction skeleton",
            ),
        }
        names.entry(&claim.name).or_default().push(claim);
    }
    for (name, claims) in names {
        let indexes = claims.iter().map(|claim| claim.index).collect::<BTreeSet<_>>();
        if indexes.len() > 1 {
            push_conflict(
                conflicts,
                "PB203",
                "celldep-ordering",
                format!("header_dep:{name}"),
                claim_artifacts(claims.iter().map(|claim| claim.artifact.as_str())),
                "the same logical HeaderDep name is assigned to different positions",
            );
        }
    }
    Ok(())
}

fn detect_policy_conflicts(bundle: &ResolvedProtocolBundle, conflicts: &mut Vec<ProtocolBundleConflict>) -> Result<()> {
    let mut groups: BTreeMap<ProtocolPolicyKind, Vec<&ProtocolPolicyClaim>> = BTreeMap::new();
    for claim in &bundle.policies {
        canonical_hash32(&claim.policy_hash, "policy_hash")?;
        let expected = match claim.kind {
            ProtocolPolicyKind::Fee => &bundle.transaction.fee_policy_hash,
            ProtocolPolicyKind::Change => &bundle.transaction.change_policy_hash,
        };
        if &claim.policy_hash != expected {
            push_conflict(
                conflicts,
                "PB207",
                "fee-change",
                format!("{:?}-policy", claim.kind).to_ascii_lowercase(),
                vec![claim.artifact.clone()],
                "artifact policy differs from the transaction skeleton policy",
            );
        }
        groups.entry(claim.kind).or_default().push(claim);
    }
    for (kind, claims) in groups {
        let artifacts = claim_artifacts(claims.iter().map(|claim| claim.artifact.as_str()));
        if artifacts.len() > 1 && claims.iter().filter(|claim| claim.ownership == ProtocolPolicyOwnership::Exclusive).count() > 0 {
            push_conflict(
                conflicts,
                "PB207",
                "fee-change",
                format!("{:?}-policy", kind).to_ascii_lowercase(),
                artifacts.clone(),
                "an exclusive remainder policy is claimed by multiple artifacts",
            );
        }
        detect_distinct_claim_values(
            conflicts,
            "PB207",
            "fee-change",
            format!("{:?}-policy", kind).to_ascii_lowercase(),
            &claims,
            |claim| Some(&claim.policy_hash),
        );
    }
    Ok(())
}

fn detect_distinct_claim_values<'a, T, V, F>(
    conflicts: &mut Vec<ProtocolBundleConflict>,
    code: &str,
    class: &str,
    key: String,
    claims: &[&'a T],
    value: F,
) where
    V: Ord + ?Sized + 'a,
    F: Fn(&'a T) -> Option<&'a V>,
    T: ClaimArtifact,
{
    let values = claims.iter().filter_map(|claim| value(*claim)).collect::<BTreeSet<_>>();
    if values.len() > 1 {
        push_conflict(
            conflicts,
            code,
            class,
            key,
            claim_artifacts(claims.iter().map(|claim| claim.artifact())),
            "artifacts declare incompatible values for the same transaction role",
        );
    }
}

trait ClaimArtifact {
    fn artifact(&self) -> &str;
}

impl ClaimArtifact for ProtocolRoleBinding {
    fn artifact(&self) -> &str {
        &self.artifact
    }
}

impl ClaimArtifact for ProtocolWitnessClaim {
    fn artifact(&self) -> &str {
        &self.artifact
    }
}

impl ClaimArtifact for ProtocolPolicyClaim {
    fn artifact(&self) -> &str {
        &self.artifact
    }
}

fn claim_artifacts<'a>(artifacts: impl Iterator<Item = &'a str>) -> Vec<String> {
    artifacts.map(str::to_string).collect::<BTreeSet<_>>().into_iter().collect()
}

fn push_conflict(
    conflicts: &mut Vec<ProtocolBundleConflict>,
    code: &str,
    class: &str,
    key: String,
    mut artifacts: Vec<String>,
    detail: impl Into<String>,
) {
    artifacts.sort();
    artifacts.dedup();
    conflicts.push(ProtocolBundleConflict { code: code.to_string(), class: class.to_string(), key, artifacts, detail: detail.into() });
}

/// CKB default hash of a canonical JSON value, exposed for bundle fixtures and
/// SDKs that need stable skeleton commitments.
pub fn protocol_json_commitment<T: Serialize>(value: &T) -> Result<String> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| CompileError::without_span(format!("failed to serialize ProtocolBundle commitment: {error}")))?;
    Ok(format!("0x{}", hex_encode(&ckb_blake2b256(&bytes))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(byte: &str) -> String {
        format!("0x{}", byte.repeat(64))
    }

    fn raw_hash(byte: &str) -> String {
        byte.repeat(64)
    }

    fn script(byte: &str) -> ProtocolScriptIdentity {
        ProtocolScriptIdentity { code_hash: hash(byte), hash_type: "type".to_string(), args: "0x".to_string() }
    }

    fn cell_dep(byte: &str, index: u32) -> ProtocolCellDep {
        ProtocolCellDep { out_point: ProtocolOutPoint { tx_hash: hash(byte), index }, dep_type: ProtocolDepType::Code }
    }

    fn network(chain_id: &str, byte: &str) -> ProtocolNetworkIdentity {
        ProtocolNetworkIdentity { chain_id: chain_id.to_string(), genesis_hash: hash(byte) }
    }

    #[test]
    fn lock_and_type_admission_uses_the_checked_entry_and_one_concrete_role() {
        use crate::artifact::{
            compile_artifact_metadata, ArtifactContext, ArtifactDeclaration, ArtifactDispatch, EntryCellBindings, EntryCoverage,
        };
        let compile = |context| {
            compile_artifact_metadata(
                "module shared; pub action verify() -> u64 { return 0; }",
                crate::CompileOptions { edition: crate::CURRENT_EDITION, ..Default::default() },
                ArtifactDeclaration {
                    name: "shared".into(),
                    entry: Some("verify".into()),
                    context,
                    bindings: EntryCellBindings::TransactionAbsolute,
                    coverage: EntryCoverage::ActionDefined,
                    layout: None,
                    dispatch: ArtifactDispatch::SingleEntry,
                    actions: vec![],
                    common_checks: vec![],
                },
            )
            .unwrap()
        };
        let metadata = compile(ArtifactContext::LockAndType {});
        let plain = compile(ArtifactContext::TypeGroup {});
        let mut input = ProtocolArtifactInput {
            id: "payment".into(),
            package_coordinate: "example/payment@1.0.0".into(),
            lock_node_id: "payment".into(),
            entry: ProtocolEntryIdentity { kind: ProtocolEntryKind::Action, name: "verify".into() },
            script_role: ProtocolScriptRole::Lock,
            deployment: artifact("payment", network("local", "a")).deployment,
            files: ProtocolArtifactFiles {
                artifact: "payment.elf".into(),
                metadata: "payment.json".into(),
                lowering_record: None,
                source_map: None,
                builder_manifest: None,
            },
            compiled_source: None,
        };
        assert!(validate_entry(&input, &plain).is_err());
        validate_entry(&input, &metadata).unwrap();
        input.script_role = ProtocolScriptRole::Type;
        validate_entry(&input, &metadata).unwrap();
        input.script_role = ProtocolScriptRole::SpawnedVerifier;
        assert!(validate_entry(&input, &metadata).is_err());
        input.script_role = ProtocolScriptRole::Lock;
        input.entry.kind = ProtocolEntryKind::Lock;
        assert!(validate_entry(&input, &metadata).is_err());
    }

    #[test]
    #[cfg(not(feature = "wasm"))]
    fn independent_admission_reuses_only_exact_checked_files() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let compiled = crate::compile(
            "module authorization; pub lock authorize(witness approved: bool) { approved }",
            crate::CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() },
        )
        .unwrap();
        let files = [
            ("lock.elf", compiled.artifact_bytes),
            ("lock.elf.meta.json", serde_json::to_vec(&compiled.metadata).unwrap()),
            ("lock.elf.lowering.json", serde_json::to_vec(&compiled.verified_lowering_record.unwrap()).unwrap()),
            ("lock.elf.sourcemap.json", serde_json::to_vec(&compiled.source_artifact_map.unwrap()).unwrap()),
        ];
        for (name, bytes) in &files {
            std::fs::write(base.join(name), bytes).unwrap();
            std::fs::write(base.join(format!("copy-{name}")), bytes).unwrap();
        }
        let artifact_hash = hex_encode(&compiled.artifact_hash);
        let mut input = ProtocolArtifactInput {
            id: "first".into(),
            package_coordinate: "example/authorization@1.0.0".into(),
            lock_node_id: "authorization@1.0.0|path:authorization|env=dev|features=default".into(),
            entry: ProtocolEntryIdentity { kind: ProtocolEntryKind::Lock, name: "authorize".into() },
            script_role: ProtocolScriptRole::Lock,
            files: ProtocolArtifactFiles {
                artifact: "lock.elf".into(),
                metadata: "lock.elf.meta.json".into(),
                lowering_record: Some("lock.elf.lowering.json".into()),
                source_map: Some("lock.elf.sourcemap.json".into()),
                builder_manifest: None,
            },
            compiled_source: None,
            deployment: ProtocolDeploymentIdentity {
                network: network("ckb-testnet", "0"),
                script: ProtocolScriptIdentity {
                    code_hash: format!("0x{artifact_hash}"),
                    hash_type: "data2".into(),
                    args: "0x".into(),
                },
                artifact_hash,
                code_cell_dep: cell_dep("1", 0),
            },
        };
        let mut checked = CheckedArtifactReports::new();
        let (first, report, _) = admit_artifact(&input, &base, Some(&mut checked)).unwrap();
        let (_, standalone, _) = admit_artifact(&input, &base, None).unwrap();
        assert_eq!(standalone, report);
        input.id = "second".into();
        input.deployment.script.args = "0x01".into();
        input.deployment.code_cell_dep = cell_dep("1", 1);
        input.files.artifact = "copy-lock.elf".into();
        input.files.metadata = "copy-lock.elf.meta.json".into();
        input.files.lowering_record = Some("copy-lock.elf.lowering.json".into());
        input.files.source_map = Some("copy-lock.elf.sourcemap.json".into());
        let (second, reused, _) = admit_artifact(&input, &base, Some(&mut checked)).unwrap();
        assert_eq!(checked.len(), 1);
        assert_eq!(report, reused);
        assert_ne!(first.exact_handle_hash, second.exact_handle_hash);

        let invalid_group = ProtocolArtifactInput {
            entry: ProtocolEntryIdentity { kind: ProtocolEntryKind::Lock, name: "another_lock".into() },
            ..input.clone()
        };
        assert!(admit_artifact(&invalid_group, &base, Some(&mut checked)).unwrap_err().message.contains("does not expose"));

        for (name, bytes) in &files {
            let path = base.join(format!("copy-{name}"));
            std::fs::write(&path, b"invalid").unwrap();
            let error = admit_artifact(&input, &base, Some(&mut checked)).unwrap_err();
            assert!(error.message.contains("failed standalone checking"), "{error}");
            assert_eq!(checked.len(), 1);
            std::fs::write(&path, bytes).unwrap();
        }
        let mut different_encoding = files[1].1.clone();
        different_encoding.push(b'\n');
        std::fs::write(base.join(&input.files.metadata), different_encoding).unwrap();
        let (_, fresh, _) = admit_artifact(&input, &base, Some(&mut checked)).unwrap();
        assert_eq!(fresh, report);
        assert_eq!(checked.len(), 2);
    }

    fn artifact(id: &str, network: ProtocolNetworkIdentity) -> ProtocolArtifactIdentity {
        let deployment_byte = if id == "order" { "a" } else { "b" };
        let package_coordinate = format!("org/{id}@1.0.0");
        let lock_node_id = format!("{id}@1.0.0|path:{id}|env=default|features=default");
        let entry = ProtocolEntryIdentity { kind: ProtocolEntryKind::Action, name: "main".to_string() };
        let deployment = ProtocolDeploymentIdentity {
            network,
            artifact_hash: raw_hash(deployment_byte),
            script: script(deployment_byte),
            code_cell_dep: cell_dep(deployment_byte, 0),
        };
        let interface_hash = raw_hash("f");
        let typed_semantics_hash = raw_hash("c");
        let target_profile_hash = raw_hash("1");
        let runtime_abi_hash = raw_hash("8");
        let verified_bundle_id = raw_hash("2");
        let (exact_handle_receipt, exact_handle) = build_exact_script_handle(ExactScriptHandleReceiptInput {
            package_coordinate: &package_coordinate,
            lock_node_id: &lock_node_id,
            entry: &entry,
            script_role: ProtocolScriptRole::Type,
            interface_hash: &interface_hash,
            typed_semantics_hash: &typed_semantics_hash,
            artifact_hash: &deployment.artifact_hash,
            target_profile_hash: &target_profile_hash,
            runtime_abi_hash: &runtime_abi_hash,
            verified_bundle_id: &verified_bundle_id,
            deployment: &deployment,
        })
        .unwrap();
        let exact_handle_hash = exact_script_handle_value_hash(&exact_handle).unwrap();
        ProtocolArtifactIdentity {
            exact_role_contracts: None,
            id: id.to_string(),
            package_coordinate,
            lock_node_id,
            entry,
            script_role: ProtocolScriptRole::Type,
            deployment,
            compiler_version: "0.26.0".to_string(),
            edition: "2027".to_string(),
            metadata_schema_version: 71,
            artifact_hash: raw_hash(deployment_byte),
            metadata_hash: raw_hash("b"),
            typed_semantics_hash,
            lowering_record_hash: Some(raw_hash("d")),
            source_map_hash: Some(raw_hash("e")),
            interface_hash,
            schema_contracts: vec![ProtocolRoleSchemaIdentity { type_name: "SharedRecord".to_string(), schema_hash: raw_hash("7") }],
            target_profile: "ckb".to_string(),
            target_profile_hash,
            runtime_abi_hash,
            exact_handle_receipt: Some(exact_handle_receipt),
            exact_handle: Some(exact_handle),
            exact_handle_hash: Some(exact_handle_hash),
            builder_manifest_hash: None,
            verified_bundle_id: Some(verified_bundle_id),
            compiled_source_context: None,
        }
    }

    fn role(artifact: &str, name: &str, location: ProtocolCellLocation, ownership: ProtocolRoleOwnership) -> ProtocolRoleBinding {
        ProtocolRoleBinding {
            artifact: artifact.to_string(),
            name: name.to_string(),
            location,
            index: 0,
            ownership,
            expected_lock: None,
            expected_type: None,
            resource_identity: None,
            cell_commitment: None,
            exact_capacity: None,
            minimum_capacity: None,
        }
    }

    fn bundle() -> ResolvedProtocolBundle {
        let network = network("ckb-testnet", "0");
        ResolvedProtocolBundle {
            schema: PROTOCOL_BUNDLE_SCHEMA.to_string(),
            network: network.clone(),
            artifacts: vec![artifact("order", network.clone()), artifact("token", network)],
            deployment_lines: Vec::new(),
            open_handles: Vec::new(),
            transaction: ProtocolTransactionSkeleton {
                version: 0,
                inputs: vec![ProtocolCellSlot {
                    cell_commitment: hash("3"),
                    capacity: 1_000,
                    lock: script("4"),
                    r#type: Some(script("5")),
                    out_point: None,
                    since: None,
                    data: None,
                }],
                outputs: vec![ProtocolCellSlot {
                    cell_commitment: hash("6"),
                    capacity: 900,
                    lock: script("4"),
                    r#type: Some(script("5")),
                    out_point: None,
                    since: None,
                    data: None,
                }],
                witnesses: vec![ProtocolWitnessSlot::WitnessArgs(ProtocolWitnessArgs {
                    lock: Some(hash("7")),
                    input_type: None,
                    output_type: None,
                    lock_bytes: None,
                    input_type_bytes: None,
                    output_type_bytes: None,
                })],
                cell_deps: vec![cell_dep("8", 0)],
                header_deps: vec![hash("9")],
                fee_policy_hash: hash("a"),
                change_policy_hash: hash("b"),
                bounded_output_plan_evidence: Vec::new(),
                builder_assumption_evidence: BTreeMap::new(),
            },
            roles: Vec::new(),
            closed_roles: Vec::new(),
            witnesses: Vec::new(),
            cell_deps: Vec::new(),
            header_deps: Vec::new(),
            policies: Vec::new(),
        }
    }

    #[test]
    fn bounded_output_plan_evidence_is_hash_bound_and_projects_the_runtime_validation_view() {
        let mut transaction = bundle().transaction;
        let ProtocolWitnessSlot::WitnessArgs(args) = &mut transaction.witnesses[0] else { unreachable!() };
        args.input_type = Some(format!("0x{}", hex_encode(&ckb_blake2b256(&[1_u8, 2]))));
        args.input_type_bytes = Some("0x0102".to_string());
        transaction.bounded_output_plan_evidence.push(ProtocolBoundedOutputPlanEvidence {
            schema: PROTOCOL_BUNDLE_BOUNDED_OUTPUT_PLAN_EVIDENCE_SCHEMA.to_string(),
            version: PROTOCOL_BUNDLE_BOUNDED_OUTPUT_PLAN_EVIDENCE_VERSION,
            action: "settle".to_string(),
            binding: "plans".to_string(),
            witness_index: 0,
            witness_field: ProtocolWitnessField::InputType,
            plan_payload: "0x0102".to_string(),
            current_script_hash: crate::script_handle::ckb_script_identity_hash(&script("c")).unwrap(),
            group_output_indexes: vec![0],
        });
        validate_transaction(&transaction).unwrap();

        let view = transaction_validation_view(&transaction, &script("c")).unwrap();
        assert_eq!(view["witnesses"][0]["input_type"], "0x0102");
        assert_eq!(view["outputs"][0]["capacity_shannons"], 900);
        assert_eq!(view["outputs"][0]["type_hash"], crate::script_handle::ckb_script_identity_hash(&script("5")).unwrap());
        assert_eq!(view["current_script_hash"], crate::script_handle::ckb_script_identity_hash(&script("c")).unwrap());

        let original = serde_json::to_value(&transaction).unwrap();
        transaction.bounded_output_plan_evidence[0].group_output_indexes = vec![0, 0];
        assert!(validate_transaction(&transaction).unwrap_err().message.contains("strictly ordered"));
        assert_ne!(serde_json::to_value(&transaction).unwrap(), original);
    }

    #[test]
    fn profile_conflict_checks_exact_elf_profiles_before_comparing_execution_requirements() {
        use crate::{ArtifactFormat, TargetProfile};
        let mut pair = bundle();
        let profile_hash =
            |p: TargetProfile| canonical_hash("cellscript-target-profile", &p.metadata(ArtifactFormat::RiscvElf)).unwrap();
        for (artifact, profile) in pair.artifacts.iter_mut().zip([TargetProfile::Ckb, TargetProfile::CkbTypeHash]) {
            artifact.target_profile = profile.name().into();
            artifact.target_profile_hash = profile_hash(profile);
            artifact.deployment.script.hash_type = profile.deployment_hash_type().into();
        }
        // Unit test for the PB209 phase. File admission separately verifies
        // the exact artifact and requires active deployment-line evidence.
        let conflict = |bundle: &ResolvedProtocolBundle| {
            let mut conflicts = Vec::new();
            detect_artifact_conflicts(bundle, &mut conflicts);
            conflicts.iter().any(|c| c.code == "PB209")
        };
        assert_ne!(pair.artifacts[0].target_profile_hash, pair.artifacts[1].target_profile_hash);
        assert!(!conflict(&pair));
        pair.artifacts.reverse();
        assert!(!conflict(&pair));
        for i in 0..2 {
            let mut changed = pair.clone();
            changed.artifacts[i].deployment.script.hash_type = pair.artifacts[1 - i].deployment.script.hash_type.clone();
            assert!(conflict(&changed));
            let mut changed = pair.clone();
            changed.artifacts[i].target_profile_hash = pair.artifacts[1 - i].target_profile_hash.clone();
            assert!(conflict(&changed));
            let mut changed = pair.clone();
            changed.artifacts[i].target_profile = "unknown".into();
            assert!(conflict(&changed));
            let profile = TargetProfile::from_name(&pair.artifacts[i].target_profile).unwrap();
            for field in ["minimum_vm_version", "witness_abi", "riscv_isa", "source_encoding", "artifact_packaging", "syscall_set"] {
                let mut altered = serde_json::to_value(profile.metadata(ArtifactFormat::RiscvElf)).unwrap();
                altered[field] = if field == "minimum_vm_version" { serde_json::json!(3) } else { serde_json::json!("different") };
                let mut changed = pair.clone();
                changed.artifacts[i].target_profile_hash = canonical_hash("cellscript-target-profile", &altered).unwrap();
                assert!(conflict(&changed), "{field}");
            }
        }
    }

    #[test]
    fn conflict_matrix_is_deterministic_and_covers_every_phase_zero_class() {
        let mut bundle = bundle();
        bundle.artifacts[1].deployment.network = network("ckb-mainnet", "f");
        bundle.artifacts[1].target_profile_hash = raw_hash("9");

        let mut input_owner = role("order", "order-input", ProtocolCellLocation::Input, ProtocolRoleOwnership::Exclusive);
        input_owner.resource_identity = Some("order-v1".to_string());
        let mut input_observer = role("token", "token-observer", ProtocolCellLocation::Input, ProtocolRoleOwnership::Exclusive);
        input_observer.resource_identity = Some("token-v1".to_string());
        input_observer.expected_lock = Some(script("c"));
        bundle.roles.extend([input_owner, input_observer]);

        let mut bad_output = role("order", "order-output", ProtocolCellLocation::Output, ProtocolRoleOwnership::Exclusive);
        bad_output.cell_commitment = Some(hash("d"));
        bad_output.minimum_capacity = Some(901);
        bundle.roles.push(bad_output);
        let mut outside = role("token", "missing-output", ProtocolCellLocation::Output, ProtocolRoleOwnership::SharedRead);
        outside.index = 5;
        bundle.roles.push(outside);

        bundle.witnesses.extend([
            ProtocolWitnessClaim {
                artifact: "order".to_string(),
                name: "order-signature".to_string(),
                index: 0,
                field: ProtocolWitnessField::Lock,
                ownership: ProtocolWitnessOwnership::ExclusiveWrite,
                abi: "abi-a".to_string(),
                value_commitment: Some(hash("7")),
                signing_domain: Some("domain-a".to_string()),
            },
            ProtocolWitnessClaim {
                artifact: "token".to_string(),
                name: "token-signature".to_string(),
                index: 0,
                field: ProtocolWitnessField::Lock,
                ownership: ProtocolWitnessOwnership::ExclusiveWrite,
                abi: "abi-b".to_string(),
                value_commitment: Some(hash("e")),
                signing_domain: Some("domain-b".to_string()),
            },
        ]);
        bundle.cell_deps.push(ProtocolCellDepClaim {
            artifact: "order".to_string(),
            name: "code".to_string(),
            index: 0,
            cell_dep: cell_dep("f", 0),
        });
        bundle.header_deps.push(ProtocolHeaderDepClaim {
            artifact: "order".to_string(),
            name: "settlement-header".to_string(),
            index: 0,
            header_hash: hash("e"),
        });
        bundle.policies.extend([
            ProtocolPolicyClaim {
                artifact: "order".to_string(),
                kind: ProtocolPolicyKind::Fee,
                ownership: ProtocolPolicyOwnership::Exclusive,
                policy_hash: hash("c"),
            },
            ProtocolPolicyClaim {
                artifact: "token".to_string(),
                kind: ProtocolPolicyKind::Fee,
                ownership: ProtocolPolicyOwnership::Shared,
                policy_hash: hash("d"),
            },
        ]);

        let first = detect_conflicts(&bundle).unwrap();
        let second = detect_conflicts(&bundle).unwrap();
        assert_eq!(first, second);
        let codes = first.iter().map(|conflict| conflict.code.as_str()).collect::<BTreeSet<_>>();
        assert_eq!(
            codes,
            BTreeSet::from([
                "PB200", "PB201", "PB202", "PB203", "PB204", "PB205", "PB206", "PB207", "PB208", "PB209", "PB210", "PB211"
            ])
        );
    }

    #[test]
    fn a_failed_report_carries_no_digest_that_admits_its_bundle() {
        let bundle = bundle();
        let admitting = canonical_hash(&bundle.schema, &serde_json::to_value(&bundle).unwrap()).unwrap();
        assert_eq!(report_bundle_hash(&bundle, &[]).unwrap(), admitting);

        // A report with a conflict hashes under another domain and covers the
        // conflict, so the same bundle minus the conflict never hashes alike.
        let mut conflict = ProtocolBundleConflict {
            code: "PB200".to_string(),
            class: "input-ownership".to_string(),
            key: "input[0]".to_string(),
            artifacts: vec!["order".to_string(), "token".to_string()],
            detail: "an exclusive cell role is also claimed by another artifact".to_string(),
        };
        let failed = report_bundle_hash(&bundle, std::slice::from_ref(&conflict)).unwrap();
        assert_eq!(failed.len(), admitting.len());
        assert_ne!(failed, admitting);
        conflict.code = "PB201".to_string();
        assert_ne!(report_bundle_hash(&bundle, &[conflict]).unwrap(), failed);
    }

    /// [MED-12] The compiler reads a metadata file with its typed reader and
    /// the checker with a JSON one. A report is bound to the content the
    /// checker read, so the two readings must agree on all of it.
    #[test]
    fn a_report_is_bound_to_the_metadata_the_compiler_reads() {
        use cellscript_artifact_checker::{CheckerReport, ElfSummary, EvidenceState, MachineRange, CHECKED_METADATA_DOMAIN};
        let metadata = crate::compile_metadata(
            "module bound;\npub action run(witness n: u64) -> u64 { return n + 1; }",
            crate::CURRENT_EDITION,
            None,
        )
        .unwrap();
        let report = |metadata: &serde_json::Value| CheckerReport {
            schema: String::new(),
            checker_name: String::new(),
            checker_version: String::new(),
            checker_policy_schema: String::new(),
            artifact_hash: String::new(),
            lowering_record_hash: String::new(),
            source_map_hash: String::new(),
            metadata_hash: canonical_hash(CHECKED_METADATA_DOMAIN, metadata).unwrap(),
            binding_verification: EvidenceState::Verified,
            structural_verification: EvidenceState::Verified,
            lowering_record_verification: EvidenceState::Verified,
            typed_semantics_verification: EvidenceState::Verified,
            ckb_vm_evidence: EvidenceState::NotExecuted,
            chain_evidence: EvidenceState::NotProvided,
            semantic_equivalence_claimed: false,
            elf: ElfSummary {
                class: String::new(),
                endian: String::new(),
                machine: String::new(),
                entry: 0,
                text_range: MachineRange { start: 0, end: 0 },
                text_size_bytes: 0,
                rodata_range: MachineRange { start: 0, end: 0 },
                rodata_size_bytes: 0,
                instruction_count: 0,
                syscall_count: 0,
                section_count: 0,
                load_segment_count: 0,
            },
        };
        let checked = serde_json::to_value(&metadata).unwrap();
        bind_report_to_metadata(&report(&checked), &metadata).unwrap();
        let mut packed = checked.clone();
        cellscript_artifact_checker::compact_metadata_operations(&mut packed).unwrap();
        assert_ne!(packed, checked);
        let decoded: CompileMetadata = serde_json::from_value(packed.clone()).unwrap();
        bind_report_to_metadata(&report(&packed), &decoded).unwrap();
        packed["runtime"]["unrecognized"] = serde_json::json!(true);
        assert!(bind_report_to_metadata(&report(&packed), &decoded).is_err());

        // A field the typed reader does not retain, or another value for one
        // it does, is a reading other than the one the checker bound.
        let mut extra = checked.clone();
        extra["runtime"]["verifier_obligations"] =
            serde_json::json!([{ "feature": "destroy-output-scan:extra", "status": "checked-runtime", "detail": "" }]);
        assert!(bind_report_to_metadata(&report(&extra), &metadata).is_err());
        let mut other = metadata.clone();
        other.source_hash = Some("0x1".repeat(32));
        assert!(bind_report_to_metadata(&report(&checked), &other).is_err());
    }

    #[test]
    fn received_bundle_conflicts_do_not_depend_on_the_order_the_bundle_arrives_in() {
        assert!(protocol_bundle_conflicts(&bundle()).unwrap().is_empty());

        let mut received = bundle();
        received.artifacts.swap(0, 1);
        let owner = role("order", "order-input", ProtocolCellLocation::Input, ProtocolRoleOwnership::Exclusive);
        let mut observer = role("token", "token-observer", ProtocolCellLocation::Input, ProtocolRoleOwnership::Exclusive);
        observer.expected_lock = Some(script("c"));
        received.roles = vec![observer.clone(), owner.clone()];
        let conflicts = protocol_bundle_conflicts(&received).unwrap();
        let codes = conflicts.iter().map(|conflict| conflict.code.as_str()).collect::<Vec<_>>();
        assert_eq!(codes, ["PB200", "PB204"], "{conflicts:?}");

        received.roles.swap(0, 1);
        observer.expected_lock = None;
        received.roles = vec![owner, observer];
        let shared = protocol_bundle_conflicts(&received).unwrap();
        assert_eq!(shared.iter().map(|conflict| conflict.code.as_str()).collect::<Vec<_>>(), ["PB200"], "{shared:?}");
    }

    #[test]
    fn raw_slots_bind_exact_bytes_schema_owner_and_signing_domain() {
        let mut valid = bundle();
        let commitment = format!("0x{}", hex_encode(&ckb_blake2b256(&[])));
        let slot = serde_json::json!({"raw": {"schema_hash": hash("a"), "bytes": "0x", "commitment": commitment}});
        valid.transaction.witnesses = vec![serde_json::from_value(slot.clone()).unwrap()];
        let mut mixed = slot.clone();
        mixed["input_type"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<ProtocolWitnessSlot>(mixed).is_err());
        let mut incomplete = slot;
        incomplete["raw"].as_object_mut().unwrap().remove("bytes");
        assert!(serde_json::from_value::<ProtocolWitnessSlot>(incomplete).is_err());

        let writer = ProtocolWitnessClaim {
            artifact: "order".into(),
            name: "payload".into(),
            index: 0,
            field: ProtocolWitnessField::Raw,
            ownership: ProtocolWitnessOwnership::ExclusiveWrite,
            abi: hash("a"),
            value_commitment: Some(commitment),
            signing_domain: Some("ordered-message".into()),
        };
        valid.witnesses = vec![
            writer.clone(),
            ProtocolWitnessClaim { artifact: "token".into(), ownership: ProtocolWitnessOwnership::SharedRead, ..writer.clone() },
        ];
        validate_transaction(&valid.transaction).unwrap();
        assert!(detect_conflicts(&valid).unwrap().is_empty());
        let mut altered = valid.clone();
        let ProtocolWitnessSlot::Raw { raw } = &mut altered.transaction.witnesses[0] else { unreachable!() };
        raw.bytes = "0x00".into();
        assert!(validate_transaction(&altered.transaction).unwrap_err().message.contains("commitment"));
        let mut no_writer = valid.clone();
        no_writer.witnesses.remove(0);
        assert!(detect_conflicts(&no_writer).unwrap_err().message.contains("exactly one"));
        let mut duplicate = valid.clone();
        duplicate.witnesses.push(ProtocolWitnessClaim { name: "also-write".into(), ..writer });
        assert!(detect_conflicts(&duplicate).unwrap_err().message.contains("exactly one"));
        let mut disagreement = valid.clone();
        disagreement.witnesses[1].signing_domain = Some("different".into());
        assert!(detect_conflicts(&disagreement).unwrap().iter().any(|c| c.code == "PB210"));
        for edit in [
            (|c: &mut ProtocolWitnessClaim| c.field = ProtocolWitnessField::Lock) as fn(&mut ProtocolWitnessClaim),
            |c| c.abi = hash("b"),
            |c| c.value_commitment = None,
            |c| c.signing_domain = None,
            |c| c.signing_domain = Some(" ".into()),
        ] {
            let mut altered = valid.clone();
            edit(&mut altered.witnesses[1]);
            assert!(detect_conflicts(&altered).is_err());
        }
        valid.transaction.witnesses = bundle().transaction.witnesses;
        assert!(detect_conflicts(&valid).unwrap_err().message.contains("mixes"));
    }

    #[test]
    fn compatible_shared_observation_has_a_stable_canonical_hash() {
        let mut left = bundle();
        left.roles.extend([
            role("token", "observe", ProtocolCellLocation::Input, ProtocolRoleOwnership::SharedRead),
            role("order", "own", ProtocolCellLocation::Input, ProtocolRoleOwnership::SharedRead),
        ]);
        let mut right = left.clone();
        right.roles.reverse();
        canonicalize_bundle(&mut left);
        canonicalize_bundle(&mut right);
        assert_eq!(left, right);
        assert!(detect_conflicts(&left).unwrap().is_empty());
        assert_eq!(
            canonical_hash(PROTOCOL_BUNDLE_HASH_DOMAIN, &left).unwrap(),
            canonical_hash(PROTOCOL_BUNDLE_HASH_DOMAIN, &right).unwrap()
        );
    }

    #[test]
    fn closed_cell_role_binds_type_interface_artifact_and_deployment_identity() {
        let mut bundle = bundle();
        let mut provider = role("order", "shared-output", ProtocolCellLocation::Output, ProtocolRoleOwnership::Exclusive);
        provider.resource_identity = Some("SharedRecord".to_string());
        let mut consumer = role("token", "shared-output", ProtocolCellLocation::Output, ProtocolRoleOwnership::SharedRead);
        consumer.resource_identity = Some("SharedRecord".to_string());
        bundle.roles.extend([provider, consumer]);

        let declared = ProtocolClosedRoleBinding {
            schema: PROTOCOL_CLOSED_ROLE_SCHEMA.to_string(),
            role_id: "settlement-record".to_string(),
            kind: ProtocolClosedRoleKind::Cell,
            schema_identity: ProtocolRoleSchemaIdentity { type_name: "SharedRecord".to_string(), schema_hash: raw_hash("7") },
            provider: ProtocolPhysicalRoleRef { artifact: "order".to_string(), claim: "shared-output".to_string() },
            consumers: vec![ProtocolPhysicalRoleRef { artifact: "token".to_string(), claim: "shared-output".to_string() }],
            correspondence: ProtocolRoleCorrespondence::ExactPhysicalBinding,
        };
        bundle.closed_roles = resolve_closed_roles(&[declared], &bundle.artifacts, &bundle.roles, &bundle.witnesses).unwrap();

        assert!(detect_conflicts(&bundle).unwrap().is_empty());
        let resolved = &bundle.closed_roles[0];
        assert_eq!(resolved.locality, ProtocolRoleLocality::ClosedForeign);
        assert_eq!(resolved.source, ProtocolClosedRoleSource::Cell { location: ProtocolCellLocation::Output, index: 0 });
        assert_eq!(resolved.provider.interface_hash, bundle.artifacts[0].interface_hash);
        assert_eq!(resolved.provider.artifact_hash, bundle.artifacts[0].artifact_hash);
        assert_eq!(resolved.provider.deployment, bundle.artifacts[0].deployment);
        assert_eq!(resolved.consumers[0].deployment, bundle.artifacts[1].deployment);

        let original_hash = canonical_hash(PROTOCOL_BUNDLE_HASH_DOMAIN, &bundle).unwrap();
        bundle.closed_roles[0].schema_identity.schema_hash = raw_hash("8");
        assert_ne!(original_hash, canonical_hash(PROTOCOL_BUNDLE_HASH_DOMAIN, &bundle).unwrap());
        assert!(detect_conflicts(&bundle).unwrap().iter().any(|conflict| conflict.code == "PB213"));
    }

    #[test]
    fn closed_witness_role_requires_one_writer_and_identical_typed_field() {
        let mut bundle = bundle();
        bundle.witnesses.extend([
            ProtocolWitnessClaim {
                artifact: "order".to_string(),
                name: "shared-envelope".to_string(),
                index: 0,
                field: ProtocolWitnessField::InputType,
                ownership: ProtocolWitnessOwnership::ExclusiveWrite,
                abi: "SharedRecord".to_string(),
                value_commitment: None,
                signing_domain: None,
            },
            ProtocolWitnessClaim {
                artifact: "token".to_string(),
                name: "shared-envelope".to_string(),
                index: 0,
                field: ProtocolWitnessField::InputType,
                ownership: ProtocolWitnessOwnership::SharedRead,
                abi: "SharedRecord".to_string(),
                value_commitment: None,
                signing_domain: None,
            },
        ]);
        let declared = ProtocolClosedRoleBinding {
            schema: PROTOCOL_CLOSED_ROLE_SCHEMA.to_string(),
            role_id: "settlement-envelope".to_string(),
            kind: ProtocolClosedRoleKind::Witness,
            schema_identity: ProtocolRoleSchemaIdentity { type_name: "SharedRecord".to_string(), schema_hash: raw_hash("7") },
            provider: ProtocolPhysicalRoleRef { artifact: "order".to_string(), claim: "shared-envelope".to_string() },
            consumers: vec![ProtocolPhysicalRoleRef { artifact: "token".to_string(), claim: "shared-envelope".to_string() }],
            correspondence: ProtocolRoleCorrespondence::ExactPhysicalBinding,
        };
        bundle.closed_roles = resolve_closed_roles(&[declared], &bundle.artifacts, &bundle.roles, &bundle.witnesses).unwrap();

        assert!(detect_conflicts(&bundle).unwrap().is_empty());
        assert_eq!(
            bundle.closed_roles[0].source,
            ProtocolClosedRoleSource::Witness { index: 0, field: ProtocolWitnessField::InputType }
        );

        bundle.witnesses[1].field = ProtocolWitnessField::OutputType;
        let conflicts = detect_conflicts(&bundle).unwrap();
        assert!(conflicts.iter().any(|conflict| conflict.class == "closed-role-correspondence"));
    }

    #[test]
    fn closed_role_rejects_unknown_or_repeated_participants_before_hashing() {
        let mut bundle = bundle();
        let declared = ProtocolClosedRoleBinding {
            schema: PROTOCOL_CLOSED_ROLE_SCHEMA.to_string(),
            role_id: "bad-role".to_string(),
            kind: ProtocolClosedRoleKind::Cell,
            schema_identity: ProtocolRoleSchemaIdentity { type_name: "SharedRecord".to_string(), schema_hash: raw_hash("7") },
            provider: ProtocolPhysicalRoleRef { artifact: "missing".to_string(), claim: "shared".to_string() },
            consumers: vec![ProtocolPhysicalRoleRef { artifact: "token".to_string(), claim: "shared".to_string() }],
            correspondence: ProtocolRoleCorrespondence::ExactPhysicalBinding,
        };
        let error = resolve_closed_roles(&[declared], &bundle.artifacts, &bundle.roles, &bundle.witnesses).unwrap_err();
        assert!(error.to_string().contains("unknown artifact 'missing'"), "{error}");

        bundle.roles.extend([
            role("order", "shared", ProtocolCellLocation::Output, ProtocolRoleOwnership::Exclusive),
            role("token", "shared", ProtocolCellLocation::Output, ProtocolRoleOwnership::SharedRead),
        ]);
        let repeated = ProtocolClosedRoleBinding {
            schema: PROTOCOL_CLOSED_ROLE_SCHEMA.to_string(),
            role_id: "bad-role".to_string(),
            kind: ProtocolClosedRoleKind::Cell,
            schema_identity: ProtocolRoleSchemaIdentity { type_name: "SharedRecord".to_string(), schema_hash: raw_hash("7") },
            provider: ProtocolPhysicalRoleRef { artifact: "order".to_string(), claim: "shared".to_string() },
            consumers: vec![
                ProtocolPhysicalRoleRef { artifact: "token".to_string(), claim: "shared".to_string() },
                ProtocolPhysicalRoleRef { artifact: "token".to_string(), claim: "second".to_string() },
            ],
            correspondence: ProtocolRoleCorrespondence::ExactPhysicalBinding,
        };
        let error = resolve_closed_roles(&[repeated], &bundle.artifacts, &bundle.roles, &bundle.witnesses).unwrap_err();
        assert!(error.to_string().contains("repeats participant artifact 'token'"), "{error}");
    }

    #[test]
    fn unknown_artifact_claims_fail_closed_before_composition() {
        let mut bundle = bundle();
        bundle.roles.push(role("missing", "input", ProtocolCellLocation::Input, ProtocolRoleOwnership::SharedRead));
        let error = detect_conflicts(&bundle).unwrap_err();
        assert!(error.to_string().contains("unknown artifact 'missing'"), "{error}");
    }

    #[test]
    fn protocol_json_commitments_are_domain_stable_and_canonical() {
        let value = BTreeMap::from([("a", 1_u64), ("b", 2_u64)]);
        assert_eq!(protocol_json_commitment(&value).unwrap(), protocol_json_commitment(&value).unwrap());
        assert!(protocol_json_commitment(&value).unwrap().starts_with("0x"));
        assert_eq!(protocol_json_commitment(&value).unwrap().len(), 66);
    }

    /// [MED-16] Bytes without a commitment would be packed into the transaction
    /// while nothing in the skeleton states what they are.
    #[test]
    fn concrete_witness_bytes_require_their_commitment() {
        for field in ["lock", "input_type", "output_type"] {
            let mut transaction = bundle().transaction;
            let ProtocolWitnessSlot::WitnessArgs(args) = &mut transaction.witnesses[0] else { unreachable!() };
            match field {
                "lock" => {
                    args.lock = None;
                    args.lock_bytes = Some("0x0102".to_string());
                }
                "input_type" => {
                    args.input_type = None;
                    args.input_type_bytes = Some("0x0102".to_string());
                }
                _ => {
                    args.output_type = None;
                    args.output_type_bytes = Some("0x0102".to_string());
                }
            }
            let error = validate_transaction(&transaction).unwrap_err();
            assert!(error.to_string().contains(&format!("witness[0].{field}_bytes has no {field} commitment")), "{field}: {error}");

            // With the commitment the same bytes are the transaction's field.
            let ProtocolWitnessSlot::WitnessArgs(args) = &mut transaction.witnesses[0] else { unreachable!() };
            let commitment = Some(format!("0x{}", hex_encode(&ckb_blake2b256(&[1_u8, 2]))));
            match field {
                "lock" => args.lock = commitment,
                "input_type" => args.input_type = commitment,
                _ => args.output_type = commitment,
            }
            validate_transaction(&transaction).unwrap();
        }
    }

    #[test]
    fn concrete_witness_bytes_must_match_their_ckb_commitment() {
        let mut transaction = bundle().transaction;
        let ProtocolWitnessSlot::WitnessArgs(args) = &mut transaction.witnesses[0] else { unreachable!() };
        args.lock = Some(format!("0x{}", hex_encode(&ckb_blake2b256(&[1, 2]))));
        args.lock_bytes = Some("0x0102".to_string());
        validate_transaction(&transaction).unwrap();

        let ProtocolWitnessSlot::WitnessArgs(args) = &mut transaction.witnesses[0] else { unreachable!() };
        args.lock_bytes = Some("0x03".to_string());
        let error = validate_transaction(&transaction).unwrap_err();
        assert!(error.to_string().contains("does not match its CKB Blake2b-256 commitment"), "{error}");
    }
}
