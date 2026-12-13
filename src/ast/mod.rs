mod calls;
mod context_view;
mod identity;
mod lifecycle;
mod lineage;
mod open_handle;
pub(crate) mod semantic_shape;
mod specialization;
mod type_application;
mod unsigned_bound;
mod witness_view;
pub(crate) use calls::visit_calls_in_stmts;
pub(crate) use calls::{collect_call_names_from_expr, collect_call_names_from_stmts, replace_relation_inner_exprs};
pub use context_view::ContextView;
pub use identity::DeclarationIdentity;
pub(crate) use lifecycle::validate_pool_assignments;
pub use lifecycle::LifecycleStmt;
pub(crate) use lineage::action_core_input_binding_names;
pub use open_handle::{OpenHandleClass, OpenHandleType};
pub use specialization::{DefinitionOrigin, SpecializationKind, SpecializationOrigin};
pub(crate) use type_application::render_type_designation;
pub use type_application::{TypeApplication, TypeArgument};
pub use unsigned_bound::{BoundExpr, BoundOp, BoundPolicy, BoundReference, UnsignedBound};
pub(crate) use witness_view::MAX_WITNESS_BYTES_VIEW;

use crate::error::Span;
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone)]
pub struct Module {
    pub failure_abi: Vec<FailureDeclaration>,
    pub name: String,
    pub items: Vec<Item>,
    /// Generic source declarations retained by monomorphization for public
    /// interface emission. Semantic phases continue to consume `items`, which
    /// contains only concrete executable declarations.
    pub interface_templates: Vec<Item>,
    /// Compiler-owned provenance for local and imported concrete specializations.
    pub specializations: std::sync::Arc<BTreeMap<String, SpecializationOrigin>>,
    /// Source visibility for named top-level items. The current source contract keeps the
    /// historical public default so old sources do not silently change.
    pub visibilities: BTreeMap<String, Visibility>,
    pub span: Span,
}

impl Module {
    pub fn visibility_of(&self, name: &str) -> Visibility {
        self.visibilities.get(name).copied().unwrap_or(Visibility::ImplicitPublic)
    }

    pub(crate) fn allows_argument_labels(&self, name: &str) -> bool {
        if let Some(origin) = self.specializations.get(name) {
            return origin.template.module == self.name && self.visibility_of(&origin.template.name) == Visibility::Private;
        }
        self.visibility_of(name) == Visibility::Private
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Visibility {
    ImplicitPublic,
    Public,
    Package,
    Private,
}

impl Visibility {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ImplicitPublic => "implicit-public",
            Self::Public => "public",
            Self::Package => "public(package)",
            Self::Private => "private",
        }
    }

    pub const fn is_exported(self) -> bool {
        matches!(self, Self::ImplicitPublic | Self::Public)
    }
}

#[derive(Debug, Clone)]
pub enum Item {
    /// Source-only policy with named bounds, normalized before specialization.
    BoundPolicy(BoundPolicy),
    DataShape(DataShapeDef),
    Collections(CollectionsDef),
    CellRoles(CellRolesDef),
    Resource(ResourceDef),
    Shared(SharedDef),
    Receipt(ReceiptDef),
    Struct(StructDef),
    Flow(FlowDef),
    Invariant(InvariantDef),
    Const(ConstDef),
    Enum(EnumDef),
    Action(ActionDef),
    Function(FnDef),
    Lock(LockDef),
    Use(UseStmt),
}

impl Item {
    pub fn type_parameters(&self) -> &[TypeParam] {
        match self {
            Self::Struct(definition) => &definition.type_params,
            Self::Enum(definition) => &definition.type_params,
            Self::Function(definition) => &definition.type_params,
            _ => &[],
        }
    }

    pub fn is_specialization(&self) -> bool {
        match self {
            Self::Struct(definition) => definition.origin == DefinitionOrigin::Specialization,
            Self::Enum(definition) => definition.origin == DefinitionOrigin::Specialization,
            Self::Function(definition) => definition.origin == DefinitionOrigin::Specialization,
            _ => false,
        }
    }

    pub fn name(&self) -> Option<&str> {
        match self {
            Self::BoundPolicy(def) => Some(def.name()),
            Self::DataShape(def) => Some(&def.name),
            Self::Collections(def) => Some(&def.name),
            Self::CellRoles(def) => Some(&def.name),
            Self::Resource(def) => Some(&def.name),
            Self::Shared(def) => Some(&def.name),
            Self::Receipt(def) => Some(&def.name),
            Self::Struct(def) => Some(&def.name),
            Self::Invariant(def) => Some(&def.name),
            Self::Const(def) => Some(&def.name),
            Self::Enum(def) => Some(&def.name),
            Self::Action(def) => Some(&def.name),
            Self::Function(def) => Some(&def.name),
            Self::Lock(def) => Some(&def.name),
            Self::Flow(_) | Self::Use(_) => None,
        }
    }
}

/// Source policy catalog, separate from executable Cell values. Field names
/// and authority remain structured until schema resolution and elaboration.
#[derive(Debug, Clone)]
pub struct CellRolesDef<B = u32> {
    pub name: String,
    pub limits: CellRoleLimits<B>,
    pub roles: Vec<NamedCellRole<B>>,
    pub span: Span,
}

/// Reusable bounded codec shape. This declaration is transparent after
/// elaboration: its name does not introduce a new wire format or owned value.
#[derive(Debug, Clone)]
pub struct DataShapeDef<B = u32> {
    pub name: String,
    pub element: Type,
    pub limits: DataShapeLimits<B>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct DataShapeLimits<B = u32> {
    pub items: B,
    pub payload_bytes: B,
    pub encoded_bytes: B,
}

/// Invocation-local allocation policy and named owned collections. The arena
/// budget includes retired allocations; these declarations are not wire types.
#[derive(Debug, Clone)]
pub struct CollectionsDef<B = u32> {
    pub name: String,
    pub bytes: B,
    pub allocations: B,
    pub members: Vec<CollectionMember<B>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CollectionMember<B = u32> {
    pub name: String,
    pub kind: ValueCollectionKind,
    pub items: B,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ValueCollectionKind {
    Vec(Type),
    OrderedMap { key: Type, value: Type },
    OrderedSet(Type),
}

#[derive(Debug, Clone)]
pub struct CellRoleLimits<B = u32> {
    pub input_scan: B,
    pub output_scan: B,
    pub selected_per_side: B,
    pub aggregate_bytes: B,
}

#[derive(Debug, Clone)]
pub struct NamedCellRole<B = u32> {
    pub name: String,
    pub schema: Type,
    pub type_hash: [u8; 32],
    pub lock_hash: [u8; 32],
    pub identity_field: String,
    pub authority: CellRoleAuthority,
    pub correspondence: CellRoleCorrespondence,
    /// Inclusive count intervals, written `min..=max` in source.
    pub inputs: (B, B),
    pub outputs: (B, B),
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellRoleAuthority {
    Observe,
    LocalType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellRoleCorrespondence {
    Preserve,
    Create,
    Burn,
    Merge(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct ResourceDef {
    pub name: String,
    pub type_id: Option<TypeIdentity>,
    pub identity: IdentityPolicy,
    pub default_hash_type: Option<HashTypeDecl>,
    pub capacity_floor: Option<CapacityFloorDecl>,
    pub capabilities: Vec<Capability>,
    pub fields: Vec<Field>,
    pub validity: Option<ValidityBlock>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct SharedDef {
    pub name: String,
    pub type_id: Option<TypeIdentity>,
    pub identity: IdentityPolicy,
    pub default_hash_type: Option<HashTypeDecl>,
    pub capacity_floor: Option<CapacityFloorDecl>,
    pub capabilities: Vec<Capability>,
    pub fields: Vec<Field>,
    pub validity: Option<ValidityBlock>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ReceiptDef {
    pub name: String,
    pub type_id: Option<TypeIdentity>,
    pub identity: IdentityPolicy,
    pub default_hash_type: Option<HashTypeDecl>,
    pub capacity_floor: Option<CapacityFloorDecl>,
    pub claim_output: Option<Type>,
    pub capabilities: Vec<Capability>,
    pub fields: Vec<Field>,
    pub validity: Option<ValidityBlock>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub origin: DefinitionOrigin,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub abilities: Vec<ValueAbility>,
    pub type_id: Option<TypeIdentity>,
    pub default_hash_type: Option<HashTypeDecl>,
    pub capacity_floor: Option<CapacityFloorDecl>,
    pub fields: Vec<Field>,
    pub validity: Option<ValidityBlock>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ValidityBlock {
    pub predicates: Vec<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeIdentity {
    pub value: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashTypeDecl {
    pub value: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapacityFloorDecl {
    pub shannons: u64,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ConstDef {
    pub name: String,
    pub ty: Type,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub origin: DefinitionOrigin,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub abilities: Vec<ValueAbility>,
    pub variants: Vec<EnumVariant>,
    pub span: Span,
}

/// A source-level generic value parameter. Value constraints are deliberately
/// separate from Cell lifecycle capabilities: satisfying `copy` does not grant
/// authority to create, consume, replace, or destroy a Cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeParam {
    /// Source spelling only; machine interfaces always use expanded constraints.
    pub uses_fixed_value_profile: bool,
    pub name: String,
    pub constraints: Vec<ValueAbility>,
    pub phantom: bool,
    pub span: Span,
}

/// Closed value-property vocabulary used by generic declarations and
/// instantiation checks. These properties describe local values and layouts;
/// they never stand in for [`Capability`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ValueAbility {
    Copy,
    Drop,
    Store,
    Fixed,
    Serializable,
    NonLinear,
    Cell,
}

impl ValueAbility {
    pub const REGISTRY_VERSION: u32 = 1;
    pub const FIXED_VALUE_PROFILE_NAME: &'static str = "fixed_value";
    pub const FIXED_VALUE_PROFILE: [Self; 6] = [Self::Copy, Self::Drop, Self::Store, Self::Fixed, Self::Serializable, Self::NonLinear];

    pub const ALL: [Self; 7] = [Self::Copy, Self::Drop, Self::Store, Self::Fixed, Self::Serializable, Self::NonLinear, Self::Cell];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Drop => "drop",
            Self::Store => "store",
            Self::Fixed => "fixed",
            Self::Serializable => "serializable",
            Self::NonLinear => "non_linear",
            Self::Cell => "cell",
        }
    }

    pub fn from_source_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|ability| ability.as_str() == name)
    }

    pub fn is_fixed_value_profile(abilities: &[Self]) -> bool {
        let mut canonical = abilities.to_vec();
        canonical.sort_unstable();
        canonical == Self::FIXED_VALUE_PROFILE
    }
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<Type>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StateFieldPath {
    pub base: String,
    pub field: String,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StateTransition {
    pub from: String,
    pub to: String,
    pub action: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FlowDef {
    pub name: Option<String>,
    pub target: StateFieldPath,
    pub initial_states: Vec<String>,
    pub terminal_states: Vec<String>,
    pub transitions: Vec<StateTransition>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    // v0.14 compat capability (Destroy is a protocol verb, prefer consume+burn kernel effects)
    Store,
    Destroy,
    // v0.15 kernel effect capabilities
    Create,
    Consume,
    Replace,
    Burn,
    Relock,
    RetargetType,
    ReadRef,
}

impl Capability {
    /// Version of the closed CellScript capability vocabulary.
    pub const REGISTRY_VERSION: u32 = 1;

    /// Canonical capability order used by parser-facing tools and metadata.
    pub const ALL: [Capability; 9] = [
        Self::Store,
        Self::Create,
        Self::Consume,
        Self::Destroy,
        Self::Replace,
        Self::Burn,
        Self::Relock,
        Self::RetargetType,
        Self::ReadRef,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Store => "store",
            Self::Destroy => "destroy",
            Self::Create => "create",
            Self::Consume => "consume",
            Self::Replace => "replace",
            Self::Burn => "burn",
            Self::Relock => "relock",
            Self::RetargetType => "retarget_type",
            Self::ReadRef => "read_ref",
        }
    }

    pub fn from_source_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|capability| capability.as_str() == name)
    }

    /// Returns true if this capability is a v0.14-era protocol verb
    /// that is not allowed in `--primitive-strict=0.15` mode.
    pub fn is_protocol_verb(self) -> bool {
        matches!(self, Self::Destroy)
    }

    /// Map a protocol capability to its kernel effect equivalents.
    pub fn kernel_effects(self) -> Vec<Capability> {
        match self {
            Self::Destroy => vec![Self::Consume, Self::Burn],
            other => vec![other],
        }
    }

    pub const fn registry_index(self) -> usize {
        match self {
            Self::Store => 0,
            Self::Create => 1,
            Self::Consume => 2,
            Self::Destroy => 3,
            Self::Replace => 4,
            Self::Burn => 5,
            Self::Relock => 6,
            Self::RetargetType => 7,
            Self::ReadRef => 8,
        }
    }

    pub fn canonical_names() -> Vec<String> {
        Self::ALL.into_iter().map(|capability| capability.as_str().to_string()).collect()
    }
}

/// Closed lifecycle operations whose authority is derived from a capability
/// set rather than from one same-named source token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CapabilityOperation {
    Destroy,
    ReplaceUnique,
}

impl CapabilityOperation {
    /// Version of the closed operation-to-capability entailment relation.
    pub const ENTAILMENT_VERSION: u32 = 1;

    pub const ALL: [CapabilityOperation; 2] = [Self::Destroy, Self::ReplaceUnique];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Destroy => "destroy",
            Self::ReplaceUnique => "replace_unique",
        }
    }

    pub fn required_capabilities(self) -> Vec<Capability> {
        match self {
            Self::Destroy => vec![Capability::Consume, Capability::Burn],
            Self::ReplaceUnique => vec![Capability::Replace],
        }
    }

    pub const fn requires_identity_preservation(self) -> bool {
        matches!(self, Self::ReplaceUnique)
    }

    pub fn evaluate(self, provided: &std::collections::HashSet<Capability>) -> CapabilityEntailment {
        let required = self.required_capabilities();
        let legacy_destroy = self == Self::Destroy && provided.contains(&Capability::Destroy);
        let mut entailed =
            required.iter().copied().filter(|capability| provided.contains(capability) || legacy_destroy).collect::<Vec<_>>();
        entailed.sort_by_key(|capability| capability.registry_index());
        let missing = required.iter().copied().filter(|capability| !entailed.contains(capability)).collect();
        CapabilityEntailment { required, entailed, missing, legacy_destroy }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityEntailment {
    pub required: Vec<Capability>,
    pub entailed: Vec<Capability>,
    pub missing: Vec<Capability>,
    pub legacy_destroy: bool,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct InvariantDef {
    pub name: String,
    pub trigger: Option<String>,
    pub scope: Option<String>,
    pub reads: Vec<AggregateTarget>,
    pub aggregates: Vec<AggregateInvariant>,
    pub quantifiers: Vec<BoundedQuantifier>,
    pub asserts: Vec<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundedQuantifierKind {
    ForAll,
    Count,
}

#[derive(Debug, Clone)]
pub struct BoundedQuantifier {
    pub kind: BoundedQuantifierKind,
    pub role: Option<String>,
    pub binding: Option<String>,
    pub range: AggregateTarget,
    pub predicates: Vec<Expr>,
    pub relation: Option<AggregateRelation>,
    pub expected: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggregateInvariantKind {
    Sum,
    Conserved,
    Delta,
    Distinct,
    Singleton,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggregateRelation {
    Lt,
    Le,
    Eq,
    Ge,
    Gt,
}

/// Closed transaction/source view vocabulary used by invariants and aggregate
/// targets. `SelectedCells` represents the bare `Type.field` aggregate form;
/// `TypeIdentity` represents the singleton `type_id` target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceView {
    Input,
    Output,
    GroupInput,
    GroupOutput,
    CellDep,
    HeaderDep,
    WitnessArgs,
    LockArgs,
    SelectedCells,
    TypeIdentity,
}

impl SourceView {
    pub const TRANSACTION_VIEWS: [Self; 8] = [
        Self::Input,
        Self::Output,
        Self::GroupInput,
        Self::GroupOutput,
        Self::CellDep,
        Self::HeaderDep,
        Self::WitnessArgs,
        Self::LockArgs,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Input => "inputs",
            Self::Output => "outputs",
            Self::GroupInput => "group_inputs",
            Self::GroupOutput => "group_outputs",
            Self::CellDep => "cell_deps",
            Self::HeaderDep => "header_deps",
            Self::WitnessArgs => "witness",
            Self::LockArgs => "lock_args",
            Self::SelectedCells => "selected_cells",
            Self::TypeIdentity => "type_id",
        }
    }

    pub fn from_source_name(name: &str) -> Option<Self> {
        match name {
            "input" | "inputs" => Some(Self::Input),
            "output" | "outputs" => Some(Self::Output),
            "group_input" | "group_inputs" => Some(Self::GroupInput),
            "group_output" | "group_outputs" => Some(Self::GroupOutput),
            "cell_dep" | "cell_deps" => Some(Self::CellDep),
            "header_dep" | "header_deps" => Some(Self::HeaderDep),
            "witness" | "witness_args" => Some(Self::WitnessArgs),
            "lock_args" => Some(Self::LockArgs),
            "selected_cells" => Some(Self::SelectedCells),
            "type_id" => Some(Self::TypeIdentity),
            _ => None,
        }
    }

    pub const fn aggregate_scope(self) -> Option<&'static str> {
        match self {
            Self::GroupInput | Self::GroupOutput => Some("group"),
            Self::Input | Self::Output => Some("transaction"),
            _ => None,
        }
    }

    pub const fn quantifier_role(self) -> Option<&'static str> {
        match self {
            Self::Input | Self::GroupInput => Some("input"),
            Self::Output | Self::GroupOutput => Some("output"),
            Self::CellDep => Some("cell_dep"),
            Self::SelectedCells => Some("cell"),
            _ => None,
        }
    }

    pub const fn proof_plan_read(self) -> Option<&'static str> {
        match self {
            Self::Input => Some("input"),
            Self::Output => Some("output"),
            Self::GroupInput => Some("group_input"),
            Self::GroupOutput => Some("group_output"),
            Self::CellDep => Some("cell_dep"),
            Self::HeaderDep => Some("header_dep"),
            Self::WitnessArgs => Some("witness"),
            Self::LockArgs => Some("lock_args"),
            Self::SelectedCells | Self::TypeIdentity => None,
        }
    }
}

/// Typed target shared by invariant read declarations and aggregate operands.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AggregateTarget {
    pub source: SourceView,
    pub type_name: Option<String>,
    pub type_args: Vec<Type>,
    pub field: Option<String>,
}

impl AggregateTarget {
    pub fn type_and_field(&self) -> Option<(&str, &str)> {
        Some((self.type_name.as_deref()?, self.field.as_deref()?))
    }
}

impl fmt::Display for AggregateTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.source {
            SourceView::SelectedCells => {
                if let Some(type_name) = &self.type_name {
                    formatter.write_str(&render_type_designation(type_name, &self.type_args))?;
                } else {
                    formatter.write_str(self.source.as_str())?;
                }
            }
            SourceView::TypeIdentity => formatter.write_str(self.source.as_str())?,
            source => {
                formatter.write_str(source.as_str())?;
                if let Some(type_name) = &self.type_name {
                    write!(formatter, "<{}>", render_type_designation(type_name, &self.type_args))?;
                }
            }
        }
        if let Some(field) = &self.field {
            write!(formatter, ".{field}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct AggregateInvariant {
    pub kind: AggregateInvariantKind,
    pub target: AggregateTarget,
    pub scope: String,
    pub argument: Option<String>,
    pub relation: Option<AggregateRelation>,
    pub rhs: Option<AggregateTarget>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ActionDef {
    pub name: String,
    pub params: Vec<Param>,
    pub return_type: Option<Type>,
    pub outputs: Vec<ActionOutput>,
    pub state_edges: Vec<ActionStateEdge>,
    pub body: Vec<Stmt>,
    pub scheduler_hint: Option<SchedulerHint>,
    /// Source-order audits and references to lifecycle statements in `body`.
    /// Executable source expressions have a single owner in the shared body.
    /// Parsed entries always carry this record; it does not select an artifact
    /// context, coordinate system, coverage promise or entry ABI.
    pub next_surface: Option<NextEntrySurface>,
    pub doc_comment: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct NextEntrySurface {
    pub audits: Vec<NextAudit>,
    pub body_items: Vec<NextBodyItem>,
    pub dispositions: Vec<NextDisposition>,
}

#[derive(Debug, Clone)]
pub struct NextAudit {
    pub name: String,
    pub evidence: NextAuditEvidence,
    pub subject: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextAuditEvidence {
    ExternalPolicy,
}

#[derive(Debug, Clone)]
pub enum NextDisposition {
    Replace(NextReplacement),
    Lifecycle(NextLifecycleOccurrence),
}

#[derive(Debug, Clone)]
pub struct NextLifecycleOccurrence {
    pub statement_index: usize,
    pub policy_index: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ResolvedDisposition<'a> {
    Replace(&'a ReplaceRelation),
    Pool(&'a NextPool),
    Retire(&'a NextRetirement),
    Fresh(&'a NextFreshOutput),
}

impl NextDisposition {
    pub(crate) fn resolve<'a>(&self, body: &'a [Stmt]) -> Option<ResolvedDisposition<'a>> {
        match self {
            Self::Replace(value) => value.relation(body).map(ResolvedDisposition::Replace),
            Self::Lifecycle(value) => statement_dispositions(body.get(value.statement_index)?)
                .into_iter()
                .filter(|value| !matches!(value, ResolvedDisposition::Replace(_)))
                .nth(value.policy_index),
        }
    }

    pub(crate) fn for_statement(statement_index: usize, statement: &Stmt) -> Vec<Self> {
        let mut relation_index = 0;
        let mut policy_index = 0;
        statement_dispositions(statement)
            .into_iter()
            .map(|value| match value {
                ResolvedDisposition::Replace(_) => {
                    let value = Self::Replace(NextReplacement { statement_index, relation_index });
                    relation_index += 1;
                    value
                }
                _ => {
                    let value = Self::Lifecycle(NextLifecycleOccurrence { statement_index, policy_index });
                    policy_index += 1;
                    value
                }
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct NextReplacement {
    /// The sole source relation is an Expr::ReplaceRelation in ActionDef::body.
    /// Keeping an index avoids a second expression tree becoming stale during
    /// semantic rewriting and specialization.
    pub statement_index: usize,
    pub relation_index: usize,
}

impl NextReplacement {
    pub(crate) fn relation<'a>(&self, body: &'a [Stmt]) -> Option<&'a ReplaceRelation> {
        statement_replace_relations(body.get(self.statement_index)?).get(self.relation_index).copied()
    }
}

/// Structural occurrence traversal of a shared source statement. These are
/// references to the original AST, never rendered/reparsed expression text.
pub(crate) fn statement_replace_relations(statement: &Stmt) -> Vec<&ReplaceRelation> {
    statement_dispositions(statement)
        .into_iter()
        .filter_map(|value| match value {
            ResolvedDisposition::Replace(value) => Some(value),
            _ => None,
        })
        .collect()
}

pub(crate) fn statement_dispositions(statement: &Stmt) -> Vec<ResolvedDisposition<'_>> {
    fn statements<'a>(body: &'a [Stmt], found: &mut Vec<ResolvedDisposition<'a>>) {
        for statement in body {
            visit_statement(statement, found);
        }
    }
    fn visit_statement<'a>(statement: &'a Stmt, found: &mut Vec<ResolvedDisposition<'a>>) {
        match statement {
            Stmt::Lifecycle(value) => {
                found.push(value.resolved());
                for value in value.value_exprs() {
                    expression(value, found);
                }
            }
            Stmt::Let(value) => expression(&value.value, found),
            Stmt::Expr(value) | Stmt::Discard(value) => expression(value, found),
            Stmt::Return(value) => {
                if let Some(value) = &value.value {
                    expression(value, found);
                }
            }
            Stmt::If(value) => {
                expression(&value.condition, found);
                statements(&value.then_branch, found);
                if let Some(body) = &value.else_branch {
                    statements(body, found);
                }
            }
            Stmt::For(value) => {
                expression(&value.iterable, found);
                statements(&value.body, found);
            }
            Stmt::While(value) => {
                expression(&value.condition, found);
                statements(&value.body, found);
            }
            Stmt::Borrow(value) => statements(&value.body, found),
            Stmt::Break(_) | Stmt::Continue(_) => {}
        }
    }
    fn expression<'a>(value: &'a Expr, found: &mut Vec<ResolvedDisposition<'a>>) {
        match value {
            Expr::ReplaceRelation(value) => {
                found.push(ResolvedDisposition::Replace(value));
                for value in value.value_exprs() {
                    expression(value, found);
                }
            }
            Expr::Block(body) => statements(body, found),
            Expr::If(value) => {
                expression(&value.condition, found);
                expression(&value.then_branch, found);
                expression(&value.else_branch, found);
            }
            Expr::Match(value) => {
                expression(&value.expr, found);
                for arm in &value.arms {
                    expression(&arm.value, found);
                }
            }
            Expr::Assign(value) => {
                expression(&value.target, found);
                expression(&value.value, found);
            }
            Expr::Binary(value) => {
                expression(&value.left, found);
                expression(&value.right, found);
            }
            Expr::Unary(value) => expression(&value.expr, found),
            Expr::Call(value) => {
                expression(&value.func, found);
                for argument in &value.args {
                    expression(argument, found);
                }
            }
            Expr::FieldAccess(value) => expression(&value.expr, found),
            Expr::Index(value) => {
                expression(&value.expr, found);
                expression(&value.index, found);
            }
            Expr::Create(value) => {
                for (_, field) in &value.fields {
                    expression(field, found);
                }
                if let Some(lock) = &value.lock {
                    expression(lock, found);
                }
            }
            Expr::Consume(value) => expression(&value.expr, found),
            Expr::Destroy(value) => expression(&value.expr, found),
            Expr::Claim(value) => expression(&value.receipt, found),
            Expr::Settle(value) => expression(&value.expr, found),
            Expr::CreateUnique(value) => {
                for (_, field) in &value.fields {
                    expression(field, found);
                }
                if let Some(lock) = &value.lock {
                    expression(lock, found);
                }
            }
            Expr::ReplaceUnique(value) => {
                expression(&value.expr, found);
                for (_, field) in &value.fields {
                    expression(field, found);
                }
            }
            Expr::Assert(value) => {
                expression(&value.condition, found);
                expression(&value.message, found);
            }
            Expr::Require(value) => {
                expression(&value.condition, found);
                if let Some(message) = &value.message {
                    expression(message, found);
                }
            }
            Expr::RequireBlock(value) => {
                for value in &value.expressions {
                    expression(value, found);
                }
            }
            Expr::Tuple(values) | Expr::Array(values) => {
                for value in values {
                    expression(value, found);
                }
            }
            Expr::Cast(value) => expression(&value.expr, found),
            Expr::Range(value) => {
                expression(&value.start, found);
                expression(&value.end, found);
            }
            Expr::StructInit(value) => {
                for value in value.value_exprs() {
                    expression(value, found);
                }
            }
            Expr::StdlibCall(value) => {
                for value in &value.args {
                    expression(value, found);
                }
            }
            Expr::Integer(_)
            | Expr::Bool(_)
            | Expr::String(_)
            | Expr::ByteString(_)
            | Expr::Identifier(_)
            | Expr::ReadRef(_)
            | Expr::Preserve(_) => {}
        }
    }
    let mut found = Vec::new();
    visit_statement(statement, &mut found);
    found
}

/// Syntactically certain verifier failure. This describes only explicit
/// fail-closed control flow, not arbitrary predicates or business assumptions.
pub(crate) fn expression_fails_closed(expression: &Expr) -> bool {
    match expression {
        Expr::Require(value) => matches!(value.condition.as_ref(), Expr::Bool(false)),
        Expr::RequireBlock(value) => value.expressions.iter().any(|value| matches!(value, Expr::Bool(false))),
        Expr::Block(body) => statements_fail_closed(body),
        Expr::If(value) => {
            expression_fails_closed(&value.condition)
                || expression_fails_closed(&value.then_branch) && expression_fails_closed(&value.else_branch)
        }
        Expr::Match(value) => {
            expression_fails_closed(&value.expr)
                || !value.arms.is_empty() && value.arms.iter().all(|arm| expression_fails_closed(&arm.value))
        }
        _ => false,
    }
}

pub(crate) fn statements_fail_closed(body: &[Stmt]) -> bool {
    for statement in body {
        if statement_fails_closed(statement) {
            return true;
        }
        if matches!(statement, Stmt::Return(_)) {
            return false;
        }
    }
    false
}

pub(crate) fn statement_fails_closed(statement: &Stmt) -> bool {
    match statement {
        Stmt::Expr(value) | Stmt::Discard(value) => expression_fails_closed(value),
        Stmt::Let(value) => expression_fails_closed(&value.value),
        Stmt::Return(value) => value.value.as_ref().is_some_and(expression_fails_closed),
        Stmt::If(value) => {
            expression_fails_closed(&value.condition)
                || statements_fail_closed(&value.then_branch)
                    && value.else_branch.as_ref().is_some_and(|body| statements_fail_closed(body))
        }
        Stmt::Borrow(value) => statements_fail_closed(&value.body),
        _ => false,
    }
}

/// Source order for an entry. Executable statements live once in its body.
#[derive(Debug, Clone, Copy)]
pub enum NextBodyItem {
    Statement(usize),
    Audit(usize),
}

#[derive(Debug, Clone)]
pub struct NextPool {
    pub name: String,
    pub ty: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub data_fields: Vec<NextPoolField>,
    pub output_locks: Vec<(String, ReplaceLockTreatment)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct NextPoolField {
    pub span: Span,
    pub field: String,
    pub treatment: NextPoolFieldTreatment,
}

#[derive(Debug, Clone)]
pub enum NextPoolFieldTreatment {
    /// Require the sum of this numeric field over all declared inputs to equal
    /// the sum over all declared outputs.
    Conserve,
    /// Check an exact initializer expression for every declared output.
    Set(Vec<(String, Expr)>),
}

#[derive(Debug, Clone)]
pub struct NextRetirement {
    pub input: String,
    pub absence_policy: DestructionPolicy,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct NextFreshOutput {
    pub output: String,
    pub ty: String,
    pub data_fields: Vec<(String, Expr)>,
    /// None requests the resolved Cell declaration's policy, including its
    /// explicit/default non-unique policy. This differs from an explicit
    /// `Some(IdentityPolicy::None)` request.
    pub identity: Option<IdentityPolicy>,
    pub lock: ReplaceLockTreatment,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ActionOutput {
    pub name: String,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ActionStateEdge {
    pub path: StateFieldPath,
    pub to_path: StateFieldPath,
    pub from: String,
    pub to: String,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FnDef {
    pub origin: DefinitionOrigin,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub params: Vec<Param>,
    pub return_type: Option<Type>,
    pub body: Vec<Stmt>,
    pub doc_comment: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct LockDef {
    pub name: String,
    pub params: Vec<Param>,
    pub return_type: Type,
    pub body: Vec<Stmt>,
    /// Source-only marker retained by the Edition 2027 preview frontend.
    /// Semantic lowering continues through the shared checked Lock path.
    pub next_surface: Option<NextLockSurface>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct NextLockSurface {
    pub audits: Vec<NextAudit>,
    pub body_items: Vec<NextBodyItem>,
}

#[derive(Debug, Clone)]
pub struct UseStmt {
    pub module_path: Vec<String>,
    pub imports: Vec<UseImport>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct UseImport {
    pub name: String,
    pub alias: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: Type,
    pub is_mut: bool,
    pub is_ref: bool,
    pub is_read_ref: bool,
    pub source: ParamSource,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamSource {
    Default,
    Input,
    Output,
    Protected,
    Witness,
    LockArgs,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    U8,
    U16,
    U32,
    I32,
    U64,
    U128,
    Bool,
    Unit,
    Address,
    Hash,
    Array(Box<Type>, usize),
    /// Source-only bound, normalized before concrete semantic admission.
    ArrayBound(Box<Type>, UnsignedBound),
    Tuple(Vec<Type>),
    Named(String),
    Applied(Box<TypeApplication<Type>>),
    /// Invocation-local checked catalog result. Source type syntax cannot
    /// construct this description or supply it through a declaration.
    Selection(Box<cellscript_artifact_checker::cell_selection::SelectionType>),
    Ref(Box<Type>),
    MutRef(Box<Type>),
}

impl Type {
    pub fn applied(constructor: impl Into<String>, arguments: Vec<TypeArgument<Type>>) -> Self {
        Self::Applied(Box::new(TypeApplication::new(constructor, arguments)))
    }
    pub fn application(&self) -> Option<&TypeApplication<Type>> {
        match self {
            Self::Applied(application) => Some(application),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoundedCollectionKind {
    CellSet,
    List,
}

impl BoundedCollectionKind {
    pub fn constructor(self) -> &'static str {
        match self {
            Self::CellSet => "BoundedCellSet",
            Self::List => "BoundedList",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BoundedCollectionType<T = Type> {
    pub kind: BoundedCollectionKind,
    pub element_type: T,
    pub max_elements: usize,
}

impl<T> BoundedCollectionType<T> {
    pub fn from_application(application: &TypeApplication<T>) -> Option<Self>
    where
        T: Clone,
    {
        let kind = match application.constructor.as_str() {
            "BoundedCellSet" => BoundedCollectionKind::CellSet,
            "BoundedList" => BoundedCollectionKind::List,
            _ => return None,
        };
        let [TypeArgument::Type(element_type), TypeArgument::UnsignedConstant(maximum)] = application.arguments.as_slice() else {
            return None;
        };
        Some(Self { kind, element_type: element_type.clone(), max_elements: usize::try_from(*maximum).ok()? })
    }

    pub fn map_element<U>(&self, map: impl FnOnce(&T) -> U) -> BoundedCollectionType<U> {
        BoundedCollectionType { kind: self.kind, element_type: map(&self.element_type), max_elements: self.max_elements }
    }

    pub fn render(&self, render: impl FnOnce(&T) -> String) -> String {
        format!("{}<{}, {}>", self.kind.constructor(), render(&self.element_type), self.max_elements)
    }
}

pub fn parse_bounded_collection_type(ty: &Type) -> Option<BoundedCollectionType> {
    BoundedCollectionType::from_application(ty.application()?)
}

#[derive(Debug, Clone)]
pub enum Stmt {
    /// A complete lifecycle policy at its actual structured control-flow site.
    Lifecycle(Box<LifecycleStmt>),
    Let(LetStmt),
    /// A final value expression; the parser never infers a discard from a newline.
    Expr(Expr),
    /// An explicitly discarded value or a structured statement expression.
    Discard(Expr),
    Return(ReturnStmt),
    If(IfStmt),
    For(ForStmt),
    While(WhileStmt),
    Break(LoopControlStmt),
    Continue(LoopControlStmt),
    Borrow(BorrowStmt),
}

impl Stmt {
    pub fn span(&self) -> Span {
        match self {
            Self::Lifecycle(value) => value.span(),
            Self::Let(value) => value.span,
            Self::Return(value) => value.span,
            Self::If(value) => value.span,
            Self::For(value) => value.span,
            Self::While(value) => value.span,
            Self::Break(value) | Self::Continue(value) => value.span,
            Self::Borrow(value) => value.span,
            Self::Expr(value) | Self::Discard(value) => value.span(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingPattern {
    Name(String),
    Tuple(Vec<BindingPattern>),
    Wildcard,
    Record(MatchPattern),
    Required(MatchPattern),
}

#[derive(Debug, Clone)]
pub struct LetStmt {
    pub pattern: BindingPattern,
    pub ty: Option<Type>,
    pub value: Expr,
    pub is_mut: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ReturnStmt {
    pub value: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct IfStmt {
    pub condition: Expr,
    pub then_branch: Vec<Stmt>,
    pub else_branch: Option<Vec<Stmt>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ForStmt {
    pub label: Option<String>,
    pub pattern: BindingPattern,
    pub iterable: Expr,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct WhileStmt {
    pub label: Option<String>,
    pub condition: Expr,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct LoopControlStmt {
    pub label: Option<String>,
    pub span: Span,
}

/// Compile-time-only read-only view of a linear root.
///
/// The binding is deliberately represented as a statement-scoped marker rather
/// than a first-class source type: it has no layout, ABI, or serializable form.
#[derive(Debug, Clone)]
pub struct BorrowStmt {
    pub root: String,
    pub path: Vec<String>,
    pub binding: String,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Expr {
    Integer(u128),
    Bool(bool),
    String(String),
    ByteString(Vec<u8>),
    Identifier(String),
    Assign(AssignExpr),
    Binary(BinaryExpr),
    Unary(UnaryExpr),
    Call(CallExpr),
    FieldAccess(FieldAccessExpr),
    Index(IndexExpr),
    Create(CreateExpr),
    Consume(ConsumeExpr),
    Destroy(DestroyExpr),
    ReadRef(ReadRefExpr),
    Claim(ClaimExpr),
    Settle(SettleExpr),
    CreateUnique(CreateUniqueExpr),
    ReplaceUnique(ReplaceUniqueExpr),
    Assert(AssertExpr),
    Require(RequireExpr),
    RequireBlock(RequireBlockExpr),
    Preserve(PreserveExpr),
    ReplaceRelation(ReplaceRelation),
    Block(Vec<Stmt>),
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    If(IfExpr),
    Cast(CastExpr),
    Range(RangeExpr),
    StructInit(StructInitExpr),
    Match(MatchExpr),
    StdlibCall(StdlibCallExpr),
}

impl Expr {
    pub(crate) fn negated_integer_magnitude(&self) -> Option<u128> {
        let Self::Unary(unary) = self else { return None };
        match (unary.op, unary.expr.as_ref()) {
            (UnaryOp::Neg, Self::Integer(magnitude)) => Some(*magnitude),
            _ => None,
        }
    }

    /// Return the source span of this expression.
    pub fn span(&self) -> Span {
        match self {
            Expr::Integer(_) => Span::default(), // primitives carry no span
            Expr::Bool(_) => Span::default(),
            Expr::String(_) => Span::default(),
            Expr::ByteString(_) => Span::default(),
            Expr::Identifier(_) => Span::default(),
            Expr::Assign(e) => e.span,
            Expr::Binary(e) => e.span,
            Expr::Unary(e) => e.span,
            Expr::Call(e) => e.span,
            Expr::FieldAccess(e) => e.span,
            Expr::Index(e) => e.span,
            Expr::Create(e) => e.span,
            Expr::Consume(e) => e.span,
            Expr::Destroy(e) => e.span,
            Expr::ReadRef(e) => e.span,
            Expr::Claim(e) => e.span,
            Expr::Settle(e) => e.span,
            Expr::CreateUnique(e) => e.span,
            Expr::ReplaceUnique(e) => e.span,
            Expr::Assert(e) => e.span,
            Expr::Require(e) => e.span,
            Expr::RequireBlock(e) => e.span,
            Expr::Preserve(e) => e.span,
            Expr::ReplaceRelation(e) => e.span,
            Expr::Block(_) => Span::default(),
            Expr::Tuple(_) => Span::default(),
            Expr::Array(_) => Span::default(),
            Expr::If(e) => e.span,
            Expr::Cast(e) => e.span,
            Expr::Range(e) => e.span,
            Expr::StructInit(e) => e.span,
            Expr::Match(e) => e.span,
            Expr::StdlibCall(e) => e.span,
        }
    }
}

pub(crate) fn checked_negative_i32(magnitude: u128) -> Option<i32> {
    let magnitude = i64::try_from(magnitude).ok()?;
    i32::try_from(-magnitude).ok()
}

#[derive(Debug, Clone)]
pub struct AssignExpr {
    pub target: Box<Expr>,
    pub op: AssignOp,
    pub value: Box<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    AddAssign,
}

#[derive(Debug, Clone)]
pub struct BinaryExpr {
    pub op: BinaryOp,
    pub left: Box<Expr>,
    pub right: Box<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

impl BinaryOp {
    pub(crate) const fn short_circuit_value(self) -> Option<bool> {
        match self {
            Self::And => Some(false),
            Self::Or => Some(true),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct UnaryExpr {
    pub op: UnaryOp,
    pub expr: Box<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    Ref,
    Deref,
}

#[derive(Debug, Clone)]
pub struct CallExpr {
    pub func: Box<Expr>,
    pub type_args: Vec<Type>,
    pub args: Vec<Expr>,
    pub arg_spans: Vec<Span>,
    /// Source labels in declaration order. Positional and generated calls have none.
    pub arg_labels: Vec<(String, Span)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FieldAccessExpr {
    pub expr: Box<Expr>,
    pub field: String,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct IndexExpr {
    pub expr: Box<Expr>,
    pub index: Box<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CreateExpr {
    pub target: Option<String>,
    pub ty: String,
    pub fields: Vec<(String, Expr)>,
    pub lock: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ConsumeExpr {
    pub expr: Box<Expr>,
    pub span: Span,
}

/// Cell identity policy for resource/shared/receipt declarations.
/// In v0.15, identity is a first-class primitive policy across
/// create, replace, and destroy flows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum IdentityPolicy {
    /// No identity tracking (default)
    #[default]
    None,
    /// CKB TYPE_ID based identity
    CkbTypeId,
    /// Field-based identity (e.g., identity field(id))
    Field(String),
    /// Script args based identity
    ScriptArgs,
    /// Singleton type identity (one cell per type script)
    SingletonType,
}

impl IdentityPolicy {
    pub(crate) fn semantic_label(&self) -> String {
        match self {
            Self::None => "none".into(),
            Self::CkbTypeId => "ckb-type-id".into(),
            Self::Field(field) => format!("field:{field}"),
            Self::ScriptArgs => "script-args".into(),
            Self::SingletonType => "singleton-type".into(),
        }
    }
}

/// Destruction policy for the `destroy` expression.
/// In v0.15, bare `destroy` is deprecated in favor of explicit policies
/// that specify how the verifier proves destruction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestructionPolicy {
    /// Bare `destroy cell` — legacy v0.14 compat, same as SingletonType
    Default,
    /// `destroy_singleton_type(cell)` — proves absence of same-TypeHash output
    SingletonType,
    /// `destroy_unique(cell, identity = type_id)` — uses TYPE_ID to identify cell
    Unique { identity: String },
    /// `destroy_instance(cell, identity_field = id)` — identifies by specific field
    Instance { identity_field: String },
    /// `burn_amount(cell, field = amount)` requests a quantity delta proof,
    /// currently runtime-required; it never substitutes output absence.
    BurnAmount { field: String },
}

#[derive(Debug, Clone)]
pub struct DestroyExpr {
    pub expr: Box<Expr>,
    pub policy: DestructionPolicy,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ReadRefExpr {
    pub ty: String,
    pub type_args: Vec<Type>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ClaimExpr {
    pub receipt: Box<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct SettleExpr {
    pub expr: Box<Expr>,
    pub span: Span,
}

/// Assert expression.
#[derive(Debug, Clone)]
pub struct AssertExpr {
    pub condition: Box<Expr>,
    pub message: Box<Expr>,
    pub span: Span,
}

/// One typed, nonzero signed exit in an explicitly declared failure ABI.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProtocolFailure {
    pub module: String,
    pub name: String,
    pub variant: String,
    pub exit: i8,
}

impl ProtocolFailure {
    pub fn qualified_name(&self) -> String {
        format!("{}::{}::{}", self.module, self.name, self.variant)
    }
    pub fn code(&self) -> u64 {
        u64::from(self.exit as u8)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureDeclaration {
    pub name: String,
    pub variants: Vec<ProtocolFailure>,
}

/// Lock/action failure requirement expression.
#[derive(Debug, Clone)]
pub struct RequireExpr {
    pub failure: Option<ProtocolFailure>,
    pub condition: Box<Expr>,
    pub message: Option<Box<Expr>>,
    pub span: Span,
}

impl RequireExpr {
    /// Only the direct, hash-bound, returning verifier has a child status
    /// that may select a protocol failure. EXEC replaces the caller.
    pub(crate) fn child_verifier(&self) -> Option<&CallExpr> {
        self.failure.as_ref()?;
        let Expr::Call(call) = self.condition.as_ref() else { return None };
        matches!(call.func.as_ref(), Expr::Identifier(name) if name == "ckb::trusted_spawn_wait_cell_dep_hex4").then_some(call)
    }
}

/// Anonymous require block: `require { expr; expr; }`
/// Desugars into independent atomic `require` statements.
#[derive(Debug, Clone)]
pub struct RequireBlockExpr {
    pub expressions: Vec<Expr>,
    pub span: Span,
}

/// Preserve sugar: `preserve output from input { field1, field2 }`
/// Desugars into `require output.field1 == input.field1; require output.field2 == input.field2;`
#[derive(Debug, Clone)]
pub struct PreserveExpr {
    pub output_name: String,
    pub input_name: String,
    pub fields: Vec<String>,
    pub span: Span,
}

/// Authoring successor relation: `replace before -> after { ... }`.
///
/// A relation-local one-to-one successor over two bound Cell parameters. The
/// declaration is the sole authority for its checks: data treatments expand
/// exhaustively against the resolved concrete schema, and the lock, capacity
/// and identity treatments map onto the checked cell-metadata equalities.
/// IR lowering elaborates the relation into the same consume, equality and
/// output-binding instructions as the spelled-out lifecycle operations; the
/// node itself is retained for formatting, diagnostics and relation records.
#[derive(Debug, Clone)]
pub struct ReplaceRelation {
    pub before: String,
    pub after: String,
    pub data: ReplaceDataTreatment,
    pub lock: ReplaceLockTreatment,
    pub capacity: ReplaceCapacityTreatment,
    pub type_script: ReplaceTypeScriptTreatment,
    pub span: Span,
}

/// Every field of the concrete schema must appear in exactly one treatment.
#[derive(Debug, Clone)]
pub enum ReplaceDataTreatment {
    /// `data { first = same, second = expr, }` lists every field.
    Fields(Vec<ReplaceFieldTreatment>),
    /// `data = same` or `data = same except { field = expr, }` expands against the schema.
    SameExcept(Vec<(String, Expr)>),
}

#[derive(Debug, Clone)]
pub enum ReplaceFieldTreatment {
    /// `field = same` preserves the field verbatim.
    Same(String),
    /// `f = expr` — the listed field must equal the expression.
    Assign(String, Expr),
}

/// Omission cannot silently release the lock constraint, so a treatment is
/// required. Address and complete Script-hash targets remain distinct in the
/// AST so later phases cannot silently mix the two authorization domains.
#[derive(Debug, Clone)]
pub enum ReplaceLockTreatment {
    /// `lock = same` — the complete output Lock Script hash is preserved.
    Same,
    /// `lock = exact(expr)` — the successor is created with this lock.
    Exact(Box<Expr>),
    /// `lock = exact_hash(expr)` — the successor is created with the complete
    /// Lock Script hash represented by a `ScriptHash` value.
    ExactHash(Box<Expr>),
}

#[derive(Debug, Clone, Copy)]
pub enum ReplaceCapacityTreatment {
    /// `capacity = same` — exact capacity equality.
    Same,
}

#[derive(Debug, Clone, Copy)]
pub enum ReplaceTypeScriptTreatment {
    /// `type_script = same` — preserves the complete Type Script hash.
    Same,
}

impl ReplaceRelation {
    /// The lock target expression, when the successor is created explicitly.
    pub fn lock_expr(&self) -> Option<&Expr> {
        match &self.lock {
            ReplaceLockTreatment::Exact(lock) | ReplaceLockTreatment::ExactHash(lock) => Some(lock),
            ReplaceLockTreatment::Same => None,
        }
    }

    /// Every value expression inside the data and lock treatments.
    pub fn value_exprs(&self) -> Vec<&Expr> {
        let mut inner = Vec::new();
        if let Some(lock) = self.lock_expr() {
            inner.push(lock);
        }
        match &self.data {
            ReplaceDataTreatment::Fields(treatments) => {
                for treatment in treatments {
                    if let ReplaceFieldTreatment::Assign(_, value) = treatment {
                        inner.push(value);
                    }
                }
            }
            ReplaceDataTreatment::SameExcept(assigned) => {
                for (_, value) in assigned {
                    inner.push(value);
                }
            }
        }
        inner
    }
}

#[derive(Debug, Clone)]
pub struct IfExpr {
    pub condition: Box<Expr>,
    pub then_branch: Box<Expr>,
    pub else_branch: Box<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CastExpr {
    pub expr: Box<Expr>,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct RangeExpr {
    pub start: Box<Expr>,
    pub end: Box<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructInitExpr {
    pub ty: String,
    pub type_args: Vec<Type>,
    pub base: Option<Box<Expr>>,
    pub fields: Vec<(String, Expr)>,
    pub span: Span,
}

impl StructInitExpr {
    pub(crate) fn value_exprs(&self) -> impl Iterator<Item = &Expr> {
        self.base.iter().map(Box::as_ref).chain(self.fields.iter().map(|(_, value)| value))
    }
}

#[derive(Debug, Clone)]
pub struct MatchExpr {
    pub expr: Box<Expr>,
    pub arms: Vec<MatchArm>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: MatchPattern,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchPattern {
    Integer(u128),
    Wildcard,
    Binding(String),
    Tuple(Vec<MatchPattern>),
    Struct { path: String, fields: Vec<(String, MatchPattern)>, rest: bool },
    Variant { path: String, fields: Vec<MatchPattern> },
    Or(Vec<MatchPattern>),
}

impl fmt::Display for MatchPattern {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Integer(value) => value.fmt(formatter),
            Self::Wildcard => formatter.write_str("_"),
            Self::Binding(name) => formatter.write_str(name),
            Self::Tuple(items) => write!(formatter, "({})", items.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")),
            Self::Struct { path, fields, rest } => {
                let mut fields = fields
                    .iter()
                    .map(|(name, pattern)| {
                        if matches!(pattern, MatchPattern::Binding(binding) if binding == name) {
                            name.clone()
                        } else {
                            format!("{}: {}", name, pattern)
                        }
                    })
                    .collect::<Vec<_>>();
                if *rest {
                    fields.push("..".into());
                }
                write!(formatter, "{} {{ {} }}", path, fields.join(", "))
            }
            Self::Variant { path, fields } if fields.is_empty() => formatter.write_str(path),
            Self::Variant { path, fields } => {
                write!(formatter, "{}({})", path, fields.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "))
            }
            Self::Or(patterns) => write!(formatter, "{}", patterns.iter().map(ToString::to_string).collect::<Vec<_>>().join(" | ")),
        }
    }
}

pub use cellscript_artifact_checker::effect_facts::EffectFacts;

/// Stdlib call expression: `std::namespace::name(args)` or `std::namespace::name(args) { field1, field2 }`
///
/// Each stdlib pattern has a canonical expansion into core CellScript.
/// Constraint patterns expand to `require` constraints or canonical verifier metadata checks.
/// Lifecycle patterns expand to `consume` plus explicit output and verifier constraints.
#[derive(Debug, Clone)]
pub struct StdlibCallExpr {
    pub namespace: String,
    pub name: String,
    pub args: Vec<Expr>,
    /// Optional preserve-style field list for lifecycle patterns
    pub preserve_fields: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct SchedulerHint {
    pub parallelizable: bool,
    pub estimated_cycles: u64,
}

/// `create_unique::<T>(identity = ckb_type_id) { ... } with_lock(addr)`
/// Identity-aware cell creation that enforces TYPE_ID or other identity rules.
#[derive(Debug, Clone)]
pub struct CreateUniqueExpr {
    /// Optional declared action-output binding selected by the native
    /// Edition 2027 frontend. Legacy `create_unique` expressions leave this
    /// unset and retain their historical create-order correspondence.
    pub target: Option<String>,
    pub ty: String,
    pub type_args: Vec<Type>,
    pub fields: Vec<(String, Expr)>,
    pub lock: Option<Box<Expr>>,
    /// An omitted request derives the unique policy from the resolved schema.
    pub identity: Option<IdentityPolicy>,
    pub span: Span,
}

/// `replace_unique::<T>(identity = ckb_type_id) { ... }`
/// Identity-aware cell replacement that enforces identity preservation.
#[derive(Debug, Clone)]
pub struct ReplaceUniqueExpr {
    pub expr: Box<Expr>,
    pub ty: String,
    pub type_args: Vec<Type>,
    pub fields: Vec<(String, Expr)>,
    /// An omitted request derives the unique policy from the resolved schema.
    pub identity: Option<IdentityPolicy>,
    pub span: Span,
}
