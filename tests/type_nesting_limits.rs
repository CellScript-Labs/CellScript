//! The named-type nesting limits bound the recursive type walks of every
//! phase. A chain that is too deep, a record with too many reference paths or
//! too many deep chains is rejected once, before the first walk runs.
mod common;

use std::time::Instant;

use cellscript::{CellScriptEdition, CompileOptions, CompilerDiagnostics, ExecutableSurfacePolicy, InMemorySource};

const DEPTH_LIMIT: usize = 64;
const PATH_LIMIT: u64 = 8_192;
const STEP_LIMIT: u64 = 25_000;

fn chain(count: usize, depth: usize) -> String {
    let mut source = String::from("module chains;\n\n");
    for chain in 0..count {
        source.push_str(&format!("pub struct C{chain}_0 {{ v: u64 }}\n"));
        for level in 1..depth {
            source.push_str(&format!("pub struct C{chain}_{level} {{ v: C{chain}_{} }}\n", level - 1));
        }
    }
    source.push_str(&format!("pub fn top(value: C{}_{}) -> u64 {{\n    return 0;\n}}\n", count - 1, depth - 1));
    source
}

fn diamond(layers: usize) -> String {
    let mut source = String::from("module diamond;\n\n");
    add_diamond(&mut source, "N", layers);
    source
}

fn add_diamond(source: &mut String, prefix: &str, layers: usize) {
    for member in 0..2 {
        source.push_str(&format!("pub struct {prefix}0_{member} {{ v: u64 }}\n"));
    }
    for layer in 1..layers {
        let child = layer - 1;
        for member in 0..2 {
            source.push_str(&format!("pub struct {prefix}{layer}_{member} {{ left: {prefix}{child}_0, right: {prefix}{child}_1 }}\n"));
        }
    }
}

fn diagnostics(source: &str) -> Vec<String> {
    let report = cellscript::compile_metadata_with_diagnostics(source, CellScriptEdition::Edition2027, None);
    assert!(report.metadata.is_none(), "a rejected module has no metadata");
    report.diagnostics.iter().map(|error| error.message.clone()).collect()
}

fn compiles(source: &str) -> bool {
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        cellscript::compile_with_executable_surface_policy(
            source,
            CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .expect("the module stays within every limit");
    }
    true
}

fn rejected_by_compile(source: &str, needle: &str) {
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let error = cellscript::compile_with_executable_surface_policy(
            source,
            CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .expect_err("a module beyond a limit is rejected");
        assert!(error.message.contains(needle), "unexpected error: {error}");
    }
}

#[test]
fn a_chain_at_the_limit_compiles_and_one_more_level_is_rejected() {
    assert!(compiles(&chain(1, DEPTH_LIMIT)));

    let messages = diagnostics(&chain(1, DEPTH_LIMIT + 1));
    assert_eq!(messages.len(), 1, "one clear diagnostic: {messages:?}");
    assert!(messages[0].contains(&format!("type nesting exceeds the compiler limit of {DEPTH_LIMIT}")), "{messages:?}");
    assert!(messages[0].contains("declare fewer levels of nested record types"), "{messages:?}");
    rejected_by_compile(&chain(1, DEPTH_LIMIT + 1), "type nesting exceeds the compiler limit");
}

#[test]
fn an_endless_chain_is_rejected_without_a_walk() {
    // Before the audit, two thousand levels aborted the compiler process and
    // one thousand took well over a minute.
    let started = Instant::now();
    let messages = diagnostics(&chain(1, 20_000));
    eprintln!("deep-chain rejection ms={:.3}", started.elapsed().as_secs_f64() * 1000.0);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("type nesting exceeds the compiler limit"), "{messages:?}");
    assert!(messages[0].contains("'C0_19999' reaches 20000"), "{messages:?}");
    assert!(messages[0].contains("'C0_19999' -> 'C0_19998' -> 'C0_19997' -> 'C0_19996'"), "{messages:?}");
    assert!(started.elapsed().as_secs() < 60, "the audit is linear in the number of declared types");
}

#[test]
fn a_chain_of_rings_is_measured_by_its_distinct_types() {
    let mut source = String::from("module ring;\n\n");
    let ring = 4096;
    for level in 0..ring {
        source.push_str(&format!("pub struct R{level} {{ v: R{} }}\n", (level + 1) % ring));
    }
    let messages = diagnostics(&source);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("type nesting exceeds the compiler limit"), "{messages:?}");
    assert!(messages[0].contains("reaches 4096"), "{messages:?}");
}

#[test]
fn a_small_recursive_record_keeps_its_ordinary_diagnostic() {
    let source = "module cycle;\n\npub struct A { b: B }\npub struct B { a: A }\n\npub fn top(value: A) -> u64 {\n    return 0;\n}\n";
    let report = cellscript::compile_metadata_with_diagnostics(source, CellScriptEdition::Edition2027, None);
    for error in &report.diagnostics {
        assert!(!error.message.contains("type nesting exceeds"), "a two-record cycle is far below the limit: {error}");
    }
    let error = cellscript::compile_with_executable_surface_policy(
        source,
        CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
    .expect_err("a by-value cycle stays rejected");
    assert!(error.message.contains("cyclic value-ability dependency graph"), "{error}");
}

#[test]
fn dense_sharing_is_rejected_by_the_path_limit() {
    // Fourteen layers of two-way sharing make 16383 downward paths.
    let messages = diagnostics(&diamond(14));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains(&format!("type references exceed the compiler limit of {PATH_LIMIT} nested paths")), "{messages:?}");
    assert!(messages[0].contains("let fewer records share the same nested records by value"), "{messages:?}");
    assert!(compiles(&diamond(10)), "1023 paths stay within the limit");
}

#[test]
fn many_deep_chains_are_rejected_by_the_step_limit() {
    // One walk of every record of a 64-level chain takes 2080 steps; thirteen
    // chains take 27040.
    let messages = diagnostics(&chain(13, DEPTH_LIMIT));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains(&format!("type references exceed the compiler limit of {STEP_LIMIT} nested record steps")),
        "{messages:?}"
    );
    assert!(messages[0].contains("27040"), "{messages:?}");
    assert!(compiles(&chain(4, DEPTH_LIMIT)), "four chains take 8320 steps");
}

#[test]
fn independent_modules_do_not_share_the_declaration_step_limit() {
    let input = |path: &str, source: &str| InMemorySource { path: path.into(), source: source.into(), role: None };
    let mut sources = [
        input("main.cell", "module app; use left::L0_0; use right::R0_0; pub action main() { require true; }"),
        input("left.cell", "module left;\n"),
        input("right.cell", "module right;\n"),
    ];
    // Each module declares 16,356 steps. Neither owns the other's roots.
    add_diamond(&mut sources[1].source, "L", 12);
    add_diamond(&mut sources[2].source, "R", 12);
    let check = |sources: &[InMemorySource]| {
        cellscript::compile_sources_metadata_with_diagnostics(sources, "main.cell", CellScriptEdition::Edition2027, None)
    };
    let report = check(&sources);
    assert!(report.metadata.is_some(), "{:?}", report.diagnostics);

    // A local walk still includes its imported descendants. Seven local
    // records with 4,095 imported steps apiece cost 7 * 4,096 in app alone.
    sources[0].source = "module app; use left::L11_0; pub action main() { require true; }\n".into();
    for i in 0..7 {
        sources[0].source.push_str(&format!("pub struct Local{i} {{ value: L11_0, }}\n"));
    }
    let report = check(&sources);
    assert!(report.metadata.is_none());
    assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
    let error = &report.diagnostics[0];
    assert!(error.message.contains("28672"), "{error:?}");
    assert!(error.file.as_ref().is_some_and(|path| path.ends_with("main.cell")), "{error:?}");
}

#[test]
fn a_chain_through_another_module_is_measured_once() {
    let half = DEPTH_LIMIT / 2;
    let mut lower = String::from("module nest_lower;\n\n");
    for level in 0..half {
        let field = if level == 0 { "u64".to_string() } else { format!("L{}", level - 1) };
        lower.push_str(&format!("pub struct L{level} {{ v: {field} }}\n"));
    }
    let mut main = format!("module nest_probe;\n\nuse nest_lower::L{};\n\n", half - 1);
    for level in 0..half {
        let field = if level == 0 { format!("L{}", half - 1) } else { format!("U{}", level - 1) };
        main.push_str(&format!("pub struct U{level} {{ v: {field} }}\n"));
    }
    main.push_str(&format!("pub fn top(value: U{}) -> u64 {{\n    return 0;\n}}\n", half - 1));

    let check = |entry: &str| {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cell.toml"),
            "[package]\ncellscript_version = \">=0.40.0-alpha.1\"\nedition = \"2027\"\nname = \"nest_probe\"\nversion = \"0.1.0\"\n\n[build]\ntarget = \"riscv64-elf\"\ntarget_profile = \"ckb\"\n",
        )
        .unwrap();
        std::fs::write(root.join("src/nest_lower.cell"), &lower).unwrap();
        std::fs::write(root.join("src/main.cell"), entry).unwrap();
        let cellc = |args: &[&str]| {
            let mut command = common::cellc_command();
            command.current_dir(root).args(args);
            let output = command.output().unwrap();
            (output.status.success(), String::from_utf8_lossy(&output.stderr).into_owned())
        };
        let (locked, stderr) = cellc(&["lock"]);
        assert!(locked, "cellc lock failed: {stderr}");
        cellc(&["check", "--locked"])
    };

    // Thirty-two local levels and thirty-two imported ones form one chain of 64.
    let (within, stderr) = check(&main);
    assert!(within, "cellc check rejected a chain at the limit: {stderr}");

    let over = format!("{main}\npub struct Over {{ v: U{} }}\n", half - 1);
    let (within, stderr) = check(&over);
    assert!(!within, "a chain of 65 across two modules is accepted");
    assert!(stderr.contains("type nesting exceeds the compiler limit of 64"), "{stderr}");
}
