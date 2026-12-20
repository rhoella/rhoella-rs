//! The concrete syntax tree (rhoella/rhoella#271): a lossless,
//! span-carrying view of an FTL resource. Every character of the source
//! belongs to exactly one node:
//!
//! * `comment` — a `#` comment line (trivia)
//! * `blank` — a whitespace-only line outside a message block (trivia)
//! * `message` — a message (or term) block: its id line, continuation
//!   lines, attribute lines and interior blank lines
//! * `junk` — any line the parser does not take
//!
//! Spans are `[start, stop)` code-point offsets into the source; line
//! and column are 1-based (columns in code points). `print` concatenates
//! the nodes' slices — the round-trip: parse -> print -> parse is
//! identical.
//!
//! [`CstStream`] is the incremental parser: `feed(chunk)` returns the
//! nodes that have become stable (a chunk boundary never splits a node,
//! whatever the split point), and `finish` returns the rest. The entries
//! of the concatenated feeds equal `parse(source)`.
//!
//! [`diagnostics`] is the first consumer of the spans: the parser's
//! error records with line/column and the node's span.

use serde::{Deserialize, Serialize};

use crate::Bundle;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CstAttribute {
    pub name: String,
    pub name_span: [u32; 2],
    pub span: [u32; 2],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CstEntry {
    pub kind: String,
    pub span: [u32; 2],
    pub line: u32,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_span: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributes: Option<Vec<CstAttribute>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CstDiagnostic {
    #[serde(rename = "type")]
    pub kind: String,
    pub message: String,
    pub line: u32,
    pub column: u32,
    pub span: [u32; 2],
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | '\0')
}

fn is_blank(text: &[char]) -> bool {
    text.iter().all(|&c| is_ws(c))
}

fn strip_bounds(text: &[char]) -> (usize, usize) {
    let mut a = 0usize;
    let mut b = text.len();
    while a < b && is_ws(text[a]) {
        a += 1;
    }
    while b > a && is_ws(text[b - 1]) {
        b -= 1;
    }
    (a, b)
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// The ID line: `(-?[A-Za-z][A-Za-z0-9_-]*)[ \t]*=[ \t]?(.*)`.
fn id_line(text: &[char]) -> Option<(String, String)> {
    let n = text.len();
    let mut i = 0usize;
    if i < n && text[i] == '-' {
        i += 1;
    }
    if i >= n || !text[i].is_ascii_alphabetic() {
        return None;
    }
    i += 1;
    while i < n && (text[i].is_ascii_alphanumeric() || text[i] == '_' || text[i] == '-') {
        i += 1;
    }
    let id: String = text[..i].iter().collect();
    while i < n && (text[i] == ' ' || text[i] == '\t') {
        i += 1;
    }
    if i >= n || text[i] != '=' {
        return None;
    }
    i += 1;
    if i < n && (text[i] == ' ' || text[i] == '\t') {
        i += 1;
    }
    let rest: String = text[i..].iter().collect();
    Some((id, rest))
}

/// The attribute line (matched against the stripped content):
/// `\.([A-Za-z][A-Za-z0-9_-]*)[ \t]*=[ \t]?(.*)`.
fn attr_line(stripped: &[char]) -> Option<(String, String)> {
    let n = stripped.len();
    if n == 0 || stripped[0] != '.' {
        return None;
    }
    let mut i = 1usize;
    if i >= n || !stripped[i].is_ascii_alphabetic() {
        return None;
    }
    i += 1;
    while i < n && (stripped[i].is_ascii_alphanumeric() || stripped[i] == '_' || stripped[i] == '-') {
        i += 1;
    }
    let name: String = stripped[1..i].iter().collect();
    while i < n && (stripped[i] == ' ' || stripped[i] == '\t') {
        i += 1;
    }
    if i >= n || stripped[i] != '=' {
        return None;
    }
    i += 1;
    if i < n && (stripped[i] == ' ' || stripped[i] == '\t') {
        i += 1;
    }
    let rest: String = stripped[i..].iter().collect();
    Some((name, rest))
}

fn scan_lines(chars: &[char]) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    let len = chars.len();
    let mut pos = 0usize;
    while pos < len {
        let mut nl: Option<usize> = None;
        let mut cr: Option<usize> = None;
        for (i, &c) in chars.iter().enumerate().skip(pos) {
            if c == '\n' {
                nl = Some(i);
                break;
            }
            if c == '\r' && cr.is_none() {
                cr = Some(i);
            }
        }
        if nl.is_none() && cr.is_none() {
            lines.push((pos, len));
            break;
        }
        match (cr, nl) {
            (Some(c), Some(n)) if c < n => {
                let stop = if c + 1 < len && chars[c + 1] == '\n' { c + 2 } else { c + 1 };
                lines.push((pos, stop));
                pos = stop;
            }
            (Some(c), None) => {
                let stop = if c + 1 < len && chars[c + 1] == '\n' { c + 2 } else { c + 1 };
                lines.push((pos, stop));
                pos = stop;
            }
            (_, Some(n)) => {
                lines.push((pos, n + 1));
                pos = n + 1;
            }
            _ => unreachable!(),
        }
    }
    lines
}

fn slice(chars: &[char], a: usize, b: usize) -> String {
    chars[a..b].iter().collect()
}

fn line_text<'a>(chars: &'a [char], span: (usize, usize)) -> &'a [char] {
    // content without the terminator
    let (start, stop) = span;
    let mut end = stop;
    if end > start && chars[end - 1] == '\n' {
        end -= 1;
    }
    if end > start && chars[end - 1] == '\r' {
        end -= 1;
    }
    &chars[start..end]
}

struct AttrRecord {
    name: String,
    name_span: [u32; 2],
    start: usize,
    last_stop: usize,
    lines: Vec<String>,
}

struct Block {
    value: Vec<String>,
    attrs: Vec<AttrRecord>,
    current: Option<usize>,
}

impl Block {
    fn current_section(&mut self) -> Option<&mut Vec<String>> {
        match self.current {
            None => Some(&mut self.value),
            Some(i) => Some(&mut self.attrs[i].lines),
        }
    }

    fn unbalanced(&self) -> bool {
        let mut raw: Vec<String> = self.value.clone();
        for attr in &self.attrs {
            raw.extend(attr.lines.iter().cloned());
        }
        let joined = raw.join("\n");
        let mut open: i64 = 0;
        let mut in_string = false;
        for ch in joined.chars() {
            if in_string {
                if ch == '"' {
                    in_string = false;
                }
            } else if ch == '"' {
                in_string = true;
            } else if ch == '{' {
                open += 1;
            } else if ch == '}' {
                open -= 1;
            }
        }
        open > 0
    }
}

fn leaf(kind: &str, chars: &[char], span: (usize, usize), line_no: usize) -> CstEntry {
    CstEntry {
        kind: kind.to_string(),
        span: [span.0 as u32, span.1 as u32],
        line: line_no as u32,
        text: slice(chars, span.0, span.1),
        id: None,
        id_span: None,
        attributes: None,
    }
}

fn parse_block(
    chars: &[char],
    lines: &[(usize, usize)],
    index: usize,
    id: &str,
    rest: &str,
    entries: &mut Vec<CstEntry>,
) -> usize {
    let first = lines[index];
    let mut block = Block {
        value: vec![rest.to_string()],
        attrs: Vec::new(),
        current: None,
    };
    let mut i = index + 1;
    let n = lines.len();
    while i < n {
        let span = lines[i];
        let text_chars = line_text(chars, span);
        if id_line(text_chars).is_some() || text_chars.first() == Some(&'#') {
            break;
        }
        if is_blank(text_chars) {
            let mut j = i + 1;
            while j < n && is_blank(line_text(chars, lines[j])) {
                j += 1;
            }
            let continues = j < n
                && {
                    let next = line_text(chars, lines[j]);
                    next.first() == Some(&' ')
                        || next.first() == Some(&'\t')
                        || block.unbalanced()
                };
            if continues {
                for _ in i..j {
                    match block.current {
                        None => block.value.push(String::new()),
                        Some(k) => {
                            let last_stop = lines[j - 1].1;
                            block.attrs[k].lines.push(String::new());
                            if last_stop > block.attrs[k].last_stop {
                                block.attrs[k].last_stop = last_stop;
                            }
                        }
                    }
                }
                i = j;
                continue;
            }
            break;
        }
        let (sa, sb) = strip_bounds(text_chars);
        let stripped = &text_chars[sa..sb];
        let attr = if text_chars.first() == Some(&' ') || text_chars.first() == Some(&'\t') {
            attr_line(stripped)
        } else {
            None
        };
        if let Some((name, value_rest)) = attr {
            let name_start = (span.0 + sa + 1) as u32;
            let name_span = [name_start, name_start + name.chars().count() as u32];
            let existing = block.attrs.iter().position(|a| a.name == name);
            let idx = match existing {
                Some(k) => {
                    block.attrs[k].name_span = name_span;
                    block.attrs[k].start = span.0;
                    block.attrs[k].last_stop = span.1;
                    block.attrs[k].lines = vec![value_rest];
                    k
                }
                None => {
                    block.attrs.push(AttrRecord {
                        name,
                        name_span,
                        start: span.0,
                        last_stop: span.1,
                        lines: vec![value_rest],
                    });
                    block.attrs.len() - 1
                }
            };
            block.current = Some(idx);
            i += 1;
        } else if text_chars.first() == Some(&' ') || text_chars.first() == Some(&'\t') || block.unbalanced() {
            let text = slice(chars, span.0, span.1);
            let text = text.trim_end_matches(['\n', '\r']).to_string();
            match block.current {
                None => block.value.push(text),
                Some(k) => {
                    block.attrs[k].lines.push(text);
                    if span.1 > block.attrs[k].last_stop {
                        block.attrs[k].last_stop = span.1;
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }
    let stop = lines[i - 1].1;
    let attributes: Vec<CstAttribute> = block
        .attrs
        .iter()
        .map(|a| CstAttribute {
            name: a.name.clone(),
            name_span: a.name_span,
            span: [a.start as u32, a.last_stop as u32],
        })
        .collect();
    entries.push(CstEntry {
        kind: "message".to_string(),
        span: [first.0 as u32, stop as u32],
        line: (index + 1) as u32,
        text: slice(chars, first.0, stop),
        id: Some(id.to_string()),
        id_span: Some([first.0 as u32, (first.0 + id.chars().count()) as u32]),
        attributes: Some(attributes),
    });
    i
}

/// Parse a source into its CST entries (contiguous, covering the source).
pub fn parse(source: &str) -> Vec<CstEntry> {
    let chars: Vec<char> = source.chars().collect();
    let lines = scan_lines(&chars);
    let mut entries = Vec::new();
    let mut i = 0usize;
    let n = lines.len();
    while i < n {
        let span = lines[i];
        let text_chars = line_text(&chars, span);
        if let Some((id, rest)) = id_line(text_chars) {
            i = parse_block(&chars, &lines, i, &id, &rest, &mut entries);
        } else if text_chars.first() == Some(&'#') {
            entries.push(leaf("comment", &chars, span, i + 1));
            i += 1;
        } else if is_blank(text_chars) {
            entries.push(leaf("blank", &chars, span, i + 1));
            i += 1;
        } else {
            entries.push(leaf("junk", &chars, span, i + 1));
            i += 1;
        }
    }
    entries
}

/// The round-trip printer: the nodes' source slices, concatenated.
pub fn print(entries: &[CstEntry]) -> String {
    entries.iter().map(|e| e.text.as_str()).collect()
}

/// The parser's error records with positions — the first consumer of
/// the spans.
pub fn diagnostics(source: &str) -> Vec<CstDiagnostic> {
    let mut out = Vec::new();
    for entry in parse(source) {
        match entry.kind.as_str() {
            "junk" => {
                let mut content = entry.text.as_str();
                if let Some(rest) = content.strip_suffix('\n') {
                    content = rest;
                    if let Some(rest2) = content.strip_suffix('\r') {
                        content = rest2;
                    }
                } else if let Some(rest) = content.strip_suffix('\r') {
                    content = rest;
                }
                out.push(CstDiagnostic {
                    kind: "Parser".to_string(),
                    message: format!("junk line {:?}", content),
                    line: entry.line,
                    column: 1,
                    span: entry.span,
                });
            }
            "message" => {
                let mut bundle = Bundle::new();
                let _ = bundle.add_resource(&entry.text);
                for record in bundle.errors().iter() {
                    out.push(CstDiagnostic {
                        kind: record.error_type.clone(),
                        message: record.desc.clone(),
                        line: entry.line,
                        column: 1,
                        span: entry.span,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// The incremental parser: `feed(chunk)` returns the entries that have
/// become stable; `finish` returns the rest. The emitted entries equal
/// `parse` of the whole input.
#[derive(Default)]
pub struct CstStream {
    buffer: String,
    emitted: usize,
}

impl CstStream {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &str) -> Vec<CstEntry> {
        self.buffer.push_str(chunk);
        self.emit(false)
    }

    pub fn finish(&mut self) -> Vec<CstEntry> {
        self.emit(true)
    }

    fn emit(&mut self, final_round: bool) -> Vec<CstEntry> {
        let entries = parse(&self.buffer);
        let mut hold_from = entries.len();
        if !final_round {
            if let Some(last_message) = entries.iter().rposition(|e| e.kind == "message") {
                if last_message < hold_from {
                    hold_from = last_message;
                }
            }
            if !self.buffer.is_empty() && !self.buffer.ends_with('\n') && !entries.is_empty() {
                hold_from = hold_from.min(entries.len() - 1);
            }
        }
        let newly: Vec<CstEntry> = entries
            .into_iter()
            .skip(self.emitted)
            .take(hold_from.saturating_sub(self.emitted))
            .collect();
        if hold_from > self.emitted {
            self.emitted = hold_from;
        }
        newly
    }
}
