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
    let mut command = Command::new(env!("CARGO_BIN_EXE_cellscript-mcp"));
    command.env("CELLSCRIPT_CELLC", env!("CARGO_BIN_EXE_cellc"));
    for (key, value) in environment {
        command.env(key, value);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn cellscript-mcp");
    {
        let stdin = child.stdin.as_mut().expect("mcp stdin");
        for message in messages {
            writeln!(stdin, "{}", serde_json::to_string(&message).unwrap()).unwrap();
        }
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
