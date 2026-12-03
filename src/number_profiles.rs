//! The number profile interpreter (docs/number-profiles/SPEC.md): the
//! audited metanorma number-formatting vocabulary as declarative YAML
//! profiles — one delta-merge algebra (deep per-node, nil as a removal
//! marker, scalar replaces map), three axes (inheritance with pinned
//! parents composed at load; named formats as delta-sets with
//! `extends`; language-keyed symbols), one fixed-semantics interpreter.
//!
//! This is the Rust CORE surface (rhoella#31): the ruby/ts/py packages
//! bind to it, so byte-identity across runtimes holds by construction.
//! The profile data resolves like the CLDR package (explicit dir, or
//! the tests' `profiles-data` fixture); the committed fixtures are the
//! audited corpus (iso-80000-1, si-brochure, itu, iso-2533 + formats).

use bigdecimal::{BigDecimal as Bd, RoundingMode};
use serde_yaml::Value as Yaml;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::FluentError;

static DATA_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
const MISSING_DATA: &str = "no number-profile data found — point the core \
     at a profile directory (set_profiles_data_dir / RHOELLA_PROFILES_DATA)";

const STRUCTURE_KEYS: [&str; 7] = ["rounding", "precision", "notation",
    "exponent", "signs", "leading_zero", "radix"];
const PROFILE_KEYS: [&str; 15] = ["profile", "authority", "schema", "sources",
    "inherits", "formats", "decimal", "grouping", "rounding", "precision",
    "notation", "exponent", "signs", "leading_zero", "radix"];
const AUTO_PREFIX: &str = "auto";
const DEFAULT_PREFIXES: [(i64, &str); 3] = [(2, "0b"), (8, "0o"), (16, "0x")];

/// Point the loader at a profile directory (the explicit-path seam).
#[deprecated(
    since = "0.2.2",
    note = "number rendering lives in plurimath; rhoella keeps number_format(locale) (rhoella#36)"
)]
pub fn set_profiles_data_dir(path: impl Into<PathBuf>) {
    *DATA_DIR.lock().unwrap() = Some(path.into());
}

fn data_dir() -> Result<PathBuf, FluentError> {
    if let Some(dir) = DATA_DIR.lock().unwrap().clone() {
        return Ok(dir);
    }
    if let Ok(env) = std::env::var("RHOELLA_PROFILES_DATA") {
        let p = PathBuf::from(env);
        if p.exists() {
            return Ok(p);
        }
    }
    Err(FluentError::Profile(MISSING_DATA.to_string()))
}

fn profile_err(msg: impl Into<String>) -> FluentError {
    FluentError::Profile(msg.into())
}

fn load_yaml(dir: &PathBuf, rel: &str) -> Result<Yaml, FluentError> {
    let text = std::fs::read_to_string(dir.join(rel))
        .map_err(|_| profile_err(format!("missing profile file {rel:?}")))?;
    serde_yaml::from_str::<Yaml>(&text)
        .map_err(|e| profile_err(format!("profile file {rel:?} is invalid: {e}")))
}

fn raw_profile(name: &str) -> Result<Yaml, FluentError> {
    let dir = data_dir()?;
    if name == "base" {
        return load_yaml(&dir, "base.yml");
    }
    let path = format!("authorities/{name}.yml");
    if dir.join(&path).exists() {
        return load_yaml(&dir, &path);
    }
    Err(profile_err(format!("unknown profile {name:?}")))
}

/// The authority's resolved options: the `inherits` chain (SPEC axis 1)
/// composes parents first, child deltas over; cycles fail loudly.
fn authority_rules(name: &str, seen: &mut Vec<String>) -> Result<Yaml, FluentError> {
    if seen.iter().any(|s| s == name) {
        return Err(profile_err(format!(
            "profile inheritance cycle at {name:?}"
        )));
    }
    let raw = raw_profile(name)?;
    let Some(inherits) = raw.get("inherits") else {
        return Ok(raw);
    };
    seen.push(name.to_string());
    let parent = authority_rules(
        inherits
            .get("profile")
            .and_then(|p| p.as_str())
            .ok_or_else(|| profile_err("inherits needs a profile"))?,
        seen,
    )?;
    seen.pop();
    let mut options = raw.clone();
    for meta in ["profile", "authority", "schema", "sources", "inherits", "formats"] {
        options.as_mapping_mut().map(|m| m.remove(meta));
    }
    Ok(merge(&parent, &options))
}

/// The named formats of a profile (delta-sets; `extends` composes).
fn format_rules(profile_name: &str, format_name: &str) -> Result<Yaml, FluentError> {
    let raw = raw_profile(profile_name)?;
    let formats = raw
        .get("formats")
        .and_then(|f| f.as_mapping())
        .ok_or_else(|| {
            profile_err(format!(
                "unknown format {format_name:?} in profile {profile_name:?}"
            ))
        })?;
    let mut fmt = formats
        .get(format_name)
        .cloned()
        .ok_or_else(|| {
            profile_err(format!(
                "unknown format {format_name:?} in profile {profile_name:?}"
            ))
        })?;
    if let Some(ext) = fmt.get("extends").cloned() {
        if let Some(map) = fmt.as_mapping_mut() {
            map.remove("extends");
        }
        let parent_profile = ext
            .get("profile")
            .and_then(|p| p.as_str())
            .unwrap_or(profile_name);
        let parent_format = ext
            .get("format")
            .and_then(|f| f.as_str())
            .ok_or_else(|| profile_err("extends needs a format"))?;
        let parent = format_rules(parent_profile, parent_format)?;
        fmt = merge(&parent, &fmt);
    }
    validate_keys(&fmt, "format")?;
    Ok(fmt)
}

fn validate_keys(fmt: &Yaml, what: &str) -> Result<(), FluentError> {
    if let Some(map) = fmt.as_mapping() {
        for key in map.keys() {
            if let Some(k) = key.as_str() {
                if !PROFILE_KEYS.contains(&k) || k == "inherits" || k == "extends" {
                    if !["extends"].contains(&k) {
                        return Err(profile_err(format!(
                            "unknown {what} key {k:?}"
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

/// The delta-merge `⊕`: deep per-node; `Null` removes the key; a scalar
/// replaces a map.
fn merge(base: &Yaml, delta: &Yaml) -> Yaml {
    match (base, delta) {
        (Yaml::Mapping(b), Yaml::Mapping(d)) => {
            let mut out = b.clone();
            for (k, v) in d {
                if v.is_null() {
                    // nil = the removal marker: the key REMAINS, present
                    // but null (the surface is switched off, SPEC §1)
                    out.insert(k.clone(), Yaml::Null);
                } else {
                    let merged = match out.get(k) {
                        Some(prev) => merge(prev, v),
                        None => v.clone(),
                    };
                    out.insert(k.clone(), merged);
                }
            }
            Yaml::Mapping(out)
        }
        (_, Yaml::Null) => base.clone(),
        (_, d) => d.clone(),
    }
}

fn language_rules(lang: &str, dir: &PathBuf) -> Result<Yaml, FluentError> {
    let path = format!("languages/{lang}.yml");
    if dir.join(&path).exists() {
        load_yaml(dir, &path)
    } else {
        Err(profile_err(format!(
            "no profile data for language {lang:?} — the authority governs \
             its languages (SPEC §2)"
        )))
    }
}

fn totalize(rules: &Yaml, lang: &str) -> Result<(), FluentError> {
    for key in STRUCTURE_KEYS {
        if rules.get(key).is_none() {
            return Err(profile_err(format!(
                "profile resolved incomplete: missing {key:?}"
            )));
        }
    }
    if rules.get("decimal").is_none() || rules.get("grouping").is_none() {
        return Err(profile_err(
            "profile resolved incomplete: missing symbol keys".to_string(),
        ));
    }
    if let Some(dec) = rules.get("decimal") {
        if dec.is_mapping() && dec.get(lang).is_none() && dec.get("*").is_none() {
            return Err(profile_err(format!(
                "no decimal glyph for language {lang:?} — the authority \
                 governs its languages"
            )));
        }
    }
    Ok(())
}

/// The resolved rules: base ⊕ language ⊕ authority ⊕ format (SPEC §2).
#[deprecated(
    since = "0.2.2",
    note = "number rendering lives in plurimath; rhoella keeps number_format(locale) (rhoella#36)"
)]
pub fn resolve(profile: &str, format: Option<&str>, lang: &str) -> Result<Yaml, FluentError> {
    let mut rules = resolve_chain(profile, format, lang)?;
    totalize(&mut rules, lang)?;
    Ok(rules)
}

/// Resolve a profile chain with an INLINE format delta merged last
/// (plurimath#652: runtime callers carry option hashes, not named
/// profiles). The delta follows the same algebra as every other
/// operand — deep per-node, nil = present-but-null removal — so an
/// inline delta can never do more than a named format could.
#[deprecated(
    since = "0.2.2",
    note = "number rendering lives in plurimath; rhoella keeps number_format(locale) (rhoella#36)"
)]
pub fn resolve_with_delta(
    profile: &str,
    format: Option<&str>,
    lang: &str,
    delta: &Yaml,
) -> Result<Yaml, FluentError> {
    let mut rules = merge(&resolve_chain(profile, format, lang)?, delta);
    totalize(&mut rules, lang)?;
    Ok(rules)
}

fn resolve_chain(profile: &str, format: Option<&str>, lang: &str) -> Result<Yaml, FluentError> {
    let dir = data_dir()?;
    let mut rules = merge(&load_yaml(&dir, "base.yml")?, &language_rules(lang, &dir)?);
    rules = merge(&rules, &authority_rules(profile, &mut Vec::new())?);
    if let Some(fmt) = format {
        // qualified "profile/format" addresses a foreign profile's format;
        // unqualified names belong to the active profile
        let (fmt_profile, fmt_name) = match fmt.split_once('/') {
            Some((p, n)) => (p, n),
            None => (profile, fmt),
        };
        rules = merge(&rules, &format_rules(fmt_profile, fmt_name)?);
    }
    Ok(rules)
}

// -- the interpreter (SPEC §4): parse → flip-select (original) →
// round/pad → compose → signs → grouping → affixes ----------------------

/// Render a number under a profile: render_number("60007.12345",
/// "iso-80000-1", None, "en") → "60 007,123 45".
#[deprecated(
    since = "0.2.2",
    note = "number rendering lives in plurimath; rhoella keeps number_format(locale) (rhoella#36)"
)]
#[allow(deprecated)] // the renderer's own chain, retired together
pub fn render_number(
    value_text: &str,
    profile: &str,
    format: Option<&str>,
    lang: &str,
) -> Result<String, FluentError> {
    render_rules(value_text, &resolve(profile, format, lang)?, lang)
}

/// Render a number under a profile with an INLINE format delta (YAML
/// text, a mapping) merged over the resolved chain — the runtime-caller
/// seam (plurimath#652): option hashes become deltas, never temp
/// profiles.
#[deprecated(
    since = "0.2.2",
    note = "number rendering lives in plurimath; rhoella keeps number_format(locale) (rhoella#36)"
)]
#[allow(deprecated)] // the renderer's own chain, retired together
pub fn render_number_delta(
    value_text: &str,
    profile: &str,
    format: Option<&str>,
    lang: &str,
    delta_yaml: &str,
) -> Result<String, FluentError> {
    let delta: Yaml = serde_yaml::from_str(delta_yaml)
        .map_err(|e| profile_err(format!("malformed inline format delta: {e}")))?;
    if !delta.is_mapping() {
        return Err(profile_err("the inline format delta must be a mapping"));
    }
    render_rules(value_text, &resolve_with_delta(profile, format, lang, &delta)?, lang)
}

fn render_rules(value_text: &str, rules: &Yaml, lang: &str) -> Result<String, FluentError> {
    let original = value_text.trim();
    let value: Bd = original
        .parse()
        .map_err(|_| profile_err(format!("unparseable number {original:?}")))?;
    let mag = value.clone().abs();

    let mode = select_notation(&value, &rules);
    let plain = apply_precision(&mag, original, &rules)?;

    let mut body = match mode.as_str() {
        "basic" => render_basic(&plain, &rules, lang)?,
        _ => compose_exponent(&plain, &mode, &rules, &decimal_glyph(&rules, lang)?)?,
    };
    let leading_zero = rules
        .get("leading_zero")
        .and_then(Yaml::as_bool)
        .unwrap_or(true);
    if leading_zero && body.starts_with('.') {
        body = format!("0{body}");
    }
    let prefix = if original.starts_with('-') {
        rules
            .dig(&["signs", "negative"])
            .and_then(Yaml::as_str)
            .map(str::to_string)
    } else if original.starts_with('+') {
        rules
            .dig(&["signs", "positive"])
            .and_then(Yaml::as_str)
            .map(str::to_string)
    } else {
        None
    };
    Ok(format!("{}{}", prefix.unwrap_or_default(), body))
}

// -- small YAML helpers --------------------------------------------------

trait Dig {
    fn dig(&self, path: &[&str]) -> Option<&Yaml>;
}

impl Dig for Yaml {
    fn dig(&self, path: &[&str]) -> Option<&Yaml> {
        let mut cur = self;
        for step in path {
            cur = cur.get(*step)?;
        }
        Some(cur)
    }
}

fn as_str<'a>(v: Option<&'a Yaml>) -> Option<&'a str> {
    v.and_then(Yaml::as_str)
}

fn decimal_glyph<'a>(rules: &'a Yaml, lang: &str) -> Result<&'a str, FluentError> {
    let dec = rules
        .get("decimal")
        .ok_or_else(|| profile_err("profile resolved without a decimal glyph"))?;
    if let Some(s) = dec.as_str() {
        return Ok(s);
    }
    dec.get(lang)
        .or_else(|| dec.get("*"))
        .and_then(Yaml::as_str)
        .ok_or_else(|| profile_err(format!("no decimal glyph for language {lang:?}")))
}

fn tie_mode(rules: &Yaml) -> RoundingMode {
    match as_str(rules.dig(&["rounding", "tie"])) {
        Some("even") => RoundingMode::HalfEven,
        _ => RoundingMode::HalfUp, // away — the metanorma de-facto
    }
}

// -- precision (SPEC §4.3) ------------------------------------------------

fn first_sig_power(plain: &str) -> i64 {
    let (int, frac) = match plain.split_once('.') {
        Some((i, f)) => (i, f),
        None => (plain, ""),
    };
    let all: String = int.chars().chain(frac.chars()).collect();
    let lead = all.find(|c: char| c.is_ascii_digit() && c != '0').unwrap_or(all.len().saturating_sub(1));
    int.len() as i64 - 1 - lead as i64
}

fn round_places(mag: &Bd, places: i64, mode: RoundingMode) -> Bd {
    if places >= 0 {
        mag.with_scale_round(places, mode)
    } else {
        // round to tens/hundreds/…: divide, round integral, scale back
        let mut factor = Bd::from(1i128);
        for _ in 0..(-places) {
            factor *= Bd::from(10i128);
        }
        (mag / &factor).with_scale_round(0, mode) * factor
    }
}

fn apply_precision(mag: &Bd, original: &str, rules: &Yaml) -> Result<String, FluentError> {
    let policy = as_str(rules.dig(&["precision", "policy"])).unwrap_or("exact");
    let count = rules
        .dig(&["precision", "count"])
        .and_then(Yaml::as_i64);

    if policy == "exact" {
        return Ok(original.trim_start_matches(['+', '-']).to_string());
    }
    let count = count.ok_or_else(|| {
        profile_err(format!("policy {policy:?} needs count"))
    })?;

    let p10 = first_sig_power(&mag.to_plain_string());
    let places = match policy {
        "significant" => count - 1 - p10,
        "fractional" => count,
        "total" => count - 1 - p10,
        other => return Err(profile_err(format!("unknown precision policy {other:?}"))),
    };
    let mode = tie_mode(rules);
    let mut out = round_places(mag, places, mode).to_plain_string();
    if places <= 0 {
        out = out.trim_end_matches(".0").trim_end_matches('.').to_string();
    }
    let (out_int, out_frac) = match out.split_once('.') {
        Some((i, f)) => (i.to_string(), f.to_string()),
        None => (out.clone(), String::new()),
    };

    match policy {
        "significant" => {
            let frac = out_frac.trim_end_matches('0');
            Ok(if frac.is_empty() {
                out_int
            } else {
                format!("{out_int}.{frac}")
            })
        }
        "fractional" => {
            let pad = (count as usize).saturating_sub(out_frac.len());
            Ok(format!("{out_int}.{}{}", out_frac, "0".repeat(pad)))
        }
        "total" => {
            let all: String = format!("{out_int}{out_frac}")
                .trim_start_matches('0')
                .to_string();
            let pad = (count as usize).saturating_sub(all.len());
            if pad > 0 {
                Ok(format!("{out_int}.{out_frac}{}", "0".repeat(pad)))
            } else {
                Ok(out)
            }
        }
        _ => unreachable!(),
    }
}

// -- notation --------------------------------------------------------------

fn select_notation(value: &Bd, rules: &Yaml) -> String {
    if let Some(flips) = rules.dig(&["notation", "flip"]).and_then(Yaml::as_sequence) {
        for f in flips {
            if let (Some(above), Some(use_)) = (
                f.get("above").and_then(|v| v.as_str().and_then(|s| s.parse::<Bd>().ok())),
                f.get("use").and_then(Yaml::as_str),
            ) {
                if *value > above {
                    return use_.to_string();
                }
            } else if let (Some(below), Some(use_)) = (
                f.get("below").and_then(|v| v.as_str().and_then(|s| s.parse::<Bd>().ok())),
                f.get("use").and_then(Yaml::as_str),
            ) {
                if *value < below {
                    return use_.to_string();
                }
            }
        }
    }
    as_str(rules.dig(&["notation", "primary"]))
        .unwrap_or("basic")
        .to_string()
}

fn compose_exponent(
    plain: &str,
    mode: &str,
    rules: &Yaml,
    dec: &str,
) -> Result<String, FluentError> {
    let (int, frac) = match plain.split_once('.') {
        Some((i, f)) => (i, f),
        None => (plain, ""),
    };
    let digits: String = int.chars().chain(frac.chars()).collect();
    let Some(lead) = digits.bytes().position(|b| b != b'0') else {
        // zero: pinned coefficient+exponent shape (SPEC §8)
        return Ok(if mode == "e" {
            format!("0{}0", as_str(rules.dig(&["exponent", "glyph"])).unwrap_or("E"))
        } else {
            format!(
                "0 {} 10^0",
                as_str(rules.dig(&["exponent", "times"])).unwrap_or("×")
            )
        });
    };
    // no trailing-zero strip: the zeros are budget digits under the
    // total policy (the carry case — SPEC §8)
    let d = &digits[lead..];
    let int_len = int.len() as i64 - lead as i64;
    let mut exp = int_len - 1;
    if mode == "engineering" {
        exp -= exp.rem_euclid(3);
    }
    let take = (int_len - exp).max(1) as usize;
    let mut mant_int = d.chars().take(take).collect::<String>();
    if mant_int.len() < take {
        mant_int.push_str(&"0".repeat(take - mant_int.len()));
    }
    let mut mant_frac: String = d.chars().skip(take).collect();
    if as_str(rules.dig(&["precision", "policy"])) == Some("total") {
        if let Some(budget) = rules.dig(&["precision", "count"]).and_then(Yaml::as_i64) {
            while (mant_int.len() + mant_frac.len()) as i64 > budget
                && mant_frac.ends_with('0')
            {
                mant_frac.pop();
            }
        }
    }
    let sign = as_str(rules.dig(&["exponent", "sign"])).unwrap_or("none");
    let exp_sign = if sign == "plus" && exp > 0 { "+" } else { "" };
    let mant = if mant_frac.is_empty() {
        mant_int
    } else {
        format!("{mant_int}{dec}{mant_frac}")
    };
    Ok(if mode == "e" {
        format!(
            "{mant}{}{exp_sign}{exp}",
            as_str(rules.dig(&["exponent", "glyph"])).unwrap_or("E")
        )
    } else {
        format!(
            "{mant} {} 10^{exp_sign}{exp}",
            as_str(rules.dig(&["exponent", "times"])).unwrap_or("×")
        )
    })
}

// -- grouping & radix --------------------------------------------------------

fn group_int(digits: &str, cfg: Option<&Yaml>) -> String {
    let Some(cfg) = cfg else { return digits.to_string() };
    let Some(sep) = as_str(cfg.get("separator")) else {
        return digits.to_string();
    };
    let size = cfg
        .get("size")
        .and_then(Yaml::as_i64)
        .unwrap_or(3) as usize;
    if digits.len() <= size {
        return digits.to_string();
    }
    let mut groups: Vec<String> = Vec::new();
    let mut s = digits.to_string();
    while s.len() > size {
        let at = s.len() - size;
        groups.insert(0, s[at..].to_string());
        s = s[..at].to_string();
    }
    groups.insert(0, s);
    if cfg.get("hanging").and_then(Yaml::as_str) == Some("fold")
        && groups[0].len() == 1
        && groups.len() > 1
    {
        let first = groups.remove(0);
        groups[0] = format!("{first}{}", groups[0]);
    }
    groups.join(sep)
}

fn group_frac(digits: &str, cfg: Option<&Yaml>) -> String {
    let Some(cfg) = cfg else { return digits.to_string() };
    let Some(sep) = as_str(cfg.get("separator")) else {
        return digits.to_string();
    };
    let size = cfg
        .get("size")
        .and_then(Yaml::as_i64)
        .unwrap_or(3) as usize;
    if digits.len() <= size {
        return digits.to_string();
    }
    let mut groups: Vec<String> = Vec::new();
    let mut s = digits.to_string();
    while s.len() > size {
        groups.push(s[..size].to_string());
        s = s[size..].to_string();
    }
    groups.push(s);
    if cfg.get("hanging").and_then(Yaml::as_str) == Some("fold")
        && groups.last().map(|g| g.len()) == Some(1)
        && groups.len() > 1
    {
        let last = groups.pop().unwrap();
        let n = groups.len();
        groups[n - 1] = format!("{}{}", groups[n - 1], last);
    }
    groups.join(sep)
}

fn to_base_digits(int_str: &str, frac_str: &str, base: i64) -> (String, String) {
    if base == 10 {
        return (int_str.to_string(), frac_str.to_string());
    }
    let digits = "0123456789abcdef";
    let int_val: i128 = int_str.parse().unwrap_or(0);
    let base = base as i128;
    let mut ints = String::new();
    let mut n = int_val;
    if n == 0 {
        ints.push('0');
    }
    while n > 0 {
        ints.insert(0, digits.chars().nth((n % base) as usize).unwrap());
        n /= base;
    }
    let mut fracts = String::new();
    if !frac_str.is_empty() {
        let mut x: Bd = format!("0.{frac_str}").parse().unwrap();
        for _ in 0..16 {
            if x == Bd::from(0) {
                break;
            }
            x *= Bd::from(base as i128);
            let d = x.with_scale_round(0, RoundingMode::Floor).to_string();
            let dv: i64 = d.split('.').next().unwrap_or("0").parse().unwrap_or(0);
            fracts.push(digits.chars().nth(dv as usize).unwrap());
            x -= Bd::from(dv as i128);
        }
    }
    (ints, fracts)
}

fn render_basic(plain: &str, rules: &Yaml, lang: &str) -> Result<String, FluentError> {
    let (int, frac) = match plain.split_once('.') {
        Some((i, f)) => (i, f),
        None => (plain, ""),
    };
    let base = rules
        .dig(&["radix", "base"])
        .and_then(Yaml::as_i64)
        .unwrap_or(10);
    let (int_b, frac_b) = to_base_digits(int, frac, base);
    let gi = group_int(&int_b, rules.dig(&["grouping", "integer"]));
    let gf = group_frac(&frac_b, rules.dig(&["grouping", "fraction"]));
    let dec = decimal_glyph(rules, lang)?;
    let core = if gf.is_empty() {
        gi
    } else {
        format!("{gi}{dec}{gf}")
    };
    let p = as_str(rules.dig(&["radix", "prefix"]));
    let prefix = match p {
        Some(AUTO_PREFIX) => {
            if base == 10 {
                String::new()
            } else {
                DEFAULT_PREFIXES
                    .iter()
                    .find(|(b, _)| *b == base)
                    .map(|(_, s)| s.to_string())
                    .unwrap_or_default()
            }
        }
        Some(explicit) => explicit.to_string(), // nil is not representable as str
        None => String::new(),                 // explicitly omitted (YAML null)
    };
    let postfix = as_str(rules.dig(&["radix", "postfix"])).unwrap_or("");
    let cased = if base == 16
        && as_str(rules.dig(&["radix", "case"])) == Some("upper")
    {
        core
            .chars()
            .map(|c| match c {
                'a' => 'A',
                'b' => 'B',
                'c' => 'C',
                'd' => 'D',
                'e' => 'E',
                'f' => 'F',
                other => other,
            })
            .collect::<String>()
    } else {
        core
    };
    Ok(format!("{prefix}{cased}{postfix}"))
}
