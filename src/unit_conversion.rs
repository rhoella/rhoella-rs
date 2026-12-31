//! CLDR unit conversion — rhoella/rhoella#445.
//!
//! Ported from the Ruby reference (`reference/ruby/rhoella/unit_conversion.rb`):
//! converts quantities between CLDR unit identifiers from the sealed
//! conversion tables (`unit-conversion.json`: the SI/IEC prefixes, the
//! unit quantities and base units, the 157 convertUnit factors and
//! offsets with their raw expressions, the unit-id components and the
//! deprecated unit aliases) and applies the locale's unit preferences
//! (`unit-preferences.json`) to pick the preferred unit for a quantity
//! and usage (TR35 Part 6, Unit Conversion and Unit Preferences).
//!
//! The conversion to the base unit is `value × factor + offset`, back
//! `(base − offset) / factor` (a missing factor is 1, a missing offset
//! 0). Compound unit ids are decomposed per the TR35 unit grammar into
//! their single units (with prefixes, power tokens `square-` / `cubic-`
//! / `powN-`, unit constants like `100`, and the `per` denominator) and
//! reduced to a dimension vector of the base units; two units are
//! convertible when their dimension vectors are equal. The deprecated
//! unit ids resolve through the unit alias table first. The one special
//! conversion, beaufort, uses the Beaufort wind scale
//! `v = 0.836 × B^(3/2)` m/s (double precision, rounded to 12
//! significant digits).
//!
//! Arithmetic is exact rational (the decimal factor/offset strings are
//! read as exact decimals; the product/quotient is reduced) over a small
//! in-crate big-uint (no dependency). The result is a plain decimal
//! string: the exact decimal when it terminates, otherwise rounded
//! half-up to 15 significant digits (12 for the floating-point beaufort
//! conversion), with no exponent and trailing zeros stripped.
//!
//! A mixed unit id (`foot-and-inch`, `minute-and-second`,
//! `pound-and-ounce`) is a chain of units of the same dimension,
//! largest first; `convert_to_parts` decomposes the value: every part
//! but the last is the truncated (toward zero) integer count, the last
//! carries the remaining exact value; the sign is applied to each part.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value};

use crate::cldr::UNIT_PREFERENCE_CATEGORIES;
use crate::FluentError;

pub(crate) fn unknown_unit(message: impl Into<String>) -> FluentError {
    FluentError::UnknownUnit(message.into())
}

pub(crate) fn incompatible_units(message: impl Into<String>) -> FluentError {
    FluentError::IncompatibleUnits(message.into())
}

pub(crate) fn conversion_error(message: impl Into<String>) -> FluentError {
    FluentError::UnitConversion(message.into())
}

pub(crate) fn argument_error(message: impl Into<String>) -> FluentError {
    FluentError::Argument(message.into())
}

/// Ruby's String#inspect for the ASCII-safe messages ("..." with the
/// common escapes) — the error messages mirror the reference.
fn inspect(text: &str) -> String {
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

// --- big unsigned integer on decimal digits --------------------------------

/// A nonnegative integer as decimal digits, most significant first
/// (empty = zero). Exact arithmetic for the rational conversion math.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BigUint {
    digits: Vec<u8>,
}

impl BigUint {
    fn zero() -> BigUint {
        BigUint { digits: Vec::new() }
    }

    fn one() -> BigUint {
        BigUint { digits: vec![1] }
    }

    fn from_u64(mut value: u64) -> BigUint {
        let mut digits = Vec::new();
        while value > 0 {
            digits.push((value % 10) as u8);
            value /= 10;
        }
        digits.reverse();
        BigUint { digits }
    }

    fn from_decimal(text: &str) -> Option<BigUint> {
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let digits: Vec<u8> = text.bytes().map(|b| b - b'0').collect();
        let lead = digits.iter().take_while(|&&d| d == 0).count();
        Some(BigUint {
            digits: digits[lead..].to_vec(),
        })
    }

    fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }

    fn to_decimal(&self) -> String {
        if self.digits.is_empty() {
            return "0".to_string();
        }
        self.digits.iter().map(|&d| (b'0' + d) as char).collect()
    }

    fn digit_len(&self) -> usize {
        self.digits.len()
    }

    fn cmp_mag(&self, other: &BigUint) -> Ordering {
        self.digits
            .len()
            .cmp(&other.digits.len())
            .then_with(|| self.digits.cmp(&other.digits))
    }

    fn add(&self, other: &BigUint) -> BigUint {
        let mut out = Vec::with_capacity(self.digits.len().max(other.digits.len()) + 1);
        let mut carry = 0u8;
        let (mut i, mut j) = (self.digits.len(), other.digits.len());
        while i > 0 || j > 0 || carry > 0 {
            let a = if i > 0 {
                i -= 1;
                self.digits[i]
            } else {
                0
            };
            let b = if j > 0 {
                j -= 1;
                other.digits[j]
            } else {
                0
            };
            let sum = a + b + carry;
            out.push(sum % 10);
            carry = sum / 10;
        }
        out.reverse();
        let lead = out.iter().take_while(|&&d| d == 0).count();
        BigUint {
            digits: out[lead..].to_vec(),
        }
    }

    /// self − other (other ≤ self).
    fn sub(&self, other: &BigUint) -> BigUint {
        debug_assert!(self.cmp_mag(other) != Ordering::Less);
        let mut out = Vec::with_capacity(self.digits.len());
        let mut borrow = 0i16;
        let (mut i, mut j) = (self.digits.len(), other.digits.len());
        while i > 0 {
            i -= 1;
            let a = self.digits[i] as i16;
            let b = if j > 0 {
                j -= 1;
                other.digits[j] as i16
            } else {
                0
            };
            let mut diff = a - b - borrow;
            if diff < 0 {
                diff += 10;
                borrow = 1;
            } else {
                borrow = 0;
            }
            out.push(diff as u8);
        }
        out.reverse();
        let lead = out.iter().take_while(|&&d| d == 0).count();
        BigUint {
            digits: out[lead..].to_vec(),
        }
    }

    fn mul(&self, other: &BigUint) -> BigUint {
        if self.is_zero() || other.is_zero() {
            return BigUint::zero();
        }
        let a: Vec<u32> = self.digits.iter().rev().map(|&d| d as u32).collect();
        let b: Vec<u32> = other.digits.iter().rev().map(|&d| d as u32).collect();
        let mut out = vec![0u32; a.len() + b.len() + 1];
        for (i, &x) in a.iter().enumerate() {
            let mut carry = 0u32;
            for (j, &y) in b.iter().enumerate() {
                let pos = i + j;
                let value = out[pos] + x * y + carry;
                out[pos] = value % 10;
                carry = value / 10;
            }
            let mut k = i + b.len();
            while carry > 0 {
                let value = out[k] + carry;
                out[k] = value % 10;
                carry = value / 10;
                k += 1;
            }
        }
        let mut digits: Vec<u8> = out.into_iter().rev().map(|d| d as u8).collect();
        let lead = digits.iter().take_while(|&&d| d == 0).count();
        digits.drain(..lead);
        BigUint { digits }
    }

    fn mul_small(&self, factor: u8) -> BigUint {
        if factor == 0 || self.is_zero() {
            return BigUint::zero();
        }
        let mut out = Vec::with_capacity(self.digits.len() + 1);
        let mut carry = 0u16;
        for &d in self.digits.iter().rev() {
            let value = d as u16 * factor as u16 + carry;
            out.push((value % 10) as u8);
            carry = value / 10;
        }
        while carry > 0 {
            out.push((carry % 10) as u8);
            carry /= 10;
        }
        out.reverse();
        BigUint { digits: out }
    }

    fn mul_pow10(&self, zeros: usize) -> BigUint {
        if self.is_zero() {
            return BigUint::zero();
        }
        let mut digits = self.digits.clone();
        digits.extend(std::iter::repeat_n(0u8, zeros));
        BigUint { digits }
    }

    fn pow10(exp: usize) -> BigUint {
        let mut digits = vec![0u8; exp + 1];
        digits[0] = 1;
        BigUint { digits }
    }

    fn pow_u32(&self, mut exp: u32) -> BigUint {
        let mut result = BigUint::one();
        let mut base = self.clone();
        while exp > 0 {
            if exp & 1 == 1 {
                result = result.mul(&base);
            }
            exp >>= 1;
            if exp > 0 {
                base = base.mul(&base);
            }
        }
        result
    }

    /// Long division: (quotient, remainder).
    fn divmod(&self, divisor: &BigUint) -> (BigUint, BigUint) {
        assert!(!divisor.is_zero(), "division by zero");
        if self.cmp_mag(divisor) == Ordering::Less {
            return (BigUint::zero(), self.clone());
        }
        let mut quot: Vec<u8> = Vec::with_capacity(self.digits.len());
        let mut rem = BigUint::zero();
        for &d in &self.digits {
            if !rem.digits.is_empty() || d != 0 {
                rem.digits.push(d);
            }
            let mut lo = 0u8;
            let mut hi = 9u8;
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                if divisor.mul_small(mid).cmp_mag(&rem) != Ordering::Greater {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            if lo > 0 {
                rem = rem.sub(&divisor.mul_small(lo));
            }
            quot.push(lo);
        }
        let lead = quot.iter().take_while(|&&d| d == 0).count();
        quot.drain(..lead);
        (BigUint { digits: quot }, rem)
    }
}

fn gcd(mut a: BigUint, mut b: BigUint) -> BigUint {
    while !b.is_zero() {
        let (_, rem) = a.divmod(&b);
        a = b;
        b = rem;
    }
    a
}

// --- exact rational ---------------------------------------------------------

/// An exact rational, always reduced, with a nonnegative denominator.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rat {
    neg: bool,
    num: BigUint,
    den: BigUint,
}

impl Rat {
    fn zero() -> Rat {
        Rat {
            neg: false,
            num: BigUint::zero(),
            den: BigUint::one(),
        }
    }

    fn one() -> Rat {
        Rat {
            neg: false,
            num: BigUint::one(),
            den: BigUint::one(),
        }
    }

    fn from_i64(value: i64) -> Rat {
        if value == 0 {
            return Rat::zero();
        }
        Rat::normalize(
            value < 0,
            BigUint::from_u64(value.unsigned_abs()),
            BigUint::one(),
        )
    }

    fn normalize(neg: bool, num: BigUint, den: BigUint) -> Rat {
        if num.is_zero() {
            return Rat::zero();
        }
        let g = gcd(num.clone(), den.clone());
        let num = if g == BigUint::one() {
            num
        } else {
            num.divmod(&g).0
        };
        let den = if g == BigUint::one() {
            den
        } else {
            den.divmod(&g).0
        };
        Rat { neg, num, den }
    }

    /// Parses a decimal (or a fraction "n/d"): an optional sign, digits
    /// with an optional fraction and exponent, or "n/d".
    fn parse(text: &str) -> Option<Rat> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        if let Some((n, d)) = text.split_once('/') {
            let neg = n.starts_with('-');
            let n_digits = n.trim_start_matches(['+', '-']);
            let den = BigUint::from_decimal(d)?;
            if den.is_zero() {
                return None;
            }
            let num = BigUint::from_decimal(n_digits)?;
            return Some(Rat::normalize(neg, num, den));
        }
        let (neg, rest) = if let Some(r) = text.strip_prefix('-') {
            (true, r)
        } else if let Some(r) = text.strip_prefix('+') {
            (false, r)
        } else {
            (false, text)
        };
        let (mantissa, exponent) = match rest.find(['e', 'E']) {
            Some(pos) => {
                let exp_text = &rest[pos + 1..];
                let exp = exp_text.parse::<i64>().ok()?;
                (&rest[..pos], exp)
            }
            None => (rest, 0i64),
        };
        let (int_part, frac_part) = match mantissa.split_once('.') {
            Some((i, f)) => (i, f),
            None => (mantissa, ""),
        };
        if frac_part.contains('.') {
            return None;
        }
        if (int_part.is_empty() && frac_part.is_empty())
            || !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let mut digits = String::with_capacity(int_part.len() + frac_part.len());
        digits.push_str(int_part);
        digits.push_str(frac_part);
        let num = BigUint::from_decimal(&digits)?;
        let scale = exponent - frac_part.len() as i64;
        let rat = if scale >= 0 {
            Rat::normalize(neg, num.mul_pow10(scale as usize), BigUint::one())
        } else {
            Rat::normalize(neg, num, BigUint::pow10((-scale) as usize))
        };
        Some(rat)
    }

    fn is_zero(&self) -> bool {
        self.num.is_zero()
    }

    fn is_negative(&self) -> bool {
        self.neg && !self.num.is_zero()
    }

    fn negated(&self) -> Rat {
        Rat {
            neg: !self.neg && !self.num.is_zero(),
            num: self.num.clone(),
            den: self.den.clone(),
        }
    }

    fn abs(&self) -> Rat {
        Rat {
            neg: false,
            num: self.num.clone(),
            den: self.den.clone(),
        }
    }

    fn mul(&self, other: &Rat) -> Rat {
        Rat::normalize(
            self.neg != other.neg,
            self.num.mul(&other.num),
            self.den.mul(&other.den),
        )
    }

    fn div(&self, other: &Rat) -> Rat {
        debug_assert!(!other.is_zero(), "division by zero");
        Rat::normalize(
            self.neg != other.neg,
            self.num.mul(&other.den),
            self.den.mul(&other.num),
        )
    }

    fn add(&self, other: &Rat) -> Rat {
        let a = self.num.mul(&other.den);
        let b = other.num.mul(&self.den);
        let den = self.den.mul(&other.den);
        if self.neg == other.neg {
            Rat::normalize(self.neg, a.add(&b), den)
        } else if a.cmp_mag(&b) != Ordering::Less {
            Rat::normalize(self.neg, a.sub(&b), den)
        } else {
            Rat::normalize(other.neg, b.sub(&a), den)
        }
    }

    fn sub(&self, other: &Rat) -> Rat {
        self.add(&other.negated())
    }

    fn cmp(&self, other: &Rat) -> Ordering {
        let (a, b) = (self.is_negative(), other.is_negative());
        if a != b {
            return if a { Ordering::Less } else { Ordering::Greater };
        }
        let left = self.num.mul(&other.den);
        let right = other.num.mul(&self.den);
        let ord = left.cmp_mag(&right);
        if a {
            ord.reverse()
        } else {
            ord
        }
    }

    /// Truncation toward zero.
    fn truncate(&self) -> Rat {
        if self.is_zero() {
            return Rat::zero();
        }
        let (q, _) = self.num.divmod(&self.den);
        if q.is_zero() {
            Rat::zero()
        } else {
            Rat {
                neg: self.neg,
                num: q,
                den: BigUint::one(),
            }
        }
    }

    /// self^exp for a small signed exponent.
    fn pow_int(&self, exp: i32) -> Rat {
        if exp == 0 {
            return Rat::one();
        }
        let e = exp.unsigned_abs();
        let num = self.num.pow_u32(e);
        let den = self.den.pow_u32(e);
        let neg = self.neg && e % 2 == 1;
        if exp > 0 {
            Rat::normalize(neg, num, den)
        } else {
            Rat::normalize(neg, den, num)
        }
    }

    fn from_json_number(value: &Value) -> Option<Rat> {
        match value {
            Value::String(s) => Rat::parse(s),
            Value::Number(n) => Rat::parse(&n.to_string()),
            _ => None,
        }
    }

    fn to_f64(&self) -> f64 {
        format_decimal(self, 25).parse::<f64>().unwrap_or(0.0)
    }
}

fn cmp_pow10(num: &BigUint, den: &BigUint, exp: i64) -> Ordering {
    if exp >= 0 {
        num.cmp_mag(&den.mul_pow10(exp as usize))
    } else {
        num.mul_pow10((-exp) as usize).cmp_mag(den)
    }
}

/// Formats a rational as a plain decimal string: exact when it
/// terminates, else rounded half-up to `sig` significant digits.
fn format_decimal(r: &Rat, sig: i64) -> String {
    if r.num.is_zero() {
        return "0".to_string();
    }
    let sign = if r.neg { "-" } else { "" };
    let mut e = r.num.digit_len() as i64 - r.den.digit_len() as i64;
    while cmp_pow10(&r.num, &r.den, e) == Ordering::Less {
        e -= 1;
    }
    while cmp_pow10(&r.num, &r.den, e + 1) != Ordering::Less {
        e += 1;
    }
    let scale = sig - 1 - e;
    let (scaled_num, scaled_den) = if scale >= 0 {
        (r.num.mul_pow10(scale as usize), r.den.clone())
    } else {
        (r.num.clone(), r.den.mul_pow10((-scale) as usize))
    };
    let (q, rem) = scaled_num.divmod(&scaled_den);
    let twice = rem.mul_small(2);
    let n = if twice.cmp_mag(&scaled_den) != Ordering::Less {
        q.add(&BigUint::one())
    } else {
        q
    };
    format!("{sign}{}", render_plain(&n, scale))
}

fn render_plain(n: &BigUint, scale: i64) -> String {
    let digits = n.to_decimal();
    if scale <= 0 {
        return digits + &"0".repeat((-scale) as usize);
    }
    let scale = scale as usize;
    let mut out = if digits.len() <= scale {
        format!("0.{}{}", "0".repeat(scale - digits.len()), digits)
    } else {
        format!(
            "{}.{}",
            &digits[..digits.len() - scale],
            &digits[digits.len() - scale..]
        )
    };
    while out.ends_with('0') {
        out.pop();
    }
    if out.ends_with('.') {
        out.pop();
    }
    out
}

/// A conversion result: an exact rational, or the beaufort float path
/// (rounded to 12 significant digits through its shortest decimal).
enum Number {
    Rat(Rat),
    Float(f64),
}

fn format_number(x: &Number) -> String {
    match x {
        Number::Rat(r) => format_decimal(r, 15),
        Number::Float(f) => {
            // Ruby's Float#to_s: the shortest round-trip decimal; Rust's
            // Display prints the same digits (a plain decimal, which the
            // parser reads exactly).
            format_decimal(&Rat::parse(&f.to_string()).unwrap_or_else(Rat::zero), 12)
        }
    }
}

// --- the conversion tables ---------------------------------------------------

struct Tables<'a> {
    units: &'a Map<String, Value>,
    constants: Option<&'a Map<String, Value>>,
    quantities: Option<&'a Map<String, Value>>,
    base_units: Option<&'a Map<String, Value>>,
    unit_aliases: Option<&'a Map<String, Value>>,
    usage_aliases: Option<&'a Map<String, Value>>,
    prefixes: Vec<(&'a str, &'a Value)>,
    exprs: HashMap<String, Option<Rat>>,
}

impl<'a> Tables<'a> {
    fn new(artifact: &'a Value) -> Result<Tables<'a>, FluentError> {
        let units = artifact
            .get("units")
            .and_then(Value::as_object)
            .ok_or_else(|| crate::cldr::cldr_error("unit-conversion.json carries no units"))?;
        let mut prefixes: Vec<(&'a str, &'a Value)> = artifact
            .get("prefixes")
            .and_then(Value::as_object)
            .map(|map| map.iter().map(|(k, v)| (k.as_str(), v)).collect())
            .unwrap_or_default();
        prefixes.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        Ok(Tables {
            units,
            constants: artifact.get("constants").and_then(Value::as_object),
            quantities: artifact.get("quantities").and_then(Value::as_object),
            base_units: artifact.get("base_units").and_then(Value::as_object),
            unit_aliases: artifact.get("unit_aliases").and_then(Value::as_object),
            usage_aliases: artifact.get("usage_aliases").and_then(Value::as_object),
            prefixes,
            exprs: HashMap::new(),
        })
    }

    fn usage_string(&self, usage: &str) -> String {
        resolve_alias(usage, self.usage_aliases)
    }

    fn unit_factor(&mut self, entry: &Value) -> Rat {
        if let Some(expr) = entry.get("factor_expression").and_then(Value::as_str) {
            if let Some(value) = self.expr_value(expr) {
                return value;
            }
        }
        match entry.get("factor").and_then(Value::as_str) {
            Some(text) => Rat::parse(text).unwrap_or_else(Rat::one),
            None => Rat::one(),
        }
    }

    fn unit_offset(&mut self, entry: &Value) -> Rat {
        if entry.get("offset").map(|v| !v.is_null()).unwrap_or(false) {
            if let Some(expr) = entry.get("offset_expression").and_then(Value::as_str) {
                if let Some(value) = self.expr_value(expr) {
                    return value;
                }
            }
            if let Some(text) = entry.get("offset").and_then(Value::as_str) {
                if let Some(value) = Rat::parse(text) {
                    return value;
                }
            }
        }
        Rat::zero()
    }

    /// Evaluate a CLDR unit-expression as an exact Rational over the
    /// constants table (numbers may carry an E exponent). None when the
    /// grammar is not understood.
    fn expr_value(&mut self, expr: &str) -> Option<Rat> {
        if let Some(cached) = self.exprs.get(expr) {
            return cached.clone();
        }
        let value = self.eval_expr(expr);
        self.exprs.insert(expr.to_string(), value.clone());
        value
    }

    fn eval_expr(&mut self, expr: &str) -> Option<Rat> {
        let tokens = tokenize(expr);
        if tokens.is_empty() {
            return None;
        }
        let mut num = Rat::one();
        let mut den = Rat::one();
        let mut in_den = false;
        let mut expect_factor = true;
        for token in &tokens {
            if token == "*" {
                if expect_factor {
                    return None;
                }
                expect_factor = true;
            } else if token == "/" {
                if expect_factor {
                    return None;
                }
                in_den = true;
                expect_factor = true;
            } else {
                if !expect_factor {
                    return None;
                }
                let value = if is_number_token(token) {
                    Rat::parse(token)?
                } else {
                    self.const_value(token)?
                };
                if in_den {
                    den = den.mul(&value);
                } else {
                    num = num.mul(&value);
                }
                expect_factor = false;
            }
        }
        if expect_factor {
            return None;
        }
        Some(num.div(&den))
    }

    fn const_value(&mut self, name: &str) -> Option<Rat> {
        let entry = self.constants?.get(name)?;
        if let Some(expr) = entry.get("expression").and_then(Value::as_str) {
            if !expr.contains(name) {
                let value = if let Some(cached) = self.exprs.get(expr) {
                    cached.clone()
                } else {
                    let value = self.eval_expr(expr);
                    self.exprs.insert(expr.to_string(), value.clone());
                    value
                };
                if value.is_some() {
                    return value;
                }
            }
        }
        entry
            .get("value")
            .and_then(Value::as_str)
            .and_then(Rat::parse)
    }
}

/// The alias-table closure: deprecated ids map to their replacement.
fn resolve_alias(id: &str, table: Option<&Map<String, Value>>) -> String {
    let mut current = id.to_string();
    for _ in 0..10 {
        let Some(entry) = table.and_then(|t| t.get(&current)) else {
            break;
        };
        let Some(replacement) = entry.get("replacement").and_then(Value::as_str) else {
            break;
        };
        if replacement == current {
            break;
        }
        current = replacement.to_string();
    }
    current
}

fn is_number_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_digit() {
        return false;
    }
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        let dot = i;
        i += 1;
        if i >= bytes.len() || !bytes[i].is_ascii_digit() {
            return false;
        }
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let _ = dot;
    }
    if i < bytes.len() && (bytes[i] == b'E' || bytes[i] == b'e') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        if i >= bytes.len() || !bytes[i].is_ascii_digit() {
            return false;
        }
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    i == bytes.len()
}

/// The CLDR expression tokenizer: `[*/]`, a number
/// (`[0-9]+(\.[0-9]+)?([Ee][+-]?[0-9]+)?`), an identifier, or any
/// other run up to whitespace or an operator.
fn tokenize(expr: &str) -> Vec<String> {
    let chars: Vec<char> = expr.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '*' || c == '/' {
            tokens.push(c.to_string());
            i += 1;
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < chars.len() && (chars[i] == 'E' || chars[i] == 'e') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                }
            }
            tokens.push(chars[start..i].iter().collect());
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            tokens.push(chars[start..i].iter().collect());
            continue;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '*' && chars[i] != '/' {
            i += 1;
        }
        tokens.push(chars[start..i].iter().collect());
    }
    tokens
}

/// The parsed form of a unit id: its dimension vector (base atom →
/// integer exponent, sorted), factor and offset, the special conversion,
/// or the parsed chain parts for a mixed unit id.
#[derive(Clone, Debug)]
struct Parsed {
    id: String,
    dims: BTreeMap<String, i32>,
    factor: Option<Rat>,
    offset: Option<Rat>,
    special: Option<String>,
    parts: Option<Vec<Parsed>>,
}

/// The dims key: a BTreeMap iterates sorted by atom name, matching the
/// reference's `dims.sort_by { |atom, _| atom }` key.
type DimsKey = Vec<(String, i32)>;

fn dims_key(dims: &BTreeMap<String, i32>) -> DimsKey {
    dims.iter().map(|(k, v)| (k.clone(), *v)).collect()
}

fn is_pow_token(t: &str) -> Option<i32> {
    let rest = t.strip_prefix("pow")?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<i32>().ok()
}

fn constant_token(t: &str) -> bool {
    let bytes = t.as_bytes();
    if bytes.is_empty() || bytes[0] == b'0' || !bytes[0].is_ascii_digit() {
        return false;
    }
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == bytes.len() {
        return true;
    }
    if bytes[i] != b'e' {
        return false;
    }
    i += 1;
    if i >= bytes.len() || bytes[i] == b'0' || !bytes[i].is_ascii_digit() {
        return false;
    }
    bytes[i..].iter().all(|b| b.is_ascii_digit())
}

fn constant_value(t: &str) -> Option<Rat> {
    let (mantissa, exp) = match t.split_once('e') {
        Some((m, e)) => (m, e.parse::<i64>().ok()?),
        None => (t, 0),
    };
    let n = mantissa.parse::<i64>().ok()?;
    let value = Rat::from_i64(n);
    if exp >= 0 {
        Some(value.mul(&Rat::normalize(
            false,
            BigUint::pow10(exp as usize),
            BigUint::one(),
        )))
    } else {
        Some(value.mul(&Rat::normalize(
            false,
            BigUint::one(),
            BigUint::pow10((-exp) as usize),
        )))
    }
}

impl<'a> Tables<'a> {
    fn dims_of(&self, base_id: &str) -> Option<BTreeMap<String, i32>> {
        let mut dims: BTreeMap<String, i32> = BTreeMap::new();
        let mut sign = 1;
        let tokens: Vec<&str> = base_id.split('-').collect();
        let mut i = 0;
        while i < tokens.len() {
            let mut t = tokens[i];
            if t == "per" {
                sign = -1;
                i += 1;
                continue;
            }
            let mut power = 1;
            if t == "square" {
                power = 2;
                i += 1;
                t = *tokens.get(i)?;
            } else if t == "cubic" {
                power = 3;
                i += 1;
                t = *tokens.get(i)?;
            } else if let Some(n) = is_pow_token(t) {
                power = n;
                i += 1;
                t = *tokens.get(i)?;
            }
            let entry = self.units.get(t)?;
            let base = entry.get("base_unit").and_then(Value::as_str)?;
            if base != t {
                return None;
            }
            *dims.entry(t.to_string()).or_insert(0) += sign * power;
            i += 1;
        }
        dims.retain(|_, e| *e != 0);
        Some(dims)
    }

    fn quantity_for_dims(&self, dims: &BTreeMap<String, i32>) -> Option<String> {
        let key = dims_key(dims);
        for (name, entry) in self.quantities? {
            if let Some(base) = entry.get("base_unit").and_then(Value::as_str) {
                if let Some(d) = self.dims_of(base) {
                    if dims_key(&d) == key {
                        return Some(name.clone());
                    }
                }
            }
        }
        None
    }

    fn canonical_base_unit(&self, dims: &BTreeMap<String, i32>) -> String {
        let key = dims_key(dims);
        for (bid, _) in self.base_units.into_iter().flatten() {
            if let Some(d) = self.dims_of(bid) {
                if dims_key(&d) == key {
                    return bid.clone();
                }
            }
        }
        let mut num: Vec<String> = Vec::new();
        let mut den: Vec<String> = Vec::new();
        let mut sorted: Vec<(&String, &i32)> = dims.iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(b.0));
        for (atom, &exp) in sorted {
            let list = if exp > 0 { &mut num } else { &mut den };
            let n = exp.abs();
            let prefix = match n {
                1 => String::new(),
                2 => "square-".to_string(),
                3 => "cubic-".to_string(),
                other => format!("pow{other}-"),
            };
            list.push(format!("{prefix}{atom}"));
        }
        let mut out = num.join("-");
        if !out.is_empty() {
            out.push('-');
        }
        out + "per-" + &den.join("-")
    }
}

fn parse_core(tables: &mut Tables, id: &str) -> Option<Parsed> {
    if let Some(entry) = tables.units.get(id).cloned() {
        let base_id = entry.get("base_unit").and_then(Value::as_str)?.to_string();
        let dims = tables.dims_of(&base_id)?;
        if let Some(special) = entry.get("special").and_then(Value::as_str) {
            return Some(Parsed {
                id: id.to_string(),
                dims,
                factor: None,
                offset: None,
                special: Some(special.to_string()),
                parts: None,
            });
        }
        let factor = tables.unit_factor(&entry);
        let offset = tables.unit_offset(&entry);
        return Some(Parsed {
            id: id.to_string(),
            dims,
            factor: Some(factor),
            offset: Some(offset),
            special: None,
            parts: None,
        });
    }

    let (num_tokens, den_tokens): (Vec<&str>, Vec<&str>) =
        if let Some(rest) = id.strip_prefix("per-") {
            (Vec::new(), rest.split('-').collect())
        } else if id.contains("-per-") {
            let chunks: Vec<&str> = id.split("-per-").collect();
            let num = chunks[0].split('-').collect();
            let den = chunks[1..].iter().flat_map(|c| c.split('-')).collect();
            (num, den)
        } else {
            (id.split('-').collect(), Vec::new())
        };

    let mut dims: BTreeMap<String, i32> = BTreeMap::new();
    let mut factor = Rat::one();
    let mut special: Option<String> = None;

    for (side, tokens) in [&num_tokens, &den_tokens].iter().enumerate() {
        let sign = if side == 0 { 1 } else { -1 };
        let mut i = 0;
        while i < tokens.len() {
            let mut t = tokens[i];
            if t.is_empty() {
                i += 1;
                continue;
            }
            let mut power = 1;
            if t == "square" {
                power = 2;
                i += 1;
                t = *tokens.get(i)?;
            } else if t == "cubic" {
                power = 3;
                i += 1;
                t = *tokens.get(i)?;
            } else if let Some(n) = is_pow_token(t) {
                power = n;
                i += 1;
                t = *tokens.get(i)?;
            }
            if constant_token(t) && !tables.units.contains_key(t) {
                let cf = constant_value(t)?;
                factor = factor.mul(&cf.pow_int(sign * power));
                i += 1;
                continue;
            }
            let (key, next_i, prefix_factor) = match match_unit(tables, tokens, i) {
                Some(found) => found,
                None => return None,
            };
            let entry = tables.units.get(&key)?.clone();
            let base_id = entry.get("base_unit").and_then(Value::as_str)?.to_string();
            let entry_dims = tables.dims_of(&base_id)?;
            let exponent = sign * power;
            for (atom, e) in &entry_dims {
                *dims.entry(atom.clone()).or_insert(0) += exponent * e;
            }
            let uf = tables.unit_factor(&entry);
            factor = factor.mul(&prefix_factor.mul(&uf).pow_int(exponent));
            if let Some(sp) = entry.get("special").and_then(Value::as_str) {
                if exponent == 1
                    && prefix_factor == Rat::one()
                    && num_tokens.len() == 1
                    && den_tokens.is_empty()
                {
                    special = Some(sp.to_string());
                }
            }
            i = next_i;
        }
    }
    dims.retain(|_, e| *e != 0);
    Some(Parsed {
        id: id.to_string(),
        dims,
        factor: Some(factor),
        offset: Some(Rat::zero()),
        special,
        parts: None,
    })
}

/// Match one single unit at tokens[i]: the longest hyphen-joined units
/// key (fluid-ounce, pound-force, ...), a plain key, or a prefixed key
/// (kilometer = kilo + meter).
fn match_unit(tables: &Tables, tokens: &[&str], i: usize) -> Option<(String, usize, Rat)> {
    for len in (1..=tokens.len() - i).rev() {
        let joined = tokens[i..i + len].join("-");
        if tables.units.contains_key(&joined) {
            return Some((joined, i + len, Rat::one()));
        }
    }
    let t = tokens[i];
    if tables.units.contains_key(t) {
        return Some((t.to_string(), i + 1, Rat::one()));
    }
    for (name, prefix) in &tables.prefixes {
        if let Some(rest) = t.strip_prefix(name) {
            if rest.is_empty() || !tables.units.contains_key(rest) {
                continue;
            }
            let factor = if let Some(power10) = prefix.get("power10").and_then(Value::as_i64) {
                if power10 >= 0 {
                    Rat::normalize(false, BigUint::pow10(power10 as usize), BigUint::one())
                } else {
                    Rat::normalize(false, BigUint::one(), BigUint::pow10((-power10) as usize))
                }
            } else if let Some(power2) = prefix.get("power2").and_then(Value::as_i64) {
                if power2 >= 0 {
                    Rat::normalize(
                        false,
                        BigUint::from_u64(2).pow_u32(power2 as u32),
                        BigUint::one(),
                    )
                } else {
                    Rat::normalize(
                        false,
                        BigUint::one(),
                        BigUint::from_u64(2).pow_u32((-power2) as u32),
                    )
                }
            } else {
                continue;
            };
            return Some((rest.to_string(), i + 1, factor));
        }
    }
    None
}

fn parse(tables: &mut Tables, unit: &str) -> Result<Parsed, FluentError> {
    let id = unit.trim();
    if id.is_empty() {
        return Err(unknown_unit(format!("unknown unit {}", inspect(unit))));
    }
    let id = resolve_alias(id, tables.unit_aliases);
    if id.is_empty() {
        return Err(unknown_unit(format!("unknown unit {}", inspect(unit))));
    }
    if id.contains("-and-") {
        let mut chain: Vec<Parsed> = Vec::new();
        for part in id.split("-and-") {
            match parse_core(tables, part) {
                Some(parsed) => chain.push(parsed),
                None => return Err(unknown_unit(format!("unknown unit {}", inspect(unit)))),
            }
        }
        let dims = chain[0].dims.clone();
        if !chain.iter().all(|p| p.dims == dims && p.special.is_none()) {
            return Err(incompatible_units(format!(
                "the mixed unit {} combines units that are not convertible",
                inspect(unit)
            )));
        }
        return Ok(Parsed {
            id,
            dims,
            factor: None,
            offset: None,
            special: None,
            parts: Some(chain),
        });
    }
    match parse_core(tables, &id) {
        Some(parsed) => Ok(parsed),
        None => Err(unknown_unit(format!("unknown unit {}", inspect(unit)))),
    }
}

fn convert_parsed(value: &Rat, from: &Parsed, to: &Parsed) -> Result<Number, FluentError> {
    if from.dims != to.dims {
        return Err(incompatible_units(format!(
            "{} and {} are not convertible",
            inspect(&from.id),
            inspect(&to.id)
        )));
    }
    if from.special.as_deref() == Some("beaufort") || to.special.as_deref() == Some("beaufort") {
        return convert_beaufort(value, from, to);
    }
    let base = value
        .mul(
            from.factor
                .as_ref()
                .expect("non-special unit carries a factor"),
        )
        .add(
            from.offset
                .as_ref()
                .expect("non-special unit carries an offset"),
        );
    let offset = to
        .offset
        .as_ref()
        .expect("non-special unit carries an offset");
    let factor = to
        .factor
        .as_ref()
        .expect("non-special unit carries a factor");
    Ok(Number::Rat(base.sub(offset).div(factor)))
}

/// The Beaufort wind scale: v(m/s) = 0.836 × B^(3/2).
fn convert_beaufort(value: &Rat, from: &Parsed, to: &Parsed) -> Result<Number, FluentError> {
    let from_b = from.special.as_deref() == Some("beaufort");
    let to_b = to.special.as_deref() == Some("beaufort");
    if from_b && to_b {
        return Ok(Number::Rat(value.clone()));
    }
    if from_b {
        let b = value.to_f64();
        if b < 0.0 {
            return Err(conversion_error("the Beaufort force cannot be negative"));
        }
        let base = 0.836 * b * b.sqrt();
        let to_offset = to.offset.as_ref().map(|r| r.to_f64()).unwrap_or(0.0);
        let to_factor = to.factor.as_ref().map(|r| r.to_f64()).unwrap_or(1.0);
        return Ok(Number::Float((base - to_offset) / to_factor));
    }
    let base = value
        .mul(
            from.factor
                .as_ref()
                .expect("non-special unit carries a factor"),
        )
        .add(
            from.offset
                .as_ref()
                .expect("non-special unit carries an offset"),
        )
        .to_f64();
    if base < 0.0 {
        return Err(conversion_error(
            "a negative speed cannot be converted to Beaufort",
        ));
    }
    let c = (base / 0.836).cbrt();
    Ok(Number::Float(c * c))
}

fn to_rational(value: &str) -> Result<Rat, FluentError> {
    Rat::parse(value.trim())
        .ok_or_else(|| argument_error(format!("not a decimal number: {}", inspect(value))))
}

fn mixed_from_error(from: &str) -> FluentError {
    argument_error(format!(
        "the mixed unit {} cannot be the source of a single value; convert each part",
        inspect(from)
    ))
}

fn mixed_to_error(to: &str) -> FluentError {
    argument_error(format!(
        "the mixed unit {} is a chain; use convert_unit_to_parts",
        inspect(to)
    ))
}

fn preferred_fallback(
    r: &Rat,
    from: &Parsed,
    base_id: &str,
    base_parsed: &Parsed,
) -> Result<Value, FluentError> {
    let value = convert_parsed(r, from, base_parsed)?;
    Ok(serde_json::json!({
        "unit": base_id,
        "parts": [{ "unit": base_id, "value": format_number(&value) }],
    }))
}

fn choose_candidate(
    tables: &mut Tables,
    prefs: &[Value],
    v: &Rat,
    base_parsed: &Parsed,
) -> Option<String> {
    for (idx, cand) in prefs.iter().enumerate() {
        let uid = cand.get("unit").and_then(Value::as_str).unwrap_or("");
        let geq = match cand.get("geq") {
            Some(value) if !value.is_null() => match Rat::from_json_number(value) {
                Some(r) => r,
                None => continue,
            },
            _ => {
                if idx + 1 == prefs.len() {
                    Rat::zero()
                } else {
                    Rat::one()
                }
            }
        };
        let largest = if uid.contains("-and-") {
            uid.split("-and-").next().unwrap_or(uid)
        } else {
            uid
        };
        let Ok(t) = parse(tables, largest) else {
            continue;
        };
        if t.dims != base_parsed.dims {
            continue;
        }
        let threshold = match convert_parsed(&geq, &t, base_parsed) {
            Ok(Number::Rat(r)) => r,
            Ok(Number::Float(f)) => Rat::parse(&f.to_string()).unwrap_or_else(Rat::zero),
            Err(_) => continue,
        };
        if v.cmp(&threshold) != Ordering::Less {
            return Some(uid.to_string());
        }
    }
    None
}

fn to_units(to: &[&str]) -> Vec<String> {
    let mut units = Vec::new();
    for item in to {
        if item.contains("-and-") {
            for part in item.split("-and-") {
                if !part.is_empty() {
                    units.push(part.to_string());
                }
            }
        } else if !item.is_empty() {
            units.push(item.to_string());
        }
    }
    units
}

// --- the public operations (called from cldr.rs under its lock) -----------

/// Convert a value between two unit ids; returns the decimal String.
pub(crate) fn convert(
    artifact: &Value,
    value: &str,
    from: &str,
    to: &str,
) -> Result<String, FluentError> {
    let mut tables = Tables::new(artifact)?;
    let f = parse(&mut tables, from)?;
    if f.parts.is_some() {
        return Err(mixed_from_error(from));
    }
    let t = parse(&mut tables, to)?;
    if t.parts.is_some() {
        return Err(mixed_to_error(to));
    }
    let r = to_rational(value)?;
    let result = convert_parsed(&r, &f, &t)?;
    Ok(format_number(&result))
}

/// Decompose a value into a chain of target units (each element of
/// `to` a unit id; an element carrying `-and-` splits into its chain),
/// returning [{ "unit":, "value": }].
pub(crate) fn convert_to_parts(
    artifact: &Value,
    value: &str,
    from: &str,
    to: &[&str],
) -> Result<Value, FluentError> {
    let mut tables = Tables::new(artifact)?;
    let f = parse(&mut tables, from)?;
    if f.parts.is_some() {
        return Err(mixed_from_error(from));
    }
    let units = to_units(to);
    if units.is_empty() {
        let to_text = to.join(", ");
        return Err(unknown_unit(format!(
            "no target units for {}",
            inspect(&to_text)
        )));
    }
    let r = to_rational(value)?;
    if units.len() == 1 {
        let t = parse(&mut tables, &units[0])?;
        if t.parts.is_some() {
            return Err(mixed_to_error(&units[0]));
        }
        let converted = convert_parsed(&r, &f, &t)?;
        return Ok(serde_json::json!([{
            "unit": units[0],
            "value": format_number(&converted),
        }]));
    }
    let mut parts: Vec<Value> = Vec::new();
    let mut rem = r;
    let mut rem_unit = f.clone();
    for (idx, uid) in units.iter().enumerate() {
        let t = parse(&mut tables, uid)?;
        if t.parts.is_some() {
            return Err(mixed_to_error(uid));
        }
        let v = convert_parsed(&rem, &rem_unit, &t)?;
        if idx + 1 < units.len() {
            let Number::Rat(v) = v else {
                return Err(incompatible_units("no mixed chain on a non-linear unit"));
            };
            let n = v.truncate();
            parts.push(serde_json::json!({
                "unit": uid,
                "value": format_decimal(&n, 15),
            }));
            rem = v.sub(&n);
            rem_unit = t;
        } else {
            parts.push(serde_json::json!({
                "unit": uid,
                "value": format_number(&v),
            }));
        }
    }
    Ok(Value::Array(parts))
}

/// Apply the locale's unit preferences: returns
/// { "unit": selected unit id, "parts": [{ "unit":, "value": }] }.
/// `prefs` looks up the ranked list for a category, locale and usage
/// (the baked unit_preference).
pub(crate) fn convert_to_preferred(
    artifact: &Value,
    prefs_lookup: &mut dyn FnMut(&str, &str, &str) -> Result<Option<Value>, FluentError>,
    value: &str,
    from: &str,
    locale: &str,
    usage: &str,
) -> Result<Value, FluentError> {
    let mut tables = Tables::new(artifact)?;
    let f = parse(&mut tables, from)?;
    if f.parts.is_some() {
        return Err(mixed_from_error(from));
    }
    let r = to_rational(value)?;
    let u = tables.usage_string(usage);
    let quantity = tables.quantity_for_dims(&f.dims);
    let (base_id, base_parsed) = base_unit_for(&mut tables, &quantity, &f)?;
    let prefs = match &quantity {
        Some(q) if UNIT_PREFERENCE_CATEGORIES.contains(&q.as_str()) => prefs_lookup(q, locale, &u)?,
        _ => None,
    };
    let Some(prefs) = prefs.filter(|p| p.as_array().map(|a| !a.is_empty()).unwrap_or(false)) else {
        return preferred_fallback(&r, &f, &base_id, &base_parsed);
    };
    let prefs_list = prefs.as_array().cloned().unwrap_or_default();
    let base_value = convert_parsed(&r, &f, &base_parsed)?;
    let v = match &base_value {
        Number::Rat(x) => x.abs(),
        Number::Float(x) => Rat::parse(&x.to_string()).unwrap_or_else(Rat::zero).abs(),
    };
    let Some(chosen) = choose_candidate(&mut tables, &prefs_list, &v, &base_parsed) else {
        return preferred_fallback(&r, &f, &base_id, &base_parsed);
    };
    if chosen.contains("-and-") {
        let chain: Vec<&str> = chosen.split("-and-").collect();
        let parts = convert_to_parts(artifact, value, from, &chain)?;
        return Ok(serde_json::json!({ "unit": chosen, "parts": parts }));
    }
    let t = parse(&mut tables, &chosen)?;
    if t.dims != f.dims {
        return Err(incompatible_units(format!(
            "preferred unit {} is not convertible from {}",
            inspect(&chosen),
            inspect(from)
        )));
    }
    let converted = convert_parsed(&r, &f, &t)?;
    Ok(serde_json::json!({
        "unit": chosen,
        "parts": [{ "unit": chosen, "value": format_number(&converted) }],
    }))
}

fn base_unit_for(
    tables: &mut Tables,
    quantity: &Option<String>,
    from_parsed: &Parsed,
) -> Result<(String, Parsed), FluentError> {
    if let Some(q) = quantity {
        if let Some(base_id) = tables
            .quantities
            .and_then(|m| m.get(q))
            .and_then(|entry| entry.get("base_unit"))
            .and_then(Value::as_str)
            .map(str::to_string)
        {
            let parsed = parse(tables, &base_id)?;
            return Ok((base_id, parsed));
        }
    }
    let base_id = tables.canonical_base_unit(&from_parsed.dims);
    let parsed = parse(tables, &base_id)?;
    Ok((base_id, parsed))
}

/// The quantity (CLDR unit category) of a unit id — e.g. "kilometer" →
/// "length", "mile-per-hour" → "speed" — or None for an unknown id or a
/// unit with no quantity.
pub(crate) fn quantity(artifact: &Value, unit: &str) -> Result<Option<String>, FluentError> {
    let mut tables = Tables::new(artifact)?;
    match parse(&mut tables, unit) {
        Ok(parsed) => Ok(tables.quantity_for_dims(&parsed.dims)),
        Err(FluentError::UnknownUnit(_)) => Ok(None),
        Err(other) => Err(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(num: i64, den: i64) -> String {
        format_decimal(
            &Rat::normalize(
                num < 0,
                BigUint::from_u64(num.unsigned_abs()),
                BigUint::from_u64(den as u64),
            ),
            15,
        )
    }

    #[test]
    fn rational_formatting() {
        assert_eq!(fmt(1, 3), "0.333333333333333");
        assert_eq!(fmt(2, 3), "0.666666666666667");
        assert_eq!(fmt(1, 8), "0.125");
        assert_eq!(fmt(5, 1), "5");
        assert_eq!(fmt(-5, 2), "-2.5");
        assert_eq!(Rat::parse("1.5e2").unwrap().to_decimal_test(), "150");
        assert_eq!(fmt(1, 1000000), "0.000001");
        assert_eq!(
            Rat::parse("0.5")
                .unwrap()
                .add(&Rat::parse("0.25").unwrap())
                .to_decimal_test(),
            "3/4"
        );
    }

    #[test]
    fn expression_evaluation() {
        // 1/360*60 = 1/(360*60): * binds tighter than /
        assert_eq!(tokens_text("1/360*60"), "1 / (360 * 60)");
        assert_eq!(constant_token("1000"), true);
        assert_eq!(constant_token("1000e2"), true);
        assert_eq!(constant_token("0"), false);
        assert_eq!(
            constant_value("1000e2").unwrap().to_decimal_test(),
            "100000"
        );
        assert_eq!(
            Rat::parse("4046.8564224").unwrap().to_decimal_test(),
            "316160658/78125"
        );
    }

    fn tokens_text(expr: &str) -> String {
        let tokens = tokenize(expr);
        let mut out = String::new();
        let mut i = 0;
        let mut in_den = false;
        while i < tokens.len() {
            let t = &tokens[i];
            if t == "*" {
                out.push_str(" * ");
            } else if t == "/" {
                if !in_den {
                    out.push_str(" / (");
                    in_den = true;
                } else {
                    out.push_str(" / ");
                }
            } else {
                out.push_str(t);
            }
            i += 1;
        }
        if in_den {
            out.push(')');
        }
        out
    }
}

#[cfg(test)]
trait RatTestExt {
    fn to_decimal_test(&self) -> String;
}

#[cfg(test)]
impl RatTestExt for Rat {
    fn to_decimal_test(&self) -> String {
        // Reduced fraction form for tests ("n/d" or "n") — distinct from
        // the rounded decimal of format_decimal.
        if self.den == BigUint::one() {
            format!(
                "{}{}",
                if self.neg { "-" } else { "" },
                self.num.to_decimal()
            )
        } else {
            format!(
                "{}{}/{}",
                if self.neg { "-" } else { "" },
                self.num.to_decimal(),
                self.den.to_decimal()
            )
        }
    }
}
