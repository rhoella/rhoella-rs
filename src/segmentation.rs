//! Unicode text segmentation (rhoella/rhoella#442): the UAX #29 extended
//! grapheme-cluster, word and sentence boundaries and the UAX #14
//! line-break opportunities, evaluated directly from the sealed CLDR rule
//! chains (`segmentation-rules.json` — the CLDR 49 `common/segments/*.xml`
//! rulesets) over the sealed Unicode property tables
//! (`unicode-properties.json`, UCD 18.0.0). No ICU: the rules and the
//! properties are data.
//!
//! Ported from the Ruby reference (`reference/ruby/rhoella/segmentation.rb`,
//! `unicode_set.rb`): the TR35 rule notation (patterns `|`, `( )`, `*` `+`
//! `?`, UnicodeSet `[ … ]` with `&` intersection and `-` difference,
//! `$name` variables, `\p{…}` / `\P{…}` property escapes, `\uXXXX`
//! escapes, `.`, the `^` start-of-text anchor and the `(?!.)` end-of-text
//! lookahead), the numeric-id rule order, the ignore rule (`(?<X>…) (IGN)*
//! → ${X}`) and remap rule (`($CM | $ZWJ) → A`), and textual variable
//! inheritance across the locale override sections (el, en-US-POSIX, ja,
//! zh, zh-Hant) through the subtag ladder.
//!
//! A compiled [`Ruleset`] is cached in the CLDR Context layer per (break
//! kind, resolved locale) and cleared whenever the data source changes.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;

use crate::FluentError;

/// The last Unicode scalar value.
const MAX_CP: u32 = 0x10FFFF;

/// The remap target representative (a plain Latin letter: Line_Break=AL,
/// gc=Ll, East_Asian_Width=Na — none of the other properties the line
/// rules test), UAX #14 LB10's "treat as AL".
const REMAP_REPRESENTATIVE: u32 = 0x61; // 'a'

/// The break kinds in their canonical order.
const KINDS: &[&str] = &["grapheme", "word", "sentence", "line"];

fn cldr_error(message: impl Into<String>) -> FluentError {
    FluentError::Cldr(message.into())
}

/// The canonical break kind for a `segment` kind argument (the reference's
/// aliases accepted): `grapheme` / `word` / `sentence` / `line`. An
/// unknown kind is a loud CldrError.
pub(crate) fn canonical_kind(kind: &str) -> Result<&'static str, FluentError> {
    match kind {
        "grapheme" | "graphemes" | "grapheme_cluster" | "grapheme_clusters" => Ok("grapheme"),
        "word" | "words" => Ok("word"),
        "sentence" | "sentences" => Ok("sentence"),
        "line" | "lines" => Ok("line"),
        other => Err(cldr_error(format!(
            "unknown segmentation kind {other:?} (kinds: {})",
            KINDS.join(", ")
        ))),
    }
}

/// The baked locale override key for a locale argument through the subtag
/// ladder (the `locales` section keys of segmentation-rules.json); None
/// when no section applies (the root chain).
pub(crate) fn locale_key(rules_artifact: &Value, locale: Option<&str>) -> Option<String> {
    let locale = locale?;
    let keys = rules_artifact.get("locales")?.as_object()?;
    let normalized = locale.replace('_', "-");
    let mut parts: Vec<&str> = normalized.split('-').collect();
    while !parts.is_empty() {
        let candidate = parts.join("-");
        if keys.contains_key(&candidate) {
            return Some(candidate);
        }
        parts.pop();
    }
    None
}

/// A set of Unicode scalar values as sorted, disjoint, inclusive
/// `[lo, hi]` ranges — the shared UnicodeSet the CLDR rules use.
#[derive(Clone, Debug, Default)]
pub(crate) struct ClassSet {
    ranges: Vec<(u32, u32)>,
}

impl ClassSet {
    fn new(mut ranges: Vec<(u32, u32)>) -> ClassSet {
        if ranges.is_empty() {
            return ClassSet { ranges: Vec::new() };
        }
        ranges.sort_by_key(|range| range.0);
        let mut out: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (lo, hi) in ranges {
            if let Some(last) = out.last_mut() {
                if lo <= last.1.saturating_add(1) {
                    if hi > last.1 {
                        last.1 = hi;
                    }
                    continue;
                }
            }
            out.push((lo, hi));
        }
        ClassSet { ranges: out }
    }

    fn from_range(lo: u32, hi: u32) -> ClassSet {
        ClassSet {
            ranges: vec![(lo, hi)],
        }
    }

    fn universe() -> ClassSet {
        ClassSet::from_range(0, MAX_CP)
    }

    fn empty() -> ClassSet {
        ClassSet { ranges: Vec::new() }
    }

    fn union(&self, other: &ClassSet) -> ClassSet {
        let mut all = self.ranges.clone();
        all.extend_from_slice(&other.ranges);
        ClassSet::new(all)
    }

    fn intersect(&self, other: &ClassSet) -> ClassSet {
        let a = &self.ranges;
        let b = &other.ranges;
        let mut out = Vec::new();
        let (mut i, mut j) = (0usize, 0usize);
        while i < a.len() && j < b.len() {
            let lo = a[i].0.max(b[j].0);
            let hi = a[i].1.min(b[j].1);
            if lo <= hi {
                out.push((lo, hi));
            }
            if a[i].1 < b[j].1 {
                i += 1;
            } else {
                j += 1;
            }
        }
        ClassSet::new(out)
    }

    fn difference(&self, other: &ClassSet) -> ClassSet {
        let mut out = Vec::new();
        for &(lo, hi) in &self.ranges {
            let mut cur = lo;
            for &(blo, bhi) in &other.ranges {
                if blo > hi {
                    break;
                }
                if bhi < cur {
                    continue;
                }
                if cur < blo {
                    out.push((cur, blo - 1));
                }
                cur = bhi.saturating_add(1);
                if cur > hi {
                    break;
                }
            }
            if cur <= hi {
                out.push((cur, hi));
            }
        }
        ClassSet::new(out)
    }

    fn complement(&self) -> ClassSet {
        let mut out = Vec::new();
        let mut cur = 0u32;
        for &(lo, hi) in &self.ranges {
            if cur < lo {
                out.push((cur, lo - 1));
            }
            cur = hi + 1;
        }
        if cur <= MAX_CP {
            out.push((cur, MAX_CP));
        }
        ClassSet::new(out)
    }

    fn member(&self, cp: u32) -> bool {
        let ranges = &self.ranges;
        if ranges.is_empty() {
            return false;
        }
        let mut lo = 0usize;
        let mut hi = ranges.len() - 1;
        while lo <= hi {
            let mid = (lo + hi) >> 1;
            let (a, b) = ranges[mid];
            if cp < a {
                if mid == 0 {
                    return false;
                }
                hi = mid - 1;
            } else if cp > b {
                lo = mid + 1;
            } else {
                return true;
            }
        }
        false
    }
}

/// Resolves `\p{...}` / `\P{...}` property escapes against the sealed
/// unicode-properties.json artifact (UCD 18.0.0): properties keyed by
/// canonical name, values by canonical value name, with the UCD alias
/// tables; a lone name is a binary property (`\p{Extended_Pictographic}`)
/// or a General_Category / Script value (`\p{Hiragana}`).
struct Properties<'a> {
    props: &'a serde_json::Map<String, Value>,
    prop_aliases: Option<&'a serde_json::Map<String, Value>>,
    value_aliases: Option<&'a serde_json::Map<String, Value>>,
    cache: HashMap<String, ClassSet>,
}

fn json_str_map(value: Option<&Value>) -> Option<&serde_json::Map<String, Value>> {
    value.and_then(Value::as_object)
}

impl<'a> Properties<'a> {
    fn new(artifact: &'a Value) -> Result<Properties<'a>, FluentError> {
        let props = artifact
            .get("properties")
            .and_then(Value::as_object)
            .ok_or_else(|| cldr_error("unicode-properties.json carries no properties"))?;
        Ok(Properties {
            props,
            prop_aliases: json_str_map(artifact.get("property_aliases")),
            value_aliases: json_str_map(artifact.get("value_aliases")),
            cache: HashMap::new(),
        })
    }

    fn property(&mut self, text: &str, negated: bool) -> Result<ClassSet, FluentError> {
        let set = match self.cache.get(text) {
            Some(set) => set.clone(),
            None => {
                let set = self.build(text)?;
                self.cache.insert(text.to_string(), set.clone());
                set
            }
        };
        Ok(if negated { set.complement() } else { set })
    }

    fn alias(&self, key: &str) -> Option<String> {
        self.prop_aliases
            .and_then(|aliases| aliases.get(key))
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    fn value_alias(&self, prop: &str, value: &str) -> String {
        self.value_aliases
            .and_then(|aliases| aliases.get(prop))
            .and_then(|table| table.get(value))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| value.to_string())
    }

    fn build(&self, text: &str) -> Result<ClassSet, FluentError> {
        let (name, value) = match text.split_once('=') {
            Some((name, value)) => (name.trim(), Some(value.trim())),
            None => (text.trim(), None),
        };
        let prop = self.alias(name).unwrap_or_else(|| name.to_string());
        if let Some(table) = self.props.get(&prop) {
            let Some(value) = value else {
                if table.get("True").is_some() {
                    return self.from_table(&prop, "True");
                }
                return Err(cldr_error(format!("property {name:?} needs a value")));
            };
            let canon = self.value_alias(&prop, value);
            if table.get(&canon).is_none() {
                return Err(cldr_error(format!(
                    "unknown value {value:?} for property {prop}"
                )));
            }
            return self.from_table(&prop, &canon);
        }
        // A bare name that is not a property: a General_Category value
        // ([:L:], [:Nd:], [:Uppercase_Letter:]) or a Script value
        // ([:Latin:], [:Hiragana:]) — the UnicodeSet shorthand.
        if value.is_none() {
            for table_name in ["General_Category", "Script"] {
                if let Some(table) = self.props.get(table_name) {
                    let canon = self.value_alias(table_name, name);
                    if table.get(&canon).is_some() {
                        return self.from_table(table_name, &canon);
                    }
                }
            }
        }
        Err(cldr_error(format!("unknown Unicode property {name:?}")))
    }

    fn from_table(&self, prop: &str, value: &str) -> Result<ClassSet, FluentError> {
        let ranges = self
            .props
            .get(prop)
            .and_then(|table| table.get(value))
            .and_then(Value::as_array)
            .ok_or_else(|| cldr_error(format!("unknown value {value:?} for property {prop}")))?;
        let mut out = Vec::with_capacity(ranges.len());
        for pair in ranges {
            let lo = pair.get(0).and_then(Value::as_u64).unwrap_or(0) as u32;
            let hi = pair.get(1).and_then(Value::as_u64).unwrap_or(0) as u32;
            out.push((lo, hi));
        }
        Ok(ClassSet::new(out))
    }
}

/// Zero-width anchors: `^` (start of text) and `(?!.)` (end of text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnchorKind {
    Sot,
    Eot,
}

/// The rule AST. `Class(idx)` refers to the ruleset's class registry
/// (`Compiler::classes`).
#[derive(Clone, Debug)]
enum Ast {
    Class(usize),
    Anchor(AnchorKind),
    Seq(Vec<Ast>),
    Alt(Vec<Ast>),
    Rep {
        child: Box<Ast>,
        min: usize,
        max: Option<usize>,
    },
}

/// Compile-time state: the property resolver, the class registry and the
/// variable definitions/values (the TR35 textual-inheritance resolution).
struct Compiler<'a> {
    props: Properties<'a>,
    classes: Vec<ClassSet>,
    var_defs: HashMap<String, Vec<String>>,
    var_values: HashMap<(String, usize), Ast>,
    var_resolving: Vec<(String, usize)>,
}

/// The rule-syntax parser over `Compiler` (a pattern text → AST).
struct Parser<'c, 'a> {
    compiler: &'c mut Compiler<'a>,
    chars: Vec<char>,
    text: String,
    pos: usize,
    cur_name: Option<String>,
    cur_idx: Option<usize>,
}

impl<'c, 'a> Parser<'c, 'a> {
    fn new(
        compiler: &'c mut Compiler<'a>,
        text: &str,
        cur_name: Option<String>,
        cur_idx: Option<usize>,
    ) -> Parser<'c, 'a> {
        Parser {
            compiler,
            chars: text.chars().collect(),
            text: text.to_string(),
            pos: 0,
            cur_name,
            cur_idx,
        }
    }

    fn parse(&mut self) -> Result<Ast, FluentError> {
        let node = self.parse_alt()?;
        self.skip_ws();
        if self.pos < self.chars.len() {
            let rest: String = self.chars[self.pos..].iter().collect();
            return Err(self.syntax(format!("trailing {rest:?}")));
        }
        Ok(node)
    }

    fn syntax(&self, message: impl AsRef<str>) -> FluentError {
        cldr_error(format!(
            "segmentation: rule syntax error: {} in {:?}",
            message.as_ref(),
            self.text
        ))
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if !matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c' | '\x0b') {
                break;
            }
            self.pos += 1;
        }
    }

    fn expect(&mut self, ch: char) -> Result<(), FluentError> {
        self.skip_ws();
        if self.peek() != Some(ch) {
            return Err(self.syntax(format!("expected {ch:?}")));
        }
        self.pos += 1;
        Ok(())
    }

    fn parse_alt(&mut self) -> Result<Ast, FluentError> {
        let mut alts = vec![self.parse_seq()?];
        loop {
            self.skip_ws();
            if self.peek() != Some('|') {
                break;
            }
            self.pos += 1;
            alts.push(self.parse_seq()?);
        }
        if alts.len() == 1 {
            Ok(alts.pop().expect("one alternative"))
        } else {
            Ok(Ast::Alt(alts))
        }
    }

    fn parse_seq(&mut self) -> Result<Ast, FluentError> {
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            let c = self.peek();
            if c.is_none() || c == Some('|') || c == Some(')') {
                break;
            }
            let mut node = self.parse_atom()?;
            self.skip_ws();
            match self.peek() {
                Some('*') => {
                    self.pos += 1;
                    node = Ast::Rep {
                        child: Box::new(node),
                        min: 0,
                        max: None,
                    };
                }
                Some('+') => {
                    self.pos += 1;
                    node = Ast::Rep {
                        child: Box::new(node),
                        min: 1,
                        max: None,
                    };
                }
                Some('?') => {
                    self.pos += 1;
                    node = Ast::Rep {
                        child: Box::new(node),
                        min: 0,
                        max: Some(1),
                    };
                }
                _ => {}
            }
            items.push(node);
        }
        Ok(Ast::Seq(items))
    }

    fn parse_atom(&mut self) -> Result<Ast, FluentError> {
        match self.peek() {
            Some('(') => {
                self.pos += 1;
                let node = self.parse_alt()?;
                self.expect(')')?;
                Ok(node)
            }
            Some('[') => {
                let set = self.parse_set()?;
                Ok(self.class_node(set))
            }
            Some('\\') => {
                let set = self.parse_escape_set()?;
                Ok(self.class_node(set))
            }
            Some('$') => {
                self.pos += 1;
                let name = self.parse_name()?;
                match self.compiler.lookup_variable(
                    &name,
                    self.cur_name.as_deref(),
                    self.cur_idx,
                )? {
                    Some(node) => Ok(node),
                    None => Ok(self.class_node(ClassSet::empty())),
                }
            }
            Some('.') => {
                self.pos += 1;
                Ok(self.class_node(ClassSet::universe()))
            }
            Some('^') => {
                self.pos += 1;
                Ok(Ast::Anchor(AnchorKind::Sot))
            }
            other => {
                let shown = match other {
                    Some(ch) => format!("{ch:?}"),
                    None => "nil".to_string(),
                };
                Err(self.syntax(format!("unexpected {shown}")))
            }
        }
    }

    fn class_node(&mut self, set: ClassSet) -> Ast {
        let idx = self.compiler.classes.len();
        self.compiler.classes.push(set);
        Ast::Class(idx)
    }

    fn parse_name(&mut self) -> Result<String, FluentError> {
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == '_' {
                name.push(c);
                self.pos += 1;
            } else {
                break;
            }
        }
        if name.is_empty() {
            return Err(self.syntax("variable name expected"));
        }
        Ok(name)
    }

    /// A `\p{...}` / `\P{...}` escape or `\uXXXX` / escaped literal, as a set.
    fn parse_escape_set(&mut self) -> Result<ClassSet, FluentError> {
        if self.peek() == Some('\\') {
            if let Some(&next) = self.chars.get(self.pos + 1) {
                if next == 'p' || next == 'P' {
                    let negated = next == 'P';
                    self.pos += 2;
                    self.expect('{')?;
                    let close = self.chars[self.pos..]
                        .iter()
                        .position(|&c| c == '}')
                        .map(|i| i + self.pos);
                    let Some(close) = close else {
                        return Err(self.syntax("unterminated property escape"));
                    };
                    let name: String = self.chars[self.pos..close].iter().collect();
                    self.pos = close + 1;
                    return self.compiler.props.property(&name, negated);
                }
            }
        }
        self.pos += 1;
        let cp = self.escaped_char()?;
        Ok(ClassSet::from_range(cp, cp))
    }

    /// The character after a backslash: `\uXXXX`, `\u{...}`, `\x{...}` or a
    /// literal (quoted) character.
    fn escaped_char(&mut self) -> Result<u32, FluentError> {
        let Some(c) = self.peek() else {
            return Err(self.syntax("unterminated escape"));
        };
        match c {
            'u' => {
                let next = self.chars.get(self.pos + 1).copied();
                if matches!(next, Some(h) if h.is_ascii_hexdigit()) {
                    return self.four_hex();
                }
                self.bracketed_hex(4)
            }
            'x' => self.bracketed_hex(2),
            other => {
                self.pos += 1;
                Ok(other as u32)
            }
        }
    }

    fn four_hex(&mut self) -> Result<u32, FluentError> {
        self.pos += 1;
        let end = (self.pos + 4).min(self.chars.len());
        let hex: String = self.chars[self.pos..end].iter().collect();
        if hex.len() != 4 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(self.syntax("\\u escape needs four hex digits"));
        }
        self.pos += 4;
        u32::from_str_radix(&hex, 16).map_err(|_| self.syntax("\\u escape needs four hex digits"))
    }

    fn bracketed_hex(&mut self, min: usize) -> Result<u32, FluentError> {
        self.pos += 1;
        if self.peek() != Some('{') {
            return Err(self.syntax("expected {"));
        }
        let close = self.chars[self.pos..]
            .iter()
            .position(|&c| c == '}')
            .map(|i| i + self.pos);
        let Some(close) = close else {
            return Err(self.syntax("unterminated hex escape"));
        };
        let hex: String = self.chars[(self.pos + 1)..close].iter().collect();
        if hex.is_empty() || hex.len() > 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(self.syntax("bad hex escape"));
        }
        let cp = u32::from_str_radix(&hex, 16).map_err(|_| self.syntax("bad hex escape"))?;
        if cp > MAX_CP || hex.len() < min {
            return Err(self.syntax("code point out of range"));
        }
        self.pos = close + 1;
        Ok(cp)
    }

    /// `[ ... ]` — UnicodeSet: union by juxtaposition, `&` intersection
    /// and `-` difference left to right, `^` complement.
    fn parse_set(&mut self) -> Result<ClassSet, FluentError> {
        self.expect('[')?;
        self.skip_ws();
        let mut negate = false;
        if self.peek() == Some('^') {
            negate = true;
            self.pos += 1;
            self.skip_ws();
        }
        let mut acc: Option<ClassSet> = None;
        loop {
            self.skip_ws();
            let Some(c) = self.peek() else {
                return Err(self.syntax("unterminated set"));
            };
            if c == ']' {
                self.pos += 1;
                break;
            }
            if (c == '&' || c == '-') && acc.is_some() {
                self.pos += 1;
                let rhs = self.parse_set_item()?;
                let base = acc.take().expect("accumulator set above");
                acc = Some(if c == '&' {
                    base.intersect(&rhs)
                } else {
                    base.difference(&rhs)
                });
            } else {
                let item = self.parse_set_item()?;
                acc = Some(match acc {
                    Some(base) => base.union(&item),
                    None => item,
                });
            }
        }
        let acc = acc.unwrap_or_else(ClassSet::empty);
        Ok(if negate { acc.complement() } else { acc })
    }

    fn parse_set_item(&mut self) -> Result<ClassSet, FluentError> {
        self.skip_ws();
        match self.peek() {
            Some('[') => self.parse_set(),
            Some('\\') => self.parse_escape_set(),
            Some('$') => {
                self.pos += 1;
                let name = self.parse_name()?;
                match self.compiler.lookup_variable(
                    &name,
                    self.cur_name.as_deref(),
                    self.cur_idx,
                )? {
                    Some(node) => self.to_set(&node),
                    None => Ok(ClassSet::empty()),
                }
            }
            None => Err(self.syntax("unterminated set")),
            Some(c) => {
                self.pos += 1;
                Ok(ClassSet::from_range(c as u32, c as u32))
            }
        }
    }

    fn to_set(&self, node: &Ast) -> Result<ClassSet, FluentError> {
        match node {
            Ast::Class(idx) => Ok(self.compiler.classes[*idx].clone()),
            Ast::Alt(children) => {
                let mut out = ClassSet::empty();
                for child in children {
                    out = out.union(&self.to_set(child)?);
                }
                Ok(out)
            }
            Ast::Seq(children) => {
                if children.len() != 1 {
                    return Err(self.syntax("sequence in set context"));
                }
                self.to_set(&children[0])
            }
            _ => Err(self.syntax("non-class in set context")),
        }
    }
}

impl<'a> Compiler<'a> {
    fn parse_pattern(
        &mut self,
        text: &str,
        cur_name: Option<&str>,
        cur_idx: Option<usize>,
    ) -> Result<Ast, FluentError> {
        let mut parser = Parser::new(self, text, cur_name.map(str::to_string), cur_idx);
        parser.parse()
    }

    /// Variable resolution (the TR35 inheritance as textual substitution):
    /// a reference to `$X` anywhere resolves to the FINAL definition of
    /// `$X` — the locale's redefinition — so root variables that mention
    /// `$X` see the locale's class. A self-reference inside a definition
    /// resolves to the PREVIOUS definition of the same variable; with
    /// none, or a variable defined nowhere (`$FE`), the empty set.
    fn lookup_variable(
        &mut self,
        name: &str,
        cur_name: Option<&str>,
        cur_idx: Option<usize>,
    ) -> Result<Option<Ast>, FluentError> {
        let id = format!("${name}");
        if cur_name == Some(id.as_str()) {
            let Some(idx) = cur_idx else {
                return self.var_value(&id, None);
            };
            if idx == 0 {
                return Ok(None);
            }
            return self.var_value(&id, Some(idx - 1));
        }
        self.var_value(&id, None)
    }

    fn var_value(&mut self, name: &str, index: Option<usize>) -> Result<Option<Ast>, FluentError> {
        let Some(defs) = self.var_defs.get(name) else {
            return Ok(None);
        };
        if defs.is_empty() {
            return Ok(None);
        }
        let idx = match index {
            Some(i) => i,
            None => defs.len() - 1,
        };
        let text = defs[idx].trim().to_string();
        let key = (name.to_string(), idx);
        if let Some(node) = self.var_values.get(&key) {
            return Ok(Some(node.clone()));
        }
        if self.var_resolving.contains(&key) {
            return Err(cldr_error(format!(
                "segmentation: circular variable definition ${name}"
            )));
        }
        self.var_resolving.push(key.clone());
        let result = if text == "(?!.)" {
            Ok(Ast::Anchor(AnchorKind::Eot))
        } else {
            self.parse_pattern(&text, Some(name), Some(idx))
        };
        self.var_resolving.pop();
        let node = result?;
        self.var_values.insert(key, node.clone());
        Ok(Some(node))
    }

    /// The set value of a variable-resolution AST (for the transform
    /// rules' capture/ignore/target sets).
    fn to_set(&self, node: &Ast) -> Result<ClassSet, FluentError> {
        match node {
            Ast::Class(idx) => Ok(self.classes[*idx].clone()),
            Ast::Alt(children) => {
                let mut out = ClassSet::empty();
                for child in children {
                    out = out.union(&self.to_set(child)?);
                }
                Ok(out)
            }
            Ast::Seq(children) => {
                if children.len() != 1 {
                    return Err(cldr_error("segmentation: sequence in set context"));
                }
                self.to_set(&children[0])
            }
            _ => Err(cldr_error("segmentation: non-class in set context")),
        }
    }
}

/// A rule id as an exact decimal number (the ids are decimal numbers, so
/// 8 < 8.1 < 9 < 15.3 < 15.11).
#[derive(Clone, Debug, PartialEq, Eq)]
struct NumId {
    mantissa: u128,
    scale: u32,
}

impl NumId {
    fn parse(id: &str) -> Result<NumId, FluentError> {
        let invalid = || cldr_error(format!("segmentation: rule id {id:?} is not numeric"));
        let s = id.trim();
        let (int_part, frac_part) = match s.split_once('.') {
            Some((int_part, frac_part)) => (int_part, frac_part),
            None => (s, ""),
        };
        if int_part.is_empty() || !int_part.chars().all(|c| c.is_ascii_digit()) {
            return Err(invalid());
        }
        if !frac_part.chars().all(|c| c.is_ascii_digit()) {
            return Err(invalid());
        }
        let mut mantissa: u128 = int_part.parse().map_err(|_| invalid())?;
        let mut scale = 0u32;
        for ch in frac_part.chars() {
            mantissa = mantissa
                .checked_mul(10)
                .and_then(|m| m.checked_add((ch as u8 - b'0') as u128))
                .ok_or_else(invalid)?;
            scale += 1;
        }
        while scale > 0 && mantissa % 10 == 0 {
            mantissa /= 10;
            scale -= 1;
        }
        Ok(NumId { mantissa, scale })
    }

    fn cmp_num(&self, other: &NumId) -> std::cmp::Ordering {
        if self.scale == other.scale {
            self.mantissa.cmp(&other.mantissa)
        } else if self.scale < other.scale {
            let scaled = self
                .mantissa
                .saturating_mul(10u128.saturating_pow(other.scale - self.scale));
            scaled.cmp(&other.mantissa)
        } else {
            let scaled = other
                .mantissa
                .saturating_mul(10u128.saturating_pow(self.scale - other.scale));
            self.mantissa.cmp(&scaled)
        }
    }
}

impl PartialOrd for NumId {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for NumId {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.cmp_num(other)
    }
}

/// Compiled rule pattern nodes — the matcher over a class-flag array.
/// Single-class atoms become bit-mask tests (`Class`), single-class
/// quantifiers become run walks (`Star`, `Plus`, `Maybe`), anchors stay
/// zero-width checks, and everything else is a sequence / alternation /
/// repetition of them.
#[derive(Clone, Debug)]
enum CPat {
    Class(u128),
    Star(u128),
    Plus(u128),
    Maybe(u128),
    Anchor(AnchorKind),
    Seq(Vec<CPat>),
    Alt(Vec<CPat>),
    Rep {
        child: Box<CPat>,
        min: usize,
        max: Option<usize>,
    },
}

/// A class-registry entry: the set and its assigned mask bit.
struct ClassEntry {
    set: ClassSet,
    mask: u128,
}

struct IgnoreRule {
    num: NumId,
    cap_node: usize,
    ign_node: usize,
}

struct RemapRule {
    node: usize,
    #[allow(dead_code)]
    num: NumId,
}

enum RawStep {
    Rule {
        num: NumId,
        no_break: bool,
        left: Ast,
        right: Ast,
    },
    Pair {
        num: NumId,
    },
    Remap {
        num: NumId,
    },
}

enum StepKind {
    Rule {
        no_break: bool,
        raw: bool,
        left: CPat,
        right: CPat,
    },
    Pair,
    Remap,
}

struct Step {
    #[allow(dead_code)]
    num: NumId,
    kind: StepKind,
}

fn compile_pattern(node: &Ast, dir: i32, masks: &[u128]) -> Result<CPat, FluentError> {
    match node {
        Ast::Class(idx) => Ok(CPat::Class(masks[*idx])),
        Ast::Anchor(kind) => Ok(CPat::Anchor(*kind)),
        Ast::Alt(children) => {
            let mut kids = Vec::with_capacity(children.len());
            for child in children {
                kids.push(compile_pattern(child, dir, masks)?);
            }
            if kids.iter().all(|kid| matches!(kid, CPat::Class(_))) {
                let mut mask = 0u128;
                for kid in &kids {
                    if let CPat::Class(k) = kid {
                        mask |= k;
                    }
                }
                Ok(CPat::Class(mask))
            } else {
                Ok(CPat::Alt(kids))
            }
        }
        Ast::Seq(children) => {
            let ordered: Vec<&Ast> = if dir == 1 {
                children.iter().collect()
            } else {
                children.iter().rev().collect()
            };
            let mut kids = Vec::with_capacity(ordered.len());
            for child in ordered {
                kids.push(compile_pattern(child, dir, masks)?);
            }
            if kids.is_empty() {
                Ok(CPat::Seq(kids))
            } else if kids.len() == 1 {
                Ok(kids.pop().expect("one element"))
            } else {
                Ok(CPat::Seq(kids))
            }
        }
        Ast::Rep { child, min, max } => {
            let compiled = compile_pattern(child, dir, masks)?;
            if let CPat::Class(mask) = compiled {
                if *min == 0 && max.is_none() {
                    Ok(CPat::Star(mask))
                } else if *min == 1 && max.is_none() {
                    Ok(CPat::Plus(mask))
                } else if *min == 0 && *max == Some(1) {
                    Ok(CPat::Maybe(mask))
                } else {
                    Ok(CPat::Rep {
                        child: Box::new(CPat::Class(mask)),
                        min: *min,
                        max: *max,
                    })
                }
            } else {
                Ok(CPat::Rep {
                    child: Box::new(compiled),
                    min: *min,
                    max: *max,
                })
            }
        }
    }
}

/// A compiled ruleset for one break kind and resolved locale: the merged
/// rule chain, the class registry and the per-code-point flag cache. One
/// instance lives per Context.
pub(crate) struct Ruleset {
    kind: String,
    #[allow(dead_code)]
    locale: Option<String>,
    classes: Vec<ClassEntry>,
    steps: Vec<Step>,
    ignore: Option<IgnoreRule>,
    remap: Option<RemapRule>,
    cap_mask: u128,
    ign_mask: u128,
    remap_mask: u128,
    remap_flags: u128,
    cp_cache: Mutex<HashMap<u32, u128>>,
}

fn section_array<'v>(section: &'v Value, key: &str) -> &'v [Value] {
    section
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn push_vars(defs: &mut HashMap<String, Vec<String>>, section: &Value) {
    for variable in section_array(section, "variables") {
        let id = variable.get("id").and_then(Value::as_str).unwrap_or("");
        let definition = variable
            .get("definition")
            .and_then(Value::as_str)
            .unwrap_or("");
        defs.entry(id.to_string())
            .or_default()
            .push(definition.to_string());
    }
}

fn merge_rules(section: &Value, order: &mut Vec<String>, merged: &mut HashMap<String, String>) {
    for rule in section_array(section, "rules") {
        let id = rule.get("id").and_then(Value::as_str).unwrap_or("");
        let text = rule.get("rule").and_then(Value::as_str).unwrap_or("");
        if !merged.contains_key(id) {
            order.push(id.to_string());
        }
        merged.insert(id.to_string(), text.to_string());
    }
}

fn split_named_capture(lhs: &str) -> Result<(String, String), FluentError> {
    // lhs starts with "(?<X>"; the inner pattern runs to the matching ')'.
    let start = 5;
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < lhs.len() {
        let ch = lhs[i..].chars().next().expect("char at byte index");
        if ch == '[' {
            let close = lhs[i..].find(']').map(|p| i + p);
            let Some(close) = close else {
                return Err(cldr_error(format!(
                    "segmentation: unterminated set in {lhs:?}"
                )));
            };
            i = close + 1;
            continue;
        } else if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return Ok((lhs[start..i].to_string(), lhs[i + 1..].to_string()));
            }
        }
        i += ch.len_utf8();
    }
    Err(cldr_error(format!(
        "segmentation: unterminated capture in {lhs:?}"
    )))
}

#[allow(clippy::too_many_arguments)]
fn compile_ignore(
    compiler: &mut Compiler<'_>,
    id: &str,
    num: &NumId,
    lhs: &str,
    rhs: &str,
    raw_steps: &mut Vec<RawStep>,
    ignore: &mut Option<IgnoreRule>,
) -> Result<(), FluentError> {
    let (inner, rest) = split_named_capture(lhs)?;
    let s = rest.trim();
    if !(s.starts_with('(') && s.ends_with(")*") && rhs == "${X}") {
        return Err(cldr_error(format!(
            "segmentation: unsupported transform rule {id:?}: {lhs}"
        )));
    }
    let capture = compiler.parse_pattern(&inner, None, None)?;
    let ignore_inner: String = s[1..s.len() - 2].to_string();
    let ignore_ast = compiler.parse_pattern(&ignore_inner, None, None)?;
    if ignore.is_some() {
        return Err(cldr_error(format!(
            "segmentation: ignore rule {id:?} has two ignore rules"
        )));
    }
    let capture_set = compiler.to_set(&capture)?;
    let ignore_set = compiler.to_set(&ignore_ast)?;
    let cap_node = compiler.classes.len();
    compiler.classes.push(capture_set);
    let ign_node = compiler.classes.len();
    compiler.classes.push(ignore_set);
    *ignore = Some(IgnoreRule {
        num: num.clone(),
        cap_node,
        ign_node,
    });
    raw_steps.push(RawStep::Pair { num: num.clone() });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn compile_remap(
    compiler: &mut Compiler<'_>,
    id: &str,
    num: &NumId,
    lhs: &str,
    rhs: &str,
    raw_steps: &mut Vec<RawStep>,
    remap: &mut Option<RemapRule>,
) -> Result<(), FluentError> {
    let target_name: Option<String> = if let Some(rest) = rhs.strip_prefix('$') {
        Some(rest.to_string())
    } else if rhs == "A" {
        Some("AL".to_string())
    } else {
        None
    };
    let target_node = match &target_name {
        Some(name) => compiler.var_value(&format!("${name}"), None)?,
        None => None,
    };
    let Some(target_node) = target_node else {
        return Err(cldr_error(format!(
            "segmentation: unsupported remap rule {id:?} (target {rhs:?})"
        )));
    };
    let lhs_ast = compiler.parse_pattern(lhs, None, None)?;
    let lhs_set = compiler.to_set(&lhs_ast)?;
    let target_set = compiler.to_set(&target_node)?;
    if !target_set.member(REMAP_REPRESENTATIVE) {
        return Err(cldr_error(format!(
            "segmentation: remap target {rhs:?} lacks the representative code point"
        )));
    }
    let node = compiler.classes.len();
    compiler.classes.push(lhs_set);
    *remap = Some(RemapRule {
        num: num.clone(),
        node,
    });
    raw_steps.push(RawStep::Remap { num: num.clone() });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn compile_transform(
    compiler: &mut Compiler<'_>,
    id: &str,
    num: &NumId,
    text: &str,
    raw_steps: &mut Vec<RawStep>,
    ignore: &mut Option<IgnoreRule>,
    remap: &mut Option<RemapRule>,
) -> Result<(), FluentError> {
    let arrow = text.find('→').expect("caller saw the arrow");
    let arrow_len = '→'.len_utf8();
    let lhs = text[..arrow].trim();
    let rhs = text[arrow + arrow_len..].trim();
    if lhs.starts_with("(?<X>") {
        compile_ignore(compiler, id, num, lhs, rhs, raw_steps, ignore)
    } else {
        compile_remap(compiler, id, num, lhs, rhs, raw_steps, remap)
    }
}

fn compile_boundary(
    compiler: &mut Compiler<'_>,
    num: NumId,
    text: &str,
    raw_steps: &mut Vec<RawStep>,
) -> Result<(), FluentError> {
    let mut marker: Option<(usize, char)> = None;
    for (byte_idx, ch) in text.char_indices() {
        if ch == '×' || ch == '÷' {
            marker = Some((byte_idx, ch));
            break;
        }
    }
    let Some((byte_idx, symbol)) = marker else {
        return Err(cldr_error(format!(
            "segmentation: rule without a break marker: {text:?}"
        )));
    };
    let left = compiler.parse_pattern(&text[..byte_idx], None, None)?;
    let right = compiler.parse_pattern(&text[byte_idx + symbol.len_utf8()..], None, None)?;
    raw_steps.push(RawStep::Rule {
        num,
        no_break: symbol == '×',
        left,
        right,
    });
    Ok(())
}

fn mask_for(classes: &[ClassEntry], cp: u32) -> u128 {
    let mut mask = 0u128;
    for entry in classes {
        if entry.set.member(cp) {
            mask |= entry.mask;
        }
    }
    mask
}

impl Ruleset {
    pub(crate) fn new(
        kind: &str,
        locale: Option<&str>,
        rules_artifact: &Value,
        props_artifact: &Value,
    ) -> Result<Ruleset, FluentError> {
        let rulesets = rules_artifact
            .get("rulesets")
            .and_then(Value::as_object)
            .ok_or_else(|| cldr_error("segmentation-rules.json carries no rulesets"))?;
        let root = rulesets.get(kind).ok_or_else(|| {
            cldr_error(format!(
                "segmentation: no {kind} ruleset in segmentation-rules.json"
            ))
        })?;
        let loc = locale.and_then(|key| {
            rules_artifact
                .get("locales")
                .and_then(Value::as_object)
                .and_then(|locales| locales.get(key))
                .and_then(|section| section.get(kind))
        });

        let mut var_defs: HashMap<String, Vec<String>> = HashMap::new();
        push_vars(&mut var_defs, root);
        if let Some(loc) = loc {
            push_vars(&mut var_defs, loc);
        }

        // Merge the rule chains by id (a later definition wins: the
        // locale's rule overrides the root rule of the same id).
        let mut order: Vec<String> = Vec::new();
        let mut merged: HashMap<String, String> = HashMap::new();
        merge_rules(root, &mut order, &mut merged);
        if let Some(loc) = loc {
            merge_rules(loc, &mut order, &mut merged);
        }

        let mut sorted: Vec<(NumId, String, String)> = Vec::with_capacity(order.len());
        for id in order {
            let text = merged.get(&id).cloned().unwrap_or_default();
            sorted.push((NumId::parse(&id)?, id, text));
        }
        sorted.sort_by(|a, b| a.0.cmp(&b.0));

        let mut compiler = Compiler {
            props: Properties::new(props_artifact)?,
            classes: Vec::new(),
            var_defs,
            var_values: HashMap::new(),
            var_resolving: Vec::new(),
        };
        let mut raw_steps: Vec<RawStep> = Vec::new();
        let mut ignore: Option<IgnoreRule> = None;
        let mut remap: Option<RemapRule> = None;
        for (num, id, text) in &sorted {
            if text.trim().is_empty() {
                continue; // an empty rule deletes the rule
            }
            if text.contains('→') {
                compile_transform(
                    &mut compiler,
                    id,
                    num,
                    text,
                    &mut raw_steps,
                    &mut ignore,
                    &mut remap,
                )?;
            } else {
                compile_boundary(&mut compiler, num.clone(), text, &mut raw_steps)?;
            }
        }
        if remap.is_some() && ignore.is_none() {
            return Err(cldr_error(
                "segmentation: remap rule without an ignore rule",
            ));
        }

        let n_classes = compiler.classes.len();
        if n_classes > 128 {
            return Err(cldr_error(
                "segmentation: more than 128 character classes in a ruleset",
            ));
        }
        let masks: Vec<u128> = (0..n_classes).map(|i| 1u128 << i).collect();
        let classes: Vec<ClassEntry> = compiler
            .classes
            .drain(..)
            .zip(masks.iter().copied())
            .map(|(set, mask)| ClassEntry { set, mask })
            .collect();

        let ignore_num: Option<NumId> = ignore.as_ref().map(|rule| rule.num.clone());
        let mut steps: Vec<Step> = Vec::with_capacity(raw_steps.len());
        for raw in raw_steps {
            let (num, kind) = match raw {
                RawStep::Rule {
                    num,
                    no_break,
                    left,
                    right,
                } => {
                    let raw_side = ignore_num.as_ref().map(|ign| num < *ign).unwrap_or(true);
                    let left_pat = compile_pattern(&left, -1, &masks)?;
                    let right_pat = compile_pattern(&right, 1, &masks)?;
                    (
                        num,
                        StepKind::Rule {
                            no_break,
                            raw: raw_side,
                            left: left_pat,
                            right: right_pat,
                        },
                    )
                }
                RawStep::Pair { num } => (num, StepKind::Pair),
                RawStep::Remap { num } => (num, StepKind::Remap),
            };
            steps.push(Step { num, kind });
        }

        let cap_mask = ignore
            .as_ref()
            .map(|rule| classes[rule.cap_node].mask)
            .unwrap_or(0);
        let ign_mask = ignore
            .as_ref()
            .map(|rule| classes[rule.ign_node].mask)
            .unwrap_or(0);
        let remap_mask = remap
            .as_ref()
            .map(|rule| classes[rule.node].mask)
            .unwrap_or(0);
        let remap_flags = if remap.is_some() {
            mask_for(&classes, REMAP_REPRESENTATIVE)
        } else {
            0
        };

        Ok(Ruleset {
            kind: kind.to_string(),
            locale: locale.map(str::to_string),
            classes,
            steps,
            ignore,
            remap,
            cap_mask,
            ign_mask,
            remap_mask,
            remap_flags,
            cp_cache: Mutex::new(HashMap::new()),
        })
    }

    fn flags_for(&self, cp: u32) -> u128 {
        {
            let cache = self
                .cp_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(&mask) = cache.get(&cp) {
                return mask;
            }
        }
        let mask = mask_for(&self.classes, cp);
        {
            let mut cache = self
                .cp_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if cache.len() < 65_536 {
                cache.insert(cp, mask);
            }
        }
        mask
    }

    /// The boundary offsets (Unicode code point indices) of text. For the
    /// UAX #29 kinds (grapheme, word, sentence) the list always starts
    /// with 0 and ends with the text length — `[0]` for the empty text.
    /// The UAX #14 line opportunities have no start offset (LB2: never
    /// break at the start of text; LB3: always break at the end) — the
    /// list is every break position in `(0, n]`, ending with `n`; `[]` for
    /// the empty text.
    pub(crate) fn boundaries(&self, text: &str) -> Vec<usize> {
        let cps: Vec<u32> = text.chars().map(|c| c as u32).collect();
        let n = cps.len();
        if n == 0 {
            return if self.kind == "line" {
                Vec::new()
            } else {
                vec![0]
            };
        }
        let raw: Vec<u128> = cps.iter().map(|&cp| self.flags_for(cp)).collect();
        let (attached, pos_to_unit, unit_flags): (
            Option<Vec<bool>>,
            Option<Vec<usize>>,
            Vec<u128>,
        ) = if self.ignore.is_some() {
            let a = self.attachment_map(&raw);
            let (units, p2u) = self.build_units(&raw, &a);
            (Some(a), Some(p2u), units)
        } else {
            (None, None, Vec::new())
        };
        let (flags, un): (&[u128], usize) = if self.ignore.is_some() {
            (&unit_flags, unit_flags.len())
        } else {
            (&raw, raw.len())
        };
        let mut out: Vec<usize> = if self.kind == "line" {
            Vec::new()
        } else {
            vec![0]
        };
        for p in 1..n {
            if self.is_break(
                p,
                attached.as_deref(),
                pos_to_unit.as_deref(),
                &raw,
                n,
                flags,
                un,
            ) {
                out.push(p);
            }
        }
        out.push(n);
        out
    }

    /// The substrings between consecutive boundary offsets.
    pub(crate) fn segments(&self, text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        if chars.is_empty() {
            return Vec::new();
        }
        let mut bounds = self.boundaries(text);
        if bounds.first() != Some(&0) {
            bounds.insert(0, 0);
        }
        bounds
            .windows(2)
            .map(|pair| chars[pair[0]..pair[1]].iter().collect())
            .collect()
    }

    /// The attachment map of the ignore rule: position i is attached when
    /// it is an ignore character whose previous raw character matches the
    /// capture class (`[^SEP]`) — the pair rule `(¬SEP) × IGN` holds at the
    /// boundary i-1 | i.
    fn attachment_map(&self, raw: &[u128]) -> Vec<bool> {
        let n = raw.len();
        let mut attached = vec![false; n];
        for i in 1..n {
            if (raw[i] & self.ign_mask) != 0 && (raw[i - 1] & self.cap_mask) != 0 {
                attached[i] = true;
            }
        }
        attached
    }

    /// The resolved unit sequence the post-ignore rules match on: one unit
    /// per base character with its attached ignore characters collapsed
    /// into it; an unattached ignore character matching the remap rule's
    /// left side is a unit of its own classified as the remap target.
    /// `pos_to_unit` maps an original boundary position to the unit
    /// boundary index.
    fn build_units(&self, raw: &[u128], attached: &[bool]) -> (Vec<u128>, Vec<usize>) {
        let n = raw.len();
        let mut flags: Vec<u128> = Vec::new();
        let mut pos_to_unit = vec![0usize; n + 1];
        for i in 0..n {
            pos_to_unit[i] = flags.len();
            if !attached[i] {
                let mut unit = raw[i];
                if self.remap.is_some()
                    && (unit & self.ign_mask) != 0
                    && (unit & self.remap_mask) != 0
                {
                    unit = self.remap_flags;
                }
                flags.push(unit);
            }
        }
        pos_to_unit[n] = flags.len();
        (flags, pos_to_unit)
    }

    /// The boundary decision at position p (between p - 1 and p): the
    /// first matching step wins (× → no break, ÷ → break). Rules before
    /// the ignore rule match the raw character sequence at p; the pair
    /// rule is the no-break of a boundary inside a unit; rules after it
    /// match the collapsed unit sequence at the boundary's unit index;
    /// when no step matches, the implicit Any ÷ Any breaks.
    #[allow(clippy::too_many_arguments)]
    fn is_break(
        &self,
        p: usize,
        attached: Option<&[bool]>,
        pos_to_unit: Option<&[usize]>,
        raw: &[u128],
        n: usize,
        unit_flags: &[u128],
        un: usize,
    ) -> bool {
        for step in &self.steps {
            match &step.kind {
                StepKind::Remap => continue,
                StepKind::Pair => {
                    if let Some(attached) = attached {
                        if attached[p] {
                            return false;
                        }
                    }
                }
                StepKind::Rule {
                    no_break,
                    raw: raw_rule,
                    left,
                    right,
                } => {
                    let matched = if *raw_rule {
                        match_rule(left, right, p as isize, raw, n as isize)
                    } else {
                        let up = pos_to_unit.map(|map| map[p]).unwrap_or(p);
                        match_rule(left, right, up as isize, unit_flags, un as isize)
                    };
                    if matched {
                        return !no_break;
                    }
                }
            }
        }
        true
    }
}

/// The continuation of a compiled-pattern match: given the position after
/// a complete match, decide whether the whole match succeeds.
type Cont<'a> = &'a dyn Fn(isize) -> bool;

fn match_rule(left: &CPat, right: &CPat, pos: isize, flags: &[u128], n: isize) -> bool {
    match left {
        CPat::Class(mask) => {
            let idx = pos - 1;
            if idx < 0 || idx >= n || (flags[idx as usize] & mask) == 0 {
                return false;
            }
        }
        other => {
            if !match_cpat(other, pos, -1, flags, n, &|_| true) {
                return false;
            }
        }
    }
    match right {
        CPat::Class(mask) => {
            let idx = pos;
            idx >= 0 && idx < n && (flags[idx as usize] & mask) != 0
        }
        other => match_cpat(other, pos, 1, flags, n, &|_| true),
    }
}

/// Match a compiled pattern anchored at pos, scanning in dir (+1 right,
/// -1 left); the continuation is called with each position after a
/// complete match and its truthiness decides success.
fn match_cpat(pat: &CPat, pos: isize, dir: isize, flags: &[u128], n: isize, cont: Cont) -> bool {
    match pat {
        CPat::Class(mask) => {
            let idx = if dir == 1 { pos } else { pos - 1 };
            if idx < 0 || idx >= n || (flags[idx as usize] & mask) == 0 {
                return false;
            }
            cont(pos + dir)
        }
        CPat::Star(mask) => match_star(*mask, pos, dir, flags, n, cont),
        CPat::Plus(mask) => {
            let idx = if dir == 1 { pos } else { pos - 1 };
            if idx < 0 || idx >= n || (flags[idx as usize] & mask) == 0 {
                return false;
            }
            match_star(*mask, pos + dir, dir, flags, n, cont)
        }
        CPat::Maybe(mask) => {
            let idx = if dir == 1 { pos } else { pos - 1 };
            if idx >= 0 && idx < n && (flags[idx as usize] & mask) != 0 {
                if cont(pos + dir) {
                    return true;
                }
            }
            cont(pos)
        }
        CPat::Anchor(kind) => {
            let at = match kind {
                AnchorKind::Sot => pos == 0,
                AnchorKind::Eot => pos == n,
            };
            at && cont(pos)
        }
        CPat::Seq(elements) => match_seq(elements, 0, pos, dir, flags, n, cont),
        CPat::Alt(elements) => {
            for element in elements {
                if match_cpat(element, pos, dir, flags, n, cont) {
                    return true;
                }
            }
            false
        }
        CPat::Rep { child, min, max } => match_rep(child, *min, *max, 0, pos, dir, flags, n, cont),
    }
}

fn match_seq(
    elements: &[CPat],
    i: usize,
    pos: isize,
    dir: isize,
    flags: &[u128],
    n: isize,
    cont: Cont,
) -> bool {
    if i == elements.len() {
        return cont(pos);
    }
    let next = |np: isize| match_seq(elements, i + 1, np, dir, flags, n, cont);
    match_cpat(&elements[i], pos, dir, flags, n, &next)
}

/// Zero-or-more of one class: greedy run walk with backtracking.
fn match_star(mask: u128, pos: isize, dir: isize, flags: &[u128], n: isize, cont: Cont) -> bool {
    if dir == 1 {
        let mut q = pos;
        while q < n && (flags[q as usize] & mask) != 0 {
            q += 1;
        }
        while q >= pos {
            if cont(q) {
                return true;
            }
            q -= 1;
        }
    } else {
        let mut q = pos;
        while q > 0 && (flags[(q - 1) as usize] & mask) != 0 {
            q -= 1;
        }
        while q <= pos {
            if cont(q) {
                return true;
            }
            q += 1;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn match_rep(
    child: &CPat,
    min: usize,
    max: Option<usize>,
    count: usize,
    pos: isize,
    dir: isize,
    flags: &[u128],
    n: isize,
    cont: Cont,
) -> bool {
    if max.map(|m| count < m).unwrap_or(true) {
        let next = |np: isize| {
            if np == pos {
                count + 1 >= min && cont(np)
            } else {
                match_rep(child, min, max, count + 1, np, dir, flags, n, cont)
            }
        };
        if match_cpat(child, pos, dir, flags, n, &next) {
            return true;
        }
    }
    count >= min && cont(pos)
}
