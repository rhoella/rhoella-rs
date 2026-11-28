//! rhoella: minimal Fluent (FTL) engine for Metanorma (Rust port).
//!
//! Conformance contract: testsuite/ in the repository root — the Ruby
//! reference (reference/ruby/rhoella.rb) generated the expected
//! resolutions and the upstream classification manifest.
//!
//! Supported syntax: messages `id = pattern` (terms with a leading
//! `-`), message attributes `id.attr = pattern` (indented `.attr =`
//! lines inside a message block), multiline blocks with blank-line
//! lookahead and unbalanced-brace continuation, placeables
//! `{ $var }` / `{ id }` / `{ id.attr }` / `{ -term }` /
//! `{ -term.attr }` / `{ -term(key: $v) }` / `{ FN($v) }`, string
//! literals `{"text"}` with `\"` `\\` `\uXXXX` and `\UXXXXXX` escapes,
//! number literals `{1.5}`, and selectors over any of these
//! expressions with exact matching and a mandatory default arm;
//! placeable interiors skip newlines, so a placeable may span lines.
//! Text has no escape sequences (backslash is a literal character).
//!
//! Parser v3 semantics (spec-shaped line machine with junk recovery):
//! line terminators are CR, LF and CRLF. A message block ends at a
//! comment or an id line; an unindented, brace-balanced line ends the
//! block and is junk outside any message; junk is consumed silently
//! and parsing continues; entries whose joined pattern fails to parse
//! are dropped — a lowercase callee with parentheses or a callable
//! variable is Junk. Placeables nest, and string and number literals
//! may be select selectors. String literals decode as
//! UTF-16 code units — a surrogate pair may straddle two adjacent
//! string literals, and lone surrogates (and out-of-range \U escapes)
//! decode to U+FFFD (Rust strings cannot hold lone surrogates, so the
//! units approach mirrors the Ruby reference); adjacent text merges.
//!
//! Fluent semantics preserved (per the upstream resolution fixtures):
//! a missing variable renders as {$name}; a reference to an unknown
//! message or attribute renders as its own literal {id} / {id.attr};
//! unknown functions render as {FN()} (name only, per upstream); term
//! parameters bind WITHOUT the outer variables (only call arguments
//! are visible inside a term); cyclic references fall back to their
//! source form and resolution continues (attribute chains cycle on
//! their own id.attr keys, so an attribute referencing its own
//! message's value resolves); attributes-only messages have no value;
//! and the number of placeable resolutions per format is bounded by a
//! budget.

use std::collections::HashMap;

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

/// Call arguments: named arguments keep insertion order (the Ruby
/// reference renders function sources in argument order).
#[derive(Debug, Clone, Default)]
pub struct CallArgs {
    pub named: Vec<(String, Element)>,
    pub positional: Vec<Element>,
}

#[derive(Debug, Clone)]
pub enum Element {
    /// Literal pattern text.
    Text(String),
    /// A string literal, decoded (surrogates already reconciled).
    /// Patterns merge literals into `Text`; this variant only arises
    /// as a call argument or a select selector.
    Str(String),
    Var(String),
    MessageRef(String),
    MessageAttr { id: String, attr: String },
    TermRef { id: String, args: Option<CallArgs> },
    TermAttr {
        id: String,
        attr: String,
        args: Option<CallArgs>,
    },
    FuncRef { name: String, args: CallArgs },
    Select {
        selector: Box<Element>,
        variants: Vec<(String, Vec<Element>)>,
        /// Index of the mandatory default arm in `variants`.
        default: usize,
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
    MessageRef(String),
    MessageAttr(String, String),
    TermRef(String, Option<CallArgs>),
    TermAttr(String, String, Option<CallArgs>),
    FuncRef(String, CallArgs),
    Select {
        selector: Box<RawElement>,
        variants: Vec<(String, Vec<Element>)>,
        default: usize,
    },
}

#[derive(Debug, Clone)]
pub struct Message {
    pub id: String,
    /// `None` for an attributes-only message (upstream NoValue): a
    /// reference to it renders the source form; direct formatting
    /// raises.
    pub pattern: Option<Vec<Element>>,
    pub attributes: HashMap<String, Vec<Element>>,
}

#[derive(Debug, Default, Clone)]
pub struct Bundle {
    messages: HashMap<String, Message>,
}

/// A message block under construction: the id line plus its
/// continuation and attribute sections.
struct Block {
    id: String,
    value: Vec<String>,
    attrs: HashMap<String, Vec<String>>,
    current: Current,
}

enum Current {
    Value,
    Attr(String),
}

impl Block {
    fn current_section(&mut self) -> &mut Vec<String> {
        match &self.current {
            Current::Value => &mut self.value,
            Current::Attr(name) => self.attrs.get_mut(name).expect("attr section exists"),
        }
    }
}

fn is_blank(line: &str) -> bool {
    // Ruby String#strip's whitespace set: NUL, tab, LF, VT, FF, CR, space.
    line.chars()
        .all(|c| matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\0'))
}

fn ruby_strip(line: &str) -> &str {
    line.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\0'))
}

fn skip_placeable_spaces(raw: &[u8], mut pos: usize) -> usize {
    while pos < raw.len() && (raw[pos] == b' ' || raw[pos] == b'\t' || raw[pos] == b'\n') {
        pos += 1;
    }
    pos
}

fn context(raw: &[u8], pos: usize) -> String {
    let start = pos.saturating_sub(10);
    let end = (pos + 20).min(raw.len());
    format!("{:?}", String::from_utf8_lossy(&raw[start..end]))
}

fn ident(raw: &[u8], pos: &mut usize) -> Result<String, FluentError> {
    let start = *pos;
    if start < raw.len() && (raw[start].is_ascii_alphabetic() || raw[start] == b'-') {
        let mut i = start + 1;
        while i < raw.len()
            && (raw[i].is_ascii_alphanumeric() || raw[i] == b'_' || raw[i] == b'-')
        {
            i += 1;
        }
        *pos = i;
        return Ok(String::from_utf8_lossy(&raw[start..i]).into_owned());
    }
    Err(FluentError::Parse(format!(
        "identifier expected near {}",
        context(raw, *pos)
    )))
}

/// `\A[A-Z][A-Z0-9_-]*\z` — function callees must be uppercase.
fn is_uppercase(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes[0].is_ascii_uppercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

fn expect(raw: &[u8], pos: &mut usize, ch: u8) -> Result<(), FluentError> {
    if *pos >= raw.len() || raw[*pos] != ch {
        return Err(FluentError::Parse(format!(
            "expected {:?} near {}",
            ch as char,
            context(raw, *pos)
        )));
    }
    *pos += 1;
    Ok(())
}

/// Two-byte lookahead that is nil-safe at end of input (mirrors
/// Ruby's `@raw[@pos, 2] == "->"`).
fn at(raw: &[u8], pos: usize, text: &[u8]) -> bool {
    raw.get(pos..pos + text.len()) == Some(text)
}

fn parse_elements(
    raw: &[u8],
    pos: &mut usize,
    stop_arm: bool,
) -> Result<Vec<Element>, FluentError> {
    let mut elements: Vec<RawElement> = Vec::new();
    let mut buffer = String::new();
    while *pos < raw.len() {
        if stop_arm {
            let mut scan = *pos;
            while scan < raw.len() && (raw[scan] == b' ' || raw[scan] == b'\t' || raw[scan] == b'\n')
            {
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
            elements.push(parse_placeable(raw, pos, stop_arm)?);
        } else {
            // Text has no escape sequences: backslash is a literal.
            let len = utf8_len(ch);
            let end = (*pos + len).min(raw.len());
            match std::str::from_utf8(&raw[*pos..end]) {
                Ok(s) => buffer.push_str(s),
                Err(_) => buffer.push('\u{FFFD}'),
            }
            *pos = end;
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

fn finalize(raw: RawElement) -> Element {
    match raw {
        RawElement::Text(text) => Element::Text(text),
        RawElement::Units(units) => Element::Str(decode_units(&units)),
        RawElement::Var(name) => Element::Var(name),
        RawElement::MessageRef(id) => Element::MessageRef(id),
        RawElement::MessageAttr(id, attr) => Element::MessageAttr { id, attr },
        RawElement::TermRef(id, args) => Element::TermRef { id, args },
        RawElement::TermAttr(id, attr, args) => Element::TermAttr { id, attr, args },
        RawElement::FuncRef(name, args) => Element::FuncRef { name, args },
        RawElement::Select {
            selector,
            variants,
            default,
        } => Element::Select {
            selector: Box::new(finalize(*selector)),
            variants,
            default,
        },
    }
}

/// Adjacent literal text — including two adjacent string literals
/// each carrying half of a UTF-16 surrogate pair — concatenates: the
/// UTF-16 code units accumulate across the run and decode once, so
/// {"\uD83D"}{"\uDE02"} is the astral emoji.
fn merge_adjacent_text(elements: Vec<RawElement>) -> Vec<Element> {
    let mut merged: Vec<Element> = Vec::new();
    let mut run: Vec<u32> = Vec::new();
    for element in elements {
        match element {
            RawElement::Text(text) => run.extend(text.chars().map(|c| c as u32)),
            RawElement::Units(units) => run.extend(units),
            other => {
                flush_run(&mut run, &mut merged);
                merged.push(finalize(other));
            }
        }
    }
    flush_run(&mut run, &mut merged);
    merged
}

fn flush_run(run: &mut Vec<u32>, merged: &mut Vec<Element>) {
    if !run.is_empty() {
        let decoded = decode_units(run);
        run.clear();
        merged.push(Element::Text(decoded));
    }
}

/// Fluent's UTF-16 semantics: pair a high surrogate with a following
/// low surrogate; a lone surrogate or an out-of-range code point (a
/// raw \U escape can exceed the Unicode range) decodes to U+FFFD.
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

/// Placeable := "{" Expression "}"
fn parse_placeable(raw: &[u8], pos: &mut usize, stop: bool) -> Result<RawElement, FluentError> {
    *pos = skip_placeable_spaces(raw, *pos);
    if *pos < raw.len() && raw[*pos] == b'{' {
        // Placeables nest: { { "Foo" } }.
        *pos += 1;
        let inner = parse_placeable(raw, pos, stop)?;
        *pos = skip_placeable_spaces(raw, *pos);
        expect(raw, pos, b'}')?;
        return Ok(inner);
    }
    if *pos < raw.len() && raw[*pos] == b'"' {
        // A string literal may be a select selector.
        let units = parse_string_literal(raw, pos, true)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            *pos += 2;
            return parse_select(raw, pos, RawElement::Units(units));
        }
        expect(raw, pos, b'}')?;
        return Ok(RawElement::Units(units));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_digit() || raw[*pos] == b'-') {
        if let Some((text, len)) = scan_number_open(raw, *pos) {
            // A number literal may be a select selector.
            *pos += len;
            *pos = skip_placeable_spaces(raw, *pos);
            if at(raw, *pos, b"->") {
                *pos += 2;
                return parse_select(raw, pos, RawElement::Text(text));
            }
            expect(raw, pos, b'}')?;
            return Ok(RawElement::Text(text));
        }
    }
    if *pos < raw.len() && raw[*pos] == b'$' {
        *pos += 1;
        let name = ident(raw, pos)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            *pos += 2;
            return parse_select(raw, pos, RawElement::Var(name));
        }
        expect(raw, pos, b'}')?;
        return Ok(RawElement::Var(name));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_alphabetic() || raw[*pos] == b'-') {
        let name = ident(raw, pos)?;
        return parse_reference(raw, pos, &name, stop);
    }
    Err(FluentError::Parse(format!(
        "unsupported placeable near {}",
        context(raw, *pos)
    )))
}

/// Reference expressions: message `{ id }`, member `{ id.attr }`,
/// term `{ -term }` / `{ -term.attr }` (attributes only as selectors;
/// term attributes may carry call arguments, upstream
/// {-ship.gender(style: "chicago")}), functions `{ UPPERCASE(...) }`
/// (uppercase callee and parentheses required; a lowercase/message
/// callee with parentheses, or a call on a variable, is Junk per the
/// grammar).
fn parse_reference(
    raw: &[u8],
    pos: &mut usize,
    name: &str,
    _stop: bool,
) -> Result<RawElement, FluentError> {
    let mut attribute: Option<String> = None;
    if *pos < raw.len() && raw[*pos] == b'.' {
        *pos += 1;
        attribute = Some(ident(raw, pos)?);
    }
    *pos = skip_placeable_spaces(raw, *pos);
    let has_call = *pos < raw.len() && raw[*pos] == b'(';
    if name.starts_with('-') {
        let args = if has_call {
            Some(parse_call_arguments(raw, pos)?)
        } else {
            None
        };
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            if attribute.is_none() {
                return Err(FluentError::Parse("term value may not be a selector".into()));
            }
            *pos += 2;
            let attr = attribute.expect("checked above");
            return parse_select(raw, pos, RawElement::TermAttr(name.to_string(), attr, args));
        }
        expect(raw, pos, b'}')?;
        return Ok(match attribute {
            Some(attr) => RawElement::TermAttr(name.to_string(), attr, args),
            None => RawElement::TermRef(name.to_string(), args),
        });
    }
    if is_uppercase(name) {
        if !has_call {
            return Err(FluentError::Parse(
                "function reference requires call arguments".into(),
            ));
        }
        let args = parse_call_arguments(raw, pos)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            *pos += 2;
            return parse_select(raw, pos, RawElement::FuncRef(name.to_string(), args));
        }
        expect(raw, pos, b'}')?;
        return Ok(RawElement::FuncRef(name.to_string(), args));
    }
    // Message callees are Junk per the grammar.
    if has_call {
        return Err(FluentError::Parse("message is not callable".into()));
    }
    *pos = skip_placeable_spaces(raw, *pos);
    if at(raw, *pos, b"->") {
        *pos += 2;
        let element = match attribute {
            Some(attr) => RawElement::MessageAttr(name.to_string(), attr),
            None => RawElement::MessageRef(name.to_string()),
        };
        return parse_select(raw, pos, element);
    }
    expect(raw, pos, b'}')?;
    Ok(match attribute {
        Some(attr) => RawElement::MessageAttr(name.to_string(), attr),
        None => RawElement::MessageRef(name.to_string()),
    })
}

/// CallArguments := "(" (positional | named)* ")"
fn parse_call_arguments(raw: &[u8], pos: &mut usize) -> Result<CallArgs, FluentError> {
    expect(raw, pos, b'(')?;
    let mut named: Vec<(String, Element)> = Vec::new();
    let mut positional: Vec<Element> = Vec::new();
    loop {
        *pos = skip_placeable_spaces(raw, *pos);
        if *pos < raw.len() && raw[*pos] == b')' {
            break;
        }
        if let Some((name, len)) = scan_named(raw, *pos) {
            *pos += len;
            let value = parse_arg_expression(raw, pos)?;
            named.push((name, value));
        } else {
            let value = parse_arg_expression(raw, pos)?;
            positional.push(value);
        }
        *pos = skip_placeable_spaces(raw, *pos);
        if *pos < raw.len() && raw[*pos] == b',' {
            *pos += 1;
        } else if !(*pos < raw.len() && raw[*pos] == b')') {
            return Err(FluentError::Parse(format!(
                "expected , or ) in call arguments near {}",
                context(raw, *pos)
            )));
        }
    }
    expect(raw, pos, b')')?;
    Ok(CallArgs { named, positional })
}

/// `name:` before an argument expression marks a named argument:
/// `\A([A-Za-z][A-Za-z0-9_-]*)[ \t]*:[ \t]*`. Returns the name and
/// the consumed length (including the trailing whitespace).
fn scan_named(raw: &[u8], start: usize) -> Option<(String, usize)> {
    let mut i = start;
    if i >= raw.len() || !raw[i].is_ascii_alphabetic() {
        return None;
    }
    i += 1;
    while i < raw.len() && (raw[i].is_ascii_alphanumeric() || raw[i] == b'_' || raw[i] == b'-') {
        i += 1;
    }
    let mut j = i;
    while j < raw.len() && (raw[j] == b' ' || raw[j] == b'\t') {
        j += 1;
    }
    if j < raw.len() && raw[j] == b':' {
        let mut k = j + 1;
        while k < raw.len() && (raw[k] == b' ' || raw[k] == b'\t') {
            k += 1;
        }
        return Some((String::from_utf8_lossy(&raw[start..i]).into_owned(), k - start));
    }
    None
}

/// Argument values: string/number literals, variables and message
/// references — parsed to the same element shape as placeables.
fn parse_arg_expression(raw: &[u8], pos: &mut usize) -> Result<Element, FluentError> {
    *pos = skip_placeable_spaces(raw, *pos);
    if *pos < raw.len() && raw[*pos] == b'"' {
        let units = parse_string_literal(raw, pos, true)?;
        return Ok(Element::Str(decode_units(&units)));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_digit() || raw[*pos] == b'-') {
        if let Some((text, len)) = scan_number_open(raw, *pos) {
            *pos += len;
            return Ok(Element::Text(text));
        }
    }
    if *pos < raw.len() && raw[*pos] == b'$' {
        *pos += 1;
        return Ok(Element::Var(ident(raw, pos)?));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_alphabetic() || raw[*pos] == b'-') {
        let name = ident(raw, pos)?;
        return Ok(Element::MessageRef(name));
    }
    Err(FluentError::Parse(format!(
        "unsupported argument near {}",
        context(raw, *pos)
    )))
}

/// Number literal `-?[0-9]+(\.[0-9]+)?` without the closing brace
/// (placeable and argument-expression context; the placeable caller
/// checks for `->` or `}` itself).
fn scan_number_open(raw: &[u8], start: usize) -> Option<(String, usize)> {
    scan_number_body(raw, start)
}

fn scan_number_body(raw: &[u8], start: usize) -> Option<(String, usize)> {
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
    Some((text, i - start))
}

/// String literals decode as UTF-16 code units — Fluent semantics: a
/// surrogate pair may straddle two adjacent string literals
/// ({"\uD83D"}{"\uDE02"} is the astral emoji), so the literal keeps
/// its units and adjacent text merges in parse_elements. Escapes:
/// `\"` `\\` `\uXXXX` and `\UXXXXXX` (six hex digits).
fn parse_string_literal(
    raw: &[u8],
    pos: &mut usize,
    skip_close: bool,
) -> Result<Vec<u32>, FluentError> {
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
                    if *pos + 6 <= raw.len()
                        && raw[*pos + 2..*pos + 6].iter().all(u8::is_ascii_hexdigit)
                    {
                        let hex = std::str::from_utf8(&raw[*pos + 2..*pos + 6])
                            .map_err(|_| FluentError::Parse("bad unicode escape".into()))?;
                        units.push(
                            u32::from_str_radix(hex, 16)
                                .map_err(|_| FluentError::Parse("bad unicode escape".into()))?,
                        );
                        *pos += 6;
                    } else {
                        return Err(FluentError::Parse("bad unicode escape".into()));
                    }
                }
                Some(b'U') => {
                    if *pos + 8 <= raw.len()
                        && raw[*pos + 2..*pos + 8].iter().all(u8::is_ascii_hexdigit)
                    {
                        let hex = std::str::from_utf8(&raw[*pos + 2..*pos + 8])
                            .map_err(|_| FluentError::Parse("bad unicode escape".into()))?;
                        units.push(
                            u32::from_str_radix(hex, 16)
                                .map_err(|_| FluentError::Parse("bad unicode escape".into()))?,
                        );
                        *pos += 8;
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
            match std::str::from_utf8(&raw[*pos..end]) {
                Ok(s) => {
                    if let Some(c) = s.chars().next() {
                        units.push(c as u32);
                    }
                }
                Err(_) => return Err(FluentError::Parse("bad escape in string literal".into())),
            }
            *pos = end;
        }
    }
    *pos = skip_placeable_spaces(raw, *pos);
    if !skip_close {
        expect(raw, pos, b'}')?;
    }
    Ok(units)
}

/// SelectExpression := expression "->" variants; the default arm is
/// mandatory. Variant keys are matched as raw strings.
fn parse_select(
    raw: &[u8],
    pos: &mut usize,
    selector: RawElement,
) -> Result<RawElement, FluentError> {
    let mut variants: Vec<(String, Vec<Element>)> = Vec::new();
    let mut default: Option<usize> = None;
    loop {
        *pos = skip_placeable_spaces(raw, *pos);
        let default_arm = *pos < raw.len() && raw[*pos] == b'*';
        if default_arm {
            *pos += 1;
        }
        if *pos >= raw.len() || raw[*pos] != b'[' {
            return Err(FluentError::Parse(format!(
                "selector arm expected near {}",
                context(raw, *pos)
            )));
        }
        *pos += 1;
        let close = raw[*pos..]
            .iter()
            .position(|b| *b == b']')
            .map(|i| i + *pos)
            .ok_or_else(|| FluentError::Parse("unclosed arm key".into()))?;
        let key = ruby_strip(&String::from_utf8_lossy(&raw[*pos..close])).to_string();
        *pos = close + 1;
        *pos = skip_placeable_spaces(raw, *pos);
        let elements = parse_elements(raw, pos, true)?;
        variants.push((key, elements.clone()));
        if default_arm {
            default = Some(variants.len() - 1);
        }
        *pos = skip_placeable_spaces(raw, *pos);
        if *pos < raw.len() && raw[*pos] == b'}' {
            *pos += 1;
            break;
        }
    }
    match default {
        Some(default) => Ok(RawElement::Select {
            selector: Box::new(selector),
            variants,
            default,
        }),
        None => Err(FluentError::Parse("selector without default arm".into())),
    }
}

/// Brace balance of the block so far (value section plus attribute
/// sections), ignoring brace characters inside string literals.
fn block_unbalanced(block: &Block) -> bool {
    let mut joined = block.value.join("\n");
    for lines in block.attrs.values() {
        joined.push('\n');
        joined.push_str(&lines.join("\n"));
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

/// A block closes into a Message when its joined patterns (value and
/// every attribute section) parse; a pattern that fails to parse is
/// Junk — the entry is dropped. An attributes-only message has no
/// value (upstream NoValue).
fn build(block: &Block) -> Option<Message> {
    let mut pattern = Some(parse_section(&block.value)?);
    if block.value.iter().all(|l| is_blank(l)) {
        pattern = None;
    }
    let mut attributes = HashMap::new();
    for (name, lines) in &block.attrs {
        attributes.insert(name.clone(), parse_section(lines)?);
    }
    Some(Message {
        id: block.id.clone(),
        pattern,
        attributes,
    })
}

fn parse_section(lines: &[String]) -> Option<Vec<Element>> {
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
    parse_elements(&bytes, &mut pos, false).ok()
}

/// `id = pattern` / `-term = pattern`: ids are
/// `-?[A-Za-z][A-Za-z0-9_-]*`, one optional space or tab after `=`.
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
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
    {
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

/// `.attr = value` — matched against the stripped line; only indented
/// lines may open an attribute section.
fn attr_line(stripped: &str) -> Option<(String, &str)> {
    let bytes = stripped.as_bytes();
    if bytes.first() != Some(&b'.') {
        return None;
    }
    let mut i = 1;
    if i >= bytes.len() || !bytes[i].is_ascii_alphabetic() {
        return None;
    }
    i += 1;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
    {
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
        return Some((stripped[1..i].to_string(), &stripped[k..]));
    }
    None
}

fn close_block(block: &mut Option<Block>, messages: &mut Vec<Message>) {
    if let Some(block) = block.take() {
        if let Some(message) = build(&block) {
            messages.push(message);
        }
    }
}

/// Parser v3 line machine with junk recovery: a message block is its
/// id line plus the lines that follow it (indented lines, blank lines
/// and — while the pattern has unbalanced braces — any line at all).
/// Indented `.attr = value` lines open attribute sections. The block
/// ends at a comment or an id line; an unindented non-blank line with
/// balanced braces ends the block and becomes Junk.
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
            block = Some(Block {
                id,
                value: vec![head.to_string()],
                attrs: HashMap::new(),
                current: Current::Value,
            });
        } else if line.starts_with('#') || (is_blank(line) && block.is_none()) {
            close_block(&mut block, &mut messages);
        } else if is_blank(line) {
            // Lookahead: the blank line is interior to the block when a
            // later line continues it (indented, or the pattern is
            // still unbalanced); otherwise the message ends here.
            let interior = {
                let current = block.as_ref().expect("block checked above");
                let mut j = i + 1;
                while j < lines.len() && is_blank(lines[j]) {
                    j += 1;
                }
                match lines.get(j) {
                    Some(next) => {
                        next.starts_with(' ') || next.starts_with('\t') || block_unbalanced(current)
                    }
                    None => false,
                }
            };
            if interior {
                block
                    .as_mut()
                    .expect("block checked above")
                    .current_section()
                    .push(String::new());
            } else {
                close_block(&mut block, &mut messages);
            }
        } else if block.is_some() && (line.starts_with(' ') || line.starts_with('\t')) {
            let current = block.as_mut().expect("block checked above");
            if let Some((name, value)) = attr_line(ruby_strip(line)) {
                // An indented `.attr = value` line opens an attribute
                // section of the current message.
                current.attrs.insert(name.clone(), vec![value.to_string()]);
                current.current = Current::Attr(name);
            } else {
                // Continuation: indented lines.
                current.current_section().push(line.to_string());
            }
        } else if block
            .as_ref()
            .map_or(false, |current| block_unbalanced(current))
        {
            // While the pattern has unbalanced braces, unindented
            // lines continue it too (a placeable stays open).
            block
                .as_mut()
                .expect("block checked above")
                .current_section()
                .push(line.to_string());
        } else if block.is_some() {
            // An unindented, brace-balanced line ends the block; the
            // line itself is junk outside any message.
            close_block(&mut block, &mut messages);
        }
        // else: junk outside any message — consumed, parsing continues.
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

    pub fn format(
        &self,
        id: &str,
        vars: &HashMap<String, String>,
        attribute: Option<&str>,
    ) -> Result<String, FluentError> {
        let message = self
            .messages
            .get(id)
            .ok_or_else(|| FluentError::Resolution(format!("unknown message {id:?}")))?;
        let pattern = match attribute {
            None => message.pattern.as_ref(),
            Some(attr) => match message.attributes.get(attr) {
                Some(elements) => Some(elements),
                None => {
                    return Err(FluentError::Resolution(format!(
                        "unknown attribute {attr:?} on {id:?}"
                    )));
                }
            },
        };
        let Some(pattern) = pattern else {
            return Err(FluentError::Resolution(format!(
                "message {id:?} has no value"
            )));
        };
        // Direct attribute formatting starts a fresh resolution stack.
        let stack = match attribute {
            Some(_) => Vec::new(),
            None => vec![id.to_string()],
        };
        let budget = Budget::new();
        let formatter = Formatter {
            messages: &self.messages,
            vars: vars.clone(),
            budget: &budget,
        };
        let mut out = String::new();
        formatter.format_pattern(pattern, &stack, &mut out)?;
        Ok(out)
    }
}

/// Formats a raw pattern string directly: parses it as a Fluent
/// pattern and resolves it against the variable bag. The entry point
/// for hosts whose catalogs live outside FTL resources.
pub fn format(
    pattern: &str,
    vars: &HashMap<String, String>,
    messages: &HashMap<String, Message>,
) -> Result<String, FluentError> {
    let bytes = pattern.as_bytes();
    let mut pos = 0;
    let elements = parse_elements(bytes, &mut pos, false)?;
    let budget = Budget::new();
    let formatter = Formatter {
        messages,
        vars: vars.clone(),
        budget: &budget,
    };
    let mut out = String::new();
    formatter.format_pattern(&elements, &[], &mut out)?;
    Ok(out)
}

/// Bounds the number of placeable resolutions per top-level format —
/// the fluent-rs TooManyPlaceables defense (bomb.yaml).
pub struct Budget {
    spent: std::cell::Cell<u32>,
}

impl Budget {
    pub const LIMIT: u32 = 1000;

    fn new() -> Self {
        Budget {
            spent: std::cell::Cell::new(0),
        }
    }

    fn spend(&self) -> Result<(), FluentError> {
        let spent = self.spent.get() + 1;
        self.spent.set(spent);
        if spent > Self::LIMIT {
            return Err(FluentError::Resolution("too many placeables".into()));
        }
        Ok(())
    }
}

struct Formatter<'a> {
    messages: &'a HashMap<String, Message>,
    vars: HashMap<String, String>,
    budget: &'a Budget,
}

impl<'a> Formatter<'a> {
    fn format_pattern(
        &self,
        elements: &[Element],
        stack: &[String],
        out: &mut String,
    ) -> Result<(), FluentError> {
        for element in elements {
            match element {
                Element::Text(text) => out.push_str(text),
                Element::Str(text) => out.push_str(text),
                Element::Var(name) => {
                    self.budget.spend()?;
                    out.push_str(&self.var_string(name));
                }
                Element::MessageRef(id) => self.format_ref(id, stack, out)?,
                Element::MessageAttr { id, attr } => self.format_attr_ref(id, attr, stack, out)?,
                Element::TermRef { id, args } => self.format_term(id, args.as_ref(), stack, out)?,
                Element::TermAttr { id, attr, args } => {
                    self.format_term_attr(id, attr, args.as_ref(), stack, out)?
                }
                Element::FuncRef { name, .. } => out.push_str(&format!("{{{name}()}}")),
                Element::Select {
                    selector,
                    variants,
                    default,
                } => self.format_select(selector, variants, *default, stack, out)?,
            }
        }
        Ok(())
    }

    /// A missing variable renders as its own literal {$name}.
    fn var_string(&self, name: &str) -> String {
        match self.vars.get(name) {
            Some(value) => value.clone(),
            None => format!("{{${name}}}"),
        }
    }

    fn push_stack(stack: &[String], key: &str) -> Vec<String> {
        let mut next = stack.to_vec();
        next.push(key.to_string());
        next
    }

    /// A cyclic reference falls back to its source form and resolution
    /// continues (it does not raise); an unknown message and a
    /// valueless (NoValue) message fall back the same way.
    fn format_ref(&self, id: &str, stack: &[String], out: &mut String) -> Result<(), FluentError> {
        self.budget.spend()?;
        let literal = format!("{{{id}}}");
        let Some(entry) = self.messages.get(id) else {
            out.push_str(&literal);
            return Ok(());
        };
        if stack.iter().any(|known| known == id) {
            out.push_str(&literal);
            return Ok(());
        }
        let Some(pattern) = &entry.pattern else {
            out.push_str(&literal);
            return Ok(());
        };
        self.format_pattern(pattern, &Self::push_stack(stack, id), out)
    }

    /// Attribute chains cycle on their own id.attr keys: an attribute
    /// referencing its own message's VALUE resolves, only attr->attr
    /// chains fall back.
    fn format_attr_ref(
        &self,
        id: &str,
        attr: &str,
        stack: &[String],
        out: &mut String,
    ) -> Result<(), FluentError> {
        self.budget.spend()?;
        let literal = format!("{{{id}.{attr}}}");
        let Some(entry) = self.messages.get(id) else {
            out.push_str(&literal);
            return Ok(());
        };
        let cycle_key = format!("{id}.{attr}");
        if stack.iter().any(|known| known == &cycle_key) {
            out.push_str(&literal);
            return Ok(());
        }
        let Some(elements) = entry.attributes.get(attr) else {
            out.push_str(&literal);
            return Ok(());
        };
        self.format_pattern(elements, &Self::push_stack(stack, &cycle_key), out)
    }

    /// Term parameters bind WITHOUT the outer variables: upstream
    /// semantics — externals are not inherited into term resolution,
    /// only the call arguments are visible inside. Positional
    /// arguments parse but are ignored.
    fn format_term(
        &self,
        id: &str,
        args: Option<&CallArgs>,
        stack: &[String],
        out: &mut String,
    ) -> Result<(), FluentError> {
        self.budget.spend()?;
        let literal = format!("{{{id}}}");
        let Some(entry) = self.messages.get(id) else {
            out.push_str(&literal);
            return Ok(());
        };
        if stack.iter().any(|known| known == id) {
            out.push_str(&literal);
            return Ok(());
        }
        let Some(pattern) = &entry.pattern else {
            out.push_str(&literal);
            return Ok(());
        };
        let mut vars: HashMap<String, String> = HashMap::new();
        if let Some(args) = args {
            for (name, element) in &args.named {
                let mut rendered = String::new();
                self.render_arg(element, stack, &mut rendered)?;
                vars.insert(name.clone(), rendered);
            }
        }
        Formatter {
            messages: self.messages,
            vars,
            budget: self.budget,
        }
        .format_pattern(pattern, &Self::push_stack(stack, id), out)
    }

    /// Term-attribute parameters bind without outer variables, like
    /// term references (upstream: {-ship.gender(style: "chicago")}).
    fn format_term_attr(
        &self,
        id: &str,
        attr: &str,
        args: Option<&CallArgs>,
        stack: &[String],
        out: &mut String,
    ) -> Result<(), FluentError> {
        self.budget.spend()?;
        let literal = format!("{{{id}.{attr}}}");
        let Some(entry) = self.messages.get(id) else {
            out.push_str(&literal);
            return Ok(());
        };
        let cycle_key = format!("{id}.{attr}");
        let Some(elements) = entry.attributes.get(attr) else {
            out.push_str(&literal);
            return Ok(());
        };
        if stack.iter().any(|known| known == &cycle_key) {
            out.push_str(&literal);
            return Ok(());
        }
        let mut vars: HashMap<String, String> = HashMap::new();
        if let Some(args) = args {
            for (name, element) in &args.named {
                let mut rendered = String::new();
                self.render_arg(element, stack, &mut rendered)?;
                vars.insert(name.clone(), rendered);
            }
        }
        Formatter {
            messages: self.messages,
            vars,
            budget: self.budget,
        }
        .format_pattern(elements, &Self::push_stack(stack, &cycle_key), out)
    }

    fn format_select(
        &self,
        selector: &Element,
        variants: &[(String, Vec<Element>)],
        default: usize,
        stack: &[String],
        out: &mut String,
    ) -> Result<(), FluentError> {
        let mut value = String::new();
        self.render_arg(selector, stack, &mut value)?;
        let arm = variants.iter().find(|(key, _)| *key == value);
        let elements = match arm {
            Some((_, elements)) => elements,
            None => &variants[default].1,
        };
        self.format_pattern(elements, stack, out)
    }

    fn render_arg(
        &self,
        element: &Element,
        stack: &[String],
        out: &mut String,
    ) -> Result<(), FluentError> {
        match element {
            Element::Var(name) => {
                self.budget.spend()?;
                out.push_str(&self.var_string(name));
                Ok(())
            }
            Element::Text(text) => {
                out.push_str(text);
                Ok(())
            }
            Element::MessageRef(id) => match self.messages.get(id) {
                Some(entry) => match &entry.pattern {
                    Some(pattern) => {
                        self.format_pattern(pattern, &Self::push_stack(stack, id), out)
                    }
                    None => {
                        out.push_str(&format!("{{{id}}}"));
                        Ok(())
                    }
                },
                None => {
                    out.push_str(&format!("{{{id}}}"));
                    Ok(())
                }
            },
            other => self.format_pattern(std::slice::from_ref(other), stack, out),
        }
    }
}
