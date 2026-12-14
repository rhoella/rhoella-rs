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

use serde_json::{Map, Value};

use crate::FluentError;

pub const MANIFEST_JSON: &str = include_str!("punctuation_data/manifest.json");
pub const ARA_ARAB_JSON: &str = include_str!("punctuation_data/ara-Arab.json");
pub const DEU_LATN_JSON: &str = include_str!("punctuation_data/deu-Latn.json");
pub const ENG_LATN_JSON: &str = include_str!("punctuation_data/eng-Latn.json");
pub const EST_LATN_JSON: &str = include_str!("punctuation_data/est-Latn.json");
pub const FRA_LATN_JSON: &str = include_str!("punctuation_data/fra-Latn.json");
pub const JPN_JPAN_JSON: &str = include_str!("punctuation_data/jpn-Jpan.json");
pub const RUS_CYRL_JSON: &str = include_str!("punctuation_data/rus-Cyrl.json");
pub const SPA_LATN_JSON: &str = include_str!("punctuation_data/spa-Latn.json");
pub const ZHO_HANS_JSON: &str = include_str!("punctuation_data/zho-Hans.json");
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
        "ara-Arab" => Some(ARA_ARAB_JSON),
        "deu-Latn" => Some(DEU_LATN_JSON),
        "eng-Latn" => Some(ENG_LATN_JSON),
        "est-Latn" => Some(EST_LATN_JSON),
        "fra-Latn" => Some(FRA_LATN_JSON),
        "jpn-Jpan" => Some(JPN_JPAN_JSON),
        "rus-Cyrl" => Some(RUS_CYRL_JSON),
        "spa-Latn" => Some(SPA_LATN_JSON),
        "zho-Hans" => Some(ZHO_HANS_JSON),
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
    let data = materialize(data, locale)?;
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
    let language_code = data.get("languageCode").and_then(Value::as_str);
    let script_code = data.get("scriptCode").and_then(Value::as_str);
    if language_code.map_or(true, str::is_empty) {
        return Err(bad(format!("profile {locale:?} carries no languageCode")));
    }
    if script_code.map_or(true, str::is_empty) {
        return Err(bad(format!("profile {locale:?} carries no scriptCode")));
    }
    let identity = format!(
        "{}-{}",
        language_code.unwrap_or_default(),
        script_code.unwrap_or_default()
    );
    if !locale.starts_with(&identity) {
        return Err(bad(format!(
            "profile {locale:?} does not start with its own identity {identity}"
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

/// A construct that declares named alternatives (default_form + forms,
/// the 甲式/乙式 shape) materializes its DEFAULT form onto the construct:
/// every construct carries its active shape directly, `selected_form`
/// records the choice for the override tier, and the forms map survives
/// beside it for the override validation (rhoella#103).
fn materialize(mut data: Value, locale: &str) -> Result<Value, FluentError> {
    let bad = |what: String| FluentError::Punctuation(what);
    let Some(variants) = data.get_mut("variants").and_then(Value::as_object_mut) else {
        return Ok(data);
    };
    for (variant_name, variant) in variants.iter_mut() {
        let Some(constructs) = variant.get_mut("constructs").and_then(Value::as_object_mut) else {
            continue;
        };
        for (name, construct) in constructs.iter_mut() {
            let (Some(forms), Some(default)) = (
                construct.get("forms").and_then(Value::as_object).cloned(),
                construct
                    .get("default_form")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            ) else {
                continue; // forbidden_marks/unused_marks are plain lists
            };
            let Some(selected) = forms.get(&default) else {
                return Err(bad(format!(
                    "construct {name:?} names default form {default:?}, which its forms do not carry"
                )));
            };
            let mut merged = deep_merge(
                &Value::Object(
                    construct
                        .as_object()
                        .map(|o| {
                            o.iter()
                                .filter(|(k, _)| k.as_str() != "forms")
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect::<Map<String, Value>>()
                        })
                        .unwrap_or_default(),
                ),
                selected,
            );
            if let Value::Object(merged_obj) = &mut merged {
                merged_obj.insert("selected_form".to_string(), Value::String(default.clone()));
                merged_obj.insert("forms".to_string(), Value::Object(forms.clone()));
            }
            *construct = merged;
        }
        let _ = variant_name;
    }
    let _ = locale;
    Ok(data)
}

/// The seal's legacy map (rhoella#102): {legacy tag => profile key},
/// part of the sealed data. A legacy tag converts WHOLE, with a loud
/// warning — a Hant tag can never inherit the Simplified mapping.
fn legacy_map(family: &Family) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(legacy) = family.manifest.get("legacy").and_then(Value::as_object) {
        for (from, to) in legacy {
            if let Some(to) = to.as_str() {
                map.insert(from.clone(), to.to_string());
            }
        }
    }
    map
}

/// The language-level alias: a BCP-47 primary tag (ja, zh, en) to the
/// profile's ISO 639-2/3 languageCode (jpn, zho, eng), read off the
/// verified profiles' own aliases.
fn language_aliases() -> Result<HashMap<String, String>, FluentError> {
    let family = family()?;
    let mut map: HashMap<String, String> = HashMap::new();
    for key in family.files.keys() {
        let profile = load_profile(key)?;
        let language = profile
            .get("languageCode")
            .and_then(Value::as_str)
            .unwrap_or(key);
        if let Some(aliases) = profile.get("aliases").and_then(Value::as_array) {
            for tag in aliases.iter().filter_map(Value::as_str) {
                let primary = tag.replace('_', "-");
                let primary = primary.split('-').next().unwrap_or(&primary);
                map.entry(primary.to_string())
                    .or_insert_with(|| language.to_string());
            }
        }
        let primary = key.split('-').next().unwrap_or(key);
        map.entry(primary.to_string())
            .or_insert_with(|| language.to_string());
    }
    Ok(map)
}

/// The structured component match (rhoella#102). Returns the profile
/// key or None.
///
/// The lanes: an explicit script filters EXACTLY (a script-crossing
/// request refuses by construction); the country refines first (a
/// region identifies its tradition — and its script, when the request
/// names none); a script-less, country-less request resolves only when
/// the language's candidates agree on one script and one code (jpn →
/// Jpan; zho alone is ambiguous between Hans and Hant and stays a
/// named miss).
fn structured_match(request: &str) -> Result<Option<String>, FluentError> {
    let family = family()?;
    if request.is_empty() {
        return Ok(None);
    }
    let mut tags = request.split('-');
    let language = tags.next().unwrap_or_default();
    let rest: Vec<&str> = tags.collect();
    // ISO 15924 alphabetic scripts are four-letter tags; countries are
    // two-letter or three-digit tags.
    let script = rest.iter().copied().find(|t| t.len() == 4);
    let country = rest
        .iter()
        .copied()
        .find(|t| t.len() == 2 || (t.len() == 3 && t.bytes().all(|b| b.is_ascii_digit())));

    let wanted_language = match language_aliases()?.get(language) {
        Some(wanted) => wanted.clone(),
        None => return Ok(None),
    };
    let field = |key: &str, name: &str| -> Option<String> {
        load_profile(key).ok().and_then(|profile| {
            profile
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_string)
        })
    };
    let mut candidates: Vec<String> = family
        .files
        .keys()
        .filter(|key| field(key, "languageCode").as_deref() == Some(wanted_language.as_str()))
        .cloned()
        .collect();
    if let Some(script) = script {
        candidates.retain(|key| field(key, "scriptCode").as_deref() == Some(script));
    }
    if candidates.is_empty() {
        return Ok(None);
    }

    if let Some(country) = country {
        if let Some(hit) = candidates
            .iter()
            .find(|key| field(key, "countryCode").as_deref() == Some(country))
        {
            return Ok(Some(hit.clone()));
        }
    }

    // A single country-agnostic candidate resolves whether or not a script
    // or non-splitting region was stated (en-Latn, en-Latn-US, ja-Jpan);
    // region-split languages stay a named miss when the region is unknown.
    if candidates.len() == 1
        && load_profile(&candidates[0])?
            .get("countryCode")
            .and_then(Value::as_str)
            .is_none()
    {
        return Ok(Some(candidates[0].clone()));
    }

    Ok(None) // ambiguous: the script or the region is undecidable
}

fn resolve_key(locale: &str, warn_legacy: bool) -> Result<Option<String>, FluentError> {
    let family = family()?;
    let key = locale.replace('_', "-");
    if family.files.contains_key(&key) {
        return Ok(Some(key));
    }

    if let Some(legacy) = legacy_map(family).get(&key) {
        if warn_legacy {
            eprintln!(
                "rhoella: the punctuation profile {key:?} is legacy — resolve {legacy:?} instead (the seal's legacy map)"
            );
        }
        return Ok(Some(legacy.clone()));
    }

    structured_match(&key)
}

fn script_subtag(tag: &str) -> bool {
    tag.len() == 4
        && tag.starts_with(|c: char| c.is_ascii_uppercase())
        && tag[1..].chars().all(|c| c.is_ascii_lowercase())
}

fn country_subtag(tag: &str) -> bool {
    (tag.len() == 2 && tag.chars().all(|c| c.is_ascii_uppercase()))
        || (tag.len() == 3 && tag.bytes().all(|b| b.is_ascii_digit()))
}

fn parse_region_arg(region: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(region) = region.filter(|r| !r.is_empty()) else {
        return (None, None);
    };
    let normalized = region.replace('_', "-");
    let parts: Vec<&str> = normalized.split('-').collect();
    if parts.len() == 1 {
        let code = parts[0];
        return (
            None,
            if country_subtag(code) {
                Some(code.to_string())
            } else {
                None
            },
        );
    }
    let rest = &parts[1..];
    (
        rest.iter().copied().find(|t| script_subtag(t)).map(str::to_string),
        rest.iter().copied().find(|t| country_subtag(t)).map(str::to_string),
    )
}

/// Compose the lookup tag from the language plus optional script/region
/// arguments (the region argument may itself be a full tag like "zh-HK").
fn compose_tag(locale: &str, script: Option<&str>, region: Option<&str>) -> String {
    let raw = locale.replace('_', "-");
    if script.is_none() && region.is_none() {
        return raw;
    }
    let parts: Vec<&str> = raw.split('-').collect();
    let Some(language) = parts.first().copied() else {
        return raw;
    };
    let rest = &parts[1..];
    let tag_script = rest.iter().copied().find(|t| script_subtag(t)).map(str::to_string);
    let tag_country = rest.iter().copied().find(|t| country_subtag(t)).map(str::to_string);
    let (reg_script, reg_country) = parse_region_arg(region);
    let arg_script = script.filter(|s| script_subtag(s)).map(str::to_string);
    let eff_script = tag_script.or(reg_script).or(arg_script);
    let eff_country = tag_country.or(reg_country);
    match (eff_script, eff_country) {
        (Some(s), Some(c)) => format!("{language}-{s}-{c}"),
        (Some(s), None) => format!("{language}-{s}"),
        (None, Some(c)) => format!("{language}-{c}"),
        (None, None) => language.to_string(),
    }
}

/// Resolve a written-language identity to its canonical profile key, or
/// None when no profile matches unambiguously. Pure lookup — never raises
/// on a miss and never warns.
pub fn resolve(
    locale: &str,
    script: Option<&str>,
    region: Option<&str>,
) -> Result<Option<String>, FluentError> {
    if locale.is_empty() {
        return Ok(None);
    }
    let tag = compose_tag(locale, script, region);
    resolve_key(&tag, false)
}

/// Canonical identity metadata for a resolvable locale: locale,
/// languageCode, scriptCode, countryCode (when region-bound), and
/// default_variant. None when unresolvable.
pub fn metadata(
    locale: &str,
    script: Option<&str>,
    region: Option<&str>,
) -> Result<Option<Value>, FluentError> {
    let Some(key) = resolve(locale, script, region)? else {
        return Ok(None);
    };
    let data = load_profile(&key)?;
    let get = |name: &str| data.get(name).and_then(Value::as_str).map(str::to_string);
    let mut out = serde_json::Map::new();
    out.insert("locale".into(), Value::String(get("locale").unwrap_or_else(|| key.clone())));
    if let Some(v) = get("languageCode") {
        out.insert("languageCode".into(), Value::String(v));
    }
    if let Some(v) = get("scriptCode") {
        out.insert("scriptCode".into(), Value::String(v));
    }
    if let Some(v) = get("countryCode") {
        out.insert("countryCode".into(), Value::String(v));
    }
    if let Some(v) = get("default_variant") {
        out.insert("default_variant".into(), Value::String(v));
    }
    Ok(Some(Value::Object(out)))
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
    resolve_key(locale, true)?.ok_or_else(|| {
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
pub fn profile(
    locale: &str,
    variant: Option<&str>,
    overrides: Option<&Value>,
) -> Result<Value, FluentError> {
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
    let found = variants.get(&name).cloned().ok_or_else(|| {
        FluentError::Punctuation(format!(
            "no punctuation variant {name:?} for {key:?} (carries: {})",
            variants.keys().cloned().collect::<Vec<_>>().join(", ")
        ))
    })?;

    match overrides {
        None => Ok(found),
        Some(overrides) => {
            let resolved = resolve_overrides(&found, overrides, &key, &name)?;
            let mut constructs = Map::new();
            constructs.insert("constructs".to_string(), Value::Object(resolved));
            Ok(deep_merge(&found, &Value::Object(constructs)))
        }
    }
}

/// The override resolution (rhoella#103): see [`profile`].
fn resolve_overrides(
    variant: &Value,
    overrides: &Value,
    key: &str,
    name: &str,
) -> Result<Map<String, Value>, FluentError> {
    let bad = |what: String| FluentError::Punctuation(what);
    let overrides = overrides
        .as_object()
        .ok_or_else(|| bad(format!("the overrides for {key}/{name} must be an object")))?;
    let mut out = Map::new();
    for (construct, value) in overrides {
        if !CONSTRUCTS.contains(&construct.as_str()) {
            return Err(bad(format!(
                "override {construct:?} for {key}/{name} names no construct (the inventory carries: {})",
                CONSTRUCTS.join(", ")
            )));
        }
        let construct_data = variant.get(construct).cloned().unwrap_or(Value::Null);
        let forms = construct_data.get("forms").and_then(Value::as_object);
        match value {
            Value::String(selected) => {
                let form = forms.ok_or_else(|| {
                    bad(format!(
                        "override {construct:?} for {key}/{name} names no form the profile carries (forms: none)"
                    ))
                })?.get(selected).ok_or_else(|| {
                    bad(format!(
                        "override {construct:?} for {key}/{name} names no form the profile carries (forms: {})",
                        forms.map(|f| f.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default()
                    ))
                })?;
                let base = construct_data
                    .as_object()
                    .map(|o| {
                        o.iter()
                            .filter(|(k, _)| k.as_str() != "forms" && k.as_str() != "default_form")
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect::<Map<String, Value>>()
                    })
                    .unwrap_or_default();
                let mut merged = deep_merge(&Value::Object(base), form);
                if let Value::Object(merged_obj) = &mut merged {
                    merged_obj.insert("selected_form".to_string(), Value::String(selected.clone()));
                }
                out.insert(construct.clone(), merged);
            }
            Value::Object(_) => {
                out.insert(construct.clone(), deep_merge(&construct_data, value));
            }
            other => {
                return Err(bad(format!(
                    "override {construct:?} for {key}/{name} is {other} — name a form the profile carries or merge a structure; the profile does not accept prose"
                )));
            }
        }
    }
    Ok(out)
}

/// The structural deep-merge (the override tier's Hash case).
fn deep_merge(base: &Value, override_v: &Value) -> Value {
    match (base, override_v) {
        (Value::Object(base_map), Value::Object(override_map)) => {
            let mut out = base_map.clone();
            for (key, value) in override_map {
                let merged = match out.get(key) {
                    Some(existing) if existing.is_object() && value.is_object() => {
                        deep_merge(existing, value)
                    }
                    _ => value.clone(),
                };
                out.insert(key.clone(), merged);
            }
            Value::Object(out)
        }
        (_, other) => other.clone(),
    }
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
