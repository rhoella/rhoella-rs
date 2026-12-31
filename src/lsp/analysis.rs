//! Pure text analysis behind the LSP server (rhoella/rhoella-rs#443).
//!
//! Everything here works on a document's text alone — no I/O, no
//! protocol types. The server (`super`) feeds it document text and
//! request parameters and renders the results as JSON.
//!
//! * [`LineIndex`] maps between code-point offsets (the currency of
//!   [`crate::cst`] spans) and LSP positions (0-based line, UTF-16
//!   code-unit column).
//! * [`FluentDoc`] is a parsed FTL resource: its CST entries plus the
//!   reference tokens (`{ foo }`, `{ -term.attr }`, `{ $var }`,
//!   `{ FUNC(..) }`) found by scanning the placeables of each message
//!   block.
//! * [`diagnostics`] turns [`crate::cst::diagnostics`] into ranged
//!   records (narrowing message-block errors to the id or attribute
//!   name they name); [`duplicate_id_diagnostics`] and
//!   [`reference_diagnostics`] are the cross-reference checks shared
//!   with `rhoella validate`.
//! * [`entry_hover`] / [`attribute_hover`] render the hover markdown
//!   (signature + the documentation comment above the entry).

use std::collections::{HashMap, HashSet};

use crate::cst::{self, CstDiagnostic, CstEntry};

/// A `[start, stop)` code-point offset span into a document.
pub type Span = [usize; 2];

/// Line starts of a document: `starts[line]` is the code-point offset
/// of the first character of `line` (0-based). A line ends at `\n`,
/// `\r\n` or a lone `\r`, matching [`crate::cst`]'s line model.
pub struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(chars: &[char]) -> LineIndex {
        let mut starts = vec![0usize];
        let mut i = 0usize;
        while i < chars.len() {
            match chars[i] {
                '\n' => starts.push(i + 1),
                '\r' => {
                    if chars.get(i + 1) == Some(&'\n') {
                        i += 1;
                    }
                    starts.push(i + 1);
                }
                _ => {}
            }
            i += 1;
        }
        LineIndex { starts }
    }

    /// The LSP position of a code-point offset: 0-based line, column in
    /// UTF-16 code units.
    pub fn position(&self, chars: &[char], offset: usize) -> (u32, u32) {
        let offset = offset.min(chars.len());
        let line = match self.starts.binary_search(&offset) {
            Ok(line) => line,
            Err(next) => next.saturating_sub(1),
        };
        let start = self.starts[line];
        let units: u32 = chars[start..offset]
            .iter()
            .map(|c| c.len_utf16() as u32)
            .sum();
        (line as u32, units)
    }

    /// The code-point offset of an LSP position. A column past the end
    /// of the line clamps to the end of the line's content (before its
    /// terminator); a line past the end of the document clamps to the
    /// end of the document.
    pub fn offset(&self, chars: &[char], line: u32, character: u32) -> usize {
        let line = line as usize;
        if line >= self.starts.len() {
            return chars.len();
        }
        let start = self.starts[line];
        let end = if line + 1 < self.starts.len() {
            self.starts[line + 1]
        } else {
            chars.len()
        };
        let mut content_end = end;
        while content_end > start && matches!(chars[content_end - 1], '\n' | '\r') {
            content_end -= 1;
        }
        let mut units = 0u32;
        let mut i = start;
        while i < content_end && units < character {
            let width = chars[i].len_utf16() as u32;
            if units + width > character {
                break;
            }
            units += width;
            i += 1;
        }
        i
    }

    /// A span as `((line, character), (line, character))`.
    pub fn range(&self, chars: &[char], span: Span) -> ((u32, u32), (u32, u32)) {
        (self.position(chars, span[0]), self.position(chars, span[1]))
    }
}

/// A reference token inside an FTL message block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    /// `{ foo }` — a message reference.
    Message,
    /// `{ -foo }` (with its arguments, if any) — a term reference.
    Term,
    /// `{ foo.attr }` / `{ -foo.attr }` — the attribute accessor; `base`
    /// is the message or term id and `name` the attribute name.
    Attribute,
    /// `{ $var }` — `name` excludes the `$` sigil.
    Variable,
    /// `{ FUNC(...) }` — a function call.
    Function,
}

/// One reference token. `span` covers `name` in code-point offsets
/// (for terms it includes the `-` sigil; for variables it excludes
/// `$`; for attributes it excludes the `.`), and `entry` is the index
/// of the enclosing CST entry in [`FluentDoc::entries`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub kind: RefKind,
    pub name: String,
    pub base: Option<String>,
    pub span: Span,
    pub entry: usize,
}

/// A parsed FTL document: the lossless CST entries, the source as code
/// points, and the reference tokens.
#[derive(Debug, Clone)]
pub struct FluentDoc {
    pub text: String,
    pub chars: Vec<char>,
    pub entries: Vec<CstEntry>,
    pub refs: Vec<Reference>,
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

pub(crate) fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn scan_ident(chars: &[char], i: usize) -> usize {
    let mut j = i;
    while j < chars.len() && is_ident_char(chars[j]) {
        j += 1;
    }
    j
}

fn skip_string(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '"' => return i + 1,
            _ => i += 1,
        }
    }
    chars.len()
}

/// Scan a message block's text for `{ ... }` placeables and record the
/// reference tokens inside them. Returns the offset just past `}`.
fn scan_placeable(
    chars: &[char],
    mut i: usize,
    base: usize,
    entry: usize,
    out: &mut Vec<Reference>,
) -> usize {
    // Inside a select's variant list the content is pattern text
    // ([key] markers, arm text, nested placeables): only `{`, `}` and
    // `[` are structural there.
    let mut arms = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '}' {
            return i + 1;
        }
        if c == '{' {
            i = scan_placeable(chars, i + 1, base, entry, out);
            continue;
        }
        if arms {
            if c == '[' {
                // A variant key: `[one]`, `[-1]`, `[1.5]` — skip to `]`
                // (or the end of the line, in which case the `[` was
                // pattern text).
                let mut j = i + 1;
                while j < chars.len() && chars[j] != ']' && chars[j] != '\n' && chars[j] != '\r' {
                    j += 1;
                }
                i = if j < chars.len() && chars[j] == ']' { j + 1 } else { i + 1 };
            } else {
                i += 1;
            }
            continue;
        }
        if c == '"' {
            i = skip_string(chars, i + 1);
            continue;
        }
        match c {
            '$' if chars.get(i + 1).map_or(false, |&n| is_ident_start(n)) => {
                let end = scan_ident(chars, i + 1);
                out.push(Reference {
                    kind: RefKind::Variable,
                    name: chars[i + 1..end].iter().collect(),
                    base: None,
                    span: [base + i + 1, base + end],
                    entry,
                });
                i = end;
            }
            '-' if chars.get(i + 1) == Some(&'>') => {
                arms = true;
                i += 2;
            }
            '-' if chars.get(i + 1).map_or(false, |&n| is_ident_start(n)) => {
                let end = scan_ident(chars, i + 1);
                let id: String = chars[i..end].iter().collect();
                i = after_reference(chars, i, end, id, RefKind::Term, base, entry, out);
            }
            c if is_ident_start(c) => {
                let end = scan_ident(chars, i);
                let name: String = chars[i..end].iter().collect();
                let mut k = end;
                while k < chars.len() && (chars[k] == ' ' || chars[k] == '\t') {
                    k += 1;
                }
                if chars.get(k) == Some(&'(') {
                    out.push(Reference {
                        kind: RefKind::Function,
                        name,
                        base: None,
                        span: [base + i, base + end],
                        entry,
                    });
                    i = end;
                } else if chars.get(k) == Some(&':') {
                    // A named-argument name: `{ -term(gender: "male") }`.
                    i = end;
                } else {
                    i = after_reference(chars, i, end, name, RefKind::Message, base, entry, out);
                }
            }
            _ => i += 1,
        }
    }
    chars.len()
}

/// Emit the reference for `id` (`[start, end)` in `chars`): a plain
/// message or term reference, or — when `.attr` follows — the base
/// reference plus the attribute accessor. Returns the offset after the
/// consumed token(s).
#[allow(clippy::too_many_arguments)]
fn after_reference(
    chars: &[char],
    start: usize,
    end: usize,
    id: String,
    kind: RefKind,
    base: usize,
    entry: usize,
    out: &mut Vec<Reference>,
) -> usize {
    out.push(Reference {
        kind,
        name: id.clone(),
        base: None,
        span: [base + start, base + end],
        entry,
    });
    if chars.get(end) == Some(&'.') && chars.get(end + 1).map_or(false, |&n| is_ident_start(n)) {
        let attr_end = scan_ident(chars, end + 1);
        out.push(Reference {
            kind: RefKind::Attribute,
            name: chars[end + 1..attr_end].iter().collect(),
            base: Some(id),
            span: [base + end + 1, base + attr_end],
            entry,
        });
        return attr_end;
    }
    end
}

impl FluentDoc {
    pub fn new(text: &str) -> FluentDoc {
        let chars: Vec<char> = text.chars().collect();
        let entries = cst::parse(text);
        let mut refs = Vec::new();
        for (idx, entry) in entries.iter().enumerate() {
            if entry.kind != "message" {
                continue;
            }
            let base = entry.span[0] as usize;
            let local: Vec<char> = entry.text.chars().collect();
            let mut i = 0usize;
            while i < local.len() {
                if local[i] == '{' {
                    i = scan_placeable(&local, i + 1, base, idx, &mut refs);
                } else {
                    i += 1;
                }
            }
        }
        FluentDoc {
            text: text.to_string(),
            chars,
            entries,
            refs,
        }
    }

    pub fn index(&self) -> LineIndex {
        LineIndex::new(&self.chars)
    }
}

/// What sits under the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symbol {
    /// A message or term definition id (`entry` indexes
    /// [`FluentDoc::entries`]).
    Definition { entry: usize },
    /// An attribute name on a definition (`attribute` indexes the
    /// entry's `attributes`).
    AttributeDefinition { entry: usize, attribute: usize },
    /// A reference token (`index` indexes [`FluentDoc::refs`]).
    Reference(usize),
}

fn contains(span: Span, offset: usize) -> bool {
    span[0] <= offset && offset < span[1]
}

impl FluentDoc {
    /// The symbol at a code-point offset: a definition id, an attribute
    /// name, or a reference token. For a variable the `$` sigil also
    /// selects the variable.
    pub fn symbol_at(&self, offset: usize) -> Option<Symbol> {
        for (idx, entry) in self.entries.iter().enumerate() {
            if entry.kind != "message" {
                continue;
            }
            if let Some(span) = entry.id_span {
                if contains([span[0] as usize, span[1] as usize], offset) {
                    return Some(Symbol::Definition { entry: idx });
                }
            }
            if let Some(attributes) = &entry.attributes {
                for (k, attr) in attributes.iter().enumerate() {
                    let span = [attr.name_span[0] as usize, attr.name_span[1] as usize];
                    if contains(span, offset) {
                        return Some(Symbol::AttributeDefinition {
                            entry: idx,
                            attribute: k,
                        });
                    }
                }
            }
        }
        for (idx, reference) in self.refs.iter().enumerate() {
            if contains(reference.span, offset) {
                return Some(Symbol::Reference(idx));
            }
            if reference.kind == RefKind::Variable && offset + 1 == reference.span[0] {
                // The `$` sigil of `$var`.
                let is_dollar = reference.span[0] > 0 && self.chars[reference.span[0] - 1] == '$';
                if is_dollar && offset == reference.span[0] - 1 {
                    return Some(Symbol::Reference(idx));
                }
            }
        }
        None
    }

    /// The entry whose id is `id` (the first one, when duplicated).
    pub fn find_entry(&self, id: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.kind == "message" && entry.id.as_deref() == Some(id))
    }

    /// The attribute index `name` of entry `entry`.
    pub fn find_attribute(&self, entry: usize, name: &str) -> Option<usize> {
        self.entries[entry]
            .attributes
            .as_ref()
            .and_then(|attributes| attributes.iter().position(|a| a.name == name))
    }
}

// --- diagnostics -----------------------------------------------------------

/// One diagnostic record in document coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diag {
    pub span: Span,
    /// LSP DiagnosticSeverity: 1 error, 2 warning.
    pub severity: u8,
    pub code: &'static str,
    pub message: String,
}

/// A span without its trailing line break (`\n`, `\r\n` or `\r`) —
/// the CST's line spans include the terminator, a diagnostic range
/// should not.
pub fn trim_line_break(chars: &[char], span: Span) -> Span {
    let mut end = span[1];
    while end > span[0] && matches!(chars.get(end - 1), Some('\n') | Some('\r')) {
        end -= 1;
    }
    [span[0], end]
}

/// The parser's diagnostics ([`cst::diagnostics`]) with their ranges
/// narrowed where the message names the culprit: a message-block error
/// (the parser records the whole block's span) points at the id or
/// attribute name it names; a junk line keeps the line's span, without
/// its trailing line break.
pub fn diagnostics(doc: &FluentDoc) -> Vec<Diag> {
    let mut out = Vec::new();
    for record in cst::diagnostics(&doc.text) {
        let span = trim_line_break(&doc.chars, refine_span(doc, &record));
        let code = if record.kind == "Parser" { "parser" } else { "overriding" };
        out.push(Diag {
            span,
            severity: 1,
            code,
            message: record.message,
        });
    }
    out
}

fn refine_span(doc: &FluentDoc, record: &CstDiagnostic) -> Span {
    let span = [record.span[0] as usize, record.span[1] as usize];
    if record.kind != "Parser" {
        return span;
    }
    let Some(entry) = doc
        .entries
        .iter()
        .find(|e| e.span[0] as usize == span[0] && e.span[1] as usize == span[1])
    else {
        return span;
    };
    if record.message.starts_with("no value on ") || record.message.starts_with("broken value on ")
    {
        if let Some(id) = entry.id_span {
            return [id[0] as usize, id[1] as usize];
        }
    } else if let Some(rest) = record.message.strip_prefix("broken attribute .") {
        if let Some((name, _)) = rest.split_once(" on ") {
            if let Some(attributes) = &entry.attributes {
                if let Some(attr) = attributes.iter().find(|a| a.name == name) {
                    return [attr.name_span[0] as usize, attr.name_span[1] as usize];
                }
            }
        }
    }
    span
}

/// Duplicate message/term ids within one resource (the same check
/// `rhoella validate` runs).
pub fn duplicate_id_diagnostics(doc: &FluentDoc) -> Vec<Diag> {
    let mut seen: HashMap<&str, u32> = HashMap::new();
    let mut out = Vec::new();
    for entry in &doc.entries {
        if entry.kind != "message" {
            continue;
        }
        let (Some(id), Some(id_span)) = (entry.id.as_deref(), entry.id_span) else {
            continue;
        };
        if let Some(first_line) = seen.get(id) {
            out.push(Diag {
                span: [id_span[0] as usize, id_span[1] as usize],
                severity: 2,
                code: "duplicate-id",
                message: format!("duplicate id {id:?} (first defined on line {first_line})"),
            });
        } else {
            seen.insert(id, entry.line);
        }
    }
    out
}

/// The definitions in scope (all open documents, plus the workspace's
/// `.ftl` files when the client gave a root).
#[derive(Debug, Default)]
pub struct Definitions {
    pub messages: HashSet<String>,
    pub terms: HashSet<String>,
    pub attributes: HashMap<String, HashSet<String>>,
}

impl Definitions {
    pub fn add(&mut self, doc: &FluentDoc) {
        for entry in &doc.entries {
            if entry.kind != "message" {
                continue;
            }
            let Some(id) = &entry.id else { continue };
            if id.starts_with('-') {
                self.terms.insert(id.clone());
            } else {
                self.messages.insert(id.clone());
            }
            let attrs = self.attributes.entry(id.clone()).or_default();
            if let Some(attributes) = &entry.attributes {
                for attr in attributes {
                    attrs.insert(attr.name.clone());
                }
            }
        }
    }

    pub fn has_id(&self, id: &str) -> bool {
        if id.starts_with('-') {
            self.terms.contains(id)
        } else {
            self.messages.contains(id)
        }
    }
}

/// Undefined message / term / attribute references — the cross-reference
/// checks of `rhoella validate`, as warning diagnostics. The server
/// publishes them only when the client opts in
/// (`initializationOptions.checkReferences`), because a single resource
/// opened without a workspace root cannot see definitions in sibling
/// files.
pub fn reference_diagnostics(doc: &FluentDoc, defs: &Definitions) -> Vec<Diag> {
    let mut out = Vec::new();
    for reference in &doc.refs {
        match reference.kind {
            RefKind::Message => {
                if !defs.messages.contains(&reference.name) {
                    out.push(Diag {
                        span: reference.span,
                        severity: 2,
                        code: "undefined-message",
                        message: format!("undefined message {:?}", reference.name),
                    });
                }
            }
            RefKind::Term => {
                if !defs.terms.contains(&reference.name) {
                    out.push(Diag {
                        span: reference.span,
                        severity: 2,
                        code: "undefined-term",
                        message: format!("undefined term {:?}", reference.name),
                    });
                }
            }
            RefKind::Attribute => {
                let Some(base) = &reference.base else { continue };
                if !defs.has_id(base) {
                    // Reported on the base reference token.
                    continue;
                }
                let has = defs
                    .attributes
                    .get(base)
                    .map_or(false, |names| names.contains(&reference.name));
                if !has {
                    let kind = if base.starts_with('-') { "term" } else { "message" };
                    out.push(Diag {
                        span: reference.span,
                        severity: 2,
                        code: "undefined-attribute",
                        message: format!("{kind} {base:?} has no attribute .{}", reference.name),
                    });
                }
            }
            RefKind::Variable | RefKind::Function => {}
        }
    }
    out
}

// --- hover -------------------------------------------------------------------

/// One source line from `start` (code points, up to the line break).
pub fn first_line_at(chars: &[char], start: usize) -> String {
    let mut out = String::new();
    let mut i = start;
    while i < chars.len() && chars[i] != '\n' && chars[i] != '\r' {
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// The text of a `#` comment line without its comment markers (up to
/// three `#` and one following space) and trailing whitespace.
pub fn strip_comment(line: &str) -> String {
    let line = line.trim_end();
    let mut s = line;
    for _ in 0..3 {
        match s.strip_prefix('#') {
            Some(rest) => s = rest,
            None => break,
        }
    }
    if let Some(rest) = s.strip_prefix(' ') {
        s = rest;
    }
    s.trim_end().to_string()
}

/// The documentation comment of the entry at `entry_index`: the
/// contiguous run of `#` comment entries directly above it, with the
/// comment markers stripped.
pub fn doc_comment(entries: &[CstEntry], entry_index: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut j = entry_index;
    while j > 0 {
        let prev = &entries[j - 1];
        if prev.kind != "comment" {
            break;
        }
        let mut block: Vec<String> = prev.text.lines().map(strip_comment).collect();
        block.reverse();
        lines.extend(block);
        j -= 1;
    }
    lines.reverse();
    while lines.first().map_or(false, |line| line.is_empty()) {
        lines.remove(0);
    }
    while lines.last().map_or(false, |line| line.is_empty()) {
        lines.pop();
    }
    lines
}

/// The signature of an entry: its header line, then each attribute's
/// first line indented four spaces.
pub fn entry_signature(doc: &FluentDoc, entry_index: usize) -> Vec<String> {
    let entry = &doc.entries[entry_index];
    let mut lines = vec![first_line_at(&doc.chars, entry.span[0] as usize)
        .trim()
        .to_string()];
    if let Some(attributes) = &entry.attributes {
        for attr in attributes {
            let text = attribute_signature(doc, attr.span[0] as usize);
            if !text.is_empty() {
                lines.push(format!("    {text}"));
            }
        }
    }
    lines
}

/// The first line of an attribute starting at `start`; when the value
/// starts on the next line (`    .label =` followed by a value line)
/// the value's first line is appended after the `=`.
fn attribute_signature(doc: &FluentDoc, start: usize) -> String {
    let line = first_line_at(&doc.chars, start);
    let trimmed = line.trim();
    if trimmed.ends_with('=') {
        let mut i = start + line.chars().count();
        while i < doc.chars.len() && matches!(doc.chars[i], '\r' | '\n') {
            i += 1;
        }
        let next = first_line_at(&doc.chars, i);
        let next = next.trim();
        if !next.is_empty() {
            return format!("{trimmed} {next}");
        }
    }
    trimmed.to_string()
}

fn kind_of(id: &str) -> &'static str {
    if id.starts_with('-') {
        "term"
    } else {
        "message"
    }
}

fn code_block(lines: &[String]) -> String {
    let mut out = String::from("```fluent\n");
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("```");
    out
}

/// Hover markdown for a message or term definition: the signature in a
/// `fluent` code block, the kind and id, and the documentation comment.
pub fn entry_hover(doc: &FluentDoc, entry_index: usize) -> String {
    let entry = &doc.entries[entry_index];
    let id = entry.id.as_deref().unwrap_or("");
    let mut out = code_block(&entry_signature(doc, entry_index));
    out.push_str("\n\n");
    out.push_str(&format!("**{}** `{id}`", kind_of(id)));
    let docs = doc_comment(&doc.entries, entry_index);
    if !docs.is_empty() {
        out.push_str("\n\n");
        out.push_str(&docs.join("\n"));
    }
    out
}

/// Hover markdown for an attribute: its signature, which entry it
/// belongs to, and the entry's documentation comment.
pub fn attribute_hover(doc: &FluentDoc, entry_index: usize, attribute_index: usize) -> String {
    let entry = &doc.entries[entry_index];
    let id = entry.id.as_deref().unwrap_or("");
    let attr = &entry.attributes.as_ref().expect("attribute index")[attribute_index];
    let signature = attribute_signature(doc, attr.span[0] as usize);
    let mut out = code_block(&[signature]);
    out.push_str("\n\n");
    out.push_str(&format!(
        "**attribute** `.{name}` of {kind} `{id}`",
        name = attr.name,
        kind = kind_of(id)
    ));
    let docs = doc_comment(&doc.entries, entry_index);
    if !docs.is_empty() {
        out.push_str("\n\n");
        out.push_str(&docs.join("\n"));
    }
    out
}

/// Hover markdown for a `$variable`.
pub fn variable_hover(name: &str) -> String {
    format!(
        "{}\n\n**variable** `${name}`\n\nPassed by the host when the message is formatted.",
        code_block(&[format!("${name}")])
    )
}

/// Hover markdown for a function reference: the built-ins get their
/// summary from the engine's default registry; any other name is a
/// host-registered function.
pub fn function_hover(name: &str) -> String {
    match function_sig(name) {
        Some(sig) => format!(
            "{}\n\n**built-in function** `{name}`\n\n{}",
            code_block(&[format!("{name}(…)")]),
            sig.summary
        ),
        None => format!(
            "{}\n\n**function** `{name}`\n\nA function reference (not one of the engine's built-ins: the host registers it).",
            code_block(&[format!("{name}(…)")])
        ),
    }
}

// --- completion, signature help and semantic tokens ---------------------------

/// What kind of completion a cursor position asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionKind {
    /// A plain identifier inside a placeable: messages, terms, functions.
    Reference { prefix: String },
    /// After `$`: variable names.
    Variable { prefix: String },
    /// After a leading `-`: terms.
    Term { prefix: String },
    /// After `id.`: the attributes of `id`.
    Attribute { base: String, prefix: String },
    /// At the start of a function call argument: the function's named options.
    FunctionOption { function: String, prefix: String },
}

/// A completion request context: the kind plus the code-point offset where
/// the replaced text starts (the sigil included for `$var` and `-term`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionContext {
    pub kind: CompletionKind,
    pub start: usize,
}

/// The innermost open `{` before `offset` (outside any string, by a
/// backwards brace balance), or `None` when the cursor is not inside a
/// placeable.
fn placeable_open(chars: &[char], offset: usize) -> Option<usize> {
    let mut balance = 0usize;
    let mut i = offset.min(chars.len());
    while i > 0 {
        i -= 1;
        match chars[i] {
            '}' => balance += 1,
            '{' => {
                if balance == 0 {
                    return Some(i);
                }
                balance -= 1;
            }
            _ => {}
        }
    }
    None
}

/// The innermost unclosed `(` between `open_brace` and `offset` (skipping
/// quoted strings), or `None` when the cursor is not inside a call's
/// argument list.
fn open_paren(chars: &[char], open_brace: usize, offset: usize) -> Option<usize> {
    let mut stack: Vec<usize> = Vec::new();
    let mut i = open_brace + 1;
    while i < offset.min(chars.len()) {
        match chars[i] {
            '"' => i = skip_string(chars, i + 1),
            '(' => {
                stack.push(i);
                i += 1;
            }
            ')' => {
                stack.pop();
                i += 1;
            }
            _ => i += 1,
        }
    }
    stack.last().copied()
}

/// Is the cursor inside a quoted string literal within the placeable
/// opened at `open_brace`?
fn in_string(chars: &[char], open_brace: usize, offset: usize) -> bool {
    let mut i = open_brace + 1;
    let end = offset.min(chars.len());
    while i < end {
        match chars[i] {
            '"' => {
                let next = skip_string(chars, i + 1);
                if next > end {
                    return true;
                }
                i = next;
            }
            _ => i += 1,
        }
    }
    false
}

/// Scan the argument list of a call from `paren` to `offset`: the number of
/// top-level commas, whether the current argument already has a `name:`
/// colon, and where the current argument starts.
fn split_args(chars: &[char], paren: usize, offset: usize) -> (usize, bool, usize) {
    let mut commas = 0usize;
    let mut depth = 0usize;
    let mut has_colon = false;
    let mut arg_start = paren + 1;
    let mut i = paren + 1;
    let end = offset.min(chars.len());
    while i < end {
        match chars[i] {
            '"' => i = skip_string(chars, i + 1).min(end),
            '(' | '{' => {
                depth += 1;
                i += 1;
            }
            ')' | '}' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            ',' if depth == 0 => {
                commas += 1;
                has_colon = false;
                arg_start = i + 1;
                i += 1;
            }
            ':' if depth == 0 => {
                has_colon = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    (commas, has_colon, arg_start)
}

/// The identifier just before `paren` (whitespace allowed between).
fn function_name_before(chars: &[char], paren: usize) -> Option<String> {
    let mut j = paren;
    while j > 0 && matches!(chars[j - 1], ' ' | '\t') {
        j -= 1;
    }
    let end = j;
    while j > 0 && is_ident_char(chars[j - 1]) {
        j -= 1;
    }
    if j == end {
        return None;
    }
    let name: String = chars[j..end].iter().collect();
    if name.chars().next().map_or(false, |c| c.is_ascii_alphabetic()) {
        Some(name)
    } else {
        None
    }
}

/// The completion context at a code-point offset in an FTL document, or
/// `None` outside a placeable.
pub fn completion_context(chars: &[char], offset: usize) -> Option<CompletionContext> {
    let offset = offset.min(chars.len());
    // The identifier word ending at the cursor (`-` is an identifier
    // character, so a leading sigil is part of the word).
    let mut word_start = offset;
    while word_start > 0 && is_ident_char(chars[word_start - 1]) {
        word_start -= 1;
    }
    let word: String = chars[word_start..offset].iter().collect();
    let before = |n: usize| -> Option<char> {
        if word_start >= n {
            chars.get(word_start - n).copied()
        } else {
            None
        }
    };
    // Attribute access: `id.` (the base may carry the term sigil).
    if before(1) == Some('.') {
        let dot = word_start - 1;
        let mut base_start = dot;
        while base_start > 0 && is_ident_char(chars[base_start - 1]) {
            base_start -= 1;
        }
        let base: String = chars[base_start..dot].iter().collect();
        if is_ident_start(base.chars().next().unwrap_or(' ')) || base.starts_with('-') {
            placeable_open(chars, base_start)?;
            return Some(CompletionContext {
                kind: CompletionKind::Attribute { base, prefix: word },
                start: word_start,
            });
        }
    }
    if before(1) == Some('$') {
        placeable_open(chars, word_start - 1)?;
        return Some(CompletionContext {
            kind: CompletionKind::Variable { prefix: word },
            start: word_start - 1,
        });
    }
    if let Some(stripped) = word.strip_prefix('-') {
        placeable_open(chars, word_start)?;
        return Some(CompletionContext {
            kind: CompletionKind::Term {
                prefix: stripped.to_string(),
            },
            start: word_start,
        });
    }
    let open_brace = placeable_open(chars, word_start)?;
    if in_string(chars, open_brace, offset) {
        return None;
    }
    if let Some(paren) = open_paren(chars, open_brace, offset) {
        if let Some(function) = function_name_before(chars, paren) {
            let (_, has_colon, arg_start) = split_args(chars, paren, offset);
            if !has_colon && word_start >= arg_start {
                return Some(CompletionContext {
                    kind: CompletionKind::FunctionOption {
                        function,
                        prefix: word,
                    },
                    start: word_start,
                });
            }
        }
    }
    Some(CompletionContext {
        kind: CompletionKind::Reference { prefix: word },
        start: word_start,
    })
}

/// A function call site under the cursor, for signature help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSite {
    pub function: String,
    /// The comma-separated argument index (0 is the value argument).
    pub active_parameter: usize,
    /// The named argument being edited (`name: …`), when there is one.
    pub active_option: Option<String>,
}

/// The function call at a code-point offset, or `None` outside a call's
/// argument list.
pub fn call_site_at(chars: &[char], offset: usize) -> Option<CallSite> {
    let offset = offset.min(chars.len());
    let open_brace = placeable_open(chars, offset)?;
    let paren = open_paren(chars, open_brace, offset)?;
    let function = function_name_before(chars, paren)?;
    let (commas, has_colon, arg_start) = split_args(chars, paren, offset);
    let active_option = if has_colon {
        let mut colon = None;
        let mut i = arg_start;
        while i < offset {
            match chars[i] {
                '"' => i = skip_string(chars, i + 1).min(offset),
                ':' => {
                    colon = Some(i);
                    break;
                }
                _ => i += 1,
            }
        }
        colon.and_then(|colon| {
            let name: String = chars[arg_start..colon]
                .iter()
                .collect::<String>()
                .trim()
                .to_string();
            if !name.is_empty() && name.chars().all(is_ident_char) {
                Some(name)
            } else {
                None
            }
        })
    } else {
        None
    };
    Some(CallSite {
        function,
        active_parameter: commas,
        active_option,
    })
}

/// One built-in Fluent function: its summary and named options.
pub struct FunctionSig {
    pub name: &'static str,
    pub summary: &'static str,
    pub options: &'static [(&'static str, &'static str)],
}

const NUMBER_OPTIONS: &[(&str, &str)] = &[
    ("locale", "The locale for the number symbols (for example `en-US`, `de`, `ar`)."),
    ("minimumIntegerDigits", "Minimum integer digits."),
    ("minimumFractionDigits", "Minimum fraction digits (default 0)."),
    ("maximumFractionDigits", "Maximum fraction digits (default 3)."),
    ("minimumSignificantDigits", "Minimum significant digits."),
    ("maximumSignificantDigits", "Maximum significant digits."),
    ("useGrouping", "Grouping: `auto`, `always`, `min2` or `never`."),
    ("signDisplay", "Sign display: `auto`, `always`, `never` or `exceptZero`."),
    ("style", "Style: `decimal`, `percent`, `currency` or `unit`."),
    ("currency", "ISO 4217 currency code (with `style: \"currency\"`)."),
    ("currencyDisplay", "Currency display: `symbol`, `narrowSymbol`, `code` or `name`."),
    ("unit", "CLDR unit identifier (with `style: \"unit\"`)."),
    ("unitDisplay", "Unit display: `short`, `long` or `narrow`."),
    ("notation", "Notation: `standard`, `scientific`, `engineering` or `compact`."),
    ("compactDisplay", "Compact display: `short` or `long`."),
    ("numberingSystem", "A numeric numbering system (for example `arab`, `deva`)."),
];

const DATETIME_OPTIONS: &[(&str, &str)] = &[
    ("locale", "The locale for the date patterns and names."),
    ("dateStyle", "Date style: `full`, `long`, `medium` or `short`."),
    ("timeStyle", "Time style: `full`, `long`, `medium` or `short`."),
    ("weekday", "`long`, `short` or `narrow`."),
    ("era", "`long`, `short` or `narrow`."),
    ("year", "`numeric` or `2-digit`."),
    ("month", "`numeric`, `2-digit`, `long`, `short` or `narrow`."),
    ("day", "`numeric` or `2-digit`."),
    ("hour", "`numeric` or `2-digit`."),
    ("minute", "`numeric` or `2-digit`."),
    ("second", "`numeric` or `2-digit`."),
    ("fractionalSecondDigits", "Fractional second digits: `1`, `2` or `3` (needs `second`)."),
    ("dayPeriod", "Day-period width: `narrow`, `short` or `long` (needs `hour`)."),
    ("hour12", "`true` or `false`."),
    ("hourCycle", "`h11`, `h12`, `h23` or `h24`."),
    (
        "timeZoneName",
        "`short`, `long`, `shortOffset`, `longOffset`, `shortGeneric` or `longGeneric`.",
    ),
    ("timeZone", "`UTC` or `Etc/UTC`."),
];

const SPELLOUT_OPTIONS: &[(&str, &str)] = &[
    ("locale", "The locale whose RBNF rules spell the number out."),
    ("ruleset", "The RBNF ruleset (default `spellout-cardinal`)."),
];

const ORDINAL_OPTIONS: &[(&str, &str)] = &[
    ("locale", "The locale whose RBNF rules format the ordinal."),
    ("ruleset", "The RBNF ruleset (default `spellout-ordinal`)."),
];

const LIST_OPTIONS: &[(&str, &str)] = &[
    ("locale", "The locale whose list pattern joins the items."),
    ("conj", "The conjunction: `and` or `or`."),
    ("style", "The list width: `standard`, `short` or `narrow`."),
];

const FUNCTION_SIGNATURES: &[FunctionSig] = &[
    FunctionSig {
        name: "NUMBER",
        summary: "Built-in: formats a number argument with the Intl.NumberFormat option subset (`locale`, fraction/significant digits, `useGrouping`, `signDisplay`, `style` + `currency`/`unit`, `notation` + `compactDisplay`, `numberingSystem`).",
        options: NUMBER_OPTIONS,
    },
    FunctionSig {
        name: "DATETIME",
        summary: "Built-in: formats an ISO-8601 date or date-time through the locale's CLDR date patterns (options: `locale`, `dateStyle`, `timeStyle`, component options, `hour12`/`hourCycle`, `timeZoneName`, `timeZone`).",
        options: DATETIME_OPTIONS,
    },
    FunctionSig {
        name: "SPELLOUT",
        summary: "Built-in: spells a number out in words (`locale` selects the language).",
        options: SPELLOUT_OPTIONS,
    },
    FunctionSig {
        name: "ORDINAL",
        summary: "Built-in: formats a number as an ordinal (`locale` selects the language).",
        options: ORDINAL_OPTIONS,
    },
    FunctionSig {
        name: "LIST",
        summary: "Built-in: joins a comma-separated list with the locale's list pattern (options: `locale`, `conj`, `style`).",
        options: LIST_OPTIONS,
    },
];

/// The built-in function signatures (completion and signature help).
pub fn builtin_signatures() -> &'static [FunctionSig] {
    FUNCTION_SIGNATURES
}

/// The signature (summary and named options) of a built-in function.
pub fn function_sig(name: &str) -> Option<&'static FunctionSig> {
    FUNCTION_SIGNATURES.iter().find(|sig| sig.name == name)
}

/// The label of a call signature: `NUMBER(value, locale:, minimumFractionDigits:, …)`.
pub fn signature_label(sig: &FunctionSig) -> String {
    let mut parts: Vec<String> = vec!["value".to_string()];
    for (name, _) in sig.options {
        parts.push(format!("{name}:"));
    }
    format!("{}({})", sig.name, parts.join(", "))
}

// --- semantic tokens ----------------------------------------------------------

/// The semantic token types this server emits (the `initialize` legend order).
pub const SEMANTIC_TOKEN_TYPES: &[&str] = &[
    "function",
    "enumMember",
    "property",
    "variable",
    "keyword",
    "comment",
    "string",
    "number",
];

/// One semantic token kind, mapped to [`SEMANTIC_TOKEN_TYPES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemKind {
    /// A message id (definition or reference).
    Function,
    /// A term id (definition or reference) or a non-numeric variant key.
    EnumMember,
    /// An attribute name (definition or accessor).
    Property,
    /// A `$variable`.
    Variable,
    /// A function name, or an MF2 keyword (`.input`, `.local`, `.match`).
    Keyword,
    /// A `#` comment line.
    Comment,
    /// A string literal.
    String,
    /// A number literal (or a numeric variant key).
    Number,
}

impl SemKind {
    pub fn index(self) -> u32 {
        match self {
            SemKind::Function => 0,
            SemKind::EnumMember => 1,
            SemKind::Property => 2,
            SemKind::Variable => 3,
            SemKind::Keyword => 4,
            SemKind::Comment => 5,
            SemKind::String => 6,
            SemKind::Number => 7,
        }
    }
}

/// A semantic token in code-point offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemToken {
    pub span: Span,
    pub kind: SemKind,
}

fn is_number_literal(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
        && text.chars().any(|c| c.is_ascii_digit())
}

/// The string, variant-key and number tokens inside a message entry's
/// placeables (comments, ids and references are added by the caller).
fn placeable_literal_tokens(base: usize, local: &[char], out: &mut Vec<SemToken>) {
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut arms: Vec<bool> = Vec::new();
    while i < local.len() {
        let c = local[i];
        if c == '"' && depth > 0 {
            let end = skip_string(local, i + 1).min(local.len());
            out.push(SemToken {
                span: [base + i, base + end],
                kind: SemKind::String,
            });
            i = end;
            continue;
        }
        if c == '{' {
            depth += 1;
            arms.push(false);
            i += 1;
            continue;
        }
        if c == '}' {
            depth = depth.saturating_sub(1);
            arms.pop();
            i += 1;
            continue;
        }
        if depth == 0 {
            i += 1;
            continue;
        }
        if c == '-' && local.get(i + 1) == Some(&'>') {
            if let Some(last) = arms.last_mut() {
                *last = true;
            }
            i += 2;
            continue;
        }
        if c == '[' && arms.last().copied().unwrap_or(false) {
            let mut j = i + 1;
            while j < local.len() && local[j] != ']' && local[j] != '\n' && local[j] != '\r' {
                j += 1;
            }
            if j < local.len() && local[j] == ']' {
                if j > i + 1 {
                    let text: String = local[i + 1..j].iter().collect();
                    out.push(SemToken {
                        span: [base + i + 1, base + j],
                        kind: if is_number_literal(&text) {
                            SemKind::Number
                        } else {
                            SemKind::EnumMember
                        },
                    });
                }
                i = j + 1;
                continue;
            }
            i += 1;
            continue;
        }
        if c.is_ascii_digit() {
            let prev = if i > 0 { Some(local[i - 1]) } else { None };
            let prev_is_ident = prev.map_or(false, |p| is_ident_char(p) && p != '-');
            let dash_ok = prev == Some('-')
                && (i < 2 || !is_ident_char(local[i - 2]) || local[i - 2] == '{' || local[i - 2] == '(');
            if !prev_is_ident && (prev != Some('-') || dash_ok) {
                let start = if prev == Some('-') && dash_ok { i - 1 } else { i };
                let mut j = i;
                while j < local.len() && local[j].is_ascii_digit() {
                    j += 1;
                }
                if local.get(j) == Some(&'.') && local.get(j + 1).map_or(false, |n| n.is_ascii_digit()) {
                    j += 1;
                    while j < local.len() && local[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                let next_is_ident = local.get(j).map_or(false, |&n| is_ident_char(n) && n != '-');
                if !next_is_ident {
                    out.push(SemToken {
                        span: [base + start, base + j],
                        kind: SemKind::Number,
                    });
                    i = j;
                    continue;
                }
            }
        }
        i += 1;
    }
}

/// The semantic tokens of an FTL document: comments (per line), message and
/// term ids and their references, attribute names, `$variables`, function
/// names, and the string, number and variant-key literals inside placeables.
/// Sorted and non-overlapping; every token lies on one line.
pub fn semantic_tokens(doc: &FluentDoc) -> Vec<SemToken> {
    let mut out: Vec<SemToken> = Vec::new();
    for entry in &doc.entries {
        let span = [entry.span[0] as usize, entry.span[1] as usize];
        match entry.kind.as_str() {
            "comment" => {
                for line in line_spans(&doc.chars, span) {
                    let text: String = doc.chars[line[0]..line[1]].iter().collect();
                    if !text.trim().is_empty() {
                        out.push(SemToken {
                            span: line,
                            kind: SemKind::Comment,
                        });
                    }
                }
            }
            "message" => {
                if let (Some(id), Some(id_span)) = (&entry.id, entry.id_span) {
                    out.push(SemToken {
                        span: [id_span[0] as usize, id_span[1] as usize],
                        kind: if id.starts_with('-') {
                            SemKind::EnumMember
                        } else {
                            SemKind::Function
                        },
                    });
                }
                if let Some(attributes) = &entry.attributes {
                    for attr in attributes {
                        out.push(SemToken {
                            span: [attr.name_span[0] as usize, attr.name_span[1] as usize],
                            kind: SemKind::Property,
                        });
                    }
                }
                let local: Vec<char> = entry.text.chars().collect();
                placeable_literal_tokens(span[0], &local, &mut out);
            }
            _ => {}
        }
    }
    for reference in &doc.refs {
        let (span, kind) = match reference.kind {
            RefKind::Message => (reference.span, SemKind::Function),
            RefKind::Term => (reference.span, SemKind::EnumMember),
            RefKind::Attribute => (reference.span, SemKind::Property),
            RefKind::Variable => {
                let start = if reference.span[0] > 0
                    && doc.chars.get(reference.span[0] - 1) == Some(&'$')
                {
                    reference.span[0] - 1
                } else {
                    reference.span[0]
                };
                ([start, reference.span[1]], SemKind::Variable)
            }
            RefKind::Function => (reference.span, SemKind::Keyword),
        };
        out.push(SemToken { span, kind });
    }
    normalize_tokens(out)
}

/// Split a span into per-line spans (code-point offsets, line breaks
/// excluded).
fn line_spans(chars: &[char], span: Span) -> Vec<Span> {
    let mut out = Vec::new();
    let mut start = span[0];
    let mut i = span[0];
    while i < span[1] {
        match chars[i] {
            '\n' => {
                if i > start {
                    out.push([start, i]);
                }
                start = i + 1;
            }
            '\r' => {
                if i > start {
                    out.push([start, i]);
                }
                if chars.get(i + 1) == Some(&'\n') && i + 1 < span[1] {
                    i += 1;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if span[1] > start {
        out.push([start, span[1]]);
    }
    out
}

/// Sort tokens by start and drop empty or overlapping ones, so the server
/// can emit them as a flat LSP `data` array.
fn normalize_tokens(mut tokens: Vec<SemToken>) -> Vec<SemToken> {
    tokens.sort_by_key(|t| (t.span[0], t.span[1]));
    let mut out: Vec<SemToken> = Vec::new();
    let mut last_end = 0usize;
    for token in tokens {
        if token.span[1] <= token.span[0] || token.span[0] < last_end {
            continue;
        }
        last_end = token.span[1];
        out.push(token);
    }
    out
}

// --- MessageFormat 2 documents -------------------------------------------------

/// The token kinds the MF2 scanner records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mf2RefKind {
    /// `$name`.
    Variable,
    /// `:name` inside a placeholder.
    Function,
    /// `.input`, `.local` or `.match` (the name excludes the dot).
    Keyword,
    /// A markup name (`{#b}`, `{/b}`, `{#b/}`).
    Markup,
    /// A quoted literal (`|…|`).
    String,
    /// A variant key (`*` or a literal key before `{{`).
    Variant,
    /// A number literal.
    Number,
}

/// One MF2 reference token. `span` covers the name in code-point offsets
/// (for variables and functions it excludes the `$` / `:` sigil; for
/// keywords it includes the dot; for strings the whole `|…|`; for markup
/// the name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mf2Ref {
    pub kind: Mf2RefKind,
    pub name: String,
    pub span: Span,
}

/// A scanned MF2 resource: the source as code points and its tokens.
#[derive(Debug, Clone)]
pub struct Mf2Doc {
    pub chars: Vec<char>,
    pub refs: Vec<Mf2Ref>,
}

fn mf2_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn scan_mf2(chars: &[char]) -> Vec<Mf2Ref> {
    let mut refs: Vec<Mf2Ref> = Vec::new();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut in_match = false;
    while i < chars.len() {
        let c = chars[i];
        let line_start = i == 0 || matches!(chars[i - 1], '\n' | '\r');
        if line_start && in_match {
            // Variant keys: `* {{…}}` or `key {{…}}` at the start of a line.
            let mut j = i;
            while j < chars.len() && matches!(chars[j], ' ' | '\t') {
                j += 1;
            }
            if j < chars.len() && chars[j] == '*' && chars.get(j + 1).map_or(true, |&n| matches!(n, ' ' | '\t' | '{' | '\n' | '\r')) {
                refs.push(Mf2Ref {
                    kind: Mf2RefKind::Variant,
                    name: "*".to_string(),
                    span: [j, j + 1],
                });
                i = j + 1;
                continue;
            }
            let mut k = j;
            while k < chars.len()
                && !matches!(chars[k], ' ' | '\t' | '\n' | '\r' | '{' | '}' | '|')
            {
                k += 1;
            }
            if k > j {
                let mut m = k;
                while m < chars.len() && matches!(chars[m], ' ' | '\t') {
                    m += 1;
                }
                if chars.get(m) == Some(&'{') {
                    let name: String = chars[j..k].iter().collect();
                    refs.push(Mf2Ref {
                        kind: Mf2RefKind::Variant,
                        name,
                        span: [j, k],
                    });
                    i = k;
                    continue;
                }
            }
        }
        if c == '|' {
            // A quoted literal: `|…|` with backslash escapes.
            let mut j = i + 1;
            while j < chars.len() {
                match chars[j] {
                    '\\' => j += 2,
                    '|' => {
                        j += 1;
                        break;
                    }
                    _ => j += 1,
                }
            }
            let j = j.min(chars.len());
            refs.push(Mf2Ref {
                kind: Mf2RefKind::String,
                name: chars[i..j].iter().collect(),
                span: [i, j],
            });
            i = j;
            continue;
        }
        if c == '.' && chars.get(i + 1).map_or(false, |&n| mf2_ident_start(n)) {
            let mut j = i + 2;
            while j < chars.len() && is_ident_char(chars[j]) {
                j += 1;
            }
            let name: String = chars[i + 1..j].iter().collect();
            if matches!(name.as_str(), "input" | "local" | "match")
                && (i == 0 || !is_ident_char(chars[i - 1]))
            {
                if name == "match" {
                    in_match = true;
                }
                refs.push(Mf2Ref {
                    kind: Mf2RefKind::Keyword,
                    name,
                    span: [i, j],
                });
                i = j;
                continue;
            }
        }
        if c == '$' && chars.get(i + 1).map_or(false, |&n| mf2_ident_start(n)) {
            let mut j = i + 2;
            while j < chars.len() && is_ident_char(chars[j]) {
                j += 1;
            }
            refs.push(Mf2Ref {
                kind: Mf2RefKind::Variable,
                name: chars[i + 1..j].iter().collect(),
                span: [i + 1, j],
            });
            i = j;
            continue;
        }
        if c == ':' && depth > 0 && chars.get(i + 1).map_or(false, |&n| mf2_ident_start(n)) {
            let mut j = i + 2;
            while j < chars.len() && is_ident_char(chars[j]) {
                j += 1;
            }
            refs.push(Mf2Ref {
                kind: Mf2RefKind::Function,
                name: chars[i + 1..j].iter().collect(),
                span: [i + 1, j],
            });
            i = j;
            continue;
        }
        if c == '{' {
            depth += 1;
            let j = i + 1;
            if matches!(chars.get(j), Some('#') | Some('/')) {
                let mut k = j + 1;
                if chars.get(k).map_or(false, |&n| mf2_ident_start(n)) {
                    let start = k;
                    while k < chars.len() && is_ident_char(chars[k]) {
                        k += 1;
                    }
                    refs.push(Mf2Ref {
                        kind: Mf2RefKind::Markup,
                        name: chars[start..k].iter().collect(),
                        span: [start, k],
                    });
                }
            }
            i += 1;
            continue;
        }
        if c == '}' {
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if c.is_ascii_digit() && depth > 0 {
            let prev_is_ident = i > 0 && is_ident_char(chars[i - 1]);
            if !prev_is_ident {
                let mut j = i;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                }
                if chars.get(j) == Some(&'.') && chars.get(j + 1).map_or(false, |n| n.is_ascii_digit()) {
                    j += 1;
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                if !chars.get(j).map_or(false, |&n| is_ident_char(n)) {
                    refs.push(Mf2Ref {
                        kind: Mf2RefKind::Number,
                        name: chars[i..j].iter().collect(),
                        span: [i, j],
                    });
                    i = j;
                    continue;
                }
            }
        }
        i += 1;
    }
    refs.sort_by_key(|r| (r.span[0], r.span[1]));
    refs
}

impl Mf2Doc {
    pub fn new(text: &str) -> Mf2Doc {
        let chars: Vec<char> = text.chars().collect();
        let refs = scan_mf2(&chars);
        Mf2Doc { chars, refs }
    }

    /// The `$variable` under a code-point offset (its `$` sigil selects it
    /// too), as an index into [`Mf2Doc::refs`].
    pub fn variable_at(&self, offset: usize) -> Option<usize> {
        self.refs.iter().position(|r| {
            r.kind == Mf2RefKind::Variable
                && (contains(r.span, offset)
                    || (r.span[0] > 0 && offset + 1 == r.span[0] && self.chars[r.span[0] - 1] == '$'))
        })
    }

    /// The semantic tokens of an MF2 resource.
    pub fn semantic_tokens(&self) -> Vec<SemToken> {
        let mut out = Vec::new();
        for r in &self.refs {
            let (span, kind) = match r.kind {
                Mf2RefKind::Variable => ([r.span[0].saturating_sub(1), r.span[1]], SemKind::Variable),
                Mf2RefKind::Function => ([r.span[0].saturating_sub(1), r.span[1]], SemKind::Keyword),
                Mf2RefKind::Keyword => (r.span, SemKind::Keyword),
                Mf2RefKind::Markup => (r.span, SemKind::Property),
                Mf2RefKind::String => (r.span, SemKind::String),
                Mf2RefKind::Variant => (
                    r.span,
                    if is_number_literal(&r.name) && r.name != "*" {
                        SemKind::Number
                    } else {
                        SemKind::EnumMember
                    },
                ),
                Mf2RefKind::Number => (r.span, SemKind::Number),
            };
            out.push(SemToken { span, kind });
        }
        normalize_tokens(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(doc: &FluentDoc) -> Vec<(RefKind, String, Option<String>)> {
        doc.refs
            .iter()
            .map(|r| (r.kind, r.name.clone(), r.base.clone()))
            .collect()
    }

    #[test]
    fn the_scanner_finds_message_term_attribute_variable_and_function_references() {
        let source = "a = Hello { $name }, see { other } and { -brand } or { msg.attr } and { -t.x(k: \"v\") } { NUMBER($n) } { FOO(bar, $x) }\n";
        let doc = FluentDoc::new(source);
        let found = kinds(&doc);
        assert_eq!(
            found,
            vec![
                (RefKind::Variable, "name".into(), None),
                (RefKind::Message, "other".into(), None),
                (RefKind::Term, "-brand".into(), None),
                (RefKind::Message, "msg".into(), None),
                (RefKind::Attribute, "attr".into(), Some("msg".into())),
                (RefKind::Term, "-t".into(), None),
                (RefKind::Attribute, "x".into(), Some("-t".into())),
                (RefKind::Function, "NUMBER".into(), None),
                (RefKind::Variable, "n".into(), None),
                (RefKind::Function, "FOO".into(), None),
                (RefKind::Message, "bar".into(), None),
                (RefKind::Variable, "x".into(), None),
            ]
        );
        // Spans slice the source back to the token text.
        for r in &doc.refs {
            let text: String = doc.chars[r.span[0]..r.span[1]].iter().collect();
            match r.kind {
                RefKind::Variable => assert_eq!(format!("${text}"), format!("${}", r.name)),
                RefKind::Attribute => assert_eq!(text, r.name),
                _ => assert_eq!(text, r.name),
            }
        }
    }

    #[test]
    fn the_scanner_skips_text_strings_variant_keys_and_argument_names() {
        let source = "a = text foo.bar { \"quoted foo\" } { $n ->\n    [one] One { item }\n   *[other] Other { -term(gender: \"female\") }\n}\n";
        let doc = FluentDoc::new(source);
        let found = kinds(&doc);
        assert_eq!(
            found,
            vec![
                (RefKind::Variable, "n".into(), None),
                (RefKind::Message, "item".into(), None),
                (RefKind::Term, "-term".into(), None),
            ]
        );
    }

    #[test]
    fn positions_map_between_code_points_and_utf16_columns() {
        let chars: Vec<char> = "a😀b\r\nnext\rthird\n".chars().collect();
        let index = LineIndex::new(&chars);
        // 😀 is 1 code point, 2 UTF-16 units.
        assert_eq!(index.position(&chars, 0), (0, 0));
        assert_eq!(index.position(&chars, 2), (0, 3));
        assert_eq!(index.position(&chars, 5), (1, 0));
        assert_eq!(index.position(&chars, 10), (2, 0));
        assert_eq!(index.offset(&chars, 0, 3), 2);
        assert_eq!(index.offset(&chars, 0, 2), 1, "mid-surrogate clamps before");
        assert_eq!(index.offset(&chars, 0, 99), 3, "clamps to the line content");
        assert_eq!(index.offset(&chars, 1, 0), 5);
        assert_eq!(index.offset(&chars, 9, 0), chars.len());
    }

    #[test]
    fn diagnostics_narrow_to_the_named_id_or_attribute() {
        let source = "hello = ok\n???\nbroken = { }\nempty =\nattr = ok\n    .label = fine\n    .oops = { }\n";
        let doc = FluentDoc::new(source);
        let diags = diagnostics(&doc);
        let by_message: HashMap<&str, &Diag> =
            diags.iter().map(|d| (d.message.as_str(), d)).collect();
        let junk = by_message["junk line \"???\""];
        assert_eq!(junk.span, [11, 14], "the junk line without its line break");
        let broken = by_message["broken value on broken"];
        let id_text: String = doc.chars[broken.span[0]..broken.span[1]].iter().collect();
        assert_eq!(id_text, "broken");
        let oops = by_message["broken attribute .oops on attr"];
        let attr_text: String = doc.chars[oops.span[0]..oops.span[1]].iter().collect();
        assert_eq!(attr_text, "oops");
        assert!(diags.iter().any(|d| d.message == "no value on empty"));
    }

    #[test]
    fn hover_renders_the_signature_and_the_comment_above() {
        let source = "# Greeting\n# shown on the home page\n\n# not attached\n\n# The greeting.\n# Second line.\ngreeting = Hello, { $name }!\n    .label = Greeting label\n";
        let doc = FluentDoc::new(source);
        let index = doc.find_entry("greeting").unwrap();
        let hover = entry_hover(&doc, index);
        assert!(hover.contains("```fluent\ngreeting = Hello, { $name }!\n    .label = Greeting label\n```"), "{hover}");
        assert!(hover.contains("**message** `greeting`"), "{hover}");
        assert!(hover.contains("\n\nThe greeting.\nSecond line."), "{hover}");
        assert!(!hover.contains("not attached"), "{hover}");
        let attr = attribute_hover(&doc, index, 0);
        assert!(attr.contains("```fluent\n.label = Greeting label\n```"), "{attr}");
        assert!(attr.contains("**attribute** `.label` of message `greeting`"), "{attr}");
        assert!(attr.contains("The greeting."), "{attr}");
    }

    #[test]
    fn hover_handles_a_value_on_the_next_line_and_terms() {
        let source = "## Group docs\n-term = Value\n    .gender =\n        masculine\n";
        let doc = FluentDoc::new(source);
        let index = doc.find_entry("-term").unwrap();
        let hover = entry_hover(&doc, index);
        assert!(hover.contains("**term** `-term`"), "{hover}");
        assert!(hover.contains("Group docs"), "{hover}");
        assert!(hover.contains(".gender = masculine"), "{hover}");
    }

    #[test]
    fn symbol_lookup_covers_definitions_attributes_and_references() {
        let source = "foo = Hello { bar } { $v } { foo.attr }\n    .attr = x\n";
        let doc = FluentDoc::new(source);
        assert_eq!(doc.symbol_at(0), Some(Symbol::Definition { entry: 0 }));
        assert_eq!(doc.symbol_at(1), Some(Symbol::Definition { entry: 0 }));
        let bar = doc.text.find("{ bar }").unwrap() + 2;
        let bar_char = doc.text[..bar].chars().count();
        assert_eq!(doc.symbol_at(bar_char), Some(Symbol::Reference(0)));
        let attr_def = doc.text.find(".attr =").unwrap() + 1;
        let attr_def_char = doc.text[..attr_def].chars().count();
        assert_eq!(
            doc.symbol_at(attr_def_char),
            Some(Symbol::AttributeDefinition { entry: 0, attribute: 0 })
        );
        // The `$` sigil selects the variable.
        let dollar = doc.text.find('$').unwrap();
        let dollar_char = doc.text[..dollar].chars().count();
        assert!(matches!(doc.symbol_at(dollar_char), Some(Symbol::Reference(_))));
        assert_eq!(doc.symbol_at(doc.chars.len() - 1), None);
    }

    #[test]
    fn reference_diagnostics_report_undefined_ids_and_attributes() {
        let source = "a = { b } { -t } { c } { a.missing }\n    .attr = x\n";
        let doc = FluentDoc::new(source);
        let mut defs = Definitions::default();
        defs.add(&doc);
        let diags = reference_diagnostics(&doc, &defs);
        let summary: Vec<(&str, String)> = diags
            .iter()
            .map(|d| (d.code, d.message.clone()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("undefined-message", "undefined message \"b\"".to_string()),
                ("undefined-term", "undefined term \"-t\"".to_string()),
                ("undefined-message", "undefined message \"c\"".to_string()),
                (
                    "undefined-attribute",
                    "message \"a\" has no attribute .missing".to_string()
                ),
            ]
        );
    }

    #[test]
    fn duplicate_ids_are_warnings_pointing_at_the_second_definition() {
        let doc = FluentDoc::new("a = one\na = two\n");
        let diags = duplicate_id_diagnostics(&doc);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "duplicate-id");
        assert_eq!(diags[0].severity, 2);
        assert_eq!(diags[0].span, [8, 9]);
    }

    #[test]
    fn nested_placeables_are_scanned() {
        let doc = FluentDoc::new("m = Hi { { $x } } and { y }\n");
        let names: Vec<&str> = doc.refs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["x", "y"]);
    }

    fn offset_after(source: &str, needle: &str) -> usize {
        let byte = source.find(needle).unwrap_or_else(|| panic!("{needle:?} not in {source:?}")) + needle.len();
        source[..byte].chars().count()
    }

    #[test]
    fn completion_context_classifies_references_sigils_attributes_and_call_arguments() {
        let source = "a = { greeting } { -brand } { $name } { msg.attr } { NUMBER($n, locale: \"en\") }\n";
        let chars: Vec<char> = source.chars().collect();
        // Right after `{ ` before `greeting`: a plain reference.
        let offset = offset_after(source, "{ ");
        let context = completion_context(&chars, offset).unwrap();
        assert_eq!(context.kind, CompletionKind::Reference { prefix: String::new() });
        assert_eq!(context.start, offset);
        // Typing a prefix.
        let offset = offset_after(source, "{ gr");
        let context = completion_context(&chars, offset).unwrap();
        assert_eq!(context.kind, CompletionKind::Reference { prefix: "gr".to_string() });
        assert_eq!(context.start, offset_after(source, "{ gr") - 2);
        // After `-`.
        let offset = offset_after(source, "{ -b");
        let context = completion_context(&chars, offset).unwrap();
        assert_eq!(context.kind, CompletionKind::Term { prefix: "b".to_string() });
        assert_eq!(context.start, offset_after(source, "{ -b") - 2);
        // After `$`.
        let offset = offset_after(source, "{ $na");
        let context = completion_context(&chars, offset).unwrap();
        assert_eq!(context.kind, CompletionKind::Variable { prefix: "na".to_string() });
        assert_eq!(context.start, offset_after(source, "{ $na") - 3);
        // After `msg.`.
        let offset = offset_after(source, "{ msg.");
        let context = completion_context(&chars, offset).unwrap();
        assert_eq!(
            context.kind,
            CompletionKind::Attribute { base: "msg".to_string(), prefix: String::new() }
        );
        let offset = offset_after(source, "{ msg.at");
        let context = completion_context(&chars, offset).unwrap();
        assert_eq!(
            context.kind,
            CompletionKind::Attribute { base: "msg".to_string(), prefix: "at".to_string() }
        );
        // At the start of a call argument: the function's options.
        let offset = offset_after(source, "NUMBER($n, ");
        let context = completion_context(&chars, offset).unwrap();
        assert_eq!(
            context.kind,
            CompletionKind::FunctionOption { function: "NUMBER".to_string(), prefix: String::new() }
        );
        let offset = offset_after(source, "NUMBER($n, lo");
        let context = completion_context(&chars, offset).unwrap();
        assert_eq!(
            context.kind,
            CompletionKind::FunctionOption { function: "NUMBER".to_string(), prefix: "lo".to_string() }
        );
        // Inside the string value: no completion.
        assert_eq!(completion_context(&chars, offset_after(source, "locale: \"e")), None);
        // Outside a placeable: no completion.
        assert_eq!(completion_context(&chars, offset_after(source, "a = ")), None);
    }

    #[test]
    fn call_site_at_tracks_the_argument_and_the_named_option() {
        let source = "a = { NUMBER($n, style: \"percent\", locale: \"en\") } { DATETIME($d, dateStyle: \"medium\") } { plain }\n";
        let chars: Vec<char> = source.chars().collect();
        let site = call_site_at(&chars, offset_after(source, "NUMBER(")).unwrap();
        assert_eq!(site.function, "NUMBER");
        assert_eq!(site.active_parameter, 0);
        assert_eq!(site.active_option, None);
        let site = call_site_at(&chars, offset_after(source, "NUMBER($n, ")).unwrap();
        assert_eq!(site.active_parameter, 1);
        assert_eq!(site.active_option, None);
        let site = call_site_at(&chars, offset_after(source, "style: \"per")).unwrap();
        assert_eq!(site.active_parameter, 1);
        assert_eq!(site.active_option.as_deref(), Some("style"));
        let site = call_site_at(&chars, offset_after(source, "style: \"percent\", ")).unwrap();
        assert_eq!(site.active_parameter, 2);
        assert_eq!(site.active_option, None);
        let site = call_site_at(&chars, offset_after(source, "DATETIME($d, dateStyle: \"med")).unwrap();
        assert_eq!(site.function, "DATETIME");
        assert_eq!(site.active_option.as_deref(), Some("dateStyle"));
        assert_eq!(call_site_at(&chars, offset_after(source, "{ plain ")), None);
        assert_eq!(call_site_at(&chars, offset_after(source, "a = ")), None);
    }

    #[test]
    fn function_signatures_cover_the_builtins() {
        let number = function_sig("NUMBER").unwrap();
        assert_eq!(signature_label(number), {
            let mut expected = "NUMBER(value".to_string();
            for (name, _) in number.options {
                expected.push_str(", ");
                expected.push_str(name);
                expected.push(':');
            }
            expected.push(')');
            expected
        });
        assert!(number.options.iter().any(|(name, _)| *name == "locale"));
        assert!(number.options.iter().any(|(name, _)| *name == "signDisplay"));
        let datetime = function_sig("DATETIME").unwrap();
        assert!(datetime.options.iter().any(|(name, _)| *name == "dateStyle"));
        assert!(datetime.options.iter().any(|(name, _)| *name == "timeZoneName"));
        assert!(function_sig("LIST").unwrap().options.iter().any(|(name, _)| *name == "conj"));
        assert!(function_sig("SPELLOUT").unwrap().options.iter().any(|(name, _)| *name == "ruleset"));
        assert!(function_sig("ORDINAL").is_some());
        assert!(function_sig("FOO").is_none());
        let hover = function_hover("NUMBER");
        assert!(hover.contains("**built-in function** `NUMBER`"), "{hover}");
        assert!(hover.contains("Intl.NumberFormat"), "{hover}");
    }

    fn token_texts(doc: &FluentDoc, tokens: &[SemToken]) -> Vec<(String, SemKind)> {
        tokens
            .iter()
            .map(|t| (doc.chars[t.span[0]..t.span[1]].iter().collect(), t.kind))
            .collect()
    }

    #[test]
    fn semantic_tokens_cover_comments_ids_refs_and_placeable_literals() {
        let source = "# Greeting\nmsg = Hi { $name } { -term } { other.attr } { NUMBER($name, style: \"percent\") }\n    .attr = x\npick = { $n ->\n    [one] One { 5 }\n   *[other] Other\n}\n";
        let doc = FluentDoc::new(source);
        let tokens = semantic_tokens(&doc);
        let texts = token_texts(&doc, &tokens);
        assert!(texts.contains(&("# Greeting".to_string(), SemKind::Comment)), "{texts:?}");
        assert!(texts.contains(&("msg".to_string(), SemKind::Function)), "{texts:?}");
        assert!(texts.contains(&("attr".to_string(), SemKind::Property)), "{texts:?}");
        assert!(texts.contains(&("$name".to_string(), SemKind::Variable)), "{texts:?}");
        assert!(texts.contains(&("-term".to_string(), SemKind::EnumMember)), "{texts:?}");
        assert!(texts.contains(&("other".to_string(), SemKind::Function)), "{texts:?}");
        assert!(texts.contains(&("NUMBER".to_string(), SemKind::Keyword)), "{texts:?}");
        assert!(texts.contains(&("\"percent\"".to_string(), SemKind::String)), "{texts:?}");
        assert!(texts.contains(&("one".to_string(), SemKind::EnumMember)), "{texts:?}");
        assert!(texts.contains(&("5".to_string(), SemKind::Number)), "{texts:?}");
        assert!(texts.contains(&("other".to_string(), SemKind::EnumMember)), "{texts:?}");
        // Sorted and non-overlapping.
        let mut last_end = 0usize;
        for token in &tokens {
            assert!(token.span[0] >= last_end, "overlap at {token:?}");
            assert!(token.span[1] > token.span[0]);
            last_end = token.span[1];
        }
        // Numeric variant keys are numbers.
        let pick = FluentDoc::new("p = { $n ->\n    [-1] Neg\n   *[other] Other\n}\n");
        let texts = token_texts(&pick, &semantic_tokens(&pick));
        assert!(texts.contains(&("-1".to_string(), SemKind::Number)), "{texts:?}");
    }

    #[test]
    fn the_mf2_scanner_finds_declarations_selectors_functions_markup_and_keys() {
        let source = ".input {$count :number}\n.local $label = {|{$count} items|}\n.match $count\none {{One {#b}item{/b}}}\n* {{Many}}\n";
        let doc = Mf2Doc::new(source);
        let refs: Vec<(Mf2RefKind, String)> = doc
            .refs
            .iter()
            .map(|r| (r.kind, r.name.clone()))
            .collect();
        assert!(refs.contains(&(Mf2RefKind::Keyword, "input".to_string())), "{refs:?}");
        assert!(refs.contains(&(Mf2RefKind::Keyword, "local".to_string())));
        assert!(refs.contains(&(Mf2RefKind::Keyword, "match".to_string())));
        assert!(refs.contains(&(Mf2RefKind::Function, "number".to_string())));
        assert!(refs.contains(&(Mf2RefKind::Variable, "count".to_string())));
        assert!(refs.contains(&(Mf2RefKind::Variable, "label".to_string())));
        assert!(refs.contains(&(Mf2RefKind::Markup, "b".to_string())));
        assert!(refs.contains(&(Mf2RefKind::Variant, "one".to_string())));
        assert!(refs.contains(&(Mf2RefKind::Variant, "*".to_string())));
        assert!(refs.iter().any(|(kind, _)| *kind == Mf2RefKind::String), "{refs:?}");
        // Spans slice the source back to the token text.
        for r in &doc.refs {
            let text: String = doc.chars[r.span[0]..r.span[1]].iter().collect();
            match r.kind {
                Mf2RefKind::Keyword => assert_eq!(text, format!(".{}", r.name), "{r:?}"),
                Mf2RefKind::Markup | Mf2RefKind::Variant => {
                    assert_eq!(text, r.name, "{r:?}")
                }
                _ => assert!(text.contains(&r.name), "{r:?} {text:?}"),
            }
        }
        // The variable under the cursor, and its `$` sigil.
        let at = offset_after(source, ".input {");
        assert!(doc.variable_at(at).is_some());
        assert!(doc.variable_at(source.find(":number").unwrap()).is_none());
        // Semantic tokens: keywords, variables, functions, keys.
        let tokens = doc.semantic_tokens();
        let texts: Vec<(String, SemKind)> = tokens
            .iter()
            .map(|t| (doc.chars[t.span[0]..t.span[1]].iter().collect(), t.kind))
            .collect();
        assert!(texts.contains(&(".input".to_string(), SemKind::Keyword)), "{texts:?}");
        assert!(texts.contains(&(".match".to_string(), SemKind::Keyword)));
        assert!(texts.contains(&(":number".to_string(), SemKind::Keyword)));
        assert!(texts.contains(&("$count".to_string(), SemKind::Variable)));
        assert!(texts.contains(&("one".to_string(), SemKind::EnumMember)));
        assert!(texts.contains(&("*".to_string(), SemKind::EnumMember)));
    }
}
