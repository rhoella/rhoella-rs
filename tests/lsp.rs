//! The `rhoella-lsp` language server (rhoella/rhoella-rs#443).
//!
//! * `the_binary_speaks_lsp_over_stdio` drives the real `rhoella-lsp`
//!   binary over pipes: initialize → didOpen with errors →
//!   publishDiagnostics → hover → definition → references → rename →
//!   documentSymbol → codeAction → formatting → didChange (full and
//!   incremental) → shutdown → exit.
//! * The remaining tests drive [`rhoella::lsp::Server`] in-process:
//!   hover, cross-file definition/references/rename through a
//!   workspace root, variable rename, code actions, the outline, the
//!   optional reference check, the lifecycle errors, and a sweep over
//!   the FTL corpus checking the server against [`rhoella::cst`] and
//!   [`rhoella::fmt`].

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use rhoella::lsp::{path_to_uri, uri_to_path, Server};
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

fn init_server(server: &mut Server, root_uri: Option<&str>, options: Value) -> Value {
    let mut params = json!({"processId": null, "capabilities": {}, "initializationOptions": options});
    if let Some(uri) = root_uri {
        params["rootUri"] = json!(uri);
    }
    let response = request(server, 1, "initialize", params);
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(response["result"]["serverInfo"]["name"], "rhoella-lsp");
    let out = notify(server, "initialized", json!({}));
    assert!(out.is_empty());
    response
}

/// Open a document; returns the diagnostics of its first publish.
fn open(server: &mut Server, uri: &str, language: &str, text: &str) -> Vec<Value> {
    let out = notify(
        server,
        "textDocument/didOpen",
        json!({"textDocument": {"uri": uri, "languageId": language, "version": 1, "text": text}}),
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0]["method"], "textDocument/publishDiagnostics");
    out[0]["params"]["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("diagnostics array: {out:?}"))
        .clone()
}

fn pos(line: u32, character: u32) -> Value {
    json!({"line": line, "character": character})
}

fn range(start: Value, end: Value) -> Value {
    json!({"start": start, "end": end})
}

/// Every occurrence of `needle` in `text`: (0-based line, UTF-16 start
/// column, UTF-16 end column).
fn occurrences(text: &str, needle: &str) -> Vec<(u32, u32, u32)> {
    let width: u32 = needle.chars().map(|c| c.len_utf16() as u32).sum();
    let mut out = Vec::new();
    for (line_no, line) in text.split('\n').enumerate() {
        let mut from = 0usize;
        while let Some(index) = line[from..].find(needle) {
            let index = from + index;
            let start: u32 = line[..index].chars().map(|c| c.len_utf16() as u32).sum();
            out.push((line_no as u32, start, start + width));
            from = index + 1;
        }
    }
    out
}

/// The LSP position of the `nth` occurrence of `needle` in `text`.
fn at(text: &str, needle: &str, nth: usize) -> Value {
    let found = occurrences(text, needle);
    let (line, start, _) = *found
        .get(nth)
        .unwrap_or_else(|| panic!("{needle:?} occurrence {nth} not in {text:?}"));
    pos(line, start)
}

/// The range of the `nth` occurrence of `needle` in `text`.
fn at_range(text: &str, needle: &str, nth: usize) -> Value {
    let found = occurrences(text, needle);
    let (line, start, end) = *found
        .get(nth)
        .unwrap_or_else(|| panic!("{needle:?} occurrence {nth} not in {text:?}"));
    range(pos(line, start), pos(line, end))
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rhoella-lsp-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        TempDir { path }
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.path.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent dir");
        }
        std::fs::write(&path, content).expect("write temp file");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

// --- the binary over pipes ------------------------------------------------------

struct Client {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
}

impl Client {
    fn start() -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rhoella-lsp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn rhoella-lsp");
        let stdin = child.stdin.take().expect("stdin pipe");
        let stdout = child.stdout.take().expect("stdout pipe");
        Client {
            child,
            stdin,
            reader: BufReader::new(stdout),
        }
    }

    fn send(&mut self, message: &Value) {
        let body = serde_json::to_vec(message).expect("serialize");
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len()).expect("header");
        self.stdin.write_all(&body).expect("body");
        self.stdin.flush().expect("flush");
    }

    fn recv(&mut self) -> Value {
        let mut length: Option<usize> = None;
        loop {
            let mut line = String::new();
            let read = self.reader.read_line(&mut line).expect("header line");
            assert!(read > 0, "the server closed stdout");
            let header = line.trim_end_matches(['\r', '\n']);
            if header.is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':') {
                if name.trim().eq_ignore_ascii_case("content-length") {
                    length = Some(value.trim().parse().expect("Content-Length"));
                }
            }
        }
        let mut body = vec![0u8; length.expect("Content-Length header")];
        self.reader.read_exact(&mut body).expect("body");
        serde_json::from_slice(&body).expect("JSON-RPC body")
    }

    fn response(&mut self, id: i64) -> Value {
        loop {
            let message = self.recv();
            if message.get("id") == Some(&json!(id)) {
                return message;
            }
        }
    }

    fn notification(&mut self, method: &str) -> Value {
        loop {
            let message = self.recv();
            if message.get("method").and_then(Value::as_str) == Some(method) {
                return message;
            }
        }
    }

    fn request(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.response(id)
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn finish(mut self) -> i32 {
        self.child.wait().expect("wait rhoella-lsp").code().unwrap_or(-1)
    }
}

#[test]
fn the_binary_speaks_lsp_over_stdio() {
    let source = "# Greeting shown on the home page.\n\
                  hello = Hello, { $name }!\n\
                  \x20   .label = Name\n\
                  ref = See { hello } and { hello.label }.\n\
                  -brand = Acme\n\
                  use = { brand }\n\
                  broken = { }\n\
                  ???\n";
    let uri = "file:///lsp-test/basic.ftl";
    let mut client = Client::start();

    // initialize
    let init = client.request(
        1,
        "initialize",
        json!({"processId": null, "rootUri": null, "capabilities": {}}),
    );
    assert!(init.get("error").is_none(), "{init}");
    let capabilities = &init["result"]["capabilities"];
    assert_eq!(init["result"]["serverInfo"]["name"], "rhoella-lsp");
    assert_eq!(capabilities["positionEncoding"], "utf-16");
    assert_eq!(capabilities["textDocumentSync"]["openClose"], true);
    assert_eq!(capabilities["textDocumentSync"]["change"], 2);
    assert_eq!(capabilities["hoverProvider"], true);
    assert_eq!(capabilities["definitionProvider"], true);
    assert_eq!(capabilities["referencesProvider"], true);
    assert_eq!(capabilities["renameProvider"]["prepareProvider"], true);
    assert_eq!(capabilities["documentSymbolProvider"], true);
    assert_eq!(
        capabilities["codeActionProvider"]["codeActionKinds"],
        json!(["quickfix"])
    );
    assert_eq!(capabilities["documentFormattingProvider"], true);
    client.notify("initialized", json!({}));

    // didOpen with a broken block and a junk line → publishDiagnostics
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": uri, "languageId": "fluent", "version": 1, "text": source}}),
    );
    let published = client.notification("textDocument/publishDiagnostics");
    assert_eq!(published["params"]["uri"], uri);
    assert_eq!(published["params"]["version"], 1);
    let diagnostics = published["params"]["diagnostics"].as_array().unwrap().clone();
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    // "broken value on broken" narrows to the id span.
    assert_eq!(diagnostics[0]["message"], "broken value on broken");
    assert_eq!(diagnostics[0]["range"], at_range(source, "broken", 0));
    assert_eq!(diagnostics[0]["severity"], 1);
    assert_eq!(diagnostics[0]["code"], "parser");
    assert_eq!(diagnostics[0]["source"], "rhoella");
    // The junk line keeps its line span.
    assert_eq!(diagnostics[1]["message"], "junk line \"???\"");
    assert_eq!(diagnostics[1]["range"], at_range(source, "???", 0));

    // hover on the definition id: signature + the comment above
    let hover = client.request(
        2,
        "textDocument/hover",
        json!({"textDocument": {"uri": uri}, "position": at(source, "hello", 0)}),
    );
    let value = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(value.contains("```fluent\nhello = Hello, { $name }!\n    .label = Name\n```"), "{value}");
    assert!(value.contains("**message** `hello`"), "{value}");
    assert!(value.contains("Greeting shown on the home page."), "{value}");
    assert_eq!(hover["result"]["range"], at_range(source, "hello", 0));

    // hover on a variable
    let hover = client.request(
        3,
        "textDocument/hover",
        json!({"textDocument": {"uri": uri}, "position": at(source, "name", 0)}),
    );
    let value = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(value.contains("**variable** `$name`"), "{value}");

    // definition: message reference, attribute reference
    let definition = client.request(
        4,
        "textDocument/definition",
        json!({"textDocument": {"uri": uri}, "position": at(source, "hello", 1)}),
    );
    let locations = definition["result"].as_array().unwrap();
    assert_eq!(locations.len(), 1);
    assert_eq!(locations[0]["uri"], uri);
    assert_eq!(locations[0]["range"], at_range(source, "hello", 0));
    let definition = client.request(
        5,
        "textDocument/definition",
        json!({"textDocument": {"uri": uri}, "position": at(source, "label", 1)}),
    );
    assert_eq!(
        definition["result"][0]["range"],
        at_range(source, "label", 0),
        "the attribute name on its definition line"
    );

    // references include the definition and both references
    let references = client.request(
        6,
        "textDocument/references",
        json!({
            "textDocument": {"uri": uri},
            "position": at(source, "hello", 0),
            "context": {"includeDeclaration": true}
        }),
    );
    let locations = references["result"].as_array().unwrap();
    assert_eq!(locations.len(), 3, "{locations:?}");
    assert_eq!(locations[0]["range"], at_range(source, "hello", 0));
    assert_eq!(locations[1]["range"], at_range(source, "hello", 1));
    assert_eq!(locations[2]["range"], at_range(source, "hello", 2));
    let references = client.request(
        7,
        "textDocument/references",
        json!({
            "textDocument": {"uri": uri},
            "position": at(source, "hello", 0),
            "context": {"includeDeclaration": false}
        }),
    );
    assert_eq!(references["result"].as_array().unwrap().len(), 2);

    // prepareRename + rename of a message id: the definition and its references
    let prepared = client.request(
        8,
        "textDocument/prepareRename",
        json!({"textDocument": {"uri": uri}, "position": at(source, "ref", 0)}),
    );
    assert_eq!(prepared["result"]["placeholder"], "ref");
    assert_eq!(prepared["result"]["range"], at_range(source, "ref", 0));
    let renamed = client.request(
        9,
        "textDocument/rename",
        json!({"textDocument": {"uri": uri}, "position": at(source, "hello", 0), "newName": "hi"}),
    );
    let edits = renamed["result"]["changes"][uri].as_array().unwrap();
    assert_eq!(edits.len(), 3);
    assert_eq!(edits[0]["newText"], "hi");
    assert_eq!(edits[0]["range"], at_range(source, "hello", 0));
    assert_eq!(edits[1]["range"], at_range(source, "hello", 1));
    assert_eq!(edits[2]["range"], at_range(source, "hello", 2));

    // variable rename: the name without the `$` sigil
    let prepared = client.request(
        10,
        "textDocument/prepareRename",
        json!({"textDocument": {"uri": uri}, "position": at(source, "$name", 0)}),
    );
    assert_eq!(prepared["result"]["placeholder"], "name");
    assert_eq!(prepared["result"]["range"], at_range(source, "name", 0));
    let renamed = client.request(
        11,
        "textDocument/rename",
        json!({"textDocument": {"uri": uri}, "position": at(source, "$name", 0), "newName": "user"}),
    );
    let edits = renamed["result"]["changes"][uri].as_array().unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0]["newText"], "user");
    assert_eq!(edits[0]["range"], at_range(source, "name", 0));

    // documentSymbol: the CST outline
    let symbols = client.request(
        12,
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": uri}}),
    );
    let symbols = symbols["result"].as_array().unwrap();
    let names: Vec<&str> = symbols.iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["hello", "ref", "-brand", "use", "broken"]);
    assert_eq!(symbols[0]["kind"], 12);
    assert_eq!(symbols[2]["kind"], 14);
    assert_eq!(symbols[2]["detail"], "term");
    assert_eq!(symbols[0]["children"][0]["name"], "label");
    assert_eq!(symbols[0]["children"][0]["kind"], 8);
    assert_eq!(symbols[0]["children"][0]["selectionRange"], at_range(source, "label", 0));

    // codeAction: the missing `-` term sigil on `{ brand }`
    let brand_ref = at(source, "brand", 1);
    let brand_range = at_range(source, "brand", 1);
    let actions = client.request(
        13,
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": uri},
            "range": brand_range,
            "context": {"diagnostics": diagnostics.clone()}
        }),
    );
    let actions = actions["result"].as_array().unwrap();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["kind"], "quickfix");
    assert_eq!(
        actions[0]["title"],
        "Insert the term sigil: reference the term `-brand`"
    );
    let edit = &actions[0]["edit"]["changes"][uri][0];
    assert_eq!(edit["newText"], "-brand");
    assert_eq!(edit["range"], brand_range);
    assert_eq!(brand_ref["line"], edit["range"]["start"]["line"]);

    // codeAction: comment out the junk line (with the diagnostic attached)
    let junk_range = at_range(source, "???", 0);
    let actions = client.request(
        14,
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": uri},
            "range": junk_range,
            "context": {"diagnostics": diagnostics}
        }),
    );
    let actions = actions["result"].as_array().unwrap();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["title"], "Comment out the junk line (line 8)");
    assert_eq!(actions[0]["edit"]["changes"][uri][0]["newText"], "# ");
    assert_eq!(
        actions[0]["edit"]["changes"][uri][0]["range"],
        range(junk_range["start"].clone(), junk_range["start"].clone())
    );
    assert_eq!(actions[0]["diagnostics"].as_array().unwrap().len(), 1);

    // didChange (full) → clean document → empty diagnostics
    let unformatted = "# Greeting\nhello=Hello, { $name }!\n    .label=Name\n";
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": uri, "version": 2},
            "contentChanges": [{"text": unformatted}]
        }),
    );
    let published = client.notification("textDocument/publishDiagnostics");
    assert_eq!(published["params"]["version"], 2);
    assert_eq!(published["params"]["diagnostics"], json!([]));

    // formatting: one full-document edit with the canonical text
    let formatting = client.request(
        15,
        "textDocument/formatting",
        json!({
            "textDocument": {"uri": uri},
            "options": {"tabSize": 4, "insertSpaces": true}
        }),
    );
    let edits = formatting["result"].as_array().unwrap();
    assert_eq!(edits.len(), 1);
    let formatted = rhoella::fmt::format_source(unformatted).unwrap();
    assert_eq!(edits[0]["newText"], formatted);
    assert_eq!(edits[0]["range"], range(pos(0, 0), pos(3, 0)));

    // didChange (incremental): insert a broken block on line 1
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": uri, "version": 3},
            "contentChanges": [{
                "range": range(pos(1, 0), pos(1, 0)),
                "text": "broken = { }\n"
            }]
        }),
    );
    let published = client.notification("textDocument/publishDiagnostics");
    assert_eq!(published["params"]["version"], 3);
    let diagnostics = published["params"]["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["message"], "broken value on broken");
    assert_eq!(diagnostics[0]["range"], range(pos(1, 0), pos(1, 6)));

    // didClose clears the diagnostics
    client.notify("textDocument/didClose", json!({"textDocument": {"uri": uri}}));
    let published = client.notification("textDocument/publishDiagnostics");
    assert_eq!(published["params"]["diagnostics"], json!([]));

    // shutdown, then exit: exit code 0
    let shutdown = client.request(16, "shutdown", Value::Null);
    assert_eq!(shutdown["result"], Value::Null);
    let after = client.request(17, "textDocument/hover", json!({}));
    assert_eq!(after["error"]["code"], -32600, "requests after shutdown are refused");
    client.notify("exit", Value::Null);
    assert_eq!(client.finish(), 0);
}

#[test]
fn exit_without_shutdown_exits_with_code_one() {
    let mut client = Client::start();
    let init = client.request(
        1,
        "initialize",
        json!({"processId": null, "rootUri": null, "capabilities": {}}),
    );
    assert!(init.get("error").is_none());
    client.notify("exit", json!({}));
    assert_eq!(client.finish(), 1);
}

#[test]
fn the_binary_prints_version_and_usage() {
    let version = Command::new(env!("CARGO_BIN_EXE_rhoella-lsp"))
        .arg("--version")
        .output()
        .expect("run --version");
    assert!(version.status.success());
    let text = String::from_utf8_lossy(&version.stdout);
    assert!(text.starts_with("rhoella-lsp "), "{text}");
    let usage = Command::new(env!("CARGO_BIN_EXE_rhoella-lsp"))
        .arg("--help")
        .output()
        .expect("run --help");
    assert!(usage.status.success());
    assert!(String::from_utf8_lossy(&usage.stdout).contains("--stdio"));
    let bad = Command::new(env!("CARGO_BIN_EXE_rhoella-lsp"))
        .arg("--nope")
        .output()
        .expect("run bad flag");
    assert_eq!(bad.status.code(), Some(2));
}

// --- lifecycle -------------------------------------------------------------------

#[test]
fn the_lifecycle_errors_follow_the_protocol() {
    let mut server = Server::new();
    let before = request(&mut server, 1, "textDocument/hover", json!({}));
    assert_eq!(before["error"]["code"], -32002, "not initialized");
    // Notifications before initialize are dropped.
    let out = notify(
        &mut server,
        "textDocument/didOpen",
        json!({"textDocument": {"uri": "file:///a.ftl", "languageId": "fluent", "version": 1, "text": "a = x\n"}}),
    );
    assert!(out.is_empty());
    init_server(&mut server, None, json!({}));
    let again = request(&mut server, 2, "initialize", json!({"capabilities": {}}));
    assert_eq!(again["error"]["code"], -32600, "already initialized");
    let unknown = request(&mut server, 3, "textDocument/workspaceSymbol", json!({}));
    assert_eq!(unknown["error"]["code"], -32601, "method not found");
    let bad = request(&mut server, 4, "textDocument/hover", json!({"textDocument": {"uri": "file:///x.ftl"}}));
    assert_eq!(bad["error"]["code"], -32602, "hover needs a position");
    let closed = request(
        &mut server,
        5,
        "textDocument/hover",
        json!({"textDocument": {"uri": "file:///not-open.ftl"}, "position": pos(0, 0)}),
    );
    assert!(closed["result"].is_null());
    let shutdown = request(&mut server, 6, "shutdown", Value::Null);
    assert!(shutdown["result"].is_null());
    let after = request(&mut server, 7, "textDocument/documentSymbol", json!({}));
    assert_eq!(after["error"]["code"], -32600);
    assert!(notify(&mut server, "exit", Value::Null).is_empty());
    assert_eq!(server.exit_code(), Some(0));
}

// --- hover -------------------------------------------------------------------------

#[test]
fn hover_shows_the_documentation_comment_and_the_signature() {
    let source = "# Greeting\n# shown on the home page\n\n# Not attached to anything.\n\n\
                  ## Count items\n\
                  count = { $n ->\n\
                  \x20   [one] One item\n\
                  \x20  *[other] { $n } items\n\
                  }\n\
                  -brand = Acme\n\
                  \x20   .gender = neuter\n\
                  use = { NUMBER($n) } { -brand.gender } { count }\n";
    let uri = "file:///hover.ftl";
    let mut server = Server::new();
    init_server(&mut server, None, json!({}));
    open(&mut server, uri, "fluent", source);

    // The comment run directly above the definition (no blank line).
    let hover = request(
        &mut server,
        2,
        "textDocument/hover",
        json!({"textDocument": {"uri": uri}, "position": at(source, "count", 0)}),
    );
    let value = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(value.contains("```fluent\ncount = { $n ->\n```"), "{value}");
    assert!(value.contains("**message** `count`"), "{value}");
    assert!(value.contains("Count items"), "{value}");
    assert!(!value.contains("Not attached"), "{value}");

    // A term's hover: kind, header line, attribute line, doc comment.
    let hover = request(
        &mut server,
        3,
        "textDocument/hover",
        json!({"textDocument": {"uri": uri}, "position": at(source, "-brand", 0)}),
    );
    let value = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(value.contains("```fluent\n-brand = Acme\n    .gender = neuter\n```"), "{value}");
    assert!(value.contains("**term** `-brand`"), "{value}");

    // Hover on a reference resolves to the definition.
    let hover = request(
        &mut server,
        4,
        "textDocument/hover",
        json!({"textDocument": {"uri": uri}, "position": at(source, "-brand", 1)}),
    );
    let value = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(value.contains("**term** `-brand`"), "{value}");
    assert_eq!(hover["result"]["range"], at_range(source, "-brand", 1));

    // Hover on an attribute reference shows the attribute signature.
    let hover = request(
        &mut server,
        5,
        "textDocument/hover",
        json!({"textDocument": {"uri": uri}, "position": at(source, "gender", 1)}),
    );
    let value = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(value.contains("```fluent\n.gender = neuter\n```"), "{value}");
    assert!(value.contains("**attribute** `.gender` of term `-brand`"), "{value}");

    // Built-in and host functions.
    let hover = request(
        &mut server,
        6,
        "textDocument/hover",
        json!({"textDocument": {"uri": uri}, "position": at(source, "NUMBER", 0)}),
    );
    let value = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(value.contains("**built-in function** `NUMBER`"), "{value}");

    // Plain text, blank lines and an undefined reference: no hover.
    for needle in ["Greeting", "items"] {
        let hover = request(
            &mut server,
            7,
            "textDocument/hover",
            json!({"textDocument": {"uri": uri}, "position": at(source, needle, 0)}),
        );
        assert!(hover["result"].is_null(), "no hover on {needle:?}");
    }
}

// --- cross-file definition / references / rename ------------------------------------

#[test]
fn workspace_definition_references_and_rename_span_the_open_and_disk_files() {
    let dir = TempDir::new("workspace");
    let shared_source = "# The brand\n-brand = Acme\nshared = Shared greeting { -brand }.\n    .note = A note\n";
    let app_source = "# The app greeting\ngreeting = Hello from { shared } and { shared.note }.\nuses-brand = { -brand } and { shared }\n";
    let shared_path = dir.write("strings/shared.ftl", shared_source);
    dir.write("strings/app.ftl", app_source);
    let app_uri = path_to_uri(&dir.path.join("strings/app.ftl"));
    let shared_uri = path_to_uri(&shared_path);
    let root_uri = path_to_uri(&dir.path);

    let mut server = Server::new();
    init_server(&mut server, Some(&root_uri), json!({}));
    // Only app.ftl is open: shared.ftl is found through the workspace root.
    open(&mut server, &app_uri, "fluent", app_source);

    // Definition of `shared` → the definition in shared.ftl.
    let definition = request(
        &mut server,
        2,
        "textDocument/definition",
        json!({"textDocument": {"uri": app_uri}, "position": at(app_source, "shared", 0)}),
    );
    let locations = definition["result"].as_array().unwrap();
    assert_eq!(locations.len(), 1, "{locations:?}");
    assert_eq!(locations[0]["uri"], shared_uri);
    assert_eq!(locations[0]["range"], at_range(shared_source, "shared", 0));

    // Definition of the attribute accessor `.note`.
    let definition = request(
        &mut server,
        3,
        "textDocument/definition",
        json!({"textDocument": {"uri": app_uri}, "position": at(app_source, "note", 0)}),
    );
    let locations = definition["result"].as_array().unwrap();
    assert_eq!(locations.len(), 1);
    assert_eq!(locations[0]["uri"], shared_uri);
    assert_eq!(locations[0]["range"], at_range(shared_source, "note", 0));

    // Definition of a term from `{ -brand }`.
    let definition = request(
        &mut server,
        4,
        "textDocument/definition",
        json!({"textDocument": {"uri": app_uri}, "position": at(app_source, "-brand", 1)}),
    );
    let locations = definition["result"].as_array().unwrap();
    assert_eq!(locations.len(), 1);
    assert_eq!(locations[0]["uri"], shared_uri);
    assert_eq!(locations[0]["range"], at_range(shared_source, "-brand", 0));

    // Hover on a cross-file reference uses the definition in shared.ftl
    // (and its doc comment), with a range in the requesting document.
    let hover = request(
        &mut server,
        5,
        "textDocument/hover",
        json!({"textDocument": {"uri": app_uri}, "position": at(app_source, "shared", 0)}),
    );
    let value = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(value.contains("**message** `shared`"), "{value}");
    assert!(value.contains("```fluent\nshared = Shared greeting { -brand }.\n    .note = A note\n```"), "{value}");
    assert_eq!(hover["result"]["range"], at_range(app_source, "shared", 0));

    // References to `shared` across both files.
    let references = request(
        &mut server,
        6,
        "textDocument/references",
        json!({
            "textDocument": {"uri": app_uri},
            "position": at(app_source, "shared", 0),
            "context": {"includeDeclaration": true}
        }),
    );
    let locations = references["result"].as_array().unwrap();
    let in_shared: Vec<&Value> = locations.iter().filter(|l| l["uri"] == shared_uri).collect();
    let in_app: Vec<&Value> = locations.iter().filter(|l| l["uri"] == app_uri).collect();
    assert_eq!(in_shared.len(), 1, "{locations:?}");
    assert_eq!(in_shared[0]["range"], at_range(shared_source, "shared", 0));
    assert_eq!(in_app.len(), 3, "{locations:?}"); // { shared }, { shared.note }, and the last { shared }
    assert_eq!(in_app[0]["range"], at_range(app_source, "shared", 0));
    assert_eq!(in_app[1]["range"], at_range(app_source, "shared", 1));
    assert_eq!(in_app[2]["range"], at_range(app_source, "shared", 2));

    // Rename `shared` → `common`: an edit in each file.
    let renamed = request(
        &mut server,
        7,
        "textDocument/rename",
        json!({"textDocument": {"uri": app_uri}, "position": at(app_source, "shared", 0), "newName": "common"}),
    );
    let changes = renamed["result"]["changes"].as_object().unwrap();
    assert_eq!(changes.len(), 2, "{changes:?}");
    let app_edits = changes[&app_uri].as_array().unwrap();
    assert_eq!(app_edits.len(), 3);
    for (edit, nth) in app_edits.iter().zip([0usize, 1, 2]) {
        assert_eq!(edit["newText"], "common");
        assert_eq!(edit["range"], at_range(app_source, "shared", nth));
    }
    let shared_edits = changes[&shared_uri].as_array().unwrap();
    assert_eq!(shared_edits.len(), 1);
    assert_eq!(shared_edits[0]["range"], at_range(shared_source, "shared", 0));

    // Rename the term `-brand` → `-acme` (a bare `acme` gains the sigil).
    let renamed = request(
        &mut server,
        8,
        "textDocument/rename",
        json!({"textDocument": {"uri": app_uri}, "position": at(app_source, "-brand", 1), "newName": "acme"}),
    );
    let changes = renamed["result"]["changes"].as_object().unwrap();
    let app_edits = changes[&app_uri].as_array().unwrap();
    assert_eq!(app_edits.len(), 1);
    assert_eq!(app_edits[0]["newText"], "-acme");
    assert_eq!(app_edits[0]["range"], at_range(app_source, "-brand", 1));
    let shared_edits = changes[&shared_uri].as_array().unwrap();
    assert_eq!(shared_edits.len(), 2);
    assert_eq!(shared_edits[0]["newText"], "-acme");
    assert_eq!(shared_edits[0]["range"], at_range(shared_source, "-brand", 0));
    assert_eq!(shared_edits[1]["range"], at_range(shared_source, "-brand", 1));

    // Renaming a message onto an existing id is refused.
    let collision = request(
        &mut server,
        9,
        "textDocument/rename",
        json!({"textDocument": {"uri": app_uri}, "position": at(app_source, "shared", 0), "newName": "greeting"}),
    );
    assert_eq!(collision["error"]["code"], -32803, "{collision}");
    assert!(collision["error"]["message"].as_str().unwrap().contains("already defined"));

    // Invalid names are refused too.
    let invalid = request(
        &mut server,
        10,
        "textDocument/rename",
        json!({"textDocument": {"uri": app_uri}, "position": at(app_source, "shared", 0), "newName": "-oops"}),
    );
    assert_eq!(invalid["error"]["code"], -32803);
    let invalid = request(
        &mut server,
        11,
        "textDocument/rename",
        json!({"textDocument": {"uri": app_uri}, "position": at(app_source, "shared", 0), "newName": "not a name"}),
    );
    assert_eq!(invalid["error"]["code"], -32803);

    // Attribute accessors are not renameable.
    let prepared = request(
        &mut server,
        12,
        "textDocument/prepareRename",
        json!({"textDocument": {"uri": app_uri}, "position": at(app_source, "note", 0)}),
    );
    assert!(prepared["result"].is_null());
}

#[test]
fn variable_rename_stays_within_the_resource() {
    let dir = TempDir::new("variables");
    let first = "hello = Hello, { $name }! Bye, { $name }.\n";
    let second = "other = Hi { $name } and { -term(gender: $name) }\n-term = T\n";
    dir.write("first.ftl", first);
    dir.write("second.ftl", second);
    let first_uri = path_to_uri(&dir.path.join("first.ftl"));
    let second_uri = path_to_uri(&dir.path.join("second.ftl"));
    let mut server = Server::new();
    init_server(&mut server, Some(&path_to_uri(&dir.path)), json!({}));
    open(&mut server, &first_uri, "fluent", first);
    open(&mut server, &second_uri, "fluent", second);

    let renamed = request(
        &mut server,
        2,
        "textDocument/rename",
        json!({"textDocument": {"uri": first_uri}, "position": at(first, "$name", 0), "newName": "who"}),
    );
    let changes = renamed["result"]["changes"].as_object().unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    let edits = changes[&first_uri].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0]["newText"], "who");
    assert_eq!(edits[0]["range"], at_range(first, "name", 0));
    assert_eq!(edits[1]["range"], at_range(first, "name", 1));

    // `$name` in the second resource — both its uses, and not the
    // named-argument name `gender` — is untouched by the first
    // resource's rename.
    let references = request(
        &mut server,
        3,
        "textDocument/references",
        json!({
            "textDocument": {"uri": second_uri},
            "position": at(second, "$name", 0),
            "context": {"includeDeclaration": true}
        }),
    );
    let locations = references["result"].as_array().unwrap();
    assert_eq!(locations.len(), 2, "{locations:?}");
    assert_eq!(locations[0]["range"], at_range(second, "name", 0));
    assert_eq!(locations[1]["range"], at_range(second, "name", 1));
    // Renaming in the second resource edits only that resource.
    let renamed = request(
        &mut server,
        4,
        "textDocument/rename",
        json!({"textDocument": {"uri": second_uri}, "position": at(second, "$name", 0), "newName": "who"}),
    );
    let changes = renamed["result"]["changes"].as_object().unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[&second_uri].as_array().unwrap().len(), 2);
}

// --- code actions, outline, formatting, diagnostics -------------------------------

#[test]
fn code_actions_suggest_sigils_and_comment_out_junk() {
    let source = "-brand = Acme\nother = Other\nuses-term = { brand }\nuses-msg = { -other }\nresolved = { other }\nmark = also a message\nbad line here\n";
    let uri = "file:///actions.ftl";
    let mut server = Server::new();
    init_server(&mut server, None, json!({}));
    open(&mut server, uri, "fluent", source);

    // `{ brand }` names no message but the term `-brand` exists.
    let actions = request(
        &mut server,
        2,
        "textDocument/codeAction",
        json!({"textDocument": {"uri": uri}, "range": at_range(source, "brand", 1), "context": {"diagnostics": []}}),
    );
    let actions = actions["result"].as_array().unwrap();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["kind"], "quickfix");
    assert_eq!(actions[0]["isPreferred"], true);
    assert_eq!(actions[0]["title"], "Insert the term sigil: reference the term `-brand`");
    let edit = &actions[0]["edit"]["changes"][uri][0];
    assert_eq!(edit["newText"], "-brand");
    assert_eq!(edit["range"], at_range(source, "brand", 1));
    assert!(actions[0].get("diagnostics").is_none());

    // `{ -other }` names no term but the message `other` exists.
    let actions = request(
        &mut server,
        3,
        "textDocument/codeAction",
        json!({"textDocument": {"uri": uri}, "range": at_range(source, "-other", 0), "context": {"diagnostics": []}}),
    );
    let actions = actions["result"].as_array().unwrap();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["title"], "Remove the term sigil: reference the message `other`");
    assert_eq!(actions[0]["edit"]["changes"][uri][0]["newText"], "other");

    // A resolved reference has no code action (`{ other }` on the
    // `resolved` line; the earlier occurrences are the definition and
    // the `-other` term reference).
    let actions = request(
        &mut server,
        4,
        "textDocument/codeAction",
        json!({"textDocument": {"uri": uri}, "range": at_range(source, "other", 2), "context": {"diagnostics": []}}),
    );
    assert_eq!(actions["result"], json!([]), "{actions:?}");

    // A junk line: comment it out.
    let junk = at_range(source, "bad line here", 0);
    let actions = request(
        &mut server,
        5,
        "textDocument/codeAction",
        json!({"textDocument": {"uri": uri}, "range": junk, "context": {"diagnostics": []}}),
    );
    let actions = actions["result"].as_array().unwrap();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["title"], "Comment out the junk line (line 7)");
    assert_eq!(actions[0]["edit"]["changes"][uri][0]["newText"], "# ");
    assert_eq!(
        actions[0]["edit"]["changes"][uri][0]["range"],
        range(junk["start"].clone(), junk["start"].clone())
    );

    // The `only` filter is honoured.
    let actions = request(
        &mut server,
        6,
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": uri},
            "range": junk,
            "context": {"diagnostics": [], "only": ["refactor"]}
        }),
    );
    assert_eq!(actions["result"], json!([]));
    let actions = request(
        &mut server,
        7,
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": uri},
            "range": junk,
            "context": {"diagnostics": [], "only": ["quickfix"]}
        }),
    );
    assert_eq!(actions["result"].as_array().unwrap().len(), 1);
}

#[test]
fn document_symbols_outline_the_cst() {
    let source = "# doc\nfoo = Foo { $x }\n    .one = 1\n    .two = 2\n-term = Term\nbar =\n    .only = x\n";
    let uri = "file:///outline.ftl";
    let mut server = Server::new();
    init_server(&mut server, None, json!({}));
    open(&mut server, uri, "fluent", source);
    let symbols = request(&mut server, 2, "textDocument/documentSymbol", json!({"textDocument": {"uri": uri}}));
    let symbols = symbols["result"].as_array().unwrap();
    assert_eq!(symbols.len(), 3);
    assert_eq!(symbols[0]["name"], "foo");
    assert_eq!(symbols[0]["kind"], 12);
    assert_eq!(symbols[0]["range"]["start"], pos(1, 0));
    assert_eq!(symbols[0]["selectionRange"], at_range(source, "foo", 0));
    let children = symbols[0]["children"].as_array().unwrap();
    assert_eq!(children.len(), 2);
    assert_eq!(children[0]["name"], "one");
    assert_eq!(children[0]["kind"], 8);
    assert_eq!(children[0]["selectionRange"], at_range(source, "one", 0));
    assert_eq!(children[1]["name"], "two");
    assert_eq!(symbols[1]["name"], "-term");
    assert_eq!(symbols[1]["kind"], 14);
    assert_eq!(symbols[1]["detail"], "term");
    assert!(symbols[1].get("children").is_none());
    assert_eq!(symbols[2]["name"], "bar");
    assert_eq!(symbols[2]["children"][0]["name"], "only");

    // An MF2 document has no FTL outline.
    let mf2 = "{{Hello {$x}}}";
    open(&mut server, "file:///m.mf2", "mf2", mf2);
    let symbols = request(&mut server, 3, "textDocument/documentSymbol", json!({"textDocument": {"uri": "file:///m.mf2"}}));
    assert_eq!(symbols["result"], json!([]));
}

#[test]
fn formatting_is_the_formatter_over_the_whole_document() {
    let uri = "file:///fmt.ftl";
    let mut server = Server::new();
    init_server(&mut server, None, json!({}));

    let ugly = "a=one\n\n\n\nb   =   { $n ->\n  [one]  One\n*[other] Other\n}\n";
    open(&mut server, uri, "fluent", ugly);
    let response = request(
        &mut server,
        2,
        "textDocument/formatting",
        json!({"textDocument": {"uri": uri}, "options": {"tabSize": 4, "insertSpaces": true}}),
    );
    let edits = response["result"].as_array().unwrap();
    assert_eq!(edits.len(), 1);
    let canonical = rhoella::fmt::format_source(ugly).unwrap();
    assert_eq!(edits[0]["newText"], canonical);
    assert_eq!(edits[0]["range"], range(pos(0, 0), pos(8, 0)));

    // Already canonical → no edits.
    let canonical_uri = "file:///canonical.ftl";
    open(&mut server, canonical_uri, "fluent", &canonical);
    let response = request(
        &mut server,
        3,
        "textDocument/formatting",
        json!({"textDocument": {"uri": canonical_uri}, "options": {"tabSize": 4, "insertSpaces": true}}),
    );
    assert_eq!(response["result"], json!([]));

    // Parse errors → the document is not formatted (null result).
    let broken_uri = "file:///broken.ftl";
    open(&mut server, broken_uri, "fluent", "broken = { }\n");
    let response = request(
        &mut server,
        4,
        "textDocument/formatting",
        json!({"textDocument": {"uri": broken_uri}, "options": {"tabSize": 4, "insertSpaces": true}}),
    );
    assert!(response["result"].is_null());

    // MF2 has no formatter.
    let mf2_uri = "file:///m.mf2";
    open(&mut server, mf2_uri, "mf2", "Hello { $name }!");
    let response = request(
        &mut server,
        5,
        "textDocument/formatting",
        json!({"textDocument": {"uri": mf2_uri}, "options": {"tabSize": 4, "insertSpaces": true}}),
    );
    assert!(response["result"].is_null());
}

#[test]
fn diagnostics_cover_duplicates_reference_checks_and_mf2() {
    let uri = "file:///d.ftl";
    let mut server = Server::new();
    init_server(&mut server, None, json!({}));

    // Duplicate ids are warnings even without the reference check.
    let duplicates = "a = one\na = two\n";
    let diagnostics = open(&mut server, uri, "fluent", duplicates);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["code"], "duplicate-id");
    assert_eq!(diagnostics[0]["severity"], 2);
    assert_eq!(diagnostics[0]["range"], at_range(duplicates, "a", 1));
    assert_eq!(
        diagnostics[0]["message"],
        "duplicate id \"a\" (first defined on line 1)"
    );

    // Undefined references are opt-in (`checkReferences`).
    let source = "a = { missing } { a.nope } { -term }\n    .attr = x\n";
    let diagnostics = open(&mut server, uri, "fluent", source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let mut checking = Server::new();
    init_server(&mut checking, None, json!({"checkReferences": true}));
    let diagnostics = open(&mut checking, uri, "fluent", source);
    let summary: Vec<(&str, &str)> = diagnostics
        .iter()
        .map(|d| (d["code"].as_str().unwrap(), d["message"].as_str().unwrap()))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("undefined-message", "undefined message \"missing\""),
            ("undefined-attribute", "message \"a\" has no attribute .nope"),
            ("undefined-term", "undefined term \"-term\""),
        ]
    );
    assert_eq!(diagnostics[0]["severity"], 2);
    assert_eq!(diagnostics[0]["range"], at_range(source, "missing", 0));
    assert_eq!(diagnostics[1]["range"], at_range(source, "nope", 0));
    assert_eq!(diagnostics[2]["range"], at_range(source, "-term", 0));

    // MF2: a well-formed message has no diagnostics; a broken one is
    // reported over the document.
    let mf2_uri = "file:///m.mf2";
    let diagnostics = open(&mut server, mf2_uri, "mf2", ".input {$n :number}\n{{You have {$n} items.}}\n");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let broken = "{{unclosed";
    let diagnostics = open(&mut server, mf2_uri, "mf2", broken);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["code"], "mf2-syntax");
    assert_eq!(diagnostics[0]["severity"], 1);
    assert_eq!(diagnostics[0]["range"], range(pos(0, 0), pos(0, 10)));
    // A data-model error (duplicate declaration) is reported too.
    let duplicates = ".input {$x :number}\n.input {$x :number}\n{{{$x}}}\n";
    let diagnostics = open(&mut server, mf2_uri, "mf2", duplicates);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["code"], "mf2-data-model");
}

#[test]
fn uri_helpers_round_trip() {
    let dir = TempDir::new("uris with space");
    let path = dir.path.join("a b.ftl");
    let uri = path_to_uri(&path);
    assert!(uri.starts_with("file:///"), "{uri}");
    assert!(uri.contains("%20"), "{uri}");
    assert_eq!(uri_to_path(&uri).unwrap(), path);
    assert!(uri_to_path("untitled:Untitled-1").is_none());
}

// --- the corpus sweep -------------------------------------------------------------

fn collect_ftl(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_ftl(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("ftl") {
            out.push(path);
        }
    }
}

#[test]
fn the_server_agrees_with_the_cst_and_the_formatter_over_the_corpus() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect_ftl(&root.join("testsuite"), &mut files);
    collect_ftl(&root.join("fuzz/corpus/cst"), &mut files);
    files.sort();
    assert_eq!(files.len(), 168, "the vendored FTL corpus");

    let mut server = Server::new();
    init_server(&mut server, None, json!({}));
    let mut parser_diagnostics = 0usize;
    let mut formatted_files = 0usize;
    let mut hovered_entries = 0usize;
    for (index, file) in files.iter().enumerate() {
        let source = std::fs::read_to_string(file).expect("corpus file");
        let uri = format!("file:///corpus/{index}.ftl");
        let diagnostics = open(&mut server, &uri, "fluent", &source);

        // The parser diagnostics are cst::diagnostics, in order, with
        // the message text preserved.
        let expected = rhoella::cst::diagnostics(&source);
        let parser: Vec<&Value> = diagnostics
            .iter()
            .filter(|d| d["code"] == "parser")
            .collect();
        assert_eq!(parser.len(), expected.len(), "{}", file.display());
        for (got, want) in parser.iter().zip(expected.iter()) {
            assert_eq!(got["message"], want.message, "{}", file.display());
            assert_eq!(got["severity"], 1);
            assert_eq!(got["source"], "rhoella");
            // The refined range lies inside the parser's span.
            let range_of = &got["range"];
            assert!(
                range_of["start"]["line"].as_u64().unwrap() >= (want.line as u64 - 1),
                "{}: {got:?}",
                file.display()
            );
            parser_diagnostics += 1;
        }

        // The outline: one symbol per message entry, with its attributes.
        let symbols = request(
            &mut server,
            2,
            "textDocument/documentSymbol",
            json!({"textDocument": {"uri": uri}}),
        );
        let symbols = symbols["result"].as_array().unwrap();
        let entries = rhoella::cst::parse(&source);
        let messages: Vec<&rhoella::cst::CstEntry> =
            entries.iter().filter(|e| e.kind == "message").collect();
        assert_eq!(symbols.len(), messages.len(), "{}", file.display());
        for (symbol, entry) in symbols.iter().zip(messages.iter()) {
            assert_eq!(symbol["name"].as_str(), entry.id.as_deref(), "{}", file.display());
            let attributes = entry.attributes.as_ref().map(|a| a.len()).unwrap_or(0);
            let children = symbol["children"].as_array().map(|c| c.len()).unwrap_or(0);
            assert_eq!(children, attributes, "{}", file.display());
        }

        // Formatting: the formatter's output, or no result when the
        // formatter refuses the source.
        let formatting = request(
            &mut server,
            3,
            "textDocument/formatting",
            json!({"textDocument": {"uri": uri}, "options": {"tabSize": 4, "insertSpaces": true}}),
        );
        match rhoella::fmt::format_source(&source) {
            Ok(canonical) => {
                formatted_files += 1;
                if canonical == source {
                    assert_eq!(formatting["result"], json!([]), "{}", file.display());
                } else {
                    let edits = formatting["result"].as_array().unwrap();
                    assert_eq!(edits.len(), 1, "{}", file.display());
                    assert_eq!(edits[0]["newText"], canonical, "{}", file.display());
                }
            }
            Err(_) => assert!(formatting["result"].is_null(), "{}", file.display()),
        }

        // Hover on every definition id returns its signature.
        for entry in &messages {
            let position = pos(entry.line - 1, 0);
            let hover = request(
                &mut server,
                4,
                "textDocument/hover",
                json!({"textDocument": {"uri": uri}, "position": position}),
            );
            let value = hover["result"]["contents"]["value"]
                .as_str()
                .unwrap_or_else(|| panic!("{}: no hover for {:?}", file.display(), entry.id));
            let id = entry.id.as_deref().unwrap();
            assert!(value.contains(&format!("`{id}`")), "{}: {value}", file.display());
            hovered_entries += 1;
        }
    }
    assert_eq!(parser_diagnostics, 448, "the corpus parser diagnostics");
    assert_eq!(formatted_files, 77, "the corpus files the formatter accepts");
    assert!(hovered_entries > 100);
}
