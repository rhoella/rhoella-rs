//! The construct-typed punctuation profiles (rhoella#90/#93): the port of
//! the reference's `Rhoella::Punctuation`. The profiles are l10n CONFIG a
//! renderer reads — nothing here inserts a mark into text or decides
//! where a sentence ends.
//!
//! The family ships inside the crate (`src/punctuation_data/`, the suite
//! snapshot's canonical JSON) and mirrors the sealed gem profiles; every
//! file is checksum-verified against the family's own `manifest.json` on
//! first use, and a profile that violates the fixed construct inventory is
//! a named error, never a nil deep in a renderer.
//!
//! Resolution: the alias rungs first (`ja-JP`→`ja`, `zh`→`zh-CN`), then
//! right-subtag stripping (`ja-JP-u-ca-japanese`→`ja-JP`→`ja`), exactly
//! the reference's ladder — a locale tag is not a tradition, and there is
//! never a silent fallback to another locale's punctuation.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

use crate::FluentError;

pub const MANIFEST_JSON: &str = include_str!("punctuation_data/manifest.json");
pub const JA_JSON: &str = include_str!("punctuation_data/ja.json");
pub const ZH_CN_JSON: &str = include_str!("punctuation_data/zh-CN.json");
pub const ZHO_HANT_TW_JSON: &str = include_str!("punctuation_data/zho-Hant-TW.json");
pub const ZHO_HANT_HK_JSON: &str = include_str!("punctuation_data/zho-Hant-HK.json");

/// The schema tag a profile file must carry.
const SCHEMA: &str = "rhoella.punctuation/v1";

/// The construct inventory every profile carries: a profile may declare a
/// construct unused but may neither omit one nor invent a new one.
const CONSTRUCTS: [&str; 20] = [
    "sentence",
    "pause",
    "forbidden_marks",
    "unused_marks",
    "quote",
    "parenthetical",
    "label",
    "range",
    "ellipsis",
    "repetition",
    "dash",
    "emphasis",
    "proper_name",
    "separator",
    "slash",
    "title",
    "list_marker",
    "reference",
    "boundary_spacing",
    "position",
];

struct Family {
    /// The family manifest as served (order preserved).
    manifest: Value,
    /// locale → the sealed file's name.
    files: BTreeMap<String, String>,
    /// locale → the parsed, validated profile.
    profiles: Mutex<HashMap<String, &'static Value>>,
}

fn family() -> Result<&'static Family, FluentError> {
    static FAMILY: OnceLock<Result<Family, String>> = OnceLock::new();
    match FAMILY.get_or_init(load_family) {
        Ok(family) => Ok(family),
        Err(message) => Err(FluentError::Punctuation(message.clone())),
    }
}

fn load_family() -> Result<Family, String> {
    let manifest: Value = serde_json::from_str(MANIFEST_JSON)
        .map_err(|e| format!("the punctuation family manifest does not parse: {e}"))?;
    let schema = manifest.get("schema").and_then(Value::as_str);
    if schema != Some(SCHEMA) {
        return Err(format!(
            "the punctuation family manifest carries schema {schema:?}, not {SCHEMA:?}"
        ));
    }
    let profiles = manifest
        .get("profiles")
        .and_then(Value::as_object)
        .ok_or("the punctuation family manifest carries no profiles")?;
    let mut files = BTreeMap::new();
    for (locale, entry) in profiles {
        let file = entry
            .get("file")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("the family manifest names no file for {locale:?}"))?;
        files.insert(locale.clone(), file.to_string());
    }
    Ok(Family {
        manifest,
        files,
        profiles: Mutex::new(HashMap::new()),
    })
}

fn raw_for(locale: &str) -> Option<&'static str> {
    match locale {
        "ja" => Some(JA_JSON),
        "zh-CN" => Some(ZH_CN_JSON),
        "zho-Hant-TW" => Some(ZHO_HANT_TW_JSON),
        "zho-Hant-HK" => Some(ZHO_HANT_HK_JSON),
        _ => None,
    }
}

fn load_profile(locale: &str) -> Result<&'static Value, FluentError> {
    let family = family()?;
    if let Ok(cache) = family.profiles.lock() {
        if let Some(profile) = cache.get(locale) {
            return Ok(profile);
        }
    }
    let file = family.files.get(locale).ok_or_else(|| {
        FluentError::Punctuation(format!("profile {locale:?} is not in the seal"))
    })?;
    let raw = raw_for(locale).ok_or_else(|| {
        FluentError::Punctuation(format!("profile {locale:?} is sealed but not bundled"))
    })?;
    let want = family
        .manifest
        .pointer(&format!("/profiles/{locale}/sha256"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let actual = crate::sha256::sha256_hex(raw.as_bytes());
    if actual != want {
        return Err(FluentError::Punctuation(format!(
            "checksum mismatch for {file:?}: expected {want}, got {actual} — the sealed \
             profile was modified"
        )));
    }
    let data: Value = serde_json::from_str(raw)
        .map_err(|e| FluentError::Punctuation(format!("profile {file:?} does not parse: {e}")))?;
    validate(&data, locale)?;
    let leaked: &'static Value = Box::leak(Box::new(data));
    if let Ok(mut cache) = family.profiles.lock() {
        cache.insert(locale.to_string(), leaked);
    }
    Ok(leaked)
}

/// A profile is read through fixed paths, so its shape is part of the
/// contract: the schema tag, the locale, the default variant and the full
/// construct inventory in every variant.
fn validate(data: &Value, locale: &str) -> Result<(), FluentError> {
    let bad = |what: String| FluentError::Punctuation(what);
    if data.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return Err(bad(format!(
            "profile {locale:?} does not carry schema {SCHEMA}"
        )));
    }
    if data.get("locale").and_then(Value::as_str) != Some(locale) {
        return Err(bad(format!(
            "profile {locale:?} does not name its own locale"
        )));
    }
    let variants = data
        .get("variants")
        .and_then(Value::as_object)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| bad(format!("profile {locale:?} carries no variants")))?;
    let default = data.get("default_variant").and_then(Value::as_str);
    if default.is_none_or(|d| !variants.contains_key(d)) {
        return Err(bad(format!(
            "profile {locale:?} names default variant {default:?}, which it does not carry"
        )));
    }
    for (name, variant) in variants {
        let constructs: BTreeMap<&str, &Value> = variant
            .get("constructs")
            .and_then(Value::as_object)
            .map(|m| m.iter().map(|(k, v)| (k.as_str(), v)).collect())
            .unwrap_or_default();
        let missing: Vec<&str> = CONSTRUCTS
            .iter()
            .copied()
            .filter(|c| !constructs.contains_key(c))
            .collect();
        let extra: Vec<&str> = constructs
            .keys()
            .copied()
            .filter(|c| !CONSTRUCTS.contains(c))
            .collect();
        if !missing.is_empty() || !extra.is_empty() {
            return Err(bad(format!(
                "variant {locale}/{name} must carry exactly the construct inventory \
                 (missing: {missing:?}, unknown: {extra:?})"
            )));
        }
    }
    Ok(())
}

fn aliases_of(profile: &Value) -> Vec<String> {
    profile
        .get("aliases")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn build_aliases() -> Result<HashMap<String, String>, FluentError> {
    let family = family()?;
    let mut map = HashMap::new();
    for locale in family.files.keys() {
        for tag in aliases_of(load_profile(locale)?) {
            map.insert(tag, locale.clone());
        }
    }
    Ok(map)
}

fn resolve(locale: &str) -> Result<Option<String>, FluentError> {
    let family = family()?;
    let normalized = locale.replace('_', "-");
    let mut aliases: Option<HashMap<String, String>> = None;
    let mut tags: Vec<&str> = normalized.split('-').collect();
    while !tags.is_empty() {
        let candidate = tags.join("-");
        if family.files.contains_key(&candidate) {
            return Ok(Some(candidate));
        }
        let map = match aliases.as_ref() {
            Some(map) => map,
            None => {
                let built = build_aliases()?;
                aliases = Some(built);
                aliases.as_ref().expect("just built")
            }
        };
        if let Some(hit) = map.get(&candidate) {
            return Ok(Some(hit.clone()));
        }
        tags.pop();
    }
    Ok(None)
}

/// The profile set, in manifest order.
pub fn locales() -> Result<Vec<String>, FluentError> {
    Ok(family()?.files.keys().cloned().collect())
}

/// The traditions a locale carries, in profile order.
pub fn variants(locale: &str) -> Result<Vec<String>, FluentError> {
    let key = resolved(locale)?;
    let profile = load_profile(&key)?;
    Ok(profile
        .get("variants")
        .and_then(Value::as_object)
        .map(|v| v.keys().cloned().collect())
        .unwrap_or_default())
}

fn resolved(locale: &str) -> Result<String, FluentError> {
    resolve(locale)?.ok_or_else(|| {
        let available = family()
            .map(|f| f.files.keys().cloned().collect::<Vec<_>>().join(", "))
            .unwrap_or_default();
        FluentError::Punctuation(format!(
            "no punctuation profile for locale {locale:?} (profiles carry: {available})"
        ))
    })
}

/// The profile for a locale and optional variant — the locale's default
/// variant by default. Config data only; the renderer realizes the text.
pub fn profile(locale: &str, variant: Option<&str>) -> Result<Value, FluentError> {
    let key = resolved(locale)?;
    let data = load_profile(&key)?;
    let variants = data
        .get("variants")
        .and_then(Value::as_object)
        .ok_or_else(|| FluentError::Punctuation(format!("profile {key:?} carries no variants")))?;
    let name = match variant {
        Some(variant) => variant.to_string(),
        None => data
            .get("default_variant")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    };
    variants.get(&name).cloned().ok_or_else(|| {
        FluentError::Punctuation(format!(
            "no punctuation variant {name:?} for {key:?} (carries: {})",
            variants.keys().cloned().collect::<Vec<_>>().join(", ")
        ))
    })
}

/// Verify every profile against the seal (the reference's `verify!`).
pub fn verify() -> Result<(), FluentError> {
    family()?;
    for locale in locales()? {
        load_profile(&locale)?;
    }
    Ok(())
}

/// The canonical JSON of a profile variant — compact separators, keys
/// sorted recursively. The punctuation vectors carry this value's sha256;
/// the digest is language-neutral (verified against the reference's Ruby
/// and Python serializers).
pub fn canonical_json(value: &Value) -> String {
    fn render(value: &Value, out: &mut String) {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                out.push('{');
                for (i, (key, val)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&Value::String((*key).clone()).to_string());
                    out.push(':');
                    render(val, out);
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    render(item, out);
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut out = String::new();
    render(value, &mut out);
    out
}

/// The digest the vectors carry: sha256 of [`canonical_json`].
pub fn profile_digest(value: &Value) -> String {
    crate::sha256::sha256_hex(canonical_json(value).as_bytes())
}
