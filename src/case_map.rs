//! Unicode 18.0.0 locale-aware case mapping (rhoella/rhoella#495,
//! rhoella/rhoella#496): the full case mappings of the Unicode Character
//! Database — the simple one-to-one mappings of UnicodeData.txt, the
//! unconditional and conditional entries of SpecialCasing.txt, and the
//! full case folding of CaseFolding.txt — read from the sealed
//! `casing.json` artifact (rhoella-cldr 0.2.58). The conditional rules
//! (Final_Sigma, After_Soft_Dotted, More_Above, Before_Dot, After_I,
//! Not_Before_Dot) read the Unicode properties from the sealed
//! `unicode-properties.json` artifact: Cased, Case_Ignorable, Soft_Dotted
//! and the canonical combining classes. No host upcase/lowercase or
//! normalizer is consulted: the tables are the data.
//!
//! Ported from the Ruby reference (`reference/ruby/rhoella/case_map.rb`).
//! The tables are shared Data-layer artifacts (`casing.json`,
//! `unicode-properties.json`); the parsed lookup tables live in the
//! Context layer ([`Tables`], built once per Context by
//! `cldr::case_tables` and cleared with the data source).

use serde_json::Value;

use crate::unicode_set::{ClassSet, Properties};
use crate::{FluentError, FxHashMap};

/// One of the four case-mapping kinds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Upper,
    Lower,
    Title,
    Fold,
}

fn parse_kind(kind: &str) -> Result<Kind, FluentError> {
    match kind {
        "upper" => Ok(Kind::Upper),
        "lower" => Ok(Kind::Lower),
        "title" => Ok(Kind::Title),
        "fold" => Ok(Kind::Fold),
        other => Err(FluentError::Argument(format!(
            "unknown case_map type {other:?} (types: upper, lower, title, fold)"
        ))),
    }
}

/// One SpecialCasing entry: the language tag and condition when present,
/// and the lower/title/upper mapping lists (an empty list is a deletion).
struct SpecialEntry {
    language: Option<String>,
    condition: Option<String>,
    lower: Vec<u32>,
    title: Vec<u32>,
    upper: Vec<u32>,
}

impl SpecialEntry {
    fn mapping(&self, kind: Kind) -> &[u32] {
        match kind {
            Kind::Upper => &self.upper,
            Kind::Lower | Kind::Fold => &self.lower,
            Kind::Title => &self.title,
        }
    }
}

/// The parsed casing tables (Context state): integer-keyed maps built
/// once per Context from the sealed artifacts.
pub(crate) struct Tables {
    simple_upper: FxHashMap<u32, u32>,
    simple_lower: FxHashMap<u32, u32>,
    simple_title: FxHashMap<u32, u32>,
    fold: FxHashMap<u32, Vec<u32>>,
    fold_turkic: FxHashMap<u32, Vec<u32>>,
    special: FxHashMap<u32, Vec<SpecialEntry>>,
    cased: ClassSet,
    case_ignorable: ClassSet,
    soft_dotted: ClassSet,
    /// The nonzero canonical combining classes, as lo-sorted
    /// `(lo, hi, ccc)` ranges.
    ccc: Vec<(u32, u32, u8)>,
}

fn hex_cp(token: &str) -> u32 {
    token
        .strip_prefix("U+")
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .unwrap_or_else(|| panic!("casing.json: bad code point token {token:?}"))
}

fn parse_simple(map: Option<&Value>) -> FxHashMap<u32, u32> {
    let mut out = FxHashMap::default();
    if let Some(obj) = map.and_then(Value::as_object) {
        for (from, to) in obj {
            if let Some(to) = to.as_str() {
                out.insert(hex_cp(from), hex_cp(to));
            }
        }
    }
    out
}

fn parse_fold(map: Option<&Value>) -> FxHashMap<u32, Vec<u32>> {
    let mut out = FxHashMap::default();
    if let Some(obj) = map.and_then(Value::as_object) {
        for (from, to) in obj {
            out.insert(hex_cp(from), parse_cps(Some(to)));
        }
    }
    out
}

fn parse_cps(value: Option<&Value>) -> Vec<u32> {
    value
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(hex_cp).collect())
        .unwrap_or_default()
}

fn parse_ranges(value: Option<&Value>) -> Vec<(u32, u32)> {
    let mut ranges = Vec::new();
    if let Some(items) = value.and_then(Value::as_array) {
        for item in items {
            let Some(pair) = item.as_array() else {
                continue;
            };
            let (Some(lo), Some(hi)) = (
                pair.first().and_then(Value::as_u64),
                pair.get(1).and_then(Value::as_u64),
            ) else {
                continue;
            };
            ranges.push((lo as u32, hi as u32));
        }
    }
    ranges
}

/// The nonzero combining-class ranges, lo-sorted (the classes partition
/// the code points).
fn build_ccc(value: Option<&Value>) -> Vec<(u32, u32, u8)> {
    let mut ranges: Vec<(u32, u32, u8)> = Vec::new();
    if let Some(classes) = value.and_then(Value::as_object) {
        for (class, list) in classes {
            let Ok(class) = class.parse::<u8>() else {
                continue;
            };
            if class == 0 {
                continue;
            }
            for (lo, hi) in parse_ranges(Some(list)) {
                ranges.push((lo, hi, class));
            }
        }
    }
    ranges.sort_by_key(|&(lo, _, _)| lo);
    ranges
}

impl Tables {
    pub(crate) fn new(casing: &Value, properties: &Value) -> Result<Tables, FluentError> {
        let simple_upper = parse_simple(casing.pointer("/simple/upper"));
        let simple_lower = parse_simple(casing.pointer("/simple/lower"));
        let simple_title = parse_simple(casing.pointer("/simple/title"));
        let fold = parse_fold(casing.pointer("/folding/default"));
        let fold_turkic = parse_fold(casing.pointer("/folding/turkic"));
        let mut special: FxHashMap<u32, Vec<SpecialEntry>> = FxHashMap::default();
        if let Some(entries) = casing.get("special").and_then(Value::as_array) {
            for entry in entries {
                let Some(code) = entry.get("code").and_then(Value::as_str) else {
                    continue;
                };
                special.entry(hex_cp(code)).or_default().push(SpecialEntry {
                    language: entry
                        .get("language")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    condition: entry
                        .get("condition")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    lower: parse_cps(entry.get("lower")),
                    title: parse_cps(entry.get("title")),
                    upper: parse_cps(entry.get("upper")),
                });
            }
        }
        // The reference's precedence order: language-tagged entries
        // before untagged, conditional before plain; then the language
        // and condition tokens.
        for list in special.values_mut() {
            list.sort_by_cached_key(|entry| {
                (
                    entry.language.is_none() as u8,
                    entry.condition.is_none() as u8,
                    entry.language.clone().unwrap_or_default(),
                    entry.condition.clone().unwrap_or_default(),
                )
            });
        }
        let mut props = Properties::new(properties)?;
        let cased = props.property("Cased", false)?;
        let case_ignorable = props.property("Case_Ignorable", false)?;
        let soft_dotted = props.property("Soft_Dotted", false)?;
        let ccc = build_ccc(properties.pointer("/properties/Canonical_Combining_Class"));
        Ok(Tables {
            simple_upper,
            simple_lower,
            simple_title,
            fold,
            fold_turkic,
            special,
            cased,
            case_ignorable,
            soft_dotted,
            ccc,
        })
    }

    fn cased(&self, cp: u32) -> bool {
        self.cased.member(cp)
    }

    fn case_ignorable(&self, cp: u32) -> bool {
        self.case_ignorable.member(cp)
    }

    fn soft_dotted(&self, cp: u32) -> bool {
        self.soft_dotted.member(cp)
    }

    /// The canonical combining class of a code point (0 when unlisted).
    fn ccc(&self, cp: u32) -> u8 {
        let ranges = &self.ccc;
        let index = ranges.partition_point(|&(start, _, _)| start <= cp);
        if index > 0 {
            let (_, end, value) = ranges[index - 1];
            if cp <= end {
                return value;
            }
        }
        0
    }
}

/// The language subtag of a locale (the first `-`/`_`-separated
/// subtag, borrowed from the locale), or None.
fn language_of(locale: &str) -> Option<&str> {
    let first = locale.split(['-', '_']).next().unwrap_or("");
    if first.is_empty() {
        None
    } else {
        Some(first)
    }
}

/// Whether a locale's language subtag is a SpecialCasing entry's
/// language. The entry languages are ASCII (`tr`, `az`, `lt`) and no
/// non-ASCII simple case mapping lowercases to their letters, so the
/// ASCII case-insensitive comparison is the reference's lowercased
/// `language_of` match without the allocation (rhoella-rs#174).
fn matches_language(lang: Option<&str>, entry: &str) -> bool {
    lang.is_some_and(|language| language.eq_ignore_ascii_case(entry))
}

/// Whether the language takes the Turkic dotted/dotless I entries
/// (`tr`, `az`).
fn is_turkic(lang: Option<&str>) -> bool {
    matches_language(lang, "tr") || matches_language(lang, "az")
}

/// Appends the char for a mapped code point (the replacement character
/// for anything a table cannot spell).
#[inline]
fn push_cp(out: &mut String, cp: u32) {
    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
}

/// Upper over pure-ASCII text under a non-Turkic language: the only
/// ASCII SpecialCasing entries are the Turkic i/I pairs (`tr`, `az`) and
/// the Lithuanian `More_Above` conditionals (they need a following
/// combining mark — impossible in ASCII), and the ASCII simple mappings
/// are the ASCII pairs themselves, so the bytes map without the tables.
fn ascii_upper(text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    for byte in &mut bytes {
        byte.make_ascii_uppercase();
    }
    String::from_utf8(bytes).expect("ASCII bytes are valid UTF-8")
}

/// Lower (and fold — the ASCII case folding is the ASCII lowercase) over
/// pure-ASCII text under a non-Turkic language.
fn ascii_lower(text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    for byte in &mut bytes {
        byte.make_ascii_lowercase();
    }
    String::from_utf8(bytes).expect("ASCII bytes are valid UTF-8")
}

/// Titlecasing over pure-ASCII text: the UAX #29 word boundaries arrive
/// as code point offsets (byte offsets for ASCII) and in each word the
/// first ASCII letter takes the title mapping (its uppercase) while
/// every other letter takes the lower mapping.
fn title_ascii(text: &str, bounds: &[usize]) -> String {
    let mut bytes = text.as_bytes().to_vec();
    for pair in bounds.windows(2) {
        let start = pair[0].min(bytes.len());
        let stop = pair[1].min(bytes.len());
        let mut first = true;
        for byte in &mut bytes[start..stop] {
            if byte.is_ascii_alphabetic() {
                if first {
                    byte.make_ascii_uppercase();
                    first = false;
                } else {
                    byte.make_ascii_lowercase();
                }
            }
        }
    }
    String::from_utf8(bytes).expect("ASCII bytes are valid UTF-8")
}

/// `Rhoella.case_map(text, locale, kind)` — kind `upper`, `lower`,
/// `title` or `fold` (an unknown kind is a `FluentError::Argument`); the
/// locale's language subtag selects the Turkic (`tr`, `az`) and
/// Lithuanian (`lt`) SpecialCasing entries. Titlecasing runs over the
/// engine's UAX #29 word boundaries.
pub fn case_map(text: &str, locale: &str, kind: &str) -> Result<String, FluentError> {
    let kind = parse_kind(kind)?;
    if text.is_empty() {
        return Ok(String::new());
    }
    // The tables are the data: the sealed package must be loaded even
    // when the ASCII fast path below never reads them.
    let tables = crate::cldr::case_tables()?;
    let lang = language_of(locale);
    let turkic = is_turkic(lang);
    // The ASCII fast path (rhoella-rs#174): pure-ASCII text under a
    // non-Turkic language is byte-level mapping — no code point vector,
    // no table lookups.
    if text.is_ascii() && !turkic {
        match kind {
            Kind::Upper => return Ok(ascii_upper(text)),
            Kind::Lower | Kind::Fold => return Ok(ascii_lower(text)),
            Kind::Title => {
                let bounds = crate::word_boundaries(text, None)?;
                return Ok(title_ascii(text, &bounds));
            }
        }
    }
    match kind {
        Kind::Fold => {
            let mut out = String::with_capacity(text.len());
            fold_into(&tables, text, turkic, &mut out);
            Ok(out)
        }
        Kind::Title => {
            let cps: Vec<u32> = text.chars().map(u32::from).collect();
            let bounds = crate::word_boundaries(text, None)?;
            let mut out = String::with_capacity(text.len() + 4);
            title_into(&tables, &cps, &bounds, lang, &mut out);
            Ok(out)
        }
        Kind::Upper | Kind::Lower => {
            let mut out = String::with_capacity(text.len() + 4);
            if text
                .chars()
                .any(|ch| tables.special.contains_key(&(ch as u32)))
            {
                let cps: Vec<u32> = text.chars().map(u32::from).collect();
                for (index, &cp) in cps.iter().enumerate() {
                    map_cp(&tables, cp, kind, index, &cps, lang, &mut out);
                }
            } else {
                // No code point in the text carries a SpecialCasing
                // entry: the simple per-code-point mapping alone — no
                // context vector and no lookahead.
                let simple = match kind {
                    Kind::Upper => &tables.simple_upper,
                    _ => &tables.simple_lower,
                };
                for ch in text.chars() {
                    match simple.get(&(ch as u32)) {
                        Some(&mapped) => push_cp(&mut out, mapped),
                        None => out.push(ch),
                    }
                }
            }
            Ok(out)
        }
    }
}

/// The mapping of one code point in context: the applicable SpecialCasing
/// entry (language- and condition-specific entries first), else the
/// simple mapping (title falling back to upper), else the code point
/// itself.
fn map_cp(
    tables: &Tables,
    cp: u32,
    kind: Kind,
    index: usize,
    cps: &[u32],
    lang: Option<&str>,
    out: &mut String,
) {
    if let Some(mapped) = select_special(tables, cp, kind, index, cps, lang) {
        for &mapped_cp in mapped {
            push_cp(out, mapped_cp);
        }
        return;
    }
    let mapped = match kind {
        Kind::Upper => tables.simple_upper.get(&cp).copied(),
        Kind::Lower => tables.simple_lower.get(&cp).copied(),
        Kind::Title => tables
            .simple_title
            .get(&cp)
            .or_else(|| tables.simple_upper.get(&cp))
            .copied(),
        Kind::Fold => None,
    };
    push_cp(out, mapped.unwrap_or(cp));
}

/// The applicable SpecialCasing mapping list for cp at index, or None.
fn select_special<'a>(
    tables: &'a Tables,
    cp: u32,
    kind: Kind,
    index: usize,
    cps: &[u32],
    lang: Option<&str>,
) -> Option<&'a [u32]> {
    let list = tables.special.get(&cp)?;
    for entry in list {
        if let Some(language) = &entry.language {
            if !matches_language(lang, language) {
                continue;
            }
        }
        if let Some(condition) = &entry.condition {
            if !condition_holds(tables, condition, index, cps) {
                continue;
            }
        }
        return Some(entry.mapping(kind));
    }
    None
}

/// The SpecialCasing conditions (Unicode Standard §3.13, Default Case
/// Algorithms).
fn condition_holds(tables: &Tables, condition: &str, index: usize, cps: &[u32]) -> bool {
    match condition {
        "Final_Sigma" => final_sigma(tables, index, cps),
        "After_Soft_Dotted" => {
            let j = previous_anchor(tables, index, cps);
            j >= 0 && tables.soft_dotted(cps[j as usize])
        }
        "More_Above" => {
            let k = next_anchor(tables, index, cps);
            k < cps.len() && tables.ccc(cps[k]) == 230
        }
        "Before_Dot" => before_dot(tables, index, cps),
        "After_I" => {
            let j = previous_anchor(tables, index, cps);
            j >= 0 && cps[j as usize] == 0x0049
        }
        "Not_Before_Dot" => !before_dot(tables, index, cps),
        _ => false,
    }
}

/// Final_Sigma: preceded by a cased letter and zero or more
/// case-ignorable characters, and not followed by zero or more
/// case-ignorable characters and a cased letter.
fn final_sigma(tables: &Tables, index: usize, cps: &[u32]) -> bool {
    let mut j = index as isize - 1;
    while j >= 0 && tables.case_ignorable(cps[j as usize]) {
        j -= 1;
    }
    if j < 0 || !tables.cased(cps[j as usize]) {
        return false;
    }
    let mut k = index + 1;
    while k < cps.len() && tables.case_ignorable(cps[k]) {
        k += 1;
    }
    !(k < cps.len() && tables.cased(cps[k]))
}

/// The index of the previous character with combining class 0 or 230
/// (the characters between may be removed), or -1.
fn previous_anchor(tables: &Tables, index: usize, cps: &[u32]) -> isize {
    let mut j = index as isize - 1;
    while j >= 0 {
        let class = tables.ccc(cps[j as usize]);
        if class == 0 || class == 230 {
            break;
        }
        j -= 1;
    }
    j
}

/// The index of the next character with combining class 0 or 230, or
/// cps.len().
fn next_anchor(tables: &Tables, index: usize, cps: &[u32]) -> usize {
    let mut k = index + 1;
    while k < cps.len() {
        let class = tables.ccc(cps[k]);
        if class == 0 || class == 230 {
            break;
        }
        k += 1;
    }
    k
}

fn before_dot(tables: &Tables, index: usize, cps: &[u32]) -> bool {
    let k = next_anchor(tables, index, cps);
    k < cps.len() && cps[k] == 0x0307
}

/// Titlecasing: per word (the engine's UAX #29 word boundaries), the
/// first cased code point takes its title mapping and every other code
/// point in the word its lower mapping; context conditions read the
/// original text.
fn title_into(
    tables: &Tables,
    cps: &[u32],
    bounds: &[usize],
    lang: Option<&str>,
    out: &mut String,
) {
    for pair in bounds.windows(2) {
        let start = pair[0].min(cps.len());
        let stop = pair[1].min(cps.len());
        if start >= stop {
            continue;
        }
        let first = (start..stop).find(|&index| tables.cased(cps[index]));
        for index in start..stop {
            let kind = if Some(index) == first {
                Kind::Title
            } else {
                Kind::Lower
            };
            map_cp(tables, cps[index], kind, index, cps, lang, out);
        }
    }
}

/// Full case folding (CaseFolding.txt C + F); the Turkic (T) entries
/// override for tr/az. Folding has no context: the text is walked
/// directly, one char at a time.
fn fold_into(tables: &Tables, text: &str, turkic: bool, out: &mut String) {
    for ch in text.chars() {
        let cp = ch as u32;
        if turkic {
            if let Some(mapped) = tables.fold_turkic.get(&cp) {
                for &mapped_cp in mapped {
                    push_cp(out, mapped_cp);
                }
                continue;
            }
        }
        if let Some(mapped) = tables.fold.get(&cp) {
            for &mapped_cp in mapped {
                push_cp(out, mapped_cp);
            }
        } else {
            out.push(ch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_tables() -> Tables {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/cldr-data");
        let load = |name: &str| -> Value {
            let text = std::fs::read_to_string(dir.join(name)).expect("fixture artifact");
            serde_json::from_str(&text).expect("fixture json")
        };
        Tables::new(&load("casing.json"), &load("unicode-properties.json")).expect("tables")
    }

    /// The table-driven mapping of a text — the reference the ASCII fast
    /// paths (rhoella-rs#174) must reproduce byte for byte.
    fn general(tables: &Tables, text: &str, locale: &str, kind: Kind) -> String {
        let lang = language_of(locale);
        let cps: Vec<u32> = text.chars().map(u32::from).collect();
        let mut out = String::new();
        match kind {
            Kind::Fold => fold_into(tables, text, is_turkic(lang), &mut out),
            _ => {
                for (index, &cp) in cps.iter().enumerate() {
                    map_cp(tables, cp, kind, index, &cps, lang, &mut out);
                }
            }
        }
        out
    }

    #[test]
    fn ascii_fast_paths_match_the_table_mapping() {
        let tables = fixture_tables();
        let texts = [
            "a",
            "Z",
            "hello world",
            "HELLO WORLD",
            "The Quick Brown Fox Jumps Over the Lazy Dog; 123!",
            "don't stop_believing, it's O'CLOCK",
            "mixed CASE with 9 digits & symbols: []{}<>",
            "\u{7f} ~ del and controls \t\r\n",
        ];
        for locale in ["en", "und", "lt", "EN-us", "lt_LT", "", "t", "trx"] {
            let lang = language_of(locale);
            assert!(!is_turkic(lang), "{locale} is not Turkic");
            for text in texts {
                assert_eq!(
                    ascii_upper(text),
                    general(&tables, text, locale, Kind::Upper),
                    "upper {locale} {text:?}"
                );
                assert_eq!(
                    ascii_lower(text),
                    general(&tables, text, locale, Kind::Lower),
                    "lower {locale} {text:?}"
                );
                assert_eq!(
                    ascii_lower(text),
                    general(&tables, text, locale, Kind::Fold),
                    "fold {locale} {text:?}"
                );
            }
        }
    }

    #[test]
    fn ascii_title_fast_path_matches_the_table_mapping() {
        let tables = fixture_tables();
        // Both implementations read the same boundary list: one word,
        // every byte, and word-start splits (the real UAX #29 boundary
        // lists arrive through `case_map` in the integration oracle).
        let texts = [
            "hello world",
            "HELLO WORLD",
            "don't STOP",
            "hello, WORLD! 123",
            "stop_believing it's 42",
        ];
        for locale in ["en", "und", "lt", "lt_LT"] {
            let lang = language_of(locale);
            for text in texts {
                let cps: Vec<u32> = text.chars().map(u32::from).collect();
                let bytes = text.len();
                let one_word = [0usize, bytes];
                let per_char: Vec<usize> = (0..=bytes).collect();
                let mut word_starts = vec![0usize];
                let mut offset = 0usize;
                for word in text.split(' ') {
                    offset += word.len() + 1;
                    word_starts.push(offset.min(bytes));
                }
                for bounds in [one_word.to_vec(), per_char, word_starts] {
                    let mut want = String::new();
                    title_into(&tables, &cps, &bounds, lang, &mut want);
                    assert_eq!(
                        title_ascii(text, &bounds),
                        want,
                        "title {locale} {text:?} {bounds:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn turkic_ascii_takes_the_table_path() {
        for locale in ["tr", "az", "TR", "tr_TR", "az-AZ", "tr-Latn", "AZ_az"] {
            assert!(is_turkic(language_of(locale)), "{locale} is Turkic");
        }
        for locale in ["en", "und", "lt", "t", "trx", "azb", ""] {
            assert!(!is_turkic(language_of(locale)), "{locale} is not Turkic");
        }
        assert_eq!(language_of("tr_TR"), Some("tr"));
        assert_eq!(language_of(""), None);
        assert_eq!(language_of("-x"), None);
    }
}
