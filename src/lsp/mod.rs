//! The Language Server Protocol server for Fluent (FTL) and
//! MessageFormat 2 (MF2) resources (rhoella/rhoella-rs#443).
//!
//! `rhoella-lsp` speaks JSON-RPC 2.0 over stdin/stdout with
//! `Content-Length` framing — the transport every editor's LSP client
//! uses (VS Code and its forks, Neovim, Emacs, Helix, …), including on
//! Windows, where the client spawns the server with piped stdio.
//!
//! Supported requests:
//!
//! * `initialize` / `initialized` / `shutdown` / `exit`
//! * `textDocument/didOpen`, `didChange` (incremental and full),
//!   `didClose` → `textDocument/publishDiagnostics`
//! * `textDocument/hover` — the definition's signature (header line and
//!   attributes) and the `#` documentation comment directly above it;
//!   variables and functions get their own summary
//! * `textDocument/definition` — from `{ foo }`, `{ foo.attr }`,
//!   `{ -term }`, `{ -term.attr }` to the defining id (the attribute
//!   name for an attribute reference)
//! * `textDocument/references` — every reference to a message/term
//!   across the open documents and the workspace's `.ftl` files (a
//!   variable's references are the resource's own)
//! * `textDocument/prepareRename` / `textDocument/rename` — a message
//!   or term id with all its references, or a `$variable` within the
//!   resource
//! * `textDocument/documentSymbol` — the CST outline: messages and
//!   terms with their attributes; for MF2, the `.input`/`.local`
//!   declarations and the `.match` variants
//! * `textDocument/codeAction` — quick fixes: the missing `-` term
//!   sigil (a `{ name }` that only a term `-name` defines, and the
//!   reverse), and commenting out a junk line
//! * `textDocument/formatting` — the whole document through
//!   [`crate::fmt::format_source`]
//! * `textDocument/completion` — messages, terms, `$variables` (from the
//!   open documents), the built-in functions, the attributes after
//!   `id.`, and the built-in functions' named options at a call argument
//! * `textDocument/signatureHelp` — the active parameter (and named
//!   option) of a built-in function call
//! * `textDocument/semanticTokens/full` — the fixed legend's tokens for
//!   ids, terms, attributes, variables, functions, comments, strings,
//!   numbers and variant keys (FTL and MF2)
//! * `workspace/symbol` — messages and terms across the open documents
//!   and the workspace's `.ftl` files
//!
//! Diagnostics come from [`crate::cst::diagnostics`] (ranges narrowed to
//! the id or attribute name a message-block error names), plus
//! duplicate-id warnings; the cross-reference checks of `rhoella
//! validate` (undefined message/term/attribute references) are opt-in
//! through `initializationOptions: { "checkReferences": true }`, since
//! a single resource opened without a workspace root cannot see the
//! definitions in its sibling files. MF2 documents are checked with
//! [`crate::mf2::parse`] (the error covers the document — MF2 errors
//! carry no offsets); they get the outline, `$variable` rename,
//! semantic tokens and `$variable` completion, and no formatting (MF2
//! has no canonical formatter).
//!
//! The workspace scope for definition/references/rename is the open
//! documents plus every `.ftl` file under the workspace root (skipping
//! dot-directories, `node_modules` and `target`; at most 2000 files of
//! at most 1 MiB each). Nothing here touches the network, and the
//! module uses only std and serde_json.

mod analysis;

use std::collections::{BTreeMap, HashSet};
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use analysis::{
    attribute_hover, builtin_signatures, call_site_at, completion_context, doc_comment, entry_hover,
    function_hover, function_sig, reference_diagnostics, semantic_tokens, signature_label,
    variable_hover, CompletionKind, Definitions, FluentDoc, LineIndex, Mf2Doc, Mf2RefKind, RefKind,
    SemToken, Span, Symbol, SEMANTIC_TOKEN_TYPES,
};

/// A JSON-RPC error response's payload.
#[derive(Debug, Clone)]
struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn method_not_found(method: &str) -> RpcError {
        RpcError {
            code: -32601,
            message: format!("method not found: {method}"),
        }
    }

    fn invalid_params(message: impl Into<String>) -> RpcError {
        RpcError {
            code: -32602,
            message: message.into(),
        }
    }

    fn invalid_request(message: impl Into<String>) -> RpcError {
        RpcError {
            code: -32600,
            message: message.into(),
        }
    }

    fn server_not_initialized() -> RpcError {
        RpcError {
            code: -32002,
            message: "server not initialized".to_string(),
        }
    }

    fn request_failed(message: impl Into<String>) -> RpcError {
        RpcError {
            code: -32803,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Language {
    Fluent,
    Mf2,
}

impl Language {
    fn from(language_id: &str, uri: &str) -> Language {
        let id = language_id.to_ascii_lowercase();
        if matches!(id.as_str(), "mf2" | "messageformat2" | "message-format-2") {
            return Language::Mf2;
        }
        if matches!(id.as_str(), "fluent" | "ftl") {
            return Language::Fluent;
        }
        if uri.ends_with(".mf2") {
            return Language::Mf2;
        }
        Language::Fluent
    }
}

struct Document {
    text: String,
    version: i64,
    language: Language,
    fluent: Option<FluentDoc>,
    mf2: Option<Mf2Doc>,
}

impl Document {
    fn new(text: String, version: i64, language: Language) -> Document {
        let fluent = if language == Language::Fluent {
            Some(FluentDoc::new(&text))
        } else {
            None
        };
        let mf2 = if language == Language::Mf2 {
            Some(Mf2Doc::new(&text))
        } else {
            None
        };
        Document {
            text,
            version,
            language,
            fluent,
            mf2,
        }
    }

    fn set_text(&mut self, text: String) {
        if self.language == Language::Fluent {
            self.fluent = Some(FluentDoc::new(&text));
        }
        if self.language == Language::Mf2 {
            self.mf2 = Some(Mf2Doc::new(&text));
        }
        self.text = text;
    }
}

/// One document in the reference scope: the URI and its parsed form.
struct ScopeDoc {
    uri: String,
    doc: FluentDoc,
}

/// The language server state. `handle` takes one decoded JSON-RPC
/// message and returns the messages to send back (responses and
/// `textDocument/publishDiagnostics` notifications), so the protocol
/// can be driven in-process by tests as well as over stdio.
pub struct Server {
    docs: BTreeMap<String, Document>,
    root: Option<PathBuf>,
    initialized: bool,
    shutdown: bool,
    exit_code: Option<i32>,
    check_references: bool,
}

impl Default for Server {
    fn default() -> Self {
        Server::new()
    }
}

/// The most workspace `.ftl` files a reference query reads.
const MAX_WORKSPACE_FILES: usize = 2000;
/// Larger `.ftl` files are skipped by the workspace scan.
const MAX_WORKSPACE_FILE_BYTES: u64 = 1024 * 1024;

impl Server {
    pub fn new() -> Server {
        Server {
            docs: BTreeMap::new(),
            root: None,
            initialized: false,
            shutdown: false,
            exit_code: None,
            check_references: false,
        }
    }

    /// The process exit code once the `exit` notification has arrived
    /// (0 after `shutdown`, 1 without it — LSP's lifecycle contract).
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }

    /// Handle one decoded JSON-RPC message; returns the messages to
    /// emit, in order.
    pub fn handle(&mut self, message: &Value) -> Vec<Value> {
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match (method, id) {
            (Some(method), Some(id)) => {
                let response = match self.request(method, &params) {
                    Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    Err(error) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {"code": error.code, "message": error.message},
                    }),
                };
                vec![response]
            }
            (Some(method), None) => self.notification(method, &params),
            _ => Vec::new(),
        }
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, RpcError> {
        if self.shutdown {
            return Err(RpcError::invalid_request("the server is shutting down"));
        }
        if !self.initialized && method != "initialize" {
            return Err(RpcError::server_not_initialized());
        }
        match method {
            "initialize" => self.initialize(params),
            "shutdown" => {
                self.shutdown = true;
                Ok(Value::Null)
            }
            "textDocument/hover" => self.hover(params),
            "textDocument/definition" => self.definition(params),
            "textDocument/references" => self.references(params),
            "textDocument/prepareRename" => self.prepare_rename(params),
            "textDocument/rename" => self.rename(params),
            "textDocument/documentSymbol" => self.document_symbols(params),
            "textDocument/codeAction" => self.code_actions(params),
            "textDocument/formatting" => self.formatting(params),
            "textDocument/completion" => self.completion(params),
            "textDocument/signatureHelp" => self.signature_help(params),
            "textDocument/semanticTokens/full" => self.semantic_tokens(params),
            "workspace/symbol" => self.workspace_symbols(params),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn notification(&mut self, method: &str, params: &Value) -> Vec<Value> {
        if method == "exit" {
            self.exit_code = Some(if self.shutdown { 0 } else { 1 });
            return Vec::new();
        }
        if !self.initialized || self.shutdown {
            return Vec::new();
        }
        match method {
            "initialized" => Vec::new(),
            "textDocument/didOpen" => self.did_open(params),
            "textDocument/didChange" => self.did_change(params),
            "textDocument/didClose" => self.did_close(params),
            // didSave, $/cancelRequest, $/setTrace, workspace/* and
            // anything else: acknowledged by the absence of a response.
            _ => Vec::new(),
        }
    }

    // --- lifecycle -------------------------------------------------------

    fn initialize(&mut self, params: &Value) -> Result<Value, RpcError> {
        if self.initialized {
            return Err(RpcError::invalid_request("already initialized"));
        }
        self.initialized = true;
        let root_uri = params
            .get("workspaceFolders")
            .and_then(Value::as_array)
            .and_then(|folders| folders.first())
            .and_then(|folder| folder.get("uri"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                params
                    .get("rootUri")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
        self.root = root_uri
            .as_deref()
            .and_then(uri_to_path)
            .or_else(|| {
                params
                    .get("rootPath")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
            });
        if let Some(options) = params.get("initializationOptions") {
            if let Some(flag) = options.get("checkReferences").and_then(Value::as_bool) {
                self.check_references = flag;
            }
        }
        Ok(json!({
            "capabilities": {
                "positionEncoding": "utf-16",
                "textDocumentSync": {"openClose": true, "change": 2},
                "hoverProvider": true,
                "definitionProvider": true,
                "referencesProvider": true,
                "renameProvider": {"prepareProvider": true},
                "documentSymbolProvider": true,
                "codeActionProvider": {"codeActionKinds": ["quickfix"]},
                "documentFormattingProvider": true,
                "completionProvider": {
                    "triggerCharacters": [".", "$", "-", "(", ",", ":"],
                    "resolveProvider": false
                },
                "signatureHelpProvider": {"triggerCharacters": ["(", ",", ":"]},
                "semanticTokensProvider": {
                    "legend": {"tokenTypes": SEMANTIC_TOKEN_TYPES, "tokenModifiers": []},
                    "full": true
                },
                "workspaceSymbolProvider": true
            },
            "serverInfo": {"name": "rhoella-lsp", "version": env!("CARGO_PKG_VERSION")}
        }))
    }

    // --- document sync ---------------------------------------------------

    fn did_open(&mut self, params: &Value) -> Vec<Value> {
        let Some(item) = params.get("textDocument") else {
            return Vec::new();
        };
        let (Some(uri), Some(text)) = (
            item.get("uri").and_then(Value::as_str),
            item.get("text").and_then(Value::as_str),
        ) else {
            return Vec::new();
        };
        let version = item.get("version").and_then(Value::as_i64).unwrap_or(0);
        let language_id = item.get("languageId").and_then(Value::as_str).unwrap_or("");
        let language = Language::from(language_id, uri);
        self.docs
            .insert(uri.to_string(), Document::new(text.to_string(), version, language));
        self.publish(uri)
    }

    fn did_change(&mut self, params: &Value) -> Vec<Value> {
        let Some(item) = params.get("textDocument") else {
            return Vec::new();
        };
        let Some(uri) = item.get("uri").and_then(Value::as_str) else {
            return Vec::new();
        };
        let version = item.get("version").and_then(Value::as_i64);
        let changes = match params.get("contentChanges").and_then(Value::as_array) {
            Some(changes) => changes,
            None => return Vec::new(),
        };
        let Some(doc) = self.docs.get_mut(uri) else {
            return Vec::new();
        };
        if let Some(version) = version {
            doc.version = version;
        }
        let Some(text) = apply_changes(&doc.text, changes) else {
            return Vec::new();
        };
        doc.set_text(text);
        self.publish(uri)
    }

    fn did_close(&mut self, params: &Value) -> Vec<Value> {
        let Some(uri) = uri_of(params) else {
            return Vec::new();
        };
        self.docs.remove(uri);
        vec![json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {"uri": uri, "diagnostics": []}
        })]
    }

    fn publish(&self, uri: &str) -> Vec<Value> {
        let Some(doc) = self.docs.get(uri) else {
            return vec![json!({
                "jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": {"uri": uri, "diagnostics": []}
            })];
        };
        let diagnostics = self.diagnostics_for(uri, doc);
        vec![json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {"uri": uri, "version": doc.version, "diagnostics": diagnostics}
        })]
    }

    fn diagnostics_for(&self, uri: &str, doc: &Document) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::new();
        match doc.language {
            Language::Mf2 => {
                let chars: Vec<char> = doc.text.chars().collect();
                let index = LineIndex::new(&chars);
                let whole = range_json(&index, &chars, [0, chars.len()]);
                if let Err(error) = crate::mf2::parse(&doc.text) {
                    let (code, message) = match &error {
                        crate::FluentError::Parse(message) => ("mf2-syntax", message.clone()),
                        crate::FluentError::DataModel(message) => {
                            ("mf2-data-model", message.clone())
                        }
                        other => ("mf2", other.to_string()),
                    };
                    out.push(json!({
                        "range": whole,
                        "severity": 1,
                        "code": code,
                        "source": "rhoella",
                        "message": message,
                    }));
                }
            }
            Language::Fluent => {
                let Some(fluent) = &doc.fluent else {
                    return out;
                };
                let index = fluent.index();
                let mut diagnostics = analysis::diagnostics(fluent);
                diagnostics.extend(analysis::duplicate_id_diagnostics(fluent));
                if self.check_references {
                    let scope = self.scope(uri);
                    let mut defs = Definitions::default();
                    for item in &scope {
                        defs.add(&item.doc);
                    }
                    diagnostics.extend(reference_diagnostics(fluent, &defs));
                }
                for diagnostic in diagnostics {
                    out.push(json!({
                        "range": range_json(&index, &fluent.chars, diagnostic.span),
                        "severity": diagnostic.severity,
                        "code": diagnostic.code,
                        "source": "rhoella",
                        "message": diagnostic.message,
                    }));
                }
            }
        }
        out
    }

    // --- scope -----------------------------------------------------------

    /// The reference scope for a request on `current_uri`: the current
    /// document first, then the other open documents (by URI), then
    /// the workspace's `.ftl` files on disk (a file open in the editor
    /// shadows its disk copy).
    fn scope(&self, current_uri: &str) -> Vec<ScopeDoc> {
        let mut out: Vec<ScopeDoc> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        if let Some(doc) = self.docs.get(current_uri) {
            if let Some(fluent) = &doc.fluent {
                out.push(ScopeDoc {
                    uri: current_uri.to_string(),
                    doc: fluent.clone(),
                });
                seen.insert(current_uri.to_string());
            }
        }
        for (uri, doc) in &self.docs {
            if seen.contains(uri) {
                continue;
            }
            if let Some(fluent) = &doc.fluent {
                out.push(ScopeDoc {
                    uri: uri.clone(),
                    doc: fluent.clone(),
                });
                seen.insert(uri.clone());
            }
        }
        if let Some(root) = &self.root {
            for (uri, text) in scan_workspace(root, &seen) {
                out.push(ScopeDoc {
                    uri,
                    doc: FluentDoc::new(&text),
                });
            }
        }
        out
    }

    /// The open FTL document and cursor offset for a position request.
    fn fluent_at<'a>(
        &'a self,
        params: &Value,
    ) -> Result<Option<(&'a Document, &'a FluentDoc, LineIndex, usize)>, RpcError> {
        let Some(uri) = uri_of(params) else {
            return Ok(None);
        };
        let Some((line, character)) = position_of(params) else {
            return Err(RpcError::invalid_params("the request needs a position"));
        };
        let Some(doc) = self.docs.get(uri) else {
            return Ok(None);
        };
        let Some(fluent) = &doc.fluent else {
            return Ok(None);
        };
        let index = fluent.index();
        let offset = index.offset(&fluent.chars, line, character);
        Ok(Some((doc, fluent, index, offset)))
    }

    // --- hover -----------------------------------------------------------

    fn hover(&mut self, params: &Value) -> Result<Value, RpcError> {
        let Some(uri) = uri_of(params).map(str::to_string) else {
            return Ok(Value::Null);
        };
        let Some((_, fluent, index, offset)) = self.fluent_at(params)? else {
            return Ok(Value::Null);
        };
        let Some(symbol) = fluent.symbol_at(offset) else {
            return Ok(Value::Null);
        };
        match symbol {
            Symbol::Definition { entry } => {
                let span = fluent.entries[entry]
                    .id_span
                    .map(span_of_u32)
                    .unwrap_or([0, 0]);
                Ok(hover_value(
                    &fluent.chars,
                    &index,
                    span,
                    entry_hover(fluent, entry),
                ))
            }
            Symbol::AttributeDefinition { entry, attribute } => {
                let span = span_of_u32(
                    fluent.entries[entry].attributes.as_ref().expect("attribute")[attribute]
                        .name_span,
                );
                Ok(hover_value(
                    &fluent.chars,
                    &index,
                    span,
                    attribute_hover(fluent, entry, attribute),
                ))
            }
            Symbol::Reference(i) => {
                let reference = fluent.refs[i].clone();
                match reference.kind {
                    RefKind::Message | RefKind::Term => {
                        let scope = self.scope(&uri);
                        let Some((target, entry)) = find_definition(&scope, &reference.name)
                        else {
                            return Ok(Value::Null);
                        };
                        let markdown = entry_hover(&target.doc, entry);
                        Ok(hover_value(&fluent.chars, &index, reference.span, markdown))
                    }
                    RefKind::Attribute => {
                        let Some(base) = reference.base.clone() else {
                            return Ok(Value::Null);
                        };
                        let scope = self.scope(&uri);
                        let Some((target, entry)) = find_definition(&scope, &base) else {
                            return Ok(Value::Null);
                        };
                        let Some(attribute) = target.doc.find_attribute(entry, &reference.name)
                        else {
                            return Ok(Value::Null);
                        };
                        let markdown = attribute_hover(&target.doc, entry, attribute);
                        Ok(hover_value(&fluent.chars, &index, reference.span, markdown))
                    }
                    RefKind::Variable => Ok(hover_value(
                        &fluent.chars,
                        &index,
                        reference.span,
                        variable_hover(&reference.name),
                    )),
                    RefKind::Function => Ok(hover_value(
                        &fluent.chars,
                        &index,
                        reference.span,
                        function_hover(&reference.name),
                    )),
                }
            }
        }
    }

    // --- definition ------------------------------------------------------

    fn definition(&mut self, params: &Value) -> Result<Value, RpcError> {
        let Some(uri) = uri_of(params).map(str::to_string) else {
            return Ok(Value::Null);
        };
        let Some((_, fluent, _, offset)) = self.fluent_at(params)? else {
            return Ok(Value::Null);
        };
        let Some(symbol) = fluent.symbol_at(offset) else {
            return Ok(Value::Null);
        };
        let index = fluent.index();
        let target = match symbol {
            Symbol::Definition { entry } => match &fluent.entries[entry].id {
                Some(id) => Some(Target::Id {
                    kind: id_kind(id),
                    id: id.clone(),
                    attribute: None,
                }),
                None => None,
            },
            Symbol::AttributeDefinition { entry, attribute } => {
                let item = &fluent.entries[entry];
                // The definition of an attribute is itself.
                let attr = &item.attributes.as_ref().expect("attribute")[attribute];
                return Ok(json!([location(
                    &uri,
                    &index,
                    &fluent.chars,
                    span_of_u32(attr.name_span)
                )]));
            }
            Symbol::Reference(i) => match reference_target(&fluent.refs[i]) {
                Some(target) => Some(target),
                None => None,
            },
        };
        let Some(target) = target else {
            return Ok(Value::Null);
        };
        let scope = self.scope(&uri);
        let locations = target_locations(&scope, &target, true, false);
        if locations.is_empty() {
            Ok(Value::Null)
        } else {
            Ok(Value::Array(locations))
        }
    }

    // --- references ------------------------------------------------------

    fn references(&mut self, params: &Value) -> Result<Value, RpcError> {
        let Some(uri) = uri_of(params).map(str::to_string) else {
            return Ok(json!([]));
        };
        let include_declaration = params
            .get("context")
            .and_then(|context| context.get("includeDeclaration"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let Some((_, fluent, index, offset)) = self.fluent_at(params)? else {
            return Ok(json!([]));
        };
        let Some(symbol) = fluent.symbol_at(offset) else {
            return Ok(json!([]));
        };
        let target = match symbol {
            Symbol::Definition { entry } => match &fluent.entries[entry].id {
                Some(id) => Some(Target::Id {
                    kind: id_kind(id),
                    id: id.clone(),
                    attribute: None,
                }),
                None => None,
            },
            Symbol::AttributeDefinition { entry, attribute } => {
                let item = &fluent.entries[entry];
                item.id.as_ref().map(|id| Target::Id {
                    kind: id_kind(id),
                    id: id.clone(),
                    attribute: Some(item.attributes.as_ref().expect("attribute")[attribute].name.clone()),
                })
            }
            Symbol::Reference(i) => reference_target(&fluent.refs[i]),
        };
        let Some(target) = target else {
            return Ok(json!([]));
        };
        match &target {
            Target::Variable(name) => {
                // Variables are supplied by the host per message: the
                // resource's own uses are the whole story.
                let locations: Vec<Value> = fluent
                    .refs
                    .iter()
                    .filter(|r| r.kind == RefKind::Variable && &r.name == name)
                    .map(|r| location(&uri, &index, &fluent.chars, r.span))
                    .collect();
                Ok(Value::Array(locations))
            }
            Target::Id { .. } => {
                let scope = self.scope(&uri);
                Ok(Value::Array(target_locations(
                    &scope,
                    &target,
                    include_declaration,
                    true,
                )))
            }
        }
    }

    // --- rename ----------------------------------------------------------

    fn prepare_rename(&mut self, params: &Value) -> Result<Value, RpcError> {
        if let Some(uri) = uri_of(params) {
            if let Some(doc) = self.docs.get(uri) {
                if doc.language == Language::Mf2 {
                    let Some(mf2) = &doc.mf2 else {
                        return Ok(Value::Null);
                    };
                    let Some((line, character)) = position_of(params) else {
                        return Err(RpcError::invalid_params("the request needs a position"));
                    };
                    let index = LineIndex::new(&mf2.chars);
                    let offset = index.offset(&mf2.chars, line, character);
                    let Some(i) = mf2.variable_at(offset) else {
                        return Ok(Value::Null);
                    };
                    let reference = &mf2.refs[i];
                    return Ok(json!({
                        "range": range_json(&index, &mf2.chars, reference.span),
                        "placeholder": reference.name,
                    }));
                }
            }
        }
        let Some((_, fluent, index, offset)) = self.fluent_at(params)? else {
            return Ok(Value::Null);
        };
        let Some(symbol) = fluent.symbol_at(offset) else {
            return Ok(Value::Null);
        };
        let (span, placeholder) = match symbol {
            Symbol::Definition { entry } => {
                let item = &fluent.entries[entry];
                match (item.id_span, &item.id) {
                    (Some(span), Some(id)) => (span_of_u32(span), id.clone()),
                    _ => return Ok(Value::Null),
                }
            }
            Symbol::Reference(i) => {
                let reference = &fluent.refs[i];
                match reference.kind {
                    RefKind::Message | RefKind::Term | RefKind::Variable => {
                        (reference.span, reference.name.clone())
                    }
                    RefKind::Attribute | RefKind::Function => return Ok(Value::Null),
                }
            }
            Symbol::AttributeDefinition { .. } => return Ok(Value::Null),
        };
        Ok(json!({
            "range": range_json(&index, &fluent.chars, span),
            "placeholder": placeholder,
        }))
    }

    fn rename(&mut self, params: &Value) -> Result<Value, RpcError> {
        let Some(uri) = uri_of(params).map(str::to_string) else {
            return Ok(Value::Null);
        };
        let new_name = params
            .get("newName")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("rename needs a newName"))?
            .to_string();
        if let Some(doc) = self.docs.get(&uri) {
            if doc.language == Language::Mf2 {
                let Some(mf2) = &doc.mf2 else {
                    return Ok(Value::Null);
                };
                let Some((line, character)) = position_of(params) else {
                    return Err(RpcError::invalid_params("the request needs a position"));
                };
                let index = LineIndex::new(&mf2.chars);
                let offset = index.offset(&mf2.chars, line, character);
                let Some(i) = mf2.variable_at(offset) else {
                    return Ok(Value::Null);
                };
                let old = mf2.refs[i].name.clone();
                let bare = new_name.strip_prefix('$').unwrap_or(&new_name);
                if !is_identifier(bare) {
                    return Err(RpcError::request_failed(format!(
                        "invalid variable name {new_name:?}: expected [A-Za-z][A-Za-z0-9_-]*"
                    )));
                }
                if bare == old {
                    return Ok(Value::Null);
                }
                let edits: Vec<Value> = mf2
                    .refs
                    .iter()
                    .filter(|r| r.kind == Mf2RefKind::Variable && r.name == old)
                    .map(|r| {
                        json!({
                            "range": range_json(&index, &mf2.chars, r.span),
                            "newText": bare,
                        })
                    })
                    .collect();
                if edits.is_empty() {
                    return Ok(Value::Null);
                }
                let mut changes = Map::new();
                changes.insert(uri.clone(), Value::Array(edits));
                return Ok(json!({"changes": Value::Object(changes)}));
            }
        }
        let Some((_, fluent, _, offset)) = self.fluent_at(params)? else {
            return Ok(Value::Null);
        };
        let Some(symbol) = fluent.symbol_at(offset) else {
            return Ok(Value::Null);
        };
        let target = match symbol {
            Symbol::Definition { entry } => match &fluent.entries[entry].id {
                Some(id) => Some(Target::Id {
                    kind: id_kind(id),
                    id: id.clone(),
                    attribute: None,
                }),
                None => None,
            },
            Symbol::Reference(i) => match &fluent.refs[i].kind {
                RefKind::Message | RefKind::Term => reference_target(&fluent.refs[i]),
                RefKind::Variable => Some(Target::Variable(fluent.refs[i].name.clone())),
                RefKind::Attribute | RefKind::Function => None,
            },
            Symbol::AttributeDefinition { .. } => None,
        };
        let Some(target) = target else {
            return Ok(Value::Null);
        };
        // The replacement id (validated).
        let new_id = match &target {
            Target::Id {
                kind: RefKind::Term,
                ..
            } => {
                let bare = new_name.strip_prefix('-').unwrap_or(&new_name);
                if !is_identifier(bare) {
                    return Err(RpcError::request_failed(format!(
                        "invalid term id {new_name:?}: a term id is `-` followed by [A-Za-z][A-Za-z0-9_-]*"
                    )));
                }
                format!("-{bare}")
            }
            Target::Id { .. } => {
                if let Some(bare) = new_name.strip_prefix('-') {
                    return Err(RpcError::request_failed(format!(
                        "invalid message id {new_name:?}: a message id cannot start with `-` (did you mean {bare:?}?)"
                    )));
                }
                if !is_identifier(&new_name) {
                    return Err(RpcError::request_failed(format!(
                        "invalid message id {new_name:?}: expected [A-Za-z][A-Za-z0-9_-]*"
                    )));
                }
                new_name.clone()
            }
            Target::Variable(_) => {
                let bare = new_name.strip_prefix('$').unwrap_or(&new_name);
                if !is_identifier(bare) {
                    return Err(RpcError::request_failed(format!(
                        "invalid variable name {new_name:?}: expected [A-Za-z][A-Za-z0-9_-]*"
                    )));
                }
                bare.to_string()
            }
        };
        let unchanged = match &target {
            Target::Id { id, .. } => *id == new_id,
            Target::Variable(name) => *name == new_id,
        };
        if unchanged {
            return Ok(Value::Null);
        }
        let mut changes: Map<String, Value> = Map::new();
        match &target {
            Target::Variable(name) => {
                let index = fluent.index();
                let edits: Vec<Value> = fluent
                    .refs
                    .iter()
                    .filter(|r| r.kind == RefKind::Variable && &r.name == name)
                    .map(|r| {
                        json!({
                            "range": range_json(&index, &fluent.chars, r.span),
                            "newText": new_id,
                        })
                    })
                    .collect();
                if edits.is_empty() {
                    return Ok(Value::Null);
                }
                changes.insert(uri.clone(), Value::Array(edits));
            }
            Target::Id { .. } => {
                let scope = self.scope(&uri);
                // A rename may not shadow another definition.
                for item in &scope {
                    for entry in &item.doc.entries {
                        if entry.kind == "message" && entry.id.as_deref() == Some(new_id.as_str())
                        {
                            return Err(RpcError::request_failed(format!(
                                "{new_id:?} is already defined in {}",
                                item.uri
                            )));
                        }
                    }
                }
                for item in &scope {
                    let index = item.doc.index();
                    let mut spans: Vec<Span> = Vec::new();
                    for entry in &item.doc.entries {
                        if entry.kind == "message" && entry.id.as_deref() == Some(target_id(&target)) {
                            if let Some(span) = entry.id_span {
                                spans.push(span_of_u32(span));
                            }
                        }
                    }
                    for reference in &item.doc.refs {
                        if reference_matches(reference, &target) {
                            spans.push(reference.span);
                        }
                    }
                    if spans.is_empty() {
                        continue;
                    }
                    spans.sort();
                    spans.dedup();
                    let edits: Vec<Value> = spans
                        .iter()
                        .map(|span| {
                            json!({
                                "range": range_json(&index, &item.doc.chars, *span),
                                "newText": new_id,
                            })
                        })
                        .collect();
                    changes.insert(item.uri.clone(), Value::Array(edits));
                }
            }
        }
        if changes.is_empty() {
            Ok(Value::Null)
        } else {
            Ok(json!({ "changes": Value::Object(changes) }))
        }
    }

    // --- outline ---------------------------------------------------------

    fn document_symbols(&mut self, params: &Value) -> Result<Value, RpcError> {
        let Some(uri) = uri_of(params) else {
            return Ok(json!([]));
        };
        let Some(doc) = self.docs.get(uri) else {
            return Ok(json!([]));
        };
        if doc.language == Language::Mf2 {
            let Some(mf2) = &doc.mf2 else {
                return Ok(json!([]));
            };
            return Ok(mf2_document_symbols(mf2));
        }
        let Some(fluent) = &doc.fluent else {
            return Ok(json!([]));
        };
        let index = fluent.index();
        let mut symbols = Vec::new();
        for entry in &fluent.entries {
            if entry.kind != "message" {
                continue;
            }
            let (Some(id), Some(id_span)) = (&entry.id, entry.id_span) else {
                continue;
            };
            let is_term = id.starts_with('-');
            let mut children = Vec::new();
            if let Some(attributes) = &entry.attributes {
                for attr in attributes {
                    children.push(json!({
                        "name": attr.name,
                        "kind": 8, // Field
                        "range": range_json(&index, &fluent.chars, span_of_u32(attr.span)),
                        "selectionRange": range_json(&index, &fluent.chars, span_of_u32(attr.name_span)),
                    }));
                }
            }
            let mut symbol = json!({
                "name": id,
                // Constant for a term, Function for a message.
                "kind": if is_term { 14 } else { 12 },
                "range": range_json(&index, &fluent.chars, span_of_u32(entry.span)),
                "selectionRange": range_json(&index, &fluent.chars, span_of_u32(id_span)),
            });
            if is_term {
                symbol["detail"] = json!("term");
            }
            if !children.is_empty() {
                symbol["children"] = Value::Array(children);
            }
            symbols.push(symbol);
        }
        Ok(Value::Array(symbols))
    }

    // --- code actions ----------------------------------------------------

    fn code_actions(&mut self, params: &Value) -> Result<Value, RpcError> {
        let Some(uri) = uri_of(params).map(str::to_string) else {
            return Ok(json!([]));
        };
        if let Some(only) = params
            .get("context")
            .and_then(|context| context.get("only"))
            .and_then(Value::as_array)
        {
            let wants_quickfix = only.is_empty()
                || only
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|kind| kind.is_empty() || kind == "quickfix");
            if !wants_quickfix {
                return Ok(json!([]));
            }
        }
        let Some(range) = params.get("range") else {
            return Ok(json!([]));
        };
        // `codeAction` carries a range (not a position): look the
        // document up by URI only.
        let Some(doc) = self.docs.get(&uri) else {
            return Ok(json!([]));
        };
        let Some(fluent) = &doc.fluent else {
            return Ok(json!([]));
        };
        let index = fluent.index();
        let Some((a, b)) = range_offsets(&fluent.chars, &index, range) else {
            return Ok(json!([]));
        };
        let (lo, hi) = (a.min(b), a.max(b));
        let context = params.get("context").cloned().unwrap_or(Value::Null);
        let scope = self.scope(&uri);
        let mut defs = Definitions::default();
        for item in &scope {
            defs.add(&item.doc);
        }
        let mut actions: Vec<Value> = Vec::new();
        // The `-` sigil quick fixes: a reference that names no message
        // but whose `-name` term is defined (and the reverse).
        for reference in &fluent.refs {
            if !overlaps(reference.span, lo, hi) {
                continue;
            }
            let suggestion: Option<(String, String)> = match reference.kind {
                RefKind::Message => {
                    let term = format!("-{}", reference.name);
                    if !defs.messages.contains(&reference.name) && defs.terms.contains(&term) {
                        Some((
                            format!("Insert the term sigil: reference the term `{term}`"),
                            term,
                        ))
                    } else {
                        None
                    }
                }
                RefKind::Term => {
                    let bare = reference.name.strip_prefix('-').unwrap_or(&reference.name);
                    if !defs.terms.contains(&reference.name) && defs.messages.contains(bare) {
                        Some((
                            format!("Remove the term sigil: reference the message `{bare}`"),
                            bare.to_string(),
                        ))
                    } else {
                        None
                    }
                }
                RefKind::Attribute | RefKind::Variable | RefKind::Function => None,
            };
            if let Some((title, replacement)) = suggestion {
                let edit_range = range_json(&index, &fluent.chars, reference.span);
                let diagnostic = matching_diagnostic(&context, &edit_range);
                let mut action = json!({
                    "title": title,
                    "kind": "quickfix",
                    "isPreferred": true,
                    "edit": {"changes": edit_changes(&uri, edit_range, replacement)},
                });
                if let Some(diagnostic) = diagnostic {
                    action["diagnostics"] = json!([diagnostic]);
                }
                actions.push(action);
            }
        }
        // Junk lines: comment them out.
        for entry in &fluent.entries {
            if entry.kind != "junk" {
                continue;
            }
            let span = span_of_u32(entry.span);
            if !overlaps(span, lo, hi) {
                continue;
            }
            let edit_range = range_json(&index, &fluent.chars, [span[0], span[0]]);
            let diagnostic_range =
                range_json(&index, &fluent.chars, analysis::trim_line_break(&fluent.chars, span));
            let diagnostic = matching_diagnostic(&context, &diagnostic_range);
            let mut action = json!({
                "title": format!("Comment out the junk line (line {})", entry.line),
                "kind": "quickfix",
                "edit": {"changes": edit_changes(&uri, edit_range, "# ".to_string())},
            });
            if let Some(diagnostic) = diagnostic {
                action["diagnostics"] = json!([diagnostic]);
            }
            actions.push(action);
        }
        Ok(Value::Array(actions))
    }

    // --- formatting ------------------------------------------------------

    fn formatting(&mut self, params: &Value) -> Result<Value, RpcError> {
        let Some(uri) = uri_of(params) else {
            return Ok(Value::Null);
        };
        let Some(doc) = self.docs.get(uri) else {
            return Ok(Value::Null);
        };
        if doc.language != Language::Fluent {
            return Ok(Value::Null);
        }
        match crate::fmt::format_source(&doc.text) {
            Ok(formatted) => {
                if formatted == doc.text {
                    return Ok(json!([]));
                }
                let chars: Vec<char> = doc.text.chars().collect();
                let index = LineIndex::new(&chars);
                let range = range_json(&index, &chars, [0, chars.len()]);
                Ok(json!([{"range": range, "newText": formatted}]))
            }
            // A resource with parse errors is not formatted.
            Err(_) => Ok(Value::Null),
        }
    }
    // --- completion ------------------------------------------------------

    fn completion(&mut self, params: &Value) -> Result<Value, RpcError> {
        let empty = json!({"isIncomplete": false, "items": []});
        let Some(uri) = uri_of(params).map(str::to_string) else {
            return Ok(empty);
        };
        let Some((line, character)) = position_of(params) else {
            return Err(RpcError::invalid_params("the request needs a position"));
        };
        let Some(doc) = self.docs.get(&uri) else {
            return Ok(empty);
        };
        let items = match doc.language {
            Language::Mf2 => {
                let Some(mf2) = &doc.mf2 else {
                    return Ok(empty);
                };
                let index = LineIndex::new(&mf2.chars);
                let offset = index.offset(&mf2.chars, line, character);
                mf2_completion_items(mf2, &index, offset)
            }
            Language::Fluent => {
                let Some(fluent) = &doc.fluent else {
                    return Ok(empty);
                };
                let index = fluent.index();
                let offset = index.offset(&fluent.chars, line, character);
                self.fluent_completion_items(&uri, fluent, &index, offset)
            }
        };
        Ok(json!({"isIncomplete": false, "items": items}))
    }

    fn fluent_completion_items(
        &self,
        uri: &str,
        fluent: &FluentDoc,
        index: &LineIndex,
        offset: usize,
    ) -> Vec<Value> {
        let Some(context) = completion_context(&fluent.chars, offset) else {
            return Vec::new();
        };
        let start = context.start;
        let edit = |new_text: &str| -> Value {
            json!({
                "range": range_json(index, &fluent.chars, [start, offset]),
                "newText": new_text,
            })
        };
        match context.kind {
            CompletionKind::Attribute { base, .. } => {
                let scope = self.scope(uri);
                let Some((target, entry)) = find_definition(&scope, &base) else {
                    return Vec::new();
                };
                let Some(attributes) = &target.doc.entries[entry].attributes else {
                    return Vec::new();
                };
                attributes
                    .iter()
                    .map(|attr| {
                        json!({
                            "label": attr.name,
                            "kind": 5, // Field
                            "detail": "attribute",
                            "textEdit": edit(&attr.name),
                            "filterText": attr.name,
                        })
                    })
                    .collect()
            }
            CompletionKind::Variable { .. } => {
                variable_completion_items(self, Some(uri), fluent, &edit)
            }
            CompletionKind::Term { .. } => {
                let scope = self.scope(uri);
                let mut defs = Definitions::default();
                for item in &scope {
                    defs.add(&item.doc);
                }
                let mut terms: Vec<&String> = defs.terms.iter().collect();
                terms.sort();
                terms
                    .into_iter()
                    .map(|term| {
                        json!({
                            "label": term,
                            "kind": 21, // Constant
                            "detail": "term",
                            "textEdit": edit(term),
                            "filterText": term,
                        })
                    })
                    .collect()
            }
            CompletionKind::FunctionOption { function, .. } => {
                let Some(sig) = function_sig(&function) else {
                    return Vec::new();
                };
                sig.options
                    .iter()
                    .map(|(name, documentation)| {
                        let new_text = format!("{name}: ");
                        json!({
                            "label": *name,
                            "kind": 10, // Property
                            "detail": "option",
                            "documentation": {"kind": "markdown", "value": documentation},
                            "textEdit": edit(&new_text),
                            "filterText": name,
                        })
                    })
                    .collect()
            }
            CompletionKind::Reference { .. } => {
                let scope = self.scope(uri);
                let mut items: Vec<Value> = Vec::new();
                let mut seen: HashSet<String> = HashSet::new();
                for item in &scope {
                    for (i, entry) in item.doc.entries.iter().enumerate() {
                        if entry.kind != "message" {
                            continue;
                        }
                        let Some(id) = &entry.id else { continue };
                        if !seen.insert(id.clone()) {
                            continue;
                        }
                        let is_term = id.starts_with('-');
                        let mut completion = json!({
                            "label": id,
                            "kind": if is_term { 21 } else { 12 }, // Constant / Function
                            "detail": if is_term { "term" } else { "message" },
                            "textEdit": edit(id),
                            "filterText": id,
                        });
                        let docs = doc_comment(&item.doc.entries, i).join("\n");
                        if !docs.is_empty() {
                            completion["documentation"] =
                                json!({"kind": "markdown", "value": docs});
                        }
                        items.push(completion);
                    }
                }
                for sig in builtin_signatures() {
                    items.push(json!({
                        "label": sig.name,
                        "kind": 3, // Function
                        "detail": "built-in function",
                        "documentation": {"kind": "markdown", "value": sig.summary},
                        "textEdit": edit(sig.name),
                        "filterText": sig.name,
                    }));
                }
                items.extend(variable_completion_items(self, Some(uri), fluent, &edit));
                items
            }
        }
    }

    // --- signature help --------------------------------------------------

    fn signature_help(&mut self, params: &Value) -> Result<Value, RpcError> {
        let Some(uri) = uri_of(params).map(str::to_string) else {
            return Ok(Value::Null);
        };
        let Some((line, character)) = position_of(params) else {
            return Err(RpcError::invalid_params("the request needs a position"));
        };
        let Some(doc) = self.docs.get(&uri) else {
            return Ok(Value::Null);
        };
        let Some(fluent) = &doc.fluent else {
            return Ok(Value::Null);
        };
        let index = fluent.index();
        let offset = index.offset(&fluent.chars, line, character);
        let Some(site) = call_site_at(&fluent.chars, offset) else {
            return Ok(Value::Null);
        };
        let Some(sig) = function_sig(&site.function) else {
            return Ok(Value::Null);
        };
        let label = signature_label(sig);
        let mut parameters = vec![json!({
            "label": "value",
            "documentation": "The value argument: a number (NUMBER, SPELLOUT, ORDINAL), an ISO-8601 date or date-time string (DATETIME) or a comma-separated list (LIST).",
        })];
        for (name, documentation) in sig.options {
            parameters.push(json!({
                "label": format!("{name}:"),
                "documentation": documentation,
            }));
        }
        let active = match &site.active_option {
            Some(option) => sig
                .options
                .iter()
                .position(|(name, _)| name == option)
                .map(|i| i + 1)
                .unwrap_or(0),
            None => site.active_parameter.min(parameters.len() - 1),
        };
        Ok(json!({
            "signatures": [{
                "label": label,
                "documentation": {"kind": "markdown", "value": sig.summary},
                "parameters": parameters,
            }],
            "activeSignature": 0,
            "activeParameter": active,
        }))
    }

    // --- semantic tokens -------------------------------------------------

    fn semantic_tokens(&mut self, params: &Value) -> Result<Value, RpcError> {
        let empty = json!({"data": []});
        let Some(uri) = uri_of(params) else {
            return Ok(empty);
        };
        let Some(doc) = self.docs.get(uri) else {
            return Ok(empty);
        };
        let (chars, tokens): (&[char], Vec<SemToken>) = match doc.language {
            Language::Fluent => match &doc.fluent {
                Some(fluent) => (&fluent.chars, semantic_tokens(fluent)),
                None => return Ok(empty),
            },
            Language::Mf2 => match &doc.mf2 {
                Some(mf2) => (&mf2.chars, mf2.semantic_tokens()),
                None => return Ok(empty),
            },
        };
        let index = LineIndex::new(chars);
        let mut data: Vec<u32> = Vec::new();
        let mut prev_line = 0u32;
        let mut prev_start = 0u32;
        for token in tokens {
            let (line, start) = index.position(chars, token.span[0]);
            let (end_line, end_column) = index.position(chars, token.span[1]);
            if end_line != line || end_column <= start {
                continue;
            }
            let delta_line = line - prev_line;
            let delta_start = if delta_line == 0 { start - prev_start } else { start };
            data.extend_from_slice(&[
                delta_line,
                delta_start,
                end_column - start,
                token.kind.index(),
                0,
            ]);
            prev_line = line;
            prev_start = start;
        }
        Ok(json!({"data": data}))
    }

    // --- workspace symbols ------------------------------------------------

    fn workspace_symbols(&mut self, params: &Value) -> Result<Value, RpcError> {
        let query = params
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let mut symbols: Vec<Value> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for (uri, doc) in &self.docs {
            if let Some(fluent) = &doc.fluent {
                seen.insert(uri.clone());
                collect_workspace_symbols(uri, fluent, &query, &mut symbols);
                if symbols.len() >= MAX_WORKSPACE_SYMBOLS {
                    return Ok(Value::Array(symbols));
                }
            }
        }
        if let Some(root) = &self.root {
            for (uri, text) in scan_workspace(root, &seen) {
                let doc = FluentDoc::new(&text);
                collect_workspace_symbols(&uri, &doc, &query, &mut symbols);
                if symbols.len() >= MAX_WORKSPACE_SYMBOLS {
                    break;
                }
            }
        }
        Ok(Value::Array(symbols))
    }
}

/// The most results `workspace/symbol` returns.
const MAX_WORKSPACE_SYMBOLS: usize = 1000;

/// Variable (`$name`) completion items: every variable used in the current
/// document and in the other open documents.
fn variable_completion_items(
    server: &Server,
    current_uri: Option<&str>,
    current: &FluentDoc,
    edit: &dyn Fn(&str) -> Value,
) -> Vec<Value> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut names: Vec<String> = Vec::new();
    fn push(doc: &FluentDoc, names: &mut Vec<String>, seen: &mut HashSet<String>) {
        for reference in &doc.refs {
            if reference.kind == RefKind::Variable && seen.insert(reference.name.clone()) {
                names.push(reference.name.clone());
            }
        }
    }
    push(current, &mut names, &mut seen);
    for (uri, doc) in &server.docs {
        if Some(uri.as_str()) == current_uri {
            continue;
        }
        if let Some(fluent) = &doc.fluent {
            push(fluent, &mut names, &mut seen);
        }
    }
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let label = format!("${name}");
            json!({
                "label": label,
                "kind": 6, // Variable
                "detail": "variable",
                "textEdit": edit(&label),
                "filterText": label,
            })
        })
        .collect()
}

/// Completion items inside an MF2 document: the resource's `$variables`
/// after a `$` sigil.
fn mf2_completion_items(mf2: &Mf2Doc, index: &LineIndex, offset: usize) -> Vec<Value> {
    let offset = offset.min(mf2.chars.len());
    let mut word_start = offset;
    while word_start > 0 && analysis::is_ident_char(mf2.chars[word_start - 1]) {
        word_start -= 1;
    }
    if word_start == 0 || mf2.chars[word_start - 1] != '$' {
        return Vec::new();
    }
    let start = word_start - 1;
    let mut seen: HashSet<String> = HashSet::new();
    let mut names: Vec<String> = Vec::new();
    for reference in &mf2.refs {
        if reference.kind == Mf2RefKind::Variable && seen.insert(reference.name.clone()) {
            names.push(reference.name.clone());
        }
    }
    names.sort();
    let range = range_json(index, &mf2.chars, [start, offset]);
    names
        .into_iter()
        .map(|name| {
            let label = format!("${name}");
            json!({
                "label": label,
                "kind": 6, // Variable
                "detail": "variable",
                "textEdit": {"range": range.clone(), "newText": label},
                "filterText": label,
            })
        })
        .collect()
}

/// Does the range `[a, b)` stay on one line?
fn same_line(chars: &[char], a: usize, b: usize) -> bool {
    let a = a.min(chars.len());
    let b = b.min(chars.len());
    a <= b && !chars[a..b].iter().any(|c| matches!(c, '\n' | '\r'))
}

/// The range of the line containing `offset`, without its line break.
fn line_range(index: &LineIndex, chars: &[char], offset: usize) -> Value {
    let offset = offset.min(chars.len());
    let mut start = offset;
    while start > 0 && !matches!(chars[start - 1], '\n' | '\r') {
        start -= 1;
    }
    let mut end = offset;
    while end < chars.len() && !matches!(chars[end], '\n' | '\r') {
        end += 1;
    }
    range_json(index, chars, [start, end])
}

/// The outline of an MF2 resource: one symbol per `.input` / `.local`
/// declaration (named by its `$variable`, kind Variable) and one `.match`
/// symbol (kind Key) with a child per variant key (kind EnumMember). A
/// resource with no declarations or select has an empty outline.
fn mf2_document_symbols(mf2: &Mf2Doc) -> Value {
    let chars = &mf2.chars;
    let index = LineIndex::new(chars);
    let mut symbols: Vec<Value> = Vec::new();
    for (i, reference) in mf2.refs.iter().enumerate() {
        if reference.kind != Mf2RefKind::Keyword {
            continue;
        }
        match reference.name.as_str() {
            "input" | "local" => {
                let variable = mf2.refs[i + 1..].iter().find(|r| {
                    r.kind == Mf2RefKind::Variable
                        && r.span[0] >= reference.span[1]
                        && same_line(chars, reference.span[1], r.span[0])
                });
                let Some(variable) = variable else { continue };
                let selection = [variable.span[0].saturating_sub(1), variable.span[1]];
                symbols.push(json!({
                    "name": format!("${}", variable.name),
                    "kind": 13, // Variable
                    "detail": reference.name,
                    "range": line_range(&index, chars, reference.span[0]),
                    "selectionRange": range_json(&index, chars, selection),
                }));
            }
            "match" => {
                let mut children: Vec<Value> = Vec::new();
                for candidate in &mf2.refs[i + 1..] {
                    if candidate.kind == Mf2RefKind::Keyword {
                        break;
                    }
                    if candidate.kind == Mf2RefKind::Variant {
                        children.push(json!({
                            "name": candidate.name,
                            "kind": 22, // EnumMember
                            "range": line_range(&index, chars, candidate.span[0]),
                            "selectionRange": range_json(&index, chars, candidate.span),
                        }));
                    }
                }
                let mut symbol = json!({
                    "name": ".match",
                    "kind": 20, // Key
                    "detail": "match",
                    "range": line_range(&index, chars, reference.span[0]),
                    "selectionRange": range_json(&index, chars, reference.span),
                });
                if !children.is_empty() {
                    symbol["children"] = Value::Array(children);
                }
                symbols.push(symbol);
            }
            _ => {}
        }
    }
    Value::Array(symbols)
}

/// Append the message and term symbols of an FTL document whose id matches
/// `query` (case-insensitive substring; empty matches everything).
fn collect_workspace_symbols(uri: &str, doc: &FluentDoc, query: &str, out: &mut Vec<Value>) {
    let index = doc.index();
    let container = uri.rsplit('/').next().unwrap_or(uri);
    for entry in &doc.entries {
        if out.len() >= MAX_WORKSPACE_SYMBOLS {
            return;
        }
        if entry.kind != "message" {
            continue;
        }
        let Some(id) = &entry.id else { continue };
        if !query.is_empty() && !id.to_lowercase().contains(query) {
            continue;
        }
        let span = match entry.id_span {
            Some(span) => [span[0] as usize, span[1] as usize],
            None => [entry.span[0] as usize, entry.span[1] as usize],
        };
        out.push(json!({
            "name": id,
            "kind": if id.starts_with('-') { 14 } else { 12 },
            "location": {"uri": uri, "range": range_json(&index, &doc.chars, span)},
            "containerName": container,
        }));
    }
}

// --- shared helpers -----------------------------------------------------------

/// The rename/reference target identified by a cursor.
enum Target {
    Id {
        kind: RefKind,
        id: String,
        attribute: Option<String>,
    },
    Variable(String),
}

fn target_id(target: &Target) -> &str {
    match target {
        Target::Id { id, .. } => id,
        Target::Variable(name) => name,
    }
}

fn id_kind(id: &str) -> RefKind {
    if id.starts_with('-') {
        RefKind::Term
    } else {
        RefKind::Message
    }
}

fn reference_target(reference: &analysis::Reference) -> Option<Target> {
    match reference.kind {
        RefKind::Message | RefKind::Term => Some(Target::Id {
            kind: reference.kind,
            id: reference.name.clone(),
            attribute: None,
        }),
        RefKind::Attribute => reference.base.as_ref().map(|base| Target::Id {
            kind: id_kind(base),
            id: base.clone(),
            attribute: Some(reference.name.clone()),
        }),
        RefKind::Variable => Some(Target::Variable(reference.name.clone())),
        RefKind::Function => None,
    }
}

/// Does a reference token belong to the target's occurrences?
fn reference_matches(reference: &analysis::Reference, target: &Target) -> bool {
    match target {
        Target::Id {
            kind,
            id,
            attribute: None,
        } => reference.kind == *kind && &reference.name == id,
        Target::Id {
            attribute: Some(name),
            id,
            ..
        } => {
            reference.kind == RefKind::Attribute
                && reference.base.as_deref() == Some(id.as_str())
                && &reference.name == name
        }
        Target::Variable(name) => reference.kind == RefKind::Variable && &reference.name == name,
    }
}

/// The definitions (and, when `declarations` is set, the declaring id or
/// attribute name) plus references of a target across the scope;
/// `refs` controls whether the reference tokens are included.
fn target_locations(
    scope: &[ScopeDoc],
    target: &Target,
    declarations: bool,
    refs: bool,
) -> Vec<Value> {
    let mut locations = Vec::new();
    for item in scope {
        let index = item.doc.index();
        if declarations {
            for entry in &item.doc.entries {
                if entry.kind != "message" || entry.id.as_deref() != Some(target_id(target)) {
                    continue;
                }
                match target {
                    Target::Id {
                        attribute: None, ..
                    } => {
                        if let Some(span) = entry.id_span {
                            locations.push(location(
                                &item.uri,
                                &index,
                                &item.doc.chars,
                                span_of_u32(span),
                            ));
                        }
                    }
                    Target::Id {
                        attribute: Some(name),
                        ..
                    } => {
                        if let Some(attributes) = &entry.attributes {
                            for attr in attributes {
                                if &attr.name == name {
                                    locations.push(location(
                                        &item.uri,
                                        &index,
                                        &item.doc.chars,
                                        span_of_u32(attr.name_span),
                                    ));
                                }
                            }
                        }
                    }
                    Target::Variable(_) => {}
                }
            }
        }
        if refs {
            for reference in &item.doc.refs {
                if reference_matches(reference, target) {
                    locations.push(location(
                        &item.uri,
                        &index,
                        &item.doc.chars,
                        reference.span,
                    ));
                }
            }
        }
    }
    locations
}

/// The first definition of `id` in the scope: the document and the
/// entry's index in it.
fn find_definition<'a>(scope: &'a [ScopeDoc], id: &str) -> Option<(&'a ScopeDoc, usize)> {
    for item in scope {
        if let Some(entry) = item.doc.find_entry(id) {
            return Some((item, entry));
        }
    }
    None
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn span_of_u32(span: [u32; 2]) -> Span {
    [span[0] as usize, span[1] as usize]
}

fn uri_of(params: &Value) -> Option<&str> {
    params
        .get("textDocument")
        .and_then(|text_document| text_document.get("uri"))
        .and_then(Value::as_str)
}

fn position_of(params: &Value) -> Option<(u32, u32)> {
    let position = params.get("position")?;
    Some((
        position.get("line")?.as_u64()? as u32,
        position.get("character")?.as_u64()? as u32,
    ))
}

fn range_offsets(chars: &[char], index: &LineIndex, range: &Value) -> Option<(usize, usize)> {
    let start = range.get("start")?;
    let end = range.get("end")?;
    let start_line = start.get("line")?.as_u64()? as u32;
    let start_character = start.get("character")?.as_u64()? as u32;
    let end_line = end.get("line")?.as_u64()? as u32;
    let end_character = end.get("character")?.as_u64()? as u32;
    Some((
        index.offset(chars, start_line, start_character),
        index.offset(chars, end_line, end_character),
    ))
}

fn range_json(index: &LineIndex, chars: &[char], span: Span) -> Value {
    let ((start_line, start_character), (end_line, end_character)) = index.range(chars, span);
    json!({
        "start": {"line": start_line, "character": start_character},
        "end": {"line": end_line, "character": end_character},
    })
}

fn location(uri: &str, index: &LineIndex, chars: &[char], span: Span) -> Value {
    json!({"uri": uri, "range": range_json(index, chars, span)})
}

fn hover_value(chars: &[char], index: &LineIndex, span: Span, markdown: String) -> Value {
    json!({
        "contents": {"kind": "markdown", "value": markdown},
        "range": range_json(index, chars, span),
    })
}

/// Does `span` touch the request range `[lo, hi)`? An empty range is a
/// cursor: it touches a span that contains the cursor.
fn overlaps(span: Span, lo: usize, hi: usize) -> bool {
    if lo == hi {
        span[0] <= lo && lo < span[1]
    } else {
        span[0] < hi && lo < span[1]
    }
}

/// A `WorkspaceEdit.changes` object with one text edit in `uri`.
fn edit_changes(uri: &str, range: Value, new_text: String) -> Value {
    let mut changes = Map::new();
    changes.insert(
        uri.to_string(),
        json!([{"range": range, "newText": new_text}]),
    );
    Value::Object(changes)
}

/// A diagnostic from the request's `context.diagnostics` whose range
/// equals `range` (attached to the code action it fixes).
fn matching_diagnostic(context: &Value, range: &Value) -> Option<Value> {
    context
        .get("diagnostics")?
        .as_array()?
        .iter()
        .find(|diagnostic| diagnostic.get("range") == Some(range))
        .cloned()
}

/// Apply a `didChange` notification's content changes to `text`
/// (sequentially, each against the result of the previous one). A
/// change without a range replaces the whole document; a change with a
/// range replaces that range (incremental sync).
fn apply_changes(text: &str, changes: &[Value]) -> Option<String> {
    let mut chars: Vec<char> = text.chars().collect();
    for change in changes {
        let new_text = change.get("text")?.as_str()?;
        if let Some(range) = change.get("range") {
            let index = LineIndex::new(&chars);
            let start = range.get("start")?;
            let end = range.get("end")?;
            let start = index.offset(
                &chars,
                start.get("line")?.as_u64()? as u32,
                start.get("character")?.as_u64()? as u32,
            );
            let end = index.offset(
                &chars,
                end.get("line")?.as_u64()? as u32,
                end.get("character")?.as_u64()? as u32,
            );
            let (start, end) = if start <= end { (start, end) } else { (end, start) };
            let mut next: Vec<char> = Vec::with_capacity(chars.len() + new_text.len());
            next.extend_from_slice(&chars[..start]);
            next.extend(new_text.chars());
            next.extend_from_slice(&chars[end..]);
            chars = next;
        } else {
            chars = new_text.chars().collect();
        }
    }
    Some(chars.into_iter().collect())
}

// --- workspace scope ----------------------------------------------------------

/// The `.ftl` files under `root` (not open in the editor), as
/// `(uri, text)`. Skips dot-directories, `node_modules` and `target`,
/// symlinks, files over [`MAX_WORKSPACE_FILE_BYTES`], and stops after
/// [`MAX_WORKSPACE_FILES`] files.
fn scan_workspace(root: &Path, skip: &HashSet<String>) -> Vec<(String, String)> {
    let mut paths: Vec<PathBuf> = Vec::new();
    walk(root, 0, &mut paths);
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        if out.len() >= MAX_WORKSPACE_FILES {
            break;
        }
        let uri = path_to_uri(&path);
        if skip.contains(&uri) {
            continue;
        }
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if metadata.len() > MAX_WORKSPACE_FILE_BYTES {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        out.push((uri, text));
    }
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 32 || out.len() >= MAX_WORKSPACE_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|entry| entry.ok()).map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if out.len() >= MAX_WORKSPACE_FILES {
            return;
        }
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if metadata.is_dir() {
            if name.starts_with('.') || matches!(name, "node_modules" | "target") {
                continue;
            }
            walk(&path, depth + 1, out);
        } else if metadata.is_file() && name.ends_with(".ftl") {
            out.push(path);
        }
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                out.push(high * 16 + low);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The filesystem path of a `file:` URI (percent-decoded; a Windows
/// drive path `/C:/…` loses its leading slash). `None` for other
/// schemes.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path_part = if rest.starts_with('/') {
        rest.to_string()
    } else {
        let slash = rest.find('/')?;
        rest[slash..].to_string()
    };
    let decoded = percent_decode(&path_part);
    let decoded = if decoded.len() >= 3
        && decoded.as_bytes()[0] == b'/'
        && decoded.as_bytes()[1].is_ascii_alphabetic()
        && decoded.as_bytes()[2] == b':'
    {
        decoded[1..].to_string()
    } else {
        decoded
    };
    Some(PathBuf::from(decoded))
}

/// The `file:` URI of a filesystem path (percent-encoded; a relative
/// path is resolved against the current directory).
pub fn path_to_uri(path: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let raw = absolute.to_string_lossy().replace('\\', "/");
    let raw = if raw.starts_with('/') {
        raw
    } else {
        format!("/{raw}")
    };
    let mut out = String::from("file://");
    for byte in raw.bytes() {
        let safe = byte.is_ascii_alphanumeric()
            || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~' | b':');
        if safe {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// --- JSON-RPC over stdio --------------------------------------------------------

/// Read one `Content-Length`-framed JSON-RPC message. `Ok(None)` at a
/// clean end of input (no bytes of a new message).
pub fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    let mut saw_header = false;
    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            if saw_header {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "end of input inside a message header",
                ));
            }
            return Ok(None);
        }
        saw_header = true;
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let Some(length) = content_length else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message header without Content-Length",
        ));
    };
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let value: Value = serde_json::from_slice(&body)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    Ok(Some(value))
}

/// Write one `Content-Length`-framed JSON-RPC message and flush.
pub fn write_message<W: Write>(writer: &mut W, message: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(message)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

/// Serve one JSON-RPC session on `reader`/`writer` until `exit` or the
/// end of input. Returns the process exit code: 0 after `shutdown`
/// followed by `exit`, 1 for `exit` without `shutdown`.
pub fn serve<R: BufRead, W: Write>(mut reader: R, mut writer: W) -> i32 {
    let mut server = Server::new();
    loop {
        match read_message(&mut reader) {
            Ok(Some(message)) => {
                for outgoing in server.handle(&message) {
                    if write_message(&mut writer, &outgoing).is_err() {
                        return 0;
                    }
                }
                if let Some(code) = server.exit_code() {
                    return code;
                }
            }
            Ok(None) => return 0,
            Err(_) => return 1,
        }
    }
}

/// Run the language server on stdin/stdout (the `rhoella-lsp` binary).
pub fn run_stdio() -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = io::BufReader::new(stdin.lock());
    let writer = BufWriter::new(stdout.lock());
    serve(reader, writer)
}
