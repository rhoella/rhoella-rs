//! CLDR RBNF rule evaluator — the spellout subset the baked rule sets
//! use (CLDR 49 via unicode-org/cldr-json), ported from the Ruby
//! reference (reference/ruby/rhoella/rbnf.rb). It implements the LDML
//! algorithm (TR35, Rule-Based Number Formatting) over integers:
//!
//! * regular rules keyed by a non-negative base value (the baked key
//!   string; "11000/1000" expresses base 11000 with radix 1000)
//! * the special rules "-x" (negative), "x.x"/"0.x"/"x.0" (fraction
//!   forms; a non-integer input raises — spellout is integer-only
//!   here, loudly), "Inf"/"NaN" (never selected for integers)
//! * `<<` (the quotient number / divisor) and `>>` (the remainder)
//!   with the ICU divisor = highest power of the radix <= base;
//!   ruleset references in all four shapes: `<%%set<`, `>>%%set>`,
//!   `=%%set=`, and `=#,##0=` — a decimal FORMAT, rendered with that
//!   pattern (grouping, half-up; integer magnitudes only)
//! * `[optional]` brackets — included unless the number is an even
//!   multiple of the divisor; `[left|right]` — the TR35 alternative:
//!   the pipe's right side renders when the left bracket is omitted
//! * `$(cardinal,one{…}few{…}other{…})$` plural substitutions — the
//!   category of (number / divisor) through the plural rules
//! * multi-variant rule bodies ("a; b; c; fem;gen") render the
//!   citation variant only — the bake cuts them at the first ';'
//!
//! Anything outside this subset (fractions, `<<`/brackets in a
//! negative rule, bracket nesting, an unknown ruleset reference)
//! raises UnsupportedRuleError — never silently wrong (the
//! normative-output law).

use std::collections::HashMap;

use crate::plural_rules;
use crate::FluentError;

/// Rule syntax beyond the documented subset is carried as a
/// [`FluentError`] variant (`kind() == "UnsupportedRuleError"`; the
/// reference class: `Rhoella::Rbnf::UnsupportedRuleError`).

pub(crate) fn unsupported(message: impl Into<String>) -> FluentError {
    FluentError::UnsupportedRule(message.into())
}

#[derive(Debug, Clone)]
pub(crate) enum RbnfNode {
    Text(String),
    Sub(SubKind),
    Optional {
        left: Vec<RbnfNode>,
        right: Option<Vec<RbnfNode>>,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum SubKind {
    Left(Option<String>),
    Right(Option<String>),
    Equals(String),
    Decimal(String),
    Plural(&'static str, Vec<(String, String)>),
}

/// `text` arrives pre-cut at the first ';' (the citation variant). The
/// key is the CLDR base value verbatim: a number ("0", "1000"), a
/// number/radix pair ("11000/1000"), or a special ("-x", "x.x",
/// "Inf", …). The rule body tokenizes at construction — a malformed
/// body fails the ruleset load loudly, never at render time.
#[derive(Debug, Clone)]
pub struct Rule {
    key: String,
    radix: i128,
    number: Option<i128>,
    tokens: Vec<RbnfNode>,
    divisor_cache: std::cell::Cell<Option<i128>>,
    substitution_count: usize,
}

impl Rule {
    pub fn new(key: impl Into<String>, text: impl Into<String>) -> Result<Rule, FluentError> {
        let key = key.into();
        let text = text.into();
        let tokens = tokenize(&text)?;
        let (base, radix) = match key.split_once('/') {
            Some((base, radix)) => (base, radix),
            None => (key.as_str(), ""),
        };
        let number = base.parse::<i128>().ok();
        Ok(Rule {
            substitution_count: count_substitutions(&tokens),
            radix: if radix.is_empty() {
                10
            } else {
                radix.parse().unwrap_or(10)
            },
            number,
            key,
            tokens,
            divisor_cache: std::cell::Cell::new(None),
        })
    }

    fn numeric(&self) -> bool {
        self.number.is_some()
    }

    fn negative(&self) -> bool {
        self.key == "-x"
    }

    fn improper_fraction(&self) -> bool {
        self.key == "x.x"
    }

    fn proper_fraction(&self) -> bool {
        self.key == "0.x"
    }

    fn master(&self) -> bool {
        self.key == "x.0"
    }

    /// The ICU divisor: the highest power of the radix not exceeding
    /// the base value (the reference's float math verbatim, so
    /// selection parity holds).
    fn divisor(&self) -> i128 {
        if self.divisor_cache.get().is_none() {
            let number = self.number.expect("divisor of a numeric rule");
            let exp = if number > 0 {
                ((number as f64).ln() / (self.radix as f64).ln()).ceil() as u32
            } else {
                1
            };
            let div = self.radix.pow(exp);
            self.divisor_cache.set(Some(if div > number {
                self.radix.pow(exp - 1)
            } else {
                div
            }));
        }
        self.divisor_cache.get().expect("divisor cache")
    }

    fn even_multiple_of(&self, value: i128) -> bool {
        value % self.divisor() == 0
    }
}

/// The evaluator's number: an integer (the original surface) or a
/// decimal for the fraction subset — the sign, the integer part and
/// the fraction digits (trailing zeros stripped; a Decimal exists only
/// when the fraction part is nonzero).
#[derive(Debug, Clone, PartialEq)]
pub enum RbnfNumber {
    Integer(i128),
    Decimal { negative: bool, int_part: i128, frac: String },
}

impl RbnfNumber {
    pub fn parse(text: &str) -> Result<RbnfNumber, FluentError> {
        let (negative, rest) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (int_text, frac_text) = match rest.split_once('.') {
            Some((int_text, frac_text)) => (int_text, frac_text),
            None => (rest, ""),
        };
        let valid = !int_text.is_empty()
            && int_text.bytes().all(|b| b.is_ascii_digit())
            && frac_text.bytes().all(|b| b.is_ascii_digit());
        if !valid {
            return Err(unsupported(format!("not a number: {text:?}")));
        }
        let int_part: i128 = int_text
            .parse()
            .map_err(|_| unsupported(format!("not a number: {text:?}")))?;
        let frac = frac_text.trim_end_matches('0');
        if frac.is_empty() {
            Ok(RbnfNumber::Integer(if negative { -int_part } else { int_part }))
        } else {
            Ok(RbnfNumber::Decimal { negative, int_part, frac: frac.to_string() })
        }
    }

    fn is_decimal(&self) -> bool {
        matches!(self, RbnfNumber::Decimal { .. })
    }

    fn int_part(&self) -> i128 {
        match self {
            RbnfNumber::Integer(value) => value.abs(),
            RbnfNumber::Decimal { int_part, .. } => *int_part,
        }
    }

    fn frac_digits(&self) -> Option<&str> {
        match self {
            RbnfNumber::Decimal { frac, .. } => Some(frac),
            RbnfNumber::Integer(_) => None,
        }
    }

    fn abs_number(&self) -> RbnfNumber {
        match self {
            RbnfNumber::Integer(value) => RbnfNumber::Integer(value.abs()),
            RbnfNumber::Decimal { int_part, frac, .. } => RbnfNumber::Decimal {
                negative: false,
                int_part: *int_part,
                frac: frac.clone(),
            },
        }
    }
}

impl std::fmt::Display for RbnfNumber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RbnfNumber::Integer(value) => write!(f, "{value}"),
            RbnfNumber::Decimal { negative, int_part, frac } => write!(
                f,
                "{}{int_part}.{frac}",
                if *negative { "-" } else { "" }
            ),
        }
    }
}

fn count_substitutions(tree: &[RbnfNode]) -> usize {
    tree.iter()
        .map(|node| match node {
            RbnfNode::Sub(_) => 1,
            RbnfNode::Optional { left, right } => {
                count_substitutions(left) + right.as_ref().map_or(0, |r| count_substitutions(r))
            }
            RbnfNode::Text(_) => 0,
        })
        .sum()
}

// ---------------------------------------------------------------------------
// The tokenizer: the reference scans one ordered-alternation regex
// UNANCHORED from the scan position — the span between matches is
// literal text. These helpers scan token-by-token at an exact
// position, in the regex's alternative order ("=%%set=" before
// "=#,##0=", ">%%set>" before ">>").
// ---------------------------------------------------------------------------

enum Tok {
    Plural {
        ptype: &'static str,
        cases: Vec<(String, String)>,
    },
    ERef(String),
    Dec(String),
    LRef(String),
    RRef(String),
    LArrow,
    RArrow,
    Open,
    Close,
    Pipe,
    Pattern(String),
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

/// One token scan at an exact position; None when no alternative
/// matches there (the caller advances one literal character).
fn token_at(text: &str, pos: usize) -> Option<(Tok, usize)> {
    let bytes = text.as_bytes();
    let byte = *bytes.get(pos)?;
    match byte {
        b'$' => {
            for ptype in ["cardinal", "ordinal"] {
                let head = format!("$({ptype},");
                if text[pos..].starts_with(&head) {
                    let body_at = pos + head.len();
                    let rest = &text[body_at..];
                    let close = rest.find(')')?;
                    let cases_text = &rest[..close];
                    rest[close..].strip_prefix(")$")?;
                    return Some((
                        Tok::Plural {
                            ptype,
                            cases: plural_cases(cases_text),
                        },
                        body_at + close + 2,
                    ));
                }
            }
            None
        }
        b'=' => {
            // `=(?<eref>%%?[A-Za-z0-9_-]+)=` first, then
            // `=(?<dec>[0#][0#,.]*)=`.
            let mut at = pos + 1;
            if bytes.get(at) == Some(&b'%') {
                at += 1;
                if bytes.get(at) == Some(&b'%') {
                    at += 1;
                }
            }
            let name_at = at;
            while at < bytes.len() && is_name_byte(bytes[at]) {
                at += 1;
            }
            if at > name_at && bytes.get(at) == Some(&b'=') {
                return Some((Tok::ERef(text[pos + 1..at].to_string()), at + 1));
            }
            let after = pos + 1;
            if matches!(bytes.get(after), Some(b'0') | Some(b'#')) {
                let mut at = after;
                while at < bytes.len() && matches!(bytes[at], b'0' | b'#' | b',' | b'.') {
                    at += 1;
                }
                if bytes.get(at) == Some(&b'=') {
                    return Some((Tok::Dec(text[after..at].to_string()), at + 1));
                }
            }
            None
        }
        b'<' => {
            let mut at = pos + 1;
            if bytes.get(at) == Some(&b'%') {
                at += 1;
                if bytes.get(at) == Some(&b'%') {
                    at += 1;
                }
            }
            let name_at = at;
            while at < bytes.len() && is_name_byte(bytes[at]) {
                at += 1;
            }
            if at > name_at && bytes.get(at) == Some(&b'<') {
                return Some((Tok::LRef(text[pos + 1..at].to_string()), at + 1));
            }
            if text[pos..].starts_with("<<") {
                return Some((Tok::LArrow, pos + 2));
            }
            None
        }
        b'>' => {
            let mut at = pos + 1;
            if bytes.get(at) == Some(&b'%') {
                at += 1;
                if bytes.get(at) == Some(&b'%') {
                    at += 1;
                }
            }
            let name_at = at;
            while at < bytes.len() && is_name_byte(bytes[at]) {
                at += 1;
            }
            if at > name_at && bytes.get(at) == Some(&b'>') {
                return Some((Tok::RRef(text[pos + 1..at].to_string()), at + 1));
            }
            let mut at = pos + 1;
            while at < bytes.len() && bytes[at] == b'>' && at - pos < 3 {
                at += 1;
            }
            Some((Tok::RArrow, at))
        }
        b'[' => Some((Tok::Open, pos + 1)),
        b']' => Some((Tok::Close, pos + 1)),
        b'|' => Some((Tok::Pipe, pos + 1)),
        b'0' | b'#' => {
            let mut at = pos + 1;
            while at < bytes.len() && matches!(bytes[at], b'0' | b'#' | b',' | b'.') {
                at += 1;
            }
            Some((Tok::Pattern(text[pos..at].to_string()), at))
        }
        _ => None,
    }
}

/// The reference: `cases.scan(/([A-Za-z]+)\{([^}]*)\}/).to_h` — later
/// duplicates overwrite.
fn plural_cases(cases: &str) -> Vec<(String, String)> {
    let bytes = cases.as_bytes();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if !bytes[at].is_ascii_alphabetic() {
            at += 1;
            continue;
        }
        let name_at = at;
        while at < bytes.len() && bytes[at].is_ascii_alphabetic() {
            at += 1;
        }
        if bytes.get(at) != Some(&b'{') {
            continue;
        }
        let body_at = at + 1;
        let Some(close) = cases[body_at..].find('}') else {
            continue;
        };
        let name = cases[name_at..at].to_string();
        let body = cases[body_at..body_at + close].to_string();
        match out.iter_mut().find(|(key, _)| *key == name) {
            Some(entry) => entry.1 = body,
            None => out.push((name, body)),
        }
        at = body_at + close + 1;
    }
    out
}

// The token tree under construction: open optionals live in an arena
// while their arms fill (done nodes embed directly; the arms
// reference arena slots — a strict tree, one parent per node).
#[derive(Debug)]
enum NodeRef {
    Done(RbnfNode),
    Idx(usize),
}

#[derive(Debug)]
enum Pending {
    Open {
        left: Vec<NodeRef>,
        right: Option<Vec<NodeRef>>,
    },
    Taken,
}

#[derive(Debug)]
enum Frame {
    Root,
    Open(usize, Arm),
}

#[derive(Debug, Clone, Copy)]
enum Arm {
    Left,
    Right,
}

enum Target<'a> {
    Root(&'a mut Vec<NodeRef>),
    Arm(&'a mut Vec<NodeRef>),
}

/// Tokenizes one rule body into a tree: a list of
/// text / substitution nodes, with brackets parsed to optional
/// groups (right is None without a pipe).
pub(crate) fn tokenize(text: &str) -> Result<Vec<RbnfNode>, FluentError> {
    let mut root: Vec<NodeRef> = Vec::new();
    let mut arena: Vec<Pending> = Vec::new();
    let mut stack: Vec<Frame> = vec![Frame::Root];
    let mut pos = 0;
    let mut literal = String::new();
    while pos < text.len() {
        match token_at(text, pos) {
            Some((tok, end)) => {
                if !literal.is_empty() {
                    push_done(
                        &mut root,
                        &mut arena,
                        &mut stack,
                        RbnfNode::Text(std::mem::take(&mut literal)),
                    );
                }
                emit(tok, &mut root, &mut arena, &mut stack)?;
                pos = end;
            }
            None => {
                let ch = text[pos..].chars().next().expect("a char at pos");
                literal.push(ch);
                pos += ch.len_utf8();
            }
        }
    }
    if !literal.is_empty() {
        push_done(&mut root, &mut arena, &mut stack, RbnfNode::Text(literal));
    }
    if stack.len() > 1 {
        return Err(unsupported(format!(
            "unclosed bracket in rbnf rule {text:?}"
        )));
    }
    let nodes = root
        .drain(..)
        .map(|node_ref| materialize(node_ref, &mut arena))
        .collect();
    Ok(nodes)
}

fn current_arm<'a>(
    root: &'a mut Vec<NodeRef>,
    arena: &'a mut [Pending],
    stack: &'a [Frame],
) -> Result<Target<'a>, FluentError> {
    match stack.last() {
        Some(Frame::Root) => Ok(Target::Root(root)),
        Some(Frame::Open(index, arm)) => match arena.get_mut(*index) {
            Some(Pending::Open { left, right }) => match arm {
                Arm::Left => Ok(Target::Arm(left)),
                Arm::Right => {
                    Ok(Target::Arm(right.as_mut().ok_or_else(|| {
                        unsupported("| outside brackets in rbnf rule")
                    })?))
                }
            },
            _ => unreachable!("an open frame always has its arena slot"),
        },
        None => unreachable!("the root frame never pops"),
    }
}

fn push_done(root: &mut Vec<NodeRef>, arena: &mut [Pending], stack: &mut [Frame], node: RbnfNode) {
    match current_arm(root, arena, stack) {
        Ok(Target::Root(arm)) | Ok(Target::Arm(arm)) => arm.push(NodeRef::Done(node)),
        Err(_) => unreachable!("pushes only happen with the root frame present"),
    }
}

fn emit(
    tok: Tok,
    root: &mut Vec<NodeRef>,
    arena: &mut Vec<Pending>,
    stack: &mut Vec<Frame>,
) -> Result<(), FluentError> {
    match tok {
        Tok::Open => {
            arena.push(Pending::Open {
                left: Vec::new(),
                right: None,
            });
            let index = arena.len() - 1;
            match current_arm(root, arena, stack) {
                Ok(Target::Root(arm)) | Ok(Target::Arm(arm)) => arm.push(NodeRef::Idx(index)),
                Err(_) => unreachable!("the root frame never pops"),
            }
            stack.push(Frame::Open(index, Arm::Left));
            Ok(())
        }
        Tok::Close => {
            if stack.len() == 1 {
                return Err(unsupported("unmatched ] in rbnf rule"));
            }
            stack.pop();
            Ok(())
        }
        Tok::Pipe => match stack.last_mut() {
            Some(Frame::Open(index, Arm::Left)) => {
                let index = *index;
                match arena.get_mut(index) {
                    Some(Pending::Open { right, .. }) => {
                        *right = Some(Vec::new());
                    }
                    _ => unreachable!("an open frame always has its arena slot"),
                }
                stack.pop();
                stack.push(Frame::Open(index, Arm::Right));
                Ok(())
            }
            Some(Frame::Open(_, Arm::Right)) => Err(unsupported("nested | in rbnf rule")),
            _ => Err(unsupported("| outside brackets in rbnf rule")),
        },
        Tok::LArrow => {
            push_done(root, arena, stack, RbnfNode::Sub(SubKind::Left(None)));
            Ok(())
        }
        Tok::RArrow => {
            push_done(root, arena, stack, RbnfNode::Sub(SubKind::Right(None)));
            Ok(())
        }
        Tok::LRef(name) => {
            push_done(root, arena, stack, RbnfNode::Sub(SubKind::Left(Some(name))));
            Ok(())
        }
        Tok::RRef(name) => {
            push_done(
                root,
                arena,
                stack,
                RbnfNode::Sub(SubKind::Right(Some(name))),
            );
            Ok(())
        }
        Tok::ERef(name) => {
            push_done(root, arena, stack, RbnfNode::Sub(SubKind::Equals(name)));
            Ok(())
        }
        Tok::Dec(pattern) => {
            push_done(root, arena, stack, RbnfNode::Sub(SubKind::Decimal(pattern)));
            Ok(())
        }
        Tok::Plural { ptype, cases } => {
            push_done(
                root,
                arena,
                stack,
                RbnfNode::Sub(SubKind::Plural(ptype, cases)),
            );
            Ok(())
        }
        Tok::Pattern(value) => {
            // A bare decimal pattern outside '=' is plaintext (the ICU
            // spellout rules never rely on it; the reference does the
            // same).
            push_done(root, arena, stack, RbnfNode::Text(value));
            Ok(())
        }
    }
}

fn materialize(node_ref: NodeRef, arena: &mut Vec<Pending>) -> RbnfNode {
    match node_ref {
        NodeRef::Done(node) => node,
        NodeRef::Idx(index) => {
            let taken = std::mem::replace(&mut arena[index], Pending::Taken);
            match taken {
                Pending::Open { left, right } => RbnfNode::Optional {
                    left: left.into_iter().map(|r| materialize(r, arena)).collect(),
                    right: right
                        .map(|refs| refs.into_iter().map(|r| materialize(r, arena)).collect()),
                },
                Pending::Taken => unreachable!("each arena slot materializes once"),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Selection and rendering
// ---------------------------------------------------------------------------

/// The essentials of a selected rule, owned: the render recursion
/// re-enters the ruleset map (other rulesets for substitution
/// targets), so the selected rule travels by value instead of by
/// borrow.
struct RuleView {
    tokens: Vec<RbnfNode>,
    /// The ICU divisor of a NUMERIC rule — `None` for the special
    /// rules ("-x", "x.x", …), which carry no base value. Every read
    /// site sits behind the format-number guard that rejects special
    /// bodies which could reach it, so the unwraps below are loud
    /// typed errors, never a panic.
    divisor: Option<i128>,
    negative: bool,
}

impl RuleView {
    fn of(rule: &Rule) -> RuleView {
        RuleView {
            tokens: rule.tokens.clone(),
            divisor: rule.numeric().then(|| rule.divisor()),
            negative: rule.negative(),
        }
    }

    /// The rule's divisor — numeric rules only; a caller on a special
    /// rule surfaces `UnsupportedRuleError` (loud, never silently
    /// wrong).
    fn divisor(&self) -> Result<i128, FluentError> {
        self.divisor
            .ok_or_else(|| unsupported("the divisor of a special rule (numeric rules only)"))
    }
}

/// The rules in CLDR file order: the special rules first, then the
/// numeric rules ascending by base (the selection search relies on
/// the ascending order; a stable sort keeps duplicate-base pairs).
#[derive(Debug)]
pub struct RuleSet {
    pub name: String,
    pub rules: Vec<Rule>,
}

impl RuleSet {
    pub fn new(
        name: String,
        rules_hash: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<RuleSet, FluentError> {
        let mut rules: Vec<Rule> = Vec::with_capacity(rules_hash.len());
        for (key, value) in rules_hash {
            if let Some(text) = value.as_str() {
                rules.push(Rule::new(key.clone(), text)?);
            }
        }
        let mut numerics: Vec<Rule> = rules
            .iter()
            .filter(|rule| rule.numeric())
            .cloned()
            .collect();
        numerics.sort_by_key(|rule| rule.number.expect("numeric"));
        rules.retain(|rule| !rule.numeric());
        rules.extend(numerics);
        Ok(RuleSet { name, rules })
    }

    /// The selection algorithm (LDML: the rule with the highest base
    /// value not exceeding the number): negative numbers use the -x
    /// rule; a rule with two substitutions whose base is NOT a
    /// multiple of its divisor hands an even-multiple number to the
    /// PREVIOUS rule (the ICU booster-pair rule). Below the lowest
    /// base, the lowest numeric rule applies. Returns the rule's
    /// index.
    pub fn rule_index_for(&self, value: &RbnfNumber) -> Result<Option<usize>, FluentError> {
        let value = match value {
            RbnfNumber::Decimal { negative, int_part, .. } => {
                if *negative {
                    if let Some(at) = self.rules.iter().position(|rule| rule.negative()) {
                        return Ok(Some(at));
                    }
                }
                if *int_part == 0 {
                    if let Some(at) = self.rules.iter().position(|rule| rule.proper_fraction()) {
                        return Ok(Some(at));
                    }
                }
                if let Some(at) = self.rules.iter().position(|rule| rule.improper_fraction()) {
                    return Ok(Some(at));
                }
                if let Some(at) = self.rules.iter().position(|rule| rule.master()) {
                    return Ok(Some(at));
                }
                return Err(unsupported(format!(
                    "no fraction rule for {value} in {} (x.x, 0.x or x.0)",
                    self.name
                )));
            }
            RbnfNumber::Integer(value) => *value,
        };
        if value < 0 {
            if let Some(at) = self.rules.iter().position(|rule| rule.negative()) {
                return Ok(Some(at));
            }
        }
        let Some(index) = self.numeric_rule_index_for(value.abs()) else {
            return Ok(self.first_numeric_index());
        };
        let number = self.rules[index].number.expect("numeric");
        let rule = &self.rules[index];
        let booster = rule.substitution_count == 2
            && !rule.even_multiple_of(number)
            && rule.even_multiple_of(value.abs());
        if booster && index > 0 {
            // previous_rule_for(rule) || rule
            Ok(Some(index - 1))
        } else {
            Ok(Some(index))
        }
    }

    fn numeric_rule_index_for(&self, value: i128) -> Option<usize> {
        for at in (0..self.rules.len()).rev() {
            let rule = &self.rules[at];
            if rule.numeric() && rule.number.expect("numeric") <= value {
                return Some(at);
            }
        }
        None
    }

    fn first_numeric_index(&self) -> Option<usize> {
        self.rules.iter().position(|rule| rule.numeric())
    }
}

/// A baked ruleset GROUP ("SpelloutRules"): ruleset names keyed by
/// their CLDR name with % prefixes stripped (%% marks private — not
/// user-addressable, reachable through references only).
#[derive(Debug)]
pub struct Group {
    pub locale: String,
    sets: HashMap<String, RuleSet>,
}

impl Group {
    pub fn new(
        sets: &serde_json::Map<String, serde_json::Value>,
        locale: impl Into<String>,
    ) -> Result<Group, FluentError> {
        let mut map = HashMap::new();
        for (key, value) in sets {
            if let Some(rules) = value.as_object() {
                map.insert(strip_name(key), RuleSet::new(key.clone(), rules)?);
            }
        }
        Ok(Group {
            locale: locale.into(),
            sets: map,
        })
    }

    pub fn format_number(&mut self, number: i128, set_name: &str) -> Result<String, FluentError> {
        self.format_rbnf_number(RbnfNumber::Integer(number), set_name)
    }

    /// The decimal entry (the fraction subset): the canonical decimal
    /// text ("3.5", "-0.25"; an integer string takes the integer path).
    pub fn format_decimal(&mut self, text: &str, set_name: &str) -> Result<String, FluentError> {
        let number = RbnfNumber::parse(text)?;
        self.format_rbnf_number(number, set_name)
    }

    fn format_rbnf_number(
        &mut self,
        number: RbnfNumber,
        set_name: &str,
    ) -> Result<String, FluentError> {
        let stripped = strip_name(set_name);
        let Some(set) = self.sets.get_mut(&stripped) else {
            return Err(unsupported(format!(
                "ruleset {set_name:?} is not in this group"
            )));
        };
        let Some(index) = set.rule_index_for(&number)? else {
            return Err(unsupported(format!("no rule for {number} in {set_name}")));
        };
        let view = RuleView::of(&mut set.rules[index]);
        if view.negative {
            let ok = view.tokens.iter().all(|node| match node {
                RbnfNode::Text(_) => true,
                RbnfNode::Sub(SubKind::Right(_)) => true,
                _ => false,
            });
            if !ok {
                return Err(unsupported(format!(
                    "the -x rule of {set_name} uses <<, brackets or =X= — unsupported"
                )));
            }
        }
        // The recursion addresses rulesets by name; the stripped form
        // is the map's key (the reference carries the resolved set
        // object), so the render below must travel under it too.
        self.render(&view, &number, &stripped)
    }

    fn render(
        &mut self,
        view: &RuleView,
        number: &RbnfNumber,
        set_name: &str,
    ) -> Result<String, FluentError> {
        let mut out = String::new();
        for node in &view.tokens {
            match node {
                RbnfNode::Text(value) => out.push_str(value),
                RbnfNode::Optional { left, right } => {
                    // [optional] — included unless the number is an
                    // even multiple of the divisor; [left|right] —
                    // the pipe's right side renders when the left
                    // bracket is omitted. A fraction number is never
                    // an even multiple (the fraction rules' divisor
                    // is 1 and the value is fractional).
                    let even = match number {
                        RbnfNumber::Integer(value) => abs(*value) % view.divisor()? == 0,
                        RbnfNumber::Decimal { .. } => false,
                    };
                    if even {
                        if let Some(right) = right {
                            out.push_str(&self.render_ref(right, view, number, set_name)?);
                        }
                    } else {
                        out.push_str(&self.render_ref(left, view, number, set_name)?);
                    }
                }
                RbnfNode::Sub(kind) => {
                    out.push_str(&self.substitution(kind, view, number, set_name)?);
                }
            }
        }
        Ok(out)
    }

    fn render_ref(
        &mut self,
        nodes: &[RbnfNode],
        view: &RuleView,
        number: &RbnfNumber,
        set_name: &str,
    ) -> Result<String, FluentError> {
        let mut out = String::new();
        for node in nodes {
            match node {
                RbnfNode::Text(value) => out.push_str(value),
                RbnfNode::Optional { left, right } => {
                    let even = match number {
                        RbnfNumber::Integer(value) => abs(*value) % view.divisor()? == 0,
                        RbnfNumber::Decimal { .. } => false,
                    };
                    if even {
                        if let Some(right) = right {
                            out.push_str(&self.render_ref(right, view, number, set_name)?);
                        }
                    } else {
                        out.push_str(&self.render_ref(left, view, number, set_name)?);
                    }
                }
                RbnfNode::Sub(kind) => {
                    out.push_str(&self.substitution(kind, view, number, set_name)?);
                }
            }
        }
        Ok(out)
    }

    fn substitution(
        &mut self,
        kind: &SubKind,
        view: &RuleView,
        number: &RbnfNumber,
        set_name: &str,
    ) -> Result<String, FluentError> {
        if number.is_decimal() {
            return self.fraction_substitution(kind, view, number, set_name);
        }
        let number = match number {
            RbnfNumber::Integer(value) => *value,
            RbnfNumber::Decimal { .. } => unreachable!("dispatched above"),
        };
        match kind {
            SubKind::Left(reference) => {
                if view.negative {
                    return Err(unsupported("<< is not allowed in a negative rule"));
                }
                self.format_value(
                    &RbnfNumber::Integer(abs(number) / view.divisor()?),
                    reference.clone(),
                    set_name,
                )
            }
            SubKind::Right(reference) => {
                // The negative rule substitutes the magnitude;
                // remainders keep the sign otherwise (the reference's
                // semantics).
                let magnitude = if view.negative {
                    abs(number)
                } else {
                    abs(number) % view.divisor()?
                };
                self.format_value(&RbnfNumber::Integer(magnitude), reference.clone(), set_name)
            }
            SubKind::Equals(name) => {
                if view.negative {
                    return Err(unsupported("=X= is not allowed in a negative rule"));
                }
                if name.starts_with('%') {
                    self.format_value(&RbnfNumber::Integer(abs(number)), Some(name.clone()), set_name)
                } else {
                    Ok(format_decimal(abs(number), name))
                }
            }
            SubKind::Decimal(pattern) => Ok(format_decimal(abs(number), pattern)),
            SubKind::Plural(plural_type, cases) => {
                let category = plural_rules::category(
                    &format!("{}", abs(number) / view.divisor()?),
                    &self.locale,
                    plural_type,
                )?;
                Ok(cases
                    .iter()
                    .find(|(key, _)| *key == category)
                    .map(|(_, body)| body.clone())
                    .or_else(|| {
                        cases
                            .iter()
                            .find(|(key, _)| key == "other")
                            .map(|(_, body)| body.clone())
                    })
                    .unwrap_or_default())
            }
        }
    }

    /// The fraction-rule substitutions (the rule is x.x, 0.x or x.0):
    /// << is the integral part; >> the fractional part (digit-by-digit
    /// by default, or a referenced fraction rule set); =pattern= a
    /// decimal format; $(...)$ a plural over the value.
    fn fraction_substitution(
        &mut self,
        kind: &SubKind,
        view: &RuleView,
        number: &RbnfNumber,
        set_name: &str,
    ) -> Result<String, FluentError> {
        match kind {
            SubKind::Left(reference) => {
                if view.negative {
                    return Err(unsupported("<< is not allowed in a negative rule"));
                }
                self.format_value(
                    &RbnfNumber::Integer(number.int_part()),
                    reference.clone(),
                    set_name,
                )
            }
            SubKind::Right(reference) => {
                if view.negative {
                    return self.format_value(&number.abs_number(), reference.clone(), set_name);
                }
                self.fraction_right(number, reference.clone(), set_name)
            }
            SubKind::Equals(name) => {
                if name.starts_with('%') {
                    self.format_value(number, Some(name.clone()), set_name)
                } else {
                    Ok(format_decimal_number(number, name))
                }
            }
            SubKind::Decimal(pattern) => Ok(format_decimal_number(number, pattern)),
            SubKind::Plural(plural_type, cases) => {
                let category =
                    plural_rules::category(&number.to_string(), &self.locale, plural_type)?;
                Ok(cases
                    .iter()
                    .find(|(key, _)| *key == category)
                    .map(|(_, body)| body.clone())
                    .or_else(|| {
                        cases
                            .iter()
                            .find(|(key, _)| key == "other")
                            .map(|(_, body)| body.clone())
                    })
                    .unwrap_or_default())
            }
        }
    }

    /// The >> of a fraction rule: without a reference, the fraction
    /// digits one at a time through this ruleset, space-joined (the
    /// TR35 "four five six"); with >%set>, that set becomes a fraction
    /// rule set — its rules' base values are candidate denominators.
    fn fraction_right(
        &mut self,
        number: &RbnfNumber,
        reference: Option<String>,
        set_name: &str,
    ) -> Result<String, FluentError> {
        let digits = number.frac_digits().unwrap_or("").to_string();
        match reference {
            None => {
                let mut parts = Vec::new();
                for ch in digits.chars() {
                    let digit = ch.to_digit(10).unwrap_or(0) as i128;
                    parts.push(self.format_value(&RbnfNumber::Integer(digit), None, set_name)?);
                }
                Ok(parts.join(" "))
            }
            Some(reference) => {
                let stripped = strip_name(&reference);
                if !self.sets.contains_key(&stripped) {
                    return Err(unsupported(format!("unknown ruleset reference {reference:?}")));
                }
                let Some((index, numerator)) = self.fraction_rule_for(&stripped, &digits)? else {
                    return Err(unsupported(format!("no fraction rule in {reference:?}")));
                };
                let view = {
                    let set = self.sets.get_mut(&stripped).expect("verified above");
                    RuleView::of(&mut set.rules[index])
                };
                self.render_fraction_rule(&view.tokens, numerator, &view, &stripped)
            }
        }
    }

    /// The ICU fraction-rule-set selection: the rule whose base value
    /// is the closest denominator for the fraction (the LCM distance
    /// search); when two consecutive rules share a base value, the
    /// second serves the numerator != 1 cases ("one third" / "two
    /// thirds"). Returns the winner's index and the numerator.
    fn fraction_rule_for(
        &self,
        set_name: &str,
        digits: &str,
    ) -> Result<Option<(usize, i128)>, FluentError> {
        let set = self.sets.get(set_name).expect("verified above");
        let numeric: Vec<usize> = set
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.numeric())
            .map(|(index, _)| index)
            .collect();
        if numeric.is_empty() {
            return Ok(None);
        }
        let denom = 10i128
            .checked_pow(digits.len() as u32)
            .ok_or_else(|| unsupported("fraction digits too long"))?;
        let frac_num: i128 = digits
            .parse()
            .map_err(|_| unsupported("fraction digits too long"))?;
        let mut lcm = 1i128;
        for index in &numeric {
            let base = set.rules[*index].number.expect("numeric");
            let (g, _) = gcd_lcm(lcm, base);
            lcm = lcm / g * base;
        }
        let numerator = (2 * frac_num * lcm + denom) / (2 * denom);
        let mut best: Option<usize> = None;
        let mut best_diff: Option<i128> = None;
        for index in &numeric {
            let base = set.rules[*index].number.expect("numeric");
            let mut diff = (numerator * base) % lcm;
            if lcm - diff < diff {
                diff = lcm - diff;
            }
            if best_diff.map_or(true, |current| diff < current) {
                best = Some(*index);
                best_diff = Some(diff);
                if diff == 0 {
                    break;
                }
            }
        }
        let mut best = best.expect("numeric rules exist");
        if let Some(position) = numeric.iter().position(|index| *index == best) {
            if let Some(next) = numeric.get(position + 1) {
                let best_base = set.rules[best].number.expect("numeric");
                if set.rules[*next].number == Some(best_base)
                    && (2 * frac_num * best_base + denom) / (2 * denom) != 1
                {
                    best = *next;
                }
            }
        }
        let base = set.rules[best].number.expect("numeric");
        let numerator = (2 * frac_num * base + denom) / (2 * denom);
        Ok(Some((best, numerator)))
    }

    /// Render a rule of a fraction rule set: << is the numerator (the
    /// fraction times the rule's base value), $(...)$ the plural over
    /// the numerator.
    fn render_fraction_rule(
        &mut self,
        nodes: &[RbnfNode],
        numerator: i128,
        view: &RuleView,
        set_name: &str,
    ) -> Result<String, FluentError> {
        let mut out = String::new();
        for node in nodes {
            match node {
                RbnfNode::Text(value) => out.push_str(value),
                RbnfNode::Optional { left, right } => {
                    if abs(numerator) % view.divisor()? == 0 {
                        if let Some(right) = right {
                            out.push_str(&self.render_fraction_rule(
                                right, numerator, view, set_name,
                            )?);
                        }
                    } else {
                        out.push_str(&self.render_fraction_rule(
                            left, numerator, view, set_name,
                        )?);
                    }
                }
                RbnfNode::Sub(kind) => match kind {
                    SubKind::Left(reference) | SubKind::Right(reference) => {
                        out.push_str(&self.format_value(
                            &RbnfNumber::Integer(numerator),
                            reference.clone(),
                            set_name,
                        )?);
                    }
                    SubKind::Equals(name) => {
                        if name.starts_with('%') {
                            out.push_str(&self.format_value(
                                &RbnfNumber::Integer(numerator),
                                Some(name.clone()),
                                set_name,
                            )?);
                        } else {
                            out.push_str(&format_decimal(numerator, name));
                        }
                    }
                    SubKind::Decimal(pattern) => out.push_str(&format_decimal(numerator, pattern)),
                    SubKind::Plural(plural_type, cases) => {
                        let category = plural_rules::category(
                            &numerator.to_string(),
                            &self.locale,
                            plural_type,
                        )?;
                        out.push_str(
                            &cases
                                .iter()
                                .find(|(key, _)| *key == category)
                                .map(|(_, body)| body.clone())
                                .or_else(|| {
                                    cases
                                        .iter()
                                        .find(|(key, _)| key == "other")
                                        .map(|(_, body)| body.clone())
                                })
                                .unwrap_or_default(),
                        );
                    }
                },
            }
        }
        Ok(out)
    }

    /// A substitution target: a referenced ruleset ("%name" → strip
    /// the prefixes) or the current ruleset.
    fn format_value(
        &mut self,
        value: &RbnfNumber,
        reference: Option<String>,
        set_name: &str,
    ) -> Result<String, FluentError> {
        let target_name: String = match reference.as_deref() {
            Some(name) => {
                let stripped = strip_name(name);
                if !self.sets.contains_key(&stripped) {
                    return Err(unsupported(format!("unknown ruleset reference {name:?}")));
                }
                stripped
            }
            None => set_name.to_string(),
        };
        // Select in the target set, snapshot the rule view, drop the
        // borrow, then recurse.
        let view = {
            let set = self.sets.get_mut(&target_name).expect("verified above");
            let index = set
                .rule_index_for(value)?
                .ok_or_else(|| unsupported(format!("no rule for {value}")))?;
            RuleView::of(&mut set.rules[index])
        };
        self.render(&view, value, &target_name)
    }
}

fn gcd_lcm(a: i128, b: i128) -> (i128, i128) {
    let (mut x, mut y) = (a.abs(), b.abs());
    while y != 0 {
        let t = x % y;
        x = y;
        y = t;
    }
    (x, if x == 0 { 0 } else { a.abs() / x * b.abs() })
}

/// The decimal pattern for a RbnfNumber: the integer part as before;
/// for a Decimal the fraction digits are taken left to right up to the
/// pattern's fraction width (the 0s are the minimum, 0/# the maximum).
fn format_decimal_number(number: &RbnfNumber, pattern: &str) -> String {
    let RbnfNumber::Decimal { negative, int_part, frac } = number else {
        return match number {
            RbnfNumber::Integer(value) => format_decimal(*value, pattern),
            _ => unreachable!(),
        };
    };
    let digits = int_part.to_string();
    let grouped = if pattern.contains(',') {
        let bytes = digits.as_bytes();
        let mut out = String::with_capacity(digits.len() + digits.len() / 3);
        for (index, byte) in bytes.iter().enumerate() {
            if index > 0 && (bytes.len() - index) % 3 == 0 {
                out.push(',');
            }
            out.push(*byte as char);
        }
        out
    } else {
        digits
    };
    let sign = if *negative { "-" } else { "" };
    let Some(spec) = pattern.split_once('.').map(|(_, spec)| spec) else {
        return format!("{sign}{grouped}");
    };
    let minimum = spec.chars().filter(|c| *c == '0').count();
    let maximum = minimum + spec.chars().filter(|c| *c == '#').count();
    let mut frac_digits: String = frac.chars().take(maximum).collect();
    while frac_digits.len() < minimum {
        frac_digits.push('0');
    }
    if frac_digits.is_empty() || (minimum == 0 && frac_digits.chars().all(|c| c == '0')) {
        return format!("{sign}{grouped}");
    }
    format!("{sign}{grouped}.{frac_digits}")
}

fn abs(value: i128) -> i128 {
    value.abs()
}

/// A minimal ICU DecimalFormat pattern ("#,##0", "0", "0.0",
/// "#,##0.#"): three-digit grouping — the same decimal-string math
/// NUMBER uses; spellout feeds it integers.
fn format_decimal(number: i128, pattern: &str) -> String {
    let digits = abs(number).to_string();
    let text = if pattern.contains(',') {
        let bytes = digits.as_bytes();
        let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
        for (i, byte) in bytes.iter().enumerate() {
            if i > 0 && (bytes.len() - i) % 3 == 0 {
                grouped.push(',');
            }
            grouped.push(*byte as char);
        }
        grouped
    } else {
        digits
    };
    format!("{}{}", if number < 0 { "-" } else { "" }, text)
}

/// The CLDR ruleset name with up to two leading % prefixes stripped
/// (the reference: delete_prefix("%") twice).
pub fn strip_name(name: &str) -> String {
    let mut text = name;
    if let Some(rest) = text.strip_prefix('%') {
        text = rest;
        if let Some(rest) = text.strip_prefix('%') {
            text = rest;
        }
    }
    text.to_string()
}
