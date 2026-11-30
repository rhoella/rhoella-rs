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

/// The bundle's storage. Resources arrive as parsed messages; the
/// id-keyed lookup index builds on first use. Indexing during
/// `add_resource` (SipHash per id plus growth rehashes plus the drop
/// of every duplicate-id overwrite) cost a quarter of the parse
/// profile, and fluent-rs also indexes nothing at parse time — the
/// resource is stored, the bundle hashes on lookup.
#[derive(Debug, Clone)]
enum Store {
    Linear(Vec<Message>),
    Indexed(HashMap<String, Message>),
}

impl Default for Store {
    fn default() -> Self {
        Store::Linear(Vec::new())
    }
}

#[derive(Debug, Default, Clone)]
pub struct Bundle {
    store: std::cell::RefCell<Store>,
}

/// A message block under construction: the id line plus its
/// continuation and attribute sections. Lines borrow from the
/// (possibly normalized) source; the brace balance is maintained
/// incrementally — the reference rescans the joined block on every
/// blank/unindented line, which is quadratic in junk-heavy input.
struct Block<'a> {
    id: String,
    value: Lines<'a>,
    attrs: HashMap<String, Lines<'a>>,
    current: Current,
    /// Open-brace count over the block's lines so far (value plus
    /// attribute sections, in insertion order), ignoring braces inside
    /// string literals.
    open: i32,
    /// Whether the scan is currently inside a string literal.
    in_string: bool,
}

enum Current {
    Value,
    Attr(String),
}

/// A section's lines: the overwhelmingly common single-line case
/// stores the slice inline; only real continuations heap-allocate.
enum Lines<'a> {
    One(&'a str),
    Many(Vec<&'a str>),
}

impl<'a> Lines<'a> {
    fn push(&mut self, line: &'a str) {
        match self {
            Lines::One(_) => {
                let previous = match std::mem::replace(self, Lines::Many(Vec::new())) {
                    Lines::One(previous) => previous,
                    Lines::Many(_) => unreachable!("replaced above"),
                };
                *self = Lines::Many(vec![previous, line]);
            }
            Lines::Many(lines) => lines.push(line),
        }
    }

    fn as_slice(&self) -> &[&'a str] {
        match self {
            Lines::One(line) => std::slice::from_ref(line),
            Lines::Many(lines) => lines,
        }
    }
}

impl<'a> Block<'a> {
    fn new(id: String, head: &'a str) -> Self {
        let mut block = Block {
            id,
            value: Lines::One(head),
            attrs: HashMap::new(),
            current: Current::Value,
            open: 0,
            in_string: false,
        };
        block.scan(head);
        block
    }

    /// Folds a line into the cumulative brace-balance state (newline
    /// separators are no-ops, so per-line folds equal the joined scan)
    /// and appends it to the current section.
    fn push_line(&mut self, line: &'a str) {
        self.scan(line);
        match &mut self.current {
            Current::Value => self.value.push(line),
            Current::Attr(name) => {
                self.attrs
                    .get_mut(name)
                    .expect("attr section exists")
                    .push(line);
            }
        }
    }

    /// An indented `.attr = value` line opens an attribute section of
    /// the current message.
    fn open_attr(&mut self, name: String, value: &'a str) {
        self.scan(value);
        self.attrs.insert(name.clone(), Lines::One(value));
        self.current = Current::Attr(name);
    }

    fn scan(&mut self, line: &str) {
        // Braces and quotes are ASCII; byte iteration skips UTF-8
        // decoding and is balance-equivalent.
        for &byte in line.as_bytes() {
            if self.in_string {
                if byte == b'"' {
                    self.in_string = false;
                }
            } else if byte == b'"' {
                self.in_string = true;
            } else if byte == b'{' {
                self.open += 1;
            } else if byte == b'}' {
                self.open -= 1;
            }
        }
    }

    fn unbalanced(&self) -> bool {
        self.open > 0
    }
}

fn is_blank(line: &str) -> bool {
    // Ruby String#strip's whitespace set: NUL, tab, LF, VT, FF, CR,
    // space — pure ASCII, so byte iteration is equivalent (any other
    // byte, including UTF-8 payload, is non-blank).
    line.bytes()
        .all(|c| matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | 0x00))
}

fn ruby_strip(line: &str) -> &str {
    // The strip set is ASCII, so byte-level trimming slices at the
    // same character boundaries.
    let bytes = line.as_bytes();
    let start = bytes
        .iter()
        .position(|c| !matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | 0x00))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|c| !matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | 0x00))
        .map_or(start, |end| end + 1);
    &line[start..end]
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

/// An allocation-free parse failure: the pattern and position are
/// enough to render the reference message on demand. The junk-heavy
/// upstream corpus fails patterns constantly (junk recovery drops the
/// entry and keeps parsing), so eagerly formatting `context` windows
/// through `format!`/Debug dominated the parse profile — the rendered
/// FluentError only materializes when a caller actually surfaces it
/// (the public pattern-format entry point).
#[derive(Debug, Clone, Copy)]
enum Fail {
    /// identifier expected near {}
    Ident(usize),
    /// expected {:?} near {}
    Expected(u8, usize),
    UnterminatedString,
    BadUnicodeEscape,
    BadEscape,
    /// unsupported placeable near {}
    UnsupportedPlaceable(usize),
    /// unsupported argument near {}
    UnsupportedArgument(usize),
    /// selector arm expected near {}
    SelectorArm(usize),
    SelectorNoDefault,
    UnclosedArmKey,
    TermValueSelector,
    FuncRequiresArgs,
    MessageNotCallable,
    /// expected , or ) in call arguments near {}
    ExpectedCommaOrParen(usize),
}

impl Fail {
    /// Renders the exact message the eager path produced, against the
    /// bytes the scan was running over.
    fn render(self, raw: &[u8]) -> String {
        match self {
            Fail::Ident(pos) => format!("identifier expected near {}", context(raw, pos)),
            Fail::Expected(ch, pos) => {
                format!("expected {:?} near {}", ch as char, context(raw, pos))
            }
            Fail::UnterminatedString => "unterminated string literal".into(),
            Fail::BadUnicodeEscape => "bad unicode escape".into(),
            Fail::BadEscape => "bad escape in string literal".into(),
            Fail::UnsupportedPlaceable(pos) => {
                format!("unsupported placeable near {}", context(raw, pos))
            }
            Fail::UnsupportedArgument(pos) => {
                format!("unsupported argument near {}", context(raw, pos))
            }
            Fail::SelectorArm(pos) => format!("selector arm expected near {}", context(raw, pos)),
            Fail::SelectorNoDefault => "selector without default arm".into(),
            Fail::UnclosedArmKey => "unclosed arm key".into(),
            Fail::TermValueSelector => "term value may not be a selector".into(),
            Fail::FuncRequiresArgs => "function reference requires call arguments".into(),
            Fail::MessageNotCallable => "message is not callable".into(),
            Fail::ExpectedCommaOrParen(pos) => format!(
                "expected , or ) in call arguments near {}",
                context(raw, pos)
            ),
        }
    }
}

type PResult<T> = Result<T, Fail>;

fn ident(raw: &[u8], pos: &mut usize) -> PResult<String> {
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
    Err(Fail::Ident(*pos))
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

fn expect(raw: &[u8], pos: &mut usize, ch: u8) -> PResult<()> {
    if *pos >= raw.len() || raw[*pos] != ch {
        return Err(Fail::Expected(ch, *pos));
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
) -> PResult<Vec<Element>> {
    let mut elements: Vec<RawElement> = Vec::with_capacity(4);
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
            // Text has no escape sequences (backslash is a literal).
            // The run boundaries come from a &str (join slices or the
            // caller's pattern), so the bytes are valid UTF-8: copy
            // the run in one push. (If the invariant were ever
            // violated, fall back to the per-window decode with
            // U+FFFD replacements rather than trusting the bytes.)
            let run_end = text_run_end(raw, *pos, stop_arm);
            buffer.reserve(run_end - *pos);
            match std::str::from_utf8(&raw[*pos..run_end]) {
                Ok(text) => {
                    buffer.push_str(text);
                    *pos = run_end;
                }
                Err(_) => {
                    while *pos < run_end {
                        let ch = raw[*pos];
                        if ch < 0x80 {
                            buffer.push(ch as char);
                            *pos += 1;
                        } else {
                            let len = utf8_len(ch);
                            let end = (*pos + len).min(raw.len());
                            match std::str::from_utf8(&raw[*pos..end]) {
                                Ok(s) => buffer.push_str(s),
                                Err(_) => buffer.push('\u{FFFD}'),
                            }
                            *pos = end;
                        }
                    }
                }
            }
        }
    }
    if !buffer.is_empty() {
        elements.push(RawElement::Text(buffer));
    }
    Ok(merge_adjacent_text(elements))
}

/// The exclusive end of the text run starting at `start`: the next
/// placeable opener — or, inside a select variant, the next arm key
/// or closing brace after intervening whitespace (the same boundary
/// the stop-arm lookahead probes for).
fn text_run_end(raw: &[u8], start: usize, stop_arm: bool) -> usize {
    let mut end = start;
    while end < raw.len() {
        let b = raw[end];
        if b == b'{' {
            break;
        }
        if b >= 0x80 {
            // Non-ASCII bytes belong to the run: consume the whole
            // UTF-8 window so the end stays window-aligned.
            end = (end + utf8_len(b)).min(raw.len());
            continue;
        }
        if stop_arm {
            let mut scan = end;
            while scan < raw.len() && (raw[scan] == b' ' || raw[scan] == b'\t' || raw[scan] == b'\n')
            {
                scan += 1;
            }
            if scan < raw.len() && (raw[scan] == b'*' || raw[scan] == b'[' || raw[scan] == b'}') {
                break;
            }
        }
        end += 1;
    }
    end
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
/// {"\uD83D"}{"\uDE02"} is the astral emoji. A run carrying no string
/// literals concatenates its text directly (the units round-trip is
/// the identity for plain text).
fn merge_adjacent_text(elements: Vec<RawElement>) -> Vec<Element> {
    // No string literals in the pattern: adjacent-text merging is an
    // identity (parse_elements flushes its buffer on every placeable,
    // so two Text elements are never adjacent, and each Text already
    // owns its bytes) — map without re-copying the text.
    if !elements.iter().any(|e| matches!(e, RawElement::Units(_))) {
        return elements.into_iter().map(finalize).collect();
    }
    let mut merged: Vec<Element> = Vec::with_capacity(elements.len());
    let mut text = String::new();
    let mut units: Vec<u32> = Vec::new();
    let mut in_units = false;
    for element in elements {
        match element {
            RawElement::Text(part) => {
                if in_units {
                    units.extend(part.chars().map(|c| c as u32));
                } else {
                    text.push_str(&part);
                }
            }
            RawElement::Units(part) => {
                if !in_units && !text.is_empty() {
                    units.extend(text.chars().map(|c| c as u32));
                    text.clear();
                }
                in_units = true;
                units.extend(part);
            }
            other => {
                flush_run(&mut text, &mut units, &mut in_units, &mut merged);
                merged.push(finalize(other));
            }
        }
    }
    flush_run(&mut text, &mut units, &mut in_units, &mut merged);
    merged
}

fn flush_run(
    text: &mut String,
    units: &mut Vec<u32>,
    in_units: &mut bool,
    merged: &mut Vec<Element>,
) {
    if *in_units {
        if !units.is_empty() {
            let decoded = decode_units(units);
            units.clear();
            merged.push(Element::Text(decoded));
        }
    } else if !text.is_empty() {
        merged.push(Element::Text(std::mem::take(text)));
    }
    *in_units = false;
}

/// Fluent's UTF-16 semantics: pair a high surrogate with a following
/// low surrogate; a lone surrogate or an out-of-range code point (a
/// raw \U escape can exceed the Unicode range) decodes to U+FFFD.
fn decode_units(units: &[u32]) -> String {
    let mut out = String::with_capacity(units.len());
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
fn parse_placeable(raw: &[u8], pos: &mut usize, stop: bool) -> PResult<RawElement> {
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
    Err(Fail::UnsupportedPlaceable(*pos))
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
) -> PResult<RawElement> {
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
                return Err(Fail::TermValueSelector);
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
            return Err(Fail::FuncRequiresArgs);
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
        return Err(Fail::MessageNotCallable);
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
fn parse_call_arguments(raw: &[u8], pos: &mut usize) -> PResult<CallArgs> {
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
            return Err(Fail::ExpectedCommaOrParen(*pos));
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
fn parse_arg_expression(raw: &[u8], pos: &mut usize) -> PResult<Element> {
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
    Err(Fail::UnsupportedArgument(*pos))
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
) -> PResult<Vec<u32>> {
    *pos += 1; // opening quote
    let mut units: Vec<u32> = Vec::new();
    loop {
        if *pos >= raw.len() {
            return Err(Fail::UnterminatedString);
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
                            .map_err(|_| Fail::BadUnicodeEscape)?;
                        units.push(
                            u32::from_str_radix(hex, 16)
                                .map_err(|_| Fail::BadUnicodeEscape)?,
                        );
                        *pos += 6;
                    } else {
                        return Err(Fail::BadUnicodeEscape);
                    }
                }
                Some(b'U') => {
                    if *pos + 8 <= raw.len()
                        && raw[*pos + 2..*pos + 8].iter().all(u8::is_ascii_hexdigit)
                    {
                        let hex = std::str::from_utf8(&raw[*pos + 2..*pos + 8])
                            .map_err(|_| Fail::BadUnicodeEscape)?;
                        units.push(
                            u32::from_str_radix(hex, 16)
                                .map_err(|_| Fail::BadUnicodeEscape)?,
                        );
                        *pos += 8;
                    } else {
                        return Err(Fail::BadUnicodeEscape);
                    }
                }
                Some(e) if matches!(e, b'{' | b'}' | b'\\' | b'"') => {
                    units.push(e as u32);
                    *pos += 2;
                }
                _ => return Err(Fail::BadEscape),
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
                Err(_) => return Err(Fail::BadEscape),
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
) -> PResult<RawElement> {
    let mut variants: Vec<(String, Vec<Element>)> = Vec::with_capacity(2);
    let mut default: Option<usize> = None;
    loop {
        *pos = skip_placeable_spaces(raw, *pos);
        let default_arm = *pos < raw.len() && raw[*pos] == b'*';
        if default_arm {
            *pos += 1;
        }
        if *pos >= raw.len() || raw[*pos] != b'[' {
            return Err(Fail::SelectorArm(*pos));
        }
        *pos += 1;
        let close = raw[*pos..]
            .iter()
            .position(|b| *b == b']')
            .map(|i| i + *pos)
            .ok_or(Fail::UnclosedArmKey)?;
        let key = ruby_strip(&String::from_utf8_lossy(&raw[*pos..close])).to_string();
        *pos = close + 1;
        *pos = skip_placeable_spaces(raw, *pos);
        let elements = parse_elements(raw, pos, true)?;
        variants.push((key, elements));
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
        None => Err(Fail::SelectorNoDefault),
    }
}

/// A block closes into a Message when its joined patterns (value and
/// every attribute section) parse; a pattern that fails to parse is
/// Junk — the entry is dropped. An attributes-only message has no
/// value (upstream NoValue).
fn build<'a>(block: Block<'a>) -> Option<Message> {
    let Block {
        id,
        value,
        attrs,
        ..
    } = block;
    let value = value.as_slice();
    let mut pattern = Some(parse_section(value)?);
    if value.iter().all(|l| is_blank(l)) {
        pattern = None;
    }
    let mut attributes = HashMap::new();
    for (name, lines) in &attrs {
        attributes.insert(name.clone(), parse_section(lines.as_slice())?);
    }
    Some(Message {
        id,
        pattern,
        attributes,
    })
}

fn parse_section(lines: &[&str]) -> Option<Vec<Element>> {
    let prefix = lines
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| l.chars().take_while(|c| *c == ' ' || *c == '\t').count())
        .min()
        .unwrap_or(0);
    if prefix == 0 {
        // The common unindented section: no slicing, no per-line
        // copies — just skip leading blank lines.
        let mut start = 0;
        while lines.len() - start > 1 && is_blank(lines[start]) {
            start += 1;
        }
        return join_and_parse(&lines[start..]);
    }
    // The reference strips by characters (`l[prefix..]` indexes
    // characters, not bytes); slices avoid the per-line String copies.
    let stripped: Vec<&str> = lines.iter().map(|l| skip_chars(l, prefix)).collect();
    let mut start = 0;
    while stripped.len() - start > 1 && is_blank(stripped[start]) {
        start += 1;
    }
    join_and_parse(&stripped[start..])
}

fn join_and_parse(lines: &[&str]) -> Option<Vec<Element>> {
    // The overwhelmingly common single-line section parses in place:
    // joining it would only copy the line into a fresh buffer.
    let owned;
    let text: &str = if lines.len() == 1 {
        lines[0]
    } else {
        let mut joined = String::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                joined.push('\n');
            }
            joined.push_str(line);
        }
        owned = joined;
        &owned
    };
    // A placeable-free section parses to exactly one text element (the
    // source is a &str, so no invalid-UTF-8 replacement can arise) —
    // skip the element pipeline.
    if !text.contains('{') {
        return Some(vec![Element::Text(text.to_string())]);
    }
    let bytes = text.as_bytes();
    let mut pos = 0;
    parse_elements(bytes, &mut pos, false).ok()
}

/// Parses a raw pattern directly (the public pattern-format entry
/// point): failures render the reference message here — the only
/// place a parse failure ever surfaces.
fn parse_pattern_public(raw: &[u8]) -> PResult<Vec<Element>> {
    let mut pos = 0;
    parse_elements(raw, &mut pos, false)
}

/// The remainder of `line` after its first `n` characters.
fn skip_chars(line: &str, n: usize) -> &str {
    // A leading run of ASCII spaces/tabs counts characters 1:1.
    let leading = line.len() - line.trim_start_matches([' ', '\t']).len();
    if leading >= n {
        return &line[n..];
    }
    match line.char_indices().nth(n) {
        Some((offset, _)) => &line[offset..],
        None => "",
    }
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

fn close_block<'a>(block: &mut Option<Block<'a>>, messages: &mut Vec<Message>) {
    if let Some(block) = block.take() {
        if let Some(message) = build(block) {
            messages.push(message);
        }
    }
}

/// The next line of `rest` and what follows it — a lazy `split('\n')`
/// that never materializes the line vector (materializing it dominated
/// the parse profile: ~970 fat-pointer pushes plus repeated growth).
/// An exhausted `rest` yields no lines; a final line without a
/// terminator yields itself and an empty tail.
fn next_line(rest: &str) -> Option<(&str, &str)> {
    if rest.is_empty() {
        return None;
    }
    match rest.split_once('\n') {
        Some((line, tail)) => Some((line, tail)),
        None => Some((rest, "")),
    }
}

/// Parser v3 line machine with junk recovery: a message block is its
/// id line plus the lines that follow it (indented lines, blank lines
/// and — while the pattern has unbalanced braces — any line at all).
/// Indented `.attr = value` lines open attribute sections. The block
/// ends at a comment or an id line; an unindented non-blank line with
/// balanced braces ends the block and becomes Junk.
pub fn parse(source: &str) -> Result<Vec<Message>, FluentError> {
    // Line terminators are CR, LF and CRLF; a CR-free source (the
    // common case) parses without copying.
    let normalized;
    let source = if source.contains('\r') {
        normalized = source.replace("\r\n", "\n").replace('\r', "\n");
        normalized.as_str()
    } else {
        source
    };
    // Fixture-sized presize: one growth ladder fewer for the message
    // vector (a corpus rarely carries fewer than a handful of
    // messages, and the exact count is unknown until scanned).
    let mut messages: Vec<Message> = Vec::with_capacity(16);
    let mut block: Option<Block> = None;
    let mut rest = source;
    while let Some((line, remainder)) = next_line(rest) {
        rest = remainder;
        if let Some((id, head)) = id_line(line) {
            close_block(&mut block, &mut messages);
            block = Some(Block::new(id, head));
        } else if line.starts_with('#') {
            close_block(&mut block, &mut messages);
        } else if is_blank(line) {
            if block.is_none() {
                close_block(&mut block, &mut messages);
                continue;
            }
            // Lookahead: the blank line is interior to the block when a
            // later line continues it (indented, or the pattern is
            // still unbalanced); otherwise the message ends here. The
            // scan borrows forward without consuming.
            let interior = {
                let current = block.as_ref().expect("block checked above");
                let mut found = None;
                let mut t = rest;
                while let Some((next, tail)) = next_line(t) {
                    if is_blank(next) {
                        t = tail;
                    } else {
                        found = Some(next);
                        break;
                    }
                }
                match found {
                    Some(next) => {
                        next.starts_with(' ') || next.starts_with('\t') || current.unbalanced()
                    }
                    None => false,
                }
            };
            if interior {
                block
                    .as_mut()
                    .expect("block checked above")
                    .push_line("");
            } else {
                close_block(&mut block, &mut messages);
            }
        } else if block.is_some() && (line.starts_with(' ') || line.starts_with('\t')) {
            let current = block.as_mut().expect("block checked above");
            if let Some((name, value)) = attr_line(ruby_strip(line)) {
                current.open_attr(name, value);
            } else {
                // Continuation: indented lines.
                current.push_line(line);
            }
        } else if block.as_ref().map_or(false, |current| current.unbalanced()) {
            // While the pattern has unbalanced braces, unindented
            // lines continue it too (a placeable stays open).
            block
                .as_mut()
                .expect("block checked above")
                .push_line(line);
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
        if let Store::Linear(messages) = &mut *self.store.borrow_mut() {
            messages.extend(parse(source)?);
        } else {
            // An indexed bundle gains more resources: parse, then fold
            // them in (insertion order keeps the last-wins overwrite
            // semantics of the linear fold).
            let messages = parse(source)?;
            if let Store::Indexed(index) = &mut *self.store.borrow_mut() {
                for message in messages {
                    index.insert(message.id.clone(), message);
                }
            }
        }
        Ok(self)
    }

    /// The id-keyed index, built from the linear store on first use.
    fn indexed(&self) -> std::cell::Ref<'_, HashMap<String, Message>> {
        {
            let mut store = self.store.borrow_mut();
            if let Store::Linear(messages) = &mut *store {
                let mut index = HashMap::with_capacity(messages.len());
                for message in messages.drain(..) {
                    index.insert(message.id.clone(), message);
                }
                *store = Store::Indexed(index);
            }
        }
        std::cell::Ref::map(self.store.borrow(), |store| match store {
            Store::Indexed(index) => index,
            Store::Linear(_) => unreachable!("indexed above"),
        })
    }

    pub fn format(
        &self,
        id: &str,
        vars: &HashMap<String, String>,
        attribute: Option<&str>,
    ) -> Result<String, FluentError> {
        // Catalog patterns are short; 32 bytes absorbs most outputs
        // without the growth ladder (8 -> 16 -> 32 -> 64).
        let mut out = String::with_capacity(32);
        self.format_into(id, vars, attribute, &mut out)?;
        Ok(out)
    }

    /// Formats into a caller-provided buffer and returns the number of
    /// bytes appended — the allocation-free core of `format`.
    pub fn format_into(
        &self,
        id: &str,
        vars: &HashMap<String, String>,
        attribute: Option<&str>,
        out: &mut String,
    ) -> Result<usize, FluentError> {
        let before = out.len();
        let messages = self.indexed();
        let message = messages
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
        // Direct attribute formatting starts a fresh resolution scope
        // with no entry frame. Value formats seed the root frame; the
        // reference stack below it only fills when a pattern actually
        // nests another message, so a leaf pattern never allocates.
        // The variable bag is borrowed, not cloned; term scopes
        // replace it with their call arguments.
        let root = match attribute {
            Some(_) => None,
            None => Some((id, None)),
        };
        let mut scope = Scope {
            root,
            stack: Vec::new(),
        };
        let budget = Budget::new();
        let formatter = Formatter {
            messages: &messages,
            vars,
            local: Vec::new(),
            term_scope: false,
            budget: &budget,
        };
        formatter.format_pattern(pattern, &mut scope, out)?;
        Ok(out.len() - before)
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
    let elements =
        parse_pattern_public(bytes).map_err(|fail| FluentError::Parse(fail.render(bytes)))?;
    let budget = Budget::new();
    let formatter = Formatter {
        messages,
        vars,
        local: Vec::new(),
        term_scope: false,
        budget: &budget,
    };
    let mut out = String::new();
    let mut scope = Scope {
        root: None,
        stack: Vec::new(),
    };
    formatter.format_pattern(&elements, &mut scope, &mut out)?;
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

/// The reference-resolution cycle scope: the entry frame (`root` —
/// `(id, attribute)`, `None` for a direct attribute format) plus the
/// frames pushed by nested references, so cycle keys never allocate.
struct Scope<'s> {
    root: Option<(&'s str, Option<&'s str>)>,
    stack: Vec<(&'s str, Option<&'s str>)>,
}

impl<'s> Scope<'s> {
    fn on_stack(&self, id: &str, attr: Option<&str>) -> bool {
        if self.root == Some((id, attr)) {
            return true;
        }
        self.stack.iter().any(|&(key, slot)| key == id && slot == attr)
    }

    fn push(&mut self, frame: (&'s str, Option<&'s str>)) {
        self.stack.push(frame);
    }

    fn pop(&mut self) {
        self.stack.pop();
    }
}

struct Formatter<'a, 'v> {
    messages: &'a HashMap<String, Message>,
    /// The outer variable bag — ignored inside a term scope.
    vars: &'v HashMap<String, String>,
    /// Term parameter bindings in call order.
    local: Vec<(&'v str, String)>,
    /// A term scope resolves variables from `local` only: term
    /// parameters bind WITHOUT the outer variables (upstream
    /// semantics — externals are not inherited into term resolution).
    term_scope: bool,
    budget: &'a Budget,
}

impl<'a, 'v> Formatter<'a, 'v> {
    /// The value for variable `name`, or None when missing (a missing
    /// variable renders as its own literal {$name}).
    fn var_lookup(&self, name: &str) -> Option<&str> {
        for (key, value) in &self.local {
            if *key == name {
                return Some(value.as_str());
            }
        }
        if self.term_scope {
            return None;
        }
        self.vars.get(name).map(String::as_str)
    }

    /// The source-form fallback for a reference: {id} / {id.attr}.
    fn push_missing(out: &mut String, id: &str, attr: Option<&str>) {
        out.push('{');
        out.push_str(id);
        if let Some(attr) = attr {
            out.push('.');
            out.push_str(attr);
        }
        out.push('}');
    }

    fn format_pattern<'s>(
        &self,
        elements: &'s [Element],
        scope: &mut Scope<'s>,
        out: &mut String,
    ) -> Result<(), FluentError>
    where
        'a: 's,
        'v: 's,
    {
        for element in elements {
            match element {
                Element::Text(text) => out.push_str(text),
                Element::Str(text) => out.push_str(text),
                Element::Var(name) => {
                    self.budget.spend()?;
                    match self.var_lookup(name) {
                        Some(value) => out.push_str(value),
                        None => {
                            out.push_str("{$");
                            out.push_str(name);
                            out.push('}');
                        }
                    }
                }
                Element::MessageRef(id) => self.format_ref(id, scope, out)?,
                Element::MessageAttr { id, attr } => self.format_attr_ref(id, attr, scope, out)?,
                Element::TermRef { id, args } => self.format_term(id, args.as_ref(), scope, out)?,
                Element::TermAttr { id, attr, args } => {
                    self.format_term_attr(id, attr, args.as_ref(), scope, out)?
                }
                Element::FuncRef { name, .. } => {
                    out.push('{');
                    out.push_str(name);
                    out.push_str("()}");
                }
                Element::Select {
                    selector,
                    variants,
                    default,
                } => self.format_select(selector, variants, *default, scope, out)?,
            }
        }
        Ok(())
    }

    /// A cyclic reference falls back to its source form and resolution
    /// continues (it does not raise); an unknown message and a
    /// valueless (NoValue) message fall back the same way.
    fn format_ref<'s>(
        &self,
        id: &'s str,
        scope: &mut Scope<'s>,
        out: &mut String,
    ) -> Result<(), FluentError>
    where
        'a: 's,
        'v: 's,
    {
        self.budget.spend()?;
        let Some(entry) = self.messages.get(id) else {
            Self::push_missing(out, id, None);
            return Ok(());
        };
        if scope.on_stack(id, None) {
            Self::push_missing(out, id, None);
            return Ok(());
        }
        let Some(pattern) = &entry.pattern else {
            Self::push_missing(out, id, None);
            return Ok(());
        };
        scope.push((id, None));
        let resolved = self.format_pattern(pattern, scope, out);
        scope.pop();
        resolved
    }

    /// Attribute chains cycle on their own id.attr keys: an attribute
    /// referencing its own message's VALUE resolves, only attr->attr
    /// chains fall back.
    fn format_attr_ref<'s>(
        &self,
        id: &'s str,
        attr: &'s str,
        scope: &mut Scope<'s>,
        out: &mut String,
    ) -> Result<(), FluentError>
    where
        'a: 's,
        'v: 's,
    {
        self.budget.spend()?;
        let Some(entry) = self.messages.get(id) else {
            Self::push_missing(out, id, Some(attr));
            return Ok(());
        };
        if scope.on_stack(id, Some(attr)) {
            Self::push_missing(out, id, Some(attr));
            return Ok(());
        }
        let Some(elements) = entry.attributes.get(attr) else {
            Self::push_missing(out, id, Some(attr));
            return Ok(());
        };
        scope.push((id, Some(attr)));
        let resolved = self.format_pattern(elements, scope, out);
        scope.pop();
        resolved
    }

    /// Term parameters bind WITHOUT the outer variables: upstream
    /// semantics — externals are not inherited into term resolution,
    /// only the call arguments are visible inside. Positional
    /// arguments parse but are ignored.
    fn format_term<'s>(
        &self,
        id: &'s str,
        args: Option<&'s CallArgs>,
        scope: &mut Scope<'s>,
        out: &mut String,
    ) -> Result<(), FluentError>
    where
        'a: 's,
        'v: 's,
    {
        self.budget.spend()?;
        let Some(entry) = self.messages.get(id) else {
            Self::push_missing(out, id, None);
            return Ok(());
        };
        if scope.on_stack(id, None) {
            Self::push_missing(out, id, None);
            return Ok(());
        }
        let Some(pattern) = &entry.pattern else {
            Self::push_missing(out, id, None);
            return Ok(());
        };
        let local = self.render_named_args(args, scope)?;
        scope.push((id, None));
        let resolved = Formatter {
            messages: self.messages,
            vars: self.vars,
            local,
            term_scope: true,
            budget: self.budget,
        }
        .format_pattern(pattern, scope, out);
        scope.pop();
        resolved
    }

    /// Term-attribute parameters bind without outer variables, like
    /// term references (upstream: {-ship.gender(style: "chicago")}).
    fn format_term_attr<'s>(
        &self,
        id: &'s str,
        attr: &'s str,
        args: Option<&'s CallArgs>,
        scope: &mut Scope<'s>,
        out: &mut String,
    ) -> Result<(), FluentError>
    where
        'a: 's,
        'v: 's,
    {
        self.budget.spend()?;
        let Some(entry) = self.messages.get(id) else {
            Self::push_missing(out, id, Some(attr));
            return Ok(());
        };
        let Some(elements) = entry.attributes.get(attr) else {
            Self::push_missing(out, id, Some(attr));
            return Ok(());
        };
        if scope.on_stack(id, Some(attr)) {
            Self::push_missing(out, id, Some(attr));
            return Ok(());
        }
        let local = self.render_named_args(args, scope)?;
        scope.push((id, Some(attr)));
        let resolved = Formatter {
            messages: self.messages,
            vars: self.vars,
            local,
            term_scope: true,
            budget: self.budget,
        }
        .format_pattern(elements, scope, out);
        scope.pop();
        resolved
    }

    /// Named call arguments render eagerly into the term scope's
    /// parameter bindings (names borrow from the parsed arguments).
    fn render_named_args<'s>(
        &self,
        args: Option<&'s CallArgs>,
        scope: &mut Scope<'s>,
    ) -> Result<Vec<(&'s str, String)>, FluentError>
    where
        'a: 's,
        'v: 's,
    {
        let mut local: Vec<(&'s str, String)> = Vec::new();
        if let Some(args) = args {
            for (name, element) in &args.named {
                let mut rendered = String::new();
                self.render_arg(element, scope, &mut rendered)?;
                local.push((name.as_str(), rendered));
            }
        }
        Ok(local)
    }

    fn format_select<'s>(
        &self,
        selector: &'s Element,
        variants: &'s [(String, Vec<Element>)],
        default: usize,
        scope: &mut Scope<'s>,
        out: &mut String,
    ) -> Result<(), FluentError>
    where
        'a: 's,
        'v: 's,
    {
        let mut value = String::new();
        self.render_arg(selector, scope, &mut value)?;
        let arm = variants.iter().find(|(key, _)| *key == value);
        let elements = match arm {
            Some((_, elements)) => elements,
            None => &variants[default].1,
        };
        self.format_pattern(elements, scope, out)
    }

    fn render_arg<'s>(
        &self,
        element: &'s Element,
        scope: &mut Scope<'s>,
        out: &mut String,
    ) -> Result<(), FluentError>
    where
        'a: 's,
        'v: 's,
    {
        match element {
            Element::Var(name) => {
                self.budget.spend()?;
                match self.var_lookup(name) {
                    Some(value) => out.push_str(value),
                    None => {
                        out.push_str("{$");
                        out.push_str(name);
                        out.push('}');
                    }
                }
                Ok(())
            }
            Element::Text(text) => {
                out.push_str(text);
                Ok(())
            }
            Element::MessageRef(id) => match self.messages.get(id) {
                Some(entry) => match &entry.pattern {
                    Some(pattern) => {
                        scope.push((id, None));
                        let resolved = self.format_pattern(pattern, scope, out);
                        scope.pop();
                        resolved
                    }
                    None => {
                        Self::push_missing(out, id, None);
                        Ok(())
                    }
                },
                None => {
                    Self::push_missing(out, id, None);
                    Ok(())
                }
            },
            other => self.format_pattern(std::slice::from_ref(other), scope, out),
        }
    }
}
