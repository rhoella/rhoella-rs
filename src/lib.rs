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
//!
//! Context architecture (owner ruling 2026-12-23): global read-only
//! content CAN be shared; context information is NOT shared unless
//! explicitly useful and safe. The CLDR state in `cldr.rs` is therefore
//! two explicit layers behind one lock: `Data` — the source location,
//! the sealed manifest and the parsed artifacts (read-only, shared by
//! every thread) — and `Context` — the state compiled FROM that data
//! (RBNF rule groups, collation comparators; immutable `Arc` objects,
//! safe to share, cleared whole whenever the source changes).
//! `plural_rules::rule_overrides` is explicit host configuration, not
//! either layer. Per-call state never lives in a global.

use std::collections::HashMap;

/// The id index's hasher: the Fx multiply-rotate construction (the
/// rustc FxHasher shape), with a length-mixing tail. The id map is
/// looked up on every format call, and std's keyed SipHash cost
/// dominated the `format variables` row against fluent-rs
/// (rhoella-rs#124). Keys are message and term ids the host supplied
/// in its own resources — there is no untrusted-key DoS surface.
/// Reused by the CLDR Context caches (rhoella-rs#143): their keys are
/// the same host-supplied locale/unit spellings.
#[derive(Default, Clone, Copy)]
pub(crate) struct FxHasher {
    hash: u64,
}

impl FxHasher {
    const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(Self::SEED);
    }
}

impl std::hash::Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for chunk in chunks.by_ref() {
            self.add(u64::from_le_bytes(
                chunk.try_into().expect("an 8-byte chunk"),
            ));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut word: u64 = 0;
            for (i, &byte) in rest.iter().enumerate() {
                word |= (byte as u64) << (8 * i);
            }
            self.add(word);
        }
        // Hash for str writes the bytes then 0xff; the id bytes are
        // already clustered, and the final word carries the tail.
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

/// id → message ordinal. The hasher is internal (private field).
type IdMap = HashMap<String, u32, std::hash::BuildHasherDefault<FxHasher>>;

/// The Fx-hashed map/set aliases for hot internal lookups (private
/// key domains: message ids, locale/unit/codepoint keys, rhoella-rs#143).
pub(crate) type FxHashMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<FxHasher>>;
pub(crate) type FxHashSet<K> = std::collections::HashSet<K, std::hash::BuildHasherDefault<FxHasher>>;

#[derive(Debug, Clone)]
pub enum FluentError {
    Parse(String),
    Resolution(String),
    /// A registered function rejected its arguments (wrong arity,
    /// non-numeric input) — the formatter renders the function-name
    /// fallback `FN()` (no braces); any other error propagates.
    Function(String),
    /// The sealed CLDR package cannot serve a request (no data
    /// installed, a locale or ruleset it does not carry, a checksum
    /// mismatch against the manifest seal) — loud, never silently
    /// wrong.
    Cldr(String),
    /// Rule syntax beyond the RBNF evaluator's documented subset.
    UnsupportedRule(String),
    /// The number profile system rejects a request (unknown
    /// profile/format/language, schema violation, totality/cycle) —
    /// loud, never silently defaulted (rhoella#30/#31).
    Profile(String),
    /// The punctuation profiles cannot serve a request (a locale or
    /// variant they lack, a broken or missing seal, a shape that
    /// violates the fixed construct inventory) — loud, never a silent
    /// fallback to another locale's punctuation (rhoella#90/#93).
    Punctuation(String),
    /// A MessageFormat 2 message that is well-formed but violates the
    /// specification's data model (rhoella/rhoella#405); the payload is
    /// the error's hyphenated type and the detail ("duplicate-declaration: …").
    DataModel(String),
    /// A transform id no alias names (rhoella/rhoella#445).
    UnknownTransform(String),
    /// A known CLDR transform outside the engine's scope (rhoella/rhoella#445).
    UnsupportedTransform(String),
    /// An unknown CLDR unit id (rhoella/rhoella#445).
    UnknownUnit(String),
    /// A unit conversion between incompatible dimensions (rhoella/rhoella#445).
    IncompatibleUnits(String),
    /// A unit-conversion domain error (the Beaufort negative-force/speed
    /// limits, rhoella/rhoella#445).
    UnitConversion(String),
    /// An invalid argument (a mixed unit id used as the source/target of
    /// a single value, a non-decimal number, rhoella/rhoella#445).
    Argument(String),
}

impl std::fmt::Display for FluentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FluentError::Parse(m) => write!(f, "ParseError: {m}"),
            FluentError::Resolution(m) => write!(f, "ResolutionError: {m}"),
            FluentError::Function(m) => write!(f, "FunctionError: {m}"),
            FluentError::Cldr(m) => write!(f, "CldrError: {m}"),
            FluentError::Profile(m) => write!(f, "ProfileError: {m}"),
            FluentError::UnsupportedRule(m) => write!(f, "UnsupportedRuleError: {m}"),
            FluentError::Punctuation(m) => write!(f, "PunctuationError: {m}"),
            FluentError::DataModel(m) => write!(f, "DataModelError: {m}"),
            FluentError::UnknownTransform(m) => write!(f, "UnknownTransformError: {m}"),
            FluentError::UnsupportedTransform(m) => write!(f, "UnsupportedTransformError: {m}"),
            FluentError::UnknownUnit(m) => write!(f, "UnknownUnitError: {m}"),
            FluentError::IncompatibleUnits(m) => write!(f, "IncompatibleUnitsError: {m}"),
            FluentError::UnitConversion(m) => write!(f, "UnitConversionError: {m}"),
            FluentError::Argument(m) => write!(f, "ArgumentError: {m}"),
        }
    }
}

impl std::error::Error for FluentError {}

impl FluentError {
    /// The reference error class name ("ParseError", "ResolutionError",
    /// "FunctionError", "CldrError", "UnsupportedRuleError").
    pub fn kind(&self) -> &'static str {
        match self {
            FluentError::Parse(_) => "ParseError",
            FluentError::Resolution(_) => "ResolutionError",
            FluentError::Function(_) => "FunctionError",
            FluentError::Cldr(_) => "CldrError",
            FluentError::Profile(_) => "ProfileError",
            FluentError::UnsupportedRule(_) => "UnsupportedRuleError",
            FluentError::Punctuation(_) => "PunctuationError",
            FluentError::DataModel(_) => "DataModelError",
            FluentError::UnknownTransform(_) => "UnknownTransformError",
            FluentError::UnsupportedTransform(_) => "UnsupportedTransformError",
            FluentError::UnknownUnit(_) => "UnknownUnitError",
            FluentError::IncompatibleUnits(_) => "IncompatibleUnitsError",
            FluentError::UnitConversion(_) => "UnitConversionError",
            FluentError::Argument(_) => "ArgumentError",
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
    /// A text run carrying string-literal segments: `spans` are
    /// [char_start, char_len, literal] triples in decoded-char space —
    /// only the non-literal spans transform (rhoella#93's transform
    /// option). A surrogate pair straddling a text↔literal boundary
    /// belongs to the span it starts in.
    TextTagged {
        text: String,
        spans: Vec<(usize, usize, bool)>,
    },
    /// A string literal, decoded (surrogates already reconciled).
    /// Patterns merge literals into `Text`; this variant only arises
    /// as a call argument or a select selector.
    Str(String),
    Var(String),
    MessageRef(String),
    MessageAttr {
        id: String,
        attr: String,
    },
    TermRef {
        id: String,
        args: Option<CallArgs>,
    },
    TermAttr {
        id: String,
        attr: String,
        args: Option<CallArgs>,
    },
    FuncRef {
        name: String,
        args: CallArgs,
    },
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
    /// The message and term ids the value pattern references, in first
    /// occurrence order (the Ruby reference's Message#references).
    pub references: Vec<String>,
}

/// Zero-copy pattern element: names and text are byte ranges into the
/// owning resource's text buffer; only decoded literals and numbers
/// own bytes at parse time. Every element lives in the resource's
/// flat element arena (`Resource::arena`): a pattern is a contiguous
/// run of it, and a select's selector and arms are an index (or a
/// range) into the SAME arena — one element allocation per resource,
/// not one per pattern (rhoella-rs#163). Materializes to `Element` on
/// first format (fluent-rs's slice discipline).
#[derive(Debug, Clone)]
enum SpanElement {
    /// One contiguous text run.
    Text(u32, u32),
    /// A decoded run (text escapes) that carries no source bytes.
    TextDecoded(String),
    /// A string literal's decoded run — the bundle transform never
    /// touches it (rhoella#93).
    TextLiteral(String),
    /// A run interleaving spans and decoded pieces, in order.
    TextMixed(Vec<SpanRunPart>),
    /// A decoded string literal (select selectors, call arguments).
    Str(String),
    /// A plain (escape-free) string literal: a span of the resource
    /// text — no copy at parse time.
    StrSpan(u32, u32),
    Var(u32, u32),
    MessageRef(u32, u32),
    MessageAttr(u32, u32, u32, u32),
    TermRef {
        id: (u32, u32),
        args: Option<Box<SpanCallArgs>>,
    },
    TermAttr {
        id: (u32, u32),
        attr: (u32, u32),
        args: Option<Box<SpanCallArgs>>,
    },
    FuncRef {
        name: (u32, u32),
        args: Box<SpanCallArgs>,
    },
    Select {
        /// The selector element's index in the resource arena.
        selector: u32,
        /// Each arm: its key's span (relative to the pattern base) and
        /// the arm's element range in the resource arena.
        variants: Vec<((u32, u32), SpanRange)>,
        default: usize,
    },
}

/// One piece of a mixed run.
#[derive(Debug, Clone)]
enum SpanRunPart {
    Span(u32, u32),
    Decoded(String),
    /// A string literal's decoded units: the bundle transform never
    /// touches them (rhoella#93), so they are distinct from escaped
    /// text.
    Literal(String),
}

/// Call arguments over span elements (names are ranges).
#[derive(Debug, Clone)]
struct SpanCallArgs {
    named: Vec<(u32, u32, SpanElement)>,
    positional: Vec<SpanElement>,
}

/// A contiguous element run in the resource arena.
#[derive(Debug, Clone, Copy)]
struct SpanRange {
    start: u32,
    len: u32,
}

/// A parsed pattern: its elements are the arena run `[start, start +
/// len)`; element spans (and select-arm key spans) are relative to
/// `base` within the resource text. Copy: 12 bytes inline in the
/// message span (no per-pattern vector).
#[derive(Debug, Clone, Copy)]
struct SpanPattern {
    base: u32,
    start: u32,
    len: u32,
}

impl SpanPattern {
    #[inline]
    fn elements<'a>(&self, arena: &'a [SpanElement]) -> &'a [SpanElement] {
        &arena[self.start as usize..(self.start + self.len) as usize]
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len == 0
    }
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
/// normalized when needed, with joined multi-line sections appended),
/// the messages whose spans index into it, and the flat element arena
/// the pattern runs live in.
#[derive(Debug, Clone)]
struct Resource {
    text: String,
    messages: Vec<SpanMessage>,
    arena: Vec<SpanElement>,
    /// The parser's error records, rendered on demand when the bundle's
    /// error list is read (rhoella-rs#163).
    errors: Vec<PendingError>,
}

/// The linear store's resources: the FIRST resource sits inline (the
/// common single-file bundle), later ones spill to a vector — a bundle
/// that adds one resource allocates no resource list (rhoella-rs#163).
#[derive(Debug, Clone, Default)]
struct ResourceList {
    first: Option<Resource>,
    more: Vec<Resource>,
}

impl ResourceList {
    #[inline]
    fn len(&self) -> usize {
        self.first.is_some() as usize + self.more.len()
    }

    #[inline]
    fn get(&self, index: usize) -> Option<&Resource> {
        if index == 0 {
            self.first.as_ref()
        } else {
            self.more.get(index - 1)
        }
    }

    #[inline]
    fn iter(&self) -> impl Iterator<Item = &Resource> {
        self.first.iter().chain(self.more.iter())
    }

    fn push(&mut self, resource: Resource) {
        if self.first.is_none() {
            self.first = Some(resource);
        } else {
            self.more.push(resource);
        }
    }

    /// Moves the resources into a vector in order (the index fold).
    fn into_vec(self) -> Vec<Resource> {
        let mut out = Vec::with_capacity(self.len());
        out.extend(self.first);
        out.extend(self.more);
        out
    }
}

/// A message materialized out of its spans: the value pattern and the
/// attribute patterns. The public owned `Message` (id + references) is
/// what `parse` returns; the bundle's cache carries only what formatting
/// needs.
#[derive(Debug, Clone)]
struct MatMessage {
    pattern: Option<Vec<Element>>,
    attributes: HashMap<String, Vec<Element>>,
}

/// The indexed bundle store: the resources (text + spans, kept — the
/// spans slice into the text), the id → message-ordinal index, and the
/// per-message materialization cache. The fold that builds the index
/// does NOT materialize every message: a format call materializes the
/// transitive reference closure of the message it formats, so a cold
/// format pays only for what it touches (rhoella-rs#103).
#[derive(Debug, Clone)]
struct Indexed {
    resources: Vec<Resource>,
    /// id → ordinal into `ordinals` (the first definition wins).
    index: IdMap,
    /// ordinal → (resource index, message index).
    ordinals: Vec<(u32, u32)>,
    /// ordinal → its materialized patterns, built on first use.
    materialized: std::cell::RefCell<Vec<Option<MatMessage>>>,
}

impl Indexed {
    fn span(&self, ordinal: u32) -> (&Resource, &SpanMessage) {
        let (resource, message) = self.ordinals[ordinal as usize];
        let resource = &self.resources[resource as usize];
        (resource, &resource.messages[message as usize])
    }

    /// Materializes the message at `ordinal` and its transitive
    /// reference closure: every message, term and argument expression a
    /// format of that message can reach is materialized before the
    /// formatter takes its immutable borrow.
    #[inline]
    fn ensure_materialized(&self, ordinal: u32) {
        if self.materialized.borrow()[ordinal as usize].is_some() {
            return;
        }
        // A leaf message (the common case) allocates nothing: the
        // closure stack allocates only when a reference exists.
        let mut stack: Vec<u32> = Vec::new();
        let mut next = Some(ordinal);
        while let Some(current) = next.take().or_else(|| stack.pop()) {
            if self.materialized.borrow()[current as usize].is_some() {
                continue;
            }
            let (resource, message) = self.span(current);
            let text = resource.text.as_str();
            let arena = resource.arena.as_slice();
            let mut referenced = Vec::new();
            if let Some(pattern) = &message.value {
                collect_span_references(text, pattern, arena, &mut referenced);
            }
            for (_, pattern) in &message.attrs {
                collect_span_references(text, pattern, arena, &mut referenced);
            }
            let pattern = message
                .value
                .as_ref()
                .map(|pattern| materialize_pattern(text, pattern, arena));
            let attributes = message
                .attrs
                .iter()
                .map(|(name, pattern)| {
                    let slice = &text[name.0 as usize..name.1 as usize];
                    (slice.to_string(), materialize_pattern(text, pattern, arena))
                })
                .collect();
            self.materialized.borrow_mut()[current as usize] =
                Some(MatMessage { pattern, attributes });
            for id in referenced {
                if let Some(ordinal) = self.index.get(&id) {
                    stack.push(*ordinal);
                }
            }
        }
    }
}

/// What the formatter reads messages from: the host's owned map (the
/// raw-pattern entry points), the bundle's lazy index view, or the
/// cold linear view (the first format on an unindexed bundle scans the
/// spans — no index, no allocations for the lookup; the bundle folds
/// to the index on the second format).
#[derive(Clone, Copy)]
enum MessagesView<'a> {
    Owned(&'a HashMap<String, Message>),
    Indexed {
        index: &'a Indexed,
        cache: &'a [Option<MatMessage>],
    },
    Linear {
        resources: &'a ResourceList,
        cache: &'a [(u32, u32, MatMessage)],
    },
}

/// The first message with `id` in the linear store: (resource, message).
/// The first definition wins, as in the index fold.
fn linear_find(resources: &ResourceList, id: &str) -> Option<(u32, u32)> {
    for (resource_index, resource) in resources.iter().enumerate() {
        for (message_index, message) in resource.messages.iter().enumerate() {
            let start = message.id.0 as usize;
            let end = message.id.1 as usize;
            if &resource.text[start..end] == id {
                return Some((resource_index as u32, message_index as u32));
            }
        }
    }
    None
}

/// Materializes the message at `(resource, message)` and its transitive
/// reference closure into the call-local cache (the cold linear path).
fn linear_materialize(
    resources: &ResourceList,
    resource: u32,
    message: u32,
    cache: &mut Vec<(u32, u32, MatMessage)>,
) {
    let mut stack: Vec<(u32, u32)> = Vec::new();
    let mut next = Some((resource, message));
    while let Some((resource_index, message_index)) = next.take().or_else(|| stack.pop()) {
        if cache
            .iter()
            .any(|(r, m, _)| *r == resource_index && *m == message_index)
        {
            continue;
        }
        let resource_ref = resources
            .get(resource_index as usize)
            .expect("linear resource index");
        let span = &resource_ref.messages[message_index as usize];
        let text = resource_ref.text.as_str();
        let arena = resource_ref.arena.as_slice();
        let mut referenced = Vec::new();
        if let Some(pattern) = &span.value {
            collect_span_references(text, pattern, arena, &mut referenced);
        }
        for (_, pattern) in &span.attrs {
            collect_span_references(text, pattern, arena, &mut referenced);
        }
        let pattern = span
            .value
            .as_ref()
            .map(|pattern| materialize_pattern(text, pattern, arena));
        let attributes = span
            .attrs
            .iter()
            .map(|(name, pattern)| {
                let slice = &text[name.0 as usize..name.1 as usize];
                (slice.to_string(), materialize_pattern(text, pattern, arena))
            })
            .collect();
        cache.push((
            resource_index,
            message_index,
            MatMessage { pattern, attributes },
        ));
        for id in referenced {
            if let Some(position) = linear_find(resources, &id) {
                stack.push(position);
            }
        }
    }
}

impl<'a> MessagesView<'a> {
    #[inline]
    fn by_ordinal(&self, ordinal: u32) -> Option<&'a MatMessage> {
        match self {
            MessagesView::Indexed { cache, .. } => {
                cache.get(ordinal as usize).and_then(|slot| slot.as_ref())
            }
            MessagesView::Owned(_) | MessagesView::Linear { .. } => None,
        }
    }

    #[inline]
    fn pattern(&self, id: &str) -> Option<&'a [Element]> {
        match self {
            MessagesView::Owned(map) => map.get(id).and_then(|m| m.pattern.as_deref()),
            MessagesView::Indexed { index, cache } => {
                let ordinal = *index.index.get(id)?;
                cache[ordinal as usize]
                    .as_ref()
                    .and_then(|m| m.pattern.as_deref())
            }
            MessagesView::Linear { resources, cache } => {
                let (resource, message) = linear_find(resources, id)?;
                cache
                    .iter()
                    .find(|(r, m, _)| *r == resource && *m == message)
                    .and_then(|(_, _, mat)| mat.pattern.as_deref())
            }
        }
    }

    #[inline]
    fn attribute(&self, id: &str, attr: &str) -> Option<&'a [Element]> {
        match self {
            MessagesView::Owned(map) => map
                .get(id)
                .and_then(|m| m.attributes.get(attr))
                .map(Vec::as_slice),
            MessagesView::Indexed { index, cache } => {
                let ordinal = *index.index.get(id)?;
                cache[ordinal as usize]
                    .as_ref()
                    .and_then(|m| m.attributes.get(attr))
                    .map(Vec::as_slice)
            }
            MessagesView::Linear { resources, cache } => {
                let (resource, message) = linear_find(resources, id)?;
                cache
                    .iter()
                    .find(|(r, m, _)| *r == resource && *m == message)
                    .and_then(|(_, _, mat)| mat.attributes.get(attr))
                    .map(Vec::as_slice)
            }
        }
    }
}

/// The reference ids a span pattern names (rhoella-rs#103's closure
/// walk): message and term references, attribute references and the
/// expressions nested in call arguments and select arms.
fn collect_span_references(
    text: &str,
    pattern: &SpanPattern,
    arena: &[SpanElement],
    refs: &mut Vec<String>,
) {
    for element in pattern.elements(arena) {
        collect_span_element_references(text, pattern.base, element, arena, refs);
    }
}

fn collect_span_element_references(
    text: &str,
    base: u32,
    element: &SpanElement,
    arena: &[SpanElement],
    refs: &mut Vec<String>,
) {
    let slice = |range: (u32, u32)| {
        &text[base as usize + range.0 as usize..base as usize + range.1 as usize]
    };
    let walk_args = |args: &SpanCallArgs, refs: &mut Vec<String>| {
        for (_, _, element) in &args.named {
            collect_span_element_references(text, base, element, arena, refs);
        }
        for element in &args.positional {
            collect_span_element_references(text, base, element, arena, refs);
        }
    };
    match element {
        SpanElement::MessageRef(a, b) | SpanElement::MessageAttr(a, b, _, _) => {
            refs.push(slice((*a, *b)).to_string());
        }
        SpanElement::TermRef { id, args } => {
            refs.push(slice(*id).to_string());
            if let Some(args) = args {
                walk_args(args, refs);
            }
        }
        SpanElement::TermAttr { id, args, .. } => {
            refs.push(slice(*id).to_string());
            if let Some(args) = args {
                walk_args(args, refs);
            }
        }
        SpanElement::FuncRef { args, .. } => walk_args(args, refs),
        SpanElement::Select {
            selector, variants, ..
        } => {
            collect_span_element_references(text, base, &arena[*selector as usize], arena, refs);
            for (_, range) in variants {
                for element in &arena[range.start as usize..(range.start + range.len) as usize] {
                    collect_span_element_references(text, base, element, arena, refs);
                }
            }
        }
        _ => {}
    }
}

/// The bundle's storage. Resources arrive as parsed messages and index
/// nothing at parse time — the id-keyed index builds on first use, and
/// message materialization is lazy per format call (rhoella-rs#103).
#[derive(Debug, Clone)]
enum Store {
    Linear(ResourceList),
    Indexed(Box<Indexed>),
}

impl Default for Store {
    fn default() -> Self {
        Store::Linear(ResourceList::default())
    }
}

/// A locale tag stored inline when short: every BCP 47 tag a host
/// passes in practice fits the 23-byte inline slot, so setting the
/// bundle locale allocates nothing (rhoella-rs#163); a longer tag
/// spills to a String. The inline bytes always come from a `&str`
/// slice, so the tag reads back as valid UTF-8.
#[derive(Clone)]
enum LocaleTag {
    Inline { len: u8, bytes: [u8; 23] },
    Heap(String),
}

impl LocaleTag {
    #[inline]
    fn from_str(tag: &str) -> LocaleTag {
        let bytes = tag.as_bytes();
        if bytes.len() <= 23 {
            let mut inline = [0u8; 23];
            inline[..bytes.len()].copy_from_slice(bytes);
            LocaleTag::Inline {
                len: bytes.len() as u8,
                bytes: inline,
            }
        } else {
            LocaleTag::Heap(tag.to_string())
        }
    }

    #[inline]
    fn as_str(&self) -> &str {
        match self {
            LocaleTag::Inline { len, bytes } => {
                let slice = &bytes[..*len as usize];
                debug_assert!(std::str::from_utf8(slice).is_ok());
                // SAFETY: the inline bytes are copied from a `&str`'s
                // slice by `from_str`, so they are valid UTF-8.
                unsafe { std::str::from_utf8_unchecked(slice) }
            }
            LocaleTag::Heap(tag) => tag.as_str(),
        }
    }
}

/// A construction-error record (the reference's `Bundle::Error`,
/// fluent-rs's bundle errors): `error_type` is `"Parser"` (junk and
/// degenerate entries, recorded as the resource parses) or
/// `"Overriding"` (a duplicate message or function registration — the
/// first definition wins).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleError {
    pub error_type: String,
    pub desc: String,
}

/// The reference's junk-line wording (`junk line` plus the line as the
/// reference's inspect prints it), sized for a single allocation
/// (rhoella-rs#163): `format!` grows its buffer twice for the common
/// short line.
fn junk_line_desc(line: &str) -> String {
    use std::fmt::Write;
    let mut desc = String::with_capacity(12 + line.len());
    desc.push_str("junk line ");
    let _ = write!(desc, "{line:?}");
    desc
}

/// A parser error before rendering (rhoella-rs#163): the source ranges
/// are kept and the message text built on demand, so a clean parse
/// records nothing and a junk line costs one compact entry in the
/// resource's error list instead of a formatted String, the error-type
/// String and the rendered vector's growth. `Bundle::errors()` renders
/// the list in order on first read.
#[derive(Debug, Clone)]
pub(crate) enum PendingError {
    /// An unindented non-blank line outside any message: the line's
    /// byte range in the resource text.
    JunkLine { start: u32, end: u32 },
    /// `broken value on {id}`.
    BrokenValue { id: (u32, u32) },
    /// `broken attribute .{attr} on {id}`.
    BrokenAttr { attr: (u32, u32), id: (u32, u32) },
    /// `no value on {id}`.
    NoValue { id: (u32, u32) },
    /// `no attribute value on {id}`.
    NoAttrValue { id: (u32, u32) },
}

impl PendingError {
    /// The rendered error against the resource text — the reference
    /// wording, byte for byte.
    fn render(&self, text: &str) -> BundleError {
        let slice = |range: (u32, u32)| &text[range.0 as usize..range.1 as usize];
        match self {
            PendingError::JunkLine { start, end } => {
                BundleError::parser(junk_line_desc(&text[*start as usize..*end as usize]))
            }
            PendingError::BrokenValue { id } => {
                BundleError::parser(format!("broken value on {}", slice(*id)))
            }
            PendingError::BrokenAttr { attr, id } => BundleError::parser(format!(
                "broken attribute .{} on {}",
                slice(*attr),
                slice(*id)
            )),
            PendingError::NoValue { id } => {
                BundleError::parser(format!("no value on {}", slice(*id)))
            }
            PendingError::NoAttrValue { id } => {
                BundleError::parser(format!("no attribute value on {}", slice(*id)))
            }
        }
    }
}

/// Renders a resource's pending parser errors against its text.
pub(crate) fn render_pending_errors(text: &str, errors: &[PendingError]) -> Vec<BundleError> {
    errors.iter().map(|error| error.render(text)).collect()
}

/// One recorded construction error, in chronological order: a
/// resource's pending parser records (rendered against the resource on
/// first read) or a fully built error (an Overriding ruling recorded by
/// the fold or `register`).
#[derive(Clone)]
enum ErrorEntry {
    /// The parser records of resource `index` (the store's resource
    /// order).
    ResourceParsed(u32),
    Rendered(BundleError),
}

/// The bundle's error list: entries recorded by parse, the fold and
/// `register`, rendered into the public `Vec<BundleError>` on first
/// read (rhoella-rs#163).
#[derive(Clone, Default)]
struct BundleErrors {
    entries: Vec<ErrorEntry>,
    rendered: Option<Vec<BundleError>>,
}

impl BundleErrors {
    /// Records an entry; a rendered list from an earlier read is
    /// dropped so the next read rebuilds from the full entry list.
    fn push_entry(&mut self, entry: ErrorEntry) {
        self.entries.push(entry);
        self.rendered = None;
    }
}

impl BundleError {
    fn parser(desc: impl Into<String>) -> Self {
        Self {
            error_type: "Parser".to_string(),
            desc: desc.into(),
        }
    }

    fn overriding(desc: impl Into<String>) -> Self {
        Self {
            error_type: "Overriding".to_string(),
            desc: desc.into(),
        }
    }
}

#[derive(Default, Clone)]
pub struct Bundle {
    store: std::cell::RefCell<Store>,
    /// Whether a format has run on the unindexed store yet: the first
    /// format takes the linear cold path (span scan, no index), the
    /// second folds the store to the id index (rhoella-rs#103).
    formatted: std::cell::Cell<bool>,
    /// The bundle transform (rhoella#93): a callable applied to the
    /// pattern's TEXT at format time — never to string literals, number
    /// literals, variables, function results or variant keys.
    transform: Option<std::sync::Arc<dyn Fn(&str) -> String>>,
    /// The function registry: the ONLY source of function behavior —
    /// an unregistered name keeps the `{FN()}` fallback. `None` means
    /// the default registry (constructed lazily, so Bundle
    /// construction stays allocation-free — the bench gate).
    functions: Option<std::sync::Arc<FunctionMap>>,
    /// The bundle locale: the CLDR plural-category source for the
    /// numeric SELECT arm (the reference's `locales.first`). `None`
    /// means the default `en-US`.
    locale: Option<LocaleTag>,
    /// The construction-error list. Parser errors record as resources
    /// parse; Overriding errors record when the id index resolves
    /// duplicates (the lazy fold — hashing at `add_resource` time cost
    /// a quarter of the parse profile, so `errors()` forces the fold
    /// before reading).
    errors: std::cell::RefCell<BundleErrors>,
    /// Whether placeables carry the U+2068/U+2069 isolation marks (the
    /// reference's `use_isolating`, default FALSE — normative
    /// publication).
    use_isolating: bool,
}

/// A registered function callable (the reference:
/// `callable.call(*positional, **named)` — rendered positional
/// arguments and named options as strings in, rendered string out).
/// A `FunctionError` renders the bare `FN()` fallback; any other
/// error propagates, because it is a bug in the callable.
pub type RhoellaFunction =
    dyn Fn(&[String], &HashMap<String, String>) -> Result<String, FluentError> + Send + Sync;

pub type FunctionMap = HashMap<String, std::sync::Arc<RhoellaFunction>>;

/// The default function registry a Bundle starts with: the ISO-style
/// set the fleet needs first (the reference's `Functions::DEFAULT`).
/// Registration is explicit — a Bundle's registry is the ONLY source
/// of function behavior, and an unregistered name keeps the `{FN()}`
/// fallback. Hosts add their own with `Bundle::register`.
pub fn default_functions() -> &'static FunctionMap {
    static DEFAULT: std::sync::OnceLock<FunctionMap> = std::sync::OnceLock::new();
    DEFAULT.get_or_init(|| {
        let mut map = FunctionMap::new();
        map.insert("NUMBER".into(), std::sync::Arc::new(number_function));
        map.insert("SPELLOUT".into(), std::sync::Arc::new(spellout_function));
        map.insert("ORDINAL".into(), std::sync::Arc::new(ordinal_function));
        map.insert("LIST".into(), std::sync::Arc::new(list_function));
        map.insert("DATETIME".into(), std::sync::Arc::new(datetime_function));
        map
    })
}

impl Bundle {
    /// The bundle's registry (the default registry when none was
    /// supplied or registered into).
    pub fn functions(&self) -> &FunctionMap {
        self.functions
            .as_deref()
            .unwrap_or_else(|| default_functions())
    }

    /// The bundle locale (the plural-category lookup for the numeric
    /// SELECT arm); `en-US` unless `set_locale` replaced it.
    pub fn locale(&self) -> &str {
        self.locale
            .as_ref()
            .map_or("en-US", |tag| tag.as_str())
    }

    /// Sets the bundle locale — the CLDR plural category source for
    /// the numeric SELECT arm (the reference's `locales.first`). A tag
    /// up to 23 bytes is stored inline, so `set_locale("en-US")` on a
    /// fresh bundle allocates nothing (rhoella-rs#163).
    pub fn set_locale(&mut self, locale: impl AsRef<str>) -> &mut Self {
        self.locale = Some(LocaleTag::from_str(locale.as_ref()));
        self
    }

    /// Register a function callable. Registered functions participate
    /// in call expressions `{ FN($x, opt: "v") }`. A duplicate
    /// registration records an Overriding error and keeps the first
    /// definition (fluent-rs semantics).
    pub fn register(
        &mut self,
        name: impl Into<String>,
        callable: std::sync::Arc<RhoellaFunction>,
    ) -> &mut Self {
        let name = name.into();
        if self.functions().contains_key(&name) {
            self.errors
                .borrow_mut()
                .push_entry(ErrorEntry::Rendered(BundleError::overriding(format!(
                    "function {name} is already registered"
                ))));
            return self;
        }
        let mut map = self.functions().clone();
        map.insert(name, callable);
        self.functions = Some(std::sync::Arc::new(map));
        self
    }

    /// The construction-error list (the reference's `Bundle#errors`).
    /// Reading it resolves the id index first, so a duplicate message
    /// id is visible here without any format call.
    pub fn errors(&self) -> std::cell::Ref<'_, Vec<BundleError>> {
        self.indexed();
        {
            let mut errors = self.errors.borrow_mut();
            if errors.rendered.is_none() {
                let rendered = {
                    let store = self.store.borrow();
                    let resources: &[Resource] = match &*store {
                        Store::Indexed(indexed) => &indexed.resources,
                        Store::Linear(_) => unreachable!("folded above"),
                    };
                    let mut rendered: Vec<BundleError> =
                        Vec::with_capacity(errors.entries.len());
                    for entry in &errors.entries {
                        match entry {
                            ErrorEntry::ResourceParsed(index) => {
                                let resource = &resources[*index as usize];
                                for pending in &resource.errors {
                                    rendered.push(pending.render(&resource.text));
                                }
                            }
                            ErrorEntry::Rendered(error) => rendered.push(error.clone()),
                        }
                    }
                    rendered
                };
                errors.rendered = Some(rendered);
            }
        }
        std::cell::Ref::map(self.errors.borrow(), |errors| {
            errors.rendered.as_ref().expect("rendered above")
        })
    }

    /// Whether a PUBLIC message is present (the reference's
    /// `has_message?`, fluent-rs's `has_message`): terms never are, and
    /// an entry counts only when it carries a parsed value or at least
    /// one attribute with a parsed value.
    pub fn has_message(&self, id: &str) -> bool {
        if id.starts_with('-') {
            return false;
        }
        let store = self.store.borrow();
        match &*store {
            Store::Linear(resources) => {
                let Some((resource, message)) = linear_find(resources, id) else {
                    return false;
                };
                let message = &resources
                    .get(resource as usize)
                    .expect("linear resource index")
                    .messages[message as usize];
                message
                    .value
                    .as_ref()
                    .is_some_and(|pattern| !pattern.is_empty())
                    || message
                        .attrs
                        .iter()
                        .any(|(_, pattern)| !pattern.is_empty())
            }
            Store::Indexed(indexed) => {
                let Some(ordinal) = indexed.index.get(id).copied() else {
                    return false;
                };
                let (_, message) = indexed.span(ordinal);
                message
                    .value
                    .as_ref()
                    .is_some_and(|pattern| !pattern.is_empty())
                    || message
                        .attrs
                        .iter()
                        .any(|(_, pattern)| !pattern.is_empty())
            }
        }
    }

    /// Every accepted entry's id — messages and terms (terms keep their
    /// leading `-`) — in first-seen order; a duplicate id is listed once
    /// (the first definition wins, as in `has_message`). The reference
    /// `Bundle#messages` listing in a read-only shape (rhoella-rs#117).
    /// Reads the linear store's spans directly; the indexed store's
    /// ordinals are in first-seen order too, filtered to the ordinals
    /// the index points at.
    pub fn message_ids(&self) -> Vec<String> {
        let store = self.store.borrow();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut ids: Vec<String> = Vec::new();
        match &*store {
            Store::Linear(resources) => {
                for resource in resources.iter() {
                    for message in &resource.messages {
                        let id = &resource.text[message.id.0 as usize..message.id.1 as usize];
                        if seen.insert(id.to_string()) {
                            ids.push(id.to_string());
                        }
                    }
                }
            }
            Store::Indexed(indexed) => {
                for (ordinal, &(resource_index, message_index)) in
                    indexed.ordinals.iter().enumerate()
                {
                    let resource = &indexed.resources[resource_index as usize];
                    let message = &resource.messages[message_index as usize];
                    let id = &resource.text[message.id.0 as usize..message.id.1 as usize];
                    if indexed.index.get(id).copied() == Some(ordinal as u32)
                        && seen.insert(id.to_string())
                    {
                        ids.push(id.to_string());
                    }
                }
            }
        }
        ids
    }

    /// The sorted attribute names of the entry `id` (its first
    /// definition); an empty vector for an unknown id (rhoella-rs#117).
    pub fn message_attributes(&self, id: &str) -> Vec<String> {
        let store = self.store.borrow();
        let (text, message) = match &*store {
            Store::Linear(resources) => {
                let Some((resource, message)) = linear_find(resources, id) else {
                    return Vec::new();
                };
                let resource = resources
                    .get(resource as usize)
                    .expect("linear resource index");
                (
                    resource.text.as_str(),
                    &resource.messages[message as usize],
                )
            }
            Store::Indexed(indexed) => {
                let Some(ordinal) = indexed.index.get(id).copied() else {
                    return Vec::new();
                };
                let (resource, message) = indexed.span(ordinal);
                (resource.text.as_str(), message)
            }
        };
        let mut attributes: Vec<String> = message
            .attrs
            .iter()
            .map(|((start, end), _)| text[*start as usize..*end as usize].to_string())
            .collect();
        attributes.sort();
        attributes
    }

    /// Sets whether placeables carry the U+2068/U+2069 isolation marks
    /// (the reference's `use_isolating` option; default FALSE).
    pub fn set_isolating(&mut self, use_isolating: bool) -> &mut Self {
        self.use_isolating = use_isolating;
        self
    }

    /// Overrides the registry wholesale (the reference's
    /// `Bundle.new(functions: {})` — an empty map keeps the `{FN()}`
    /// fallback for every name).
    pub fn set_functions(&mut self, map: FunctionMap) -> &mut Self {
        self.functions = Some(std::sync::Arc::new(map));
        self
    }
}

/// NUMBER: the Fluent `NUMBER()` builtin (rhoella/rhoella#441) — the
/// Intl.NumberFormat option subset Fluent carries (fraction/significant
/// digits, minimumIntegerDigits, useGrouping, signDisplay, style
/// decimal/percent/currency/unit with currencyDisplay/unitDisplay,
/// notation standard/scientific/engineering/compact with
/// compactDisplay, numberingSystem, locale) over the sealed CLDR data.
/// The engine lives in `fluent_functions`; a non-numeric value or a
/// bad option value is a FunctionError (the `NUMBER()` fallback), an
/// unknown locale or unit is a loud CldrError, and without a locale
/// (or another data-driven option) the package is never touched.
pub fn number_function(
    positional: &[String],
    named: &HashMap<String, String>,
) -> Result<String, FluentError> {
    crate::fluent_functions::number_function(positional, named)
}

/// DATETIME: the Fluent `DATETIME()` builtin (rhoella/rhoella#441) —
/// ISO-8601 date/date-time input over the sealed CLDR date patterns,
/// availableFormats skeletons and calendar symbols (`dateStyle` /
/// `timeStyle`, component options, hour cycles, fractional seconds,
/// day periods, the UTC zone names). Private: the registry entry is
/// the public surface, not a free function (any surface beyond the
/// parity matrix fails `tests/surface_parity.rs`).
fn datetime_function(
    positional: &[String],
    named: &HashMap<String, String>,
) -> Result<String, FluentError> {
    crate::fluent_functions::datetime_function(positional, named)
}

/// SPELLOUT: RBNF-backed number spelling over the sealed CLDR
/// package — `SPELLOUT($n, locale: "ja", ruleset: "spellout-cardinal")`.
/// Invalid number arguments raise FunctionError (the `SPELLOUT()`
/// fallback); a locale or ruleset the package lacks, or rule syntax
/// the evaluator does not implement, raises CldrError — loud, never
/// silently wrong.
pub fn spellout_function(
    positional: &[String],
    named: &HashMap<String, String>,
) -> Result<String, FluentError> {
    let value = positional.first().map(String::as_str).unwrap_or("");
    let locale = named
        .get("locale")
        .cloned()
        .unwrap_or_else(|| "en-US".into());
    let ruleset = named
        .get("ruleset")
        .cloned()
        .unwrap_or_else(|| "spellout-cardinal".into());
    cldr::spellout(integer_argument("SPELLOUT", value)?, &locale, &ruleset)
}

/// ORDINAL: the spellout-ordinal surface ("1st"→"first", ja "第…"),
/// defaulting to the locale's citation ordinal role.
pub fn ordinal_function(
    positional: &[String],
    named: &HashMap<String, String>,
) -> Result<String, FluentError> {
    let value = positional.first().map(String::as_str).unwrap_or("");
    let locale = named
        .get("locale")
        .cloned()
        .unwrap_or_else(|| "en-US".into());
    let ruleset = named
        .get("ruleset")
        .cloned()
        .unwrap_or_else(|| "spellout-ordinal".into());
    cldr::spellout(integer_argument("ORDINAL", value)?, &locale, &ruleset)
}

fn integer_argument(name: &str, value: &str) -> Result<i128, FluentError> {
    let trimmed = value.trim();
    let body = trimmed.strip_prefix('-').unwrap_or(trimmed);
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FluentError::Function(format!(
            "{name} expects a number, got {value:?}"
        )));
    }
    trimmed
        .parse::<i128>()
        .map_err(|_| FluentError::Function(format!("expects an integer, got {value:?}")))
}

/// LIST: fluent's list-conjunction builtin over the baked CLDR
/// listPatterns — `LIST($items, conj: "and"/"or"/"unit")` joins
/// already-localized items with the locale's start/middle/end/"2"
/// pairs (the host localizes; rhoella only joins). Items arrive as a
/// Fluent list variable (rendered ", "-joined — the formatter's join
/// convention) or a literal string of the same shape; locales the
/// package lacks fall back to the bare ", " join.
pub fn list_function(
    positional: &[String],
    named: &HashMap<String, String>,
) -> Result<String, FluentError> {
    let value = positional.first().map(String::as_str).unwrap_or("");
    let items: Vec<&str> = if value.is_empty() {
        Vec::new()
    } else {
        value.split(", ").collect()
    };
    let locale = named
        .get("locale")
        .cloned()
        .unwrap_or_else(|| "en-US".into());
    let conj = named.get("conj").cloned().unwrap_or_else(|| "and".into());
    let style = named
        .get("style")
        .cloned()
        .unwrap_or_else(|| "standard".into());
    cldr::list(&items, &locale, &conj, &style)
}

/// One pattern section under construction (a message value or an
/// attribute): the head — the bytes after `id = ` / `.attr = ` — plus
/// every line that joined it, all recorded as byte ranges into the
/// resource source. The line machine never materializes line lists:
/// the common-indent minimum folds in as lines join, and the join
/// happens once, at close, straight into the resource text.
struct Section {
    /// The head's byte range (end-trimmed for attribute heads).
    head: (u32, u32),
    /// Where the head's source line ends (its '\n' position): the
    /// continuation lines start after it.
    head_line_end: u32,
    /// End of the last line that joined (the head's end at first).
    end: u32,
    /// Whether any line follows the head — the single-line fast path
    /// parses the head in place; a multi-line section joins at close.
    multi: bool,
    /// Min leading space/tab run over the section's non-empty lines
    /// (`u32::MAX` while the set is empty — spelled 0 at use).
    min_indent: u32,
    /// Whether every joined line is blank (`close_block`'s all-blank
    /// value check — O(1) here, a rescan in the reference).
    blank_only: bool,
}

impl Section {
    fn new(head: (u32, u32), head_line_end: u32, indent: u32, blank: bool) -> Self {
        Section {
            head,
            head_line_end,
            end: head.1,
            multi: false,
            min_indent: if head.1 > head.0 { indent } else { u32::MAX },
            blank_only: blank,
        }
    }

    /// A continuation line joins.
    fn push_line(&mut self, line_end: u32, indent: u32, blank: bool, non_empty: bool) {
        self.multi = true;
        self.end = line_end;
        if non_empty {
            self.min_indent = self.min_indent.min(indent);
        }
        if !blank {
            self.blank_only = false;
        }
    }

    /// An interior blank run joins: its lines contribute the empty
    /// lines of the join (the reference pushes them as "").
    fn commit_blanks(&mut self, blank_run_end: u32) {
        self.multi = true;
        self.end = blank_run_end;
    }

    fn prefix(&self) -> u32 {
        if self.min_indent == u32::MAX {
            0
        } else {
            self.min_indent
        }
    }
}

/// The message block under construction: the id line plus its value
/// and attribute sections. The brace balance is maintained
/// incrementally as lines join — the reference rescans the joined
/// block on every blank/unindented line, which is quadratic in
/// junk-heavy input.
struct OpenBlock {
    id: (u32, u32),
    value: Section,
    attrs: Vec<((u32, u32), Section)>,
    /// The section continuation lines and blank runs join: `None` is
    /// the value, `Some(i)` the attribute at index i.
    current: Option<usize>,
    /// Open-brace count over the lines that joined, ignoring braces
    /// inside string literals.
    open: i32,
    /// Whether the block's scan sits inside a string literal.
    in_string: bool,
}

impl OpenBlock {
    fn unbalanced(&self) -> bool {
        self.open > 0
    }

    fn section(&mut self) -> &mut Section {
        match self.current {
            None => &mut self.value,
            Some(i) => &mut self.attrs[i].1,
        }
    }
}

/// The reference's blank set — Ruby String#strip's whitespace: NUL,
/// tab, LF, VT, FF, CR, space. Pure ASCII, so byte iteration is
/// equivalent (any other byte, including UTF-8 payload, is non-blank).
#[inline]
fn is_blank_byte(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | 0x00)
}

#[inline]
fn is_blank_bytes(bytes: &[u8]) -> bool {
    bytes.iter().all(|&c| is_blank_byte(c))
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

/// One pass over a line: its end, its leading indent, its blankness,
/// and the brace/quote balance delta given the in-string state at its
/// start. Braces, quotes and the blank set are ASCII, so byte
/// iteration is balance- and blankness-equivalent.
struct Scanned {
    /// The line's end, exclusive of the '\n'.
    line_end: usize,
    /// The start of the next line (the '\n' skipped).
    next: usize,
    /// The leading space/tab run (the strip set).
    indent: usize,
    /// Whether the whole line sits in the reference's blank set.
    blank: bool,
    /// Net open braces outside string literals.
    open_delta: i32,
    /// The in-string state after the line.
    in_string: bool,
}

/// Word-at-a-time helpers for the byte scans the parser runs on short
/// runs: an 8-byte step with the classic zero-byte mask — an inline
/// SWAR loop beats a SIMD library call on the parser's ~15-byte lines
/// (rhoella-rs#163).
#[inline]
fn swar_repeat(byte: u8) -> u64 {
    0x0101_0101_0101_0101u64.wrapping_mul(byte as u64)
}

/// The high bit of every byte of `x` that holds zero (plus harmful
/// only-after-the-first-zero marks, which callers re-read the byte to
/// dismiss).
#[inline]
fn swar_zeros(x: u64) -> u64 {
    x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080
}

/// The first occurrence of `needle` in `haystack`.
#[inline]
fn find_byte(needle: u8, haystack: &[u8]) -> Option<usize> {
    let repeated = swar_repeat(needle);
    let mut offset = 0usize;
    let mut chunks = haystack.chunks_exact(8);
    for chunk in &mut chunks {
        let word = u64::from_le_bytes([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
        ]);
        let mask = swar_zeros(word ^ repeated);
        if mask != 0 {
            return Some(offset + (mask.trailing_zeros() / 8) as usize);
        }
        offset += 8;
    }
    for (i, &byte) in chunks.remainder().iter().enumerate() {
        if byte == needle {
            return Some(offset + i);
        }
    }
    None
}

#[inline(always)]
fn scan_line(bytes: &[u8], start: usize, in_string: bool) -> Scanned {
    // The leading space/tab run (the indent).
    let mut i = 0usize;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    let indent = i;
    // One word-at-a-time pass finds the line end and the brace/quote
    // specials together: a word with none of them skips 8 bytes.
    let rest = &bytes[i..];
    let quote = swar_repeat(b'"');
    let open = swar_repeat(b'{');
    let close = swar_repeat(b'}');
    let newline = swar_repeat(b'\n');
    let mut open_delta = 0i32;
    let mut in_str = in_string;
    let mut line_len = bytes.len();
    let mut offset = 0usize;
    let mut chunks = rest.chunks_exact(8);
    let mut finished = false;
    for chunk in &mut chunks {
        let word = u64::from_le_bytes([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
        ]);
        let mut mask = swar_zeros(word ^ quote)
            | swar_zeros(word ^ open)
            | swar_zeros(word ^ close)
            | swar_zeros(word ^ newline);
        while mask != 0 {
            let at = (mask.trailing_zeros() / 8) as usize;
            let byte = chunk[at];
            if byte == b'\n' {
                line_len = i + offset + at;
                finished = true;
                break;
            }
            match byte {
                b'"' => in_str = !in_str,
                b'{' if !in_str => open_delta += 1,
                b'}' if !in_str => open_delta -= 1,
                _ => {}
            }
            mask &= !(0x80u64 << (at * 8));
        }
        if finished {
            break;
        }
        offset += 8;
    }
    if !finished {
        let tail = chunks.remainder();
        for (at, &byte) in tail.iter().enumerate() {
            if byte == b'\n' {
                line_len = i + offset + at;
                break;
            }
            match byte {
                b'"' => in_str = !in_str,
                b'{' if !in_str => open_delta += 1,
                b'}' if !in_str => open_delta -= 1,
                _ => {}
            }
        }
    }
    let line_end = start + line_len;
    let next = if line_len < bytes.len() {
        line_end + 1
    } else {
        line_end
    };
    // Blankness: every byte before the newline sits in the reference's
    // blank set. After the leading space/tab run the head byte settles
    // the common cases at once; the rarer whitespace controls (VT, FF,
    // CR, NUL) run the full check.
    let line = &bytes[..line_len];
    let blank = if line_len == indent {
        true
    } else {
        match line[indent] {
            0x0B | 0x0C | b'\r' | 0x00 => is_blank_bytes(line),
            _ => false,
        }
    };
    Scanned {
        line_end,
        next,
        indent,
        blank,
        open_delta,
        in_string: in_str,
    }
}

/// A section head's own metrics: its leading space/tab run and whether
/// the head is blank (the value's first line — the bytes after `= `).
#[inline]
fn head_metrics(bytes: &[u8]) -> (usize, bool) {
    let mut i = 0usize;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    (i, is_blank_bytes(bytes))
}

/// The end of the line's non-blank prefix — the reference's trailing
/// strip, which only attribute heads undergo (their value ends at the
/// stripped end).
#[inline]
fn stripped_end(bytes: &[u8], start: usize, end: usize) -> usize {
    let mut e = end;
    while e > start && is_blank_bytes(&bytes[e - 1..e]) {
        e -= 1;
    }
    e
}

#[inline]
fn skip_placeable_spaces(raw: &[u8], mut pos: usize) -> usize {
    while pos < raw.len() && (raw[pos] == b' ' || raw[pos] == b'\t' || raw[pos] == b'\n') {
        pos += 1;
    }
    pos
}

fn context(raw: &[u8], pos: usize) -> String {
    // The reference's window is `@raw[[pos - 10, 0].max, 20]`: ten
    // CHARACTERS back from the position, twenty forward, on character
    // boundaries — never a byte count (a multibyte context must open
    // and close on the same characters the reference prints).
    let pos = pos.min(raw.len());
    let mut start = pos;
    let mut back = 0;
    while start > 0 && back < 10 {
        start -= 1;
        while start > 0 && (raw[start] & 0xC0) == 0x80 {
            start -= 1;
        }
        back += 1;
    }
    let mut end = start;
    let mut forward = 0;
    while end < raw.len() && forward < 20 {
        let mut step = 1;
        while end + step < raw.len() && (raw[end + step] & 0xC0) == 0x80 {
            step += 1;
        }
        end += step;
        forward += 1;
    }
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
    /// identifier expected at {}
    Ident(usize),
    /// expected "x" at {}
    Expected(u8, usize),
    UnterminatedString,
    BadUnicodeEscape,
    BadEscape,
    /// unsupported placeable at {}
    UnsupportedPlaceable(usize),
    /// unsupported argument at {}
    UnsupportedArgument(usize),
    /// selector arm expected at {}
    SelectorArm(usize),
    SelectorNoDefault,
    UnclosedArmKey,
    TermValueSelector,
    FuncRequiresArgs,
    MessageNotCallable,
    /// expected , or ) in call arguments at {}
    ExpectedCommaOrParen(usize),
}

impl Fail {
    /// Renders the exact message the eager path produced, against the
    /// bytes the scan was running over.
    fn render(self, raw: &[u8]) -> String {
        match self {
            Fail::Ident(pos) => format!("identifier expected at {}", context(raw, pos)),
            Fail::Expected(ch, pos) => {
                format!("expected \"{}\" at {}", ch as char, context(raw, pos))
            }
            Fail::UnterminatedString => "unterminated string literal".into(),
            Fail::BadUnicodeEscape => "bad unicode escape".into(),
            Fail::BadEscape => "bad escape in string literal".into(),
            Fail::UnsupportedPlaceable(pos) => {
                format!("unsupported placeable at {}", context(raw, pos))
            }
            Fail::UnsupportedArgument(pos) => {
                format!("unsupported argument at {}", context(raw, pos))
            }
            Fail::SelectorArm(pos) => format!("selector arm expected at {}", context(raw, pos)),
            Fail::SelectorNoDefault => "selector without default arm".into(),
            Fail::UnclosedArmKey => "unclosed arm key".into(),
            Fail::TermValueSelector => "term value may not be a selector".into(),
            Fail::FuncRequiresArgs => "function reference requires call arguments".into(),
            Fail::MessageNotCallable => "message is not callable".into(),
            Fail::ExpectedCommaOrParen(pos) => {
                format!("expected , or ) in call arguments at {}", context(raw, pos))
            }
        }
    }
}

type PResult<T> = Result<T, Fail>;

fn ident(raw: &[u8], pos: &mut usize) -> PResult<String> {
    let start = *pos;
    if start < raw.len() && (raw[start].is_ascii_alphabetic() || raw[start] == b'-') {
        let mut i = start + 1;
        while i < raw.len() && (raw[i].is_ascii_alphanumeric() || raw[i] == b'_' || raw[i] == b'-')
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
#[inline]
fn is_uppercase_range(raw: &[u8], name: (u32, u32)) -> bool {
    let bytes = &raw[name.0 as usize..name.1 as usize];
    !bytes.is_empty()
        && bytes[0].is_ascii_uppercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

#[inline]
fn expect(raw: &[u8], pos: &mut usize, ch: u8) -> PResult<()> {
    if *pos >= raw.len() || raw[*pos] != ch {
        return Err(Fail::Expected(ch, *pos));
    }
    *pos += 1;
    Ok(())
}

/// Two-byte lookahead that is nil-safe at end of input (mirrors
/// Ruby's `@raw[@pos, 2] == "->"`).
#[inline]
fn at(raw: &[u8], pos: usize, text: &[u8]) -> bool {
    raw.get(pos..pos + text.len()) == Some(text)
}

fn parse_elements(raw: &[u8], pos: &mut usize, stop_arm: bool) -> PResult<Vec<Element>> {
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
            while scan < raw.len()
                && (raw[scan] == b' ' || raw[scan] == b'\t' || raw[scan] == b'\n')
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
            // No flush before the placeable: a merged literal (or a
            // run of them — adjacent placeables) EXTENDS the text run,
            // so a surrogate pair straddling two literals pairs the
            // way the reference merges adjacent text. The flush waits
            // for an element, which ends the run.
            *pos += 1;
            match parse_placeable(raw, pos, stop_arm, &mut run, &mut carry, &mut scratch)? {
                Piece::Merged => {}
                Piece::Element(element) => {
                    flush_run(&mut run, &mut carry, &mut elements);
                    elements.push(element);
                }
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
#[inline]
fn text_run_end(raw: &[u8], start: usize, stop_arm: bool) -> usize {
    if !stop_arm {
        // A plain text run ends at the next '{' or the pattern's end:
        // a word-at-a-time byte search — '{' (0x7B) never occurs
        // inside a multi-byte UTF-8 sequence, so the hit is a run
        // boundary and the whole UTF-8 windows in between stay intact
        // (rhoella-rs#163).
        return match find_byte(b'{', &raw[start..]) {
            Some(at) => start + at,
            None => raw.len(),
        };
    }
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
            while scan < raw.len()
                && (raw[scan] == b' ' || raw[scan] == b'\t' || raw[scan] == b'\n')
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

#[inline]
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
        if let Some((text, len)) = scan_number_open(raw, *pos) {
            // A number literal may be a select selector.
            *pos += len;
            *pos = skip_placeable_spaces(raw, *pos);
            if at(raw, *pos, b"->") {
                *pos += 2;
                return parse_select(raw, pos, Element::Text(text)).map(Piece::Element);
            }
            flush_carry(run, carry);
            run.push_str(&text);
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
fn parse_reference(raw: &[u8], pos: &mut usize, name: &str, _stop: bool) -> PResult<Piece> {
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
            Some(attr) => Element::MessageAttr {
                id: name.to_string(),
                attr,
            },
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
        return Some((
            String::from_utf8_lossy(&raw[start..i]).into_owned(),
            k - start,
        ));
    }
    None
}

/// Argument values: string/number literals, variables, message
/// references, member references and nested function calls — parsed to
/// the same element shape as placeables.
fn parse_arg_expression(raw: &[u8], pos: &mut usize) -> PResult<Element> {
    *pos = skip_placeable_spaces(raw, *pos);
    if *pos < raw.len() && raw[*pos] == b'"' {
        let mut units = Vec::new();
        parse_string_literal(raw, pos, true, &mut units)?;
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
        // Function calls nest in arguments ({ IDENTITY(IDENTITY(1)) });
        // member references resolve ({ IDENTITY(foo.attr) }); a
        // lowercase callee with parentheses stays Junk via the caller.
        if is_uppercase(&name) && *pos < raw.len() && raw[*pos] == b'(' {
            let args = parse_call_arguments(raw, pos)?;
            return Ok(Element::FuncRef { name, args });
        }
        if *pos < raw.len() && raw[*pos] == b'.' {
            *pos += 1;
            let attr = ident(raw, pos)?;
            return Ok(Element::MessageAttr { id: name, attr });
        }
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

/// The number literal is scanned before its text is built: a `-` that
/// starts a term reference is not a number and must not allocate
/// (rhoella-rs#113).
fn scan_number_body(raw: &[u8], start: usize) -> Option<(String, usize)> {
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
    let mut end = i;
    if i < raw.len() && raw[i] == b'.' {
        let mut j = i + 1;
        while j < raw.len() && raw[j].is_ascii_digit() {
            j += 1;
        }
        if j > i + 1 {
            end = j;
        }
    }
    let mut text = String::with_capacity(end - start);
    text.push_str(std::str::from_utf8(&raw[start..end]).expect("number literals are ASCII"));
    Some((text, end - start))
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
) -> PResult<()> {
    *pos += 1; // opening quote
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
                            u32::from_str_radix(hex, 16).map_err(|_| Fail::BadUnicodeEscape)?,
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
                            u32::from_str_radix(hex, 16).map_err(|_| Fail::BadUnicodeEscape)?,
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
    Ok(())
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
#[inline]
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
#[inline]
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

/// Merges a string literal's units into the run as a LITERAL segment:
/// the bundle transform never touches it (rhoella#93). The carry still
/// crosses (a pair may straddle literals).
fn push_literal(
    pending: &mut Option<SpanRunPart>,
    parts: &mut Vec<SpanRunPart>,
    carry: &mut Option<u32>,
    units: &[u32],
) {
    let extends = matches!(pending, Some(SpanRunPart::Literal(_)));
    if extends {
        if let Some(SpanRunPart::Literal(text)) = pending {
            push_units(text, carry, units);
        }
        return;
    }
    if let Some(done) = pending.take() {
        parts.push(done);
    }
    let mut text = String::new();
    push_units(&mut text, carry, units);
    *pending = Some(SpanRunPart::Literal(text));
}

/// Merges already-decoded bytes (a number literal) as a LITERAL
/// segment (rhoella#93).
fn push_literal_str(
    pending: &mut Option<SpanRunPart>,
    parts: &mut Vec<SpanRunPart>,
    carry: &mut Option<u32>,
    text: String,
) {
    settle_carry(pending, parts, carry);
    let extends = matches!(pending, Some(SpanRunPart::Literal(_)));
    if extends {
        if let Some(SpanRunPart::Literal(decoded)) = pending {
            decoded.push_str(&text);
        }
        return;
    }
    if let Some(done) = pending.take() {
        parts.push(done);
    }
    *pending = Some(SpanRunPart::Literal(text));
}

/// Merges already-decoded bytes (a number literal) into the run.
fn push_decoded_str(
    pending: &mut Option<SpanRunPart>,
    parts: &mut Vec<SpanRunPart>,
    carry: &mut Option<u32>,
    text: String,
) {
    settle_carry(pending, parts, carry);
    let extends = matches!(pending, Some(SpanRunPart::Decoded(_)));
    if extends {
        if let Some(SpanRunPart::Decoded(decoded)) = pending {
            decoded.push_str(&text);
        }
        return;
    }
    if let Some(done) = pending.take() {
        parts.push(done);
    }
    *pending = Some(SpanRunPart::Decoded(text));
}

/// Ends the run: settle the carry, commit the trailing part, and
/// emit one element — a bare span, a decoded String, or the mixed
/// parts in order. A run of one part — the common case — emits straight
/// from `pending` without touching the `parts` buffer (the allocation
/// diet, rhoella-rs#113).
#[inline]
fn flush_run_span(
    pending: &mut Option<SpanRunPart>,
    parts: &mut Vec<SpanRunPart>,
    carry: &mut Option<u32>,
    elements: &mut Staged,
) {
    settle_carry(pending, parts, carry);
    if parts.is_empty() {
        match pending.take() {
            None => {}
            Some(SpanRunPart::Span(a, b)) => elements.push(SpanElement::Text(a, b)),
            Some(SpanRunPart::Decoded(text)) => elements.push(SpanElement::TextDecoded(text)),
            Some(SpanRunPart::Literal(text)) => elements.push(SpanElement::TextLiteral(text)),
        }
        return;
    }
    if let Some(done) = pending.take() {
        parts.push(done);
    }
    match parts.len() {
        1 => match parts.pop().expect("one part checked above") {
            SpanRunPart::Span(a, b) => elements.push(SpanElement::Text(a, b)),
            SpanRunPart::Decoded(text) => elements.push(SpanElement::TextDecoded(text)),
            SpanRunPart::Literal(text) => elements.push(SpanElement::TextLiteral(text)),
        },
        _ => elements.push(SpanElement::TextMixed(std::mem::take(parts))),
    }
    parts.clear();
}

/// The pattern staging stack (rhoella-rs#163): a pattern's own elements
/// accumulate here and move to the resource arena as one contiguous run
/// when the pattern closes. The first slots sit inline — a message
/// pattern carries a handful of elements — so parsing a resource
/// allocates no staging vector; deeper stacks spill to the heap.
struct Staged {
    inline: [Option<SpanElement>; 8],
    inline_len: usize,
    spill: Vec<SpanElement>,
}

impl Staged {
    #[inline]
    fn new() -> Self {
        Staged {
            inline: [const { None }; 8],
            inline_len: 0,
            spill: Vec::new(),
        }
    }

    #[inline]
    fn len(&self) -> usize {
        self.inline_len + self.spill.len()
    }

    #[inline]
    fn push(&mut self, element: SpanElement) {
        if self.inline_len < self.inline.len() {
            self.inline[self.inline_len] = Some(element);
            self.inline_len += 1;
        } else {
            self.spill.push(element);
        }
    }

    /// Moves the stack's elements from `base` on into `arena` as one
    /// contiguous run, in stack order, and returns the run's start
    /// index in the arena.
    fn drain_into(&mut self, base: usize, arena: &mut Vec<SpanElement>) -> u32 {
        let start = arena.len() as u32;
        let inline_from = base.min(self.inline_len);
        for slot in &mut self.inline[inline_from..self.inline_len] {
            arena.push(slot.take().expect("occupied inline slot"));
        }
        self.inline_len = inline_from;
        let spill_from = base.saturating_sub(self.inline.len());
        if spill_from < self.spill.len() {
            arena.extend(self.spill.drain(spill_from..));
        }
        start
    }
}

/// Span mirror of parse_elements: identical structure, spans instead
/// of owned text. The pattern's own elements stage on `scratch` and
/// move to the resource `arena` as one contiguous run when the
/// pattern closes — a nested select parses its selector and arms
/// into the arena while the parent's run is still staged, so nested
/// elements never split the parent's run (rhoella-rs#163).
fn parse_elements_span(
    raw: &[u8],
    pos: &mut usize,
    stop_arm: bool,
    arena: &mut Vec<SpanElement>,
    scratch: &mut Staged,
) -> PResult<SpanRange> {
    // The pattern's own elements accumulate on the staging stack; the
    // run moves to the arena at the end (one allocation per resource).
    let base_len = scratch.len();
    let mut parts: Vec<SpanRunPart> = Vec::new();
    let mut pending: Option<SpanRunPart> = None;
    // A pending high surrogate: a literal's trailing high surrogate
    // pairs with the next unit — even a following literal's.
    let mut carry: Option<u32> = None;
    // Reused scratch for one string literal's UTF-16 units.
    let mut scratch_units = Vec::new();
    while *pos < raw.len() {
        if stop_arm {
            let mut scan = *pos;
            while scan < raw.len()
                && (raw[scan] == b' ' || raw[scan] == b'\t' || raw[scan] == b'\n')
            {
                scan += 1;
            }
            if scan < raw.len() && (raw[scan] == b'*' || raw[scan] == b'[' || raw[scan] == b'}') {
                *pos = scan;
                break;
            }
        }
        if raw[*pos] == b'{' {
            // No flush before the placeable: a merged literal (or a
            // run of them — adjacent placeables) EXTENDS the text run,
            // so a surrogate pair straddling two literals pairs the
            // way the reference merges adjacent text. The flush waits
            // for an element, which ends the run.
            *pos += 1;
            match parse_placeable_span(
                raw,
                pos,
                stop_arm,
                &mut pending,
                &mut parts,
                &mut carry,
                &mut scratch_units,
                arena,
                scratch,
            )? {
                SpanPiece::Merged => {}
                SpanPiece::Element(element) => {
                    flush_run_span(&mut pending, &mut parts, &mut carry, scratch);
                    scratch.push(element);
                }
            }
        } else {
            let run_end = text_run_end(raw, *pos, stop_arm);
            push_text_span(*pos, run_end, &mut pending, &mut parts, &mut carry);
            *pos = run_end;
        }
    }
    flush_run_span(&mut pending, &mut parts, &mut carry, scratch);
    let len = (scratch.len() - base_len) as u32;
    let start = scratch.drain_into(base_len, arena);
    Ok(SpanRange { start, len })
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
    arena: &mut Vec<SpanElement>,
    staged: &mut Staged,
) -> PResult<SpanPiece> {
    *pos = skip_placeable_spaces(raw, *pos);
    if *pos < raw.len() && raw[*pos] == b'{' {
        // Placeables nest: { { "Foo" } }.
        *pos += 1;
        let inner = parse_placeable_span(raw, pos, stop, pending, parts, carry, scratch, arena, staged)?;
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
            return parse_select_span(raw, pos, SpanElement::Str(selector), arena, staged)
                .map(SpanPiece::Element);
        }
        push_literal(pending, parts, carry, scratch);
        expect(raw, pos, b'}')?;
        return Ok(SpanPiece::Merged);
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_digit() || raw[*pos] == b'-') {
        if let Some((text, len)) = scan_number_open(raw, *pos) {
            // A number literal may be a select selector.
            *pos += len;
            *pos = skip_placeable_spaces(raw, *pos);
            if at(raw, *pos, b"->") {
                *pos += 2;
                return parse_select_span(raw, pos, SpanElement::TextDecoded(text), arena, staged)
                    .map(SpanPiece::Element);
            }
            push_literal_str(pending, parts, carry, text);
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
            return parse_select_span(raw, pos, SpanElement::Var(name.0, name.1), arena, staged)
                .map(SpanPiece::Element);
        }
        expect(raw, pos, b'}')?;
        return Ok(SpanPiece::Element(SpanElement::Var(name.0, name.1)));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_alphabetic() || raw[*pos] == b'-') {
        let name = ident_span(raw, pos)?;
        return parse_reference_span(raw, pos, name, stop, arena, staged);
    }
    Err(Fail::UnsupportedPlaceable(*pos))
}

/// Span mirror of parse_reference. (References never merge into the
/// pending run: parse_elements_span flushes it when the reference
/// resolves to an element.)
fn parse_reference_span(
    raw: &[u8],
    pos: &mut usize,
    name: (u32, u32),
    _stop: bool,
    arena: &mut Vec<SpanElement>,
    staged: &mut Staged,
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
            Some(Box::new(parse_call_arguments_span(raw, pos)?))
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
                SpanElement::TermAttr {
                    id: name,
                    attr,
                    args,
                },
                arena,
                staged,
            )
            .map(SpanPiece::Element);
        }
        expect(raw, pos, b'}')?;
        return Ok(SpanPiece::Element(match attribute {
            Some(attr) => SpanElement::TermAttr {
                id: name,
                attr,
                args,
            },
            None => SpanElement::TermRef { id: name, args },
        }));
    }
    if is_uppercase_range(raw, name) {
        if !has_call {
            return Err(Fail::FuncRequiresArgs);
        }
        let args = Box::new(parse_call_arguments_span(raw, pos)?);
        *pos = skip_placeable_spaces(raw, *pos);
        if at(raw, *pos, b"->") {
            *pos += 2;
            return parse_select_span(raw, pos, SpanElement::FuncRef { name, args }, arena, staged)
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
        return parse_select_span(raw, pos, element, arena, staged).map(SpanPiece::Element);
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

/// A plain ASCII string literal (no escape, every byte < 0x80): the
/// decoded string is the slice itself. Returns the offset after the
/// closing quote, or None when the literal needs the unit decoder.
fn plain_ascii_literal_end(raw: &[u8], start: usize) -> Option<usize> {
    if raw.get(start) != Some(&b'"') {
        return None;
    }
    let mut i = start + 1;
    while i < raw.len() {
        let b = raw[i];
        if b == b'"' {
            return Some(i + 1);
        }
        if b >= 0x80 || b == b'\\' {
            return None;
        }
        i += 1;
    }
    None
}

/// Argument values (span mirror of parse_arg_expression): literals,
/// variables, message references, member references and nested
/// function calls.
fn parse_arg_expression_span(raw: &[u8], pos: &mut usize) -> PResult<SpanElement> {
    *pos = skip_placeable_spaces(raw, *pos);
    if *pos < raw.len() && raw[*pos] == b'"' {
        if let Some(end) = plain_ascii_literal_end(raw, *pos) {
            // An escape-free literal stays a span of the resource text.
            let span = ((*pos + 1) as u32, (end - 1) as u32);
            *pos = skip_placeable_spaces(raw, end);
            return Ok(SpanElement::StrSpan(span.0, span.1));
        }
        let mut units = Vec::new();
        parse_string_literal(raw, pos, true, &mut units)?;
        return Ok(SpanElement::Str(decode_units(&units)));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_digit() || raw[*pos] == b'-') {
        if let Some((text, len)) = scan_number_open(raw, *pos) {
            *pos += len;
            return Ok(SpanElement::TextDecoded(text));
        }
    }
    if *pos < raw.len() && raw[*pos] == b'$' {
        *pos += 1;
        let name = ident_span(raw, pos)?;
        return Ok(SpanElement::Var(name.0, name.1));
    }
    if *pos < raw.len() && (raw[*pos].is_ascii_alphabetic() || raw[*pos] == b'-') {
        let name = ident_span(raw, pos)?;
        // Function calls nest in arguments ({ IDENTITY(IDENTITY(1)) });
        // member references resolve ({ IDENTITY(foo.attr) }).
        let text = &raw[name.0 as usize..name.1 as usize];
        if is_uppercase(std::str::from_utf8(text).unwrap_or_default())
            && *pos < raw.len()
            && raw[*pos] == b'('
        {
            let args = Box::new(parse_call_arguments_span(raw, pos)?);
            return Ok(SpanElement::FuncRef { name, args });
        }
        if *pos < raw.len() && raw[*pos] == b'.' {
            *pos += 1;
            let attr = ident_span(raw, pos)?;
            return Ok(SpanElement::MessageAttr(name.0, name.1, attr.0, attr.1));
        }
        return Ok(SpanElement::MessageRef(name.0, name.1));
    }
    Err(Fail::UnsupportedArgument(*pos))
}

/// Identifier as a byte range (mirror of ident, no copy).
#[inline]
fn ident_span(raw: &[u8], pos: &mut usize) -> PResult<(u32, u32)> {
    let start = *pos;
    if start < raw.len() && (raw[start].is_ascii_alphabetic() || raw[start] == b'-') {
        let mut i = start + 1;
        while i < raw.len() && (raw[i].is_ascii_alphanumeric() || raw[i] == b'_' || raw[i] == b'-')
        {
            i += 1;
        }
        *pos = i;
        return Ok((start as u32, i as u32));
    }
    Err(Fail::Ident(*pos))
}

/// Span mirror of parse_select. The selector lands in the resource
/// arena at once (the Select names it by index); each arm's elements
/// move to the arena as a contiguous run, the key staying a span of
/// the section bytes (trimmed of the blank set, the reference's
/// ruby_strip — no key string is built at parse time).
fn parse_select_span(
    raw: &[u8],
    pos: &mut usize,
    selector: SpanElement,
    arena: &mut Vec<SpanElement>,
    staged: &mut Staged,
) -> PResult<SpanElement> {
    let selector_index = arena.len() as u32;
    arena.push(selector);
    let mut variants: Vec<((u32, u32), SpanRange)> = Vec::with_capacity(2);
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
        let open = *pos;
        let close = raw[*pos..]
            .iter()
            .position(|b| *b == b']')
            .map(|i| i + *pos)
            .ok_or(Fail::UnclosedArmKey)?;
        let key_bytes = &raw[open..close];
        let lead = key_bytes
            .iter()
            .position(|b| !is_blank_byte(*b))
            .unwrap_or(key_bytes.len());
        let trail = key_bytes
            .iter()
            .rposition(|b| !is_blank_byte(*b))
            .map_or(lead, |i| i + 1);
        let key = ((open + lead) as u32, (open + trail) as u32);
        *pos = close + 1;
        *pos = skip_placeable_spaces(raw, *pos);
        let range = parse_elements_span(raw, pos, true, arena, staged)?;
        variants.push((key, range));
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
            selector: selector_index,
            variants,
            default,
        }),
        None => Err(Fail::SelectorNoDefault),
    }
}

// ---- materialization (spans -> public Elements) ----

fn materialize_message(text: &str, message: &SpanMessage, arena: &[SpanElement]) -> Message {
    let range = |base: u32, r: (u32, u32)| {
        let start = base as usize + r.0 as usize;
        let end = base as usize + r.1 as usize;
        &text[start..end]
    };
    let pattern = message
        .value
        .as_ref()
        .map(|pattern| materialize_pattern(text, pattern, arena));
    let mut references = Vec::new();
    if let Some(elements) = &pattern {
        collect_references(elements, &mut references);
    }
    Message {
        id: range(0, message.id).to_string(),
        pattern,
        attributes: message
            .attrs
            .iter()
            .map(|(name, pattern)| {
                (
                    range(0, *name).to_string(),
                    materialize_pattern(text, pattern, arena),
                )
            })
            .collect(),
        references,
    }
}

/// Collect message and term ids referenced by a value pattern, recursing
/// through selectors, arms and the default arm. Attributes are excluded,
/// matching the Ruby reference.
fn collect_references(elements: &[Element], refs: &mut Vec<String>) {
    fn add(id: &str, refs: &mut Vec<String>) {
        if !refs.iter().any(|existing| existing == id) {
            refs.push(id.to_string());
        }
    }
    for element in elements {
        match element {
            Element::MessageRef(id)
            | Element::MessageAttr { id, .. }
            | Element::TermRef { id, .. }
            | Element::TermAttr { id, .. } => add(id, refs),
            Element::Select {
                selector,
                variants,
                default: _,
            } => {
                collect_references(std::slice::from_ref(selector), refs);
                for (_, arm) in variants {
                    collect_references(arm, refs);
                }
            }
            _ => {}
        }
    }
}

fn materialize_pattern(
    text: &str,
    pattern: &SpanPattern,
    arena: &[SpanElement],
) -> Vec<Element> {
    pattern
        .elements(arena)
        .iter()
        .map(|element| materialize_element(text, pattern.base, element, arena))
        .collect()
}

fn materialize_element(
    text: &str,
    base: u32,
    element: &SpanElement,
    arena: &[SpanElement],
) -> Element {
    let slice = |r: (u32, u32)| {
        let start = base as usize + r.0 as usize;
        let end = base as usize + r.1 as usize;
        &text[start..end]
    };
    match element {
        SpanElement::Text(a, b) => Element::Text(slice((*a, *b)).to_string()),
        SpanElement::TextDecoded(decoded) => Element::Text(decoded.clone()),
        SpanElement::TextLiteral(decoded) => Element::TextTagged {
            text: decoded.clone(),
            spans: vec![(0, decoded.chars().count(), true)],
        },
        SpanElement::TextMixed(parts) => {
            let mut out = String::new();
            let mut spans: Vec<(usize, usize, bool)> = Vec::new();
            for part in parts {
                match part {
                    SpanRunPart::Span(a, b) => {
                        let piece = slice((*a, *b));
                        let chars = piece.chars().count();
                        let start = out.chars().count();
                        if chars > 0 {
                            spans.push((start, chars, false));
                        }
                        out.push_str(piece);
                    }
                    SpanRunPart::Decoded(decoded) => {
                        let chars = decoded.chars().count();
                        let start = out.chars().count();
                        if chars > 0 {
                            spans.push((start, chars, false));
                        }
                        out.push_str(decoded);
                    }
                    SpanRunPart::Literal(decoded) => {
                        let chars = decoded.chars().count();
                        let start = out.chars().count();
                        if chars > 0 {
                            spans.push((start, chars, true));
                        }
                        out.push_str(decoded);
                    }
                }
            }
            if spans.iter().any(|(_, _, literal)| *literal) {
                Element::TextTagged { text: out, spans }
            } else {
                Element::Text(out)
            }
        }
        SpanElement::Str(text) => Element::Str(text.clone()),
        SpanElement::StrSpan(r, s) => Element::Str(slice((*r, *s)).to_string()),
        SpanElement::Var(r, s) => Element::Var(slice((*r, *s)).to_string()),
        SpanElement::MessageRef(r, s) => Element::MessageRef(slice((*r, *s)).to_string()),
        SpanElement::MessageAttr(a, b, c, d) => Element::MessageAttr {
            id: slice((*a, *b)).to_string(),
            attr: slice((*c, *d)).to_string(),
        },
        SpanElement::TermRef { id, args } => Element::TermRef {
            id: slice(*id).to_string(),
            args: args
                .as_ref()
                .map(|args| materialize_args(text, base, args, arena)),
        },
        SpanElement::TermAttr { id, attr, args } => Element::TermAttr {
            id: slice(*id).to_string(),
            attr: slice(*attr).to_string(),
            args: args
                .as_ref()
                .map(|args| materialize_args(text, base, args, arena)),
        },
        SpanElement::FuncRef { name, args } => Element::FuncRef {
            name: slice(*name).to_string(),
            args: materialize_args(text, base, args, arena),
        },
        SpanElement::Select {
            selector,
            variants,
            default,
        } => Element::Select {
            selector: Box::new(materialize_element(
                text,
                base,
                &arena[*selector as usize],
                arena,
            )),
            variants: variants
                .iter()
                .map(|(key, range)| {
                    (
                        slice(*key).to_string(),
                        arena[range.start as usize..(range.start + range.len) as usize]
                            .iter()
                            .map(|element| materialize_element(text, base, element, arena))
                            .collect(),
                    )
                })
                .collect(),
            default: *default,
        },
    }
}

fn materialize_args(text: &str, base: u32, args: &SpanCallArgs, arena: &[SpanElement]) -> CallArgs {
    CallArgs {
        named: args
            .named
            .iter()
            .map(|(name, end, element)| {
                let start = base as usize + *name as usize;
                let stop = base as usize + *end as usize;
                (
                    text[start..stop].to_string(),
                    materialize_element(text, base, element, arena),
                )
            })
            .collect(),
        positional: args
            .positional
            .iter()
            .map(|element| materialize_element(text, base, element, arena))
            .collect(),
    }
}

/// SelectExpression := expression "->" variants; the default arm is
/// mandatory. Variant keys are matched as raw strings.
fn parse_select(raw: &[u8], pos: &mut usize, selector: Element) -> PResult<Element> {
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

/// The resource parser: ONE pass over the source — every line is
/// scanned once (end, indent, blankness and brace delta in the same
/// loop), blocks and sections live as byte ranges, and each pattern
/// parses at its close into spans over the resource text.
struct Machine<'s> {
    /// The read side: the source, CR-normalized when needed (the
    /// common case borrows the caller's str — no copy).
    src: &'s str,
    /// The write side: the resource text the spans index into — the
    /// source bytes, then each multi-line section's joined bytes,
    /// appended in place as the section closes.
    text: String,
    messages: Vec<SpanMessage>,
    /// The resource's flat element arena (rhoella-rs#163): every
    /// pattern's own elements move here as one contiguous run when the
    /// pattern parses; nested arms and selectors index the same arena.
    arena: Vec<SpanElement>,
    /// The pattern-element staging stack: a pattern's own elements
    /// accumulate here and move to the arena when it closes, so a
    /// nested select's arms never split the parent's run.
    staged: Staged,
    errors: Vec<PendingError>,
    block: Option<OpenBlock>,
    /// A blank line arrived inside an open block. Whether it is
    /// interior is decided by the NEXT non-blank line — the reference
    /// rescans forward per blank, which is quadratic on blank runs.
    pending_blank: bool,
    /// The attribute-section scratch: a closed block's `attrs` vector
    /// returns here for the next block to reuse (rhoella-rs#124).
    attr_scratch: Vec<((u32, u32), Section)>,
}

impl<'s> Machine<'s> {
    /// The single-pass line machine: a message block is its id line
    /// plus the lines that follow it (indented lines, blank lines and —
    /// while the pattern has unbalanced braces — any line at all).
    /// Indented `.attr = value` lines open attribute sections. The
    /// block ends at a comment or an id line; an unindented non-blank
    /// line with balanced braces ends the block and becomes Junk.
    fn run(mut self) -> Resource {
        // The read side is a copy of the reference out of the struct:
        // the slices below borrow `src`, never `self`, so `text` stays
        // mutable while they are alive.
        let src: &str = self.src;
        let bytes = src.as_bytes();
        let limit = bytes.len();
        let mut pos = 0usize;
        while pos < limit {
            let first = bytes[pos];
            // The brace delta is foldable in the same pass as the line
            // scan: it is applied only to lines that join the block,
            // and a line whose delta would corrupt a CLOSED block's
            // successor never reaches one (id lines rescan fresh).
            let in_string = self.block.as_ref().map_or(false, |b| b.in_string);
            let scanned = scan_line(&bytes[pos..], pos, in_string);
            let line_end = scanned.line_end;
            match first {
                b'#' => {
                    // A comment ends the block; the blank run before it
                    // was interior only while the pattern stayed
                    // unbalanced.
                    self.decide_pending(false, pos);
                    self.close_block();
                }
                b' ' | b'\t' | b'\n' if scanned.blank => {
                    if self.block.is_some() {
                        self.pending_blank = true;
                    }
                }
                b' ' | b'\t' => {
                    // An indented non-blank line always continues an
                    // open block: the pending blank run joins it.
                    self.decide_pending(true, pos);
                    if let Some(block) = self.block.as_mut() {
                        let stripped_start = pos + scanned.indent;
                        let stripped_end = stripped_end(bytes, pos, line_end);
                        let head = attr_line(&src[stripped_start..stripped_end]);
                        block.open += scanned.open_delta;
                        block.in_string = scanned.in_string;
                        match head {
                            // `.attr = value` opens (or reopens — last
                            // wins) an attribute section.
                            Some((name, k)) => {
                                let name = (
                                    name.0 + stripped_start as u32,
                                    name.1 + stripped_start as u32,
                                );
                                let head_start = stripped_start + k;
                                let (indent, blank) =
                                    head_metrics(&bytes[head_start..stripped_end]);
                                let section = Section::new(
                                    (head_start as u32, stripped_end as u32),
                                    line_end as u32,
                                    indent as u32,
                                    blank,
                                );
                                match block
                                    .attrs
                                    .iter_mut()
                                    .position(|(existing, _)| *existing == name)
                                {
                                    Some(i) => {
                                        block.attrs[i].1 = section;
                                        block.current = Some(i);
                                    }
                                    None => {
                                        block.attrs.push((name, section));
                                        block.current = Some(block.attrs.len() - 1);
                                    }
                                }
                            }
                            // Any other indented line continues the
                            // current section.
                            None => {
                                block.section().push_line(
                                    line_end as u32,
                                    scanned.indent as u32,
                                    false,
                                    true,
                                );
                            }
                        }
                    } else {
                        // Junk outside any message: consumed, recorded
                        // with the reference's `junk line` wording
                        // (rhoella/rhoella#264).
                        self.errors.push(PendingError::JunkLine {
                            start: pos as u32,
                            end: line_end as u32,
                        });
                    }
                }
                c if c.is_ascii_alphabetic() || c == b'-' => {
                    if let Some((id, k)) = id_line(&src[pos..line_end]) {
                        self.decide_pending(false, pos);
                        self.close_block();
                        let id = (id.0 + pos as u32, id.1 + pos as u32);
                        let head_start = pos + k;
                        let (indent, blank) = head_metrics(&bytes[head_start..line_end]);
                        // A new block starts outside any string: when
                        // the previous block's scan sat inside one, the
                        // fused delta is wrong for the fresh state and
                        // the line is rescanned (rare — an unterminated
                        // string right before an id line).
                        let (open, in_string) = if in_string {
                            let fresh = scan_line(&bytes[pos..], pos, false);
                            (fresh.open_delta, fresh.in_string)
                        } else {
                            (scanned.open_delta, scanned.in_string)
                        };
                        self.block = Some(OpenBlock {
                            id,
                            value: Section::new(
                                (head_start as u32, line_end as u32),
                                line_end as u32,
                                indent as u32,
                                blank,
                            ),
                            attrs: std::mem::take(&mut self.attr_scratch),
                            current: None,
                            open,
                            in_string,
                        });
                    } else {
                        self.decide_pending(false, pos);
                        self.continue_or_close(pos, line_end, &scanned);
                    }
                }
                _ => {
                    self.decide_pending(false, pos);
                    self.continue_or_close(pos, line_end, &scanned);
                }
            }
            pos = scanned.next;
        }
        // End of input: a trailing blank run never joins (the
        // reference's lookahead finds no following line).
        self.close_block();
        Resource {
            text: self.text,
            messages: self.messages,
            arena: self.arena,
            errors: self.errors,
        }
    }

    /// Resolves a pending blank run at the arrival of a non-blank line:
    /// interior when the line is indented or the pattern is still
    /// unbalanced (the blanks join the current section); otherwise the
    /// block closes at its last content line.
    fn decide_pending(&mut self, next_is_indented: bool, line_start: usize) {
        if !self.pending_blank {
            return;
        }
        self.pending_blank = false;
        let interior = next_is_indented || self.block.as_ref().map_or(false, |b| b.unbalanced());
        if interior {
            if let Some(block) = &mut self.block {
                // The blanks land between the section's content lines:
                // their range joins, their bytes contribute empty lines.
                block.section().commit_blanks(line_end_before(line_start));
            }
        } else {
            self.close_block();
        }
    }

    /// A non-blank, unindented line continues an unbalanced block, ends
    /// a balanced one (the line itself is junk outside any message), or
    /// is junk with no block at all.
    fn continue_or_close(&mut self, line_start: usize, line_end: usize, scanned: &Scanned) {
        let joins = self.block.as_ref().map_or(false, |b| b.unbalanced());
        if joins {
            // While the pattern has unbalanced braces, unindented lines
            // continue it too (a placeable stays open).
            let block = self.block.as_mut().expect("unbalanced checked above");
            block.open += scanned.open_delta;
            block.in_string = scanned.in_string;
            block.section().push_line(
                line_end as u32,
                scanned.indent as u32,
                scanned.blank,
                line_end > line_start,
            );
        } else {
            self.close_block();
            // The reference's construction-error text: `junk line` plus
            // the line quoted as the reference's inspect prints it
            // (rhoella/rhoella#264 — the fuzz corpus pins the wording).
            self.errors.push(PendingError::JunkLine {
                start: line_start as u32,
                end: line_end as u32,
            });
        }
    }

    /// Folds a closed block into a message; junk (a value that fails to
    /// parse) drops the entry, a broken ATTRIBUTE drops just that
    /// attribute (upstream handles partial messages), and the
    /// degenerate shapes upstream rejects are kept but recorded.
    fn close_block(&mut self) {
        self.pending_blank = false;
        let Some(block) = self.block.take() else {
            return;
        };
        let OpenBlock {
            id,
            value,
            mut attrs,
            ..
        } = block;
        let value_pattern = match self.parse_section(&value) {
            Some(pattern) => Some(pattern),
            None => {
                self.errors.push(PendingError::BrokenValue { id });
                attrs.clear();
                self.attr_scratch = attrs;
                return;
            }
        };
        let value_pattern = if value.blank_only {
            None
        } else {
            value_pattern
        };
        let mut attr_patterns = Vec::with_capacity(attrs.len());
        for (name, section) in &attrs {
            match self.parse_section(section) {
                Some(pattern) => attr_patterns.push((*name, pattern)),
                None => {
                    self.errors.push(PendingError::BrokenAttr { attr: *name, id });
                }
            }
        }
        if value_pattern.is_none() && attr_patterns.is_empty() {
            self.errors.push(PendingError::NoValue { id });
        } else if attr_patterns
            .iter()
            .any(|(_, pattern)| pattern.is_empty())
        {
            self.errors.push(PendingError::NoAttrValue { id });
        }
        attrs.clear();
        self.attr_scratch = attrs;
        self.messages.push(SpanMessage {
            id,
            value: value_pattern,
            attrs: attr_patterns,
        });
    }

    /// Parses one section into spans over the resource text. A
    /// single-line section spans its own bytes in place; a multi-line
    /// section joins its stripped lines straight into the resource text
    /// (one copy — the joined bytes of a broken section are truncated
    /// away again). The pattern's elements land on the resource arena.
    fn parse_section(&mut self, section: &Section) -> Option<SpanPattern> {
        let prefix = section.prefix() as usize;
        if !section.multi {
            let base = section.head.0 as usize + prefix;
            let range = {
                let raw = &self.src.as_bytes()[base..section.head.1 as usize];
                let mut pos = 0;
                parse_elements_span(raw, &mut pos, false, &mut self.arena, &mut self.staged)
            }
            .ok()?;
            return Some(SpanPattern {
                base: base as u32,
                start: range.start,
                len: range.len,
            });
        }
        let base = self.text.len();
        self.append_joined(section, prefix);
        let parsed = {
            let raw = &self.text.as_bytes()[base..];
            let mut pos = 0;
            parse_elements_span(raw, &mut pos, false, &mut self.arena, &mut self.staged)
        };
        match parsed {
            Ok(range) => Some(SpanPattern {
                base: base as u32,
                start: range.start,
                len: range.len,
            }),
            Err(_) => {
                self.text.truncate(base);
                None
            }
        }
    }

    /// Joins a multi-line section: the common indent stripped per line,
    /// leading blank lines skipped while more remain, the reference's
    /// newline separators. The bytes go straight into the resource
    /// text — no per-section buffer.
    fn append_joined(&mut self, section: &Section, prefix: usize) {
        let src = self.src;
        let bytes = src.as_bytes();
        let end = section.end as usize;
        let mut emitted = false;
        // Line 1: the head (the bytes after `= `, already offset). A
        // multi-line section always has a following line, so the head
        // is never the last. An empty head takes no prefix (the
        // reference's skip_chars on "" is "") — the minimum ignores it.
        let head_start = section.head.0 as usize + prefix;
        let head_end = section.head.1 as usize;
        if head_end >= head_start && !is_blank_bytes(&bytes[head_start..head_end]) {
            emitted = true;
            self.text.push_str(&src[head_start..head_end]);
        }
        let mut start = section.head_line_end as usize + 1;
        loop {
            let mut e = start;
            while e < end && bytes[e] != b'\n' {
                e += 1;
            }
            let is_last = e >= end;
            let line = &bytes[start..e];
            // An interior blank run joins as empty lines: its bytes
            // never enter the join. (A blank line pushed as a
            // continuation — a VT-led oddity — keeps its bytes.)
            let committed_blank =
                is_blank_bytes(line) && (line.is_empty() || line[0] == b' ' || line[0] == b'\t');
            let content: &str = if committed_blank {
                ""
            } else {
                // prefix is the minimum over the section's non-empty
                // lines, so every real line's leading run covers it.
                &src[start + prefix..e]
            };
            let blank = is_blank_bytes(content.as_bytes());
            if !emitted && blank && !is_last {
                // A leading blank line: skipped while more remain.
            } else {
                if emitted {
                    self.text.push('\n');
                }
                self.text.push_str(content);
                emitted = true;
            }
            if is_last {
                break;
            }
            start = e + 1;
        }
    }
}

/// The position of the '\n' that ends the line before `line_start`.
fn line_end_before(line_start: usize) -> u32 {
    (line_start - 1) as u32
}

/// Parses a raw pattern directly (the public pattern-format entry
/// point): failures render the reference message here — the only
/// place a parse failure ever surfaces.
fn parse_pattern_public(raw: &[u8]) -> PResult<Vec<Element>> {
    let mut pos = 0;
    parse_elements(raw, &mut pos, false)
}

/// `id = pattern` / `-term = pattern`: ids are
/// `-?[A-Za-z][A-Za-z0-9_-]*`, one optional space or tab after `=`.
/// Returns the id's byte range (within the line) and the head of the
/// pattern (its offset within the line).
#[inline]
fn id_line(line: &str) -> Option<((u32, u32), usize)> {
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
        return Some(((0, i as u32), k));
    }
    None
}

/// `.attr = value` — matched against the stripped line; only indented
/// lines may open an attribute section. Returns the attribute name's
/// byte range (within the stripped line) and the value head's offset.
#[inline]
fn attr_line(stripped: &str) -> Option<((u32, u32), usize)> {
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
        return Some(((1, i as u32), k));
    }
    None
}

/// Parses a full resource: the owned text (CR normalized when needed)
/// plus span messages. Junk and degenerate entries record pending
/// Parser errors on the resource.
fn parse_resource(source: &str) -> Resource {
    // The read side: the common case borrows the caller's str; only a
    // CR-carrying source normalizes into an owned buffer.
    let normalized;
    let src: &str = if source.contains('\r') {
        normalized = source.replace("\r\n", "\n").replace('\r', "\n");
        &normalized
    } else {
        source
    };
    // Capacity hints: the resource text absorbs the joined multi-line
    // sections appended beside the source (a small headroom for small
    // files avoids the growth realloc); the message vector starts at a
    // line-count estimate (capped so a large file's guess stays
    // bounded). rhoella-rs#124.
    let mut text = String::with_capacity(src.len() + src.len().min(128));
    text.push_str(src);
    Machine {
        src,
        text,
        messages: Vec::with_capacity((src.len() / 36 + 1).min(1024)),
        // The element arena starts at a size estimate of the source's
        // placeables and text runs (one allocation per resource): a
        // 282-byte 8-message file holds 18 elements; ~12 source bytes
        // per element covers the common catalogs without a regrow.
        arena: Vec::with_capacity(8 + src.len() / 12),
        staged: Staged::new(),
        errors: Vec::new(),
        block: None,
        pending_blank: false,
        attr_scratch: Vec::new(),
    }
    .run()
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
        messages.push(materialize_message(&resource.text, message, &resource.arena));
    }
    Ok(messages)
}

impl Bundle {
    pub fn new() -> Self {
        Self::default()
    }

    /// The bundle transform (rhoella#93): fluent-rs's transform option —
    /// a callable applied to the pattern's TEXT elements at format time.
    /// The native lanes do not carry it (a transformed bundle runs the
    /// pure engine), mirroring the host-callable rule for `register`.
    pub fn with_transform(mut self, transform: std::sync::Arc<dyn Fn(&str) -> String>) -> Self {
        self.transform = Some(transform);
        self
    }

    pub fn add_resource(&mut self, source: &str) -> Result<&mut Self, FluentError> {
        // Discriminant check first, borrow dropped before the mutable
        // borrow — a bundle that format() already indexed (the lazy
        // Linear→Indexed fold) must keep accepting resources.
        let indexed = matches!(&*self.store.borrow(), Store::Indexed(_));
        if !indexed {
            let resource = parse_resource(source);
            let has_errors = !resource.errors.is_empty();
            let mut store = self.store.borrow_mut();
            let resource_index = if let Store::Linear(resources) = &mut *store {
                let index = resources.len() as u32;
                resources.push(resource);
                index
            } else {
                unreachable!("not indexed above");
            };
            drop(store);
            if has_errors {
                self.errors
                    .borrow_mut()
                    .push_entry(ErrorEntry::ResourceParsed(resource_index));
            }
            return Ok(self);
        }
        // An indexed bundle gains more resources: parse, then fold them
        // in with the Overriding ruling — the first definition wins, a
        // duplicate id records an error.
        let resource = parse_resource(source);
        if let Store::Indexed(indexed) = &mut *self.store.borrow_mut() {
            let resource_ordinal = indexed.resources.len() as u32;
            if !resource.errors.is_empty() {
                self.errors
                    .borrow_mut()
                    .push_entry(ErrorEntry::ResourceParsed(resource_ordinal));
            }
            let mut materialized = indexed.materialized.borrow_mut();
            for (message_index, message) in resource.messages.iter().enumerate() {
                let id = &resource.text[message.id.0 as usize..message.id.1 as usize];
                let ordinal = indexed.ordinals.len() as u32;
                indexed.ordinals.push((resource_ordinal, message_index as u32));
                materialized.push(None);
                match indexed.index.entry(id.to_string()) {
                    std::collections::hash_map::Entry::Occupied(_) => {
                        self.errors
                            .borrow_mut()
                            .push_entry(ErrorEntry::Rendered(BundleError::overriding(format!(
                                "message {id} is already defined"
                            ))));
                    }
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(ordinal);
                    }
                }
            }
            indexed.resources.push(resource);
        }
        Ok(self)
    }

    /// The id-keyed index, built from the linear store on first use. The
    /// fold indexes every message id (first definition wins; a duplicate
    /// id records an error) and materializes nothing — a format call
    /// materializes the reference closure it touches (rhoella-rs#103).
    #[inline]
    fn indexed(&self) -> std::cell::Ref<'_, Indexed> {
        // The common case — an already-folded store — is one read
        // borrow (rhoella-rs#124): the fold below only runs once.
        let borrowed = self.store.borrow();
        if matches!(&*borrowed, Store::Indexed(_)) {
            return std::cell::Ref::map(borrowed, |store| match store {
                Store::Indexed(indexed) => &**indexed,
                Store::Linear(_) => unreachable!("checked above"),
            });
        }
        drop(borrowed);
        {
            let mut store = self.store.borrow_mut();
            if let Store::Linear(resources) = &mut *store {
                let count: usize = resources.iter().map(|r| r.messages.len()).sum();
                let mut index: IdMap = IdMap::with_capacity_and_hasher(
                    count,
                    std::hash::BuildHasherDefault::default(),
                );
                let mut ordinals: Vec<(u32, u32)> = Vec::with_capacity(count);
                let mut errors = self.errors.borrow_mut();
                for (resource_index, resource) in resources.iter().enumerate() {
                    for (message_index, message) in resource.messages.iter().enumerate() {
                        let id = &resource.text[message.id.0 as usize..message.id.1 as usize];
                        let ordinal = ordinals.len() as u32;
                        ordinals.push((resource_index as u32, message_index as u32));
                        match index.entry(id.to_string()) {
                            std::collections::hash_map::Entry::Occupied(_) => {
                                errors.push_entry(ErrorEntry::Rendered(
                                    BundleError::overriding(format!(
                                        "message {id} is already defined"
                                    )),
                                ));
                            }
                            std::collections::hash_map::Entry::Vacant(slot) => {
                                slot.insert(ordinal);
                            }
                        }
                    }
                }
                let cache: Vec<Option<MatMessage>> =
                    std::iter::repeat_with(|| None).take(ordinals.len()).collect();
                *store = Store::Indexed(Box::new(Indexed {
                    resources: std::mem::take(resources).into_vec(),
                    index,
                    ordinals,
                    materialized: std::cell::RefCell::new(cache),
                }));
            }
        }
        std::cell::Ref::map(self.store.borrow(), |store| match store {
            Store::Indexed(indexed) => &**indexed,
            Store::Linear(_) => unreachable!("indexed above"),
        })
    }

    #[inline]
    pub fn format(
        &self,
        id: &str,
        vars: &HashMap<String, String>,
        attribute: Option<&str>,
    ) -> Result<Option<String>, FluentError> {
        self.format_with_vars(id, VarSource::Map(vars), attribute)
    }

    /// Formats with borrowed string arguments — `args` is a list of
    /// `(name, value)` pairs scanned linearly, so the common all-string
    /// host case allocates nothing for its arguments (rhoella-rs#103;
    /// the fluent-rs FluentArgs shape). The same semantics as
    /// `format(id, &HashMap<String, String>, attribute)`.
    #[inline]
    pub fn format_with_args(
        &self,
        id: &str,
        args: &[(&str, &str)],
        attribute: Option<&str>,
    ) -> Result<Option<String>, FluentError> {
        self.format_with_vars(id, VarSource::Slice(args), attribute)
    }

    #[inline]
    fn format_with_vars(
        &self,
        id: &str,
        vars: VarSource<'_>,
        attribute: Option<&str>,
    ) -> Result<Option<String>, FluentError> {
        // Catalog patterns are short; 32 bytes absorbs most outputs
        // without the growth ladder (8 -> 16 -> 32 -> 64).
        let mut out = String::with_capacity(32);
        match self.format_vars_into(id, vars, attribute, &mut out)? {
            Some(_) => Ok(Some(out)),
            None => Ok(None),
        }
    }

    /// Formats into a caller-provided buffer and returns the number of
    /// bytes appended — the allocation-free core of `format`. `None`
    /// is the null value: a direct format of a no-value message
    /// (upstream NoValue) appends nothing (the conformed ruling; the
    /// `Option` distinction lives in `format`).
    pub fn format_into(
        &self,
        id: &str,
        vars: &HashMap<String, String>,
        attribute: Option<&str>,
        out: &mut String,
    ) -> Result<Option<usize>, FluentError> {
        self.format_vars_into(id, VarSource::Map(vars), attribute, out)
    }

    /// The `format_into` companion of `format_with_args` (rhoella-rs#103).
    pub fn format_into_with_args(
        &self,
        id: &str,
        args: &[(&str, &str)],
        attribute: Option<&str>,
        out: &mut String,
    ) -> Result<Option<usize>, FluentError> {
        self.format_vars_into(id, VarSource::Slice(args), attribute, out)
    }

    #[inline]
    fn format_vars_into(
        &self,
        id: &str,
        vars: VarSource<'_>,
        attribute: Option<&str>,
        out: &mut String,
    ) -> Result<Option<usize>, FluentError> {
        let before = out.len();
        if !self.formatted.replace(true) {
            // The cold path (rhoella-rs#103): the first format on an
            // unindexed bundle scans the spans directly — no id index,
            // no id strings. The second format folds to the index.
            let store = self.store.borrow();
            if let Store::Linear(resources) = &*store {
                let Some((resource, message_index)) = linear_find(resources, id) else {
                    return Err(FluentError::Resolution(format!(
                        "unknown message {id:?}"
                    )));
                };
                return self.format_linear(
                    resources,
                    resource,
                    message_index,
                    id,
                    vars,
                    attribute,
                    out,
                    before,
                );
            }
        }
        let store = self.indexed();
        let ordinal = store
            .index
            .get(id)
            .copied()
            .ok_or_else(|| FluentError::Resolution(format!("unknown message {id:?}")))?;
        let mut cache = store.materialized.borrow();
        if cache[ordinal as usize].is_none() {
            drop(cache);
            store.ensure_materialized(ordinal);
            cache = store.materialized.borrow();
        }
        let messages = MessagesView::Indexed {
            index: &store,
            cache: &cache,
        };
        let message = messages.by_ordinal(ordinal).expect("materialized above");
        self.format_found(id, vars, attribute, out, before, messages, message)
    }

    /// The first format on an unindexed bundle: materialize only the
    /// transitive reference closure of the format target. A leaf
    /// message (the common case, no references) materializes into a
    /// one-slot stack cache — no cache vector allocation
    /// (rhoella-rs#124).
    #[allow(clippy::too_many_arguments)]
    fn format_linear<'a>(
        &self,
        resources: &'a ResourceList,
        resource: u32,
        message_index: u32,
        id: &str,
        vars: VarSource<'_>,
        attribute: Option<&str>,
        out: &mut String,
        before: usize,
    ) -> Result<Option<usize>, FluentError> {
        let resource_ref = resources
            .get(resource as usize)
            .expect("linear resource index");
        let span = &resource_ref.messages[message_index as usize];
        let text = resource_ref.text.as_str();
        let arena = resource_ref.arena.as_slice();
        // The plain-span fast path (rhoella-rs#163) first: a requested
        // pattern that is only text runs and variables has no
        // references by construction, so it formats straight from the
        // spans — no reference walk, no materialized `Element` vector,
        // no per-element strings, no attribute map. Anything else
        // (references, functions, selects, isolation marks, a bundle
        // transform, an unknown attribute, a valueless message) falls
        // to the paths below unchanged.
        if !self.use_isolating && self.transform.is_none() {
            let plain = match attribute {
                None => span.value.as_ref(),
                Some(attr) => span
                    .attrs
                    .iter()
                    .find(|(name, _)| &text[name.0 as usize..name.1 as usize] == attr)
                    .map(|(_, pattern)| pattern),
            };
            if let Some(pattern) = plain {
                if is_plain_span_pattern(pattern.elements(arena)) {
                    let budget = Budget::new();
                    let formatter = Formatter {
                        messages: MessagesView::Linear {
                            resources,
                            cache: &[],
                        },
                        vars,
                        budget: &budget,
                        functions: self.functions.as_deref(),
                        locale: self.locale(),
                        use_isolating: false,
                        transform: None,
                    };
                    formatter.format_plain_spans(pattern, text, arena, out)?;
                    return Ok(Some(out.len() - before));
                }
            }
        }
        let mut referenced = Vec::new();
        if let Some(pattern) = &span.value {
            collect_span_references(text, pattern, arena, &mut referenced);
        }
        for (_, pattern) in &span.attrs {
            collect_span_references(text, pattern, arena, &mut referenced);
        }
        if referenced.is_empty() {
            let pattern = span
                .value
                .as_ref()
                .map(|pattern| materialize_pattern(text, pattern, arena));
            let attributes = span
                .attrs
                .iter()
                .map(|(name, pattern)| {
                    let slice = &text[name.0 as usize..name.1 as usize];
                    (slice.to_string(), materialize_pattern(text, pattern, arena))
                })
                .collect();
            let single = [(resource, message_index, MatMessage { pattern, attributes })];
            let found = &single[0].2;
            let messages = MessagesView::Linear {
                resources,
                cache: &single,
            };
            return self.format_found(id, vars, attribute, out, before, messages, found);
        }
        let mut cache: Vec<(u32, u32, MatMessage)> = Vec::new();
        linear_materialize(resources, resource, message_index, &mut cache);
        let found = cache
            .iter()
            .find(|(r, m, _)| *r == resource && *m == message_index)
            .map(|(_, _, mat)| mat)
            .expect("materialized above");
        let messages = MessagesView::Linear {
            resources,
            cache: &cache,
        };
        self.format_found(id, vars, attribute, out, before, messages, found)
    }

    #[inline]
    fn format_found<'a>(
        &self,
        id: &str,
        vars: VarSource<'_>,
        attribute: Option<&str>,
        out: &mut String,
        before: usize,
        messages: MessagesView<'a>,
        message: &'a MatMessage,
    ) -> Result<Option<usize>, FluentError> {
        let pattern = match attribute {
            None => message.pattern.as_deref(),
            Some(attr) => match message.attributes.get(attr) {
                Some(elements) => Some(elements.as_slice()),
                None => {
                    return Err(FluentError::Resolution(format!(
                        "unknown attribute {attr:?} on {id:?}"
                    )));
                }
            },
        };
        let Some(pattern) = pattern else {
            // The null value ruling: a direct format of a message with
            // no value is the null — fluent.js and fluent-rs
            // semantics. Unknown messages and unknown attributes still
            // raise.
            return Ok(None);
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
        let mut scope = Scope::new(root);
        let budget = Budget::new();
        let formatter = Formatter {
            messages,
            vars,
            budget: &budget,
            functions: self.functions.as_deref(),
            locale: self.locale(),
            use_isolating: self.use_isolating,
            transform: self.transform.as_deref(),
        };
        formatter.format_pattern(pattern, &mut scope, out)?;
        Ok(Some(out.len() - before))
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
    format_with_locale(pattern, vars, messages, "en-US")
}

/// The locale-aware raw-pattern entry point: the host passes its locale
/// for the builtin functions (NUMBER/SPELLOUT/LIST).
pub fn format_with_locale(
    pattern: &str,
    vars: &HashMap<String, String>,
    messages: &HashMap<String, Message>,
    locale: &str,
) -> Result<String, FluentError> {
    format_with_options(pattern, vars, messages, locale, false)
}

/// The raw-pattern entry point with the full option set: the host locale
/// for builtin functions and fluent isolation marks.
pub fn format_with_options(
    pattern: &str,
    vars: &HashMap<String, String>,
    messages: &HashMap<String, Message>,
    locale: &str,
    use_isolating: bool,
) -> Result<String, FluentError> {
    let bytes = pattern.as_bytes();
    let elements =
        parse_pattern_public(bytes).map_err(|fail| FluentError::Parse(fail.render(bytes)))?;
    let budget = Budget::new();
    let formatter = Formatter {
        messages: MessagesView::Owned(messages),
        vars: VarSource::Map(vars),
        budget: &budget,
        functions: Some(default_functions()),
        locale,
        use_isolating,
        transform: None,
    };
    let mut out = String::new();
    let mut scope = Scope::new(None);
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

    #[inline]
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
/// A term scope's parameter frame: `Bound` carries the rendered call
/// arguments; `Empty` is a term scope without bindings — variables
/// resolve to nothing there (externals are not inherited into term
/// resolution).
enum TermFrame<'s> {
    Empty,
    Bound(Locals<'s>),
}

struct Scope<'s> {
    root: Option<(&'s str, Option<&'s str>)>,
    /// The first two pushed frames sit inline (a term reference pushes
    /// one, a nested message reference two): a leaf format and a plain
    /// term format never allocate the stack (rhoella-rs#124). Deeper
    /// chains spill to `spill`.
    inline: [(&'s str, Option<&'s str>); 2],
    inline_len: usize,
    spill: Vec<(&'s str, Option<&'s str>)>,
    /// The active term frame; enclosing terms' frames sit in `outer`
    /// (empty unless terms nest). The formatter reads variable
    /// bindings from here, so a term format needs no nested Formatter
    /// (rhoella-rs#124).
    term: Option<TermFrame<'s>>,
    outer: Vec<TermFrame<'s>>,
}

impl<'s> Scope<'s> {
    #[inline]
    fn new(root: Option<(&'s str, Option<&'s str>)>) -> Self {
        Scope {
            root,
            inline: [("", None); 2],
            inline_len: 0,
            spill: Vec::new(),
            term: None,
            outer: Vec::new(),
        }
    }

    #[inline]
    fn enter_term(&mut self, locals: Option<Locals<'s>>) {
        let frame = match locals {
            Some(locals) => TermFrame::Bound(locals),
            None => TermFrame::Empty,
        };
        if let Some(previous) = self.term.replace(frame) {
            self.outer.push(previous);
        }
    }

    #[inline]
    fn leave_term(&mut self) {
        self.term = self.outer.pop();
    }

    #[inline]
    fn locals(&self) -> Option<&Locals<'s>> {
        match &self.term {
            Some(TermFrame::Bound(locals)) => Some(locals),
            _ => None,
        }
    }

    #[inline]
    fn in_term(&self) -> bool {
        self.term.is_some()
    }

    #[inline]
    fn on_stack(&self, id: &str, attr: Option<&str>) -> bool {
        if self.root == Some((id, attr)) {
            return true;
        }
        let pushed = &self.inline[..self.inline_len];
        if pushed.iter().any(|&(key, slot)| key == id && slot == attr) {
            return true;
        }
        self.spill.iter().any(|&(key, slot)| key == id && slot == attr)
    }

    #[inline]
    fn push(&mut self, frame: (&'s str, Option<&'s str>)) {
        if self.inline_len < self.inline.len() {
            self.inline[self.inline_len] = frame;
            self.inline_len += 1;
        } else {
            self.spill.push(frame);
        }
    }

    #[inline]
    fn pop(&mut self) {
        if self.spill.is_empty() {
            self.inline_len -= 1;
        } else {
            self.spill.pop();
        }
    }
}

/// The CLDR plural category for a numeric selector value (an integer or
/// decimal string); `None` for anything else — a non-numeric selector
/// goes straight to the default arm.
fn selector_plural_category(value: &str, locale: &str) -> Result<Option<String>, FluentError> {
    let body = value.strip_prefix('-').unwrap_or(value);
    let (int, frac) = body
        .split_once('.')
        .map_or((body, None), |(i, f)| (i, Some(f)));
    let numeric = !int.is_empty()
        && int.bytes().all(|b| b.is_ascii_digit())
        && frac.map_or(true, |f| {
            !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit())
        });
    if !numeric {
        return Ok(None);
    }
    plural_rules::category(value, locale, "cardinal").map(Some)
}

/// The outer variable bag of a format call: the owned map (the original
/// entry points) or a borrowed `(name, value)` slice scanned linearly —
/// the fluent-rs FluentArgs discipline for the all-string case that
/// hosts use most (rhoella-rs#103). A borrowed bag never allocates and
/// its short names hash nothing.
#[derive(Clone, Copy)]
enum VarSource<'v> {
    Map(&'v HashMap<String, String>),
    Slice(&'v [(&'v str, &'v str)]),
}

impl<'v> VarSource<'v> {
    #[inline]
    fn get(&self, name: &str) -> Option<&'v str> {
        match self {
            VarSource::Map(map) => map.get(name).map(String::as_str),
            VarSource::Slice(slice) => slice
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| *value),
        }
    }
}

/// A term parameter's rendered value: literals borrow the parsed
/// element's text (no allocation for `{ -term(param: "x") }`), computed
/// values own the rendered string.
enum Bound<'s> {
    Borrowed(&'s str),
    Owned(String),
}

impl<'s> Bound<'s> {
    #[inline]
    fn as_str(&self) -> &str {
        match self {
            Bound::Borrowed(text) => text,
            Bound::Owned(text) => text.as_str(),
        }
    }
}

/// Term parameter bindings in call order: the first binding sits inline
/// in the Formatter (a term call carries zero or one in practice), so
/// binding a term parameter allocates nothing (rhoella-rs#124).
/// Further bindings spill.
struct Locals<'v> {
    inline: Option<(&'v str, Bound<'v>)>,
    spill: Vec<(&'v str, Bound<'v>)>,
}

impl<'v> Locals<'v> {
    #[inline]
    fn new() -> Self {
        Locals {
            inline: None,
            spill: Vec::new(),
        }
    }

    #[inline]
    fn push(&mut self, name: &'v str, value: Bound<'v>) {
        if self.inline.is_none() {
            self.inline = Some((name, value));
        } else {
            self.spill.push((name, value));
        }
    }

    /// The first binding of `name` (call order — the reference's
    /// first-match semantics on duplicate parameter names).
    #[inline]
    fn get(&self, name: &str) -> Option<&str> {
        if let Some((key, value)) = &self.inline {
            if *key == name {
                return Some(value.as_str());
            }
        }
        self.spill
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Whether a span pattern is plain text runs and variables only — the
/// leaf shapes the cold span fast path formats without materializing
/// (rhoella-rs#163).
fn is_plain_span_pattern(elements: &[SpanElement]) -> bool {
    elements.iter().all(|element| {
        matches!(
            element,
            SpanElement::Text(_, _)
                | SpanElement::TextDecoded(_)
                | SpanElement::TextLiteral(_)
                | SpanElement::TextMixed(_)
                | SpanElement::Str(_)
                | SpanElement::StrSpan(_, _)
                | SpanElement::Var(_, _)
        )
    })
}

struct Formatter<'a, 'v, 't> {
    messages: MessagesView<'a>,
    /// The outer variable bag — ignored inside a term scope (the
    /// scope's term frame supplies the bindings).
    vars: VarSource<'v>,
    budget: &'a Budget,
    /// The bundle's function registry (the ONLY source of function
    /// behavior).
    functions: Option<&'a FunctionMap>,
    /// The bundle locale: the CLDR plural category source for the
    /// numeric SELECT arm.
    locale: &'a str,
    /// Wrap placeables in U+2068/U+2069 (fluent-rs isolation).
    use_isolating: bool,
    /// The bundle transform (rhoella#93): applied to TEXT only — never
    /// to string literals, number literals, variables, function results
    /// or variant keys (the tagged runs' literal spans gate it). Borrowed
    /// from the bundle (no Arc clone per format, rhoella-rs#163).
    transform: Option<&'t (dyn Fn(&str) -> String)>,
}

impl<'a, 'v, 't> Formatter<'a, 'v, 't> {
    /// The value for variable `name`, or None when missing (a missing
    /// variable renders as its own literal {$name}). Inside a term the
    /// scope's term frame is the only source: term parameters bind
    /// WITHOUT the outer variables (upstream semantics — externals are
    /// not inherited into term resolution).
    #[inline]
    fn var_lookup<'b>(&'b self, scope: &'b Scope<'_>, name: &str) -> Option<&'b str> {
        if let Some(locals) = scope.locals() {
            return locals.get(name);
        }
        if scope.in_term() {
            return None;
        }
        self.vars.get(name)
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

    #[inline]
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
        let isolate = self.use_isolating && elements.len() > 1;
        for element in elements {
            let isolate_this = isolate
                && !matches!(
                    element,
                    Element::Text(_)
                        | Element::TextTagged { .. }
                        | Element::Str(_)
                        | Element::TermRef { .. }
                );
            let start = out.len();
            match element {
                Element::Text(text) => {
                    if let Some(transform) = self.transform {
                        out.push_str(&transform(text));
                    } else {
                        out.push_str(text);
                    }
                }
                Element::TextTagged { text, spans } => {
                    if let Some(transform) = self.transform {
                        let mut pos = 0;
                        for (start, length, literal) in spans {
                            if *start > pos {
                                out.push_str(&text[pos..*start]);
                            }
                            let slice = &text[*start..*start + *length];
                            if *literal {
                                out.push_str(slice);
                            } else {
                                let transformed = transform(slice);
                                out.push_str(&transformed);
                            }
                            pos = *start + *length;
                        }
                        if pos < text.len() {
                            out.push_str(&text[pos..]);
                        }
                    } else {
                        out.push_str(text);
                    }
                }
                Element::Str(text) => out.push_str(text),
                Element::Var(name) => {
                    self.budget.spend()?;
                    match self.var_lookup(scope, name) {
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
                Element::FuncRef { name, args } => {
                    self.format_function(name, args, scope, out)?;
                }
                Element::Select {
                    selector,
                    variants,
                    default,
                } => self.format_select(selector, variants, *default, scope, out)?,
            }
            if isolate_this {
                out.insert(start, '\u{2068}');
                out.push('\u{2069}');
            }
        }
        Ok(())
    }

    /// Formats a plain span pattern (text runs and variables only, no
    /// isolation marks, no transform) straight into `out` — the cold
    /// path's allocation-free equivalent of `format_pattern` over the
    /// materialized `Element`s (rhoella-rs#163). The caller has checked
    /// `is_plain_span_pattern` and that no term frame can be active
    /// (the pattern is a leaf message/attribute: the root scope has no
    /// locals, so a variable reads the outer bag directly).
    fn format_plain_spans(
        &self,
        pattern: &SpanPattern,
        text: &str,
        arena: &[SpanElement],
        out: &mut String,
    ) -> Result<(), FluentError> {
        let base = pattern.base as usize;
        for element in pattern.elements(arena) {
            match element {
                SpanElement::Text(a, b) => {
                    out.push_str(&text[base + *a as usize..base + *b as usize]);
                }
                SpanElement::TextDecoded(decoded) | SpanElement::TextLiteral(decoded) => {
                    out.push_str(decoded);
                }
                SpanElement::TextMixed(parts) => {
                    for part in parts {
                        match part {
                            SpanRunPart::Span(a, b) => {
                                out.push_str(&text[base + *a as usize..base + *b as usize]);
                            }
                            SpanRunPart::Decoded(decoded) | SpanRunPart::Literal(decoded) => {
                                out.push_str(decoded);
                            }
                        }
                    }
                }
                SpanElement::Str(value) => out.push_str(value),
                SpanElement::StrSpan(a, b) => {
                    out.push_str(&text[base + *a as usize..base + *b as usize]);
                }
                SpanElement::Var(r, s) => {
                    self.budget.spend()?;
                    let name = &text[base + *r as usize..base + *s as usize];
                    match self.vars.get(name) {
                        Some(value) => out.push_str(value),
                        None => {
                            out.push_str("{$");
                            out.push_str(name);
                            out.push('}');
                        }
                    }
                }
                _ => {}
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
        let Some(pattern) = self.messages.pattern(id) else {
            Self::push_missing(out, id, None);
            return Ok(());
        };
        if scope.on_stack(id, None) {
            Self::push_missing(out, id, None);
            return Ok(());
        }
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
        let Some(elements) = self.messages.attribute(id, attr) else {
            Self::push_missing(out, id, Some(attr));
            return Ok(());
        };
        if scope.on_stack(id, Some(attr)) {
            Self::push_missing(out, id, Some(attr));
            return Ok(());
        }
        scope.push((id, Some(attr)));
        let resolved = self.format_pattern(elements, scope, out);
        scope.pop();
        resolved
    }

    /// Term parameters bind WITHOUT the outer variables: upstream
    /// semantics — externals are not inherited into term resolution,
    /// only the call arguments are visible inside. Positional
    /// arguments parse but are ignored.
    #[inline]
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
        let Some(pattern) = self.messages.pattern(id) else {
            Self::push_missing(out, id, None);
            return Ok(());
        };
        // A term whose pattern is one plain text run (the common
        // glossary term) formats directly: a single element cannot
        // reference anything (no cycle — so the on-stack guard below is
        // moot for it), never isolates, and with no transform and no
        // call arguments no frame is needed (rhoella-rs#124,
        // rhoella-rs#163).
        if args.is_none() && self.transform.is_none() {
            if let [Element::Text(text)] = pattern {
                out.push_str(text);
                return Ok(());
            }
        }
        if scope.on_stack(id, None) {
            Self::push_missing(out, id, None);
            return Ok(());
        }
        // The call arguments render in the caller's scope and bind in
        // a term frame on the scope (rhoella-rs#124: no nested
        // Formatter, and literal arguments bind by slice).
        let locals = match args {
            Some(_) => Some(self.render_named_args(args, scope)?),
            None => None,
        };
        scope.push((id, None));
        scope.enter_term(locals);
        let resolved = self.format_pattern(pattern, scope, out);
        scope.leave_term();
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
        let Some(elements) = self.messages.attribute(id, attr) else {
            Self::push_missing(out, id, Some(attr));
            return Ok(());
        };
        if scope.on_stack(id, Some(attr)) {
            Self::push_missing(out, id, Some(attr));
            return Ok(());
        }
        let locals = match args {
            Some(_) => Some(self.render_named_args(args, scope)?),
            None => None,
        };
        scope.push((id, Some(attr)));
        scope.enter_term(locals);
        let resolved = self.format_pattern(elements, scope, out);
        scope.leave_term();
        scope.pop();
        resolved
    }

    /// Named call arguments render eagerly into the term scope's
    /// parameter bindings (names borrow from the parsed arguments).
    fn render_named_args<'s>(
        &self,
        args: Option<&'s CallArgs>,
        scope: &mut Scope<'s>,
    ) -> Result<Locals<'s>, FluentError>
    where
        'a: 's,
        'v: 's,
    {
        let mut local = Locals::new();
        if let Some(args) = args {
            for (name, element) in &args.named {
                // A string literal (never transformed) and a plain text
                // run (when the bundle carries no transform) render as
                // themselves: bind the parsed slice, not a new String
                // (rhoella-rs#124).
                let value = match element {
                    Element::Str(text) => Bound::Borrowed(text.as_str()),
                    Element::Text(text) if self.transform.is_none() => {
                        Bound::Borrowed(text.as_str())
                    }
                    other => {
                        let mut rendered = String::new();
                        self.render_arg(other, scope, &mut rendered)?;
                        Bound::Owned(rendered)
                    }
                };
                local.push(name.as_str(), value);
            }
        }
        Ok(local)
    }

    /// A function call resolves through the bundle's registry: an
    /// unregistered name renders the unknown-function fallback
    /// `{FN()}` (name only, per upstream); a registered callable
    /// receives the rendered positional arguments and named options,
    /// and a FunctionError renders the argument-error fallback `FN()`
    /// (no braces, per upstream's arity fixture).
    fn format_function<'s>(
        &self,
        name: &str,
        args: &'s CallArgs,
        scope: &mut Scope<'s>,
        out: &mut String,
    ) -> Result<(), FluentError>
    where
        'a: 's,
        'v: 's,
    {
        let functions = match self.functions {
            Some(functions) => functions,
            None => default_functions(),
        };
        let Some(callable) = functions.get(name) else {
            out.push('{');
            out.push_str(name);
            out.push_str("()}");
            return Ok(());
        };
        let mut positional = Vec::with_capacity(args.positional.len());
        for element in &args.positional {
            let mut rendered = String::new();
            self.render_arg(element, scope, &mut rendered)?;
            positional.push(rendered);
        }
        let mut named = HashMap::new();
        for (key, element) in &args.named {
            let mut rendered = String::new();
            self.render_arg(element, scope, &mut rendered)?;
            named.insert(key.clone(), rendered);
        }
        match callable(&positional, &named) {
            Ok(rendered) => out.push_str(&rendered),
            Err(FluentError::Function(_)) => out.push_str(&format!("{name}()")),
            Err(error) => return Err(error),
        }
        Ok(())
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
        // Select matching mirrors the reference: exact string equality
        // first; then a numeric selector value falls back to the CLDR
        // plural category for the bundle locale ([one]/[other]-style
        // keys); the default arm is mandatory and matches last.
        let mut arm = variants.iter().find(|(key, _)| *key == value);
        if arm.is_none() {
            if let Some(category) = selector_plural_category(&value, self.locale)? {
                arm = variants.iter().find(|(key, _)| *key == category);
            }
        }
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
                match self.var_lookup(scope, name) {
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
            Element::MessageRef(id) => {
                self.budget.spend()?;
                let Some(pattern) = self.messages.pattern(id) else {
                    Self::push_missing(out, id, None);
                    return Ok(());
                };
                // A cyclic reference (a message used as a select
                // selector that reaches the message being formatted)
                // falls back to its source form, as `format_ref` does —
                // never recurses without bound (fuzz find, 2027-01-01).
                if scope.on_stack(id, None) {
                    Self::push_missing(out, id, None);
                    return Ok(());
                }
                scope.push((id, None));
                let resolved = self.format_pattern(pattern, scope, out);
                scope.pop();
                resolved
            }
            other => self.format_pattern(std::slice::from_ref(other), scope, out),
        }
    }
}

// ---------------------------------------------------------------------------
// The CLDR engine API (Kaleidl-style module functions): the audited
// surface every consumer of the twitter_cldr replacement calls. The
// data lives in the optional rhoella-cldr data (or any directory the
// host supplies); without it these raise the named CldrError — loud,
// never silently wrong.
// ---------------------------------------------------------------------------

mod case_map;
mod catalog;
mod cldr;
mod collation;

pub use collation::{Collation, CollationOptions, CollationStrength};
#[cfg(not(target_arch = "wasm32"))]
mod baked;
#[cfg(not(target_arch = "wasm32"))]
mod annotation_map;
#[cfg(not(target_arch = "wasm32"))]
mod json_tree;
mod break_dfa;
mod fluent_functions;
mod nfd;
mod nfd_table;
mod norm;
mod norm_table;
mod plural_rules;
mod rbnf;
mod segmentation;
mod transforms;
mod unicode_set;
mod unit_conversion;
mod sha256;

pub mod cst;
pub mod extract;
pub mod fmt;
pub mod lsp;
pub mod mcp;
pub mod mf2;
pub mod migrate;
mod punctuation;
pub mod validate;
pub mod xliff;

pub use mf2::{
    mf2_format, mf2_format_parts, mf2_format_parts_with_functions, mf2_format_with,
    mf2_format_with_functions, Mf2BidiIsolation, Mf2Formatted, Mf2HostContext, Mf2HostFunction,
    Mf2HostFunctions, Mf2HostOperand, Mf2HostOperandRef, Mf2HostOption, Mf2HostValue, Mf2Issue,
    Mf2Parts, Mf2Value,
};

pub mod punctuation_data {
    //! The construct-typed punctuation profiles (the reference's
    //! `Rhoella::Punctuation`).
    pub use crate::punctuation::{
        canonical_json, locales, metadata, profile, profile_digest, resolve, variants, verify,
        ARA_ARAB_JSON, DEU_LATN_JSON, ENG_LATN_JSON, EST_LATN_JSON, FRA_LATN_JSON, JPN_JPAN_JSON,
        MANIFEST_JSON, RUS_CYRL_JSON, SPA_LATN_JSON, ZHO_HANS_JSON, ZHO_HANT_HK_JSON,
        ZHO_HANT_TW_JSON,
    };
}

pub mod cldr_data {
    //! The sealed-package loader (the reference's `Rhoella::Cldr`).
    pub use crate::cldr::{
        bcp47_keyword, bcp47_keywords, calendar_data, calendar_preference, calendar_symbols,
        calendar_symbols_in,
        canonical_locale, character_fallback, character_fallbacks, character_label,
        character_label_pattern, character_labels, code_mappings, code_pattern, collation_compare,
        collation_compare_cps, collation_compare_with, collation_parent, collation_search,
        collation_sort_key, collation_sort_key_cps, collation_sort_key_with,
        compact_decimal_formats, compact_decimal_pattern, context_transform, context_transforms,
        coordinate_unit_name, coordinate_unit_pattern, currency_fraction, currency_name,
        currency_pattern, currency_spacing, currency_symbol, date_field_name,
        date_interval_pattern, date_interval_patterns, date_pattern, date_skeleton, day_period,
        day_period_rules, default_numbering_system, delimiters, display_name, duration_pattern,
        emoji_annotation, emoji_annotations, emoji_derived_annotation, emoji_derived_annotations,
        exemplar_characters, grammatical_data, grammatical_derivations, grammatical_features,
        interval_format_fallback, language_group, language_groups, language_match_distance,
        language_matching, list, list_patterns,
        load_cldr_data, load_cldr_data_text, locale_display_pattern, locale_keywords, locale_layout,
        locales, maximize_locale, measurement_data, metazone_name, minimize_locale,
        number_format, number_patterns, number_symbols, number_symbols_for, numbering_system,
        numbering_systems, ordinal, ordinal_decimal, other_numbering_systems, parent_locale,
        person_list_gender, person_name_order, person_name_pattern, person_names, plural_range,
        plural_rules, primary_zone, rbnf, rbnf_rulesets, relative_date, relative_time_pattern, release,
        rg_scope, script_metadata,
        segmentations, sentence_suppressions, set_artifact_text, set_data_dir, spellout,
        spellout_decimal, subdivision_alias, subdivision_container, subdivision_containment,
        subdivision_contains, subdivision_name, subdivision_names, territory_containers,
        territory_containment, territory_contains, territory_info, time_data, time_zone_exemplar_city,
        time_zone_formats, time_zone_metazone, time_zone_name, typographic_name,
        typographic_names, unit_compound_pattern, unit_gender, unit_grammatical_pattern,
        unit_name, unit_pattern, unit_preference, unit_preferences, unit_sequence, verify,
        week_data, windows_zone, windows_zone_name, windows_zones, zone_alias, TIME_ZONE_KINDS,
        TIME_ZONE_WIDTHS, UNIT_PREFERENCE_CATEGORIES,
    };
}

/// The punctuation profile for a locale (rhoella#90): the construct-typed
/// l10n config — marks, terminator placement, nesting by content,
/// boundary-class spacing. `variant` selects one of the locale's
/// traditions; the default is the profile's own default variant. Raises
/// PunctuationError for a locale or variant the profiles lack, naming
/// what is available. Config only: the renderer realizes the text.
pub fn punctuation(
    locale: &str,
    variant: Option<&str>,
    overrides: Option<&serde_json::Value>,
) -> Result<serde_json::Value, FluentError> {
    punctuation_data::profile(locale, variant, overrides)
}

/// RBNF-backed number spelling: spellout(42, "ja", "spellout-cardinal")
/// → "四十二". Raises CldrError for locales or rulesets the package
/// lacks and for rule syntax beyond the evaluator's documented subset
/// — never silently wrong.
pub fn spellout(number: i128, locale: &str, ruleset: &str) -> Result<String, FluentError> {
    cldr::spellout(number, locale, ruleset)
}

/// The decimal spellout surface (rhoella/rhoella#170, the fraction
/// subset): the number as canonical decimal text ("3.5", "-0.25").
pub fn spellout_decimal(number: &str, locale: &str, ruleset: &str) -> Result<String, FluentError> {
    cldr::spellout_decimal(number, locale, ruleset)
}

/// The decimal ordinal surface: the number as canonical decimal text.
pub fn ordinal_decimal(number: &str, locale: &str, ruleset: &str) -> Result<String, FluentError> {
    cldr::ordinal_decimal(number, locale, ruleset)
}

/// The ordinal surface: ordinal(1, "en-US", "spellout-ordinal") →
/// "first".
pub fn ordinal(number: i128, locale: &str, ruleset: &str) -> Result<String, FluentError> {
    cldr::ordinal(number, locale, ruleset)
}

/// The display name for a code (language, script or territory) in a
/// locale (rhoella#39): display_name("de", "fr", "language") →
/// Some("allemand"). None for a code or locale the package lacks.
pub fn display_name(code: &str, locale: &str, kind: &str) -> Result<Option<String>, FluentError> {
    cldr::display_name(code, locale, kind)
}

/// The gregorian calendar symbol tables for a locale: months, days,
/// dayPeriods, quarters, eras — wide/abbreviated contexts under their
/// CLDR keys.
pub fn calendar_symbols(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::calendar_symbols(locale)
}

/// The symbol tables for a CLDR calendar in a locale (rhoella/rhoella#169):
/// gregorian plus the sixteen non-gregorian calendars. None for a locale
/// the package lacks; an unknown calendar name is a loud CldrError.
pub fn calendar_symbols_in(
    locale: &str,
    calendar: &str,
) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::calendar_symbols_in(locale, calendar)
}

/// The localized name for a time zone (rhoella/rhoella#184): the zone's
/// own table name when the locale carries one (CLDR 49: Etc/UTC), else
/// the name of the zone's current metazone. None for a zone or locale
/// the package lacks; loud for an unknown width or kind.
pub fn time_zone_name(
    zone: &str,
    locale: &str,
    width: &str,
    kind: &str,
) -> Result<Option<String>, FluentError> {
    cldr::time_zone_name(zone, locale, width, kind)
}

/// The locale's exemplar city for a time zone (rhoella/rhoella#184).
pub fn time_zone_exemplar_city(zone: &str, locale: &str) -> Result<Option<String>, FluentError> {
    cldr::time_zone_exemplar_city(zone, locale)
}

/// The localized name of a CLDR metazone (rhoella/rhoella#184).
pub fn metazone_name(
    metazone: &str,
    locale: &str,
    width: &str,
    kind: &str,
) -> Result<Option<String>, FluentError> {
    cldr::metazone_name(metazone, locale, width, kind)
}

/// The locale's time zone format templates (rhoella/rhoella#184).
pub fn time_zone_formats(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::time_zone_formats(locale)
}

/// The current metazone of a time zone (rhoella/rhoella#184): the
/// derived zone → metazone map.
pub fn time_zone_metazone(zone: &str) -> Result<Option<String>, FluentError> {
    cldr::time_zone_metazone(zone)
}

/// The per-locale CLDR delimiters (rhoella-cldr >= 0.2.7, rhoella#93):
/// quotation_start/end and alternate_quotation_start/end — the
/// punctuation profiles' quotes basis. None for locales the package
/// lacks.
pub fn delimiters(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::delimiters(locale)
}

/// The number-symbol record for a locale (rhoella#25): decimal/group/
/// plus/minus/percent signs, minimumGroupingDigits and the decimal
/// pattern — the per-locale symbol set number formatting needs (the
/// plurimath surface). `None` for locales the package lacks; CldrError
/// when no package is installed.
pub fn number_symbols(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::number_symbols(locale)
}

/// The number config for a locale (rhoella#35): the symbol record plus
/// "patterns" (the decimal pattern) and "grouping" (primary / secondary
/// sizes read off it) with minimumGroupingDigits as an integer — the
/// l10n config the number renderer (plurimath) consumes. `None` for
/// locales the package lacks; CldrError when no package is installed.
pub fn number_format(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::number_format(locale)
}

/// The remaining number config for a locale (rhoella/rhoella#436): the
/// scientific format pattern, the rational (fraction) patterns and the
/// misc patterns (approximately / atLeast / atMost / range). `None` for
/// locales the package lacks.
pub fn number_patterns(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::number_patterns(locale)
}

/// The locale display pattern for a locale (rhoella/rhoella#437):
/// locale_pattern, locale_separator and locale_key_type_pattern. `None`
/// for locales the package lacks.
pub fn locale_display_pattern(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::locale_display_pattern(locale)
}

/// The subdivision display-name record for a locale (rhoella/rhoella#435):
/// names (code → display name), locale and inherited_from. `None` for a
/// locale the package carries none for.
pub fn subdivision_names(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::subdivision_names(locale)
}

/// One subdivision display name (rhoella/rhoella#435). `None` for an
/// unknown code or locale.
pub fn subdivision_name(code: &str, locale: &str) -> Result<Option<String>, FluentError> {
    cldr::subdivision_name(code, locale)
}

/// The CLDR plural category for a number in a locale (delegates to
/// the package-fed evaluator behind the plural selectors).
/// `plural_type` selects the CLDR table: "cardinal" (default) or
/// "ordinal".
pub fn plural_category(
    number: &str,
    locale: &str,
    plural_type: &str,
) -> Result<String, FluentError> {
    plural_rules::category(number, locale, plural_type)
}

/// The CLDR plural category for a range (rhoella/rhoella#187): the
/// TR35 plural-ranges table maps a <start, end> plural-category pair
/// to the category of the range; each of start/end is a number (the
/// category derives through the plural rules) or a category name; a
/// missing pair falls to the TR35 default (the end category).
pub fn plural_range(start: &str, end: &str, locale: &str) -> Result<String, FluentError> {
    cldr::plural_range(start, end, locale)
}

/// The week vocabulary for a locale (rhoella/rhoella#190): the resolved
/// weekData record — region, first_day, min_days, weekend_start,
/// weekend_end and week_of_preference. None for a locale the package
/// lacks.
pub fn week_data(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::week_data(locale)
}

/// The measurement vocabulary for a locale (rhoella/rhoella#212): the
/// territory-resolved record — region, measurement_system,
/// temperature_system, paper_size. None for a locale the package lacks.
pub fn measurement_data(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::measurement_data(locale)
}

/// The locale layout facts (rhoella/rhoella#259): character_order and
/// line_order. None for a locale the package lacks.
pub fn locale_layout(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::locale_layout(locale)
}

/// The context transforms for a locale (rhoella/rhoella#256): the
/// usage → context → transform map. None for a locale the package lacks.
pub fn context_transforms(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::context_transforms(locale)
}

/// One context transform (rhoella/rhoella#256); None when unlisted.
pub fn context_transform(
    locale: &str,
    usage: &str,
    context: &str,
) -> Result<Option<String>, FluentError> {
    cldr::context_transform(locale, usage, context)
}

/// The character labels for a locale (rhoella/rhoella#257): the
/// {"labels", "patterns"} record. None for a locale the package lacks.
pub fn character_labels(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::character_labels(locale)
}

/// One character label (rhoella/rhoella#257); None for an unknown key.
pub fn character_label(locale: &str, key: &str) -> Result<Option<String>, FluentError> {
    cldr::character_label(locale, key)
}

/// One character-label pattern (rhoella/rhoella#257); None unknown.
pub fn character_label_pattern(locale: &str, key: &str) -> Result<Option<String>, FluentError> {
    cldr::character_label_pattern(locale, key)
}

/// The typographic names for a locale (rhoella/rhoella#258): the
/// axis_names / style_names / feature_names record. None unknown.
pub fn typographic_names(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::typographic_names(locale)
}

/// One typographic name (rhoella/rhoella#258): an axis, style or
/// feature code. None unknown.
pub fn typographic_name(locale: &str, code: &str) -> Result<Option<String>, FluentError> {
    cldr::typographic_name(locale, code)
}

/// The exemplar character sets for a locale (rhoella/rhoella#255): the
/// characters record. None for a locale the package lacks.
pub fn exemplar_characters(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::exemplar_characters(locale)
}

/// The compact decimal patterns for a locale (rhoella/rhoella#254): the
/// short/long magnitude maps. None for a locale the package lacks.
pub fn compact_decimal_formats(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::compact_decimal_formats(locale)
}

/// One compact decimal pattern (rhoella/rhoella#254); None unknown.
pub fn compact_decimal_pattern(
    locale: &str,
    magnitude: &str,
    count: &str,
    style: &str,
) -> Result<Option<String>, FluentError> {
    cldr::compact_decimal_pattern(locale, magnitude, count, style)
}

/// The currency spacing rules for a locale (rhoella/rhoella#260). None
/// for a locale the package lacks.
pub fn currency_spacing(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::currency_spacing(locale)
}

/// The per-numbering-system symbol record for a locale
/// (rhoella/rhoella#262); None for an unknown system or locale.
pub fn number_symbols_for(
    locale: &str,
    numbering_system: &str,
) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::number_symbols_for(locale, numbering_system)
}

/// The CLDR regional-grouping scope table (rhoella/rhoella#261): the
/// ordered rgPath declarations of the supplemental rgScope.xml.
pub fn rg_scope() -> Result<serde_json::Value, FluentError> {
    cldr::rg_scope()
}

/// The canonicalized locale id (rhoella/rhoella#215): TR35 Annex C — the
/// syntax canonicalization, the BCP47 legacy-rule replacement, the
/// ordered Alias Rules loop and the Territory Exception.
pub fn canonical_locale(locale: &str) -> Result<String, FluentError> {
    cldr::canonical_locale(locale)
}

/// The numbering-system registry record for a code (rhoella/rhoella#218):
/// {"type": "numeric", "digits": …} or {"type": "algorithmic", "rules": …}.
/// None for an unknown code.
pub fn numbering_system(code: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::numbering_system(code)
}

/// The whole numbering-system registry (rhoella/rhoella#218): the 97 CLDR
/// numbering systems keyed by code.
pub fn numbering_systems() -> Result<serde_json::Value, FluentError> {
    cldr::numbering_systems()
}

/// The locale's default numbering system (rhoella/rhoella#218): the
/// defaultNumberingSystem id. None for a locale the package lacks.
pub fn default_numbering_system(locale: &str) -> Result<Option<String>, FluentError> {
    cldr::default_numbering_system(locale)
}

/// The locale's alternative numbering systems (rhoella/rhoella#218): the
/// native/traditional/finance map. None for a locale the package lacks.
pub fn other_numbering_systems(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::other_numbering_systems(locale)
}

/// The territory containment record for a code (rhoella/rhoella#221): the
/// container record — contains, the grouping/deprecated status child
/// lists and is_grouping on the six grouping containers. None for an
/// unknown code.
pub fn territory_containment(code: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::territory_containment(code)
}

/// The codes a territory container contains (rhoella/rhoella#221): the
/// record's contains list. None for an unknown code.
pub fn territory_contains(code: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::territory_contains(code)
}

/// The containers a territory code is contained in (rhoella/rhoella#221):
/// the inverse of the containment map, sorted; empty for a code no
/// container carries.
pub fn territory_containers(code: &str) -> Result<Vec<String>, FluentError> {
    cldr::territory_containers(code)
}

/// The Windows time zone mapping for a Windows zone id (rhoella/rhoella#224):
/// the IANA time zone ids for the territory — the territory's entry when
/// present, else the 001 default. None for an unknown Windows zone name.
pub fn windows_zone(
    windows_id: &str,
    territory: &str,
) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::windows_zone(windows_id, territory)
}

/// The whole Windows time zone mapping registry (rhoella/rhoella#224):
/// Windows zone name -> {territory -> [IANA ids]} over the 142 zones.
pub fn windows_zones() -> Result<serde_json::Value, FluentError> {
    cldr::windows_zones()
}

/// The Windows zone name of an IANA time zone id (rhoella/rhoella#224): the
/// reverse of the mapping. None for an unknown IANA id.
pub fn windows_zone_name(iana_id: &str) -> Result<Option<String>, FluentError> {
    cldr::windows_zone_name(iana_id)
}

/// The subdivision containment record for a code (rhoella/rhoella#227): the
/// container code's contained subdivision codes. None for an unknown code.
pub fn subdivision_contains(code: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::subdivision_contains(code)
}

/// The container of a subdivision code (rhoella/rhoella#227): the unique
/// reverse lookup. None for an unknown subdivision code.
pub fn subdivision_container(code: &str) -> Result<Option<String>, FluentError> {
    cldr::subdivision_container(code)
}

/// The whole subdivision containment registry (rhoella/rhoella#227):
/// container code -> [subdivision codes] over the 413 containers.
pub fn subdivision_containment() -> Result<serde_json::Value, FluentError> {
    cldr::subdivision_containment()
}

/// The character fallback record for a code point (rhoella/rhoella#230):
/// the ordered substitute strings for a U+XXXX code point. None for an
/// unknown code point.
pub fn character_fallback(code: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::character_fallback(code)
}

/// The whole character fallback registry (rhoella/rhoella#230): the 169
/// code points -> ordered substitute strings.
pub fn character_fallbacks() -> Result<serde_json::Value, FluentError> {
    cldr::character_fallbacks()
}

/// The language-matching data record (rhoella/rhoella#233): the whole baked
/// language-matching resource — paradigm_locales, match_variables,
/// match_variable_regions and the 381 language_match rules.
pub fn language_matching() -> Result<serde_json::Value, FluentError> {
    cldr::language_matching()
}

/// The language-matching distance (rhoella/rhoella#233): TR35's matching
/// distance (MD) between a desired and a supported locale over the written
/// language-matching table. An integer.
pub fn language_match_distance(desired: &str, supported: &str) -> Result<i64, FluentError> {
    cldr::language_match_distance(desired, supported)
}

/// The grammatical-features data record (rhoella/rhoella#236): the whole
/// baked grammatical-features resource — the 61 nominal-target locale
/// records, the three derivation records (und, de, fr) and the 55-locale
/// person-list gender policy.
pub fn grammatical_data() -> Result<serde_json::Value, FluentError> {
    cldr::grammatical_data()
}

/// The nominal grammatical-feature record for a locale
/// (rhoella/rhoella#236): the grammatical features the language's
/// nominals inflect, through the locale ladder. None for a locale the
/// package lacks.
pub fn grammatical_features(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::grammatical_features(locale)
}

/// The grammatical derivation rules for a locale (rhoella/rhoella#236):
/// the derive_compound / derive_component rules — the locale's own record
/// where CLDR carries one (de, fr), else the root und record.
pub fn grammatical_derivations(locale: &str) -> Result<serde_json::Value, FluentError> {
    cldr::grammatical_derivations(locale)
}

/// The person-list gender policy for a locale (rhoella/rhoella#236):
/// neutral / mixedNeutral / maleTaints, through the locale ladder.
pub fn person_list_gender(locale: &str) -> Result<Option<String>, FluentError> {
    cldr::person_list_gender(locale)
}

/// The emoji annotation record for one emoji (rhoella/rhoella#239): the
/// {"default": [keywords...], "tts": [name]} record for the emoji — the
/// locale's own annotation map first, then its parent subtag maps
/// (en-AU -> en); None when no candidate carries the key.
pub fn emoji_annotation(
    emoji: &str,
    locale: &str,
) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::emoji_annotation(emoji, locale)
}

/// The emoji annotation map for a locale (rhoella/rhoella#239): through
/// the subtag ladder; None for a locale the package lacks.
pub fn emoji_annotations(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::emoji_annotations(locale)
}

/// The whole BCP 47 extension keyword registry (rhoella/rhoella#242).
pub fn bcp47_keywords() -> Result<serde_json::Value, FluentError> {
    cldr::bcp47_keywords()
}

/// The BCP 47 keyword record for a key (rhoella/rhoella#242): None for
/// an unknown key.
pub fn bcp47_keyword(key: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::bcp47_keyword(key)
}

/// The subdivision alias record for a code (rhoella/rhoella#242).
pub fn subdivision_alias(code: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::subdivision_alias(code)
}

/// The time zone alias record for a zone id (rhoella/rhoella#242).
pub fn zone_alias(zone_id: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::zone_alias(zone_id)
}

/// The person-names record for a locale (rhoella/rhoella#245).
pub fn person_names(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::person_names(locale)
}

/// The locale's default name order (rhoella/rhoella#245): "givenFirst"
/// or "surnameFirst".
pub fn person_name_order(locale: &str) -> Result<Option<String>, FluentError> {
    cldr::person_name_order(locale)
}

/// One person-name pattern from the locale's graph (rhoella/rhoella#245).
pub fn person_name_pattern(
    locale: &str,
    order: Option<&str>,
    length: Option<&str>,
    usage: Option<&str>,
    formality: Option<&str>,
) -> Result<Option<String>, FluentError> {
    cldr::person_name_pattern(locale, order, length, usage, formality)
}

/// The Unicode locale extension (-u-) keywords of a locale id
/// (rhoella/rhoella#248).
pub fn locale_keywords(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::locale_keywords(locale)
}

/// The segmentation metadata for a locale (rhoella/rhoella#249).
pub fn segmentations(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::segmentations(locale)
}

/// The SentenceBreak suppression list for a locale (rhoella/rhoella#249).
pub fn sentence_suppressions(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::sentence_suppressions(locale)
}

/// The UAX #29 extended grapheme-cluster boundaries of text
/// (rhoella/rhoella#442), as Unicode code point offsets into the text (an
/// astral character counts as one), always including 0 and the text
/// length — `[0]` for the empty text. `locale` selects a baked CLDR
/// locale rule override through the subtag ladder (the ja word and line
/// rules, the zh / zh-Hant line rules, …); None evaluates the root
/// ruleset, as does a locale with no override.
pub fn grapheme_boundaries(
    text: &str,
    locale: Option<&str>,
) -> Result<Vec<usize>, FluentError> {
    cldr::segmentation_boundaries("grapheme", text, locale)
}

/// The UAX #29 word boundaries of text (rhoella/rhoella#442), as Unicode
/// code point offsets.
pub fn word_boundaries(text: &str, locale: Option<&str>) -> Result<Vec<usize>, FluentError> {
    cldr::segmentation_boundaries("word", text, locale)
}

/// The UAX #29 sentence boundaries of text (rhoella/rhoella#442), as
/// Unicode code point offsets. The CLDR abbreviation suppressions
/// (sentence_suppressions) are a separate vocabulary the caller applies.
pub fn sentence_boundaries(
    text: &str,
    locale: Option<&str>,
) -> Result<Vec<usize>, FluentError> {
    cldr::segmentation_boundaries("sentence", text, locale)
}

/// The UAX #14 line-break opportunities of text (rhoella/rhoella#442), as
/// Unicode code point offsets (no 0 — LB2 never breaks at the start of
/// text — and always ending with the text length; `[]` for the empty
/// text). Mandatory breaks (after BK, CR, LF and NL) are included among
/// the opportunities.
pub fn line_break_opportunities(
    text: &str,
    locale: Option<&str>,
) -> Result<Vec<usize>, FluentError> {
    cldr::segmentation_boundaries("line", text, locale)
}

/// The segments of text cut at its boundaries (rhoella/rhoella#442): the
/// substrings between consecutive offsets of the kind's boundary list.
/// `kind` is `grapheme`, `word`, `sentence` or `line` (with the
/// reference's aliases); an unknown kind is a loud CldrError.
pub fn segment(
    text: &str,
    kind: &str,
    locale: Option<&str>,
) -> Result<Vec<String>, FluentError> {
    cldr::segmentation_segments(kind, text, locale)
}

/// The CLDR transform catalogue (rhoella/rhoella#445): one object per
/// baked CLDR transform (380), sorted by id, carrying its metadata
/// (`id`, `aliases`, `backward_aliases`, `source`, `target`,
/// `direction`, `visibility`, `variant`, `draft`) and the `supported`
/// flag (its rule text compiles in every declared direction and every
/// transform it invokes is supported).
pub fn transforms() -> Result<serde_json::Value, FluentError> {
    cldr::transforms()
}

/// Resolve a transform id through the baked alias index
/// (rhoella/rhoella#445) — CLDR ids, BCP 47-style aliases, backward
/// aliases, script short names, case-insensitively, the predefined
/// operations — to `{ "transform", "direction", "supported" }`, or None
/// for an unknown id.
pub fn transform_lookup(id: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::transform_lookup(id)
}

/// Apply a CLDR transform (or a predefined operation) to text
/// (rhoella/rhoella#445): the sealed rule text over the sealed Unicode
/// property tables. An unknown id is an UnknownTransformError; a known
/// transform outside the engine's scope an UnsupportedTransformError.
pub fn transliterate(text: &str, id: &str) -> Result<String, FluentError> {
    cldr::transliterate(text, id)
}

/// Convert a value between two CLDR unit ids (rhoella/rhoella#445);
/// returns the decimal string.
pub fn convert_unit(value: &str, from: &str, to: &str) -> Result<String, FluentError> {
    cldr::convert_unit(value, from, to)
}

/// Decompose a value into a chain of target units (rhoella/rhoella#445):
/// each element of `to` is a unit id (an element carrying `-and-`
/// splits into its chain). Returns `[{ "unit", "value" }]`: every part
/// but the last is the truncated integer count, the last carries the
/// remaining exact value.
pub fn convert_unit_to_parts(
    value: &str,
    from: &str,
    to: &[&str],
) -> Result<serde_json::Value, FluentError> {
    cldr::convert_unit_to_parts(value, from, to)
}

/// Convert a value to the locale's preferred unit for the input unit's
/// quantity and the usage (rhoella/rhoella#445, TR35 unit preferences):
/// `{ "unit": selected unit id, "parts": [{ "unit", "value" }] }`.
/// With no preference record for the locale or quantity the base unit
/// of the input measure is returned.
pub fn convert_unit_to_preferred(
    value: &str,
    from: &str,
    locale: &str,
    usage: Option<&str>,
) -> Result<serde_json::Value, FluentError> {
    cldr::convert_unit_to_preferred(value, from, locale, usage)
}

/// The quantity (CLDR unit category) of a unit id (rhoella/rhoella#445)
/// — "length" for "kilometer", "speed" for "mile-per-hour" — or None
/// for an unknown unit or a unit with no quantity.
pub fn unit_quantity(unit: &str) -> Result<Option<String>, FluentError> {
    cldr::unit_quantity(unit)
}

/// The unit's grammatical gender (rhoella/rhoella#250).
pub fn unit_gender(unit: &str, locale: &str, form: &str) -> Result<Option<String>, FluentError> {
    cldr::unit_gender(unit, locale, form)
}

/// The case-qualified unit pattern (rhoella/rhoella#250).
pub fn unit_grammatical_pattern(
    unit: &str,
    count: &str,
    locale: &str,
    form: &str,
    grammatical_case: &str,
) -> Result<Option<String>, FluentError> {
    cldr::unit_grammatical_pattern(unit, count, locale, form, grammatical_case)
}

/// The derived emoji annotation record for one emoji (rhoella/rhoella#251).
pub fn emoji_derived_annotation(
    emoji: &str,
    locale: &str,
) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::emoji_derived_annotation(emoji, locale)
}

/// The derived emoji annotation map for a locale (rhoella/rhoella#251).
pub fn emoji_derived_annotations(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::emoji_derived_annotations(locale)
}

/// The currency fraction metadata for a code (rhoella/rhoella#193):
/// the resolved record — digits, rounding, cash_digits, cash_rounding.
/// A code the table does not list falls to the default record.
pub fn currency_fraction(code: &str) -> Result<serde_json::Value, FluentError> {
    cldr::currency_fraction(code)
}

/// The calendar preference list for a locale (rhoella/rhoella#196): the
/// territory's ordered list of commonly used CLDR calendars. None for a
/// locale the package lacks.
pub fn calendar_preference(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::calendar_preference(locale)
}

/// The hour-cycle preference record for a locale (rhoella/rhoella#196):
/// {"preferred": …, "allowed": […]}. None for a locale the package lacks.
pub fn time_data(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::time_data(locale)
}

/// The day-period rule tables for a locale (rhoella/rhoella#199): the
/// {"format": …, "selection": …} record. None for a locale the package
/// lacks.
pub fn day_period_rules(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::day_period_rules(locale)
}

/// The day period for a time of day (rhoella/rhoella#199): a "HH:MM"
/// 24-hour time mapped through the locale's rule table — the fixed `at`
/// points first, then the covering interval; a locale without a rule
/// table takes the TR35 am/pm fallback.
pub fn day_period(time: &str, locale: &str, rule_type: &str) -> Result<String, FluentError> {
    cldr::day_period(time, locale, rule_type)
}

/// The territory unit preference record for a locale (rhoella/rhoella#202):
/// category -> usage -> ranked unit list. None for a locale the package
/// lacks.
pub fn unit_preferences(locale: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::unit_preferences(locale)
}

/// The ranked unit list for a category and usage (rhoella/rhoella#202);
/// TR35 usage truncation toward "default". An unknown category is loud.
pub fn unit_preference(
    category: &str,
    locale: &str,
    usage: &str,
) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::unit_preference(category, locale, usage)
}

/// The CLDR parent of a locale (rhoella/rhoella#206): the explicit
/// parentLocale override, else the nonlikelyScript rule, else the default
/// truncation. Always a string (the chain reaches und).
pub fn parent_locale(locale: &str) -> Result<String, FluentError> {
    cldr::parent_locale(locale)
}

/// The collation-component parent override of a locale
/// (rhoella/rhoella#206), or None.
pub fn collation_parent(locale: &str) -> Result<Option<String>, FluentError> {
    cldr::collation_parent(locale)
}

/// The CLDR likely subtags for a locale (rhoella/rhoella#209): TR35's Add
/// Likely Subtags. None when no lookup entry matches.
pub fn maximize_locale(locale: &str) -> Result<Option<String>, FluentError> {
    cldr::maximize_locale(locale)
}

/// The CLDR likely subtags minimized (rhoella/rhoella#209): TR35's Remove
/// Likely Subtags (favor "region" default, "script" variant).
pub fn minimize_locale(locale: &str, favor: &str) -> Result<Option<String>, FluentError> {
    cldr::minimize_locale(locale, favor)
}

/// Join already-localized items with the locale's baked listPattern
/// (the host localizes; rhoella only joins).
pub fn list(items: &[&str], locale: &str, conj: &str, style: &str) -> Result<String, FluentError> {
    cldr::list(items, locale, conj, style)
}

/// Locale-aware Unicode 18.0.0 case mapping (rhoella/rhoella#495,
/// rhoella/rhoella#496): `kind` is `upper`, `lower`, `title` or `fold`
/// (an unknown kind is a `FluentError::Argument`); the locale's language
/// subtag selects the Turkic (`tr`, `az`) and Lithuanian (`lt`)
/// SpecialCasing entries. Reads the sealed `casing.json` and
/// `unicode-properties.json` artifacts.
pub fn case_map(text: &str, locale: &str, kind: &str) -> Result<String, FluentError> {
    case_map::case_map(text, locale, kind)
}

/// Compare an FTL translation catalog with its source (rhoella/rhoella#495,
/// #497): returns the report `{source, target, findings: [{code, entry,
/// attribute, detail, side}], summary: {findings}}` in the deterministic
/// order of the reference (`docs/catalog-qa.md`). A missing package with
/// a `target_locale` raises the named CldrError (the plural-category
/// check reads the sealed plural rules).
pub fn qa_catalog(
    source: &str,
    target: &str,
    source_locale: &str,
    target_locale: &str,
) -> Result<serde_json::Value, FluentError> {
    catalog::qa_catalog(source, target, source_locale, target_locale)
}

/// The deterministic change list between two FTL catalog versions
/// (rhoella/rhoella#495, #497): `{old, new, changes: [{code, entry,
/// attribute, detail}], summary: {changes}}`.
pub fn diff_catalog(old: &str, new: &str) -> Result<serde_json::Value, FluentError> {
    catalog::diff_catalog(old, new)
}

/// Pseudo-localize a text string (rhoella/rhoella#495, #497): the fixed
/// accent map of the 52 ASCII letters; everything else is unchanged.
pub fn pseudo_localize(text: &str) -> String {
    catalog::pseudo_localize(text)
}

/// The CLDR script metadata record for a script code (`Latn`)
/// (rhoella/rhoella#495, #498). None for an unknown code.
pub fn script_metadata(script: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::script_metadata(script)
}

/// The CLDR territory info record for a territory code (`DE`)
/// (rhoella/rhoella#495, #498). None for an unknown code.
pub fn territory_info(territory: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::territory_info(territory)
}

/// The primary IANA time zone of a territory (rhoella/rhoella#495, #498).
/// None for a territory CLDR does not name.
pub fn primary_zone(territory: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::primary_zone(territory)
}

/// The CLDR calendar data record for a calendar id (`gregorian`)
/// (rhoella/rhoella#495, #498). None for an unknown calendar.
pub fn calendar_data(calendar: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::calendar_data(calendar)
}

/// The CLDR code mappings record for a territory or currency code
/// (rhoella/rhoella#495, #498). None for an unknown code.
pub fn code_mappings(code: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::code_mappings(code)
}

/// The member codes of a CLDR language group (rhoella/rhoella#495, #498),
/// or None for an unknown group.
pub fn language_group(group: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::language_group(group)
}

/// The CLDR language groups a language code belongs to
/// (rhoella/rhoella#495, #498), or None for a code no group lists.
pub fn language_groups(language: &str) -> Result<Option<serde_json::Value>, FluentError> {
    cldr::language_groups(language)
}

/// Point the loader at an explicit rhoella-cldr data directory and
/// verify the seal eagerly.
pub fn load_cldr_data(path: impl AsRef<std::path::Path>) -> Result<(), FluentError> {
    cldr::load_cldr_data(path)
}
