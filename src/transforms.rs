//! CLDR transforms — transliteration by rule (rhoella/rhoella#445).
//!
//! Ported from the Ruby reference (`reference/ruby/rhoella/transforms.rb`):
//! evaluates the sealed CLDR 49 transform rules (`transforms.json`: all
//! 380 transforms with their verbatim tRule text, metadata and the alias
//! index) over the sealed Unicode property tables
//! (`unicode-properties.json`, UCD 18.0.0) — no ICU: the rules and the
//! properties are data.
//!
//! The rule notation (TR35 Part 2, Transform Rules Syntax; ICU's
//! `RuleBasedTransliterator` semantics): `;`-terminated statements —
//! global filters (`:: [set] ;`, directional `:: ([set]) ;`), transform
//! invocations (`:: Name ;`, `:: Name (Inverse) ;`, `:: (Name) ;`),
//! variable definitions (`$name = pattern ;`) and conversion rules
//! (`before { key } after → completed | revisit ;` with `→`/`←`/`↔` and
//! the ASCII `>`/`<`/`<>` forms; `|` cursor, `@` cursor offset,
//! `(...)` captures with `$1` references, possessive `?` `*` `+`,
//! `^`/`$` anchors, `&Name(...)` functions). Sets: `[ ... ]` union,
//! `&` intersection, `-` difference, ranges, nesting, `^` complement,
//! `[:name:]` / `\p{...}` / `\P{...}` property sets, `\uXXXX` /
//! `\UXXXXXXXX` / `\x{...}` / `\xHH` escapes, `$` as the aether U+FFFF,
//! `$var` variable sets and the `{abc}` string elements (a sequence
//! matched as one alternative, longest first beside the single code
//! points).
//!
//! Matching follows ICU: rules are tried in order at the current
//! position; the before context is matched right to left, the key and
//! the after context left to right; repetitions are possessive; after a
//! replacement the cursor moves to the `|` mark (or the end of the
//! result), clamped to the matched context; a run of text matching the
//! filter is scanned from its start while contexts see the whole text.
//!
//! A transform is *supported* when its rule text (both directions for a
//! bidirectional transform) compiles and every transform it invokes is
//! supported. The predefined operations are NFC/NFD/NFKC/NFKD, Lower,
//! Upper, Title, Null, Remove and the two ICU width builtins
//! Fullwidth-Halfwidth / Halfwidth-Fullwidth. 285 of the 380 baked
//! transforms are supported; the 95 unsupported ones are the chains to
//! transforms the package does not carry (the FONIPA/`-t-` language
//! transform targets, `Any-BreakInternal`, `Latin-ASCII`,
//! `Latin-NumericPinyin`). `Any-Title` (`Title`), the UnicodeSet string
//! elements, `\xHH` escapes, quoted backslashes and the width
//! special-inverse pair are implemented (rhoella#470).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

use crate::nfd;
use crate::norm;
use crate::unicode_set::{ClassSet, Properties};
use crate::FluentError;

/// The virtual character at the boundaries of the text (ICU's
/// "aether"): U+FFFF, a noncharacter that never appears in text.
pub(crate) const AETHER: u32 = 0xFFFF;

pub(crate) fn unsupported_transform(message: impl Into<String>) -> FluentError {
    FluentError::UnsupportedTransform(message.into())
}

pub(crate) fn unknown_transform(message: impl Into<String>) -> FluentError {
    FluentError::UnknownTransform(message.into())
}

/// Ruby's String#inspect for the ASCII-safe error messages.
pub(crate) fn inspect(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// --- predefined operations ---------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Predef {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
    Lower,
    Upper,
    Title,
    Null,
    Remove,
    FullwidthHalfwidth,
    HalfwidthFullwidth,
}

impl Predef {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Predef::Nfc => "NFC",
            Predef::Nfd => "NFD",
            Predef::Nfkc => "NFKC",
            Predef::Nfkd => "NFKD",
            Predef::Lower => "Lower",
            Predef::Upper => "Upper",
            Predef::Title => "Title",
            Predef::Null => "Null",
            Predef::Remove => "Remove",
            Predef::FullwidthHalfwidth => "Fullwidth-Halfwidth",
            Predef::HalfwidthFullwidth => "Halfwidth-Fullwidth",
        }
    }

    /// The special inverses (ICU's registered special inverse table).
    pub(crate) fn special_inverse(&self) -> Option<Predef> {
        match self {
            Predef::Nfc => Some(Predef::Nfd),
            Predef::Nfd => Some(Predef::Nfc),
            Predef::Nfkc => Some(Predef::Nfkd),
            Predef::Nfkd => Some(Predef::Nfkc),
            Predef::Lower => Some(Predef::Upper),
            Predef::Upper => Some(Predef::Lower),
            Predef::Null => Some(Predef::Null),
            Predef::Title => Some(Predef::Lower),
            Predef::FullwidthHalfwidth => Some(Predef::HalfwidthFullwidth),
            Predef::HalfwidthFullwidth => Some(Predef::FullwidthHalfwidth),
            Predef::Remove => None,
        }
    }
}

/// The predefined operation for a name (case-insensitive, with or
/// without the `Any-` prefix).
pub(crate) fn predef_op(name: &str) -> Option<Predef> {
    let lookup = |n: &str| match n {
        "nfc" => Some(Predef::Nfc),
        "nfd" => Some(Predef::Nfd),
        "nfkc" => Some(Predef::Nfkc),
        "nfkd" => Some(Predef::Nfkd),
        "lower" => Some(Predef::Lower),
        "upper" => Some(Predef::Upper),
        "title" => Some(Predef::Title),
        "null" => Some(Predef::Null),
        "remove" => Some(Predef::Remove),
        "fullwidth-halfwidth" => Some(Predef::FullwidthHalfwidth),
        "halfwidth-fullwidth" => Some(Predef::HalfwidthFullwidth),
        _ => None,
    };
    let lower = name.to_lowercase();
    if let Some(op) = lookup(&lower) {
        return Some(op);
    }
    if let Some(rest) = lower.strip_prefix("any-") {
        return lookup(rest);
    }
    None
}

// --- the catalogue index -------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct AliasEntry {
    pub(crate) transform: String,
    pub(crate) direction: String,
}

/// The transform catalogue index built from `transforms.json` (the
/// records, the alias index and its lowercase fold) and the Script value
/// aliases of `unicode-properties.json`: cached in the Context layer and
/// cleared with the data source.
pub(crate) struct Index {
    records: Vec<Value>,
    by_id: HashMap<String, usize>,
    aliases: HashMap<String, AliasEntry>,
    ci_aliases: HashMap<String, AliasEntry>,
    script_value_aliases: HashMap<String, String>,
}

impl Index {
    pub(crate) fn new(transforms: &Value, properties: &Value) -> Result<Index, FluentError> {
        let records: Vec<Value> = transforms
            .get("transforms")
            .and_then(Value::as_array)
            .ok_or_else(|| crate::cldr::cldr_error("transforms.json carries no transforms"))?
            .clone();
        let mut by_id = HashMap::new();
        for (idx, rec) in records.iter().enumerate() {
            if let Some(id) = rec.get("id").and_then(Value::as_str) {
                by_id.entry(id.to_string()).or_insert(idx);
            }
        }
        let mut aliases = HashMap::new();
        let mut ci_aliases = HashMap::new();
        if let Some(table) = transforms.get("aliases").and_then(Value::as_object) {
            for (key, entry) in table {
                let Some(transform) = entry.get("transform").and_then(Value::as_str) else {
                    continue;
                };
                let Some(direction) = entry.get("direction").and_then(Value::as_str) else {
                    continue;
                };
                let alias = AliasEntry {
                    transform: transform.to_string(),
                    direction: direction.to_string(),
                };
                ci_aliases
                    .entry(key.to_lowercase())
                    .or_insert_with(|| alias.clone());
                aliases.insert(key.clone(), alias);
            }
        }
        let mut script_value_aliases = HashMap::new();
        if let Some(table) = properties
            .get("value_aliases")
            .and_then(|v| v.get("Script"))
            .and_then(Value::as_object)
        {
            for (alias, value) in table {
                if let Some(canon) = value.as_str() {
                    script_value_aliases.insert(alias.clone(), canon.to_string());
                }
            }
        }
        Ok(Index {
            records,
            by_id,
            aliases,
            ci_aliases,
            script_value_aliases,
        })
    }

    pub(crate) fn records(&self) -> &[Value] {
        &self.records
    }

    pub(crate) fn rule_text(&self, id: &str) -> Option<&str> {
        let idx = *self.by_id.get(id)?;
        self.records[idx].get("rule").and_then(Value::as_str)
    }

    /// CLDR script-name aliases in an id: Hira-Latin → Hiragana-Latin,
    /// Hani-Latn → Han-Latin, Kana-Latin → Katakana-Latin.
    fn normalize_script_id(&self, key: &str) -> Option<String> {
        let (base, variant) = match key.split_once('/') {
            Some((base, variant)) => (base, Some(variant)),
            None => (key, None),
        };
        let parts: Vec<&str> = base.split('-').collect();
        if parts.is_empty() || parts.len() > 2 {
            return None;
        }
        if !parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphabetic()))
        {
            return None;
        }
        let norm: Vec<String> = parts
            .iter()
            .map(|p| {
                self.script_value_aliases
                    .get(*p)
                    .cloned()
                    .unwrap_or_else(|| p.to_string())
            })
            .collect();
        if norm.iter().map(String::as_str).eq(parts.iter().copied()) {
            return None;
        }
        let mut out = norm.join("-");
        if let Some(variant) = variant {
            out.push('/');
            out.push_str(variant);
        }
        Some(out)
    }

    pub(crate) fn alias_lookup(&self, key: &str) -> Option<AliasEntry> {
        if let Some(entry) = self.aliases.get(key) {
            return Some(entry.clone());
        }
        let norm = self.normalize_script_id(key);
        if let Some(n) = &norm {
            if let Some(entry) = self.aliases.get(n) {
                return Some(entry.clone());
            }
        }
        if let Some(entry) = self.ci_aliases.get(&key.to_lowercase()) {
            return Some(entry.clone());
        }
        match norm {
            Some(n) => self.ci_aliases.get(&n.to_lowercase()).cloned(),
            None => None,
        }
    }
}

/// The swapped source-target id of an inverse transform name
/// (`Latin-Cyrillic` → `Cyrillic-Latin`, keeping any `/variant`).
pub(crate) fn swap_id(name: &str) -> Option<String> {
    let (base, variant) = match name.split_once('/') {
        Some((base, variant)) => (base, Some(variant)),
        None => (name, None),
    };
    let parts: Vec<&str> = base.split('-').collect();
    if parts.len() != 2 {
        return None;
    }
    let mut swapped = format!("{}-{}", parts[1], parts[0]);
    if let Some(variant) = variant {
        swapped.push('/');
        swapped.push_str(variant);
    }
    Some(swapped)
}

// --- the match-side AST --------------------------------------------------------

/// A compiled UnicodeSet expression (rhoella#470): the code-point
/// ranges (a ClassSet) plus the UnicodeSet string elements — `{abc}`
/// in a rule set, a multi-code-point alternative. A CharSet matches one
/// of the string elements (longest first) or one code point from the
/// ranges; the set operators keep both parts.
#[derive(Clone, Debug)]
pub(crate) struct SetExpr {
    ranges: ClassSet,
    strings: Vec<Vec<u32>>,
}

impl SetExpr {
    fn new(ranges: ClassSet, strings: Vec<Vec<u32>>) -> SetExpr {
        let mut unique: Vec<Vec<u32>> = Vec::new();
        for s in strings {
            if !unique.contains(&s) {
                unique.push(s);
            }
        }
        // Longest first (a stable sort; equal lengths match the same
        // way whichever comes first).
        unique.sort_by(|a, b| b.len().cmp(&a.len()));
        SetExpr {
            ranges,
            strings: unique,
        }
    }

    fn of(set: ClassSet) -> SetExpr {
        SetExpr::new(set, Vec::new())
    }

    fn point(cp: u32) -> SetExpr {
        SetExpr::new(ClassSet::from_range(cp, cp), Vec::new())
    }

    fn empty() -> SetExpr {
        SetExpr::new(ClassSet::empty(), Vec::new())
    }

    fn union(&self, other: &SetExpr) -> SetExpr {
        let mut strings = self.strings.clone();
        strings.extend(other.strings.iter().cloned());
        SetExpr::new(self.ranges.union(&other.ranges), strings)
    }

    fn intersect(&self, other: &SetExpr) -> SetExpr {
        let strings: Vec<Vec<u32>> = self
            .strings
            .iter()
            .filter(|s| other.strings.contains(s))
            .cloned()
            .collect();
        SetExpr::new(self.ranges.intersect(&other.ranges), strings)
    }

    fn difference(&self, other: &SetExpr) -> SetExpr {
        let strings: Vec<Vec<u32>> = self
            .strings
            .iter()
            .filter(|s| !other.strings.contains(s))
            .cloned()
            .collect();
        SetExpr::new(self.ranges.difference(&other.ranges), strings)
    }

    fn complement(&self) -> SetExpr {
        SetExpr::new(self.ranges.complement(), self.strings.clone())
    }

    fn member(&self, cp: u32) -> bool {
        self.ranges.member(cp)
    }

    /// Match at `pos`, forward: the longest string element, else one
    /// code point from the ranges. Returns the new position.
    fn match_forward(&self, cps: &[u32], pos: usize) -> Option<usize> {
        let n = cps.len();
        for s in &self.strings {
            let len = s.len();
            if pos + len <= n && cps[pos..pos + len] == s[..] {
                return Some(pos + len);
            }
        }
        if pos < n && self.ranges.member(cps[pos]) {
            return Some(pos + 1);
        }
        None
    }

    /// Match before `pos`, backward (the string's last code point is at
    /// `pos - 1`): the longest string element, else one code point.
    fn match_backward(&self, cps: &[u32], pos: usize) -> Option<usize> {
        for s in &self.strings {
            let len = s.len();
            if pos >= len && cps[pos - len..pos] == s[..] {
                return Some(pos - len);
            }
        }
        if pos > 0 && self.ranges.member(cps[pos - 1]) {
            return Some(pos - 1);
        }
        None
    }
}

#[derive(Clone, Debug)]
enum Element {
    Lit(Vec<u32>),
    CharSet(SetExpr),
    Group {
        children: Vec<Element>,
        cap: usize,
    },
    Seq(Vec<Element>),
    Repeat {
        child: Box<Element>,
        min: usize,
        max: Option<usize>,
    },
    Ref(usize),
    Func {
        name: String,
        args: Vec<Element>,
    },
    VarRef,
}

fn element_label(el: &Element) -> &'static str {
    match el {
        Element::Lit(_) => "Lit",
        Element::CharSet(_) => "CharSet",
        Element::Group { .. } => "Group",
        Element::Seq(_) => "Seq",
        Element::Repeat { .. } => "Repeat",
        Element::Ref(_) => "Ref",
        Element::Func { .. } => "Func",
        Element::VarRef => "VarRef",
    }
}

#[derive(Clone, Debug)]
struct Half {
    elements: Vec<Element>,
    ante: Option<usize>,
    post: Option<usize>,
    cursor: Option<usize>,
    cursor_offset: i32,
    anchor_start: bool,
    anchor_end: bool,
}

#[derive(Clone, Debug)]
enum Unit {
    Cp(u32),
    Ref(usize),
    Func { name: String, args: Vec<Unit> },
}

#[derive(Clone, Debug)]
struct Rule {
    ante: Vec<Element>,
    key: Vec<Element>,
    post: Vec<Element>,
    units: Vec<Unit>,
    cursor_units: Option<usize>,
    cursor_offset: i32,
    anchor_start: bool,
    anchor_end: bool,
    max_caps: usize,
}

struct RuleMatch {
    ante_start: usize,
    key_end: usize,
    post_end: usize,
    caps: Vec<Option<(usize, usize)>>,
}

fn set_cap(caps: &mut Vec<Option<(usize, usize)>>, index: usize, value: Option<(usize, usize)>) {
    if index >= caps.len() {
        caps.resize(index + 1, None);
    }
    caps[index] = value;
}

impl Rule {
    fn matches(&self, cps: &[u32], pos: usize) -> Result<Option<RuleMatch>, FluentError> {
        let mut caps: Vec<Option<(usize, usize)>> = vec![None; self.max_caps + 1];
        let ante_start = if self.ante.is_empty() {
            pos
        } else {
            match backward(&self.ante, cps, pos, &mut caps)? {
                Some(start) => start,
                None => return Ok(None),
            }
        };
        if self.anchor_start && ante_start != 0 {
            return Ok(None);
        }
        let Some(key_end) = forward(&self.key, cps, pos, &mut caps, false)? else {
            return Ok(None);
        };
        let post_end = if self.post.is_empty() {
            key_end
        } else {
            match forward(&self.post, cps, key_end, &mut caps, true)? {
                Some(end) => end,
                None => return Ok(None),
            }
        };
        if self.anchor_end && post_end != cps.len() {
            return Ok(None);
        }
        Ok(Some(RuleMatch {
            ante_start,
            key_end,
            post_end,
            caps,
        }))
    }

    /// Replace the matched key at pos and return [new_pos, delta].
    fn apply(
        &self,
        cps: &mut Vec<u32>,
        pos: usize,
        m: &RuleMatch,
        host: &mut dyn TransformHost,
    ) -> Result<(usize, isize), FluentError> {
        let key_start = pos;
        let key_end = m.key_end;
        let (out, cursor_cp) = self.build_result(cps, m, host)?;
        let delta = out.len() as isize - (key_end - key_start) as isize;
        cps.splice(key_start..key_end, out.iter().copied());
        let new_start: isize = if self.cursor_offset == 0 {
            key_start as isize + cursor_cp.unwrap_or(out.len()) as isize
        } else {
            self.cursor_with_offset(cps, key_start, &out, cursor_cp)
        };
        let limit = cps.len() as isize;
        let upper = (m.post_end as isize + delta).min(limit);
        let clamped = new_start.min(upper).max(m.ante_start as isize);
        Ok((clamped.max(0) as usize, delta))
    }

    /// The expanded result: the code point array and the cursor position
    /// in code points (None when no `|`).
    fn build_result(
        &self,
        cps: &[u32],
        m: &RuleMatch,
        host: &mut dyn TransformHost,
    ) -> Result<(Vec<u32>, Option<usize>), FluentError> {
        let mut out: Vec<u32> = Vec::new();
        let mut cursor_cp: Option<usize> = None;
        for (idx, unit) in self.units.iter().enumerate() {
            if self.cursor_units == Some(idx) {
                cursor_cp = Some(out.len());
            }
            match unit {
                Unit::Cp(cp) => out.push(*cp),
                Unit::Ref(index) => {
                    if let Some(Some((start, end))) = m.caps.get(*index) {
                        out.extend_from_slice(&cps[*start..*end]);
                    }
                }
                Unit::Func { name, args } => {
                    let expanded = expand_units(cps, m, args);
                    let result = host.apply_function(name, expanded)?;
                    out.extend(result);
                }
            }
        }
        if let Some(cursor_units) = self.cursor_units {
            if cursor_units >= self.units.len() {
                cursor_cp = Some(out.len());
            }
        }
        Ok((out, cursor_cp))
    }

    /// The `@` cursor offset: the cursor position is measured in buffer
    /// units; a position before the output moves left of the key start,
    /// a position after it moves right of the replacement.
    fn cursor_with_offset(
        &self,
        cps: &[u32],
        key_start: usize,
        out: &[u32],
        cursor_cp: Option<usize>,
    ) -> isize {
        let units = self.units.len() as isize;
        let pos =
            self.cursor_units.unwrap_or(self.units.len()) as isize + self.cursor_offset as isize;
        if pos < 0 {
            let mut p = key_start as isize;
            let mut n = pos;
            while n < 0 && p > 0 {
                p -= 1;
                n += 1;
            }
            p + n
        } else if pos > units {
            let mut p = key_start as isize + out.len() as isize;
            let mut n = pos - units;
            while n > 0 && (p as usize) < cps.len() {
                p += 1;
                n -= 1;
            }
            p + n
        } else {
            key_start as isize + cursor_cp.unwrap_or(out.len()) as isize
        }
    }
}

fn expand_units(cps: &[u32], m: &RuleMatch, units: &[Unit]) -> Vec<u32> {
    let mut out = Vec::new();
    for unit in units {
        match unit {
            Unit::Cp(cp) => out.push(*cp),
            Unit::Ref(index) => {
                if let Some(Some((start, end))) = m.caps.get(*index) {
                    out.extend_from_slice(&cps[*start..*end]);
                }
            }
            Unit::Func { .. } => {}
        }
    }
    out
}

// --- the element matchers ------------------------------------------------------

fn forward(
    elements: &[Element],
    cps: &[u32],
    mut pos: usize,
    caps: &mut Vec<Option<(usize, usize)>>,
    ether: bool,
) -> Result<Option<usize>, FluentError> {
    for el in elements {
        match el {
            Element::Lit(literal) => {
                let len = literal.len();
                if pos + len > cps.len() || cps[pos..pos + len] != literal[..] {
                    return Ok(None);
                }
                pos += len;
            }
            Element::CharSet(set) => {
                if pos < cps.len() {
                    match set.match_forward(cps, pos) {
                        Some(npos) => pos = npos,
                        None => return Ok(None),
                    }
                } else if !(ether && set.member(AETHER)) {
                    return Ok(None);
                }
            }
            Element::Seq(children) => match forward(children, cps, pos, caps, ether)? {
                Some(end) => pos = end,
                None => return Ok(None),
            },
            Element::Group { children, cap } => {
                let start = pos;
                match forward(children, cps, pos, caps, ether)? {
                    Some(end) => pos = end,
                    None => return Ok(None),
                }
                set_cap(caps, *cap, Some((start, pos)));
            }
            Element::Repeat { child, min, max } => {
                let (end, ok) = repeat_forward(child, *min, *max, cps, pos, caps, ether)?;
                if !ok {
                    return Ok(None);
                }
                pos = end;
            }
            other => {
                return Err(unsupported_transform(format!(
                    "unexpected pattern element {}",
                    element_label(other)
                )))
            }
        }
    }
    Ok(Some(pos))
}

fn repeat_forward(
    child: &Element,
    min: usize,
    max: Option<usize>,
    cps: &[u32],
    mut pos: usize,
    caps: &mut Vec<Option<(usize, usize)>>,
    ether: bool,
) -> Result<(usize, bool), FluentError> {
    let mut count = 0usize;
    loop {
        if let Some(max) = max {
            if count >= max {
                break;
            }
        }
        let snapshot = caps.clone();
        let single = std::slice::from_ref(child);
        match forward(single, cps, pos, caps, ether)? {
            None => {
                *caps = snapshot;
                break;
            }
            Some(end) => {
                count += 1;
                if end == pos {
                    break;
                }
                pos = end;
            }
        }
    }
    Ok((pos, count >= min))
}

fn backward(
    elements: &[Element],
    cps: &[u32],
    mut pos: usize,
    caps: &mut Vec<Option<(usize, usize)>>,
) -> Result<Option<usize>, FluentError> {
    for el in elements.iter().rev() {
        match el {
            Element::Lit(literal) => {
                let len = literal.len();
                if pos < len || cps[pos - len..pos] != literal[..] {
                    return Ok(None);
                }
                pos -= len;
            }
            Element::CharSet(set) => {
                if pos > 0 {
                    match set.match_backward(cps, pos) {
                        Some(npos) => pos = npos,
                        None => return Ok(None),
                    }
                } else if !set.member(AETHER) {
                    return Ok(None);
                }
            }
            Element::Seq(children) => match backward(children, cps, pos, caps)? {
                Some(start) => pos = start,
                None => return Ok(None),
            },
            Element::Group { children, cap } => {
                let start = pos;
                match backward(children, cps, pos, caps)? {
                    Some(end) => pos = end,
                    None => return Ok(None),
                }
                set_cap(caps, *cap, Some((pos, start)));
            }
            Element::Repeat { child, min, max } => {
                let (start, ok) = repeat_backward(child, *min, *max, cps, pos, caps)?;
                if !ok {
                    return Ok(None);
                }
                pos = start;
            }
            other => {
                return Err(unsupported_transform(format!(
                    "unexpected pattern element {}",
                    element_label(other)
                )))
            }
        }
    }
    Ok(Some(pos))
}

fn repeat_backward(
    child: &Element,
    min: usize,
    max: Option<usize>,
    cps: &[u32],
    mut pos: usize,
    caps: &mut Vec<Option<(usize, usize)>>,
) -> Result<(usize, bool), FluentError> {
    let mut count = 0usize;
    loop {
        if let Some(max) = max {
            if count >= max {
                break;
            }
        }
        let snapshot = caps.clone();
        let single = std::slice::from_ref(child);
        match backward(single, cps, pos, caps)? {
            None => {
                *caps = snapshot;
                break;
            }
            Some(start) => {
                count += 1;
                if start == pos {
                    break;
                }
                pos = start;
            }
        }
    }
    Ok((pos, count >= min))
}

// --- steps and the compiled transform -----------------------------------------

pub(crate) enum InvokeTarget {
    Predef(Predef),
    Compiled(Arc<Compiled>),
}

enum Step {
    Group { rules: Vec<Rule> },
    Invoke(InvokeStep),
}

struct InvokeStep {
    target: InvokeTarget,
    filter: Option<ClassSet>,
}

impl InvokeStep {
    fn apply(
        &self,
        cps: &mut Vec<u32>,
        start: usize,
        limit: usize,
        host: &mut dyn TransformHost,
    ) -> Result<usize, FluentError> {
        if let Some(filter) = &self.filter {
            let mut pos = start;
            let mut limit = limit;
            loop {
                while pos < limit && !filter.member(cps[pos]) {
                    pos += 1;
                }
                let run_start = pos;
                while pos < limit && filter.member(cps[pos]) {
                    pos += 1;
                }
                let run_limit = pos;
                if run_start == run_limit {
                    break;
                }
                let new_limit = self.run(cps, run_start, run_limit, host)?;
                limit = (limit as isize + new_limit as isize - run_limit as isize) as usize;
                pos = new_limit;
            }
            Ok(limit)
        } else {
            self.run(cps, start, limit, host)
        }
    }

    fn run(
        &self,
        cps: &mut Vec<u32>,
        start: usize,
        limit: usize,
        host: &mut dyn TransformHost,
    ) -> Result<usize, FluentError> {
        match &self.target {
            InvokeTarget::Predef(op) => apply_predef(*op, cps, start, limit, host),
            InvokeTarget::Compiled(compiled) => compiled.apply_steps(cps, start, limit, host),
        }
    }
}

fn apply_group(
    rules: &[Rule],
    cps: &mut Vec<u32>,
    start: usize,
    limit: usize,
    host: &mut dyn TransformHost,
) -> Result<usize, FluentError> {
    let mut pos = start;
    let mut limit = limit;
    let mut budget = 16 * (cps.len() + 1) + 1024;
    while pos < limit && budget > 0 {
        budget -= 1;
        let mut matched = false;
        for rule in rules {
            let Some(m) = rule.matches(cps, pos)? else {
                continue;
            };
            let no_progress = m.key_end == pos
                && m.post_end == pos
                && rule.ante.is_empty()
                && rule.units.is_empty();
            if no_progress {
                continue;
            }
            let (new_pos, delta) = rule.apply(cps, pos, &m, host)?;
            limit = (limit as isize + delta) as usize;
            pos = new_pos;
            matched = true;
            break;
        }
        if !matched {
            pos += 1;
        }
    }
    Ok(limit)
}

/// The compiled form of one transform in one direction: the global
/// filter and the ordered steps.
pub(crate) struct Compiled {
    filter: Option<ClassSet>,
    steps: Vec<Step>,
}

impl Compiled {
    /// Transliterate a string and return the string.
    pub(crate) fn apply_text(
        &self,
        text: &str,
        host: &mut dyn TransformHost,
    ) -> Result<String, FluentError> {
        let mut cps: Vec<u32> = text.chars().map(|c| c as u32).collect();
        self.apply(&mut cps, host)?;
        Ok(cps_to_string(&cps))
    }

    /// Apply to a code point vector in place.
    pub(crate) fn apply(
        &self,
        cps: &mut Vec<u32>,
        host: &mut dyn TransformHost,
    ) -> Result<(), FluentError> {
        if let Some(filter) = &self.filter {
            let mut pos = 0usize;
            loop {
                let n = cps.len();
                while pos < n && !filter.member(cps[pos]) {
                    pos += 1;
                }
                let run_start = pos;
                while pos < n && filter.member(cps[pos]) {
                    pos += 1;
                }
                let run_limit = pos;
                if run_start == run_limit {
                    break;
                }
                pos = self.apply_steps(cps, run_start, run_limit, host)?;
            }
        } else {
            let len = cps.len();
            self.apply_steps(cps, 0, len, host)?;
        }
        Ok(())
    }

    pub(crate) fn apply_steps(
        &self,
        cps: &mut Vec<u32>,
        start: usize,
        mut limit: usize,
        host: &mut dyn TransformHost,
    ) -> Result<usize, FluentError> {
        for step in &self.steps {
            limit = match step {
                Step::Group { rules } => apply_group(rules, cps, start, limit, host)?,
                Step::Invoke(invoke) => invoke.apply(cps, start, limit, host)?,
            };
        }
        Ok(limit)
    }
}

pub(crate) fn cps_to_string(cps: &[u32]) -> String {
    cps.iter()
        .map(|&cp| char::from_u32(cp).unwrap_or('\u{FFFD}'))
        .collect()
}

// --- hosts ---------------------------------------------------------------------

/// The compile-time resolver: a `:: Name` (or `(Name)`) rule asks the
/// host to resolve the name to a predefined operation or a recursively
/// compiled transform.
pub(crate) trait CompileHost {
    fn step_for(&mut self, name: &str, inverse: bool) -> Result<InvokeTarget, String>;
}

/// The run-time host: the `&Name(...)` function application and the
/// derived composition table for NFC/NFKC.
pub(crate) trait TransformHost {
    fn apply_function(&mut self, name: &str, cps: Vec<u32>) -> Result<Vec<u32>, FluentError>;
    fn compose_table(&self) -> &norm::ComposeTable;
    /// Any-Title (rhoella#470): map cps[start..limit] with ICU's
    /// TitlecaseTransliterator semantics; cps[..start] is the preceding
    /// context that decides the starting mode. The Cased /
    /// Case_Ignorable properties come from the sealed package.
    fn titlecase(
        &mut self,
        cps: &[u32],
        start: usize,
        limit: usize,
    ) -> Result<Vec<u32>, FluentError>;
}

// --- the predefined operations -------------------------------------------------

fn halfwidth_table(compose: &norm::ComposeTable) -> Vec<(u32, Vec<u32>)> {
    let mut table: Vec<(u32, Vec<u32>)> = Vec::new();
    table.push((0x20, vec![0x3000]));
    for cp in 0x21..=0x7E {
        table.push((cp, vec![cp + 0xFEE0]));
    }
    let nfkc = |cp: u32| norm::nfkc_cps(&[cp], compose);
    for cp in 0xFF61..=0xFFDC {
        table.push((cp, nfkc(cp)));
    }
    for cp in 0xFFE8..=0xFFEE {
        table.push((cp, nfkc(cp)));
    }
    for (from, to) in [
        (0xA2u32, 0xFFE0u32),
        (0xA3, 0xFFE1),
        (0xA5, 0xFFE5),
        (0xA6, 0xFFE4),
        (0xAC, 0xFFE2),
        (0xAF, 0xFFE3),
        (0x20A9, 0xFFE6),
    ] {
        table.push((from, vec![to]));
    }
    table
}

fn halfwidth_to_fullwidth(slice: &[u32], compose: &norm::ComposeTable) -> Vec<u32> {
    let table = halfwidth_table(compose);
    let mut out: Vec<u32> = Vec::with_capacity(slice.len());
    for &cp in slice {
        let mapped: Vec<u32> = table
            .iter()
            .find(|(from, _)| *from == cp)
            .map(|(_, to)| to.clone())
            .unwrap_or_else(|| vec![cp]);
        for m in mapped {
            if (m == 0x3099 || m == 0x309A) && !out.is_empty() {
                if let Some(composite) = norm::kana_compose(*out.last().unwrap(), m) {
                    *out.last_mut().unwrap() = composite;
                    continue;
                }
            }
            out.push(m);
        }
    }
    out
}

fn fullwidth_to_halfwidth(slice: &[u32], compose: &norm::ComposeTable) -> Vec<u32> {
    let table = halfwidth_table(compose);
    let mut rev: HashMap<u32, u32> = HashMap::new();
    for (hw, full) in &table {
        if full.len() == 1 {
            rev.entry(full[0]).or_insert(*hw);
        }
    }
    let mut out: Vec<u32> = Vec::with_capacity(slice.len());
    for &cp in slice {
        if let Some(&r) = rev.get(&cp) {
            out.push(r);
        } else if (0x30A1..=0x30FA).contains(&cp) {
            let mut expansion: Vec<u32> = Vec::new();
            nfd::decompose_into(cp, &mut expansion);
            if expansion.len() > 1 && expansion.iter().all(|x| rev.contains_key(x)) {
                for x in expansion {
                    out.push(rev[&x]);
                }
            } else {
                out.push(cp);
            }
        } else {
            out.push(cp);
        }
    }
    out
}

/// Apply a predefined operation to cps[start..limit]; returns the new
/// limit.
pub(crate) fn apply_predef(
    op: Predef,
    cps: &mut Vec<u32>,
    start: usize,
    limit: usize,
    host: &mut dyn TransformHost,
) -> Result<usize, FluentError> {
    let slice: Vec<u32> = cps[start..limit].to_vec();
    let out: Vec<u32> = match op {
        Predef::Null => return Ok(start + slice.len()),
        Predef::Remove => Vec::new(),
        Predef::FullwidthHalfwidth => fullwidth_to_halfwidth(&slice, host.compose_table()),
        Predef::HalfwidthFullwidth => halfwidth_to_fullwidth(&slice, host.compose_table()),
        Predef::Nfc => norm::nfc_cps(&slice, host.compose_table()),
        Predef::Nfd => norm::nfd_cps(&slice),
        Predef::Nfkc => norm::nfkc_cps(&slice, host.compose_table()),
        Predef::Nfkd => norm::nfkd_cps(&slice),
        Predef::Lower => {
            let text = cps_to_string(&slice);
            text.to_lowercase().chars().map(|c| c as u32).collect()
        }
        Predef::Upper => {
            let text = cps_to_string(&slice);
            text.to_uppercase().chars().map(|c| c as u32).collect()
        }
        Predef::Title => host.titlecase(cps, start, limit)?,
    };
    cps.splice(start..limit, out.iter().copied());
    Ok(start + out.len())
}

/// Any-Title (ICU's TitlecaseTransliterator, rhoella#470): the first
/// cased character of each word is titlecased and the rest of the word
/// lowercased; a word starts at the start of the run or after an
/// uncased, non-case-ignorable character (case-ignorable characters are
/// copied unchanged and keep the mode); the preceding context of the
/// run decides the starting mode (`cased case-ignorable*` → lowercase
/// mode). Ported from the Ruby reference (`titlecase_cps`).
pub(crate) fn titlecase_cps(
    cps: &[u32],
    start: usize,
    limit: usize,
    cased: &ClassSet,
    ignorable: &ClassSet,
) -> Vec<u32> {
    let mut do_title = true;
    let mut i = start as isize - 1;
    while i >= 0 {
        let cp = cps[i as usize];
        if cased.member(cp) {
            do_title = false;
            break;
        } else if !ignorable.member(cp) {
            break;
        }
        i -= 1;
    }

    let mut out: Vec<u32> = Vec::new();
    let mut k = start;
    while k < limit {
        let cp = cps[k];
        k += 1;
        let is_cased = cased.member(cp);
        if !is_cased && ignorable.member(cp) {
            out.push(cp);
            continue;
        }
        if do_title {
            case_map_title(cp, &mut out);
        } else {
            case_map_lower(cp, &mut out);
        }
        do_title = !is_cased;
    }
    out
}

/// One code point's full titlecase mapping (the Ruby reference's
/// `ch.capitalize`): the Unicode titlecase mapping — Rust's full
/// uppercase mapping beside the titlecase exceptions (the digraphs,
/// the Greek ypogegrammeni forms, ß → Ss, the ligatures, ...).
fn case_map_title(cp: u32, out: &mut Vec<u32>) {
    if let Ok(idx) = TITLE_EXCEPTIONS.binary_search_by_key(&cp, |(c, _)| *c) {
        out.extend_from_slice(TITLE_EXCEPTIONS[idx].1);
        return;
    }
    match char::from_u32(cp) {
        Some(ch) => out.extend(ch.to_uppercase().map(|c| c as u32)),
        None => out.push(cp),
    }
}

/// One code point's full lowercase mapping (Rust's `to_lowercase`
/// equals the Ruby reference's `ch.downcase` for every code point).
fn case_map_lower(cp: u32, out: &mut Vec<u32>) {
    match char::from_u32(cp) {
        Some(ch) => out.extend(ch.to_lowercase().map(|c| c as u32)),
        None => out.push(cp),
    }
}

/// The code points whose Unicode titlecase mapping differs from the
/// full uppercase mapping (generated from the Ruby reference's
/// `ch.capitalize` over every code point — 181 entries).
const TITLE_EXCEPTIONS: &[(u32, &[u32])] = &[
    (0x00DF, &[0x0053, 0x0073]),
    (0x01C4, &[0x01C5]),
    (0x01C5, &[0x01C5]),
    (0x01C6, &[0x01C5]),
    (0x01C7, &[0x01C8]),
    (0x01C8, &[0x01C8]),
    (0x01C9, &[0x01C8]),
    (0x01CA, &[0x01CB]),
    (0x01CB, &[0x01CB]),
    (0x01CC, &[0x01CB]),
    (0x01F1, &[0x01F2]),
    (0x01F2, &[0x01F2]),
    (0x01F3, &[0x01F2]),
    (0x0587, &[0x0535, 0x0582]),
    (0x10D0, &[0x10D0]),
    (0x10D1, &[0x10D1]),
    (0x10D2, &[0x10D2]),
    (0x10D3, &[0x10D3]),
    (0x10D4, &[0x10D4]),
    (0x10D5, &[0x10D5]),
    (0x10D6, &[0x10D6]),
    (0x10D7, &[0x10D7]),
    (0x10D8, &[0x10D8]),
    (0x10D9, &[0x10D9]),
    (0x10DA, &[0x10DA]),
    (0x10DB, &[0x10DB]),
    (0x10DC, &[0x10DC]),
    (0x10DD, &[0x10DD]),
    (0x10DE, &[0x10DE]),
    (0x10DF, &[0x10DF]),
    (0x10E0, &[0x10E0]),
    (0x10E1, &[0x10E1]),
    (0x10E2, &[0x10E2]),
    (0x10E3, &[0x10E3]),
    (0x10E4, &[0x10E4]),
    (0x10E5, &[0x10E5]),
    (0x10E6, &[0x10E6]),
    (0x10E7, &[0x10E7]),
    (0x10E8, &[0x10E8]),
    (0x10E9, &[0x10E9]),
    (0x10EA, &[0x10EA]),
    (0x10EB, &[0x10EB]),
    (0x10EC, &[0x10EC]),
    (0x10ED, &[0x10ED]),
    (0x10EE, &[0x10EE]),
    (0x10EF, &[0x10EF]),
    (0x10F0, &[0x10F0]),
    (0x10F1, &[0x10F1]),
    (0x10F2, &[0x10F2]),
    (0x10F3, &[0x10F3]),
    (0x10F4, &[0x10F4]),
    (0x10F5, &[0x10F5]),
    (0x10F6, &[0x10F6]),
    (0x10F7, &[0x10F7]),
    (0x10F8, &[0x10F8]),
    (0x10F9, &[0x10F9]),
    (0x10FA, &[0x10FA]),
    (0x10FD, &[0x10FD]),
    (0x10FE, &[0x10FE]),
    (0x10FF, &[0x10FF]),
    (0x1C90, &[0x10D0]),
    (0x1C91, &[0x10D1]),
    (0x1C92, &[0x10D2]),
    (0x1C93, &[0x10D3]),
    (0x1C94, &[0x10D4]),
    (0x1C95, &[0x10D5]),
    (0x1C96, &[0x10D6]),
    (0x1C97, &[0x10D7]),
    (0x1C98, &[0x10D8]),
    (0x1C99, &[0x10D9]),
    (0x1C9A, &[0x10DA]),
    (0x1C9B, &[0x10DB]),
    (0x1C9C, &[0x10DC]),
    (0x1C9D, &[0x10DD]),
    (0x1C9E, &[0x10DE]),
    (0x1C9F, &[0x10DF]),
    (0x1CA0, &[0x10E0]),
    (0x1CA1, &[0x10E1]),
    (0x1CA2, &[0x10E2]),
    (0x1CA3, &[0x10E3]),
    (0x1CA4, &[0x10E4]),
    (0x1CA5, &[0x10E5]),
    (0x1CA6, &[0x10E6]),
    (0x1CA7, &[0x10E7]),
    (0x1CA8, &[0x10E8]),
    (0x1CA9, &[0x10E9]),
    (0x1CAA, &[0x10EA]),
    (0x1CAB, &[0x10EB]),
    (0x1CAC, &[0x10EC]),
    (0x1CAD, &[0x10ED]),
    (0x1CAE, &[0x10EE]),
    (0x1CAF, &[0x10EF]),
    (0x1CB0, &[0x10F0]),
    (0x1CB1, &[0x10F1]),
    (0x1CB2, &[0x10F2]),
    (0x1CB3, &[0x10F3]),
    (0x1CB4, &[0x10F4]),
    (0x1CB5, &[0x10F5]),
    (0x1CB6, &[0x10F6]),
    (0x1CB7, &[0x10F7]),
    (0x1CB8, &[0x10F8]),
    (0x1CB9, &[0x10F9]),
    (0x1CBA, &[0x10FA]),
    (0x1CBD, &[0x10FD]),
    (0x1CBE, &[0x10FE]),
    (0x1CBF, &[0x10FF]),
    (0x1F80, &[0x1F88]),
    (0x1F81, &[0x1F89]),
    (0x1F82, &[0x1F8A]),
    (0x1F83, &[0x1F8B]),
    (0x1F84, &[0x1F8C]),
    (0x1F85, &[0x1F8D]),
    (0x1F86, &[0x1F8E]),
    (0x1F87, &[0x1F8F]),
    (0x1F88, &[0x1F88]),
    (0x1F89, &[0x1F89]),
    (0x1F8A, &[0x1F8A]),
    (0x1F8B, &[0x1F8B]),
    (0x1F8C, &[0x1F8C]),
    (0x1F8D, &[0x1F8D]),
    (0x1F8E, &[0x1F8E]),
    (0x1F8F, &[0x1F8F]),
    (0x1F90, &[0x1F98]),
    (0x1F91, &[0x1F99]),
    (0x1F92, &[0x1F9A]),
    (0x1F93, &[0x1F9B]),
    (0x1F94, &[0x1F9C]),
    (0x1F95, &[0x1F9D]),
    (0x1F96, &[0x1F9E]),
    (0x1F97, &[0x1F9F]),
    (0x1F98, &[0x1F98]),
    (0x1F99, &[0x1F99]),
    (0x1F9A, &[0x1F9A]),
    (0x1F9B, &[0x1F9B]),
    (0x1F9C, &[0x1F9C]),
    (0x1F9D, &[0x1F9D]),
    (0x1F9E, &[0x1F9E]),
    (0x1F9F, &[0x1F9F]),
    (0x1FA0, &[0x1FA8]),
    (0x1FA1, &[0x1FA9]),
    (0x1FA2, &[0x1FAA]),
    (0x1FA3, &[0x1FAB]),
    (0x1FA4, &[0x1FAC]),
    (0x1FA5, &[0x1FAD]),
    (0x1FA6, &[0x1FAE]),
    (0x1FA7, &[0x1FAF]),
    (0x1FA8, &[0x1FA8]),
    (0x1FA9, &[0x1FA9]),
    (0x1FAA, &[0x1FAA]),
    (0x1FAB, &[0x1FAB]),
    (0x1FAC, &[0x1FAC]),
    (0x1FAD, &[0x1FAD]),
    (0x1FAE, &[0x1FAE]),
    (0x1FAF, &[0x1FAF]),
    (0x1FB2, &[0x1FBA, 0x0345]),
    (0x1FB3, &[0x1FBC]),
    (0x1FB4, &[0x0386, 0x0345]),
    (0x1FB7, &[0x0391, 0x0342, 0x0345]),
    (0x1FBC, &[0x1FBC]),
    (0x1FC2, &[0x1FCA, 0x0345]),
    (0x1FC3, &[0x1FCC]),
    (0x1FC4, &[0x0389, 0x0345]),
    (0x1FC7, &[0x0397, 0x0342, 0x0345]),
    (0x1FCC, &[0x1FCC]),
    (0x1FF2, &[0x1FFA, 0x0345]),
    (0x1FF3, &[0x1FFC]),
    (0x1FF4, &[0x038F, 0x0345]),
    (0x1FF7, &[0x03A9, 0x0342, 0x0345]),
    (0x1FFC, &[0x1FFC]),
    (0xFB00, &[0x0046, 0x0066]),
    (0xFB01, &[0x0046, 0x0069]),
    (0xFB02, &[0x0046, 0x006C]),
    (0xFB03, &[0x0046, 0x0066, 0x0069]),
    (0xFB04, &[0x0046, 0x0066, 0x006C]),
    (0xFB05, &[0x0053, 0x0074]),
    (0xFB06, &[0x0053, 0x0074]),
    (0xFB13, &[0x0544, 0x0576]),
    (0xFB14, &[0x0544, 0x0565]),
    (0xFB15, &[0x0544, 0x056B]),
    (0xFB16, &[0x054E, 0x0576]),
    (0xFB17, &[0x0544, 0x056D]),
];

// --- character utilities -------------------------------------------------------

fn ws(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t'
            | '\n'
            | '\r'
            | '\u{0C}'
            | '\u{0B}'
            | '\u{85}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

fn name_start(c: Option<char>) -> bool {
    c.map(|ch| ch.is_alphabetic()).unwrap_or(false)
}

fn name_char(c: Option<char>) -> bool {
    c.map(|ch| ch.is_alphabetic() || ch.is_numeric() || ch == '_')
        .unwrap_or(false)
}

/// A transform-ID name at chars[i]: identifier characters with optional
/// `-` / `/` separators (Hiragana-Katakana, Latin-Greek/UNGEGN).
fn scan_name(chars: &[char], i: usize) -> Option<String> {
    if !name_start(chars.get(i).copied()) {
        return None;
    }
    let mut j = i + 1;
    while name_char(chars.get(j).copied()) {
        j += 1;
    }
    loop {
        let sep = chars.get(j).copied();
        if sep != Some('-') && sep != Some('/') {
            break;
        }
        if !name_char(chars.get(j + 1).copied()) {
            break;
        }
        j += 2;
        while name_char(chars.get(j).copied()) {
            j += 1;
        }
    }
    Some(chars[i..j].iter().collect())
}

// --- escapes and quotes --------------------------------------------------------

fn is_hex(c: char) -> bool {
    c.is_ascii_hexdigit()
}

/// Reads a `\`-escape at chars[*pos]; advances *pos past it.
fn read_escape(chars: &[char], pos: &mut usize) -> Result<u32, FluentError> {
    let c = *chars
        .get(*pos + 1)
        .ok_or_else(|| unsupported_transform("trailing backslash"))?;
    match c {
        'u' => {
            let hex: String = chars.iter().skip(*pos + 2).take(4).collect();
            if hex.chars().count() != 4 || !hex.chars().all(is_hex) {
                return Err(unsupported_transform("bad \\u escape"));
            }
            *pos += 6;
            u32::from_str_radix(&hex, 16).map_err(|_| unsupported_transform("bad \\u escape"))
        }
        'U' => {
            let hex: String = chars.iter().skip(*pos + 2).take(8).collect();
            if hex.chars().count() != 8 || !hex.chars().all(is_hex) {
                return Err(unsupported_transform("bad \\U escape"));
            }
            *pos += 10;
            u32::from_str_radix(&hex, 16).map_err(|_| unsupported_transform("bad \\U escape"))
        }
        'x' => {
            if chars.get(*pos + 2) != Some(&'{') {
                // The two-digit form, \xHH (rhoella#470).
                let hex: String = chars.iter().skip(*pos + 2).take(2).collect();
                if hex.chars().count() != 2 || !hex.chars().all(is_hex) {
                    return Err(unsupported_transform("bad \\x escape"));
                }
                *pos += 4;
                return u32::from_str_radix(&hex, 16)
                    .map_err(|_| unsupported_transform("bad \\x escape"));
            }
            let mut j = *pos + 3;
            let mut hex = String::new();
            while let Some(&ch) = chars.get(j) {
                if ch == '}' {
                    break;
                }
                hex.push(ch);
                j += 1;
            }
            if chars.get(j) != Some(&'}')
                || hex.is_empty()
                || hex.chars().count() > 6
                || !hex.chars().all(is_hex)
            {
                return Err(unsupported_transform("bad \\x escape"));
            }
            *pos = j + 1;
            u32::from_str_radix(&hex, 16).map_err(|_| unsupported_transform("bad \\x escape"))
        }
        'c' => {
            let ch = *chars
                .get(*pos + 2)
                .ok_or_else(|| unsupported_transform("bad \\c escape"))?;
            *pos += 3;
            Ok(ch.to_ascii_uppercase() as u32 - 64)
        }
        't' => {
            *pos += 2;
            Ok(0x09)
        }
        'n' => {
            *pos += 2;
            Ok(0x0A)
        }
        'r' => {
            *pos += 2;
            Ok(0x0D)
        }
        other => {
            *pos += 2;
            Ok(other as u32)
        }
    }
}

fn read_quoted(chars: &[char], i: usize) -> Result<(String, usize), FluentError> {
    if chars.get(i + 1) == Some(&'\'') {
        return Ok(("'".to_string(), i + 2));
    }
    let mut out = String::new();
    let mut j = i + 1;
    let n = chars.len();
    loop {
        let mut k = j;
        while k < n && chars[k] != '\'' {
            k += 1;
        }
        if k >= n {
            return Err(unsupported_transform("unterminated quote"));
        }
        out.extend(&chars[j..k]);
        if chars.get(k + 1) == Some(&'\'') {
            out.push('\'');
            j = k + 2;
        } else {
            return Ok((out, k + 1));
        }
    }
}

// --- UnicodeSet expressions in rule text ---------------------------------------

/// The character set of a variable's elements (when a `$var` is used
/// inside a set): a SetExpr carrying the string elements too
/// (rhoella#470).
fn char_set_of(elements: &[Element]) -> Result<SetExpr, FluentError> {
    let mut acc = SetExpr::empty();
    for el in elements {
        match el {
            Element::Lit(cps) => {
                if cps.len() == 1 {
                    acc = acc.union(&SetExpr::point(cps[0]));
                } else {
                    return Err(unsupported_transform(
                        "a multi-character variable cannot be used inside a set",
                    ));
                }
            }
            Element::CharSet(set) => acc = acc.union(set),
            Element::Seq(children) => acc = acc.union(&char_set_of(children)?),
            Element::Group { children, .. } => acc = acc.union(&char_set_of(children)?),
            Element::Repeat { child, .. } => {
                acc = acc.union(&char_set_of(std::slice::from_ref(child))?)
            }
            _ => {
                return Err(unsupported_transform(
                    "a variable of this shape cannot be used inside a set",
                ))
            }
        }
    }
    Ok(acc)
}

struct SetReader<'a, 'p, 'v> {
    chars: &'a [char],
    pos: usize,
    props: &'a mut Properties<'p>,
    variables: Option<&'v HashMap<String, Vec<Element>>>,
}

impl<'a, 'p, 'v> SetReader<'a, 'p, 'v> {
    /// Parse `[ ... ]` at pos; returns (set, end_pos).
    fn parse_bracket(&mut self) -> Result<(SetExpr, usize), FluentError> {
        if self.chars.get(self.pos) != Some(&'[') {
            return Err(unsupported_transform("expected ["));
        }
        if self.chars.get(self.pos + 1) == Some(&':') {
            return self.parse_posix();
        }
        self.pos += 1;
        let mut negate = false;
        if self.chars.get(self.pos) == Some(&'^') {
            negate = true;
            self.pos += 1;
        }
        let mut set = self.parse_content(']')?;
        if self.chars.get(self.pos) != Some(&']') {
            return Err(unsupported_transform("unterminated UnicodeSet"));
        }
        self.pos += 1;
        if negate {
            set = set.complement();
        }
        Ok((set, self.pos))
    }

    /// Parse `[:name:]` at pos; returns (set, end_pos).
    fn parse_posix(&mut self) -> Result<(SetExpr, usize), FluentError> {
        let save = self.pos;
        self.pos += 1;
        if self.chars.get(self.pos) != Some(&':') {
            return Err(unsupported_transform("bad property set"));
        }
        self.pos += 1;
        self.skip_ws();
        let mut negate = false;
        if self.chars.get(self.pos) == Some(&'^') {
            negate = true;
            self.pos += 1;
        }
        let mut name = String::new();
        while let Some(&c) = self.chars.get(self.pos) {
            if c == ':' && self.chars.get(self.pos + 1) == Some(&']') {
                self.pos += 2;
                let set = self.props.property(name.trim(), negate)?;
                return Ok((SetExpr::of(set), self.pos));
            }
            name.push(c);
            self.pos += 1;
        }
        self.pos = save;
        Err(unsupported_transform("unterminated property set"))
    }

    /// Parse `\p{...}` / `\P{...}` at pos; returns (set, end_pos).
    fn parse_property_escape(&mut self) -> Result<(SetExpr, usize), FluentError> {
        if self.chars.get(self.pos) != Some(&'\\')
            || !matches!(self.chars.get(self.pos + 1), Some('p') | Some('P'))
            || self.chars.get(self.pos + 2) != Some(&'{')
        {
            return Err(unsupported_transform("bad property escape"));
        }
        let negate = self.chars.get(self.pos + 1) == Some(&'P');
        self.pos += 3;
        let mut name = String::new();
        while let Some(&c) = self.chars.get(self.pos) {
            if c == '}' {
                self.pos += 1;
                let set = self.props.property(name.trim(), negate)?;
                return Ok((SetExpr::of(set), self.pos));
            }
            name.push(c);
            self.pos += 1;
        }
        Err(unsupported_transform("unterminated property escape"))
    }

    fn parse_content(&mut self, stop: char) -> Result<SetExpr, FluentError> {
        // Accumulate the plain union as raw ranges (a ClassSet normalize
        // per item would be quadratic on the big Han sets); materialize
        // a SetExpr only for the set operators. String elements
        // (`{abc}`) collect beside the ranges (rhoella#470).
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        let mut strings: Vec<Vec<u32>> = Vec::new();
        let mut pending: Option<u32> = None;
        loop {
            self.skip_ws();
            let Some(&c) = self.chars.get(self.pos) else {
                break;
            };
            if c == stop {
                break;
            }
            match c {
                '&' => {
                    self.pos += 1;
                    let rhs = self.parse_chunk(stop)?;
                    let cur = SetExpr::new(
                        ClassSet::new(std::mem::take(&mut ranges)),
                        std::mem::take(&mut strings),
                    )
                    .intersect(&rhs);
                    ranges = cur.ranges.ranges.clone();
                    strings = cur.strings.clone();
                    pending = None;
                }
                '-' => {
                    if pending.is_none() && ranges.is_empty() && strings.is_empty() {
                        ranges.push((0x2D, 0x2D));
                        self.pos += 1;
                        continue;
                    }
                    let save = self.pos;
                    self.pos += 1;
                    self.skip_ws();
                    if pending.is_some() && self.peek_single_char(stop) {
                        if let Some(c2) = self.read_char_item()? {
                            let p = pending.take().unwrap();
                            let (lo, hi) = if p <= c2 { (p, c2) } else { (c2, p) };
                            ranges.push((lo, hi));
                            continue;
                        }
                    }
                    self.pos = save + 1;
                    self.skip_ws();
                    if self.pos >= self.chars.len() || self.chars.get(self.pos) == Some(&stop) {
                        ranges.push((0x2D, 0x2D));
                        continue;
                    }
                    let rhs = self.parse_chunk(stop)?;
                    let cur = SetExpr::new(
                        ClassSet::new(std::mem::take(&mut ranges)),
                        std::mem::take(&mut strings),
                    )
                    .difference(&rhs);
                    ranges = cur.ranges.ranges.clone();
                    strings = cur.strings.clone();
                    pending = None;
                }
                _ => {
                    let (set, single) = self.parse_item()?;
                    ranges.extend_from_slice(&set.ranges.ranges);
                    strings.extend(set.strings.iter().cloned());
                    pending = single;
                }
            }
        }
        Ok(SetExpr::new(ClassSet::new(ranges), strings))
    }

    /// One operand of `&` / `-`: a bracketed set, property, variable
    /// reference or single character.
    fn parse_chunk(&mut self, stop: char) -> Result<SetExpr, FluentError> {
        self.skip_ws();
        if self.pos >= self.chars.len() || self.chars.get(self.pos) == Some(&stop) {
            return Err(unsupported_transform("missing set operand"));
        }
        let (set, _) = self.parse_item()?;
        Ok(set)
    }

    fn parse_item(&mut self) -> Result<(SetExpr, Option<u32>), FluentError> {
        let c = self.chars[self.pos];
        match c {
            '[' => {
                let (set, _) = self.parse_bracket()?;
                Ok((set, None))
            }
            '\\' => {
                if matches!(self.chars.get(self.pos + 1), Some('p') | Some('P')) {
                    let (set, _) = self.parse_property_escape()?;
                    Ok((set, None))
                } else {
                    let cp = read_escape(self.chars, &mut self.pos)?;
                    Ok((SetExpr::point(cp), Some(cp)))
                }
            }
            '$' => {
                if name_start(self.chars.get(self.pos + 1).copied()) {
                    self.pos += 1;
                    let start = self.pos;
                    while name_char(self.chars.get(self.pos).copied()) {
                        self.pos += 1;
                    }
                    let name: String = self.chars[start..self.pos].iter().collect();
                    let elements =
                        self.variables
                            .and_then(|vars| vars.get(&name))
                            .ok_or_else(|| {
                                unsupported_transform(format!(
                                    "undefined variable ${name} in a set"
                                ))
                            })?;
                    let set = char_set_of(elements)?;
                    Ok((set, None))
                } else {
                    self.pos += 1;
                    Ok((SetExpr::point(AETHER), Some(AETHER)))
                }
            }
            '{' => {
                let set = self.parse_string_element()?;
                Ok((set, None))
            }
            ']' => Err(unsupported_transform("unexpected ] in UnicodeSet")),
            _ => match self.read_char_item()? {
                Some(cp) => Ok((SetExpr::point(cp), Some(cp))),
                None => Err(unsupported_transform(format!(
                    "unexpected {} in UnicodeSet",
                    inspect(&c.to_string())
                ))),
            },
        }
    }

    /// A UnicodeSet string element at self.pos: `{...}` — a sequence of
    /// code points matched as one alternative (ICU's string elements,
    /// e.g. {ԵՎ} or {t͡ʃ}; escapes allowed). rhoella#470.
    fn parse_string_element(&mut self) -> Result<SetExpr, FluentError> {
        self.pos += 1;
        let mut cps: Vec<u32> = Vec::new();
        loop {
            let Some(&c) = self.chars.get(self.pos) else {
                return Err(unsupported_transform("unterminated string element"));
            };
            if c == '}' {
                self.pos += 1;
                break;
            }
            if c == '\\' {
                cps.push(read_escape(self.chars, &mut self.pos)?);
            } else {
                cps.push(c as u32);
                self.pos += 1;
            }
        }
        if cps.is_empty() {
            return Err(unsupported_transform("empty string element"));
        }
        Ok(SetExpr::new(ClassSet::empty(), vec![cps]))
    }

    /// True if a single-character item is next.
    fn peek_single_char(&self, stop: char) -> bool {
        let Some(&c) = self.chars.get(self.pos) else {
            return false;
        };
        if c == stop || c == ']' || c == '&' || c == '-' || c == '[' || c == '{' {
            return false;
        }
        if c == '\\' && matches!(self.chars.get(self.pos + 1), Some('p') | Some('P')) {
            return false;
        }
        if c == '$' && name_start(self.chars.get(self.pos + 1).copied()) {
            return false;
        }
        true
    }

    fn read_char_item(&mut self) -> Result<Option<u32>, FluentError> {
        let Some(&c) = self.chars.get(self.pos) else {
            return Ok(None);
        };
        if c == '\\' {
            if matches!(self.chars.get(self.pos + 1), Some('p') | Some('P')) {
                return Ok(None);
            }
            Ok(Some(read_escape(self.chars, &mut self.pos)?))
        } else if c == '$' && !name_start(self.chars.get(self.pos + 1).copied()) {
            self.pos += 1;
            Ok(Some(AETHER))
        } else {
            self.pos += 1;
            Ok(Some(c as u32))
        }
    }

    fn skip_ws(&mut self) {
        while matches!(self.chars.get(self.pos), Some(&c) if ws(c)) {
            self.pos += 1;
        }
    }
}

// --- the rule compiler ---------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Reverse,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpKind {
    Define,
    Forward,
    Backward,
    Both,
}

struct RuleCompiler<'p, 'h> {
    props: Properties<'p>,
    direction: Direction,
    host: &'h mut dyn CompileHost,
    variables: HashMap<String, Vec<Element>>,
    steps: Vec<Step>,
    rules: Vec<Rule>,
    filter: Option<ClassSet>,
    capture_counter: usize,
    dot: Option<SetExpr>,
}

impl<'p, 'h> RuleCompiler<'p, 'h> {
    fn compile(&mut self, rule_text: &str) -> Result<(), String> {
        for stmt in split_statements(rule_text) {
            let result = self.compile_statement(&stmt);
            if let Err(message) = result {
                let preview: String = stmt.chars().take(90).collect();
                return Err(format!("{message} (rule: {})", inspect(&preview)));
            }
        }
        self.flush();
        if self.direction == Direction::Reverse {
            self.steps.reverse();
        }
        Ok(())
    }

    fn compile_statement(&mut self, stmt: &str) -> Result<(), String> {
        if let Some(rest) = stmt.strip_prefix("::") {
            self.flush();
            return self
                .handle_id_rule(rest.trim())
                .map_err(|e| unsupported_message(&e));
        }
        let Some((op_pos, op_len, kind)) = find_operator(stmt) else {
            return Err("rule without an operator".to_string());
        };
        match kind {
            OpKind::Define => self.handle_variable_def(stmt, op_pos, op_len),
            other => self.handle_conversion(stmt, op_pos, op_len, other),
        }
    }

    fn flush(&mut self) {
        if self.rules.is_empty() {
            return;
        }
        let rules = std::mem::take(&mut self.rules);
        self.steps.push(Step::Group { rules });
    }

    fn handle_variable_def(
        &mut self,
        stmt: &str,
        op_pos: usize,
        op_len: usize,
    ) -> Result<(), String> {
        let chars: Vec<char> = stmt.chars().collect();
        let lhs: String = chars[..op_pos]
            .iter()
            .collect::<String>()
            .trim()
            .to_string();
        let rhs: String = chars[op_pos + op_len..]
            .iter()
            .collect::<String>()
            .trim()
            .to_string();
        let Some(name) = variable_name(&lhs) else {
            return Err(format!("malformed variable definition {}", inspect(&lhs)));
        };
        self.capture_counter = 0;
        let value = self
            .parse_half_text(&rhs, Some(&name))
            .map_err(|e| unsupported_message(&e))?;
        if value.ante.is_some()
            || value.post.is_some()
            || value.cursor.is_some()
            || value.anchor_start
            || value.anchor_end
            || value.cursor_offset != 0
        {
            return Err(format!("context markers in the definition of ${name}"));
        }
        self.variables.insert(name, value.elements);
        Ok(())
    }

    fn handle_conversion(
        &mut self,
        stmt: &str,
        op_pos: usize,
        op_len: usize,
        kind: OpKind,
    ) -> Result<(), String> {
        let active = match self.direction {
            Direction::Forward => kind == OpKind::Forward || kind == OpKind::Both,
            Direction::Reverse => kind == OpKind::Backward || kind == OpKind::Both,
        };
        if !active {
            return Ok(());
        }
        let chars: Vec<char> = stmt.chars().collect();
        let lhs_text: String = chars[..op_pos].iter().collect();
        let rhs_text: String = chars[op_pos + op_len..].iter().collect();
        self.capture_counter = 0;
        let lhs = self
            .parse_half_text(&lhs_text, None)
            .map_err(|e| unsupported_message(&e))?;
        let rhs = self
            .parse_half_text(&rhs_text, None)
            .map_err(|e| unsupported_message(&e))?;
        let (mut lhs, mut rhs) = if self.direction == Direction::Reverse {
            (rhs, lhs)
        } else {
            (lhs, rhs)
        };
        if kind == OpKind::Both {
            rhs = strip_context(rhs);
            lhs = clear_cursor(lhs);
        }
        if rhs.ante.is_some() || rhs.post.is_some() || rhs.anchor_start || rhs.anchor_end {
            return Err("context or anchor on the result side".to_string());
        }
        if lhs.cursor.is_some() {
            return Err("cursor on the input side".to_string());
        }
        let a = lhs.ante.unwrap_or(0);
        let b = lhs.post.unwrap_or(lhs.elements.len());
        if b < a {
            return Err("misplaced context braces".to_string());
        }
        let ante = lhs.elements[..a].to_vec();
        let key = lhs.elements[a..b].to_vec();
        let post = lhs.elements[b..].to_vec();
        let ra = rhs.ante.unwrap_or(0);
        let rb = rhs.post.unwrap_or(rhs.elements.len());
        let res_elements = &rhs.elements[ra..rb];
        let cursor_index = rhs.cursor.map(|c| c.saturating_sub(ra));
        if let Some(ci) = cursor_index {
            if ci > res_elements.len() {
                return Err("cursor outside the result text".to_string());
            }
        }
        let units = flatten_output(res_elements).map_err(|e| unsupported_message(&e))?;
        let cursor_units = match cursor_index {
            Some(ci) => Some(
                flatten_output(&res_elements[..ci])
                    .map_err(|e| unsupported_message(&e))?
                    .len(),
            ),
            None => None,
        };
        self.validate_refs(&ante, &key, &post, &units)?;
        let max_caps = rule_caps_max(&ante, &key, &post, &units);
        self.rules.push(Rule {
            ante,
            key,
            post,
            units,
            cursor_units,
            cursor_offset: rhs.cursor_offset,
            anchor_start: lhs.anchor_start,
            anchor_end: lhs.anchor_end,
            max_caps,
        });
        Ok(())
    }

    fn validate_refs(
        &self,
        ante: &[Element],
        key: &[Element],
        post: &[Element],
        units: &[Unit],
    ) -> Result<(), String> {
        let mut refs: Vec<usize> = Vec::new();
        for el in ante.iter().chain(key.iter()).chain(post.iter()) {
            collect_refs(el, &mut refs);
        }
        collect_unit_refs(units, &mut refs);
        let max = self.capture_counter;
        for n in refs {
            if n < 1 || n > max {
                return Err(format!("segment reference ${n} has no capture"));
            }
        }
        Ok(())
    }

    fn handle_id_rule(&mut self, text: &str) -> Result<(), FluentError> {
        let chars: Vec<char> = text.chars().collect();
        match self.parse_single_id(&chars)? {
            IdParse::Inactive => return Ok(()),
            IdParse::Single {
                name,
                filter,
                inverse,
            } => {
                let target = self
                    .host
                    .step_for(&name, inverse)
                    .map_err(|reason| unsupported_transform(reason))?;
                self.steps.push(Step::Invoke(InvokeStep { target, filter }));
                return Ok(());
            }
            IdParse::NotSingle => {}
        }
        let gf = self.parse_global_filter(&chars)?;
        let Some((set, with_parens)) = gf else {
            return Err(unsupported_transform(format!(
                "unparseable transform rule :: {}",
                inspect(text)
            )));
        };
        let applies = (self.direction == Direction::Forward) == (with_parens == 0);
        if !applies {
            return Ok(());
        }
        if self.filter.is_some() {
            return Err(unsupported_transform("multiple global filters"));
        }
        self.filter = Some(set);
        Ok(())
    }

    fn parse_global_filter(
        &mut self,
        chars: &[char],
    ) -> Result<Option<(ClassSet, usize)>, FluentError> {
        let mut i = 0usize;
        while matches!(chars.get(i), Some(&c) if ws(c)) {
            i += 1;
        }
        let mut with_parens = 0usize;
        if chars.get(i) == Some(&'(') {
            with_parens = 1;
            i += 1;
            while matches!(chars.get(i), Some(&c) if ws(c)) {
                i += 1;
            }
        }
        if chars.get(i) != Some(&'[') {
            return Ok(None);
        }
        let (set, pos) = {
            let mut reader = SetReader {
                chars,
                pos: i,
                props: &mut self.props,
                variables: None,
            };
            reader.parse_bracket()?
        };
        let mut rest: String = chars[pos..].iter().collect::<String>().trim().to_string();
        if with_parens == 1 {
            if rest != ")" {
                return Ok(None);
            }
            rest = String::new();
        }
        if !rest.is_empty() {
            return Ok(None);
        }
        Ok(Some((set.ranges, with_parens)))
    }

    fn parse_single_id(&mut self, chars: &[char]) -> Result<IdParse, FluentError> {
        let mut i = 0usize;
        let n = chars.len();
        let skip_ws = |i: &mut usize| {
            while matches!(chars.get(*i), Some(&c) if ws(c)) {
                *i += 1;
            }
        };
        skip_ws(&mut i);
        let mut f0: Option<ClassSet> = None;
        if chars.get(i) == Some(&'[') {
            let (set, ni) = {
                let mut reader = SetReader {
                    chars,
                    pos: i,
                    props: &mut self.props,
                    variables: None,
                };
                reader.parse_bracket()?
            };
            f0 = Some(set.ranges);
            i = ni;
            skip_ws(&mut i);
        }
        let mut saw_paren = false;
        let mut specs_a: Option<(String, Option<ClassSet>)> = None;
        let mut specs_b: Option<Option<(String, Option<ClassSet>)>> = None;
        if chars.get(i) == Some(&'(') {
            saw_paren = true;
            i += 1;
            skip_ws(&mut i);
            let mut f1: Option<ClassSet> = None;
            if chars.get(i) == Some(&'[') {
                let (set, ni) = {
                    let mut reader = SetReader {
                        chars,
                        pos: i,
                        props: &mut self.props,
                        variables: None,
                    };
                    reader.parse_bracket()?
                };
                f1 = Some(set.ranges);
                i = ni;
                skip_ws(&mut i);
            }
            let name1 = scan_name(chars, i);
            if let Some(name) = &name1 {
                i += name.chars().count();
            }
            skip_ws(&mut i);
            if chars.get(i) != Some(&')') {
                return Ok(IdParse::NotSingle);
            }
            i += 1;
            match name1 {
                None => {
                    if f1.is_some() || f0.is_some() {
                        return Ok(IdParse::NotSingle);
                    }
                    specs_b = Some(None);
                }
                Some(name) => {
                    specs_b = Some(Some((name, f1)));
                }
            }
        } else {
            let Some(name0) = scan_name(chars, i) else {
                return Ok(IdParse::NotSingle);
            };
            i += name0.chars().count();
            specs_a = Some((name0, f0));
            skip_ws(&mut i);
            if chars.get(i) == Some(&'(') {
                saw_paren = true;
                i += 1;
                skip_ws(&mut i);
                let mut f1: Option<ClassSet> = None;
                if chars.get(i) == Some(&'[') {
                    let (set, ni) = {
                        let mut reader = SetReader {
                            chars,
                            pos: i,
                            props: &mut self.props,
                            variables: None,
                        };
                        reader.parse_bracket()?
                    };
                    f1 = Some(set.ranges);
                    i = ni;
                    skip_ws(&mut i);
                }
                let name1 = scan_name(chars, i);
                if let Some(name) = &name1 {
                    i += name.chars().count();
                }
                skip_ws(&mut i);
                if chars.get(i) != Some(&')') {
                    return Ok(IdParse::NotSingle);
                }
                i += 1;
                specs_b = Some(name1.map(|name| (name, f1)));
            }
        }
        skip_ws(&mut i);
        if i < n {
            return Err(unsupported_transform(format!(
                "trailing text in transform rule :: {}",
                inspect(&chars.iter().collect::<String>())
            )));
        }
        if self.direction == Direction::Forward {
            return Ok(match specs_a {
                Some((name, filter)) => IdParse::Single {
                    name,
                    filter,
                    inverse: false,
                },
                None => IdParse::Inactive,
            });
        }
        if saw_paren {
            return Ok(match specs_b.flatten() {
                Some((name, filter)) => IdParse::Single {
                    name,
                    filter,
                    inverse: false,
                },
                None => IdParse::Inactive,
            });
        }
        let (name, filter) = specs_a.expect("specs_a present when no parens");
        Ok(IdParse::Single {
            name,
            filter,
            inverse: true,
        })
    }

    // --- the half parser -------------------------------------------------------

    fn parse_half_text(&mut self, text: &str, defining: Option<&str>) -> Result<Half, FluentError> {
        let chars: Vec<char> = text.chars().collect();
        self.parse_half(&chars, defining)
    }

    fn parse_half(&mut self, chars: &[char], defining: Option<&str>) -> Result<Half, FluentError> {
        let mut elements: Vec<Element> = Vec::new();
        let mut ante: Option<usize> = None;
        let mut post: Option<usize> = None;
        let mut cursor: Option<usize> = None;
        let mut cursor_offset: i32 = 0;
        let mut cursor_offset_pos: Option<usize> = None;
        let mut anchor_start = false;
        let mut anchor_end = false;
        let mut i = 0usize;
        let n = chars.len();
        while i < n {
            let ch = chars[i];
            if ws(ch) {
                i += 1;
                continue;
            }
            match ch {
                '\\' => {
                    if matches!(chars.get(i + 1), Some('p') | Some('P')) {
                        let (set, ni) = {
                            let mut reader = SetReader {
                                chars,
                                pos: i,
                                props: &mut self.props,
                                variables: Some(&self.variables),
                            };
                            reader.parse_property_escape()?
                        };
                        i = ni;
                        elements.push(Element::CharSet(set));
                    } else {
                        let mut p = i;
                        let cp = read_escape(chars, &mut p)?;
                        i = p;
                        elements.push(Element::Lit(vec![cp]));
                    }
                }
                '\'' => {
                    let (text, ni) = read_quoted(chars, i)?;
                    i = ni;
                    if !text.is_empty() {
                        elements.push(Element::Lit(text.chars().map(|c| c as u32).collect()));
                    }
                }
                '[' => {
                    let (set, ni) = {
                        let mut reader = SetReader {
                            chars,
                            pos: i,
                            props: &mut self.props,
                            variables: Some(&self.variables),
                        };
                        reader.parse_bracket()?
                    };
                    i = ni;
                    elements.push(Element::CharSet(set));
                }
                '(' => {
                    self.capture_counter += 1;
                    let cap = self.capture_counter;
                    let Some(close) = self.matching_paren(chars, i + 1)? else {
                        return Err(unsupported_transform("unclosed ( in rule"));
                    };
                    let inner = self.parse_half(&chars[i + 1..close], defining)?;
                    if inner.ante.is_some()
                        || inner.post.is_some()
                        || inner.cursor.is_some()
                        || inner.anchor_start
                        || inner.anchor_end
                        || inner.cursor_offset != 0
                    {
                        return Err(unsupported_transform("context markers inside a group"));
                    }
                    elements.push(Element::Group {
                        children: inner.elements,
                        cap,
                    });
                    i = close + 1;
                }
                ')' => return Err(unsupported_transform("unmatched ) in rule")),
                '$' => {
                    let nxt = chars.get(i + 1).copied();
                    if matches!(nxt, Some(c) if ('1'..='9').contains(&c)) {
                        let mut j = i + 1;
                        j += 1;
                        while matches!(chars.get(j), Some(c) if c.is_ascii_digit()) {
                            j += 1;
                        }
                        let index: usize = chars[i + 1..j]
                            .iter()
                            .collect::<String>()
                            .parse()
                            .unwrap_or(usize::MAX);
                        elements.push(Element::Ref(index));
                        i = j;
                    } else if name_start(nxt) {
                        let mut j = i + 2;
                        while name_char(chars.get(j).copied()) {
                            j += 1;
                        }
                        let name: String = chars[i + 1..j].iter().collect();
                        if let Some(definition) = self.variables.get(&name) {
                            elements.push(Element::Seq(definition.clone()));
                        } else if defining == Some(name.as_str())
                            && !elements.iter().any(|el| matches!(el, Element::VarRef))
                        {
                            elements.push(Element::VarRef);
                        } else {
                            return Err(unsupported_transform(format!(
                                "undefined variable ${name}"
                            )));
                        }
                        i = j;
                    } else {
                        anchor_end = true;
                        i += 1;
                    }
                }
                '&' => {
                    let (func, ni) = self.read_function(chars, i, defining)?;
                    i = ni;
                    elements.push(func);
                }
                '.' => {
                    elements.push(Element::CharSet(self.dot_set()?));
                    i += 1;
                }
                '*' | '+' | '?' => {
                    let Some(atom) = elements.pop() else {
                        return Err(unsupported_transform("misplaced quantifier"));
                    };
                    let (min, max) = match ch {
                        '*' => (0usize, None),
                        '+' => (1usize, None),
                        _ => (0usize, Some(1usize)),
                    };
                    elements.push(Element::Repeat {
                        child: Box::new(atom),
                        min,
                        max,
                    });
                    i += 1;
                }
                '{' => {
                    if ante.is_some() {
                        return Err(unsupported_transform("multiple before contexts"));
                    }
                    ante = Some(elements.len());
                    i += 1;
                }
                '}' => {
                    post = Some(elements.len());
                    i += 1;
                }
                '|' => {
                    cursor = Some(elements.len());
                    i += 1;
                }
                '@' => {
                    if cursor_offset < 0 {
                        if !elements.is_empty() {
                            return Err(unsupported_transform("misplaced @"));
                        }
                        cursor_offset -= 1;
                    } else if cursor_offset > 0 {
                        if cursor_offset_pos != Some(elements.len()) || cursor.is_some() {
                            return Err(unsupported_transform("misplaced @"));
                        }
                        cursor_offset += 1;
                    } else if cursor == Some(0) && elements.is_empty() {
                        cursor_offset = -1;
                    } else if cursor.is_none() {
                        cursor_offset_pos = Some(elements.len());
                        cursor_offset = 1;
                    } else {
                        return Err(unsupported_transform("misplaced @"));
                    }
                    i += 1;
                }
                '^' => {
                    if !elements.is_empty() || anchor_start {
                        return Err(unsupported_transform("misplaced ^"));
                    }
                    anchor_start = true;
                    i += 1;
                }
                _ => {
                    elements.push(Element::Lit(vec![ch as u32]));
                    i += 1;
                }
            }
        }
        Ok(Half {
            elements,
            ante,
            post,
            cursor,
            cursor_offset,
            anchor_start,
            anchor_end,
        })
    }

    fn matching_paren(
        &mut self,
        chars: &[char],
        start: usize,
    ) -> Result<Option<usize>, FluentError> {
        let mut depth = 1usize;
        let mut i = start;
        let n = chars.len();
        while i < n {
            let c = chars[i];
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == '\'' {
                let (_, ni) = read_quoted(chars, i)?;
                i = ni;
                continue;
            }
            if c == '[' {
                // A set in the scan may reference a variable: resolve it
                // with the half's variable table so the bracket balances
                // (rhoella#470).
                let (_, ni) = {
                    let mut reader = SetReader {
                        chars,
                        pos: i,
                        props: &mut self.props,
                        variables: Some(&self.variables),
                    };
                    reader.parse_bracket()?
                };
                i = ni;
                continue;
            }
            if c == '(' {
                depth += 1;
            } else if c == ')' {
                depth -= 1;
                if depth == 0 {
                    return Ok(Some(i));
                }
            }
            i += 1;
        }
        Ok(None)
    }

    fn read_function(
        &mut self,
        chars: &[char],
        i: usize,
        defining: Option<&str>,
    ) -> Result<(Element, usize), FluentError> {
        let mut j = i + 1;
        while matches!(chars.get(j), Some(&c) if ws(c)) {
            j += 1;
        }
        let Some(name) = scan_name(chars, j) else {
            return Err(unsupported_transform("malformed function call"));
        };
        j += name.chars().count();
        while matches!(chars.get(j), Some(&c) if ws(c)) {
            j += 1;
        }
        if chars.get(j) != Some(&'(') {
            return Err(unsupported_transform(format!(
                "function call without ( : {name}"
            )));
        }
        let Some(close) = self.matching_paren(chars, j + 1)? else {
            return Err(unsupported_transform("unclosed function call"));
        };
        let args = self.parse_half(&chars[j + 1..close], defining)?;
        if args.ante.is_some()
            || args.post.is_some()
            || args.cursor.is_some()
            || args.anchor_start
            || args.anchor_end
            || args.cursor_offset != 0
        {
            return Err(unsupported_transform(
                "context markers inside a function call",
            ));
        }
        Ok((
            Element::Func {
                name,
                args: args.elements,
            },
            close + 1,
        ))
    }

    fn dot_set(&mut self) -> Result<SetExpr, FluentError> {
        if let Some(set) = &self.dot {
            return Ok(set.clone());
        }
        let chars: Vec<char> = "[^[:Zp:][:Zl:]\\r\\n$]".chars().collect();
        let set = {
            let mut reader = SetReader {
                chars: &chars,
                pos: 0,
                props: &mut self.props,
                variables: None,
            };
            reader.parse_bracket()?.0
        };
        self.dot = Some(set.clone());
        Ok(set)
    }
}

enum IdParse {
    Single {
        name: String,
        filter: Option<ClassSet>,
        inverse: bool,
    },
    Inactive,
    NotSingle,
}

fn unsupported_message(error: &FluentError) -> String {
    match error {
        FluentError::UnsupportedTransform(message) => message.clone(),
        other => other.to_string(),
    }
}

fn variable_name(lhs: &str) -> Option<String> {
    let mut chars = lhs.chars();
    let first = chars.next()?;
    if first != '$' {
        return None;
    }
    let mut name = String::new();
    let mut count = 0;
    for c in chars {
        if count == 0 {
            if !c.is_alphabetic() {
                return None;
            }
        } else if !(c.is_alphabetic() || c.is_numeric() || c == '_') {
            return None;
        }
        name.push(c);
        count += 1;
    }
    if count == 0 {
        None
    } else {
        Some(name)
    }
}

fn strip_context(half: Half) -> Half {
    let a = half.ante.unwrap_or(0);
    let b = half.post.unwrap_or(half.elements.len());
    let elements = half.elements[a..b].to_vec();
    let cursor = half.cursor.map(|c| c.saturating_sub(a));
    Half {
        elements,
        ante: None,
        post: None,
        cursor,
        cursor_offset: half.cursor_offset,
        anchor_start: false,
        anchor_end: false,
    }
}

fn clear_cursor(half: Half) -> Half {
    Half {
        cursor: None,
        cursor_offset: 0,
        ..half
    }
}

fn flatten_output(elements: &[Element]) -> Result<Vec<Unit>, FluentError> {
    let mut units = Vec::new();
    for el in elements {
        match el {
            Element::Lit(cps) => {
                for &cp in cps {
                    units.push(Unit::Cp(cp));
                }
            }
            Element::Seq(children) => units.extend(flatten_output(children)?),
            Element::Ref(index) => units.push(Unit::Ref(*index)),
            Element::Func { name, args } => units.push(Unit::Func {
                name: name.clone(),
                args: flatten_output(args)?,
            }),
            Element::VarRef => {
                return Err(unsupported_transform(
                    "a variable cannot be defined recursively",
                ))
            }
            other => {
                return Err(unsupported_transform(format!(
                    "a {} element is not allowed in a result",
                    element_label(other)
                )))
            }
        }
    }
    Ok(units)
}

fn collect_refs(el: &Element, refs: &mut Vec<usize>) {
    match el {
        Element::Lit(_) | Element::CharSet(_) => {}
        Element::Seq(children) | Element::Group { children, .. } => {
            for child in children {
                collect_refs(child, refs);
            }
        }
        Element::Repeat { child, .. } => collect_refs(child, refs),
        Element::Ref(index) => refs.push(*index),
        _ => {}
    }
}

fn collect_unit_refs(units: &[Unit], refs: &mut Vec<usize>) {
    for unit in units {
        match unit {
            Unit::Ref(index) => refs.push(*index),
            Unit::Func { args, .. } => collect_unit_refs(args, refs),
            Unit::Cp(_) => {}
        }
    }
}

fn element_caps_max(el: &Element) -> usize {
    match el {
        Element::Lit(_) | Element::CharSet(_) | Element::VarRef | Element::Ref(_) => 0,
        Element::Group { children, cap } => {
            let inner = children.iter().map(element_caps_max).max().unwrap_or(0);
            inner.max(*cap)
        }
        Element::Seq(children) => children.iter().map(element_caps_max).max().unwrap_or(0),
        Element::Repeat { child, .. } => element_caps_max(child),
        Element::Func { args, .. } => args.iter().map(element_caps_max).max().unwrap_or(0),
    }
}

fn unit_refs_max(units: &[Unit]) -> usize {
    let mut max = 0;
    for unit in units {
        match unit {
            Unit::Ref(index) => max = max.max(*index),
            Unit::Func { args, .. } => max = max.max(unit_refs_max(args)),
            Unit::Cp(_) => {}
        }
    }
    max
}

fn rule_caps_max(ante: &[Element], key: &[Element], post: &[Element], units: &[Unit]) -> usize {
    let mut max = 0usize;
    for el in ante.iter().chain(key.iter()).chain(post.iter()) {
        max = max.max(element_caps_max(el));
        // References in the match side read captures: keep them in range too.
        let mut refs = Vec::new();
        collect_refs(el, &mut refs);
        for r in refs {
            max = max.max(r);
        }
    }
    max.max(unit_refs_max(units))
}

// --- statement and operator scanning -------------------------------------------

/// `;`-terminated statements; `#` starts a comment to the end of the
/// line outside quotes and sets.
fn split_statements(rule_text: &str) -> Vec<String> {
    let chars: Vec<char> = rule_text.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut buf = String::new();
    let mut i = 0usize;
    let n = chars.len();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    while i < n {
        let c = chars[i];
        // Inside a quoted literal nothing is an escape (a quote is
        // closed only by the next quote, and `''` toggles closed and
        // open again) — so a backslash there is an ordinary character
        // ('\\' is the one-character string "\\"). rhoella#470.
        if let Some(q) = quote {
            buf.push(c);
            if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '\\' && i + 1 < n {
            buf.push(c);
            buf.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '\'' && depth == 0 {
            quote = Some(c);
            buf.push(c);
            i += 1;
            continue;
        }
        if c == '#' && depth == 0 {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '[' {
            depth += 1;
        } else if c == ']' {
            depth = depth.saturating_sub(1);
        }
        if c == ';' && depth == 0 {
            let stmt = buf.trim().to_string();
            if !stmt.is_empty() {
                out.push(stmt);
            }
            buf.clear();
            i += 1;
            continue;
        }
        buf.push(c);
        i += 1;
    }
    let stmt = buf.trim().to_string();
    if !stmt.is_empty() {
        out.push(stmt);
    }
    out
}

/// The top-level operator of a rule statement: `=`, `→`/`←`/`↔`, the
/// ASCII forms `>`, `<`, `<>`, at depth 0 outside quotes, sets and
/// escapes. Returns (char_index, char_len, kind).
fn find_operator(stmt: &str) -> Option<(usize, usize, OpKind)> {
    let chars: Vec<char> = stmt.chars().collect();
    let mut i = 0usize;
    let n = chars.len();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    while i < n {
        let c = chars[i];
        if c == '\\' {
            i += 2;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            '\'' => {
                if depth == 0 {
                    quote = Some(c);
                }
                i += 1;
            }
            '[' => {
                depth += 1;
                i += 1;
            }
            ']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            '=' | '>' | '<' | '→' | '←' | '↔' => {
                if depth == 0 {
                    if c == '<' && chars.get(i + 1) == Some(&'>') {
                        return Some((i, 2, OpKind::Both));
                    }
                    let kind = match c {
                        '=' => OpKind::Define,
                        '>' | '→' => OpKind::Forward,
                        '<' | '←' => OpKind::Backward,
                        _ => OpKind::Both,
                    };
                    return Some((i, 1, kind));
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

// --- compiling one transform ---------------------------------------------------

/// Compiles one transform's rule text in one direction against the
/// sealed properties artifact.
pub(crate) fn compile_transform(
    rule_text: &str,
    properties_artifact: &Value,
    direction: &str,
    host: &mut dyn CompileHost,
) -> Result<Compiled, String> {
    let props = Properties::new(properties_artifact).map_err(|e| unsupported_message(&e))?;
    let dir = if direction == "forward" {
        Direction::Forward
    } else {
        Direction::Reverse
    };
    let mut compiler = RuleCompiler {
        props,
        direction: dir,
        host,
        variables: HashMap::new(),
        steps: Vec::new(),
        rules: Vec::new(),
        filter: None,
        capture_counter: 0,
        dot: None,
    };
    compiler.compile(rule_text)?;
    Ok(Compiled {
        filter: compiler.filter.take(),
        steps: std::mem::take(&mut compiler.steps),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predefined_names() {
        assert_eq!(predef_op("nfc"), Some(Predef::Nfc));
        assert_eq!(predef_op("Any-Lower"), Some(Predef::Lower));
        assert_eq!(predef_op("Any-Title"), Some(Predef::Title));
        assert_eq!(
            predef_op("Halfwidth-Fullwidth"),
            Some(Predef::HalfwidthFullwidth)
        );
        assert_eq!(predef_op("Cyrillic-Latin"), None);
        assert_eq!(predef_op("title").unwrap().name(), "Title");
        assert_eq!(Predef::Nfc.special_inverse(), Some(Predef::Nfd));
        assert_eq!(
            Predef::FullwidthHalfwidth.special_inverse(),
            Some(Predef::HalfwidthFullwidth)
        );
        assert_eq!(
            Predef::HalfwidthFullwidth.special_inverse(),
            Some(Predef::FullwidthHalfwidth)
        );
    }

    #[test]
    fn swap_ids() {
        assert_eq!(swap_id("Latin-Cyrillic").as_deref(), Some("Cyrillic-Latin"));
        assert_eq!(
            swap_id("Latin-Greek/UNGEGN").as_deref(),
            Some("Greek-Latin/UNGEGN")
        );
        assert_eq!(swap_id("Any-Latin").as_deref(), Some("Latin-Any"));
        assert_eq!(swap_id("Hiragana"), None);
    }

    #[test]
    fn statement_and_operator_scanning() {
        let stmts = split_statements(":: [a] ;\n# comment ; here\n$v = [x] ; a { b } c → d | e ;");
        assert_eq!(stmts.len(), 3);
        assert_eq!(stmts[0], ":: [a]");
        assert_eq!(stmts[1], "$v = [x]");
        assert_eq!(stmts[2], "a { b } c → d | e");
        let (pos, len, kind) = find_operator("a { b } c → d | e").unwrap();
        assert_eq!((pos, len), (10, 1));
        assert!(matches!(kind, OpKind::Forward));
        let (pos, len, kind) = find_operator("$x = [a=b] ;").unwrap();
        assert_eq!((pos, len), (3, 1));
        assert!(matches!(kind, OpKind::Define));
        let (pos, len, kind) = find_operator("x <> y").unwrap();
        assert_eq!((pos, len), (2, 2));
        assert!(matches!(kind, OpKind::Both));
    }

    #[test]
    fn escapes_and_quotes() {
        let chars: Vec<char> = "\\u0041".chars().collect();
        let mut pos = 0;
        assert_eq!(read_escape(&chars, &mut pos).unwrap(), 0x41);
        assert_eq!(pos, 6);
        let chars: Vec<char> = "\\x{1F600}".chars().collect();
        let mut pos = 0;
        assert_eq!(read_escape(&chars, &mut pos).unwrap(), 0x1F600);
        let chars: Vec<char> = "'it''s'".chars().collect();
        let (text, end) = read_quoted(&chars, 0).unwrap();
        assert_eq!(text, "it's");
        assert_eq!(end, chars.len());
    }

    #[test]
    fn name_scanning() {
        let chars: Vec<char> = "Latin-Greek/UNGEGN [x]".chars().collect();
        assert_eq!(scan_name(&chars, 0).as_deref(), Some("Latin-Greek/UNGEGN"));
        let chars: Vec<char> = "foo".chars().collect();
        assert_eq!(scan_name(&chars, 0).as_deref(), Some("foo"));
        let chars: Vec<char> = "1abc".chars().collect();
        assert_eq!(scan_name(&chars, 0), None);
    }
}
