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

/// A resolved placeable: either its bytes already merged into the
/// pending text run (string literals via the carry accumulator,
/// number literals) or an expression that ends the run.
enum Piece {
    Merged,
    Element(Element),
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

/// Zero-copy pattern element: names and text are byte ranges into the
/// owning resource's text buffer; only decoded literals, numbers and
/// select keys own bytes at parse time. Materializes to `Element` on
/// first format (fluent-rs's slice discipline).
#[derive(Debug, Clone)]
enum SpanElement {
    /// One contiguous text run.
    Text(u32, u32),
    /// A decoded run (string-literal units, number literals) that
    /// carries no source bytes.
    TextDecoded(String),
    /// A run interleaving spans and decoded pieces, in order.
    TextMixed(Vec<SpanRunPart>),
    /// A decoded string literal (select selectors, call arguments).
    Str(String),
    Var(u32, u32),
    MessageRef(u32, u32),
    MessageAttr(u32, u32, u32, u32),
    TermRef {
        id: (u32, u32),
        args: Option<SpanCallArgs>,
    },
    TermAttr {
        id: (u32, u32),
        attr: (u32, u32),
        args: Option<SpanCallArgs>,
    },
    FuncRef {
        name: (u32, u32),
        args: SpanCallArgs,
    },
    Select {
        selector: Box<SpanElement>,
        /// Arm keys are stripped ranges into the resource text; the
        /// materialized key builds its String from the range.
        variants: Vec<((u32, u32), Vec<SpanElement>)>,
        default: usize,
    },
}

/// One piece of a mixed run.
#[derive(Debug, Clone)]
enum SpanRunPart {
    Span(u32, u32),
    Decoded(String),
}

/// Call arguments over span elements (names are ranges).
#[derive(Debug, Clone)]
struct SpanCallArgs {
    named: Vec<(u32, u32, SpanElement)>,
    positional: Vec<SpanElement>,
}

/// A parsed pattern: element spans are relative to `base` within the
/// resource text.
#[derive(Debug, Clone)]
struct SpanPattern {
    base: u32,
    elements: Vec<SpanElement>,
}

/// A parsed message: id and attribute names are ranges into the
/// resource text.
#[derive(Debug, Clone)]
struct SpanMessage {
    id: (u32, u32),
    /// `None` for an attributes-only message (upstream NoValue).
    value: Option<SpanPattern>,
    attrs: Vec<((u32, u32), SpanPattern)>,
}

/// One resource's parse: the owned text (the caller's source, CR
/// normalized when needed, with joined multi-line sections appended)
/// and the messages whose spans index into it.
#[derive(Debug, Clone)]
struct Resource {
    text: String,
    messages: Vec<SpanMessage>,
}

/// The bundle's storage. Resources arrive as parsed messages; the
/// id-keyed lookup index builds on first use. Indexing during
/// `add_resource` (SipHash per id plus growth rehashes plus the drop
/// of every duplicate-id overwrite) cost a quarter of the parse
/// profile, and fluent-rs also indexes nothing at parse time — the
/// resource is stored, the bundle hashes on lookup.
#[derive(Debug, Clone)]
enum Store {
    Linear(Vec<Resource>),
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

/// A message block under construction: the id range plus the line
/// ranges of its continuation and attribute sections. Every range
/// indexes the resource text; no per-line fat pointers are kept.
/// The brace balance is threaded incrementally: the line scan is fused
/// into the resource cursor's single pass, and each pushed line
/// applies its fresh-state delta (identical to a threaded fold while
/// no string is open; the rare cross-line string re-scans with the
/// threaded state).
struct Block {
    id: (u32, u32),
    value: Lines,
    attrs: Vec<((u32, u32), Lines)>,
    current: Current,
    /// Open-brace count over the block's lines so far (value plus
    /// attribute sections, in insertion order), ignoring braces inside
    /// string literals.
    open: i32,
    /// Whether the threaded scan is currently inside a string literal.
    in_string: bool,
    /// Blank lines seen since the last content line. Their interiority
    /// is decided by the NEXT content line (lag), so the cursor never
    /// re-reads a byte: a blank run that turns out interior is flushed
    /// into the current section before the deciding line is pushed; a
    /// run that turns out terminal is dropped when the block closes.
    pending_blanks: Vec<(u32, u32)>,
}

enum Current {
    Value,
    Attr((u32, u32)),
}

/// A section's lines: the overwhelmingly common single-line case
/// stores the range inline; only real continuations heap-allocate.
enum Lines {
    One((u32, u32)),
    Many(Vec<(u32, u32)>),
}

impl Lines {
    fn push(&mut self, line: (u32, u32)) {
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

    fn as_slice(&self) -> &[(u32, u32)] {
        match self {
            Lines::One(line) => std::slice::from_ref(line),
            Lines::Many(lines) => lines,
        }
    }
}

impl Block {
    fn new(bytes: &[u8], id: (u32, u32), head: (u32, u32)) -> Self {
        let mut block = Block {
            id,
            value: Lines::One(head),
            attrs: Vec::new(),
            current: Current::Value,
            open: 0,
            in_string: false,
            pending_blanks: Vec::new(),
        };
        block.scan(bytes, head);
        block
    }

    /// Folds a line into the cumulative brace-balance state (newline
    /// separators are no-ops, so per-line folds equal the joined scan).
    /// Braces and quotes are ASCII; a byte walk is balance-equivalent.
    fn scan(&mut self, bytes: &[u8], line: (u32, u32)) {
        let (delta, in_string) =
            threaded_scan(bytes, line.0 as usize, line.1 as usize, self.in_string);
        self.open += delta;
        self.in_string = in_string;
    }

    /// Emits the pending blank run into the current section (in
    /// arrival order, before the deciding line).
    fn flush_blanks(&mut self) {
        let blanks = std::mem::take(&mut self.pending_blanks);
        for range in blanks {
            match &mut self.current {
                Current::Value => self.value.push(range),
                Current::Attr(name) => {
                    let current = self
                        .attrs
                        .iter_mut()
                        .find(|(existing, _)| *existing == *name)
                        .expect("attr section exists");
                    current.1.push(range);
                }
            }
        }
    }

    /// An indented `.attr = value` line opens an attribute section of
    /// the current message. A repeated name reopens its section
    /// (HashMap last-wins semantics preserved at materialization).
    fn open_attr(&mut self, name: (u32, u32), value: (u32, u32)) {
        match self.attrs.iter_mut().find(|(existing, _)| *existing == name) {
            Some((_, lines)) => *lines = Lines::One(value),
            None => self.attrs.push((name, Lines::One(value))),
        }
        self.current = Current::Attr(name);
    }

    fn push_line(&mut self, line: (u32, u32)) {
        match &mut self.current {
            Current::Value => self.value.push(line),
            Current::Attr(name) => {
                let current = self
                    .attrs
                    .iter_mut()
                    .find(|(existing, _)| *existing == *name)
                    .expect("attr section exists");
                current.1.push(line);
            }
        }
    }

    fn unbalanced(&self) -> bool {
        self.open > 0
    }
}

/// Quote-aware brace delta over one line whose string state continues
/// from the block (fresh-state scans fuse into the cursor loop).
fn threaded_scan(bytes: &[u8], start: usize, end: usize, mut in_string: bool) -> (i32, bool) {
    let mut open = 0i32;
    let mut i = start;
    while i < end {
        let byte = bytes[i];
        if in_string {
            if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
        } else if byte == b'{' {
            open += 1;
        } else if byte == b'}' {
            open -= 1;
        }
        i += 1;
    }
    (open, in_string)
}

/// Blankness over a byte range — Ruby String#strip's whitespace set:
/// NUL, tab, LF, VT, FF, CR, space (any other byte, including UTF-8
/// payload, is non-blank). Empty ranges are blank.
fn is_blank_range(bytes: &[u8], range: (u32, u32)) -> bool {
    bytes[range.0 as usize..range.1 as usize]
        .iter()
        .all(|c| matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | 0x00))
}

/// Ruby `String#strip` over a byte range: the bounds of the payload
/// between the leading and trailing whitespace runs. An all-blank
/// range strips to an empty range at its start.
fn strip_range(bytes: &[u8], range: (u32, u32)) -> (u32, u32) {
    let (start, end) = (range.0 as usize, range.1 as usize);
    let is_ws = |c: u8| matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | 0x00);
    let first = match bytes[start..end].iter().position(|c| !is_ws(*c)) {
        Some(offset) => start + offset,
        None => return (range.0, range.0),
    };
    let last = bytes[first..end]
        .iter()
        .rposition(|c| !is_ws(*c))
        .map_or(first, |back| first + back + 1);
    (first as u32, last as u32)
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
    is_uppercase_range(name.as_bytes(), (0, name.len() as u32))
}

/// Range form of `is_uppercase` (no copy).
fn is_uppercase_range(raw: &[u8], name: (u32, u32)) -> bool {
    let bytes = &raw[name.0 as usize..name.1 as usize];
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
    let mut elements: Vec<Element> = Vec::with_capacity(4);
    let mut run = String::new();
    // A pending high surrogate: a string literal's trailing high
    // surrogate pairs with the next unit — even a following literal's
    // — so it stays pending across elements of the run.
    let mut carry: Option<u32> = None;
    // Reused scratch for one string literal's UTF-16 units.
    let mut scratch = Vec::new();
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
            flush_run(&mut run, &mut carry, &mut elements);
            *pos += 1;
            match parse_placeable(
                raw,
                pos,
                stop_arm,
                &mut run,
                &mut carry,
                &mut scratch,
            )? {
                Piece::Merged => {}
                Piece::Element(element) => elements.push(element),
            }
        } else {
            // Text has no escape sequences (backslash is a literal).
            // Text joins the run AFTER any pending units (the run is
            // one decoded stream), so settle the carry first. The run
            // boundaries come from a &str (join slices or the caller's
            // pattern), so the bytes are valid UTF-8: copy the run in
            // one push. (If the invariant were ever violated, fall
            // back to the per-window decode with U+FFFD replacements
            // rather than trusting the bytes.)
            let run_end = text_run_end(raw, *pos, stop_arm);
            flush_carry(&mut run, &mut carry);
            run.reserve(run_end - *pos);
            match std::str::from_utf8(&raw[*pos..run_end]) {
                Ok(text) => {
                    run.push_str(text);
                    *pos = run_end;
                }
                Err(_) => {
                    while *pos < run_end {
                        let ch = raw[*pos];
                        if ch < 0x80 {
                            run.push(ch as char);
                            *pos += 1;
                        } else {
                            let len = utf8_len(ch);
                            let end = (*pos + len).min(raw.len());
                            match std::str::from_utf8(&raw[*pos..end]) {
                                Ok(s) => run.push_str(s),
                                Err(_) => run.push('\u{FFFD}'),
                            }
                            *pos = end;
                        }
                    }
                }
            }
        }
    }
    flush_run(&mut run, &mut carry, &mut elements);
    Ok(elements)
}

/// Ends the run: settle a pending lone surrogate (it renders U+FFFD)
/// and push the accumulated text as one element.
fn flush_run(run: &mut String, carry: &mut Option<u32>, elements: &mut Vec<Element>) {
    flush_carry(run, carry);
    if !run.is_empty() {
        elements.push(Element::Text(std::mem::take(run)));
    }
}

fn flush_carry(run: &mut String, carry: &mut Option<u32>) {
    if carry.take().is_some() {
        run.push('\u{FFFD}');
    }
}

/// Extends the run with UTF-16 code units — Fluent semantics: a high
/// surrogate pairs with the following low surrogate (which may arrive
/// with a later literal); a lone surrogate or an out-of-range code
/// point (a raw \U escape can exceed the Unicode range) decodes to
/// U+FFFD.
fn push_units(run: &mut String, carry: &mut Option<u32>, units: &[u32]) {
    for &unit in units {
        if let Some(high) = carry.take() {
            if (0xDC00..=0xDFFF).contains(&unit) {
                let c = 0x10000 + ((high - 0xD800) << 10) + (unit - 0xDC00);
                run.push(char::from_u32(c).unwrap_or('\u{FFFD}'));
                continue;
            }
            run.push('\u{FFFD}');
        }
        if (0xD800..=0xDBFF).contains(&unit) {
            *carry = Some(unit);
        } else if (0xD800..=0xDFFF).contains(&unit) {
            run.push('\u{FFFD}');
        } else {
            run.push(char::from_u32(unit).unwrap_or('\u{FFFD}'));
        }
    }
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

/// Placeable := "{" Expression "}". String literals and number
/// literals merge into the caller's pending text run (a string
/// literal's UTF-16 units flow through the carry accumulator, so a
/// surrogate pair may straddle adjacent literals); everything else
/// resolves to an element that ends the run.
fn parse_placeable(
    raw: &[u8],
    pos: &mut usize,
    stop: bool,
    run: &mut String,
    carry: &mut Option<u32>,
    scratch: &mut Vec<u32>,
) -> PResult<Piece> {
    *pos = skip_placeable_spaces(raw, *pos);
    if *pos < raw.len() && raw[*pos] == b'{' {
        // Placeables nest: { { "Foo" } }.
        *pos += 1;
        let inner = parse_placeable(raw, pos, stop, run, carry, scratch)?;
        *pos = skip_placeable_spaces(raw, *pos);
        expect(raw, pos, b'}')?;
        return Ok(inner);
    }
    if *pos < raw.len() && raw[*pos] == b'"' {
        // A string literal may be a select selector.
        scratch.clear();
        parse_string_literal(raw, pos, true, scratch)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            *pos += 2;
            let selector = decode_units(scratch);
            return parse_select(raw, pos, Element::Str(selector)).map(Piece::Element);
        }
        push_units(run, carry, scratch);
        expect(raw, pos, b'}')?;
        return Ok(Piece::Merged);
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_digit() || raw[*pos] == b'-') {
        if let Some((range, len)) = scan_number_open(raw, *pos) {
            // A number literal may be a select selector. The owned
            // path materializes the decoded text from the range (the
            // source bytes ARE the decoded text).
            let (a, b) = range;
            *pos += len;
            *pos = skip_placeable_spaces(raw, *pos);
            if at(raw, *pos, b"->") {
                *pos += 2;
                let text = String::from_utf8_lossy(&raw[a as usize..b as usize]).into_owned();
                return parse_select(raw, pos, Element::Text(text)).map(Piece::Element);
            }
            flush_carry(run, carry);
            run.push_str(std::str::from_utf8(&raw[a as usize..b as usize]).unwrap_or(""));
            expect(raw, pos, b'}')?;
            return Ok(Piece::Merged);
        }
    }
    if *pos < raw.len() && raw[*pos] == b'$' {
        *pos += 1;
        let name = ident(raw, pos)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            *pos += 2;
            return parse_select(raw, pos, Element::Var(name)).map(Piece::Element);
        }
        expect(raw, pos, b'}')?;
        return Ok(Piece::Element(Element::Var(name)));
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
) -> PResult<Piece> {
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
            return parse_select(
                raw,
                pos,
                Element::TermAttr {
                    id: name.to_string(),
                    attr,
                    args,
                },
            )
            .map(Piece::Element);
        }
        expect(raw, pos, b'}')?;
        return Ok(Piece::Element(match attribute {
            Some(attr) => Element::TermAttr {
                id: name.to_string(),
                attr,
                args,
            },
            None => Element::TermRef {
                id: name.to_string(),
                args,
            },
        }));
    }
    if is_uppercase(name) {
        if !has_call {
            return Err(Fail::FuncRequiresArgs);
        }
        let args = parse_call_arguments(raw, pos)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            *pos += 2;
            return parse_select(
                raw,
                pos,
                Element::FuncRef {
                    name: name.to_string(),
                    args,
                },
            )
            .map(Piece::Element);
        }
        expect(raw, pos, b'}')?;
        return Ok(Piece::Element(Element::FuncRef {
            name: name.to_string(),
            args,
        }));
    }
    // Message callees are Junk per the grammar.
    if has_call {
        return Err(Fail::MessageNotCallable);
    }
    *pos = skip_placeable_spaces(raw, *pos);
    if at(raw, *pos, b"->") {
        *pos += 2;
        let element = match attribute {
            Some(attr) => Element::MessageAttr { id: name.to_string(), attr },
            None => Element::MessageRef(name.to_string()),
        };
        return parse_select(raw, pos, element).map(Piece::Element);
    }
    expect(raw, pos, b'}')?;
    Ok(Piece::Element(match attribute {
        Some(attr) => Element::MessageAttr {
            id: name.to_string(),
            attr,
        },
        None => Element::MessageRef(name.to_string()),
    }))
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
        let mut units = Vec::new();
        let _ = parse_string_literal(raw, pos, true, &mut units)?;
        return Ok(Element::Str(decode_units(&units)));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_digit() || raw[*pos] == b'-') {
        if let Some((range, len)) = scan_number_open(raw, *pos) {
            *pos += len;
            let text = String::from_utf8_lossy(&raw[range.0 as usize..range.1 as usize])
                .into_owned();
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
/// checks for `->` or `}` itself). The literal's source bytes ARE its
/// decoded text (ASCII digits, dot and minus), so a byte range is
/// returned and no copy is made.
fn scan_number_open(raw: &[u8], start: usize) -> Option<((u32, u32), usize)> {
    scan_number_body(raw, start)
}

fn scan_number_body(raw: &[u8], start: usize) -> Option<((u32, u32), usize)> {
    let mut i = start;
    if i < raw.len() && raw[i] == b'-' {
        i += 1;
    }
    let digits_start = i;
    while i < raw.len() && raw[i].is_ascii_digit() {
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
            i = j;
        }
    }
    Some(((start as u32, i as u32), i - start))
}

/// String literals decode as UTF-16 code units — Fluent semantics: a
/// surrogate pair may straddle two adjacent string literals
/// ({"\uD83D"}{"\uDE02"} is the astral emoji), so the literal's units
/// land in the caller's scratch and merge through the run's carry
/// accumulator. Escapes: `\"` `\\` `\uXXXX` and `\UXXXXXX` (six hex
/// digits).
fn parse_string_literal(
    raw: &[u8],
    pos: &mut usize,
    _skip_close: bool,
    units: &mut Vec<u32>,
) -> PResult<(usize, usize, bool)> {
    *pos += 1; // opening quote
    let content_start = *pos;
    let mut had_escape = false;
    loop {
        if *pos >= raw.len() {
            return Err(Fail::UnterminatedString);
        }
        let byte = raw[*pos];
        if byte == b'"' {
            let content_end = *pos;
            *pos += 1;
            *pos = skip_placeable_spaces(raw, *pos);
            return Ok((content_start, content_end, had_escape));
        }
        if byte == b'\\' {
            had_escape = true;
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
}

/// Decodes UTF-16 code units standalone (selectors and call
/// arguments): a surrogate pair pairs within the slice, a lone
/// surrogate or an out-of-range code point decodes to U+FFFD.
fn decode_units(units: &[u32]) -> String {
    let mut run = String::with_capacity(units.len());
    let mut carry = None;
    push_units(&mut run, &mut carry, units);
    flush_carry(&mut run, &mut carry);
    run
}

// ---- the span parser (resource patterns, zero-copy) ----

/// A resolved span placeable: its bytes merged into the pending run,
/// or an expression that ends it.
enum SpanPiece {
    Merged,
    Element(SpanElement),
}

/// Extends the run with source text [start, end). Text joins after
/// any pending units (the run is one decoded stream), so the carry
/// settles first. No UTF-8 validation: spans index the owned text
/// buffer (a String), every boundary lands on an ASCII delimiter or
/// a whole UTF-8 window, and materialization slices the String — so
/// a slice cannot be invalid or panic.
fn push_text_span(
    start: usize,
    end: usize,
    pending: &mut Option<SpanRunPart>,
    parts: &mut Vec<SpanRunPart>,
    carry: &mut Option<u32>,
) {
    settle_carry(pending, parts, carry);
    match pending.take() {
        None => *pending = Some(SpanRunPart::Span(start as u32, end as u32)),
        Some(SpanRunPart::Span(a, b)) if b as usize == start => {
            *pending = Some(SpanRunPart::Span(a, end as u32));
        }
        Some(done) => {
            parts.push(done);
            *pending = Some(SpanRunPart::Span(start as u32, end as u32));
        }
    }
}

/// Settles a pending lone surrogate: it renders U+FFFD into the
/// decoded piece it belongs to. (A carry only exists immediately
/// after a literal's units, so the pending part is that Decoded.)
fn settle_carry(
    pending: &mut Option<SpanRunPart>,
    parts: &mut Vec<SpanRunPart>,
    carry: &mut Option<u32>,
) {
    if carry.take().is_some() {
        let settled = match pending {
            Some(SpanRunPart::Decoded(text)) => {
                text.push('\u{FFFD}');
                true
            }
            _ => false,
        };
        if !settled {
            if let Some(done) = pending.take() {
                parts.push(done);
            }
            *pending = Some(SpanRunPart::Decoded("\u{FFFD}".to_string()));
        }
    }
}

/// Merges a string literal's units into the run (through the carry,
/// so pairs straddle literals).
fn push_decoded(
    pending: &mut Option<SpanRunPart>,
    parts: &mut Vec<SpanRunPart>,
    carry: &mut Option<u32>,
    units: &[u32],
) {
    let extends = matches!(pending, Some(SpanRunPart::Decoded(_)));
    if extends {
        if let Some(SpanRunPart::Decoded(text)) = pending {
            push_units(text, carry, units);
        }
        return;
    }
    if let Some(done) = pending.take() {
        parts.push(done);
    }
    let mut text = String::new();
    push_units(&mut text, carry, units);
    *pending = Some(SpanRunPart::Decoded(text));
}

/// Ends the run: settle the carry, commit the trailing part, and
/// emit one element — a bare span, a decoded String, or the mixed
/// parts in order.
fn flush_run_span(
    pending: &mut Option<SpanRunPart>,
    parts: &mut Vec<SpanRunPart>,
    carry: &mut Option<u32>,
    elements: &mut Vec<SpanElement>,
) {
    settle_carry(pending, parts, carry);
    if let Some(done) = pending.take() {
        parts.push(done);
    }
    match parts.len() {
        0 => {}
        1 => match parts.pop().expect("one part checked above") {
            SpanRunPart::Span(a, b) => elements.push(SpanElement::Text(a, b)),
            SpanRunPart::Decoded(text) => elements.push(SpanElement::TextDecoded(text)),
        },
        _ => elements.push(SpanElement::TextMixed(std::mem::take(parts))),
    }
    parts.clear();
}

/// Span mirror of parse_elements: identical structure, spans instead
/// of owned text.
fn parse_elements_span(
    raw: &[u8],
    pos: &mut usize,
    stop_arm: bool,
) -> PResult<Vec<SpanElement>> {
    // Most patterns carry one or two elements; SpanElement is ~48
    // bytes. The vec stays unallocated until the first element — a
    // junk pattern (this corpus is junk-heavy) fails without ever
    // touching the allocator.
    let mut elements: Vec<SpanElement> = Vec::new();
    let mut parts: Vec<SpanRunPart> = Vec::new();
    let mut pending: Option<SpanRunPart> = None;
    // A pending high surrogate: a literal's trailing high surrogate
    // pairs with the next unit — even a following literal's.
    let mut carry: Option<u32> = None;
    // Reused scratch for one string literal's UTF-16 units.
    let mut scratch = Vec::new();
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
        if raw[*pos] == b'{' {
            flush_run_span(&mut pending, &mut parts, &mut carry, &mut elements);
            *pos += 1;
            match parse_placeable_span(
                raw,
                pos,
                stop_arm,
                &mut pending,
                &mut parts,
                &mut carry,
                &mut scratch,
            )? {
                SpanPiece::Merged => {}
                SpanPiece::Element(element) => elements.push(element),
            }
        } else {
            let run_end = text_run_end(raw, *pos, stop_arm);
            push_text_span(*pos, run_end, &mut pending, &mut parts, &mut carry);
            *pos = run_end;
        }
    }
    flush_run_span(&mut pending, &mut parts, &mut carry, &mut elements);
    Ok(elements)
}

/// Span mirror of parse_placeable. String literals and number
/// literals merge into the caller's pending run; everything else
/// resolves to an element that ends it.
#[allow(clippy::too_many_arguments)]
fn parse_placeable_span(
    raw: &[u8],
    pos: &mut usize,
    stop: bool,
    pending: &mut Option<SpanRunPart>,
    parts: &mut Vec<SpanRunPart>,
    carry: &mut Option<u32>,
    scratch: &mut Vec<u32>,
) -> PResult<SpanPiece> {
    *pos = skip_placeable_spaces(raw, *pos);
    if *pos < raw.len() && raw[*pos] == b'{' {
        // Placeables nest: { { "Foo" } }.
        *pos += 1;
        let inner = parse_placeable_span(raw, pos, stop, pending, parts, carry, scratch)?;
        *pos = skip_placeable_spaces(raw, *pos);
        expect(raw, pos, b'}')?;
        return Ok(inner);
    }
    if *pos < raw.len() && raw[*pos] == b'"' {
        // A string literal may be a select selector. An escape-free
        // literal decodes to exactly its source bytes, so the run
        // carries the range and no copy is made (only escapes can
        // produce surrogates, so the carry cannot interact).
        scratch.clear();
        let (content_start, content_end, had_escape) =
            parse_string_literal(raw, pos, true, scratch)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            *pos += 2;
            let selector = if had_escape {
                SpanElement::Str(decode_units(scratch))
            } else {
                SpanElement::Text(content_start as u32, content_end as u32)
            };
            return parse_select_span(raw, pos, selector).map(SpanPiece::Element);
        }
        if had_escape {
            push_decoded(pending, parts, carry, scratch);
        } else {
            push_text_span(content_start, content_end, pending, parts, carry);
        }
        expect(raw, pos, b'}')?;
        return Ok(SpanPiece::Merged);
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_digit() || raw[*pos] == b'-') {
        if let Some((range, len)) = scan_number_open(raw, *pos) {
            // A number literal may be a select selector. Its source
            // bytes are its decoded text, so the run carries the
            // range; format renders Text and Decoded identically.
            let (a, b) = range;
            *pos += len;
            *pos = skip_placeable_spaces(raw, *pos);
            if at(raw, *pos, b"->") {
                *pos += 2;
                return parse_select_span(raw, pos, SpanElement::Text(a, b))
                    .map(SpanPiece::Element);
            }
            push_text_span(a as usize, b as usize, pending, parts, carry);
            expect(raw, pos, b'}')?;
            return Ok(SpanPiece::Merged);
        }
    }
    if *pos < raw.len() && raw[*pos] == b'$' {
        *pos += 1;
        let name = ident_span(raw, pos)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            *pos += 2;
            return parse_select_span(raw, pos, SpanElement::Var(name.0, name.1)).map(SpanPiece::Element);
        }
        expect(raw, pos, b'}')?;
        return Ok(SpanPiece::Element(SpanElement::Var(name.0, name.1)));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_alphabetic() || raw[*pos] == b'-') {
        let name = ident_span(raw, pos)?;
        return parse_reference_span(raw, pos, name, stop);
    }
    Err(Fail::UnsupportedPlaceable(*pos))
}

/// Span mirror of parse_reference. (References never merge into the
/// pending run: parse_elements_span flushes it before the call.)
fn parse_reference_span(
    raw: &[u8],
    pos: &mut usize,
    name: (u32, u32),
    _stop: bool,
) -> PResult<SpanPiece> {
    let mut attribute: Option<(u32, u32)> = None;
    if *pos < raw.len() && raw[*pos] == b'.' {
        *pos += 1;
        attribute = Some(ident_span(raw, pos)?);
    }
    *pos = skip_placeable_spaces(raw, *pos);
    let has_call = *pos < raw.len() && raw[*pos] == b'(';
    let callee = |raw: &[u8]| raw[name.0 as usize] == b'-';
    if callee(raw) {
        let args = if has_call {
            Some(parse_call_arguments_span(raw, pos)?)
        } else {
            None
        };
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            let attr = attribute.ok_or(Fail::TermValueSelector)?;
            *pos += 2;
            return parse_select_span(
                raw,
                pos,
                SpanElement::TermAttr { id: name, attr, args },
            )
            .map(SpanPiece::Element);
        }
        expect(raw, pos, b'}')?;
        return Ok(SpanPiece::Element(match attribute {
            Some(attr) => SpanElement::TermAttr { id: name, attr, args },
            None => SpanElement::TermRef { id: name, args },
        }));
    }
    if is_uppercase_range(raw, name) {
        if !has_call {
            return Err(Fail::FuncRequiresArgs);
        }
        let args = parse_call_arguments_span(raw, pos)?;
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            *pos += 2;
            return parse_select_span(raw, pos, SpanElement::FuncRef { name, args })
                .map(SpanPiece::Element);
        }
        expect(raw, pos, b'}')?;
        return Ok(SpanPiece::Element(SpanElement::FuncRef { name, args }));
    }
    // Message callees are Junk per the grammar.
    if has_call {
        return Err(Fail::MessageNotCallable);
    }
    *pos = skip_placeable_spaces(raw, *pos);
    if at(raw, *pos, b"->") {
        *pos += 2;
        let element = match attribute {
            Some(attr) => SpanElement::MessageAttr(name.0, name.1, attr.0, attr.1),
            None => SpanElement::MessageRef(name.0, name.1),
        };
        return parse_select_span(raw, pos, element).map(SpanPiece::Element);
    }
    expect(raw, pos, b'}')?;
    Ok(SpanPiece::Element(match attribute {
        Some(attr) => SpanElement::MessageAttr(name.0, name.1, attr.0, attr.1),
        None => SpanElement::MessageRef(name.0, name.1),
    }))
}

/// Span mirror of parse_call_arguments.
fn parse_call_arguments_span(raw: &[u8], pos: &mut usize) -> PResult<SpanCallArgs> {
    expect(raw, pos, b'(')?;
    let mut named: Vec<(u32, u32, SpanElement)> = Vec::new();
    let mut positional: Vec<SpanElement> = Vec::new();
    loop {
        *pos = skip_placeable_spaces(raw, *pos);
        if *pos < raw.len() && raw[*pos] == b')' {
            break;
        }
        if let Some((name, len)) = scan_named_span(raw, *pos) {
            *pos += len;
            let value = parse_arg_expression_span(raw, pos)?;
            named.push((name.0, name.1, value));
        } else {
            let value = parse_arg_expression_span(raw, pos)?;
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
    Ok(SpanCallArgs { named, positional })
}

/// `name:` lookahead over ranges (mirror of scan_named, no copy).
fn scan_named_span(raw: &[u8], start: usize) -> Option<((u32, u32), usize)> {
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
        return Some(((start as u32, i as u32), k - start));
    }
    None
}

/// Argument values (span mirror of parse_arg_expression).
fn parse_arg_expression_span(raw: &[u8], pos: &mut usize) -> PResult<SpanElement> {
    *pos = skip_placeable_spaces(raw, *pos);
    if *pos < raw.len() && raw[*pos] == b'"' {
        let mut units = Vec::new();
        let (content_start, content_end, had_escape) =
            parse_string_literal(raw, pos, true, &mut units)?;
        if had_escape {
            return Ok(SpanElement::Str(decode_units(&units)));
        }
        let _ = (content_start, content_end);
        return Ok(SpanElement::Text(content_start as u32, content_end as u32));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_digit() || raw[*pos] == b'-') {
        if let Some((range, len)) = scan_number_open(raw, *pos) {
            *pos += len;
            return Ok(SpanElement::Text(range.0, range.1));
        }
    }
    if *pos < raw.len() && raw[*pos] == b'$' {
        *pos += 1;
        let name = ident_span(raw, pos)?;
        return Ok(SpanElement::Var(name.0, name.1));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_alphabetic() || raw[*pos] == b'-') {
        let name = ident_span(raw, pos)?;
        return Ok(SpanElement::MessageRef(name.0, name.1));
    }
    Err(Fail::UnsupportedArgument(*pos))
}

/// Identifier as a byte range (mirror of ident, no copy).
fn ident_span(raw: &[u8], pos: &mut usize) -> PResult<(u32, u32)> {
    let start = *pos;
    if start < raw.len() && (raw[start].is_ascii_alphabetic() || raw[start] == b'-') {
        let mut i = start + 1;
        while i < raw.len()
            && (raw[i].is_ascii_alphanumeric() || raw[i] == b'_' || raw[i] == b'-')
        {
            i += 1;
        }
        *pos = i;
        return Ok((start as u32, i as u32));
    }
    Err(Fail::Ident(*pos))
}

/// Span mirror of parse_select.
fn parse_select_span(
    raw: &[u8],
    pos: &mut usize,
    selector: SpanElement,
) -> PResult<SpanElement> {
    let mut variants: Vec<((u32, u32), Vec<SpanElement>)> = Vec::with_capacity(2);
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
        // The key is a stripped range of the source — no copy (the
        // materialized key builds its String from the range).
        let key = strip_range(raw, (*pos as u32, close as u32));
        *pos = close + 1;
        *pos = skip_placeable_spaces(raw, *pos);
        let elements = parse_elements_span(raw, pos, true)?;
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
        Some(default) => Ok(SpanElement::Select {
            selector: Box::new(selector),
            variants,
            default,
        }),
        None => Err(Fail::SelectorNoDefault),
    }
}

// ---- materialization (spans -> public Elements) ----

fn materialize_message(text: &str, message: &SpanMessage) -> Message {
    let range = |base: u32, r: (u32, u32)| {
        let start = base as usize + r.0 as usize;
        let end = base as usize + r.1 as usize;
        &text[start..end]
    };
    Message {
        id: range(0, message.id).to_string(),
        pattern: message
            .value
            .as_ref()
            .map(|pattern| materialize_pattern(text, pattern)),
        attributes: message
            .attrs
            .iter()
            .map(|(name, pattern)| (range(0, *name).to_string(), materialize_pattern(text, pattern)))
            .collect(),
    }
}

fn materialize_pattern(text: &str, pattern: &SpanPattern) -> Vec<Element> {
    pattern
        .elements
        .iter()
        .map(|element| materialize_element(text, pattern.base, element))
        .collect()
}

fn materialize_element(text: &str, base: u32, element: &SpanElement) -> Element {
    let slice = |r: (u32, u32)| {
        let start = base as usize + r.0 as usize;
        let end = base as usize + r.1 as usize;
        &text[start..end]
    };
    match element {
        SpanElement::Text(a, b) => Element::Text(slice((*a, *b)).to_string()),
        SpanElement::TextDecoded(decoded) => Element::Text(decoded.clone()),
        SpanElement::TextMixed(parts) => {
            let mut out = String::new();
            for part in parts {
                match part {
                    SpanRunPart::Span(a, b) => out.push_str(slice((*a, *b))),
                    SpanRunPart::Decoded(decoded) => out.push_str(decoded),
                }
            }
            Element::Text(out)
        }
        SpanElement::Str(text) => Element::Str(text.clone()),
        SpanElement::Var(r, s) => Element::Var(slice((*r, *s)).to_string()),
        SpanElement::MessageRef(r, s) => Element::MessageRef(slice((*r, *s)).to_string()),
        SpanElement::MessageAttr(a, b, c, d) => Element::MessageAttr {
            id: slice((*a, *b)).to_string(),
            attr: slice((*c, *d)).to_string(),
        },
        SpanElement::TermRef { id, args } => Element::TermRef {
            id: slice(*id).to_string(),
            args: args.as_ref().map(|args| materialize_args(text, base, args)),
        },
        SpanElement::TermAttr { id, attr, args } => Element::TermAttr {
            id: slice(*id).to_string(),
            attr: slice(*attr).to_string(),
            args: args.as_ref().map(|args| materialize_args(text, base, args)),
        },
        SpanElement::FuncRef { name, args } => Element::FuncRef {
            name: slice(*name).to_string(),
            args: materialize_args(text, base, args),
        },
        SpanElement::Select {
            selector,
            variants,
            default,
        } => Element::Select {
            selector: Box::new(materialize_element(text, base, selector)),
            variants: variants
                .iter()
                .map(|(key, elements)| {
                    (
                        slice(*key).to_string(),
                        elements
                            .iter()
                            .map(|element| materialize_element(text, base, element))
                            .collect(),
                    )
                })
                .collect(),
            default: *default,
        },
    }
}

fn materialize_args(text: &str, base: u32, args: &SpanCallArgs) -> CallArgs {
    CallArgs {
        named: args
            .named
            .iter()
            .map(|(name, end, element)| {
                let start = base as usize + *name as usize;
                let stop = base as usize + *end as usize;
                (
                    text[start..stop].to_string(),
                    materialize_element(text, base, element),
                )
            })
            .collect(),
        positional: args
            .positional
            .iter()
            .map(|element| materialize_element(text, base, element))
            .collect(),
    }
}

/// SelectExpression := expression "->" variants; the default arm is
/// mandatory. Variant keys are matched as raw strings.
fn parse_select(
    raw: &[u8],
    pos: &mut usize,
    selector: Element,
) -> PResult<Element> {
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
        Some(default) => Ok(Element::Select {
            selector: Box::new(selector),
            variants,
            default,
        }),
        None => Err(Fail::SelectorNoDefault),
    }
}

/// A pattern under construction: single-line sections span their own
/// bytes in place (the base offset is known immediately); multi-line
/// sections parse over their joined bytes, appended to the resource
/// text after the scan (the scan borrows the text, so it cannot grow
/// under it).
struct DraftPattern {
    base: u32,
    joined: Option<String>,
    elements: Vec<SpanElement>,
}

struct DraftMessage {
    id: (u32, u32),
    value: Option<DraftPattern>,
    attrs: Vec<((u32, u32), DraftPattern)>,
}

/// A block closes into a message when its patterns (value and every
/// attribute section) parse; a pattern that fails to parse is Junk —
/// the entry is dropped. An attributes-only message has no value
/// (upstream NoValue).
fn build(block: Block, text: &str) -> Option<DraftMessage> {
    let Block { id, value, attrs, .. } = block;
    let bytes = text.as_bytes();
    let value_lines = value.as_slice();
    let mut value_pattern = Some(parse_section_span(text, value_lines)?);
    if value_lines.iter().all(|l| is_blank_range(bytes, *l)) {
        value_pattern = None;
    }
    let mut attr_patterns = Vec::with_capacity(attrs.len());
    for (name, lines) in &attrs {
        attr_patterns.push((*name, parse_section_span(text, lines.as_slice())?));
    }
    Some(DraftMessage {
        id,
        value: value_pattern,
        attrs: attr_patterns,
    })
}

/// Parses one section into spans over the resource text. Lines are
/// ranges into `text`; the common-strip prefix and the per-line strip
/// are pure range arithmetic.
fn parse_section_span(text: &str, lines: &[(u32, u32)]) -> Option<DraftPattern> {
    let bytes = text.as_bytes();
    let mut prefix = u32::MAX;
    for &(start, end) in lines {
        if end > start {
            let mut j = start as usize;
            while j < end as usize && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            let indent = (j - start as usize) as u32;
            if indent < prefix {
                prefix = indent;
            }
        }
    }
    let prefix = if prefix == u32::MAX { 0 } else { prefix };
    if lines.len() == 1 {
        // Single line: spans point into the line's own bytes inside
        // `text`; the prefix strip is a slice of the same line.
        let (start, end) = skip_chars_range(bytes, lines[0], prefix);
        let raw = &bytes[start as usize..end as usize];
        let mut pos = 0;
        let elements = parse_elements_span(raw, &mut pos, false).ok()?;
        return Some(DraftPattern {
            base: start,
            joined: None,
            elements,
        });
    }
    // Multi-line: strip per line, skip leading blanks, join with the
    // newline separators the reference joins with.
    let stripped: Vec<(u32, u32)> = lines
        .iter()
        .map(|&line| skip_chars_range(bytes, line, prefix))
        .collect();
    let mut start = 0;
    while stripped.len() - start > 1 && is_blank_range(bytes, stripped[start]) {
        start += 1;
    }
    let stripped = &stripped[start..];
    let mut joined = String::with_capacity(stripped.iter().map(|&(s, e)| (e - s) as usize + 1).sum());
    for (i, &(s, e)) in stripped.iter().enumerate() {
        if i > 0 {
            joined.push('\n');
        }
        joined.push_str(&text[s as usize..e as usize]);
    }
    let raw = joined.as_bytes();
    let mut pos = 0;
    let elements = parse_elements_span(raw, &mut pos, false).ok()?;
    Some(DraftPattern {
        base: 0,
        joined: Some(joined),
        elements,
    })
}

/// Moves a draft pattern's joined bytes into the resource text and
/// fixes the span base.
fn resolve_pattern(mut pattern: DraftPattern, text: &mut String) -> SpanPattern {
    if let Some(joined) = pattern.joined.take() {
        pattern.base = text.len() as u32;
        text.push_str(&joined);
    }
    SpanPattern {
        base: pattern.base,
        elements: pattern.elements,
    }
}

/// Parses a raw pattern directly (the public pattern-format entry
/// point): failures render the reference message here — the only
/// place a parse failure ever surfaces.
fn parse_pattern_public(raw: &[u8]) -> PResult<Vec<Element>> {
    let mut pos = 0;
    parse_elements(raw, &mut pos, false)
}

/// The remainder of a line range after its first `n` characters. A
/// leading run of ASCII spaces/tabs counts characters 1:1.
fn skip_chars_range(bytes: &[u8], line: (u32, u32), n: u32) -> (u32, u32) {
    let (start, end) = (line.0 as usize, line.1 as usize);
    let mut leading = 0usize;
    let mut j = start;
    while j < end && (bytes[j] == b' ' || bytes[j] == b'\t') {
        leading += 1;
        j += 1;
    }
    if leading >= n as usize {
        return (line.0 + n, line.1);
    }
    // Skip n characters from the line's start (multi-byte payload).
    let mut count = 0u32;
    let mut k = start;
    while k < end && count < n {
        k += 1;
        while k < end && (bytes[k] & 0xC0) == 0x80 {
            k += 1;
        }
        count += 1;
    }
    (k as u32, line.1)
}

/// `id = pattern` / `-term = pattern`: ids are
/// `-?[A-Za-z][A-Za-z0-9_-]*`, one optional space or tab after `=`.
/// Returns the id's byte range and the head of the pattern, both in
/// text coordinates.
fn id_line(bytes: &[u8], start: usize, end: usize) -> Option<((u32, u32), (u32, u32))> {
    let mut i = start;
    if i < end && bytes[i] == b'-' {
        i += 1;
    }
    if i >= end || !bytes[i].is_ascii_alphabetic() {
        return None;
    }
    i += 1;
    while i < end
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
    {
        i += 1;
    }
    let mut j = i;
    while j < end && (bytes[j] == b' ' || bytes[j] == b'\t') {
        j += 1;
    }
    if j < end && bytes[j] == b'=' {
        let mut k = j + 1;
        if k < end && (bytes[k] == b' ' || bytes[k] == b'\t') {
            k += 1;
        }
        return Some(((start as u32, i as u32), (k as u32, end as u32)));
    }
    None
}

/// `.attr = value` — matched against the stripped line; only indented
/// lines may open an attribute section. Returns the attribute name's
/// byte range (absolute) and the value head.
fn attr_line(bytes: &[u8], stripped: (u32, u32)) -> Option<((u32, u32), (u32, u32))> {
    let start = stripped.0 as usize;
    let end = stripped.1 as usize;
    if start >= end || bytes[start] != b'.' {
        return None;
    }
    let mut i = start + 1;
    if i >= end || !bytes[i].is_ascii_alphabetic() {
        return None;
    }
    i += 1;
    while i < end
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
    {
        i += 1;
    }
    let mut j = i;
    while j < end && (bytes[j] == b' ' || bytes[j] == b'\t') {
        j += 1;
    }
    if j < end && bytes[j] == b'=' {
        let mut k = j + 1;
        if k < end && (bytes[k] == b' ' || bytes[k] == b'\t') {
            k += 1;
        }
        return Some(((start as u32 + 1, i as u32), (k as u32, end as u32)));
    }
    None
}

/// Folds a closed block into the draft list; a failed pattern drops
/// the entry (Junk).
fn close_block(block: &mut Option<Block>, drafts: &mut Vec<DraftMessage>, text: &str) {
    if let Some(block) = block.take() {
        if let Some(draft) = build(block, text) {
            drafts.push(draft);
        }
    }
}

/// A non-blank, unindented line continues an unbalanced block, ends a
/// balanced one (the line itself is junk outside any message), or is
/// junk with no block at all.
fn continue_or_close(
    block: &mut Option<Block>,
    drafts: &mut Vec<DraftMessage>,
    bytes: &[u8],
    line: (u32, u32),
    text: &str,
) {
    if let Some(current) = block.as_mut() {
        if current.unbalanced() {
            // While the pattern has unbalanced braces, unindented
            // lines continue it too (a placeable stays open).
            current.flush_blanks();
            current.scan(bytes, line);
            current.push_line(line);
        } else {
            close_block(block, drafts, text);
        }
    }
    // else: junk outside any message — consumed, parsing continues.
}

/// Parses a full resource: the owned text (CR normalized when needed)
/// plus span messages. Multi-line sections' joined bytes append to
/// the text after the scan.
///
/// Cursor v4: a tight terminator scan per line (one comparison per
/// byte), classification with early exits (blankness stops at the
/// first payload byte, id/attr probes are bounded to the line's
/// head), brace folds only over lines actually pushed into a block,
/// and line coordinates kept as `(u32, u32)` ranges into the owned
/// text — no per-line fat pointers and no pointer-difference shifts.
/// The blank-interior lookahead is replaced by lag: a blank run is
/// stashed on the block and decided by the NEXT content line, so no
/// byte is ever re-read forward.
fn parse_resource(source: &str) -> Resource {
    let mut text = if source.contains('\r') {
        source.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        source.to_string()
    };
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut drafts: Vec<DraftMessage> = Vec::with_capacity(64);
    let mut block: Option<Block> = None;
    let mut pos = 0usize;
    while pos < len {
        // ---- terminator scan (the only walk over the line) ----
        let start = pos;
        let mut i = start;
        while i < len && bytes[i] != b'\n' {
            i += 1;
        }
        let end = i;
        pos = if i < len { i + 1 } else { len };
        let line = (start as u32, end as u32);
        if start == end || bytes[start] == b' ' || bytes[start] == b'\t' {
            // Blank (spaces/tabs only, or empty), or an indented line.
            if is_blank_range(bytes, line) {
                // Its fate — interior blank of the open block, or
                // junk — is decided by the next content line, never
                // by re-reading forward.
                if let Some(current) = block.as_mut() {
                    current.pending_blanks.push(line);
                }
                continue;
            }
            if let Some(current) = block.as_mut() {
                let stripped = strip_range(bytes, line);
                if let Some((name, value)) = attr_line(bytes, stripped) {
                    current.flush_blanks();
                    current.scan(bytes, line);
                    current.open_attr(name, value);
                } else {
                    // Continuation: indented lines.
                    current.flush_blanks();
                    current.scan(bytes, line);
                    current.push_line(line);
                }
            }
            // else: junk outside any message — consumed.
            continue;
        }
        let first = bytes[start];
        if first == b'#' {
            // A comment ends the block; an unbalanced block's pending
            // blank run was interior (the reference folds it in
            // before the comment arrives).
            if let Some(current) = block.as_mut() {
                if current.unbalanced() {
                    current.flush_blanks();
                }
            }
            close_block(&mut block, &mut drafts, &text);
        } else if first.is_ascii_alphabetic() || first == b'-' {
            if let Some((id, head)) = id_line(bytes, start, end) {
                if let Some(current) = block.as_mut() {
                    if current.unbalanced() {
                        current.flush_blanks();
                    }
                }
                close_block(&mut block, &mut drafts, &text);
                block = Some(Block::new(bytes, id, head));
            } else {
                continue_or_close(&mut block, &mut drafts, bytes, line, &text);
            }
        } else {
            continue_or_close(&mut block, &mut drafts, bytes, line, &text);
        }
    }
    close_block(&mut block, &mut drafts, &text);
    // Append pass: joined sections land at the end of the text.
    let mut messages = Vec::with_capacity(drafts.len());
    for draft in drafts {
        let DraftMessage { id, value, attrs } = draft;
        let value = value.map(|pattern| resolve_pattern(pattern, &mut text));
        let attrs = attrs
            .into_iter()
            .map(|(name, pattern)| (name, resolve_pattern(pattern, &mut text)))
            .collect();
        messages.push(SpanMessage { id, value, attrs });
    }
    Resource { text, messages }
}

/// Parser v3 line machine with junk recovery: a message block is its
/// id line plus the lines that follow it (indented lines, blank lines
/// and — while the pattern has unbalanced braces — any line at all).
/// Indented `.attr = value` lines open attribute sections. The block
/// ends at a comment or an id line; an unindented non-blank line with
/// balanced braces ends the block and becomes Junk.
///
/// Parses into the zero-copy span representation, then materializes
/// the owned `Message` tree (the public contract) in one pass.
pub fn parse(source: &str) -> Result<Vec<Message>, FluentError> {
    let resource = parse_resource(source);
    let mut messages = Vec::with_capacity(resource.messages.len());
    for message in &resource.messages {
        messages.push(materialize_message(&resource.text, message));
    }
    Ok(messages)
}

impl Bundle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_resource(&mut self, source: &str) -> Result<&mut Self, FluentError> {
        if let Store::Linear(resources) = &mut *self.store.borrow_mut() {
            resources.push(parse_resource(source));
        } else {
            // An indexed bundle gains more resources: parse, then fold
            // them in (insertion order keeps the last-wins overwrite
            // semantics of the linear fold).
            let resource = parse_resource(source);
            if let Store::Indexed(index) = &mut *self.store.borrow_mut() {
                for message in &resource.messages {
                    let id = &resource.text[message.id.0 as usize..message.id.1 as usize];
                    index.insert(id.to_string(), materialize_message(&resource.text, message));
                }
            }
        }
        Ok(self)
    }

    /// The id-keyed index, built from the linear store on first use:
    /// span messages materialize into the owned `Message` tree here.
    fn indexed(&self) -> std::cell::Ref<'_, HashMap<String, Message>> {
        {
            let mut store = self.store.borrow_mut();
            if let Store::Linear(resources) = &mut *store {
                let count: usize = resources.iter().map(|r| r.messages.len()).sum();
                let mut index = HashMap::with_capacity(count);
                for resource in resources.drain(..) {
                    let Resource { text, messages } = resource;
                    for message in &messages {
                        let id = &text[message.id.0 as usize..message.id.1 as usize];
                        index.insert(id.to_string(), materialize_message(&text, message));
                    }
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
