use serde::{Deserialize, Serialize};

#[path = "schema/block_table.rs"]
mod block_table;
#[path = "schema/edge_table.rs"]
mod edge_table;
#[path = "schema/operation_wire.rs"]
mod operation_wire;
pub use block_table::LoweringBlocks;
pub use edge_table::LoweringEdges;
pub use operation_wire::compact_metadata_operations;

pub const COMPILE_METADATA_SCHEMA_VERSION: u32 = 80;
/// Closed target-profile vocabulary; not a claim that every extension is emitted.
pub const CKB_RISCV_ISA: &str = "rv64imac_zbb";
pub const SOURCE_SEMANTICS_2027: &str = "cellscript-source-semantics-2027-0.33-authoring-v15";

pub const LOWERING_RECORD_SCHEMA: &str = "cellscript-verified-lowering-record-v16";
pub const TYPED_SEMANTICS_SCHEMA: &str = "cellscript-typed-semantics-v17";
pub const SEMANTIC_FOUNDATION_SCHEMA: &str = "cellscript-semantic-foundation-v8";
pub const PROVENANCE_GRAPH_SCHEMA: &str = "cellscript-value-provenance-dag-v1";
pub const SOURCE_MAP_SCHEMA: &str = "cellscript-source-artifact-map-v4";
pub const VERIFIED_ARTIFACT_BOUNDARY_SCHEMA: &str = "cellscript-verified-artifact-boundary-v4";
pub const CHECKER_POLICY_SCHEMA: &str = "cellscript-artifact-checker-policy-v1";
pub const CHECKER_REPORT_SCHEMA: &str = "cellscript-artifact-checker-report-v1";
pub const LOWERING_RECORD_VERSION: u32 = 16;
pub const TYPED_SEMANTICS_VERSION: u32 = 17;
pub const SEMANTIC_FOUNDATION_VERSION: u32 = 8;
pub const PROVENANCE_GRAPH_VERSION: u32 = 1;
pub const SOURCE_MAP_VERSION: u32 = 4;
pub const CHECKER_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompatibilityProfileIdentity {
    pub schema: String,
    pub id: String,
    pub edition: String,
    pub source_semantics: String,
    pub target_profile: String,
    pub primitive_assurance: String,
    pub metadata_schema_version: u32,
    pub source_metadata_schema_version: u32,
    pub artifact_metadata_schema_version: u32,
    pub constraints_metadata_schema_version: u32,
    pub entry_witness_payload_abi: String,
    pub entry_witness_placement_abi: String,
    pub entry_witness_placement_field: String,
    pub entry_witness_placement_source: String,
    pub raw_entry_witness_payload_compatible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedLoweringRecord {
    pub schema: String,
    pub version: u32,
    pub compiler_version: String,
    pub module: String,
    pub edition: String,
    pub target_profile: String,
    pub compatibility_profile: CompatibilityProfileIdentity,
    pub compatibility_profile_hash: String,
    pub source_set_hash: String,
    pub source_content_hash: String,
    pub artifact_format: String,
    pub artifact_hash: String,
    pub artifact_size_bytes: u64,
    pub typed_semantics: TypedSemanticRecord,
    pub typed_semantics_hash: String,
    pub text_range: MachineRange,
    pub entries: Vec<LoweringEntry>,
    pub blocks: LoweringBlocks,
    pub edges: LoweringEdges,
    pub proof_records: Vec<ProofRecord>,
    pub syscall_sites: Vec<SyscallSite>,
    pub runtime_error_exits: Vec<RuntimeErrorExit>,
    pub verifier_failure_exits: Vec<RuntimeErrorExit>,
    pub limits: DeclaredLimits,
    pub claim: VerificationClaim,
}

impl VerifiedLoweringRecord {
    pub fn canonicalize(&mut self) {
        self.entries.sort_by(|a, b| a.id.cmp(&b.id));
        self.typed_semantics.canonicalize();
        for entry in &mut self.entries {
            if let Some(abi) = &mut entry.fixed_result_abi {
                abi.copy_ranges.sort_by_key(|range| (range.start, range.end));
                abi.copy_sources.sort_by_key(|source| (source.range.start, source.range.end));
            }
            entry.fixed_result_calls.sort_by_key(|call| (call.setup_range.start, call.setup_range.end));
            if let Some(frame) = &mut entry.fixed_result_frame {
                frame.buffers.sort_by_key(|buffer| (buffer.offset, buffer.source_local));
            }
            for call in &mut entry.fixed_result_calls {
                call.buffers.sort_by_key(|buffer| (buffer.offset, buffer.source_local));
            }
            entry.params.sort_by_key(|param| param.index);
            entry.proof_ids.sort();
            entry.proof_ids.dedup();
            entry.capabilities.sort();
            entry.capabilities.dedup();
            entry.typed_blocks.sort_by_key(|block| block.id);
            for block in &mut entry.typed_blocks {
                block.machine_block_ids.sort();
                block.machine_block_ids.dedup();
            }
        }
        self.blocks.sort_by(|a, b| a.id.cmp(&b.id));
        for block in &mut self.blocks {
            block.stack_slots.sort_by(|a, b| a.offset.cmp(&b.offset).then(a.name.cmp(&b.name)));
            block.scratch_register_avoid.sort();
            block.scratch_register_avoid.dedup();
            block.proof_ids.sort();
            block.proof_ids.dedup();
            block.capabilities.sort();
            block.capabilities.dedup();
        }
        self.edges.sort_by(|a, b| (&a.from, &a.kind, &a.to).cmp(&(&b.from, &b.kind, &b.to)));
        self.edges.dedup_by(|a, b| a.from == b.from && a.kind == b.kind && a.to == b.to);
        self.proof_records.sort_by(|a, b| a.id.cmp(&b.id));
        self.syscall_sites.sort_by(|a, b| (a.address, &a.block_id).cmp(&(b.address, &b.block_id)));
        self.runtime_error_exits.sort_by(|a, b| (&a.block_id, a.code, a.address).cmp(&(&b.block_id, b.code, b.address)));
        self.verifier_failure_exits.sort_by_key(|exit| exit.address);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticRecord {
    /// Active source-declared mappings for this selected artifact. Runtime
    /// errors are a separate namespace and may share the same exit byte.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_abi: Option<FailureAbi>,
    pub schema: String,
    pub version: u32,
    pub module: String,
    pub interface_hash: String,
    pub failure_semantics: VerifierFailureSemantics,
    pub types: Vec<TypedSemanticType>,
    pub entries: Vec<TypedSemanticEntry>,
    pub instantiations: Vec<TypedSemanticInstantiation>,
    /// Symbolic declarations retained even when no concrete instance survives
    /// artifact selection. This extension does not make a template executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generic_declarations: Option<GenericDeclarationCatalog>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominal_declarations: Option<NominalDeclarationCatalog>,
    /// Independently re-evaluated public constant values. Omitted entries and
    /// absent catalogs keep their constants fail-closed at the finite codec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constant_values: Option<ConstantValueCatalog>,
    pub trusted_external_verifiers: Vec<TrustedExternalVerifierRecord>,
    pub foundation: SemanticFoundationRecord,
}

pub const CONSTANT_VALUE_CATALOG_SCHEMA: &str = "cellscript-constant-value-catalog-v1";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConstantValueCatalog {
    pub schema: String,
    pub values: Vec<ConstantValueContract>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConstantValueContract {
    pub module: String,
    pub name: String,
    pub ty: String,
    pub value: String,
    pub expression: ConstantExpression,
}

/// Closed bounded initializer grammar. Only scalar literals and checked
/// binary operations over u64 participate; every other initializer stays
/// outside the catalog and rejects at the finite codec.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ConstantExpression {
    #[serde(rename = "literal")]
    Literal { value: String },
    #[serde(rename = "binary")]
    Binary { op: String, left: Box<ConstantExpression>, right: Box<ConstantExpression> },
}

pub const GENERIC_DECLARATION_CATALOG_SCHEMA: &str = "cellscript-generic-declaration-catalog-v1";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenericDeclarationCatalog {
    pub schema: String,
    pub declarations: Vec<GenericDeclarationContract>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenericDeclarationContract {
    pub module: String,
    pub name: String,
    pub kind: String,
    pub visibility: String,
    pub parameters: Vec<TypedSemanticGenericParameter>,
    pub declaration: TypedSemanticGenericDeclaration,
}

pub const NOMINAL_DECLARATION_CATALOG_SCHEMA: &str = "cellscript-nominal-declaration-catalog-v4";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NominalDeclarationCatalog {
    pub schema: String,
    pub declarations: Vec<NominalDeclarationContract>,
    pub scopes: Vec<NominalDeclarationScope>,
    pub callables: Vec<SourceCallableContract>,
    pub constants: Vec<SourceConstantContract>,
    pub layout_bindings: Vec<NominalLayoutBinding>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NominalLayoutBinding {
    pub owner_module: String,
    pub source_name: String,
    pub lowered_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NominalDeclarationContract {
    pub module: String,
    pub name: String,
    pub kind: String,
    pub visibility: String,
    pub fields: Vec<TypedSemanticGenericField>,
    pub variants: Vec<TypedSemanticGenericVariant>,
    pub abilities: Vec<String>,
    pub capabilities: Vec<String>,
    pub identity_policy: String,
    pub claim_output: Option<String>,
    pub shared_contention: bool,
    pub type_identity: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceCallableContract {
    pub module: String,
    pub name: String,
    pub kind: String,
    pub visibility: String,
    pub type_parameters: Vec<crate::interface::InterfaceTypeParameter>,
    pub params: Vec<crate::interface::InterfaceParam>,
    pub outputs: Vec<crate::interface::InterfaceParam>,
    pub return_type: Option<String>,
    #[serde(deserialize_with = "required_optional_effect_facts")]
    pub effects: Option<crate::effect_facts::EffectFacts>,
}

/// Required nullable source evidence. `null` is explicit unavailability; an
/// absent field is an error, even though Option normally defaults on absence.
pub(crate) fn required_optional_effect_facts<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<crate::effect_facts::EffectFacts>, D::Error> {
    Option::<crate::effect_facts::EffectFacts>::deserialize(deserializer)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceConstantContract {
    pub module: String,
    pub name: String,
    pub visibility: String,
    pub ty: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NominalDeclarationScope {
    pub module: String,
    pub bindings: Vec<NominalDeclarationBinding>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NominalDeclarationBinding {
    pub local_name: String,
    pub owner_module: String,
    pub source_name: String,
}

/// Fixed-width counter verifier profiles. The child reads the sole CSARGv1 proof
/// from the group input witness and reconstructs the statement from the live transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExternalProofProfile {
    #[serde(rename = "groth16-bn254-counter-hex4-v1")]
    Groth16Counter,
    #[serde(rename = "plonk-kzg-bn254-compact-counter-hex4-v1")]
    CompactPlonkCounter,
}

impl ExternalProofProfile {
    pub fn proof_bytes(self) -> usize {
        match self {
            Self::Groth16Counter => 128,
            Self::CompactPlonkCounter => 480,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalProofPolicy {
    pub name: String,
    pub profile: ExternalProofProfile,
    pub verification_key_hash: String,
    pub domain: String,
    pub action: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedExternalVerifierRecord {
    /// Nonzero child exit after successful WAIT. Transport failures never use this identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_rejection: Option<ProtocolFailureIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof_policy: Option<ExternalProofPolicy>,
    pub schema: String,
    pub version: u32,
    pub name: String,
    pub scope: String,
    pub operation: String,
    pub adapter: String,
    pub code_hash: String,
    pub hash_type: String,
    pub source_identity: String,
    pub applicability: String,
    pub trust_basis: String,
    pub guarantees: Vec<String>,
    pub identity_binding: String,
    pub evidence_tier: String,
    pub compiler_proves_internal_semantics: bool,
}

/// Fatal verification is distinct from a callable's ordinary return value and
/// from deliberately exposed syscall statuses. It terminates only the current
/// VM process; a spawning parent retains its explicit status-handling contract.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VerifierFailureSemantics {
    #[default]
    CurrentVmProcessExitV1,
}

impl VerifierFailureSemantics {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CurrentVmProcessExitV1 => "current-vm-process-exit-v1",
        }
    }
}

impl TypedSemanticRecord {
    pub fn canonicalize(&mut self) {
        if let Some(catalog) = &mut self.generic_declarations {
            catalog
                .declarations
                .sort_by(|left, right| (&left.module, &left.name, &left.kind).cmp(&(&right.module, &right.name, &right.kind)));
        }
        if let Some(catalog) = &mut self.nominal_declarations {
            catalog.layout_bindings.sort_by(|left, right| left.lowered_name.cmp(&right.lowered_name));
            catalog.declarations.sort_by(|left, right| (&left.module, &left.name).cmp(&(&right.module, &right.name)));
            catalog.scopes.sort_by(|left, right| left.module.cmp(&right.module));
            for scope in &mut catalog.scopes {
                scope.bindings.sort_by(|left, right| left.local_name.cmp(&right.local_name));
            }
            catalog.callables.sort_by(|left, right| (&left.module, &left.name).cmp(&(&right.module, &right.name)));
            catalog.constants.sort_by(|left, right| (&left.module, &left.name).cmp(&(&right.module, &right.name)));
        }
        self.types.sort_by(|left, right| left.name.cmp(&right.name));
        for ty in &mut self.types {
            // In fixed layouts, empty ranges precede occupied ranges at an
            // equal offset so the monotone overlap check can validate both.
            // Non-fixed records retain their existing name tie-break.
            let fixed_layout = ty.encoded_size.is_some() && ty.fields.iter().all(|field| field.width_bytes.is_some());
            ty.fields.sort_by(|left, right| {
                left.offset
                    .cmp(&right.offset)
                    .then_with(|| (fixed_layout && left.width_bytes != Some(0)).cmp(&(fixed_layout && right.width_bytes != Some(0))))
                    .then(left.name.cmp(&right.name))
            });
            ty.variants.sort_by(|left, right| left.tag.cmp(&right.tag).then(left.name.cmp(&right.name)));
            for variant in &mut ty.variants {
                variant.fields.sort_by_key(|field| field.index);
            }
            ty.capabilities.sort();
            ty.capabilities.dedup();
        }
        self.entries.sort_by(|left, right| left.id.cmp(&right.id));
        for entry in &mut self.entries {
            entry.cell_bindings.sort_by(|left, right| {
                (&left.binding, left.role, left.ordinal, left.local_id).cmp(&(
                    &right.binding,
                    right.role,
                    right.ordinal,
                    right.local_id,
                ))
            });
            entry.locals.sort_by_key(|local| local.id);
            // A branch stores its true successor before its false successor.
            // Both positions remain significant when they reach the same block.
            entry.blocks.sort_by_key(|block| block.id);
            entry
                .borrows
                .sort_by(|left, right| (&left.root, &left.path, &left.binding).cmp(&(&right.root, &right.path, &right.binding)));
            entry.ownership.sort_by(|left, right| (&left.binding, &left.operation).cmp(&(&right.binding, &right.operation)));
            entry.obligations.sort();
            entry.obligations.dedup();
        }
        self.instantiations.sort_by(|left, right| left.identity.cmp(&right.identity));
        for verifier in &mut self.trusted_external_verifiers {
            verifier.guarantees.sort();
            verifier.guarantees.dedup();
        }
        self.trusted_external_verifiers.sort_by(|left, right| {
            (&left.scope, &left.operation, &left.adapter, &left.code_hash, &left.name).cmp(&(
                &right.scope,
                &right.operation,
                &right.adapter,
                &right.code_hash,
                &right.name,
            ))
        });
        self.foundation.canonicalize();
    }
}

/// Versioned, frontend-independent description of CKB value sources, entry
/// selection, transaction roles, Cell dispositions, and enforcement classes.
/// Source paths and byte spans are deliberately excluded from this record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticFoundationRecord {
    pub schema: String,
    pub version: u32,
    pub provenance: ProvenanceGraph,
    pub entry_contract: ArtifactEntryContract,
    pub roles: Vec<RoleBinding>,
    pub dispositions: Vec<CellDisposition>,
    pub claims: Vec<SemanticClaim>,
    pub artifact_contract: ArtifactContractDescriptor,
    pub identities: LayeredSemanticIdentities,
    pub operation_nodes: Vec<OperationSemanticNode>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactContractDescriptor {
    pub target_profile: String,
    pub artifact_format: String,
    pub lowering_record_schema: String,
    pub typed_semantics_schema: String,
}

impl SemanticFoundationRecord {
    pub fn canonicalize(&mut self) {
        self.provenance.canonicalize();
        if let EntryDispatchContract::ExplicitVersionedDispatch { variants, .. } = &mut self.entry_contract.dispatch {
            variants.sort_by(|left, right| left.tag.cmp(&right.tag).then(left.entry_id.cmp(&right.entry_id)));
        }
        if let EntryDispatchContract::PolicyWitnessV1(policy) = &mut self.entry_contract.dispatch {
            policy.variants.sort_by_key(|variant| variant.tag);
        }
        self.roles.sort_by(|left, right| left.role_id.cmp(&right.role_id));
        self.dispositions.sort_by(|left, right| left.id.cmp(&right.id));
        for disposition in &mut self.dispositions {
            disposition.envelope.data_fields.sort_by(|left, right| left.field.cmp(&right.field));
        }
        self.claims.sort_by(|left, right| left.id.cmp(&right.id));
        self.operation_nodes.sort_by(|left, right| left.id.cmp(&right.id));
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvenanceGraph {
    pub schema: String,
    pub version: u32,
    pub nodes: Vec<ProvenanceNode>,
    pub bindings: Vec<ProvenanceBinding>,
}

impl ProvenanceGraph {
    pub fn canonicalize(&mut self) {
        self.nodes.sort_by(|left, right| left.id.cmp(&right.id));
        self.nodes.dedup_by(|left, right| left.id == right.id);
        self.bindings.sort_by(|left, right| {
            (&left.entry_id, left.local_id, &left.node_id).cmp(&(&right.entry_id, right.local_id, &right.node_id))
        });
        self.bindings.dedup();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvenanceNode {
    pub id: String,
    pub provenance: ValueProvenance,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvenanceBinding {
    pub entry_id: String,
    pub local_id: u32,
    pub node_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ValueProvenance {
    EntryWitness { placement_abi: String, payload_abi: String, group_witness_source: String, field_path: String },
    ScriptArgs { script_role: String, byte_range: String, codec: String },
    GroupInput { role: String, ordinal: String, field_path: String },
    GroupOutput { role: String, ordinal: String, field_path: String },
    TransactionInput { selector: String, field_path: String },
    TransactionOutput { selector: String, field_path: String },
    CellDep { identity_policy: String, selector: String, field_path: String },
    HeaderDep { selector: String, field_path: String },
    TransactionField { field: String },
    Constant { declaration: String },
    Derived { operation: String, inputs: Vec<String> },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactEntryContract {
    pub semantic_node_id: String,
    pub script_role: String,
    pub trigger: String,
    pub exact_entry: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cells: Option<EntryCellContract>,
    pub dispatch: EntryDispatchContract,
    pub entry_payload_abi: String,
    pub witness_placement_abi: String,
    pub witness_placement_field: String,
    pub witness_placement_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryCellContract {
    pub bindings: EntryCellBindings,
    pub coverage: EntryCoverage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<EntryCellLayout>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EntryCellBindings {
    TransactionAbsolute,
    GroupRelative,
}

impl EntryCellBindings {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TransactionAbsolute => "transaction-absolute",
            Self::GroupRelative => "group-relative",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EntryCoverage {
    ActionDefined,
    FixedGroup,
    AuthorizationOnly,
}

impl EntryCoverage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ActionDefined => "action-defined",
            Self::FixedGroup => "fixed-group",
            Self::AuthorizationOnly => "authorization-only",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryCellLayout {
    pub schema: String,
    pub layout_hash: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum EntryDispatchContract {
    #[default]
    SingleEntry,
    PolicyWitnessV1(crate::PolicyWitnessContract),
    ExplicitVersionedDispatch {
        selector_node_id: String,
        selector_type: String,
        variants: Vec<EntryDispatchVariant>,
        unknown_selector: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryDispatchVariant {
    pub tag: String,
    pub entry_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleBinding {
    pub semantic_node_id: String,
    pub role_id: String,
    pub entry_id: String,
    pub binding: String,
    pub ty: String,
    pub direction: String,
    pub locality: String,
    pub source: String,
    pub selector: String,
    pub cardinality: String,
    pub lock_or_type_role: String,
    pub script_identity_policy: String,
    pub schema_identity: String,
    pub correspondence_policy: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellDisposition {
    pub semantic_node_id: String,
    pub id: String,
    pub entry_id: String,
    pub input_role: Option<String>,
    pub output_role: Option<String>,
    pub input: Option<InputDisposition>,
    pub output: Option<OutputOrigin>,
    pub envelope: CellEnvelopeDisposition,
    pub enforcement: String,
    /// Actual typed-CFG sites for a source successor occurrence. Alternative
    /// occurrences may account for the same role only on disjoint paths.
    pub execution: Option<SuccessorExecutionBinding>,
    /// Executable site for a structured fresh, retire or pool role occurrence.
    pub lifecycle_execution: Option<LifecycleExecutionBinding>,
    /// A lower-level operation at its actual typed-CFG instruction. This does
    /// not imply the complete policy of a source lifecycle declaration.
    pub kernel_execution: Option<KernelExecutionBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KernelExecutionBinding {
    pub block: u32,
    pub operation: u32,
    pub opcode: String,
    pub local: u32,
    /// Result of a paired ownership operation, including a scalar claim result.
    pub result_local: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleExecutionBinding {
    pub occurrence: u32,
    pub entry_block: u32,
    pub operation_block: u32,
    pub success_block: u32,
    pub local: u32,
    pub pool: Option<PoolExecutionBinding>,
    pub fields: Vec<SuccessorFieldValue>,
    pub lock_target: Option<TypedSemanticOperand>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolExecutionBinding {
    pub inputs: Vec<u32>,
    pub outputs: Vec<u32>,
    pub conserved_fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuccessorExecutionBinding {
    pub contract: SuccessorExecutionContract,
    pub occurrence: u32,
    pub input_local: u32,
    pub output_local: u32,
    pub consume_block: u32,
    pub create_block: u32,
    pub success_block: u32,
    pub fields: Vec<SuccessorFieldValue>,
    pub lock_target: Option<TypedSemanticOperand>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SuccessorExecutionContract {
    Complete,
    FixedGroupKernel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuccessorFieldValue {
    pub field: String,
    pub value: TypedSemanticOperand,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum InputDisposition {
    Successor { output_role: String },
    Pooled { pool_id: String, accounting_obligation: String },
    Retired { absence_policy: String },
    AuthorizationOnly { disposition_owner: String },
    Consumed { operation: String, boundary: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum OutputOrigin {
    SuccessorOf { input_role: String },
    Fresh { identity_policy: String },
    PoolResult { pool_id: String, accounting_obligation: String },
    Created { operation: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellEnvelopeDisposition {
    pub completeness: String,
    pub data_fields: Vec<FieldDisposition>,
    pub logical_identity: String,
    pub lock_script: String,
    pub type_script: String,
    pub capacity: String,
    pub cardinality: String,
    pub correspondence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldDisposition {
    pub field: String,
    pub treatment: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticClaim {
    pub semantic_node_id: String,
    pub id: String,
    pub entry_id: String,
    pub category: String,
    pub statement: String,
    pub enforcement: String,
    pub on_chain_checked: bool,
    /// Stable reference to the ProofPlan item or typed-entry branch that
    /// supplies evidence for this claim.
    pub evidence_reference: String,
    /// Present when the claim is an executable source condition rather than a
    /// supporting ProofPlan obligation.
    pub execution: Option<ClaimExecutionBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimExecutionBinding {
    pub condition_block: u32,
    pub condition_node_id: String,
    /// Other short-circuit decisions, ordered by typed block ID.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub following_conditions: Vec<ClaimDecision>,
    pub success_block: u32,
    pub failure_block: u32,
    pub failure_error_code: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimDecision {
    pub block: u32,
    pub node_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayeredSemanticIdentities {
    pub core_semantic_id: String,
    pub entry_contract_id: String,
    pub artifact_contract_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationSemanticNode {
    pub semantic_node_id: String,
    pub id: String,
    pub kind: String,
    pub meaning: String,
    pub boundary: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticType {
    pub name: String,
    pub kind: String,
    pub encoded_size: Option<u32>,
    pub fields: Vec<TypedSemanticField>,
    pub tag_width_bytes: Option<u32>,
    pub variants: Vec<TypedSemanticVariant>,
    pub capabilities: Vec<String>,
    /// Source value abilities, separate from Cell lifecycle capabilities.
    /// V9 requires this field even for an empty declared set. Field-derived
    /// validation belongs to the independent checker, not a producer flag.
    pub value_abilities: Vec<String>,
    pub identity_policy: String,
    /// Declared Cell result of a receipt; absent when no Cell result is declared.
    pub claim_output: Option<String>,
    pub shared_contention: bool,
    pub layout_hash: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticField {
    pub name: String,
    pub ty: String,
    pub offset: u32,
    pub width_bytes: Option<u32>,
    /// Explicit table order for the experimental nested Cell codec. Byte
    /// offsets cannot order multiple dynamically sized fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub molecule_field_index: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticVariant {
    pub name: String,
    pub tag: u32,
    pub payload_width_bytes: u32,
    pub fields: Vec<TypedSemanticVariantField>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticVariantField {
    pub index: u32,
    pub ty: String,
    pub offset: u32,
    pub width_bytes: u32,
    pub linear: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticEntry {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zk_origins: Vec<crate::zk_profile::ZkSourceOrigin>,
    pub id: String,
    pub kind: String,
    pub name: String,
    pub params: Vec<TypedSemanticParam>,
    /// Resolved fixed Cell locations. Bounded group collections retain their
    /// separate bounded-operation contract; they are not fixed ordinal Cells.
    pub cell_bindings: Vec<TypedSemanticCellBinding>,
    pub return_type: String,
    pub effects: crate::effect_facts::EffectFacts,
    pub entry_block: u32,
    pub locals: Vec<TypedSemanticLocal>,
    pub blocks: Vec<TypedSemanticBlock>,
    pub borrows: Vec<TypedSemanticBorrow>,
    pub ownership: Vec<TypedSemanticOwnership>,
    pub obligations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticCellBinding {
    pub binding: String,
    pub role: CellBindingRole,
    pub local_id: Option<u32>,
    pub ty: String,
    pub source: CellBindingSource,
    pub ordinal: u32,
    pub membership: CellBindingMembership,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CellBindingRole {
    Input,
    Output,
    ReadOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CellBindingSource {
    Input,
    Output,
    GroupInput,
    GroupOutput,
    CellDep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CellBindingMembership {
    Unproven,
    CurrentTypeGroup,
    CurrentLockGroup,
}

impl TypedSemanticCellBinding {
    pub fn role_id(&self, entry_id: &str) -> String {
        let mut id = format!("role:{entry_id}:{}:{}", self.direction(), self.binding);
        if self.role == CellBindingRole::Output {
            id.push_str(&format!(":output[{}]", self.ordinal));
        }
        if self.source == CellBindingSource::CellDep
            && let Some(local) = self.local_id
        {
            id.push_str(&format!(":local[{local}]"));
        }
        id
    }

    pub fn direction(&self) -> &'static str {
        match self.source {
            CellBindingSource::CellDep => "read-only-dependency",
            CellBindingSource::Output | CellBindingSource::GroupOutput => "output",
            CellBindingSource::Input | CellBindingSource::GroupInput => "input",
        }
    }

    pub fn source_scope(&self) -> &'static str {
        match self.source {
            CellBindingSource::Input | CellBindingSource::Output => "transaction-absolute",
            CellBindingSource::GroupInput | CellBindingSource::GroupOutput => "group-relative",
            CellBindingSource::CellDep => "cell-dep",
        }
    }

    pub fn selector(&self) -> String {
        let source = match self.source {
            CellBindingSource::Input => "input",
            CellBindingSource::Output => "output",
            CellBindingSource::GroupInput => "group-input",
            CellBindingSource::GroupOutput => "group-output",
            CellBindingSource::CellDep => "cell-dep",
        };
        format!("{source}[{}]", self.ordinal)
    }

    pub fn membership_policy(&self) -> &'static str {
        match self.membership {
            CellBindingMembership::Unproven => "unproven",
            CellBindingMembership::CurrentTypeGroup => "current-type-group",
            CellBindingMembership::CurrentLockGroup => "current-lock-group",
        }
    }

    pub fn provenance(&self, entry_id: &str) -> ValueProvenance {
        let field_path = "data".to_string();
        let role = format!("{entry_id}:{}", self.binding);
        match self.source {
            CellBindingSource::Input => ValueProvenance::TransactionInput { selector: self.selector(), field_path },
            CellBindingSource::Output => ValueProvenance::TransactionOutput { selector: self.selector(), field_path },
            CellBindingSource::GroupInput => ValueProvenance::GroupInput { role, ordinal: self.selector(), field_path },
            CellBindingSource::GroupOutput => ValueProvenance::GroupOutput { role, ordinal: self.selector(), field_path },
            CellBindingSource::CellDep => ValueProvenance::CellDep {
                identity_policy: self.membership_policy().to_string(),
                selector: self.selector(),
                field_path,
            },
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticParam {
    pub index: u32,
    pub binding_id: u32,
    pub name: String,
    pub ty: String,
    pub source: String,
    pub mutable: bool,
    pub reference: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticLocal {
    pub id: u32,
    pub source_id: u64,
    pub name: String,
    pub ty: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticBlock {
    pub id: u32,
    #[serde(deserialize_with = "operation_wire::read_operations")]
    pub operations: Vec<TypedSemanticOperation>,
    pub successors: Vec<u32>,
    pub terminator: String,
    pub runtime_error: Option<TypedSemanticRuntimeError>,
}

pub const FAILURE_ABI_SCHEMA: &str = "cellscript-failure-abi-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailureAbi {
    pub schema: String,
    pub assignments: Vec<ProtocolFailureIdentity>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolFailureIdentity {
    pub module: String,
    pub declaration: String,
    pub variant: String,
    pub exit: i8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticRuntimeError {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<ProtocolFailureIdentity>,
    pub code: u64,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticOperation {
    pub index: u32,
    pub opcode: String,
    pub destinations: Vec<u32>,
    pub operands: Vec<TypedSemanticOperand>,
    pub detail: TypedSemanticOperationDetail,
    pub call: Option<TypedSemanticCall>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticOperand {
    pub local: Option<u32>,
    pub ty: String,
    pub constant: Option<TypedSemanticConstant>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum TypedSemanticOperationDetail {
    #[default]
    None,
    AllocatedValue {
        contract: crate::allocated_values::Contract,
        member: Option<u32>,
        operation: crate::allocated_values::Operation,
    },
    ExactRoleSelection {
        contract: crate::cell_selection::Contract,
    },
    ExactRoleRead {
        role: u32,
        read: crate::cell_selection::Read,
    },
    Constant {
        value: TypedSemanticConstant,
    },
    Binding {
        name: String,
    },
    BinaryOperator {
        operator: String,
    },
    UnaryOperator {
        operator: String,
    },
    Field {
        name: String,
    },
    Collection {
        declared_type: String,
    },
    Reference {
        declared_type: String,
    },
    EnumConstruct {
        enum_name: String,
        variant: String,
    },
    EnumTag {
        enum_name: String,
    },
    EnumPayload {
        enum_name: String,
        variant: String,
        field_index: u32,
    },
    Create {
        pattern: TypedSemanticCreatePattern,
    },
    Destroy {
        policy: String,
    },
    CreateUnique {
        pattern: TypedSemanticCreatePattern,
        identity: String,
    },
    ReplaceUnique {
        pattern: TypedSemanticCreatePattern,
        identity: String,
    },
    CellMetadata {
        field: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticCreatePattern {
    pub operation: String,
    pub ty: String,
    pub binding: String,
    pub field_names: Vec<String>,
    pub has_lock: bool,
    pub identity: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case", deny_unknown_fields)]
pub enum TypedSemanticConstant {
    Unit,
    U8(String),
    U16(String),
    U32(String),
    U64(String),
    U128(String),
    Bool(bool),
    Address(String),
    Hash(String),
    Array(Vec<TypedSemanticConstant>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticCall {
    pub target: String,
    pub params: Vec<String>,
    pub return_type: String,
    pub contract: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_failure: Option<TypedSemanticRuntimeError>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticBorrow {
    pub root: String,
    pub path: Vec<String>,
    pub binding: String,
    pub root_type: String,
    pub view_type: String,
    pub start_block: u32,
    pub start_operation: u32,
    pub end_block: Option<u32>,
    pub end_operation: Option<u32>,
    pub escapes: bool,
}

impl TypedSemanticBorrow {
    pub(crate) fn is_empty(&self) -> bool {
        self.end_block == Some(self.start_block) && self.end_operation == Some(self.start_operation)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticOwnership {
    pub binding: String,
    pub ty: String,
    pub operation: String,
    pub initial_state: String,
    pub final_state: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticInstantiation {
    pub kind: String,
    pub module: String,
    pub template: String,
    pub concrete_name: String,
    pub identity: String,
    pub type_arguments: Vec<String>,
    pub lowered_names: Vec<String>,
    pub parameters: Vec<TypedSemanticGenericParameter>,
    pub declaration: TypedSemanticGenericDeclaration,
    pub value_ability_registry_version: u32,
    pub constraints_verified: bool,
    pub fixed_layout_required: bool,
    pub cell_backed_layout_rejected: bool,
    pub identity_includes_phantom_arguments: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticGenericParameter {
    pub name: String,
    pub constraints: Vec<String>,
    pub phantom: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum TypedSemanticGenericDeclaration {
    #[default]
    Unavailable,
    Struct {
        fields: Vec<TypedSemanticGenericField>,
        abilities: Vec<String>,
    },
    Enum {
        variants: Vec<TypedSemanticGenericVariant>,
        abilities: Vec<String>,
    },
    Function {
        params: Vec<TypedSemanticGenericValueParameter>,
        return_type: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticGenericField {
    pub name: String,
    pub ty: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticGenericVariant {
    pub name: String,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSemanticGenericValueParameter {
    pub name: String,
    pub ty: String,
    pub source: String,
    pub mutable: bool,
    pub reference: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoweringEntry {
    pub id: String,
    pub kind: EntryKind,
    pub name: String,
    pub entry_block: String,
    pub params: Vec<TypedParameter>,
    pub return_type: String,
    pub capabilities: Vec<String>,
    pub proof_ids: Vec<String>,
    pub frame_size_bytes: u32,
    pub outgoing_argument_bytes: u32,
    pub typed_blocks: Vec<TypedBlockBinding>,
    /// Feature-specific extension: older deny-unknown-fields checkers reject
    /// bundles using this ABI, while scalar-only v9 records stay byte-identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_result_abi: Option<FixedResultAbi>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixed_result_calls: Vec<FixedResultCall>,
    /// Frame-wide layout shared by all fixed-result call sites in this entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_result_frame: Option<FixedResultFrame>,
}

pub const FIXED_RESULT_ABI_SCHEMA: &str = "cellscript-fixed-struct-result-abi-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedResultAbi {
    pub schema: String,
    pub type_name: String,
    pub width_bytes: u32,
    pub owned_frame_bytes: u32,
    pub hidden_argument_index: u32,
    pub saved_pointer_offset: u32,
    pub save_range: MachineRange,
    pub copy_ranges: Vec<MachineRange>,
    pub copy_sources: Vec<FixedResultSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedResultSource {
    pub source_local: u64,
    pub base_local: u64,
    pub field_offset: u32,
    pub range: MachineRange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedResultCall {
    pub schema: String,
    pub callee: String,
    pub destination_local: u32,
    pub buffer_offset: u32,
    pub width_bytes: u32,
    pub owned_frame_bytes: u32,
    pub hidden_argument_index: u32,
    pub outgoing_stack_bytes: u32,
    pub pointer_slot_offset: u32,
    pub setup_range: MachineRange,
    pub receive_range: MachineRange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scalar_region_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buffer_region_end: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buffers: Vec<FixedResultBuffer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedResultFrame {
    pub scalar_region_bytes: u32,
    pub buffer_region_end: u32,
    pub buffers: Vec<FixedResultBuffer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedResultBuffer {
    pub source_local: u64,
    pub offset: u32,
    pub width_bytes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedBlockBinding {
    pub id: u32,
    pub hash: String,
    pub machine_block_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EntryKind {
    Action,
    Lock,
    Helper,
    Runtime,
    Wrapper,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedParameter {
    pub index: u32,
    pub name: String,
    pub ty: String,
    pub storage: StorageClass,
    pub width_bytes: u32,
    pub alignment_bytes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StorageClass {
    Scalar,
    FixedBytes,
    SchemaPointer,
    Reference,
    Aggregate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoweringBlock {
    pub id: String,
    pub owner_entry: String,
    pub reachable: bool,
    pub lowering_block_id: Option<u32>,
    pub typed_block_hash: Option<String>,
    pub machine_label: Option<String>,
    /// Co-located nested read boundaries that would otherwise be hidden by
    /// the primary CFG label. Names locate code; the checker verifies bytes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nested_read_labels: Vec<String>,
    /// Complete typed Cell-table decoder boundaries, including co-located ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nested_cell_labels: Vec<String>,
    /// Exact nested/fixed successor field comparisons, including co-located ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nested_output_labels: Vec<String>,
    /// Exact-role verification, handle move and read extents. Markers locate
    /// candidate bytes only; typed roles and operands determine the contract.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exact_role_labels: Vec<String>,
    /// Experimental allocated owner initialization boundaries. Names locate
    /// candidate bytes; typed constructors determine the required writes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allocated_init_labels: Vec<String>,
    /// Experimental allocation primitive boundaries. Typed operation inventory
    /// and checked constructor storage determine the required bounded routines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allocated_allocation_labels: Vec<String>,
    /// Experimental arena, descriptor, element and ordered boundaries. These locate candidate
    /// instructions, not evidence that a lifecycle operation is implemented.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allocated_lifecycle_labels: Vec<String>,
    /// Typed transaction-view constructors and aliases, including co-located
    /// boundaries. Actual instructions and typed operands establish provenance.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cell_view_value_labels: Vec<String>,
    pub terminator: MachineTerminator,
    pub range: MachineRange,
    pub byte_digest: String,
    pub frame_size_bytes: u32,
    pub outgoing_argument_bytes: u32,
    pub stack_slots: Vec<StackSlot>,
    pub scratch_register_avoid: Vec<String>,
    pub capabilities: Vec<String>,
    pub proof_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MachineTerminator {
    Fallthrough,
    Jump,
    ConditionalBranch,
    Return,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineRange {
    pub start: u64,
    pub end: u64,
}

impl MachineRange {
    pub fn len(self) -> u64 {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }

    pub fn contains(self, address: u64) -> bool {
        self.start <= address && address < self.end
    }

    pub fn contains_range(self, other: Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StackSlot {
    pub name: String,
    pub offset: u32,
    pub width_bytes: u32,
    pub alignment_bytes: u32,
    pub kind: StorageClass,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoweringEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeKind {
    Fallthrough,
    Jump,
    ConditionalTaken,
    ConditionalFallthrough,
    Call,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProofRecord {
    pub id: String,
    pub entry_id: String,
    pub obligation: String,
    pub evidence_tier: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyscallSite {
    pub block_id: String,
    pub address: u64,
    pub syscall_number: Option<u64>,
    pub contract: String,
    pub source_domain: String,
    pub index_domain: String,
    pub return_code_checked: bool,
    pub buffer_limit_bytes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeErrorExit {
    pub block_id: String,
    pub address: u64,
    pub code: i32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredLimits {
    pub artifact_bytes: u64,
    pub record_bytes: u64,
    pub source_map_bytes: u64,
    pub entries: u32,
    pub blocks: u32,
    pub edges: u32,
    pub instructions: u64,
    pub call_depth: u32,
    pub stack_frame_bytes: u32,
    pub proof_records: u32,
    pub source_map_intervals: u32,
    pub diagnostic_bytes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationClaim {
    pub lowering_record: String,
    pub machine_code: String,
    pub semantic_equivalence: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceArtifactMap {
    pub schema: String,
    pub version: u32,
    pub module: String,
    pub artifact_hash: String,
    pub lowering_record_hash: String,
    pub source_set_hash: String,
    pub source_digest: String,
    pub text_range: MachineRange,
    pub intervals: Vec<SourceMapInterval>,
    pub semantic_mappings: Vec<SemanticSourceMapping>,
    pub coverage_claim: SourceMapCoverageClaim,
}

impl SourceArtifactMap {
    pub fn canonicalize(&mut self) {
        self.intervals.sort_by(|a, b| {
            (a.machine_range.start, a.machine_range.end, &a.block_id, &a.source_path, a.source_start, a.source_end).cmp(&(
                b.machine_range.start,
                b.machine_range.end,
                &b.block_id,
                &b.source_path,
                b.source_start,
                b.source_end,
            ))
        });
        for interval in &mut self.intervals {
            interval.proof_ids.sort();
            interval.proof_ids.dedup();
            interval.runtime_error_codes.sort();
            interval.runtime_error_codes.dedup();
        }
        self.semantic_mappings.sort_by(|left, right| {
            (&left.semantic_node_id, &left.source_path, left.source_start, left.source_end).cmp(&(
                &right.semantic_node_id,
                &right.source_path,
                right.source_start,
                right.source_end,
            ))
        });
        self.semantic_mappings.dedup();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticSourceMapping {
    pub semantic_node_id: String,
    pub source_path: String,
    pub source_start: u32,
    pub source_end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceMapInterval {
    pub source_path: String,
    pub source_start: u32,
    pub source_end: u32,
    pub entry_id: String,
    pub block_id: String,
    pub lowering_block_id: Option<u32>,
    pub machine_range: MachineRange,
    pub proof_ids: Vec<String>,
    pub runtime_error_codes: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceMapCoverageClaim {
    pub mapped_instruction_ranges_only: bool,
    pub complete_text_coverage: bool,
    pub source_semantic_equivalence: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckerBudgets {
    pub schema: String,
    pub artifact_bytes: u64,
    pub record_bytes: u64,
    pub source_map_bytes: u64,
    pub entries: u32,
    pub blocks: u32,
    pub edges: u32,
    pub instructions: u64,
    pub call_depth: u32,
    pub stack_frame_bytes: u32,
    pub proof_records: u32,
    pub source_map_intervals: u32,
    pub diagnostic_bytes: u32,
}

impl Default for CheckerBudgets {
    fn default() -> Self {
        Self {
            schema: CHECKER_POLICY_SCHEMA.to_string(),
            artifact_bytes: 4 * 1024 * 1024,
            record_bytes: 4 * 1024 * 1024,
            source_map_bytes: 4 * 1024 * 1024,
            entries: 2_048,
            blocks: 65_536,
            edges: 262_144,
            instructions: 1_048_576,
            call_depth: 256,
            stack_frame_bytes: 1024 * 1024,
            proof_records: 65_536,
            source_map_intervals: 65_536,
            diagnostic_bytes: 16 * 1024,
        }
    }
}

impl CheckerBudgets {
    pub fn as_declared_limits(&self) -> DeclaredLimits {
        DeclaredLimits {
            artifact_bytes: self.artifact_bytes,
            record_bytes: self.record_bytes,
            source_map_bytes: self.source_map_bytes,
            entries: self.entries,
            blocks: self.blocks,
            edges: self.edges,
            instructions: self.instructions,
            call_depth: self.call_depth,
            stack_frame_bytes: self.stack_frame_bytes,
            proof_records: self.proof_records,
            source_map_intervals: self.source_map_intervals,
            diagnostic_bytes: self.diagnostic_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedArtifactMetadata {
    pub boundary_schema: String,
    pub state: VerifiedArtifactState,
    pub checker_name: String,
    pub checker_version: String,
    pub checker_policy_schema: String,
    pub lowering_record_schema: String,
    pub lowering_record_hash: Option<String>,
    pub source_map_schema: String,
    pub source_map_hash: Option<String>,
    pub source_digest: Option<String>,
    pub core_semantic_id: Option<String>,
    pub entry_contract_id: Option<String>,
    pub artifact_contract_id: Option<String>,
    pub deployable_artifact_id: Option<String>,
    pub verified_bundle_id: Option<String>,
    pub claim: String,
}

impl VerifiedArtifactMetadata {
    pub fn not_requested() -> Self {
        Self { state: VerifiedArtifactState::NotRequested, claim: "compiled".to_owned(), ..Self::default() }
    }
}

impl Default for VerifiedArtifactMetadata {
    fn default() -> Self {
        Self {
            boundary_schema: VERIFIED_ARTIFACT_BOUNDARY_SCHEMA.to_string(),
            state: VerifiedArtifactState::NotEmittedNonElf,
            checker_name: "cellscript-artifact-checker".to_string(),
            checker_version: CHECKER_VERSION.to_string(),
            checker_policy_schema: CHECKER_POLICY_SCHEMA.to_string(),
            lowering_record_schema: LOWERING_RECORD_SCHEMA.to_string(),
            lowering_record_hash: None,
            source_map_schema: SOURCE_MAP_SCHEMA.to_string(),
            source_map_hash: None,
            source_digest: None,
            core_semantic_id: None,
            entry_contract_id: None,
            artifact_contract_id: None,
            deployable_artifact_id: None,
            verified_bundle_id: None,
            claim: "unverified".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VerifiedArtifactState {
    Emitted,
    NotEmittedNonElf,
    NotRequested,
}
