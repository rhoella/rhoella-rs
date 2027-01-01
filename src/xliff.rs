//! XLIFF 2.2 round-trip (Core + the Plural, Gender, and Select module
//! `pgs:1.0`) — the Rust port of the Ruby reference
//! (`rhoella/rhoella#464`, `reference/ruby/rhoella/xliff.rb`; the
//! contract is `docs/xliff.md` in rhoella/rhoella).
//!
//! [`export`] writes an XLIFF 2.2 document — namespace
//! `urn:oasis:names:tc:xliff:document:2.2` (`<xliff version="2.2"
//! srcLang=… >`, `<file id=…>`, one `<unit>` per message value, per
//! message attribute (`id="msg.attr"`) and per term; `<segment><source>`
//! carries the message text; doc comments become `<notes><note
//! appliesTo="source">`; placeables / MessageFormat 2 placeholders and
//! markup are inline `<ph id="N" disp="…"/>` codes carrying the
//! expression source in `disp`). A select whose selector is a plain
//! variable is mapped to the Plural, Gender, and Select module
//! (`urn:oasis:names:tc:xliff:pgs:1.0`): the unit carries
//! `pgs:switch="<kind>:<var>"`, each arm a `<segment pgs:case="<key>">`,
//! nested/multi-selector selects expanded to the tuple form; anything
//! the module cannot express exactly stays an opaque `<ph>` with a
//! recorded `:note` loss (`select-not-pgs` / `pgs-expansion-cap` /
//! `select-tuple-mismatch` / `select-repeated-variable`).
//!
//! [`import`] reads the document back into message source: `pgs:switch`
//! / `pgs:case` rebuild the select, `<ph disp>` rebuilds the placeable,
//! `<notes>` become `#` doc comments; with `translation: "target"` a
//! segment's `<target>` is preferred when present.
//!
//! The exporter records the expression syntax in `rh:format="ftl|mf2"`
//! (`urn:rhoella:xliff:1.0`) on each `<unit>`; importing a document as
//! the other format is refused (`Unsupported`). Unknown or unsupported
//! XLIFF constructs (`<pc>` / `<mrk>` / `<cp>` / `<ec>` / `<sc>`,
//! `<ignorable>`, DTDs, non-XLIFF-2.x roots) are refused loudly. The
//! writer, the strict XML reader and the mapping tables mirror the Ruby
//! reference byte for byte.

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::mf2::{self, Mf2Attribute, Mf2Body, Mf2Declaration, Mf2Element, Mf2Key, Mf2Markup,
    Mf2MarkupKind, Mf2Message, Mf2OptionValue, Mf2Placeholder};
use crate::{Element, FluentError, Message};

pub const CORE_NS: &str = "urn:oasis:names:tc:xliff:document:2.2";
pub const PGS_NS: &str = "urn:oasis:names:tc:xliff:pgs:1.0";
pub const RHOELLA_NS: &str = "urn:rhoella:xliff:1.0";
pub const XLIFF_VERSION: &str = "2.2";
const SUPPORTED_VERSIONS: [&str; 3] = ["2.0", "2.1", "2.2"];
const PLURAL_KEYWORDS: [&str; 6] = ["zero", "one", "two", "few", "many", "other"];
const GENDER_KEYWORDS: [&str; 4] = ["feminine", "masculine", "neuter", "other"];
const PGS_KINDS: [&str; 4] = ["plural", "ordinal", "gender", "select"];
/// Cap on the segments one unit may expand to (the pgs tuple form is a
/// cartesian product of the arms; beyond the cap the select stays an
/// opaque inline code).
pub const MAX_SEGMENTS: usize = 64;

/// One conversion note. `Loss` is a semantic difference, `Fuzzy` an
/// approximation, `Note` informational.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Loss,
    Fuzzy,
    Note,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Loss => "loss",
            Severity::Fuzzy => "fuzzy",
            Severity::Note => "note",
        }
    }
}

/// One conversion note record (the reference `Rhoella::Xliff::Loss`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loss {
    pub severity: Severity,
    pub category: String,
    pub message: String,
}

impl Loss {
    fn note(category: &str, message: impl Into<String>) -> Self {
        Loss {
            severity: Severity::Note,
            category: category.to_string(),
            message: message.into(),
        }
    }

    fn loss(category: &str, message: impl Into<String>) -> Self {
        Loss {
            severity: Severity::Loss,
            category: category.to_string(),
            message: message.into(),
        }
    }
}

/// The conversion result (the reference `Rhoella::Xliff::Result`):
/// `text` is the XLIFF XML for an export and the message source for an
/// import; `format` is `"xliff"` for an export and `"ftl"` / `"mf2"`
/// for an import; `id` is the file id of an export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XliffResult {
    pub text: String,
    pub format: String,
    pub id: Option<String>,
    pub losses: Vec<Loss>,
}

/// The XLIFF error categories (the reference classes): malformed XML or
/// XLIFF structure (`Parse`), unparseable source (`Syntax`), a
/// well-formed construct outside the supported subset (`Unsupported`)
/// and bad options (`Argument`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XliffError {
    Parse(String),
    Syntax(String),
    Unsupported(String),
    Argument(String),
}

impl XliffError {
    /// The error's own message (without a class prefix — the Ruby
    /// exceptions' `message`).
    pub fn message(&self) -> &str {
        match self {
            XliffError::Parse(m)
            | XliffError::Syntax(m)
            | XliffError::Unsupported(m)
            | XliffError::Argument(m) => m,
        }
    }
}

impl fmt::Display for XliffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for XliffError {}

type XResult<T> = Result<T, XliffError>;

fn perr(message: impl Into<String>) -> XliffError {
    XliffError::Parse(message.into())
}

fn synerr(message: impl Into<String>) -> XliffError {
    XliffError::Syntax(message.into())
}

fn unerr(message: impl Into<String>) -> XliffError {
    XliffError::Unsupported(message.into())
}

fn argerr(message: impl Into<String>) -> XliffError {
    XliffError::Argument(message.into())
}

/// Options for [`export_with`]. The defaults mirror the reference:
/// `format` `"ftl"`, `source_language` `"en"`, no target / original,
/// no selector-kind hints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOptions {
    pub format: String,
    pub id: Option<String>,
    pub source_language: String,
    pub target_language: Option<String>,
    pub original: Option<String>,
    /// Optional `{ variable => plural | ordinal | gender | select }`
    /// hints overriding the pgs selector-kind classification.
    pub kinds: Vec<(String, String)>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions {
            format: "ftl".to_string(),
            id: None,
            source_language: "en".to_string(),
            target_language: None,
            original: None,
            kinds: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Ftl,
    Mf2,
}

impl Format {
    fn as_str(self) -> &'static str {
        match self {
            Format::Ftl => "ftl",
            Format::Mf2 => "mf2",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Translation {
    Target,
    Source,
}

fn normalize_format(format: &str) -> XResult<Format> {
    match format.to_ascii_lowercase().as_str() {
        "ftl" => Ok(Format::Ftl),
        "mf2" => Ok(Format::Mf2),
        _ => Err(argerr(format!(
            "format must be ftl or mf2 (got {format:?})"
        ))),
    }
}

fn normalize_translation(translation: &str) -> XResult<Translation> {
    match translation {
        "target" => Ok(Translation::Target),
        "source" => Ok(Translation::Source),
        _ => Err(argerr(format!(
            "translation must be target or source (got {translation:?})"
        ))),
    }
}

fn normalize_kinds(kinds: &[(String, String)]) -> XResult<HashMap<String, String>> {
    let mut out = HashMap::new();
    for (key, value) in kinds {
        if !PGS_KINDS.contains(&value.as_str()) {
            return Err(argerr(format!(
                "kind for {key:?} must be one of {} (got {value:?})",
                PGS_KINDS.join(", ")
            )));
        }
        out.insert(key.clone(), value.clone());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Character-class predicates (the reference regexes, ASCII classes).
// ---------------------------------------------------------------------------

fn is_num_char(c: char) -> bool {
    c.is_ascii_digit()
}

/// `-?[0-9]+(?:\.[0-9]+)?`
fn number_key(value: &str) -> bool {
    let b = value.as_bytes();
    let mut i = 0usize;
    if i < b.len() && b[i] == b'-' {
        i += 1;
    }
    let start = i;
    while i < b.len() && is_num_char(b[i] as char) {
        i += 1;
    }
    if i == start {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let frac = i;
        while i < b.len() && is_num_char(b[i] as char) {
            i += 1;
        }
        if i == frac {
            return false;
        }
    }
    i == b.len()
}

fn tail_chars(val: &str, first: fn(char) -> bool, rest: fn(char) -> bool) -> bool {
    let mut chars = val.chars();
    let Some(c0) = chars.next() else {
        return false;
    };
    if !first(c0) {
        return false;
    }
    chars.all(rest)
}

/// `-?[A-Za-z][A-Za-z0-9_-]*(?:\.[A-Za-z][A-Za-z0-9_-]*)?`
fn unit_id_valid(value: &str) -> bool {
    let s = value.strip_prefix('-').unwrap_or(value);
    let (base, attr) = match s.split_once('.') {
        Some((b, a)) => (b, Some(a)),
        None => (s, None),
    };
    let ident = |t: &str| tail_chars(t, |c| c.is_ascii_alphabetic(), |c| {
        c.is_ascii_alphanumeric() || c == '_' || c == '-'
    });
    if !ident(base) || base.contains('.') {
        return false;
    }
    match attr {
        Some(a) => ident(a) && !a.contains('.'),
        None => true,
    }
}

/// `[A-Za-z0-9][A-Za-z0-9_.-]*`
fn pgs_value(value: &str) -> bool {
    tail_chars(value, |c| c.is_ascii_alphanumeric(), |c| {
        c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-'
    })
}

/// `[A-Za-z][A-Za-z0-9_-]*`
fn ftl_var(value: &str) -> bool {
    tail_chars(value, |c| c.is_ascii_alphabetic(), |c| {
        c.is_ascii_alphanumeric() || c == '_' || c == '-'
    })
}

/// `(?:-?[0-9]+(?:\.[0-9]+)?|[A-Za-z][A-Za-z0-9_-]*)`
fn ftl_variant_key(value: &str) -> bool {
    number_key(value) || ftl_var(value)
}

/// `(?:-?[0-9]+(?:\.[0-9]+)?|[A-Za-z_][A-Za-z0-9_-]*)`
fn mf2_key(value: &str) -> bool {
    number_key(value)
        || tail_chars(value, |c| c.is_ascii_alphabetic() || c == '_', |c| {
            c.is_ascii_alphanumeric() || c == '_' || c == '-'
        })
}

/// `[A-Za-z_][A-Za-z0-9_]*`
fn mf2_var(value: &str) -> bool {
    tail_chars(value, |c| c.is_ascii_alphabetic() || c == '_', |c| {
        c.is_ascii_alphanumeric() || c == '_'
    })
}

/// The reference's `arr.inspect` for the option strings in messages
/// (`nil` for a missing value).
fn inspect_opt(value: &Option<String>) -> String {
    match value {
        Some(s) => format!("{s:?}"),
        None => "nil".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Shared helpers: part streaks and the pgs selector-kind classification.
// ---------------------------------------------------------------------------

/// One part of a segment source: text or a `<ph>` code (the expression
/// source in its `disp`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Text(String),
    Ph(String),
}

/// Append a text or `Ph` part, merging adjacent text runs.
fn append_streak(parts: &mut Vec<Part>, part: Part) {
    match part {
        Part::Ph(disp) => parts.push(Part::Ph(disp)),
        Part::Text(text) => {
            if text.is_empty() {
                return;
            }
            if let Some(Part::Text(last)) = parts.last_mut() {
                last.push_str(&text);
            } else {
                parts.push(Part::Text(text));
            }
        }
    }
}

/// The pgs selector-kind classification: a hint wins; otherwise the
/// keys decide — all keys in the CLDR plural keyword set (plus numeric
/// keys) → `plural`; all keys in the pgs gender keyword set → `gender`;
/// anything else (or numeric keys alone) → `select`.
fn classify_kind(keys: &[String], hint: Option<&String>) -> String {
    if let Some(h) = hint {
        return h.clone();
    }
    let non_numeric: Vec<&String> = keys.iter().filter(|k| !number_key(k)).collect();
    if !non_numeric.is_empty() && non_numeric.iter().all(|k| PLURAL_KEYWORDS.contains(&k.as_str())) {
        "plural".to_string()
    } else if !non_numeric.is_empty()
        && non_numeric.iter().all(|k| GENDER_KEYWORDS.contains(&k.as_str()))
    {
        "gender".to_string()
    } else {
        "select".to_string()
    }
}

// ---------------------------------------------------------------------------
// The XLIFF 2.2 writer.
// ---------------------------------------------------------------------------

/// An export unit before serialization: id, the doc comment note,
/// switch (None or [(kind, var), …]), segments ([(case values or None,
/// parts), …]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExportUnit {
    id: String,
    note: Option<String>,
    switch: Option<Vec<(String, String)>>,
    segments: Vec<(Option<Vec<String>>, Vec<Part>)>,
}

mod writer {
    use super::*;

    pub fn document(
        units: &[ExportUnit],
        file_id: &str,
        source_language: &str,
        target_language: Option<&str>,
        original: Option<&str>,
        source_format: &str,
    ) -> XResult<String> {
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
            "<xliff xmlns=\"{CORE_NS}\" xmlns:pgs=\"{PGS_NS}\" xmlns:rh=\"{RHOELLA_NS}\" version=\"{XLIFF_VERSION}\" srcLang=\"{}\"",
            attr_escape(source_language)?
        ));
        if let Some(target) = target_language {
            out.push_str(&format!(" trgLang=\"{}\"", attr_escape(target)?));
        }
        out.push_str(">\n");
        out.push_str(&format!("  <file id=\"{}\"", attr_escape(file_id)?));
        if let Some(original) = original {
            out.push_str(&format!(" original=\"{}\"", attr_escape(original)?));
        }
        out.push_str(">\n");
        for unit in units {
            out.push_str(&unit_xml(unit, source_format)?);
        }
        out.push_str("  </file>\n</xliff>\n");
        Ok(out)
    }

    fn unit_xml(unit: &ExportUnit, source_format: &str) -> XResult<String> {
        let mut out = format!(
            "    <unit id=\"{}\" rh:format=\"{source_format}\"",
            attr_escape(&unit.id)?
        );
        if let Some(switch) = &unit.switch {
            let spec = switch
                .iter()
                .map(|(kind, var)| format!("{kind}:{var}"))
                .collect::<Vec<_>>()
                .join(" ");
            out.push_str(&format!(" pgs:switch=\"{}\"", attr_escape(&spec)?));
        }
        out.push_str(">\n");
        if let Some(note) = &unit.note {
            out.push_str("      <notes>\n");
            out.push_str(&format!(
                "        <note appliesTo=\"source\">{}</note>\n",
                text_escape(note)?
            ));
            out.push_str("      </notes>\n");
        }
        let mut code = 0usize;
        let mut codes: HashMap<String, usize> = HashMap::new();
        for (index, (case_values, parts)) in unit.segments.iter().enumerate() {
            out.push_str(&format!(
                "      <segment id=\"{}\"",
                attr_escape(&format!("{}-{}", unit.id, index + 1))?
            ));
            if let Some(cases) = case_values {
                out.push_str(&format!(
                    " pgs:case=\"{}\"",
                    attr_escape(&cases.join(" "))?
                ));
            }
            out.push_str(">\n        <source>");
            for part in parts {
                match part {
                    Part::Ph(disp) => {
                        let id = match codes.get(disp) {
                            Some(id) => *id,
                            None => {
                                code += 1;
                                codes.insert(disp.clone(), code);
                                code
                            }
                        };
                        out.push_str(&format!("<ph id=\"{id}\" disp=\"{}\"/>", attr_escape(disp)?));
                    }
                    Part::Text(text) => out.push_str(&text_escape(text)?),
                }
            }
            out.push_str("</source>\n      </segment>\n");
        }
        out.push_str("    </unit>\n");
        Ok(out)
    }

    /// Characters XML 1.0 cannot carry at all (C0 controls other than
    /// tab/LF/CR) are refused loudly rather than emitted corrupt.
    fn check_chars(s: &str) -> XResult<()> {
        for c in s.chars() {
            let u = c as u32;
            if u <= 0x08 || u == 0x0B || u == 0x0C || (0x0E..=0x1F).contains(&u) {
                return Err(unerr(format!(
                    "text contains a control character XML 1.0 cannot represent: {s:?}"
                )));
            }
        }
        Ok(())
    }

    pub fn text_escape(s: &str) -> XResult<String> {
        check_chars(s)?;
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '\r' => out.push_str("&#13;"),
                _ => out.push(c),
            }
        }
        Ok(out)
    }

    /// Attribute values: quote, markup, and encode whitespace as
    /// character references so XML attribute-value normalization cannot
    /// collapse it.
    pub fn attr_escape(s: &str) -> XResult<String> {
        check_chars(s)?;
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\n' => out.push_str("&#10;"),
                '\r' => out.push_str("&#13;"),
                '\t' => out.push_str("&#9;"),
                _ => out.push(c),
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// A minimal strict XML reader: elements with namespace resolution,
// attributes, text, CDATA, comments, PIs; entities and character
// references; no DTDs.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct XmlEl {
    ns: Option<String>,
    name: String,
    attrs: Vec<(Option<String>, String, String)>,
    children: Vec<XmlChild>,
}

#[derive(Debug, Clone)]
enum XmlChild {
    El(XmlEl),
    Text(String),
}

impl XmlEl {
    /// The element children in the XLIFF core namespace.
    fn core_children(&self) -> Vec<&XmlEl> {
        self.children
            .iter()
            .filter_map(|c| match c {
                XmlChild::El(el) if el.ns.as_deref() == Some(CORE_NS) => Some(el),
                _ => None,
            })
            .collect()
    }

    /// The attribute value for namespace `ns` (None = unprefixed) and
    /// local name `name`.
    fn attr(&self, ns: Option<&str>, name: &str) -> Option<String> {
        self.attrs
            .iter()
            .find(|(ans, an, _)| ans.as_deref() == ns && an == name)
            .map(|(_, _, value)| value.clone())
    }
}

struct XmlParser {
    src: Vec<char>,
    pos: usize,
}

fn name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == ':'
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.' | '-')
}

fn xml_name_valid(s: &str) -> bool {
    tail_chars(s, name_start, name_char)
}

/// Attribute-value normalization: literal whitespace becomes space,
/// then entities decode (character references survive as their
/// characters).
fn attr_ws_normalize(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push(' ');
        } else if c == '\n' || c == '\t' {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

fn normalize_newlines(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

fn decode_attr(value: &str) -> XResult<String> {
    decode_entities(&attr_ws_normalize(value))
}

/// Try to decode one entity at `rest[0] == '&'`; returns the decoded
/// text and the number of characters consumed, or None when the shape
/// does not match (the `&` stays literal).
fn match_entity(rest: &[char]) -> XResult<Option<(String, usize)>> {
    let bang = |k: usize| rest[k] == ';';
    let mut j = 1usize;
    if j >= rest.len() {
        return Ok(None);
    }
    if rest[j] == '#' {
        j += 1;
        if j < rest.len() && (rest[j] == 'x' || rest[j] == 'X') {
            let start = j + 1;
            let mut k = start;
            while k < rest.len() && rest[k].is_ascii_hexdigit() {
                k += 1;
            }
            if k > start && k < rest.len() && bang(k) {
                let whole: String = rest[..=k].iter().collect();
                let hex: String = rest[start..k].iter().collect();
                let cp = u32::from_str_radix(&hex, 16).unwrap_or(0);
                if cp == 0 || cp > 0x10FFFF || (0xD800..=0xDFFF).contains(&cp) {
                    return Err(perr(format!("invalid character reference {whole}")));
                }
                return Ok(Some((char::from_u32(cp).unwrap().to_string(), k + 1)));
            }
            return Ok(None);
        }
        let start = j;
        let mut k = start;
        while k < rest.len() && rest[k].is_ascii_digit() {
            k += 1;
        }
        if k > start && k < rest.len() && bang(k) {
            let whole: String = rest[..=k].iter().collect();
            let dec: String = rest[start..k].iter().collect();
            let cp = dec.parse::<u32>().ok().filter(|&n| {
                n != 0 && n <= 0x10FFFF && !(0xD800..=0xDFFF).contains(&n)
            });
            return match cp {
                Some(cp) => Ok(Some((char::from_u32(cp).unwrap().to_string(), k + 1))),
                None => Err(perr(format!("invalid character reference {whole}"))),
            };
        }
        return Ok(None);
    }
    if rest[j].is_ascii_alphabetic() {
        let start = j;
        let mut k = start;
        while k < rest.len() && rest[k].is_ascii_alphanumeric() {
            k += 1;
        }
        if k < rest.len() && bang(k) {
            let name: String = rest[start..k].iter().collect();
            let decoded = match name.as_str() {
                "amp" => "&",
                "lt" => "<",
                "gt" => ">",
                "quot" => "\"",
                "apos" => "'",
                _ => return Err(perr(format!("unknown XML entity &{name};"))),
            };
            return Ok(Some((decoded.to_string(), k + 1)));
        }
    }
    Ok(None)
}

fn decode_entities(text: &str) -> XResult<String> {
    if !text.contains('&') {
        return Ok(text.to_string());
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] != '&' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        match match_entity(&chars[i..])? {
            Some((decoded, consumed)) => {
                out.push_str(&decoded);
                i += consumed;
            }
            None => {
                out.push('&');
                i += 1;
            }
        }
    }
    Ok(out)
}

impl XmlParser {
    fn new(source: &str) -> Self {
        let source = source.strip_prefix('\u{FEFF}').unwrap_or(source);
        XmlParser {
            src: source.chars().collect(),
            pos: 0,
        }
    }

    fn len(&self) -> usize {
        self.src.len()
    }

    fn eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek(&self) -> Option<char> {
        self.src.get(self.pos).copied()
    }

    fn starts_with_str(&self, s: &str) -> bool {
        let target: Vec<char> = s.chars().collect();
        self.pos + target.len() <= self.len() && self.src[self.pos..self.pos + target.len()] == target[..]
    }

    fn find_char(&self, target: char, from: usize) -> Option<usize> {
        (from..self.len()).find(|&i| self.src[i] == target)
    }

    fn find_str(&self, target: &str, from: usize) -> Option<usize> {
        let t: Vec<char> = target.chars().collect();
        if t.is_empty() || from >= self.len() {
            return None;
        }
        let mut i = from;
        while i + t.len() <= self.len() {
            if self.src[i..i + t.len()] == t[..] {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if matches!(c, ' ' | '\t' | '\r' | '\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn skip_misc(&mut self) -> XResult<()> {
        loop {
            self.skip_ws();
            if self.starts_with_str("<!--") {
                let close = self
                    .find_str("-->", self.pos + 4)
                    .ok_or_else(|| perr("unterminated comment"))?;
                self.pos = close + 3;
            } else if self.starts_with_str("<?") {
                let close = self
                    .find_str("?>", self.pos + 2)
                    .ok_or_else(|| perr("unterminated processing instruction"))?;
                self.pos = close + 2;
            } else {
                break;
            }
        }
        Ok(())
    }

    fn expect(&mut self, ch: char) -> XResult<()> {
        if self.peek() != Some(ch) {
            return Err(perr(format!("expected {ch:?} at offset {}", self.pos)));
        }
        self.pos += 1;
        Ok(())
    }

    fn read_name(&mut self) -> XResult<String> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if name_char(c) {
                self.pos += 1;
            } else {
                break;
            }
        }
        let name: String = self.src[start..self.pos].iter().collect();
        if !xml_name_valid(&name) {
            return Err(perr(format!("expected an XML name at {start}")));
        }
        Ok(name)
    }

    fn resolve(
        qname: &str,
        map: &HashMap<String, String>,
        attribute: bool,
    ) -> XResult<(Option<String>, String)> {
        if let Some((prefix, local)) = qname.split_once(':') {
            match map.get(prefix) {
                Some(uri) => Ok((Some(uri.clone()), local.to_string())),
                None => Err(perr(format!("unbound XML namespace prefix {prefix:?}"))),
            }
        } else if attribute {
            Ok((None, qname.to_string()))
        } else {
            Ok((map.get("").cloned(), qname.to_string()))
        }
    }

    fn parse(&mut self) -> XResult<XmlEl> {
        self.skip_misc()?;
        if self.starts_with_str("<!DOCTYPE") {
            return Err(perr("DOCTYPE declarations are not supported"));
        }
        if self.eof() {
            return Err(perr("empty XML document"));
        }
        let root = self.parse_element(&HashMap::new())?;
        self.skip_misc()?;
        if !self.eof() {
            return Err(perr("trailing content after the root element"));
        }
        Ok(root)
    }

    fn parse_element(&mut self, nsmap: &HashMap<String, String>) -> XResult<XmlEl> {
        self.expect('<')?;
        let raw_name = self.read_name()?;
        let mut raw_attrs: Vec<(String, String)> = Vec::new();
        let mut self_close = false;
        loop {
            self.skip_ws();
            if self.eof() {
                return Err(perr(format!("unterminated start tag <{raw_name}>")));
            }
            if self.starts_with_str("/>") {
                self.pos += 2;
                self_close = true;
                break;
            } else if self.starts_with_str(">") {
                self.pos += 1;
                break;
            }
            let aname = self.read_name()?;
            self.skip_ws();
            self.expect('=')?;
            self.skip_ws();
            let quote = self.peek();
            if quote != Some('"') && quote != Some('\'') {
                return Err(perr(format!("attribute {aname} value must be quoted")));
            }
            let quote = quote.unwrap();
            self.pos += 1;
            let close = self
                .find_char(quote, self.pos)
                .ok_or_else(|| perr("unterminated attribute value"))?;
            let raw: String = self.src[self.pos..close].iter().collect();
            if raw.contains('<') {
                return Err(perr("unescaped '<' in attribute value"));
            }
            self.pos = close + 1;
            raw_attrs.push((aname, decode_attr(&raw)?));
        }

        let mut map = nsmap.clone();
        for (aname, value) in &raw_attrs {
            if aname == "xmlns" {
                map.insert(String::new(), value.clone());
            } else if let Some(prefix) = aname.strip_prefix("xmlns:") {
                map.insert(prefix.to_string(), value.clone());
            }
        }

        let (ns, name) = Self::resolve(&raw_name, &map, false)?;
        let mut attrs = Vec::new();
        for (aname, value) in &raw_attrs {
            if aname == "xmlns" || aname.starts_with("xmlns:") {
                continue;
            }
            let (ans, an) = Self::resolve(aname, &map, true)?;
            attrs.push((ans, an, value.clone()));
        }

        let mut children = Vec::new();
        if !self_close {
            loop {
                if self.eof() {
                    return Err(perr(format!("unterminated element <{raw_name}>")));
                }
                if self.starts_with_str("</") {
                    self.pos += 2;
                    let closing = self.read_name()?;
                    self.skip_ws();
                    self.expect('>')?;
                    if closing != raw_name {
                        return Err(perr(format!(
                            "mismatched closing tag </{closing}> for <{raw_name}>"
                        )));
                    }
                    break;
                } else if self.starts_with_str("<!--") {
                    let close = self
                        .find_str("-->", self.pos + 4)
                        .ok_or_else(|| perr("unterminated comment"))?;
                    self.pos = close + 3;
                } else if self.starts_with_str("<![CDATA[") {
                    let close = self
                        .find_str("]]>", self.pos + 9)
                        .ok_or_else(|| perr("unterminated CDATA section"))?;
                    let text: String = self.src[self.pos + 9..close].iter().collect();
                    let text = normalize_newlines(&text);
                    if !text.is_empty() {
                        children.push(XmlChild::Text(text));
                    }
                    self.pos = close + 3;
                } else if self.starts_with_str("<?") {
                    let close = self
                        .find_str("?>", self.pos + 2)
                        .ok_or_else(|| perr("unterminated processing instruction"))?;
                    self.pos = close + 2;
                } else if self.starts_with_str("<") {
                    children.push(XmlChild::El(self.parse_element(&map)?));
                } else {
                    let next_lt = self.find_char('<', self.pos).ok_or_else(|| {
                        perr(format!("unterminated element <{raw_name}>"))
                    })?;
                    let raw: String = self.src[self.pos..next_lt].iter().collect();
                    self.pos = next_lt;
                    let text = decode_entities(&normalize_newlines(&raw))?;
                    if !text.is_empty() {
                        children.push(XmlChild::Text(text));
                    }
                }
            }
        }
        Ok(XmlEl {
            ns,
            name,
            attrs,
            children,
        })
    }
}

fn parse_xml(src: &str) -> XResult<XmlEl> {
    XmlParser::new(src).parse()
}

// ---------------------------------------------------------------------------
// Interpreting the XML tree as an XLIFF 2.2 document.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ReadUnit {
    id: String,
    notes: Vec<String>,
    switch: Option<Vec<(String, String)>>,
    format: Option<String>,
    segments: Vec<ReadSegment>,
}

#[derive(Debug, Clone)]
struct ReadSegment {
    #[allow(dead_code)]
    id: Option<String>,
    case_values: Option<Vec<String>>,
    source_parts: Vec<Part>,
    target_parts: Option<Vec<Part>>,
}

#[derive(Debug, Clone)]
struct ReadDoc {
    units: Vec<ReadUnit>,
}

mod interp {
    use super::*;

    pub fn document(xml: &str) -> XResult<ReadDoc> {
        let root = parse_xml(xml)?;
        if root.ns.as_deref() != Some(CORE_NS) || root.name != "xliff" {
            return Err(perr(format!(
                "not an XLIFF 2.x document (root is {:?} in namespace {})",
                root.name,
                inspect_opt(&root.ns)
            )));
        }
        let version = root.attr(None, "version");
        match &version {
            Some(v) if SUPPORTED_VERSIONS.contains(&v.as_str()) => {}
            _ => {
                return Err(unerr(format!(
                    "unsupported XLIFF version {} (supported: {})",
                    inspect_opt(&version),
                    SUPPORTED_VERSIONS.join(", ")
                )));
            }
        }
        let mut units = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        for child in root.core_children() {
            match child.name.as_str() {
                "file" => file_units(child, &mut units, &mut seen_ids)?,
                "notes" | "skeleton" => {}
                other => {
                    return Err(unerr(format!(
                        "unsupported XLIFF core element <{other}> in <xliff>"
                    )));
                }
            }
        }
        Ok(ReadDoc { units })
    }

    fn file_units(el: &XmlEl, units: &mut Vec<ReadUnit>, seen: &mut HashSet<String>) -> XResult<()> {
        for child in el.core_children() {
            match child.name.as_str() {
                "unit" => unit(child, units, seen)?,
                "group" => file_units(child, units, seen)?,
                "notes" | "skeleton" => {}
                other => {
                    return Err(unerr(format!(
                        "unsupported XLIFF core element <{other}> in <file>"
                    )));
                }
            }
        }
        Ok(())
    }

    fn unit(el: &XmlEl, units: &mut Vec<ReadUnit>, seen: &mut HashSet<String>) -> XResult<()> {
        let id = match el.attr(None, "id") {
            Some(id) if !id.is_empty() => id,
            _ => return Err(perr("<unit> is missing its id attribute")),
        };
        if seen.contains(&id) {
            return Err(perr(format!("duplicate unit id {id:?}")));
        }
        seen.insert(id.clone());
        let switch_raw = el.attr(Some(PGS_NS), "switch");
        let switch = match &switch_raw {
            Some(raw) => Some(parse_switch(raw, &id)?),
            None => None,
        };
        let format = el.attr(Some(RHOELLA_NS), "format");
        if let Some(format) = &format {
            if format != "ftl" && format != "mf2" {
                return Err(unerr(format!(
                    "unit {id}: unsupported rh:format {format:?}"
                )));
            }
        }
        let mut notes: Vec<String> = Vec::new();
        let mut original_data: HashMap<String, String> = HashMap::new();
        let mut segments: Vec<ReadSegment> = Vec::new();
        for child in el.core_children() {
            match child.name.as_str() {
                "notes" => notes.extend(notes_text(child)?),
                "originalData" => original_data.extend(original_data_map(child)?),
                "segment" => segments.push(segment(child, &id, &original_data, &switch)?),
                "ignorable" => {
                    return Err(unerr(format!("unit {id}: <ignorable> is not supported")));
                }
                other => {
                    return Err(unerr(format!(
                        "unsupported XLIFF core element <{other}> in <unit>"
                    )));
                }
            }
        }
        if segments.is_empty() {
            return Err(perr(format!("unit {id}: <unit> carries no <segment>")));
        }
        units.push(ReadUnit {
            id,
            notes,
            switch,
            format,
            segments,
        });
        Ok(())
    }

    fn parse_switch(raw: &str, unit_id: &str) -> XResult<Vec<(String, String)>> {
        let mut out = Vec::new();
        for item in raw.trim().split_whitespace() {
            let parsed = item.split_once(':');
            match parsed {
                Some((kind, var))
                    if !var.is_empty() && PGS_KINDS.contains(&kind) =>
                {
                    out.push((kind.to_string(), var.to_string()));
                }
                _ => {
                    return Err(perr(format!(
                        "unit {unit_id}: invalid pgs:switch item {item:?} (expected <{}>:<variable>)",
                        PGS_KINDS.join("|")
                    )));
                }
            }
        }
        Ok(out)
    }

    fn notes_text(el: &XmlEl) -> XResult<Vec<String>> {
        let mut out = Vec::new();
        for child in &el.children {
            match child {
                XmlChild::Text(text) => {
                    if !text.trim().is_empty() {
                        return Err(perr("unexpected text in <notes>"));
                    }
                }
                XmlChild::El(inner) => {
                    if inner.ns.as_deref() == Some(CORE_NS) && inner.name == "note" {
                        out.extend(note_text(inner)?);
                    } else if inner.ns.as_deref() == Some(CORE_NS) {
                        return Err(unerr(format!(
                            "unsupported XLIFF core element <{}> in <notes>",
                            inner.name
                        )));
                    }
                    // Other namespaces are skipped.
                }
            }
        }
        Ok(out)
    }

    fn note_text(el: &XmlEl) -> XResult<Vec<String>> {
        let mut text = String::new();
        for child in &el.children {
            match child {
                XmlChild::Text(t) => text.push_str(t),
                XmlChild::El(inner) => {
                    if inner.ns.as_deref() != Some(CORE_NS) {
                        continue;
                    }
                    return Err(unerr("unsupported markup inside <note>"));
                }
            }
        }
        Ok(vec![text.trim().to_string()])
    }

    fn original_data_map(el: &XmlEl) -> XResult<HashMap<String, String>> {
        let mut out = HashMap::new();
        for child in &el.children {
            let XmlChild::El(inner) = child else {
                continue;
            };
            if inner.ns.as_deref() != Some(CORE_NS) {
                continue;
            }
            if inner.name != "data" {
                return Err(unerr(format!(
                    "unsupported XLIFF core element <{}> in <originalData>",
                    inner.name
                )));
            }
            let Some(id) = inner.attr(None, "id") else {
                return Err(perr("<data> is missing its id attribute"));
            };
            out.insert(id, text_only(inner)?);
        }
        Ok(out)
    }

    fn text_only(el: &XmlEl) -> XResult<String> {
        let mut out = String::new();
        for child in &el.children {
            match child {
                XmlChild::Text(t) => out.push_str(t),
                XmlChild::El(inner) => {
                    return Err(unerr(format!(
                        "unsupported element <{}> in text content",
                        inner.name
                    )));
                }
            }
        }
        Ok(out)
    }

    fn segment(
        el: &XmlEl,
        unit_id: &str,
        original_data: &HashMap<String, String>,
        switch: &Option<Vec<(String, String)>>,
    ) -> XResult<ReadSegment> {
        let case_raw = el.attr(Some(PGS_NS), "case");
        let case_values = case_raw.map(|raw| {
            raw.trim()
                .split_whitespace()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
        });
        if case_values.is_some() && switch.is_none() {
            return Err(perr(format!(
                "unit {unit_id}: a <segment> carries pgs:case but the <unit> has no pgs:switch"
            )));
        }
        let mut source: Option<Vec<Part>> = None;
        let mut target: Option<Vec<Part>> = None;
        for child in el.core_children() {
            match child.name.as_str() {
                "source" => {
                    if source.is_some() {
                        return Err(perr(format!(
                            "unit {unit_id}: duplicate <source> in <segment>"
                        )));
                    }
                    source = Some(parts_of(child, unit_id, original_data)?);
                }
                "target" => {
                    if target.is_some() {
                        return Err(perr(format!(
                            "unit {unit_id}: duplicate <target> in <segment>"
                        )));
                    }
                    target = Some(parts_of(child, unit_id, original_data)?);
                }
                other => {
                    return Err(unerr(format!(
                        "unsupported XLIFF core element <{other}> in <segment>"
                    )));
                }
            }
        }
        let Some(source) = source else {
            return Err(perr(format!("unit {unit_id}: <segment> has no <source>")));
        };
        if let (Some(cases), Some(sw)) = (&case_values, switch) {
            if cases.len() != sw.len() {
                return Err(perr(format!(
                    "unit {unit_id}: pgs:case has {} value(s) for {} selector(s)",
                    cases.len(),
                    sw.len()
                )));
            }
        }
        Ok(ReadSegment {
            id: el.attr(None, "id"),
            case_values,
            source_parts: source,
            target_parts: target,
        })
    }

    /// The inline content of `<source>` / `<target>`: text and `<ph>` codes.
    fn parts_of(
        el: &XmlEl,
        unit_id: &str,
        original_data: &HashMap<String, String>,
    ) -> XResult<Vec<Part>> {
        let mut parts: Vec<Part> = Vec::new();
        for child in &el.children {
            match child {
                XmlChild::Text(text) => append_streak(&mut parts, Part::Text(text.clone())),
                XmlChild::El(inner) => {
                    if inner.ns.as_deref() != Some(CORE_NS) {
                        continue;
                    }
                    match inner.name.as_str() {
                        "ph" => {
                            if let Some(disp) = inner.attr(None, "disp") {
                                parts.push(Part::Ph(disp));
                            } else if let Some(data_id) = inner.attr(None, "dataRefStart") {
                                match original_data.get(&data_id) {
                                    Some(code) => parts.push(Part::Ph(code.clone())),
                                    None => {
                                        return Err(perr(format!(
                                            "unit {unit_id}: dataRefStart {data_id:?} has no matching <data>"
                                        )));
                                    }
                                }
                            } else {
                                // A TMS may put the code's text inside <ph>…</ph>.
                                parts.push(Part::Ph(text_only(inner)?));
                            }
                        }
                        name @ ("pc" | "mrk" | "cp" | "ec" | "sc") => {
                            return Err(unerr(format!(
                                "unit {unit_id}: inline <{name}> codes are not supported (only <ph>)"
                            )));
                        }
                        other => {
                            return Err(unerr(format!(
                                "unsupported XLIFF core element <{other}> in inline content"
                            )));
                        }
                    }
                }
            }
        }
        Ok(parts)
    }
}

// ---------------------------------------------------------------------------
// The Fluent side: export (messages, terms, attributes, comments,
// placeables, selects → pgs:1.0) and import (back to FTL).
// ---------------------------------------------------------------------------

mod ftl {
    use super::*;

    /// Parse with the reference's error sink (the Ruby
    /// `Parser.parse(source, errors:)` pair): a non-empty sink refuses
    /// the source with `Syntax`.
    fn parse_ftl(source: &str) -> XResult<Vec<Message>> {
        let resource = crate::parse_resource(source);
        if !resource.errors.is_empty() {
            let rendered = crate::render_pending_errors(&resource.text, &resource.errors);
            let joined = rendered
                .iter()
                .map(|e| format!("{}: {}", e.error_type, e.desc))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(synerr(format!("FTL source has parse errors: {joined}")));
        }
        Ok(resource
            .messages
            .iter()
            .map(|message| crate::materialize_message(&resource.text, message, &resource.arena))
            .collect())
    }

    /// The CST message entries' attribute names in source order (the
    /// Rust `Message.attributes` is a HashMap; the XLIFF unit order is
    /// the source order the reference emits).
    pub(super) fn cst_attribute_orders(source: &str) -> Vec<(String, Vec<String>)> {
        crate::cst::parse(source)
            .into_iter()
            .filter(|entry| entry.kind == "message")
            .map(|entry| {
                let names = entry
                    .attributes
                    .map(|attrs| attrs.into_iter().map(|a| a.name).collect())
                    .unwrap_or_default();
                (entry.id.unwrap_or_default(), names)
            })
            .collect()
    }

    pub fn export_units(
        source: &str,
        kinds: &HashMap<String, String>,
        losses: &mut Vec<Loss>,
    ) -> XResult<Vec<ExportUnit>> {
        let messages = parse_ftl(source)?;
        let (notes, orphans) = notes_for(source);
        for text in &orphans {
            let prefix: String = text.chars().take(60).collect();
            losses.push(Loss::note(
                "comment-dropped",
                format!("standalone comment not attached to a message: {prefix:?}"),
            ));
        }
        let cst_orders = cst_attribute_orders(source);
        let mut order_idx = 0usize;
        let mut units: Vec<ExportUnit> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        for msg in &messages {
            let mut attr_names: Vec<String> = Vec::new();
            while order_idx < cst_orders.len() {
                let (cid, names) = &cst_orders[order_idx];
                order_idx += 1;
                if cid == &msg.id {
                    attr_names = names.clone();
                    break;
                }
            }
            let mut note = notes.get(&msg.id).cloned();
            match &msg.pattern {
                None => {
                    if msg.attributes.is_empty() {
                        return Err(synerr(format!(
                            "message {:?} has neither a value nor attributes",
                            msg.id
                        )));
                    }
                }
                Some(pattern) => {
                    if pattern.is_empty() {
                        losses.push(Loss::loss(
                            "empty-pattern",
                            format!(
                                "{}: the value has an empty pattern and is not exported",
                                msg.id
                            ),
                        ));
                    } else {
                        let (switch, segments) = plan_pattern(pattern, kinds, losses, &msg.id);
                        add_unit(
                            &mut units,
                            &mut seen_ids,
                            ExportUnit {
                                id: msg.id.clone(),
                                note: note.clone(),
                                switch,
                                segments,
                            },
                        )?;
                        note = None;
                    }
                }
            }
            let mut ordered: Vec<&String> = attr_names
                .iter()
                .filter(|name| msg.attributes.contains_key(*name))
                .collect();
            let mut rest: Vec<&String> = msg
                .attributes
                .keys()
                .filter(|name| !attr_names.contains(name))
                .collect();
            rest.sort();
            ordered.extend(rest);
            for aname in ordered {
                let apattern = &msg.attributes[aname];
                let where_ = format!("{}.{}", msg.id, aname);
                if apattern.is_empty() {
                    losses.push(Loss::loss(
                        "empty-pattern",
                        format!("{where_}: the attribute has an empty pattern and is not exported"),
                    ));
                    continue;
                }
                let (switch, segments) = plan_pattern(apattern, kinds, losses, &where_);
                add_unit(
                    &mut units,
                    &mut seen_ids,
                    ExportUnit {
                        id: where_.clone(),
                        note: note.clone(),
                        switch,
                        segments,
                    },
                )?;
                note = None;
            }
        }
        Ok(units)
    }

    /// XLIFF unit ids are unique; a duplicate message id (Fluent's
    /// Overriding case) cannot be assigned two unit ids, so it is
    /// refused loudly rather than emitted as an unimportable document.
    fn add_unit(
        units: &mut Vec<ExportUnit>,
        seen_ids: &mut HashSet<String>,
        unit: ExportUnit,
    ) -> XResult<()> {
        if seen_ids.contains(&unit.id) {
            return Err(unerr(format!(
                "duplicate message id {:?}: XLIFF unit ids must be unique",
                unit.id
            )));
        }
        seen_ids.insert(unit.id.clone());
        units.push(unit);
        Ok(())
    }

    /// Doc comments directly above an entry become its note; comments
    /// not attached to any entry are returned as orphans.
    fn notes_for(source: &str) -> (HashMap<String, String>, Vec<String>) {
        let entries = crate::cst::parse(source);
        let mut pending: Vec<String> = Vec::new();
        let mut notes: HashMap<String, String> = HashMap::new();
        let mut orphans: Vec<String> = Vec::new();
        for entry in &entries {
            match entry.kind.as_str() {
                "comment" => pending.push(comment_text(&entry.text)),
                "message" => {
                    if !pending.is_empty() {
                        if let Some(id) = &entry.id {
                            notes.insert(id.clone(), pending.join("\n"));
                        }
                        pending.clear();
                    }
                }
                _ => {
                    if !pending.is_empty() {
                        orphans.append(&mut pending);
                    }
                }
            }
        }
        if !pending.is_empty() {
            orphans.append(&mut pending);
        }
        (notes, orphans)
    }

    fn comment_text(text: &str) -> String {
        let no_hash = text.trim_start_matches('#');
        let no_space = no_hash.strip_prefix(' ').unwrap_or(no_hash);
        let mut out = no_space;
        if let Some(stripped) = out.strip_suffix('\n') {
            out = stripped.strip_suffix('\r').unwrap_or(stripped);
        } else if let Some(stripped) = out.strip_suffix('\r') {
            out = stripped;
        }
        out.to_string()
    }

    /// One case value in a row: (variable, kind, value).
    type Case = (String, String, String);
    type Row = (Vec<Case>, Vec<Part>);

    /// One nested expansion exceeds the segment cap.
    struct ExpansionCap;

    /// Plan one value/attribute pattern: expand its selects into the
    /// pgs switch + segment table, or keep non-representable selects as
    /// opaque `<ph>` codes.
    fn plan_pattern(
        elements: &[Element],
        kinds: &HashMap<String, String>,
        losses: &mut Vec<Loss>,
        where_: &str,
    ) -> (Option<Vec<(String, String)>>, Vec<(Option<Vec<String>>, Vec<Part>)>) {
        let mut rows = expand(elements, kinds, losses, where_);
        if rows.len() > MAX_SEGMENTS {
            rows = opaque_rows(elements, losses, where_, "pgs-expansion-cap");
        }
        let mut schemas: Vec<Vec<(String, String)>> = Vec::new();
        for (cases, _) in &rows {
            let schema: Vec<(String, String)> = cases
                .iter()
                .map(|(var, kind, _)| (kind.clone(), var.clone()))
                .collect();
            if !schemas.contains(&schema) {
                schemas.push(schema);
            }
        }
        if schemas.len() > 1 {
            rows = opaque_rows(elements, losses, where_, "select-tuple-mismatch");
            schemas.clear();
            for (cases, _) in &rows {
                let schema: Vec<(String, String)> = cases
                    .iter()
                    .map(|(var, kind, _)| (kind.clone(), var.clone()))
                    .collect();
                if !schemas.contains(&schema) {
                    schemas.push(schema);
                }
            }
        }
        let switch = schemas.first().cloned().unwrap_or_default();
        let mut switch = switch;
        {
            let mut vars: Vec<&String> = switch.iter().map(|(_, v)| v).collect();
            vars.sort();
            vars.dedup();
            if vars.len() != switch.len() {
                rows = opaque_rows(elements, losses, where_, "select-repeated-variable");
                switch = Vec::new();
            }
        }
        let segments = rows
            .into_iter()
            .map(|(cases, parts)| {
                let values = if cases.is_empty() {
                    None
                } else {
                    Some(cases.into_iter().map(|(_, _, value)| value).collect())
                };
                (values, parts)
            })
            .collect();
        let switch = if switch.is_empty() {
            None
        } else {
            Some(switch)
        };
        (switch, segments)
    }

    /// Expand the pattern's selects: each select arm becomes a case
    /// tuple; the elements become parts.
    fn expand(
        elements: &[Element],
        kinds: &HashMap<String, String>,
        losses: &mut Vec<Loss>,
        where_: &str,
    ) -> Vec<Row> {
        let mut rows: Vec<Row> = vec![(Vec::new(), Vec::new())];
        enum Arms {
            Rows(Vec<Row>),
            NotPgs,
            Cap,
        }
        for el in elements {
            if let Element::Select {
                selector,
                variants,
                default,
            } = el
            {
                let arms = match expand_select(selector, variants, *default, kinds, losses, where_)
                {
                    Ok(Some(arms)) => Arms::Rows(arms),
                    Ok(None) => Arms::NotPgs,
                    Err(ExpansionCap) => {
                        losses.push(Loss::note(
                            "pgs-expansion-cap",
                            format!(
                                "{where_}: select kept as an opaque inline code (the pgs:1.0 expansion exceeds {MAX_SEGMENTS} segments)"
                            ),
                        ));
                        Arms::Cap
                    }
                };
                let mut opaque = false;
                match arms {
                    Arms::Cap => opaque = true,
                    Arms::Rows(ref a) if rows.len() * a.len() > MAX_SEGMENTS => {
                        losses.push(Loss::note(
                            "pgs-expansion-cap",
                            format!(
                                "{where_}: select kept as an opaque inline code (the pgs:1.0 expansion exceeds {MAX_SEGMENTS} segments)"
                            ),
                        ));
                        opaque = true;
                    }
                    Arms::NotPgs => {
                        losses.push(Loss::note(
                            "select-not-pgs",
                            format!(
                                "{where_}: select kept as an opaque inline code (not representable as a pgs:1.0 switch)"
                            ),
                        ));
                        opaque = true;
                    }
                    Arms::Rows(_) => {}
                }
                if opaque {
                    let disp = select_disp(el);
                    for row in &mut rows {
                        append_streak(&mut row.1, Part::Ph(disp.clone()));
                    }
                } else if let Arms::Rows(arms) = arms {
                    let mut next: Vec<Row> = Vec::new();
                    for (cases, parts) in &rows {
                        for (acases, aparts) in &arms {
                            let mut new_cases = cases.clone();
                            new_cases.extend(acases.iter().cloned());
                            let mut new_parts = parts.clone();
                            new_parts.extend(aparts.iter().cloned());
                            next.push((new_cases, new_parts));
                        }
                    }
                    rows = next;
                }
            } else {
                let part = element_part(el);
                for row in &mut rows {
                    append_streak(&mut row.1, part.clone());
                }
            }
        }
        rows
    }

    /// One select element → rows of [cases, parts], or None when it
    /// cannot be mapped exactly to a pgs switch.
    fn expand_select(
        selector: &Element,
        variants: &[(String, Vec<Element>)],
        default: usize,
        kinds: &HashMap<String, String>,
        losses: &mut Vec<Loss>,
        where_: &str,
    ) -> Result<Option<Vec<Row>>, ExpansionCap> {
        let Element::Var(var) = selector else {
            return Ok(None);
        };
        if !ftl_var(var) {
            return Ok(None);
        }
        let keys: Vec<String> = variants.iter().map(|(key, _)| key.clone()).collect();
        if !keys.iter().all(|key| pgs_value(key)) {
            return Ok(None);
        }
        let dkey = &keys[default];
        let case_vals: Vec<String> = if dkey == "other" {
            keys.clone()
        } else {
            if keys.iter().any(|k| k == "other") {
                return Ok(None);
            }
            let mut vals = keys.clone();
            vals[default] = "other".to_string();
            vals
        };
        {
            let mut uniq = case_vals.clone();
            uniq.sort();
            uniq.dedup();
            if uniq.len() != case_vals.len() {
                return Ok(None);
            }
        }
        let kind = classify_kind(&keys, kinds.get(var));
        let mut out: Vec<Row> = Vec::new();
        for (i, (_key, els)) in variants.iter().enumerate() {
            let sub = expand(els, kinds, losses, where_);
            if sub.len() > MAX_SEGMENTS {
                return Err(ExpansionCap);
            }
            for (scases, sparts) in sub {
                let mut cases: Vec<Case> = vec![(var.clone(), kind.clone(), case_vals[i].clone())];
                cases.extend(scases);
                out.push((cases, sparts));
            }
            if out.len() > MAX_SEGMENTS {
                return Err(ExpansionCap);
            }
        }
        Ok(Some(out))
    }

    /// The fallback: every select at any depth becomes an opaque ph.
    fn opaque_rows(
        elements: &[Element],
        losses: &mut Vec<Loss>,
        where_: &str,
        category: &str,
    ) -> Vec<Row> {
        let mut parts: Vec<Part> = Vec::new();
        for el in elements {
            if matches!(el, Element::Select { .. }) {
                append_streak(&mut parts, Part::Ph(select_disp(el)));
            } else {
                append_streak(&mut parts, element_part(el));
            }
        }
        losses.push(Loss::note(
            category,
            format!("{where_}: select expression(s) kept as opaque inline code ({category})"),
        ));
        vec![(Vec::new(), parts)]
    }

    fn element_part(el: &Element) -> Part {
        match el {
            Element::Text(text) => Part::Text(text.clone()),
            Element::TextTagged { text, .. } => Part::Text(text.clone()),
            Element::Str(s) => Part::Text(s.clone()),
            other => Part::Ph(element_disp(other)),
        }
    }

    /// The expression source (inside the braces) of a placeable.
    fn element_disp(el: &Element) -> String {
        match el {
            Element::Var(name) => format!("${name}"),
            Element::MessageRef(id) => id.clone(),
            Element::MessageAttr { id, attr } => format!("{id}.{attr}"),
            Element::TermRef { id, args } => format!("{id}{}", args_src(args.as_ref())),
            Element::TermAttr { id, attr, args } => {
                format!("{id}.{attr}{}", args_src(args.as_ref()))
            }
            Element::FuncRef { name, args } => format!("{name}({})", args_list(args)),
            // Not expression elements: only reached through canonical_expr
            // / element_part for literals (which handle them first).
            Element::Text(text) | Element::TextTagged { text, .. } => text.clone(),
            Element::Str(s) => s.clone(),
            Element::Select { .. } => select_disp(el),
        }
    }

    /// An expression in selector/argument position (literals included).
    fn canonical_expr(el: &Element) -> String {
        match el {
            Element::Text(text) => text.clone(),
            Element::TextTagged { text, .. } => text.clone(),
            Element::Str(s) => string_literal(s),
            other => element_disp(other),
        }
    }

    fn args_list(args: &crate::CallArgs) -> String {
        let mut items: Vec<String> = args.positional.iter().map(canonical_expr).collect();
        for (name, value) in &args.named {
            items.push(format!("{name}: {}", canonical_expr(value)));
        }
        items.join(", ")
    }

    fn args_src(args: Option<&crate::CallArgs>) -> String {
        match args {
            None => String::new(),
            Some(args) => {
                let list = args_list(args);
                if list.is_empty() {
                    String::new()
                } else {
                    format!("({list})")
                }
            }
        }
    }

    /// The whole select as FTL source (with braces) — the disp of an
    /// opaque select and the canonical form of nested selects.
    fn select_disp(el: &Element) -> String {
        let Element::Select {
            selector,
            variants,
            default,
        } = el
        else {
            return element_disp(el);
        };
        let collision = variants
            .iter()
            .enumerate()
            .any(|(i, (key, _))| i != *default && key == "other");
        let arms: Vec<String> = variants
            .iter()
            .enumerate()
            .map(|(i, (key, els))| {
                let star = if i == *default { "*" } else { "" };
                let shown: &str = if i == *default && !collision {
                    "other"
                } else {
                    key
                };
                format!("{star}[{shown}] {}", canonical_elements(els))
            })
            .collect();
        format!("{{ {} -> {} }}", canonical_expr(selector), arms.join(" "))
    }

    pub(super) fn canonical_elements(elements: &[Element]) -> String {
        let last = elements.len();
        elements
            .iter()
            .enumerate()
            .map(|(i, el)| match el {
                Element::Text(text) => ftl_text_source(text, i == 0, i + 1 == last),
                Element::TextTagged { text, .. } => ftl_text_source(text, i == 0, i + 1 == last),
                Element::Str(s) => string_literal(s),
                Element::Select { .. } => select_disp(el),
                other => format!("{{ {} }}", element_disp(other)),
            })
            .collect::<Vec<_>>()
            .join("")
    }

    fn is_ws_char(c: char) -> bool {
        matches!(c, ' ' | '\t' | '\r' | '\n')
    }

    /// Decoded text → FTL pattern text: braces, brackets, asterisks
    /// (the select-arm markers) and line breaks become string literals
    /// (`{"{"}`, `{"["}`, `{"\u000A"}`); a leading whitespace run at the
    /// start of a pattern and a trailing run at its end are wrapped in
    /// a literal so neither the parser's dedent nor the arm scan can
    /// eat them.
    fn ftl_text_source(str_: &str, at_start: bool, at_end: bool) -> String {
        if str_.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        let mut body = str_;
        if at_start {
            let lead_len: usize = body.chars().take_while(|&c| is_ws_char(c)).map(|c| c.len_utf8()).sum();
            if lead_len > 0 {
                out.push_str(&literal(&body[..lead_len]));
                body = &body[lead_len..];
            }
        }
        let mut trail: Option<&str> = None;
        if at_end {
            let trail_len: usize = body.chars().rev().take_while(|&c| is_ws_char(c)).map(|c| c.len_utf8()).sum();
            if trail_len > 0 {
                let cut = body.len() - trail_len;
                trail = Some(&body[cut..]);
                body = &body[..cut];
            }
        }
        let mut plain = String::new();
        let mut run = String::new();
        for ch in body.chars() {
            if matches!(ch, '{' | '}' | '[' | '*' | '\n' | '\r') {
                if !plain.is_empty() {
                    out.push_str(&plain);
                    plain.clear();
                }
                run.push(ch);
            } else {
                if !run.is_empty() {
                    out.push_str(&literal(&run));
                    run.clear();
                }
                plain.push(ch);
            }
        }
        if !plain.is_empty() {
            out.push_str(&plain);
        }
        if !run.is_empty() {
            out.push_str(&literal(&run));
        }
        if let Some(trail) = trail {
            out.push_str(&literal(trail));
        }
        out
    }

    fn literal(s: &str) -> String {
        format!("{{\"{}\"}}", escape_literal(s))
    }

    fn escape_literal(s: &str) -> String {
        let mut out = String::new();
        for ch in s.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
                c => out.push(c),
            }
        }
        out
    }

    /// A string → Fluent string literal (over its UTF-16 code units, so
    /// an astral character emits its surrogate pair as two `\uXXXX`
    /// escapes, as the reference does).
    fn string_literal(s: &str) -> String {
        let mut out = String::from("\"");
        for unit in s.encode_utf16() {
            if unit == 0x22 {
                out.push_str("\\\"");
            } else if unit == 0x5C {
                out.push_str("\\\\");
            } else if unit < 0x20 || unit > 0x7E {
                out.push_str(&format!("\\u{unit:04X}"));
            } else {
                out.push(char::from_u32(unit as u32).unwrap());
            }
        }
        out.push('"');
        out
    }

    // --- import -----------------------------------------------------------

    struct Slot {
        notes: Vec<String>,
        value: Option<String>,
        has_value: bool,
        attrs: Vec<(String, String)>,
    }

    pub fn import_units(units: &[ReadUnit], losses: &mut Vec<Loss>) -> XResult<String> {
        let mut order: Vec<String> = Vec::new();
        let mut slots: HashMap<String, Slot> = HashMap::new();
        for u in units {
            let id = u.id.clone();
            if !unit_id_valid(&id) {
                return Err(unerr(format!(
                    "unit id {id:?} is not a Fluent message or attribute id"
                )));
            }
            let (base, attr) = match id.split_once('.') {
                Some((b, a)) => (b.to_string(), Some(a.to_string())),
                None => (id.clone(), None),
            };
            if !slots.contains_key(&base) {
                slots.insert(
                    base.clone(),
                    Slot {
                        notes: Vec::new(),
                        value: None,
                        has_value: false,
                        attrs: Vec::new(),
                    },
                );
                order.push(base.clone());
            }
            let slot = slots.get_mut(&base).unwrap();
            if !u.notes.is_empty() {
                slot.notes.extend(u.notes.iter().cloned());
            }
            let source = unit_pattern_source(u, losses)?;
            match attr {
                None => {
                    if slot.has_value {
                        return Err(perr(format!("duplicate message unit {base:?}")));
                    }
                    slot.value = Some(source);
                    slot.has_value = true;
                }
                Some(attr) => {
                    if slot.attrs.iter().any(|(an, _)| an == &attr) {
                        return Err(perr(format!("duplicate attribute unit {id:?}")));
                    }
                    slot.attrs.push((attr, source));
                }
            }
        }
        let mut blocks: Vec<String> = Vec::new();
        for base in &order {
            let slot = &slots[base];
            let mut lines: Vec<String> = Vec::new();
            for note in &slot.notes {
                if note.is_empty() {
                    continue;
                }
                for line in note.split('\n') {
                    if line.trim().is_empty() {
                        lines.push("#".to_string());
                    } else {
                        lines.push(format!("# {line}"));
                    }
                }
            }
            if slot.has_value {
                lines.push(format!(
                    "{base} = {}",
                    slot.value.as_deref().unwrap_or("")
                ));
            } else {
                lines.push(format!("{base} ="));
            }
            for (aname, asrc) in &slot.attrs {
                lines.push(format!("    .{aname} = {asrc}"));
            }
            blocks.push(lines.join("\n"));
        }
        if blocks.is_empty() {
            Ok(String::new())
        } else {
            Ok(format!("{}\n", blocks.join("\n\n")))
        }
    }

    fn unit_pattern_source(unit: &ReadUnit, losses: &mut Vec<Loss>) -> XResult<String> {
        let has_cases = unit.segments.iter().any(|s| s.case_values.is_some());
        if let Some(switch) = &unit.switch {
            if !switch.is_empty() {
                return build_select_source(switch, &unit.segments, losses, &unit.id);
            }
        }
        if has_cases {
            return Err(perr(format!(
                "unit {}: a <segment> carries pgs:case but the <unit> has no pgs:switch",
                unit.id
            )));
        }
        let mut parts: Vec<Part> = Vec::new();
        for seg in &unit.segments {
            parts.extend(seg.source_parts.iter().cloned());
        }
        // The reference flat_maps the raw part lists (no streak merge
        // across segments); parts_source_ftl works on the list as-is.
        Ok(parts_source_ftl(&parts, losses, &unit.id))
    }

    fn build_select_source(
        switch: &[(String, String)],
        segments: &[ReadSegment],
        losses: &mut Vec<Loss>,
        where_: &str,
    ) -> XResult<String> {
        let mut selectors: Vec<(String, String)> = Vec::new();
        for (kind, var) in switch {
            if !PGS_KINDS.contains(&kind.as_str()) {
                return Err(unerr(format!(
                    "{where_}: unsupported pgs selector keyword {kind:?}"
                )));
            }
            if !ftl_var(var) {
                return Err(unerr(format!(
                    "{where_}: pgs variable {var:?} is not a Fluent variable name"
                )));
            }
            selectors.push((kind.clone(), var.clone()));
        }
        let mut rows: Vec<(Vec<String>, Vec<Part>)> = Vec::new();
        for seg in segments {
            let Some(vals) = seg.case_values.clone() else {
                return Err(perr(format!(
                    "{where_}: segment in a pgs:switch unit has no pgs:case"
                )));
            };
            if vals.len() != selectors.len() {
                return Err(perr(format!(
                    "{where_}: pgs:case has {} value(s) for {} selector(s)",
                    vals.len(),
                    selectors.len()
                )));
            }
            for v in &vals {
                if !ftl_variant_key(v) {
                    return Err(unerr(format!(
                        "{where_}: pgs:case value {v:?} cannot be a Fluent variant key"
                    )));
                }
            }
            rows.push((vals, seg.source_parts.clone()));
        }
        let mut seen: HashSet<String> = HashSet::new();
        for (vals, _) in &rows {
            let key = vals.join(" ");
            if seen.contains(&key) {
                return Err(perr(format!("{where_}: duplicate pgs:case {key:?}")));
            }
            seen.insert(key);
        }
        build_select(&selectors, &rows, losses, where_)
    }

    fn build_select(
        selectors: &[(String, String)],
        rows: &[(Vec<String>, Vec<Part>)],
        losses: &mut Vec<Loss>,
        where_: &str,
    ) -> XResult<String> {
        let (_kind, var) = &selectors[0];
        let rest = &selectors[1..];
        let mut groups: Vec<(String, Vec<(Vec<String>, Vec<Part>)>)> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for (vals, parts) in rows {
            let value = vals[0].clone();
            let idx = match index.get(&value) {
                Some(&i) => i,
                None => {
                    let i = groups.len();
                    index.insert(value.clone(), i);
                    groups.push((value, Vec::new()));
                    i
                }
            };
            groups[idx]
                .1
                .push((vals[1..].to_vec(), parts.clone()));
        }
        let mut arms: Vec<(String, String)> = Vec::new();
        for (value, grows) in &groups {
            let inner = if rest.is_empty() {
                if grows.len() != 1 {
                    return Err(perr(format!("{where_}: duplicate pgs:case tuple")));
                }
                parts_source_ftl(&grows[0].1, losses, where_)
            } else {
                build_select(rest, grows, losses, where_)?
            };
            arms.push((value.clone(), inner));
        }
        let mut dindex = arms.iter().position(|(value, _)| value == "other");
        if dindex.is_none() {
            dindex = Some(arms.len() - 1);
            losses.push(Loss::note(
                "select-default",
                format!(
                    "{where_}: no pgs:case \"other\" arm for ${var}; the last arm became the Fluent default"
                ),
            ));
        }
        let body: Vec<String> = arms
            .iter()
            .enumerate()
            .map(|(i, (value, src))| {
                format!("{}[{value}] {src}", if Some(i) == dindex { "*" } else { "" })
            })
            .collect();
        Ok(format!("{{ ${var} -> {} }}", body.join(" ")))
    }

    fn parts_source_ftl(parts: &[Part], _losses: &mut Vec<Loss>, _where_: &str) -> String {
        let last = parts.len();
        parts
            .iter()
            .enumerate()
            .map(|(i, part)| match part {
                Part::Ph(disp) => {
                    if disp.starts_with('{') {
                        disp.clone()
                    } else {
                        format!("{{ {disp} }}")
                    }
                }
                Part::Text(text) => ftl_text_source(text, i == 0, i + 1 == last),
            })
            .collect::<Vec<_>>()
            .join("")
    }
}

// ---------------------------------------------------------------------------
// The MessageFormat 2 side: export and import.
// ---------------------------------------------------------------------------

mod mf2_side {
    use super::*;

    fn mf2_syntax_message(error: &FluentError) -> String {
        match error {
            FluentError::Parse(message) => message
                .strip_prefix("mf2: ")
                .unwrap_or(message)
                .to_string(),
            FluentError::DataModel(message) => message.clone(),
            other => other.to_string(),
        }
    }

    pub fn export_units(
        source: &str,
        kinds: &HashMap<String, String>,
        id: &str,
        _losses: &mut Vec<Loss>,
    ) -> XResult<Vec<ExportUnit>> {
        let msg = mf2::parse(source)
            .map_err(|e| synerr(format!("MF2 source: {}", mf2_syntax_message(&e))))?;
        match &msg.body {
            Mf2Body::Pattern(pattern) => {
                if !msg.declarations.is_empty() {
                    return Err(unerr(
                        "MF2 message with .input/.local declarations cannot be represented in XLIFF",
                    ));
                }
                let parts = pattern_parts(pattern)?;
                Ok(vec![ExportUnit {
                    id: id.to_string(),
                    note: None,
                    switch: None,
                    segments: vec![(None, parts)],
                }])
            }
            Mf2Body::Select {
                selectors, variants, ..
            } => Ok(vec![select_unit(&msg, selectors, variants, id, kinds)?]),
        }
    }

    fn select_unit(
        msg: &Mf2Message,
        selectors: &[String],
        variants: &[mf2::Mf2Variant],
        id: &str,
        kinds: &HashMap<String, String>,
    ) -> XResult<ExportUnit> {
        let mut declarations: HashMap<String, &mf2::Mf2Expr> = HashMap::new();
        for decl in &msg.declarations {
            match decl {
                Mf2Declaration::Input { name, expr } => {
                    declarations.insert(name.clone(), expr);
                }
                Mf2Declaration::Local { name, .. } => {
                    return Err(unerr(format!(
                        "MF2 .local declaration ${name} cannot be represented in XLIFF"
                    )));
                }
            }
        }
        let vars: Vec<String> = selectors.to_vec();
        {
            let mut uniq = vars.clone();
            uniq.sort();
            uniq.dedup();
            if uniq.len() != vars.len() {
                return Err(unerr(
                    "MF2 selectors repeat a variable; cannot map to pgs:1.0",
                ));
            }
        }
        for v in &vars {
            if !pgs_value(v) {
                return Err(unerr(format!(
                    "MF2 variable ${v} is not a valid pgs switch variable"
                )));
            }
        }
        let mut switch: Vec<(String, String)> = Vec::new();
        for name in &vars {
            let kind = selector_kind(declarations.get(name).copied(), kinds.get(name), name)?;
            switch.push((kind, name.clone()));
        }
        let mut saw_catchall = vec![false; switch.len()];
        let mut saw_explicit_other = vec![false; switch.len()];
        for variant in variants {
            if variant.keys.len() != switch.len() {
                return Err(unerr(format!(
                    "MF2 variant has {} key(s) for {} selector(s)",
                    variant.keys.len(),
                    switch.len()
                )));
            }
            for (i, key) in variant.keys.iter().enumerate() {
                match key {
                    Mf2Key::Catchall => saw_catchall[i] = true,
                    Mf2Key::Literal(k) => {
                        if !mf2_key(k) {
                            return Err(unerr(format!(
                                "MF2 variant key {k:?} is not expressible as a pgs:case value"
                            )));
                        }
                        if k == "other" {
                            saw_explicit_other[i] = true;
                        }
                    }
                }
            }
        }
        for (i, (_kind, var)) in switch.iter().enumerate() {
            if saw_catchall[i] && saw_explicit_other[i] {
                return Err(unerr(format!(
                    "MF2 selector ${var} uses both the explicit key \"other\" and a * catch-all; both map to pgs:case \"other\" (not representable)"
                )));
            }
        }
        let mut segments: Vec<(Option<Vec<String>>, Vec<Part>)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for variant in variants {
            let vals: Vec<String> = variant
                .keys
                .iter()
                .map(|key| match key {
                    Mf2Key::Catchall => "other".to_string(),
                    Mf2Key::Literal(k) => k.clone(),
                })
                .collect();
            let tuple = vals.join(" ");
            if seen.contains(&tuple) {
                return Err(unerr(format!(
                    "MF2 variants repeat the case tuple {tuple:?}"
                )));
            }
            seen.insert(tuple);
            let parts = pattern_parts(&variant.pattern)?;
            segments.push((Some(vals), parts));
        }
        Ok(ExportUnit {
            id: id.to_string(),
            note: None,
            switch: Some(switch),
            segments,
        })
    }

    fn selector_kind(
        decl: Option<&mf2::Mf2Expr>,
        hint: Option<&String>,
        name: &str,
    ) -> XResult<String> {
        if let Some(hint) = hint {
            return Ok(hint.clone());
        }
        let Some(expr) = decl else {
            return Err(unerr(format!(
                "MF2 selector ${name} has no .input declaration"
            )));
        };
        let function = expr.function.as_ref();
        let fname = function.map(|f| f.name.as_str());
        match fname {
            Some("number") => {
                let f = function.unwrap();
                let opt = f.options.iter().find(|o| o.name == "select");
                let is_ordinal = matches!(
                    opt.map(|o| &o.value),
                    Some(Mf2OptionValue::Literal { value, .. }) if value == "ordinal"
                );
                Ok(if is_ordinal { "ordinal" } else { "plural" }.to_string())
            }
            Some("string") | None => Ok("select".to_string()),
            Some(other) => Err(unerr(format!(
                "MF2 selector function :{other} has no pgs:1.0 mapping"
            ))),
        }
    }

    fn pattern_parts(elements: &[Mf2Element]) -> XResult<Vec<Part>> {
        let mut parts: Vec<Part> = Vec::new();
        for el in elements {
            match el {
                Mf2Element::Text(text) => append_streak(&mut parts, Part::Text(text.clone())),
                Mf2Element::Placeholder(placeholder) => {
                    let disp = match placeholder {
                        Mf2Placeholder::Expr(expr) => expr.source.clone(),
                        Mf2Placeholder::Markup(markup) => markup_source(markup)?,
                    };
                    parts.push(Part::Ph(disp));
                }
            }
        }
        Ok(parts)
    }

    fn markup_source(markup: &Mf2Markup) -> XResult<String> {
        let mut opts = String::new();
        for option in &markup.options {
            opts.push(' ');
            opts.push_str(&literal_option(&option.name, &option.value)?);
        }
        let mut attrs = String::new();
        for attribute in &markup.attributes {
            attrs.push(' ');
            attrs.push_str(&literal_attribute(attribute)?);
        }
        match markup.kind {
            Mf2MarkupKind::Open => Ok(format!("{{#{}{}{}}}", markup.name, opts, attrs)),
            Mf2MarkupKind::Close => Ok(format!("{{/{}}}", markup.name)),
            Mf2MarkupKind::Standalone => {
                Ok(format!("{{#{}{}{} /}}", markup.name, opts, attrs))
            }
        }
    }

    fn literal_value_text(name: &str, value: &str, quoted: bool) -> String {
        if quoted {
            let escaped: String = value
                .chars()
                .map(|c| {
                    if c == '\\' || c == '|' {
                        format!("\\{c}")
                    } else {
                        c.to_string()
                    }
                })
                .collect();
            format!("{name}=|{escaped}|")
        } else {
            format!("{name}={value}")
        }
    }

    fn literal_option(name: &str, value: &Mf2OptionValue) -> XResult<String> {
        match value {
            Mf2OptionValue::Literal { value, quoted } => Ok(literal_value_text(name, value, *quoted)),
            Mf2OptionValue::Variable(_) => Err(unerr(format!(
                "MF2 option {name:?} carries a non-literal value (not supported)"
            ))),
        }
    }

    fn literal_attribute(attribute: &Mf2Attribute) -> XResult<String> {
        match &attribute.value {
            Some(lit) => Ok(literal_value_text(&attribute.name, &lit.value, lit.quoted)),
            None => Err(unerr(format!(
                "MF2 option {:?} carries a non-literal value (not supported)",
                attribute.name
            ))),
        }
    }

    // --- import -----------------------------------------------------------

    pub fn import_units(units: &[ReadUnit], losses: &mut Vec<Loss>) -> XResult<String> {
        if units.len() != 1 {
            return Err(unerr(format!(
                "MF2 import expects exactly one <unit> (got {})",
                units.len()
            )));
        }
        let u = &units[0];
        if let Some(switch) = &u.switch {
            if !switch.is_empty() {
                return switch_source(u, switch, losses);
            }
        }
        let mut parts: Vec<Part> = Vec::new();
        for seg in &u.segments {
            parts.extend(seg.source_parts.iter().cloned());
        }
        Ok(format!("{{{{{}}}}}", pattern_source(&parts, losses, &u.id)))
    }

    fn switch_source(u: &ReadUnit, switch: &[(String, String)], losses: &mut Vec<Loss>) -> XResult<String> {
        let mut selectors: Vec<(String, String)> = Vec::new();
        for (kind, var) in switch {
            if !PGS_KINDS.contains(&kind.as_str()) {
                return Err(unerr(format!(
                    "unsupported pgs selector keyword {kind:?}"
                )));
            }
            if !mf2_var(var) {
                return Err(unerr(format!(
                    "pgs variable {var:?} is not a valid MF2 variable name"
                )));
            }
            selectors.push((kind.clone(), var.clone()));
        }
        let mut rows: Vec<(Vec<String>, Vec<Part>)> = Vec::new();
        for seg in &u.segments {
            let Some(vals) = seg.case_values.clone() else {
                return Err(perr(format!(
                    "unit {}: segment in a pgs:switch unit has no pgs:case",
                    u.id
                )));
            };
            if vals.len() != selectors.len() {
                return Err(perr(format!(
                    "unit {}: pgs:case has {} value(s) for {} selector(s)",
                    u.id,
                    vals.len(),
                    selectors.len()
                )));
            }
            for v in &vals {
                if !(v == "other" || mf2_key(v)) {
                    return Err(unerr(format!(
                        "unit {}: pgs:case value {v:?} cannot be an MF2 variant key",
                        u.id
                    )));
                }
            }
            rows.push((vals, seg.source_parts.clone()));
        }
        let key_of = |vals: &[String]| -> Vec<String> {
            vals.iter()
                .map(|v| if v == "other" { "*".to_string() } else { v.clone() })
                .collect()
        };
        let mut seen: HashSet<String> = HashSet::new();
        for (vals, _) in &rows {
            let key = key_of(vals).join(" ");
            if seen.contains(&key) {
                return Err(perr(format!("unit {}: duplicate pgs:case {key:?}", u.id)));
            }
            seen.insert(key);
        }
        // The fallback variant (every selector *) goes last.
        if let Some(fb) = rows
            .iter()
            .position(|(vals, _)| vals.iter().all(|v| v == "other"))
        {
            if fb != rows.len() - 1 {
                let pair = rows.remove(fb);
                rows.push(pair);
            }
        }
        let mut lines: Vec<String> = selectors
            .iter()
            .map(|(kind, var)| format!(".input {{${var} {}}}", input_function(kind)))
            .collect();
        lines.push(format!(
            ".match {}",
            selectors
                .iter()
                .map(|(_, var)| format!("${var}"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
        for (vals, parts) in &rows {
            let ks = key_of(vals).join(" ");
            lines.push(format!(
                "{ks} {{{{{}}}}}",
                pattern_source(parts, losses, &u.id)
            ));
        }
        Ok(lines.join("\n"))
    }

    fn input_function(kind: &str) -> &'static str {
        match kind {
            "plural" => ":number",
            "ordinal" => ":number select=ordinal",
            _ => ":string",
        }
    }

    fn pattern_source(parts: &[Part], _losses: &mut Vec<Loss>, _where_: &str) -> String {
        let mut out = String::new();
        for part in parts {
            match part {
                Part::Ph(disp) => {
                    if disp.starts_with('{') {
                        out.push_str(disp);
                    } else {
                        out.push('{');
                        out.push_str(disp);
                        out.push('}');
                    }
                }
                Part::Text(text) => out.push_str(&mf2_text_escape(text)),
            }
        }
        out
    }

    fn mf2_text_escape(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '{' => out.push_str("\\{"),
                '}' => out.push_str("\\}"),
                _ => out.push(c),
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Public entry points.
// ---------------------------------------------------------------------------

/// Export message source to an XLIFF 2.2 document with the default
/// options (format `"ftl"`, `source_language` `"en"`, file id `"f1"`).
pub fn export(source: &str, format: &str) -> XResult<XliffResult> {
    export_with(
        source,
        &ExportOptions {
            format: format.to_string(),
            ..ExportOptions::default()
        },
    )
}

/// Export message source to an XLIFF 2.2 document with explicit
/// options (the reference `Rhoella::Xliff.export`).
pub fn export_with(source: &str, options: &ExportOptions) -> XResult<XliffResult> {
    let fmt = normalize_format(&options.format)?;
    let kinds = normalize_kinds(&options.kinds)?;
    let mut losses: Vec<Loss> = Vec::new();
    let (file_id, units, source_format) = match fmt {
        Format::Ftl => {
            let file_id = options.id.clone().unwrap_or_else(|| "f1".to_string());
            let units = ftl::export_units(source, &kinds, &mut losses)?;
            (file_id, units, "ftl")
        }
        Format::Mf2 => {
            let file_id = "f1".to_string();
            let unit_id = options.id.clone().unwrap_or_else(|| "m".to_string());
            let units = mf2_side::export_units(source, &kinds, &unit_id, &mut losses)?;
            (file_id, units, "mf2")
        }
    };
    let xml = writer::document(
        &units,
        &file_id,
        &options.source_language,
        options.target_language.as_deref(),
        options.original.as_deref(),
        source_format,
    )?;
    Ok(XliffResult {
        text: xml,
        format: "xliff".to_string(),
        id: Some(file_id),
        losses,
    })
}

/// Read an XLIFF 2.2 document back into message source, preferring a
/// segment's `<target>` when present (`translation: "source"` always
/// reads `<source>`).
pub fn import(xliff: &str, format: &str) -> XResult<XliffResult> {
    import_with(xliff, format, "target")
}

/// Read an XLIFF 2.2 document back into message source with an explicit
/// translation mode (`"target"` or `"source"`).
pub fn import_with(xliff: &str, format: &str, translation: &str) -> XResult<XliffResult> {
    let fmt = normalize_format(format)?;
    let mode = normalize_translation(translation)?;
    let doc = interp::document(xliff)?;
    let mut losses: Vec<Loss> = Vec::new();
    let mut formats: Vec<String> = Vec::new();
    for u in &doc.units {
        if let Some(f) = &u.format {
            if !formats.contains(f) {
                formats.push(f.clone());
            }
        }
    }
    if !formats.is_empty() && !formats.iter().any(|f| f == fmt.as_str()) {
        return Err(unerr(format!(
            "the XLIFF document was exported from {} source; import with format: :{} (cross-format import is not supported)",
            formats.join("/"),
            formats[0]
        )));
    }
    let units: Vec<ReadUnit> = doc
        .units
        .into_iter()
        .map(|u| ReadUnit {
            segments: u
                .segments
                .into_iter()
                .map(|seg| {
                    let parts = match mode {
                        Translation::Source => seg.source_parts.clone(),
                        Translation::Target => seg
                            .target_parts
                            .clone()
                            .unwrap_or_else(|| seg.source_parts.clone()),
                    };
                    ReadSegment {
                        id: seg.id,
                        case_values: seg.case_values,
                        source_parts: parts,
                        target_parts: None,
                    }
                })
                .collect(),
            id: u.id,
            notes: u.notes,
            switch: u.switch,
            format: u.format,
        })
        .collect();
    let text = match fmt {
        Format::Ftl => ftl::import_units(&units, &mut losses)?,
        Format::Mf2 => mf2_side::import_units(&units, &mut losses)?,
    };
    Ok(XliffResult {
        text,
        format: fmt.as_str().to_string(),
        id: None,
        losses,
    })
}

/// The canonical sign of a Fluent source: for each message its id, its
/// canonical value source (the reference `Xliff::Ftl.canonical_elements`),
/// and its canonical attribute sources; `None` when the source does not
/// parse. The round-trip sweep compares the sign before and after the
/// export/import pair.
pub fn canonical_signature(
    source: &str,
) -> Option<Vec<(String, Option<String>, Vec<(String, String)>)>> {
    let resource = crate::parse_resource(source);
    if !resource.errors.is_empty() {
        return None;
    }
    let messages: Vec<Message> = resource
        .messages
        .iter()
        .map(|message| crate::materialize_message(&resource.text, message, &resource.arena))
        .collect();
    let orders = ftl::cst_attribute_orders(source);
    let mut order_idx = 0usize;
    let mut out = Vec::new();
    for msg in &messages {
        let mut names: Vec<String> = Vec::new();
        while order_idx < orders.len() {
            let (cid, list) = &orders[order_idx];
            order_idx += 1;
            if cid == &msg.id {
                names = list.clone();
                break;
            }
        }
        let pattern = msg
            .pattern
            .as_ref()
            .map(|elements| ftl::canonical_elements(elements));
        let mut attrs: Vec<(String, String)> = Vec::new();
        for name in &names {
            if let Some(elements) = msg.attributes.get(name) {
                attrs.push((name.clone(), ftl::canonical_elements(elements)));
            }
        }
        out.push((msg.id.clone(), pattern, attrs));
    }
    Some(out)
}

/// The reference `Writer.attr_escape` (XML attribute-value escaping).
pub fn writer_attr_escape(s: &str) -> XResult<String> {
    writer::attr_escape(s)
}

/// The reference `Writer.text_escape` (XML text escaping).
pub fn writer_text_escape(s: &str) -> XResult<String> {
    writer::text_escape(s)
}
