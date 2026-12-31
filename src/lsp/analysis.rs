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

fn is_ident_char(c: char) -> bool {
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
    let summary = match name {
        "NUMBER" => Some(
            "Built-in: formats a number argument with the Intl.NumberFormat option subset (`locale`, fraction/significant digits, `useGrouping`, `signDisplay`, `style` + `currency`/`unit`, `notation` + `compactDisplay`, `numberingSystem`).",
        ),
        "DATETIME" => Some(
            "Built-in: formats an ISO-8601 date or date-time through the locale's CLDR date patterns (options: `locale`, `dateStyle`, `timeStyle`, component options, `hour12`/`hourCycle`, `timeZoneName`, `timeZone`).",
        ),
        "SPELLOUT" => Some("Built-in: spells a number out in words (`locale` selects the language)."),
        "ORDINAL" => Some("Built-in: formats a number as an ordinal (`locale` selects the language)."),
        "LIST" => Some(
            "Built-in: joins a comma-separated list with the locale's list pattern (options: `locale`, `conj`, `style`).",
        ),
        _ => None,
    };
    match summary {
        Some(text) => format!(
            "{}\n\n**built-in function** `{name}`\n\n{text}",
            code_block(&[format!("{name}(…)")])
        ),
        None => format!(
            "{}\n\n**function** `{name}`\n\nA function reference (not one of the engine's built-ins: the host registers it).",
            code_block(&[format!("{name}(…)")])
        ),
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
}
