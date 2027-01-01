//! CLDR plural rules, the compact rule strings — no ICU dependency,
//! ported from the Ruby reference (reference/ruby/rhoella/plural_rules.rb):
//! the selector engine resolves [one]/[other]-style variant keys
//! against the bundle locale.
//!
//! The rule strings come from the sealed CLDR data package (the
//! optional rhoella-cldr data), loaded lazily and checksum-verified.
//! [`RULES`] stays as the locale-keyed override table (the
//! pluggability contract): an entry here wins over the package, so a
//! host can pin or patch a locale without re-baking. "other" is
//! implicit (CLDR never lists a rule for it) and the fallback.
//!
//! Each locale's rules are COMPILED once into a condition tree
//! (rhoella-rs#101) and kept in the Context layer (`cldr::Context`,
//! dropped with every change of the data source): a category lookup
//! parses the number's operands and walks the tree — no rule text is
//! re-parsed per call, where the data-driven path cost ~20x fluent-rs.
//! Override rules (host configuration, rare) compile on the fly.
//!
//! Three TR35 laws (rhoella/rhoella#462): `n` is the absolute value of
//! the number; a `a..b` range matches an integer-valued operand only;
//! the lookup is the full locale through the CLDR subtag ladder (pt-PT
//! wins over pt), with the override table tried under the full locale
//! first, then the language.

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

use crate::cldr;

/// The locale-keyed OVERRIDE table (the pluggability contract, the
/// reference's `RULES`): an entry wins over the package, so a host can
/// pin or patch a locale without re-baking —
/// `plural_rules::rule_overrides().write().unwrap().insert(...)`.
pub fn rule_overrides() -> &'static RwLock<HashMap<String, HashMap<String, String>>> {
    static OVERRIDES: OnceLock<RwLock<HashMap<String, HashMap<String, String>>>> = OnceLock::new();
    OVERRIDES.get_or_init(Default::default)
}

/// One exact decimal: an integer numerator over a power-of-ten
/// denominator (the reference's Rational over decimal strings —
/// exact, no float artifacts). Denominator > 0, not reduced
/// (comparisons cross-multiply; the magnitudes the rules compare fit
/// i128 comfortably).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decimal {
    num: i128,
    den: i128,
}

impl Decimal {
    pub fn parse(text: &str) -> Option<Decimal> {
        let (int_part, frac_part) = match text.split_once('.') {
            Some((a, b)) => (a, b),
            None => (text, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return None;
        }
        let digits_ok = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !digits_ok(int_part.trim_start_matches('-')) && !int_part.is_empty() {
            return None;
        }
        if !frac_part.is_empty() && !digits_ok(frac_part) {
            return None;
        }
        let negative = int_part.starts_with('-');
        let magnitude = format!("{int_part}{frac_part}");
        let num = magnitude.parse::<i128>().ok()?;
        let mut num = num;
        if negative && num > 0 {
            num = -num;
        }
        Some(Decimal {
            num,
            den: 10i128.pow(frac_part.len() as u32),
        })
    }

    fn whole(value: i128) -> Decimal {
        Decimal { num: value, den: 1 }
    }

    /// The same value as `parse` of "{int}.{frac}", built without the
    /// string concatenation (the operands path, per call).
    fn from_parts(int_digits: &str, frac: &str, negative: bool) -> Option<Decimal> {
        let mut num = int_digits.parse::<i128>().ok()?;
        if !frac.is_empty() {
            num = num
                .checked_mul(10i128.pow(frac.len() as u32))?
                .checked_add(frac.parse::<i128>().ok()?)?;
        }
        if negative && num > 0 {
            num = -num;
        }
        Some(Decimal {
            num,
            den: 10i128.pow(frac.len() as u32),
        })
    }

    fn compare(&self, other: &Decimal) -> std::cmp::Ordering {
        (self.num * other.den).cmp(&(other.num * self.den))
    }

    /// Floored remainder by a positive integer (the reference's
    /// `value %= m` on a Rational).
    fn floored_mod(&self, m: i128) -> Decimal {
        Decimal {
            num: self.num % (m * self.den),
            den: self.den,
        }
    }

    /// Whether the value is an integer (the reference's reduced
    /// Rational `denominator == 1`; this representation is not
    /// reduced, so test divisibility).
    fn is_integer(&self) -> bool {
        self.num % self.den == 0
    }
}

/// The plural category for a decimal number string in a locale, in
/// CLDR canonical evaluation order (zero, one, two, few, many — the
/// tables keep each locale's entries in that order); the first
/// matching rule wins, "other" otherwise. `plural_type` selects the
/// CLDR table: cardinal (default) or ordinal.
///
/// Three TR35 laws (rhoella/rhoella#462, the #455 findings): `n` is
/// the absolute value of the number; a `a..b` range matches only an
/// integer-valued operand; the table lookup is the full locale through
/// the CLDR subtag ladder (the package's own pt-PT table wins over
/// pt), with the override table tried under the full locale first,
/// then the language subtag.
pub fn category(
    number: &str,
    locale: &str,
    plural_type: &str,
) -> Result<String, crate::FluentError> {
    // The host override table (rare, explicit configuration): compile
    // the override rules on the fly. The lock is still taken on every
    // call — the host may change the table between calls — and the
    // hashed lookups run only once an entry exists. The full locale
    // wins over the language (the reference's
    // `RULES[locale] || RULES[language]`).
    {
        let overrides = rule_overrides().read().unwrap();
        if !overrides.is_empty() {
            let language = language_of(locale);
            if let Some(table) = overrides.get(locale).or_else(|| overrides.get(language)) {
                let compiled: CompiledRules = table
                    .iter()
                    .map(|(key, rule)| (key.clone(), compile_rule(rule)))
                    .collect();
                return Ok(evaluate(&compiled, number));
            }
        }
    }
    // The package rules, resolved through the CLDR subtag ladder and
    // evaluated through the Context lock, so the cached Arc is
    // borrowed, never cloned (rhoella-rs#143).
    cldr::with_compiled_plural_rules(locale, plural_type, |rules| match rules {
        None => "other".to_string(),
        Some(rules) => evaluate(rules, number),
    })
}

/// Evaluates a compiled rule table for one number: the first matching
/// rule in CLDR canonical order wins, "other" otherwise (also for a
/// number the operand parser rejects).
fn evaluate(rules: &CompiledRules, number: &str) -> String {
    // The common plural-select input is a plain integer: its operands
    // are n = i = |value| and v = w = f = t = e = 0, so the walk runs
    // on i128 values directly — no `Operands` struct, no Decimal
    // cross-multiplication (rhoella-rs#163).
    if let Some(magnitude) = plain_integer_magnitude(number.trim()) {
        for (key, condition) in rules.iter() {
            if int_condition_matches(condition, magnitude) {
                return key.clone();
            }
        }
        return "other".into();
    }
    let Some(operands) = operands_for(number) else {
        return "other".into();
    };
    for (key, condition) in rules.iter() {
        if condition_matches(condition, &operands) {
            return key.clone();
        }
    }
    "other".into()
}

/// The magnitude of a plain decimal integer (optional `-`, ASCII
/// digits, no fraction or exponent): the shape every integer plural
/// select passes.
#[inline]
fn plain_integer_magnitude(text: &str) -> Option<i128> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() {
        return None;
    }
    // One pass: classify each byte and accumulate with overflow checks
    // (the same accept/reject set as an all-digits scan + i128 parse,
    // without the second scan, rhoella-rs#163).
    let mut value: i128 = 0;
    for b in digits.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add((b - b'0') as i128)?;
    }
    Some(value)
}

/// The compiled-tree walk over integer operands (see `evaluate`): the
/// same semantics as `condition_matches` with n = i = magnitude and
/// every fraction operand 0.
fn int_condition_matches(condition: &Condition, magnitude: i128) -> bool {
    match condition {
        Condition::Or(list) => list.iter().any(|c| int_condition_matches(c, magnitude)),
        Condition::And(list) => list.iter().all(|c| int_condition_matches(c, magnitude)),
        Condition::Relation(relation) => int_relation_matches(relation, magnitude),
        Condition::Never => false,
    }
}

#[inline]
fn int_relation_matches(relation: &Relation, magnitude: i128) -> bool {
    let mut value = match relation.operand {
        b'n' | b'i' => magnitude,
        _ => 0,
    };
    if let Some(m) = relation.modulus {
        value %= m;
    }
    let hit = relation.bounds.iter().any(|bound| match bound {
        RangeBound::Range(begin, end) => {
            compare_integer(value, begin) != std::cmp::Ordering::Less
                && compare_integer(value, end) != std::cmp::Ordering::Greater
        }
        RangeBound::Value(expected) => {
            compare_integer(value, expected) == std::cmp::Ordering::Equal
        }
    });
    if relation.negated {
        !hit
    } else {
        hit
    }
}

/// An integer operand against a rule bound: the same cross-multiplied
/// comparison as `Decimal::compare` of the whole value.
#[inline]
fn compare_integer(value: i128, bound: &Decimal) -> std::cmp::Ordering {
    (value * bound.den).cmp(&bound.num)
}

/// A locale's rules in CLDR evaluation order with each rule compiled.
pub(crate) type CompiledRules = Vec<(String, Condition)>;

/// A compiled rule: the `or` of `and` lists of relations.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Condition {
    Or(Vec<Condition>),
    And(Vec<Condition>),
    Relation(Relation),
    /// A relation the grammar does not accept: the string evaluator
    /// scores it false, so the compiled tree does too.
    Never,
}

/// One relation `operand [% int] (=|!=) value-list`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Relation {
    operand: u8,
    modulus: Option<i128>,
    negated: bool,
    bounds: Vec<RangeBound>,
}

/// Compiles a CLDR rule string (the samples after `@` dropped, as in
/// matching): the same split and relation grammar `rule_match` walks.
pub(crate) fn compile_rule(rule: &str) -> Condition {
    let head = rule.split('@').next().unwrap_or("");
    let disjunctions: Vec<Condition> = split_word(head, "or")
        .into_iter()
        .map(|disjunction| {
            Condition::And(
                split_word(disjunction, "and")
                    .into_iter()
                    .map(|relation| match parse_relation(relation.trim()) {
                        Some(relation) => Condition::Relation(relation),
                        None => Condition::Never,
                    })
                    .collect(),
            )
        })
        .collect();
    if disjunctions.len() == 1 {
        disjunctions.into_iter().next().expect("one disjunction")
    } else {
        Condition::Or(disjunctions)
    }
}

pub(crate) fn condition_matches(condition: &Condition, operands: &Operands) -> bool {
    match condition {
        Condition::Or(list) => list.iter().any(|c| condition_matches(c, operands)),
        Condition::And(list) => list.iter().all(|c| condition_matches(c, operands)),
        Condition::Relation(relation) => relation_matches(relation, operands),
        Condition::Never => false,
    }
}

fn parse_relation(relation: &str) -> Option<Relation> {
    let bytes = relation.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    // The operand letter — an unknown one falls back to `e` (the
    // reference: operands[letter] || operands["e"]; every known letter
    // is present, so the fallback never fires for the real set).
    let operand = bytes[0];
    let mut at = 1;
    let mut modulus: Option<i128> = None;
    // Optional `% int`.
    let trimmed_rest = &relation[at..];
    let after_trim = trimmed_rest.trim_start();
    if after_trim.starts_with('%') {
        at = relation.len() - after_trim.len() + 1;
        let rest = relation[at..].trim_start();
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        modulus = digits.parse().ok();
        at = relation.len() - rest.len() + digits.len();
    }
    let rest = relation[at..].trim_start();
    // "!=" negates the relation ("=" matches on a hit — the
    // reference's `match[3] == "=" ? hit : !hit`).
    let (negated, remainder) = if let Some(r) = rest.strip_prefix("!=") {
        (true, r)
    } else if let Some(r) = rest.strip_prefix('=') {
        (false, r)
    } else {
        return None;
    };
    let value_text = remainder.trim();
    if value_text.is_empty() {
        return None;
    }
    let bounds = range_list(value_text);
    if bounds.is_empty() {
        return None;
    }
    Some(Relation {
        operand,
        modulus,
        negated,
        bounds,
    })
}

fn relation_matches(relation: &Relation, operands: &Operands) -> bool {
    let mut value = operands.pick(relation.operand);
    if let Some(m) = relation.modulus {
        value = value.floored_mod(m);
    }
    let hit = relation.bounds.iter().any(|bound| match bound {
        RangeBound::Range(begin, end) => {
            // TR35 value lists are integers: a range matches an
            // integer-valued operand only (n = 3.5 is outside 3..10).
            value.is_integer()
                && value.compare(begin) != std::cmp::Ordering::Less
                && value.compare(end) != std::cmp::Ordering::Greater
        }
        RangeBound::Value(expected) => value.compare(expected) == std::cmp::Ordering::Equal,
    });
    if relation.negated {
        !hit
    } else {
        hit
    }
}

fn language_of(locale: &str) -> &str {
    let bytes = locale.as_bytes();
    for (i, byte) in bytes.iter().enumerate() {
        if *byte == b'-' || *byte == b'_' {
            return &locale[..i];
        }
    }
    locale
}

/// CLDR operands for a decimal string: n (the absolute value of the
/// number — TR35: every operand is a magnitude, the sign never enters
/// an operand), i (integer digits, leading zeros stripped), v (visible
/// fraction digit count, trailing zeros kept), w (without trailing
/// zeros), f and t (the fraction digits as integers, with/without
/// trailing zeros), e = c (the exponent; Fluent numbers carry none).
pub(crate) struct Operands {
    n: Decimal,
    i: Decimal,
    v: Decimal,
    w: Decimal,
    f: Decimal,
    t: Decimal,
    e: Decimal,
}

fn operands_for(number: &str) -> Option<Operands> {
    let text = number.trim();
    let (sign_and_int, frac) = match text.split_once('.') {
        Some((a, b)) => (a, b),
        None => {
            // The common plural-select input is a plain integer: one
            // parse, no fraction work (rhoella-rs#143). The sign is
            // dropped — every operand is a magnitude (TR35 n = |x|).
            let digits = text.strip_prefix('-').unwrap_or(text);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let magnitude: i128 = digits.parse().ok()?;
            return Some(Operands {
                n: Decimal::whole(magnitude),
                i: Decimal::whole(magnitude),
                v: Decimal::whole(0),
                w: Decimal::whole(0),
                f: Decimal::whole(0),
                t: Decimal::whole(0),
                e: Decimal::whole(0),
            });
        }
    };
    let int_digits = match sign_and_int.strip_prefix('-') {
        Some(rest) => rest,
        None => sign_and_int,
    };
    if int_digits.is_empty() || !int_digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !frac.is_empty() && !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let trimmed = frac.trim_end_matches('0');
    // n is the magnitude: the sign is dropped (TR35 n = |x|), the
    // value exact over the power-of-ten denominator.
    let n = Decimal::from_parts(int_digits, frac, false)?;
    let i = int_digits.trim_start_matches('0');
    Some(Operands {
        n,
        i: Decimal::whole(if i.is_empty() { 0 } else { i.parse().ok()? }),
        v: Decimal::whole(frac.len() as i128),
        w: Decimal::whole(trimmed.len() as i128),
        f: Decimal::whole(if frac.is_empty() {
            0
        } else {
            frac.parse().ok()?
        }),
        t: Decimal::whole(if trimmed.is_empty() {
            0
        } else {
            trimmed.parse().ok()?
        }),
        e: Decimal::whole(0),
    })
}

impl Operands {
    fn pick(&self, name: u8) -> Decimal {
        match name {
            b'n' => self.n,
            b'i' => self.i,
            b'v' => self.v,
            b'w' => self.w,
            b'f' => self.f,
            b't' => self.t,
            _ => self.e,
        }
    }
}

/// CLDR rule-matching subset: relations joined by and/or; each
/// relation is `operand [% int] (=|!=) value`, where the value side
/// is a comma-separated list of integers, decimals and a..b ranges.
/// The `@integer`/`@decimal` samples trailing a rule are not part of
/// matching and are dropped (the baked rules ship without them).
/// The per-call path is the compiled tree ([`compile_rule`]); this
/// string walk is the reference the compiler is checked against.
pub(crate) fn rule_match(rule: &str, operands: &Operands) -> bool {
    let head = rule.split('@').next().unwrap_or("");
    disjunctions(head).iter().any(|disjunction| {
        conjunctions(disjunction)
            .iter()
            .all(|relation| relation_match(relation, operands))
    })
}

/// The `\bor\b` split of the reference: "and"/"or" keywords on word
/// boundaries (the baked rules always separate them with spaces).
fn disjunctions(text: &str) -> Vec<&str> {
    split_word(text, "or")
}

fn conjunctions(text: &str) -> Vec<&str> {
    split_word(text, "and")
}

pub(crate) fn split_word<'a>(text: &'a str, word: &str) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let mut rest = text;
    loop {
        match find_word(rest, word) {
            Some(at) => {
                parts.push(&rest[..at]);
                rest = &rest[at + word.len()..];
            }
            None => {
                parts.push(rest);
                return parts;
            }
        }
    }
}

/// The first occurrence of `word` at a word boundary (a non-letter
/// precedes it, a non-letter follows it).
fn find_word(text: &str, word: &str) -> Option<usize> {
    let is_letter = |b: u8| b.is_ascii_alphabetic();
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(at) = text[from..].find(word) {
        let at = from + at;
        let before_ok = at == 0 || !is_letter(bytes[at - 1]);
        let after = at + word.len();
        let after_ok = after == bytes.len() || !is_letter(bytes[after]);
        if before_ok && after_ok {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

fn relation_match(relation: &str, operands: &Operands) -> bool {
    let text = relation.trim();
    let bytes = text.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    // The operand letter — an unknown one falls back to `e` (the
    // reference: operands[letter] || operands["e"]; every known letter
    // is present, so the fallback never fires for the real set).
    let name = bytes[0];
    let mut at = 1;
    let mut modulus: Option<i128> = None;
    // Optional `% int`.
    let trimmed_rest = &text[at..];
    let after_trim = trimmed_rest.trim_start();
    if after_trim.starts_with('%') {
        at = text.len() - after_trim.len() + 1;
        let rest = text[at..].trim_start();
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return false;
        }
        modulus = digits.parse().ok();
        at = text.len() - rest.len() + digits.len();
    }
    let rest = text[at..].trim_start();
    // "!=" negates the relation ("=" matches on a hit — the
    // reference's `match[3] == "=" ? hit : !hit`).
    let (negated, remainder) = if let Some(r) = rest.strip_prefix("!=") {
        (true, r)
    } else if let Some(r) = rest.strip_prefix('=') {
        (false, r)
    } else {
        return false;
    };
    let value_text = remainder.trim();
    if value_text.is_empty() {
        return false;
    }
    let mut value = operands.pick(name);
    if let Some(m) = modulus {
        value = value.floored_mod(m);
    }
    let hit = range_list(value_text).iter().any(|bound| match bound {
        RangeBound::Range(begin, end) => {
            // TR35 value lists are integers: a range matches an
            // integer-valued operand only (n = 3.5 is outside 3..10).
            value.is_integer()
                && value.compare(begin) != std::cmp::Ordering::Less
                && value.compare(end) != std::cmp::Ordering::Greater
        }
        RangeBound::Value(expected) => value.compare(expected) == std::cmp::Ordering::Equal,
    });
    if negated {
        !hit
    } else {
        hit
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RangeBound {
    Range(Decimal, Decimal),
    Value(Decimal),
}

pub(crate) fn range_list(text: &str) -> Vec<RangeBound> {
    let mut bounds = Vec::new();
    for part in text.split(',') {
        let part = part.trim();
        if let Some((begin, end)) = part.split_once("..") {
            if let (Some(b), Some(e)) = (Decimal::parse(begin.trim()), Decimal::parse(end.trim())) {
                bounds.push(RangeBound::Range(b, e));
            }
        } else if let Some(value) = Decimal::parse(part) {
            bounds.push(RangeBound::Value(value));
        }
    }
    bounds
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every distinct rule string in the CLDR fixture package (cardinal
    /// and ordinal, every locale).
    fn fixture_rules() -> Vec<String> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/cldr-data/plural-rules.json");
        let text = std::fs::read_to_string(path).expect("plural-rules.json fixture");
        let value: serde_json::Value = serde_json::from_str(&text).expect("fixture json");
        let mut rules: Vec<String> = Vec::new();
        for kind in ["cardinal", "ordinal"] {
            if let Some(table) = value.get(kind).and_then(|t| t.as_object()) {
                for locale_rules in table.values() {
                    if let Some(map) = locale_rules.as_object() {
                        for rule in map.values().filter_map(|r| r.as_str()) {
                            if !rules.iter().any(|seen| seen == rule) {
                                rules.push(rule.to_string());
                            }
                        }
                    }
                }
            }
        }
        rules
    }

    // The compiled tree must be the string evaluator, decision for
    // decision, over every rule shape the CLDR tables carry (ranges,
    // comma lists, % moduli, !=, and/or, the e/w/f/t operands).
    #[test]
    fn compiled_rules_match_the_string_evaluator() {
        let rules = fixture_rules();
        assert!(rules.len() > 50, "the fixture carries the CLDR tables ({} rules)", rules.len());
        let numbers = [
            "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "20", "21", "100",
            "101", "1000000", "0.0", "0.1", "0.5", "1.0", "1.5", "2.0", "2.5", "10.0", "11.5",
            "1000000.5", "0.25", "1.25", "10.5", "99", "1000", "1001",
        ];
        for rule in &rules {
            let compiled = compile_rule(rule);
            for number in numbers {
                let operands = operands_for(number).expect("operands");
                assert_eq!(
                    condition_matches(&compiled, &operands),
                    rule_match(rule, &operands),
                    "rule {rule:?} on {number}"
                );
            }
        }
    }


    #[test]
    fn decimal_from_parts_equals_parse() {
        for text in ["0", "1", "12", "-7", "0.5", "1.0", "1234.567", "-0.25", "1000000.5"] {
            let (int_part, frac) = match text.split_once('.') {
                Some((a, b)) => (a, b),
                None => (text, ""),
            };
            let (negative, int_digits) = match int_part.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, int_part),
            };
            assert_eq!(
                Decimal::from_parts(int_digits, frac, negative),
                Decimal::parse(text),
                "{text}"
            );
        }
    }

    // rhoella/rhoella#462: every operand is a magnitude (TR35 n = |x|)
    // — the sign never enters an operand, so a negative number selects
    // the same category as its magnitude.
    #[test]
    fn operands_are_magnitudes() {
        let one = operands_for("-1").expect("operands");
        assert_eq!(one.n, Decimal::whole(1));
        assert_eq!(one.i, Decimal::whole(1));
        let half = operands_for("-1.5").expect("operands");
        assert_eq!(half.n, Decimal { num: 15, den: 10 });
        assert_eq!(half.i, Decimal::whole(1));
        assert_eq!(half.f, Decimal::whole(5));
        assert_eq!(half.v, Decimal::whole(1));
        // n = 1 holds for -1 (it did not while n kept the sign).
        let is_one = compile_rule("n = 1");
        assert!(condition_matches(&is_one, &one));
        assert!(condition_matches(&is_one, &operands_for("1").expect("operands")));
        assert!(!condition_matches(&is_one, &operands_for("-2").expect("operands")));
    }

    // rhoella/rhoella#462: a `a..b` range matches an integer-valued
    // operand only (TR35 value lists are integers); the operands stay
    // exact, so `n` and the comma lists still match decimals.
    #[test]
    fn ranges_match_integer_valued_operands_only() {
        let range = compile_rule("n % 10 = 2..4");
        let in_range = |number: &str| {
            let operands = operands_for(number).expect("operands");
            assert_eq!(
                condition_matches(&range, &operands),
                rule_match("n % 10 = 2..4", &operands),
                "string evaluator agrees on {number}"
            );
            condition_matches(&range, &operands)
        };
        assert!(in_range("3"));
        assert!(in_range("3.0"), "a decimal that is integer-valued is an integer");
        assert!(!in_range("3.5"), "3.5 is outside the integer range 2..4");
        let zero_to_one = compile_rule("n = 0..1");
        assert!(condition_matches(&zero_to_one, &operands_for("1").expect("operands")));
        assert!(!condition_matches(&zero_to_one, &operands_for("0.5").expect("operands")));
        // Integer operands (i) still match decimals: shi one = i = 0,1.
        let comma = compile_rule("i = 0,1");
        assert!(condition_matches(&comma, &operands_for("0.5").expect("operands")));
    }

    // rhoella/rhoella#462: the override table is tried under the full
    // locale before the language subtag (the reference's
    // `RULES[locale] || RULES[language]`).
    #[test]
    fn overrides_try_the_full_locale_before_the_language() {
        {
            let mut overrides = rule_overrides().write().unwrap();
            overrides.insert(
                "zz-OVR".into(),
                HashMap::from([("one".to_string(), "n = 5".to_string())]),
            );
            overrides.insert(
                "zz".into(),
                HashMap::from([("two".to_string(), "n = 5".to_string())]),
            );
        }
        assert_eq!(category("5", "zz-OVR", "cardinal").unwrap(), "one");
        assert_eq!(category("5", "zz", "cardinal").unwrap(), "two");
        assert_eq!(category("6", "zz-OVR", "cardinal").unwrap(), "other");
        rule_overrides().write().unwrap().clear();
    }
}
