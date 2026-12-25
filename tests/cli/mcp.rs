// CLI mcp behavior; included in the original cli integration target.

#[test]
fn cellscript_mcp_lists_read_only_tools() {
    let responses = run_mcp_messages(vec![
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "clientInfo": { "name": "cellscript-test", "version": "0" },
                "capabilities": {}
            }
        }),
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "cellscript_command_tree",
                "arguments": {}
            }
        }),
    ]);

    assert_eq!(responses.len(), 3, "unexpected MCP responses: {responses:?}");
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "cellscript-mcp");
    let tools = responses[1]["result"]["tools"].as_array().expect("tools array");
    let names = tools.iter().filter_map(|tool| tool["name"].as_str()).collect::<Vec<_>>();
    assert!(names.contains(&"cellscript_check"), "missing check tool: {names:?}");
    assert!(names.contains(&"cellscript_protocol_graph"), "missing graph tool: {names:?}");
    assert!(names.contains(&"cellscript_evidence_levels"), "missing evidence tool: {names:?}");
    assert!(!names.iter().any(|name| name.contains("sign") || name.contains("submit") || name.contains("publish")), "{names:?}");

    let command_tree = &responses[2]["result"]["structuredContent"];
    assert_eq!(command_tree["source"], "cellscript::cli::commands::CliParser::command");
    let commands = command_tree["commands"].as_array().expect("commands array");
    assert!(commands.iter().any(|command| command["name"] == "explain"), "missing explain group: {command_tree}");
    assert!(commands.iter().any(|command| command["name"] == "tx"), "missing tx group: {command_tree}");
    assert!(commands.iter().any(|command| command["name"] == "deploy"), "missing deploy group: {command_tree}");
    assert!(command_tree["legacy_aliases"]
        .as_array()
        .is_some_and(|aliases| aliases.iter().any(|alias| alias["legacy"] == "validate-tx" && alias["canonical"] == "tx validate")));
}

#[test]
fn cellscript_mcp_reads_the_diagnostics_topic() {
    let responses = run_mcp_messages(vec![serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "cellscript_docs_topic",
            "arguments": { "topic": "diagnostics" }
        }
    })]);

    let result = &responses[0]["result"];
    assert_eq!(result["isError"], false, "unexpected MCP result: {result}");
    let documents = result["structuredContent"]["documents"].as_array().expect("diagnostics documents");
    assert!(documents.iter().any(|document| {
        document["path"].as_str().is_some_and(|path| path.ends_with("Tutorial-13-Agentic-Loops-and-cellscript-mcp.md"))
    }));
}

#[test]
fn cellscript_mcp_reads_the_022_language_and_fiber_topics() {
    for (topic, expected_path) in [
        ("language-0.22", "docs/releases/CELLSCRIPT_0_22_RELEASE_NOTES.md"),
        ("fiber-interop", "examples/fiber/README.md"),
        ("release-0.22", "docs/releases/CELLSCRIPT_0_22_RELEASE_NOTES.md"),
    ] {
        let responses = run_mcp_messages(vec![serde_json::json!({
            "jsonrpc": "2.0",
            "id": topic,
            "method": "tools/call",
            "params": {
                "name": "cellscript_docs_topic",
                "arguments": { "topic": topic }
            }
        })]);
        let result = &responses[0]["result"];
        let documents = result["structuredContent"]["documents"].as_array().expect("0.22 topic documents");
        assert!(
            documents.iter().any(|document| document["path"] == expected_path),
            "missing {expected_path} from {topic}: {documents:?}"
        );
    }
}

#[test]
fn cellscript_mcp_check_tool_preserves_structured_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        r#"
[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "mcp-demo"
version = "0.1.0"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/main.cell"),
        r#"
module demo::main;

pub resource Token has store {
    amount: u64,
}

pub action mint(witness amount: u64) -> Token {

        create Token { amount: amount, }
}
"#,
    )
    .unwrap();

    let responses = run_mcp_messages(vec![
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        }),
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "cellscript_check",
                "arguments": {
                    "cwd": root.display().to_string(),
                    "target_profile": "ckb"
                }
            }
        }),
    ]);

    let result = &responses[1]["result"];
    assert_eq!(result["isError"], false, "unexpected MCP result: {result}");
    let structured = &result["structuredContent"];
    assert_eq!(structured["status"], "ok", "unexpected tool status: {structured}");
    assert_eq!(structured["evidence_level"], "compile-only");
    assert_eq!(structured["writes"], false);
    assert!(structured["stderr"].as_str().is_some(), "stderr boundary missing: {structured}");
    let stdout = structured["stdout"].as_str().expect("stdout");
    let check_json: serde_json::Value = serde_json::from_str(stdout).unwrap();
    assert_eq!(check_json["status"], "ok", "unexpected check JSON: {check_json}");
}

/// Runs the server with extra environment variables on top of the test `cellc`.
fn run_mcp_messages_with(environment: &[(&str, &str)], messages: Vec<serde_json::Value>) -> Vec<serde_json::Value> {
    let input = messages.iter().map(|message| format!("{}\n", serde_json::to_string(message).unwrap())).collect::<String>();
    run_mcp_input_with(environment, None, &input)
}

/// Runs the server from `directory` (its own by default) on raw request lines.
fn run_mcp_input_with(environment: &[(&str, &str)], directory: Option<&std::path::Path>, input: &str) -> Vec<serde_json::Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cellscript-mcp"));
    command.env("CELLSCRIPT_CELLC", env!("CARGO_BIN_EXE_cellc"));
    for (key, value) in environment {
        command.env(key, value);
    }
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("spawn cellscript-mcp");
    {
        let stdin = child.stdin.as_mut().expect("mcp stdin");
        stdin.write_all(input.as_bytes()).unwrap();
    }
    drop(child.stdin.take());
    let mut stdout = String::new();
    child.stdout.as_mut().expect("mcp stdout").read_to_string(&mut stdout).unwrap();
    let output = child.wait_with_output().expect("wait for cellscript-mcp");
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    stdout.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn mcp_tool_request(tool: &str, cwd: &std::path::Path, input: Option<&str>) -> serde_json::Value {
    let mut arguments = serde_json::json!({ "cwd": cwd.display().to_string() });
    if let Some(input) = input {
        arguments["input"] = serde_json::json!(input);
    }
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments }
    })
}

fn mcp_check_request(cwd: &std::path::Path, input: Option<&str>) -> serde_json::Value {
    mcp_tool_request("cellscript_check", cwd, input)
}

#[cfg(unix)]
fn cellc_shim(directory: &std::path::Path, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let shim = directory.join("cellc-shim.sh");
    std::fs::write(&shim, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    shim
}

#[cfg(unix)]
#[test]
fn cellscript_mcp_stops_a_stalled_analysis_at_its_budget() {
    let dir = tempfile::tempdir().unwrap();
    let shim = cellc_shim(dir.path(), "sleep 30");
    let started = std::time::Instant::now();
    let responses = run_mcp_messages_with(
        &[("CELLSCRIPT_CELLC", shim.to_str().unwrap()), ("CELLSCRIPT_MCP_ANALYSIS_BUDGET_MS", "200")],
        vec![mcp_check_request(dir.path(), None)],
    );

    assert!(started.elapsed() < Duration::from_secs(20), "the stalled child was waited out");
    let result = &responses[0]["result"];
    let structured = &result["structuredContent"];
    assert_eq!(result["isError"], false, "unexpected MCP result: {result}");
    assert_eq!(structured["timed_out"], true, "unexpected tool status: {structured}");
    assert_eq!(structured["status"], "failed");
    assert!(structured["exit_code"].is_null());
    assert!(structured["stderr"].as_str().unwrap().contains("analysis budget"), "{structured}");
}

#[cfg(unix)]
#[test]
fn cellscript_mcp_cuts_oversized_analysis_output() {
    let dir = tempfile::tempdir().unwrap();
    let shim = cellc_shim(dir.path(), "head -c 6000000 /dev/zero | tr '\\0' 'x'");
    let responses = run_mcp_messages_with(
        &[("CELLSCRIPT_CELLC", shim.to_str().unwrap())],
        vec![mcp_check_request(dir.path(), None)],
    );

    let structured = &responses[0]["result"]["structuredContent"];
    assert_eq!(structured["output_truncated"], true, "unexpected tool status: {structured}");
    assert_eq!(structured["stdout"].as_str().unwrap().len(), 4 * 1024 * 1024);
    assert_eq!(structured["status"], "ok");
}

fn mcp_demo_package(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        "[package]\ncellscript_version = \">=0.40.0-alpha.1\"\nedition = \"2027\"\nname = \"mcp-demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/main.cell"),
        "\nmodule demo::main;\n\npub resource Token has store {\n    amount: u64,\n}\n\npub action mint(witness amount: u64) -> Token {\n\n        create Token { amount: amount, }\n}\n",
    )
    .unwrap();
}

#[test]
fn cellscript_mcp_confines_cwd_and_input_to_an_optional_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    let outside = dir.path().join("outside");
    mcp_demo_package(&root);
    mcp_demo_package(&outside);
    let root_text = root.display().to_string();
    let environment = [("CELLSCRIPT_MCP_ROOT", root_text.as_str())];
    let error_text = |response: &serde_json::Value| response["result"]["content"][0]["text"].as_str().unwrap_or_default().to_owned();

    // The operator's root confines both the working directory and the input.
    let escaped_cwd = run_mcp_messages_with(&environment, vec![mcp_check_request(&outside, None)]);
    assert_eq!(escaped_cwd[0]["result"]["isError"], true, "unexpected MCP result: {escaped_cwd:?}");
    assert!(error_text(&escaped_cwd[0]).contains("outside the MCP root"), "{}", error_text(&escaped_cwd[0]));

    let escaped_input = run_mcp_messages_with(&environment, vec![mcp_tool_request("cellscript_metadata", &root, Some("../outside"))]);
    assert_eq!(escaped_input[0]["result"]["isError"], true, "unexpected MCP result: {escaped_input:?}");
    assert!(error_text(&escaped_input[0]).contains("outside the MCP root"), "{}", error_text(&escaped_input[0]));

    let inside = run_mcp_messages_with(&environment, vec![mcp_check_request(&root, None)]);
    assert_eq!(inside[0]["result"]["isError"], false, "unexpected MCP result: {inside:?}");
    assert_eq!(inside[0]["result"]["structuredContent"]["status"], "ok");

    // Without the root the server keeps reaching whatever its own user can.
    let unrestricted = run_mcp_messages_with(&[], vec![mcp_check_request(&outside, None)]);
    assert_eq!(unrestricted[0]["result"]["structuredContent"]["status"], "ok", "unexpected MCP result: {unrestricted:?}");
}

/// A package `name` whose only source is one action.
fn mcp_named_package(root: &std::path::Path, name: &str) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cell.toml"),
        format!(
            r#"[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "{name}"
version = "0.1.0"
"#
        ),
    )
    .unwrap();
    std::fs::write(
        root.join("src/main.cell"),
        format!(
            r#"module {name}::main;

pub action ping() -> u64 {{
    1
}}
"#
        ),
    )
    .unwrap();
}

/// The manifest of a package `name` whose one dependency is the package
/// `alias` at `path`, relative to the package.
fn package_with_dependency(name: &str, alias: &str, path: &str) -> String {
    format!(
        r#"[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "{name}"
version = "0.1.0"

[dependencies.{alias}]
path = "{path}"
"#
    )
}

/// The manifest of a package `name` that depends on the package `helper`.
fn package_with_path_dependency(name: &str, path: &str) -> String {
    package_with_dependency(name, "helper", path)
}

/// One `tools/call` request line for `tool`.
fn mcp_call(tool: &str, arguments: serde_json::Value) -> String {
    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments }
    });
    format!("{}\n", serde_json::to_string(&request).unwrap())
}

/// Locks the dependencies of the package at `root`, confined to
/// `source_root` when one is given.
fn mcp_lock(root: &std::path::Path, source_root: Option<&std::path::Path>) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cellc"));
    command.arg("lock").current_dir(root).env("CELLSCRIPT_OFFLINE", "1");
    if let Some(source_root) = source_root {
        command.env("CELLSCRIPT_SOURCE_ROOT", source_root);
    }
    let output = command.output().expect("run cellc lock");
    assert!(
        output.status.success(),
        "cellc lock: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn mcp_tool_text(response: &serde_json::Value) -> String {
    response["result"]["content"][0]["text"].as_str().unwrap_or_default().to_owned()
}

/// [MED-22] Under `CELLSCRIPT_MCP_ROOT` the root is the whole file system
/// the server reaches: the default working directory, the project
/// documents, and every package the child compiler reads.
#[test]
fn cellscript_mcp_confines_the_default_directory_documents_and_dependencies_to_the_root() {
    use std::path::Path;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    let outside = dir.path().join("outside");
    mcp_demo_package(&root);
    mcp_demo_package(&outside);
    // The package outside the root does not compile: an analysis run there says so.
    std::fs::write(
        outside.join("src/main.cell"),
        r#"module demo::main;

pub action mint() -> u64 {
    1 +
}
"#,
    )
    .unwrap();
    // The gate policy and one topic document exist in both places.
    let policy = "docs/CELLSCRIPT_GATE_POLICY.md";
    let release = "docs/releases/CELLSCRIPT_0_21_RELEASE_NOTES.md";
    for (base, marker) in [(&root, "ROOT-POLICY-MARKER"), (&outside, "OUTSIDE-POLICY-MARKER")] {
        std::fs::create_dir_all(base.join("docs/releases")).unwrap();
        std::fs::write(base.join(policy), marker).unwrap();
        std::fs::write(base.join(release), marker).unwrap();
    }
    let root_text = root.display().to_string();
    let environment = [("CELLSCRIPT_MCP_ROOT", root_text.as_str())];

    // Started outside the root, the server analyses the root by default: not
    // the package in its own working directory, which does not compile.
    let check = mcp_call("cellscript_check", serde_json::json!({}));
    let responses = run_mcp_input_with(&environment, Some(&outside), &check);
    assert_eq!(responses[0]["result"]["structuredContent"]["status"], "ok", "unexpected MCP result: {responses:?}");
    let responses = run_mcp_input_with(&[], Some(&outside), &check);
    assert_eq!(
        responses[0]["result"]["structuredContent"]["status"], "failed",
        "an unconfined server analyses its own working directory"
    );

    // A working directory outside the root is refused, however it is stated;
    // one inside it is read relative to the root.
    let outside_text = outside.display().to_string();
    for cwd in [outside_text.as_str(), "../outside"] {
        let request = mcp_call("cellscript_check", serde_json::json!({ "cwd": cwd }));
        let responses = run_mcp_input_with(&environment, Some(&root), &request);
        assert_eq!(responses[0]["result"]["isError"], true, "cwd '{cwd}': {responses:?}");
        assert!(mcp_tool_text(&responses[0]).contains("outside the MCP root"), "cwd '{cwd}'");
    }
    let request = mcp_call("cellscript_check", serde_json::json!({ "cwd": "." }));
    let responses = run_mcp_input_with(&environment, Some(&outside), &request);
    assert_eq!(responses[0]["result"]["structuredContent"]["status"], "ok", "{}", mcp_tool_text(&responses[0]));

    // The documents come from the root, never from the server's working directory.
    let request = mcp_call("cellscript_gate_policy", serde_json::json!({}));
    let responses = run_mcp_input_with(&environment, Some(&outside), &request);
    let policy_text = responses[0]["result"]["structuredContent"]["content"].as_str().expect("policy");
    assert!(policy_text.contains("ROOT-POLICY-MARKER") && !policy_text.contains("OUTSIDE-POLICY-MARKER"), "{policy_text}");

    let topic = mcp_call("cellscript_docs_topic", serde_json::json!({ "topic": "release-0.21" }));
    let responses = run_mcp_input_with(&environment, Some(&outside), &topic);
    let documents = responses[0]["result"]["structuredContent"]["documents"].as_array().expect("documents");
    let stated = Path::new(documents[0]["path"].as_str().expect("a stated path")).to_path_buf();
    assert_eq!(stated.canonicalize().unwrap(), root.join(release).canonicalize().unwrap());
    assert!(documents[0]["content"].as_str().unwrap().contains("ROOT-POLICY-MARKER"));

    let responses = run_mcp_input_with(&[], Some(&outside), &topic);
    let documents = responses[0]["result"]["structuredContent"]["documents"].as_array().expect("documents");
    assert_eq!(documents[0]["path"], release);
    assert!(documents[0]["content"].as_str().unwrap().contains("OUTSIDE-POLICY-MARKER"));

    // A document that is a link out of the root is not read through it.
    std::fs::remove_file(root.join(release)).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join(release), root.join(release)).unwrap();
    let responses = run_mcp_input_with(&environment, Some(&outside), &topic);
    assert_eq!(responses[0]["result"]["isError"], true, "a link out of the root is followed: {responses:?}");
    assert!(mcp_tool_text(&responses[0]).contains("outside the MCP root"), "{}", mcp_tool_text(&responses[0]));

    // A locked path dependency outside the root is refused by the child
    // compiler; unconfined, the same dependency resolves.
    mcp_named_package(&dir.path().join("helper"), "helper");
    mcp_named_package(&root.join("lib"), "helper");
    std::fs::write(root.join("Cell.toml"), package_with_path_dependency("mcp-demo", "../helper")).unwrap();
    mcp_lock(&root, None);
    let responses = run_mcp_messages_with(&environment, vec![mcp_check_request(&root, None)]);
    assert_eq!(
        responses[0]["result"]["structuredContent"]["status"], "failed",
        "a dependency outside the root resolved: {responses:?}"
    );
    assert!(mcp_tool_text(&responses[0]).contains("outside the source root"), "{}", mcp_tool_text(&responses[0]));
    let responses = run_mcp_messages_with(&[], vec![mcp_check_request(&root, None)]);
    assert_eq!(responses[0]["result"]["structuredContent"]["status"], "ok", "unconfined: {}", mcp_tool_text(&responses[0]));

    // Inside the root it resolves, and locks under the root.
    std::fs::write(root.join("Cell.toml"), package_with_path_dependency("mcp-demo", "lib")).unwrap();
    mcp_lock(&root, Some(&root));
    let responses = run_mcp_messages_with(&environment, vec![mcp_check_request(&root, None)]);
    assert_eq!(
        responses[0]["result"]["structuredContent"]["status"],
        "ok",
        "a dependency inside the root: {}",
        mcp_tool_text(&responses[0])
    );

    // A package root above the root is not consulted. Under the root the
    // source is a package of its own, or it is no package at all.
    std::fs::remove_file(root.join("Cell.toml")).unwrap();
    std::fs::remove_file(root.join("Cell.lock")).unwrap();
    std::fs::create_dir_all(root.join("loose")).unwrap();
    std::fs::write(
        root.join("loose/main.cell"),
        r#"module demo::main;

pub action mint() -> u64 {
    1 +
}
"#,
    )
    .unwrap();
    let loose = || mcp_tool_request("cellscript_metadata", &root, Some("loose/main.cell"));
    let responses = run_mcp_messages_with(&environment, vec![loose()]);
    assert_eq!(responses[0]["result"]["structuredContent"]["status"], "failed", "a loose source that does not compile");
    std::fs::write(dir.path().join("Cell.toml"), package_with_path_dependency("outer", "helper")).unwrap();
    let responses = run_mcp_messages_with(&environment, vec![loose()]);
    let text = mcp_tool_text(&responses[0]);
    assert!(text.contains("package root") && text.contains("outside the source root"), "{text}");
}

/// [MED-22] `cellc` itself honours the source root a host names: an input, a
/// path dependency or a local repository outside it is refused, a
/// transitive dependency included.
#[test]
fn cellc_refuses_packages_outside_its_source_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    let outside = dir.path().join("outside");
    mcp_named_package(&root, "demo");
    mcp_named_package(&outside, "helper");
    mcp_named_package(&root.join("lib"), "lib");
    // `lib` (inside) depends on the package `outside`; `demo` depends on `lib`.
    std::fs::write(root.join("lib/Cell.toml"), package_with_path_dependency("lib", "../../outside")).unwrap();
    std::fs::write(root.join("Cell.toml"), package_with_dependency("demo", "lib", "lib")).unwrap();

    // Locking resolves the whole graph, transitive dependencies included.
    let lock = |source_root: Option<&std::path::Path>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cellc"));
        command.arg("lock").current_dir(&root).env("CELLSCRIPT_OFFLINE", "1");
        if let Some(source_root) = source_root {
            command.env("CELLSCRIPT_SOURCE_ROOT", source_root);
        }
        let output = command.output().expect("run cellc lock");
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        (output.status.success(), text)
    };

    let (succeeded, report) = lock(Some(&root));
    assert!(!succeeded && report.contains("outside the source root"), "a transitive dependency outside the root resolved: {report}");

    // A dependency reached through a link out of the root is the same escape.
    std::fs::write(root.join("lib/Cell.toml"), package_with_path_dependency("lib", "linked")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("lib/linked")).unwrap();
        let (succeeded, report) = lock(Some(&root));
        assert!(!succeeded && report.contains("outside the source root"), "{report}");
        std::fs::remove_file(root.join("lib/linked")).unwrap();
    }

    // A repository on this machine is a path by another name.
    std::fs::write(
        root.join("lib/Cell.toml"),
        r#"[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "lib"
version = "0.1.0"

[dependencies.helper]
git = "file:///srv/repos/helper"
"#,
    )
    .unwrap();
    let (succeeded, report) = lock(Some(&root));
    assert!(!succeeded && report.contains("repository on this machine"), "{report}");

    // An input outside the root is not read, whatever package it belongs to.
    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["metadata"])
        .current_dir(&root)
        .env("CELLSCRIPT_SOURCE_ROOT", &root)
        .arg(outside.join("src/main.cell"))
        .output()
        .expect("run cellc");
    let report = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(!output.status.success() && report.contains("input") && report.contains("outside the source root"), "{report}");

    // Unconfined, the same graph locks and checks.
    std::fs::write(root.join("lib/Cell.toml"), package_with_path_dependency("lib", "../../outside")).unwrap();
    let (succeeded, report) = lock(None);
    assert!(succeeded, "unconfined the graph locks: {report}");
    let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["check", "--json"])
        .current_dir(&root)
        .env("CELLSCRIPT_OFFLINE", "1")
        .output()
        .expect("run cellc");
    let report = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success() || report.contains(r#""status": "ok""#), "unconfined the graph checks: {report}");

    // A workspace inside the root is found from wherever the compiler stands
    // in it, the workspace's own directory included.
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("Cell.toml"), "[workspace]\nmembers = [\"app\"]\n").unwrap();
    mcp_named_package(&workspace.join("app"), "app");
    for (directory, args) in [(&workspace, vec!["check", "--workspace", "--json"]), (&workspace.join("app"), vec!["check", "--json"])]
    {
        let output = Command::new(env!("CARGO_BIN_EXE_cellc"))
            .args(args)
            .current_dir(directory)
            .env("CELLSCRIPT_OFFLINE", "1")
            .env("CELLSCRIPT_SOURCE_ROOT", &root)
            .output()
            .expect("run cellc");
        let report = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "workspace check in '{}': {report}", directory.display());
    }
}

/// [MED-22] A request line is read under a cap: one past it is refused as a
/// parse error, and the request after it is served.
#[test]
fn cellscript_mcp_refuses_an_oversized_request_line_and_reads_on() {
    let ping = serde_json::json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" });
    let input = format!("{}\n{}\n", " ".repeat(1024 * 1024 + 16), ping);
    let responses = run_mcp_input_with(&[], None, &input);

    assert_eq!(responses.len(), 2, "{responses:?}");
    assert_eq!(responses[0]["error"]["code"], -32700);
    assert!(responses[0]["error"]["message"].as_str().unwrap().contains("byte limit"), "{responses:?}");
    assert_eq!(responses[1]["id"], 7);
    assert_eq!(responses[1]["result"], serde_json::json!({}));
}
