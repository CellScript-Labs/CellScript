//! The source-edition contract is explicit at every external boundary.
use cellscript::{CellScriptEdition, CompileOptions, CURRENT_EDITION};

#[test]
fn only_edition_2027_is_constructible_from_external_source_contracts() {
    assert_eq!(CURRENT_EDITION, CellScriptEdition::Edition2027);
    assert_eq!(CompileOptions::default().edition, CURRENT_EDITION);
    assert_eq!("2027".parse::<CellScriptEdition>().unwrap(), CURRENT_EDITION);
    assert_eq!(serde_json::from_str::<CellScriptEdition>("\"2027\"").unwrap(), CURRENT_EDITION);
    for unsupported in ["2099", "unknown", ""] {
        let error = unsupported.parse::<CellScriptEdition>().unwrap_err();
        assert!(error.message.contains("2027"), "{error}");
        assert!(serde_json::from_value::<CellScriptEdition>(serde_json::Value::String(unsupported.into())).is_err());
    }
}

#[test]
fn current_artifacts_record_only_the_supported_source_contract() {
    let source = "module current_edition;\npub action verify(witness value: u64) -> u64 { require value == 7; return 0; }";
    let result = cellscript::compile(source, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }).unwrap();
    result.validate().unwrap();
    assert_eq!(result.metadata.edition, CURRENT_EDITION);
    assert_eq!(result.metadata.compatibility_profile.source_semantics, cellscript_artifact_checker::SOURCE_SEMANTICS_2027);
    assert_eq!(result.metadata.public_interface.edition, "2027");
    let record = result.verified_lowering_record.unwrap();
    assert_eq!(record.edition, "2027");
    assert_eq!(record.compatibility_profile.edition, "2027");
}

#[test]
fn assurance_never_selects_an_older_grammar_or_authority() {
    let source = "module kernel; pub resource Token has consume, burn { amount: u64, }";
    for mode in ["0.14", "0.15", "0.17", "unrecognized"] {
        let option = CompileOptions { primitive_assurance: Some(mode.into()), ..Default::default() };
        let error = cellscript::compile(source, option).unwrap_err();
        assert!(error.message.contains("unsupported primitive assurance"), "{error:?}");
    }
    for mode in [None, Some("0.16"), Some("0.18")] {
        let options = CompileOptions { primitive_assurance: mode.map(str::to_owned), ..Default::default() };
        let current = cellscript::compile(source, options.clone()).unwrap();
        let registry = &current.metadata.capability_registry;
        assert_eq!((registry.capability_set_version, registry.entailment_version), (2, 2));
        assert!(registry.capabilities.iter().all(|name| name != "destroy"));
        let rule = registry.operation_rules.iter().find(|r| r.operation == "destroy").unwrap();
        assert_eq!(rule.required, ["consume", "burn"]);
        let mut old = serde_json::to_value(rule).unwrap();
        old["legacy_alternatives"] = serde_json::json!(["destroy"]);
        assert!(serde_json::from_value::<cellscript::CapabilityOperationRuleMetadata>(old).is_err());
        let retired = source.replace("consume, burn", "destroy");
        let error = cellscript::compile(&retired, options).unwrap_err();
        assert!(error.message.contains("CS0151"), "{error:?}");
    }
}

#[test]
#[ignore = "explicit source-contract fixture export; writes only to a caller-selected directory"]
fn export_source_contract_fixtures() {
    use sha2::{Digest, Sha256};
    let output = std::path::PathBuf::from(std::env::var_os("CELLSCRIPT_FIXTURE_OUTPUT").expect("set explicit output directory"));
    std::fs::create_dir_all(&output).unwrap();
    for (name, text) in [
        ("bounded_source_identity_current.json", include_str!("fixtures/bounded_source_identity_current.json")),
        ("committed_source_identity_current.json", include_str!("fixtures/committed_source_identity_current.json")),
        ("nested_source_identity_current.json", include_str!("fixtures/nested_source_identity_current.json")),
        ("context_view_identity_current.json", include_str!("fixtures/context_view_identity_current.json")),
    ] {
        let mut fixture: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(fixture["edition"], "2027");
        for case in fixture["cases"].as_array_mut().unwrap() {
            let source = case["source"].as_str().unwrap();
            assert_eq!(hex::encode(Sha256::digest(source.as_bytes())), case["source_sha256"]);
            let result = cellscript::compile(source, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() })
                .unwrap_or_else(|error| panic!("{name}: {error}\n{source}"));
            result.validate().unwrap();
            case["elf_sha256"] = hex::encode(Sha256::digest(&result.artifact_bytes)).into();
            case["interface_hash"] = result.metadata.interface_hash.into();
            case["typed_semantics_hash"] = result.metadata.typed_semantics_hash.into();
        }
        std::fs::write(output.join(name), serde_json::to_string_pretty(&fixture).unwrap() + "\n").unwrap();
    }
    let mut effects: serde_json::Value = serde_json::from_str(include_str!("fixtures/effect_facts_interfaces.json")).unwrap();
    for case in effects["cases"].as_array_mut().unwrap() {
        let result = cellscript::compile(case["source"].as_str().unwrap(), CompileOptions::default()).unwrap();
        case["interface"] = serde_json::to_value(result.metadata.public_interface).unwrap();
    }
    std::fs::write(output.join("effect_facts_interfaces.json"), serde_json::to_string_pretty(&effects).unwrap() + "\n").unwrap();
    let mut policy: serde_json::Value =
        serde_json::from_str(include_str!("../services/registry-api/test/cell-policy-interface-fixture.json")).unwrap();
    let result = cellscript::compile(policy["source"].as_str().unwrap(), CompileOptions::default()).unwrap();
    policy["interface"] = serde_json::to_value(result.metadata.public_interface).unwrap();
    std::fs::write(output.join("cell-policy-interface-fixture.json"), serde_json::to_string_pretty(&policy).unwrap() + "\n").unwrap();
}

#[test]
fn removed_declarations_are_not_accepted_as_aliases() {
    for (old, hint) in [
        ("public fn helper() {}", "pub"),
        ("public(package) struct Value { x:u64, }", "pub(package)"),
        ("resource Pool has store contention(shared) { x:u64, }", "remove contention"),
        ("shared Pool has store { x:u64, }", "resource"),
        ("receipt Voucher -> Token has consume { x:u64, }", "claim_to(T)"),
    ] {
        let source = format!("module retired;\n{old}");
        let err = cellscript::frontend::parse(&source, CURRENT_EDITION).unwrap_err();
        assert_eq!(err.span.line, 2);
        assert!(err.message.contains(hint), "{err:?}");
        assert!(cellscript::fmt::format_source(&source, CURRENT_EDITION, Default::default()).is_err());
    }
}

#[test]
fn record_kinds_are_closed_in_native_metadata_and_the_schema_manifest() {
    use cellscript::ir::IrTypeKind;
    let result = cellscript::compile(
        "module records;
         pub resource Pool has store { amount: u64, }
         pub struct Quote has fixed, serializable { amount: u64, }
         pub action observe(read pool: Pool) { require pool.amount > 0; }",
        CompileOptions::default(),
    )
    .unwrap();
    result.validate().unwrap();
    let metadata = serde_json::to_value(&result.metadata).unwrap();
    for (catalog, key) in [("types", "name"), ("molecule_schema_manifest/entries", "type_name")] {
        let rows = metadata.pointer(&format!("/{catalog}")).unwrap().as_array().unwrap();
        let pool = rows.iter().position(|row| row[key] == "Pool").unwrap();
        assert_eq!(rows[pool]["kind"], "Resource");
        assert!(rows.iter().any(|row| row[key] == "Quote" && row["kind"] == "Struct"));
        for tag in [
            serde_json::json!("Shared"),
            serde_json::json!("Receipt"),
            serde_json::json!("resource"),
            serde_json::json!({"Resource":null}),
        ] {
            let mut stale = metadata.clone();
            *stale.pointer_mut(&format!("/{catalog}/{pool}/kind")).unwrap() = tag;
            assert!(serde_json::from_value::<cellscript::CompileMetadata>(stale).is_err());
        }
    }
    let mut changed = result.metadata.clone();
    changed.types.iter_mut().find(|ty| ty.name == "Pool").unwrap().kind = IrTypeKind::Struct;
    changed.molecule_schema_manifest.entries.iter_mut().find(|ty| ty.type_name == "Pool").unwrap().kind = IrTypeKind::Struct;
    assert!(cellscript::validate_compile_metadata(&changed, result.artifact_format).is_err());
}

#[test]
fn resource_policy_and_visibility_have_independent_contracts() {
    let source = r#"module modern;
        pub resource Token has store { amount:u64, }
        pub resource Voucher has store, consume claim_to(Token) { amount:u64, }
        pub resource Pool has store { amount:u64, }
        fn same(amount: u64) -> bool { return amount > 0; }
        #[scheduler_hint(parallel, estimated_cycles = 100)]
        action observe(read pool: Pool) { require same(amount: pool.amount); }
        pub action redeem(input voucher: Voucher) -> Token { claim voucher }
    "#;
    let result = cellscript::compile(source, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }).unwrap();
    result.validate().unwrap();
    let meta = &result.metadata;
    assert_eq!(meta.public_interface.callables.len(), 1);
    assert_eq!(meta.public_interface.callables[0].name, "redeem");
    assert!(meta.public_interface.types.iter().all(|ty| ty.kind == "resource"));
    for flag in [false, true] {
        let mut old = serde_json::to_value(&meta.public_interface).unwrap();
        old["types"][0]["shared_contention"] = flag.into();
        assert!(serde_json::from_value::<cellscript_artifact_checker::interface::PackageInterface>(old).is_err());
        let mut old = serde_json::to_value(&meta.types[0]).unwrap();
        old["shared_contention"] = flag.into();
        assert!(serde_json::from_value::<cellscript::TypeMetadata>(old).is_err());
    }
    let private = meta.actions.iter().find(|action| action.name == "observe").unwrap();
    assert!(!private.serial_required);
    assert_eq!(private.read_refs.len(), 1);
    for bad in ["claim_to(Token) claim_to(Token)", "claim_to(Voucher)", "claim_to(u64)", "claim_to(&Token)", ""] {
        let err = cellscript::compile(&source.replace("claim_to(Token)", bad), CompileOptions::default()).unwrap_err();
        assert!(err.message.contains("claim"), "{bad} {err:?}");
    }
    assert!(private.scheduler_witness_bytes().is_ok());
}

#[test]
fn exported_view_rejects_a_module_local_schema_at_the_parameter() {
    let invalid="module hidden;\nresource Note has store { id: u64, }\npub fn read(view: InputView<Note>) -> u64 { return ckb::cell_data_size(view); }";
    let error = cellscript::compile(invalid, CompileOptions::default()).unwrap_err();
    assert_eq!(error.span.line, 3, "{error:?}");
    assert!(error.message.contains("public resource schema"), "{error:?}");
}
