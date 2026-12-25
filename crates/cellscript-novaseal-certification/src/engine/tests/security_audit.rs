#[test]
fn security_audit_coverage_requires_docs_tcb_and_live_negative_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let agreement_docs = temp.path().join(AGREEMENT_ROOT).join("docs");
    let core_docs = temp.path().join(CORE_ROOT).join("docs");
    let riscv_src = temp.path().join(CORE_ROOT).join("verifier/novaseal_btc_verifier_riscv/src");
    std::fs::create_dir_all(&agreement_docs).unwrap();
    std::fs::create_dir_all(&core_docs).unwrap();
    std::fs::create_dir_all(&riscv_src).unwrap();
    std::fs::write(
        agreement_docs.join("SECURITY.md"),
        "## Implemented Guards\npublic/shared CellDep\npublic BTC SPV\nRWA legal/registry review evidence\nexternal BIP340\n## Not Implemented\n## Risk Posture\n",
    )
    .unwrap();
    std::fs::write(
        agreement_docs.join("AUDIT_STATUS.md"),
        "## Claim Classification\n## Fixture Honesty\nexternal production attestations, public BTC SPV evidence, and RWA legal/registry review evidence still required\n## Production Statement Boundary\n",
    )
    .unwrap();
    std::fs::write(core_docs.join("RISCV_VERIFIER_SHELL.md"), "## Unsafe Boundary\nsyscall register ABI only\n").unwrap();
    std::fs::write(
        riscv_src.join("main.rs"),
        "// SAFETY: test syscall boundary\nunsafe {\n}\n// SAFETY: second syscall boundary\nunsafe {\n}\n",
    )
    .unwrap();
    let repo_commit = ensure_clean_fixture_repo(temp.path());
    let tcb_source = source_tree_hash_with_options(temp.path(), BIP340_TCB_SOURCE_HASH_PATHS, SourceTree::EveryFile).unwrap();
    let tcb_files = json_array_strings(&tcb_source, "/files").into_iter().map(|path| json!({ "path": path })).collect::<Vec<_>>();

    let core_security = json!({ "status": "passed" });
    let invariant_matrix = json!({ "status": "passed" });
    let live_evidence = json!({
        "checks": {
            "negative_cases_rejected": true,
            "valid_originate_repay_claim_live": true,
        }
    });
    let tcb = json!({
        "status": "passed_local_review_external_attestation_required",
        "repo_commit": repo_commit,
        "source_inventory": {
            "source_tree_sha256": json_pointer_str(&tcb_source, "/sha256"),
            "total_files": json_pointer_i64(&tcb_source, "/file_count"),
            "files": tcb_files,
            "unsafe_hits": [
                { "path": "proposals/novaseal/v0-mvp-skeleton/verifier/novaseal_btc_verifier_riscv/src/main.rs" }
            ],
            "review_hits": [],
        },
        "local_review_gates": [
            { "name": "reference_bip340_vectors", "status": "passed" }
        ],
    });
    let attestation_templates = json!({ "status": "passed" });

    let passed =
        validate_security_audit_coverage(temp.path(), &core_security, &invariant_matrix, &live_evidence, &tcb, &attestation_templates)
            .unwrap();
    let mut failed_tcb = tcb.clone();
    failed_tcb["source_inventory"]["review_hits"] = json!([{ "path": "todo.rs", "line": 1 }]);
    let failed = validate_security_audit_coverage(
        temp.path(),
        &core_security,
        &invariant_matrix,
        &live_evidence,
        &failed_tcb,
        &attestation_templates,
    )
    .unwrap();

    assert_eq!(json_pointer_str(&passed, "/status"), Some("passed"));
    assert_eq!(json_pointer_str(&failed, "/status"), Some("failed"));
    assert!(!json_pointer_bool(&failed, "/checks/tcb_review_hits_empty"));
}

#[test]
fn bip340_tcb_source_inventory_must_match_current_safe_tree() {
    let temp = tempfile::tempdir().unwrap();
    let riscv_src = temp.path().join(CORE_ROOT).join("verifier/novaseal_btc_verifier_riscv/src");
    std::fs::create_dir_all(&riscv_src).unwrap();
    std::fs::write(riscv_src.join("main.rs"), "fn main() {}\n").unwrap();
    let repo_commit = ensure_clean_fixture_repo(temp.path());
    let source = source_tree_hash_with_options(temp.path(), BIP340_TCB_SOURCE_HASH_PATHS, SourceTree::EveryFile).unwrap();
    let files = json_array_strings(&source, "/files").into_iter().map(|path| json!({ "path": path })).collect::<Vec<_>>();
    let tcb = json!({
        "repo_commit": repo_commit,
        "source_inventory": {
            "source_tree_sha256": json_pointer_str(&source, "/sha256"),
            "total_files": json_pointer_i64(&source, "/file_count"),
            "files": files,
        },
    });

    let passed = validate_bip340_tcb_source_inventory(temp.path(), &tcb).unwrap();
    assert_eq!(json_pointer_str(&passed, "/status"), Some("passed"));

    let mut stale_hash = tcb.clone();
    stale_hash["source_inventory"]["source_tree_sha256"] = json!(format!("0x{}", "00".repeat(32)));
    let failed_hash = validate_bip340_tcb_source_inventory(temp.path(), &stale_hash).unwrap();
    assert_eq!(json_pointer_str(&failed_hash, "/status"), Some("failed"));
    assert!(!json_pointer_bool(&failed_hash, "/checks/source_tree_sha256_matches_current"));

    let mut stale_commit = tcb.clone();
    stale_commit["repo_commit"] = json!("0000000000000000000000000000000000000000");
    let failed_commit = validate_bip340_tcb_source_inventory(temp.path(), &stale_commit).unwrap();
    assert_eq!(json_pointer_str(&failed_commit, "/status"), Some("failed"));
    assert!(!json_pointer_bool(&failed_commit, "/checks/repo_commit_matches_current_head"));

    let mut missing_commit = tcb.clone();
    missing_commit.as_object_mut().unwrap().remove("repo_commit");
    let failed_missing_commit = validate_bip340_tcb_source_inventory(temp.path(), &missing_commit).unwrap();
    assert_eq!(json_pointer_str(&failed_missing_commit, "/status"), Some("failed"));
    assert!(!json_pointer_bool(&failed_missing_commit, "/checks/repo_commit_present"));

    let mut missing_file = tcb;
    missing_file["source_inventory"]["files"] = json!([]);
    let failed_files = validate_bip340_tcb_source_inventory(temp.path(), &missing_file).unwrap();
    assert_eq!(json_pointer_str(&failed_files, "/status"), Some("failed"));
    assert!(!json_pointer_bool(&failed_files, "/checks/source_tree_file_list_matches_current"));
}

#[cfg(unix)]
#[test]
fn bip340_tcb_source_inventory_rejects_symlinked_source() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let riscv_src = temp.path().join(CORE_ROOT).join("verifier/novaseal_btc_verifier_riscv/src");
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&riscv_src).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(riscv_src.join("main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(outside.join("linked.rs"), "pub fn outside() {}\n").unwrap();
    symlink(outside.join("linked.rs"), riscv_src.join("linked.rs")).unwrap();
    let source = source_tree_hash_with_options(temp.path(), BIP340_TCB_SOURCE_HASH_PATHS, SourceTree::EveryFile).unwrap();
    let tcb = json!({
        "source_inventory": {
            "source_tree_sha256": json_pointer_str(&source, "/sha256"),
            "total_files": json_pointer_i64(&source, "/file_count"),
            "files": json_array_strings(&source, "/files")
                .into_iter()
                .map(|path| json!({ "path": path }))
                .collect::<Vec<_>>(),
        },
    });

    let failed = validate_bip340_tcb_source_inventory(temp.path(), &tcb).unwrap();

    assert_eq!(json_pointer_str(&failed, "/status"), Some("failed"));
    assert!(!json_pointer_bool(&failed, "/checks/current_source_tree_valid"));
    assert!(!json_pointer_bool(&failed, "/checks/source_tree_invalid_paths_empty"));
}

#[test]
fn bip340_tcb_inventory_covers_the_build_script_and_files_without_a_source_extension() {
    let temp = tempfile::tempdir().unwrap();
    let riscv = temp.path().join(CORE_ROOT).join("verifier/novaseal_btc_verifier_riscv");
    std::fs::create_dir_all(riscv.join("src")).unwrap();
    std::fs::create_dir_all(riscv.join("target/release")).unwrap();
    std::fs::write(riscv.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(riscv.join("build_reproducible_release.sh"), "#!/usr/bin/env bash\n").unwrap();
    std::fs::write(riscv.join("link.ld"), "SECTIONS {}\n").unwrap();
    std::fs::write(riscv.join("target/release/verifier.elf"), "built").unwrap();
    let repo_commit = ensure_clean_fixture_repo(temp.path());
    let source = source_tree_hash_with_options(temp.path(), BIP340_TCB_SOURCE_HASH_PATHS, SourceTree::EveryFile).unwrap();
    let files = json_array_strings(&source, "/files");
    assert_eq!(files.len(), 3, "build outputs under target/ stay outside the inventory: {files:?}");
    for name in ["main.rs", "build_reproducible_release.sh", "link.ld"] {
        assert!(files.iter().any(|path| path.ends_with(name)), "{name} must be inventoried: {files:?}");
    }
    let inventory = |view: &Value| {
        json!({
            "repo_commit": repo_commit,
            "source_inventory": {
                "source_tree_sha256": json_pointer_str(view, "/sha256"),
                "total_files": json_pointer_i64(view, "/file_count"),
                "files": json_array_strings(view, "/files")
                    .into_iter()
                    .map(|path| json!({ "path": path }))
                    .collect::<Vec<_>>(),
            },
        })
    };

    let complete = validate_bip340_tcb_source_inventory(temp.path(), &inventory(&source)).unwrap();
    assert_eq!(json_pointer_str(&complete, "/status"), Some("passed"));

    // The inventory a source-extension filter records leaves out the script
    // that produces the release ELF and the linker script.
    let sources_only = source_tree_hash_with_options(
        temp.path(),
        BIP340_TCB_SOURCE_HASH_PATHS,
        SourceTree::Sources { include_markdown: true },
    )
    .unwrap();
    assert_eq!(json_array_strings(&sources_only, "/files").len(), 1);
    let incomplete = validate_bip340_tcb_source_inventory(temp.path(), &inventory(&sources_only)).unwrap();
    assert_eq!(json_pointer_str(&incomplete, "/status"), Some("failed"));
    assert!(json_pointer_bool(&incomplete, "/checks/repo_commit_matches_current_head"));
    assert!(!json_pointer_bool(&incomplete, "/checks/source_tree_sha256_matches_current"));
    assert!(!json_pointer_bool(&incomplete, "/checks/source_tree_file_count_matches_current"));
    assert!(!json_pointer_bool(&incomplete, "/checks/source_tree_file_list_matches_current"));
}

#[test]
fn source_patterns_are_only_satisfied_by_code() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join(CORE_ROOT).join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("guarded.cell"),
        "// require sig.pubkey == old_cell.btc_authority_hash.0\n\
         /* require pubkey == old_cell.btc_authority_hash.0\n\
            require old_cell.nonce < U64_MAX */\n\
         let doc = \"require sig.pubkey == cell.btc_authority_hash.0\";\n\
         require ckb::cell_data_u64_le(source::input(0), 130) < U64_MAX;\n",
    )
    .unwrap();
    std::fs::write(
        src.join("unguarded.cell"),
        "let note = \"a quoted \\\" require old_cell.nonce < U64_MAX inside a string\";\naction other() {}\n",
    )
    .unwrap();

    let source = read_cell_sources(&src).unwrap();

    for pattern in [
        "require sig.pubkey == old_cell.btc_authority_hash.0",
        "require pubkey == old_cell.btc_authority_hash.0",
        "require old_cell.nonce < U64_MAX",
        "require sig.pubkey == cell.btc_authority_hash.0",
    ] {
        assert!(!source.contains(pattern), "a comment or a string must not satisfy {pattern}:\n{source}");
    }
    let guards = source.lines().filter(|line| line.contains("require")).collect::<Vec<_>>();
    assert_eq!(guards, ["require ckb::cell_data_u64_le(source::input(0), 130) < U64_MAX;"], "{source}");
    assert!(source.contains("let doc = \"\";") && source.contains("let note = \"\";"), "string contents are removed:\n{source}");
    assert!(source.contains("action other() {}"), "{source}");
    // Code after a block comment keeps its line, and a closing delimiter inside
    // a string literal does not end the comment that is not open.
    assert!(source.lines().nth(4).is_some_and(|line| line.contains("cell_data_u64_le(source::input(0), 130)")), "{source}");
}

#[cfg(unix)]
#[test]
fn a_symlinked_cell_source_is_refused_instead_of_followed() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join(CORE_ROOT).join("src");
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("linked.cell"), "action main() {}\n").unwrap();
    std::fs::write(src.join("real.cell"), "action other() {}\n").unwrap();

    symlink(outside.join("linked.cell"), src.join("linked.cell")).unwrap();
    let err = read_cell_sources(&src).unwrap_err().to_string();
    assert!(err.contains("refusing to read CellScript source") && err.contains("symlink"), "{err}");

    std::fs::remove_file(src.join("linked.cell")).unwrap();
    symlink(src.join("real.cell"), src.join("alias.cell")).unwrap();
    let err = read_cell_sources(&src).unwrap_err().to_string();
    assert!(err.contains("refusing to read CellScript source") && err.contains("symlink"), "{err}");
}

#[test]
fn a_guard_inside_a_nested_block_comment_is_not_code_and_subdirectories_are_read() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join(CORE_ROOT).join("src");
    std::fs::create_dir_all(src.join("nested/deeper")).unwrap();
    // The compiler's lexer nests block comments: the first `*/` closes the
    // inner comment, and the guard stays commented out until the second.
    std::fs::write(
        src.join("outer.cell"),
        "/* /* */ require sig.pubkey == old_cell.btc_authority_hash.0; */\naction main() {}\n/* require ckb::cell_data_u64_le(source::input(0), 130) < U64_MAX; /* x */ still a comment */\n",
    )
    .unwrap();
    std::fs::write(
        src.join("nested/deeper/inner.cell"),
        "action helper() { require ckb::cell_data_u64_le(source::input(0), 130) < U64_MAX; }\n",
    )
    .unwrap();

    let source = read_cell_sources(&src).unwrap();
    assert!(!source.contains("require sig.pubkey == old_cell.btc_authority_hash.0"), "{source}");
    assert!(source.contains("action main() {}"), "code after the outer comment is code:\n{source}");
    assert_eq!(source.lines().filter(|line| line.contains("require")).count(), 1, "{source}");
    assert!(source.contains("cell_data_u64_le(source::input(0), 130)"), "a source in a subdirectory is compiled and read:\n{source}");
}

#[test]
fn the_certified_file_set_is_the_compiled_one() {
    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join(CORE_ROOT);
    std::fs::create_dir_all(package.join("contracts/sub")).unwrap();
    std::fs::create_dir_all(package.join("contracts/nested_pkg/src")).unwrap();
    std::fs::create_dir_all(package.join("contracts/.cell")).unwrap();
    std::fs::create_dir_all(package.join("src")).unwrap();
    std::fs::write(package.join("Cell.toml"), "[package]\nsource_roots = [\"contracts\"]\nentry = \"root.cell\"\n").unwrap();
    std::fs::write(package.join("contracts/nested_pkg/Cell.toml"), "[package]\n").unwrap();
    std::fs::write(package.join("root.cell"), "action entry() { require ckb::cell_data_u64_le(source::input(0), 130) < U64_MAX; }\n")
        .unwrap();
    std::fs::write(
        package.join("contracts/sub/inner.cell"),
        "fn helper() -> u64 { return ckb::cell_data_u64_le(source::input(0), 130); }\n",
    )
    .unwrap();
    // Not compiled: outside the source roots, or in build state or a nested package.
    std::fs::write(package.join("src/unused.cell"), "require sig.pubkey == old_cell.btc_authority_hash.0;\n").unwrap();
    std::fs::write(package.join("contracts/.cell/state.cell"), "require pubkey == old_cell.btc_authority_hash.0;\n").unwrap();
    std::fs::write(package.join("contracts/nested_pkg/src/other.cell"), "require old_cell.nonce < U64_MAX;\n").unwrap();

    let source = read_package_sources(&package).unwrap();
    assert!(source.contains("action entry()") && source.contains("fn helper()"), "the entry and the source roots are read:\n{source}");
    assert_eq!(source.lines().filter(|line| line.contains("require")).count(), 1, "{source}");

    // A selection that does not exist, or leaves the package, is an error.
    for selection in ["source_roots = [\"missing\"]", "source_roots = [\"../sibling\"]", "entry = \"../outside.cell\""] {
        std::fs::write(package.join("Cell.toml"), format!("[package]\n{selection}\n")).unwrap();
        assert!(read_package_sources(&package).is_err(), "{selection} was accepted");
    }
}

#[cfg(unix)]
#[test]
fn a_symlinked_source_root_or_directory_is_refused_instead_of_read_as_empty() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join(CORE_ROOT);
    std::fs::create_dir_all(&package).unwrap();
    let elsewhere = temp.path().join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("inner")).unwrap();
    std::fs::write(elsewhere.join("inner/hidden.cell"), "require sig.pubkey == old_cell.btc_authority_hash.0;\n").unwrap();

    // A symlinked `src` passes an `is_dir()` test and used to read as no source at all.
    symlink(&elsewhere, package.join("src")).unwrap();
    assert!(package.join("src").is_dir());
    let err = read_package_sources(&package).unwrap_err().to_string();
    assert!(err.contains("refusing to read CellScript source") && err.contains("symlink"), "{err}");

    std::fs::remove_file(package.join("src")).unwrap();
    std::fs::create_dir_all(package.join("src")).unwrap();
    symlink(elsewhere.join("inner"), package.join("src/linked")).unwrap();
    std::fs::write(package.join("src/real.cell"), "action real() {}\n").unwrap();
    let err = read_package_sources(&package).unwrap_err().to_string();
    assert!(err.contains("linked") && err.contains("symlink"), "{err}");

    // Without the link the same package reads, and a missing `src` is no source.
    std::fs::remove_file(package.join("src/linked")).unwrap();
    assert!(read_package_sources(&package).unwrap().contains("action real()"));
    std::fs::remove_dir_all(package.join("src")).unwrap();
    assert_eq!(read_package_sources(&package).unwrap(), "");
}
