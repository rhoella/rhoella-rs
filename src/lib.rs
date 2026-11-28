//! rhoella: minimal Fluent (FTL) engine for Metanorma (Rust port).
//!
//! Conformance contract: testsuite/ in the repository root — the Ruby
//! reference (reference/ruby/fluent_min.rb) generated the expected
//! resolutions and the upstream classification manifest.
//!
//! Supported syntax: messages `id = pattern` (terms with a leading
//! `-`), multiline blocks with blank-line lookahead and
//! unbalanced-brace continuation, placeables `{ $var }` / `{ id }` /
//! `{ -term }`, string literals `{"text"}` with \uXXXX, \" and \\
//! escapes, number literals `{1.5}`, and selectors with exact
//! matching and a mandatory default arm; placeable interiors skip
//! newlines, so a placeable may span lines. Escapes in text: `\{`
//! `\}` `\\`.
//!
//! Parser v2 semantics (spec-shaped line machine with junk recovery):
//! line terminators are CR, LF and CRLF. A message block ends at a
//! comment or an id line; an unindented, brace-balanced line ends the
//! block and is junk outside any message; junk is consumed silently
//! and parsing continues; entries whose joined pattern fails to parse
//! are dropped. String literals decode as UTF-16 code units — a
//! surrogate pair may straddle two adjacent string literals, and lone
//! surrogates decode to U+FFFD (Rust strings cannot hold lone
//! surrogates, so the units approach mirrors the Ruby reference).
//!
//! Fluent semantics preserved: a missing variable renders as its own
//! literal `{ name }`; references resolve with the same variable bag;
//! resolution depth is bounded and cycles raise.

use std::collections::HashMap;

pub const MAX_DEPTH: usize = 5;

#[derive(Debug, Clone)]
pub enum FluentError {
    Parse(String),
    Resolution(String),
}

impl std::fmt::Display for FluentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FluentError::Parse(m) => write!(f, "ParseError: {m}"),
            FluentError::Resolution(m) => write!(f, "ResolutionError: {m}"),
        }
    }
}

impl std::error::Error for FluentError {}

impl FluentError {
    pub fn kind(&self) -> &'static str {
        match self {
            FluentError::Parse(_) => "ParseError",
            FluentError::Resolution(_) => "ResolutionError",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Element {
    Text(String),
    Var(String),
    Ref(String),
    Select {
        var: String,
        variants: Vec<(String, Vec<Element>)>,
        fallback: Vec<Element>,
    },
}

/// Internal parse-tree element: a string literal keeps its UTF-16
/// code units until adjacent-text merge, so a surrogate pair may
/// straddle two adjacent literals. Never present in a final pattern.
#[derive(Debug, Clone)]
enum RawElement {
    Text(String),
    Units(Vec<u32>),
    Var(String),
    Ref(String),
    Select {
        var: String,
        variants: Vec<(String, Vec<Element>)>,
        fallback: Vec<Element>,
    },
}

#[derive(Debug, Clone)]
pub struct Message {
    pub id: String,
    pub pattern: Vec<Element>,
}

#[derive(Debug, Default, Clone)]
pub struct Bundle {
    messages: HashMap<String, Message>,
}

/// A message block under construction: the id line plus its
/// continuation lines.
struct Block {
    id: String,
    head: String,
    lines: Vec<String>,
}

fn is_blank(line: &str) -> bool {
    // Ruby String#strip's whitespace set: NUL, tab, LF, VT, FF, CR, space.
    line.chars()
        .all(|c| matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\0'))
}

fn skip_placeable_spaces(raw: &[u8], mut pos: usize) -> usize {
    while pos < raw.len() && (raw[pos] == b' ' || raw[pos] == b'\t' || raw[pos] == b'\n') {
        pos += 1;
    }
    pos
}

fn ident(raw: &[u8], pos: &mut usize) -> Result<String, FluentError> {
    let start = *pos;
    let mut i = start;
    if i < raw.len() && (raw[i].is_ascii_alphabetic() || raw[i] == b'-') {
        i += 1;
        while i < raw.len() && (raw[i].is_ascii_alphanumeric() || raw[i] == b'_' || raw[i] == b'-') {
            i += 1;
        }
        if i == start + 1 && !raw[start].is_ascii_alphabetic() && raw[start] != b'-' {
            // single "-" or digit-only id head is not an identifier
        }
        if raw[start].is_ascii_alphabetic() || raw[start] == b'-' {
            *pos = i;
            return Ok(String::from_utf8_lossy(&raw[start..i]).into_owned());
        }
    }
    Err(FluentError::Parse(format!(
        "identifier expected near {:?}",
        String::from_utf8_lossy(&raw[*pos..(*pos + 12).min(raw.len())])
    )))
}

fn parse_elements(raw: &[u8], pos: &mut usize, stop_arm: bool) -> Result<Vec<Element>, FluentError> {
    let mut elements = Vec::new();
    let mut buffer = String::new();
    while *pos < raw.len() {
        if stop_arm {
            let mut scan = *pos;
            while scan < raw.len() && (raw[scan] == b' ' || raw[scan] == b'\t' || raw[scan] == b'\n') {
                scan += 1;
            }
            if scan < raw.len() && (raw[scan] == b'*' || raw[scan] == b'[' || raw[scan] == b'}') {
                *pos = scan;
                break;
            }
        }
        let ch = raw[*pos];
        if ch == b'{' {
            if !buffer.is_empty() {
                elements.push(RawElement::Text(std::mem::take(&mut buffer)));
            }
            *pos += 1;
            let element = parse_placeable(raw, pos)?;
            elements.push(element);
        } else if ch == b'\\' && *pos + 1 < raw.len() && matches!(raw[*pos + 1], b'{' | b'}' | b'\\') {
            buffer.push(raw[*pos + 1] as char);
            *pos += 2;
        } else {
            let ch_len = utf8_len(raw[*pos]);
            buffer.push_str(&String::from_utf8_lossy(&raw[*pos..(*pos + ch_len).min(raw.len())]));
            *pos += ch_len;
        }
    }
    if !buffer.is_empty() {
        elements.push(RawElement::Text(buffer));
    }
    Ok(merge_adjacent_text(elements))
}

fn utf8_len(byte: u8) -> usize {
    match byte {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

/// Adjacent literal text — including two adjacent string literals
/// each carrying half of a UTF-16 surrogate pair — concatenates.
fn merge_adjacent_text(elements: Vec<RawElement>) -> Vec<Element> {
    let mut merged: Vec<Element> = Vec::new();
    let mut run = String::new();
    for element in elements {
        match element {
            RawElement::Text(text) => run.push_str(&text),
            RawElement::Units(units) => run.push_str(&decode_units(&units)),
            RawElement::Var(name) => {
                flush_run(&mut run, &mut merged);
                merged.push(Element::Var(name));
            }
            RawElement::Ref(id) => {
                flush_run(&mut run, &mut merged);
                merged.push(Element::Ref(id));
            }
            RawElement::Select { var, variants, fallback } => {
                flush_run(&mut run, &mut merged);
                merged.push(Element::Select { var, variants, fallback });
            }
        }
    }
    flush_run(&mut run, &mut merged);
    merged
}

fn flush_run(run: &mut String, merged: &mut Vec<Element>) {
    if !run.is_empty() {
        merged.push(Element::Text(std::mem::take(run)));
    }
}

/// Fluent's UTF-16 semantics: pair a high surrogate with a following
/// low surrogate; a lone surrogate decodes to U+FFFD.
fn decode_units(units: &[u32]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < units.len() {
        let code = units[i];
        if (0xD800..=0xDBFF).contains(&code)
            && i + 1 < units.len()
            && (0xDC00..=0xDFFF).contains(&units[i + 1])
        {
            let c = 0x10000 + ((code - 0xD800) << 10) + (units[i + 1] - 0xDC00);
            out.push(char::from_u32(c).unwrap_or('\u{FFFD}'));
            i += 2;
        } else if (0xD800..=0xDFFF).contains(&code) {
            out.push('\u{FFFD}');
            i += 1;
        } else {
            out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
            i += 1;
        }
    }
    out
}

fn parse_placeable(raw: &[u8], pos: &mut usize) -> Result<RawElement, FluentError> {
    *pos = skip_placeable_spaces(raw, *pos);
    if *pos < raw.len() && raw[*pos] == b'"' {
        return parse_string_literal(raw, pos);
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_digit() || raw[*pos] == b'-') {
        if let Some((text, end)) = scan_number(raw, *pos) {
            *pos = end;
            return Ok(RawElement::Text(text));
        }
    }
    if *pos < raw.len() && raw[*pos] == b'$' {
        *pos += 1;
        let name = ident(raw, pos)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if raw.get(*pos..=*pos + 1) == Some(b"->") {
            *pos += 2;
            return parse_select(raw, pos, name);
        }
        if *pos >= raw.len() || raw[*pos] != b'}' {
            return Err(FluentError::Parse(format!(
                "expected }} near {:?}",
                String::from_utf8_lossy(&raw[*pos..(*pos + 12).min(raw.len())])
            )));
        }
        *pos += 1;
        return Ok(RawElement::Var(name));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_alphabetic() || raw[*pos] == b'-') {
        let name = ident(raw, pos)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if *pos >= raw.len() || raw[*pos] != b'}' {
            return Err(FluentError::Parse(format!(
                "expected }} near {:?}",
                String::from_utf8_lossy(&raw[*pos..(*pos + 12).min(raw.len())])
            )));
        }
        *pos += 1;
        return Ok(RawElement::Ref(name));
    }
    Err(FluentError::Parse(format!(
        "unsupported placeable near {:?}",
        String::from_utf8_lossy(&raw[*pos..(*pos + 12).min(raw.len())])
    )))
}

/// Number literals: `-?[0-9]+(\.[0-9]+)?` closed by optional
/// `[ \t\n]*` and a `}`. Anything else is not a number literal.
fn scan_number(raw: &[u8], start: usize) -> Option<(String, usize)> {
    let mut i = start;
    let mut text = String::new();
    if i < raw.len() && raw[i] == b'-' {
        text.push('-');
        i += 1;
    }
    let digits_start = i;
    while i < raw.len() && raw[i].is_ascii_digit() {
        text.push(raw[i] as char);
        i += 1;
    }
    if i == digits_start {
        return None;
    }
    if i < raw.len() && raw[i] == b'.' {
        let mut j = i + 1;
        while j < raw.len() && raw[j].is_ascii_digit() {
            j += 1;
        }
        if j > i + 1 {
            text.push('.');
            text.push_str(&String::from_utf8_lossy(&raw[i + 1..j]));
            i = j;
        }
    }
    let mut close = i;
    while close < raw.len() && (raw[close] == b' ' || raw[close] == b'\t' || raw[close] == b'\n') {
        close += 1;
    }
    if close < raw.len() && raw[close] == b'}' {
        Some((text, close + 1))
    } else {
        None
    }
}

/// String literals decode as UTF-16 code units — a surrogate pair may
/// straddle two adjacent literals, so the literal keeps its units and
/// adjacent text merges after.
fn parse_string_literal(raw: &[u8], pos: &mut usize) -> Result<RawElement, FluentError> {
    *pos += 1; // opening quote
    let mut units: Vec<u32> = Vec::new();
    loop {
        if *pos >= raw.len() {
            return Err(FluentError::Parse("unterminated string literal".into()));
        }
        let byte = raw[*pos];
        if byte == b'"' {
            *pos += 1;
            break;
        }
        if byte == b'\\' {
            let esc = raw.get(*pos + 1).copied();
            match esc {
                Some(b'u') => {
                    if *pos + 6 <= raw.len() && raw[*pos + 2..*pos + 6].iter().all(u8::is_ascii_hexdigit) {
                        let hex = std::str::from_utf8(&raw[*pos + 2..*pos + 6])
                            .map_err(|_| FluentError::Parse("bad unicode escape".into()))?;
                        units.push(u32::from_str_radix(hex, 16).map_err(|_| FluentError::Parse("bad unicode escape".into()))?);
                        *pos += 6;
                    } else {
                        return Err(FluentError::Parse("bad unicode escape".into()));
                    }
                }
                Some(e) if matches!(e, b'{' | b'}' | b'\\' | b'"') => {
                    units.push(e as u32);
                    *pos += 2;
                }
                _ => return Err(FluentError::Parse("bad escape in string literal".into())),
            }
        } else if byte < 0x80 {
            units.push(byte as u32);
            *pos += 1;
        } else {
            let end = (*pos + utf8_len(byte)).min(raw.len());
            let chunk = std::str::from_utf8(&raw[*pos..end])
                .map_err(|_| FluentError::Parse("bad escape in string literal".into()))?;
            units.push(chunk.chars().next().unwrap() as u32);
            *pos = end;
        }
    }
    *pos = skip_placeable_spaces(raw, *pos);
    if *pos >= raw.len() || raw[*pos] != b'}' {
        return Err(FluentError::Parse(format!(
            "expected }} near {:?}",
            String::from_utf8_lossy(&raw[*pos..(*pos + 12).min(raw.len())])
        )));
    }
    *pos += 1;
    Ok(RawElement::Units(units))
}

fn parse_select(raw: &[u8], pos: &mut usize, name: String) -> Result<RawElement, FluentError> {
    let mut variants: Vec<(String, Vec<Element>)> = Vec::new();
    let mut fallback: Option<Vec<Element>> = None;
    loop {
        *pos = skip_placeable_spaces(raw, *pos);
        let default_arm = *pos < raw.len() && raw[*pos] == b'*';
        if default_arm {
            *pos += 1;
        }
        if *pos >= raw.len() || raw[*pos] != b'[' {
            return Err(FluentError::Parse(format!(
                "selector arm expected near {:?}",
                String::from_utf8_lossy(&raw[*pos..(*pos + 12).min(raw.len())])
            )));
        }
        let close = raw[*pos + 1..]
            .iter()
            .position(|b| *b == b']')
            .map(|i| i + *pos + 1)
            .ok_or_else(|| FluentError::Parse("unclosed arm key".into()))?;
        let key = String::from_utf8_lossy(&raw[*pos + 1..close]).trim().to_string();
        *pos = close + 1;
        *pos = skip_placeable_spaces(raw, *pos);
        let elements = parse_elements(raw, pos, true)?;
        variants.push((key, elements.clone()));
        if default_arm {
            fallback = Some(elements);
        }
        *pos = skip_placeable_spaces(raw, *pos);
        if *pos < raw.len() && raw[*pos] == b'}' {
            *pos += 1;
            break;
        }
    }
    match fallback {
        Some(fallback) => Ok(RawElement::Select { var: name, variants, fallback }),
        None => Err(FluentError::Parse("selector without default arm".into())),
    }
}

/// Brace balance of the block so far, ignoring brace characters
/// inside string literals.
fn unbalanced(head: &str, lines: &[String]) -> bool {
    let mut joined = String::from(head);
    for line in lines {
        joined.push('\n');
        joined.push_str(line);
    }
    let mut open = 0i32;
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

/// A block closes into a Message when its joined pattern parses; a
/// pattern that fails to parse is Junk — the entry is dropped.
fn build(id: String, head: &str, body: &[String]) -> Option<Message> {
    let mut lines: Vec<&str> = Vec::with_capacity(body.len() + 1);
    lines.push(head);
    lines.extend(body.iter().map(String::as_str));
    let prefix = lines
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| l.chars().take_while(|c| *c == ' ' || *c == '\t').count())
        .min()
        .unwrap_or(0);
    let mut stripped: Vec<String> = lines
        .iter()
        .map(|l| l.chars().skip(prefix).collect())
        .collect();
    while stripped.len() > 1 && is_blank(&stripped[0]) {
        stripped.remove(0);
    }
    let joined = stripped.join("\n");
    let bytes = joined.into_bytes();
    let mut pos = 0;
    let pattern = parse_elements(&bytes, &mut pos, false).ok()?;
    Some(Message { id, pattern })
}

fn id_line(line: &str) -> Option<(String, &str)> {
    let bytes = line.as_bytes();
    let mut i = 0;
    if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
    }
    if i >= bytes.len() || !bytes[i].is_ascii_alphabetic() {
        return None;
    }
    i += 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-') {
        i += 1;
    }
    let mut j = i;
    while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
        j += 1;
    }
    if j < bytes.len() && bytes[j] == b'=' {
        let mut k = j + 1;
        if k < bytes.len() && (bytes[k] == b' ' || bytes[k] == b'\t') {
            k += 1;
        }
        return Some((line[..i].to_string(), &line[k..]));
    }
    None
}

fn close_block(block: &mut Option<Block>, messages: &mut Vec<Message>) {
    if let Some(block) = block.take() {
        if let Some(message) = build(block.id, &block.head, &block.lines) {
            messages.push(message);
        }
    }
}

pub fn parse(source: &str) -> Result<Vec<Message>, FluentError> {
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = normalized.split('\n').collect();
    if lines.len() > 1 && lines.last().map_or(false, |l| l.is_empty()) {
        lines.pop();
    }
    let mut messages = Vec::new();
    let mut block: Option<Block> = None;
    for i in 0..lines.len() {
        let line = lines[i];
        if let Some((id, head)) = id_line(line) {
            close_block(&mut block, &mut messages);
            block = Some(Block { id, head: head.to_string(), lines: Vec::new() });
        } else if line.starts_with('#') || (is_blank(line) && block.is_none()) {
            close_block(&mut block, &mut messages);
        } else if is_blank(line) {
            if block.is_none() {
                continue;
            }
            // Lookahead: the blank line is interior to the block when a
            // later line continues it (indented, or the pattern is
            // still unbalanced); otherwise the message ends here.
            let mut j = i + 1;
            while j < lines.len() && is_blank(lines[j]) {
                j += 1;
            }
            let interior = match lines.get(j) {
                Some(nxt) => nxt.starts_with(' ') || nxt.starts_with('\t') || {
                    let block = block.as_ref().expect("block checked above");
                    unbalanced(&block.head, &block.lines)
                },
                None => false,
            };
            if interior {
                block.as_mut().expect("block checked above").lines.push(String::new());
            } else {
                close_block(&mut block, &mut messages);
            }
        } else {
            let open = {
                let block = block.as_ref();
                block.map_or(false, |b| {
                    line.starts_with(' ') || line.starts_with('\t') || unbalanced(&b.head, &b.lines)
                })
            };
            if open {
                // Continuation: indented lines, and — while the pattern
                // has unbalanced braces — unindented lines too.
                block.as_mut().expect("block checked above").lines.push(line.to_string());
            } else if block.is_some() {
                // An unindented, brace-balanced line ends the block;
                // the line itself is junk outside any message.
                close_block(&mut block, &mut messages);
            }
            // else: junk outside any message — consumed, parsing continues.
        }
    }
    close_block(&mut block, &mut messages);
    Ok(messages)
}

impl Bundle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_resource(&mut self, source: &str) -> Result<&mut Self, FluentError> {
        for message in parse(source)? {
            self.messages.insert(message.id.clone(), message);
        }
        Ok(self)
    }

    pub fn format(&self, id: &str, vars: &HashMap<String, String>) -> Result<String, FluentError> {
        let message = self
            .messages
            .get(id)
            .ok_or_else(|| FluentError::Resolution(format!("unknown message {id:?}")))?;
        let mut out = String::new();
        format_pattern(&self.messages, &message.pattern, vars, 0, &mut out)?;
        Ok(out)
    }
}

fn var_string(vars: &HashMap<String, String>, name: &str) -> String {
    match vars.get(name) {
        Some(v) => v.clone(),
        None => format!("{{{name}}}"),
    }
}

fn format_pattern(
    messages: &HashMap<String, Message>,
    elements: &[Element],
    vars: &HashMap<String, String>,
    depth: usize,
    out: &mut String,
) -> Result<(), FluentError> {
    if depth > MAX_DEPTH {
        return Err(FluentError::Resolution("message nesting too deep".into()));
    }
    for element in elements {
        match element {
            Element::Text(text) => out.push_str(text),
            Element::Var(name) => out.push_str(&var_string(vars, name)),
            Element::Ref(id) => {
                let message = messages
                    .get(id)
                    .ok_or_else(|| FluentError::Resolution(format!("reference to unknown message {id:?}")))?;
                format_pattern(messages, &message.pattern, vars, depth + 1, out)?;
            }
            Element::Select { var, variants, fallback } => {
                let selector = var_string(vars, var);
                let arm = variants.iter().find(|(key, _)| *key == selector);
                format_pattern(messages, arm.map(|(_, p)| p).unwrap_or(fallback), vars, depth + 1, out)?;
            }
        }
    }
    Ok(())
}
