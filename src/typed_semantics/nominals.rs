//! Source declaration owners and import scopes survive pruning. These are
//! symbolic contracts; executable availability and effects belong to checked IR.
use crate::ast::{Capability, Field, IdentityPolicy, Item, Module, TypeIdentity, ValueAbility};
use crate::ModuleResolver;
use cellscript_artifact_checker::{
    interface::{InterfaceParam, InterfaceTypeParameter},
    GenericDeclarationCatalog, NominalDeclarationBinding, NominalDeclarationCatalog, NominalDeclarationContract,
    NominalDeclarationScope, NominalLayoutBinding, SourceCallableContract, SourceConstantContract, TypedSemanticGenericField,
    TypedSemanticGenericVariant, NOMINAL_DECLARATION_CATALOG_SCHEMA,
};
use std::collections::{BTreeMap, BTreeSet};

const MAX_CATALOG_CALLABLES: usize = 128;

/// Aliases and interface-designating handle leaves require independent source
/// bindings even when optional source export is disabled. Inspect retained
/// structures, never equal layouts or rendered type text.
pub(crate) fn required_declaration_evidence(ir: &crate::ir::IrModule) -> bool {
    use crate::ir::{IrItem, IrType};
    fn ir_handle(ty: &IrType) -> bool {
        match ty {
            IrType::OpenHandle(_) => true,
            IrType::Array(inner, _)
            | IrType::Ref(inner)
            | IrType::MutRef(inner)
            | IrType::Commitment(inner)
            | IrType::Opening(inner) => ir_handle(inner),
            IrType::Tuple(items) => items.iter().any(ir_handle),
            IrType::Vector(element) => element.as_deref().is_some_and(ir_handle),
            IrType::Context(view) => view.schema().is_some_and(|schema| ir_handle(schema)),
            IrType::Bounded(collection) => ir_handle(&collection.element_type),
            IrType::Applied(application) => application.arguments.iter().filter_map(crate::ast::TypeArgument::as_type).any(ir_handle),
            _ => false,
        }
    }
    fn source_handle(ty: &crate::ast::Type) -> bool {
        use crate::ast::{Type, TypeArgument};
        ty.as_open_handle().is_some()
            || match ty {
                Type::Applied(application) => application.arguments.iter().filter_map(TypeArgument::as_type).any(source_handle),
                Type::Array(inner, _) | Type::Ref(inner) | Type::MutRef(inner) => source_handle(inner),
                Type::Tuple(items) => items.iter().any(source_handle),
                _ => false,
            }
    }
    let mut owners = BTreeSet::new();
    let mut resolved_owners = std::collections::HashSet::new();
    let prelude_modules = ir
        .generic_contracts
        .values()
        .filter(|contract| contract.kind == crate::ir::IrGenericKind::Enum && contract.template == "Option")
        .map(|contract| contract.module.as_str())
        .collect::<BTreeSet<_>>();
    prelude_modules.len() > 1
        || ir.source_type_origins.values().any(Option::is_none)
        || ir.source_type_origins.values().flatten().any(|origin| !owners.insert((&origin.module, &origin.name)))
        // Distinct specialization labels can resolve to one template and
        // argument identity. Only emitted declaration bindings participate;
        // the index's ordinary qualified lookup aliases do not force export.
        || ir
            .source_type_origins
            .keys()
            .filter_map(|name| ir.nominal_identities.get(name).and_then(Option::as_ref))
            .any(|identity| !resolved_owners.insert(identity))
        || ir.items.iter().any(|item| match item {
            IrItem::Action(value) => {
                value.params.iter().any(|param| ir_handle(&param.ty)) || value.return_type.as_ref().is_some_and(ir_handle)
            }
            IrItem::Function(value) => {
                value.params.iter().any(|param| ir_handle(&param.ty)) || value.return_type.as_ref().is_some_and(ir_handle)
            }
            IrItem::Lock(value) => value.params.iter().any(|param| ir_handle(&param.ty)),
            IrItem::TypeDef(value) => value.fields.iter().any(|field| ir_handle(&field.ty)),
            IrItem::Invariant(_) => false,
        })
        || ir.external_callable_abis.iter().any(|callable| callable.params.iter().any(|param| ir_handle(&param.ty)))
        || ir.generic_contracts.values().any(|contract| contract.arguments.iter().any(source_handle))
}

fn modules<'a>(root: &'a Module, resolver: Option<&'a ModuleResolver>) -> Vec<&'a Module> {
    let mut pending = vec![root];
    let mut result = BTreeMap::new();
    while let Some(module) = pending.pop() {
        if result.insert(module.name.as_str(), module).is_some() {
            continue;
        }
        if let Some(resolver) = resolver {
            for item in &module.items {
                let Item::Use(import) = item else { continue };
                if let Some(owner) = resolver.module(&import.module_path.join("::"))
                    && !result.contains_key(owner.name.as_str())
                {
                    pending.push(owner);
                }
            }
        }
    }
    result.into_values().collect()
}

pub(crate) fn generic_catalog_for_context(root: &Module, resolver: Option<&ModuleResolver>) -> Option<GenericDeclarationCatalog> {
    let mut declarations = Vec::new();
    for module in modules(root, resolver) {
        if let Some(catalog) = super::declarations::generic_catalog(module) {
            declarations.extend(catalog.declarations);
        } else if module.interface_templates.iter().any(|item| match item {
            Item::Struct(def) => !def.type_params.is_empty(),
            Item::Enum(def) => !def.type_params.is_empty(),
            Item::Function(def) => !def.type_params.is_empty(),
            _ => false,
        }) {
            return None;
        }
    }
    if declarations.is_empty() || !super::declarations::bounded(&declarations) {
        return None;
    }
    declarations.sort_by(|left, right| (&left.module, &left.name, &left.kind).cmp(&(&right.module, &right.name, &right.kind)));
    Some(GenericDeclarationCatalog { schema: cellscript_artifact_checker::GENERIC_DECLARATION_CATALOG_SCHEMA.into(), declarations })
}

pub(crate) fn nominal_catalog(
    root: &Module,
    resolver: Option<&ModuleResolver>,
    ir: &crate::ir::IrModule,
    typed: &cellscript_artifact_checker::TypedSemanticRecord,
) -> Option<NominalDeclarationCatalog> {
    let mut catalog = NominalDeclarationCatalog { schema: NOMINAL_DECLARATION_CATALOG_SCHEMA.into(), ..Default::default() };
    for module in modules(root, resolver) {
        crate::generics::validate_specialization_origins(module).ok()?;
        let effects = crate::effects::infer_module(module, resolver).ok()?;
        let mut bindings = BTreeMap::new();
        for item in module.items.iter().chain(&module.interface_templates) {
            if let Some(name) = item.name() {
                if item.is_specialization() {
                    continue;
                }
                if matches!(item, Item::Resource(_) | Item::Shared(_) | Item::Receipt(_) | Item::Struct(_) | Item::Enum(_)) {
                    bindings.insert(
                        name.to_string(),
                        NominalDeclarationBinding {
                            local_name: name.to_string(),
                            owner_module: module.name.clone(),
                            source_name: name.to_string(),
                        },
                    );
                }
                if let Some(declaration) = nominal(module, item) {
                    catalog.declarations.push(declaration);
                }
                if let Some(mut callable) = callable(module, item, &effects) {
                    if module.name == root.name
                        && let Some(entry) = typed.entries.iter().find(|entry| entry.name == callable.name)
                        && callable.type_parameters.is_empty()
                    {
                        callable.effects = Some(entry.effects.clone());
                    }
                    catalog.callables.push(callable);
                }
                if let Item::Const(constant) = item {
                    catalog.constants.push(SourceConstantContract {
                        module: module.name.clone(),
                        name: name.to_string(),
                        visibility: module.visibility_of(name).as_str().into(),
                        ty: crate::generics::render_source_type(&constant.ty, &module.specializations),
                    });
                }
            }
            let Item::Use(import) = item else { continue };
            for symbol in &import.imports {
                let local = symbol.alias.as_ref().unwrap_or(&symbol.name);
                let owner = import.module_path.join("::");
                if resolver.is_some_and(|resolver| resolver.resolve_type(&module.name, local).is_none()) {
                    continue;
                }
                let source = resolver
                    .and_then(|resolver| resolver.module(&owner))
                    .and_then(|owner| owner.specializations.get(&symbol.name))
                    .map(|origin| origin.template.name.clone())
                    .unwrap_or_else(|| symbol.name.clone());
                let local =
                    module.specializations.get(local).map(|origin| origin.local_template.clone()).unwrap_or_else(|| local.clone());
                let binding = NominalDeclarationBinding { local_name: local.clone(), owner_module: owner, source_name: source };
                if bindings.get(&local).is_some_and(|previous| previous != &binding) {
                    return None;
                }
                bindings.insert(local, binding);
            }
        }
        catalog.scopes.push(NominalDeclarationScope { module: module.name.clone(), bindings: bindings.into_values().collect() });
    }
    let generic_names = typed
        .instantiations
        .iter()
        .filter(|instance| matches!(instance.kind.as_str(), "struct" | "enum"))
        .flat_map(|instance| &instance.lowered_names)
        .collect::<BTreeSet<_>>();
    for ty in &typed.types {
        if generic_names.contains(&ty.name) {
            continue;
        }
        let origin = ir.source_type_origins.get(&ty.name)?.as_ref()?;
        catalog.layout_bindings.push(NominalLayoutBinding {
            owner_module: origin.module.clone(),
            source_name: origin.name.clone(),
            lowered_name: ty.name.clone(),
        });
    }
    if catalog.callables.len() > MAX_CATALOG_CALLABLES {
        // Dependency actions and locks select entries of their own artifacts.
        // The linker only imports functions. Keep the root's complete entry
        // surface and all function declarations under the original bound.
        catalog.callables.retain(|callable| callable.module == root.name || callable.kind == "function");
    }
    if catalog.callables.len() > MAX_CATALOG_CALLABLES {
        // Private dependency helpers have no importable source signature.
        // Executable helpers still have their full checked IR and effects.
        catalog.callables.retain(|callable| callable.module == root.name || callable.visibility != "private");
    }
    if catalog.callables.len() > MAX_CATALOG_CALLABLES {
        // Entry selection can also prune private root callables. Preserve
        // the root's importable surface and all executable source bindings.
        let retained = typed.entries.iter().map(|entry| entry.name.as_str()).collect::<BTreeSet<_>>();
        let templates = typed
            .instantiations
            .iter()
            .filter(|instance| instance.kind == "function")
            .map(|instance| (instance.module.as_str(), instance.template.as_str()))
            .collect::<BTreeSet<_>>();
        catalog.callables.retain(|callable| {
            callable.visibility != "private"
                || retained.contains(callable.name.as_str())
                || templates.contains(&(callable.module.as_str(), callable.name.as_str()))
        });
    }
    if !bounded(&catalog) {
        return None;
    }
    let mut targets =
        catalog.declarations.iter().map(|declaration| (declaration.module.clone(), declaration.name.clone())).collect::<BTreeSet<_>>();
    if let Some(generic) = generic_catalog_for_context(root, resolver) {
        targets.extend(
            generic
                .declarations
                .iter()
                .filter(|declaration| matches!(declaration.kind.as_str(), "struct" | "enum"))
                .map(|declaration| (declaration.module.clone(), declaration.name.clone())),
        );
    }
    if catalog
        .scopes
        .iter()
        .flat_map(|scope| &scope.bindings)
        .any(|binding| !targets.contains(&(binding.owner_module.clone(), binding.source_name.clone())))
    {
        return None;
    }
    for scope in &catalog.scopes {
        let types = catalog
            .declarations
            .iter()
            .filter(|declaration| declaration.module == scope.module)
            .flat_map(|declaration| {
                declaration
                    .fields
                    .iter()
                    .map(|field| field.ty.as_str())
                    .chain(declaration.claim_output.iter().map(String::as_str))
                    .chain(declaration.variants.iter().flat_map(|variant| variant.fields.iter().map(String::as_str)))
            })
            .chain(catalog.callables.iter().filter(|callable| callable.module == scope.module).flat_map(|callable| {
                callable
                    .params
                    .iter()
                    .chain(&callable.outputs)
                    .map(|parameter| parameter.r#type.as_str())
                    .chain(callable.return_type.iter().map(String::as_str))
            }))
            .chain(catalog.constants.iter().filter(|constant| constant.module == scope.module).map(|constant| constant.ty.as_str()));
        if types.into_iter().any(|ty| cellscript_artifact_checker::interface::qualified_source_type(ty, scope).is_err()) {
            return None;
        }
    }
    Some(catalog)
}

fn nominal(module: &Module, item: &Item) -> Option<NominalDeclarationContract> {
    let (name, kind, fields, abilities, capabilities, identity, type_identity) = match item {
        Item::Resource(def) => {
            (&def.name, "resource", &def.fields, &[][..], &def.capabilities[..], Some(&def.identity), def.type_id.as_ref())
        }
        Item::Shared(def) => {
            (&def.name, "shared", &def.fields, &[][..], &def.capabilities[..], Some(&def.identity), def.type_id.as_ref())
        }
        Item::Receipt(def) => {
            (&def.name, "receipt", &def.fields, &[][..], &def.capabilities[..], Some(&def.identity), def.type_id.as_ref())
        }
        Item::Struct(def) if def.type_params.is_empty() => {
            (&def.name, "struct", &def.fields, &def.abilities[..], &[][..], None, def.type_id.as_ref())
        }
        Item::Enum(def) if def.type_params.is_empty() => {
            return Some(NominalDeclarationContract {
                module: module.name.clone(),
                name: def.name.clone(),
                kind: "enum".into(),
                visibility: module.visibility_of(&def.name).as_str().into(),
                variants: def
                    .variants
                    .iter()
                    .map(|variant| TypedSemanticGenericVariant {
                        name: variant.name.clone(),
                        fields: variant
                            .fields
                            .iter()
                            .map(|ty| crate::generics::render_source_type(ty, &module.specializations))
                            .collect(),
                    })
                    .collect(),
                abilities: def.abilities.iter().map(|ability| ability.as_str().into()).collect(),
                identity_policy: "none".into(),
                ..Default::default()
            });
        }
        _ => return None,
    };
    let mut declaration = structural(module, name, kind, fields, abilities, capabilities, identity, type_identity);
    if let Item::Receipt(definition) = item {
        declaration.claim_output =
            definition.claim_output.as_ref().map(|ty| crate::generics::render_source_type(ty, &module.specializations));
    }
    Some(declaration)
}

#[allow(clippy::too_many_arguments)] // Each source type dimension stays explicit in the wire record.
fn structural(
    module: &Module,
    name: &str,
    kind: &str,
    fields: &[Field],
    abilities: &[ValueAbility],
    capabilities: &[Capability],
    identity: Option<&IdentityPolicy>,
    type_identity: Option<&TypeIdentity>,
) -> NominalDeclarationContract {
    NominalDeclarationContract {
        module: module.name.clone(),
        name: name.into(),
        kind: kind.into(),
        visibility: module.visibility_of(name).as_str().into(),
        fields: fields
            .iter()
            .map(|field| TypedSemanticGenericField {
                name: field.name.clone(),
                ty: crate::generics::render_source_type(&field.ty, &module.specializations),
            })
            .collect(),
        variants: vec![],
        abilities: abilities.iter().map(|ability| ability.as_str().into()).collect(),
        capabilities: capabilities.iter().map(|capability| capability.as_str().into()).collect(),
        identity_policy: identity.unwrap_or(&IdentityPolicy::None).semantic_label(),
        claim_output: None,
        type_identity: type_identity.map(|identity| identity.value.clone()),
    }
}

fn callable(module: &Module, item: &Item, effects: &crate::effects::InferredEffects) -> Option<SourceCallableContract> {
    let renderer = crate::generics::SourceTypeRenderer::new(&module.specializations, item.type_parameters());
    let (name, kind, parameters, params, outputs, return_type, effect) = match item {
        Item::Action(def) => (
            &def.name,
            "action",
            vec![],
            params(&renderer, &def.params),
            def.outputs
                .iter()
                .map(|output| InterfaceParam {
                    name: output.name.clone(),
                    r#type: renderer.render(&output.ty),
                    source: "output".into(),
                    mutable: false,
                    reference: false,
                })
                .collect(),
            def.return_type.as_ref().map(|ty| renderer.render(ty)),
            Some(effects.get(&def.name)?),
        ),
        Item::Function(def) => (
            &def.name,
            "function",
            def.type_params
                .iter()
                .map(|parameter| InterfaceTypeParameter {
                    name: parameter.name.clone(),
                    phantom: parameter.phantom,
                    constraints: parameter.constraints.iter().map(|ability| ability.as_str().into()).collect(),
                })
                .collect(),
            params(&renderer, &def.params),
            vec![],
            def.return_type.as_ref().map(|ty| renderer.render(ty)),
            if def.type_params.is_empty() { Some(effects.get(&def.name)?) } else { None },
        ),
        Item::Lock(def) => (
            &def.name,
            "lock",
            vec![],
            params(&renderer, &def.params),
            vec![],
            Some(renderer.render(&def.return_type)),
            Some(effects.get(&def.name)?),
        ),
        _ => return None,
    };
    Some(SourceCallableContract {
        module: module.name.clone(),
        name: name.clone(),
        kind: kind.into(),
        visibility: module.visibility_of(name).as_str().into(),
        type_parameters: parameters,
        params,
        outputs,
        return_type,
        effects: effect,
    })
}

fn params(renderer: &crate::generics::SourceTypeRenderer<'_>, parameters: &[crate::ast::Param]) -> Vec<InterfaceParam> {
    parameters
        .iter()
        .map(|parameter| InterfaceParam {
            name: parameter.name.clone(),
            r#type: renderer.render(&parameter.ty),
            source: match parameter.source {
                crate::ast::ParamSource::LockArgs => "lock_args".into(),
                source => format!("{source:?}").to_ascii_lowercase(),
            },
            mutable: parameter.is_mut,
            reference: parameter.is_ref || parameter.is_read_ref,
        })
        .collect()
}

fn bounded(catalog: &NominalDeclarationCatalog) -> bool {
    if catalog.declarations.len() > 256
        || catalog.scopes.len() > 256
        || catalog.callables.len() > MAX_CATALOG_CALLABLES
        || catalog.constants.len() > 256
        || catalog.layout_bindings.len() > 256
    {
        return false;
    }
    let mut nodes = catalog.layout_bindings.len();
    if catalog
        .layout_bindings
        .iter()
        .any(|binding| [&binding.owner_module, &binding.source_name, &binding.lowered_name].iter().any(|name| name.len() > 512))
    {
        return false;
    }
    let mut names = BTreeSet::new();
    for scope in &catalog.scopes {
        if scope.module.len() > 512 || scope.bindings.len() > 256 {
            return false;
        }
        nodes = nodes.saturating_add(1).saturating_add(scope.bindings.len());
        if scope
            .bindings
            .iter()
            .any(|binding| [&binding.local_name, &binding.owner_module, &binding.source_name].iter().any(|name| name.len() > 512))
        {
            return false;
        }
    }
    for declaration in &catalog.declarations {
        if !names.insert((&declaration.module, &declaration.name))
            || declaration.module.len() > 512
            || declaration.name.len() > 512
            || declaration.fields.len() > 64
            || declaration.variants.len() > 32
            || declaration.type_identity.as_ref().is_some_and(|identity| identity.len() > 512)
        {
            return false;
        }
        nodes = nodes.saturating_add(1).saturating_add(declaration.fields.len()).saturating_add(declaration.variants.len());
        if declaration.fields.iter().any(|field| field.name.len() > 512 || !super::declarations::bounded_type(&field.ty)) {
            return false;
        }
        for variant in &declaration.variants {
            nodes = nodes.saturating_add(variant.fields.len());
            if variant.name.len() > 512
                || variant.fields.len() > 64
                || variant.fields.iter().any(|ty| !super::declarations::bounded_type(ty))
            {
                return false;
            }
        }
    }
    for callable in &catalog.callables {
        nodes = nodes
            .saturating_add(1)
            .saturating_add(callable.params.len())
            .saturating_add(callable.outputs.len())
            .saturating_add(callable.type_parameters.len());
        if callable.module.len() > 512
            || callable.name.len() > 512
            || callable.params.len() > 64
            || callable.outputs.len() > 64
            || callable.type_parameters.len() > 8
            || callable
                .params
                .iter()
                .chain(&callable.outputs)
                .any(|parameter| parameter.name.len() > 512 || !super::declarations::bounded_type(&parameter.r#type))
            || callable.return_type.as_ref().is_some_and(|ty| !super::declarations::bounded_type(ty))
        {
            return false;
        }
    }
    for constant in &catalog.constants {
        nodes = nodes.saturating_add(1);
        if constant.module.len() > 512 || constant.name.len() > 512 || !super::declarations::bounded_type(&constant.ty) {
            return false;
        }
    }
    nodes <= 4096
}

#[cfg(test)]
mod tests {
    #[test]
    fn ambiguous_origin_cannot_disable_required_native_owner_evidence() {
        let result = crate::compile(
            "module required_owner;\nstruct Value { amount: u64, }\naction verify(witness value: Value) -> u64 {  require value.amount > 0; return 0; }",
            crate::CompileOptions::default(),
        ).unwrap();
        let mut ir = crate::ir::generate(&result.ast).unwrap();
        ir.source_type_origins.insert("Value".into(), None);
        for source_contracts in [false, true] {
            let mut metadata = result.metadata.clone();
            let error = crate::bind_typed_semantics(&mut metadata, &ir, &result.ast, None, source_contracts).unwrap_err();
            assert_eq!(error.code, Some(crate::error::DiagnosticCode::E2111));
        }
    }
}
