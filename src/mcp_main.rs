use serde_json::{json, Value};
use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MCP_PROTOCOL_VERSION: &str = "2025-11-25";
const MAX_DOC_BYTES_PER_FILE: usize = 12_000;
const MCP_ROOT_VARIABLE: &str = "CELLSCRIPT_MCP_ROOT";
/// One request line is read under this cap before anything is parsed: a
/// client cannot make the server hold a line of any size.
const MAX_REQUEST_LINE_BYTES: usize = 1024 * 1024;

fn main() {
    if let Err(error) = run_stdio_server() {
        eprintln!("cellscript-mcp error: {error}");
        std::process::exit(1);
    }
}

fn run_stdio_server() -> anyhow::Result<()> {
    let stdin = io::stdin();
    let mut stdin = stdin.lock();
    let mut stdout = io::stdout();
    loop {
        let line = match read_request_line(&mut stdin)? {
            RequestLine::End => break,
            RequestLine::Oversized => {
                // The rest of that line is behind us: the next request is
                // read from its first byte.
                let response = json_rpc_error(
                    Value::Null,
                    -32700,
                    format!("parse error: a request line exceeds the {MAX_REQUEST_LINE_BYTES} byte limit"),
                );
                writeln!(stdout, "{}", serde_json::to_string(&response)?)?;
                stdout.flush()?;
                continue;
            }
            RequestLine::Line(line) => line,
        };
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(request) => handle_json_rpc(request),
            Err(error) => Some(json_rpc_error(Value::Null, -32700, format!("parse error: {error}"))),
        };
        if let Some(response) = response {
            writeln!(stdout, "{}", serde_json::to_string(&response)?)?;
            stdout.flush()?;
        }
    }
    Ok(())
}

enum RequestLine {
    End,
    Line(String),
    Oversized,
}

/// Reads one line, holding at most the limit plus its newline. The rest of
/// a longer line is discarded a buffer at a time, never kept.
fn read_request_line<R: BufRead>(reader: &mut R) -> io::Result<RequestLine> {
    // A line's content, then at most `\r\n`: nothing longer is held.
    let mut bytes = Vec::new();
    if (&mut *reader).take(MAX_REQUEST_LINE_BYTES as u64 + 2).read_until(b'\n', &mut bytes)? == 0 {
        return Ok(RequestLine::End);
    }
    let terminated = bytes.last() == Some(&b'\n');
    let mut content = bytes.len();
    if terminated {
        content -= 1;
        if bytes[content - 1] == b'\r' {
            content -= 1;
        }
    }
    if content > MAX_REQUEST_LINE_BYTES {
        if !terminated {
            discard_rest_of_line(reader)?;
        }
        return Ok(RequestLine::Oversized);
    }
    bytes.truncate(content);
    let text =
        String::from_utf8(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "stream did not contain valid UTF-8"))?;
    Ok(RequestLine::Line(text))
}

fn discard_rest_of_line<R: BufRead>(reader: &mut R) -> io::Result<()> {
    loop {
        let available = reader.fill_buf()?;
        match available.iter().position(|byte| *byte == b'\n') {
            Some(index) => {
                reader.consume(index + 1);
                return Ok(());
            }
            None if available.is_empty() => return Ok(()),
            None => {
                let length = available.len();
                reader.consume(length);
            }
        }
    }
}

fn handle_json_rpc(request: Value) -> Option<Value> {
    let id = request.get("id")?.clone();
    let method = request.get("method").and_then(Value::as_str).unwrap_or_default();

    let result = match method {
        "initialize" => Ok(initialize_result()),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_specs() })),
        "tools/call" => handle_tools_call(request.get("params").cloned().unwrap_or(Value::Null)),
        _ => Err((-32601, format!("unknown method '{method}'"))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => json_rpc_error(id, code, message),
    })
}

fn json_rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

fn initialize_result() -> Value {
    json!({
        "protocolVersion": MCP_PROTOCOL_VERSION,
        "serverInfo": {
            "name": "cellscript-mcp",
            "version": cellscript::VERSION
        },
        "capabilities": {
            "tools": {
                "listChanged": false
            }
        }
    })
}

fn handle_tools_call(params: Value) -> Result<Value, (i64, String)> {
    let name = params.get("name").and_then(Value::as_str).ok_or_else(|| (-32602, "tools/call requires params.name".to_string()))?;
    let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let result = match name {
        "cellscript_command_tree" => command_tree_tool(arguments),
        "cellscript_check" => check_tool(arguments),
        "cellscript_constraints" => constraints_tool(arguments),
        "cellscript_metadata" => metadata_tool(arguments),
        "cellscript_template_layouts" => template_layouts_tool(arguments),
        "cellscript_protocol_graph" => protocol_graph_tool(arguments),
        "cellscript_explain" => explain_tool(arguments),
        "cellscript_gate_policy" => gate_policy_tool(arguments),
        "cellscript_docs_topic" => docs_topic_tool(arguments),
        "cellscript_evidence_levels" => Ok(evidence_levels_tool()),
        other => Err(anyhow::anyhow!("unknown CellScript MCP tool '{other}'")),
    };
    Ok(match result {
        Ok(value) => tool_result(value, false),
        Err(error) => tool_result(
            json!({
                "status": "failed",
                "error": error.to_string(),
                "evidence_level": "mcp-boundary",
                "writes": false
            }),
            true,
        ),
    })
}

fn tool_result(structured: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&structured).unwrap_or_else(|_| structured.to_string());
    json!({
        "content": [{
            "type": "text",
            "text": text
        }],
        "structuredContent": structured,
        "isError": is_error
    })
}

fn command_tree_tool(_arguments: Value) -> anyhow::Result<Value> {
    let command = cellscript::cli::commands::CliParser::command();
    Ok(json!({
        "status": "ok",
        "evidence_level": "compile-only",
        "writes": false,
        "source": "cellscript::cli::commands::CliParser::command",
        "commands": command
            .get_subcommands()
            .filter(|command| !command.is_hide_set())
            .map(command_node)
            .collect::<Vec<_>>(),
        "legacy_aliases": legacy_aliases()
    }))
}

fn check_tool(arguments: Value) -> anyhow::Result<Value> {
    let mut args = vec!["check".to_string(), "--json".to_string()];
    if optional_bool(&arguments, "all_targets") {
        args.push("--all-targets".to_string());
    }
    if optional_bool(&arguments, "production") {
        args.push("--production".to_string());
    }
    push_optional_flag(&mut args, &arguments, "target_profile", "--target-profile");
    run_cellc_vec(args, cwd_from_arguments(&arguments)?, "compile-only")
}

fn constraints_tool(arguments: Value) -> anyhow::Result<Value> {
    let mut args = vec!["constraints".to_string(), "--json".to_string()];
    push_optional_flag(&mut args, &arguments, "target", "--target");
    push_optional_flag(&mut args, &arguments, "target_profile", "--target-profile");
    push_positional_input(&mut args, &arguments)?;
    run_cellc_vec(args, cwd_from_arguments(&arguments)?, "compile-only")
}

fn metadata_tool(arguments: Value) -> anyhow::Result<Value> {
    let mut args = vec!["metadata".to_string()];
    push_optional_flag(&mut args, &arguments, "target", "--target");
    push_optional_flag(&mut args, &arguments, "target_profile", "--target-profile");
    push_positional_input(&mut args, &arguments)?;
    run_cellc_vec(args, cwd_from_arguments(&arguments)?, "compile-only")
}

fn template_layouts_tool(arguments: Value) -> anyhow::Result<Value> {
    let report = metadata_tool(arguments)?;
    let metadata = serde_json::from_str::<Value>(report["stdout"].as_str().unwrap_or_default())?;
    Ok(json!({
        "status": report["status"],
        "evidence_level": "compile-only",
        "writes": false,
        "template_layouts": metadata.get("template_layouts").cloned().unwrap_or_else(|| json!([])),
        "metadata_schema_version": metadata.get("metadata_schema_version").cloned().unwrap_or(Value::Null),
        "stdout": report["stdout"],
        "stderr": report["stderr"],
        "exit_code": report["exit_code"]
    }))
}

fn protocol_graph_tool(arguments: Value) -> anyhow::Result<Value> {
    let mut args = vec!["explain".to_string(), "graph".to_string(), "--json".to_string()];
    push_optional_flag(&mut args, &arguments, "target", "--target");
    push_optional_flag(&mut args, &arguments, "target_profile", "--target-profile");
    push_positional_input(&mut args, &arguments)?;
    run_cellc_vec(args, cwd_from_arguments(&arguments)?, "compile-only")
}

fn explain_tool(arguments: Value) -> anyhow::Result<Value> {
    let code = required_string(&arguments, "code")?;
    run_cellc_vec(
        vec!["explain".to_string(), "--json".to_string(), "--".to_string(), code],
        cwd_from_arguments(&arguments)?,
        "compile-only",
    )
}

fn gate_policy_tool(_arguments: Value) -> anyhow::Result<Value> {
    let path = project_path("docs/CELLSCRIPT_GATE_POLICY.md")?;
    Ok(json!({
        "status": "ok",
        "evidence_level": "project-doc",
        "writes": false,
        "path": path,
        "recommended_commands": [
            "./scripts/cellscript_gate.sh dev",
            "./scripts/cellscript_gate.sh ci",
            "./scripts/cellscript_gate.sh backend",
            "./scripts/cellscript_gate.sh release-quick",
            "./scripts/cellscript_gate.sh release"
        ],
        "content": read_bounded_file(&path)?
    }))
}

fn docs_topic_tool(arguments: Value) -> anyhow::Result<Value> {
    let topic = required_string(&arguments, "topic")?;
    let paths = docs_for_topic(&topic)?;
    let docs = paths
        .iter()
        .map(|relative| {
            let path = project_path(relative)?;
            Ok(json!({
                "path": path,
                "content": read_bounded_file(&path)?
            }))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(json!({
        "status": "ok",
        "topic": topic,
        "evidence_level": "project-doc",
        "writes": false,
        "documents": docs
    }))
}

fn evidence_levels_tool() -> Value {
    json!({
        "status": "ok",
        "writes": false,
        "levels": [
            {
                "name": "compile-only",
                "meaning": "Compiler or metadata evidence; no CKB node acceptance is claimed."
            },
            {
                "name": "builder-backed",
                "meaning": "A builder supplied concrete transaction material or assumptions."
            },
            {
                "name": "node-dry-run",
                "meaning": "A CKB node estimated cycles or ran equivalent preflight checks."
            },
            {
                "name": "tx-pool-accepted",
                "meaning": "A CKB node accepted the transaction into the tx-pool."
            },
            {
                "name": "submitted",
                "meaning": "The adapter submitted a transaction hash."
            },
            {
                "name": "externally-attested",
                "meaning": "An external review, audit, or registry attestation is present and must be verified separately."
            }
        ],
        "forbidden_mcp_defaults": [
            "signing",
            "deployment submission",
            "registry mutation",
            "publish",
            "shell or editor configuration changes"
        ]
    })
}

fn command_node(command: &clap::Command) -> Value {
    json!({
        "name": command.get_name(),
        "about": command.get_about().map(|about| about.to_string()).unwrap_or_default(),
        "subcommands": command
            .get_subcommands()
            .filter(|subcommand| !subcommand.is_hide_set())
            .map(command_node)
            .collect::<Vec<_>>()
    })
}

fn legacy_aliases() -> Vec<Value> {
    vec![
        json!({ "legacy": "explain-profile", "canonical": "explain profile" }),
        json!({ "legacy": "explain-proof", "canonical": "explain proof" }),
        json!({ "legacy": "explain-assumptions", "canonical": "explain assumptions" }),
        json!({ "legacy": "explain-generics", "canonical": "explain generics" }),
        json!({ "legacy": "explain-graph", "canonical": "explain graph" }),
        json!({ "legacy": "trace-tx", "canonical": "tx trace" }),
        json!({ "legacy": "validate-tx", "canonical": "tx validate" }),
        json!({ "legacy": "solve-tx", "canonical": "tx solve" }),
        json!({ "legacy": "deploy-plan", "canonical": "deploy plan" }),
        json!({ "legacy": "verify-deploy", "canonical": "deploy verify" }),
        json!({ "legacy": "diff-deploy", "canonical": "deploy diff" }),
        json!({ "legacy": "lock-deps", "canonical": "deploy lock-deps" }),
        json!({ "legacy": "registry-verify", "canonical": "registry verify" }),
        json!({ "legacy": "package-verify", "canonical": "package verify" }),
        json!({ "legacy": "registry-add", "canonical": "registry add" }),
        json!({ "legacy": "login", "canonical": "auth capability create" }),
    ]
}

fn tool_specs() -> Vec<Value> {
    vec![
        tool_spec(
            "cellscript_command_tree",
            "Discover the canonical CellScript command tree and migration-safe command surface.",
            json!({ "type": "object", "additionalProperties": false }),
        ),
        tool_spec(
            "cellscript_check",
            "Run read-only package checking through `cellc check --json`.",
            schema_with_properties(json!({
                "cwd": string_schema("Package directory to check."),
                "target_profile": string_schema("Target profile, for example ckb."),
                "all_targets": { "type": "boolean" },
                "production": { "type": "boolean" }
            })),
        ),
        tool_spec("cellscript_constraints", "Emit compiler constraints JSON for an input without writing files.", input_schema()),
        tool_spec("cellscript_metadata", "Emit CompileMetadata JSON for an input without writing files.", input_schema()),
        tool_spec("cellscript_template_layouts", "Extract TemplateLayout metadata from CompileMetadata.", input_schema()),
        tool_spec("cellscript_protocol_graph", "Derive the cyclic ProtocolGraph audit view as JSON.", input_schema()),
        tool_spec(
            "cellscript_explain",
            "Explain a CellScript diagnostic/runtime code through the existing compiler command.",
            schema_with_properties(json!({
                "cwd": string_schema("Working directory for command execution."),
                "code": string_schema("Diagnostic code, runtime error code, or error name.")
            })),
        ),
        tool_spec(
            "cellscript_gate_policy",
            "Read the project gate policy and recommended validation commands.",
            json!({ "type": "object", "additionalProperties": false }),
        ),
        tool_spec(
            "cellscript_docs_topic",
            "Read bounded repository docs for a CellScript topic.",
            schema_with_properties(json!({
                "topic": {
                    "type": "string",
                    "enum": [
                        "language-basics",
                        "ckb-model",
                        "package-cli",
                        "metadata-audit",
                        "builder-deployment",
                        "diagnostics",
                        "language-0.22",
                        "fiber-interop",
                        "release-0.21",
                        "release-0.22"
                    ]
                }
            })),
        ),
        tool_spec(
            "cellscript_evidence_levels",
            "Explain CellScript evidence levels and forbidden MCP defaults.",
            json!({ "type": "object", "additionalProperties": false }),
        ),
    ]
}

fn tool_spec(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema
    })
}

fn input_schema() -> Value {
    schema_with_properties(json!({
        "cwd": string_schema("Working directory for command execution."),
        "input": string_schema("Input .cell file, package directory, or Cell.toml. Defaults to '.'."),
        "target": string_schema("Target architecture."),
        "target_profile": string_schema("Target profile, for example ckb.")
    }))
}

fn schema_with_properties(properties: Value) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false
    })
}

fn string_schema(description: &str) -> Value {
    json!({
        "type": "string",
        "description": description
    })
}

/// Wall-clock budget for one read-only `cellc` analysis. The server answers
/// one request at a time, so an input that stalls the child would hold every
/// later request as well.
const CELLC_ANALYSIS_BUDGET: Duration = Duration::from_secs(120);
/// Output returned from one analysis. Larger output is cut and reported as
/// truncated instead of growing the JSON-RPC line without bound.
const MAX_ANALYSIS_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
/// How long the output readers may finish after the child has exited.
const OUTPUT_DRAIN_GRACE: Duration = Duration::from_secs(5);

fn analysis_budget() -> Duration {
    match std::env::var("CELLSCRIPT_MCP_ANALYSIS_BUDGET_MS").ok().and_then(|value| value.parse::<u64>().ok()) {
        Some(millis) if (100..=3_600_000).contains(&millis) => Duration::from_millis(millis),
        _ => CELLC_ANALYSIS_BUDGET,
    }
}

/// Reads one child stream to its end, keeping at most
/// `MAX_ANALYSIS_OUTPUT_BYTES`. The reader keeps draining past the limit so
/// the child never blocks on a full pipe.
fn drain<R: Read + Send + 'static>(mut reader: R) -> std::sync::mpsc::Receiver<(Vec<u8>, bool)> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut discarded = false;
        let mut buffer = [0_u8; 16 * 1024];
        loop {
            let count = match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => count,
            };
            let room = MAX_ANALYSIS_OUTPUT_BYTES.saturating_sub(kept.len());
            kept.extend_from_slice(&buffer[..count.min(room)]);
            discarded |= count > room;
        }
        let _ = sender.send((kept, discarded));
    });
    receiver
}

fn run_cellc_vec(args: Vec<String>, cwd: Option<PathBuf>, evidence_level: &str) -> anyhow::Result<Value> {
    let budget = analysis_budget();
    let command_line = ["cellc"].into_iter().chain(args.iter().map(String::as_str)).collect::<Vec<_>>();
    let mut command = Command::new(cellc_path());
    command.args(&args);
    // Advertised tools are read-only analysis: the child must not fetch
    // dependencies over the network or mutate the persistent incremental
    // cache while answering.
    command.env("CELLSCRIPT_OFFLINE", "1");
    // Under the operator's root the child refuses on its own what would
    // read outside it: a path dependency, a package or workspace root above
    // it, a repository on this machine.
    if let Some(root) = mcp_root()? {
        command.env(cellscript::package::SOURCE_ROOT_VARIABLE, &root);
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn().map_err(|error| anyhow::anyhow!("failed to start cellc: {error}"))?;
    let stdout = drain(child.stdout.take().expect("piped stdout"));
    let stderr = drain(child.stderr.take().expect("piped stderr"));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| anyhow::anyhow!("failed to wait for cellc: {error}"))? {
            break Some(status);
        }
        if started.elapsed() >= budget {
            // A stalled analysis is stopped, not waited out.
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (stdout, stdout_cut) = stdout.recv_timeout(OUTPUT_DRAIN_GRACE).unwrap_or_default();
    let (stderr, stderr_cut) = stderr.recv_timeout(OUTPUT_DRAIN_GRACE).unwrap_or_default();
    let timed_out = status.is_none();
    let stderr_text = if timed_out {
        format!("cellc was stopped after exceeding the {} second analysis budget", budget.as_secs())
    } else {
        String::from_utf8_lossy(&stderr).into_owned()
    };
    Ok(json!({
        "status": if status.as_ref().is_some_and(|status| status.success()) { "ok" } else { "failed" },
        "evidence_level": evidence_level,
        "writes": false,
        "command": command_line,
        "exit_code": status.as_ref().and_then(|status| status.code()),
        "timed_out": timed_out,
        "output_truncated": stdout_cut || stderr_cut,
        "stdout": String::from_utf8_lossy(&stdout),
        "stderr": stderr_text
    }))
}

fn cellc_path() -> PathBuf {
    if let Ok(path) = std::env::var("CELLSCRIPT_CELLC") {
        return PathBuf::from(path);
    }
    if let Ok(current) = std::env::current_exe() {
        let sibling = current.with_file_name(if cfg!(windows) { "cellc.exe" } else { "cellc" });
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from("cellc")
}

/// The operator's `CELLSCRIPT_MCP_ROOT`, once symlinks are followed. Set,
/// it is all this server reaches: the default working directory, the
/// project documents, and every package a child compiler reads.
fn mcp_root() -> anyhow::Result<Option<PathBuf>> {
    let Some(root) = std::env::var_os(MCP_ROOT_VARIABLE) else {
        return Ok(None);
    };
    let root = PathBuf::from(root);
    let root = root
        .canonicalize()
        .map_err(|error| anyhow::anyhow!("{MCP_ROOT_VARIABLE} '{}' is not a directory: {error}", root.display()))?;
    Ok(Some(root))
}

/// The directory a child compiler runs in. Unconfined, the server's own
/// unless stated; under a root, the root itself unless `cwd` names a
/// directory inside it, stated from the root or in full.
fn cwd_from_arguments(arguments: &Value) -> anyhow::Result<Option<PathBuf>> {
    let cwd = optional_string(arguments, "cwd")?;
    let Some(root) = mcp_root()? else {
        return Ok(cwd.map(PathBuf::from));
    };
    let directory = cwd.map(|cwd| root.join(cwd)).unwrap_or_else(|| root.clone());
    Ok(Some(confined_path(&directory, &root, "cwd")?))
}

fn input_arg(arguments: &Value) -> anyhow::Result<String> {
    let input = optional_string(arguments, "input")?.unwrap_or_else(|| ".".to_string());
    let Some(root) = mcp_root()? else {
        return Ok(input);
    };
    // The child receives the input as the path it resolved to inside the root.
    let directory = cwd_from_arguments(arguments)?.unwrap_or_else(|| root.clone());
    let resolved = confined_path(&directory.join(&input), &root, "input")?;
    Ok(resolved.to_string_lossy().into_owned())
}

/// `stated` as it resolves, which is `root` or inside it once symlinks
/// are followed. Unconfined, the server reaches whatever its own user
/// already can.
fn confined_path(stated: &Path, root: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let resolved =
        stated.canonicalize().map_err(|_| anyhow::anyhow!("'{name}' does not exist inside the MCP root '{}'", root.display()))?;
    if !resolved.starts_with(root) {
        return Err(anyhow::anyhow!(
            "'{name}' is outside the MCP root '{}'; start the server with {MCP_ROOT_VARIABLE} set to a directory that holds it",
            root.display()
        ));
    }
    Ok(resolved)
}

/// A document of the project this server documents. Under the operator's
/// root it is read there and nowhere else; unset, where the server runs.
fn project_path(relative: &str) -> anyhow::Result<PathBuf> {
    let Some(root) = mcp_root()? else {
        return Ok(PathBuf::from(relative));
    };
    confined_path(&root.join(relative), &root, relative)
}

/// Positional inputs cross from MCP JSON into the cellc argv. Terminating
/// the option surface with `--` keeps an option-shaped `input`/`code` value
/// from being reinterpreted as a flag (for example an output override).
fn push_positional_input(args: &mut Vec<String>, arguments: &Value) -> anyhow::Result<()> {
    args.push("--".to_string());
    args.push(input_arg(arguments)?);
    Ok(())
}

fn push_optional_flag(args: &mut Vec<String>, arguments: &Value, key: &str, flag: &str) {
    if let Some(value) = optional_string(arguments, key).unwrap_or(None) {
        args.push(flag.to_string());
        args.push(value);
    }
}

fn optional_bool(arguments: &Value, key: &str) -> bool {
    arguments.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn required_string(arguments: &Value, key: &str) -> anyhow::Result<String> {
    optional_string(arguments, key)?.ok_or_else(|| anyhow::anyhow!("missing required argument '{key}'"))
}

fn optional_string(arguments: &Value, key: &str) -> anyhow::Result<Option<String>> {
    let Some(value) = arguments.get(key) else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(None),
        Value::String(value) => Ok(Some(value.clone())),
        _ => Err(anyhow::anyhow!("argument '{key}' must be a string")),
    }
}

fn docs_for_topic(topic: &str) -> anyhow::Result<Vec<&'static str>> {
    let paths = match topic {
        "language-basics" => vec![
            "docs/wiki/Tutorial-02-Language-Basics.md",
            "docs/wiki/Tutorial-03-Resources-and-Cell-Effects.md",
            "examples/token.cell",
        ],
        "ckb-model" => {
            vec!["docs/wiki/CKB-Glossary.md", "docs/wiki/Tutorial-05-CKB-Target-Profiles.md", "docs/CELLSCRIPT_CKB_STD_COMPAT.md"]
        }
        "package-cli" => vec!["docs/wiki/Tutorial-04-Packages-and-CLI-Workflow.md", "docs/releases/CELLSCRIPT_0_21_RELEASE_NOTES.md"],
        "metadata-audit" => vec![
            "docs/wiki/Tutorial-06-Metadata-Verification-and-Production-Gates.md",
            "docs/wiki/Tutorial-11-Scoped-Invariants-and-ProofPlan.md",
        ],
        "builder-deployment" => vec![
            "docs/CELLSCRIPT_CKB_ADAPTER.md",
            "docs/CELLSCRIPT_CAPACITY_AND_BUILDER_CONTRACT.md",
            "docs/CELLSCRIPT_PACKAGE_PROVENANCE_AND_DEPLOYMENT_IDENTITY.md",
        ],
        "diagnostics" => vec![
            "docs/wiki/Tutorial-13-Agentic-Loops-and-cellscript-mcp.md",
            "docs/wiki/Tutorial-07-LSP-and-Tooling.md",
            "docs/CELLSCRIPT_COMPILER_ERROR_CODES.md",
        ],
        "language-0.22" => vec![
            "docs/releases/CELLSCRIPT_0_22_RELEASE_NOTES.md",
            "docs/wiki/Tutorial-02-Language-Basics.md",
            "docs/wiki/Tutorial-03-Resources-and-Cell-Effects.md",
            "docs/wiki/Tutorial-11-Scoped-Invariants-and-ProofPlan.md",
        ],
        "fiber-interop" => {
            vec!["examples/fiber/README.md", "docs/releases/CELLSCRIPT_0_22_RELEASE_NOTES.md", "docs/CELLSCRIPT_GATE_POLICY.md"]
        }
        "release-0.21" => vec!["docs/releases/CELLSCRIPT_0_21_RELEASE_NOTES.md"],
        "release-0.22" => vec!["docs/releases/CELLSCRIPT_0_22_RELEASE_NOTES.md", "examples/fiber/README.md"],
        _ => return Err(anyhow::anyhow!("unknown docs topic '{topic}'")),
    };
    Ok(paths)
}

fn read_bounded_file(path: &Path) -> anyhow::Result<String> {
    bounded_text(File::open(path)?)
}

/// The first `MAX_DOC_BYTES_PER_FILE` bytes of a document. One byte past
/// the limit is read to tell a longer document; none past that is kept.
fn bounded_text(reader: impl Read) -> anyhow::Result<String> {
    let mut content = Vec::new();
    reader.take(MAX_DOC_BYTES_PER_FILE as u64 + 1).read_to_end(&mut content)?;
    let truncated = content.len() > MAX_DOC_BYTES_PER_FILE;
    let mut end = content.len().min(MAX_DOC_BYTES_PER_FILE);
    // A cut can only split one character: at most three bytes are given back.
    // Anything still unreadable past that is not UTF-8, and is an error.
    for _ in 0..3 {
        if std::str::from_utf8(&content[..end]).is_ok() {
            break;
        }
        end -= 1;
    }
    let text = String::from_utf8(content[..end].to_vec())?;
    Ok(if truncated { format!("{text}\n\n[truncated by cellscript-mcp at the {MAX_DOC_BYTES_PER_FILE} byte limit]") } else { text })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_doc_reads_never_split_a_utf8_character() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("utf8.md");
        let content = format!("{}界tail", "a".repeat(MAX_DOC_BYTES_PER_FILE - 1));
        std::fs::write(&path, content).unwrap();

        let bounded = read_bounded_file(&path).unwrap();
        assert!(bounded.starts_with(&"a".repeat(MAX_DOC_BYTES_PER_FILE - 1)));
        assert!(!bounded.contains('界'));
        assert!(bounded.contains("truncated by cellscript-mcp"));
    }

    /// [MED-22] A document is read no further than one byte past its limit,
    /// whatever its size.
    #[test]
    fn a_document_is_read_only_up_to_its_limit() {
        struct Endless {
            position: usize,
        }
        impl Read for Endless {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                buffer.fill(b'a');
                self.position += buffer.len();
                Ok(buffer.len())
            }
        }

        let mut endless = Endless { position: 0 };
        let bounded = bounded_text(&mut endless).unwrap();
        assert_eq!(endless.position, MAX_DOC_BYTES_PER_FILE + 1);
        assert_eq!(bounded.lines().next().unwrap().len(), MAX_DOC_BYTES_PER_FILE);
        assert!(bounded.contains("truncated by cellscript-mcp"));

        // A document at the limit is read whole and is not cut.
        let whole = "b".repeat(MAX_DOC_BYTES_PER_FILE);
        assert_eq!(bounded_text(io::Cursor::new(whole.clone())).unwrap(), whole);
    }

    /// [MED-22] A request line past the limit is refused without being
    /// held, and the request after it is read from its first byte.
    #[test]
    fn an_oversized_request_line_is_refused_and_the_next_is_read_whole() {
        let input = format!("{}\n{{\"id\":1}}\n", " ".repeat(MAX_REQUEST_LINE_BYTES + 8));
        let mut reader = io::Cursor::new(input.into_bytes());
        assert!(matches!(read_request_line(&mut reader).unwrap(), RequestLine::Oversized));
        assert!(matches!(read_request_line(&mut reader).unwrap(), RequestLine::Line(line) if line == "{\"id\":1}"));
        assert!(matches!(read_request_line(&mut reader).unwrap(), RequestLine::End));
    }

    #[test]
    fn a_request_line_at_the_limit_is_read_whole() {
        let input = format!("{}\r\nlast", "a".repeat(MAX_REQUEST_LINE_BYTES));
        let mut reader = io::Cursor::new(input.into_bytes());
        assert!(matches!(read_request_line(&mut reader).unwrap(), RequestLine::Line(line) if line.len() == MAX_REQUEST_LINE_BYTES));
        assert!(matches!(read_request_line(&mut reader).unwrap(), RequestLine::Line(line) if line == "last"));
        assert!(matches!(read_request_line(&mut reader).unwrap(), RequestLine::End));
    }

    #[test]
    fn docs_topic_catalog_covers_the_022_language_and_fiber_surfaces() {
        let language = docs_for_topic("language-0.22").unwrap();
        assert!(language.iter().any(|path| path.ends_with("CELLSCRIPT_0_22_RELEASE_NOTES.md")));
        assert!(language.iter().any(|path| path.ends_with("Tutorial-11-Scoped-Invariants-and-ProofPlan.md")));

        let fiber = docs_for_topic("fiber-interop").unwrap();
        assert!(fiber.iter().any(|path| path.ends_with("examples/fiber/README.md")));

        let release = docs_for_topic("release-0.22").unwrap();
        assert!(release.iter().any(|path| path.ends_with("CELLSCRIPT_0_22_RELEASE_NOTES.md")));
    }
}
