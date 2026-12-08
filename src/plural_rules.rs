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
}

/// The plural category for a decimal number string in a locale, in
/// CLDR canonical evaluation order (zero, one, two, few, many — the
/// tables keep each locale's entries in that order); the first
/// matching rule wins, "other" otherwise. `plural_type` selects the
/// CLDR table: cardinal (default) or ordinal.
pub fn category(
    number: &str,
    locale: &str,
    plural_type: &str,
) -> Result<String, crate::FluentError> {
    let language = language_of(locale);
    let rules = package_rules(language, plural_type)?;
    let Some(rules) = rules else {
        return Ok("other".into());
    };
    let Some(operands) = operands_for(number) else {
        return Ok("other".into());
    };
    for (key, rule) in &rules {
        if rule_match(rule, &operands) {
            return Ok(key.clone());
        }
    }
    Ok("other".into())
}

fn package_rules(
    language: &str,
    plural_type: &str,
) -> Result<Option<Vec<(String, String)>>, crate::FluentError> {
    let overrides = rule_overrides().read().unwrap();
    if let Some(table) = overrides.get(language) {
        return Ok(Some(
            table.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        ));
    }
    drop(overrides);
    cldr::plural_rules(language, plural_type)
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

/// CLDR operands for a decimal string: n (the number itself — the
/// reference keeps the sign on `n` verbatim), i (integer digits,
/// leading zeros stripped), v (visible fraction digit count, trailing
/// zeros kept), w (without trailing zeros), f and t (the fraction
/// digits as integers, with/without trailing zeros), e = c (the
/// exponent; Fluent numbers carry none).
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
        None => (text, ""),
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
    // n is the number itself, sign and decimal point included (the
    // reference's `Rational(match[0])`) — the parse keeps the
    // magnitude over the power-of-ten denominator, exact.
    let n = Decimal::parse(text)?;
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

fn split_word<'a>(text: &'a str, word: &str) -> Vec<&'a str> {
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
            value.compare(begin) != std::cmp::Ordering::Less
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

enum RangeBound {
    Range(Decimal, Decimal),
    Value(Decimal),
}

fn range_list(text: &str) -> Vec<RangeBound> {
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
