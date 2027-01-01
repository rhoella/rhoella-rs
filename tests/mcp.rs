//! The `rhoella-mcp` Model Context Protocol server (rhoella/rhoella-rs#144).
//!
//! * `the_binary_speaks_mcp_over_stdio` drives the real `rhoella-mcp`
//!   binary over pipes: the classic `initialize` handshake (`ping`,
//!   `tools/list`, every tool through `tools/call`), the 2026-07-28
//!   stateless requests (`server/discover`, inline `_meta`
//!   protocol versions, `resultType`/`ttlMs`/`cacheScope`,
//!   `-32022` for an unsupported version), the JSON-RPC error codes,
//!   and a clean exit on stdin EOF.
//! * `the_cldr_tools_work_with_a_sealed_package` drives the server
//!   in-process against a trimmed sealed CLDR package: segmentation,
//!   collation (compare, sort, sort key, runtime options), transliteration,
//!   unit conversion (direct, mixed chain, preferred, quantity),
//!   verification and the conformance report.
//! * `the_modern_protocol_is_stateless` and
//!   `initialize_handshake_and_error_shapes` cover the protocol results
//!   and the argument/execution error shapes in-process.
//! * `serve_reads_newline_delimited_messages_and_reports_parse_errors`
//!   covers the stdio framing and the ParseError response.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use rhoella::mcp::{Server, CLASSIC_PROTOCOL_VERSIONS, MODERN_PROTOCOL_VERSION, TOOL_NAMES};
use serde_json::{json, Value};

// --- helpers -----------------------------------------------------------------

fn request(server: &mut Server, id: i64, method: &str, params: Value) -> Value {
    let out = server.handle(&json!({
        "jsonrpc": "2.0", "id": id, "method": method, "params": params
    }));
    assert_eq!(out.len(), 1, "{method}: one response");
    out[0].clone()
}

fn notify(server: &mut Server, method: &str, params: Value) -> Vec<Value> {
    server.handle(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
}

/// The `params._meta` a 2026-07-28 client attaches to every request.
fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MODERN_PROTOCOL_VERSION,
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {"name": "rhoella-mcp-tests", "version": "1.0.0"},
    })
}

fn modern_params(mut params: Value) -> Value {
    if params.is_null() {
        params = json!({});
    }
    params["_meta"] = modern_meta();
    params
}

fn call_tool(server: &mut Server, id: i64, name: &str, arguments: Value) -> Value {
    let response = request(
        server,
        id,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    );
    assert!(response.get("error").is_none(), "{name}: {response}");
    response["result"].clone()
}

fn tool_text(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("text content: {result}"))
        .to_string()
}

fn tool_json(result: &Value) -> Value {
    serde_json::from_str(&tool_text(result)).expect("the tool's text content is JSON")
}

fn is_error(result: &Value) -> bool {
    result["isError"].as_bool().unwrap_or(false)
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rhoella-mcp-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        TempDir { path }
    }

    fn dir(&self, name: &str) -> PathBuf {
        let path = self.path.join(name);
        std::fs::create_dir_all(&path).expect("temp subdir");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

const PLURAL_RULES: &str = "{\"cldr_release\":\"49.1.0\",\"cardinal\":{\"en\":{\"one\":\"i = 1 and v = 0\",\"other\":\"\"},\"ja\":{\"other\":\"\"},\"fr\":{\"one\":\"i = 0,1\",\"many\":\"e = 0 and i != 0 and i % 1000000 = 0 and v = 0 or e != 0..5\",\"other\":\"\"}},\"ordinal\":{\"en\":{\"one\":\"n % 10 = 1 and n % 100 != 11,12,13\",\"two\":\"n % 10 = 2 and n % 100 != 12,13\",\"few\":\"n % 10 = 3 and n % 100 != 13\",\"other\":\"\"}}}";
const PLURAL_RULES_SHA256: &str = "b6649f021ecefeab225f4b624e9a7917f000af9b615637d8e01a4dad70cd9a04";

/// A minimal sealed package: manifest.json + plural-rules.json.
fn write_minimal_package(dir: &Path) {
    std::fs::write(dir.join("plural-rules.json"), PLURAL_RULES).expect("artifact write");
    let manifest = format!(
        "{{\"cldr_release\":\"49.1.0\",\"locales\":[\"en\",\"ja\",\"fr\"],\"artifacts\":{{\"plural-rules.json\":{{\"sha256\":\"{PLURAL_RULES_SHA256}\"}}}},\"baked\":{{}}}}"
    );
    std::fs::write(dir.join("manifest.json"), manifest).expect("manifest write");
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cldr-data")
}

/// A trimmed sealed package built from the repository's CLDR fixture:
/// only the named artifacts are copied, their seal entries kept verbatim
/// from the fixture manifest (the baked map is dropped — the JSON
/// artifacts serve).
fn write_trimmed_fixture_package(dir: &Path, artifacts: &[&str]) {
    let fixture = fixture_dir();
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.join("manifest.json")).expect("fixture manifest"),
    )
    .expect("manifest JSON");
    let mut selected = serde_json::Map::new();
    for path in artifacts {
        let seal = manifest["artifacts"][*path].clone();
        assert!(
            !seal.is_null(),
            "the fixture manifest carries {path}: {:?}",
            manifest["artifacts"].get(*path)
        );
        let destination = dir.join(path);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).expect("artifact parent");
        }
        std::fs::copy(fixture.join(path), &destination).expect("copy fixture artifact");
        selected.insert((*path).to_string(), seal);
    }
    let trimmed = json!({
        "cldr_release": manifest["cldr_release"],
        "locales": manifest["locales"],
        "artifacts": Value::Object(selected),
        "baked": {},
    });
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_string(&trimmed).expect("manifest serializes"),
    )
    .expect("manifest write");
}

// --- the binary over pipes ---------------------------------------------------------

struct Client {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
}

impl Client {
    fn start() -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rhoella-mcp"))
            .env_remove("RHOELLA_CLDR_DATA")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn rhoella-mcp");
        let stdin = child.stdin.take().expect("stdin pipe");
        let stdout = child.stdout.take().expect("stdout pipe");
        Client {
            child,
            stdin,
            reader: BufReader::new(stdout),
        }
    }

    fn send(&mut self, message: &Value) {
        let line = serde_json::to_string(message).expect("serialize");
        self.send_raw(&line);
    }

    fn send_raw(&mut self, line: &str) {
        self.stdin.write_all(line.as_bytes()).expect("write line");
        self.stdin.write_all(b"\n").expect("newline");
        self.stdin.flush().expect("flush");
    }

    fn recv(&mut self) -> Value {
        let mut line = String::new();
        let read = self.reader.read_line(&mut line).expect("read line");
        assert!(read > 0, "the server closed stdout");
        serde_json::from_str(line.trim()).expect("a JSON-RPC message on one line")
    }

    fn request(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let message = self.recv();
        assert_eq!(message["id"], json!(id), "{method}: response id ({message})");
        message
    }

    fn success(&mut self, id: i64, method: &str, params: Value) -> Value {
        let message = self.request(id, method, params);
        assert!(message.get("error").is_none(), "{method}: {}", message);
        message["result"].clone()
    }

    fn call(&mut self, id: i64, name: &str, arguments: Value) -> Value {
        self.success(id, "tools/call", json!({"name": name, "arguments": arguments}))
    }

    fn finish(mut self) -> i32 {
        drop(self.stdin);
        self.child
            .wait()
            .expect("wait rhoella-mcp")
            .code()
            .unwrap_or(-1)
    }
}

#[test]
fn the_binary_speaks_mcp_over_stdio() {
    // --version / --help / unknown argument.
    let version = Command::new(env!("CARGO_BIN_EXE_rhoella-mcp"))
        .arg("--version")
        .output()
        .expect("run rhoella-mcp --version");
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        format!("rhoella-mcp {}", env!("CARGO_PKG_VERSION"))
    );
    let usage = Command::new(env!("CARGO_BIN_EXE_rhoella-mcp"))
        .arg("--help")
        .output()
        .expect("run rhoella-mcp --help");
    assert!(usage.status.success());
    assert!(String::from_utf8_lossy(&usage.stdout).contains("Usage: rhoella-mcp"));
    let bad = Command::new(env!("CARGO_BIN_EXE_rhoella-mcp"))
        .arg("--nope")
        .output()
        .expect("run rhoella-mcp --nope");
    assert_eq!(bad.status.code(), Some(2));

    let temp = TempDir::new("binary");
    let minimal = temp.dir("minimal");
    write_minimal_package(&minimal);
    let minimal_str = minimal.to_str().expect("utf-8 path");

    let mut client = Client::start();

    // --- the classic handshake (2025-11-25) ---
    let initialized = client.success(
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "rhoella-mcp-tests", "version": "1.0.0"},
        }),
    );
    assert_eq!(initialized["protocolVersion"], "2025-11-25");
    assert!(initialized["capabilities"]["tools"].is_object());
    assert_eq!(initialized["serverInfo"]["name"], "rhoella-mcp");
    assert_eq!(initialized["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(initialized["instructions"]
        .as_str()
        .unwrap_or("")
        .contains("rhoella"));

    // notifications/initialized produces no reply: the next line is the
    // ping response.
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}));
    assert_eq!(client.success(2, "ping", json!({})), json!({}));

    // --- tools/list ---
    let list = client.success(3, "tools/list", json!({}));
    let tools = list["tools"].as_array().expect("tools array");
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name"))
        .collect();
    assert_eq!(names, TOOL_NAMES);
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        assert!(tool["description"].as_str().map(|d| !d.is_empty()).unwrap_or(false));
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
    }
    assert!(list.get("resultType").is_none(), "classic shape: no resultType");

    // --- rhoella_lint ---
    let lint_ok = client.call(4, "rhoella_lint", json!({"source": "hello = Hello { $name }!\n"}));
    assert!(!is_error(&lint_ok));
    let payload = tool_json(&lint_ok);
    assert_eq!(payload["clean"], true);
    assert_eq!(payload["errorCount"], 0);
    assert_eq!(payload["diagnostics"], json!([]));

    let lint_bad = client.call(5, "rhoella_lint", json!({"source": "ok = fine\njunk line here\n"}));
    assert!(!is_error(&lint_bad));
    let payload = tool_json(&lint_bad);
    assert_eq!(payload["clean"], false);
    assert_eq!(payload["errorCount"], 1);
    assert_eq!(payload["diagnostics"][0]["type"], "Parser");
    assert_eq!(payload["diagnostics"][0]["line"], 2);
    assert!(payload["diagnostics"][0]["message"]
        .as_str()
        .unwrap_or("")
        .contains("junk line"));

    // --- rhoella_validate: references, plural keys (locale + cldrPath) ---
    let validate = client.call(
        6,
        "rhoella_validate",
        json!({
            "source": "hello = Hi\nref = See { missing }\npick = { NUMBER($n) ->\n    [one] one\n    [bogus] bad\n   *[other] other\n}\n",
            "locale": "en",
            "cldrPath": minimal_str,
        }),
    );
    assert!(!is_error(&validate));
    let payload = tool_json(&validate);
    assert_eq!(payload["clean"], false);
    assert_eq!(payload["files"], 1);
    assert_eq!(payload["messages"], 3);
    let errors = payload["errors"].as_array().expect("errors array");
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].as_str().unwrap().contains("undefined message \"missing\""));
    assert!(errors[1]
        .as_str()
        .unwrap()
        .contains("plural key [bogus] is not a CLDR plural category for en"));

    // Duplicate ids across resources, labelled <source:N>.
    let duplicates = client.call(
        7,
        "rhoella_validate",
        json!({"sources": [{"source": "a = 1\n"}, {"source": "a = 2\n"}]}),
    );
    let payload = tool_json(&duplicates);
    assert_eq!(
        payload["errors"][0],
        "<source:2>: duplicate id \"a\" (also in <source:1>)"
    );

    // --- rhoella_format ---
    let formatted = client.call(8, "rhoella_format", json!({"source": "hello=Hello\n"}));
    assert!(!is_error(&formatted));
    let payload = tool_json(&formatted);
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["changed"], true);
    assert_eq!(payload["formatted"], "hello = Hello\n");

    let format_bad = client.call(9, "rhoella_format", json!({"source": "junk line\n"}));
    assert!(is_error(&format_bad));
    let payload = tool_json(&format_bad);
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["diagnostics"][0]["file"], "<source>");

    // --- rhoella_extract ---
    let extract = client.call(
        10,
        "rhoella_extract",
        json!({"source": "hello = Hello { $name }!\n    .attr = Attr { $x }\nother = Other\nref = See { hello } and { other }\n"}),
    );
    assert!(!is_error(&extract));
    let payload = tool_json(&extract);
    assert_eq!(payload["messageCount"], 3);
    assert_eq!(payload["errorCount"], 0);
    assert_eq!(payload["files"][0]["path"], "<source>");
    let messages = payload["files"][0]["messages"].as_array().expect("messages");
    assert_eq!(messages[0]["id"], "hello");
    assert_eq!(messages[0]["attributes"], json!(["attr"]));
    assert_eq!(messages[0]["variables"], json!(["name", "x"]));
    assert_eq!(messages[2]["references"], json!(["hello", "other"]));

    // --- rhoella_segment without CLDR data: an execution error ---
    let segment = client.call(11, "rhoella_segment", json!({"text": "Hello"}));
    assert!(is_error(&segment));
    assert!(tool_text(&segment).contains("CldrError"), "{}", tool_text(&segment));

    // --- rhoella_cldr_verify against the minimal sealed package ---
    let verify = client.call(12, "rhoella_cldr_verify", json!({"path": minimal_str}));
    assert!(!is_error(&verify));
    let payload = tool_json(&verify);
    assert_eq!(payload["verified"], true);
    assert_eq!(payload["release"], "49.1.0");
    assert_eq!(payload["locales"], json!(["en", "ja", "fr"]));
    assert_eq!(payload["localeCount"], 3);

    // --- rhoella_conformance ---
    let conformance = client.call(13, "rhoella_conformance", json!({}));
    assert!(!is_error(&conformance));
    let payload = tool_json(&conformance);
    assert_eq!(payload["server"]["name"], "rhoella-mcp");
    assert_eq!(payload["engine"]["core"], "rhoella-rs");
    assert_eq!(payload["formats"], json!(["fluent", "messageformat2"]));
    assert_eq!(payload["protocolVersions"]["modern"], json!([MODERN_PROTOCOL_VERSION]));
    assert_eq!(payload["tools"], json!(TOOL_NAMES));
    assert_eq!(payload["cldr"]["loaded"], true);
    assert_eq!(payload["cldr"]["release"], "49.1.0");
    assert_eq!(payload["cldr"]["localeCount"], 3);

    // --- the 2026-07-28 stateless revision over the same process ---
    let discover = client.success(14, "server/discover", modern_params(json!({})));
    assert_eq!(discover["resultType"], "complete");
    assert_eq!(discover["ttlMs"], 3_600_000);
    assert_eq!(discover["cacheScope"], "public");
    assert_eq!(
        discover["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "rhoella-mcp"
    );
    let versions: Vec<&str> = discover["supportedVersions"]
        .as_array()
        .expect("supportedVersions")
        .iter()
        .map(|version| version.as_str().expect("version"))
        .collect();
    assert_eq!(versions[0], MODERN_PROTOCOL_VERSION);
    assert_eq!(versions[1], CLASSIC_PROTOCOL_VERSIONS[0]);
    assert!(discover["capabilities"]["tools"].is_object());

    let modern_list = client.success(15, "tools/list", modern_params(json!({})));
    assert_eq!(modern_list["resultType"], "complete");
    assert_eq!(modern_list["ttlMs"], 3_600_000);
    assert_eq!(modern_list["cacheScope"], "public");
    assert_eq!(modern_list["tools"].as_array().expect("tools").len(), 12);

    let modern_call = client.call(16, "rhoella_lint", json!({"source": "a = b\n"}));
    assert!(!is_error(&modern_call));
    assert!(modern_call.get("resultType").is_none(), "classic call shape");

    let modern_call = client.success(
        17,
        "tools/call",
        modern_params(json!({"name": "rhoella_lint", "arguments": {"source": "a = b\n"}})),
    );
    assert_eq!(modern_call["resultType"], "complete");
    assert_eq!(modern_call["isError"], false);
    assert_eq!(
        modern_call["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "rhoella-mcp"
    );

    // An unsupported inline version → -32022 UnsupportedProtocolVersionError.
    let unsupported = client.request(
        18,
        "tools/list",
        json!({"_meta": {
            "io.modelcontextprotocol/protocolVersion": "2099-01-01",
            "io.modelcontextprotocol/clientCapabilities": {},
        }}),
    );
    assert_eq!(unsupported["error"]["code"], -32022, "{unsupported}");
    assert_eq!(unsupported["error"]["data"]["requested"], "2099-01-01");
    assert!(unsupported["error"]["data"]["supported"]
        .as_array()
        .expect("supported")
        .contains(&json!(MODERN_PROTOCOL_VERSION)));

    // The 2026-07-28 revision removed initialize and ping.
    let initialize_modern = client.request(19, "initialize", modern_params(json!({})));
    assert_eq!(initialize_modern["error"]["code"], -32601);
    let ping_modern = client.request(20, "ping", modern_params(json!({})));
    assert_eq!(ping_modern["error"]["code"], -32601);

    // --- JSON-RPC error codes ---
    let unknown_tool = client.request(
        21,
        "tools/call",
        json!({"name": "no_such_tool", "arguments": {}}),
    );
    assert_eq!(unknown_tool["error"]["code"], -32602);
    assert!(unknown_tool["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Unknown tool: no_such_tool"));

    let unknown_method = client.request(22, "resources/list", json!({}));
    assert_eq!(unknown_method["error"]["code"], -32601);

    let missing_arguments = client.call(23, "rhoella_lint", json!({}));
    assert!(is_error(&missing_arguments));
    assert!(tool_text(&missing_arguments)
        .contains("Invalid arguments for tool rhoella_lint: Missing required property 'source' or 'path'"));

    // --- rhoella_qa and rhoella_diff over the wire ---
    let qa = client.call(
        25,
        "rhoella_qa",
        json!({"source": "hello = Hello { $name }\n", "target": "hello = Bonjour\n"}),
    );
    assert!(!is_error(&qa), "{}", tool_text(&qa));
    let payload = tool_json(&qa);
    assert_eq!(payload["summary"]["findings"], 1);
    assert_eq!(payload["findings"][0]["code"], "missing-variable");
    assert_eq!(payload["findings"][0]["detail"], "name");

    let diff = client.call(
        26,
        "rhoella_diff",
        json!({"old": "a = One\n", "new": "a = Two\nb = Three\n"}),
    );
    assert!(!is_error(&diff), "{}", tool_text(&diff));
    let payload = tool_json(&diff);
    assert_eq!(payload["summary"]["changes"], 2);
    assert_eq!(payload["changes"][0]["code"], "changed-value");
    assert_eq!(payload["changes"][1]["code"], "added");

    // A malformed line answers with a ParseError (id null) and the
    // session continues.
    client.send_raw("{not json");
    let parse_error = client.recv();
    assert_eq!(parse_error["id"], Value::Null);
    assert_eq!(parse_error["error"]["code"], -32700);
    let after = client.success(24, "ping", json!({}));
    assert_eq!(after, json!({}));

    // End of input: the server exits cleanly.
    assert_eq!(client.finish(), 0);
}

// --- in-process: the CLDR tools against a trimmed sealed package ---------------

#[test]
fn the_cldr_tools_work_with_a_sealed_package() {
    let temp = TempDir::new("cldr-tools");
    let package = temp.dir("package");
    write_trimmed_fixture_package(
        &package,
        &[
            "segmentation-rules.json",
            "unicode-properties.json",
            "transforms.json",
            "unit-conversion.json",
            "unit-preferences.json",
            "collation/root.json",
            "plural-rules.json",
        ],
    );

    let mut server = Server::new();

    // rhoella_cldr_verify loads the package and verifies its seals.
    let verify = call_tool(
        &mut server,
        1,
        "rhoella_cldr_verify",
        json!({"path": package.to_str().expect("utf-8 path")}),
    );
    assert!(!is_error(&verify), "{}", tool_text(&verify));
    let payload = tool_json(&verify);
    assert_eq!(payload["verified"], true);
    assert_eq!(payload["release"], "49.1.0");
    assert_eq!(payload["localeCount"], 96);

    // --- rhoella_segment: boundaries and segments match the library ---
    for (kind, text) in [
        ("grapheme", "a\u{1F44D}\u{1F3FD}b"),
        ("word", "Hello, world! It's 3.14."),
        ("sentence", "One. Two! Three?"),
        ("line", "one two three"),
    ] {
        let result = call_tool(&mut server, 2, "rhoella_segment", json!({"text": text, "kind": kind}));
        assert!(!is_error(&result), "{kind}: {}", tool_text(&result));
        let payload = tool_json(&result);
        assert_eq!(payload["kind"], kind);
        assert_eq!(payload["offsetUnit"], "code_point");
        let expected_boundaries = match kind {
            "grapheme" => rhoella::grapheme_boundaries(text, None),
            "word" => rhoella::word_boundaries(text, None),
            "sentence" => rhoella::sentence_boundaries(text, None),
            _ => rhoella::line_break_opportunities(text, None),
        }
        .expect("library boundaries");
        assert_eq!(payload["boundaries"], json!(expected_boundaries), "{kind}");
        let expected_segments = rhoella::segment(text, kind, None).expect("library segments");
        assert_eq!(payload["segments"], json!(expected_segments), "{kind}");
    }
    let grapheme = tool_json(&call_tool(
        &mut server,
        3,
        "rhoella_segment",
        json!({"text": "a\u{1F44D}\u{1F3FD}b"}),
    ));
    assert_eq!(grapheme["kind"], "grapheme");
    assert_eq!(grapheme["segments"], json!(["a", "\u{1F44D}\u{1F3FD}", "b"]));

    // A locale override is honoured (the reference's ja rules).
    let locale_text = "日本語のテキスト";
    let ja = tool_json(&call_tool(
        &mut server,
        4,
        "rhoella_segment",
        json!({"text": locale_text, "kind": "line", "locale": "ja"}),
    ));
    assert_eq!(ja["locale"], "ja");
    assert_eq!(
        ja["boundaries"],
        json!(rhoella::line_break_opportunities(locale_text, Some("ja")).expect("ja line"))
    );

    // An unknown kind is invalid arguments.
    let bad_kind = call_tool(&mut server, 5, "rhoella_segment", json!({"text": "x", "kind": "nope"}));
    assert!(is_error(&bad_kind));
    assert!(tool_text(&bad_kind).contains("Invalid arguments for tool rhoella_segment"));

    // --- rhoella_collate ---
    let compare = call_tool(
        &mut server,
        6,
        "rhoella_collate",
        json!({"a": "résumé", "b": "resume", "locale": "en"}),
    );
    assert!(!is_error(&compare), "{}", tool_text(&compare));
    let payload = tool_json(&compare);
    let expected = match rhoella::cldr_data::collation_compare("résumé", "resume", Some("en"))
        .expect("library compare")
    {
        std::cmp::Ordering::Less => "less",
        std::cmp::Ordering::Equal => "equal",
        std::cmp::Ordering::Greater => "greater",
    };
    assert_eq!(payload["compare"], expected);
    assert_eq!(payload["locale"], "en");

    let sorted = tool_json(&call_tool(
        &mut server,
        7,
        "rhoella_collate",
        json!({"strings": ["b", "a", "c"], "locale": "en"}),
    ));
    assert_eq!(sorted["sorted"], json!(["a", "b", "c"]));

    // Runtime options: numeric digit ordering.
    let numeric = tool_json(&call_tool(
        &mut server,
        8,
        "rhoella_collate",
        json!({"strings": ["item10", "item2"], "options": {"numeric": true}}),
    ));
    assert_eq!(numeric["sorted"], json!(["item2", "item10"]));
    let plain = tool_json(&call_tool(
        &mut server,
        9,
        "rhoella_collate",
        json!({"strings": ["item10", "item2"]}),
    ));
    assert_eq!(plain["sorted"], json!(["item10", "item2"]));
    let primary = tool_json(&call_tool(
        &mut server,
        10,
        "rhoella_collate",
        json!({"a": "a", "b": "A", "options": {"strength": "primary"}}),
    ));
    assert_eq!(primary["compare"], "equal");

    let key = tool_json(&call_tool(&mut server, 11, "rhoella_collate", json!({"key": "abc"})));
    let expected_hex: String = rhoella::cldr_data::collation_sort_key("abc", None)
        .expect("library sort key")
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(key["sortKey"], expected_hex);

    // --- rhoella_transliterate ---
    let transliterated = call_tool(
        &mut server,
        12,
        "rhoella_transliterate",
        json!({"text": "Привет", "transform": "Cyrillic-Latin"}),
    );
    assert!(!is_error(&transliterated), "{}", tool_text(&transliterated));
    let payload = tool_json(&transliterated);
    assert_eq!(
        payload["result"],
        rhoella::transliterate("Привет", "Cyrillic-Latin").expect("library transliterate")
    );
    assert_eq!(payload["transform"], "Cyrillic-Latin");

    let unknown_transform = call_tool(
        &mut server,
        13,
        "rhoella_transliterate",
        json!({"text": "x", "transform": "Not-A-Transform"}),
    );
    assert!(is_error(&unknown_transform));
    assert!(tool_text(&unknown_transform).contains("UnknownTransformError"));

    // --- rhoella_convert_unit: direct, chain, preferred, quantity ---
    let direct = tool_json(&call_tool(
        &mut server,
        14,
        "rhoella_convert_unit",
        json!({"value": "1", "from": "kilometer", "to": "meter"}),
    ));
    assert_eq!(direct["value"], "1000");
    assert_eq!(
        direct["value"],
        rhoella::convert_unit("1", "kilometer", "meter").expect("library convert")
    );

    let temperature = tool_json(&call_tool(
        &mut server,
        15,
        "rhoella_convert_unit",
        json!({"value": 100, "from": "celsius", "to": "fahrenheit"}),
    ));
    assert_eq!(temperature["value"], "212");

    let chain = tool_json(&call_tool(
        &mut server,
        16,
        "rhoella_convert_unit",
        json!({"value": "1.5", "from": "meter", "to": ["foot", "inch"]}),
    ));
    assert_eq!(
        chain["parts"],
        rhoella::convert_unit_to_parts("1.5", "meter", &["foot", "inch"]).expect("library parts")
    );

    let preferred = tool_json(&call_tool(
        &mut server,
        17,
        "rhoella_convert_unit",
        json!({"value": "5", "from": "kilometer", "locale": "en-US"}),
    ));
    assert_eq!(
        rhoella::convert_unit_to_preferred("5", "kilometer", "en-US", None).expect("library preferred"),
        preferred
    );
    assert_eq!(preferred["unit"], "mile");

    let quantity = tool_json(&call_tool(
        &mut server,
        18,
        "rhoella_convert_unit",
        json!({"unit": "kilometer"}),
    ));
    assert_eq!(quantity["quantity"], "length");
    let unknown_unit = tool_json(&call_tool(
        &mut server,
        19,
        "rhoella_convert_unit",
        json!({"unit": "nonexistent-unit"}),
    ));
    assert_eq!(unknown_unit["quantity"], Value::Null);

    let incompatible = call_tool(
        &mut server,
        20,
        "rhoella_convert_unit",
        json!({"value": "1", "from": "meter", "to": "kilogram"}),
    );
    assert!(is_error(&incompatible));
    assert!(tool_text(&incompatible).contains("IncompatibleUnitsError"));

    // --- rhoella_qa: findings mirror the library report ---
    let source = "hello = Hello, { $name }!\nitems = { $count ->\n    [one] One item\n   *[other] { $count } items\n}\n";
    let target = "hello = Bonjour !\nitems = { $count ->\n    [one] Un article\n   *[other] { $count } articles\n}\nunused = Extra\n";
    let qa = call_tool(
        &mut server,
        22,
        "rhoella_qa",
        json!({"source": source, "target": target, "sourceLocale": "en", "targetLocale": "fr"}),
    );
    assert!(!is_error(&qa), "{}", tool_text(&qa));
    let report = tool_json(&qa);
    assert_eq!(
        report["findings"],
        rhoella::qa_catalog(source, target, "en", "fr").expect("library qa")["findings"]
    );
    assert_eq!(report["summary"]["findings"], 2);
    assert_eq!(report["findings"][0]["code"], "missing-variable");
    assert_eq!(report["findings"][0]["entry"], "hello");
    assert_eq!(report["findings"][0]["detail"], "name");
    assert_eq!(report["findings"][1]["code"], "extra-message");
    assert_eq!(report["findings"][1]["entry"], "unused");

    // targetLocale drives the CLDR cardinal plural-arm coverage check.
    let plural_source =
        "items = { NUMBER($count) ->\n    [one] One item\n   *[other] { $count } items\n}\n";
    let plural_target = "items = { NUMBER($count) ->\n    [one] { $count } article\n   *[other] { $count } articles\n}\n";
    let pl = tool_json(&call_tool(
        &mut server,
        23,
        "rhoella_qa",
        json!({"source": plural_source, "target": plural_target, "targetLocale": "pl"}),
    ));
    let arms: Vec<&str> = pl["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|finding| {
            assert_eq!(finding["code"], "missing-plural-arm");
            finding["detail"].as_str().expect("detail")
        })
        .collect();
    assert_eq!(arms, ["few", "many"]);

    // --- rhoella_diff: change records mirror the library report ---
    let old = "greeting = Hello, { $name }!\nbye = Bye\n";
    let new = "greeting = Hello, { $name }! Welcome, { $title }.\nbye = Bye\nlater = Later\n";
    let diff = call_tool(
        &mut server,
        24,
        "rhoella_diff",
        json!({"old": old, "new": new}),
    );
    assert!(!is_error(&diff), "{}", tool_text(&diff));
    let changes = tool_json(&diff);
    assert_eq!(
        changes["changes"],
        rhoella::diff_catalog(old, new).expect("library diff")["changes"]
    );
    let codes: Vec<&str> = changes["changes"]
        .as_array()
        .expect("changes")
        .iter()
        .map(|change| change["code"].as_str().expect("code"))
        .collect();
    assert_eq!(codes, ["changed-value", "variable-added", "added"]);
    assert_eq!(changes["summary"]["changes"], 3);

    // --- rhoella_conformance now reports the loaded package ---
    let conformance = tool_json(&call_tool(&mut server, 21, "rhoella_conformance", json!({})));
    assert_eq!(conformance["cldr"]["loaded"], true);
    assert_eq!(conformance["cldr"]["release"], "49.1.0");
    assert_eq!(conformance["cldr"]["localeCount"], 96);
}

// --- in-process: the protocol shapes -------------------------------------------------

#[test]
fn the_modern_protocol_is_stateless() {
    let mut server = Server::new();

    // server/discover is answered without any handshake.
    let discover = request(&mut server, 1, "server/discover", modern_params(json!({})));
    assert!(discover.get("error").is_none(), "{discover}");
    let result = &discover["result"];
    assert_eq!(result["resultType"], "complete");
    assert_eq!(result["ttlMs"], 3_600_000);
    assert_eq!(result["cacheScope"], "public");
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "rhoella-mcp"
    );
    assert!(result["supportedVersions"]
        .as_array()
        .expect("versions")
        .contains(&json!(MODERN_PROTOCOL_VERSION)));

    // tools/list and tools/call with an inline 2026-07-28 version need
    // no initialize.
    let list = request(&mut server, 2, "tools/list", modern_params(json!({})));
    assert_eq!(list["result"]["resultType"], "complete");
    assert_eq!(list["result"]["tools"].as_array().expect("tools").len(), 12);
    assert_eq!(list["result"]["ttlMs"], 3_600_000);
    assert_eq!(list["result"]["cacheScope"], "public");
    let call = request(
        &mut server,
        3,
        "tools/call",
        modern_params(json!({"name": "rhoella_lint", "arguments": {"source": "a = b\n"}})),
    );
    assert_eq!(call["result"]["resultType"], "complete");
    assert_eq!(call["result"]["isError"], false);
    assert_eq!(
        call["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "rhoella-mcp"
    );

    // An inline classic version gets the classic result shape.
    let classic_inline = request(
        &mut server,
        4,
        "tools/list",
        json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "2025-11-25"}}),
    );
    assert!(classic_inline["result"].get("resultType").is_none());
    assert_eq!(
        classic_inline["result"]["tools"]
            .as_array()
            .expect("tools")
            .len(),
        12
    );

    // An unsupported inline version is UnsupportedProtocolVersionError.
    let unsupported = request(
        &mut server,
        5,
        "tools/list",
        json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "1999-01-01"}}),
    );
    assert_eq!(unsupported["error"]["code"], -32022);
    assert_eq!(unsupported["error"]["data"]["requested"], "1999-01-01");
    let supported: Vec<&str> = unsupported["error"]["data"]["supported"]
        .as_array()
        .expect("supported")
        .iter()
        .map(|v| v.as_str().expect("version"))
        .collect();
    assert!(supported.contains(&MODERN_PROTOCOL_VERSION));
    assert!(supported.contains(&"2025-11-25"));

    // initialize and ping were removed in 2026-07-28.
    let initialize = request(&mut server, 6, "initialize", modern_params(json!({})));
    assert_eq!(initialize["error"]["code"], -32601);
    let ping = request(&mut server, 7, "ping", modern_params(json!({})));
    assert_eq!(ping["error"]["code"], -32601);

    // classic requests need no session either (the server is stateless
    // for tools): tools/list works before any initialize.
    let list_classic = request(&mut server, 8, "tools/list", json!({}));
    assert_eq!(list_classic["result"]["tools"].as_array().expect("tools").len(), 12);
    let ping_classic = request(&mut server, 9, "ping", json!({}));
    assert_eq!(ping_classic["result"], json!({}));

    // Notifications never answer.
    assert!(notify(&mut server, "notifications/initialized", json!({})).is_empty());
    assert!(notify(&mut server, "notifications/cancelled", json!({"requestId": 1})).is_empty());

    // Malformed messages: Invalid Request.
    let not_an_object = server.handle(&json!("hello"));
    assert_eq!(not_an_object.len(), 1);
    assert_eq!(not_an_object[0]["id"], Value::Null);
    assert_eq!(not_an_object[0]["error"]["code"], -32600);
    let missing_method = server.handle(&json!({"jsonrpc": "2.0", "id": 10}));
    assert_eq!(missing_method[0]["error"]["code"], -32600);
    assert_eq!(missing_method[0]["id"], 10);
    // A client response (result/error, no method) is ignored.
    assert!(server
        .handle(&json!({"jsonrpc": "2.0", "id": 1, "result": {}}))
        .is_empty());
    assert!(server
        .handle(&json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -1, "message": "x"}}))
        .is_empty());
}

#[test]
fn initialize_handshake_and_error_shapes() {
    // Version negotiation: a known classic version is echoed; an unknown
    // one gets our latest classic version.
    let mut server = Server::new();
    assert!(!server.initialized());
    let initialized = request(
        &mut server,
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
    );
    assert_eq!(initialized["result"]["protocolVersion"], "2025-06-18");
    assert!(server.initialized());
    assert_eq!(server.classic_version(), Some("2025-06-18"));

    let mut other = Server::new();
    let fallback = request(
        &mut other,
        1,
        "initialize",
        json!({"protocolVersion": "2020-01-01", "capabilities": {}}),
    );
    assert_eq!(
        fallback["result"]["protocolVersion"],
        CLASSIC_PROTOCOL_VERSIONS[0]
    );

    let mut missing = Server::new();
    let error = request(&mut missing, 1, "initialize", json!({}));
    assert_eq!(error["error"]["code"], -32602);

    // tools/call: unknown tool is an Invalid Params protocol error.
    let unknown = request(
        &mut server,
        2,
        "tools/call",
        json!({"name": "nope", "arguments": {}}),
    );
    assert_eq!(unknown["error"]["code"], -32602);
    assert!(unknown["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Unknown tool: nope"));
    let missing_name = request(&mut server, 3, "tools/call", json!({}));
    assert_eq!(missing_name["error"]["code"], -32602);

    // Argument errors are CallToolResult errors with isError: true.
    let bad_arguments = call_tool(&mut server, 4, "rhoella_lint", json!(5));
    assert!(is_error(&bad_arguments));
    assert!(tool_text(&bad_arguments).contains("arguments must be a JSON object"));

    let missing_source = call_tool(&mut server, 5, "rhoella_lint", json!({}));
    assert!(is_error(&missing_source));
    assert_eq!(
        tool_text(&missing_source),
        "Invalid arguments for tool rhoella_lint: Missing required property 'source' or 'path' (or 'sources')"
    );

    let unreadable = call_tool(&mut server, 6, "rhoella_lint", json!({"path": "/no/such/file.ftl"}));
    assert!(is_error(&unreadable));
    assert!(tool_text(&unreadable).starts_with("Cannot read /no/such/file.ftl:"));

    let bad_cldr = call_tool(
        &mut server,
        7,
        "rhoella_validate",
        json!({"source": "a = b\n", "cldrPath": "/no/such/package"}),
    );
    assert!(is_error(&bad_cldr));
    assert!(tool_text(&bad_cldr).contains("carries no manifest.json"));

    // rhoella_validate: a clean resource, then references and attributes.
    let clean = call_tool(
        &mut server,
        8,
        "rhoella_validate",
        json!({"source": "a = A\nb = { a }\n"}),
    );
    let payload = tool_json(&clean);
    assert_eq!(payload["clean"], true);
    assert_eq!(payload["errorCount"], 0);
    assert_eq!(payload["errors"], json!([]));

    let broken = call_tool(
        &mut server,
        9,
        "rhoella_validate",
        json!({"source": "term = { -nope }\na = 1\nref = { a.missing }\n"}),
    );
    let payload = tool_json(&broken);
    assert_eq!(payload["clean"], false);
    let errors = payload["errors"].as_array().expect("errors");
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].as_str().unwrap().contains("undefined term \"-nope\""));
    assert!(errors[1].as_str().unwrap().contains("has no attribute .missing"));

    // rhoella_format: the already-canonical resource is unchanged.
    let canonical = call_tool(&mut server, 10, "rhoella_format", json!({"source": "a = one\n"}));
    let payload = tool_json(&canonical);
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["changed"], false);
    assert_eq!(payload["formatted"], "a = one\n");

    // rhoella_extract reports parse diagnostics beside the catalog.
    let junk = call_tool(
        &mut server,
        11,
        "rhoella_extract",
        json!({"source": "ok = fine\njunk line here\n"}),
    );
    assert!(!is_error(&junk));
    let payload = tool_json(&junk);
    assert_eq!(payload["messageCount"], 1);
    assert_eq!(payload["errorCount"], 1);
    assert_eq!(payload["diagnostics"][0]["type"], "Parser");
    assert_eq!(payload["files"][0]["messages"][0]["id"], "ok");
}

#[test]
fn serve_reads_newline_delimited_messages_and_reports_parse_errors() {
    let input = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"params\":{}}\nnot json\n\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n";
    let mut output: Vec<u8> = Vec::new();
    let code = rhoella::mcp::serve(std::io::Cursor::new(input.as_bytes().to_vec()), &mut output);
    assert_eq!(code, 0);
    let lines: Vec<Value> = output
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).expect("one JSON message per line"))
        .collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[0]["result"], json!({}));
    assert_eq!(lines[1]["id"], Value::Null);
    assert_eq!(lines[1]["error"]["code"], -32700);
    assert_eq!(lines[2]["id"], 2);
    assert_eq!(lines[2]["result"]["tools"].as_array().expect("tools").len(), 12);
}
