//! Browser-facing WASM bindings for the CellScript compiler.
//!
//! This crate exposes the pure in-memory compile path
//! (`lex -> parse -> types -> flow -> ir -> metadata`) to JavaScript
//! via `wasm-bindgen`. It does NOT expose the ELF codegen path in v1. The
//! default bundle returns a bounded authoring summary rather than the native
//! public-interface, typed-semantics, ProofPlan, or verified-artifact records.
//! Native records and the optional semantic language service stay outside the
//! default summary; its canonical build enforces a 1500 KiB gzip budget.
//!
//! The primary `compile_metadata_json` function takes source text, a mandatory
//! edition, and an optional target profile, and returns a JSON string.
//! On success the string is the serialized browser metadata summary; on
//! failure it is `{"error": "..."}` so the playground can parse it
//! uniformly and render diagnostics.

use cellscript::error::{CompileError, Span};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use wasm_bindgen::prelude::*;

const MAX_SOURCE_SET_JSON_BYTES: usize = cellscript::MAX_SOURCE_BYTES * 2 + 64 * 1024;

#[derive(Serialize)]
struct CompileDiagnosticRange {
    start: CompileDiagnosticPosition,
    end: CompileDiagnosticPosition,
}

#[derive(Serialize)]
struct CompileDiagnosticPosition {
    line: usize,
    column: usize,
    offset: usize,
}

#[derive(Serialize)]
struct CompileDiagnostic {
    message: String,
    severity: &'static str,
    code: Option<String>,
    file: Option<String>,
    range: Option<CompileDiagnosticRange>,
}

#[derive(Deserialize)]
struct CompileSourceInput {
    path: String,
    source: String,
    #[serde(default)]
    role: Option<String>,
}

#[derive(Serialize)]
struct CompileDiagnosticResult<T: Serialize> {
    metadata: Option<T>,
    diagnostic_count: usize,
    error_count: usize,
    warning_count: usize,
    diagnostics: Vec<CompileDiagnostic>,
}

impl<T: Serialize> CompileDiagnosticResult<T> {
    fn new(metadata: Option<T>, diagnostics: Vec<CompileDiagnostic>) -> Self {
        let warning_count = diagnostics.iter().filter(|diagnostic| diagnostic.severity == "warning").count();
        let error_count = diagnostics.len().saturating_sub(warning_count);
        Self { metadata, diagnostic_count: diagnostics.len(), error_count, warning_count, diagnostics }
    }
}

#[cfg(feature = "language-service")]
#[derive(Serialize)]
struct LanguageServiceResult {
    completions: Vec<cellscript::lsp::CompletionItem>,
    hover: Option<cellscript::lsp::Hover>,
    definition: Option<cellscript::lsp::Location>,
    diagnostics: Vec<cellscript::lsp::Diagnostic>,
}

/// Compile CellScript source to metadata JSON (path A, no ELF).
///
/// Returns a JSON string. On success this is the serialized
/// browser metadata summary (module, types, actions with effects /
/// consume_set / create_set / estimated_cycles, plus module-wide fail-closed
/// runtime features and their scoped reasons). On error it
/// is `{"error": "<message>"}`.
///
/// `edition` is mandatory and accepts only the current `"2027"` contract. This does not
/// extend the browser's metadata-only evidence boundary.
/// The `target` argument is optional; pass `None` for the default target.
#[wasm_bindgen]
pub fn compile_metadata_json(source: &str, edition: &str, target: Option<String>) -> String {
    let edition = match edition.parse::<cellscript::CellScriptEdition>() {
        Ok(edition) => edition,
        Err(error) => return error_json(&error.to_string()),
    };
    match cellscript::compile_metadata(source, edition, target) {
        Ok(metadata) => serde_json::to_string(&browser_metadata_value(&metadata))
            .unwrap_or_else(|e| error_json(&format!("failed to serialize metadata: {e}"))),
        Err(e) => error_json(&e.to_string()),
    }
}

/// Compile CellScript source and return a stable result envelope for tools.
///
/// On success the response is:
/// `{ "metadata": <browser summary>, "diagnostic_count": 0, "error_count": 0, "warning_count": 0, "diagnostics": [] }`
///
/// On failure the response is:
/// `{ "metadata": null, "diagnostic_count": N, "error_count": E, "warning_count": W, "diagnostics": [{ message, severity, code, range }, ...] }`
///
/// `range` is omitted when the compiler error is not tied to a source
/// span. Offsets are UTF-8 byte offsets from the original source; line and
/// column are 1-based.
#[wasm_bindgen]
pub fn compile_metadata_json_diagnostics(source: &str, edition: &str, target: Option<String>) -> String {
    let edition = match edition.parse::<cellscript::CellScriptEdition>() {
        Ok(edition) => edition,
        Err(error) => return diagnostic_error_json(&error.to_string(), source),
    };
    let report = cellscript::compile_metadata_with_diagnostics(source, edition, target);
    let diagnostics = report.diagnostics.iter().map(|error| diagnostic_from_error(error, source)).collect();
    let result = CompileDiagnosticResult::new(report.metadata.as_ref().map(browser_metadata_value), diagnostics);
    serde_json::to_string(&result)
        .unwrap_or_else(|e| diagnostic_error_json(&format!("failed to serialize diagnostic report: {e}"), source))
}

/// Compile a virtual multi-file source set and return metadata diagnostics.
///
/// `sources_json` must be a JSON array of `{ path, source, role? }` objects.
/// `entry_path` selects the source that should produce metadata. The virtual
/// root may include a `Cell.toml` with the selected Type group declaration.
#[wasm_bindgen]
pub fn compile_metadata_json_sources(sources_json: &str, entry_path: &str, edition: &str, target: Option<String>) -> String {
    if sources_json.len() > MAX_SOURCE_SET_JSON_BYTES {
        return diagnostic_error_json(&format!("source set JSON exceeds the {} byte WASM input limit", MAX_SOURCE_SET_JSON_BYTES), "");
    }
    let inputs: Vec<CompileSourceInput> = match serde_json::from_str(sources_json) {
        Ok(inputs) => inputs,
        Err(error) => return diagnostic_error_json(&format!("failed to parse source set JSON: {error}"), ""),
    };
    let sources = inputs
        .into_iter()
        .map(|input| cellscript::InMemorySource { path: input.path, source: input.source, role: input.role })
        .collect::<Vec<_>>();
    let source_by_path = sources.iter().map(|source| (source.path.clone(), source.source.clone())).collect::<HashMap<_, _>>();
    let fallback_source = sources.iter().find(|source| source.path == entry_path).map(|source| source.source.as_str()).unwrap_or("");
    let edition = match edition.parse::<cellscript::CellScriptEdition>() {
        Ok(edition) => edition,
        Err(error) => return diagnostic_error_json(&error.to_string(), fallback_source),
    };
    let report = cellscript::compile_sources_metadata_with_diagnostics(&sources, entry_path, edition, target);
    let diagnostics =
        report.diagnostics.iter().map(|error| diagnostic_from_error_for_sources(error, &source_by_path, fallback_source)).collect();
    let result = CompileDiagnosticResult::new(report.metadata.as_ref().map(browser_metadata_value), diagnostics);
    serde_json::to_string(&result)
        .unwrap_or_else(|e| diagnostic_error_json(&format!("failed to serialize multi-file diagnostic report: {e}"), fallback_source))
}

/// Query the in-process CellScript language service for browser tooling.
///
/// `line` and `character` are zero-based UTF-16 positions, matching LSP.
/// The result contains completion, hover, definition and current document
/// diagnostics in one JSON payload so the playground can avoid multiple
/// WASM calls per cursor move.
#[cfg(feature = "language-service")]
#[wasm_bindgen]
pub fn language_service_json(source: &str, line: u32, character: u32) -> String {
    language_service_json_for_edition(source, "2027", line, character)
}

/// Query the in-process language service under an explicit source edition.
///
/// This is the virtual-document counterpart of native LSP manifest edition
/// resolution. Unknown source editions are rejected before analysis.
#[cfg(feature = "language-service")]
#[wasm_bindgen]
pub fn language_service_json_for_edition(source: &str, edition: &str, line: u32, character: u32) -> String {
    if source.len() > cellscript::MAX_SOURCE_BYTES {
        return error_json(&format!("source exceeds the {} byte compiler limit", cellscript::MAX_SOURCE_BYTES));
    }
    let edition = match edition.parse::<cellscript::CellScriptEdition>() {
        Ok(edition) => edition,
        Err(error) => return error_json(&error.to_string()),
    };
    let uri = "file:///playground.cell";
    let position = cellscript::lsp::Position { line, character };
    let mut server = cellscript::lsp::LspServer::new();
    server.open_document_with_edition(uri.to_string(), source.to_string(), edition);
    let result = LanguageServiceResult {
        completions: server.completion(uri, position),
        hover: server.hover(uri, position),
        definition: server.goto_definition(uri, position),
        diagnostics: server.get_diagnostics(uri),
    };
    serde_json::to_string(&result).unwrap_or_else(|error| {
        serde_json::json!({ "error": format!("failed to serialize language service result: {error}") }).to_string()
    })
}

/// Return the compiler version string (e.g. "0.17.0").
#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// Query the actual compiled source grammar without native review records.
#[wasm_bindgen]
pub fn source_language_contract_json() -> String {
    serde_json::to_string(&cellscript::source_language_contract()).expect("source contract contains only scalar fields")
}

fn browser_metadata_value(metadata: &cellscript::CompileMetadata) -> serde_json::Value {
    let types = metadata
        .types
        .iter()
        .map(|ty| {
            serde_json::json!({
                "name": ty.name,
                "kind": ty.kind,
                "capabilities": ty.capabilities,
                "encoded_size": ty.encoded_size,
                "hash_type_source": ty.hash_type_source,
            })
        })
        .collect::<Vec<_>>();
    let actions = metadata
        .actions
        .iter()
        .map(|action| {
            let params =
                action.params.iter().map(|param| serde_json::json!({ "name": param.name, "ty": param.ty })).collect::<Vec<_>>();
            let consume_set = action
                .consume_set
                .iter()
                .map(|item| serde_json::json!({ "binding": item.binding, "type_hash": item.type_hash }))
                .collect::<Vec<_>>();
            let read_refs = action
                .read_refs
                .iter()
                .map(|item| serde_json::json!({ "binding": item.binding, "type_hash": item.type_hash }))
                .collect::<Vec<_>>();
            let create_set =
                action.create_set.iter().map(|item| serde_json::json!({ "binding": item.binding, "ty": item.ty })).collect::<Vec<_>>();
            let mutate_set =
                action.mutate_set.iter().map(|item| serde_json::json!({ "binding": item.binding, "ty": item.ty })).collect::<Vec<_>>();
            serde_json::json!({
                "name": action.name,
                "params": params,
                "effects": action.effects,
                "estimated_cycles": action.estimated_cycles,
                "consume_set": consume_set,
                "read_refs": read_refs,
                "create_set": create_set,
                "mutate_set": mutate_set,
                "ckb_runtime_features": action.ckb_runtime_features,
                "fail_closed_runtime_features": action.fail_closed_runtime_features,
            })
        })
        .collect::<Vec<_>>();
    let fail_closed_obligations = metadata
        .runtime
        .verifier_obligations
        .iter()
        .filter(|obligation| obligation.status == "fail-closed")
        .map(|obligation| {
            serde_json::json!({
                "scope": obligation.scope,
                "feature": obligation.feature,
                "status": obligation.status,
                "detail": obligation.detail,
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "metadata_scope": "cellscript-browser-summary-v1",
        "metadata_schema_version": metadata.metadata_schema_version,
        "compiler_version": metadata.compiler_version,
        "edition": metadata.edition.to_string(),
        "module": metadata.module,
        "artifact_format": metadata.artifact_format,
        "artifact_hash": metadata.artifact_hash,
        "artifact_size_bytes": metadata.artifact_size_bytes,
        "target_profile": {
            "name": metadata.target_profile.name,
            "since_abi": metadata.target_profile.since_abi,
        },
        "types": types,
        "actions": actions,
        "runtime": {
            "fail_closed_runtime_features": metadata.runtime.fail_closed_runtime_features,
            "fail_closed_obligations": fail_closed_obligations,
            "signing_message_domains": metadata.runtime.signing_message_domains,
            "zk_verifiers": metadata.runtime.zk_verifiers,
        },
        "native_records_omitted": [
            "public_interface",
            "typed_semantics",
            "generic_instantiations",
            "verified_artifact",
            "proof_plan",
        ],
    })
}

fn error_json(message: &str) -> String {
    serde_json::json!({ "error": message }).to_string()
}

fn diagnostic_error_json(message: &str, source: &str) -> String {
    let result: CompileDiagnosticResult<serde_json::Value> =
        CompileDiagnosticResult::new(None, vec![diagnostic_from_error(&CompileError::without_span(message), source)]);
    serde_json::to_string(&result).unwrap_or_else(|_| {
        serde_json::json!({
            "metadata": null,
            "diagnostic_count": 1,
            "error_count": 1,
            "warning_count": 0,
            "diagnostics": [{ "message": message, "severity": "error" }],
        })
        .to_string()
    })
}

fn diagnostic_from_error(error: &CompileError, source: &str) -> CompileDiagnostic {
    CompileDiagnostic {
        message: error.message.clone(),
        severity: error.severity.label(),
        code: error.code.map(|code| code.as_str().to_owned()),
        file: error.file.as_ref().map(|file| file.to_string()),
        range: span_range(error.span, source),
    }
}

fn diagnostic_from_error_for_sources(
    error: &CompileError,
    source_by_path: &HashMap<String, String>,
    fallback_source: &str,
) -> CompileDiagnostic {
    let source = error.file.as_ref().and_then(|file| source_by_path.get(file.as_str())).map(String::as_str).unwrap_or(fallback_source);
    diagnostic_from_error(error, source)
}

fn span_range(span: Span, source: &str) -> Option<CompileDiagnosticRange> {
    if span.line == 0 || span.column == 0 {
        return None;
    }
    let source_len = source.len();
    let start = span.start.min(source_len);
    let end = span.end.min(source_len).max(start);
    let (end_line, end_column) = line_column_at(source, end);
    Some(CompileDiagnosticRange {
        start: CompileDiagnosticPosition { line: span.line, column: span.column, offset: start },
        end: CompileDiagnosticPosition { line: end_line, column: end_column, offset: end },
    })
}

fn line_column_at(source: &str, byte_offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut column = 1;
    let capped_offset = byte_offset.min(source.len());
    for (offset, ch) in source.char_indices() {
        if offset >= capped_offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "language-service")]
    #[test]
    fn mapped_guards_show_signed_exits_in_the_browser_without_native_evidence() {
        let source = "module payments;\nerror Amount { Zero = 1, Short = -128, }\npub action verify(witness n: u64) {\n    require n > 0 else Amount::Zero;\n}";
        let position = source.lines().nth(3).unwrap().find("Zero").unwrap() as u32 + 1;
        let result: serde_json::Value = serde_json::from_str(&language_service_json_for_edition(source, "2027", 3, position)).unwrap();
        let hover = result["hover"]["contents"].as_str().unwrap();
        assert!(hover.contains("payments::Amount::Zero → Script exit 1") && hover.contains("syscall-failed"), "{result}");
        let declaration = source.lines().nth(1).unwrap().find("Zero").unwrap();
        assert_eq!(result["definition"]["range"]["start"], serde_json::json!({"line": 1, "character": declaration}));
        assert!(result["completions"].as_array().unwrap().iter().any(|item| {
            item["label"] == "Short" && item["detail"].as_str().is_some_and(|detail| detail.contains("Script exit -128"))
        }));
    }

    #[test]
    fn batch_widths_and_direct_field_access_share_the_browser_schema() {
        let declarations = include_str!("../../../tests/support/finance_batch_wire_schema.inc");
        let source = format!(
            "module browser_batch;
             {declarations}
             pub action verify() {{
                 let tape = source::input(0);
                 let amount: u64 = 17;
                 require BASE == 96 && EXTENDED == 104;
                 require wire::fits_at::<MultiBatchOperationWire>(witness::size(tape), 3).operation.amount;
                 require witness::view_at::<MultiBatchOperationWire>(tape, 3).operation.amount == amount;
                 require witness::decode_at::<MultiBatchOperationWire>(tape, 3).pool == 1;
             }}"
        );
        let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&source, "2027", None)).unwrap();
        assert_eq!(report["error_count"], 0, "{report}");
        let summary = &report["metadata"];
        assert!(summary.get("typed_semantics").is_none());
        let types = summary["types"].as_array().unwrap();
        for (name, width) in [("BatchOperationWire", 96), ("MultiBatchOperationWire", 104)] {
            let record = types.iter().find(|ty| ty["name"] == name).unwrap();
            assert_eq!(record["encoded_size"], width);
        }
        #[cfg(feature = "language-service")]
        {
            let position = |offset| {
                let prefix: &str = &source[..offset];
                let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
                let character = prefix.rsplit('\n').next().unwrap().encode_utf16().count() as u32;
                (line, character)
            };
            for (suffix, name, behavior) in [
                (".amount;", "amount", "40 bytes fit"),
                (".amount ==", "amount", "only its encoded bytes"),
                (".pool ==", "pool", "all 104 bytes"),
            ] {
                let (line, character) = position(source.find(suffix).unwrap() + 2);
                let result: serde_json::Value =
                    serde_json::from_str(&language_service_json_for_edition(&source, "2027", line, character)).unwrap();
                assert!(result["hover"]["contents"].as_str().unwrap().contains(behavior), "{result}");
                let (line, character) = position(source.find(&format!("{name}: u64")).unwrap());
                assert_eq!(result["definition"]["range"]["start"], serde_json::json!({"line": line, "character": character}));
                let items = result["completions"].as_array().unwrap();
                assert!(items.iter().any(|item| item["label"] == name));
                assert_eq!(items.iter().any(|item| item["label"] == "pool"), name == "pool");
            }
        }
    }

    #[test]
    fn wasm_named_unsigned_bounds_share_native_resolution_without_native_records() {
        let source = include_str!("../../../tests/syntax_combo/authoring/named-unsigned-bounds.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(source, "2027", None)).unwrap();
        assert_eq!(result["error_count"], 0, "{result}");
        assert_eq!(result["metadata"]["module"], "authoring::named_unsigned_bounds");
        assert!(result["metadata"].get("typed_semantics").is_none(), "{result}");
        assert!(result["metadata"].get("storage").is_none(), "{result}");
        let invalid = include_str!("../../../tests/syntax_combo/seeds/named-unsigned-bound-overflow-reject.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(invalid, "2027", None)).unwrap();
        assert_eq!(result["error_count"], 1, "{result}");
        assert!(result["diagnostics"][0]["message"].as_str().unwrap().contains("exceeds its declared scalar type"), "{result}");
        for value in ["7 as u8", "255 + 1 - 1"] {
            let input = format!("module limits;\nconst TAG: u8 = {value};\npub action verify() {{}}");
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&input, "2027", None)).unwrap();
            assert_eq!(result["error_count"], 1, "{result}");
            assert_eq!(result["diagnostics"][0]["code"], "E2111", "{result}");
        }
        let invalid = include_str!("../../../tests/syntax_combo/seeds/builtin-type-bound-reject.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(invalid, "2027", None)).unwrap();
        assert!(result["error_count"].as_u64().unwrap() > 0, "{result}");
        assert!(result["diagnostics"].as_array().unwrap().iter().any(|diagnostic| diagnostic["code"] == "E2111"), "{result}");
        #[cfg(feature = "language-service")]
        {
            let offset = source.find("collections Work").unwrap() + 13;
            let prefix = &source[..offset];
            let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
            let character = prefix.rsplit('\n').next().unwrap().encode_utf16().count() as u32;
            let result: serde_json::Value =
                serde_json::from_str(&language_service_json_for_edition(source, "2027", line, character)).unwrap();
            assert!(result["hover"]["contents"].as_str().unwrap().contains("rows: 3 items x 8 bytes"), "{result}");
        }
    }

    #[test]
    fn wasm_identity_omission_uses_the_same_declaration_and_conflict_rules() {
        let source = include_str!("../../../tests/syntax_combo/authoring/declared-identity.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(source, "2027", None)).unwrap();
        assert_eq!(result["error_count"], 0, "{result}");
        assert_eq!(result["metadata"]["module"], "lifecycle::declared_identity");
        let conflict = source.replace("lock = exact(owner);", "identity = none; lock = exact(owner);");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&conflict, "2027", None)).unwrap();
        assert_eq!(result["error_count"], 1, "{result}");
        assert!(result["diagnostics"][0]["message"].as_str().unwrap().contains("fresh rejected"), "{result}");
    }

    #[test]
    fn wasm_source_policy_diagnostics_match_native_entry_and_flow_boundaries() {
        for fixture in [
            include_str!("../../../tests/syntax_combo/seeds/flow-edge-terminator-reject.cell"),
            include_str!("../../../tests/syntax_combo/seeds/branch-entry-policy-reject.cell"),
        ] {
            let source = format!("// π🙂\n{fixture}");
            let expected = cellscript::frontend::parse(&source, cellscript::CURRENT_EDITION).unwrap_err();
            let sources = serde_json::json!([{ "path": "main.cell", "source": source }]).to_string();
            for encoded in [
                compile_metadata_json_diagnostics(&source, "2027", None),
                compile_metadata_json_sources(&sources, "main.cell", "2027", None),
            ] {
                let result: serde_json::Value = serde_json::from_str(&encoded).unwrap();
                assert!(result["metadata"].is_null(), "{result}");
                assert_eq!(result["error_count"], 1, "{result}");
                let diagnostic = &result["diagnostics"][0];
                assert!(diagnostic["message"].as_str().unwrap().contains(&expected.message), "{result}");
                assert_eq!(diagnostic["range"]["start"]["offset"], expected.span.start);
                assert_eq!(diagnostic["range"]["end"]["offset"], expected.span.end);
                assert_eq!(diagnostic["range"]["start"]["line"], expected.span.line);
                assert_eq!(diagnostic["range"]["start"]["column"], expected.span.column);
            }
        }
    }

    #[test]
    fn wasm_explicit_cell_data_reads_preserve_the_metadata_only_boundary() {
        for (method, args, feature) in [
            ("cell_data_hash_field", "source::input(0)", "ckb-consensus-data-hash-field"),
            ("cell_data_bytes32", "source::input(0), 7", "ckb-cell-data-decode"),
            ("cell_data_blake2b_span", "source::input(0), 0, 600", "ckb-exact-span-hash"),
        ] {
            let source = format!(
                "module browser_reads;\npub action verify() -> u64 {{ let value = ckb::{method}({args}); require value == value; return 0; }}"
            );
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(&source, "2027", None)).unwrap();
            assert!(result.get("error").is_none(), "{result}");
            let metadata = cellscript::compile_metadata(&source, cellscript::CURRENT_EDITION, None).unwrap();
            assert_eq!(result["module"], "browser_reads");
            assert_eq!(result["actions"][0]["name"], "verify");
            assert_eq!(result["actions"][0]["ckb_runtime_features"], serde_json::json!(metadata.actions[0].ckb_runtime_features));
            assert!(result["actions"][0]["ckb_runtime_features"].as_array().unwrap().iter().any(|value| value == feature));
            assert_eq!(result["runtime"]["fail_closed_runtime_features"], serde_json::json!([]));
            // Keep detailed native access records out of the browser summary.
            assert!(result["runtime"].get("ckb_runtime_accesses").is_none());
        }
        for method in ["cell_data_hash", "cell_data_hash_at"] {
            let args = if method.ends_with("_at") { "source::input(0), 0" } else { "source::input(0)" };
            let source =
                format!("module browser_removed;\npub action inspect() -> u64 {{ \nlet bytes = ckb::{method}({args}); return 0; }}");
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&source, "2027", None)).unwrap();
            assert_eq!(result["error_count"], 1);
            assert_eq!(result["diagnostics"][0]["code"], "E1019");
            assert!(result["diagnostics"][0]["message"].as_str().unwrap().contains("removed legacy byte-buffer API"));
        }
        let invalid =
            "module browser_reads;\npub action verify() -> u64 { let value = ckb::cell_data_bytes32(source::input(0), true); return 0; }";
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(invalid, "2027", None)).unwrap();
        assert_eq!(result["error_count"], 1);
        assert!(result["diagnostics"][0]["message"].as_str().unwrap().contains("offset: u64"));
    }

    #[test]
    fn wasm_typed_byte_vec_constructor_compiles_and_preserves_primary_diagnostic() {
        let source = "module browser_bytes;\npub action verify() {\nlet mut context: Vec<u8> = Vec::new();\ncontext.push(7 as u8);\nrequire context.len() == 1;\n}";
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        assert_eq!(result["module"], "browser_bytes");
        assert_eq!(result["actions"][0]["name"], "verify");
        assert_eq!(result["runtime"]["fail_closed_runtime_features"], serde_json::json!([]));
        for constructor in ["Vec::with_capacity(52)", "Vec::with_capacity(true)"] {
            let retired = source.replace("Vec::new()", constructor);
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&retired, "2027", None)).unwrap();
            let diagnostics = result["diagnostics"].as_array().unwrap();
            assert_eq!(diagnostics.len(), 1, "{result}");
            let message = diagnostics[0]["message"].as_str().unwrap();
            assert!(message.contains("was removed") && message.contains("Vec::new()"), "{result}");
            assert!(!result.to_string().contains("undefined"));
        }
    }

    #[test]
    fn wasm_zk_metadata_preserves_exact_contract() {
        let hash = |byte: u8| format!("Hash::from_bytes(b\"{}\")", format!("\\x{byte:02x}").repeat(32));
        let source = format!(
            "module zk_browser;\npub action update(witness proof: ZkTransitionProof, witness verifier: ExactScriptHandle) -> u64 {{\n\nzk::require_valid(\"transition\", proof, ckb::cell_dep(0), verifier, {}, {}, {}, {});\nreturn 0;\n}}\n",
            hash(1), hash(2).replace("Hash::", "VerificationKeyCommitment::"), hash(3), hash(4),
        );
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(&source, "2027", None)).unwrap();
        let contract = &result["runtime"]["zk_verifiers"][0];
        assert_eq!(contract["policy"], "transition", "{result}");
        assert_eq!(contract["verification_key_hash"], "02".repeat(32));
        assert_eq!(contract["request_bytes"], 464);
        assert_eq!(contract["public_input_count"], 15);
        let start = contract["source"]["start"].as_u64().unwrap() as usize;
        let end = contract["source"]["end"].as_u64().unwrap() as usize;
        assert!(source[start..end].starts_with("zk::require_valid("));
        assert!(source[start..end].ends_with(')'));
    }

    #[test]
    fn browser_record_kinds_match_the_native_catalog() {
        let source = "module records;
            pub resource Pool has store { amount: u64, }
            pub struct Quote has fixed, serializable { amount: u64, }
            pub action observe(read pool: Pool) { require pool.amount > 0; }";
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        let types = result["types"].as_array().unwrap();
        for (name, kind) in [("Pool", "Resource"), ("Quote", "Struct")] {
            let ty = types.iter().find(|ty| ty["name"] == name).unwrap();
            assert_eq!(ty["kind"], kind);
            assert!(ty.get("shared_contention").is_none());
        }
    }

    #[test]
    fn wasm_success_returns_bounded_browser_summary() {
        let source = "module demo;\n\npub fn answer() -> u64 { return 42; }\n";
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert_eq!(result["metadata_scope"], "cellscript-browser-summary-v1");
        assert_eq!(result["module"], "demo");
        assert!(result["native_records_omitted"].as_array().is_some_and(|records| {
            records.iter().any(|record| record == "public_interface") && records.iter().any(|record| record == "typed_semantics")
        }));
        assert!(result.get("public_interface").is_none());
        assert!(result.get("typed_semantics").is_none());
        assert_eq!(result["runtime"]["fail_closed_runtime_features"], serde_json::json!([]));
        assert_eq!(result["runtime"]["fail_closed_obligations"], serde_json::json!([]));
    }

    #[test]
    fn wasm_rejects_unknown_editions_and_unbounded_public_generic_layouts() {
        let source = "module unknown_edition;\npub action verify() -> u64 { return 0; }";
        let sources = serde_json::json!([{ "path": "main.cell", "source": source }]).to_string();
        for output in [
            compile_metadata_json(source, "2099", None),
            compile_metadata_json_diagnostics(source, "2099", None),
            compile_metadata_json_sources(&sources, "main.cell", "2099", None),
        ] {
            assert!(output.contains("unsupported CellScript edition '2099'"), "{output}");
            assert!(output.contains("2027"), "{output}");
        }
        let unsafe_layout = "module layouts;\npub struct Box<T: copy> has copy { value: T, }\npub action verify() -> u64 { let b: Box<u64> = new Box<u64> { value: 7, }; return b.value; }";
        let strict: serde_json::Value = serde_json::from_str(&compile_metadata_json(unsafe_layout, "2027", None)).unwrap();
        assert!(strict.get("error").is_some(), "{strict}");
    }

    #[cfg(feature = "language-service")]
    #[test]
    fn language_service_defaults_to_2027_and_rejects_unknown_editions() {
        let source = "module browser;\npub action inspect() -> u64 { return 0; }";
        let unsupported = language_service_json_for_edition(source, "2099", 0, 0);
        assert!(unsupported.contains("unsupported CellScript edition '2099'"), "{unsupported}");
        let current: serde_json::Value = serde_json::from_str(&language_service_json(source, 0, 0)).unwrap();
        assert!(current.get("error").is_none(), "{current}");
    }

    #[cfg(all(feature = "language-service", feature = "wasm"))]
    #[test]
    fn lock_hover_keeps_the_browser_evidence_boundary() {
        let source = "module browser;\npub lock authorize(witness credential: u64) { credential == 42 }";
        let result: serde_json::Value = serde_json::from_str(&language_service_json(source, 1, 10)).unwrap();
        let hover = result["hover"]["contents"].as_str().expect("lock hover");
        assert!(hover.contains("lock authorize"), "{hover}");
        assert!(hover.contains("browser summary omits native Cell policy records"), "{hover}");
        assert!(!hover.contains("Source analysis"), "{hover}");
    }

    #[cfg(feature = "language-service")]
    #[test]
    fn language_service_storage_hover_reports_fixed_backing_without_native_summary_fields() {
        let source = include_str!("../../../tests/syntax_combo/authoring/collection-stack-capacity.cell");
        let offset = source.find("values: Vec<u64>").unwrap() + 1;
        let prefix = &source[..offset];
        let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
        let character = prefix.rsplit('\n').next().unwrap().encode_utf16().count() as u32;
        let result: serde_json::Value =
            serde_json::from_str(&language_service_json_for_edition(source, "2027", line, character)).unwrap();
        assert!(result["diagnostics"].as_array().unwrap().iter().all(|diagnostic| diagnostic["severity"] != "Error"), "{result}");
        let hover = result["hover"]["contents"].as_str().unwrap();
        assert!(hover.contains("capacity(): 32 elements"), "{hover}");
        assert!(hover.contains("its argument does not change capacity()"), "{hover}");
        let summary: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(summary.get("error").is_none(), "{summary}");
        assert!(summary.get("typed_semantics").is_none(), "{summary}");
        assert!(summary.get("storage").is_none(), "{summary}");
    }

    #[test]
    fn wasm_playground_accepts_the_canonical_public_value_generic_surface() {
        let source = r#"
module browser_generics;
pub struct Pair<T: fixed_value> { left: T, right: T, }
pub fn first<T: fixed_value>(pair: Pair<T>) -> T { pair.left }
pub action verify() -> u64 {

        let pair: Pair<u64> = new Pair<u64> { left: 42, right: 0, };
        return first::<u64>(pair);
}
"#;
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "unexpected wasm compile error: {result}");
        assert_eq!(result["module"], "browser_generics");
        assert!(result["native_records_omitted"].as_array().unwrap().iter().any(|record| record == "generic_instantiations"));
    }

    #[test]
    fn wasm_named_cell_roles_keep_checked_limits_and_admission_status() {
        let source = include_str!("../../../tests/syntax_combo/seeds/named-role-verification.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        assert!(!result["runtime"]["fail_closed_runtime_features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|feature| feature == "exact-role-selection-artifact-proof"));
        for invalid in [source.replace("identity: id", "identity: absent"), source.replace("input_scan: 64", "input_scan: 65")] {
            let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
            assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
        }
    }

    #[test]
    fn wasm_named_cell_roles_select_and_read_typed_aliases() {
        let source = include_str!("../../../tests/syntax_combo/seeds/named-role-selection.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        for blocker in ["exact-role-selection-artifact-proof", "cell-data-view-artifact-proof"] {
            assert!(!result["runtime"]["fail_closed_runtime_features"].as_array().unwrap().iter().any(|value| value == blocker));
        }
        let invalid = source.replace("selected.orders", "selected.absent");
        let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
        assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
    }

    #[test]
    fn wasm_named_nested_data_views_preserve_bounds_and_read_only_diagnostics() {
        let source = include_str!("../../../tests/syntax_combo/seeds/named-nested-data-views.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        for blocker in ["nested-values-artifact-proof", "cell-data-view-artifact-proof"] {
            assert!(!result["runtime"]["fail_closed_runtime_features"].as_array().unwrap().iter().any(|value| value == blocker));
        }
        assert!(result.get("typed_semantics").is_none());
        let invalid = source.replace("let messages = input.messages;", "let mut messages = input.messages;");
        let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
        assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
    }

    #[test]
    fn wasm_named_nested_selection_preserves_schema_under_bounded_admission() {
        let source = include_str!("../../../tests/syntax_combo/seeds/named-nested-selection.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        for blocker in ["exact-role-selection-artifact-proof", "nested-values-artifact-proof"] {
            assert!(!result["runtime"]["fail_closed_runtime_features"].as_array().unwrap().iter().any(|value| value == blocker));
        }
        // Browser summaries intentionally omit native operations and fields.
        // Preserve the dynamic/fixed size distinction without those records.
        assert!(result.get("typed_semantics").is_none());
        let types = result["types"].as_array().unwrap();
        assert!(types.iter().find(|ty| ty["name"] == "Order").unwrap()["encoded_size"].is_null());
        assert_eq!(types.iter().find(|ty| ty["name"] == "Refund").unwrap()["encoded_size"], 16);
        let invalid = source.replace("return after.output_index", "return after.data.absent");
        let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
        assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
    }

    #[test]
    fn wasm_mixed_settlement_preserves_named_roles_and_authority_boundary() {
        let source = include_str!("../../../examples/language/batches/mixed_settlement.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        for blocker in ["exact-role-selection-artifact-proof", "cell-data-view-artifact-proof"] {
            assert!(!result["runtime"]["fail_closed_runtime_features"].as_array().unwrap().iter().any(|value| value == blocker));
        }
        let invalid = source.replace("selected.quote.input_count()", "selected.unknown.input_count()");
        let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
        assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
    }

    #[test]
    #[cfg(feature = "language-service")]
    fn wasm_named_role_navigation_preserves_comments_and_range_receivers() {
        let original = include_str!("../../../examples/language/batches/mixed_settlement.cell");
        for receiver in ["selected", "(selected)", "((selected))"] {
            let source = original.replace("selected.quote", &format!("{receiver} /* quote 😀\n remains a role */ .quote"));
            let declaration = source.find("quote: Balance").unwrap();
            let position = |offset: usize| {
                let prefix = &source[..offset];
                (
                    prefix.bytes().filter(|byte| *byte == b'\n').count() as u32,
                    prefix.rsplit('\n').next().unwrap().encode_utf16().count() as u32,
                )
            };
            let (definition_line, definition_character) = position(declaration);
            for (offset, _) in source.match_indices(".quote") {
                let (line, character) = position(offset + 2);
                let result: serde_json::Value =
                    serde_json::from_str(&language_service_json_for_edition(&source, "2027", line, character)).unwrap();
                assert_eq!(result["definition"]["range"]["start"]["line"], definition_line, "{result}");
                assert_eq!(result["definition"]["range"]["start"]["character"], definition_character, "{result}");
                let diagnostics = result["diagnostics"].as_array().unwrap();
                assert!(diagnostics.iter().all(|item| item["severity"] != "Error"), "{result}");
                assert!(
                    !diagnostics.iter().any(|item| item["message"]
                        .as_str()
                        .is_some_and(|message| message.contains("exact-role-selection-artifact-proof"))),
                    "navigation must not report a retired blanket admission warning: {result}"
                );
            }
        }
    }

    #[test]
    #[cfg(feature = "language-service")]
    fn wasm_collection_budget_hover_matches_native_scenarios() {
        let source = include_str!("../../../examples/language/batches/multi_asset_transfer.cell");
        let prefix = &source[..source.find("collections Totals").unwrap() + 13];
        let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
        let character = prefix.rsplit('\n').next().unwrap().encode_utf16().count() as u32;
        let result: serde_json::Value =
            serde_json::from_str(&language_service_json_for_edition(source, "2027", line, character)).unwrap();
        let hover = result["hover"]["contents"].as_str().unwrap();
        assert!(hover.contains("Reserve all members once: 3712 bytes / 4 allocations — fits"), "{hover}");
        assert!(hover.contains("Grow all members incrementally: 7840 bytes / 24 allocations — does not fit"), "{hover}");
        assert!(hover.contains("not a program-path or worst-case proof"), "{hover}");
        let metadata: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(metadata.get("owners").is_none(), "budget explanations must not inflate ordinary metadata");
    }

    #[test]
    fn wasm_named_collections_validate_declarations_and_report_allocation_proof_boundary() {
        let source = include_str!("../../../tests/syntax_combo/seeds/named-collections.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        assert_eq!(result["actions"][0]["name"], "inspect");
        let invalid = source.replace("bytes: 8192", "bytes: 63");
        let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
        assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
        for executable in [
            source.replace("return 0;", "let scratch = Scratch::new();\nreturn 0;"),
            include_str!("../../../tests/syntax_combo/seeds/collections-deduplication.cell").into(),
            include_str!("../../../tests/syntax_combo/seeds/collections-aggregation.cell").into(),
            include_str!("../../../tests/syntax_combo/seeds/collections-records.cell").into(),
            include_str!("../../../tests/syntax_combo/seeds/collections-sorted.cell").into(),
            format!("{source}\nfn count(view: &Scratch) -> u64 {{ return view.pending.len(); }}"),
        ] {
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(&executable, "2027", None)).unwrap();
            assert!(result.get("error").is_none(), "{result}");
            assert!(!result["runtime"]["fail_closed_runtime_features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|feature| feature == "allocated-values-artifact-proof"));
        }
    }

    #[test]
    fn wasm_named_data_shapes_bind_resolved_bounds_under_bounded_admission() {
        let source = include_str!("../../../tests/syntax_combo/seeds/named-data-shapes.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        assert_eq!(result["actions"][0]["params"][0]["ty"], "NestedValues<Vec<u8>, 3, 8, 128>");
        // Resolved compiler references are internal. Browser type positions
        // retain canonical wire text and cannot expose a descriptor object.
        let metadata = cellscript::compile_metadata(source, cellscript::CURRENT_EDITION, None).unwrap();
        let serialized = serde_json::to_value(metadata).unwrap();
        for definition in serialized["types"].as_array().unwrap() {
            for field in definition["fields"].as_array().unwrap() {
                assert!(field["ty"].is_string(), "{field}");
            }
        }
        assert!(!result["runtime"]["fail_closed_runtime_features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "nested-values-artifact-proof"));
        let invalid = source.replace("payload_bytes: 8", "payload_bytes: 257");
        let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
        assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
    }

    #[test]
    fn wasm_nested_helpers_keep_bounds_and_reject_mutating_effects() {
        for source in [
            include_str!("../../../tests/syntax_combo/seeds/named-nested-helpers.cell"),
            include_str!("../../../tests/syntax_combo/seeds/named-derived-helpers.cell"),
        ] {
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
            assert!(result.get("error").is_none(), "{result}");
            assert_eq!(result["actions"][0]["params"][0]["ty"], "NestedValues<Vec<u8>, 3, 8, 128>");
            assert!(!result["runtime"]["fail_closed_runtime_features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|feature| feature == "nested-values-artifact-proof"));
            let invalid = source.replace("fn total(", "#[effect(Mutating)]\nfn total(");
            let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
            assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
        }
    }

    #[test]
    fn wasm_nested_specializations_resolve_qualified_phantom_arguments() {
        let source = include_str!("../../../tests/fixtures/nested_qualified_arguments.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(source, "2027", None)).unwrap();
        assert_eq!(result["error_count"], 0, "{result}");
        assert_eq!(result["metadata"]["module"], "nested_qualified_arguments");
        let invalid = source.replace("Envelope<nested_qualified_arguments::Value>", "Envelope<Other>");
        let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
        assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
    }

    #[test]
    fn wasm_record_migration_preserves_record_bounds_and_readonly_helpers() {
        let source = include_str!("../../../examples/language/batches/record_migration.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        assert_eq!(result["actions"][0]["params"][0]["ty"], "NestedValues<Message, 8, 256, 2280>");
        for blocker in ["nested-values-artifact-proof", "cell-data-view-artifact-proof", "exact-role-selection-artifact-proof"] {
            assert!(!result["runtime"]["fail_closed_runtime_features"].as_array().unwrap().iter().any(|feature| feature == blocker));
        }
        for invalid in [
            source.replace("payload_bytes: 256", "payload_bytes: 257"),
            source.replace("fn same_payload", "#[effect(Mutating)]\nfn same_payload"),
        ] {
            let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
            assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
        }
    }

    #[test]
    fn wasm_cell_view_helpers_keep_source_types_under_bounded_admission() {
        let source = include_str!("../../../examples/language/ckb/typed_cell_predicate.cell");
        {
            let edition = "2027";
            let source = if edition == "2027" { source.replace("verification", "") } else { source.to_owned() };
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(&source, edition, None)).unwrap();
            assert!(result.get("error").is_none(), "{result}");
            assert!(!result["runtime"]["fail_closed_runtime_features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|feature| { feature == "cell-data-view-artifact-proof" }));
            let invalid = source.replace("ckb::input::<Token>(1)", "ckb::output::<Token>(1)");
            let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, edition, None)).unwrap();
            assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
        }
    }

    #[test]
    fn wasm_multi_asset_transfer_retains_allocation_and_cell_read_boundaries() {
        let source = include_str!("../../../examples/language/batches/multi_asset_transfer.cell");
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        assert_eq!(result["actions"][0]["name"], "transfer");
        for blocker in ["allocated-values-artifact-proof", "cell-data-view-artifact-proof"] {
            assert!(!result["runtime"]["fail_closed_runtime_features"].as_array().unwrap().iter().any(|feature| feature == blocker));
        }
        let invalid = source.replace("return true", "totals.incoming.reserve(32)\nreturn true");
        let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, "2027", None)).unwrap();
        assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
    }

    #[test]
    fn wasm_cell_data_views_preserve_bounded_admission_and_diagnostics() {
        let source = include_str!("../../../examples/language/ckb/typed_cell_data.cell");
        {
            let edition = "2027";
            let source = if edition == "2027" { source.replace("verification", "") } else { source.to_owned() };
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(&source, edition, None)).unwrap();
            assert!(result.get("error").is_none(), "{result}");
            let features = result["runtime"]["fail_closed_runtime_features"].as_array().unwrap();
            assert!(!features.iter().any(|feature| feature == "cell-data-view-artifact-proof"));
            assert!(!features.iter().any(|feature| feature == "field-access"));
            assert!(
                !result["runtime"]["fail_closed_obligations"].as_array().unwrap().iter().any(|reason| {
                    reason["feature"] == "cell-data-view-artifact-proof"
                        && reason["detail"].as_str().is_some_and(|detail| detail.contains("strict executable-surface admission"))
                }),
                "{}",
                result["runtime"]["fail_closed_obligations"]
            );
            assert!(result.get("typed_semantics").is_none(), "browser summary must retain its size boundary");
            let invalid = source.replace("let data = input.data;", "let mut data = input.data;");
            let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&invalid, edition, None)).unwrap();
            assert!(report["error_count"].as_u64().unwrap() > 0);
            assert!(report["diagnostics"].as_array().unwrap().iter().any(|diagnostic| {
                diagnostic["message"].as_str().is_some_and(|message| message.contains("mutable aliases are not permitted"))
            }));
        }
    }

    #[test]
    fn wasm_summary_exposes_deferred_runtime_in_locks_and_helpers() {
        let fixtures = [
            (
                "lock:unlock",
                "module deferred_digest;\npub lock unlock() {  let value = env::sighash_all(source::group_input(0)); return value == value; }\n",
            ),
            (
                "fn:digest",
                "module deferred_digest;\npub fn digest() -> Hash { return env::sighash_all(source::group_input(0)); }\n",
            ),
            (
                "fn:digest",
                "module deferred_digest;\npub fn digest() -> Hash { return env::sighash_all(source::group_input(0)); }\npub lock unlock() {  let value = digest(); return value == value; }\n",
            ),
        ];
        {
            let edition = "2027";
            for (scope, source) in fixtures {
                let source = if edition == "2027" { source.replace("verification", "") } else { source.to_string() };
                let metadata =
                    cellscript::compile_metadata(&source, edition.parse().unwrap(), None).expect("audit metadata remains available");
                let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(&source, edition, None)).unwrap();
                assert!(result.get("error").is_none(), "{result}");
                assert_eq!(result["actions"], serde_json::json!([]), "the module warning must not depend on actions");
                assert_eq!(
                    result["runtime"]["fail_closed_runtime_features"],
                    serde_json::json!(metadata.runtime.fail_closed_runtime_features)
                );
                assert!(result["runtime"]["fail_closed_runtime_features"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|feature| feature == "ckb-sighash-all-deferred"));
                let obligation = metadata
                    .runtime
                    .verifier_obligations
                    .iter()
                    .find(|obligation| {
                        obligation.scope == scope
                            && obligation.feature == "ckb-sighash-all-deferred"
                            && obligation.status == "fail-closed"
                    })
                    .expect("shared metadata must explain the deferred operation");
                assert!(result["runtime"]["fail_closed_obligations"].as_array().unwrap().iter().any(|reason| {
                    reason["scope"] == scope && reason["feature"] == obligation.feature && reason["detail"] == obligation.detail
                }));
                assert!(result.get("typed_semantics").is_none());
                assert!(result["runtime"].get("proof_plan").is_none());

                let report: serde_json::Value =
                    serde_json::from_str(&compile_metadata_json_diagnostics(&source, edition, None)).unwrap();
                assert_eq!(report["error_count"], 0);
                assert_eq!(report["metadata"]["runtime"], result["runtime"]);
            }
        }
    }

    #[test]
    fn wasm_summary_exposes_the_bounded_zero_lock_signing_domain() {
        let source = r#"
module browser_sighash;

pub action inspect() -> u64 {
    let digest = env::sighash_all_zero_lock(4, 8, 4, 4096);
    return 0;
}
"#;
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "unexpected wasm compile error: {result}");
        assert_eq!(result["metadata_schema_version"], cellscript::METADATA_SCHEMA_VERSION);
        assert_eq!(result["runtime"]["fail_closed_runtime_features"], serde_json::json!([]));
        let domain = &result["runtime"]["signing_message_domains"][0];
        assert_eq!(domain["contract"], "cellscript-ckb-sighash-all-zero-lock-v1");
        assert_eq!(domain["scope_kind"], "action");
        assert_eq!(domain["scope_name"], "inspect");
        assert_eq!(domain["digest_type"], "SighashAllDigest");
        assert_eq!(domain["max_group_inputs"], 4);
        assert_eq!(domain["max_inputs"], 8);
        assert_eq!(domain["max_extra_witnesses"], 4);
        assert_eq!(domain["max_witness_bytes"], 4096);
    }

    fn group_metadata(source: &str, action: &str) -> serde_json::Value {
        let manifest = format!(
            r#"
[package]
name = "preview"
version = "0.1.0"
edition = "2027"

[[artifacts]]
name = "token"
context = {{ kind = "type-group" }}
bindings = "group-relative"
coverage = "fixed-group"
layout = "Token"
dispatch = "single-entry"
entry = "{action}"
"#
        );
        let sources = serde_json::json!([
            { "path": "Cell.toml", "source": manifest, "role": "manifest" },
            { "path": "main.cell", "source": source },
        ]);
        let report: serde_json::Value =
            serde_json::from_str(&compile_metadata_json_sources(&sources.to_string(), "main.cell", "2027", None)).unwrap();
        assert_eq!(report["error_count"], 0, "{report}");
        report["metadata"].clone()
    }

    #[test]
    fn wasm_accepts_the_bounded_edition_2027_type_script_surface() {
        let source = r#"
module demo;
pub resource Token has store, replace, relock { owner: Address, amount: u64, }
pub action transfer(
        input token: Token,
        witness recipient: Address,
        output next: Token,
    ) {
        require token.amount > 0;
        replace token -> next {
            data { owner = same, amount = same, };
            type_script = same;
            lock = exact(recipient);
            capacity = same;
        }
    }
"#;
        let result = group_metadata(source, "transfer");
        assert_eq!(result["edition"], "2027", "{result}");
        assert_eq!(result["actions"][0]["name"], "transfer");
        let typed_source =
            source.replace("recipient: Address", "recipient: ScriptHash").replace("exact(recipient)", "exact_hash(recipient)");
        let typed = group_metadata(&typed_source, "transfer");
        assert_eq!(typed["actions"][0]["name"], "transfer", "{typed}");

        #[cfg(feature = "language-service")]
        {
            let language: serde_json::Value = serde_json::from_str(&language_service_json_for_edition(source, "2027", 3, 0)).unwrap();
            assert_eq!(language["diagnostics"].as_array().map(Vec::len), Some(0));
            assert!(language["completions"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["label"] == "action (Cell roles)")));
            assert!(!language["completions"].as_array().is_some_and(|items| items.iter().any(|item| item["label"] == "pool")));
            // Disposition keywords belong inside the entry body, not at the
            // top-level declaration position used above.
            let line = source.lines().position(|line| line.trim_start().starts_with("replace ")).unwrap() as u32;
            let language: serde_json::Value =
                serde_json::from_str(&language_service_json_for_edition(source, "2027", line, 15)).unwrap();
            assert_eq!(language["diagnostics"].as_array().map(Vec::len), Some(0));
            assert!(language["completions"].as_array().is_some_and(|items| items.iter().any(|item| item["label"] == "pool")));
            assert!(language["completions"].as_array().is_some_and(|items| items.iter().any(|item| item["label"] == "audit")));
        }
    }

    #[test]
    fn wasm_accepts_checked_pool_and_metadata_only_audit_source() {
        let source = r#"
module demo;
pub resource Token has store, create, consume { owner: Address, amount: u64, }
pub action merge(
        input left: Token,
        input right: Token,
        witness recipient: Address,
        output merged: Token,
    ) {
        require left.amount > 0;
        audit settlement_policy { expected_evidence = external_policy(recipient); }
        pool value_flow {
            inputs { left, right };
            outputs { merged };
            data { owner { merged = recipient, }, amount = conserve, };
            lock { merged = exact(recipient), };
        }
    }
"#;
        let result = group_metadata(source, "merge");
        assert_eq!(result["edition"], "2027", "{result}");
        assert_eq!(result["actions"][0]["name"], "merge");
    }

    #[test]
    fn wasm_accepts_the_bounded_edition_2027_lock_script_surface() {
        let legacy_source = r#"
module demo;
pub resource Vault has store { owner: Address, }
lock_script unlock(
        protected vault: Vault,
        lock_args owner: Address,
        witness claimed_owner: Address,
    ) {
        require vault.owner == owner;
        require claimed_owner == owner;
        true
    }
"#;
        let rejected: serde_json::Value =
            serde_json::from_str(&compile_metadata_json_diagnostics(legacy_source, "2027", None)).unwrap();
        assert_eq!(rejected["diagnostics"][0]["code"], "E1032", "{rejected}");
        let source = legacy_source.replacen("lock_script unlock", "lock unlock", 1);
        let manifest = r#"
[package]
name = "lock-example"
version = "0.1.0"
edition = "2027"
[[artifacts]]
name = "vault-lock"
context = { kind = "lock-group" }
bindings = "group-relative"
coverage = "authorization-only"
dispatch = "single-entry"
entry = "unlock"
"#;
        let sources = serde_json::json!([
            { "path": "Cell.toml", "source": manifest, "role": "manifest" },
            { "path": "main.cell", "source": source },
        ]);
        let report: serde_json::Value =
            serde_json::from_str(&compile_metadata_json_sources(&sources.to_string(), "main.cell", "2027", None)).unwrap();
        assert_eq!(report["error_count"], 0, "{report}");
        let result = &report["metadata"];
        assert_eq!(result["edition"], "2027", "{result}");

        #[cfg(feature = "language-service")]
        {
            let language: serde_json::Value = serde_json::from_str(&language_service_json_for_edition(&source, "2027", 3, 0)).unwrap();
            assert_eq!(language["diagnostics"].as_array().map(Vec::len), Some(0));
            assert!(language["completions"].as_array().is_some_and(|items| items.iter().any(|item| item["label"] == "lock")));
        }
    }

    #[test]
    fn wasm_accepts_the_edition_2027_typed_since_surface() {
        let source = r#"
module demo;

pub resource Token has store { amount: u64, }

pub action inspect() -> bool {

        let input = ckb::input::<Token>(0);
        let decoded = ckb::since_decode(input.since);
        let block = ckb::since_absolute_block(42);
        let timestamp = ckb::since_relative_timestamp(3600);
        let duration = ckb::epoch_duration(5);
        let header = ckb::header_dep(0);
        let next_epoch = ckb::epoch_add(header.epoch_number, duration);
        let transaction_hash = ckb::transaction_hash();
        return (ckb::since_metric(decoded) <= 2)
            && (ckb::since_to_raw(block) == 42)
            && (ckb::since_to_raw(timestamp) == 13835058055282167312)
            && (ckb::epoch_duration_to_u64(duration) == 5)
            && (ckb::epoch_number_to_u64(next_epoch) >= 5)
            && (ckb::block_number_to_u64(header.block_number) >= 0)
            && (ckb::timestamp_millis_to_u64(header.timestamp) >= 0)
            && (transaction_hash != Hash::zero());
}
"#;
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, "2027", None)).unwrap();
        assert!(result.get("error").is_none(), "unexpected wasm compile error: {result}");
        assert_eq!(result["edition"], "2027", "{result}");
        assert_eq!(result["target_profile"]["since_abi"], "ckb-since-rfc0017-typed-v1");
        let features = result["actions"][0]["ckb_runtime_features"].as_array().expect("runtime features");
        for expected in ["ckb-header-epoch-number", "ckb-header-block-number", "ckb-header-timestamp-millis", "ckb-transaction-hash"] {
            assert!(features.iter().any(|feature| feature == expected), "missing {expected}: {result}");
        }
    }

    #[test]
    fn wasm_diagnostics_expose_legacy_temporal_migration_warnings() {
        let source = "module legacy_time;\npub action inspect() -> u64 {  return env::current_timepoint(); }\n";
        let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(source, "2027", None)).unwrap();
        assert_eq!(result["error_count"], 0);
        assert_eq!(result["warning_count"], 1);
        assert_eq!(result["diagnostics"][0]["severity"], "warning");
        assert_eq!(result["diagnostics"][0]["code"], "W3012");
        assert!(result["diagnostics"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("ckb::epoch_number_to_u64(ckb::header_dep(0).epoch_number)")));
    }

    #[test]
    fn integer_patterns_browser_agrees_on_signed_range_and_duplicates() {
        let source = "module codes; pub action select(witness x:i32) -> u64 { match x { -2147483648 | -7 => 1, _ => 0, } }";
        for (literal, valid) in [("-2147483648", true), ("-2147483649", false), ("-7", false)] {
            let text = source.replace("-2147483648", literal);
            let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&text, "2027", None)).unwrap();
            assert_eq!(report["error_count"] == 0, valid, "{report}");
            assert_eq!(report["metadata"].is_object(), valid);
        }
    }

    #[test]
    fn wasm_bare_spawn_rejects_but_resolved_user_spawn_compiles() {
        let source = "module spawn_boundary;\npub action verify() -> u64 {  return spawn(\"child\"); }";
        {
            let edition = "2027";
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(source, edition, None)).unwrap();
            assert!(result["metadata"].is_null());
            assert_eq!(result["error_count"], 1);
            assert_eq!(result["diagnostics"][0]["code"], "E1021");
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(source, edition, None)).unwrap();
            assert!(result["error"].as_str().is_some_and(|message| message.contains("manifest-bound CellDep spawn")));
            let shadow =
                "module spawn_boundary;\npub fn spawn(value: u64) -> u64 { return value; }\npub action verify() -> u64 {  return spawn(7); }";
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(shadow, edition, None)).unwrap();
            assert_eq!(result["error_count"], 0);
            assert!(result["metadata"].is_object());
        }
    }

    #[test]
    fn wasm_byte_string_eof_diagnostics_preserve_codes_and_unicode_source_offsets() {
        let prefix = "// π🙂\nmodule byte_boundary;\npub action inspect() -> u64 {  /* π🙂 */ let payload = ";
        {
            let edition = "2027";
            for tail in ["b\"unfinished", "b\"unfinished\\"] {
                let source = format!("{prefix}{tail}");
                let expected = cellscript::lexer::lex(&source).unwrap_err();
                let sources = serde_json::json!([{ "path": "main.cell", "source": source }]).to_string();
                for encoded in [
                    compile_metadata_json_diagnostics(&source, edition, None),
                    compile_metadata_json_sources(&sources, "main.cell", edition, None),
                ] {
                    let result: serde_json::Value = serde_json::from_str(&encoded).unwrap();
                    assert!(result["metadata"].is_null(), "{result}");
                    assert_eq!(result["error_count"], 1, "{result}");
                    let diagnostic = &result["diagnostics"][0];
                    assert_eq!(diagnostic["code"].as_str(), expected.code.as_deref());
                    assert_eq!(diagnostic["range"]["start"]["offset"], expected.span.start);
                    assert_eq!(diagnostic["range"]["end"]["offset"], expected.span.end);
                    assert_eq!(diagnostic["range"]["start"]["line"], expected.span.line);
                    assert_eq!(diagnostic["range"]["start"]["column"], expected.span.column);
                }
                let result: serde_json::Value = serde_json::from_str(&compile_metadata_json(&source, edition, None)).unwrap();
                assert!(result["error"].as_str().is_some_and(|message| message.contains("unterminated byte string")), "{result}");
            }
            let valid = format!("{prefix}b\"\\x2A\"; require payload[0] == 42; return 0; }}");
            let result: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&valid, edition, None)).unwrap();
            assert_eq!(result["error_count"], 0, "{result}");
            assert!(result["metadata"].is_object(), "{result}");
        }
    }

    #[test]
    fn wasm_single_source_entrypoints_reject_oversized_input() {
        let source = " ".repeat(cellscript::MAX_SOURCE_BYTES + 1);
        let compile: serde_json::Value = serde_json::from_str(&compile_metadata_json(&source, "2027", None)).unwrap();
        assert!(compile["error"].as_str().is_some_and(|message| message.contains("source exceeds")));

        // The single-source diagnostic entry takes the same input and relies on
        // the same first lexer step, so it is bounded by the same limit.
        let diagnostics: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(&source, "2027", None)).unwrap();
        assert_eq!(diagnostics["error_count"], 1, "{diagnostics}");
        assert!(diagnostics["metadata"].is_null(), "{diagnostics}");
        assert!(diagnostics["diagnostics"][0]["message"].as_str().is_some_and(|message| message.contains("source exceeds")));

        #[cfg(feature = "language-service")]
        {
            let language: serde_json::Value = serde_json::from_str(&language_service_json(&source, 0, 0)).unwrap();
            assert!(language["error"].as_str().is_some_and(|message| message.contains("source exceeds")));
        }
    }

    #[test]
    fn wasm_multi_source_entrypoint_rejects_oversized_json_before_parsing_it() {
        let oversized = serde_json::json!([{ "path": "a.cell", "source": "x".repeat(MAX_SOURCE_SET_JSON_BYTES) }]).to_string();
        let result: serde_json::Value =
            serde_json::from_str(&compile_metadata_json_sources(&oversized, "a.cell", "2027", None)).unwrap();
        assert_eq!(result["error_count"], 1, "{result}");
        assert!(result["metadata"].is_null(), "{result}");
        assert!(result["diagnostics"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("source set JSON exceeds the") && message.contains("byte WASM input limit")));
    }

    #[test]
    fn wasm_instance_handles_preserve_nominal_types_and_reject_old_handle_substitution() {
        let source = "module consumer;\nuse documents::Document;\npub action observe(witness handle: InstanceScriptHandle<documents>) {  ckb::require_instance_script_participant_from_args(ckb::cell_dep(0), handle, ckb::input::<Document>(0)) }\n";
        let compile = |source: &str| -> serde_json::Value {
            let sources = serde_json::json!([
                {"path": "consumer.cell", "source": source},
                {"path": "documents.cell", "source": "module documents;\npub resource Document has store { serial: u64, }\n", "role": "library"}
            ]);
            serde_json::from_str(&compile_metadata_json_sources(&sources.to_string(), "consumer.cell", "2027", None)).unwrap()
        };
        let admitted = compile(source);
        assert_eq!(admitted["error_count"], 0, "{admitted}");
        assert_eq!(admitted["metadata"]["actions"][0]["params"][0]["ty"], "InstanceScriptHandle<documents>");
        assert!(admitted["metadata"].get("typed_semantics").is_none(), "browser summary must remain bounded");
        for changed in [
            source.replace("InstanceScriptHandle<documents>", "ScriptHandle<documents>"),
            source.replace("ckb::input::<Document>(0)", "ckb::cell_dep(0)"),
        ] {
            let rejected = compile(&changed);
            assert!(rejected["error_count"].as_u64().unwrap() > 0, "{rejected}");
            assert!(
                rejected["diagnostics"].as_array().unwrap().iter().any(|diagnostic| diagnostic["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("InstanceScriptHandle<module>"))),
                "{rejected}"
            );
        }
    }

    #[test]
    fn wasm_multi_source_entrypoint_rejects_aggregate_source_budget() {
        let half = cellscript::MAX_SOURCE_BYTES / 2 + 1;
        let sources = serde_json::json!([
            { "path": "a.cell", "source": " ".repeat(half) },
            { "path": "b.cell", "source": " ".repeat(half) }
        ])
        .to_string();
        let result: serde_json::Value =
            serde_json::from_str(&compile_metadata_json_sources(&sources, "a.cell", "2027", None)).unwrap();
        assert!(result["diagnostics"][0]["message"].as_str().is_some_and(|message| message.contains("source set exceeds")));
    }

    #[test]
    fn wasm_framed_reads_check_literals_without_exporting_signing_sites() {
        let source = include_str!("../../../tests/syntax_combo/seeds/framed-transaction.cell");
        let metadata = cellscript::compile_metadata(source, cellscript::CURRENT_EDITION, None).unwrap();
        assert!(metadata.runtime.signing_transcripts.is_empty());
        let rejected = include_str!("../../../tests/syntax_combo/seeds/framed-transaction-reject.cell");
        let error = cellscript::compile_metadata(rejected, cellscript::CURRENT_EDITION, None).unwrap_err();
        assert!(error.message.contains("literal raw, u32-le or u64-le frame"), "{error}");
    }

    #[test]
    fn wasm_summary_rejects_native_proof_and_provenance_records() {
        let source = "module boundary;\npub action inspect() -> u64 {  return 0; }";
        let base = cellscript::compile_metadata(source, cellscript::CURRENT_EDITION, None).unwrap();
        assert_eq!(base.runtime.proof_plan_soundness, cellscript::ProofPlanSoundnessReport::default());
        let access = cellscript::CkbRuntimeAccessMetadata {
            operation: "cell-data-bytes32".into(),
            syscall: "LOAD_CELL_DATA".into(),
            source: "Input".into(),
            binding: "input".into(),
            provenance: cellscript::CkbRuntimeAccessProvenanceMetadata {
                index: cellscript::CkbRuntimeScalarProvenanceMetadata { kind: "static".into(), value: Some(0), ..Default::default() },
                ..Default::default()
            },
        };
        let mut module_access = base.clone();
        module_access.runtime.ckb_runtime_accesses.push(access.clone());
        let mut action_access = base.clone();
        action_access.actions[0].ckb_runtime_accesses.push(access.clone());
        let mut paired_access = action_access.clone();
        paired_access.runtime.ckb_runtime_accesses.push(access);
        let mut claimed_proof = base.clone();
        claimed_proof.runtime.proof_plan_soundness.status = "passed".into();
        let mut typed_record = base.clone();
        typed_record.typed_semantics.schema = "cellscript-typed-semantics-v1".into();
        let mut native_vm = base.clone();
        native_vm.runtime.vm_target = "ckb-vm".into();
        let with_transcript = |domain: serde_json::Value| {
            let mut claimed = base.clone();
            claimed.runtime.signing_transcripts.push(
                serde_json::from_value(serde_json::json!({
                    "kind":"packed","profile":"cellscript-packed-transaction-blake2b-256-v1","entry":"inspect","block":0,"operation":1,
                    "offsets":1,"lengths":2,"prefix":3,"suffix":4,"personalization":domain,"digest":6,"frames":[],
                    "constraints":{
                        "offsets":{"kind":"dynamic"},"lengths":{"kind":"dynamic"},
                        "prefix":{"kind":"dynamic"},"suffix":{"kind":"dynamic"},"personalization":{"kind":"dynamic"}
                    }
                }))
                .unwrap(),
            );
            claimed
        };
        let local = with_transcript(serde_json::json!({"kind":"local","id":5}));
        let fixed = with_transcript(serde_json::json!({"kind":"ckb-default-hash"}));
        for changed in [module_access, action_access, paired_access, claimed_proof, typed_record, native_vm, local, fixed] {
            let error = cellscript::validate_compile_metadata(&changed, cellscript::ArtifactFormat::RiscvAssembly).unwrap_err();
            assert!(error.message.contains("browser metadata cannot carry native proof or provenance records"), "{error}");
        }
    }

    #[test]
    fn wasm_trusted_delegation_still_requires_an_authenticated_manifest() {
        let source = "module unbound;\npub action inspect() -> u64 { \nckb::trusted_exec_cell_dep_u8_args(0, Hash::zero(), 0, 0, 0, 0, 0);\nreturn 0; }";
        {
            let edition = "2027";
            let report: serde_json::Value = serde_json::from_str(&compile_metadata_json_diagnostics(source, edition, None)).unwrap();
            assert!(report["error_count"].as_u64().unwrap() > 0, "{report}");
            assert!(
                report["diagnostics"].as_array().unwrap().iter().any(|item| {
                    item["code"] == "E2113"
                        && item["message"].as_str().is_some_and(|message| message.contains("no exact Cell.toml binding"))
                }),
                "{report}"
            );
        }
    }
}
