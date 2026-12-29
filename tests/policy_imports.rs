#![cfg(not(feature = "wasm"))]

//! Imported source closure for explicit policies. These are compiler/binding
//! checks, not token authorization or chain-acceptance evidence.

use cellscript::artifact::{
    compile_path_artifact_metadata, compile_sources_artifact, compile_sources_artifact_metadata, ArtifactAction, ArtifactContext,
    ArtifactDeclaration, ArtifactDispatch,
};
use cellscript::error::DiagnosticSeverity;
use cellscript::{
    compile_path_with_artifact_name, CellScriptEdition, CompileMetadata, CompileOptions, ExecutableSurfacePolicy, InMemorySource,
};
use cellscript_artifact_checker::{CellBindingMembership, CellBindingSource, EntryDispatchContract, TypedSemanticOperationDetail};

const ENTRY: &str = r#"
module policy_imports::main;
use policy_imports::types::Token;
use policy_imports::helpers::positive as is_positive;
use policy_imports::helpers::imported_action;

pub action mint(witness amount: u64, witness recipient: Address) {

        require is_positive(amount);
        create Token { amount: amount, } with_lock(recipient)
}

pub action burn(input token: Token) {

        require is_positive(token.amount);
        destroy_singleton_type(token);
}
"#;

const TYPES: &str = r#"
module policy_imports::types;
pub resource Token has store, consume, burn { amount: u64, }
"#;

const HELPERS: &str = r#"
module policy_imports::helpers;
pub fn positive(value: u64) -> bool { return value > 0; }
pub action imported_action(witness marker: u64) {

        require marker == 77;
}
"#;

fn sources() -> Vec<InMemorySource> {
    [("src/main.cell", ENTRY), ("src/types.cell", TYPES), ("src/helpers.cell", HELPERS)]
        .into_iter()
        .map(|(path, source)| InMemorySource { path: path.into(), source: source.into(), role: None })
        .collect()
}

fn named_field_sources(operation: &str, fields: &str, route: &str) -> (Vec<InMemorySource>, ArtifactDeclaration) {
    let schema = "pub resource Token has store, create, consume { a: u64, b: u64, }";
    let (declarations, ty) = match route {
        "local" => (schema.to_string(), "Token"),
        "import" => ("use fields::schema::Token;".into(), "Token"),
        "alias" => ("use fields::schema::Token as Asset;".into(), "Asset"),
        _ => panic!("unknown fixture route"),
    };
    let action = match operation {
        "fresh" => format!(
            "action verify(witness recipient: Address, output next: {ty}) {{ fresh next {{ data {{ {fields} }}; identity = none; lock = exact(recipient); }} }}"
        ),
        "pool" => format!(
            "action verify(input before: {ty}, witness recipient: Address, output next: {ty}) {{ pool accounting {{ inputs {{ before }}; outputs {{ next }}; data {{ {fields} }}; lock {{ next = exact(recipient) }}; }} }}"
        ),
        _ => panic!("unknown fixture operation"),
    };
    let mut sources = vec![InMemorySource {
        path: "src/main.cell".into(),
        source: format!("module fields::main;\n{declarations}\n{action}"),
        role: None,
    }];
    if route != "local" {
        sources.push(InMemorySource {
            path: "src/schema.cell".into(),
            source: format!("module fields::schema;\n{schema}"),
            role: None,
        });
    }
    (sources, ArtifactDeclaration::single_type_group("field-policy", "verify", ty))
}

#[test]
fn named_lifecycle_field_admission_is_independent_of_schema_import_route() {
    for (operation, orders) in
        [("fresh", ["a = 7, b = 8,", "b = 8, a = 7,"]), ("pool", ["a = conserve, b = conserve,", "b = conserve, a = conserve,"])]
    {
        for route in ["local", "import", "alias"] {
            for fields in orders {
                let (sources, declaration) = named_field_sources(operation, fields, route);
                let compiled = compile_sources_artifact(
                    &sources,
                    "src/main.cell",
                    options(CellScriptEdition::Edition2027),
                    declaration.clone(),
                    ExecutableSurfacePolicy::AllowFailClosed,
                )
                .unwrap_or_else(|error| panic!("{operation} / {route} / {fields}: {error}"));
                compiled.validate().unwrap();
                let metadata =
                    compile_sources_artifact_metadata(&sources, "src/main.cell", options(CellScriptEdition::Edition2027), declaration)
                        .unwrap();
                assert_same_contract(&compiled.metadata, &metadata);
            }
        }
    }
}

#[test]
fn named_lifecycle_fields_reject_missing_duplicate_and_unknown_names_after_resolution() {
    for (operation, invalid) in [
        ("fresh", ["a = 7,", "a = 7, b = 8, a = 9,", "a = 7, c = 8,"]),
        ("pool", ["a = conserve,", "a = conserve, b = conserve, a = conserve,", "a = conserve, c = conserve,"]),
    ] {
        for route in ["local", "import", "alias"] {
            for fields in invalid {
                let (sources, declaration) = named_field_sources(operation, fields, route);
                let error =
                    compile_sources_artifact_metadata(&sources, "src/main.cell", options(CellScriptEdition::Edition2027), declaration)
                        .unwrap_err();
                assert!(
                    std::iter::once(&error).chain(error.related.iter()).any(|diagnostic| diagnostic.message.contains("field")),
                    "{operation} / {route} / {fields}: {error}"
                );
            }
        }
    }
}

#[test]
fn explicit_pool_conservation_reaches_strict_admission_for_arbitrary_numeric_fields() {
    let (sources, declaration) = named_field_sources("pool", "a = conserve, b = conserve,", "local");
    let compiled = compile_sources_artifact(
        &sources,
        "src/main.cell",
        options(CellScriptEdition::Edition2027),
        declaration,
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .expect("explicit checked pool fields must discharge generic resource-conservation admission");
    compiled.validate().unwrap();
}

#[test]
fn branch_local_many_to_many_pools_reach_strict_admission() {
    let compiled = cellscript::artifact::compile_artifact(
        include_str!("syntax_combo/authoring/branch-pool-many.cell"),
        options(CellScriptEdition::Edition2027),
        ArtifactDeclaration::single_type_group("rebalance", "rebalance", "Token"),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap();
    compiled.validate().unwrap();
}

#[test]
fn complete_mixed_dispositions_reach_strict_admission() {
    let compiled = cellscript::artifact::compile_artifact(
        include_str!("syntax_combo/authoring/branch-continue-retire.cell"),
        options(CellScriptEdition::Edition2027),
        ArtifactDeclaration::single_type_group("continue-one", "continue_one", "Note"),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .expect("complete branch-local successor/retirement evidence must pass strict admission");
    compiled.validate().unwrap();
}

#[cfg(feature = "cli")]
#[test]
fn named_lifecycle_fields_use_the_same_rules_in_locked_path_dependencies() {
    for (operation, cases) in [
        (
            "fresh",
            [
                ("a = 7, b = 8,", true),
                ("b = 8, a = 7,", true),
                ("a = 7,", false),
                ("a = 7, b = 8, a = 9,", false),
                ("a = 7, c = 8,", false),
            ],
        ),
        (
            "pool",
            [
                ("a = conserve, b = conserve,", true),
                ("b = conserve, a = conserve,", true),
                ("a = conserve,", false),
                ("a = conserve, b = conserve, a = conserve,", false),
                ("a = conserve, c = conserve,", false),
            ],
        ),
    ] {
        for (fields, accepted) in cases {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("fields");
            let schema = directory.path().join("schema");
            let manager = cellscript::package::PackageManager::new(&root);
            manager.init("fields").unwrap();
            cellscript::package::PackageManager::new(&schema).init_library("schema").unwrap();
            let (sources, declaration) = named_field_sources(operation, fields, "import");
            std::fs::write(root.join("src/main.cell"), sources[0].source.replace("fields::schema", "schema")).unwrap();
            std::fs::write(schema.join("src/lib.cell"), sources[1].source.replace("fields::schema", "schema")).unwrap();
            let mut manifest = manager.read_manifest().unwrap();
            manifest.dependencies.insert("schema".into(), toml::from_str("path = \"../schema\"").unwrap());
            manifest.artifacts = vec![declaration];
            manager.write_manifest(&manifest).unwrap();
            let locked = std::process::Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(&root).arg("lock").output().unwrap();
            assert!(locked.status.success(), "{}", String::from_utf8_lossy(&locked.stderr));
            let lock_before = std::fs::read(root.join("Cell.lock")).unwrap();
            let root = camino::Utf8Path::from_path(&root).unwrap();
            let result = compile_path_with_artifact_name(
                root,
                options(CellScriptEdition::Edition2027),
                "field-policy",
                ExecutableSurfacePolicy::AllowFailClosed,
            );
            if accepted {
                result.unwrap_or_else(|error| panic!("{operation} / locked / {fields}: {error}")).validate().unwrap();
            } else {
                let error = result.unwrap_err();
                assert!(
                    std::iter::once(&error).chain(error.related.iter()).any(|diagnostic| diagnostic.message.contains("field")),
                    "{error}"
                );
            }
            assert_eq!(lock_before, std::fs::read(root.join("Cell.lock")).unwrap(), "compile must not repin the fixture");
        }
    }
}

fn declaration() -> ArtifactDeclaration {
    ArtifactDeclaration {
        name: "ImportedTokenPolicy".into(),
        context: ArtifactContext::TypeGroup {},
        bindings: cellscript::artifact::EntryCellBindings::GroupRelative,
        coverage: cellscript::artifact::EntryCoverage::FixedGroup,
        layout: Some("Token".into()),
        dispatch: ArtifactDispatch::PolicyWitnessV1,
        entry: None,
        actions: vec![ArtifactAction { tag: 40, action: "burn".into() }, ArtifactAction { tag: 10, action: "mint".into() }],
        common_checks: Vec::new(),
    }
}

fn options(edition: CellScriptEdition) -> CompileOptions {
    CompileOptions {
        edition,
        diagnostics: cellscript::CompilerDiagnostics::without_optimizations(),
        target: Some("riscv64-elf".into()),
        target_profile: Some("ckb".into()),
        ..Default::default()
    }
}

fn assert_same_contract(full: &CompileMetadata, metadata: &CompileMetadata) {
    assert_eq!(full.typed_semantics, metadata.typed_semantics);
    assert_eq!(full.typed_semantics_hash, metadata.typed_semantics_hash);
    assert_eq!(full.runtime.policy_artifact, metadata.runtime.policy_artifact);
    assert_eq!(full.compatibility_profile, metadata.compatibility_profile);
    assert_eq!(serde_json::to_value(&full.actions).unwrap(), serde_json::to_value(&metadata.actions).unwrap());
}

const POSITIVE_HELPER: &str = "__cellscript.ext.706f6c6963795f696d706f7274733a3a68656c70657273.positive";

fn assert_imported_contract(metadata: &CompileMetadata, inline: bool) {
    let typed = &metadata.typed_semantics;
    let EntryDispatchContract::PolicyWitnessV1(policy) = &typed.foundation.entry_contract.dispatch else {
        panic!("an imported policy must retain explicit dispatch");
    };
    let layout = typed.foundation.entry_contract.cells.as_ref().unwrap().layout.as_ref().unwrap();
    assert_eq!(layout.schema, "Token");
    let resources = typed.types.iter().filter(|schema| schema.name == "Token").collect::<Vec<_>>();
    assert_eq!(resources.len(), 1, "the imported concrete resource resolves exactly once");
    assert_eq!(resources[0].layout_hash, layout.layout_hash);
    assert_eq!(resources[0].fields.len(), 1);
    assert_eq!(resources[0].fields[0].name, "amount");
    assert_eq!(
        policy.variants.iter().map(|variant| (variant.tag, variant.entry_id.as_str())).collect::<Vec<_>>(),
        [(10, "action:mint"), (40, "action:burn")]
    );
    assert_eq!((policy.variants[0].input_count, policy.variants[0].output_count), (Some(0), Some(1)));
    assert_eq!((policy.variants[1].input_count, policy.variants[1].output_count), (Some(1), Some(0)));
    assert!(policy.common_checks.is_empty());
    let helper = typed.entries.iter().find(|entry| entry.name == POSITIVE_HELPER);
    assert_eq!(helper.is_none(), inline);
    if let Some(helper) = helper {
        assert_eq!(helper.kind, "helper");
        assert!(helper.cell_bindings.is_empty());
    }
    assert!(!policy.variants.iter().any(|variant| variant.entry_id.contains("imported_action")));
    for name in ["mint", "burn"] {
        let entry = typed.entries.iter().find(|entry| entry.name == name).unwrap();
        assert_eq!(
            entry
                .blocks
                .iter()
                .flat_map(|block| &block.operations)
                .any(|operation| operation.call.as_ref().is_some_and(|call| call.target == POSITIVE_HELPER)),
            !inline,
            "{name} helper presence must match the lowering mode"
        );
        assert!(entry.cell_bindings.iter().all(|binding| {
            binding.ty == "Token"
                && matches!(binding.source, CellBindingSource::GroupInput | CellBindingSource::GroupOutput)
                && binding.membership == CellBindingMembership::CurrentTypeGroup
        }));
    }
    assert!(metadata.runtime.fail_closed_runtime_features.is_empty());
}

#[test]
fn virtual_policy_imports_preserve_resource_helper_and_explicit_exports_in_edition_2027() {
    {
        let edition = CellScriptEdition::Edition2027;
        let full = compile_sources_artifact(
            &sources(),
            "src/main.cell",
            options(edition),
            declaration(),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap_or_else(|error| panic!("{edition:?}: imported virtual policy failed: {error}"));
        let metadata = compile_sources_artifact_metadata(&sources(), "src/main.cell", options(edition), declaration()).unwrap();
        full.validate().unwrap();
        assert_same_contract(&full.metadata, &metadata);
        assert_imported_contract(&metadata, false);
    }
}

#[test]
fn package_and_virtual_policy_imports_share_the_same_resolved_contract() {
    {
        let edition = CellScriptEdition::Edition2027;
        let directory = tempfile::tempdir().unwrap();
        let root = camino::Utf8Path::from_path(directory.path()).unwrap();
        let manager = cellscript::package::PackageManager::new(directory.path());
        manager.init("policy_imports").unwrap();
        let mut manifest = manager.read_manifest().unwrap();
        manifest.package.edition = edition;
        manifest.artifacts = vec![declaration()];
        manager.write_manifest(&manifest).unwrap();
        for source in sources() {
            std::fs::write(root.join(source.path), source.source).unwrap();
        }
        let full =
            compile_path_with_artifact_name(root, options(edition), "ImportedTokenPolicy", ExecutableSurfacePolicy::DenyFailClosed)
                .unwrap_or_else(|error| panic!("{edition:?}: imported package policy failed: {error}"));
        let metadata = compile_path_artifact_metadata(root, options(edition), "ImportedTokenPolicy").unwrap();
        let virtual_metadata =
            compile_sources_artifact_metadata(&sources(), "src/main.cell", options(edition), declaration()).unwrap();
        full.validate().unwrap();
        assert_same_contract(&full.metadata, &metadata);
        assert_same_contract(&metadata, &virtual_metadata);
        assert_imported_contract(&metadata, false);
        assert!(!root.join("build").exists(), "library compilation must not write build products");
    }
}

#[test]
fn imported_scalar_arithmetic_and_cast_guards_are_retained_across_compile_modes() {
    {
        let edition = CellScriptEdition::Edition2027;
        for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
            for (body, operator, cast_guard) in [
                ("return value + 1 > value;", "add", false),
                ("return 100 / value > 0;", "div", false),
                ("return (value as u8) > 0;", "le", true),
            ] {
                let mut sources = sources();
                sources[2].source = HELPERS.replace("return value > 0;", body);
                let options = CompileOptions { diagnostics, ..options(edition) };
                let full = compile_sources_artifact(
                    &sources,
                    "src/main.cell",
                    options.clone(),
                    declaration(),
                    ExecutableSurfacePolicy::DenyFailClosed,
                )
                .unwrap_or_else(|error| panic!("{edition:?} opt{diagnostics} {body}: {error}"));
                let metadata = compile_sources_artifact_metadata(&sources, "src/main.cell", options, declaration()).unwrap();
                full.validate().unwrap();
                assert_same_contract(&full.metadata, &metadata);
                let inline = diagnostics.is_standard();
                assert_imported_contract(&metadata, inline);
                let owners: &[&str] = if inline { &["mint", "burn"] } else { &[POSITIVE_HELPER] };
                for name in owners {
                    let owner = metadata.typed_semantics.entries.iter().find(|entry| entry.name == *name).unwrap();
                    assert!(owner.blocks.iter().flat_map(|block| &block.operations).any(|operation| {
                        matches!(&operation.detail, TypedSemanticOperationDetail::BinaryOperator { operator: actual } if actual == operator)
                    }), "{edition:?} opt{diagnostics} must retain {operator} in {name}");
                    if cast_guard {
                        assert!(
                            owner.blocks.iter().any(|block| block.runtime_error.as_ref().is_some_and(|error| error.code == 20)),
                            "{name} must retain the narrowing cast's numeric failure block"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn imported_policy_resolution_and_declaration_errors_agree_across_compile_modes() {
    {
        let edition = CellScriptEdition::Edition2027;
        let mut ambiguous = sources();
        ambiguous[0].source =
            ENTRY.replace("use policy_imports::types::Token;", "use policy_imports::types::Token;\nuse policy_imports::other::Token;");
        ambiguous.push(InMemorySource {
            path: "src/other.cell".into(),
            source: "module policy_imports::other;\npub resource Token has store, consume, burn { amount: u64, nonce: u64, }\n".into(),
            role: None,
        });
        let cases = [
            (sources(), ArtifactDeclaration { layout: Some("MisspelledToken".into()), ..declaration() }, "MisspelledToken"),
            (
                sources(),
                ArtifactDeclaration { actions: vec![ArtifactAction { tag: 10, action: "missing_action".into() }], ..declaration() },
                "missing_action",
            ),
            (
                sources(),
                ArtifactDeclaration {
                    actions: vec![
                        ArtifactAction { tag: 10, action: "mint".into() },
                        ArtifactAction { tag: 10, action: "burn".into() },
                    ],
                    ..declaration()
                },
                "tag 10",
            ),
            (ambiguous, declaration(), "duplicate symbol 'Token'"),
        ];
        for (sources, declaration, expected) in cases {
            let full = compile_sources_artifact(
                &sources,
                "src/main.cell",
                options(edition),
                declaration.clone(),
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap_err();
            let metadata = compile_sources_artifact_metadata(&sources, "src/main.cell", options(edition), declaration).unwrap_err();
            assert_eq!(full.message, metadata.message, "{edition:?}: rejection must not depend on machine-code generation");
            assert_eq!(full.code, metadata.code);
            assert!(full.message.contains(expected), "{edition:?}: expected {expected}: {}", full.message);
        }
    }
}

const TEMPLATE_A: &str = r#"
module qual::a;
pub struct Pair<T: fixed_value> has copy, drop, store, fixed, serializable, non_linear { left: T, right: T, }
"#;

const TEMPLATE_A_DERIVED: &str = r#"
module qual::a;
pub struct Pair<T: fixed_value> { left: T, right: T, }
"#;

const TEMPLATE_B: &str = r#"
module qual::b;
pub struct Pair<T: fixed_value> { amount: T, }
"#;

const TEMPLATE_TOKEN: &str = r#"
module qual::types;
pub resource Token has store, consume, burn { amount: u64, }
"#;

const HOLDER_MAIN: &str = r#"
module qual::main;
use qual::a::Pair;
use qual::types::Token;

pub struct Holder<T: fixed_value> { first: T, }
pub action verify(input token: Token, witness value: u64) {

    destroy_singleton_type(token);
    let held: Holder<Pair<u64>> = new Holder<Pair<u64>> { first: new Pair<u64> { left: value, right: value, }, };
    require value > 0;
}
"#;

const AMBIGUOUS_MAIN: &str = r#"
module qual::main;
use qual::a::Pair;
use qual::b::Pair as OtherPair;
use qual::types::Token;

pub struct Holder<T: fixed_value> { first: T, }
pub action verify(input token: Token, witness value: u64) {

    destroy_singleton_type(token);
    let first: Holder<Pair<u64>> = new Holder<Pair<u64>> { first: new Pair<u64> { left: value, right: value, }, };
    let second: Holder<OtherPair<u64>> = new Holder<OtherPair<u64>> { first: new OtherPair<u64> { amount: value, }, };
    require value > 0;
}
"#;

fn template_declaration() -> ArtifactDeclaration {
    ArtifactDeclaration {
        name: "qual-policy".into(),
        context: ArtifactContext::TypeGroup {},
        bindings: cellscript::artifact::EntryCellBindings::GroupRelative,
        coverage: cellscript::artifact::EntryCoverage::FixedGroup,
        layout: Some("Token".into()),
        dispatch: ArtifactDispatch::PolicyWitnessV1,
        entry: None,
        actions: vec![ArtifactAction { tag: 10, action: "verify".into() }],
        common_checks: Vec::new(),
    }
}

fn compile_template_case(
    main: &'static str,
    a: &'static str,
    b: Option<&'static str>,
    opt: cellscript::CompilerDiagnostics,
) -> cellscript::CompileResult {
    let mut sources = vec![InMemorySource { path: "src/main.cell".into(), source: main.into(), role: None }];
    if let Some(b_source) = b {
        sources.push(InMemorySource { path: "src/b.cell".into(), source: b_source.into(), role: None });
    }
    sources.push(InMemorySource { path: "src/a.cell".into(), source: a.into(), role: None });
    sources.push(InMemorySource { path: "src/types.cell".into(), source: TEMPLATE_TOKEN.into(), role: None });
    compile_sources_artifact(
        &sources,
        "src/main.cell",
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            diagnostics: opt,
            target: Some("riscv64-elf".into()),
            target_profile: Some("ckb".into()),
            source_contracts: true,
            ..Default::default()
        },
        template_declaration(),
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .unwrap()
}

fn project_template_case(compiled: &cellscript::CompileResult) -> cellscript_artifact_checker::interface::CheckedModuleProjection {
    cellscript_artifact_checker::interface::inspect_bundle(
        &compiled.artifact_bytes,
        &serde_json::to_vec(&compiled.metadata).unwrap(),
        &serde_json::to_vec(compiled.verified_lowering_record.as_ref().unwrap()).unwrap(),
        &serde_json::to_vec(compiled.source_artifact_map.as_ref().unwrap()).unwrap(),
        &cellscript_artifact_checker::CheckerBudgets::default(),
    )
    .unwrap()
    .project_module_contract()
    .unwrap()
}

/// An imported template application can serve as a generic argument: its
/// value-ability evidence derives from the owner's template definition, with
/// or without an explicit `has` clause, and the consumer's checks resolve it.
#[test]
fn imported_template_arguments_carry_value_ability_evidence() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        for a in [TEMPLATE_A, TEMPLATE_A_DERIVED] {
            let compiled = compile_template_case(HOLDER_MAIN, a, None, diagnostics);
            let typed = &compiled.metadata.typed_semantics;
            assert!(typed.instantiations.iter().any(|instance| instance.module == "qual::a" && instance.template == "Pair"));
            assert!(typed
                .instantiations
                .iter()
                .any(|instance| instance.template == "Holder" && instance.type_arguments == ["Pair<u64>"]));
            project_template_case(&compiled);
        }
    }
}

/// Two owners may export the same template name. Their instantiations keep
/// distinct qualified identities in the checked projection, so a candidate
/// cannot silently swap which owner supplies an argument.
#[test]
fn same_named_imported_templates_resolve_through_qualified_identities() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile_template_case(AMBIGUOUS_MAIN, TEMPLATE_A_DERIVED, Some(TEMPLATE_B), diagnostics);
        let typed = &compiled.metadata.typed_semantics;
        assert_eq!(
            typed
                .instantiations
                .iter()
                .filter(|instance| instance.template == "Pair")
                .map(|instance| instance.module.as_str())
                .collect::<Vec<_>>(),
            ["qual::a", "qual::b"]
        );
        let projection = project_template_case(&compiled);
        let wire: serde_json::Value = serde_json::from_slice(&projection.canonical_bytes().unwrap()).unwrap();
        assert!(wire["contracts"].get("layout:qual::a::Pair<u64>").is_some());
        assert!(wire["contracts"].get("layout:qual::b::Pair<u64>").is_some());
        // Rebinding the local alias to the other owner keeps the retained
        // instance set but points each holder layout at the other owner's
        // qualified identity; directional matching rejects the substitution.
        let rebound = AMBIGUOUS_MAIN
            .replace("use qual::a::Pair", "use qual::a::Pair as OtherPair")
            .replace("use qual::b::Pair as OtherPair", "use qual::b::Pair")
            .replace("new Pair<u64> { left: value, right: value, }", "new Pair<u64> { amount: value, }")
            .replace("new OtherPair<u64> { amount: value, }", "new OtherPair<u64> { left: value, right: value, }");
        let candidate = compile_template_case(rebound.leak(), TEMPLATE_A_DERIVED, Some(TEMPLATE_B), diagnostics);
        assert!(projection.check_required_contracts(&project_template_case(&candidate)).is_err(), "opt={diagnostics}");
    }
}

const X_HOLDER: &str = r#"
module qual::x;
pub struct Holder<T: fixed_value> { first: T, }
"#;

const NESTED_MAIN: &str = r#"
module qual::main;
use qual::a::Pair;
use qual::x::Holder;
use qual::types::Token;

pub action verify(input token: Token, witness value: u64) {

    destroy_singleton_type(token);
    let held: Holder<Pair<u64>> = new Holder<Pair<u64>> { first: new Pair<u64> { left: value, right: value, }, };
    require value > 0;
}
"#;

/// An imported template instantiated with another imported template's
/// application materializes across three modules: the argument's owner keeps
/// its concrete, the outer owner materializes the holder specialization with
/// forwarded argument evidence, and the consumer references both.
#[test]
fn imported_template_nested_under_imported_template_materializes_across_owners() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let sources = [
            ("src/main.cell", NESTED_MAIN),
            ("src/a.cell", TEMPLATE_A_DERIVED),
            ("src/x.cell", X_HOLDER),
            ("src/types.cell", TEMPLATE_TOKEN),
        ]
        .into_iter()
        .map(|(path, source)| InMemorySource { path: path.into(), source: source.into(), role: None })
        .collect::<Vec<_>>();
        let compiled = compile_sources_artifact(
            &sources,
            "src/main.cell",
            CompileOptions {
                edition: CellScriptEdition::Edition2027,
                diagnostics,
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                source_contracts: true,
                ..Default::default()
            },
            template_declaration(),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        let typed = &compiled.metadata.typed_semantics;
        assert!(typed.instantiations.iter().any(|instance| instance.module == "qual::a" && instance.template == "Pair"));
        assert!(typed.instantiations.iter().any(|instance| instance.module == "qual::x" && instance.template == "Holder"));
        project_template_case(&compiled);
    }
}

const MARKER_MAIN: &str = r#"
module qual::main;
use qual::types::Token;

pub struct Wrapper<phantom H: copy> { tag: u64, }
pub action verify(input token: Token, witness value: u64) {

    destroy_singleton_type(token);
    let wrapped: Wrapper<ScriptHandle<qual::types>> = new Wrapper<ScriptHandle<qual::types>> { tag: value, };
    require wrapped.tag > 0;
}
"#;

/// The interface parameter designates an imported module: the handle leaf is
/// identity-only (phantom argument), its designation resolves through the
/// loaded modules, and the checker independently re-validates the designation
/// against the source-closure scopes.
#[test]
fn interface_designation_marker_binds_imported_modules() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let sources = [("src/main.cell", MARKER_MAIN), ("src/types.cell", TEMPLATE_TOKEN)]
            .into_iter()
            .map(|(path, source)| InMemorySource { path: path.into(), source: source.into(), role: None })
            .collect::<Vec<_>>();
        let compiled = compile_sources_artifact(
            &sources,
            "src/main.cell",
            CompileOptions {
                edition: CellScriptEdition::Edition2027,
                diagnostics,
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                source_contracts: true,
                ..Default::default()
            },
            template_declaration(),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        let typed = &compiled.metadata.typed_semantics;
        assert!(typed
            .instantiations
            .iter()
            .any(|instance| instance.template == "Wrapper" && instance.type_arguments == ["ScriptHandle<qual::types>"]));
        let inspection = cellscript_artifact_checker::interface::inspect_bundle(
            &compiled.artifact_bytes,
            &serde_json::to_vec(&compiled.metadata).unwrap(),
            &serde_json::to_vec(compiled.verified_lowering_record.as_ref().unwrap()).unwrap(),
            &serde_json::to_vec(compiled.source_artifact_map.as_ref().unwrap()).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        inspection.validate_symbolic_declarations().unwrap();
    }
}

#[test]
fn interface_designation_identity_preserves_each_handle_class_in_default_and_exported_builds() {
    for class in [
        cellscript::ast::OpenHandleClass::Script,
        cellscript::ast::OpenHandleClass::Verifier,
        cellscript::ast::OpenHandleClass::Instance,
    ] {
        let source = MARKER_MAIN.replace("ScriptHandle", class.constructor());
        let expected = format!("{}<qual::types>", class.constructor());
        let sources = [("src/main.cell", source.as_str()), ("src/types.cell", TEMPLATE_TOKEN)]
            .into_iter()
            .map(|(path, source)| InMemorySource { path: path.into(), source: source.into(), role: None })
            .collect::<Vec<_>>();
        {
            let edition = CellScriptEdition::Edition2027;
            for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
                for source_contracts in [false, true] {
                    let options = CompileOptions {
                        edition,
                        diagnostics,
                        source_contracts,
                        target: Some("riscv64-elf".into()),
                        target_profile: Some("ckb".into()),
                        ..Default::default()
                    };
                    let compiled = compile_sources_artifact(
                        &sources,
                        "src/main.cell",
                        options.clone(),
                        template_declaration(),
                        ExecutableSurfacePolicy::DenyFailClosed,
                    )
                    .unwrap_or_else(|error| panic!("{class:?}/{edition}/{diagnostics}/export={source_contracts}: {error:?}"));
                    compiled.validate().unwrap();
                    assert!(compiled
                        .metadata
                        .typed_semantics
                        .instantiations
                        .iter()
                        .any(|instance| { instance.template == "Wrapper" && instance.type_arguments == [expected.as_str()] }));
                    compile_sources_artifact_metadata(
                        &sources,
                        "src/main.cell",
                        CompileOptions { target: None, ..options },
                        template_declaration(),
                    )
                    .unwrap_or_else(|error| panic!("metadata {class:?}/{edition}/{diagnostics}/export={source_contracts}: {error:?}"));
                }
            }
        }
    }
}

fn imported_marker_sources(class: cellscript::ast::OpenHandleClass, placement: &str) -> Vec<InMemorySource> {
    let owner = if placement == "other-owner" { "qual::templates" } else { "qual::types" };
    let wrapper = "pub struct Wrapper<phantom H: copy> { tag: u64, }\n";
    let make = "pub fn make<H: copy>(tag: u64) -> Wrapper<H> { return new Wrapper<H> { tag: tag, }; }\n";
    let mut main = MARKER_MAIN
        .replace("pub struct Wrapper<phantom H: copy> { tag: u64, }", "")
        .replace("use qual::types::Token;", &format!("use qual::types::Token;\nuse {owner}::Wrapper;"));
    let mut sources = Vec::new();
    if placement == "forwarded" {
        main = main.replace(&format!("use {owner}::Wrapper;"), &format!("use {owner}::Wrapper;\nuse {owner}::make;"));
        main = main.replace("new Wrapper<ScriptHandle<qual::types>> { tag: value, }", "make::<ScriptHandle<qual::types>>(value)");
    } else if placement == "two-requesters" {
        main =
            main.replace("use qual::types::Wrapper;", "use qual::types::Wrapper;\nuse qual::first::first;\nuse qual::second::second;");
        main = main.replace("new Wrapper<ScriptHandle<qual::types>> { tag: value, }", "first(value)");
        main = main.replace(
            "require wrapped.tag > 0;",
            "let other = second(value);\n    require other.tag > 0;\n    require wrapped.tag > 0;",
        );
        for name in ["first", "second"] {
            sources.push(InMemorySource {
                path: format!("src/{name}.cell"),
                source: format!(
                    "module qual::{name};\nuse qual::types::Wrapper;\nuse qual::types::make;\npub fn {name}(tag: u64) -> Wrapper<ScriptHandle<qual::types>> {{ return make::<ScriptHandle<qual::types>>(tag); }}"
                ).replace("ScriptHandle", class.constructor()),
                role: None,
            });
        }
    }
    if placement == "short-source-module" {
        main = main.replace("module qual::main;", "module qual;");
    }
    sources.push(InMemorySource {
        path: "src/main.cell".into(),
        source: main.replace("ScriptHandle", class.constructor()),
        role: None,
    });
    let token = TEMPLATE_TOKEN.to_owned();
    if owner == "qual::types" {
        sources.push(InMemorySource { path: "src/types.cell".into(), source: format!("{token}\n{wrapper}{make}"), role: None });
    } else {
        sources.push(InMemorySource { path: "src/types.cell".into(), source: token, role: None });
        sources.push(InMemorySource { path: "src/templates.cell".into(), source: format!("module {owner};\n{wrapper}"), role: None });
    }
    sources
}

fn marker_scope_package(sources: &[InMemorySource], edition: CellScriptEdition) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let manager = cellscript::package::PackageManager::new(directory.path());
    manager.init("marker_source_scope").unwrap();
    let mut manifest = manager.read_manifest().unwrap();
    manifest.package.edition = edition;
    manager.write_manifest(&manifest).unwrap();
    for source in sources {
        std::fs::write(directory.path().join(&source.path), &source.source).unwrap();
    }
    directory
}

#[test]
fn interface_designation_source_scope_survives_imported_and_forwarded_templates() {
    for class in [
        cellscript::ast::OpenHandleClass::Script,
        cellscript::ast::OpenHandleClass::Verifier,
        cellscript::ast::OpenHandleClass::Instance,
    ] {
        for placement in ["other-owner", "same-owner", "forwarded", "two-requesters", "short-source-module"] {
            let sources = imported_marker_sources(class, placement);
            {
                let edition = CellScriptEdition::Edition2027;
                let report = cellscript::compile_sources_metadata_with_diagnostics(&sources, "src/main.cell", edition, None);
                assert!(report.metadata.is_some(), "all-module diagnostics {class:?}/{placement}/{edition}: {:?}", report.diagnostics);
                assert!(!report.diagnostics.iter().any(|error| error.severity == DiagnosticSeverity::Error));
                let directory = marker_scope_package(&sources, edition);
                let root = camino::Utf8Path::from_path(directory.path()).unwrap();
                for diagnostics in
                    [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()]
                {
                    for source_contracts in [false, true] {
                        let options = CompileOptions {
                            edition,
                            diagnostics,
                            source_contracts,
                            target: Some("riscv64-elf".into()),
                            ..Default::default()
                        };
                        let compiled = cellscript::compile_path_with_executable_surface_policy(
                            root,
                            options.clone(),
                            Some(cellscript::CompileEntryScope::Action("verify".into())),
                            ExecutableSurfacePolicy::DenyFailClosed,
                        )
                        .unwrap_or_else(|error| {
                            panic!("{class:?}/{placement}/{edition}/{diagnostics}/export={source_contracts}: {error:?}")
                        });
                        compiled.validate().unwrap();
                        let report = cellscript::compile_path_metadata_with_diagnostics(
                            root,
                            CompileOptions { target: None, ..options.clone() },
                        );
                        assert!(
                            report.metadata.is_some(),
                            "metadata {class:?}/{placement}/{edition}/{diagnostics}/export={source_contracts}: {:?}",
                            report.diagnostics
                        );
                        // The policy profile admits scalar calls; aggregate-return
                        // forwarding uses the ordinary executable profile above.
                        if matches!(placement, "other-owner" | "same-owner") {
                            compile_sources_artifact(
                                &sources,
                                "src/main.cell",
                                options,
                                template_declaration(),
                                ExecutableSurfacePolicy::DenyFailClosed,
                            )
                            .unwrap_or_else(|error| {
                                panic!("policy {class:?}/{placement}/{edition}/{diagnostics}/export={source_contracts}: {error:?}")
                            });
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn interface_designation_source_type_parameters_cannot_designate_modules() {
    for class in [
        cellscript::ast::OpenHandleClass::Script,
        cellscript::ast::OpenHandleClass::Verifier,
        cellscript::ast::OpenHandleClass::Instance,
    ] {
        {
            let edition = CellScriptEdition::Edition2027;
            let mut valid = imported_marker_sources(class, "same-owner");
            let types = valid.iter_mut().find(|source| source.path == "src/types.cell").unwrap();
            types.source.push_str(&format!("\nuse H::Marker;\npub fn literal<K: copy>(tag: u64) -> u64 {{ let held = new Wrapper<{}<H>> {{ tag: tag }}; return held.tag; }}", class.constructor()));
            valid.push(InMemorySource {
                path: "src/h.cell".into(),
                source: "module H;\npub struct Marker { tag: u64, }".into(),
                role: None,
            });
            let report = cellscript::compile_sources_metadata_with_diagnostics(&valid, "src/main.cell", edition, None);
            assert!(report.metadata.is_some(), "literal module H is a valid control: {:?}", report.diagnostics);
            let mut invalid = valid.clone();
            invalid.iter_mut().find(|source| source.path == "src/types.cell").unwrap().source =
                types_source_with_parameter_shadow(&valid);
            let report = cellscript::compile_sources_metadata_with_diagnostics(&invalid, "src/main.cell", edition, None);
            assert!(report.metadata.is_none(), "{class:?}/{edition}: a value type parameter cannot replace the module designation");
            let error = report.diagnostics.iter().find(|error| error.severity == DiagnosticSeverity::Error).unwrap();
            assert_eq!(error.code, Some(cellscript::error::DiagnosticCode::E2111));
            assert!(error.span.start > 0);
        }
    }
}

fn types_source_with_parameter_shadow(sources: &[InMemorySource]) -> String {
    sources.iter().find(|source| source.path == "src/types.cell").unwrap().source.replace("literal<K: copy>", "literal<H: copy>")
}

#[test]
fn interface_designation_source_roles_reject_self_in_constructor_and_forwarded_call_arguments() {
    for class in [
        cellscript::ast::OpenHandleClass::Script,
        cellscript::ast::OpenHandleClass::Verifier,
        cellscript::ast::OpenHandleClass::Instance,
    ] {
        for placement in ["same-owner", "forwarded"] {
            let valid = imported_marker_sources(class, placement);
            {
                let edition = CellScriptEdition::Edition2027;
                let mut sources = valid.clone();
                let main = sources.iter_mut().find(|source| source.path == "src/main.cell").unwrap();
                let application = format!("Wrapper<{}<qual::types>>", class.constructor());
                main.source = main.source.replace(&format!("let wrapped: {application}"), "let wrapped");
                main.source = main
                    .source
                    .replace(&format!("{}<qual::types>", class.constructor()), &format!("{}<qual::main>", class.constructor()));
                let report = cellscript::compile_sources_metadata_with_diagnostics(&sources, "src/main.cell", edition, None);
                assert!(report.metadata.is_none(), "{class:?}/{placement}/{edition} must reject source self designation");
                let error = report.diagnostics.iter().find(|error| error.severity == DiagnosticSeverity::Error).unwrap();
                assert!(error.span.start > 0, "source role must retain its constructor/call span: {error:?}");
                assert!(
                    error.file.as_ref().is_some_and(|path| path.ends_with("src/main.cell")),
                    "role belongs to requesting source: {error:?}"
                );
                let directory = marker_scope_package(&sources, edition);
                let root = camino::Utf8Path::from_path(directory.path()).unwrap();
                for diagnostics in
                    [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()]
                {
                    let options = CompileOptions { edition, diagnostics, ..Default::default() };
                    assert!(
                        compile_sources_artifact_metadata(&sources, "src/main.cell", options.clone(), template_declaration()).is_err()
                    );
                    assert!(cellscript::compile_path_with_executable_surface_policy(
                        root,
                        CompileOptions { target: Some("riscv64-elf".into()), ..options },
                        Some(cellscript::CompileEntryScope::Action("verify".into())),
                        ExecutableSurfacePolicy::DenyFailClosed
                    )
                    .is_err());
                }
            }
        }
    }
}

#[test]
fn interface_designation_identity_rejects_other_valid_classes_and_modules() {
    let main = MARKER_MAIN.replace("use qual::types::Token;", "use qual::types::Token;\nuse qual::other::Other;");
    let other = "module qual::other;\npub struct Other { tag: u64, }";
    for alternative in ["VerifierHandle<qual::types>", "InstanceScriptHandle<qual::types>", "ScriptHandle<qual::other>"] {
        let valid = main.replace("ScriptHandle<qual::types>", alternative);
        let mismatch = main.replace("= new Wrapper<ScriptHandle<qual::types>>", &format!("= new Wrapper<{alternative}>"));
        {
            let edition = CellScriptEdition::Edition2027;
            for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
                let options = CompileOptions { edition, diagnostics, ..Default::default() };
                let sources = |source: &str| {
                    [("src/main.cell", source), ("src/types.cell", TEMPLATE_TOKEN), ("src/other.cell", other)]
                        .into_iter()
                        .map(|(path, source)| InMemorySource { path: path.into(), source: source.into(), role: None })
                        .collect::<Vec<_>>()
                };
                compile_sources_artifact_metadata(&sources(&valid), "src/main.cell", options.clone(), template_declaration())
                    .unwrap_or_else(|error| panic!("valid {alternative}/{edition}/{diagnostics}: {error:?}"));
                assert!(
                    compile_sources_artifact_metadata(&sources(&mismatch), "src/main.cell", options.clone(), template_declaration(),)
                        .is_err(),
                    "{alternative}/{edition}/{diagnostics} must retain its distinct identity"
                );
                assert!(
                    compile_sources_artifact(
                        &sources(&mismatch),
                        "src/main.cell",
                        CompileOptions { target: Some("riscv64-elf".into()), ..options },
                        template_declaration(),
                        ExecutableSurfacePolicy::DenyFailClosed,
                    )
                    .is_err(),
                    "ELF {alternative}/{edition}/{diagnostics} must reject a different identity"
                );
            }
        }
    }
}

#[test]
fn interface_designation_metadata_only_rejects_unbound_and_value_type_arguments() {
    for class in [
        cellscript::ast::OpenHandleClass::Script,
        cellscript::ast::OpenHandleClass::Verifier,
        cellscript::ast::OpenHandleClass::Instance,
    ] {
        let mut arguments = ["qual::missing", "qual::main", "Token", "u64", "Script"]
            .into_iter()
            .map(|module| format!("{}<{module}>", class.constructor()))
            .collect::<Vec<_>>();
        for wrap in ["Vec<{}>", "[{}; 1]", "(u64, {})"] {
            arguments.push(wrap.replace("{}", &format!("{}<qual::missing>", class.constructor())));
        }
        for argument in arguments {
            let source = MARKER_MAIN.replace("ScriptHandle<qual::types>", &argument);
            let sources = [("src/main.cell", source.as_str()), ("src/types.cell", TEMPLATE_TOKEN)]
                .into_iter()
                .map(|(path, source)| InMemorySource { path: path.into(), source: source.into(), role: None })
                .collect::<Vec<_>>();
            {
                let edition = CellScriptEdition::Edition2027;
                for diagnostics in
                    [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()]
                {
                    for source_contracts in [false, true] {
                        let result = compile_sources_artifact_metadata(
                            &sources,
                            "src/main.cell",
                            CompileOptions { edition, diagnostics, source_contracts, ..Default::default() },
                            template_declaration(),
                        );
                        assert!(
                            result.is_err(),
                            "{argument}/{edition}/{diagnostics}/export={source_contracts} must not manufacture a module interface"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn interface_designation_marker_rejects_invalid_bindings() {
    let cases = [
        ("arity", "Wrapper<ScriptHandle<qual::types>, ScriptHandle<qual::types>>"),
        ("primitive", "Wrapper<ScriptHandle<u64>>"),
        ("unknown-module", "Wrapper<ScriptHandle<qual::missing>>"),
        ("self-module", "Wrapper<ScriptHandle<qual::main>>"),
        ("local-type", "Wrapper<ScriptHandle<Token>>"),
        ("value-type-spelling", "Wrapper<ScriptHandle<Script>>"),
    ];
    for (label, application) in cases {
        for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
            let source = MARKER_MAIN.replace("ScriptHandle<qual::types>", application);
            let sources = [("src/main.cell", source.leak() as &'static str), ("src/types.cell", TEMPLATE_TOKEN as &'static str)]
                .into_iter()
                .map(|(path, source)| InMemorySource { path: path.into(), source: source.into(), role: None })
                .collect::<Vec<_>>();
            let result = compile_sources_artifact(
                &sources,
                "src/main.cell",
                CompileOptions {
                    edition: CellScriptEdition::Edition2027,
                    diagnostics,
                    target: Some("riscv64-elf".into()),
                    target_profile: Some("ckb".into()),
                    source_contracts: true,
                    ..Default::default()
                },
                template_declaration(),
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .map_err(|error| error.to_string().lines().next().unwrap_or("").to_string());
            let message = match result {
                Err(message) => message,
                Ok(_) => panic!("{label} opt={diagnostics} unexpectedly compiled"),
            };
            assert!(
                message.contains("designate")
                    || message.contains("designation")
                    || message.contains("interface parameter")
                    || message.contains("type argument"),
                "{label} opt={diagnostics}: {message}"
            );
        }
    }
}

#[test]
fn handle_designation_mutations_reject_after_rebinding() {
    let compile = |opt: cellscript::CompilerDiagnostics| {
        let sources = [("src/main.cell", MARKER_MAIN), ("src/types.cell", TEMPLATE_TOKEN)]
            .into_iter()
            .map(|(path, source)| InMemorySource { path: path.into(), source: source.into(), role: None })
            .collect::<Vec<_>>();
        compile_sources_artifact(
            &sources,
            "src/main.cell",
            CompileOptions {
                edition: CellScriptEdition::Edition2027,
                diagnostics: opt,
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                source_contracts: true,
                ..Default::default()
            },
            template_declaration(),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap()
    };
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(diagnostics);
        let mut record = compiled.verified_lowering_record.clone().unwrap();
        for instance in &mut record.typed_semantics.instantiations {
            for argument in &mut instance.type_arguments {
                if argument == "ScriptHandle<qual::types>" {
                    *argument = "ScriptHandle<qual::missing>".to_string();
                }
            }
        }
        // Rebind the semantic and bundle identities so the rejection comes
        // from the designation contract itself, not a stale hash.
        record.typed_semantics_hash =
            cellscript_artifact_checker::canonical_hash(cellscript_artifact_checker::TYPED_SEMANTICS_SCHEMA, &record.typed_semantics)
                .unwrap();
        let mut metadata = serde_json::to_value(&compiled.metadata).unwrap();
        metadata["typed_semantics"] = serde_json::to_value(&record.typed_semantics).unwrap();
        metadata["typed_semantics_hash"] = serde_json::Value::String(record.typed_semantics_hash.clone());
        let record_hash =
            cellscript_artifact_checker::canonical_hash(cellscript_artifact_checker::LOWERING_RECORD_SCHEMA, &record).unwrap();
        let mut source_map = compiled.source_artifact_map.clone().unwrap();
        source_map.lowering_record_hash = record_hash.clone();
        let source_map_hash =
            cellscript_artifact_checker::canonical_hash(cellscript_artifact_checker::SOURCE_MAP_SCHEMA, &source_map).unwrap();
        let verified_bundle_id = cellscript_artifact_checker::canonical_hash(
            "cellscript-verified-bundle-id-v1",
            &(
                record.artifact_hash.as_str(),
                record.typed_semantics_hash.as_str(),
                record.compatibility_profile_hash.as_str(),
                record_hash.as_str(),
                source_map_hash.as_str(),
                source_map.source_digest.as_str(),
            ),
        )
        .unwrap();
        metadata["verified_artifact"]["lowering_record_hash"] = serde_json::Value::String(record_hash);
        metadata["verified_artifact"]["source_map_hash"] = serde_json::Value::String(source_map_hash);
        metadata["verified_artifact"]["verified_bundle_id"] = serde_json::Value::String(verified_bundle_id);
        let error = cellscript_artifact_checker::interface::inspect_bundle(
            &compiled.artifact_bytes,
            &serde_json::to_vec(&metadata).unwrap(),
            &serde_json::to_vec(&record).unwrap(),
            &serde_json::to_vec(&source_map).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap_err();
        // The mutated designation cannot pass: the canonical identity layer
        // catches an argument swap, and a self-consistent rewrite would have
        // to face the designation scope check.
        assert!(
            error.message.contains("does not name a module of the checked source closure")
                || error.message.contains("non-canonical identity"),
            "opt={diagnostics}: {error}"
        );
    }
}

const WITNESS_HANDLE_MAIN: &str = r#"
module qual::main;
use qual::types::Token;

pub action verify(input token: Token, witness handle: ScriptHandle<qual::types>, witness value: u64) {

    destroy_singleton_type(token);
    require value > 0;
}
"#;

/// The bounded handle encoding crosses the action witness ABI: the value is
/// fixed-width 656 bytes, the designation validates against the closure, and
/// body use fails closed until the versioned runtime helper exists.
#[test]
fn open_handle_witness_parameters_carry_the_bounded_encoding() {
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let sources = [("src/main.cell", WITNESS_HANDLE_MAIN), ("src/types.cell", TEMPLATE_TOKEN)]
            .into_iter()
            .map(|(path, source)| InMemorySource { path: path.into(), source: source.into(), role: None })
            .collect::<Vec<_>>();
        let compiled = compile_sources_artifact(
            &sources,
            "src/main.cell",
            CompileOptions {
                edition: CellScriptEdition::Edition2027,
                diagnostics,
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                source_contracts: true,
                ..Default::default()
            },
            template_declaration(),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap();
        let metadata = serde_json::to_value(&compiled.metadata).unwrap();
        let params = metadata["actions"].as_array().unwrap()[0]["params"].as_array().unwrap();
        let handle_param =
            params.iter().find(|param| param["name"] == "handle").cloned().unwrap_or_else(|| panic!("params: {params:?}"));
        assert!(
            handle_param.as_object().is_some_and(|object| object.values().any(|value| value == "ScriptHandle<qual::types>")),
            "opt={diagnostics} handle param: {handle_param:?}"
        );
        assert!(
            handle_param.get("fixed_byte_len").and_then(|value| value.as_u64()) == Some(656)
                || handle_param.get("fixed_width").and_then(|value| value.as_u64()) == Some(656)
                || handle_param.get("width").and_then(|value| value.as_u64()) == Some(656),
            "opt={diagnostics} handle param: {handle_param}"
        );
        let inspection = cellscript_artifact_checker::interface::inspect_bundle(
            &compiled.artifact_bytes,
            &serde_json::to_vec(&compiled.metadata).unwrap(),
            &serde_json::to_vec(compiled.verified_lowering_record.as_ref().unwrap()).unwrap(),
            &serde_json::to_vec(compiled.source_artifact_map.as_ref().unwrap()).unwrap(),
            &cellscript_artifact_checker::CheckerBudgets::default(),
        )
        .unwrap();
        inspection.validate_symbolic_declarations().unwrap();
        // Non-witness parameter kinds and function/lock callables stay
        // identity-only; body use of the value rejects at the operand jail.
        let illegal =
            WITNESS_HANDLE_MAIN.replace("witness handle: ScriptHandle<qual::types>", "input handle: ScriptHandle<qual::types>");
        let sources = [("src/main.cell", illegal.leak() as &'static str), ("src/types.cell", TEMPLATE_TOKEN as &'static str)]
            .into_iter()
            .map(|(path, source)| InMemorySource { path: path.into(), source: source.into(), role: None })
            .collect::<Vec<_>>();
        let error = compile_sources_artifact(
            &sources,
            "src/main.cell",
            CompileOptions {
                edition: CellScriptEdition::Edition2027,
                diagnostics,
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                ..Default::default()
            },
            template_declaration(),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap_err();
        let message = format!("{error:?}");
        assert!(
            message.contains("identity-only") || message.contains("input") || message.contains("Cell"),
            "opt={diagnostics}: {message}"
        );
    }
}
