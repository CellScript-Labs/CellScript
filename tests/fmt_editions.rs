//! Formatter verification uses the same edition router as compilation.
use cellscript::{ast::Visibility, fmt, frontend, CellScriptEdition};

#[cfg(feature = "cli")]
mod common;

const NATIVE_TYPE: &str = include_str!("syntax_combo/seeds/edition-2027-type-script.cell");
const NATIVE_LOCK: &str = include_str!("syntax_combo/seeds/edition-2027-lock-script.cell");
const ORDINARY: &str = "module format_example;\npub action inspect(witness value: u64) -> u64 {  return value; }";

#[test]
fn flow_edges_share_termination_diagnostics_across_source_consumers() {
    let source = include_str!("syntax_combo/seeds/terminal-flow-metadata.cell");
    for replacement in ["Pending -> Claimed", "Pending -> Claimed,", "Pending -> Claimed // missing terminator"] {
        let invalid = source.replace("Pending -> Claimed;", replacement);
        let expected = frontend::parse(&invalid, CellScriptEdition::Edition2027).unwrap_err();
        assert!(expected.message.contains("expected `;`"), "{expected}");
        let formatted = fmt::format_source(&invalid, CellScriptEdition::Edition2027, Default::default()).unwrap_err();
        let metadata = cellscript::compile_metadata(&invalid, CellScriptEdition::Edition2027, None).unwrap_err();
        for error in [formatted, metadata] {
            assert_eq!(error.message, expected.message);
            assert_eq!(error.span, expected.span);
        }
        let diagnostics = cellscript::compile_metadata_with_diagnostics(&invalid, CellScriptEdition::Edition2027, None);
        assert!(diagnostics.metadata.is_none());
        assert!(diagnostics.diagnostics.iter().any(|error| error.message == expected.message && error.span == expected.span));
        #[cfg(feature = "lsp")]
        {
            let mut server = cellscript::lsp::LspServer::new();
            server.open_document("file:///flow-termination.cell".into(), invalid);
            assert!(server.get_diagnostics("file:///flow-termination.cell").iter().any(|diagnostic| {
                diagnostic.message == expected.message && diagnostic.severity == cellscript::lsp::DiagnosticSeverity::Error
            }));
        }
    }
}

#[test]
fn flow_edge_formatting_retains_comments_and_semantics() {
    let source = include_str!("syntax_combo/seeds/terminal-flow-metadata.cell")
        .replace("Pending -> Claimed;", "Pending -> Claimed /* acceptance edge */\n;");
    let before = cellscript::compile_metadata(&source, CellScriptEdition::Edition2027, None).unwrap();
    let formatted = fmt::format_source(&source, CellScriptEdition::Edition2027, Default::default()).unwrap();
    assert!(formatted.contains("/* acceptance edge */"));
    fmt::verify_idempotent_for_edition(&formatted, CellScriptEdition::Edition2027, Default::default()).unwrap();
    let after = cellscript::compile_metadata(&formatted, CellScriptEdition::Edition2027, None).unwrap();
    assert_eq!(before.public_interface, after.public_interface);
    assert_eq!(serde_json::to_value(before.types).unwrap(), serde_json::to_value(after.types).unwrap());
}

#[test]
fn explicit_edition_formats_native_type_and_lock_entries_idempotently() {
    for (source, marker) in [(NATIVE_TYPE, "action transfer("), (NATIVE_LOCK, "lock unlock(")] {
        for config in
            [fmt::FormatConfig::default(), fmt::FormatConfig { indent_width: 2, trailing_newline: false, ..Default::default() }]
        {
            let formatted = fmt::format_source(source, CellScriptEdition::Edition2027, config.clone()).unwrap();
            assert!(formatted.contains(marker));
            fmt::verify_idempotent_for_edition(&formatted, CellScriptEdition::Edition2027, config.clone()).unwrap();
            assert_eq!(fmt::format_source(&formatted, CellScriptEdition::Edition2027, config).unwrap(), formatted);
            assert!(frontend::parse(&formatted, CellScriptEdition::Edition2027).is_ok());
        }
        fmt::verify_idempotent(source, Default::default()).unwrap();
    }
}

#[test]
fn default_verifier_uses_edition_2027_for_ordinary_and_native_sources() {
    fmt::verify_idempotent(ORDINARY, Default::default()).unwrap();
    let concise = "module concise;\npub action inspect(witness value: u64) -> u64 { return value; }";
    fmt::verify_idempotent(concise, Default::default()).unwrap();
    fmt::verify_idempotent_for_edition(concise, CellScriptEdition::Edition2027, Default::default()).unwrap();
    let canonical = fmt::format_source(concise, CellScriptEdition::Edition2027, Default::default()).unwrap();
    assert!(!canonical.contains("verification"));
    assert!(canonical.contains("return value"));
    {
        let edition = CellScriptEdition::Edition2027;
        fmt::verify_idempotent_for_edition(ORDINARY, edition, Default::default()).unwrap();
    }
}

#[test]
fn formatter_canonicalizes_private_and_preserves_public_exports() {
    let source = "module visibility;\nfn implicit() -> u64 { return 0; }\npub fn exported() -> u64 { return 1; }\npub(package) fn in_package() -> u64 { return 2; }\nprivate fn hidden() -> u64 { return 3; }";
    {
        let edition = CellScriptEdition::Edition2027;
        let formatted = fmt::format_source(source, edition, Default::default()).unwrap();
        assert!(!formatted.contains("pub fn implicit"));
        assert!(formatted.contains("pub fn exported"));
        assert!(formatted.contains("pub(package) fn in_package"));
        assert!(!formatted.contains("private fn hidden"));
        assert!(formatted.contains("fn hidden"));
        let parsed = frontend::parse(&formatted, edition).unwrap();
        for (name, visibility) in [
            ("implicit", Visibility::Private),
            ("exported", Visibility::Public),
            ("in_package", Visibility::Package),
            ("hidden", Visibility::Private),
        ] {
            assert_eq!(parsed.visibility_of(name), visibility, "{edition}: {name}");
        }
    }
    for (source, entry) in [(NATIVE_TYPE, "transfer"), (NATIVE_LOCK, "unlock")] {
        let formatted = fmt::format_source(source, CellScriptEdition::Edition2027, Default::default()).unwrap();
        assert!(formatted.contains(if entry == "unlock" { "pub lock unlock" } else { "pub action transfer" }));
        assert_eq!(frontend::parse(&formatted, CellScriptEdition::Edition2027).unwrap().visibility_of(entry), Visibility::Public);
    }
}

#[test]
fn nominal_operation_arguments_retain_trees_and_roundtrip_in_edition_2027() {
    use cellscript::ast::{Expr, Item, Stmt, Type, TypeArgument};
    let source = "module constructors;\npub fn inspect() {\nlet item = new Box<Family<Vec<(Hash, ())>, 64>> { value: 0, };\nread_ref::<Box<[u8; 2]>>();\ncreate_unique::<Box<[u8; 2]>>(identity = ckb_type_id) { value: 0 }\nreplace_unique::<Box<[u8; 2]>>(identity = ckb_type_id) item { value: 0 }\n}\npub invariant supply { scope: transaction; reads: inputs<Box<[u8; 2]>>.value; assert_sum(inputs<Box<[u8; 2]>>.value) == assert_sum(outputs<Box<[u8; 2]>>.value); }";
    {
        let edition = CellScriptEdition::Edition2027;
        let parsed = frontend::parse(source, edition).unwrap();
        let Item::Function(function) = &parsed.items[0] else { panic!("expected function") };
        let Stmt::Let(binding) = &function.body[0] else { panic!("expected binding") };
        let Expr::StructInit(init) = &binding.value else { panic!("expected initializer") };
        assert_eq!(init.ty, "Box");
        let [Type::Applied(family)] = init.type_args.as_slice() else { panic!("expected application") };
        assert_eq!(family.constructor, "Family");
        assert_eq!(family.arguments[1], TypeArgument::UnsignedConstant(64));
        let expected = vec![Type::Array(Box::new(Type::U8), 2)];
        for statement in &function.body[1..] {
            let (name, arguments) = match statement {
                Stmt::Discard(Expr::ReadRef(value)) => (&value.ty, &value.type_args),
                Stmt::Discard(Expr::CreateUnique(value)) => (&value.ty, &value.type_args),
                Stmt::Expr(Expr::ReplaceUnique(value)) => (&value.ty, &value.type_args),
                other => panic!("unexpected operation: {other:?}"),
            };
            assert_eq!(name, "Box");
            assert_eq!(arguments, &expected);
        }
        let formatted = fmt::format_source(source, edition, Default::default()).unwrap();
        assert!(formatted.contains("inputs<Box<[u8; 2]>>.value"));
        assert!(formatted.contains("Box<Family<Vec<(Hash, ())>, 64>>"));
        fmt::verify_idempotent_for_edition(&formatted, edition, Default::default()).unwrap();
    }
}

#[test]
fn formatter_propagates_frontend_errors_before_returning_canonical_source() {
    {
        let edition = CellScriptEdition::Edition2027;
        for source in [
            "module invalid;\nunknown declaration",
            "module invalid;\npub fn value() -> u64 { return 1 + }",
            "module invalid\nfn value() -> u64 { return \"unfinished",
        ] {
            let expected = frontend::parse(source, edition).unwrap_err();
            let actual = fmt::format_source(source, edition, Default::default()).unwrap_err();
            assert_eq!(actual.code, expected.code);
            assert_eq!(actual.message, expected.message);
            assert_eq!(actual.span, expected.span);
        }
    }
    let malformed_native = NATIVE_LOCK.replace("protected vault:", "input vault:");
    let error = fmt::format_source(&malformed_native, CellScriptEdition::Edition2027, Default::default()).unwrap_err();
    assert!(error.message.contains("input and output roles belong to actions"), "{error}");
}

#[cfg(feature = "cli")]
#[test]
fn cli_fmt_and_check_obey_the_package_edition_without_rewriting_rejected_input() {
    for (edition, source) in [("2027", ORDINARY), ("2027", NATIVE_TYPE), ("2027", NATIVE_LOCK)] {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("Cell.toml"), format!("[package]\nname = \"format_example\"\nversion = \"0.1.0\"\ncellscript_version = \">=0.40.0\"\nedition = \"{edition}\"\n")).unwrap();
        let path = root.path().join("src/main.cell");
        std::fs::write(&path, source).unwrap();
        let dirty = common::cellc_command().current_dir(root.path()).args(["fmt", "--check", "--json"]).output().unwrap();
        assert!(!dirty.status.success());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
        let written = common::cellc_command().current_dir(root.path()).args(["fmt", "--json"]).output().unwrap();
        assert!(written.status.success(), "{} {}", String::from_utf8_lossy(&written.stdout), String::from_utf8_lossy(&written.stderr));
        let expected = fmt::format_source(source, edition.parse().unwrap(), Default::default()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        let clean = common::cellc_command().current_dir(root.path()).args(["fmt", "--check", "--json"]).output().unwrap();
        assert!(clean.status.success(), "{} {}", String::from_utf8_lossy(&clean.stdout), String::from_utf8_lossy(&clean.stderr));
    }
    for (edition, source) in [("2027", "module invalid;\npub fn f() {"), ("2099", ORDINARY)] {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("Cell.toml"), format!("[package]\nname = \"format_rejected\"\nversion = \"0.1.0\"\ncellscript_version = \">=0.40.0\"\nedition = \"{edition}\"\n")).unwrap();
        let path = root.path().join("src/main.cell");
        std::fs::write(&path, source).unwrap();
        let rejected = common::cellc_command().current_dir(root.path()).args(["fmt", "--json"]).output().unwrap();
        assert!(!rejected.status.success());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
        if edition != "2027" {
            let diagnostic = format!("{} {}", String::from_utf8_lossy(&rejected.stdout), String::from_utf8_lossy(&rejected.stderr));
            assert!(diagnostic.contains(edition) && diagnostic.contains("edition"), "{diagnostic}");
        }
    }
}

#[cfg(feature = "cli")]
#[test]
fn cli_fmt_scopes_explicit_files_and_still_formats_selected_packages() {
    let temp = tempfile::tempdir().unwrap();
    for packaged in [false, true] {
        let root = temp.path().join(if packaged { "package" } else { "standalone" });
        let sources = if packaged { root.join("src") } else { root.clone() };
        std::fs::create_dir_all(&sources).unwrap();
        if packaged {
            std::fs::write(
                root.join("Cell.toml"),
                "[package]\nname = \"format_scope\"\nversion = \"0.1.0\"\ncellscript_version = \">=0.40.0\"\nedition = \"2027\"\n",
            )
            .unwrap();
        }
        let selected = sources.join("main.cell");
        let sibling = sources.join("other.cell");
        std::fs::write(&selected, ORDINARY).unwrap();
        std::fs::write(&sibling, "module other;\npub fn unfinished() {").unwrap();
        let check = common::cellc_command().args(["fmt", "--check", "--json"]).arg(&selected).output().unwrap();
        assert!(!check.status.success());
        let result: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
        assert_eq!(result["changed_files"], serde_json::json!([std::fs::canonicalize(&selected).unwrap()]));
        assert_eq!(std::fs::read_to_string(&selected).unwrap(), ORDINARY);
        let write = common::cellc_command().args(["fmt", "--json"]).arg(&selected).output().unwrap();
        assert!(write.status.success(), "{}", String::from_utf8_lossy(&write.stderr));
        assert_eq!(std::fs::read_to_string(&sibling).unwrap(), "module other;\npub fn unfinished() {");
        assert_eq!(
            std::fs::read_to_string(&selected).unwrap(),
            fmt::format_source(ORDINARY, CellScriptEdition::Edition2027, Default::default()).unwrap()
        );

        let other = ORDINARY.replace("format_example", "other");
        std::fs::write(&sibling, &other).unwrap();
        if packaged {
            for package in [&root, &root.join("Cell.toml")] {
                std::fs::write(&sibling, &other).unwrap();
                let package_result = common::cellc_command().args(["fmt", "--json"]).arg(package).output().unwrap();
                assert!(package_result.status.success(), "{}", String::from_utf8_lossy(&package_result.stderr));
                let result: serde_json::Value = serde_json::from_slice(&package_result.stdout).unwrap();
                assert_eq!(result["changed_files"], serde_json::json!([std::fs::canonicalize(&sibling).unwrap()]));
            }
        } else {
            let clean = common::cellc_command().args(["fmt", "--check", "--json"]).arg(&selected).output().unwrap();
            assert!(clean.status.success());
            assert_eq!(std::fs::read_to_string(&sibling).unwrap(), other);
        }
    }
}
