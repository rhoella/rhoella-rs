//! `rhoella-mcp` — the Model Context Protocol server over the Rust core
//! (rhoella/rhoella-rs#144).
//!
//! JSON-RPC 2.0 over stdin/stdout, newline-delimited JSON messages (the
//! MCP stdio transport), with only `std` and `serde_json`. Two protocol
//! revisions are served:
//!
//! * **2026-07-28** — the stateless revision: no `initialize`
//!   handshake; every request carries its protocol version in
//!   `params._meta["io.modelcontextprotocol/protocolVersion"]` and
//!   `io.modelcontextprotocol/clientCapabilities`; results carry
//!   `resultType: "complete"` and the server's identity in
//!   `_meta["io.modelcontextprotocol/serverInfo"]`; `tools/list` is
//!   cacheable (`ttlMs`, `cacheScope`); `server/discover` advertises the
//!   supported versions and capabilities; an unsupported version is
//!   `-32022` (`UnsupportedProtocolVersionError`) with
//!   `data: {supported, requested}`.
//! * **2025-11-25 and earlier** — the classic `initialize` →
//!   `notifications/initialized` handshake (the protocol version is
//!   negotiated in the `initialize` response) with the classic result
//!   shapes, and `ping`.
//!
//! Neither revision implements the 2026-only `subscriptions/listen`,
//! tasks or MRTR: the server is stateless and answers each request
//! whole. See `docs/mcp.md`.

use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;

use serde_json::{json, Map, Value};

/// The server identity reported in `serverInfo` / result `_meta`.
pub const SERVER_NAME: &str = "rhoella-mcp";

/// The stateless MCP revision (2026-07-28): no `initialize` handshake.
pub const MODERN_PROTOCOL_VERSION: &str = "2026-07-28";

/// The classic handshake revisions accepted in `initialize` (newest
/// first — the first entry is our fallback when the client asks for a
/// version we do not know).
pub const CLASSIC_PROTOCOL_VERSIONS: [&str; 4] = [
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

/// The tools, in deterministic order (the issue's order: the spec asks
/// servers to return `tools/list` deterministically for client caches).
pub const TOOL_NAMES: [&str; 12] = [
    "rhoella_lint",
    "rhoella_validate",
    "rhoella_format",
    "rhoella_extract",
    "rhoella_segment",
    "rhoella_collate",
    "rhoella_transliterate",
    "rhoella_convert_unit",
    "rhoella_qa",
    "rhoella_diff",
    "rhoella_cldr_verify",
    "rhoella_conformance",
];

const INSTRUCTIONS: &str = "Rhoella's localization engine: lint, validate, format and extract Fluent (FTL) resources; QA a translation catalog against its source and diff two catalog versions; segment text (UAX #29 / UAX #14); collate strings (UCA with CLDR tailorings); transliterate (CLDR transforms); convert units; verify and describe the sealed rhoella-cldr data package. Tools return JSON text and never write files. Set the CLDR package with --cldr PATH, RHOELLA_CLDR_DATA, or the cldrPath argument of rhoella_validate.";

/// The cache TTL hint for `tools/list` (static per server version).
const TOOLS_TTL_MS: u64 = 3_600_000;

// JSON-RPC error codes (JSON-RPC 2.0 + the MCP allocation).
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;

fn server_info() -> Value {
    json!({"name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION")})
}

fn all_protocol_versions() -> Vec<&'static str> {
    let mut versions = vec![MODERN_PROTOCOL_VERSION];
    versions.extend(CLASSIC_PROTOCOL_VERSIONS);
    versions
}

// --- JSON-RPC over stdio --------------------------------------------------------

/// Read one newline-delimited JSON-RPC message. `Ok(None)` at end of
/// input; `Ok(Some(Err(reason)))` for a non-empty line that is not
/// JSON (answered with a ParseError); blank lines are skipped.
pub fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Result<Value, String>>> {
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        return Ok(Some(
            serde_json::from_str::<Value>(trimmed).map_err(|error| error.to_string()),
        ));
    }
}

/// Write one newline-delimited JSON-RPC message and flush.
pub fn write_message<W: Write>(writer: &mut W, message: &Value) -> io::Result<()> {
    let body = serde_json::to_string(message)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    writer.write_all(body.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// Serve one MCP session on `reader`/`writer` until the end of input.
/// Returns the process exit code (0 on a clean end of input).
pub fn serve<R: BufRead, W: Write>(mut reader: R, mut writer: W) -> i32 {
    let mut server = Server::new();
    loop {
        match read_message(&mut reader) {
            Ok(Some(Ok(message))) => {
                for outgoing in server.handle(&message) {
                    if write_message(&mut writer, &outgoing).is_err() {
                        return 0;
                    }
                }
            }
            Ok(Some(Err(reason))) => {
                let response = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": {"code": PARSE_ERROR, "message": format!("Parse error: {reason}")},
                });
                if write_message(&mut writer, &response).is_err() {
                    return 0;
                }
            }
            Ok(None) => return 0,
            Err(_) => return 1,
        }
    }
}

/// Run the MCP server on stdin/stdout (the `rhoella-mcp` binary).
pub fn run_stdio() -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = BufWriter::new(stdout.lock());
    serve(reader, writer)
}

// --- the server -----------------------------------------------------------------

struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }

    fn invalid_params(message: impl Into<String>) -> RpcError {
        RpcError::new(INVALID_PARAMS, message)
    }

    fn method_not_found(method: &str) -> RpcError {
        RpcError::new(METHOD_NOT_FOUND, format!("Method not found: {method}"))
    }
}

fn error_response(id: Value, code: i64, message: String, data: Option<Value>) -> Value {
    let mut error = Map::new();
    error.insert("code".to_string(), json!(code));
    error.insert("message".to_string(), json!(message));
    if let Some(data) = data {
        error.insert("data".to_string(), data);
    }
    json!({"jsonrpc": "2.0", "id": id, "error": Value::Object(error)})
}

/// The protocol version a request carries inline in
/// `params._meta["io.modelcontextprotocol/protocolVersion"]` (the
/// 2026-07-28 stateless negotiation). `None` selects the classic
/// `initialize` handshake.
fn inline_protocol_version(params: &Value) -> Option<&str> {
    params
        .get("_meta")
        .and_then(|meta| meta.get("io.modelcontextprotocol/protocolVersion"))
        .and_then(Value::as_str)
}

/// Add the 2026-07-28 result fields: `resultType: "complete"` and the
/// server identity in `_meta`.
fn modern_result(mut result: Value) -> Value {
    if let Some(object) = result.as_object_mut() {
        object.insert("resultType".to_string(), json!("complete"));
        object.insert(
            "_meta".to_string(),
            json!({"io.modelcontextprotocol/serverInfo": server_info()}),
        );
    }
    result
}

/// Add the cacheable-result fields (`ttlMs`, `cacheScope`) of the
/// 2026-07-28 revision.
fn cacheable(mut result: Value) -> Value {
    if let Some(object) = result.as_object_mut() {
        object.insert("ttlMs".to_string(), json!(TOOLS_TTL_MS));
        object.insert("cacheScope".to_string(), json!("public"));
    }
    result
}

/// The MCP server state. `handle` takes one decoded JSON-RPC message and
/// returns the messages to send back, so the protocol can be driven
/// in-process by tests as well as over stdio.
pub struct Server {
    initialized: bool,
    classic_version: Option<String>,
}

impl Default for Server {
    fn default() -> Self {
        Server::new()
    }
}

impl Server {
    pub fn new() -> Server {
        Server {
            initialized: false,
            classic_version: None,
        }
    }

    /// Whether a classic `initialize` request has succeeded (always
    /// true in practice: the tool requests need no session state).
    pub fn initialized(&self) -> bool {
        self.initialized
    }

    /// The protocol version negotiated by a classic `initialize`.
    pub fn classic_version(&self) -> Option<&str> {
        self.classic_version.as_deref()
    }

    /// Handle one decoded JSON-RPC message; returns the messages to
    /// emit, in order (notifications emit nothing).
    pub fn handle(&mut self, message: &Value) -> Vec<Value> {
        let Some(object) = message.as_object() else {
            return vec![error_response(
                Value::Null,
                INVALID_REQUEST,
                "Invalid Request: a JSON-RPC message must be an object".to_string(),
                None,
            )];
        };
        let id = object.get("id").cloned();
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            // A response from the client, or a malformed message with an
            // id and no result/error.
            return match (id, object.contains_key("result"), object.contains_key("error")) {
                (Some(id), false, false) => vec![error_response(
                    id,
                    INVALID_REQUEST,
                    "Invalid Request: missing method".to_string(),
                    None,
                )],
                _ => Vec::new(),
            };
        };
        let params = object.get("params").cloned().unwrap_or(Value::Null);
        let Some(id) = id else {
            // Notifications (notifications/initialized, notifications/cancelled, ...)
            // need no reply.
            return Vec::new();
        };
        match self.request(method, &params) {
            Ok(result) => vec![json!({"jsonrpc": "2.0", "id": id, "result": result})],
            Err(error) => vec![error_response(id, error.code, error.message, error.data)],
        }
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, RpcError> {
        let modern = match inline_protocol_version(params) {
            Some(version) if version == MODERN_PROTOCOL_VERSION => true,
            Some(version) if CLASSIC_PROTOCOL_VERSIONS.contains(&version) => false,
            Some(version) => {
                return Err(RpcError {
                    code: UNSUPPORTED_PROTOCOL_VERSION,
                    message: format!("Unsupported protocol version: {version}"),
                    data: Some(json!({
                        "supported": all_protocol_versions(),
                        "requested": version,
                    })),
                });
            }
            None => false,
        };
        match method {
            // Discovery (2026-07-28): always answered in the modern
            // result shape — clients may call it before any other
            // request, including as a backward-compatibility probe on
            // stdio.
            "server/discover" => {
                let result = json!({
                    "supportedVersions": all_protocol_versions(),
                    "capabilities": {"tools": {}},
                    "instructions": INSTRUCTIONS,
                });
                Ok(cacheable(modern_result(result)))
            }
            "initialize" => {
                if modern {
                    // The 2026-07-28 revision removed the handshake.
                    return Err(RpcError::method_not_found(method));
                }
                self.initialize(params)
            }
            "ping" => {
                if modern {
                    return Err(RpcError::method_not_found(method));
                }
                Ok(json!({}))
            }
            "tools/list" => {
                let mut result = json!({"tools": tool_definitions()});
                if modern {
                    result = cacheable(modern_result(result));
                }
                Ok(result)
            }
            "tools/call" => self.tools_call(params, modern),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn initialize(&mut self, params: &Value) -> Result<Value, RpcError> {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("initialize requires a string protocolVersion"))?;
        let negotiated = if CLASSIC_PROTOCOL_VERSIONS.contains(&requested) {
            requested
        } else {
            CLASSIC_PROTOCOL_VERSIONS[0]
        };
        self.initialized = true;
        self.classic_version = Some(negotiated.to_string());
        Ok(json!({
            "protocolVersion": negotiated,
            "capabilities": {"tools": {}},
            "serverInfo": server_info(),
            "instructions": INSTRUCTIONS,
        }))
    }

    fn tools_call(&self, params: &Value, modern: bool) -> Result<Value, RpcError> {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err(RpcError::invalid_params(
                "tools/call requires a string 'name'",
            ));
        };
        if !TOOL_NAMES.contains(&name) {
            return Err(RpcError::invalid_params(format!("Unknown tool: {name}")));
        }
        let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
        let (text, is_error) = call_tool(name, &arguments);
        let mut result = json!({
            "content": [{"type": "text", "text": text}],
            "isError": is_error,
        });
        if modern {
            result = modern_result(result);
        }
        Ok(result)
    }
}

// --- tool arguments ---------------------------------------------------------------

enum ToolError {
    /// An invalid tool argument (missing or mistyped): reported as
    /// `Invalid arguments for tool {name}: {detail}` with `isError: true`.
    Args(String),
    /// An execution error (an unreadable file, a CLDR or conversion
    /// error): reported verbatim with `isError: true`.
    Failed(String),
}

struct ToolResponse {
    payload: Value,
    is_error: bool,
}

impl ToolResponse {
    fn ok(payload: Value) -> ToolResponse {
        ToolResponse {
            payload,
            is_error: false,
        }
    }

    fn error(payload: Value) -> ToolResponse {
        ToolResponse {
            payload,
            is_error: true,
        }
    }
}

fn failed(error: impl std::fmt::Display) -> ToolError {
    ToolError::Failed(error.to_string())
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn optional_string(args: &Map<String, Value>, key: &str) -> Result<Option<String>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(ToolError::Args(format!(
            "property '{key}' must be a string"
        ))),
    }
}

fn required_string(args: &Map<String, Value>, key: &str) -> Result<String, ToolError> {
    match optional_string(args, key)? {
        Some(value) => Ok(value),
        None => Err(ToolError::Args(format!(
            "Missing required property '{key}'"
        ))),
    }
}

fn optional_number_or_string(
    args: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(Value::Number(number)) => Ok(Some(number.to_string())),
        Some(_) => Err(ToolError::Args(format!(
            "property '{key}' must be a string or a number"
        ))),
    }
}

fn optional_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(ToolError::Args(format!(
            "property '{key}' must be a boolean"
        ))),
    }
}

fn optional_string_array(
    args: &Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<String>>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match item {
                    Value::String(text) => out.push(text.clone()),
                    _ => {
                        return Err(ToolError::Args(format!(
                            "{key}[{index}] must be a string"
                        )))
                    }
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(ToolError::Args(format!(
            "property '{key}' must be an array of strings"
        ))),
    }
}

// --- sources ----------------------------------------------------------------------

struct SourceInput {
    label: String,
    text: String,
}

fn resolve_source_entry(
    object: &Map<String, Value>,
    numbered: Option<usize>,
) -> Result<SourceInput, ToolError> {
    let source = optional_string(object, "source")?;
    let path = optional_string(object, "path")?;
    match (source, path) {
        (Some(text), None) => {
            let label = match numbered {
                Some(index) => format!("<source:{}>", index + 1),
                None => "<source>".to_string(),
            };
            Ok(SourceInput { label, text })
        }
        (None, Some(path)) => {
            let text = std::fs::read_to_string(&path)
                .map_err(|error| ToolError::Failed(format!("Cannot read {path}: {error}")))?;
            Ok(SourceInput { label: path, text })
        }
        (Some(_), Some(_)) => Err(ToolError::Args(
            "give either 'source' or 'path', not both".to_string(),
        )),
        (None, None) => Err(ToolError::Args(
            "Missing required property 'source' or 'path'".to_string(),
        )),
    }
}

/// Resolve the tool's source inputs: `source`/`path` (one resource) or
/// `sources` (an array of `{source}` / `{path}` items) — or both.
fn resolve_sources(args: &Map<String, Value>) -> Result<Vec<(String, String)>, ToolError> {
    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(list) = args.get("sources") {
        if !list.is_null() {
            let Some(array) = list.as_array() else {
                return Err(ToolError::Args(
                    "property 'sources' must be an array".to_string(),
                ));
            };
            for (index, item) in array.iter().enumerate() {
                let Some(object) = item.as_object() else {
                    return Err(ToolError::Args(format!(
                        "sources[{index}] must be an object with 'source' or 'path'"
                    )));
                };
                let input = resolve_source_entry(object, Some(index))?;
                out.push((input.label, input.text));
            }
        }
    }
    let has_single = |key: &str| {
        args.get(key)
            .map(|value| !value.is_null())
            .unwrap_or(false)
    };
    if has_single("source") || has_single("path") {
        let input = resolve_source_entry(args, None)?;
        out.push((input.label, input.text));
    }
    if out.is_empty() {
        return Err(ToolError::Args(
            "Missing required property 'source' or 'path' (or 'sources')".to_string(),
        ));
    }
    Ok(out)
}

fn diag_json(file: &str, record: &crate::cst::CstDiagnostic) -> Value {
    json!({
        "file": file,
        "type": record.kind,
        "message": record.message,
        "line": record.line,
        "column": record.column,
        "span": record.span,
    })
}

// --- the tools ----------------------------------------------------------------------

fn call_tool(name: &str, arguments: &Value) -> (String, bool) {
    let args = match arguments {
        Value::Null => Map::new(),
        Value::Object(map) => map.clone(),
        _ => {
            return (
                format!("Invalid arguments for tool {name}: arguments must be a JSON object"),
                true,
            )
        }
    };
    let outcome: Result<ToolResponse, ToolError> = match name {
        "rhoella_lint" => tool_lint(&args),
        "rhoella_validate" => tool_validate(&args),
        "rhoella_format" => tool_format(&args),
        "rhoella_extract" => tool_extract(&args),
        "rhoella_segment" => tool_segment(&args),
        "rhoella_collate" => tool_collate(&args),
        "rhoella_transliterate" => tool_transliterate(&args),
        "rhoella_convert_unit" => tool_convert_unit(&args),
        "rhoella_qa" => tool_qa(&args),
        "rhoella_diff" => tool_diff(&args),
        "rhoella_cldr_verify" => tool_cldr_verify(&args),
        "rhoella_conformance" => Ok(ToolResponse::ok(conformance())),
        other => unreachable!("tool name {other:?} was checked before dispatch"),
    };
    match outcome {
        Ok(response) => (pretty(&response.payload), response.is_error),
        Err(ToolError::Args(detail)) => (
            format!("Invalid arguments for tool {name}: {detail}"),
            true,
        ),
        Err(ToolError::Failed(message)) => (message, true),
    }
}

fn tool_lint(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let sources = resolve_sources(args)?;
    let mut diagnostics: Vec<Value> = Vec::new();
    for (label, text) in &sources {
        for record in crate::cst::diagnostics(text) {
            diagnostics.push(diag_json(label, &record));
        }
    }
    let count = diagnostics.len();
    Ok(ToolResponse::ok(json!({
        "clean": count == 0,
        "errorCount": count,
        "diagnostics": diagnostics,
    })))
}

fn tool_validate(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let sources = resolve_sources(args)?;
    let locale = optional_string(args, "locale")?;
    if let Some(path) = optional_string(args, "cldrPath")? {
        let dir = Path::new(&path);
        if !dir.join("manifest.json").is_file() {
            return Err(ToolError::Args(format!(
                "cldrPath {path:?} carries no manifest.json - not a sealed package"
            )));
        }
        crate::cldr_data::set_data_dir(Some(dir.to_path_buf()));
    }
    let report = crate::validate::validate(&sources, locale.as_deref());
    let count = report.errors.len();
    Ok(ToolResponse::ok(json!({
        "clean": count == 0,
        "files": report.files,
        "messages": report.messages,
        "errorCount": count,
        "errors": report.errors,
    })))
}

fn tool_format(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let sources = resolve_sources(args)?;
    if sources.len() != 1 {
        return Err(ToolError::Args(
            "rhoella_format formats one source at a time".to_string(),
        ));
    }
    let (label, text) = &sources[0];
    match crate::fmt::format_source(text) {
        Ok(formatted) => Ok(ToolResponse::ok(json!({
            "ok": true,
            "changed": formatted != *text,
            "formatted": formatted,
        }))),
        Err(diagnostics) => {
            let list: Vec<Value> = diagnostics
                .iter()
                .map(|record| diag_json(label, record))
                .collect();
            Ok(ToolResponse::error(json!({"ok": false, "diagnostics": list})))
        }
    }
}

fn tool_extract(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let sources = resolve_sources(args)?;
    let extraction = crate::extract::extract(&sources);
    let diagnostics: Vec<Value> = extraction
        .diagnostics
        .iter()
        .map(|(file, record)| diag_json(file, record))
        .collect();
    let files = extraction
        .catalog
        .get("files")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let count = diagnostics.len();
    Ok(ToolResponse::ok(json!({
        "files": files,
        "messageCount": extraction.messages,
        "errorCount": count,
        "diagnostics": diagnostics,
    })))
}

fn tool_segment(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let text = required_string(args, "text")?;
    let kind = optional_string(args, "kind")?.unwrap_or_else(|| "grapheme".to_string());
    let locale = optional_string(args, "locale")?;
    let locale_arg = locale.as_deref();
    let canonical = crate::segmentation::canonical_kind(&kind)
        .map_err(|error| ToolError::Args(error.to_string()))?;
    let boundaries = match canonical {
        "grapheme" => crate::grapheme_boundaries(&text, locale_arg),
        "word" => crate::word_boundaries(&text, locale_arg),
        "sentence" => crate::sentence_boundaries(&text, locale_arg),
        "line" => crate::line_break_opportunities(&text, locale_arg),
        _ => unreachable!("canonical_kind returns one of the four kinds"),
    }
    .map_err(failed)?;
    let segments = crate::segment(&text, canonical, locale_arg).map_err(failed)?;
    Ok(ToolResponse::ok(json!({
        "kind": canonical,
        "locale": locale,
        "offsetUnit": "code_point",
        "boundaries": boundaries,
        "segments": segments,
    })))
}

fn tool_collate(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let locale = optional_string(args, "locale")?;
    let options = match args.get("options") {
        None | Some(Value::Null) => crate::CollationOptions::default(),
        Some(value @ Value::Object(_)) => {
            let text = serde_json::to_string(value).map_err(|error| ToolError::Args(error.to_string()))?;
            crate::CollationOptions::from_json_str(&text).map_err(ToolError::Args)?
        }
        Some(_) => {
            return Err(ToolError::Args(
                "property 'options' must be an object".to_string(),
            ))
        }
    };
    let a = optional_string(args, "a")?;
    let b = optional_string(args, "b")?;
    let strings = optional_string_array(args, "strings")?;
    let key = optional_string(args, "key")?;
    let locale_arg = locale.as_deref();
    match (a, b, strings, key) {
        (Some(a), Some(b), None, None) => {
            let ordering = crate::cldr_data::collation_compare_with(&a, &b, locale_arg, &options)
                .map_err(failed)?;
            let word = match ordering {
                std::cmp::Ordering::Less => "less",
                std::cmp::Ordering::Equal => "equal",
                std::cmp::Ordering::Greater => "greater",
            };
            Ok(ToolResponse::ok(json!({
                "compare": word,
                "a": a,
                "b": b,
                "locale": locale,
            })))
        }
        (None, None, Some(strings), None) => {
            let mut keyed: Vec<(Vec<u8>, usize)> = Vec::with_capacity(strings.len());
            for (index, item) in strings.iter().enumerate() {
                let bytes = crate::cldr_data::collation_sort_key_with(item, locale_arg, &options)
                    .map_err(failed)?;
                keyed.push((bytes, index));
            }
            keyed.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
            let sorted: Vec<String> = keyed
                .iter()
                .map(|(_, index)| strings[*index].clone())
                .collect();
            Ok(ToolResponse::ok(json!({
                "sorted": sorted,
                "count": sorted.len(),
                "locale": locale,
            })))
        }
        (None, None, None, Some(key)) => {
            let bytes = crate::cldr_data::collation_sort_key_with(&key, locale_arg, &options)
                .map_err(failed)?;
            let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            Ok(ToolResponse::ok(json!({
                "sortKey": hex,
                "key": key,
                "locale": locale,
            })))
        }
        _ => Err(ToolError::Args(
            "give one of: 'a' and 'b' (compare), 'strings' (sort), or 'key' (sort key)".to_string(),
        )),
    }
}

fn tool_transliterate(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let text = required_string(args, "text")?;
    let transform = required_string(args, "transform")?;
    let result = crate::transliterate(&text, &transform).map_err(failed)?;
    Ok(ToolResponse::ok(json!({
        "result": result,
        "transform": transform,
    })))
}

fn tool_convert_unit(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let value = optional_number_or_string(args, "value")?;
    let from = optional_string(args, "from")?;
    let unit = optional_string(args, "unit")?;
    let locale = optional_string(args, "locale")?;
    let usage = optional_string(args, "usage")?;
    let preferred = optional_bool(args, "preferred")?.unwrap_or(false);
    let (to_single, to_parts): (Option<String>, Option<Vec<String>>) = match args.get("to") {
        None | Some(Value::Null) => (None, None),
        Some(Value::String(text)) => (Some(text.clone()), None),
        Some(Value::Array(items)) => {
            let mut units = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match item {
                    Value::String(text) => units.push(text.clone()),
                    _ => {
                        return Err(ToolError::Args(format!(
                            "to[{index}] must be a string unit id"
                        )))
                    }
                }
            }
            (None, Some(units))
        }
        Some(_) => {
            return Err(ToolError::Args(
                "property 'to' must be a string unit id or an array of unit ids".to_string(),
            ))
        }
    };
    match (value, from) {
        (None, None) => {
            let unit = unit.ok_or_else(|| {
                ToolError::Args(
                    "Missing required property 'value' (with 'from') or 'unit'".to_string(),
                )
            })?;
            let quantity = crate::unit_quantity(&unit).map_err(failed)?;
            Ok(ToolResponse::ok(json!({
                "unit": unit,
                "quantity": quantity,
            })))
        }
        (Some(value), Some(from)) => {
            let wants_preferred =
                preferred || (to_single.is_none() && to_parts.is_none() && locale.is_some());
            if wants_preferred {
                let locale = locale.ok_or_else(|| {
                    ToolError::Args("the preferred-unit conversion needs 'locale'".to_string())
                })?;
                let result =
                    crate::convert_unit_to_preferred(&value, &from, &locale, usage.as_deref())
                        .map_err(failed)?;
                Ok(ToolResponse::ok(result))
            } else if let Some(to) = to_single {
                let result = crate::convert_unit(&value, &from, &to).map_err(failed)?;
                Ok(ToolResponse::ok(json!({
                    "value": result,
                    "from": from,
                    "to": to,
                })))
            } else if let Some(to) = to_parts {
                let refs: Vec<&str> = to.iter().map(String::as_str).collect();
                let parts = crate::convert_unit_to_parts(&value, &from, &refs).map_err(failed)?;
                Ok(ToolResponse::ok(json!({
                    "parts": parts,
                    "from": from,
                    "to": to,
                })))
            } else {
                Err(ToolError::Args(
                    "Missing required property 'to' (or provide 'locale' for the preferred-unit conversion)"
                        .to_string(),
                ))
            }
        }
        (Some(_), None) => Err(ToolError::Args(
            "Missing required property 'from'".to_string(),
        )),
        (None, Some(_)) => Err(ToolError::Args(
            "Missing required property 'value'".to_string(),
        )),
    }
}

fn tool_qa(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let source = required_string(args, "source")?;
    let target = required_string(args, "target")?;
    let source_locale = optional_string(args, "sourceLocale")?.unwrap_or_default();
    let target_locale = optional_string(args, "targetLocale")?.unwrap_or_default();
    let report =
        crate::qa_catalog(&source, &target, &source_locale, &target_locale).map_err(failed)?;
    Ok(ToolResponse::ok(report))
}

fn tool_diff(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let old = required_string(args, "old")?;
    let new = required_string(args, "new")?;
    let report = crate::diff_catalog(&old, &new).map_err(failed)?;
    Ok(ToolResponse::ok(report))
}

fn tool_cldr_verify(args: &Map<String, Value>) -> Result<ToolResponse, ToolError> {
    let path = optional_string(args, "path")?;
    if let Some(path) = &path {
        let dir = Path::new(path);
        if !dir.join("manifest.json").is_file() {
            return Err(ToolError::Failed(format!(
                "{path} carries no manifest.json - not a sealed package"
            )));
        }
        crate::cldr_data::set_data_dir(Some(dir.to_path_buf()));
    }
    crate::cldr_data::verify().map_err(failed)?;
    let release = crate::cldr_data::release().map_err(failed)?;
    let locales = crate::cldr_data::locales().map_err(failed)?;
    let count = locales.len();
    Ok(ToolResponse::ok(json!({
        "verified": true,
        "path": path,
        "release": release,
        "locales": locales,
        "localeCount": count,
    })))
}

fn conformance() -> Value {
    let cldr = match (crate::cldr_data::release(), crate::cldr_data::locales()) {
        (Ok(release), Ok(locales)) => json!({
            "loaded": true,
            "release": release,
            "localeCount": locales.len(),
        }),
        (Err(error), _) | (_, Err(error)) => json!({
            "loaded": false,
            "error": error.to_string(),
        }),
    };
    json!({
        "server": server_info(),
        "engine": {
            "name": "rhoella",
            "language": "rust",
            "core": "rhoella-rs",
            "platform": format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH),
        },
        "formats": ["fluent", "messageformat2"],
        "protocolVersions": {
            "modern": [MODERN_PROTOCOL_VERSION],
            "classic": CLASSIC_PROTOCOL_VERSIONS,
        },
        "tools": TOOL_NAMES,
        "cldr": cldr,
    })
}

// --- tool definitions ---------------------------------------------------------------

fn annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

fn source_properties() -> Value {
    json!({
        "source": {"type": "string", "description": "FTL source text (mutually exclusive with path)"},
        "path": {"type": "string", "description": "Path to an FTL file on disk (mutually exclusive with source)"},
    })
}

/// The `tools/list` entries, in [`TOOL_NAMES`] order.
pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "rhoella_lint",
            "title": "Lint Fluent resources",
            "description": "Parse a Fluent (FTL) resource with the rhoella parser and report its diagnostics (junk lines, broken patterns and attributes) with line, column and byte span. Read-only; mirrors `rhoella lint`.",
            "inputSchema": {
                "type": "object",
                "properties": source_properties(),
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_validate",
            "title": "Validate Fluent resources",
            "description": "Cross-reference validation of one or more Fluent (FTL) resources: parser diagnostics, duplicate message ids, undefined message / term / attribute references, and NUMBER-select keys against the sealed CLDR plural categories when `locale` is given. Read-only; mirrors `rhoella validate`. A `cldrPath` sets the server's CLDR data directory for this and later calls.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {"type": "string", "description": "FTL source text (single resource; mutually exclusive with path)"},
                    "path": {"type": "string", "description": "Path to an FTL file (single resource; mutually exclusive with source)"},
                    "sources": {
                        "type": "array",
                        "description": "Several resources validated together; each item carries `source` or `path`",
                        "items": {
                            "type": "object",
                            "properties": {
                                "source": {"type": "string"},
                                "path": {"type": "string"}
                            }
                        }
                    },
                    "locale": {"type": "string", "description": "Locale (e.g. \"en\") for the NUMBER-select plural-category check; needs a sealed CLDR package"},
                    "cldrPath": {"type": "string", "description": "Path to a sealed rhoella-cldr package directory (sets the server's data directory)"}
                }
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_format",
            "title": "Format a Fluent resource",
            "description": "Canonical formatting of a Fluent (FTL) resource through the rhoella formatter: LF endings, `id = value` spacing, four-space attribute indent, one blank line between entries, `{ $var }` placeables, multiline selects with the `*` default arm — verified semantics-preserving. Returns the formatted text and whether it changed; never writes files. Mirrors `rhoella fmt`.",
            "inputSchema": {
                "type": "object",
                "properties": source_properties(),
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_extract",
            "title": "Extract a message catalog",
            "description": "Extract the message catalog stub of one or more Fluent (FTL) resources: per message its id, attribute names, `$variables` and referenced message/term ids. Read-only; mirrors `rhoella extract`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {"type": "string", "description": "FTL source text (single resource; mutually exclusive with path)"},
                    "path": {"type": "string", "description": "Path to an FTL file (single resource; mutually exclusive with source)"},
                    "sources": {
                        "type": "array",
                        "description": "Several resources catalogued together; each item carries `source` or `path`",
                        "items": {
                            "type": "object",
                            "properties": {
                                "source": {"type": "string"},
                                "path": {"type": "string"}
                            }
                        }
                    }
                }
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_segment",
            "title": "Segment text (UAX #29 / UAX #14)",
            "description": "Segment text with the sealed CLDR 49.1 rules over the UCD 18.0.0 property tables: grapheme clusters, words, sentences (UAX #29) or line-break opportunities (UAX #14). Offsets are Unicode code point indices; segments are the substrings between consecutive boundaries. Needs rhoella-cldr.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "The text to segment"},
                    "kind": {"type": "string", "description": "Boundary kind: grapheme (default), word, sentence or line (aliases graphemes/words/sentences/lines accepted)"},
                    "locale": {"type": "string", "description": "Optional locale for the baked locale overrides (el, en-US-POSIX, ja, zh, zh-Hant)"}
                },
                "required": ["text"]
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_collate",
            "title": "Collate strings (UCA with CLDR tailorings)",
            "description": "UCA collation over the sealed root table and the locale's CLDR tailoring: compare two strings (`a` and `b`), sort `strings`, or return the hex sort key of `key`. Needs rhoella-cldr for the collation table.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "locale": {"type": "string", "description": "Collation locale (default: the root UCA table)"},
                    "a": {"type": "string", "description": "First string to compare (with b)"},
                    "b": {"type": "string", "description": "Second string to compare (with a)"},
                    "strings": {"type": "array", "items": {"type": "string"}, "description": "Strings to sort in collation order"},
                    "key": {"type": "string", "description": "String whose UCA sort key (hex) to return"},
                    "options": {
                        "type": "object",
                        "description": "Runtime collation options",
                        "properties": {
                            "strength": {"type": "string", "description": "primary | secondary | tertiary | quaternary | identical"},
                            "case_first": {"type": "string", "description": "upper | lower"},
                            "case_level": {"type": "boolean"},
                            "numeric": {"type": "boolean"},
                            "ignore_punctuation": {"type": "boolean"}
                        }
                    }
                }
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_transliterate",
            "title": "Transliterate (CLDR transform)",
            "description": "Apply a CLDR transform (transliteration rules) to text: e.g. Cyrillic-Latin, Latin-Cyrillic, Hiragana-Latin, Han-Latin, Greek-Latin, Latin-ASCII, Fullwidth-Halfwidth. The transform id or an alias is looked up in the baked catalogue; unknown or unsupported ids are errors. Needs rhoella-cldr.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "The text to transliterate"},
                    "transform": {"type": "string", "description": "CLDR transform id or alias, e.g. \"Cyrillic-Latin\""}
                },
                "required": ["text", "transform"]
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_convert_unit",
            "title": "Convert units",
            "description": "Convert between CLDR units: a value from one unit to another (`value`, `from`, `to`), a mixed-unit chain (`to` as an array of unit ids), the locale's preferred unit for the quantity (`value`, `from`, `locale`, optional `usage`), or the quantity of a unit id (`unit` alone). Exact decimal arithmetic over the sealed unit-conversion factors. Needs rhoella-cldr.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "value": {"type": "string", "description": "Decimal value text, e.g. \"1.5\" (a JSON number is accepted too)"},
                    "from": {"type": "string", "description": "Source unit id, e.g. \"kilometer\" or \"celsius\""},
                    "to": {"type": ["string", "array"], "items": {"type": "string"}, "description": "Target unit id, or an array of unit ids for a mixed-unit chain (e.g. [\"foot\", \"inch\"])"},
                    "locale": {"type": "string", "description": "Locale for the preferred-unit conversion (with value + from and no to)"},
                    "usage": {"type": "string", "description": "Usage for the preferred-unit conversion (default: default)"},
                    "preferred": {"type": "boolean", "description": "Force the preferred-unit conversion (requires locale)"},
                    "unit": {"type": "string", "description": "A unit id: return its quantity (with no value/from)"}
                }
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_qa",
            "title": "QA a translation catalog against its source",
            "description": "Compare an FTL translation catalog with its source catalog: parser diagnostics on either side, missing/extra messages and attributes, missing/extra variables and terms, plural-arm coverage of NUMBER selects against the CLDR cardinal categories of `targetLocale` (skipped when no locale rules exist), and values identical to the source. Returns the deterministic report {source, target, findings: [{code, entry, attribute, detail, side}], summary: {findings}}. Read-only; mirrors `rhoella qa`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {"type": "string", "description": "The source catalog (FTL text)"},
                    "target": {"type": "string", "description": "The translation catalog (FTL text)"},
                    "sourceLocale": {"type": "string", "description": "Source locale identifier (e.g. \"en\"); informational"},
                    "targetLocale": {"type": "string", "description": "Target locale identifier (e.g. \"pl\"); the plural-arm check reads its sealed CLDR plural rules"}
                },
                "required": ["source", "target"]
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_diff",
            "title": "Diff two Fluent catalog versions",
            "description": "List the changes between two FTL catalog versions: added/removed entries, changed values and attributes (sorted by name), and per-part variable, term and plural-arm additions/removals. Returns {old, new, changes: [{code, entry, attribute, detail}], summary: {changes}}. Read-only; mirrors `rhoella diff`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "old": {"type": "string", "description": "The old catalog (FTL text)"},
                    "new": {"type": "string", "description": "The new catalog (FTL text)"}
                },
                "required": ["old", "new"]
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_cldr_verify",
            "title": "Verify the sealed CLDR data package",
            "description": "Verify every artifact seal of a sealed rhoella-cldr data package (manifest SHA-256 seals and the baked binary forms) and report its CLDR release and locales. A `path` sets the server's data directory for this and later calls; without it the loaded directory is verified. Read-only; mirrors `rhoella cldr verify`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Path to a sealed rhoella-cldr package directory (default: the loaded data directory / RHOELLA_CLDR_DATA)"}
                }
            },
            "annotations": annotations(),
        }),
        json!({
            "name": "rhoella_conformance",
            "title": "Describe the engine and data",
            "description": "Report the server and engine version, platform, implemented formats (Fluent, MessageFormat 2), the supported MCP protocol versions, the tool list, and the CLDR data package status (release and locale count when loaded).",
            "inputSchema": {
                "type": "object",
                "properties": {},
            },
            "annotations": annotations(),
        }),
    ]
}
