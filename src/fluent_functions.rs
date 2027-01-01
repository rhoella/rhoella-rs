//! The Fluent default functions rhoella/rhoella#441: the extended
//! `NUMBER` builtin (the Intl.NumberFormat option subset Fluent
//! carries — notation/compact, signDisplay, style + currency/percent/
//! unit, significant digits, numberingSystem) and the `DATETIME`
//! builtin (ISO-8601 input over the sealed CLDR date patterns,
//! availableFormats skeletons and calendar symbols).
//!
//! The Rust port of the Ruby reference — the arbiter — in
//! `reference/ruby/rhoella/number_format.rb` (`fluent_format`),
//! `reference/ruby/rhoella/date_format.rb` (`format_intl`) and
//! `reference/ruby/rhoella.rb` (`Functions.number` / `Functions.datetime`).
//! The oracle is `testsuite/semantics/expected/fluent-functions.json`
//! (166 NUMBER + 133 DATETIME cases), replayed byte-for-byte by
//! `tests/fluent_functions.rs`.
//!
//! The Fluent NUMBER path shares the exact decimal type with the MF2
//! number functions (`crate::mf2::Dec`, sign × digits × 10^exp) and
//! mirrors the reference's differences from the MF2 formatter: the
//! sign precedes the style prefix ("-$1.00", Intl-shaped) unless the
//! locale's currency pattern writes its own negative subpattern; the
//! compact default is 2 significant digits; currency minor-unit digits
//! come from currency-fractions.json; `currencyDisplay: "name"` uses
//! the pluralized CLDR currency pattern; package lookups are loud
//! (unknown currency/unit → CldrError).

use std::cmp::Ordering;
use std::collections::HashMap;

use serde_json::Value as Json;

use crate::cldr;
use crate::mf2::Dec;
use crate::FluentError;

fn function_error(message: impl Into<String>) -> FluentError {
    FluentError::Function(message.into())
}

fn cldr_error(message: impl Into<String>) -> FluentError {
    FluentError::Cldr(message.into())
}

/// Ruby `String#inspect` for the error messages the reference words
/// with `#{value.inspect}`: a double-quoted string with the usual
/// escapes (the option values are short ASCII strings).
fn ruby_inspect(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{b}' => out.push_str("\\v"),
            '\u{c}' => out.push_str("\\f"),
            '\u{1b}' => out.push_str("\\e"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---- exact decimal helpers --------------------------------------------------

fn digits_string(digits: &[u8]) -> String {
    digits.iter().map(|d| (b'0' + d) as char).collect()
}

/// [int digits (no leading zeros, "0" for zero), frac digits] of a
/// decimal value.
fn dec_int_frac(d: &Dec) -> (String, String) {
    if d.is_zero() {
        return ("0".to_string(), String::new());
    }
    let ds = digits_string(&d.digits);
    let pp = d.digits.len() as i32 + d.exp;
    if pp <= 0 {
        (
            "0".to_string(),
            format!("{}{}", "0".repeat((-pp) as usize), ds),
        )
    } else if pp as usize >= ds.len() {
        (
            format!("{}{}", ds, "0".repeat(pp as usize - ds.len())),
            String::new(),
        )
    } else {
        (
            ds[..pp as usize].to_string(),
            ds[pp as usize..].to_string(),
        )
    }
}

/// Parse a plain decimal (`-?\d+(\.\d+)?`) — the Fluent NUMBER input
/// shape (no exponent, no leading `+`). Zero is returned as a positive
/// zero; the caller reads the raw sign for the negative-zero rule.
fn parse_number(text: &str) -> Option<Dec> {
    let trimmed = text.trim();
    let (neg, rest) = match trimmed.strip_prefix('-') {
        Some(body) => (true, body),
        None => (false, trimmed),
    };
    let (int_part, frac_part) = match rest.split_once('.') {
        Some((int_part, frac_part))
            if !int_part.is_empty()
                && !frac_part.is_empty()
                && int_part.bytes().all(|b| b.is_ascii_digit())
                && frac_part.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (int_part, frac_part)
        }
        None if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) => (rest, ""),
        _ => return None,
    };
    let mut digits: Vec<u8> = int_part
        .bytes()
        .chain(frac_part.bytes())
        .map(|b| b - b'0')
        .collect();
    let mut exp = -(frac_part.len() as i32);
    let lead = digits.iter().take_while(|&&d| d == 0).count();
    digits.drain(..lead);
    if digits.is_empty() {
        return Some(Dec::zero());
    }
    while digits.last() == Some(&0) {
        digits.pop();
        exp += 1;
    }
    Some(Dec { neg, digits, exp })
}

/// The optionless `NUMBER(value)` default format (static en-US
/// defaults, no options): a plain non-negative decimal with at most
/// three fraction digits — `1234567.89` → `1,234,567.89` — in one
/// pass with one allocation. `None` for any other shape (a sign, more
/// fraction digits needing rounding, an exponent, non-digits), which
/// goes through the general pipeline unchanged.
fn default_decimal_fast(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut dot = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'.' {
            if dot.is_some() {
                return None;
            }
            dot = Some(i);
        } else if !b.is_ascii_digit() {
            return None;
        }
    }
    let (int_part, frac_part) = match dot {
        Some(at) => (&trimmed[..at], &trimmed[at + 1..]),
        None => (trimmed, ""),
    };
    if int_part.is_empty() || (dot.is_some() && frac_part.is_empty()) {
        return None;
    }
    // Default max fraction digits is 3; more needs the rounding path.
    if frac_part.len() > 3 {
        return None;
    }
    let int_trimmed = int_part.trim_start_matches('0');
    let int_str = if int_trimmed.is_empty() {
        "0"
    } else {
        int_trimmed
    };
    let frac_str = frac_part.trim_end_matches('0');
    let int_len = int_str.len();
    // data.min_grouping = 1, group_size = 3: grouped from 4 digits.
    let grouped = int_len >= 4;
    let groups = if grouped { (int_len - 1) / 3 } else { 0 };
    let mut out = String::with_capacity(
        int_len + groups + if frac_str.is_empty() { 0 } else { frac_str.len() + 1 },
    );
    if grouped {
        let mut first = int_len % 3;
        if first == 0 {
            first = 3;
        }
        out.push_str(&int_str[..first]);
        let mut at = first;
        while at < int_len {
            out.push(',');
            out.push_str(&int_str[at..at + 3]);
            at += 3;
        }
    } else {
        out.push_str(int_str);
    }
    if !frac_str.is_empty() {
        out.push('.');
        out.push_str(frac_str);
    }
    Some(out)
}

/// A Dec from formatted integer/fraction digit strings (no sign).
fn dec_from_int_frac(int_str: &str, frac_str: &str) -> Dec {
    let text = if frac_str.is_empty() {
        int_str.to_string()
    } else {
        format!("{int_str}.{frac_str}")
    };
    match parse_number(&text) {
        Some(dec) => dec,
        None => Dec::zero(),
    }
}

fn compare_digits(a: &[u8], b: &[u8]) -> Ordering {
    match a.len().cmp(&b.len()) {
        Ordering::Equal => a.cmp(b),
        other => other,
    }
}

fn incr_digits(digits: &[u8]) -> Vec<u8> {
    let mut out = digits.to_vec();
    let mut i = out.len();
    loop {
        if i == 0 {
            out.insert(0, 1);
            return out;
        }
        i -= 1;
        if out[i] < 9 {
            out[i] += 1;
            return out;
        }
        out[i] = 0;
    }
}

/// Round a non-negative Dec to an integer (half expand: the first
/// dropped digit ≥ 5 rounds up), returning the integer digits without
/// leading zeros (empty = zero).
fn round_dec_to_integer(mag: &Dec) -> Vec<u8> {
    round_digits_to_integer(&mag.digits, mag.exp)
}

/// `round_dec_to_integer` over a (digits, exp) pair directly: lets
/// `round_fraction_fluent` scale by 10^max_frac without cloning the
/// Dec (rhoella-rs#143). Empty digits = zero.
fn round_digits_to_integer(digits: &[u8], exp: i32) -> Vec<u8> {
    if digits.is_empty() {
        return Vec::new();
    }
    if exp >= 0 {
        let mut out = Vec::with_capacity(digits.len() + exp as usize);
        out.extend_from_slice(digits);
        out.extend(std::iter::repeat_n(0u8, exp as usize));
        return out;
    }
    let drop = (-exp) as usize;
    let len = digits.len();
    if drop > len {
        return Vec::new();
    }
    let split = len - drop;
    let first_dropped = digits[split];
    if first_dropped >= 5 {
        return incr_digits(&digits[..split]);
    }
    let kept = &digits[..split];
    let lead = kept.iter().take_while(|&&d| d == 0).count();
    kept[lead..].to_vec()
}

/// `floor(log10(mag))` for a non-zero magnitude.
fn exponent_of(mag: &Dec) -> i32 {
    if mag.is_zero() {
        return 0;
    }
    mag.digits.len() as i32 - 1 + mag.exp
}

/// Compare a non-negative Dec with a non-negative integer given as
/// MSB-first digits without leading zeros (empty = 0).
fn cmp_mag_to_int(mag: &Dec, int_digits: &[u8]) -> Ordering {
    if mag.is_zero() {
        return if int_digits.is_empty() {
            Ordering::Equal
        } else {
            Ordering::Less
        };
    }
    let (int_s, frac_s) = dec_int_frac(mag);
    let int_bytes: Vec<u8> = int_s.bytes().map(|b| b - b'0').collect();
    let lead = int_bytes.iter().take_while(|&&d| d == 0).count();
    let trimmed = &int_bytes[lead..];
    match compare_digits(trimmed, int_digits) {
        Ordering::Equal => {
            if frac_s.bytes().any(|b| b != b'0') {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        }
        other => other,
    }
}

fn int_digits_of(value: i64) -> Vec<u8> {
    value
        .to_string()
        .bytes()
        .map(|b| b - b'0')
        .collect()
}

/// The power-of-ten exponent of an integer (`1000` → 3), if it is one.
fn pow10_exponent(value: i64) -> Option<i32> {
    if value <= 0 {
        return None;
    }
    let mut k = 0i32;
    let mut v = value;
    while v % 10 == 0 {
        v /= 10;
        k += 1;
    }
    if v == 1 {
        Some(k)
    } else {
        None
    }
}

fn decimal_digits(value: i64) -> usize {
    value.to_string().len()
}

fn round_fraction_fluent(mag: &Dec, max_frac: i32, min_frac: i32) -> (String, String) {
    let max_frac = max_frac.clamp(0, 1000);
    let min_frac = min_frac.clamp(0, max_frac);
    // The integer digits of mag × 10^max_frac (half-up), straight from
    // the digits/exponent pair: no scaled Dec clone, no digit-string
    // round trip (rhoella-rs#143).
    let digits = round_digits_to_integer(&mag.digits, mag.exp + max_frac);
    let mf = max_frac as usize;
    let total = digits.len().max(mf + 1);
    let lead = total - digits.len();
    let int_len = total - mf;
    let mut int_str = String::with_capacity(int_len);
    let mut frac_str = String::with_capacity(mf);
    for i in 0..total {
        let d = if i < lead { 0 } else { digits[i - lead] };
        let ch = (b'0' + d) as char;
        if i < int_len {
            int_str.push(ch);
        } else {
            frac_str.push(ch);
        }
    }
    while frac_str.len() as i32 > min_frac && frac_str.ends_with('0') {
        frac_str.pop();
    }
    (int_str, frac_str)
}

fn round_significant_fluent(mag: &Dec, max_sig: i32, min_sig: i32) -> (String, String) {
    let max_sig = max_sig.clamp(1, 1000) as usize;
    let min_sig = min_sig.clamp(0, 1000) as usize;
    if mag.is_zero() {
        if min_sig <= 1 {
            return ("0".to_string(), String::new());
        }
        return ("0".to_string(), "0".repeat(min_sig - 1));
    }
    let mut e = exponent_of(mag);
    let scale = max_sig as i32 - 1 - e;
    let scaled = mag.mul_pow10(scale);
    let mut n = round_dec_to_integer(&scaled);
    if n.len() > max_sig {
        n.pop();
        e += 1;
    }
    let digits = digits_string(&n);
    let mut trimmed = digits.trim_end_matches('0').to_string();
    if trimmed.is_empty() {
        trimmed = "0".to_string();
    }
    if trimmed.len() < min_sig && min_sig <= digits.len() {
        trimmed = digits[..min_sig].to_string();
    }
    let digits = trimmed;
    let exp10 = e - (digits.len() as i32 - 1);
    if exp10 >= 0 {
        (
            format!("{}{}", digits, "0".repeat(exp10 as usize)),
            String::new(),
        )
    } else if -exp10 >= digits.len() as i32 {
        (
            "0".to_string(),
            format!(
                "{}{}",
                "0".repeat((-exp10 - digits.len() as i32) as usize),
                digits
            ),
        )
    } else {
        let split = (digits.len() as i32 + exp10) as usize;
        (digits[..split].to_string(), digits[split..].to_string())
    }
}

// ---- the NUMBER option model ------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FluentStyle {
    Decimal,
    Percent,
    Currency,
    Unit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notation {
    Standard,
    Scientific,
    Engineering,
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompactDisplay {
    Short,
    Long,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignDisplay {
    Auto,
    Always,
    Never,
    ExceptZero,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurrencyDisplay {
    Symbol,
    NarrowSymbol,
    Code,
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitDisplay {
    Short,
    Long,
    Narrow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UseGrouping {
    Auto,
    Always,
    Never,
    Min2,
}

#[derive(Debug, Clone, Default)]
struct NumberOptions {
    style: Option<FluentStyle>,
    notation: Option<Notation>,
    compact_display: Option<CompactDisplay>,
    sign_display: Option<SignDisplay>,
    use_grouping: Option<UseGrouping>,
    currency: Option<String>,
    currency_display: Option<CurrencyDisplay>,
    unit: Option<String>,
    unit_display: Option<UnitDisplay>,
    numbering_system: Option<String>,
    locale: Option<String>,
    minimum_integer_digits: Option<u32>,
    minimum_fraction_digits: Option<u32>,
    maximum_fraction_digits: Option<u32>,
    minimum_significant_digits: Option<u32>,
    maximum_significant_digits: Option<u32>,
}

/// The formatting data (the reference's `number_data`): the numbered
/// symbols, patterns and digits of a full/reduced record or the
/// static en-US defaults when no option needs the sealed package.
#[derive(Clone)]
struct NumberData {
    decimal: String,
    group: String,
    plus: String,
    minus: String,
    percent: String,
    decimal_pattern: String,
    percent_pattern: String,
    currency_pattern: String,
    group_size: usize,
    min_grouping: usize,
    locale: Option<String>,
    digits: Option<String>,
    scientific_pattern: String,
}

impl NumberData {
    /// The static en-US defaults: built once, borrowed by every call
    /// that needs no sealed-package data (rhoella-rs#143: building the
    /// eleven Strings per call was a fixed cost on the default NUMBER
    /// path).
    fn static_en() -> &'static NumberData {
        static STATIC_EN: std::sync::OnceLock<NumberData> = std::sync::OnceLock::new();
        STATIC_EN.get_or_init(|| NumberData {
            decimal: ".".into(),
            group: ",".into(),
            plus: "+".into(),
            minus: "-".into(),
            percent: "%".into(),
            decimal_pattern: "#,##0.###".into(),
            percent_pattern: "#,##0%".into(),
            currency_pattern: "¤#,##0.00".into(),
            group_size: 3,
            min_grouping: 1,
            locale: None,
            digits: None,
            scientific_pattern: "#E0".into(),
        })
    }

    fn locale_name(&self) -> &str {
        self.locale.as_deref().unwrap_or("en-US")
    }
}

/// The decimal pattern's primary group size ("#,##0.###" → 3).
fn primary_group_size(pattern: &str) -> usize {
    let int_part = pattern.split('.').next().unwrap_or("");
    let tail = int_part.rsplit(',').next().unwrap_or("");
    tail.chars().count()
}

fn number_enum<T: Copy>(
    raw: Option<&str>,
    name: &str,
    table: &[(&str, T)],
    default: T,
) -> Result<T, FluentError> {
    match raw {
        None => Ok(default),
        Some(raw) => match table.iter().find(|(key, _)| *key == raw) {
            Some((_, value)) => Ok(*value),
            None => {
                let allowed: Vec<&str> = table.iter().map(|(key, _)| *key).collect();
                Err(function_error(format!(
                    "NUMBER option {name} does not accept {} (expected one of: {})",
                    ruby_inspect(raw),
                    allowed.join(", ")
                )))
            }
        },
    }
}

fn number_digit_option(raw: Option<&str>, name: &str) -> Result<Option<u32>, FluentError> {
    match raw {
        None => Ok(None),
        Some(raw) => {
            let text = raw.trim();
            if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
                // The reference parses an arbitrary non-negative
                // integer; the working precision is bounded to keep a
                // pathological option from allocating unbounded
                // output (CLDR's own digits never come near it).
                let value = text.parse::<u64>().map(|v| v.min(1000) as u32).unwrap_or(1000);
                Ok(Some(value))
            } else {
                Err(function_error(format!(
                    "NUMBER option {name} expects a non-negative integer, got {}",
                    ruby_inspect(raw)
                )))
            }
        }
    }
}

fn number_options(named: &HashMap<String, String>) -> Result<NumberOptions, FluentError> {
    const SIGNS: &[(&str, SignDisplay)] = &[
        ("auto", SignDisplay::Auto),
        ("always", SignDisplay::Always),
        ("never", SignDisplay::Never),
        ("exceptZero", SignDisplay::ExceptZero),
    ];
    const NOTATIONS: &[(&str, Notation)] = &[
        ("standard", Notation::Standard),
        ("scientific", Notation::Scientific),
        ("engineering", Notation::Engineering),
        ("compact", Notation::Compact),
    ];
    const COMPACT_DISPLAYS: &[(&str, CompactDisplay)] = &[
        ("short", CompactDisplay::Short),
        ("long", CompactDisplay::Long),
    ];
    const STYLES: &[(&str, FluentStyle)] = &[
        ("decimal", FluentStyle::Decimal),
        ("percent", FluentStyle::Percent),
        ("currency", FluentStyle::Currency),
        ("unit", FluentStyle::Unit),
    ];
    const CURRENCY_DISPLAYS: &[(&str, CurrencyDisplay)] = &[
        ("symbol", CurrencyDisplay::Symbol),
        ("narrowSymbol", CurrencyDisplay::NarrowSymbol),
        ("code", CurrencyDisplay::Code),
        ("name", CurrencyDisplay::Name),
    ];
    const UNIT_DISPLAYS: &[(&str, UnitDisplay)] = &[
        ("short", UnitDisplay::Short),
        ("long", UnitDisplay::Long),
        ("narrow", UnitDisplay::Narrow),
    ];
    const USE_GROUPING: &[(&str, UseGrouping)] = &[
        ("auto", UseGrouping::Auto),
        ("always", UseGrouping::Always),
        ("true", UseGrouping::Always),
        ("never", UseGrouping::Never),
        ("false", UseGrouping::Never),
        ("min2", UseGrouping::Min2),
    ];

    // The optionless call (the Fluent `NUMBER($n)` default path) is the
    // hot case: all the unwrap_or defaults below equal the empty
    // options (rhoella-rs#143).
    if named.is_empty() {
        return Ok(NumberOptions::default());
    }

    // One pass over the options: the caller's map is small, and
    // matching the names directly avoids a hashed lookup per known
    // option name (rhoella-rs#143). Unknown option names are ignored,
    // like the reference.
    let mut raw_style = None;
    let mut raw_currency = None;
    let mut raw_unit = None;
    let mut raw_notation = None;
    let mut raw_compact_display = None;
    let mut raw_sign_display = None;
    let mut raw_use_grouping = None;
    let mut raw_currency_display = None;
    let mut raw_unit_display = None;
    let mut raw_numbering_system = None;
    let mut raw_locale = None;
    let mut raw_min_integer = None;
    let mut raw_min_fraction = None;
    let mut raw_max_fraction = None;
    let mut raw_min_significant = None;
    let mut raw_max_significant = None;
    for (name, value) in named {
        match name.as_str() {
            "style" => raw_style = Some(value.as_str()),
            "currency" => raw_currency = Some(value.as_str()),
            "unit" => raw_unit = Some(value.as_str()),
            "notation" => raw_notation = Some(value.as_str()),
            "compactDisplay" => raw_compact_display = Some(value.as_str()),
            "signDisplay" => raw_sign_display = Some(value.as_str()),
            "useGrouping" => raw_use_grouping = Some(value.as_str()),
            "currencyDisplay" => raw_currency_display = Some(value.as_str()),
            "unitDisplay" => raw_unit_display = Some(value.as_str()),
            "numberingSystem" => raw_numbering_system = Some(value.as_str()),
            "locale" => raw_locale = Some(value.as_str()),
            "minimumIntegerDigits" => raw_min_integer = Some(value.as_str()),
            "minimumFractionDigits" => raw_min_fraction = Some(value.as_str()),
            "maximumFractionDigits" => raw_max_fraction = Some(value.as_str()),
            "minimumSignificantDigits" => raw_min_significant = Some(value.as_str()),
            "maximumSignificantDigits" => raw_max_significant = Some(value.as_str()),
            _ => {}
        }
    }

    // The same validation order and messages as the reference.
    let style = number_enum(raw_style, "style", STYLES, FluentStyle::Decimal)?;
    let mut currency = None;
    let mut unit = None;
    if style == FluentStyle::Currency {
        let raw = raw_currency.unwrap_or("");
        let valid = raw.len() == 3 && raw.bytes().all(|b| b.is_ascii_alphabetic());
        if !valid {
            let shown = match raw_currency {
                Some(value) => ruby_inspect(value),
                None => "nil".to_string(),
            };
            return Err(function_error(format!(
                "NUMBER style currency needs the currency option (a 3-letter ISO 4217 code), got {shown}"
            )));
        }
        currency = Some(raw.to_ascii_uppercase());
    }
    if style == FluentStyle::Unit {
        let raw = raw_unit.unwrap_or("");
        let mut chars = raw.chars();
        let valid = match chars.next() {
            Some(first) if first.is_ascii_alphabetic() => {
                chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
            }
            _ => false,
        };
        if !valid {
            let shown = match raw_unit {
                Some(value) => ruby_inspect(value),
                None => "nil".to_string(),
            };
            return Err(function_error(format!(
                "NUMBER style unit needs the unit option (a CLDR unit identifier), got {shown}"
            )));
        }
        unit = Some(raw.to_string());
    }
    let notation = number_enum(raw_notation, "notation", NOTATIONS, Notation::Standard)?;
    let compact_display =
        number_enum(raw_compact_display, "compactDisplay", COMPACT_DISPLAYS, CompactDisplay::Short)?;
    let sign_display = number_enum(raw_sign_display, "signDisplay", SIGNS, SignDisplay::Auto)?;
    let use_grouping = number_enum(raw_use_grouping, "useGrouping", USE_GROUPING, UseGrouping::Auto)?;
    let currency_display = number_enum(
        raw_currency_display,
        "currencyDisplay",
        CURRENCY_DISPLAYS,
        CurrencyDisplay::Symbol,
    )?;
    let unit_display =
        number_enum(raw_unit_display, "unitDisplay", UNIT_DISPLAYS, UnitDisplay::Short)?;
    let numbering_system = raw_numbering_system.map(str::to_string);
    let locale = raw_locale.map(str::to_string);
    let minimum_integer_digits = number_digit_option(raw_min_integer, "minimumIntegerDigits")?;
    let minimum_fraction_digits = number_digit_option(raw_min_fraction, "minimumFractionDigits")?;
    let maximum_fraction_digits = number_digit_option(raw_max_fraction, "maximumFractionDigits")?;
    let minimum_significant_digits =
        number_digit_option(raw_min_significant, "minimumSignificantDigits")?;
    let maximum_significant_digits =
        number_digit_option(raw_max_significant, "maximumSignificantDigits")?;
    Ok(NumberOptions {
        style: Some(style),
        notation: Some(notation),
        compact_display: Some(compact_display),
        sign_display: Some(sign_display),
        use_grouping: Some(use_grouping),
        currency,
        currency_display: Some(currency_display),
        unit,
        unit_display: Some(unit_display),
        numbering_system,
        locale,
        minimum_integer_digits,
        minimum_fraction_digits,
        maximum_fraction_digits,
        minimum_significant_digits,
        maximum_significant_digits,
    })
}

fn number_data_from_record(
    record: Option<&Json>,
    locale: &str,
    digits: Option<String>,
    scientific_pattern: String,
) -> NumberData {
    let mut data = NumberData {
        decimal: ".".into(),
        group: ",".into(),
        plus: "+".into(),
        minus: "-".into(),
        percent: "%".into(),
        decimal_pattern: "#,##0.###".into(),
        percent_pattern: "#,##0%".into(),
        currency_pattern: "¤#,##0.00".into(),
        group_size: 3,
        min_grouping: 1,
        locale: Some(locale.to_string()),
        digits,
        scientific_pattern,
    };
    if let Some(record) = record {
        if let Some(symbols) = record.get("symbols") {
            if let Some(v) = symbols.get("decimal").and_then(Json::as_str) {
                data.decimal = v.to_string();
            }
            if let Some(v) = symbols.get("group").and_then(Json::as_str) {
                data.group = v.to_string();
            }
            if let Some(v) = symbols.get("plusSign").and_then(Json::as_str) {
                data.plus = v.to_string();
            }
            if let Some(v) = symbols.get("minusSign").and_then(Json::as_str) {
                data.minus = v.to_string();
            }
            if let Some(v) = symbols.get("percentSign").and_then(Json::as_str) {
                data.percent = v.to_string();
            }
        }
        if let Some(v) = record.get("decimal_pattern").and_then(Json::as_str) {
            data.decimal_pattern = v.to_string();
        }
        if let Some(v) = record.get("percent_pattern").and_then(Json::as_str) {
            data.percent_pattern = v.to_string();
        }
        if let Some(v) = record.get("currency_pattern").and_then(Json::as_str) {
            data.currency_pattern = v.to_string();
        }
        data.group_size = primary_group_size(&data.decimal_pattern);
        let min_grouping = match record.get("minimum_grouping_digits") {
            Some(Json::String(text)) => text.parse::<i64>().unwrap_or(0),
            Some(value) => value.as_i64().unwrap_or(0),
            None => 0,
        };
        data.min_grouping = if min_grouping > 0 {
            min_grouping as usize
        } else {
            1
        };
    }
    data
}

fn number_data(
    locale: Option<&str>,
    options: &NumberOptions,
) -> Result<std::borrow::Cow<'static, NumberData>, FluentError> {
    let style = options.style.unwrap_or(FluentStyle::Decimal);
    let notation = options.notation.unwrap_or(Notation::Standard);
    let needs_package = locale.is_some()
        || style == FluentStyle::Currency
        || style == FluentStyle::Unit
        || notation == Notation::Compact
        || options.numbering_system.is_some();
    if !needs_package {
        return Ok(std::borrow::Cow::Borrowed(NumberData::static_en()));
    }
    let loc = locale.unwrap_or("en-US");
    let base = match locale {
        Some(l) => match cldr::number_symbols(l)? {
            Some(record) => Some(record),
            None => {
                let carries = cldr::locales()?.join(", ");
                return Err(cldr_error(format!(
                    "no baked number symbols for locale {} (package carries: {carries})",
                    ruby_inspect(l)
                )));
            }
        },
        None => None,
    };
    let mut digits: Option<String> = None;
    let record: Option<Json> = if let Some(ns) = &options.numbering_system {
        let system = cldr::numbering_system(ns)?;
        let valid = system
            .as_ref()
            .map(|s| {
                s.get("type").and_then(Json::as_str) == Some("numeric")
                    && s.get("digits").and_then(Json::as_str).is_some()
            })
            .unwrap_or(false);
        if !valid {
            return Err(function_error(format!(
                "NUMBER numberingSystem {} is not a numeric numbering system the package carries",
                ruby_inspect(ns)
            )));
        }
        let system = system.expect("validated numeric system");
        digits = system.get("digits").and_then(Json::as_str).map(str::to_string);
        match cldr::number_symbols_for(loc, ns)? {
            Some(record) => Some(record),
            None => match base {
                Some(record) => Some(record),
                None => cldr::number_symbols("en-US")?,
            },
        }
    } else {
        match base {
            Some(record) => Some(record),
            None => cldr::number_symbols("en-US")?,
        }
    };
    let scientific_pattern = cldr::number_patterns(loc)?
        .and_then(|patterns| {
            patterns
                .get("scientific_pattern")
                .and_then(Json::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "#E0".to_string());
    Ok(std::borrow::Cow::Owned(number_data_from_record(
        record.as_ref(),
        loc,
        digits,
        scientific_pattern,
    )))
}

// ---- the Fluent NUMBER pipeline ---------------------------------------------

fn currency_digits(code: &str) -> u32 {
    match cldr::currency_fraction(code) {
        Ok(record) => record
            .get("digits")
            .and_then(Json::as_i64)
            .map(|d| d.max(0) as u32)
            .unwrap_or(2),
        Err(_) => 2,
    }
}

fn fluent_effective_options(options: &NumberOptions) -> NumberOptions {
    let mut o = options.clone();
    if o.minimum_significant_digits.is_some() || o.maximum_significant_digits.is_some() {
        return o;
    }
    let style = o.style.unwrap_or(FluentStyle::Decimal);
    let (lo, hi) = if style == FluentStyle::Currency {
        let digits = currency_digits(o.currency.as_deref().unwrap_or(""));
        (
            o.minimum_fraction_digits.unwrap_or(digits),
            o.maximum_fraction_digits.unwrap_or(digits),
        )
    } else {
        (
            o.minimum_fraction_digits.unwrap_or(0),
            o.maximum_fraction_digits
                .unwrap_or(if style == FluentStyle::Percent { 0 } else { 3 }),
        )
    };
    let hi = if hi < lo { lo } else { hi };
    o.minimum_fraction_digits = Some(lo);
    o.maximum_fraction_digits = Some(hi);
    o
}

fn digits_for(
    mag: &Dec,
    options: &NumberOptions,
    style: FluentStyle,
    _negative: bool,
) -> (String, String) {
    let (default_min, default_max) = match style {
        FluentStyle::Percent | FluentStyle::Decimal => (0i32, if style == FluentStyle::Percent { 0 } else { 3 }),
        FluentStyle::Currency | FluentStyle::Unit => (2, 2),
    };
    let mnfd = options.minimum_fraction_digits.map(|v| v as i32);
    let mxfd = options.maximum_fraction_digits.map(|v| v as i32);
    let mnsd = options.minimum_significant_digits.map(|v| v as i32);
    let mxsd = options.maximum_significant_digits.map(|v| v as i32);
    if mnsd.is_some() || mxsd.is_some() {
        return round_significant_fluent(mag, mxsd.unwrap_or(21), mnsd.unwrap_or(1));
    }
    let lo = mnfd.unwrap_or(default_min);
    let mut hi = mxfd.unwrap_or(default_max);
    if hi < lo {
        hi = lo;
    }
    round_fraction_fluent(mag, hi, lo)
}

fn map_digits(text: &str, data: &NumberData) -> String {
    let Some(digits) = &data.digits else {
        return text.to_string();
    };
    let table: Vec<char> = digits.chars().collect();
    if table.len() != 10 {
        return text.to_string();
    }
    text.chars()
        .map(|ch| match ch {
            '0'..='9' => table[(ch as u32 - '0' as u32) as usize],
            other => other,
        })
        .collect()
}

/// Appends the grouped integer and fraction digits to `out` — the
/// grouping walks `int_str` in place (no chunk Strings, no per-chunk
/// digit-mapping copies; rhoella-rs#143).
fn append_body_fluent(
    out: &mut String,
    int_str: &str,
    frac_str: &str,
    data: &NumberData,
    options: &NumberOptions,
) {
    let min_group = match options.use_grouping.unwrap_or(UseGrouping::Auto) {
        UseGrouping::Never => None,
        UseGrouping::Always => Some(1),
        UseGrouping::Min2 => Some(2),
        UseGrouping::Auto => Some(data.min_grouping),
    };
    let size = data.group_size;
    let width = match min_group {
        Some(min) if size != 0 && int_str.len() >= size + min => size,
        _ => 0,
    };
    let mapped: Option<Vec<char>> = data
        .digits
        .as_ref()
        .map(|d| d.chars().collect::<Vec<char>>())
        .filter(|table| table.len() == 10);
    let push_digits = |out: &mut String, text: &str| match &mapped {
        Some(table) => {
            for ch in text.chars() {
                if ch.is_ascii_digit() {
                    out.push(table[(ch as u32 - '0' as u32) as usize]);
                } else {
                    out.push(ch);
                }
            }
        }
        None => out.push_str(text),
    };
    if width == 0 {
        push_digits(out, int_str);
    } else {
        let mut first = int_str.len() % width;
        if first == 0 {
            first = width;
        }
        push_digits(out, &int_str[..first]);
        let mut at = first;
        while at < int_str.len() {
            out.push_str(&data.group);
            push_digits(out, &int_str[at..at + width]);
            at += width;
        }
    }
    if !frac_str.is_empty() {
        out.push_str(&data.decimal);
        push_digits(out, frac_str);
    }
}

fn sign_for_fluent(negative: bool, zero: bool, options: &NumberOptions) -> Option<bool> {
    // Some(true) = minus, Some(false) = plus, None = no sign.
    match options.sign_display.unwrap_or(SignDisplay::Auto) {
        SignDisplay::Always => Some(negative),
        SignDisplay::ExceptZero => {
            if negative {
                Some(true)
            } else if zero {
                None
            } else {
                Some(false)
            }
        }
        SignDisplay::Never => None,
        SignDisplay::Auto => {
            if negative {
                Some(true)
            } else {
                None
            }
        }
    }
}

fn currency_symbol_fluent(code: &str, locale: &str, form: &str) -> String {
    cldr::currency_symbol(code, locale, form)
        .ok()
        .flatten()
        .unwrap_or_else(|| code.to_string())
}

fn currency_marker(options: &NumberOptions, data: &NumberData) -> String {
    let code = options.currency.clone().unwrap_or_default();
    let locale = data.locale_name();
    match options.currency_display.unwrap_or(CurrencyDisplay::Symbol) {
        CurrencyDisplay::Code => code,
        CurrencyDisplay::Name => cldr::currency_name(&code, locale)
            .ok()
            .flatten()
            .unwrap_or(code),
        CurrencyDisplay::NarrowSymbol => currency_symbol_fluent(&code, locale, "narrow"),
        CurrencyDisplay::Symbol => currency_symbol_fluent(&code, locale, "standard"),
    }
}

/// The reference's `expand_pattern`: prefix = the chars before the
/// first placeholder char (`0#.,`), then the run of placeholder chars,
/// then the suffix. Percent signs and currency markers in both sides
/// are replaced by the locale's symbol.
fn expand_pattern(
    subpattern: &str,
    style: FluentStyle,
    options: &NumberOptions,
    data: &NumberData,
) -> (String, String) {
    let chars: Vec<char> = subpattern.chars().collect();
    let is_placeholder = |c: char| matches!(c, '0' | '#' | '.' | ',');
    let Some(first) = chars.iter().position(|c| is_placeholder(*c)) else {
        return (String::new(), String::new());
    };
    let mut run_end = first;
    while run_end < chars.len() && is_placeholder(chars[run_end]) {
        run_end += 1;
    }
    let prefix: String = chars[..first].iter().collect();
    let suffix: String = chars[run_end..].iter().collect();
    let mut prefix = prefix;
    let mut suffix = suffix;
    match style {
        FluentStyle::Percent => {
            prefix = prefix.replace('%', &data.percent);
            suffix = suffix.replace('%', &data.percent);
        }
        FluentStyle::Currency => {
            let marker = currency_marker(options, data);
            prefix = prefix.replace('¤', &marker);
            suffix = suffix.replace('¤', &marker);
        }
        FluentStyle::Decimal | FluentStyle::Unit => {}
    }
    (prefix, suffix)
}

fn pattern_for_fluent(
    style: FluentStyle,
    options: &NumberOptions,
    data: &NumberData,
) -> ((String, String), Option<(String, String)>) {
    let pat = match style {
        FluentStyle::Percent => &data.percent_pattern,
        FluentStyle::Currency => &data.currency_pattern,
        _ => &data.decimal_pattern,
    };
    let mut parts = pat.splitn(2, ';');
    let positive = expand_pattern(parts.next().unwrap_or(""), style, options, data);
    let negative = parts
        .next()
        .map(|neg| expand_pattern(neg, style, options, data));
    (positive, negative)
}

struct Core {
    int: String,
    frac: String,
    negative: bool,
    zero: bool,
    prefix: String,
    suffix: String,
}

impl Core {
    fn count(&self) -> String {
        if self.frac.is_empty() {
            self.int.clone()
        } else {
            format!("{}.{}", self.int, self.frac)
        }
    }
}

fn fluent_decimal_core(
    value: &Dec,
    options: &NumberOptions,
    negative_zero: bool,
) -> Core {
    let negative = value.is_negative() || (value.is_zero() && negative_zero);
    // The rounding only reads the magnitude digits and exponent (the
    // sign is the `neg` flag), so no `abs()` clone is needed
    // (rhoella-rs#143).
    let (int_str, frac_str) = digits_for(value, options, FluentStyle::Decimal, negative);
    let min_int = options.minimum_integer_digits.unwrap_or(1) as usize;
    let int_str = if int_str.len() < min_int {
        format!("{}{}", "0".repeat(min_int - int_str.len()), int_str)
    } else {
        int_str
    };
    let zero =
        int_str.bytes().all(|b| b == b'0') && frac_str.bytes().all(|b| b == b'0');
    Core {
        int: int_str,
        frac: frac_str,
        negative,
        zero,
        prefix: String::new(),
        suffix: String::new(),
    }
}

fn scientific_affixes(data: &NumberData, exp: i32) -> (String, String, String) {
    let mut pattern = data.scientific_pattern.clone();
    if pattern.is_empty() {
        pattern = "#E0".to_string();
    }
    let chars: Vec<char> = pattern.chars().collect();
    if chars.len() > 2 && chars[0] == '[' && chars[chars.len() - 1] == ']' {
        pattern = chars[1..chars.len() - 1].iter().collect();
    }
    if !pattern.contains('E') {
        pattern = "#E0".to_string();
    }
    let idx = pattern.find('E').expect("pattern carries E");
    let mant_part = &pattern[..idx];
    let exp_part = &pattern[idx + 1..];
    let hash = mant_part.find('#').unwrap_or(0);
    let mant_prefix = mant_part[..hash].to_string();
    let mant_suffix = mant_part
        .get(hash + 1..)
        .unwrap_or("")
        .to_string();
    let zeros_at = exp_part.find('0');
    let (mut exp_prefix, exp_zeros, exp_suffix) = match zeros_at {
        Some(z) => {
            let rest = &exp_part[z..];
            let zero_count = rest.chars().take_while(|c| *c == '0').count();
            (
                exp_part[..z].to_string(),
                zero_count as usize,
                rest[zero_count..].to_string(),
            )
        }
        None => (exp_part.to_string(), 1usize, String::new()),
    };
    let plus = exp_prefix.contains('+');
    exp_prefix = exp_prefix.replace('+', "");
    let sign = if exp < 0 {
        data.minus.clone()
    } else if plus {
        data.plus.clone()
    } else {
        String::new()
    };
    let digits = map_digits(
        &format!("{:0>width$}", exp.abs(), width = exp_zeros),
        data,
    );
    (
        mant_prefix,
        mant_suffix,
        format!("E{exp_prefix}{sign}{digits}{exp_suffix}"),
    )
}

fn fluent_scientific_core(
    value: &Dec,
    options: &NumberOptions,
    data: &NumberData,
    notation: Notation,
    negative_zero: bool,
) -> Core {
    let negative = value.is_negative() || (value.is_zero() && negative_zero);
    let mag = value.abs();
    let mut exp = 0i32;
    let mut mant = Dec::zero();
    if !mag.is_zero() {
        let e = exponent_of(&mag);
        exp = if notation == Notation::Engineering {
            e.div_euclid(3) * 3
        } else {
            e
        };
        mant = mag.mul_pow10(-exp);
    }
    let (mut int_str, mut frac_str) =
        digits_for(&mant, options, FluentStyle::Decimal, negative);
    let limit = if notation == Notation::Engineering { 1000 } else { 10 };
    let step = if notation == Notation::Engineering { 3 } else { 1 };
    let limit_digits = int_digits_of(limit);
    for _ in 0..8 {
        let rounded = dec_from_int_frac(&int_str, &frac_str);
        if cmp_mag_to_int(&rounded, &limit_digits) == Ordering::Less {
            break;
        }
        exp += step;
        mant = mag.mul_pow10(-exp);
        let next = digits_for(&mant, options, FluentStyle::Decimal, negative);
        int_str = next.0;
        frac_str = next.1;
    }
    let (mant_prefix, mant_suffix, exp_text) = scientific_affixes(data, exp);
    let zero =
        int_str.bytes().all(|b| b == b'0') && frac_str.bytes().all(|b| b == b'0');
    Core {
        int: int_str,
        frac: frac_str,
        negative,
        zero,
        prefix: mant_prefix,
        suffix: format!("{mant_suffix}{exp_text}"),
    }
}

struct CompactPattern {
    prefix: String,
    suffix: String,
    zeros: usize,
}

fn parse_compact_pattern(pattern: &str) -> CompactPattern {
    let chars: Vec<char> = pattern.chars().collect();
    let mut text = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\'' {
            if i + 1 < chars.len() && chars[i + 1] == '\'' {
                text.push('\'');
                i += 2;
            } else {
                let mut j = i + 1;
                while j < chars.len() && chars[j] != '\'' {
                    text.push(chars[j]);
                    j += 1;
                }
                i = j + 1;
            }
        } else {
            text.push(ch);
            i += 1;
        }
    }
    match text.find('0') {
        None => CompactPattern {
            prefix: text,
            suffix: String::new(),
            zeros: 0,
        },
        Some(z) => {
            let prefix = text[..z].to_string();
            let rest = &text[z..];
            let zeros = rest.chars().take_while(|c| *c == '0').count();
            let suffix = rest[zeros..].to_string();
            CompactPattern {
                prefix,
                suffix,
                zeros,
            }
        }
    }
}

fn plain_compact(pattern: &str) -> bool {
    let parsed = parse_compact_pattern(pattern);
    parsed.zeros > 0 && parsed.prefix.is_empty() && parsed.suffix.is_empty()
}

/// `mag / divisor` where the divisor is a power of ten (the CLDR
/// compact magnitudes); `None` when the divisor is not one.
fn divide_by_divisor(mag: &Dec, divisor: i64) -> Option<Dec> {
    let k = pow10_exponent(divisor)?;
    Some(mag.mul_pow10(-k))
}

#[allow(clippy::too_many_lines)]
fn fluent_compact_core(
    value: &Dec,
    options: &NumberOptions,
    data: &NumberData,
    negative_zero: bool,
    explicit_rounding: bool,
) -> Result<Core, FluentError> {
    let negative = value.is_negative() || (value.is_zero() && negative_zero);
    let mag = value.abs();
    let locale = data.locale_name().to_string();
    let compact_style = match options.compact_display.unwrap_or(CompactDisplay::Short) {
        CompactDisplay::Short => "short",
        CompactDisplay::Long => "long",
    };
    let formats = cldr::compact_decimal_formats(&locale).ok().flatten();
    let table = formats.as_ref().and_then(|f| f.get(compact_style)).cloned();
    let Some(table) = table.filter(|t| t.as_object().map(|o| !o.is_empty()).unwrap_or(false))
    else {
        return Ok(fluent_decimal_core(value, options, negative_zero));
    };

    let mut c_opts = options.clone();
    if !explicit_rounding {
        c_opts.minimum_significant_digits = Some(1);
        c_opts.maximum_significant_digits = Some(2);
    }
    let (int0, frac0) = digits_for(&mag, &c_opts, FluentStyle::Decimal, negative);
    let rounded = dec_from_int_frac(&int0, &frac0);
    let thousand = int_digits_of(1000);
    if rounded.is_zero() || cmp_mag_to_int(&rounded, &thousand) == Ordering::Less {
        return Ok(fluent_decimal_core(value, &c_opts, negative_zero));
    }
    let mut keys: Vec<i64> = table
        .as_object()
        .map(|o| {
            o.keys()
                .filter_map(|k| k.parse::<i64>().ok())
                .filter(|k| *k > 0)
                .collect()
        })
        .unwrap_or_default();
    keys.sort_unstable();
    if keys.is_empty() {
        return Ok(fluent_decimal_core(value, &c_opts, negative_zero));
    }
    let exp = exponent_of(&rounded);
    let mut key = keys
        .iter()
        .rev()
        .find(|k| (decimal_digits(**k) as i32 - 1) <= exp)
        .copied()
        .unwrap_or(keys[0]);
    let max_key_exp = decimal_digits(*keys.last().unwrap()) as i32 - 1;
    let style_str = compact_style;

    loop {
        let other = match cldr::compact_decimal_pattern(&locale, &key.to_string(), "other", style_str)? {
            Some(pattern) => pattern,
            None => return Ok(fluent_decimal_core(value, &c_opts, negative_zero)),
        };
        if plain_compact(&other) {
            return Ok(fluent_decimal_core(value, &c_opts, negative_zero));
        }
        let parsed = parse_compact_pattern(&other);
        let d0 = if parsed.zeros == 0 { 1 } else { parsed.zeros };
        let divisor = key / 10i64.pow((d0 - 1) as u32);
        if divisor == 0 {
            return Ok(fluent_decimal_core(value, &c_opts, negative_zero));
        }
        let Some(scaled) = divide_by_divisor(&mag, divisor) else {
            return Ok(fluent_decimal_core(value, &c_opts, negative_zero));
        };
        let (mut int_s, mut frac_s) = digits_for(&scaled, &c_opts, FluentStyle::Decimal, negative);
        let scaled_r = dec_from_int_frac(&int_s, &frac_s);
        let bound = int_digits_of(10i64.pow(d0 as u32));
        if cmp_mag_to_int(&scaled_r, &bound) != Ordering::Less {
            let key_exp = decimal_digits(key) as i32 - 1;
            if key_exp < max_key_exp {
                key = keys
                    .iter()
                    .find(|k| decimal_digits(**k) as i32 - 1 > key_exp)
                    .copied()
                    .unwrap_or(key * 10);
            } else {
                key *= 10;
            }
            continue;
        }
        let scaled_str = if frac_s.is_empty() {
            int_s.clone()
        } else {
            format!("{int_s}.{frac_s}")
        };
        let entry = table.get(key.to_string());
        let has_one = entry
            .and_then(|e| e.get("1"))
            .map(|v| !v.is_null())
            .unwrap_or(false);
        let one_digits = int_digits_of(1);
        let count = if !negative && cmp_mag_to_int(&scaled_r, &one_digits) == Ordering::Equal && has_one {
            "1".to_string()
        } else {
            crate::plural_rules::category(&scaled_str, &locale, "cardinal")?
        };
        let pattern = cldr::compact_decimal_pattern(&locale, &key.to_string(), &count, style_str)?
            .unwrap_or_else(|| other.clone());
        let parsed = parse_compact_pattern(&pattern);
        if parsed.zeros == 0 {
            let literal = format!("{}{}", parsed.prefix, parsed.suffix);
            return Ok(Core {
                int: String::new(),
                frac: String::new(),
                negative,
                zero: false,
                prefix: String::new(),
                suffix: literal,
            });
        }
        if parsed.zeros != d0 {
            let new_divisor = key / 10i64.pow((parsed.zeros - 1) as u32);
            if new_divisor > 0 {
                if let Some(new_scaled) = divide_by_divisor(&mag, new_divisor) {
                    let next = digits_for(&new_scaled, &c_opts, FluentStyle::Decimal, negative);
                    int_s = next.0;
                    frac_s = next.1;
                }
            }
        }
        let min_int = options.minimum_integer_digits.unwrap_or(1) as usize;
        let int_s = if int_s.len() < min_int {
            format!("{}{}", "0".repeat(min_int - int_s.len()), int_s)
        } else {
            int_s
        };
        let zero =
            int_s.bytes().all(|b| b == b'0') && frac_s.bytes().all(|b| b == b'0');
        return Ok(Core {
            int: int_s,
            frac: frac_s,
            negative,
            zero,
            prefix: parsed.prefix,
            suffix: parsed.suffix,
        });
    }
}

fn assemble_core(
    core: &Core,
    options: &NumberOptions,
    data: &NumberData,
    style: FluentStyle,
) -> Result<String, FluentError> {
    let mut sign = sign_for_fluent(core.negative, core.zero, options);
    if style == FluentStyle::Currency
        && options.currency_display.unwrap_or(CurrencyDisplay::Symbol) == CurrencyDisplay::Name
    {
        return assemble_currency_name(core, options, data, sign);
    }
    let mut prefix = String::new();
    let mut suffix = String::new();
    if style == FluentStyle::Percent || style == FluentStyle::Currency {
        let (pos, neg) = pattern_for_fluent(style, options, data);
        if core.negative && neg.is_some() && sign == Some(true) {
            let (p, s) = neg.expect("checked");
            prefix = p;
            suffix = s;
            sign = None;
        } else {
            prefix = pos.0;
            suffix = pos.1;
        }
    }
    let mut out = String::with_capacity(
        data.minus.len()
            + prefix.len()
            + core.prefix.len()
            + core.int.len()
            + core.frac.len()
            + data.group.len() * (core.int.len() / data.group_size.max(1) + 1)
            + data.decimal.len()
            + core.suffix.len()
            + suffix.len()
            + 1,
    );
    match sign {
        Some(true) => out.push_str(&data.minus),
        Some(false) => out.push_str(&data.plus),
        None => {}
    }
    if !prefix.is_empty() {
        out.push_str(&prefix);
    }
    if !core.prefix.is_empty() {
        out.push_str(&core.prefix);
    }
    append_body_fluent(&mut out, &core.int, &core.frac, data, options);
    if !core.suffix.is_empty() {
        out.push_str(&core.suffix);
    }
    if !suffix.is_empty() {
        out.push_str(&suffix);
    }
    Ok(out)
}

fn assemble_currency_name(
    core: &Core,
    options: &NumberOptions,
    data: &NumberData,
    sign: Option<bool>,
) -> Result<String, FluentError> {
    let locale = data.locale_name().to_string();
    let code = options.currency.clone().unwrap_or_default();
    let count = core.count();
    let Some(pattern) = cldr::currency_pattern(&code, &count, &locale)? else {
        return Err(cldr_error(format!(
            "no currency pattern for {} in {}",
            ruby_inspect(&code),
            ruby_inspect(&locale)
        )));
    };
    let mut number = String::new();
    match sign {
        Some(true) => number.push_str(&data.minus),
        Some(false) => number.push_str(&data.plus),
        None => {}
    }
    append_body_fluent(&mut number, &core.int, &core.frac, data, options);
    Ok(pattern.replace("{0}", &number))
}

fn resolve_unit_id(unit: &str, locale: &str, form: &str) -> Result<String, FluentError> {
    let ids = cldr::unit_ids(locale, form)?;
    if ids.iter().any(|id| id == unit) {
        return Ok(unit.to_string());
    }
    let matches: Vec<&String> = ids
        .iter()
        .filter(|id| id.splitn(2, '-').nth(1) == Some(unit))
        .collect();
    if matches.len() == 1 {
        Ok(matches[0].clone())
    } else {
        Ok(unit.to_string())
    }
}

fn fluent_unit_format(
    core: &Core,
    options: &NumberOptions,
    data: &NumberData,
) -> Result<String, FluentError> {
    let locale = data.locale_name().to_string();
    let number = assemble_core(core, options, data, FluentStyle::Decimal)?;
    let mut count = core.count();
    if count.is_empty() {
        count = "0".to_string();
    }
    let form = match options.unit_display.unwrap_or(UnitDisplay::Short) {
        UnitDisplay::Short => "short",
        UnitDisplay::Long => "long",
        UnitDisplay::Narrow => "narrow",
    };
    let unit = options.unit.clone().unwrap_or_default();
    let unit_id = resolve_unit_id(&unit, &locale, form)?;
    let Some(pattern) = cldr::unit_pattern(&unit_id, &count, &locale, form)? else {
        return Err(cldr_error(format!(
            "no unit pattern for {} in {}",
            ruby_inspect(&unit),
            ruby_inspect(&locale)
        )));
    };
    Ok(pattern.replace("{0}", &number))
}

fn fluent_format(
    value: &Dec,
    options: &NumberOptions,
    data: &NumberData,
    negative_zero: bool,
) -> Result<String, FluentError> {
    let explicit_rounding = options.minimum_fraction_digits.is_some()
        || options.maximum_fraction_digits.is_some()
        || options.minimum_significant_digits.is_some()
        || options.maximum_significant_digits.is_some();
    let eff = fluent_effective_options(options);
    let style = eff.style.unwrap_or(FluentStyle::Decimal);
    let percent_value;
    let v: &Dec = if style == FluentStyle::Percent {
        percent_value = value.mul_pow10(2);
        &percent_value
    } else {
        value
    };
    let notation = eff.notation.unwrap_or(Notation::Standard);
    let core = match notation {
        Notation::Scientific | Notation::Engineering => {
            fluent_scientific_core(v, &eff, data, notation, negative_zero)
        }
        Notation::Compact => fluent_compact_core(v, &eff, data, negative_zero, explicit_rounding)?,
        Notation::Standard => fluent_decimal_core(v, &eff, negative_zero),
    };
    if style == FluentStyle::Unit {
        return fluent_unit_format(&core, &eff, data);
    }
    assemble_core(&core, &eff, data, style)
}

/// The registered Fluent `NUMBER` builtin (rhoella/rhoella#441): the
/// decimal-string value and the Intl.NumberFormat option subset Fluent
/// carries, with the reference's error contract — a non-numeric value
/// or a bad option value is a FunctionError (the `NUMBER()` fallback),
/// an unknown locale/unit is a loud CldrError.
pub(crate) fn number_function(
    positional: &[String],
    named: &HashMap<String, String>,
) -> Result<String, FluentError> {
    let value = positional.first().map(String::as_str).unwrap_or("");
    // The optionless default path (the Fluent `NUMBER($n)` with the
    // static en-US defaults): a plain non-negative decimal with at
    // most three fraction digits formats in one pass into one String
    // (rhoella-rs#163) — the same int/frac/grouping result the general
    // pipeline computes (digits_for's default max 3 fraction digits,
    // trailing zeros trimmed, min_integer 1, en-US grouping every 3
    // digits from 4, no sign for non-negative values).
    if named.is_empty() {
        if let Some(formatted) = default_decimal_fast(value) {
            return Ok(formatted);
        }
    }
    let Some(parsed) = parse_number(value) else {
        return Err(function_error(format!(
            "NUMBER expects a number, got {}",
            ruby_inspect(value)
        )));
    };
    let negative_zero = value.trim().starts_with('-') && parsed.is_zero();
    let rational = if parsed.is_zero() {
        Dec::zero()
    } else {
        parsed
    };
    let options = number_options(named)?;
    let data = number_data(options.locale.as_deref(), &options)?;
    fluent_format(&rational, &options, data.as_ref(), negative_zero)
}

// ---- the Fluent DATETIME builtin (rhoella/rhoella#441) ----------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Instant {
    y: i32,
    mo: u32,
    d: u32,
    h: u32,
    mi: u32,
    s: u32,
    ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HourCycle {
    H11,
    H12,
    H23,
    H24,
}

#[derive(Debug, Clone, Default)]
struct DateTimeOptions {
    date_style: Option<String>,
    time_style: Option<String>,
    weekday: Option<String>,
    era: Option<String>,
    year: Option<String>,
    month: Option<String>,
    day: Option<String>,
    hour: Option<String>,
    minute: Option<String>,
    second: Option<String>,
    fractional_second_digits: Option<u32>,
    day_period: Option<String>,
    hour_cycle: Option<HourCycle>,
    time_zone_name: Option<String>,
}

const UTC_ZONE: &str = "Etc/UTC";

fn days_in_month(year: i32, month: u32) -> u32 {
    if month == 2 && year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) {
        return 29;
    }
    [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][(month - 1) as usize]
}

/// Days since 1970-01-01 (proleptic Gregorian) — Hinnant's algorithm.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn parse_digits(bytes: &[u8], range: std::ops::Range<usize>) -> Option<u32> {
    if range.end > bytes.len() {
        return None;
    }
    let mut value = 0u32;
    for &b in &bytes[range] {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u32::from(b - b'0');
    }
    Some(value)
}

/// Parse an ISO-8601 date ("YYYY-MM-DD") or date-time
/// ("YYYY-MM-DDTHH:MM[:SS[.fff]][Z|±HH:MM]") as UTC components — an
/// explicit offset converts the instant to UTC; `None` for any other
/// shape (the reference's `ISO_INSTANT_RE` + validity checks).
fn parse_iso_instant(text: &str) -> Option<Instant> {
    let trimmed = text.trim();
    if !trimmed.is_ascii() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = parse_digits(bytes, 0..4)? as i32;
    let month = parse_digits(bytes, 5..7)?;
    let day = parse_digits(bytes, 8..10)?;
    let mut pos = 10;
    let mut hour = 0u32;
    let mut minute = 0u32;
    let mut second = 0u32;
    let mut ms = 0u32;
    let mut offset: i64 = 0;
    if pos < bytes.len() {
        if bytes[pos] != b'T' {
            return None;
        }
        pos += 1;
        if bytes.len() < pos + 5 || bytes[pos + 2] != b':' {
            return None;
        }
        hour = parse_digits(bytes, pos..pos + 2)?;
        minute = parse_digits(bytes, pos + 3..pos + 5)?;
        pos += 5;
        if pos < bytes.len() && bytes[pos] == b':' {
            pos += 1;
            if bytes.len() < pos + 2 {
                return None;
            }
            second = parse_digits(bytes, pos..pos + 2)?;
            pos += 2;
            if pos < bytes.len() && bytes[pos] == b'.' {
                pos += 1;
                let start = pos;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
                let frac_len = pos - start;
                if frac_len == 0 || frac_len > 9 {
                    return None;
                }
                let frac = &trimmed[start..pos];
                let mut padded = frac.to_string();
                while padded.len() < 3 {
                    padded.push('0');
                }
                ms = padded[..3].parse::<u32>().ok()?;
            }
        }
        if pos < bytes.len() {
            if bytes[pos] == b'Z' {
                pos += 1;
            } else if bytes[pos] == b'+' || bytes[pos] == b'-' {
                let negative_offset = bytes[pos] == b'-';
                pos += 1;
                if bytes.len() < pos + 5 || bytes[pos + 2] != b':' {
                    return None;
                }
                let oh = parse_digits(bytes, pos..pos + 2)?;
                let om = parse_digits(bytes, pos + 3..pos + 5)?;
                if oh > 23 || om > 59 {
                    return None;
                }
                offset = i64::from(oh) * 3600 + i64::from(om) * 60;
                if negative_offset {
                    offset = -offset;
                }
                pos += 5;
            } else {
                return None;
            }
        }
    }
    if pos != bytes.len() {
        return None;
    }
    if year < 1 || !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let seconds = days_from_civil(i64::from(year), i64::from(month), i64::from(day)) * 86400
        + i64::from(hour) * 3600
        + i64::from(minute) * 60
        + i64::from(second)
        - offset;
    let days = seconds.div_euclid(86400);
    let secs_of_day = seconds.rem_euclid(86400);
    let (y, mo, d) = civil_from_days(days);
    Some(Instant {
        y: y as i32,
        mo: mo as u32,
        d: d as u32,
        h: (secs_of_day / 3600) as u32,
        mi: ((secs_of_day % 3600) / 60) as u32,
        s: (secs_of_day % 60) as u32,
        ms,
    })
}

fn datetime_enum(
    named: &HashMap<String, String>,
    name: &str,
    allowed: &[&str],
) -> Result<Option<String>, FluentError> {
    match named.get(name) {
        None => Ok(None),
        Some(raw) => {
            if allowed.contains(&raw.as_str()) {
                Ok(Some(raw.clone()))
            } else {
                Err(function_error(format!(
                    "DATETIME option {name} does not accept {} (expected one of: {})",
                    ruby_inspect(raw),
                    allowed.join(", ")
                )))
            }
        }
    }
}

const DATETIME_STYLES: &[&str] = &["full", "long", "medium", "short"];
const COMPONENT_VALUES: &[(&str, &[&str])] = &[
    ("weekday", &["long", "short", "narrow"]),
    ("era", &["long", "short", "narrow"]),
    ("year", &["numeric", "2-digit"]),
    ("month", &["numeric", "2-digit", "long", "short", "narrow"]),
    ("day", &["numeric", "2-digit"]),
    ("hour", &["numeric", "2-digit"]),
    ("minute", &["numeric", "2-digit"]),
    ("second", &["numeric", "2-digit"]),
];
const DATETIME_HOUR_CYCLES: &[&str] = &["h11", "h12", "h23", "h24"];
const DATETIME_DAY_PERIODS: &[&str] = &["narrow", "short", "long"];
const DATETIME_TIME_ZONE_NAMES: &[&str] = &[
    "short",
    "long",
    "shortOffset",
    "longOffset",
    "shortGeneric",
    "longGeneric",
];
const DATETIME_TIME_ZONES: &[&str] = &["UTC", "Etc/UTC"];

fn set_component(options: &mut DateTimeOptions, name: &str, value: String) {
    match name {
        "weekday" => options.weekday = Some(value),
        "era" => options.era = Some(value),
        "year" => options.year = Some(value),
        "month" => options.month = Some(value),
        "day" => options.day = Some(value),
        "hour" => options.hour = Some(value),
        "minute" => options.minute = Some(value),
        "second" => options.second = Some(value),
        _ => {}
    }
}

fn datetime_options(named: &HashMap<String, String>) -> Result<DateTimeOptions, FluentError> {
    let mut options = DateTimeOptions::default();
    let date_style = datetime_enum(named, "dateStyle", DATETIME_STYLES)?;
    let time_style = datetime_enum(named, "timeStyle", DATETIME_STYLES)?;
    for (name, allowed) in COMPONENT_VALUES {
        if let Some(value) = datetime_enum(named, name, allowed)? {
            set_component(&mut options, name, value);
        }
    }
    if let Some(fsd) = named.get("fractionalSecondDigits") {
        if !["1", "2", "3"].contains(&fsd.as_str()) {
            return Err(function_error(format!(
                "DATETIME option fractionalSecondDigits does not accept {} (expected one of: 1, 2, 3)",
                ruby_inspect(fsd)
            )));
        }
        options.fractional_second_digits = fsd.parse::<u32>().ok();
    }
    if let Some(dp) = datetime_enum(named, "dayPeriod", DATETIME_DAY_PERIODS)? {
        options.day_period = Some(dp);
    }
    if let Some(tzn) = datetime_enum(named, "timeZoneName", DATETIME_TIME_ZONE_NAMES)? {
        options.time_zone_name = Some(tzn);
    }
    if let Some(tz) = named.get("timeZone") {
        if !DATETIME_TIME_ZONES.contains(&tz.as_str()) {
            return Err(function_error(format!(
                "DATETIME timeZone only supports UTC (the sealed package carries no zone transitions), got {}",
                ruby_inspect(tz)
            )));
        }
    }
    if let Some(h12) = named.get("hour12") {
        options.hour_cycle = Some(match h12.as_str() {
            "true" | "1" => HourCycle::H12,
            "false" | "0" => HourCycle::H23,
            _ => {
                return Err(function_error(format!(
                    "DATETIME option hour12 does not accept {} (expected true or false)",
                    ruby_inspect(h12)
                )))
            }
        });
    } else if let Some(hc) = datetime_enum(named, "hourCycle", DATETIME_HOUR_CYCLES)? {
        options.hour_cycle = Some(match hc.as_str() {
            "h11" => HourCycle::H11,
            "h12" => HourCycle::H12,
            "h23" => HourCycle::H23,
            _ => HourCycle::H24,
        });
    }

    let component_used = [
        "weekday",
        "era",
        "year",
        "month",
        "day",
        "hour",
        "minute",
        "second",
        "fractionalSecondDigits",
        "dayPeriod",
        "hour12",
        "hourCycle",
        "timeZoneName",
    ]
    .iter()
    .any(|name| named.contains_key(*name));
    if date_style.is_some() || time_style.is_some() {
        if component_used {
            return Err(function_error(
                "DATETIME dateStyle/timeStyle cannot combine with component options",
            ));
        }
        options.date_style = date_style;
        options.time_style = time_style;
        return Ok(options);
    }
    if options.fractional_second_digits.is_some() && options.second.is_none() {
        return Err(function_error(
            "DATETIME fractionalSecondDigits needs the second option",
        ));
    }
    if options.day_period.is_some() && options.hour.is_none() {
        return Err(function_error("DATETIME dayPeriod needs the hour option"));
    }
    if options.time_zone_name.is_some()
        && options.hour.is_none()
        && options.minute.is_none()
        && options.second.is_none()
    {
        return Err(function_error(
            "DATETIME timeZoneName needs a time component (hour, minute or second)",
        ));
    }
    if options.weekday.is_none()
        && options.era.is_none()
        && options.year.is_none()
        && options.month.is_none()
        && options.day.is_none()
        && options.hour.is_none()
        && options.minute.is_none()
        && options.second.is_none()
    {
        // Intl's default: year, month and day numeric (skeleton "yMd").
        options.year = Some("numeric".to_string());
        options.month = Some("numeric".to_string());
        options.day = Some("numeric".to_string());
    }
    Ok(options)
}

// ---- the date pattern renderer ----------------------------------------------

fn json_str_at<'a>(value: &'a Json, path: &[&str]) -> Option<&'a Json> {
    let mut cur = value;
    for key in path {
        cur = cur.get(*key)?;
    }
    Some(cur)
}

fn symbols_locale(locale: &str) -> Json {
    match cldr::calendar_symbols(locale) {
        Ok(Some(value)) => value,
        _ => match cldr::calendar_symbols("en-US") {
            Ok(Some(value)) => value,
            _ => Json::Null,
        },
    }
}

fn style_pattern(locale: &str, kind: &str, style: &str) -> Result<String, FluentError> {
    if let Some(pattern) = cldr::date_pattern(locale, kind, style)? {
        return Ok(pattern);
    }
    if let Some(pattern) = cldr::date_pattern("en-US", kind, style)? {
        return Ok(pattern);
    }
    Err(cldr_error(format!(
        "no baked {kind} pattern for {}",
        ruby_inspect(style)
    )))
}

fn weekday_of(c: &Instant) -> usize {
    let days = days_from_civil(i64::from(c.y), i64::from(c.mo), i64::from(c.d));
    // 1970-01-01 was a Thursday (index 4 with Sunday = 0).
    (days + 4).rem_euclid(7) as usize
}

fn hour_digits(hour: u32, count: usize, cycle: HourCycle) -> String {
    let value = match cycle {
        HourCycle::H11 => hour % 12,
        HourCycle::H24 => {
            if hour == 0 {
                24
            } else {
                hour
            }
        }
        HourCycle::H23 => hour,
        HourCycle::H12 => {
            let h = hour % 12;
            if h == 0 {
                12
            } else {
                h
            }
        }
    };
    format!("{:0width$}", value, width = count)
}

fn fractional_second(c: &Instant, count: usize) -> String {
    let text = format!("{:03}", c.ms % 1000);
    if count <= 3 {
        text.chars().take(count).collect()
    } else {
        format!("{}{}", text, "0".repeat(count - 3))
    }
}

fn second_text(c: &Instant, count: usize, locale: &str, options: &DateTimeOptions) -> String {
    let text = format!("{:0width$}", c.s, width = count);
    let Some(digits) = options.fractional_second_digits else {
        return text;
    };
    let loc = if locale.is_empty() { "en-US" } else { locale };
    let symbols = cldr::number_symbols(loc).ok().flatten();
    let decimal = symbols
        .as_ref()
        .and_then(|s| json_str_at(s, &["symbols", "decimal"]))
        .and_then(Json::as_str)
        .unwrap_or(".")
        .to_string();
    format!("{text}{decimal}{}", fractional_second(c, digits as usize))
}

fn day_period_text(symbols: &Json, hour: u32, cycle: Option<HourCycle>) -> String {
    let periods = symbols.get("dayPeriods").and_then(|p| p.get("format"));
    let table = periods
        .and_then(|p| p.get("wide"))
        .or_else(|| periods.and_then(|p| p.get("abbreviated")));
    let key = match cycle {
        Some(HourCycle::H11) => {
            if hour < 11 {
                "am"
            } else {
                "pm"
            }
        }
        _ => {
            if hour < 12 {
                "am"
            } else {
                "pm"
            }
        }
    };
    table
        .and_then(|t| t.get(key))
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string()
}

fn flexible_day_period(symbols: &Json, c: &Instant, locale: &str) -> String {
    let time = format!("{:02}:{:02}", c.h, c.mi);
    let loc = if locale.is_empty() { "en-US" } else { locale };
    let name = match cldr::day_period(&time, loc, "format") {
        Ok(name) => name,
        Err(_) => {
            if c.h < 12 {
                "am".to_string()
            } else {
                "pm".to_string()
            }
        }
    };
    let periods = symbols.get("dayPeriods").and_then(|p| p.get("format"));
    let table = periods
        .and_then(|p| p.get("wide"))
        .or_else(|| periods.and_then(|p| p.get("abbreviated")));
    let fallback_key = if c.h < 12 { "am" } else { "pm" };
    table
        .and_then(|t| {
            t.get(&name)
                .and_then(Json::as_str)
                .or_else(|| t.get(fallback_key).and_then(Json::as_str))
        })
        .unwrap_or("")
        .to_string()
}

fn month_name(symbols: &Json, month: u32, count: usize) -> Option<String> {
    if count <= 2 {
        return None;
    }
    let width = if count >= 4 { "wide" } else { "abbreviated" };
    let key = month.to_string();
    json_str_at(symbols, &["months", "format", width])
        .and_then(|t| t.get(&key))
        .and_then(Json::as_str)
        .or_else(|| {
            json_str_at(symbols, &["months", "format", "wide"])
                .and_then(|t| t.get(&key))
                .and_then(Json::as_str)
        })
        .map(str::to_string)
}

fn weekday_name(symbols: &Json, c: &Instant, width: &str) -> String {
    let names = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
    let name = names[weekday_of(c)];
    json_str_at(symbols, &["days", "format", width])
        .and_then(|t| t.get(name))
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string()
}

// ---- the UTC zone names -----------------------------------------------------

fn time_zone_name_text(locale: &str, width: &str) -> String {
    let loc = if locale.is_empty() { "en-US" } else { locale };
    if let Some(name) = cldr::time_zone_name(UTC_ZONE, loc, width, "standard")
        .ok()
        .flatten()
    {
        return name;
    }
    if let Some(name) = cldr::time_zone_name(UTC_ZONE, "en-US", width, "standard")
        .ok()
        .flatten()
    {
        return name;
    }
    if width == "long" {
        "Coordinated Universal Time".to_string()
    } else {
        "UTC".to_string()
    }
}

/// Replace runs of `run_char` by the same number of `fill`.
fn zero_runs(text: &str, run_char: char, fill: char) -> String {
    let mut out = String::new();
    let mut run = 0usize;
    for ch in text.chars() {
        if ch == run_char {
            run += 1;
        } else {
            for _ in 0..run {
                out.push(fill);
            }
            run = 0;
            out.push(ch);
        }
    }
    for _ in 0..run {
        out.push(fill);
    }
    out
}

/// Replace every run of `run_char` by a single `fill`.
fn collapse_runs(text: &str, run_char: char, fill: char) -> String {
    let mut out = String::new();
    let mut in_run = false;
    for ch in text.chars() {
        if ch == run_char {
            if !in_run {
                out.push(fill);
                in_run = true;
            }
        } else {
            in_run = false;
            out.push(ch);
        }
    }
    out
}

fn time_zone_offset_text(locale: &str, width: &str) -> String {
    let loc = if locale.is_empty() { "en-US" } else { locale };
    let formats = cldr::time_zone_formats(loc)
        .ok()
        .flatten()
        .or_else(|| cldr::time_zone_formats("en-US").ok().flatten());
    let gmt = formats
        .as_ref()
        .and_then(|f| f.get("gmt_format"))
        .and_then(Json::as_str)
        .unwrap_or("GMT{0}");
    let hour_format = formats
        .as_ref()
        .and_then(|f| f.get("hour_format"))
        .and_then(Json::as_str)
        .unwrap_or("+HH:mm;-HH:mm");
    let pos = hour_format.split(';').next().unwrap_or("");
    let offset = if width == "long" {
        let hours = zero_runs(pos, 'H', '0');
        zero_runs(&hours, 'm', '0')
    } else {
        // The short form strips the minute tail (`[^HhKk]*[mM]+\z`)
        // and collapses the hour run to one zero (`gsub(/H+/, "0")`).
        let chars: Vec<char> = pos.chars().collect();
        let ends_with_minute = chars
            .last()
            .map(|c| matches!(c, 'm' | 'M'))
            .unwrap_or(false);
        let short: String = if ends_with_minute {
            match chars
                .iter()
                .rposition(|c| matches!(c, 'H' | 'h' | 'K' | 'k'))
            {
                Some(index) => chars[..=index].iter().collect(),
                None => String::new(),
            }
        } else {
            pos.to_string()
        };
        collapse_runs(&short, 'H', '0')
    };
    gmt.replace("{0}", &offset)
}

fn time_zone_generic_text(locale: &str, width: &str) -> String {
    let loc = if locale.is_empty() { "en-US" } else { locale };
    if let Some(name) = cldr::time_zone_name(UTC_ZONE, loc, width, "generic")
        .ok()
        .flatten()
    {
        return name;
    }
    if let Some(name) = cldr::time_zone_name(UTC_ZONE, "en-US", width, "generic")
        .ok()
        .flatten()
    {
        return name;
    }
    time_zone_offset_text(locale, width)
}

fn zone_text(locale: &str, style: &str) -> String {
    match style {
        "short" => time_zone_name_text(locale, "short"),
        "long" => time_zone_name_text(locale, "long"),
        "shortOffset" => time_zone_offset_text(locale, "short"),
        "longOffset" => time_zone_offset_text(locale, "long"),
        "shortGeneric" => time_zone_generic_text(locale, "short"),
        "longGeneric" => time_zone_generic_text(locale, "long"),
        _ => String::new(),
    }
}

// ---- the pattern renderer ---------------------------------------------------

fn render_field(
    letter: char,
    count: usize,
    c: &Instant,
    symbols: &Json,
    locale: &str,
    options: &DateTimeOptions,
) -> String {
    match letter {
        'y' => {
            if count == 2 {
                format!("{:02}", c.y.rem_euclid(100))
            } else {
                c.y.to_string()
            }
        }
        'M' | 'L' => month_name(symbols, c.mo, count).unwrap_or_else(|| {
            if count <= 2 {
                format!("{:0width$}", c.mo, width = count)
            } else {
                c.mo.to_string()
            }
        }),
        'd' => {
            if count >= 2 {
                format!("{:02}", c.d)
            } else {
                c.d.to_string()
            }
        }
        'E' | 'e' | 'c' => weekday_name(
            symbols,
            c,
            if count >= 4 { "wide" } else { "abbreviated" },
        ),
        'H' => hour_digits(c.h, count, options.hour_cycle.unwrap_or(HourCycle::H23)),
        'h' => hour_digits(c.h, count, options.hour_cycle.unwrap_or(HourCycle::H12)),
        'K' => format!("{:0width$}", c.h % 12, width = count),
        'k' => format!(
            "{:0width$}",
            if c.h == 0 { 24 } else { c.h },
            width = count
        ),
        'm' => format!("{:0width$}", c.mi, width = count),
        's' => second_text(c, count, locale, options),
        'S' => fractional_second(c, count),
        'a' => day_period_text(symbols, c.h, options.hour_cycle),
        'B' | 'b' => flexible_day_period(symbols, c, locale),
        'G' => {
            let era = symbols.get("eras");
            let table = match count {
                5 => era
                    .and_then(|e| e.get("narrow"))
                    .filter(|v| v.is_object())
                    .or_else(|| era.and_then(|e| e.get("abbreviated"))),
                4 => era.and_then(|e| e.get("wide")),
                _ => era.and_then(|e| e.get("abbreviated")),
            };
            let key = if c.y < 0 { "0" } else { "1" };
            table
                .and_then(|t| t.get(key))
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string()
        }
        'Q' | 'q' => {
            let quarter = ((c.mo - 1) / 3) + 1;
            if count <= 2 {
                quarter.to_string()
            } else {
                json_str_at(symbols, &["quarters", "abbreviated"])
                    .and_then(|t| t.get(&quarter.to_string()))
                    .and_then(Json::as_str)
                    .unwrap_or("")
                    .to_string()
            }
        }
        'z' => time_zone_name_text(locale, if count >= 4 { "long" } else { "short" }),
        'v' => time_zone_generic_text(locale, if count >= 4 { "long" } else { "short" }),
        'O' => time_zone_offset_text(locale, if count >= 4 { "long" } else { "short" }),
        _ => String::new(),
    }
}

fn render_pattern(
    pattern: &str,
    c: &Instant,
    symbols: &Json,
    locale: &str,
    options: &DateTimeOptions,
) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\'' {
            if i + 1 < chars.len() && chars[i + 1] == '\'' {
                out.push('\'');
                i += 2;
            } else {
                let mut j = i + 1;
                while j < chars.len() && chars[j] != '\'' {
                    out.push(chars[j]);
                    j += 1;
                }
                i = j + 1;
            }
        } else if ch.is_ascii_alphabetic() {
            let mut j = i;
            while j < chars.len() && chars[j] == ch {
                j += 1;
            }
            out.push_str(&render_field(ch, j - i, c, symbols, locale, options));
            i = j;
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

// ---- the Intl.DateTimeFormat-shaped component path --------------------------

fn intl_era(value: &str) -> &'static str {
    match value {
        "long" => "GGGG",
        "narrow" => "GGGGG",
        _ => "G",
    }
}

fn intl_skeleton_month(value: &str) -> &'static str {
    match value {
        "long" => "MMMM",
        "short" | "narrow" => "MMM",
        _ => "M",
    }
}

fn intl_month(value: &str) -> &'static str {
    match value {
        "2-digit" => "MM",
        "long" => "MMMM",
        "short" | "narrow" => "MMM",
        _ => "M",
    }
}

fn intl_weekday(value: &str) -> &'static str {
    if value == "long" {
        "EEEE"
    } else {
        "E"
    }
}

/// The locale's default hour cycle from its short time pattern: h/K
/// is 12-hour, H/k is 24-hour.
fn default_twelve_hour(locale: &str) -> bool {
    let pattern = cldr::date_pattern(locale, "time", "short")
        .ok()
        .flatten()
        .or_else(|| cldr::date_pattern(locale, "time", "medium").ok().flatten())
        .unwrap_or_default();
    // Strip the quoted literals (`'[^']*'`).
    let mut scan = String::new();
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\'' {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '\'' {
                j += 1;
            }
            i = j + 1;
        } else {
            scan.push(chars[i]);
            i += 1;
        }
    }
    scan.contains('h') || scan.contains('K')
}

fn twelve_hour(options: &DateTimeOptions, locale: &str) -> bool {
    match options.hour_cycle {
        Some(HourCycle::H11) | Some(HourCycle::H12) => true,
        Some(HourCycle::H23) | Some(HourCycle::H24) => false,
        None => default_twelve_hour(locale),
    }
}

fn intl_skeleton(options: &DateTimeOptions, locale: &str) -> String {
    let mut skeleton = String::new();
    if let Some(era) = &options.era {
        skeleton.push_str(intl_era(era));
    }
    if options.year.is_some() {
        skeleton.push('y');
    }
    if let Some(month) = &options.month {
        skeleton.push_str(intl_skeleton_month(month));
    }
    if let Some(weekday) = &options.weekday {
        skeleton.push_str(intl_weekday(weekday));
    }
    if options.day.is_some() {
        skeleton.push('d');
    }
    if options.day_period.is_some() {
        skeleton.push('B');
    }
    if options.hour.is_some() {
        skeleton.push(if twelve_hour(options, locale) { 'h' } else { 'H' });
    }
    if options.minute.is_some() {
        skeleton.push('m');
    }
    if options.second.is_some() {
        skeleton.push('s');
    }
    skeleton
}

fn normalize_skeleton(skeleton: &str) -> String {
    // gsub(/G{4,5}/, "G").gsub(/M{4}(?![M])/, "MMM").gsub(/E{4,5}/,
    // "E").gsub(/h{3,}/, "hh").gsub(/H{3,}/, "HH").gsub(/m{3,}/,
    // "mm").gsub(/s{3,}/, "ss")
    let chars: Vec<char> = skeleton.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        let mut j = i;
        while j < chars.len() && chars[j] == ch {
            j += 1;
        }
        let run = j - i;
        match ch {
            'G' if run == 4 || run == 5 => out.push('G'),
            'G' if run > 5 => {
                out.push('G');
                for _ in 0..run - 5 {
                    out.push('G');
                }
            }
            'M' if run >= 4 => {
                for _ in 0..run - 4 {
                    out.push('M');
                }
                out.push_str("MMM");
            }
            'E' if run == 4 || run == 5 => out.push('E'),
            'E' if run > 5 => {
                out.push('E');
                for _ in 0..run - 5 {
                    out.push('E');
                }
            }
            'h' if run >= 3 => out.push_str("hh"),
            'H' if run >= 3 => out.push_str("HH"),
            'm' if run >= 3 => out.push_str("mm"),
            's' if run >= 3 => out.push_str("ss"),
            _ => {
                for _ in 0..run {
                    out.push(ch);
                }
            }
        }
        i = j;
    }
    out
}

fn intl_pattern(locale: &str, skeleton: &str) -> Option<String> {
    let mut variants: Vec<String> = vec![skeleton.to_string()];
    let norm = normalize_skeleton(skeleton);
    if norm != skeleton {
        variants.push(norm.clone());
    }
    if norm.contains('B') {
        let without = norm.replace('B', "");
        if !without.is_empty() && !variants.contains(&without) {
            variants.push(without);
        }
    }
    let mut locales: Vec<&str> = vec![locale];
    if locale != "en-US" {
        locales.push("en-US");
    }
    for loc in locales {
        for variant in &variants {
            if variant.is_empty() {
                continue;
            }
            if let Ok(Some(pattern)) = cldr::date_skeleton(loc, variant) {
                return Some(pattern);
            }
        }
    }
    None
}

fn adjust_field(letter: char, count: usize, options: &DateTimeOptions) -> String {
    let repeat = |n: usize| letter.to_string().repeat(n);
    match letter {
        'y' | 'Y' => {
            if options.year.is_none() {
                return count.to_string();
            }
            if options.year.as_deref() == Some("2-digit") {
                "yy".to_string()
            } else {
                "y".to_string()
            }
        }
        'M' | 'L' => {
            let Some(month) = options.month.as_deref() else {
                return repeat(count);
            };
            if count < 3 && matches!(month, "long" | "short" | "narrow") {
                return repeat(count);
            }
            intl_month(month).to_string()
        }
        'd' => {
            let Some(day) = options.day.as_deref() else {
                return repeat(count);
            };
            if day == "2-digit" {
                "dd".to_string()
            } else {
                "d".to_string()
            }
        }
        'E' | 'e' | 'c' => {
            let Some(weekday) = options.weekday.as_deref() else {
                return repeat(count);
            };
            if weekday == "long" {
                "EEEE".to_string()
            } else {
                "E".to_string()
            }
        }
        'G' => {
            let Some(era) = options.era.as_deref() else {
                return repeat(count);
            };
            intl_era(era).to_string()
        }
        'h' | 'H' | 'K' | 'k' => {
            let Some(hour) = options.hour.as_deref() else {
                return repeat(count);
            };
            if hour == "2-digit" {
                repeat(2)
            } else {
                repeat(count)
            }
        }
        'm' => {
            let Some(minute) = options.minute.as_deref() else {
                return repeat(count);
            };
            if minute == "2-digit" {
                "mm".to_string()
            } else {
                repeat(count)
            }
        }
        's' => {
            let Some(second) = options.second.as_deref() else {
                return repeat(count);
            };
            if second == "2-digit" {
                "ss".to_string()
            } else {
                repeat(count)
            }
        }
        _ => repeat(count),
    }
}

fn adjust_intl_pattern(pattern: &str, options: &DateTimeOptions) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\'' {
            if i + 1 < chars.len() && chars[i + 1] == '\'' {
                out.push_str("''");
                i += 2;
            } else {
                let mut j = i + 1;
                while j < chars.len() && chars[j] != '\'' {
                    j += 1;
                }
                let end = j.min(chars.len() - 1);
                for c in &chars[i..=end] {
                    out.push(*c);
                }
                i = end + 1;
            }
        } else if ch.is_ascii_alphabetic() {
            let mut j = i;
            while j < chars.len() && chars[j] == ch {
                j += 1;
            }
            out.push_str(&adjust_field(ch, j - i, options));
            i = j;
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

fn has_time_component(options: &DateTimeOptions) -> bool {
    options.hour.is_some() || options.minute.is_some() || options.second.is_some()
}

fn split_options(options: &DateTimeOptions) -> Option<(DateTimeOptions, DateTimeOptions)> {
    let has_date = options.weekday.is_some()
        || options.era.is_some()
        || options.year.is_some()
        || options.month.is_some()
        || options.day.is_some();
    let has_time = has_time_component(options) || options.day_period.is_some();
    if !has_date || !has_time {
        return None;
    }
    let mut date_options = options.clone();
    date_options.hour = None;
    date_options.minute = None;
    date_options.second = None;
    date_options.day_period = None;
    date_options.hour_cycle = None;
    date_options.time_zone_name = None;
    date_options.fractional_second_digits = None;
    let mut time_options = options.clone();
    time_options.weekday = None;
    time_options.era = None;
    time_options.year = None;
    time_options.month = None;
    time_options.day = None;
    time_options.time_zone_name = None;
    Some((date_options, time_options))
}

fn intl_split_datetime(
    c: &Instant,
    options: &DateTimeOptions,
    locale: &str,
    symbols: &Json,
) -> Result<Option<String>, FluentError> {
    let Some((date_options, time_options)) = split_options(options) else {
        return Ok(None);
    };
    let Some(date_pattern) = intl_pattern(locale, &intl_skeleton(&date_options, locale)) else {
        return Ok(None);
    };
    if time_options.fractional_second_digits.is_some() && time_options.second.is_none() {
        return Ok(None);
    }
    let Some(time_pattern) = intl_pattern(locale, &intl_skeleton(&time_options, locale)) else {
        return Ok(None);
    };
    let date_text = render_pattern(
        &adjust_intl_pattern(&date_pattern, &date_options),
        c,
        symbols,
        locale,
        &date_options,
    );
    let time_text = render_pattern(
        &adjust_intl_pattern(&time_pattern, &time_options),
        c,
        symbols,
        locale,
        &time_options,
    );
    let glue = style_pattern(locale, "datetime", "medium")?;
    Ok(Some(
        glue.replace("{1}", &date_text).replace("{0}", &time_text),
    ))
}

fn format_intl(
    c: &Instant,
    options: &DateTimeOptions,
    locale: &str,
) -> Result<String, FluentError> {
    let symbols = symbols_locale(locale);
    if options.date_style.is_some() || options.time_style.is_some() {
        let date = match &options.date_style {
            Some(style) => {
                let pattern = style_pattern(locale, "date", style)?;
                Some(render_pattern(&pattern, c, &symbols, locale, options))
            }
            None => None,
        };
        let time = match &options.time_style {
            Some(style) => {
                let pattern = style_pattern(locale, "time", style)?;
                Some(render_pattern(&pattern, c, &symbols, locale, options))
            }
            None => None,
        };
        return match (date, time) {
            (date, None) => Ok(date.unwrap_or_default()),
            (None, Some(time)) => Ok(time),
            (Some(date), Some(time)) => {
                let glue_style = options
                    .date_style
                    .clone()
                    .unwrap_or_else(|| "short".to_string());
                let glue = style_pattern(locale, "datetime", &glue_style)?;
                Ok(glue.replace("{1}", &date).replace("{0}", &time))
            }
        };
    }
    let skeleton = intl_skeleton(options, locale);
    let mut text = if let Some(pattern) = intl_pattern(locale, &skeleton) {
        render_pattern(
            &adjust_intl_pattern(&pattern, options),
            c,
            &symbols,
            locale,
            options,
        )
    } else if let Some(split) = intl_split_datetime(c, options, locale, &symbols)? {
        split
    } else {
        return Err(function_error(format!(
            "DATETIME cannot express the requested options in locale {} (no {} skeleton)",
            ruby_inspect(locale),
            ruby_inspect(&skeleton)
        )));
    };
    if let Some(zone) = &options.time_zone_name {
        text = format!("{text} {}", zone_text(locale, zone));
    }
    Ok(text)
}

/// The registered Fluent `DATETIME` builtin (rhoella/rhoella#441):
/// ISO-8601 date or date-time input rendered through the sealed CLDR
/// date patterns, availableFormats skeletons and calendar symbols;
/// `dateStyle`/`timeStyle`, component options, hour cycles, fractional
/// seconds, day periods and the UTC zone names. A malformed input or
/// option is a FunctionError (the `DATETIME()` fallback); an unknown
/// locale is a loud CldrError.
pub(crate) fn datetime_function(
    positional: &[String],
    named: &HashMap<String, String>,
) -> Result<String, FluentError> {
    let value = positional.first().map(String::as_str).unwrap_or("");
    let Some(components) = parse_iso_instant(value) else {
        return Err(function_error(format!(
            "DATETIME expects an ISO-8601 date or date-time, got {}",
            ruby_inspect(value)
        )));
    };
    let options = datetime_options(named)?;
    let locale = named
        .get("locale")
        .cloned()
        .unwrap_or_else(|| "en-US".to_string());
    if cldr::calendar_symbols(&locale)?.is_none() {
        let carries = cldr::locales()?.join(", ");
        return Err(cldr_error(format!(
            "no baked calendar symbols for locale {} (package carries: {carries})",
            ruby_inspect(&locale)
        )));
    }
    format_intl(&components, &options, &locale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_decimal_fast_matches_the_general_pipeline() {
        // The optionless default-decimal fast path must print exactly
        // what the general pipeline prints with the same effective
        // options (an explicit style: "decimal" keeps the default
        // semantics but takes the general path).
        let mut general: HashMap<String, String> = HashMap::new();
        general.insert("style".to_string(), "decimal".to_string());
        let empty: HashMap<String, String> = HashMap::new();
        let eligible = [
            "1234567.89",
            "1234",
            "999",
            "1000",
            "0",
            "000",
            "0.000",
            "000.50",
            "12.340",
            "1.234",
            "12345.678",
            "7",
            "123456789012345.12",
            "999999.999",
            "1000000",
            " 42.5 ",
        ];
        let fallback = [
            "12.3456",
            "0.0001",
            "-5",
            "-1234.5",
            "+5",
            "1e3",
            "",
            ".5",
            "5.",
            "1.2.3",
            "abc",
            "12345678901234567890123456789012345678901234",
        ];
        for input in eligible {
            assert!(
                default_decimal_fast(input).is_some(),
                "fast path: {input:?}"
            );
        }
        for input in eligible.iter().chain(fallback.iter()) {
            let positional = vec![input.to_string()];
            let fast = number_function(&positional, &empty);
            let slow = number_function(&positional, &general);
            match (fast, slow) {
                (Ok(a), Ok(b)) => assert_eq!(a, b, "fast/slow disagree for {input:?}"),
                (Err(a), Err(b)) => {
                    assert_eq!(
                        format!("{a:?}"),
                        format!("{b:?}"),
                        "error differs for {input:?}"
                    )
                }
                (a, b) => panic!("fast/slow outcome differs for {input:?}: {a:?} vs {b:?}"),
            }
        }
        // Spot pins of the default en-US shapes.
        let out = |s: &str| number_function(&[s.to_string()], &empty).expect("formats");
        assert_eq!(out("1234567.89"), "1,234,567.89");
        assert_eq!(out("1234"), "1,234");
        assert_eq!(out("000.50"), "0.5");
        assert_eq!(out("0.000"), "0");
        assert_eq!(out("12.3456"), "12.346");
    }

    #[test]
    fn significant_rounding_keeps_the_reference_shapes() {
        let one_and_half = parse_number("1.5").expect("parse");
        assert_eq!(
            round_significant_fluent(&one_and_half, 21, 3),
            ("1".to_string(), "50".to_string())
        );
        assert_eq!(
            round_significant_fluent(&Dec::zero(), 21, 3),
            ("0".to_string(), "00".to_string())
        );
        let nine_nine_nine = parse_number("999").expect("parse");
        assert_eq!(
            round_significant_fluent(&nine_nine_nine, 2, 1),
            ("1000".to_string(), String::new())
        );
        let small = parse_number("0.0012345").expect("parse");
        assert_eq!(
            round_significant_fluent(&small, 2, 1),
            ("0".to_string(), "0012".to_string())
        );
    }

    #[test]
    fn iso_instants_convert_offsets_to_utc() {
        let plain = parse_iso_instant("2026-12-30").expect("date");
        assert_eq!(
            plain,
            Instant {
                y: 2026,
                mo: 12,
                d: 30,
                h: 0,
                mi: 0,
                s: 0,
                ms: 0
            }
        );
        let negative = parse_iso_instant("2026-12-30T23:30:00-05:00").expect("offset");
        assert_eq!((negative.y, negative.mo, negative.d, negative.h, negative.mi), (2026, 12, 31, 4, 30));
        let positive = parse_iso_instant("2026-12-30T00:30:00+09:00").expect("offset");
        assert_eq!((positive.y, positive.mo, positive.d, positive.h, positive.mi), (2026, 12, 29, 15, 30));
        let fraction = parse_iso_instant("2026-12-30T15:04:05.9Z").expect("fraction");
        assert_eq!(fraction.ms, 900);
        assert!(parse_iso_instant("2026-02-30").is_none());
        assert!(parse_iso_instant("2026-12-30 15:04").is_none());
        assert!(parse_iso_instant("").is_none());
    }

    #[test]
    fn compact_patterns_unquote_and_split() {
        let parsed = parse_compact_pattern("0 Mio'.'");
        assert_eq!(parsed.prefix, "");
        assert_eq!(parsed.zeros, 1);
        assert_eq!(parsed.suffix, " Mio.");
        let literal = parse_compact_pattern("mille");
        assert_eq!(literal.zeros, 0);
        assert_eq!(literal.prefix, "mille");
    }
}
