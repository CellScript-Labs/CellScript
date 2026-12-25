//! Deterministic source-level monomorphization for the 0.25 value-generic
//! kernel.
//!
//! The backend intentionally remains concrete: templates are validated and
//! specialized before type checking and IR lowering. This keeps generic
//! substitution, value abilities, phantom identity, and recursion budgets out
//! of the trusted code-generation path.

use crate::ast::*;
use crate::error::{CompileError, Result, Span};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const MONO_MARKER: &str = "__mono__";
pub(crate) const MAX_GENERIC_INSTANTIATIONS: usize = 256;
const MAX_GENERIC_NESTING: usize = 32;
const MAX_MONOMORPH_NAME_BYTES: usize = 1024;

type TemplateKind = SpecializationKind;

#[derive(Debug, Clone)]
struct Instantiation {
    kind: TemplateKind,
    base: String,
    args: Vec<Type>,
    span: Span,
}

#[derive(Debug, Clone)]
pub(crate) struct ExternalGenericItem {
    pub(crate) local_name: String,
    pub(crate) owner_module: String,
    pub(crate) source_name: String,
    pub(crate) item: Item,
    pub(crate) owner_bindings: std::sync::Arc<BTreeMap<String, DeclarationIdentity>>,
}

#[derive(Debug, Clone)]
pub(crate) struct SeedInstantiation {
    pub(crate) base: String,
    pub(crate) args: Vec<Type>,
    pub(crate) span: Span,
    /// Argument types materialized in yet another module: the owner of this
    /// seed cannot resolve them locally, so the requester forwards the
    /// derived ability evidence plus the defining owner and concrete name.
    /// The independent artifact checker re-derives every ability claim from
    /// the emitted bundle; this annotation only unblocks the producer pass.
    pub(crate) foreign_arguments: Vec<ForeignSeedArgument>,
}

#[derive(Debug, Clone)]
pub(crate) struct ForeignSeedArgument {
    pub(crate) local_name: String,
    pub(crate) owner_module: String,
    pub(crate) owner_concrete_name: String,
    pub(crate) origin: Option<SpecializationOrigin>,
    pub(crate) fields: Vec<Type>,
    pub(crate) kind: SpecializationKind,
    pub(crate) abilities: Vec<ValueAbility>,
}

impl ForeignSeedArgument {
    pub(crate) fn import_alias(&self) -> Option<String> {
        let qualified = format!("{}::{}", self.owner_module, self.owner_concrete_name);
        if self.local_name == qualified {
            // The semantic argument remains qualified. Its closure import has
            // an ordinary identifier, independent of the requester's alias.
            Some(format!("__cellscript_type_{}", hex::encode(qualified.as_bytes())))
        } else {
            (self.local_name != self.owner_concrete_name).then(|| self.local_name.clone())
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ExternalInstantiationRequest {
    pub(crate) owner_module: String,
    pub(crate) source_name: String,
    pub(crate) local_concrete_name: String,
    pub(crate) owner_concrete_name: String,
    pub(crate) seed: SeedInstantiation,
}

#[derive(Debug, Clone)]
pub(crate) struct MonomorphizeOutput {
    pub(crate) module: Module,
    pub(crate) external_requests: Vec<ExternalInstantiationRequest>,
    /// Cross-owner concrete names this module's emitted items reference. The
    /// orchestrator turns each into a use-import so later phases resolve it.
    pub(crate) foreign_imports: Vec<ForeignSeedArgument>,
}

#[derive(Debug, Clone)]
struct ExternalOrigin {
    owner_module: String,
    source_name: String,
    kind: TemplateKind,
    owner_bindings: std::sync::Arc<BTreeMap<String, DeclarationIdentity>>,
}

#[derive(Default)]
struct RewriteContext {
    /// Generic base name to the only concrete instantiation seen in the
    /// current callable. Match patterns may omit their type arguments when
    /// this mapping is unambiguous.
    applied_types: HashMap<String, Option<String>>,
    bindings: HashMap<String, Type>,
}

impl RewriteContext {
    fn record_applied_type(&mut self, base: &str, concrete: &str) {
        self.applied_types
            .entry(base.to_string())
            .and_modify(|current| {
                if current.as_deref() != Some(concrete) {
                    *current = None;
                }
            })
            .or_insert_with(|| Some(concrete.to_string()));
    }

    fn concrete_type(&self, base: &str) -> Option<&str> {
        self.applied_types.get(base).and_then(Option::as_deref)
    }

    fn bind_pattern(&mut self, pattern: &BindingPattern, ty: &Type) {
        match (pattern, ty) {
            (BindingPattern::Name(name), ty) => {
                self.bindings.insert(name.clone(), ty.clone());
            }
            (BindingPattern::Tuple(patterns), Type::Tuple(items)) if patterns.len() == items.len() => {
                for (pattern, item) in patterns.iter().zip(items) {
                    self.bind_pattern(pattern, item);
                }
            }
            _ => {}
        }
    }
}

struct Monomorphizer<'a> {
    wire: crate::wire::Schemas<'a>,
    bound_resolver: &'a crate::resolve::ModuleResolver,
    bound_scope: String,
    module_name: String,
    origins: BTreeMap<String, SpecializationOrigin>,
    data_shapes: HashMap<String, DataShapeDef>,
    structs: HashMap<String, StructDef>,
    enums: HashMap<String, EnumDef>,
    functions: HashMap<String, FnDef>,
    concrete_struct_abilities: HashMap<String, Vec<ValueAbility>>,
    concrete_enum_abilities: HashMap<String, Vec<ValueAbility>>,
    concrete_struct_fields: HashMap<String, Vec<Type>>,
    concrete_enum_fields: HashMap<String, Vec<Type>>,
    concrete_type_owners: HashMap<String, DeclarationIdentity>,
    ambiguous_bindings: std::sync::Arc<BTreeSet<String>>,
    cell_types: HashSet<String>,
    pending: BTreeMap<String, Instantiation>,
    emitted: HashSet<String>,
    external_origins: HashMap<String, ExternalOrigin>,
    external_requests: BTreeMap<String, ExternalInstantiationRequest>,
    foreign_imports: Vec<ForeignSeedArgument>,
}

/// Replace every reachable generic template in one module with deterministic
/// concrete specializations.
#[cfg(test)]
pub fn monomorphize(module: &Module) -> Result<Module> {
    monomorphize_for_edition(module, crate::CellScriptEdition::Edition2027)
}

/// Apply the current source contract to generic declaration admission.
pub fn monomorphize_for_edition(module: &Module, edition: crate::CellScriptEdition) -> Result<Module> {
    let resolver = standalone_bound_resolver(module)?;
    let normalized = crate::source_bounds::resolve_policies(module, &resolver)?;
    let module = &normalized;
    let mut monomorphizer = Monomorphizer::new(module, edition, &resolver)?;
    monomorphizer.run(module)
}

/// In-memory documents have no workspace resolver. Reuse the same constant
/// scope in the editor even when a draft expression cannot be expanded yet.
pub(crate) fn standalone_bound_resolver(module: &Module) -> Result<crate::resolve::ModuleResolver> {
    let mut resolver = crate::resolve::ModuleResolver::new();
    // Size constants need the defining module's record declarations. Keep
    // a local declaration shadowing the builtin visible to bound lookup.
    let mut constant_scope = module.clone();
    let mut calls = HashSet::new();
    for item in &module.items {
        if let Item::Const(def) = item {
            collect_call_names_from_expr(&def.value, &mut calls);
        }
    }
    let uses_sizes = calls.contains(crate::wire::SIZE);
    constant_scope.items.retain(|item| {
        matches!(item, Item::Const(_) | Item::Use(_))
            || (uses_sizes && (matches!(item, Item::Struct(_)) || item.name() == Some(crate::wire::SIZE)))
    });
    constant_scope.interface_templates.clear();
    resolver.register_module(constant_scope)?;
    Ok(resolver)
}

pub(crate) fn monomorphize_with_project_context(
    module: &Module,
    external_items: &[ExternalGenericItem],
    seeds: &[SeedInstantiation],
    edition: crate::CellScriptEdition,
    ambiguous_bindings: std::sync::Arc<BTreeSet<String>>,
    bound_resolver: &crate::resolve::ModuleResolver,
) -> Result<MonomorphizeOutput> {
    let normalized = crate::source_bounds::resolve_policies(module, bound_resolver)?;
    let module = &normalized;
    let mut monomorphizer = Monomorphizer::new(module, edition, bound_resolver)?;
    monomorphizer.ambiguous_bindings = ambiguous_bindings;
    monomorphizer.register_external_items(external_items)?;
    monomorphizer.seed(seeds)?;
    let module = monomorphizer.run(module)?;
    Ok(MonomorphizeOutput {
        module,
        external_requests: monomorphizer.external_requests.into_values().collect(),
        foreign_imports: monomorphizer.foreign_imports,
    })
}

/// Collect retained generic argument dependencies before executable IR. Applied
/// arguments are traversed as nodes; generated labels are never decoded.
pub(crate) fn specialization_type_dependencies(
    name: &str,
    origins: &BTreeMap<String, SpecializationOrigin>,
) -> Result<BTreeSet<String>> {
    fn collect(ty: &Type, origins: &BTreeMap<String, SpecializationOrigin>, names: &mut BTreeSet<String>, depth: usize) -> Result<()> {
        if depth > MAX_GENERIC_NESTING {
            return Err(CompileError::without_span("specialization identity exceeds the generic nesting bound"));
        }
        match ty {
            Type::Named(name) => {
                names.insert(render_type_identity(ty, origins));
                if let Some(origin) = origins.get(name) {
                    names.insert(name.clone());
                    for argument in &origin.arguments {
                        collect(argument, origins, names, depth + 1)?;
                    }
                }
            }
            Type::Applied(application) => {
                names.insert(render_type_identity(ty, origins));
                for argument in application.arguments.iter().filter_map(TypeArgument::as_type) {
                    collect(argument, origins, names, depth + 1)?;
                }
            }
            Type::Array(inner, _) | Type::Ref(inner) | Type::MutRef(inner) => collect(inner, origins, names, depth + 1)?,
            Type::Tuple(items) => {
                for item in items {
                    collect(item, origins, names, depth + 1)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut names = BTreeSet::new();
    if let Some(origin) = origins.get(name) {
        for argument in &origin.arguments {
            collect(argument, origins, &mut names, 0)?;
        }
    }
    Ok(names)
}

/// Versioned metadata is a text boundary. Validate a supplied label by encoding
/// its independently supplied arguments; never recover arguments from the label.
pub(crate) fn encode_wire_specialization(template: &str, arguments: &[String]) -> Result<String> {
    if arguments.iter().any(|argument| argument.len() > MAX_MONOMORPH_NAME_BYTES) {
        return Err(generic_budget_error("metadata specialization argument exceeds the identity byte bound", Span::default()));
    }
    let types = arguments
        .iter()
        .map(|argument| {
            parse_type_repr(argument).ok_or_else(|| CompileError::without_span("invalid generic argument syntax in metadata"))
        })
        .collect::<Result<Vec<_>>>()?;
    monomorph_name(template, &types, &BTreeMap::new(), Span::default())
}

pub(crate) fn specialization_argument_texts(arguments: &[Type], origins: &BTreeMap<String, SpecializationOrigin>) -> Vec<String> {
    arguments.iter().map(|ty| render_type_identity(ty, origins)).collect()
}

/// Derive the abilities guaranteed by a generic value declaration's field
/// contract. Type parameters contribute only their declared constraints, so
/// the result is stable before any concrete monomorphization is selected.
pub(crate) fn derive_template_value_abilities<'a>(
    params: &[TypeParam],
    fields: impl IntoIterator<Item = &'a Type>,
) -> Vec<ValueAbility> {
    let constraints = params
        .iter()
        .map(|param| (param.name.as_str(), param.constraints.iter().copied().collect::<HashSet<_>>()))
        .collect::<HashMap<_, _>>();
    let mut fields = fields.into_iter().peekable();
    let Some(first) = fields.next() else {
        return ValueAbility::FIXED_VALUE_PROFILE.to_vec();
    };
    let mut derived = guaranteed_template_type_abilities(first, &constraints);
    for field in fields {
        let field_abilities = guaranteed_template_type_abilities(field, &constraints);
        derived.retain(|ability| field_abilities.contains(ability));
    }
    derived.remove(&ValueAbility::Cell);
    let mut derived = derived.into_iter().collect::<Vec<_>>();
    derived.sort_unstable();
    derived
}

fn guaranteed_template_type_abilities(ty: &Type, constraints: &HashMap<&str, HashSet<ValueAbility>>) -> HashSet<ValueAbility> {
    let fixed_value = || ValueAbility::FIXED_VALUE_PROFILE.into_iter().collect();
    match ty {
        Type::U8
        | Type::U16
        | Type::U32
        | Type::I32
        | Type::U64
        | Type::U128
        | Type::Bool
        | Type::Unit
        | Type::Address
        | Type::Hash => fixed_value(),
        Type::Array(item, _) | Type::ArrayBound(item, _) => guaranteed_template_type_abilities(item, constraints),
        Type::Tuple(items) => {
            let mut items = items.iter();
            let Some(first) = items.next() else {
                return fixed_value();
            };
            let mut abilities = guaranteed_template_type_abilities(first, constraints);
            for item in items {
                let item_abilities = guaranteed_template_type_abilities(item, constraints);
                abilities.retain(|ability| item_abilities.contains(ability));
            }
            abilities
        }
        Type::Ref(_) | Type::MutRef(_) => [ValueAbility::Copy, ValueAbility::Drop, ValueAbility::NonLinear].into_iter().collect(),
        Type::Named(name) => constraints.get(name.as_str()).cloned().unwrap_or_else(|| match name.as_str() {
            "usize" | "isize" => fixed_value(),
            "String" | "Vec" => {
                [ValueAbility::Copy, ValueAbility::Drop, ValueAbility::Store, ValueAbility::Serializable, ValueAbility::NonLinear]
                    .into_iter()
                    .collect()
            }
            _ => HashSet::new(),
        }),
        // Applications must be admitted before their concrete layout can
        // guarantee abilities; an outer spelling supplies no evidence.
        Type::Applied(_) | Type::Selection(_) => HashSet::new(),
    }
}

impl<'bounds> Monomorphizer<'bounds> {
    fn register_qualified_value_bindings(&mut self) {
        for (name, owner) in self.concrete_type_owners.clone() {
            if self.origins.contains_key(&name) {
                continue;
            }
            let qualified = format!("{}::{}", owner.module, owner.name);
            self.concrete_type_owners.entry(qualified.clone()).or_insert(owner);
            if let Some(abilities) = self.concrete_struct_abilities.get(&name).cloned() {
                self.concrete_struct_abilities.entry(qualified.clone()).or_insert(abilities);
            }
            if let Some(abilities) = self.concrete_enum_abilities.get(&name).cloned() {
                self.concrete_enum_abilities.entry(qualified.clone()).or_insert(abilities);
            }
            if let Some(fields) = self.concrete_struct_fields.get(&name).cloned() {
                self.concrete_struct_fields.entry(qualified.clone()).or_insert(fields);
            }
            if let Some(fields) = self.concrete_enum_fields.get(&name).cloned() {
                self.concrete_enum_fields.entry(qualified).or_insert(fields);
            }
        }
    }

    /// Preserve unambiguous argument spellings, including existing V0 domains.
    /// Conflicting scope bindings use explicit declaration coordinates; equal
    /// local labels cannot collapse different argument owners.
    fn external_argument(&self, ty: &Type, bindings: Option<&BTreeMap<String, DeclarationIdentity>>) -> Type {
        match ty {
            Type::Named(name) if !self.origins.contains_key(name) => match self.concrete_type_owners.get(name) {
                Some(owner)
                    if self.ambiguous_bindings.contains(name)
                        || bindings.and_then(|bindings| bindings.get(name)).is_some_and(|binding| binding != owner) =>
                {
                    Type::Named(format!("{}::{}", owner.module, owner.name))
                }
                _ => ty.clone(),
            },
            Type::Array(inner, length) => Type::Array(Box::new(self.external_argument(inner, bindings)), *length),
            Type::Tuple(items) => Type::Tuple(items.iter().map(|ty| self.external_argument(ty, bindings)).collect()),
            Type::Ref(inner) => Type::Ref(Box::new(self.external_argument(inner, bindings))),
            Type::MutRef(inner) => Type::MutRef(Box::new(self.external_argument(inner, bindings))),
            Type::Applied(application)
                if !matches!(
                    application.constructor.as_str(),
                    "Commitment" | "Opening" | "ScriptHandle" | "VerifierHandle" | "InstanceScriptHandle" | "WitnessBytesView"
                ) =>
            {
                Type::Applied(Box::new(application.map_types(|ty| self.external_argument(ty, bindings))))
            }
            _ => ty.clone(),
        }
    }

    fn new(
        module: &'bounds Module,
        _edition: crate::CellScriptEdition,
        bound_resolver: &'bounds crate::resolve::ModuleResolver,
    ) -> Result<Self> {
        let mut this = Self {
            wire: crate::wire::Schemas::new(module),
            bound_resolver,
            bound_scope: module.name.clone(),
            module_name: module.name.clone(),
            origins: (*module.specializations).clone(),
            data_shapes: HashMap::new(),
            structs: HashMap::new(),
            enums: HashMap::new(),
            functions: HashMap::new(),
            concrete_struct_abilities: HashMap::new(),
            concrete_enum_abilities: HashMap::new(),
            concrete_struct_fields: HashMap::new(),
            concrete_enum_fields: HashMap::new(),
            concrete_type_owners: HashMap::new(),
            ambiguous_bindings: Default::default(),
            cell_types: HashSet::new(),
            pending: BTreeMap::new(),
            emitted: HashSet::new(),
            external_origins: HashMap::new(),
            external_requests: BTreeMap::new(),
            foreign_imports: Vec::new(),
        };
        let option = builtin_option_template();
        this.enums.insert(option.name.clone(), option);

        for item in &module.items {
            if matches!(item, Item::Struct(def) if def.name == "Option") || matches!(item, Item::Enum(def) if def.name == "Option") {
                return Err(generic_declaration_error("type name 'Option' is reserved by the CellScript prelude", item_span(item)));
            }
            if let Some(name) = item_decl_name(item).filter(|name| name.contains(MONO_MARKER)) {
                return Err(generic_declaration_error(
                    format!("top-level name '{}' contains the compiler-reserved monomorphization marker", name),
                    item_span(item),
                ));
            }
            if let Some(name) = item_decl_name(item).filter(|name| {
                matches!(
                    *name,
                    crate::script_handle_contract::OPEN_SCRIPT_HANDLE_TYPE
                        | crate::script_handle_contract::OPEN_VERIFIER_HANDLE_TYPE
                        | crate::script_handle_contract::INSTANCE_SCRIPT_HANDLE_TYPE
                )
            }) {
                return Err(generic_declaration_error(
                    format!("top-level name '{}' is reserved for the compatible-open handle surface (#28 H2)", name),
                    item_span(item),
                ));
            }
            let mut normalized_item = item.clone();
            crate::source_bounds::normalize_declaration_types(&mut normalized_item, &module.name, bound_resolver)?;
            match &normalized_item {
                Item::DataShape(def) => {
                    if primitive_type_name(&def.name).is_some()
                        || matches!(
                            def.name.as_str(),
                            "Vec" | "Map" | "Set" | "Option" | "Result" | "NestedValues" | "NestedBytesView" | "NestedRecordView"
                        )
                    {
                        return Err(CompileError::new("data_shape name is reserved by the prelude", def.span));
                    }
                    if this.data_shapes.insert(def.name.clone(), def.clone()).is_some() {
                        return Err(CompileError::new(format!("duplicate data_shape '{}'", def.name), def.span));
                    }
                }
                Item::Resource(def) => {
                    this.cell_types.insert(def.name.clone());
                }
                Item::Struct(def) if def.type_params.is_empty() => {
                    this.concrete_type_owners
                        .insert(def.name.clone(), DeclarationIdentity { module: module.name.clone(), name: def.name.clone() });
                    this.concrete_struct_abilities.insert(def.name.clone(), def.abilities.clone());
                    this.concrete_struct_fields.insert(def.name.clone(), def.fields.iter().map(|field| field.ty.clone()).collect());
                }
                Item::Struct(def) => {
                    let mut def = def.clone();
                    Self::validate_type_params("struct", &def.name, &def.type_params, def.span)?;
                    if module.visibility_of(&def.name).is_exported() {
                        Self::validate_public_layout_params("struct", &def.name, &def.type_params)?;
                    }
                    if def.abilities.is_empty() {
                        def.abilities = derive_template_value_abilities(&def.type_params, def.fields.iter().map(|field| &field.ty));
                    }
                    Self::validate_declared_abilities("struct", &def.name, &def.abilities, def.span)?;
                    Self::validate_phantom_layout_usage(&def.name, &def.type_params, def.fields.iter().map(|field| &field.ty))?;
                    this.structs.insert(def.name.clone(), def);
                }
                Item::Enum(def) if def.type_params.is_empty() => {
                    this.concrete_type_owners
                        .insert(def.name.clone(), DeclarationIdentity { module: module.name.clone(), name: def.name.clone() });
                    this.concrete_enum_abilities.insert(def.name.clone(), def.abilities.clone());
                    this.concrete_enum_fields
                        .insert(def.name.clone(), def.variants.iter().flat_map(|variant| variant.fields.iter().cloned()).collect());
                }
                Item::Enum(def) => {
                    let mut def = def.clone();
                    Self::validate_type_params("enum", &def.name, &def.type_params, def.span)?;
                    if module.visibility_of(&def.name).is_exported() {
                        Self::validate_public_layout_params("enum", &def.name, &def.type_params)?;
                    }
                    if def.abilities.is_empty() {
                        def.abilities = derive_template_value_abilities(
                            &def.type_params,
                            def.variants.iter().flat_map(|variant| variant.fields.iter()),
                        );
                    }
                    Self::validate_declared_abilities("enum", &def.name, &def.abilities, def.span)?;
                    Self::validate_phantom_layout_usage(
                        &def.name,
                        &def.type_params,
                        def.variants.iter().flat_map(|variant| variant.fields.iter()),
                    )?;
                    this.enums.insert(def.name.clone(), def);
                }
                Item::Function(def) if !def.type_params.is_empty() => {
                    Self::validate_type_params("function", &def.name, &def.type_params, def.span)?;
                    if def.type_params.iter().any(|param| param.phantom) {
                        return Err(generic_declaration_error(
                            "phantom parameters are only valid on struct and enum declarations",
                            def.span,
                        ));
                    }
                    this.functions.insert(def.name.clone(), def.clone());
                }
                _ => {}
            }
        }

        let mut shape_symbols = HashSet::new();
        for item in &module.items {
            let names = match item {
                Item::Use(import) => import.imports.iter().map(|item| item.alias.as_deref().unwrap_or(&item.name)).collect(),
                item => item_decl_name(item).into_iter().collect::<Vec<_>>(),
            };
            for name in names {
                if this.data_shapes.contains_key(name) && !shape_symbols.insert(name) {
                    return Err(CompileError::new(
                        format!("duplicate symbol '{name}' conflicts with a data_shape declaration"),
                        item_span(item),
                    ));
                }
            }
        }
        for def in this.data_shapes.values() {
            if this.data_shapes.keys().any(|name| type_contains_shape(&def.element, name)) {
                return Err(CompileError::new(
                    "data_shape elements cannot recursively contain named data shapes; use Vec<u8> or a record with one payload",
                    def.span,
                ));
            }
        }
        this.register_qualified_value_bindings();
        Ok(this)
    }

    fn register_external_items(&mut self, external_items: &[ExternalGenericItem]) -> Result<()> {
        for external in external_items {
            let mut normalized_item = external.item.clone();
            crate::source_bounds::normalize_declaration_types(&mut normalized_item, &external.owner_module, self.bound_resolver)?;
            match &normalized_item {
                Item::Resource(_) => {
                    self.cell_types.insert(external.local_name.clone());
                }
                Item::Struct(def) if def.type_params.is_empty() => {
                    self.concrete_type_owners.insert(
                        external.local_name.clone(),
                        DeclarationIdentity { module: external.owner_module.clone(), name: external.source_name.clone() },
                    );
                    self.concrete_struct_abilities.insert(external.local_name.clone(), def.abilities.clone());
                    self.concrete_struct_fields
                        .insert(external.local_name.clone(), def.fields.iter().map(|field| field.ty.clone()).collect());
                }
                Item::Struct(def) => {
                    let mut def = def.clone();
                    // Derive omitted template abilities exactly as the local
                    // declaration path does: the owner module derives the same
                    // set from the same definition, so a consumer validating a
                    // template application or using one as a generic argument
                    // finds the same evidence through its base-name fallback.
                    if def.abilities.is_empty() {
                        def.abilities = derive_template_value_abilities(&def.type_params, def.fields.iter().map(|field| &field.ty));
                    }
                    self.structs.insert(external.local_name.clone(), def);
                    self.external_origins.insert(
                        external.local_name.clone(),
                        ExternalOrigin {
                            owner_module: external.owner_module.clone(),
                            source_name: external.source_name.clone(),
                            kind: TemplateKind::Struct,
                            owner_bindings: external.owner_bindings.clone(),
                        },
                    );
                }
                Item::Enum(def) if def.type_params.is_empty() => {
                    self.concrete_type_owners.insert(
                        external.local_name.clone(),
                        DeclarationIdentity { module: external.owner_module.clone(), name: external.source_name.clone() },
                    );
                    self.concrete_enum_abilities.insert(external.local_name.clone(), def.abilities.clone());
                    self.concrete_enum_fields.insert(
                        external.local_name.clone(),
                        def.variants.iter().flat_map(|variant| variant.fields.iter().cloned()).collect(),
                    );
                }
                Item::Enum(def) => {
                    let mut def = def.clone();
                    if def.abilities.is_empty() {
                        def.abilities = derive_template_value_abilities(
                            &def.type_params,
                            def.variants.iter().flat_map(|variant| variant.fields.iter()),
                        );
                    }
                    self.enums.insert(external.local_name.clone(), def);
                    self.external_origins.insert(
                        external.local_name.clone(),
                        ExternalOrigin {
                            owner_module: external.owner_module.clone(),
                            source_name: external.source_name.clone(),
                            kind: TemplateKind::Enum,
                            owner_bindings: external.owner_bindings.clone(),
                        },
                    );
                }
                Item::Function(def) if !def.type_params.is_empty() => {
                    self.functions.insert(external.local_name.clone(), def.clone());
                    self.external_origins.insert(
                        external.local_name.clone(),
                        ExternalOrigin {
                            owner_module: external.owner_module.clone(),
                            source_name: external.source_name.clone(),
                            kind: TemplateKind::Function,
                            owner_bindings: external.owner_bindings.clone(),
                        },
                    );
                }
                _ => {}
            }
        }
        self.register_qualified_value_bindings();
        Ok(())
    }

    fn seed(&mut self, seeds: &[SeedInstantiation]) -> Result<()> {
        for seed in seeds {
            // Arguments materialized in a third module: register their
            // forwarded evidence before validation runs, and remember the
            // defining owner so the orchestrator can emit a use-import for
            // the concrete name this module's emitted items reference.
            for foreign in &seed.foreign_arguments {
                if let Some(origin) = &foreign.origin {
                    self.retain_origin(&foreign.local_name, origin.clone(), seed.span)?;
                }
                let owner = DeclarationIdentity { module: foreign.owner_module.clone(), name: foreign.owner_concrete_name.clone() };
                if self.concrete_type_owners.get(&foreign.local_name).is_some_and(|previous| previous != &owner) {
                    return Err(generic_instantiation_error("foreign argument name has conflicting defining owners", seed.span));
                }
                self.concrete_type_owners.insert(foreign.local_name.clone(), owner);
                if !self.concrete_struct_abilities.contains_key(&foreign.local_name)
                    && !self.concrete_enum_abilities.contains_key(&foreign.local_name)
                    && !self.foreign_imports.iter().any(|import| import.local_name == foreign.local_name)
                {
                    if foreign.kind == SpecializationKind::Enum {
                        self.concrete_enum_abilities.insert(foreign.local_name.clone(), foreign.abilities.clone());
                        self.concrete_enum_fields.insert(foreign.local_name.clone(), foreign.fields.clone());
                    } else {
                        self.concrete_struct_abilities.insert(foreign.local_name.clone(), foreign.abilities.clone());
                        self.concrete_struct_fields.insert(foreign.local_name.clone(), foreign.fields.clone());
                    }
                    self.foreign_imports.push(foreign.clone());
                }
            }
            let kind = if self.structs.contains_key(&seed.base) {
                TemplateKind::Struct
            } else if self.enums.contains_key(&seed.base) {
                TemplateKind::Enum
            } else if self.functions.contains_key(&seed.base) {
                TemplateKind::Function
            } else {
                return Err(generic_instantiation_error(
                    format!("unknown generic template '{}' requested by another module", seed.base),
                    seed.span,
                ));
            };
            self.enqueue(kind, &seed.base, seed.args.clone(), seed.span)?;
        }
        Ok(())
    }

    fn run(&mut self, module: &Module) -> Result<Module> {
        let interface_templates = module
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Struct(def) if !def.type_params.is_empty() => self.structs.get(&def.name).cloned().map(Item::Struct),
                Item::Enum(def) if !def.type_params.is_empty() => self.enums.get(&def.name).cloned().map(Item::Enum),
                Item::Function(def) if !def.type_params.is_empty() => self.functions.get(&def.name).cloned().map(Item::Function),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut items = Vec::with_capacity(module.items.len());
        for item in &module.items {
            if matches!(item, Item::Struct(def) if !def.type_params.is_empty())
                || matches!(item, Item::Enum(def) if !def.type_params.is_empty())
                || matches!(item, Item::Function(def) if !def.type_params.is_empty())
            {
                continue;
            }
            items.push(self.rewrite_item(item.clone(), &HashMap::new())?);
        }

        while let Some(key) = self.pending.keys().next().cloned() {
            let request = self.pending.remove(&key).expect("pending generic request exists");
            if !self.emitted.insert(key) {
                continue;
            }
            if self.emitted.len() > MAX_GENERIC_INSTANTIATIONS {
                return Err(generic_budget_error(
                    format!("generic instantiation count exceeds the limit of {}", MAX_GENERIC_INSTANTIATIONS),
                    request.span,
                ));
            }
            let item = self.instantiate(request)?;
            items.push(item);
        }

        let mut visibilities = module.visibilities.clone();
        for item in &items {
            let Some(name) = item_decl_name(item) else { continue };
            let visibility = if self.origins.contains_key(name) { Visibility::Private } else { module.visibility_of(name) };
            visibilities.insert(name.to_string(), visibility);
        }
        let result = Module {
            failure_abi: module.failure_abi.clone(),
            name: module.name.clone(),
            items,
            interface_templates,
            specializations: self.origins.clone().into(),
            visibilities,
            span: module.span,
        };
        validate_specialization_origins(&result)?;
        Ok(result)
    }

    fn validate_type_params(kind: &str, name: &str, params: &[TypeParam], span: Span) -> Result<()> {
        let mut seen = HashSet::new();
        for param in params {
            if !seen.insert(param.name.clone()) {
                return Err(generic_declaration_error(
                    format!("duplicate type parameter '{}' on {} '{}'", param.name, kind, name),
                    param.span,
                ));
            }
            if primitive_type_name(&param.name).is_some() || param.name == "Self" {
                return Err(generic_declaration_error(
                    format!("type parameter '{}' on {} '{}' uses a reserved type name", param.name, kind, name),
                    param.span,
                ));
            }
            if param.constraints.contains(&ValueAbility::Cell) && param.constraints.contains(&ValueAbility::NonLinear) {
                return Err(generic_declaration_error(
                    format!("type parameter '{}' cannot require both cell and non_linear", param.name),
                    param.span,
                ));
            }
        }
        if params.is_empty() {
            return Err(generic_declaration_error(format!("{} '{}' has an empty generic parameter list", kind, name), span));
        }
        Ok(())
    }

    fn validate_declared_abilities(kind: &str, name: &str, abilities: &[ValueAbility], span: Span) -> Result<()> {
        if abilities.contains(&ValueAbility::Cell) {
            return Err(generic_declaration_error(
                format!(
                    "{} '{}' cannot declare the cell value ability; Cell lifecycle authority remains on resource capabilities",
                    kind, name
                ),
                span,
            ));
        }
        Ok(())
    }

    fn validate_public_layout_params(kind: &str, name: &str, params: &[TypeParam]) -> Result<()> {
        for param in params.iter().filter(|param| !param.phantom) {
            let missing = [ValueAbility::Fixed, ValueAbility::Serializable, ValueAbility::NonLinear]
                .into_iter()
                .filter(|ability| !param.constraints.contains(ability))
                .map(ValueAbility::as_str)
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                return Err(generic_declaration_error(
                    format!(
                        "public generic {} '{}' parameter '{}' must preserve the fixed value layout boundary; add 'fixed_value' or the missing constraint(s): {}",
                        kind,
                        name,
                        param.name,
                        missing.join(", ")
                    ),
                    param.span,
                ));
            }
        }
        Ok(())
    }

    fn validate_phantom_layout_usage<'a>(
        owner: &str,
        params: &[TypeParam],
        field_types: impl Iterator<Item = &'a Type>,
    ) -> Result<()> {
        let fields = field_types.collect::<Vec<_>>();
        for param in params {
            let used = fields.iter().any(|ty| type_contains_param(ty, &param.name));
            if param.phantom && used {
                return Err(generic_declaration_error(
                    format!(
                        "phantom type parameter '{}' on '{}' appears in serialized layout; remove phantom or remove the field use",
                        param.name, owner
                    ),
                    param.span,
                ));
            }
            if !param.phantom && !used {
                return Err(generic_declaration_error(
                    format!(
                        "type parameter '{}' on '{}' does not affect layout; declare it as 'phantom {}' to make identity-only use explicit",
                        param.name, owner, param.name
                    ),
                    param.span,
                ));
            }
        }
        Ok(())
    }

    fn instantiate(&mut self, request: Instantiation) -> Result<Item> {
        let scope = self
            .external_origins
            .get(&request.base)
            .map(|origin| origin.owner_module.clone())
            .unwrap_or_else(|| self.module_name.clone());
        let previous_scope = std::mem::replace(&mut self.bound_scope, scope);
        let result = self.instantiate_inner(request);
        self.bound_scope = previous_scope;
        result
    }

    fn instantiate_inner(&mut self, request: Instantiation) -> Result<Item> {
        match request.kind {
            TemplateKind::Struct => {
                let template =
                    self.structs.get(&request.base).cloned().ok_or_else(|| {
                        generic_instantiation_error(format!("unknown generic struct '{}'", request.base), request.span)
                    })?;
                let substitution =
                    self.validate_instantiation(&template.type_params, &request.args, TemplateKind::Struct, request.span)?;
                let mut concrete = template;
                concrete.origin = DefinitionOrigin::Specialization;
                concrete.name = monomorph_name(&request.base, &request.args, &self.origins, request.span)?;
                concrete.type_params.clear();
                let mut context = RewriteContext::default();
                for field in &mut concrete.fields {
                    field.ty = self.rewrite_type(&field.ty, &substitution, request.span, &mut context)?;
                }
                if let Some(validity) = &mut concrete.validity {
                    validity.predicates = validity
                        .predicates
                        .iter()
                        .cloned()
                        .map(|expr| self.rewrite_expr(expr, &substitution, &mut context))
                        .collect::<Result<Vec<_>>>()?;
                }
                self.validate_concrete_abilities(
                    &concrete.name,
                    &concrete.abilities,
                    concrete.fields.iter().map(|field| &field.ty),
                    concrete.span,
                )?;
                self.concrete_struct_abilities.insert(concrete.name.clone(), concrete.abilities.clone());
                self.concrete_struct_fields
                    .insert(concrete.name.clone(), concrete.fields.iter().map(|field| field.ty.clone()).collect());
                Ok(Item::Struct(concrete))
            }
            TemplateKind::Enum => {
                let template =
                    self.enums.get(&request.base).cloned().ok_or_else(|| {
                        generic_instantiation_error(format!("unknown generic enum '{}'", request.base), request.span)
                    })?;
                let substitution =
                    self.validate_instantiation(&template.type_params, &request.args, TemplateKind::Enum, request.span)?;
                let mut concrete = template;
                concrete.origin = DefinitionOrigin::Specialization;
                concrete.name = monomorph_name(&request.base, &request.args, &self.origins, request.span)?;
                concrete.type_params.clear();
                let mut context = RewriteContext::default();
                for variant in &mut concrete.variants {
                    for field in &mut variant.fields {
                        *field = self.rewrite_type(field, &substitution, request.span, &mut context)?;
                    }
                }
                self.validate_concrete_abilities(
                    &concrete.name,
                    &concrete.abilities,
                    concrete.variants.iter().flat_map(|variant| variant.fields.iter()),
                    concrete.span,
                )?;
                self.concrete_enum_abilities.insert(concrete.name.clone(), concrete.abilities.clone());
                self.concrete_enum_fields.insert(
                    concrete.name.clone(),
                    concrete.variants.iter().flat_map(|variant| variant.fields.iter().cloned()).collect(),
                );
                Ok(Item::Enum(concrete))
            }
            TemplateKind::Function => {
                let template = self.functions.get(&request.base).cloned().ok_or_else(|| {
                    generic_instantiation_error(format!("unknown generic function '{}'", request.base), request.span)
                })?;
                let substitution =
                    self.validate_instantiation(&template.type_params, &request.args, TemplateKind::Function, request.span)?;
                let mut concrete = template;
                concrete.origin = DefinitionOrigin::Specialization;
                concrete.name = monomorph_name(&request.base, &request.args, &self.origins, request.span)?;
                concrete.type_params.clear();
                let mut context = RewriteContext::default();
                for param in &mut concrete.params {
                    param.ty = self.rewrite_type(&param.ty, &substitution, request.span, &mut context)?;
                }
                concrete.return_type = concrete
                    .return_type
                    .as_ref()
                    .map(|ty| self.rewrite_type(ty, &substitution, request.span, &mut context))
                    .transpose()?;
                concrete.body = concrete
                    .body
                    .into_iter()
                    .map(|stmt| self.rewrite_stmt(stmt, &substitution, &mut context))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Item::Function(concrete))
            }
        }
    }

    fn validate_instantiation(
        &self,
        params: &[TypeParam],
        args: &[Type],
        kind: TemplateKind,
        span: Span,
    ) -> Result<HashMap<String, Type>> {
        if params.len() != args.len() {
            return Err(generic_instantiation_error(
                format!("generic declaration expects {} type argument(s), got {}", params.len(), args.len()),
                span,
            ));
        }
        let mut substitution = HashMap::new();
        for (param, actual) in params.iter().zip(args) {
            if type_nesting(actual) > MAX_GENERIC_NESTING {
                return Err(generic_budget_error(
                    format!("type argument for '{}' exceeds generic nesting limit {}", param.name, MAX_GENERIC_NESTING),
                    span,
                ));
            }
            let actual_abilities = self.abilities_for_type(actual, &mut HashSet::new());
            let cell_backed = actual_abilities.contains(&ValueAbility::Cell);
            match kind {
                TemplateKind::Struct | TemplateKind::Enum if cell_backed && !param.phantom => {
                    return Err(generic_instantiation_error(
                        format!(
                            "Cell-backed type '{}' cannot be hidden in ordinary generic layout parameter '{}'; use an explicit Cell collection/flow primitive",
                            render_type(actual),
                            param.name
                        ),
                        span,
                    ));
                }
                TemplateKind::Function if cell_backed && !param.constraints.contains(&ValueAbility::Cell) => {
                    return Err(generic_instantiation_error(
                        format!(
                            "generic function parameter '{}' received Cell-backed type '{}' without an explicit 'cell' constraint",
                            param.name,
                            render_type(actual)
                        ),
                        span,
                    ));
                }
                _ => {}
            }
            for required in &param.constraints {
                if !actual_abilities.contains(required) {
                    return Err(generic_instantiation_error(
                        format!(
                            "type argument '{}' for '{}' does not satisfy '{}' (value-ability registry v{})",
                            render_type(actual),
                            param.name,
                            required.as_str(),
                            ValueAbility::REGISTRY_VERSION
                        ),
                        span,
                    ));
                }
            }

            match kind {
                TemplateKind::Struct | TemplateKind::Enum if !param.phantom => {
                    for required in [ValueAbility::Fixed, ValueAbility::Serializable, ValueAbility::NonLinear] {
                        if !actual_abilities.contains(&required) {
                            return Err(generic_instantiation_error(
                                format!(
                                    "layout type argument '{}' for '{}' must satisfy '{}' in the 0.25 fixed-value kernel",
                                    render_type(actual),
                                    param.name,
                                    required.as_str()
                                ),
                                span,
                            ));
                        }
                    }
                }
                _ => {}
            }
            substitution.insert(param.name.clone(), actual.clone());
        }
        Ok(substitution)
    }

    fn validate_concrete_abilities<'a>(
        &self,
        name: &str,
        declared: &[ValueAbility],
        fields: impl Iterator<Item = &'a Type>,
        span: Span,
    ) -> Result<()> {
        let field_types = fields.collect::<Vec<_>>();
        for ability in declared {
            if field_types.iter().any(|field| !self.abilities_for_type(field, &mut HashSet::new()).contains(ability)) {
                return Err(generic_instantiation_error(
                    format!("type '{}' declares '{}' but at least one field does not satisfy it", name, ability.as_str()),
                    span,
                ));
            }
        }
        Ok(())
    }

    fn abilities_for_type(&self, ty: &Type, visiting: &mut HashSet<String>) -> HashSet<ValueAbility> {
        let all_plain = || {
            [
                ValueAbility::Copy,
                ValueAbility::Drop,
                ValueAbility::Store,
                ValueAbility::Fixed,
                ValueAbility::Serializable,
                ValueAbility::NonLinear,
            ]
            .into_iter()
            .collect()
        };
        match ty {
            Type::U8
            | Type::U16
            | Type::U32
            | Type::I32
            | Type::U64
            | Type::U128
            | Type::Bool
            | Type::Unit
            | Type::Address
            | Type::Hash => all_plain(),
            Type::Array(inner, _) | Type::ArrayBound(inner, _) => self.abilities_for_type(inner, visiting),
            Type::Tuple(items) => {
                let item_abilities = items.iter().map(|item| self.abilities_for_type(item, visiting)).collect::<Vec<_>>();
                let mut result = intersect_abilities(item_abilities.iter().cloned());
                // A tuple holding a Cell-backed item is one Cell-backed value.
                // Intersection alone would drop that and let the tuple satisfy
                // a `non_linear` bound.
                if item_abilities.iter().any(|item| item.contains(&ValueAbility::Cell)) {
                    result.retain(|ability| matches!(ability, ValueAbility::Fixed | ValueAbility::Serializable));
                    result.insert(ValueAbility::Cell);
                }
                result
            }
            Type::Ref(_) | Type::MutRef(_) => [ValueAbility::Copy, ValueAbility::Drop, ValueAbility::NonLinear].into_iter().collect(),
            Type::Selection(_) => HashSet::new(),
            Type::Applied(application) => match application.constructor.as_str() {
                "Vec" => match application.arguments.as_slice() {
                    // A vector is as linear as its element: a Cell-backed
                    // element keeps the Cell ability instead of being stamped
                    // with the abilities of an ordinary value.
                    [TypeArgument::Type(element)] => {
                        let mut result = [
                            ValueAbility::Copy,
                            ValueAbility::Drop,
                            ValueAbility::Store,
                            ValueAbility::Serializable,
                            ValueAbility::NonLinear,
                        ]
                        .into_iter()
                        .collect::<HashSet<_>>();
                        if self.abilities_for_type(element, visiting).contains(&ValueAbility::Cell) {
                            result.retain(|ability| *ability == ValueAbility::Serializable);
                            result.insert(ValueAbility::Cell);
                        }
                        result
                    }
                    _ => HashSet::new(),
                },
                crate::script_handle_contract::OPEN_SCRIPT_HANDLE_TYPE
                | crate::script_handle_contract::OPEN_VERIFIER_HANDLE_TYPE
                | crate::script_handle_contract::INSTANCE_SCRIPT_HANDLE_TYPE => {
                    [ValueAbility::Copy, ValueAbility::Drop].into_iter().collect()
                }
                _ => HashSet::new(),
            },
            Type::Named(name) => {
                let origin = self.origins.get(name);
                let base = origin.map(|origin| origin.local_template.as_str()).unwrap_or(name.as_str());
                if self.cell_types.contains(base) {
                    return [ValueAbility::Cell, ValueAbility::Fixed, ValueAbility::Serializable].into_iter().collect();
                }
                if matches!(base, "usize" | "isize") {
                    return all_plain();
                }
                // Open handle types are identity-only selection values: they
                // copy and drop but never serialize into layout.
                if matches!(
                    base,
                    crate::script_handle_contract::OPEN_SCRIPT_HANDLE_TYPE
                        | crate::script_handle_contract::OPEN_VERIFIER_HANDLE_TYPE
                        | crate::script_handle_contract::INSTANCE_SCRIPT_HANDLE_TYPE
                ) {
                    return [ValueAbility::Copy, ValueAbility::Drop].into_iter().collect();
                }
                if base == "String" || base == "Vec" {
                    return [
                        ValueAbility::Copy,
                        ValueAbility::Drop,
                        ValueAbility::Store,
                        ValueAbility::Serializable,
                        ValueAbility::NonLinear,
                    ]
                    .into_iter()
                    .collect();
                }
                if let Some(abilities) = self
                    .concrete_struct_abilities
                    .get(name)
                    .or_else(|| self.concrete_enum_abilities.get(name))
                    .or_else(|| self.structs.get(base).map(|def| &def.abilities))
                    .or_else(|| self.enums.get(base).map(|def| &def.abilities))
                {
                    let mut result = abilities.iter().copied().collect::<HashSet<_>>();
                    if !crate::type_walk::step() {
                        return HashSet::new();
                    }
                    if !visiting.insert(name.clone()) {
                        return HashSet::new();
                    }
                    let contains_cell = self
                        .structural_field_types(name, base)
                        .iter()
                        .any(|field| self.abilities_for_type(field, visiting).contains(&ValueAbility::Cell));
                    visiting.remove(name);
                    if contains_cell {
                        result.retain(|ability| matches!(ability, ValueAbility::Fixed | ValueAbility::Serializable));
                        result.insert(ValueAbility::Cell);
                    } else {
                        result.insert(ValueAbility::NonLinear);
                    }
                    return result;
                }
                if !visiting.insert(name.clone()) {
                    return HashSet::new();
                }
                visiting.remove(name);
                HashSet::new()
            }
        }
    }

    fn structural_field_types(&self, name: &str, base: &str) -> Vec<Type> {
        if let Some(fields) = self.concrete_struct_fields.get(name).or_else(|| self.concrete_struct_fields.get(base)) {
            return fields.clone();
        }
        if let Some(fields) = self.concrete_enum_fields.get(name).or_else(|| self.concrete_enum_fields.get(base)) {
            return fields.clone();
        }

        let arguments = self.origins.get(name).map(|origin| origin.arguments.clone()).unwrap_or_default();

        if let Some(template) = self.structs.get(base).filter(|template| template.type_params.len() == arguments.len()) {
            let substitution = template
                .type_params
                .iter()
                .zip(arguments.iter().cloned())
                .map(|(parameter, argument)| (parameter.name.clone(), argument))
                .collect::<HashMap<_, _>>();
            return template.fields.iter().filter_map(|field| substitute_type_pure(&field.ty, &substitution)).collect();
        }
        if let Some(template) = self.enums.get(base).filter(|template| template.type_params.len() == arguments.len()) {
            let substitution = template
                .type_params
                .iter()
                .zip(arguments.iter().cloned())
                .map(|(parameter, argument)| (parameter.name.clone(), argument))
                .collect::<HashMap<_, _>>();
            return template
                .variants
                .iter()
                .flat_map(|variant| variant.fields.iter())
                .filter_map(|field| substitute_type_pure(field, &substitution))
                .collect();
        }
        Vec::new()
    }

    /// Arguments of an external seed that were already materialized in
    /// another module: the seed's owner cannot resolve their names locally.
    /// Forward the ability evidence derived here (the owner re-checks nothing
    /// user-controlled; the independent artifact checker re-derives every
    /// claim from the emitted bundle) plus the defining owner identity.
    fn foreign_seed_arguments(&self, args: &[Type], span: Span) -> Result<Vec<ForeignSeedArgument>> {
        let mut foreign = Vec::new();
        let mut pending = args.iter().rev().map(|argument| (argument, 0usize)).collect::<Vec<_>>();
        let mut seen = HashSet::new();
        while let Some((argument, depth)) = pending.pop() {
            if depth > MAX_GENERIC_NESTING {
                return Err(generic_budget_error("foreign specialization arguments exceed the nesting bound", span));
            }
            match argument {
                Type::Array(inner, _) | Type::Ref(inner) | Type::MutRef(inner) => pending.push((inner, depth + 1)),
                Type::Tuple(items) => pending.extend(items.iter().rev().map(|item| (item, depth + 1))),
                Type::Applied(application) => {
                    pending.extend(application.arguments.iter().rev().filter_map(TypeArgument::as_type).map(|ty| (ty, depth + 1)))
                }
                _ => {}
            }
            let Type::Named(local_name) = argument else { continue };
            if !seen.insert(local_name) {
                continue;
            }
            if let Some(origin) = self.origins.get(local_name) {
                pending.extend(origin.arguments.iter().rev().map(|argument| (argument, depth + 1)));
            }
            if let Some(owner) = self.concrete_type_owners.get(local_name) {
                let mut abilities = self.abilities_for_type(argument, &mut HashSet::new()).into_iter().collect::<Vec<_>>();
                abilities.sort();
                let (fields, kind) = if let Some(fields) = self.concrete_enum_fields.get(local_name) {
                    (fields, SpecializationKind::Enum)
                } else if let Some(fields) = self.concrete_struct_fields.get(local_name) {
                    (fields, SpecializationKind::Struct)
                } else {
                    continue;
                };
                pending.extend(fields.iter().rev().map(|field| (field, depth + 1)));
                foreign.push(ForeignSeedArgument {
                    local_name: local_name.clone(),
                    owner_module: owner.module.clone(),
                    owner_concrete_name: owner.name.clone(),
                    origin: None,
                    fields: fields.clone(),
                    kind,
                    abilities,
                });
                continue;
            }
            let Some(specialization) = self.origins.get(local_name).cloned() else { continue };
            // The defining declaration and arguments travel with the request;
            // neither owner nor arguments are recovered from its label.
            if self.concrete_struct_abilities.contains_key(local_name) || self.concrete_enum_abilities.contains_key(local_name) {
                continue;
            }
            let Some(origin) = self.external_origins.get(&specialization.local_template) else { continue };
            let owner_concrete_name = monomorph_name(&origin.source_name, &specialization.arguments, &self.origins, span)?;
            let mut abilities = self.abilities_for_type(argument, &mut HashSet::new()).into_iter().collect::<Vec<_>>();
            if abilities.is_empty() {
                continue;
            }
            abilities.sort();
            foreign.push(ForeignSeedArgument {
                local_name: local_name.clone(),
                owner_module: origin.owner_module.clone(),
                owner_concrete_name,
                kind: specialization.kind,
                origin: Some(specialization),
                fields: Vec::new(),
                abilities,
            });
        }
        Ok(foreign)
    }

    fn retain_origin(&mut self, symbol: &str, origin: SpecializationOrigin, span: Span) -> Result<()> {
        if let Some(previous) = self.origins.get(symbol) {
            if previous != &origin {
                return Err(generic_instantiation_error("conflicting retained specialization origins", span));
            }
        } else {
            self.origins.insert(symbol.into(), origin);
        }
        Ok(())
    }

    fn enqueue(&mut self, kind: TemplateKind, base: &str, args: Vec<Type>, span: Span) -> Result<String> {
        let args = args.iter().map(|ty| canonical_generic_argument(ty, 0, span)).collect::<Result<Vec<_>>>()?;
        let bindings =
            self.external_origins.get(base).filter(|origin| origin.kind == kind).map(|origin| origin.owner_bindings.as_ref());
        let args = args.iter().map(|ty| self.external_argument(ty, bindings)).collect::<Vec<_>>();
        let name = monomorph_name(base, &args, &self.origins, span)?;
        let template = self
            .external_origins
            .get(base)
            .filter(|origin| origin.kind == kind)
            .map(|origin| DeclarationIdentity { module: origin.owner_module.clone(), name: origin.source_name.clone() })
            .unwrap_or_else(|| DeclarationIdentity { module: self.module_name.clone(), name: base.into() });
        self.retain_origin(
            &name,
            SpecializationOrigin { kind, template, local_template: base.into(), arguments: args.clone() },
            span,
        )?;
        if let Some(origin) = self.external_origins.get(base).filter(|origin| origin.kind == kind).cloned() {
            let params = match kind {
                TemplateKind::Struct => &self.structs.get(base).expect("registered external struct").type_params,
                TemplateKind::Enum => &self.enums.get(base).expect("registered external enum").type_params,
                TemplateKind::Function => &self.functions.get(base).expect("registered external function").type_params,
            };
            self.validate_instantiation(params, &args, kind, span)?;
            let owner_concrete_name = monomorph_name(&origin.source_name, &args, &self.origins, span)?;
            let key = format!("{}:{}:{}", origin.owner_module, kind_key(kind), owner_concrete_name);
            let foreign_arguments = self.foreign_seed_arguments(&args, span)?;
            self.external_requests.entry(key).or_insert_with(|| ExternalInstantiationRequest {
                owner_module: origin.owner_module,
                source_name: origin.source_name.clone(),
                local_concrete_name: name.clone(),
                owner_concrete_name,
                seed: SeedInstantiation { base: origin.source_name, args, span, foreign_arguments },
            });
            if self.external_requests.len() + self.pending.len() + self.emitted.len() > MAX_GENERIC_INSTANTIATIONS {
                return Err(generic_budget_error(
                    format!("generic instantiation count exceeds the limit of {}", MAX_GENERIC_INSTANTIATIONS),
                    span,
                ));
            }
            return Ok(name);
        }
        let key = format!("{}:{}", kind_key(kind), name);
        if !self.emitted.contains(&key) && !self.pending.contains_key(&key) {
            self.pending.insert(key, Instantiation { kind, base: base.to_string(), args, span });
        }
        Ok(name)
    }

    fn rewrite_item(&mut self, item: Item, substitution: &HashMap<String, Type>) -> Result<Item> {
        let mut context = RewriteContext::default();
        match item {
            Item::BoundPolicy(def) => Err(CompileError::new("named policy bounds must resolve before specialization", def.span())),
            Item::Collections(mut def) => {
                for member in &mut def.members {
                    match &mut member.kind {
                        ValueCollectionKind::Vec(value) | ValueCollectionKind::OrderedSet(value) => {
                            *value = self.rewrite_type(value, substitution, member.span, &mut context)?;
                        }
                        ValueCollectionKind::OrderedMap { key, value } => {
                            *key = self.rewrite_type(key, substitution, member.span, &mut context)?;
                            *value = self.rewrite_type(value, substitution, member.span, &mut context)?;
                        }
                    }
                }
                crate::allocated_values::validate_declaration(&def)?;
                Ok(Item::Collections(def))
            }
            Item::DataShape(mut def) => {
                def.element = self.rewrite_type(&def.element, substitution, def.span, &mut context)?;
                Ok(Item::DataShape(def))
            }
            Item::CellRoles(mut def) => {
                for role in &mut def.roles {
                    role.schema = self.rewrite_type(&role.schema, substitution, role.span, &mut context)?;
                }
                Ok(Item::CellRoles(def))
            }
            Item::Resource(mut def) => {
                self.rewrite_fields_and_validity(&mut def.fields, &mut def.validity, substitution, &mut context, def.span)?;
                def.claim_output =
                    def.claim_output.as_ref().map(|ty| self.rewrite_type(ty, substitution, def.span, &mut context)).transpose()?;
                Ok(Item::Resource(def))
            }
            Item::Struct(mut def) => {
                self.rewrite_fields_and_validity(&mut def.fields, &mut def.validity, substitution, &mut context, def.span)?;
                self.validate_concrete_abilities(&def.name, &def.abilities, def.fields.iter().map(|field| &field.ty), def.span)?;
                Ok(Item::Struct(def))
            }
            Item::Enum(mut def) => {
                for variant in &mut def.variants {
                    for ty in &mut variant.fields {
                        *ty = self.rewrite_type(ty, substitution, variant.span, &mut context)?;
                    }
                }
                self.validate_concrete_abilities(
                    &def.name,
                    &def.abilities,
                    def.variants.iter().flat_map(|variant| variant.fields.iter()),
                    def.span,
                )?;
                Ok(Item::Enum(def))
            }
            Item::Const(mut def) => {
                def.ty = self.rewrite_type(&def.ty, substitution, def.span, &mut context)?;
                def.value = self.rewrite_expr(def.value, substitution, &mut context)?;
                Ok(Item::Const(def))
            }
            Item::Action(mut def) => {
                self.rewrite_params(&mut def.params, substitution, &mut context)?;
                def.return_type =
                    def.return_type.as_ref().map(|ty| self.rewrite_type(ty, substitution, def.span, &mut context)).transpose()?;
                for output in &mut def.outputs {
                    output.ty = self.rewrite_type(&output.ty, substitution, output.span, &mut context)?;
                }
                def.body = def
                    .body
                    .into_iter()
                    .map(|stmt| self.rewrite_stmt(stmt, substitution, &mut context))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Item::Action(def))
            }
            Item::Function(mut def) => {
                self.rewrite_params(&mut def.params, substitution, &mut context)?;
                def.return_type =
                    def.return_type.as_ref().map(|ty| self.rewrite_type(ty, substitution, def.span, &mut context)).transpose()?;
                def.body = def
                    .body
                    .into_iter()
                    .map(|stmt| self.rewrite_stmt(stmt, substitution, &mut context))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Item::Function(def))
            }
            Item::Lock(mut def) => {
                self.rewrite_params(&mut def.params, substitution, &mut context)?;
                def.return_type = self.rewrite_type(&def.return_type, substitution, def.span, &mut context)?;
                def.body = def
                    .body
                    .into_iter()
                    .map(|stmt| self.rewrite_stmt(stmt, substitution, &mut context))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Item::Lock(def))
            }
            Item::Invariant(mut def) => {
                for target in &mut def.reads {
                    self.rewrite_aggregate_target(target, substitution, &mut context)?;
                }
                for aggregate in &mut def.aggregates {
                    self.rewrite_aggregate_target(&mut aggregate.target, substitution, &mut context)?;
                    if let Some(rhs) = &mut aggregate.rhs {
                        self.rewrite_aggregate_target(rhs, substitution, &mut context)?;
                    }
                }
                for quantifier in &mut def.quantifiers {
                    self.rewrite_aggregate_target(&mut quantifier.range, substitution, &mut context)?;
                    quantifier.predicates = quantifier
                        .predicates
                        .iter()
                        .cloned()
                        .map(|expr| self.rewrite_expr(expr, substitution, &mut context))
                        .collect::<Result<Vec<_>>>()?;
                    quantifier.expected =
                        quantifier.expected.take().map(|expr| self.rewrite_expr(expr, substitution, &mut context)).transpose()?;
                }
                def.asserts = def
                    .asserts
                    .into_iter()
                    .map(|expr| self.rewrite_expr(expr, substitution, &mut context))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Item::Invariant(def))
            }
            Item::Flow(def) => Ok(Item::Flow(def)),
            Item::Use(def) => Ok(Item::Use(def)),
        }
    }

    fn rewrite_fields_and_validity(
        &mut self,
        fields: &mut [Field],
        validity: &mut Option<ValidityBlock>,
        substitution: &HashMap<String, Type>,
        context: &mut RewriteContext,
        span: Span,
    ) -> Result<()> {
        for field in fields {
            field.ty = self.rewrite_type(&field.ty, substitution, field.span, context)?;
        }
        if let Some(validity) = validity {
            validity.predicates = validity
                .predicates
                .iter()
                .cloned()
                .map(|expr| self.rewrite_expr(expr, substitution, context))
                .collect::<Result<Vec<_>>>()?;
        }
        let _ = span;
        Ok(())
    }

    fn rewrite_params(
        &mut self,
        params: &mut [Param],
        substitution: &HashMap<String, Type>,
        context: &mut RewriteContext,
    ) -> Result<()> {
        for param in params {
            param.ty = self.rewrite_type(&param.ty, substitution, param.span, context)?;
            context.bindings.insert(param.name.clone(), param.ty.clone());
        }
        Ok(())
    }

    fn rewrite_aggregate_target(
        &mut self,
        target: &mut AggregateTarget,
        substitution: &HashMap<String, Type>,
        context: &mut RewriteContext,
    ) -> Result<()> {
        if let Some(name) = target.type_name.take() {
            target.type_name =
                Some(self.rewrite_type_designation(&name, &target.type_args, substitution, Span::default(), context)?);
            target.type_args.clear();
        }
        Ok(())
    }

    // Qualification is an admitted declaration path, not a new template.
    // Reuse an existing lexical import so both spellings retain its owner and
    // specialization provenance. Sorting prevents HashMap order from choosing
    // an alias when a declaration was imported more than once.
    fn template_binding(&self, name: &str) -> String {
        if self.structs.contains_key(name) || self.enums.contains_key(name) || self.functions.contains_key(name) {
            return name.to_owned();
        }
        if let Some(local) = name.strip_prefix(&format!("{}::", self.module_name))
            && (self.structs.contains_key(local) || self.enums.contains_key(local) || self.functions.contains_key(local))
        {
            return local.to_owned();
        }
        self.external_origins
            .iter()
            .filter(|(_, origin)| name == format!("{}::{}", origin.owner_module, origin.source_name))
            .map(|(local, _)| local.as_str())
            .min()
            .unwrap_or(name)
            .to_owned()
    }

    fn rewrite_type(
        &mut self,
        ty: &Type,
        substitution: &HashMap<String, Type>,
        span: Span,
        context: &mut RewriteContext,
    ) -> Result<Type> {
        match ty {
            Type::Applied(application) => {
                if substitution.contains_key(&application.constructor) {
                    return Err(generic_instantiation_error("type parameters cannot be applied as type constructors", span));
                }
                let mut application = application.try_map_types(|ty| self.rewrite_type(ty, substitution, span, context))?;
                for argument in &mut application.arguments {
                    if let TypeArgument::UnsignedReference(reference) = argument {
                        let value = crate::source_bounds::resolve(
                            &UnsignedBound::Reference(reference.clone()),
                            &self.bound_scope,
                            self.bound_resolver,
                        )?;
                        *argument = TypeArgument::UnsignedConstant(value);
                    }
                }
                application.constructor = self.template_binding(&application.constructor);
                let kind = if self.structs.contains_key(&application.constructor) {
                    Some(TemplateKind::Struct)
                } else if self.enums.contains_key(&application.constructor) {
                    Some(TemplateKind::Enum)
                } else {
                    None
                };
                if let Some(kind) = kind {
                    let args = application
                        .arguments
                        .iter()
                        .map(|argument| match argument {
                            TypeArgument::Type(ty) => Ok(ty.clone()),
                            TypeArgument::UnsignedConstant(_) | TypeArgument::UnsignedReference(_) => {
                                Err(generic_instantiation_error(
                                    "value-generic declarations accept type arguments, not constant arguments",
                                    span,
                                ))
                            }
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let concrete = self.enqueue(kind, &application.constructor, args, span)?;
                    context.record_applied_type(&application.constructor, &concrete);
                    Ok(Type::Named(concrete))
                } else {
                    Ok(Type::Applied(Box::new(application)))
                }
            }
            Type::Named(name) if substitution.contains_key(name) => {
                let substituted = substitution.get(name).expect("checked substitution").clone();
                self.rewrite_type(&substituted, &HashMap::new(), span, context)
            }
            Type::Named(name) => {
                let shape = self.data_shapes.get(name).cloned().map(|def| (def, None)).or_else(|| {
                    let (shape, member) = name.rsplit_once("::")?;
                    if substitution.contains_key(shape) {
                        return None;
                    }
                    self.data_shapes.get(shape).cloned().map(|def| (def, Some(member)))
                });
                if let Some((mut def, member)) = shape {
                    // Shape declarations have no parameters and resolve in
                    // their own scope, never a caller's generic substitution.
                    def.element = self.rewrite_type(&def.element, &HashMap::new(), def.span, context)?;
                    let values = crate::nested_values::declared_values(&def)?;
                    return match member {
                        None => Ok(values.source_type()),
                        Some("Item") => Ok(values.item_type()),
                        Some("Payload") => Ok(crate::nested_values::bytes_view(values.max_payload_bytes)),
                        _ => Err(CompileError::new("data_shape view types are Shape::Item and Shape::Payload", span)),
                    };
                }
                Ok(Type::Named(self.rewrite_type_name(name, substitution, span, context)?))
            }
            Type::Array(inner, len) => Ok(Type::Array(Box::new(self.rewrite_type(inner, substitution, span, context)?), *len)),
            Type::ArrayBound(inner, bound) => {
                let value = crate::source_bounds::resolve(bound, &self.bound_scope, self.bound_resolver)?;
                let length =
                    usize::try_from(value).map_err(|_| CompileError::new("array size exceeds the supported platform range", span))?;
                Ok(Type::Array(Box::new(self.rewrite_type(inner, substitution, span, context)?), length))
            }
            Type::Tuple(items) => Ok(Type::Tuple(
                items.iter().map(|item| self.rewrite_type(item, substitution, span, context)).collect::<Result<Vec<_>>>()?,
            )),
            Type::Ref(inner) => Ok(Type::Ref(Box::new(self.rewrite_type(inner, substitution, span, context)?))),
            Type::MutRef(inner) => Ok(Type::MutRef(Box::new(self.rewrite_type(inner, substitution, span, context)?))),
            primitive => Ok(primitive.clone()),
        }
    }

    fn rewrite_type_name(
        &mut self,
        name: &str,
        substitution: &HashMap<String, Type>,
        span: Span,
        context: &mut RewriteContext,
    ) -> Result<String> {
        if let Some(actual) = substitution.get(name) {
            return match self.rewrite_type(actual, &HashMap::new(), span, context)? {
                Type::Named(name) => Ok(name),
                _ => Err(generic_instantiation_error("this operation requires a nominal declaration", span)),
            };
        }
        if name.contains(['<', '>']) {
            return Err(generic_instantiation_error("nominal applications require retained type arguments", span));
        }
        Ok(name.to_string())
    }

    fn rewrite_type_designation(
        &mut self,
        name: &str,
        arguments: &[Type],
        substitution: &HashMap<String, Type>,
        span: Span,
        context: &mut RewriteContext,
    ) -> Result<String> {
        if arguments.is_empty() {
            return self.rewrite_type_name(name, substitution, span, context);
        }
        let application = Type::applied(name, arguments.iter().cloned().map(TypeArgument::Type).collect());
        match self.rewrite_type(&application, substitution, span, context)? {
            Type::Named(name) => Ok(name),
            _ => Err(generic_instantiation_error("this operation requires a resolved nominal declaration", span)),
        }
    }

    fn rewrite_stmt(&mut self, stmt: Stmt, substitution: &HashMap<String, Type>, context: &mut RewriteContext) -> Result<Stmt> {
        match stmt {
            Stmt::Lifecycle(mut value) => {
                let span = value.span();
                if let Some(ty) = value.cell_type_mut() {
                    *ty = self.rewrite_type_name(ty, substitution, span, context)?;
                }
                for expression in value.value_exprs_mut() {
                    *expression = self.rewrite_expr(expression.clone(), substitution, context)?;
                }
                Ok(Stmt::Lifecycle(value))
            }
            Stmt::Let(mut stmt) => {
                stmt.ty = stmt.ty.as_ref().map(|ty| self.rewrite_type(ty, substitution, stmt.span, context)).transpose()?;
                stmt.value = self.rewrite_expr(stmt.value, substitution, context)?;
                if let BindingPattern::Record(pattern) | BindingPattern::Required(pattern) = &mut stmt.pattern {
                    self.rewrite_match_pattern(pattern, context, stmt.span)?;
                }
                if let Some(ty) = stmt.ty.clone().or_else(|| self.infer_rewrite_expr_type(&stmt.value, context)) {
                    context.bind_pattern(&stmt.pattern, &ty);
                }
                Ok(Stmt::Let(stmt))
            }
            Stmt::Expr(expr) => Ok(Stmt::Expr(self.rewrite_expr(expr, substitution, context)?)),
            Stmt::Discard(expr) => Ok(Stmt::Discard(self.rewrite_expr(expr, substitution, context)?)),
            Stmt::Return(mut stmt) => {
                stmt.value = stmt.value.map(|expr| self.rewrite_expr(expr, substitution, context)).transpose()?;
                Ok(Stmt::Return(stmt))
            }
            Stmt::Break(_) | Stmt::Continue(_) => Ok(stmt),
            Stmt::If(mut stmt) => {
                stmt.condition = self.rewrite_expr(stmt.condition, substitution, context)?;
                stmt.then_branch = stmt
                    .then_branch
                    .into_iter()
                    .map(|stmt| self.rewrite_stmt(stmt, substitution, context))
                    .collect::<Result<Vec<_>>>()?;
                stmt.else_branch = stmt
                    .else_branch
                    .map(|branch| {
                        branch.into_iter().map(|stmt| self.rewrite_stmt(stmt, substitution, context)).collect::<Result<Vec<_>>>()
                    })
                    .transpose()?;
                Ok(Stmt::If(stmt))
            }
            Stmt::For(mut stmt) => {
                stmt.iterable = self.rewrite_expr(stmt.iterable, substitution, context)?;
                stmt.body =
                    stmt.body.into_iter().map(|stmt| self.rewrite_stmt(stmt, substitution, context)).collect::<Result<Vec<_>>>()?;
                Ok(Stmt::For(stmt))
            }
            Stmt::While(mut stmt) => {
                stmt.condition = self.rewrite_expr(stmt.condition, substitution, context)?;
                stmt.body =
                    stmt.body.into_iter().map(|stmt| self.rewrite_stmt(stmt, substitution, context)).collect::<Result<Vec<_>>>()?;
                Ok(Stmt::While(stmt))
            }
            Stmt::Borrow(mut stmt) => {
                stmt.body =
                    stmt.body.into_iter().map(|stmt| self.rewrite_stmt(stmt, substitution, context)).collect::<Result<Vec<_>>>()?;
                Ok(Stmt::Borrow(stmt))
            }
        }
    }

    fn rewrite_call_arguments(
        &mut self,
        call: &mut CallExpr,
        substitution: &HashMap<String, Type>,
        context: &mut RewriteContext,
    ) -> Result<()> {
        call.args = std::mem::take(&mut call.args)
            .into_iter()
            .map(|arg| self.rewrite_expr(arg, substitution, context))
            .collect::<Result<Vec<_>>>()?;
        call.type_args =
            call.type_args.iter().map(|ty| self.rewrite_type(ty, substitution, call.span, context)).collect::<Result<Vec<_>>>()?;
        Ok(())
    }

    fn rewrite_expr(&mut self, expr: Expr, substitution: &HashMap<String, Type>, context: &mut RewriteContext) -> Result<Expr> {
        let (projected, widen) = match &expr {
            Expr::Cast(cast) if cast.ty == Type::U64 => (cast.expr.as_ref(), Some(cast.span)),
            other => (other, None),
        };
        if matches!(projected, Expr::FieldAccess(_))
            && let Some((operation, call, path)) = crate::wire::projection(projected)
        {
            let mut call = call.clone();
            self.rewrite_call_arguments(&mut call, substitution, context)?;
            return self.wire.expand(operation, call, &path, widen);
        }
        match expr {
            Expr::Integer(_) | Expr::Bool(_) | Expr::String(_) | Expr::ByteString(_) | Expr::Identifier(_) => Ok(expr),
            Expr::Assign(mut value) => {
                value.target = Box::new(self.rewrite_expr(*value.target, substitution, context)?);
                value.value = Box::new(self.rewrite_expr(*value.value, substitution, context)?);
                Ok(Expr::Assign(value))
            }
            Expr::Binary(value) => self.rewrite_binary(value, substitution, context),
            Expr::Unary(mut value) => {
                value.expr = Box::new(self.rewrite_expr(*value.expr, substitution, context)?);
                Ok(Expr::Unary(value))
            }
            Expr::Call(mut call) => {
                call.func = Box::new(self.rewrite_expr(*call.func, substitution, context)?);
                self.rewrite_call_arguments(&mut call, substitution, context)?;

                let Expr::Identifier(path) = call.func.as_ref() else {
                    return Ok(Expr::Call(call));
                };
                let path = self.template_binding(path);
                if matches!(path.as_str(), crate::wire::VIEW | crate::wire::DECODE | crate::wire::FITS)
                    || (path == crate::wire::SIZE && !self.wire.local_size && !call.type_args.is_empty())
                {
                    return self.wire.expand(&path, call, &[], None);
                }
                if path == "dao::try_input_accumulated_rate" {
                    // A direct match may be the only mention of Option in this callable.
                    let option = self.enqueue(TemplateKind::Enum, "Option", vec![Type::U64], call.span)?;
                    context.record_applied_type("Option", &option);
                }
                if matches!(path.as_str(), "Option::unwrap" | "Option::expect" | "Option::unwrap_or") {
                    let helper = path.rsplit_once("::").map_or(path.as_str(), |(_, helper)| helper);
                    return Err(CompileError::new(
                        format!("{helper} is forbidden; use explicit match-based error handling"),
                        call.span,
                    ));
                }
                if self.functions.contains_key(&path) {
                    let type_args = if call.type_args.is_empty() {
                        let template = self.functions.get(&path).cloned().expect("known generic function");
                        self.infer_function_type_args(&template, &call.args, context, call.span)?
                    } else {
                        call.type_args.clone()
                    };
                    let concrete = self.enqueue(TemplateKind::Function, &path, type_args, call.span)?;
                    call.func = Box::new(Expr::Identifier(concrete));
                    call.type_args.clear();
                    return Ok(Expr::Call(call));
                }

                if let Some((enum_path, variant)) = path.rsplit_once("::")
                    && let enum_name = self.template_binding(enum_path)
                    && self.enums.contains_key(&enum_name)
                {
                    if call.type_args.is_empty() {
                        return Err(generic_instantiation_error(
                            format!("generic enum constructor '{}::{}' requires explicit type arguments", enum_name, variant),
                            call.span,
                        ));
                    }
                    let concrete = self.enqueue(TemplateKind::Enum, &enum_name, call.type_args.clone(), call.span)?;
                    context.record_applied_type(&enum_name, &concrete);
                    let no_payload = self
                        .enums
                        .get(&enum_name)
                        .and_then(|def| def.variants.iter().find(|candidate| candidate.name == variant))
                        .is_some_and(|variant| variant.fields.is_empty());
                    if no_payload && call.args.is_empty() {
                        return Ok(Expr::Identifier(format!("{}::{}", concrete, variant)));
                    }
                    call.func = Box::new(Expr::Identifier(format!("{}::{}", concrete, variant)));
                    call.type_args.clear();
                }
                Ok(Expr::Call(call))
            }
            Expr::FieldAccess(mut value) => {
                value.expr = Box::new(self.rewrite_expr(*value.expr, substitution, context)?);
                Ok(Expr::FieldAccess(value))
            }
            Expr::Index(mut value) => {
                value.expr = Box::new(self.rewrite_expr(*value.expr, substitution, context)?);
                value.index = Box::new(self.rewrite_expr(*value.index, substitution, context)?);
                Ok(Expr::Index(value))
            }
            Expr::Create(mut value) => {
                value.ty = self.rewrite_type_name(&value.ty, substitution, value.span, context)?;
                value.fields = self.rewrite_field_values(value.fields, substitution, context)?;
                value.lock = value.lock.map(|lock| self.rewrite_expr(*lock, substitution, context).map(Box::new)).transpose()?;
                Ok(Expr::Create(value))
            }
            Expr::Consume(mut value) => {
                value.expr = Box::new(self.rewrite_expr(*value.expr, substitution, context)?);
                Ok(Expr::Consume(value))
            }
            Expr::Destroy(mut value) => {
                value.expr = Box::new(self.rewrite_expr(*value.expr, substitution, context)?);
                Ok(Expr::Destroy(value))
            }
            Expr::ReadRef(mut value) => {
                value.ty = self.rewrite_type_designation(&value.ty, &value.type_args, substitution, value.span, context)?;
                value.type_args.clear();
                Ok(Expr::ReadRef(value))
            }
            Expr::Claim(mut value) => {
                value.receipt = Box::new(self.rewrite_expr(*value.receipt, substitution, context)?);
                Ok(Expr::Claim(value))
            }
            Expr::Settle(mut value) => {
                value.expr = Box::new(self.rewrite_expr(*value.expr, substitution, context)?);
                Ok(Expr::Settle(value))
            }
            Expr::CreateUnique(mut value) => {
                value.ty = self.rewrite_type_designation(&value.ty, &value.type_args, substitution, value.span, context)?;
                value.type_args.clear();
                value.fields = self.rewrite_field_values(value.fields, substitution, context)?;
                value.lock = value.lock.map(|lock| self.rewrite_expr(*lock, substitution, context).map(Box::new)).transpose()?;
                Ok(Expr::CreateUnique(value))
            }
            Expr::ReplaceUnique(mut value) => {
                value.expr = Box::new(self.rewrite_expr(*value.expr, substitution, context)?);
                value.ty = self.rewrite_type_designation(&value.ty, &value.type_args, substitution, value.span, context)?;
                value.type_args.clear();
                value.fields = self.rewrite_field_values(value.fields, substitution, context)?;
                Ok(Expr::ReplaceUnique(value))
            }
            Expr::Assert(mut value) => {
                value.condition = Box::new(self.rewrite_expr(*value.condition, substitution, context)?);
                value.message = Box::new(self.rewrite_expr(*value.message, substitution, context)?);
                Ok(Expr::Assert(value))
            }
            Expr::Require(mut value) => {
                value.condition = Box::new(self.rewrite_expr(*value.condition, substitution, context)?);
                value.message =
                    value.message.map(|message| self.rewrite_expr(*message, substitution, context).map(Box::new)).transpose()?;
                Ok(Expr::Require(value))
            }
            Expr::RequireBlock(mut value) => {
                value.expressions = value
                    .expressions
                    .into_iter()
                    .map(|expr| self.rewrite_expr(expr, substitution, context))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Expr::RequireBlock(value))
            }
            Expr::Preserve(_) => Ok(expr),
            Expr::ReplaceRelation(_) => Ok(expr),
            Expr::Block(stmts) => Ok(Expr::Block(
                stmts.into_iter().map(|stmt| self.rewrite_stmt(stmt, substitution, context)).collect::<Result<Vec<_>>>()?,
            )),
            Expr::Tuple(items) => Ok(Expr::Tuple(
                items.into_iter().map(|expr| self.rewrite_expr(expr, substitution, context)).collect::<Result<Vec<_>>>()?,
            )),
            Expr::Array(items) => Ok(Expr::Array(
                items.into_iter().map(|expr| self.rewrite_expr(expr, substitution, context)).collect::<Result<Vec<_>>>()?,
            )),
            Expr::If(mut value) => {
                value.condition = Box::new(self.rewrite_expr(*value.condition, substitution, context)?);
                value.then_branch = Box::new(self.rewrite_expr(*value.then_branch, substitution, context)?);
                value.else_branch = Box::new(self.rewrite_expr(*value.else_branch, substitution, context)?);
                Ok(Expr::If(value))
            }
            Expr::Cast(mut value) => {
                value.expr = Box::new(self.rewrite_expr(*value.expr, substitution, context)?);
                value.ty = self.rewrite_type(&value.ty, substitution, value.span, context)?;
                Ok(Expr::Cast(value))
            }
            Expr::Range(mut value) => {
                value.start = Box::new(self.rewrite_expr(*value.start, substitution, context)?);
                value.end = Box::new(self.rewrite_expr(*value.end, substitution, context)?);
                Ok(Expr::Range(value))
            }
            Expr::StructInit(mut value) => {
                value.ty = self.rewrite_type_designation(&value.ty, &value.type_args, substitution, value.span, context)?;
                value.type_args.clear();
                value.base = value.base.map(|base| self.rewrite_expr(*base, substitution, context).map(Box::new)).transpose()?;
                value.fields = self.rewrite_field_values(value.fields, substitution, context)?;
                Ok(Expr::StructInit(value))
            }
            Expr::Match(mut value) => {
                value.expr = Box::new(self.rewrite_expr(*value.expr, substitution, context)?);
                for arm in &mut value.arms {
                    self.rewrite_match_pattern(&mut arm.pattern, context, arm.span)?;
                    arm.value = self.rewrite_expr(arm.value.clone(), substitution, context)?;
                }
                Ok(Expr::Match(value))
            }
            Expr::StdlibCall(mut value) => {
                value.args =
                    value.args.into_iter().map(|arg| self.rewrite_expr(arg, substitution, context)).collect::<Result<Vec<_>>>()?;
                Ok(Expr::StdlibCall(value))
            }
        }
    }

    fn rewrite_binary(
        &mut self,
        root: BinaryExpr,
        substitution: &HashMap<String, Type>,
        context: &mut RewriteContext,
    ) -> Result<Expr> {
        enum Task {
            Visit(Expr),
            Join(BinaryOp, Span),
        }
        // The parser admits long operator chains. Rewrite their original tree
        // on the heap and visit operands in source order.
        let mut pending = vec![Task::Visit(Expr::Binary(root))];
        let mut rewritten = Vec::new();
        while let Some(task) = pending.pop() {
            match task {
                Task::Visit(Expr::Binary(BinaryExpr { op, left, right, span })) => {
                    pending.push(Task::Join(op, span));
                    pending.push(Task::Visit(*right));
                    pending.push(Task::Visit(*left));
                }
                Task::Visit(expr) => rewritten.push(self.rewrite_expr(expr, substitution, context)?),
                Task::Join(op, span) => {
                    let right = Box::new(rewritten.pop().expect("rewritten right operand"));
                    let left = Box::new(rewritten.pop().expect("rewritten left operand"));
                    rewritten.push(Expr::Binary(BinaryExpr { op, left, right, span }));
                }
            }
        }
        Ok(rewritten.pop().expect("rewritten binary expression"))
    }

    fn rewrite_match_pattern(&self, pattern: &mut MatchPattern, context: &RewriteContext, span: Span) -> Result<()> {
        match pattern {
            MatchPattern::Integer(_) | MatchPattern::NegatedInteger(_) | MatchPattern::Wildcard | MatchPattern::Binding(_) => Ok(()),
            MatchPattern::Tuple(items) | MatchPattern::Or(items) => {
                for item in items {
                    self.rewrite_match_pattern(item, context, span)?;
                }
                Ok(())
            }
            MatchPattern::Struct { path, fields, .. } => {
                if self.structs.contains_key(path.as_str()) {
                    *path = context
                        .concrete_type(path)
                        .ok_or_else(|| {
                            generic_instantiation_error(
                                format!("struct pattern '{}' is ambiguous; the callable must contain exactly one instantiation", path),
                                span,
                            )
                        })?
                        .to_string();
                }
                for (_, pattern) in fields {
                    self.rewrite_match_pattern(pattern, context, span)?;
                }
                Ok(())
            }
            MatchPattern::Variant { path, fields } => {
                if let Some((enum_name, variant)) = path.rsplit_once("::")
                    && self.enums.contains_key(enum_name)
                {
                    let concrete = context.concrete_type(enum_name).ok_or_else(|| {
                        generic_instantiation_error(
                            format!(
                                "match pattern '{}' is ambiguous; the callable must contain exactly one '{}' instantiation",
                                path, enum_name
                            ),
                            span,
                        )
                    })?;
                    *path = format!("{}::{}", concrete, variant);
                }
                for field in fields {
                    self.rewrite_match_pattern(field, context, span)?;
                }
                Ok(())
            }
        }
    }

    fn rewrite_field_values(
        &mut self,
        fields: Vec<(String, Expr)>,
        substitution: &HashMap<String, Type>,
        context: &mut RewriteContext,
    ) -> Result<Vec<(String, Expr)>> {
        fields.into_iter().map(|(name, value)| Ok((name, self.rewrite_expr(value, substitution, context)?))).collect()
    }

    fn infer_function_type_args(&self, template: &FnDef, args: &[Expr], context: &RewriteContext, span: Span) -> Result<Vec<Type>> {
        if template.params.len() != args.len() {
            return Err(generic_instantiation_error(
                format!(
                    "generic function '{}' expects {} value argument(s), got {}",
                    template.name,
                    template.params.len(),
                    args.len()
                ),
                span,
            ));
        }
        let param_names = template.type_params.iter().map(|param| param.name.as_str()).collect::<HashSet<_>>();
        let mut inferred = HashMap::<String, Type>::new();
        for (formal, expr) in template.params.iter().zip(args) {
            let Some(actual) = self.infer_rewrite_expr_type(expr, context) else {
                continue;
            };
            unify_generic_type(&formal.ty, &actual, &param_names, &mut inferred, &self.origins, span)?;
        }
        template
            .type_params
            .iter()
            .map(|param| {
                inferred.get(&param.name).cloned().ok_or_else(|| {
                    generic_instantiation_error(
                        format!(
                            "cannot infer type parameter '{}' for generic function '{}'; supply explicit type arguments",
                            param.name, template.name
                        ),
                        span,
                    )
                })
            })
            .collect()
    }

    fn infer_rewrite_expr_type(&self, expr: &Expr, context: &RewriteContext) -> Option<Type> {
        match expr {
            Expr::Integer(value) if *value <= u64::MAX as u128 => Some(Type::U64),
            Expr::Integer(_) => Some(Type::U128),
            Expr::Bool(_) => Some(Type::Bool),
            Expr::ByteString(bytes) => Some(Type::Array(Box::new(Type::U8), bytes.len())),
            Expr::Identifier(name) => context.bindings.get(name).cloned(),
            Expr::StructInit(value) => Some(Type::Named(value.ty.clone())),
            Expr::Array(items) if !items.is_empty() => {
                let first = self.infer_rewrite_expr_type(&items[0], context)?;
                items
                    .iter()
                    .skip(1)
                    .all(|item| self.infer_rewrite_expr_type(item, context).as_ref() == Some(&first))
                    .then(|| Type::Array(Box::new(first), items.len()))
            }
            Expr::Tuple(items) => {
                Some(Type::Tuple(items.iter().map(|item| self.infer_rewrite_expr_type(item, context)).collect::<Option<Vec<_>>>()?))
            }
            Expr::Cast(value) => Some(value.ty.clone()),
            Expr::FieldAccess(value) => {
                let owner = self.infer_rewrite_expr_type(&value.expr, context)?;
                let Type::Named(name) = owner else {
                    return None;
                };
                let origin = self.origins.get(&name)?;
                let template = self.structs.get(&origin.local_template)?;
                let args = &origin.arguments;
                let substitution = template
                    .type_params
                    .iter()
                    .zip(args.iter().cloned())
                    .map(|(param, arg)| (param.name.clone(), arg))
                    .collect::<HashMap<_, _>>();
                let field = template.fields.iter().find(|field| field.name == value.field)?;
                substitute_type_pure(&field.ty, &substitution)
            }
            Expr::Call(call) => match call.func.as_ref() {
                Expr::Identifier(name) => {
                    let origin = self.origins.get(name)?;
                    let args = &origin.arguments;
                    let template = self.functions.get(&origin.local_template)?;
                    let substitution = template
                        .type_params
                        .iter()
                        .zip(args.iter().cloned())
                        .map(|(param, arg)| (param.name.clone(), arg))
                        .collect::<HashMap<_, _>>();
                    template.return_type.as_ref().and_then(|ty| substitute_type_pure(ty, &substitution))
                }
                _ => None,
            },
            _ => None,
        }
    }
}

fn intersect_abilities(sets: impl Iterator<Item = HashSet<ValueAbility>>) -> HashSet<ValueAbility> {
    let mut sets = sets.peekable();
    let Some(mut result) = sets.next() else {
        return ValueAbility::ALL.into_iter().filter(|ability| *ability != ValueAbility::Cell).collect();
    };
    for set in sets {
        result.retain(|ability| set.contains(ability));
    }
    result
}

fn unify_generic_type(
    formal: &Type,
    actual: &Type,
    params: &HashSet<&str>,
    inferred: &mut HashMap<String, Type>,
    origins: &BTreeMap<String, SpecializationOrigin>,
    span: Span,
) -> Result<()> {
    if let Type::Named(name) = formal
        && params.contains(name.as_str())
    {
        let actual = canonical_generic_argument(actual, 0, span)?;
        if let Some(previous) = inferred.get(name) {
            if previous != &actual {
                return Err(generic_instantiation_error(
                    format!(
                        "generic type inference for '{}' is inconsistent: '{}' versus '{}'",
                        name,
                        render_type(previous),
                        render_type(&actual)
                    ),
                    span,
                ));
            }
        } else {
            inferred.insert(name.clone(), actual);
        }
        return Ok(());
    }
    match (formal, actual) {
        (Type::Array(formal, formal_len), Type::Array(actual, actual_len)) if formal_len == actual_len => {
            unify_generic_type(formal, actual, params, inferred, origins, span)
        }
        (Type::Tuple(formal), Type::Tuple(actual)) if formal.len() == actual.len() => {
            for (formal, actual) in formal.iter().zip(actual) {
                unify_generic_type(formal, actual, params, inferred, origins, span)?;
            }
            Ok(())
        }
        (Type::Ref(formal), Type::Ref(actual)) | (Type::MutRef(formal), Type::MutRef(actual)) => {
            unify_generic_type(formal, actual, params, inferred, origins, span)
        }
        (Type::Applied(formal), _) => {
            let retained;
            let actual = match actual {
                Type::Applied(application) => application.as_ref(),
                Type::Named(name) => {
                    let Some(origin) = origins.get(name) else { return Ok(()) };
                    retained = TypeApplication::new(
                        origin.local_template.clone(),
                        origin.arguments.iter().cloned().map(TypeArgument::Type).collect(),
                    );
                    &retained
                }
                _ => return Ok(()),
            };
            if formal.constructor == actual.constructor && formal.arguments.len() == actual.arguments.len() {
                for (formal, actual) in formal.arguments.iter().zip(&actual.arguments) {
                    match (formal, actual) {
                        (TypeArgument::Type(formal), TypeArgument::Type(actual)) => {
                            unify_generic_type(formal, actual, params, inferred, origins, span)?
                        }
                        (TypeArgument::UnsignedConstant(formal), TypeArgument::UnsignedConstant(actual)) if formal == actual => {}
                        _ => {
                            return Err(generic_instantiation_error(
                                "generic application argument kinds or constants do not match",
                                span,
                            ))
                        }
                    }
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Unit has one specialization meaning regardless of whether the source parser
/// encountered an empty tuple or a producer supplied `Unit`. Normalize the tree
/// before retaining provenance so the same canonical symbol cannot acquire two
/// distinct argument payloads. This is a structural operation, never a text
/// round trip, and applies equally to type and function specializations.
fn canonical_generic_argument(ty: &Type, depth: usize, span: Span) -> Result<Type> {
    if depth > MAX_GENERIC_NESTING {
        return Err(generic_budget_error("generic argument exceeds the nesting bound", span));
    }
    Ok(match ty {
        Type::Tuple(items) if items.is_empty() => Type::Unit,
        Type::Tuple(items) => {
            Type::Tuple(items.iter().map(|ty| canonical_generic_argument(ty, depth + 1, span)).collect::<Result<Vec<_>>>()?)
        }
        Type::Array(inner, length) => Type::Array(Box::new(canonical_generic_argument(inner, depth + 1, span)?), *length),
        Type::Ref(inner) => Type::Ref(Box::new(canonical_generic_argument(inner, depth + 1, span)?)),
        Type::MutRef(inner) => Type::MutRef(Box::new(canonical_generic_argument(inner, depth + 1, span)?)),
        Type::Applied(application) => {
            Type::Applied(Box::new(application.try_map_types(|ty| canonical_generic_argument(ty, depth + 1, span))?))
        }
        other => other.clone(),
    })
}

fn substitute_type_pure(ty: &Type, substitution: &HashMap<String, Type>) -> Option<Type> {
    match ty {
        Type::Applied(application) => {
            if substitution.contains_key(&application.constructor) {
                return None;
            }
            Some(Type::Applied(Box::new(application.try_map_types(|ty| substitute_type_pure(ty, substitution).ok_or(())).ok()?)))
        }
        Type::Named(name) if substitution.contains_key(name) => substitution.get(name).cloned(),
        Type::Array(inner, len) => Some(Type::Array(Box::new(substitute_type_pure(inner, substitution)?), *len)),
        Type::Tuple(items) => {
            Some(Type::Tuple(items.iter().map(|item| substitute_type_pure(item, substitution)).collect::<Option<Vec<_>>>()?))
        }
        Type::Ref(inner) => Some(Type::Ref(Box::new(substitute_type_pure(inner, substitution)?))),
        Type::MutRef(inner) => Some(Type::MutRef(Box::new(substitute_type_pure(inner, substitution)?))),
        other => Some(other.clone()),
    }
}

fn item_decl_name(item: &Item) -> Option<&str> {
    match item {
        Item::BoundPolicy(def) => Some(def.name()),
        Item::DataShape(def) => Some(&def.name),
        Item::Collections(def) => Some(&def.name),
        Item::CellRoles(def) => Some(&def.name),
        Item::Resource(def) => Some(&def.name),
        Item::Struct(def) => Some(&def.name),
        Item::Invariant(def) => Some(&def.name),
        Item::Const(def) => Some(&def.name),
        Item::Enum(def) => Some(&def.name),
        Item::Action(def) => Some(&def.name),
        Item::Function(def) => Some(&def.name),
        Item::Lock(def) => Some(&def.name),
        Item::Flow(_) | Item::Use(_) => None,
    }
}

fn item_span(item: &Item) -> Span {
    match item {
        Item::BoundPolicy(def) => def.span(),
        Item::DataShape(def) => def.span,
        Item::Collections(def) => def.span,
        Item::CellRoles(def) => def.span,
        Item::Resource(def) => def.span,
        Item::Struct(def) => def.span,
        Item::Flow(def) => def.span,
        Item::Invariant(def) => def.span,
        Item::Const(def) => def.span,
        Item::Enum(def) => def.span,
        Item::Action(def) => def.span,
        Item::Function(def) => def.span,
        Item::Lock(def) => def.span,
        Item::Use(def) => def.span,
    }
}

fn kind_key(kind: TemplateKind) -> &'static str {
    match kind {
        TemplateKind::Struct => "struct",
        TemplateKind::Enum => "enum",
        TemplateKind::Function => "fn",
    }
}

fn generic_declaration_error(message: impl Into<String>, span: Span) -> CompileError {
    CompileError::new(message, span).with_code(crate::error::DiagnosticCode::E2110)
}

fn generic_instantiation_error(message: impl Into<String>, span: Span) -> CompileError {
    CompileError::new(message, span).with_code(crate::error::DiagnosticCode::E2111)
}

fn generic_budget_error(message: impl Into<String>, span: Span) -> CompileError {
    CompileError::new(message, span).with_code(crate::error::DiagnosticCode::E2112)
}

pub(crate) fn monomorph_name(
    base: &str,
    args: &[Type],
    origins: &BTreeMap<String, SpecializationOrigin>,
    span: Span,
) -> Result<String> {
    let canonical = args.iter().map(|ty| render_type_identity(ty, origins)).collect::<Vec<_>>().join(",");
    let encoded = canonical.as_bytes().iter().map(|byte| format!("{:02x}", byte)).collect::<String>();
    let name = format!("{}{}{}", base, MONO_MARKER, encoded);
    if name.len() > MAX_MONOMORPH_NAME_BYTES {
        return Err(generic_budget_error(
            format!("monomorphized identity for '{}' exceeds {} bytes", base, MAX_MONOMORPH_NAME_BYTES),
            span,
        ));
    }
    Ok(name)
}

pub(crate) fn render_type(ty: &Type) -> String {
    ty.source_text()
}

/// Source declarations bind their own type parameters before consulting the
/// concrete specialization index. A parameter can shadow any generated key.
pub(crate) struct SourceTypeRenderer<'a> {
    origins: &'a BTreeMap<String, SpecializationOrigin>,
    parameters: BTreeSet<&'a str>,
}

impl<'a> SourceTypeRenderer<'a> {
    pub(crate) fn new(origins: &'a BTreeMap<String, SpecializationOrigin>, parameters: &'a [TypeParam]) -> Self {
        Self { origins, parameters: parameters.iter().map(|parameter| parameter.name.as_str()).collect() }
    }

    pub(crate) fn render(&self, ty: &Type) -> String {
        match ty {
            Type::Applied(application) => {
                application.render(",", |ty| self.render(ty).chars().filter(|ch| !ch.is_whitespace()).collect())
            }
            Type::Array(inner, len) => format!("[{}; {}]", self.render(inner), len),
            Type::Tuple(items) => format!("({})", items.iter().map(|ty| self.render(ty)).collect::<Vec<_>>().join(", ")),
            Type::Named(name) if self.parameters.contains(name.as_str()) => name.clone(),
            Type::Named(name) => source_type_name(name, self.origins),
            Type::Ref(inner) => format!("&{}", self.render(inner)),
            Type::MutRef(inner) => format!("&mut {}", self.render(inner)),
            primitive => render_type(primitive),
        }
    }
}

pub(crate) fn render_source_type(ty: &Type, origins: &BTreeMap<String, SpecializationOrigin>) -> String {
    SourceTypeRenderer::new(origins, &[]).render(ty)
}

fn render_type_identity(ty: &Type, origins: &BTreeMap<String, SpecializationOrigin>) -> String {
    match ty {
        Type::Array(inner, len) => format!("[{};{}]", render_type_identity(inner, origins), len),
        Type::Tuple(items) => format!("({})", items.iter().map(|ty| render_type_identity(ty, origins)).collect::<Vec<_>>().join(",")),
        Type::Ref(inner) => format!("&{}", render_type_identity(inner, origins)),
        Type::MutRef(inner) => format!("&mut {}", render_type_identity(inner, origins)),
        Type::Named(name) => source_type_name(name, origins),
        Type::Applied(application) => {
            application.render(",", |ty| render_type_identity(ty, origins).chars().filter(|ch| !ch.is_whitespace()).collect())
        }
        primitive => render_type(primitive),
    }
}

fn source_type_name(name: &str, origins: &BTreeMap<String, SpecializationOrigin>) -> String {
    if let Some(origin) = origins.get(name) {
        let args = origin.arguments.iter().map(|ty| render_type_identity(ty, origins)).collect::<Vec<_>>().join(",");
        return format!("{}<{}>", origin.local_template, args);
    }
    name.chars().filter(|ch| !ch.is_whitespace()).collect()
}

fn primitive_type_name(name: &str) -> Option<Type> {
    Some(match name {
        "u8" => Type::U8,
        "u16" => Type::U16,
        "u32" => Type::U32,
        "i32" => Type::I32,
        "u64" => Type::U64,
        "u128" => Type::U128,
        "bool" => Type::Bool,
        "Address" => Type::Address,
        "Hash" => Type::Hash,
        "()" => Type::Unit,
        _ => return None,
    })
}

pub(crate) fn applied_type(name: &str) -> Option<(&str, Vec<String>)> {
    let start = name.find('<')?;
    if !name.ends_with('>') {
        return None;
    }
    let base = name[..start].trim();
    let inner = &name[start + 1..name.len() - 1];
    Some((base, split_top_level(inner, ',')?))
}

fn split_top_level(input: &str, separator: char) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut angle = 0usize;
    let mut square = 0usize;
    let mut paren = 0usize;
    for (index, ch) in input.char_indices() {
        match ch {
            '<' => angle = angle.checked_add(1)?,
            '>' => angle = angle.checked_sub(1)?,
            '[' => square = square.checked_add(1)?,
            ']' => square = square.checked_sub(1)?,
            '(' => paren = paren.checked_add(1)?,
            ')' => paren = paren.checked_sub(1)?,
            _ => {}
        }
        if ch == separator && angle == 0 && square == 0 && paren == 0 {
            let part = input[start..index].trim();
            if part.is_empty() {
                return None;
            }
            parts.push(part.to_string());
            start = index + ch.len_utf8();
        }
    }
    if angle != 0 || square != 0 || paren != 0 {
        return None;
    }
    let tail = input[start..].trim();
    if tail.is_empty() {
        return None;
    }
    parts.push(tail.to_string());
    Some(parts)
}

pub(crate) fn parse_type_repr(input: &str) -> Option<Type> {
    let input = input.trim();
    if let Some(primitive) = primitive_type_name(input) {
        return Some(primitive);
    }
    if let Some(inner) = input.strip_prefix("&mut ") {
        return Some(Type::MutRef(Box::new(parse_type_repr(inner)?)));
    }
    if let Some(inner) = input.strip_prefix('&') {
        return Some(Type::Ref(Box::new(parse_type_repr(inner)?)));
    }
    if input.starts_with('[') && input.ends_with(']') {
        let body = &input[1..input.len() - 1];
        let parts = split_top_level(body, ';')?;
        if parts.len() != 2 {
            return None;
        }
        return Some(Type::Array(Box::new(parse_type_repr(&parts[0])?), parts[1].parse().ok()?));
    }
    if input.starts_with('(') && input.ends_with(')') {
        let body = &input[1..input.len() - 1];
        if body.trim().is_empty() {
            return Some(Type::Unit);
        }
        return Some(Type::Tuple(split_top_level(body, ',')?.iter().map(|part| parse_type_repr(part)).collect::<Option<Vec<_>>>()?));
    }
    if let Some((constructor, arguments)) = applied_type(input) {
        let arguments = arguments
            .iter()
            .map(|argument| {
                if !argument.is_empty() && argument.bytes().all(|byte| byte.is_ascii_digit()) {
                    Some(TypeArgument::UnsignedConstant(argument.parse().ok()?))
                } else {
                    Some(TypeArgument::Type(parse_type_repr(argument)?))
                }
            })
            .collect::<Option<Vec<_>>>()?;
        return Some(Type::applied(constructor, arguments));
    }
    if input.is_empty()
        || input.chars().any(|ch| !(ch.is_alphanumeric() || matches!(ch, '_' | ':')))
        || input.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    Some(Type::Named(input.to_string()))
}

fn type_contains_shape(ty: &Type, shape: &str) -> bool {
    match ty {
        Type::Named(name) if name == shape || name.strip_prefix(shape).is_some_and(|suffix| suffix.starts_with("::")) => true,
        Type::Applied(application) => {
            application.constructor == shape
                || application.constructor.strip_prefix(shape).is_some_and(|suffix| suffix.starts_with("::"))
                || application.arguments.iter().filter_map(TypeArgument::as_type).any(|ty| type_contains_shape(ty, shape))
        }
        Type::Array(inner, _) | Type::Ref(inner) | Type::MutRef(inner) => type_contains_shape(inner, shape),
        Type::Tuple(items) => items.iter().any(|item| type_contains_shape(item, shape)),
        _ => false,
    }
}

fn type_contains_param(ty: &Type, param: &str) -> bool {
    match ty {
        Type::Named(name) if name == param => true,
        Type::Applied(application) => {
            application.constructor == param
                || application.arguments.iter().filter_map(TypeArgument::as_type).any(|ty| type_contains_param(ty, param))
        }
        Type::Array(inner, _) | Type::Ref(inner) | Type::MutRef(inner) => type_contains_param(inner, param),
        Type::Tuple(items) => items.iter().any(|item| type_contains_param(item, param)),
        _ => false,
    }
}

fn type_nesting(ty: &Type) -> usize {
    match ty {
        Type::Array(inner, _) | Type::Ref(inner) | Type::MutRef(inner) => 1 + type_nesting(inner),
        Type::Tuple(items) => 1 + items.iter().map(type_nesting).max().unwrap_or(0),
        Type::Applied(application) => {
            1 + application.arguments.iter().filter_map(TypeArgument::as_type).map(type_nesting).max().unwrap_or(0)
        }
        _ => 1,
    }
}

/// Concrete prelude type shared by checked readers and their IR lowering.
pub(crate) fn option_u64_name() -> String {
    monomorph_name("Option", &[Type::U64], &BTreeMap::new(), Span::default())
        .expect("the fixed Option<u64> specialization fits the identity budget")
}

pub(crate) fn builtin_option_template() -> EnumDef {
    let span = Span::default();
    EnumDef {
        origin: DefinitionOrigin::Source,
        name: "Option".to_string(),
        type_params: vec![TypeParam {
            uses_fixed_value_profile: false,
            name: "T".to_string(),
            constraints: vec![
                ValueAbility::Copy,
                ValueAbility::Drop,
                ValueAbility::Store,
                ValueAbility::Fixed,
                ValueAbility::Serializable,
                ValueAbility::NonLinear,
            ],
            phantom: false,
            span,
        }],
        abilities: vec![
            ValueAbility::Copy,
            ValueAbility::Drop,
            ValueAbility::Store,
            ValueAbility::Fixed,
            ValueAbility::Serializable,
            ValueAbility::NonLinear,
        ],
        variants: vec![
            EnumVariant { name: "None".to_string(), fields: Vec::new(), span },
            EnumVariant { name: "Some".to_string(), fields: vec![Type::Named("T".to_string())], span },
        ],
        span,
    }
}

/// Identify the closed prelude instance from retained provenance and its
/// concrete shape. A generated-looking label or an equal width is insufficient.
pub(crate) fn is_builtin_option_specialization(module: &Module, name: &str) -> bool {
    let Some(origin) = module.specializations.get(name) else { return false };
    let [argument] = origin.arguments.as_slice() else { return false };
    if origin.kind != SpecializationKind::Enum
        || origin.template.module != module.name
        || origin.template.name != "Option"
        || origin.local_template != "Option"
        || module.interface_templates.iter().any(|item| item.name() == Some("Option"))
    {
        return false;
    }
    let Some(Item::Enum(definition)) = module.items.iter().find(|item| item.name() == Some(name)) else { return false };
    definition.origin == DefinitionOrigin::Specialization
        && definition.type_params.is_empty()
        && definition.abilities == builtin_option_template().abilities
        && matches!(definition.variants.as_slice(), [none, some]
            if none.name == "None" && none.fields.is_empty()
                && some.name == "Some" && some.fields.as_slice() == [argument.clone()])
}

/// Validate the producer's retained payload before projection or IR admission.
/// Cycles and missing payloads cannot become ordinary declarations or trigger
/// unbounded recursive identity rendering.
pub(crate) fn validate_specialization_origins(module: &Module) -> Result<()> {
    fn origin_height(
        name: &str,
        origins: &BTreeMap<String, SpecializationOrigin>,
        active: &mut HashSet<String>,
        heights: &mut HashMap<String, usize>,
    ) -> Result<usize> {
        if let Some(height) = heights.get(name) {
            return Ok(*height);
        }
        if !active.insert(name.into()) {
            return Err(generic_budget_error("cyclic retained specialization provenance", Span::default()));
        }
        if active.len() > MAX_GENERIC_NESTING {
            return Err(generic_budget_error("retained specialization provenance exceeds its nesting bound", Span::default()));
        }
        let origin = &origins[name];
        let mut height = 1;
        for argument in &origin.arguments {
            height = height.max(1 + type_height(argument, origins, active, heights)?);
        }
        active.remove(name);
        if height > MAX_GENERIC_NESTING {
            return Err(generic_budget_error("retained specialization provenance exceeds its nesting bound", Span::default()));
        }
        heights.insert(name.into(), height);
        Ok(height)
    }
    fn type_height(
        ty: &Type,
        origins: &BTreeMap<String, SpecializationOrigin>,
        active: &mut HashSet<String>,
        heights: &mut HashMap<String, usize>,
    ) -> Result<usize> {
        Ok(match ty {
            Type::Named(name) if origins.contains_key(name) => origin_height(name, origins, active, heights)?,
            Type::Applied(application) => {
                let mut height = 1;
                for argument in application.arguments.iter().filter_map(TypeArgument::as_type) {
                    height = height.max(1 + type_height(argument, origins, active, heights)?);
                }
                height
            }
            Type::Array(inner, _) | Type::Ref(inner) | Type::MutRef(inner) => 1 + type_height(inner, origins, active, heights)?,
            Type::Tuple(items) => {
                let mut height = 1;
                for item in items {
                    height = height.max(1 + type_height(item, origins, active, heights)?);
                }
                height
            }
            _ => 1,
        })
    }
    for item in &module.items {
        let Some(name) = item.name() else { continue };
        if item.is_specialization() && !module.specializations.contains_key(name) {
            return Err(generic_instantiation_error("generated declaration has no retained specialization origin", item_span(item)));
        }
        if !item.is_specialization() && module.specializations.contains_key(name) {
            return Err(generic_instantiation_error("source declaration cannot claim specialization provenance", item_span(item)));
        }
    }
    let mut heights = HashMap::new();
    for name in module.specializations.keys() {
        origin_height(name, &module.specializations, &mut HashSet::new(), &mut heights)?;
    }
    for (name, origin) in module.specializations.iter() {
        if monomorph_name(&origin.local_template, &origin.arguments, &module.specializations, Span::default())? != *name {
            return Err(generic_instantiation_error(
                "retained specialization origin does not encode its assigned symbol",
                Span::default(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod application_tests {
    use super::*;

    fn parse(source: &str) -> Module {
        crate::parser::parse(&crate::lexer::lex(source).unwrap()).unwrap()
    }

    #[test]
    fn monomorphization_rewrites_long_binary_chains_with_generic_operands() {
        let terms = (0..128).map(|value| format!("same::<u64>({value})")).collect::<Vec<_>>();
        let expression = format!("{} - ({})", terms[..96].join(" + "), terms[96..].join(" + "));
        let source = format!(
            "module chains; pub fn same<T: fixed_value>(value: T) -> T {{ value }} pub action probe() -> u64 {{ return {expression}; }}"
        );
        let specialized = monomorphize(&parse(&source)).unwrap();
        validate_specialization_origins(&specialized).unwrap();

        let checks = terms.iter().enumerate().map(|(value, term)| format!("{term} == {value}")).collect::<Vec<_>>();
        let predicate = checks.join(" && ");
        let action = format!(
            "module chains; pub fn same<T: fixed_value>(value: T) -> T {{ value }} pub action probe() {{ require {predicate}; }}"
        );
        crate::compile_metadata(&action, crate::CellScriptEdition::Edition2027, None).unwrap();
        let invalid = action.replace("; }", " && 1; }");
        let error = crate::compile_metadata(&invalid, crate::CellScriptEdition::Edition2027, None).unwrap_err();
        assert!(error.message.contains("logical operations require boolean types"), "{error}");
    }

    #[test]
    fn parser_preserves_constant_kind_and_nested_source_types() {
        let module =
            parse("module types; pub struct View { data: Family<Vec<(Hash, ())>, 340282366920938463463374607431768211455>, }");
        let Item::Struct(record) = &module.items[0] else { panic!("expected struct") };
        let Type::Applied(family) = &record.fields[0].ty else { panic!("application became a name") };
        assert_eq!(family.constructor, "Family");
        assert_eq!(family.arguments[1], TypeArgument::UnsignedConstant(u128::MAX));
        let TypeArgument::Type(Type::Applied(vector)) = &family.arguments[0] else { panic!("nested application became a name") };
        assert_eq!(vector.unary_type("Vec"), Some(&Type::Tuple(vec![Type::Hash, Type::Unit])));
        assert_eq!(record.fields[0].ty.source_text(), "Family<Vec<(Hash, ())>, 340282366920938463463374607431768211455>");
        assert!(parse_type_repr("16").is_none(), "a constant is not a nominal type");
        assert_eq!(parse_type_repr(&record.fields[0].ty.source_text()).unwrap().source_text(), record.fields[0].ty.source_text());
    }

    #[test]
    fn constructor_arguments_survive_parsing_until_specialization() {
        let source = "module constructors; pub struct Box<T: fixed_value> { value: T, } pub fn build<T: fixed_value>(value: T) -> Box<T> { new Box<T> { value: value, } } pub action probe() -> u64 {  let box = build::<u64>(42); return box.value; }";
        let module = parse(source);
        let Item::Function(function) = &module.items[1] else { panic!("expected function") };
        let Stmt::Expr(Expr::StructInit(init)) = &function.body[0] else { panic!("expected constructor") };
        assert_eq!(init.ty, "Box");
        assert_eq!(init.type_args, vec![Type::Named("T".into())]);
        let specialized = monomorphize(&module).unwrap();
        validate_specialization_origins(&specialized).unwrap();

        let mut malformed = module;
        let Item::Function(function) = &mut malformed.items[1] else { unreachable!() };
        let Stmt::Expr(Expr::StructInit(init)) = &mut function.body[0] else { unreachable!() };
        init.ty = "Box<T>".into();
        init.type_args.clear();
        assert_eq!(monomorphize(&malformed).unwrap_err().code.as_deref(), Some("E2111"));
    }

    #[test]
    fn nested_application_inference_and_substitution_preserve_type_nodes() {
        let module = parse(
            "module apply; pub fn count<T>(value: Vec<T>) -> u64 { 0 } pub action probe(witness value: Vec<u64>) -> u64 {  return count(value); }",
        );
        let concrete = monomorphize(&module).unwrap();
        validate_specialization_origins(&concrete).unwrap();
        let function = concrete
            .items
            .iter()
            .find_map(|item| match item {
                Item::Function(function) if function.origin == DefinitionOrigin::Specialization => Some(function),
                _ => None,
            })
            .unwrap();
        assert_eq!(function.params[0].ty, Type::applied("Vec", vec![TypeArgument::Type(Type::U64)]));
        let origin = &concrete.specializations[&function.name];
        assert_eq!(origin.arguments, vec![Type::U64]);
    }

    #[test]
    fn constants_cannot_instantiate_type_parameters_or_become_constructors() {
        for source in [
            "module kinds; private struct Box<T> { value: T, } pub action probe(value: Box<16>) -> u64 {  return 0; }",
            "module kinds; pub fn bad<F>(value: F<u64>) -> u64 { 0 } pub action probe() -> u64 {  return bad::<u64>(0); }",
        ] {
            let error = monomorphize(&parse(source)).unwrap_err();
            assert_eq!(error.code.as_deref(), Some("E2111"), "{error}");
        }
    }
}
