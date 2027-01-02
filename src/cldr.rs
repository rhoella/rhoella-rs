//! The sealed CLDR data package loader, ported from the Ruby reference
//! (reference/ruby/rhoella/cldr.rb): compact JSON artifacts baked
//! offline from unicode-org/cldr-json at the release pinned in
//! manifest.json (CLDR 49 as shipped — the rhoella/rhoella
//! tools/bake_cldr.rb pipeline). The DATA is not bundled with the
//! crate: it lives in the optional rhoella-cldr data, from a directory
//! the host supplies (set_data_dir / load_cldr_data / the
//! RHOELLA_CLDR_DATA variable). Without it the locale functions raise
//! the named CldrError — loud, never silently wrong.
//!
//! Every read is lazy and checksum-verified against the manifest seal
//! (sha256 per artifact, computed over the raw bytes); a corrupted or
//! stale artifact raises CldrError instead of serving wrong locale
//! data (the normative-output law). Artifacts are parsed once and
//! served shared.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::Value;

use crate::rbnf::Group;
use crate::sha256::sha256_hex;
use crate::FluentError;

pub(crate) const NO_DATA_MESSAGE: &str = "no CLDR data available — install the rhoella-cldr data (cargo add rhoella-cldr once the data crate is published, or point the loader at its directory: cldr::set_data_dir / load_cldr_data / the RHOELLA_CLDR_DATA variable)";

/// The conjunction option name → the baked listPattern type.
pub const LIST_TYPES: &[(&str, &str)] = &[("and", "standard"), ("or", "or"), ("unit", "unit")];
const LIST_STYLES: [&str; 3] = ["standard", "short", "narrow"];


#[derive(Deserialize)]
struct Manifest {
    cldr_release: String,
    locales: Vec<String>,
    artifacts: HashMap<String, Seal>,
    /// The baked binary forms sealed beside their JSON sources
    /// (rhoella#398): path → { sha256, bytes, source, format }. Absent
    /// in packages baked before the baked form existed.
    #[serde(default)]
    baked: HashMap<String, BakedSeal>,
}

#[derive(Clone, Deserialize)]
struct Seal {
    sha256: String,
}

#[derive(Clone, Deserialize)]
struct BakedSeal {
    sha256: String,
    #[serde(default)]
    bytes: Option<u64>,
    #[serde(default)]
    source: String,
    #[serde(default)]
    format: String,
}

/// DATA — global read-only content (the Context architecture, owner
/// ruling 2026-12-23): the source location, the sealed manifest (text
/// and parsed), the in-memory artifact texts and the parsed artifacts.
/// Loaded once, immutable once loaded, reset only when the source
/// changes; every caller shares it.
#[derive(Default)]
struct Data {
    /// The explicit data directory (load_cldr_data / set_data_dir).
    data_dir: Option<PathBuf>,
    /// Host-supplied manifest text (no-filesystem hosts: WebAssembly, edge).
    manifest_text: Option<String>,
    /// Host-supplied artifact texts keyed by their manifest path.
    artifact_texts: HashMap<String, String>,
    manifest: Option<Manifest>,
    artifacts: HashMap<String, std::sync::Arc<Value>>,
    /// Baked annotation maps (rhoella/rhoella#440) read by reference via
    /// mmap, keyed by "<family>/<locale>" (non-wasm file packages only).
    #[cfg(not(target_arch = "wasm32"))]
    baked_annotations: HashMap<String, std::sync::Arc<crate::annotation_map::AnnotationMap>>,
    /// Baked JSON trees (rhoella/rhoella#440) read by reference via
    /// mmap, keyed by the artifact path ("units/en.json", …) (non-wasm
    /// file packages only).
    #[cfg(not(target_arch = "wasm32"))]
    baked_trees: HashMap<String, std::sync::Arc<crate::json_tree::JsonTree>>,
}

/// CONTEXT — state compiled FROM the data: the RBNF rule groups and
/// the collation comparators. Context information is not shared unless
/// that is explicitly useful and safe; these are immutable once built
/// (behind an `Arc`), so serving them to every caller is safe — but
/// the layer stays explicit and never survives its data: every change
/// of source clears it whole. Per-call state never lives here.
#[derive(Default)]
struct Context {
    groups: HashMap<String, Group>,
    collation: Option<std::sync::Arc<crate::collation::Collation>>,
    /// Per-locale tailored comparators (rhoella#38), keyed by the
    /// resolved locale ("root" for the untailored comparator).
    tailored: HashMap<String, std::sync::Arc<crate::collation::Collation>>,
    /// The comparator for each REQUESTED locale spelling (rhoella-rs#143):
    /// collation_for's subtag-ladder resolution and the manifest key
    /// scan are paid once per spelling, not per compare call.
    collation_by_locale: crate::FxHashMap<String, std::sync::Arc<crate::collation::Collation>>,
    /// Compiled plural-rule trees (rhoella-rs#101), keyed by the
    /// REQUESTED locale spelling (rhoella/rhoella#462: the full locale
    /// resolves through the CLDR subtag ladder — pt-PT's own table
    /// wins over pt — and the resolution is paid once per spelling,
    /// not per call, like `list_patterns`/`collation_by_locale`); per
    /// requested locale the cardinal and ordinal slots. None caches
    /// "the package has no table for this locale" (rhoella-rs#143:
    /// one map lookup per call, no per-call key allocation).
    plural_rules: crate::FxHashMap<String, PluralSlots>,
    /// Compiled list patterns per requested locale (rhoella-rs#143):
    /// nine slots — the three conjunctions (and/or/unit) × the three
    /// styles (standard/short/narrow). None caches "fall back to ", "".
    list_patterns: crate::FxHashMap<String, ListSlots>,
    /// Compiled segmentation rulesets (rhoella/rhoella#442), keyed by
    /// (break kind, resolved locale override key) — None for the root chain.
    segmentation: HashMap<(String, Option<String>), std::sync::Arc<crate::segmentation::Ruleset>>,
    /// Compiled break-DFA matchers (rhoella/rhoella-cldr#179), keyed by
    /// break kind then resolved locale override key (the empty string
    /// for the root chain): the fast path over break-dfa.json;
    /// `Some(None)` caches "the rule engine answers" (no expressible
    /// DFA tailoring — the ja word rules).
    segmentation_dfa: HashMap<
        &'static str,
        crate::FxHashMap<String, Option<std::sync::Arc<crate::break_dfa::BreakDfa>>>,
    >,
    /// The transform catalogue index (the records and alias maps built
    /// from transforms.json + unicode-properties.json, rhoella/rhoella#445).
    transforms_index: Option<std::sync::Arc<crate::transforms::Index>>,
    /// Compiled transforms (rhoella/rhoella#445), keyed by (transform
    /// id, direction): Ok(compiled) or the unsupported reason.
    transforms_compiled:
        HashMap<(String, String), Result<std::sync::Arc<crate::transforms::Compiled>, String>>,
    /// The derived canonical composition table (NFC/NFKC,
    /// rhoella/rhoella#445).
    compose: Option<std::sync::Arc<crate::norm::ComposeTable>>,
    /// Compiled case-mapping tables (rhoella/rhoella#495, #496), built
    /// once per Context from the sealed casing.json and
    /// unicode-properties.json artifacts.
    case_tables: Option<std::sync::Arc<crate::case_map::Tables>>,
}

/// The cap on the per-requested-locale Context caches (rhoella-rs#143):
/// a host may pass arbitrary locale spellings; the cache keeps the
/// common handful of spellings and stops growing beyond this (the
/// uncached slow path still answers). Keys longer than
/// `MAX_CACHE_KEY_LEN` bytes are never cached.
const MAX_LOCALE_CACHE_KEYS: usize = 512;
const MAX_CACHE_KEY_LEN: usize = 64;

/// The compiled plural rules of one language: index 0 = cardinal,
/// 1 = ordinal. Outer None = not computed yet; Some(None) = the
/// package carries no table for the language.
#[derive(Default)]
struct PluralSlots([Option<Option<std::sync::Arc<crate::plural_rules::CompiledRules>>>; 2]);

/// The compiled list patterns of one requested locale: the three
/// conjunctions (`LIST_TYPES` order) × the three styles
/// (`LIST_STYLES` order). Outer None = not computed yet;
/// Some(None) = no patterns (the bare ", " join).
#[derive(Default)]
struct ListSlots([Option<Option<std::sync::Arc<ListPatterns>>>; 9]);

impl Context {
    /// Drops every compiled value: nothing compiled from the previous
    /// source may serve a read against the new one.
    fn clear(&mut self) {
        self.groups.clear();
        self.collation = None;
        self.tailored.clear();
        self.collation_by_locale.clear();
        self.plural_rules.clear();
        self.list_patterns.clear();
        self.segmentation.clear();
        self.segmentation_dfa.clear();
        self.transforms_index = None;
        self.transforms_compiled.clear();
        self.compose = None;
        self.case_tables = None;
    }
}

/// The process state: the DATA layer and the CONTEXT layer behind ONE
/// lock, so "the source changed → the compiled state resets" stays a
/// single atomic step.
#[derive(Default)]
struct State {
    data: Data,
    context: Context,
}

fn state() -> std::sync::MutexGuard<'static, State> {
    static STATE: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn cldr_error(message: impl Into<String>) -> FluentError {
    FluentError::Cldr(message.into())
}

/// Points the loader at an explicit rhoella-cldr data directory
/// (resets all caches: the next read re-verifies the seal). `None`
/// detaches — the locale functions raise until a new source is
/// supplied (the core Fluent functions are unaffected).
pub fn set_data_dir(dir: Option<PathBuf>) {
    let mut state = state();
    state.data.data_dir = dir;
    state.data.manifest_text = None;
    state.data.artifact_texts.clear();
    state.data.manifest = None;
    state.data.artifacts.clear();
    #[cfg(not(target_arch = "wasm32"))]
    state.data.baked_annotations.clear();
    #[cfg(not(target_arch = "wasm32"))]
    state.data.baked_trees.clear();
    state.context.clear();
}

/// Points the loader at an explicit rhoella-cldr data directory and
/// verifies the seal eagerly (checksums over every artifact).
pub fn load_cldr_data(path: impl AsRef<Path>) -> Result<(), FluentError> {
    set_data_dir(Some(path.as_ref().to_path_buf()));
    verify()?;
    Ok(())
}

/// Supplies the sealed package from in-memory strings — for hosts without
/// a filesystem (WebAssembly, edge runtimes). `manifest` is the package's
/// `manifest.json` text; register each artifact's JSON text with
/// `set_artifact_text`, keyed by its manifest path ("plural-rules.json",
/// "units/en.json", …). Every read stays checksum-verified against the
/// manifest seal, exactly like the directory source. Resets the caches
/// and detaches any directory.
pub fn load_cldr_data_text(manifest: &str) -> Result<(), FluentError> {
    let parsed: Manifest = serde_json::from_str(manifest)
        .map_err(|error| cldr_error(format!("malformed manifest.json: {error}")))?;
    let mut state = state();
    state.data.data_dir = None;
    state.data.manifest_text = Some(manifest.to_string());
    state.data.manifest = Some(parsed);
    state.data.artifacts.clear();
    #[cfg(not(target_arch = "wasm32"))]
    state.data.baked_annotations.clear();
    #[cfg(not(target_arch = "wasm32"))]
    state.data.baked_trees.clear();
    state.context.clear();
    Ok(())
}

/// Registers one artifact's JSON text for the in-memory package (see
/// `load_cldr_data_text`), keyed by its manifest path. The content is
/// seal-verified on first read; a later registration replaces it.
/// Compiles context state from the replaced artifact's previous content
/// is dropped: a group or comparator compiled from the old text must
/// not survive the replacement.
pub fn set_artifact_text(path: &str, text: &str) {
    let mut state = state();
    state.data.artifact_texts.insert(path.to_string(), text.to_string());
    state.data.artifacts.remove(path);
    state.context.clear();
}

/// The discovery order: the explicit directory, then the
/// `RHOELLA_CLDR_DATA` environment variable (the test override). When
/// the rhoella-cldr data crate ships, hosts point one of these at its
/// artifact directory.
fn resolve_dir(state: &State) -> Result<PathBuf, FluentError> {
    if let Some(dir) = &state.data.data_dir {
        return Ok(dir.clone());
    }
    if let Ok(env) = std::env::var("RHOELLA_CLDR_DATA") {
        if !env.is_empty() {
            return Ok(PathBuf::from(env));
        }
    }
    Err(cldr_error(NO_DATA_MESSAGE))
}

fn manifest(state: &mut State) -> Result<&Manifest, FluentError> {
    if state.data.manifest.is_none() {
        let text = if let Some(text) = &state.data.manifest_text {
            text.clone()
        } else {
            let dir = resolve_dir(state)?;
            std::fs::read_to_string(dir.join("manifest.json")).map_err(|error| {
                cldr_error(format!("cannot read manifest.json from {dir:?}: {error}"))
            })?
        };
        state.data.manifest = Some(
            serde_json::from_str::<Manifest>(&text)
                .map_err(|error| cldr_error(format!("malformed manifest.json: {error}")))?,
        );
    }
    Ok(state.data.manifest.as_ref().expect("manifest set above"))
}

fn load_artifact(path: &str) -> Result<Value, FluentError> {
    // One lock acquisition for the whole read: helper calls take
    // &mut State, never the mutex again (no re-entrant locking).
    let mut state = state();
    Ok(ensure_artifact(&mut state, path)?.clone())
}

/// Reads one artifact's text from the active source (the in-memory
/// text, or the directory) and checks it against the manifest seal.
fn read_artifact_text(state: &mut State, path: &str, seal: &Seal) -> Result<String, FluentError> {
    let content = if let Some(text) = state.data.artifact_texts.get(path) {
        text.clone()
    } else if state.data.manifest_text.is_some() {
        return Err(cldr_error(format!(
            "artifact {path:?} was not supplied — register its text with set_artifact_text (the in-memory package has no directory)"
        )));
    } else {
        let dir = resolve_dir(state)?;
        std::fs::read_to_string(dir.join(path)).map_err(|error| {
            cldr_error(format!(
                "cannot read artifact {path:?} from {dir:?}: {error}"
            ))
        })?
    };
    let actual = sha256_hex(content.as_bytes());
    if actual != seal.sha256 {
        return Err(cldr_error(format!(
            "checksum mismatch for {path:?}: expected {}, got {actual} — the sealed package was modified; restore it from the rhoella-cldr release",
            seal.sha256
        )));
    }
    Ok(content)
}

/// Reads and seal-verifies one artifact's text without caching its
/// parsed Value: for callers that deserialize straight into their own
/// type (the collation tailorings — their Value tree was the largest
/// resident block after the root; rhoella-rs#111).
fn load_artifact_text(path: &str) -> Result<String, FluentError> {
    let mut state = state();
    let seal: Seal = {
        let manifest = manifest(&mut state)?;
        manifest
            .artifacts
            .get(path)
            .ok_or_else(|| {
                cldr_error(format!("artifact {path:?} is not in the package manifest"))
            })?
            .clone()
    };
    read_artifact_text(&mut state, path, &seal)
}

/// Ensure an artifact is loaded (cached, seal-verified) and return a
/// borrow of the cached value under the caller's state lock — for
/// callers that extract one record out of a large artifact without
/// cloning the whole value.
fn ensure_artifact<'a>(state: &'a mut State, path: &str) -> Result<&'a Value, FluentError> {
    if !state.data.artifacts.contains_key(path) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(tree) = baked_json_tree(state, path)? {
            // The baked JSON tree serves the parse (the binary is sealed
            // and structurally validated at load) — the JSON text stays
            // the source and the fallback.
            let parsed = tree.to_value().map_err(|error| {
                cldr_error(format!("malformed baked artifact {path:?}: {error}"))
            })?;
            state.data.artifacts.insert(path.to_string(), std::sync::Arc::new(parsed));
        }
    }
    if !state.data.artifacts.contains_key(path) {
        let entry: Seal = {
            let manifest = manifest(state)?;
            manifest
                .artifacts
                .get(path)
                .ok_or_else(|| {
                    cldr_error(format!("artifact {path:?} is not in the package manifest"))
                })?
                .clone()
        };
        let content = read_artifact_text(state, path, &entry)?;
        let parsed: Value = serde_json::from_str(&content)
            .map_err(|error| cldr_error(format!("malformed artifact {path:?}: {error}")))?;
        state.data.artifacts.insert(path.to_string(), std::sync::Arc::new(parsed));
    }
    Ok(state
        .data
        .artifacts
        .get(path)
        .expect("artifact loaded above")
        .as_ref())
}

fn artifact_locale_keys(kind: &str) -> Result<Vec<String>, FluentError> {
    let mut state = state();
    artifact_locale_keys_in(&mut state, kind)
}

/// `artifact_locale_keys` for callers that already hold the state lock.
fn artifact_locale_keys_in(state: &mut State, kind: &str) -> Result<Vec<String>, FluentError> {
    let prefix = format!("{kind}/");
    let mut keys = Vec::new();
    for path in manifest(state)?.artifacts.keys() {
        if let Some(rest) = path.strip_prefix(&prefix) {
            if let Some(locale) = rest.strip_suffix(".json") {
                keys.push(locale.to_string());
            }
        }
    }
    keys.sort();
    Ok(keys)
}

/// Locale resolution: exact key first, then subtags stripped from the
/// right ("en-US" → "en"; "zh-Hant-TW" → "zh-Hant" → "zh").
fn resolve(locale: &str, available: &[String]) -> Option<String> {
    let normalized = locale.replace('_', "-");
    let mut parts: Vec<&str> = normalized.split('-').collect();
    while !parts.is_empty() {
        let candidate = parts.join("-");
        if available.iter().any(|key| key == &candidate) {
            return Some(candidate);
        }
        parts.pop();
    }
    None
}

/// The pinned CLDR release the package was baked from.
pub fn release() -> Result<String, FluentError> {
    let mut state = state();
    Ok(manifest(&mut state)?.cldr_release.clone())
}

/// The locale set the package carries.
pub fn locales() -> Result<Vec<String>, FluentError> {
    let mut state = state();
    Ok(manifest(&mut state)?.locales.clone())
}

/// The plural rule table for a locale ({"one": "i = 1 and v = 0", …}
/// in CLDR evaluation order — serde_json's order-preserving map keeps
/// the artifact order), cardinal by default; None when the locale is
/// not in the package (the caller falls back to "other").
pub fn plural_rules(
    locale: &str,
    plural_type: &str,
) -> Result<Option<Vec<(String, String)>>, FluentError> {
    let mut state = state();
    plural_rules_in(&mut state, locale, plural_type)
}

fn plural_rules_in(
    state: &mut State,
    locale: &str,
    plural_type: &str,
) -> Result<Option<Vec<(String, String)>>, FluentError> {
    let artifact = ensure_artifact(state, "plural-rules.json")?;
    let Some(table) = artifact.get(plural_type).and_then(|t| t.as_object()) else {
        return Ok(None);
    };
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys).and_then(|key| {
        table.get(&key).map(|value| {
            value
                .as_object()
                .expect("a plural rule table is an object")
                .iter()
                .map(|(category, rule)| {
                    (
                        category.clone(),
                        rule.as_str().expect("rule text").to_string(),
                    )
                })
                .collect()
        })
    }))
}

/// Runs `f` over the compiled plural rules for a locale and CLDR table
/// under the Context lock (rhoella-rs#101, #143; rhoella/rhoella#462):
/// each rule text of the package is parsed once into a condition tree
/// kept in the Context layer — the requested locale resolves through
/// the CLDR subtag ladder against `plural-rules.json`'s locale keys
/// (the full locale first: pt-PT's own table beats pt), cached per
/// requested spelling, and the category lookup needs no Arc clone out
/// of the cache — one Fx-hashed lookup on the locale, no per-call key
/// allocation once cached. `None`: the package has no table for the
/// locale (cached too); an unknown `plural_type` keeps the old
/// behaviour (no table → None, uncached).
pub(crate) fn with_compiled_plural_rules<R>(
    locale: &str,
    plural_type: &str,
    f: impl FnOnce(Option<&crate::plural_rules::CompiledRules>) -> R,
) -> Result<R, FluentError> {
    let slot = match plural_type {
        "cardinal" => Some(0usize),
        "ordinal" => Some(1usize),
        _ => None,
    };
    let mut state = state();
    if let Some(index) = slot {
        if let Some(cached) = state
            .context
            .plural_rules
            .get(locale)
            .and_then(|slots| slots.0[index].as_ref())
        {
            return Ok(f(cached.as_deref()));
        }
    }
    let compiled = {
        let artifact = ensure_artifact(&mut state, "plural-rules.json")?;
        compiled_plural_table(artifact, locale, plural_type)
    };
    if let Some(index) = slot {
        let cacheable = locale.len() <= MAX_CACHE_KEY_LEN
            && (state.context.plural_rules.contains_key(locale)
                || state.context.plural_rules.len() < MAX_LOCALE_CACHE_KEYS);
        if cacheable {
            let slots = state
                .context
                .plural_rules
                .entry(locale.to_string())
                .or_default();
            slots.0[index] = Some(compiled.clone());
        }
    }
    Ok(f(compiled.as_deref()))
}

/// The compiled plural-rule table for one locale: the artifact's
/// `plural_type` table resolved through the CLDR subtag ladder, each
/// rule text compiled into its condition tree, in the artifact's
/// (CLDR canonical) evaluation order. None when the locale resolves
/// to no table of that type.
fn compiled_plural_table(
    artifact: &Value,
    locale: &str,
    plural_type: &str,
) -> Option<std::sync::Arc<crate::plural_rules::CompiledRules>> {
    let table = artifact.get(plural_type)?.as_object()?;
    let keys: Vec<String> = table.keys().cloned().collect();
    let key = resolve(locale, &keys)?;
    let rules = table.get(&key)?.as_object()?;
    Some(std::sync::Arc::new(
        rules
            .iter()
            .map(|(category, rule)| {
                (
                    category.clone(),
                    crate::plural_rules::compile_rule(rule.as_str().expect("rule text")),
                )
            })
            .collect::<crate::plural_rules::CompiledRules>(),
    ))
}

/// The plural category for a range (rhoella/rhoella#187): the TR35
/// plural-ranges table maps a <start, end> plural-category pair to the
/// category of the range ("1–2 days": one+other -> other in en; ru
/// one+few -> few). Each of start/end is a NUMBER (the category
/// derives through the plural rules) or a category name. A pair the
/// table omits — or a locale the table does not carry — falls to the
/// TR35 default: the end category. Never None; an unknown category
/// name is a loud CldrError.
pub fn plural_range(start: &str, end: &str, locale: &str) -> Result<String, FluentError> {
    let start_category = count_category(start, locale)?;
    let end_category = count_category(end, locale)?;
    let artifact = load_artifact("plural-ranges.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("plural-ranges.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    let pair = format!("{start_category}+{end_category}");
    let found = resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .and_then(|record| record.get(&pair))
        .and_then(Value::as_str);
    Ok(found.map(str::to_string).unwrap_or(end_category))
}

/// The week vocabulary for a locale (rhoella/rhoella#190): the resolved
/// weekData record — region, first_day, min_days, weekend_start,
/// weekend_end and week_of_preference — from the global week-data.json
/// map through the locale ladder. None for a locale the package lacks.
pub fn week_data(locale: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("week-data.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("week-data.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .cloned())
}

/// The measurement vocabulary for a locale (rhoella/rhoella#212): the
/// territory-resolved measurementData record — region, measurement_system
/// (metric/US/UK), temperature_system (the temperature-category override
/// where CLDR gives one) and paper_size (A4/US-Letter) — from the global
/// measurement-data.json map through the locale ladder. None for a locale
/// the package lacks.
pub fn measurement_data(locale: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("measurement-data.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("measurement-data.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .cloned())
}

/// A global artifact's `locales` map through the locale ladder — the
/// closed lookup every baked-locale map shares (None for a locale the
/// package lacks).
fn locale_record(artifact: &str, locale: &str) -> Result<Option<Value>, FluentError> {
    let data = load_artifact(artifact)?;
    let table = data
        .get("locales")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("{artifact} carries locales"));
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .cloned())
}

/// The locale layout facts (rhoella/rhoella#259): character_order
/// (left-to-right / right-to-left) and line_order (top-to-bottom),
/// through the locale ladder. None for a locale the package lacks.
pub fn locale_layout(locale: &str) -> Result<Option<Value>, FluentError> {
    locale_record("layout.json", locale)
}

/// The context transforms for a locale (rhoella/rhoella#256): the
/// usage → context → transform map from context-transforms.json. The
/// locales whose ladder declares none take the empty record {}; None
/// for a locale the package lacks.
pub fn context_transforms(locale: &str) -> Result<Option<Value>, FluentError> {
    locale_record("context-transforms.json", locale)
}

/// One context transform (rhoella/rhoella#256): the transform for a
/// usage in a context ("stand_alone" / "ui_list_or_menu"). None when
/// the locale, usage or context has no entry.
pub fn context_transform(
    locale: &str,
    usage: &str,
    context: &str,
) -> Result<Option<String>, FluentError> {
    let Some(transforms) = context_transforms(locale)? else {
        return Ok(None);
    };
    Ok(transforms
        .get(usage)
        .and_then(|contexts| contexts.get(context))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// The character labels for a locale (rhoella/rhoella#257): the
/// {"labels", "patterns"} record from character-labels.json. None for
/// a locale the package lacks.
pub fn character_labels(locale: &str) -> Result<Option<Value>, FluentError> {
    locale_record("character-labels.json", locale)
}

/// One character label (rhoella/rhoella#257) from the locale's labels
/// map. None for an unknown key or locale.
pub fn character_label(locale: &str, key: &str) -> Result<Option<String>, FluentError> {
    let Some(labels) = character_labels(locale)? else {
        return Ok(None);
    };
    Ok(labels
        .get("labels")
        .and_then(|map| map.get(key))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// One character-label pattern (rhoella/rhoella#257) from the locale's
/// patterns map. None for an unknown key or locale.
pub fn character_label_pattern(locale: &str, key: &str) -> Result<Option<String>, FluentError> {
    let Some(labels) = character_labels(locale)? else {
        return Ok(None);
    };
    Ok(labels
        .get("patterns")
        .and_then(|map| map.get(key))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// The typographic names for a locale (rhoella/rhoella#258): the
/// axis_names / style_names / feature_names record from
/// typographic-names.json. None for a locale the package lacks.
pub fn typographic_names(locale: &str) -> Result<Option<Value>, FluentError> {
    locale_record("typographic-names.json", locale)
}

/// One typographic name (rhoella/rhoella#258): an axis, style or
/// feature code. None for an unknown code or locale.
pub fn typographic_name(locale: &str, code: &str) -> Result<Option<String>, FluentError> {
    let Some(names) = typographic_names(locale)? else {
        return Ok(None);
    };
    Ok(["axis_names", "style_names", "feature_names"]
        .iter()
        .find_map(|section| {
            names
                .get(*section)
                .and_then(|map| map.get(code))
                .and_then(Value::as_str)
        })
        .map(str::to_string))
}

/// The exemplar character sets for a locale (rhoella/rhoella#255): the
/// characters record (exemplar_characters, auxiliary, index, numbers,
/// punctuation, …) from exemplar-characters.json. None for a locale
/// the package lacks.
pub fn exemplar_characters(locale: &str) -> Result<Option<Value>, FluentError> {
    locale_record("exemplar-characters.json", locale)
}

/// The compact decimal patterns for a locale (rhoella/rhoella#254): the
/// short/long magnitude maps — {style => {magnitude => {count =>
/// pattern}}}. None for a locale the package lacks.
pub fn compact_decimal_formats(locale: &str) -> Result<Option<Value>, FluentError> {
    locale_record("compact-decimals.json", locale)
}

/// One compact decimal pattern (rhoella/rhoella#254): the pattern for a
/// magnitude, a count key (a plural category or CLDR's literal "1"
/// exception) and a style. The count falls back to other; None for an
/// unknown style, magnitude or locale.
pub fn compact_decimal_pattern(
    locale: &str,
    magnitude: &str,
    count: &str,
    style: &str,
) -> Result<Option<String>, FluentError> {
    let Some(formats) = compact_decimal_formats(locale)? else {
        return Ok(None);
    };
    let Some(entry) = formats
        .get(style)
        .and_then(|table| table.get(magnitude))
        .and_then(Value::as_object)
    else {
        return Ok(None);
    };
    Ok(entry
        .get(count)
        .or_else(|| entry.get("other"))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// The currency spacing rules for a locale (rhoella/rhoella#260): the
/// before_currency / after_currency records. None for a locale the
/// package lacks.
pub fn currency_spacing(locale: &str) -> Result<Option<Value>, FluentError> {
    locale_record("currency-spacing.json", locale)
}

/// The per-numbering-system symbol record for a locale
/// (rhoella/rhoella#262): the symbols and the decimal / percent /
/// currency standard patterns for a numbering system the locale carries.
/// None for an unknown system or locale.
pub fn number_symbols_for(
    locale: &str,
    numbering_system: &str,
) -> Result<Option<Value>, FluentError> {
    let Some(record) = locale_record("numbering-system-symbols.json", locale)? else {
        return Ok(None);
    };
    Ok(record.get(numbering_system).cloned())
}

/// The CLDR regional-grouping scope table (rhoella/rhoella#261): the
/// ordered rgPath declarations from the supplemental rgScope.xml (an
/// XML-only supplemental, not in cldr-json).
pub fn rg_scope() -> Result<Value, FluentError> {
    let data = load_artifact("rg-scope.json")?;
    Ok(data
        .get("paths")
        .cloned()
        .expect("rg-scope.json carries paths"))
}

#[derive(Default, Clone)]
struct AliasFields {
    l: Vec<String>,
    s: Vec<String>,
    r: Vec<String>,
    v: Vec<String>,
}

fn alias_field_mut<'a>(fields: &'a mut AliasFields, name: &str) -> &'a mut Vec<String> {
    match name {
        "l" => &mut fields.l,
        "s" => &mut fields.s,
        "r" => &mut fields.r,
        _ => &mut fields.v,
    }
}

fn alias_field<'a>(fields: &'a AliasFields, name: &str) -> &'a Vec<String> {
    match name {
        "l" => &fields.l,
        "s" => &fields.s,
        "r" => &fields.r,
        _ => &fields.v,
    }
}

fn alias_rule_field<'a>(rule: &'a Value, side: &str, name: &str) -> Vec<&'a str> {
    rule[side][name]
        .as_array()
        .map(|values| values.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn alias_rule_matches(rule: &Value, fields: &AliasFields) -> bool {
    ["l", "s", "r", "v"].iter().all(|field| {
        alias_rule_field(rule, "type", field)
            .iter()
            .all(|value| alias_field(fields, field).iter().any(|have| have == value))
    })
}

fn alias_apply_rule(
    rule: &Value,
    fields: &mut AliasFields,
    likely: &serde_json::Map<String, Value>,
) {
    for field in ["l", "s", "v"] {
        let type_values = alias_rule_field(rule, "type", field);
        let repl_values = alias_rule_field(rule, "repl", field);
        if !type_values.is_empty() {
            let mut next: Vec<String> = alias_field(fields, field)
                .iter()
                .filter(|value| !type_values.contains(&value.as_str()))
                .cloned()
                .collect();
            for replacement in &repl_values {
                if !next.iter().any(|value| value == replacement) {
                    next.push((*replacement).to_string());
                }
            }
            *alias_field_mut(fields, field) = next;
        } else if alias_field(fields, field).is_empty() && !repl_values.is_empty() {
            *alias_field_mut(fields, field) = repl_values.iter().map(|s| (*s).to_string()).collect();
        }
    }
    let type_regions = alias_rule_field(rule, "type", "r");
    let repl_regions = alias_rule_field(rule, "repl", "r");
    let mut candidates: Vec<String> = if !type_regions.is_empty() {
        let mut next: Vec<String> = fields
            .r
            .iter()
            .filter(|value| !type_regions.contains(&value.as_str()))
            .cloned()
            .collect();
        for replacement in &repl_regions {
            if !next.iter().any(|value| value == replacement) {
                next.push((*replacement).to_string());
            }
        }
        next
    } else if fields.r.is_empty() && !repl_regions.is_empty() {
        repl_regions.iter().map(|s| (*s).to_string()).collect()
    } else {
        fields.r.clone()
    };
    if candidates.len() > 1 {
        let chosen = alias_territory_exception(&candidates, fields, likely);
        candidates = vec![chosen];
    }
    fields.r = candidates;
}

fn alias_territory_exception(
    candidates: &[String],
    fields: &AliasFields,
    likely: &serde_json::Map<String, Value>,
) -> String {
    let Some(language) = fields.l.first() else {
        return candidates[0].clone();
    };
    let key = match fields.s.first() {
        Some(script) => format!("{language}-{script}"),
        None => language.clone(),
    };
    let resolved = likely
        .get(&key)
        .and_then(Value::as_str)
        .or_else(|| likely.get(language).and_then(Value::as_str));
    if let Some(resolved) = resolved {
        if let Some(region) = resolved.split('-').nth(2) {
            if candidates.iter().any(|candidate| candidate == region) {
                return region.to_string();
            }
        }
    }
    candidates[0].clone()
}

fn alias_script_subtag(part: &str) -> bool {
    part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic())
}

fn alias_region_subtag(part: &str) -> bool {
    (part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()))
        || (part.len() == 3 && part.chars().all(|c| c.is_ascii_digit()))
}

fn alias_title_case(part: &str) -> String {
    let lower = part.to_ascii_lowercase();
    let mut chars = lower.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn canonical_fields(id: &str) -> Option<AliasFields> {
    if id.is_empty() {
        return None;
    }
    let parts: Vec<&str> = id.split('-').collect();
    let mut fields = AliasFields::default();
    let mut index = 0usize;
    if parts[0].eq_ignore_ascii_case("root") {
        fields.l.push(parts[0].to_string());
        index = 1;
    } else if alias_script_subtag(parts[0]) {
        index = 0;
    } else {
        fields.l.push(parts[0].to_ascii_lowercase());
        index = 1;
    }
    for part in &parts[index..] {
        if fields.s.is_empty() && alias_script_subtag(part) {
            fields.s.push(alias_title_case(part));
        } else if fields.r.is_empty() && alias_region_subtag(part) {
            fields.r.push(part.to_ascii_uppercase());
        } else {
            fields.v.push(part.to_ascii_lowercase());
        }
    }
    fields.v.sort();
    fields.v.dedup();
    if fields.l.len() == 1 && fields.l[0] == "und" {
        fields.l.clear();
    }
    Some(fields)
}

fn canonical_id(fields: &AliasFields) -> String {
    let mut parts = vec![fields
        .l
        .first()
        .cloned()
        .unwrap_or_else(|| "und".to_string())];
    if let Some(script) = fields.s.first() {
        parts.push(script.clone());
    }
    if let Some(region) = fields.r.first() {
        parts.push(region.clone());
    }
    let mut variants = fields.v.clone();
    variants.sort();
    parts.extend(variants);
    parts.join("-")
}

/// The canonicalized locale id (rhoella/rhoella#215): TR35 Annex C — the
/// syntax canonicalization, the BCP47 legacy-rule replacement, the ordered
/// Alias Rules loop and the Territory Exception (a multi-replacement
/// territory resolves via the language's likely territory, else the first).
/// The plain language-script-region-variants id; extensions are out of
/// scope.
pub fn canonical_locale(locale: &str) -> Result<String, FluentError> {
    let raw = locale.replace('_', "-");
    let mut guard = state();
    ensure_artifact(&mut guard, "locale-aliases.json")?;
    ensure_artifact(&mut guard, "likely-subtags.json")?;
    let artifact = guard
        .data.artifacts
        .get("locale-aliases.json")
        .expect("locale-aliases.json loaded above");
    if let Some(replacement) = artifact
        .get("legacy")
        .and_then(Value::as_object)
        .and_then(|legacy| legacy.get(&raw.to_ascii_lowercase()))
        .and_then(Value::as_str)
    {
        return Ok(replacement.to_string());
    }
    let Some(mut fields) = canonical_fields(&raw) else {
        return Ok(raw);
    };
    let empty = serde_json::Map::new();
    let likely = guard
        .data.artifacts
        .get("likely-subtags.json")
        .and_then(|value| value.get("likely_subtags"))
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let rules = artifact
        .get("rules")
        .and_then(Value::as_array)
        .expect("locale-aliases.json carries rules");
    for _ in 0..20 {
        let rule = rules.iter().find(|rule| alias_rule_matches(rule, &fields));
        let Some(rule) = rule else { break };
        alias_apply_rule(rule, &mut fields, likely);
    }
    Ok(canonical_id(&fields))
}

/// The numbering-system registry record for a code (rhoella/rhoella#218):
/// {"type": "numeric", "digits": …} for a numeric system or
/// {"type": "algorithmic", "rules": …} for an algorithmic one — from the
/// global numbering-systems.json registry. None for an unknown code.
pub fn numbering_system(code: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("numbering-systems.json")?;
    Ok(artifact
        .get("systems")
        .and_then(Value::as_object)
        .and_then(|systems| systems.get(code))
        .cloned())
}

/// The whole numbering-system registry (rhoella/rhoella#218): the 97 CLDR
/// systems keyed by code (78 numeric, 19 algorithmic).
pub fn numbering_systems() -> Result<Value, FluentError> {
    let artifact = load_artifact("numbering-systems.json")?;
    Ok(artifact
        .get("systems")
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new())))
}

/// The locale's default numbering system (rhoella/rhoella#218): the
/// defaultNumberingSystem id (bn -> beng, my -> mymr, ar -> latn)
/// through the locale ladder. None for a locale the package lacks.
pub fn default_numbering_system(locale: &str) -> Result<Option<String>, FluentError> {
    let artifact = load_artifact("numbering-systems.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("numbering-systems.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .and_then(|record| record.get("default_numbering_system"))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// The locale's alternative numbering systems (rhoella/rhoella#218): the
/// otherNumberingSystems map (native / traditional / finance — zh ->
/// {"native": "hanidec", "traditional": "hans", "finance": "hansfin"})
/// through the locale ladder. None for a locale the package lacks.
pub fn other_numbering_systems(locale: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("numbering-systems.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("numbering-systems.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .and_then(|record| record.get("other_numbering_systems").cloned()))
}

/// The territory containment record for a code (rhoella/rhoella#221): the
/// container record — contains, the grouping/deprecated status child
/// lists and is_grouping on the six grouping containers (003, 202, 419,
/// EU, EZ, UN) — from the global territory-containment.json map. None for
/// an unknown code.
pub fn territory_containment(code: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("territory-containment.json")?;
    Ok(artifact
        .get("containers")
        .and_then(Value::as_object)
        .and_then(|containers| containers.get(code))
        .cloned())
}

/// The codes a territory container contains (rhoella/rhoella#221): the
/// record's contains list — 001 -> 019 002 150 142 009; 021 -> BM CA GL PM
/// US. None for an unknown code.
pub fn territory_contains(code: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("territory-containment.json")?;
    Ok(artifact
        .get("containers")
        .and_then(Value::as_object)
        .and_then(|containers| containers.get(code))
        .and_then(|record| record.get("contains"))
        .cloned())
}

/// The containers a territory code is contained in (rhoella/rhoella#221):
/// the inverse of the containment map — US -> 021, UN; 005 -> 019, 419.
/// Sorted; empty for a code no container carries.
pub fn territory_containers(code: &str) -> Result<Vec<String>, FluentError> {
    let artifact = load_artifact("territory-containment.json")?;
    let containers = artifact
        .get("containers")
        .and_then(Value::as_object)
        .expect("territory-containment.json carries containers");
    let mut hits: Vec<String> = containers
        .iter()
        .filter(|(_key, record)| {
            record
                .get("contains")
                .and_then(Value::as_array)
                .is_some_and(|list| list.iter().any(|item| item.as_str() == Some(code)))
        })
        .map(|(key, _)| key.clone())
        .collect();
    hits.sort();
    Ok(hits)
}

/// The Windows time zone mapping for a Windows zone id (rhoella/rhoella#224):
/// the IANA time zone ids for the territory — the territory's entry when
/// present, else the 001 default. None for an unknown Windows zone name.
pub fn windows_zone(windows_id: &str, territory: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("windows-zones.json")?;
    let Some(records) = artifact
        .get("zones")
        .and_then(Value::as_object)
        .and_then(|zones| zones.get(windows_id))
    else {
        return Ok(None);
    };
    Ok(records
        .get(territory)
        .or_else(|| records.get("001"))
        .cloned())
}

/// The whole Windows time zone mapping registry (rhoella/rhoella#224):
/// Windows zone name -> {territory -> [IANA ids]} over the 142 zones.
pub fn windows_zones() -> Result<Value, FluentError> {
    let artifact = load_artifact("windows-zones.json")?;
    Ok(artifact
        .get("zones")
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new())))
}

/// The Windows zone name of an IANA time zone id (rhoella/rhoella#224): the
/// reverse of the mapping (every IANA id belongs to one Windows zone).
/// None for an unknown IANA id.
pub fn windows_zone_name(iana_id: &str) -> Result<Option<String>, FluentError> {
    let artifact = load_artifact("windows-zones.json")?;
    let zones = artifact
        .get("zones")
        .and_then(Value::as_object)
        .expect("windows-zones.json carries zones");
    for (windows_id, records) in zones {
        let hit = records.as_object().is_some_and(|records| {
            records.values().any(|ids| {
                ids.as_array()
                    .is_some_and(|list| list.iter().any(|item| item.as_str() == Some(iana_id)))
            })
        });
        if hit {
            return Ok(Some(windows_id.clone()));
        }
    }
    Ok(None)
}

/// The subdivision containment record for a code (rhoella/rhoella#227): the
/// container code's contained subdivision codes — AD -> ad02 ...;
/// aznx -> azbab azcul azkan aznv azord azsad azsah azsar. None for an
/// unknown code.
pub fn subdivision_contains(code: &str) -> Result<Option<Value>, FluentError> {
    let mut guard = state();
    ensure_artifact(&mut guard, "subdivision-containment.json")?;
    let artifact = guard
        .data.artifacts
        .get("subdivision-containment.json")
        .expect("subdivision-containment.json loaded above");
    Ok(artifact
        .get("containers")
        .and_then(Value::as_object)
        .and_then(|containers| containers.get(code))
        .cloned())
}

/// The container of a subdivision code (rhoella/rhoella#227): the reverse
/// of the containment map — usak -> US; azbab -> aznx. None for an unknown
/// subdivision code.
pub fn subdivision_container(code: &str) -> Result<Option<String>, FluentError> {
    let mut guard = state();
    ensure_artifact(&mut guard, "subdivision-containment.json")?;
    let artifact = guard
        .data.artifacts
        .get("subdivision-containment.json")
        .expect("subdivision-containment.json loaded above");
    let containers = artifact
        .get("containers")
        .and_then(Value::as_object)
        .expect("subdivision-containment.json carries containers");
    for (container, subdivisions) in containers {
        let hit = subdivisions
            .as_array()
            .is_some_and(|list| list.iter().any(|item| item.as_str() == Some(code)));
        if hit {
            return Ok(Some(container.clone()));
        }
    }
    Ok(None)
}

/// The whole subdivision containment registry (rhoella/rhoella#227):
/// container code -> [subdivision codes] over the 413 containers.
pub fn subdivision_containment() -> Result<Value, FluentError> {
    let artifact = load_artifact("subdivision-containment.json")?;
    Ok(artifact
        .get("containers")
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new())))
}

/// The subdivision display-name record for a locale (rhoella/rhoella#435):
/// the CLDR cldr-subdivisions-full table through the subtag ladder — the
/// record carries names (code → display name: "gbeng" → "England"), locale
/// and inherited_from. English carries the full table; the other locales
/// the localized entries they define. None for a locale the package
/// carries none for.
pub fn subdivision_names(locale: &str) -> Result<Option<Value>, FluentError> {
    let Some(keys) = artifact_keys("subdivision-names.json", &["locales"])? else {
        return Ok(None);
    };
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    artifact_subtree("subdivision-names.json", &["locales", &key])
}

/// One subdivision display name (rhoella/rhoella#435): "gbeng" → "England"
/// in a locale. None for an unknown code or locale.
pub fn subdivision_name(code: &str, locale: &str) -> Result<Option<String>, FluentError> {
    let Some(keys) = artifact_keys("subdivision-names.json", &["locales"])? else {
        return Ok(None);
    };
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    Ok(
        artifact_subtree("subdivision-names.json", &["locales", &key, "names", code])?
            .and_then(|name| name.as_str().map(str::to_string)),
    )
}

/// The character fallback record for a code point (rhoella/rhoella#230):
/// the ordered substitute strings for a U+XXXX code point — U+00AD ->
/// ["-"]; U+2015 -> ["—", "-"]; U+00A9 -> ["(C)"]. None for an unknown
/// code point.
pub fn character_fallback(code: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("character-fallbacks.json")?;
    Ok(artifact
        .get("fallbacks")
        .and_then(Value::as_object)
        .and_then(|fallbacks| fallbacks.get(code))
        .cloned())
}

/// The whole character fallback registry (rhoella/rhoella#230): the 169
/// code points -> ordered substitute strings.
pub fn character_fallbacks() -> Result<Value, FluentError> {
    let artifact = load_artifact("character-fallbacks.json")?;
    Ok(artifact
        .get("fallbacks")
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new())))
}

/// The language-matching data record (rhoella/rhoella#233): the whole baked
/// language-matching resource — paradigm_locales, match_variables,
/// match_variable_regions and the 381 language_match rules in table order.
pub fn language_matching() -> Result<Value, FluentError> {
    load_artifact("language-matching.json")
}

/// The language-matching distance (rhoella/rhoella#233): TR35's matching
/// distance (MD) between a desired and a supported locale over the written
/// language-matching table — both locales maximized (Likely Subtags; und is
/// not maximized), then per differing subtag in {language, script, region}
/// the first matching rule's distance (the `*` wildcards; the $variables
/// over their expanded region sets; oneway rules in the desired ->
/// supported direction only). An integer.
pub fn language_match_distance(desired: &str, supported: &str) -> Result<i64, FluentError> {
    let mut guard = state();
    ensure_artifact(&mut guard, "language-matching.json")?;
    ensure_artifact(&mut guard, "likely-subtags.json")?;
    let data = guard
        .data.artifacts
        .get("language-matching.json")
        .expect("language-matching.json loaded above");
    let likely = guard
        .data.artifacts
        .get("likely-subtags.json")
        .and_then(|artifact| artifact.get("likely_subtags"))
        .and_then(Value::as_object)
        .expect("likely-subtags.json carries likely_subtags");
    let desired_fields = language_match_fields(desired, likely);
    let supported_fields = language_match_fields(supported, likely);
    let rules = data
        .get("language_match")
        .and_then(Value::as_array)
        .expect("language-matching.json carries language_match");
    let regions = data
        .get("match_variable_regions")
        .and_then(Value::as_object)
        .expect("language-matching.json carries match_variable_regions");
    let mut distance = 0i64;
    for level in 0..3usize {
        if desired_fields[level] == supported_fields[level] {
            continue;
        }
        let rule = rules.iter().find(|rule| {
            let pattern = rule.get("desired").and_then(Value::as_str).unwrap_or("");
            pattern.matches('-').count() == level
                && language_match_rule_matches(rule, &desired_fields, &supported_fields, regions)
        });
        if let Some(rule) = rule {
            distance += rule.get("distance").and_then(Value::as_i64).unwrap_or(0);
        }
    }
    Ok(distance)
}

fn language_match_fields(
    locale: &str,
    likely: &serde_json::Map<String, Value>,
) -> [Option<String>; 3] {
    let (language, script, region) = parse_locale_id(locale);
    if language != "und" {
        if let Some(maximum) = maximize_locale_in(likely, locale) {
            let (max_language, max_script, max_region) = parse_locale_id(&maximum);
            return [Some(max_language), max_script, max_region];
        }
    }
    [Some(language), script, region]
}

fn language_match_rule_matches(
    rule: &Value,
    desired_fields: &[Option<String>; 3],
    supported_fields: &[Option<String>; 3],
    regions: &serde_json::Map<String, Value>,
) -> bool {
    let desired_pattern: Vec<&str> = rule
        .get("desired")
        .and_then(Value::as_str)
        .unwrap_or("")
        .split('-')
        .collect();
    let supported_pattern: Vec<&str> = rule
        .get("supported")
        .and_then(Value::as_str)
        .unwrap_or("")
        .split('-')
        .collect();
    if language_match_pattern(&desired_pattern, desired_fields, regions)
        && language_match_pattern(&supported_pattern, supported_fields, regions)
    {
        return true;
    }
    if rule.get("oneway").and_then(Value::as_bool).unwrap_or(false) {
        return false;
    }
    language_match_pattern(&desired_pattern, supported_fields, regions)
        && language_match_pattern(&supported_pattern, desired_fields, regions)
}

fn language_match_pattern(
    pattern: &[&str],
    fields: &[Option<String>; 3],
    regions: &serde_json::Map<String, Value>,
) -> bool {
    pattern.iter().enumerate().all(|(index, part)| {
        language_match_field(
            part,
            fields.get(index).and_then(|value| value.as_deref()),
            regions,
        )
    })
}

fn language_match_field(
    part: &str,
    value: Option<&str>,
    regions: &serde_json::Map<String, Value>,
) -> bool {
    if part == "*" {
        return true;
    }
    if let Some(name) = part.strip_prefix("$!") {
        let items = regions.get(&format!("${name}")).and_then(Value::as_array);
        let present = match (items, value) {
            (Some(items), Some(value)) => {
                items.iter().any(|item| item.as_str() == Some(value))
            }
            _ => false,
        };
        return !present;
    }
    if let Some(name) = part.strip_prefix('$') {
        let items = regions.get(&format!("${name}")).and_then(Value::as_array);
        return match (items, value) {
            (Some(items), Some(value)) => {
                items.iter().any(|item| item.as_str() == Some(value))
            }
            _ => false,
        };
    }
    value == Some(part)
}

/// The grammatical-features data record (rhoella/rhoella#236): the whole
/// baked grammatical-features resource — the 61 nominal-target locale
/// records, the three derivation records (und, de, fr) and the 55-locale
/// person-list gender policy.
pub fn grammatical_data() -> Result<Value, FluentError> {
    load_artifact("grammatical-features.json")
}

/// The nominal grammatical-feature record for a locale
/// (rhoella/rhoella#236): the grammatical features the language's
/// nominals inflect — grammatical_case / grammatical_gender /
/// grammatical_definiteness value lists, the units scope restricted
/// lists under "units" — through the locale ladder. None for a locale
/// the package does not carry; the empty record for the twelve locales
/// listed with no features.
pub fn grammatical_features(locale: &str) -> Result<Option<Value>, FluentError> {
    let mut guard = state();
    ensure_artifact(&mut guard, "grammatical-features.json")?;
    let artifact = guard
        .data.artifacts
        .get("grammatical-features.json")
        .expect("grammatical-features.json loaded above");
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("grammatical-features.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .cloned())
}

/// The grammatical derivation rules for a locale (rhoella/rhoella#236):
/// the derive_compound gender rules and the derive_component
/// plural/case rules per compound structure — the locale's own record
/// where CLDR carries one (de, fr), else the root und record.
pub fn grammatical_derivations(locale: &str) -> Result<Value, FluentError> {
    let mut guard = state();
    ensure_artifact(&mut guard, "grammatical-features.json")?;
    let artifact = guard
        .data.artifacts
        .get("grammatical-features.json")
        .expect("grammatical-features.json loaded above");
    let table = artifact
        .get("derivations")
        .and_then(Value::as_object)
        .expect("grammatical-features.json carries derivations");
    let keys: Vec<String> = table.keys().cloned().collect();
    let record = resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .or_else(|| table.get("und"))
        .cloned();
    Ok(record.unwrap_or(Value::Null))
}

/// The person-list gender policy for a locale (rhoella/rhoella#236):
/// neutral / mixedNeutral / maleTaints — the personList value through
/// the locale ladder (zh-Hant included). None for a locale the table
/// does not carry.
pub fn person_list_gender(locale: &str) -> Result<Option<String>, FluentError> {
    let mut guard = state();
    ensure_artifact(&mut guard, "grammatical-features.json")?;
    let artifact = guard
        .data.artifacts
        .get("grammatical-features.json")
        .expect("grammatical-features.json loaded above");
    let table = artifact
        .get("person_list_gender")
        .and_then(Value::as_object)
        .expect("grammatical-features.json carries person_list_gender");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// The annotation locale keys from the manifest: the
/// annotations/<locale>.json artifacts (the family manifest excluded).
fn annotation_locale_keys(state: &mut State) -> Result<Vec<String>, FluentError> {
    let manifest = manifest(state)?;
    let mut keys: Vec<String> = manifest
        .artifacts
        .keys()
        .filter_map(|path| path.strip_prefix("annotations/"))
        .filter_map(|rest| rest.strip_suffix(".json"))
        .filter(|key| *key != "manifest")
        .map(str::to_string)
        .collect();
    keys.sort();
    Ok(keys)
}

/// The emoji annotation record for one emoji (rhoella/rhoella#239): the
/// {"default": [keywords...], "tts": [name]} record for the emoji — the
/// locale's own annotation map first, then its parent subtag maps
/// (en-AU -> en); None when no candidate carries the key.
pub fn emoji_annotation(emoji: &str, locale: &str) -> Result<Option<Value>, FluentError> {
    let mut guard = state();
    let keys = annotation_locale_keys(&mut guard)?;
    let normalized = locale.replace('_', "-");
    let mut parts: Vec<&str> = normalized.split('-').collect();
    while !parts.is_empty() {
        let candidate = parts.join("-");
        if keys.iter().any(|key| key == &candidate) {
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(map) = baked_annotation_map(&mut guard, "annotations", &candidate)? {
                if let Some(record) = map.get(emoji) {
                    return Ok(Some(record));
                }
                parts.pop();
                continue;
            }
            let path = format!("annotations/{candidate}.json");
            let artifact = ensure_artifact(&mut guard, &path)?;
            let map = artifact
                .get("annotations")
                .and_then(Value::as_object)
                .expect("annotations/<locale>.json carries annotations");
            if let Some(record) = map.get(emoji) {
                return Ok(Some(record.clone()));
            }
        }
        parts.pop();
    }
    Ok(None)
}

/// The emoji annotation map for a locale (rhoella/rhoella#239): the
/// locale's annotations/<locale>.json map through the subtag ladder —
/// the 78 baked CLDR annotation locales (some partial override maps).
/// None for a locale the package lacks.
pub fn emoji_annotations(locale: &str) -> Result<Option<Value>, FluentError> {
    let mut guard = state();
    let keys = annotation_locale_keys(&mut guard)?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(map) = baked_annotation_map(&mut guard, "annotations", &key)? {
        return Ok(Some(map.to_value()));
    }
    let artifact = ensure_artifact(&mut guard, &format!("annotations/{key}.json"))?;
    Ok(artifact.get("annotations").cloned())
}

/// The whole BCP 47 extension keyword registry (rhoella/rhoella#242):
/// the u and t extension tables (29 u keys, 8 t keys, 1,080 values).
pub fn bcp47_keywords() -> Result<Value, FluentError> {
    let artifact = load_artifact("bcp47-keywords.json")?;
    Ok(artifact.get("keywords").cloned().unwrap_or(Value::Null))
}

/// The BCP 47 keyword record for a key (rhoella/rhoella#242): the
/// {description, alias?, value_type?, values} record; the key is looked
/// up across the u then t extension tables. None for an unknown key.
pub fn bcp47_keyword(key: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("bcp47-keywords.json")?;
    let keywords = artifact
        .get("keywords")
        .and_then(Value::as_object)
        .expect("bcp47-keywords.json carries keywords");
    for extension in ["u", "t"] {
        if let Some(record) = keywords
            .get(extension)
            .and_then(Value::as_object)
            .and_then(|table| table.get(key))
        {
            return Ok(Some(record.clone()));
        }
    }
    Ok(None)
}

/// The subdivision alias record for a code (rhoella/rhoella#242):
/// {"replacement": ..., "reason": ...}; None for an unknown code.
pub fn subdivision_alias(code: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("subdivision-zone-aliases.json")?;
    Ok(artifact
        .get("subdivision_aliases")
        .and_then(Value::as_object)
        .and_then(|table| table.get(code))
        .cloned())
}

/// The time zone alias record for a zone id (rhoella/rhoella#242):
/// {"replacement": ..., "reason": ...}; None for an unknown zone.
pub fn zone_alias(zone_id: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("subdivision-zone-aliases.json")?;
    Ok(artifact
        .get("zone_aliases")
        .and_then(Value::as_object)
        .and_then(|table| table.get(zone_id))
        .cloned())
}

/// The person-name locale keys from the manifest: the
/// person-names/<locale>.json artifacts (the family manifest excluded).
fn person_name_locale_keys(state: &mut State) -> Result<Vec<String>, FluentError> {
    let manifest = manifest(state)?;
    let mut keys: Vec<String> = manifest
        .artifacts
        .keys()
        .filter_map(|path| path.strip_prefix("person-names/"))
        .filter_map(|rest| rest.strip_suffix(".json"))
        .filter(|key| *key != "manifest")
        .map(str::to_string)
        .collect();
    keys.sort();
    Ok(keys)
}

/// The person-names record for a locale (rhoella/rhoella#245): the
/// personNames record through the subtag ladder. None for a locale the
/// package lacks.
pub fn person_names(locale: &str) -> Result<Option<Value>, FluentError> {
    let mut guard = state();
    let keys = person_name_locale_keys(&mut guard)?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = ensure_artifact(&mut guard, &format!("person-names/{key}.json"))?;
    Ok(artifact.get("person_names").cloned())
}

fn person_name_is_surname_first(record: &serde_json::Map<String, Value>, key: &str) -> bool {
    let language = key.split('-').next().unwrap_or("");
    record
        .get("surnameFirst")
        .and_then(Value::as_array)
        .map(|list| list.iter().any(|value| value.as_str() == Some(language)))
        .unwrap_or(false)
}

/// The locale's default name order (rhoella/rhoella#245):
/// "surnameFirst" when the record's surnameFirst list carries the
/// locale's language, else "givenFirst". None for a locale the package
/// lacks.
pub fn person_name_order(locale: &str) -> Result<Option<String>, FluentError> {
    let mut guard = state();
    let keys = person_name_locale_keys(&mut guard)?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = ensure_artifact(&mut guard, &format!("person-names/{key}.json"))?;
    let record = artifact
        .get("person_names")
        .and_then(Value::as_object)
        .expect("person-names/<locale>.json carries person_names");
    Ok(Some(
        if person_name_is_surname_first(record, &key) {
            "surnameFirst"
        } else {
            "givenFirst"
        }
        .to_string(),
    ))
}

/// One person-name pattern (rhoella/rhoella#245): the pattern string
/// from the personName graph (order x length x usage x formality).
/// Defaults: order = person_name_order(locale), length and formality =
/// the record's defaults, usage = "referring". None for a locale the
/// package lacks or a combination the locale does not carry.
pub fn person_name_pattern(
    locale: &str,
    order: Option<&str>,
    length: Option<&str>,
    usage: Option<&str>,
    formality: Option<&str>,
) -> Result<Option<String>, FluentError> {
    let mut guard = state();
    let keys = person_name_locale_keys(&mut guard)?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = ensure_artifact(&mut guard, &format!("person-names/{key}.json"))?;
    let record = artifact
        .get("person_names")
        .and_then(Value::as_object)
        .expect("person-names/<locale>.json carries person_names");
    let default_order = if person_name_is_surname_first(record, &key) {
        "surnameFirst"
    } else {
        "givenFirst"
    };
    let chosen_order = order.unwrap_or(default_order);
    let chosen_length = length
        .or_else(|| record.get("length").and_then(Value::as_str))
        .unwrap_or("");
    let chosen_usage = usage.unwrap_or("referring");
    let chosen_formality = formality
        .or_else(|| record.get("formality").and_then(Value::as_str))
        .unwrap_or("");
    let pattern = record
        .get("personName")
        .and_then(Value::as_object)
        .and_then(|graph| graph.get(chosen_order))
        .and_then(Value::as_object)
        .and_then(|graph| graph.get(chosen_length))
        .and_then(Value::as_object)
        .and_then(|graph| graph.get(chosen_usage))
        .and_then(Value::as_object)
        .and_then(|graph| graph.get(chosen_formality))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(pattern)
}

/// The Unicode locale extension (-u-) keywords of a locale id
/// (rhoella/rhoella#248): the keyword map (a valueless key maps to
/// true; multi-subtag values join with "-"). None when the locale
/// carries no -u- extension.
pub fn locale_keywords(locale: &str) -> Result<Option<Value>, FluentError> {
    let normalized = locale.replace('_', "-");
    let parts: Vec<&str> = normalized.split('-').collect();
    let start = parts
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, part)| part.len() == 1)
        .map(|(index, _)| index);
    let Some(start) = start else {
        return Ok(None);
    };
    if !parts[start].eq_ignore_ascii_case("u") {
        return Ok(None);
    }
    let mut keywords = serde_json::Map::new();
    let mut key: Option<String> = None;
    let mut value: Option<String> = None;
    let flush = |keywords: &mut serde_json::Map<String, Value>, key: &mut Option<String>, value: &mut Option<String>| {
        if let Some(name) = key.take() {
            let entry = match value.take() {
                Some(text) => Value::String(text),
                None => Value::Bool(true),
            };
            keywords.insert(name, entry);
        }
    };
    for part in parts[(start + 1)..].iter() {
        if part.len() == 1 {
            break;
        }
        if part.len() == 2 {
            flush(&mut keywords, &mut key, &mut value);
            key = Some((*part).to_string());
            value = None;
        } else if key.is_some() {
            value = Some(match value.take() {
                Some(existing) => format!("{existing}-{part}"),
                None => (*part).to_string(),
            });
        }
    }
    flush(&mut keywords, &mut key, &mut value);
    Ok(Some(Value::Object(keywords)))
}

/// The segmentation metadata for a locale (rhoella/rhoella#249): the
/// break-type records (SentenceBreak / LineBreak / WordBreak /
/// GraphemeClusterBreak) through the subtag ladder. None for a locale
/// the package lacks.
pub fn segmentations(locale: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("segmentations.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("segmentations.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys).and_then(|key| table.get(&key)).cloned())
}

/// The SentenceBreak suppression list for a locale (rhoella/rhoella#249):
/// the abbreviations that do not end a sentence, through the subtag
/// ladder. None when the locale carries no SentenceBreak standard list
/// (or is unknown).
pub fn sentence_suppressions(locale: &str) -> Result<Option<Value>, FluentError> {
    let record = segmentations(locale)?;
    Ok(record
        .as_ref()
        .and_then(|value| value.get("SentenceBreak"))
        .and_then(|value| value.get("standard"))
        .cloned())
}

/// The compiled segmentation ruleset for a break kind and locale
/// argument (rhoella/rhoella#442): the CLDR rule chain merged with the
/// baked locale override section (through the subtag ladder), compiled
/// once per Context and cached under (kind, resolved locale). Cleared
/// with every data-source change.
fn segmentation_ruleset(
    kind: &str,
    locale: Option<&str>,
) -> Result<std::sync::Arc<crate::segmentation::Ruleset>, FluentError> {
    let mut state = state();
    let locale_key = {
        let artifact = ensure_artifact(&mut state, "segmentation-rules.json")?;
        crate::segmentation::locale_key(artifact, locale)
    };
    let cache_key = (kind.to_string(), locale_key.clone());
    if let Some(cached) = state.context.segmentation.get(&cache_key) {
        return Ok(cached.clone());
    }
    ensure_artifact(&mut state, "segmentation-rules.json")?;
    ensure_artifact(&mut state, "unicode-properties.json")?;
    let built = {
        let rules = state
            .data
            .artifacts
            .get("segmentation-rules.json")
            .expect("loaded above");
        let props = state
            .data
            .artifacts
            .get("unicode-properties.json")
            .expect("loaded above");
        std::sync::Arc::new(crate::segmentation::Ruleset::new(
            kind,
            locale_key.as_deref(),
            rules,
            props,
        )?)
    };
    state.context.segmentation.insert(cache_key, built.clone());
    Ok(built)
}

/// The compiled break-DFA matcher for a break kind and locale
/// (rhoella/rhoella-cldr#179): the fast path over the sealed
/// break-dfa.json tables (rhoella-cldr 0.2.55+), compiled once per
/// Context under (kind, resolved locale override key). `Ok(None)` when
/// the package carries no break-dfa.json or the locale configuration
/// has no expressible DFA tailoring — the rule engine answers; the
/// compiled matcher itself answers `None` for a text on which the two
/// paths differ (the LB12a BA-before-GL guard — inert since rhoella-cldr
/// 0.2.56 bakes the Unicode 18 final rule text), and the
/// caller falls back to the rule engine.
fn segmentation_dfa(
    kind: &'static str,
    locale: Option<&str>,
) -> Result<Option<std::sync::Arc<crate::break_dfa::BreakDfa>>, FluentError> {
    let mut state = state();
    // The cache key is the resolved locale override key ("" = the root
    // chain): no locale argument skips every artifact read, and the
    // lookup borrows the key — no per-call String allocation
    // (rhoella-rs#174).
    let locale_key: Option<String> = match locale {
        None => None,
        Some(_) => {
            let has_dfa = manifest(&mut state)?
                .artifacts
                .contains_key("break-dfa.json");
            if !has_dfa {
                return Ok(None);
            }
            let artifact = ensure_artifact(&mut state, "segmentation-rules.json")?;
            crate::segmentation::locale_key(artifact, locale)
        }
    };
    let look_key = locale_key.as_deref().unwrap_or("");
    if let Some(cached) = state
        .context
        .segmentation_dfa
        .get(kind)
        .and_then(|by_locale| by_locale.get(look_key))
    {
        return Ok(cached.clone());
    }
    let has_dfa = manifest(&mut state)?
        .artifacts
        .contains_key("break-dfa.json");
    if !has_dfa {
        return Ok(None);
    }
    ensure_artifact(&mut state, "break-dfa.json")?;
    ensure_artifact(&mut state, "unicode-properties.json")?;
    let built = {
        let dfa = state
            .data
            .artifacts
            .get("break-dfa.json")
            .expect("loaded above");
        let props = state
            .data
            .artifacts
            .get("unicode-properties.json")
            .expect("loaded above");
        crate::break_dfa::BreakDfa::new(kind, locale_key.as_deref(), dfa, props)?
            .map(std::sync::Arc::new)
    };
    state
        .context
        .segmentation_dfa
        .entry(kind)
        .or_default()
        .insert(look_key.to_string(), built.clone());
    Ok(built)
}

/// The boundary offsets through the break-DFA fast path when it can
/// answer (the artifact present, an expressible locale tailoring, the
/// text clear of the LB12a guard); `None` when the rule engine must.
fn segmentation_dfa_boundaries(
    kind: &'static str,
    text: &str,
    locale: Option<&str>,
) -> Result<Option<Vec<usize>>, FluentError> {
    let Some(dfa) = segmentation_dfa(kind, locale)? else {
        return Ok(None);
    };
    Ok(dfa.boundaries(text))
}

fn segmentation_boundaries_inner(
    kind: &'static str,
    text: &str,
    locale: Option<&str>,
) -> Result<Vec<usize>, FluentError> {
    if let Some(bounds) = segmentation_dfa_boundaries(kind, text, locale)? {
        return Ok(bounds);
    }
    let ruleset = segmentation_ruleset(kind, locale)?;
    Ok(ruleset.boundaries(text))
}

/// The segmentation boundary offsets (Unicode code point indices) of text
/// for a break kind — `grapheme`, `word`, `sentence` or `line` (with the
/// reference's kind aliases) — evaluated from the sealed CLDR rule chains
/// (segmentation-rules.json) over the Unicode property tables
/// (unicode-properties.json), through the break-DFA fast path
/// (break-dfa.json) when the package carries it and the output is
/// identical to the rule engine's. `locale` selects a baked locale rule
/// override through the subtag ladder; None evaluates the root chain.
pub fn segmentation_boundaries(
    kind: &str,
    text: &str,
    locale: Option<&str>,
) -> Result<Vec<usize>, FluentError> {
    let kind = crate::segmentation::canonical_kind(kind)?;
    segmentation_boundaries_inner(kind, text, locale)
}

/// The substrings of text between consecutive boundary offsets for a
/// break kind (rhoella/rhoella#442).
pub fn segmentation_segments(
    kind: &str,
    text: &str,
    locale: Option<&str>,
) -> Result<Vec<String>, FluentError> {
    let kind = crate::segmentation::canonical_kind(kind)?;
    let bounds = segmentation_boundaries_inner(kind, text, locale)?;
    let chars: Vec<char> = text.chars().collect();
    let mut start = 0usize;
    let mut out = Vec::new();
    for bound in bounds {
        if bound > start {
            out.push(chars[start..bound].iter().collect());
            start = bound;
        }
    }
    Ok(out)
}

/// The unit's grammatical gender (rhoella/rhoella#250): the per-unit
/// gender of the form's entry, or None when the locale/unit carries
/// none.
pub fn unit_gender(unit: &str, locale: &str, form: &str) -> Result<Option<String>, FluentError> {
    let entry = unit_entry(unit, locale, form)?;
    Ok(entry
        .and_then(|value| value.get("gender").and_then(Value::as_str).map(str::to_string)))
}

/// The case-qualified unit pattern (rhoella/rhoella#250): the pattern
/// for a grammatical case and count (a number or a plural-category
/// name) from the entry's grammatical map, the "other" category
/// fallback. None when the locale/unit carries no such case pattern.
pub fn unit_grammatical_pattern(
    unit: &str,
    count: &str,
    locale: &str,
    form: &str,
    grammatical_case: &str,
) -> Result<Option<String>, FluentError> {
    let entry = unit_entry(unit, locale, form)?;
    let Some(entry) = entry else {
        return Ok(None);
    };
    let Some(table) = entry
        .get("grammatical")
        .and_then(Value::as_object)
        .and_then(|grammatical| grammatical.get(grammatical_case))
    else {
        return Ok(None);
    };
    let category = count_category(count, locale)?;
    Ok(table
        .get(&category)
        .or_else(|| table.get("other"))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// The derived-annotation locale keys from the manifest: the
/// annotations-derived/<locale>.json artifacts (the family manifest
/// excluded).
fn derived_annotation_locale_keys(state: &mut State) -> Result<Vec<String>, FluentError> {
    let manifest = manifest(state)?;
    let mut keys: Vec<String> = manifest
        .artifacts
        .keys()
        .filter_map(|path| path.strip_prefix("annotations-derived/"))
        .filter_map(|rest| rest.strip_suffix(".json"))
        .filter(|key| *key != "manifest")
        .map(str::to_string)
        .collect();
    keys.sort();
    Ok(keys)
}

/// The derived emoji annotation record for one emoji
/// (rhoella/rhoella#251): the {"default": [...], "tts": [...]} record
/// over the derived-annotation maps with the per-key ladder fallback.
/// None when no candidate carries the key.
pub fn emoji_derived_annotation(emoji: &str, locale: &str) -> Result<Option<Value>, FluentError> {
    let mut guard = state();
    let keys = derived_annotation_locale_keys(&mut guard)?;
    let normalized = locale.replace('_', "-");
    let mut parts: Vec<&str> = normalized.split('-').collect();
    while !parts.is_empty() {
        let candidate = parts.join("-");
        if keys.iter().any(|key| key == &candidate) {
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(map) = baked_annotation_map(&mut guard, "annotations-derived", &candidate)? {
                if let Some(record) = map.get(emoji) {
                    return Ok(Some(record));
                }
                parts.pop();
                continue;
            }
            let path = format!("annotations-derived/{candidate}.json");
            let artifact = ensure_artifact(&mut guard, &path)?;
            let map = artifact
                .get("annotations")
                .and_then(Value::as_object)
                .expect("annotations-derived/<locale>.json carries annotations");
            if let Some(record) = map.get(emoji) {
                return Ok(Some(record.clone()));
            }
        }
        parts.pop();
    }
    Ok(None)
}

/// The derived emoji annotation map for a locale (rhoella/rhoella#251):
/// the locale's annotations-derived map through the subtag ladder.
/// None for a locale the package lacks.
pub fn emoji_derived_annotations(locale: &str) -> Result<Option<Value>, FluentError> {
    let mut guard = state();
    let keys = derived_annotation_locale_keys(&mut guard)?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(map) = baked_annotation_map(&mut guard, "annotations-derived", &key)? {
        return Ok(Some(map.to_value()));
    }
    let artifact = ensure_artifact(&mut guard, &format!("annotations-derived/{key}.json"))?;
    Ok(artifact.get("annotations").cloned())
}

/// The currency fraction metadata for a code (rhoella/rhoella#193): the
/// resolved record — digits, rounding, cash_digits, cash_rounding —
/// from the global currency-fractions.json table. A code the table does
/// not list falls to the default record (TR35: a currency absent from
/// the fractions list takes the defaults); never None.
pub fn currency_fraction(code: &str) -> Result<Value, FluentError> {
    let artifact = load_artifact("currency-fractions.json")?;
    let fractions = artifact
        .get("fractions")
        .and_then(Value::as_object)
        .expect("currency-fractions.json carries fractions");
    if let Some(record) = fractions.get(code) {
        return Ok(record.clone());
    }
    Ok(artifact
        .get("default")
        .cloned()
        .expect("currency-fractions.json carries a default"))
}

/// The calendar preference list for a locale (rhoella/rhoella#196): the
/// territory's ordered list of commonly used CLDR calendars (region
/// resolution: explicit region subtag -> likelySubtags region -> 001),
/// through the locale ladder. None for a locale the package lacks.
pub fn calendar_preference(locale: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("calendar-preferences.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("calendar-preferences.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .cloned())
}

/// The hour-cycle preference record for a locale (rhoella/rhoella#196):
/// {"preferred": …, "allowed": […]} from the global time-data.json map
/// through the locale ladder. None for a locale the package lacks.
pub fn time_data(locale: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("time-data.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("time-data.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .cloned())
}

/// The day-period rule tables for a locale (rhoella/rhoella#199): the
/// {"format": …, "selection": …} record from the global
/// day-period-rules.json map through the locale ladder. None for a
/// locale the package lacks.
pub fn day_period_rules(locale: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("day-period-rules.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("day-period-rules.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .cloned())
}

/// A "HH:MM" 24-hour time in minutes since 00:00; "24:00" (1440) is
/// allowed for the `before` bound only.
fn day_period_minutes(time: &str, allow_24: bool) -> Result<u32, FluentError> {
    let bytes = time.as_bytes();
    let shape = bytes.len() == 5
        && bytes[2] == b':'
        && bytes[..2].iter().all(u8::is_ascii_digit)
        && bytes[3..].iter().all(u8::is_ascii_digit);
    if shape {
        let hour = time[..2].parse::<u32>().unwrap();
        let minute = time[3..].parse::<u32>().unwrap();
        if minute <= 59 && (hour <= 23 || (allow_24 && hour == 24 && minute == 0)) {
            return Ok(hour * 60 + minute);
        }
    }
    Err(cldr_error(format!(
        "invalid time {time:?} (HH:MM, 00:00-23:59)"
    )))
}

/// The day period for a time of day (rhoella/rhoella#199): a "HH:MM"
/// 24-hour time mapped through the locale's rule table — the fixed `at`
/// points first, then the covering `from`/`before` interval
/// (midnight-spanning allowed); a locale without a rule table (or an
/// unknown locale) takes the TR35 fallback: am before 12:00, pm from
/// 12:00. `rule_type` selects "format" (the default) or "selection"; an
/// unknown type or a malformed time is a loud CldrError.
pub fn day_period(time: &str, locale: &str, rule_type: &str) -> Result<String, FluentError> {
    if rule_type != "format" && rule_type != "selection" {
        return Err(cldr_error(format!(
            "unknown day period rule type {rule_type:?} (format, selection)"
        )));
    }
    let minutes = day_period_minutes(time, false)?;
    let rules = day_period_rules(locale)?;
    let table = rules
        .as_ref()
        .and_then(|record| record.get(rule_type))
        .and_then(Value::as_object);
    let fallback = || {
        if minutes < 720 {
            "am".to_string()
        } else {
            "pm".to_string()
        }
    };
    let Some(table) = table else {
        return Ok(fallback());
    };
    for (name, rule) in table {
        if let Some(at) = rule.get("at").and_then(Value::as_str) {
            if day_period_minutes(at, false)? == minutes {
                return Ok(name.clone());
            }
        }
    }
    for (name, rule) in table {
        let (Some(from), Some(before)) = (
            rule.get("from").and_then(Value::as_str),
            rule.get("before").and_then(Value::as_str),
        ) else {
            continue;
        };
        let from = day_period_minutes(from, false)?;
        let before = day_period_minutes(before, true)?;
        let hit = if before > from {
            minutes >= from && minutes < before
        } else {
            minutes >= from || minutes < before
        };
        if hit {
            return Ok(name.clone());
        }
    }
    Ok(fallback())
}

/// The unit preference categories the package bakes (rhoella/rhoella#202).
pub const UNIT_PREFERENCE_CATEGORIES: [&str; 15] = [
    "area",
    "concentration",
    "consumption",
    "duration",
    "energy",
    "force",
    "length",
    "mass",
    "mass-density",
    "power",
    "pressure",
    "speed",
    "temperature",
    "volume",
    "year-duration",
];

/// The territory unit preference record for a locale (rhoella/rhoella#202):
/// category -> usage -> ranked unit list, from the global
/// unit-preferences.json map through the locale ladder. None for a locale
/// the package lacks.
pub fn unit_preferences(locale: &str) -> Result<Option<Value>, FluentError> {
    let mut guard = state();
    let artifact = ensure_artifact(&mut guard, "unit-preferences.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("unit-preferences.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .cloned())
}

/// The ranked unit list for a category and usage (rhoella/rhoella#202): a
/// usage name the record lacks is truncated at its last dash until a known
/// usage or "default" (TR35). An unknown category is a loud CldrError.
pub fn unit_preference(
    category: &str,
    locale: &str,
    usage: &str,
) -> Result<Option<Value>, FluentError> {
    if !UNIT_PREFERENCE_CATEGORIES.contains(&category) {
        return Err(cldr_error(format!(
            "unknown unit category {category:?} ({})",
            UNIT_PREFERENCE_CATEGORIES.join(", ")
        )));
    }
    let Some(record) = unit_preferences(locale)? else {
        return Ok(None);
    };
    let Some(usages) = record.get(category).and_then(Value::as_object) else {
        return Ok(None);
    };
    Ok(unit_preference_usage(usages, usage).cloned())
}

fn unit_preference_usage<'a>(
    usages: &'a serde_json::Map<String, Value>,
    usage: &str,
) -> Option<&'a Value> {
    let mut name = usage;
    while name != "default" {
        if let Some(list) = usages.get(name) {
            return Some(list);
        }
        name = match name.rfind('-') {
            Some(dash) => &name[..dash],
            None => "default",
        };
    }
    usages.get("default")
}

/// The CLDR parent of a locale (rhoella/rhoella#206): the explicit
/// parentLocale override when the package carries one (en-AU -> en-001,
/// zh-Hant-MO -> zh-Hant-HK, hi-Latn -> en-IN), else the nonlikelyScript
/// rule (a lang-script locale whose script is not the language's likely
/// script has the root parent und), else the default truncation (the last
/// subtag removed; a single-subtag locale's parent is und). Always a
/// string.
pub fn parent_locale(locale: &str) -> Result<String, FluentError> {
    let mut guard = state();
    let artifact = ensure_artifact(&mut guard, "parent-locales.json")?;
    let id = locale.replace('_', "-");
    if let Some(parent) = artifact
        .get("parent_locales")
        .and_then(Value::as_object)
        .and_then(|parents| parents.get(&id))
        .and_then(Value::as_str)
    {
        return Ok(parent.to_string());
    }
    let root = artifact
        .get("nonlikely_script")
        .and_then(Value::as_str)
        .expect("parent-locales.json carries nonlikely_script");
    let parts: Vec<&str> = id.split('-').collect();
    if parts.len() == 2
        && parts[1].len() == 4
        && parts[1].chars().all(|c| c.is_ascii_alphabetic())
    {
        if let Some(likely) = artifact
            .get("likely_scripts")
            .and_then(Value::as_object)
            .and_then(|scripts| scripts.get(parts[0]))
            .and_then(Value::as_str)
        {
            if !likely.eq_ignore_ascii_case(parts[1]) {
                return Ok(root.to_string());
            }
        }
    }
    if parts.len() <= 1 {
        return Ok(root.to_string());
    }
    Ok(parts[..parts.len() - 1].join("-"))
}

/// The collation-component parent override of a locale
/// (rhoella/rhoella#206): yue -> zh-Hant, yue-CN -> zh-Hans, ... None
/// when the locale has no override.
pub fn collation_parent(locale: &str) -> Result<Option<String>, FluentError> {
    let mut guard = state();
    let artifact = ensure_artifact(&mut guard, "parent-locales.json")?;
    let id = locale.replace('_', "-");
    Ok(artifact
        .get("collations")
        .and_then(Value::as_object)
        .and_then(|table| table.get(&id))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// The CLDR likely subtags for a locale (rhoella/rhoella#209): TR35's Add
/// Likely Subtags — the most likely full lang-Script-Region form
/// (zh-TW -> zh-Hant-TW, und-Arab-AF -> fa-Arab-AF, en-ZZ ->
/// en-Latn-US). None when no lookup entry matches.
pub fn maximize_locale(locale: &str) -> Result<Option<String>, FluentError> {
    let mut guard = state();
    let artifact = ensure_artifact(&mut guard, "likely-subtags.json")?;
    let table = artifact
        .get("likely_subtags")
        .and_then(Value::as_object)
        .expect("likely-subtags.json carries likely_subtags");
    Ok(maximize_locale_in(table, locale))
}

/// The CLDR likely subtags minimized (rhoella/rhoella#209): TR35's Remove
/// Likely Subtags — the shortest trial (language, then language-region,
/// then language-script; favor "script" flips the last two) that
/// maximizes back to the locale's maximum. An unknown favor is a loud
/// CldrError; None when the locale has no likely entry.
pub fn minimize_locale(locale: &str, favor: &str) -> Result<Option<String>, FluentError> {
    if favor != "region" && favor != "script" {
        return Err(cldr_error(format!(
            "unknown minimize favor {favor:?} (region, script)"
        )));
    }
    let mut guard = state();
    let artifact = ensure_artifact(&mut guard, "likely-subtags.json")?;
    let table = artifact
        .get("likely_subtags")
        .and_then(Value::as_object)
        .expect("likely-subtags.json carries likely_subtags");
    let Some(maximum) = maximize_locale_in(table, locale) else {
        return Ok(None);
    };
    let parts: Vec<&str> = maximum.split('-').collect();
    let (language, script, region) = (parts[0], parts[1], parts[2]);
    let region_trial = format!("{language}-{region}");
    let script_trial = format!("{language}-{script}");
    let trials: Vec<String> = if favor == "script" {
        vec![language.to_string(), script_trial, region_trial]
    } else {
        vec![language.to_string(), region_trial, script_trial]
    };
    for trial in trials {
        if maximize_locale_in(table, &trial).as_deref() == Some(maximum.as_str()) {
            return Ok(Some(trial));
        }
    }
    Ok(Some(maximum))
}

fn maximize_locale_in(
    table: &serde_json::Map<String, Value>,
    locale: &str,
) -> Option<String> {
    let (language, script, region) = parse_locale_id(locale);
    if language.is_empty() {
        return None;
    }
    if language != "und" && script.is_some() && region.is_some() {
        let out_script = script.as_deref().expect("script checked");
        let out_region = region.as_deref().expect("region checked");
        return Some(format!("{language}-{out_script}-{out_region}"));
    }
    let mut keys: Vec<String> = Vec::new();
    if let (Some(s), Some(r)) = (script.as_deref(), region.as_deref()) {
        keys.push(format!("{language}-{s}-{r}"));
    }
    if let Some(s) = script.as_deref() {
        keys.push(format!("{language}-{s}"));
    }
    if let Some(r) = region.as_deref() {
        keys.push(format!("{language}-{r}"));
    }
    keys.push(language.clone());
    let matched = keys
        .iter()
        .find_map(|key| table.get(key).and_then(Value::as_str))?;
    let parts: Vec<&str> = matched.split('-').collect();
    let (m_language, m_script, m_region) = (parts[0], parts[1], parts[2]);
    let out_language = if language == "und" {
        m_language
    } else {
        language.as_str()
    };
    let out_script = script.as_deref().unwrap_or(m_script);
    let out_region = region.as_deref().unwrap_or(m_region);
    Some(format!("{out_language}-{out_script}-{out_region}"))
}

fn parse_locale_id(locale: &str) -> (String, Option<String>, Option<String>) {
    let normalized = locale.replace('_', "-");
    let mut parts = normalized.split('-');
    let language = parts.next().unwrap_or("").to_ascii_lowercase();
    let mut script: Option<String> = None;
    let mut region: Option<String> = None;
    for part in parts {
        if script.is_none() && part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic()) {
            let lower = part.to_ascii_lowercase();
            let mut chars = lower.chars();
            let first = chars.next().expect("four letters").to_ascii_uppercase();
            script = Some(format!("{first}{}", chars.as_str()));
        } else if region.is_none()
            && ((part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()))
                || (part.len() == 3 && part.chars().all(|c| c.is_ascii_digit())))
        {
            region = Some(part.to_ascii_uppercase());
        }
    }
    if script.as_deref() == Some("Zzzz") {
        script = None;
    }
    if region.as_deref() == Some("ZZ") {
        region = None;
    }
    (language, script, region)
}

/// The calendar ids the package bakes (rhoella/rhoella#169):
/// gregorian plus the sixteen non-gregorian CLDR calendars.
pub const CALENDARS: [&str; 17] = [
    "gregorian",
    "buddhist",
    "chinese",
    "coptic",
    "dangi",
    "ethiopic",
    "ethiopic-amete-alem",
    "hebrew",
    "indian",
    "islamic",
    "islamic-civil",
    "islamic-rgsa",
    "islamic-tbla",
    "islamic-umalqura",
    "japanese",
    "persian",
    "roc",
];

/// The gregorian calendar symbol tables for a locale (months, days,
/// dayPeriods, quarters, eras — wide/abbreviated contexts, CLDR keys).
pub fn calendar_symbols(locale: &str) -> Result<Option<Value>, FluentError> {
    calendar_symbols_in(locale, "gregorian")
}

/// The symbol tables for a CLDR calendar in a locale (rhoella/rhoella#169):
/// months, days, dayPeriods, quarters, eras — gregorian or one of the
/// sixteen non-gregorian calendars. None for a locale the package lacks;
/// an unknown calendar name is a loud CldrError.
pub fn calendar_symbols_in(locale: &str, calendar: &str) -> Result<Option<Value>, FluentError> {
    if !CALENDARS.contains(&calendar) {
        return Err(cldr_error(format!(
            "unknown calendar {calendar:?} ({})",
            CALENDARS.join(", ")
        )));
    }
    let keys = artifact_locale_keys("calendars")?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    artifact_subtree(&format!("calendars/{key}.json"), &[calendar])
}

/// The per-locale CLDR delimiters (rhoella-cldr >= 0.2.7, rhoella#93):
/// quotation_start/end and alternate_quotation_start/end — the
/// punctuation profiles' quotes basis. None for locales the package
/// lacks (the fallback law, like plurals and number symbols).
pub fn delimiters(locale: &str) -> Result<Option<Value>, FluentError> {
    let keys = artifact_locale_keys("delimiters")?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("delimiters/{key}.json"))?;
    Ok(artifact.get("delimiters").cloned())
}

/// The baked listPattern tables ({locale => {"types" => …}}) — the
/// catalog-addressable data surface behind [`list`].
pub fn list_patterns() -> Result<Value, FluentError> {
    Ok(load_artifact("list-patterns.json")?
        .get("locales")
        .cloned()
        .unwrap_or(Value::Null))
}

/// The number-symbol record for a locale (rhoella-cldr#1): the
/// decimal/group/plus/minus/percent signs, minimumGroupingDigits and
/// the decimal pattern — the per-locale symbol set number formatting
/// needs (the plurimath surface). `None` for locales the package
/// lacks (the fallback law, like plurals).
pub fn number_symbols(locale: &str) -> Result<Option<Value>, FluentError> {
    let mut state = state();
    let artifact = ensure_artifact(&mut state, "number-symbols.json")?;
    let Some(records) = artifact.get("locales").and_then(Value::as_object) else {
        return Ok(None);
    };
    let available: Vec<String> = records.keys().cloned().collect();
    let Some(key) = resolve(locale, &available) else {
        return Ok(None);
    };
    Ok(records.get(&key).cloned())
}

/// The number config for a locale (rhoella#35 — the one number surface
/// the engine keeps; numbers render in plurimath): the record above with
/// the decimal pattern under "patterns" and the grouping sizes read off
/// it — primary is the rightmost group, secondary the one before it when
/// it is a fixed size ("#,##,##0.###" → 3 / 2; "#,##0.###" → 3 / null) —
/// and minimumGroupingDigits as an integer. `None` for locales the
/// package lacks.
pub fn number_format(locale: &str) -> Result<Option<Value>, FluentError> {
    let Some(record) = number_symbols(locale)? else {
        return Ok(None);
    };
    let pattern = record
        .get("decimal_pattern")
        .and_then(Value::as_str)
        .map(str::to_string);
    let minimum = record.get("minimum_grouping_digits").and_then(|value| {
        value
            .as_str()
            .and_then(|text| text.parse::<i64>().ok())
            .or_else(|| value.as_i64())
    });
    let Value::Object(object) = record else {
        return Ok(Some(record));
    };
    let mut object = object;
    let percent = object.remove("percent_pattern");
    let currency = object.remove("currency_pattern");
    object.remove("decimal_pattern");
    if let Some(minimum) = minimum {
        object.insert("minimum_grouping_digits".to_string(), Value::from(minimum));
    }
    object.insert(
        "patterns".to_string(),
        serde_json::json!({
            "decimal": pattern,
            "percent": percent,
            "currency": currency,
        }),
    );
    object.insert(
        "grouping".to_string(),
        grouping_sizes(pattern.as_deref().unwrap_or("")),
    );
    Ok(Some(Value::Object(object)))
}

fn grouping_sizes(pattern: &str) -> Value {
    let integer = pattern.split('.').next().unwrap_or("");
    let runs: Vec<usize> = integer
        .split(',')
        .map(|run| run.chars().filter(|c| *c == '#' || *c == '0').count())
        .collect();
    let secondary = match runs.len() {
        n if n > 1 && runs[n - 2] > 1 => Some(runs[n - 2]),
        _ => None,
    };
    serde_json::json!({ "primary": runs.last().copied(), "secondary": secondary })
}

/// The remaining number config for a locale (rhoella/rhoella#436): the
/// scientific format pattern, the rational (fraction) patterns and the
/// misc patterns (approximately / atLeast / atMost / range) — beside the
/// decimal/percent/currency patterns of `number_symbols`. None for
/// locales the package lacks.
pub fn number_patterns(locale: &str) -> Result<Option<Value>, FluentError> {
    let artifact = load_artifact("number-patterns.json")?;
    let table = artifact
        .get("locales")
        .and_then(Value::as_object)
        .expect("number-patterns.json carries locales");
    let keys: Vec<String> = table.keys().cloned().collect();
    Ok(resolve(locale, &keys)
        .and_then(|key| table.get(&key))
        .cloned())
}


/// The compiled list patterns for one (locale, conjunction, style)
/// combination (rhoella-rs#143): the five pattern slots the composition
/// reads, each resolved through the CLDR fallback chain once:
///   start       = types["start"]            | "{0}, {1}"
///   middle_join = types["middle"]           | "{0}, {1}"   (>2 items)
///   middle_pair = types["middle"] | start   | "{0}, {1}"   (2-item tail)
///   end         = types["end"] | middle     | "{0}, {1}"
///   two         = types["2"] | start        | "{0}, {1}"
struct ListPatterns {
    start: String,
    middle_join: String,
    middle_pair: String,
    end: String,
    two: String,
    /// Precomputed at load: every pattern's braces are exactly `{0}` /
    /// `{1}` placeholders (the single-buffer composer's precondition).
    clean: bool,
    /// The clean patterns compiled at load into literal/placeholder
    /// steps (rhoella-rs#175): the hot composer walks these instead of
    /// scanning each pattern for `{` on every call. None when a
    /// pattern is not clean (the legacy path answers).
    plans: Option<Box<ListPlans>>,
}

/// One clean list pattern as an ordered step list: literals and the
/// `{0}` / `{1}` placeholders (compiled once per locale, cached in the
/// Context like the patterns themselves).
struct ListPlan {
    steps: Vec<ListStep>,
}

enum ListStep {
    Literal(String),
    Zero,
    One,
}

struct ListPlans {
    start: ListPlan,
    middle_join: ListPlan,
    middle_pair: ListPlan,
    end: ListPlan,
    two: ListPlan,
}

/// Compiles a clean pattern (only literals and `{0}` / `{1}`) into its
/// step list.
fn compile_list_plan(pattern: &str) -> ListPlan {
    let mut steps: Vec<ListStep> = Vec::new();
    let bytes = pattern.as_bytes();
    let mut literal_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if i > literal_start {
                steps.push(ListStep::Literal(pattern[literal_start..i].to_string()));
            }
            if pattern[i..].starts_with("{0}") {
                steps.push(ListStep::Zero);
            } else {
                steps.push(ListStep::One);
            }
            i += 3;
            literal_start = i;
        } else {
            i += 1;
        }
    }
    if literal_start < bytes.len() {
        steps.push(ListStep::Literal(pattern[literal_start..].to_string()));
    }
    ListPlan { steps }
}

impl ListPatterns {
    /// The pattern slots out of one list-type table (the style variant
    /// first, the base type when the style variant is absent).
    fn from_types(
        types: &Value,
        list_type: &str,
        base_type: &str,
        style: &str,
    ) -> Option<ListPatterns> {
        let patterns = types
            .get(list_type)
            .or_else(|| {
                if style == "standard" {
                    None
                } else {
                    types.get(base_type)
                }
            })
            .and_then(Value::as_object)?;
        let slot = |level: &str| patterns.get(level).and_then(Value::as_str);
        let start = slot("start");
        let middle = slot("middle");
        let end = slot("end");
        let two = slot("2");
        const FALLBACK: &str = "{0}, {1}";
        let start_opt = start;
        let start = start.unwrap_or(FALLBACK);
        let middle_join = middle.unwrap_or(FALLBACK);
        let middle_pair = middle.or(start_opt).unwrap_or(FALLBACK);
        let end = end.or(middle).unwrap_or(FALLBACK);
        let two = two.or(start_opt).unwrap_or(FALLBACK);
        Some(ListPatterns::new(
            start.to_string(),
            middle_join.to_string(),
            middle_pair.to_string(),
            end.to_string(),
            two.to_string(),
        ))
    }

    /// Builds the pattern record, compiling the step plans when every
    /// pattern is clean.
    fn new(
        start: String,
        middle_join: String,
        middle_pair: String,
        end: String,
        two: String,
    ) -> ListPatterns {
        let clean = [&start, &middle_join, &middle_pair, &end, &two]
            .iter()
            .all(|pattern| pattern_braces_clean(pattern));
        let plans = if clean {
            Some(Box::new(ListPlans {
                start: compile_list_plan(&start),
                middle_join: compile_list_plan(&middle_join),
                middle_pair: compile_list_plan(&middle_pair),
                end: compile_list_plan(&end),
                two: compile_list_plan(&two),
            }))
        } else {
            None
        };
        ListPatterns {
            start,
            middle_join,
            middle_pair,
            end,
            two,
            clean,
            plans,
        }
    }

    fn for_level(&self, level: &str) -> &str {
        match level {
            "2" => &self.two,
            "start" => &self.start,
            "middle" => &self.middle_pair,
            _ => &self.end,
        }
    }
}

/// Resolves the locale's list patterns out of the sealed artifact (the
/// caller holds the state lock; the subtag ladder through `resolve`).
fn list_patterns_in(
    state: &mut State,
    locale: &str,
    base_type: &str,
    style: &str,
) -> Result<Option<std::sync::Arc<ListPatterns>>, FluentError> {
    // The width variants refine the conjunction's base type (en
    // standard-short: "{0}, & {1}"); a locale that lacks the variant
    // falls to the base type, then to the bare ", " join.
    let list_type = if style == "standard" {
        base_type.to_string()
    } else {
        format!("{base_type}-{style}")
    };
    ensure_artifact(state, "list-patterns.json")?;
    let artifact = state
        .data
        .artifacts
        .get("list-patterns.json")
        .expect("list-patterns.json loaded above");
    let Some(locales) = artifact.get("locales").and_then(Value::as_object) else {
        return Ok(None);
    };
    let keys: Vec<String> = locales.keys().cloned().collect();
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let Some(types) = locales.get(&key).and_then(|table| table.get("types")) else {
        return Ok(None);
    };
    Ok(ListPatterns::from_types(types, &list_type, base_type, style)
        .map(std::sync::Arc::new))
}

/// Join already-localized items with the locale's listPattern
/// (start/middle/end/"2" composition). Locales or types the package
/// lacks fall back to the bare ", " join — the same fallback law as
/// plurals. The compiled patterns are cached per requested locale in
/// the Context layer (rhoella-rs#143): a repeat call is one Fx-hashed
/// lookup and the composition — no artifact read, manifest scan or
/// locale-key resolution per call.
pub fn list(items: &[&str], locale: &str, conj: &str, style: &str) -> Result<String, FluentError> {
    // One scan per table and the cache slot falls out of the two
    // indices (rhoella-rs#175); the style is validated first, as before.
    let Some(style_index) = LIST_STYLES.iter().position(|name| *name == style) else {
        return Err(cldr_error(format!(
            "unknown list style {style:?} (standard, short, narrow)"
        )));
    };
    let Some(conj_index) = LIST_TYPES.iter().position(|(name, _)| *name == conj) else {
        return Err(cldr_error(format!("unknown list conjunction {conj:?}")));
    };
    let base_type = LIST_TYPES[conj_index].1;
    let slot = conj_index * LIST_STYLES.len() + style_index;
    let mut guard = state();
    match guard
        .context
        .list_patterns
        .get(locale)
        .and_then(|slots| slots.0[slot].as_ref())
    {
        // The cached patterns are borrowed straight out of the Context
        // (no Arc clone) and composed under the guard — compose_list
        // never re-enters the loader (rhoella-rs#163).
        Some(Some(cached)) => return Ok(compose_list(items, cached)),
        Some(None) => return Ok(items.join(", ")),
        None => {}
    }
    let computed = list_patterns_in(&mut guard, locale, base_type, style)?;
    let cacheable = locale.len() <= MAX_CACHE_KEY_LEN
        && (guard.context.list_patterns.contains_key(locale)
            || guard.context.list_patterns.len() < MAX_LOCALE_CACHE_KEYS);
    let answer = match &computed {
        Some(patterns) => compose_list(items, patterns),
        None => items.join(", "),
    };
    if cacheable {
        let slots = guard
            .context
            .list_patterns
            .entry(locale.to_string())
            .or_default();
        slots.0[slot] = Some(computed);
    }
    Ok(answer)
}

/// ListPattern composition (CLDR): two items use the "2" pair
/// (falling back to start); more items nest end, then middle, with
/// start at the head.
fn compose_list(items: &[&str], patterns: &ListPatterns) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].to_string(),
        _ if patterns.clean => {
            // One pass over the items: the size estimate and the brace
            // scan (the single-buffer composer's precondition).
            let mut estimate = 2 * (patterns.end.len() + patterns.start.len()) + 4;
            let mut clean_items = true;
            for item in items {
                estimate += item.len();
                if clean_items
                    && item
                        .as_bytes()
                        .iter()
                        .any(|&byte| byte == b'{' || byte == b'}')
                {
                    clean_items = false;
                }
            }
            if clean_items {
                let mut out = String::with_capacity(estimate);
                let level = if items.len() == 2 { "2" } else { "end" };
                match &patterns.plans {
                    Some(plans) => write_list_plan(&mut out, items, plans, level),
                    None => write_list_level(&mut out, items, patterns, level),
                }
                out
            } else {
                build_list_level(items, patterns, if items.len() == 2 { "2" } else { "end" })
            }
        }
        _ => build_list_level(items, patterns, if items.len() == 2 { "2" } else { "end" }),
    }
}

/// True when a pattern's braces are exactly `{0}` / `{1}` placeholders
/// (no stray brace text the sequential `replace` chain would treat
/// differently) — the single-buffer composer's precondition.
fn pattern_braces_clean(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                if pattern[i..].starts_with("{0}") || pattern[i..].starts_with("{1}") {
                    i += 3;
                } else {
                    return false;
                }
            }
            b'}' => return false,
            _ => i += 1,
        }
    }
    true
}

/// The step-plan composer (rhoella-rs#175): the same recursive
/// composition as `write_list_level`, over the patterns compiled at
/// load — no per-call pattern scan.
fn write_list_plan(out: &mut String, items: &[&str], plans: &ListPlans, level: &str) {
    if items.len() == 2 {
        let plan = match level {
            "2" => &plans.two,
            "start" => &plans.start,
            "middle" => &plans.middle_pair,
            _ => &plans.end,
        };
        let (first, second) = (items[0], items[1]);
        for step in &plan.steps {
            match step {
                ListStep::Literal(text) => out.push_str(text),
                ListStep::Zero => out.push_str(first),
                ListStep::One => out.push_str(second),
            }
        }
        return;
    }
    let head_level = if items.len() == 3 { "start" } else { "middle" };
    let plan = match level {
        "start" => &plans.start,
        "middle" => &plans.middle_join,
        _ => &plans.end,
    };
    let head = &items[..items.len() - 1];
    let last = items[items.len() - 1];
    for step in &plan.steps {
        match step {
            ListStep::Literal(text) => out.push_str(text),
            ListStep::Zero => write_list_plan(out, head, plans, head_level),
            ListStep::One => out.push_str(last),
        }
    }
}

/// Writes the nested composition of `items` straight into `out` (one
/// buffer for the whole list, rhoella-rs#163): the caller has checked
/// the patterns are clean and the items carry no braces.
fn write_list_level(out: &mut String, items: &[&str], patterns: &ListPatterns, level: &str) {
    let mut rest;
    if items.len() == 2 {
        rest = patterns.for_level(level);
        let (first, second) = (items[0], items[1]);
        while let Some(at) = rest.find('{') {
            out.push_str(&rest[..at]);
            let tail = &rest[at..];
            if tail.starts_with("{0}") {
                out.push_str(first);
                rest = &tail[3..];
            } else if tail.starts_with("{1}") {
                out.push_str(second);
                rest = &tail[3..];
            } else {
                out.push('{');
                rest = &tail[1..];
            }
        }
        out.push_str(rest);
        return;
    }
    let head_level = if items.len() == 3 { "start" } else { "middle" };
    rest = match level {
        "start" => &patterns.start,
        "middle" => &patterns.middle_join,
        _ => &patterns.end,
    };
    let head = &items[..items.len() - 1];
    let last = items[items.len() - 1];
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("{0}") {
            write_list_level(out, head, patterns, head_level);
            rest = &tail[3..];
        } else if tail.starts_with("{1}") {
            out.push_str(last);
            rest = &tail[3..];
        } else {
            out.push('{');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
}

fn build_list_level(items: &[&str], patterns: &ListPatterns, level: &str) -> String {
    if items.len() == 2 {
        return format_pair(items[0], items[1], patterns.for_level(level));
    }
    let head = build_list_level(
        &items[..items.len() - 1],
        patterns,
        if items.len() == 3 { "start" } else { "middle" },
    );
    let join = match level {
        "start" => &patterns.start,
        "middle" => &patterns.middle_join,
        _ => &patterns.end,
    };
    format_pair(&head, items[items.len() - 1], join)
}

fn format_pair(first: &str, second: &str, pattern: &str) -> String {
    // The common case: `first` carries no "{1}", so one pass over the
    // pattern substitutes {0} and {1} exactly like the sequential
    // replaces (a "{1}" inside `first` would be substituted by the
    // second replace — that quirk stays on the slow path).
    if first.contains("{1}") {
        return pattern.replace("{0}", first).replace("{1}", second);
    }
    let mut out = String::with_capacity(pattern.len() + first.len() + second.len());
    let mut rest = pattern;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("{0}") {
            out.push_str(first);
            rest = &tail[3..];
        } else if tail.starts_with("{1}") {
            out.push_str(second);
            rest = &tail[3..];
        } else {
            out.push('{');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// RBNF rendering through the baked rules: the surface names map to
/// the artifact's roles ("SpelloutRules/spellout-cardinal" paths —
/// the bake resolved the citation ruleset per locale); any other name
/// is looked up explicitly across OrdinalRules then SpelloutRules by
/// CLDR name (leading % prefixes stripped).
fn format_rbnf(
    number: i128,
    locale: &str,
    ruleset: &str,
    role: &str,
) -> Result<String, FluentError> {
    let artifact = rbnf(locale)?.ok_or_else(|| cldr_error(no_locale_message(locale, "rbnf")))?;
    let path = roles_and_groups(&artifact, ruleset, role)?;
    let (group_name, set_name) = path.split_once('/').expect("a role path");
    let cache_key = format!("{locale}/{group_name}");
    // The group is cached across calls; it leaves the state map for
    // the render (the plural substitutions re-enter the loader, so
    // the state mutex must stay free) and returns afterwards.
    {
        let mut state = state();
        if !state.context.groups.contains_key(&cache_key) {
            let group_data = artifact
                .get(group_name)
                .and_then(|value| value.as_object())
                .ok_or_else(|| {
                    cldr_error(format!("the artifact lacks the {group_name:?} group"))
                })?;
            let group = Group::new(group_data, locale)?;
            state.context.groups.insert(cache_key.clone(), group);
        }
    }
    let mut group = state().context.groups.remove(&cache_key).expect("inserted above");
    let rendered = group.format_number(number, set_name);
    state().context.groups.insert(cache_key, group);
    rendered
}

fn format_rbnf_decimal(
    number: &str,
    locale: &str,
    ruleset: &str,
    role: &str,
) -> Result<String, FluentError> {
    let artifact = rbnf(locale)?.ok_or_else(|| cldr_error(no_locale_message(locale, "rbnf")))?;
    let path = roles_and_groups(&artifact, ruleset, role)?;
    let (group_name, set_name) = path.split_once('/').expect("a role path");
    let cache_key = format!("{locale}/{group_name}");
    {
        let mut state = state();
        if !state.context.groups.contains_key(&cache_key) {
            let group_data = artifact
                .get(group_name)
                .and_then(|value| value.as_object())
                .ok_or_else(|| {
                    cldr_error(format!("the artifact lacks the {group_name:?} group"))
                })?;
            let group = Group::new(group_data, locale)?;
            state.context.groups.insert(cache_key.clone(), group);
        }
    }
    let mut group = state().context.groups.remove(&cache_key).expect("inserted above");
    let rendered = group.format_decimal(number, set_name);
    state().context.groups.insert(cache_key, group);
    rendered
}

fn roles_and_groups(artifact: &Value, ruleset: &str, role: &str) -> Result<String, FluentError> {
    if let Some(roles) = artifact.get("roles").and_then(|value| value.as_object()) {
        if ruleset == format!("spellout-{role}") {
            if let Some(resolved) = roles.get(role).and_then(|value| value.as_str()) {
                return Ok(resolved.to_string());
            }
        }
    }
    for group_name in ["OrdinalRules", "SpelloutRules"] {
        if let Some(group) = artifact.get(group_name).and_then(|value| value.as_object()) {
            for key in group.keys() {
                if strip_double_prefix(key) == ruleset {
                    return Ok(format!("{group_name}/{key}"));
                }
            }
        }
    }
    let roles = artifact.get("roles").cloned().unwrap_or(Value::Null);
    Err(cldr_error(format!(
        "ruleset {ruleset:?} not found for this locale (roles: {roles})"
    )))
}

fn strip_double_prefix(key: &str) -> &str {
    let mut text = key;
    if let Some(rest) = text.strip_prefix('%') {
        text = rest;
        if let Some(rest) = text.strip_prefix('%') {
            text = rest;
        }
    }
    text
}

fn no_locale_message(locale: &str, kind: &str) -> String {
    let carries = locales()
        .map(|locales| locales.join(", "))
        .unwrap_or_else(|_| "the package locales".to_string());
    format!(
        "no baked {kind} data for locale {locale:?} (package carries: \
         {carries}; extend LOCALES in tools/bake_cldr.rb and re-bake)"
    )
}

/// The raw rbnf artifact for a locale: roles + the full
/// SpelloutRules/OrdinalRules groups.
pub fn rbnf(locale: &str) -> Result<Option<Value>, FluentError> {
    let keys = artifact_locale_keys("rbnf")?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    Ok(Some(load_artifact(&format!("rbnf/{key}.json"))?))
}

// -- collation (rhoella#27): the UTS#10 comparator over the sealed
//    root table; the seal-verified artifact parses once and serves
//    shared ---------------------------------------------------------------

fn collation_table() -> Result<std::sync::Arc<crate::collation::Collation>, FluentError> {
    {
        let state = state();
        if let Some(cached) = &state.context.collation {
            return Ok(cached.clone());
        }
    }
    // The baked root (collation/root.bin, rhoella#398) when the package
    // carries one; the JSON path otherwise (and on the wasm leg).
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(table) = baked_collation()? {
        state().context.collation = Some(table.clone());
        return Ok(table);
    }
    let value = load_artifact("collation/root.json")?;
    let root: crate::collation::RootData = serde_json::from_value(value)
        .map_err(|error| cldr_error(format!("malformed collation/root.json: {error}")))?;
    let table = std::sync::Arc::new(crate::collation::Collation::from_root(root));
    state().context.collation = Some(table.clone());
    Ok(table)
}

/// Seal-check a baked artifact's raw bytes — the checksum and the
/// declared byte size, the endian-neutral half of baked verification.
/// A big-endian host uses this over the file bytes: the baked binary is
/// little-endian, so it is never mapped there (the sealed JSON source
/// serves instead), but a tampered file is still loud.
#[cfg(not(target_arch = "wasm32"))]
fn verify_baked_seal(bytes: &[u8], path: &str, entry: &BakedSeal) -> Result<(), FluentError> {
    let actual = sha256_hex(bytes);
    if actual != entry.sha256 {
        return Err(cldr_error(format!(
            "checksum mismatch for baked artifact {path:?}: expected {}, got {actual} — the sealed package was modified; restore it from the rhoella-cldr release",
            entry.sha256
        )));
    }
    if let Some(expected) = entry.bytes {
        if expected != bytes.len() as u64 {
            return Err(cldr_error(format!(
                "byte size mismatch for baked artifact {path:?}: manifest {expected}, disk {}",
                bytes.len()
            )));
        }
    }
    Ok(())
}

/// The baked UCA root comparator, or None when the package has no baked
/// file (the JSON path serves). A present baked file is seal-checked —
/// a mismatch is the sealed package being corrupt: a loud CldrError.
/// The binary is little-endian: on a big-endian host the seal is
/// checked over the raw bytes and None is returned, so the sealed JSON
/// root serves (the same fallback as the wasm leg).
#[cfg(not(target_arch = "wasm32"))]
fn baked_collation() -> Result<Option<std::sync::Arc<crate::collation::Collation>>, FluentError> {
    let found: Option<(std::path::PathBuf, String, BakedSeal)> = {
        let mut state = state();
        if state.data.data_dir.is_none() {
            // In-memory packages (host strings) carry no files: JSON only.
            return Ok(None);
        }
        let dir = resolve_dir(&state)?;
        let manifest = manifest(&mut state)?;
        manifest
            .baked
            .iter()
            .find(|(_, entry)| entry.source == "collation/root.json")
            .map(|(path, entry)| (dir.join(path), path.clone(), entry.clone()))
    };
    let Some((file, path, entry)) = found else {
        return Ok(None);
    };
    if !file.exists() {
        return Ok(None);
    }
    if !cfg!(target_endian = "little") {
        let bytes = std::fs::read(&file)
            .map_err(|error| cldr_error(format!("malformed baked artifact {path:?}: {error}")))?;
        verify_baked_seal(&bytes, &path, &entry)?;
        return Ok(None);
    }
    let baked = crate::baked::BakedRoot::from_file(&file)
        .map_err(|error| cldr_error(format!("malformed baked artifact {path:?}: {error}")))?;
    verify_baked_seal(baked.bytes(), &path, &entry)?;
    Ok(Some(std::sync::Arc::new(
        crate::collation::Collation::with_baked(std::sync::Arc::new(baked), None),
    )))
}

/// The baked annotation map for one locale of a family
/// (rhoella/rhoella#440), or None when the package carries no baked
/// binary (the JSON artifact serves). The binary is little-endian: on a
/// big-endian host its raw bytes are still seal-checked and None is
/// returned — the JSON source serves.
#[cfg(not(target_arch = "wasm32"))]
fn baked_annotation_map(
    state: &mut State,
    kind: &str,
    key: &str,
) -> Result<Option<std::sync::Arc<crate::annotation_map::AnnotationMap>>, FluentError> {
    if state.data.data_dir.is_none() {
        return Ok(None);
    }
    let cache_key = format!("{kind}/{key}");
    if let Some(map) = state.data.baked_annotations.get(&cache_key) {
        return Ok(Some(map.clone()));
    }
    let source = format!("{kind}/{key}.json");
    let found: Option<(String, BakedSeal)> = {
        let manifest = manifest(state)?;
        manifest
            .baked
            .iter()
            .find(|(_, entry)| {
                entry.source == source && entry.format == crate::annotation_map::FORMAT
            })
            .map(|(path, entry)| (path.clone(), entry.clone()))
    };
    let Some((path, entry)) = found else {
        return Ok(None);
    };
    let file = {
        let dir = resolve_dir(state)?;
        dir.join(&path)
    };
    if !file.exists() {
        return Ok(None);
    }
    if !cfg!(target_endian = "little") {
        let bytes = std::fs::read(&file)
            .map_err(|error| cldr_error(format!("malformed baked artifact {path:?}: {error}")))?;
        verify_baked_seal(&bytes, &path, &entry)?;
        return Ok(None);
    }
    let map = crate::annotation_map::AnnotationMap::from_file(&file)
        .map_err(|error| cldr_error(format!("malformed baked artifact {path:?}: {error}")))?;
    verify_baked_seal(map.bytes(), &path, &entry)?;
    let map = std::sync::Arc::new(map);
    state.data.baked_annotations.insert(cache_key, map.clone());
    Ok(Some(map))
}

/// The baked JSON tree for one artifact (rhoella/rhoella#440), or None
/// when the package carries no baked binary (the JSON artifact serves).
/// The binary is little-endian: on a big-endian host its raw bytes are
/// still seal-checked and None is returned — the JSON source serves.
#[cfg(not(target_arch = "wasm32"))]
fn baked_json_tree(
    state: &mut State,
    artifact_path: &str,
) -> Result<Option<std::sync::Arc<crate::json_tree::JsonTree>>, FluentError> {
    if state.data.data_dir.is_none() {
        return Ok(None);
    }
    if let Some(tree) = state.data.baked_trees.get(artifact_path) {
        return Ok(Some(tree.clone()));
    }
    let found: Option<(String, BakedSeal)> = {
        let manifest = manifest(state)?;
        manifest
            .baked
            .iter()
            .find(|(_, entry)| {
                entry.source == artifact_path && entry.format == crate::json_tree::FORMAT
            })
            .map(|(path, entry)| (path.clone(), entry.clone()))
    };
    let Some((path, entry)) = found else {
        return Ok(None);
    };
    let file = {
        let dir = resolve_dir(state)?;
        dir.join(&path)
    };
    if !file.exists() {
        return Ok(None);
    }
    if !cfg!(target_endian = "little") {
        let bytes = std::fs::read(&file)
            .map_err(|error| cldr_error(format!("malformed baked artifact {path:?}: {error}")))?;
        verify_baked_seal(&bytes, &path, &entry)?;
        return Ok(None);
    }
    let tree = crate::json_tree::JsonTree::from_file(&file)
        .map_err(|error| cldr_error(format!("malformed baked artifact {path:?}: {error}")))?;
    verify_baked_seal(tree.bytes(), &path, &entry)?;
    let tree = std::sync::Arc::new(tree);
    state
        .data
        .baked_trees
        .insert(artifact_path.to_string(), tree.clone());
    Ok(Some(tree))
}

/// One subtree of an artifact by object-key path: served from the baked
/// JSON tree when present (zero-copy — only the subtree is materialized,
/// no text parse and no whole-artifact clone), else from the parsed JSON
/// artifact. None when a step is missing or not an object.
fn artifact_keys(path: &str, keys: &[&str]) -> Result<Option<Vec<String>>, FluentError> {
    let mut state = state();
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(tree) = baked_json_tree(&mut state, path)? {
        return tree
            .keys_at(keys)
            .map_err(|error| cldr_error(format!("malformed baked artifact {path:?}: {error}")));
    }
    let mut current = ensure_artifact(&mut state, path)?;
    for key in keys {
        match current.get(*key) {
            Some(next) => current = next,
            None => return Ok(None),
        }
    }
    Ok(current
        .as_object()
        .map(|map| map.keys().cloned().collect::<Vec<String>>()))
}

fn artifact_subtree(path: &str, keys: &[&str]) -> Result<Option<Value>, FluentError> {
    let mut state = state();
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(tree) = baked_json_tree(&mut state, path)? {
        return tree
            .get_path(keys)
            .map_err(|error| cldr_error(format!("malformed baked artifact {path:?}: {error}")));
    }
    let mut current = ensure_artifact(&mut state, path)?;
    for key in keys {
        match current.get(*key) {
            Some(next) => current = next,
            None => return Ok(None),
        }
    }
    Ok(Some(current.clone()))
}

fn collation_cps(input: &str) -> Vec<u32> {
    input.chars().map(|c| c as u32).collect()
}

/// The UCA sort key bytes for one string under the locale's collation
/// (root when `locale` is None). Requires the collation artifact in the
/// loaded package.
pub fn collation_sort_key(input: &str, locale: Option<&str>) -> Result<Vec<u8>, FluentError> {
    let table = collation_for(locale)?;
    Ok(table.sort_key(&collation_cps(input)))
}

/// Byte-level collation of two strings: Less / Equal / Greater under
/// the locale's collation (root when `locale` is None).
pub fn collation_compare(
    a: &str,
    b: &str,
    locale: Option<&str>,
) -> Result<std::cmp::Ordering, FluentError> {
    let table = collation_for(locale)?;
    Ok(table.compare_str(a, b))
}

/// The UCA sort key bytes under the runtime options
/// (rhoella/rhoella#270): strength levels, case level, case-first
/// override, numeric digit ordering, ignore-punctuation.
pub fn collation_sort_key_with(
    input: &str,
    locale: Option<&str>,
    options: &crate::collation::CollationOptions,
) -> Result<Vec<u8>, FluentError> {
    let table = collation_for(locale)?;
    if options.is_default() {
        return Ok(table.sort_key(&collation_cps(input)));
    }
    Ok(table.sort_key_options(&collation_cps(input), options))
}

/// Byte-level collation under the runtime options (rhoella/rhoella#270).
pub fn collation_compare_with(
    a: &str,
    b: &str,
    locale: Option<&str>,
    options: &crate::collation::CollationOptions,
) -> Result<std::cmp::Ordering, FluentError> {
    let table = collation_for(locale)?;
    if options.is_default() {
        return Ok(table.compare_str(a, b));
    }
    Ok(table.compare_options(&collation_cps(a), &collation_cps(b), options))
}

/// Collation-based substring search (rhoella/rhoella#270): the first
/// match of `needle` in `haystack` under the options — (start, end) as
/// code-point offsets, or None.
pub fn collation_search(
    haystack: &str,
    needle: &str,
    locale: Option<&str>,
    options: &crate::collation::CollationOptions,
) -> Result<Option<(usize, usize)>, FluentError> {
    let table = collation_for(locale)?;
    Ok(table.search(&collation_cps(haystack), &collation_cps(needle), options))
}

/// The codepoint-array surface (the gate path — arrays may carry
/// unassigned codepoints a &str cannot).
pub fn collation_sort_key_cps(cps: &[u32], locale: Option<&str>) -> Result<Vec<u8>, FluentError> {
    let table = collation_for(locale)?;
    Ok(table.sort_key(cps))
}

pub fn collation_compare_cps(
    a: &[u32],
    b: &[u32],
    locale: Option<&str>,
) -> Result<std::cmp::Ordering, FluentError> {
    let table = collation_for(locale)?;
    Ok(table.compare(a, b))
}

/// The comparator for a locale (rhoella#38): the root table plus the
/// locale's baked tailoring, resolved through the subtag ladder
/// (fallback = root). Loud only when a baked tailoring is corrupt (the
/// seal check on the artifact text). rhoella-rs#143: the comparator
/// for each REQUESTED locale spelling is cached in the Context layer —
/// a repeat call is one Fx-hashed lookup, not the manifest key scan
/// and subtag-ladder resolution per compare.
fn collation_for(
    locale: Option<&str>,
) -> Result<std::sync::Arc<crate::collation::Collation>, FluentError> {
    let requested = locale.unwrap_or("root");
    {
        let state = state();
        if let Some(cached) = state.context.collation_by_locale.get(requested) {
            return Ok(cached.clone());
        }
    }
    let key = match locale {
        Some(locale) => {
            let keys = artifact_locale_keys("collation")?;
            resolve(locale, &keys).unwrap_or_else(|| "root".to_string())
        }
        None => "root".to_string(),
    };
    {
        let guard = state();
        if let Some(cached) = guard.context.tailored.get(&key) {
            let cached = cached.clone();
            drop(guard);
            cache_collation_by_locale(requested, &cached);
            return Ok(cached);
        }
    }
    let root = collation_table()?;
    let table = if key == "root" {
        root
    } else {
        let artifact = format!("collation/{key}.json");
        // The tailoring artifact is deserialized straight from its
        // sealed text (no Value cache) and a baked comparator shares
        // the root's mmap: the built comparator keeps only the delta
        // tables (rhoella-rs#111).
        let text = load_artifact_text(&artifact)?;
        let parse_tailoring = |text: &str| -> Result<crate::collation::TailoringData, FluentError> {
            serde_json::from_str(text)
                .map_err(|error| cldr_error(format!("malformed {artifact}: {error}")))
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(baked_root) = root.baked_root() {
            std::sync::Arc::new(crate::collation::Collation::with_baked(
                baked_root,
                Some(parse_tailoring(&text)?),
            ))
        } else {
            let root_data = serde_json::from_value::<crate::collation::RootData>(load_artifact(
                "collation/root.json",
            )?)
            .map_err(|error| cldr_error(format!("malformed collation/root.json: {error}")))?;
            std::sync::Arc::new(crate::collation::Collation::with_tailoring(
                root_data,
                Some(parse_tailoring(&text)?),
            ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let root_data = serde_json::from_value::<crate::collation::RootData>(load_artifact(
                "collation/root.json",
            )?)
            .map_err(|error| cldr_error(format!("malformed collation/root.json: {error}")))?;
            std::sync::Arc::new(crate::collation::Collation::with_tailoring(
                root_data,
                Some(parse_tailoring(&text)?),
            ))
        }
    };
    {
        let mut guard = state();
        guard.context.tailored.insert(key, table.clone());
        if requested.len() <= MAX_CACHE_KEY_LEN
            && (guard.context.collation_by_locale.contains_key(requested)
                || guard.context.collation_by_locale.len() < MAX_LOCALE_CACHE_KEYS)
        {
            guard
                .context
                .collation_by_locale
                .insert(requested.to_string(), table.clone());
        }
    }
    Ok(table)
}

/// Caches `table` under the requested locale spelling (bounded: see
/// `MAX_LOCALE_CACHE_KEYS`).
fn cache_collation_by_locale(requested: &str, table: &std::sync::Arc<crate::collation::Collation>) {
    if requested.len() > MAX_CACHE_KEY_LEN {
        return;
    }
    let mut guard = state();
    if guard.context.collation_by_locale.contains_key(requested)
        || guard.context.collation_by_locale.len() < MAX_LOCALE_CACHE_KEYS
    {
        guard
            .context
            .collation_by_locale
            .insert(requested.to_string(), table.clone());
    }
}

/// The display name for a code (language, script or territory) in a
/// locale (rhoella#39): the CLDR localenames tables in the sealed
/// package. `kind` is "language" / "script" / "territory" (the CLDR
/// plural table names are accepted too). `None` for a code or locale
/// the package lacks — the locale-function fallback law.
// ---- The unit vocabulary (the CLDR units baked into the package) ------
//
// The localized vocabulary a renderer needs to localize a measurement:
// display names, per-plural-category patterns and the compound
// patterns. The number itself renders on the host (rhoella#36): the
// core owns the vocabulary and substitutes nothing — a pattern's {0}
// (and {1}) is the host's to fill. The fallback law holds for LOCALES
// (None through the subtag ladder); an unknown form, compound or
// category, and a unit the package does not carry, are loud CldrErrors
// — there is no English fallback for a missing unit.
pub const UNIT_FORMS: &[&str] = &["long", "short", "narrow"];
const UNIT_COMPOUNDS: &[&str] = &["per", "times", "power2", "power3"];
const COUNTED_COMPOUNDS: &[&str] = &["power2", "power3"];
const PLURAL_CATEGORIES: &[&str] = &["zero", "one", "two", "few", "many", "other"];

fn unit_form(form: &str) -> Result<&str, FluentError> {
    if UNIT_FORMS.contains(&form) {
        Ok(form)
    } else {
        Err(cldr_error(format!(
            "unknown unit form {form:?} (long, short, narrow)"
        )))
    }
}

fn unit_locales() -> Result<Vec<String>, FluentError> {
    artifact_locale_keys("units")
}

/// The unit's entry in the resolved locale's artifact — `None` for a
/// locale the package lacks, a CldrError for a unit it does not carry.
fn unit_entry(unit: &str, locale: &str, form: &str) -> Result<Option<Value>, FluentError> {
    let form = unit_form(form)?;
    let keys = unit_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    match artifact_subtree(&format!("units/{key}.json"), &["forms", form, unit])? {
        Some(entry) => Ok(Some(entry)),
        None => Err(cldr_error(format!(
            "no unit {unit:?} in the package (form {form:?}, locale {key:?})"
        ))),
    }
}

/// The baked unit ids for a locale and form (the keys of `forms[form]`
/// in units/<locale>.json, sorted) — the Fluent NUMBER `unit:` resolver
/// (rhoella/rhoella#441) matches an Intl-style core unit id against
/// them. Empty for a locale the package lacks; loud for an unknown form.
pub(crate) fn unit_ids(locale: &str, form: &str) -> Result<Vec<String>, FluentError> {
    let form = unit_form(form)?;
    let keys = unit_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(Vec::new());
    };
    let artifact = load_artifact(&format!("units/{key}.json"))?;
    let mut ids: Vec<String> = artifact
        .get("forms")
        .and_then(|forms| forms.get(form))
        .and_then(Value::as_object)
        .map(|table| table.keys().cloned().collect())
        .unwrap_or_default();
    ids.sort();
    Ok(ids)
}

/// A count is a NUMBER (a numeric string — the plural category derives
/// through the package's rules for the locale) or a CATEGORY name a
/// host that already knows it passes directly.
fn count_category(count: &str, locale: &str) -> Result<String, FluentError> {
    let name = count.trim();
    let digits = name.strip_prefix('-').unwrap_or(name);
    let numeric = !digits.is_empty()
        && digits.split('.').count() <= 2
        && digits
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    if numeric {
        return crate::plural_rules::category(name, locale, "cardinal");
    }
    if PLURAL_CATEGORIES.contains(&name) {
        return Ok(name.to_string());
    }
    Err(cldr_error(format!("unknown plural category {count:?}")))
}

/// The unit's display name ("kilometers") in a locale and form; `None`
/// for a locale the package lacks.
pub fn unit_name(unit: &str, locale: &str, form: &str) -> Result<Option<String>, FluentError> {
    let entry = unit_entry(unit, locale, form)?;
    Ok(entry
        .as_ref()
        .and_then(|entry| entry.get("displayName"))
        .and_then(|name| name.as_str())
        .map(str::to_string))
}

/// The unit's pattern for a count ("{0} kilometers"): the count is a
/// number (the category derives) or a category name; `None` for a
/// locale the package lacks.
pub fn unit_pattern(
    unit: &str,
    count: &str,
    locale: &str,
    form: &str,
) -> Result<Option<String>, FluentError> {
    let entry = unit_entry(unit, locale, form)?;
    let Some(entry) = entry else {
        return Ok(None);
    };
    let category = count_category(count, locale)?;
    let key = resolve(locale, &unit_locales()?).ok_or_else(|| cldr_error("no unit locale"))?;
    let patterns = entry.get("patterns");
    let pattern = patterns
        .and_then(|patterns| patterns.get(&category).or_else(|| patterns.get("other")))
        .and_then(|pattern| pattern.as_str())
        .ok_or_else(|| {
            cldr_error(format!(
                "no {category:?} pattern for unit {unit:?} (locale {key:?})"
            ))
        })?;
    Ok(Some(pattern.to_string()))
}

/// A compound pattern: per ("{0} per {1}"), times ("{0}-{1}"), power2
/// ("square {0}") and power3 ("cubic {0}"); the powers carry
/// per-category forms — pass a count to select one. `None` for a locale
/// the package lacks.
pub fn unit_compound_pattern(
    compound: &str,
    count: Option<&str>,
    locale: &str,
    form: &str,
) -> Result<Option<String>, FluentError> {
    if !UNIT_COMPOUNDS.contains(&compound) {
        return Err(cldr_error(format!(
            "unknown unit compound {compound:?} (per, times, power2, power3)"
        )));
    }
    let form = unit_form(form)?;
    if count.is_some() && !COUNTED_COMPOUNDS.contains(&compound) {
        return Err(cldr_error(format!(
            "unit compound {compound:?} takes no count"
        )));
    }
    let keys = unit_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let table = artifact_subtree(&format!("units/{key}.json"), &["compound", form])?
        .ok_or_else(|| {
            cldr_error(format!(
                "no unit compound {compound:?} in the package (form {form:?}, locale {key:?})"
            ))
        })?;
    let pattern = match count {
        None => table.get(compound).and_then(|value| value.as_str()),
        Some(count) => {
            let category = count_category(count, locale)?;
            let counts = table.get(&format!("{compound}_counts"));
            let selected = counts
                .and_then(|counts| counts.get(&category).or_else(|| counts.get("other")))
                .and_then(|value| value.as_str())
                .or_else(|| table.get(compound).and_then(|value| value.as_str()));
            selected
        }
    };
    pattern
        .map(|pattern| Some(pattern.to_string()))
        .ok_or_else(|| {
            cldr_error(format!(
                "no unit compound {compound:?} in the package (form {form:?}, locale {key:?})"
            ))
        })
}

/// The mixed-unit composition (rhoella#168, TR35 Unit Sequences): join
/// already-localized unit quantities with the locale's unit listPattern
/// at the width the form names — long uses the `unit` type, short
/// `unit-short`, narrow `unit-narrow`. The ", " join is the fallback on
/// a locale miss (the list law).
pub fn unit_sequence(items: &[&str], locale: &str, form: &str) -> Result<String, FluentError> {
    let style = match unit_form(form)? {
        "long" => "standard",
        "short" => "short",
        _ => "narrow",
    };
    list(items, locale, "unit", style)
}

/// The durationUnit pattern (rhoella#168): the CLDR durationUnitPattern
/// for a skeleton type — hm, hms or ms. `None` for a locale the package
/// lacks; an unknown type is loud.
pub const DURATION_TYPES: &[&str] = &["hm", "hms", "ms"];

pub fn duration_pattern(kind: &str, locale: &str) -> Result<Option<String>, FluentError> {
    if !DURATION_TYPES.contains(&kind) {
        return Err(cldr_error(format!(
            "unknown duration type {kind:?} (hm, hms, ms)"
        )));
    }
    let keys = unit_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("units/{key}.json"))?;
    Ok(artifact
        .get("duration_patterns")
        .and_then(|patterns| patterns.get(kind))
        .and_then(|pattern| pattern.as_str())
        .map(str::to_string))
}

/// The coordinate-unit display name ("cardinal direction" / "direction")
/// and the direction templates ("{0} east" / "東経{0}") per form
/// (rhoella#168).
pub const COORDINATE_DIRECTIONS: &[&str] = &["east", "north", "south", "west"];

fn coordinate_unit_table(locale: &str, form: &str) -> Result<Option<Value>, FluentError> {
    let form = unit_form(form)?;
    let keys = unit_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("units/{key}.json"))?;
    Ok(artifact
        .get("coordinate_unit")
        .and_then(|units| units.get(form))
        .cloned())
}

pub fn coordinate_unit_name(locale: &str, form: &str) -> Result<Option<String>, FluentError> {
    let table = coordinate_unit_table(locale, form)?;
    Ok(table
        .as_ref()
        .and_then(|table| table.get("displayName"))
        .and_then(|name| name.as_str())
        .map(str::to_string))
}

pub fn coordinate_unit_pattern(
    direction: &str,
    locale: &str,
    form: &str,
) -> Result<Option<String>, FluentError> {
    if !COORDINATE_DIRECTIONS.contains(&direction) {
        return Err(cldr_error(format!(
            "unknown coordinate direction {direction:?} (east, north, south, west)"
        )));
    }
    let table = coordinate_unit_table(locale, form)?;
    Ok(table
        .as_ref()
        .and_then(|table| table.get(direction))
        .and_then(|pattern| pattern.as_str())
        .map(str::to_string))
}

/// The currency vocabulary (cldr-numbers-full): display names, the
/// standard and narrow symbols, and the per-plural-category amount
/// patterns composed as "{0} <name>" — the units family's contract
/// (the {0} stays the host's to fill). `None` through the subtag ladder
/// for a locale the package lacks; loud errors for an unknown form or
/// category and a currency the package does not carry.
const CURRENCY_FORMS: [&str; 2] = ["standard", "narrow"];

fn currency_locales() -> Result<Vec<String>, FluentError> {
    artifact_locale_keys("currencies")
}

fn currency_form(form: &str) -> Result<&str, FluentError> {
    if CURRENCY_FORMS.contains(&form) {
        Ok(form)
    } else {
        Err(cldr_error(format!(
            "unknown currency form {form:?} (standard, narrow)"
        )))
    }
}

/// The currency's entry (name / symbol / narrow / patterns); `None` for
/// a locale the package lacks, loud for a currency it does not carry.
fn currency_entry(code: &str, locale: &str) -> Result<Option<Value>, FluentError> {
    let keys = currency_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let entry = artifact_subtree(&format!("currencies/{key}.json"), &["currencies", code])?
        .ok_or_else(|| {
            cldr_error(format!(
                "no currency {code:?} in the package (locale {key:?})"
            ))
        })?;
    Ok(Some(entry))
}

/// The currency's display name ("US Dollar" / "dollar des États-Unis")
/// in a locale; `None` for a locale the package lacks.
pub fn currency_name(code: &str, locale: &str) -> Result<Option<String>, FluentError> {
    let entry = currency_entry(code, locale)?;
    Ok(entry
        .as_ref()
        .and_then(|entry| entry.get("name"))
        .and_then(|name| name.as_str())
        .map(str::to_string))
}

/// The currency's symbol ("$" / "$US"); `form` selects the narrow symbol
/// where the locale distinguishes one. CLDR's own fallback laws apply —
/// a missing narrow symbol resolves to the standard symbol, and a
/// currency CLDR ships no symbol for (TRY and RUB lost theirs) resolves
/// to its ISO-4217 code, as ICU does. `None` for a locale the package
/// lacks.
pub fn currency_symbol(
    code: &str,
    locale: &str,
    form: &str,
) -> Result<Option<String>, FluentError> {
    let form = currency_form(form)?;
    let entry = currency_entry(code, locale)?;
    let Some(entry) = entry else {
        return Ok(None);
    };
    let symbol = if form == "narrow" {
        entry.get("narrow").or_else(|| entry.get("symbol"))
    } else {
        entry.get("symbol")
    };
    Ok(Some(
        symbol
            .and_then(|symbol| symbol.as_str())
            .unwrap_or(code)
            .to_string(),
    ))
}

/// The currency's amount pattern for a count ("{0} US dollar"): the
/// count is a number (the category derives) or a category name; `None`
/// for a locale the package lacks.
pub fn currency_pattern(
    code: &str,
    count: &str,
    locale: &str,
) -> Result<Option<String>, FluentError> {
    let entry = currency_entry(code, locale)?;
    let Some(entry) = entry else {
        return Ok(None);
    };
    let category = count_category(count, locale)?;
    let key =
        resolve(locale, &currency_locales()?).ok_or_else(|| cldr_error("no currency locale"))?;
    let patterns = entry.get("patterns");
    let pattern = patterns
        .and_then(|patterns| patterns.get(&category).or_else(|| patterns.get("other")))
        .and_then(|pattern| pattern.as_str())
        .ok_or_else(|| {
            cldr_error(format!(
                "no {category:?} pattern for currency {code:?} (locale {key:?})"
            ))
        })?;
    Ok(Some(pattern.to_string()))
}

/// The date/time format patterns (cldr-dates-full's gregorian): the
/// twelve standard patterns (date/time/datetime × full/long/medium/
/// short) and the availableFormats skeleton map. Rhoella owns the
/// PATTERNS — a datetime pattern composes date and time through
/// {1}/{0}, which stay the host's to fill. `None` through the subtag
/// ladder for a locale the package lacks; loud errors for an unknown
/// kind or width.
const DATE_KINDS: [&str; 3] = ["date", "time", "datetime"];
const DATE_WIDTHS: [&str; 4] = ["full", "long", "medium", "short"];

fn date_format_locales() -> Result<Vec<String>, FluentError> {
    artifact_locale_keys("date-formats")
}

/// The standard pattern for a kind and width ("MMMM d, y"); `None` for
/// a locale the package lacks.
pub fn date_pattern(locale: &str, kind: &str, format: &str) -> Result<Option<String>, FluentError> {
    if !DATE_KINDS.contains(&kind) {
        return Err(cldr_error(format!(
            "unknown date kind {kind:?} (date, time, datetime)"
        )));
    }
    if !DATE_WIDTHS.contains(&format) {
        return Err(cldr_error(format!(
            "unknown date format {format:?} (full, long, medium, short)"
        )));
    }
    let keys = date_format_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("date-formats/{key}.json"))?;
    Ok(artifact
        .get("formats")
        .and_then(|formats| formats.get(kind))
        .and_then(|formats| formats.get(format))
        .and_then(|pattern| pattern.as_str())
        .map(str::to_string))
}

/// The pattern for a CLDR skeleton ("yMd" → "M/d/y") — ICU's skeleton
/// API surface. `None` for a skeleton or locale the package lacks (a
/// lookup miss, not an error).
pub fn date_skeleton(locale: &str, skeleton: &str) -> Result<Option<String>, FluentError> {
    let keys = date_format_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("date-formats/{key}.json"))?;
    Ok(artifact
        .get("skeletons")
        .and_then(|skeletons| skeletons.get(skeleton))
        .and_then(|pattern| pattern.as_str())
        .map(str::to_string))
}

/// The date interval formats (cldr-dates-full's intervalFormats,
/// rhoella/rhoella#166): the skeleton-keyed greatest-difference maps a
/// host composes localized date ranges from. Rhoella owns the PATTERNS
/// — the {0}/{1} placeholders stay the host's to fill. `None` through
/// the subtag ladder for a locale the package lacks and for a skeleton
/// the artifact lacks (a lookup miss, not an error); a difference key
/// the skeleton lacks resolves to the locale's intervalFormatFallback.
fn date_intervals_locales() -> Result<Vec<String>, FluentError> {
    artifact_locale_keys("date-intervals")
}

/// The skeleton's greatest-difference map ({"d": "MMM d – d, y", …}).
/// `None` for a locale or skeleton the package lacks.
pub fn date_interval_patterns(
    locale: &str,
    skeleton: &str,
) -> Result<Option<Value>, FluentError> {
    let keys = date_intervals_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("date-intervals/{key}.json"))?;
    Ok(artifact
        .get("skeletons")
        .and_then(|skeletons| skeletons.get(skeleton))
        .cloned())
}

/// The interval pattern for two datetimes whose greatest difference is
/// `greatest_difference` ("y"/"M"/"d"/"H"/"m"/"a"/…): the skeleton's
/// pattern for that component, or the locale's intervalFormatFallback
/// when the skeleton lacks the component. `None` for a locale or
/// skeleton the package lacks, and when no fallback is prescribed.
pub fn date_interval_pattern(
    locale: &str,
    skeleton: &str,
    greatest_difference: &str,
) -> Result<Option<String>, FluentError> {
    let keys = date_intervals_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("date-intervals/{key}.json"))?;
    let Some(patterns) = artifact.get("skeletons").and_then(|s| s.get(skeleton)) else {
        return Ok(None);
    };
    Ok(patterns
        .get(greatest_difference)
        .and_then(|pattern| pattern.as_str())
        .or_else(|| artifact.get("fallback").and_then(|f| f.as_str()))
        .map(str::to_string))
}

/// The locale's intervalFormatFallback template ("{0} – {1}"); `None`
/// for a locale the package lacks or one that prescribes no fallback.
pub fn interval_format_fallback(locale: &str) -> Result<Option<String>, FluentError> {
    let keys = date_intervals_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("date-intervals/{key}.json"))?;
    Ok(artifact
        .get("fallback")
        .and_then(|fallback| fallback.as_str())
        .map(str::to_string))
}

/// The relative-date vocabulary (cldr-dates-full's fields): field
/// display names, the exact relatives, and the future/past
/// relative-time patterns. Rhoella owns the PATTERNS — a relative-time
/// pattern's {0} stays the host's to fill. `None` through the subtag
/// ladder for a locale the package lacks; loud errors for an unknown
/// field, category or direction; an offset the locale lacks an exact
/// form for is a lookup miss.
const DATE_FIELDS: [&str; 9] = [
    "year", "quarter", "month", "week", "day", "weekday", "hour", "minute", "second",
];
const RELATIVE_DIRECTIONS: [&str; 2] = ["future", "past"];

fn date_field_locales() -> Result<Vec<String>, FluentError> {
    artifact_locale_keys("date-fields")
}

fn date_field_entry(field: &str, locale: &str) -> Result<Option<Value>, FluentError> {
    if !DATE_FIELDS.contains(&field) {
        return Err(cldr_error(format!(
            "unknown date field {field:?} ({})",
            DATE_FIELDS.join(", ")
        )));
    }
    let keys = date_field_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("date-fields/{key}.json"))?;
    let entry = artifact
        .get("fields")
        .and_then(|fields| fields.get(field))
        .ok_or_else(|| {
            cldr_error(format!(
                "no date field {field:?} in the package (locale {key:?})"
            ))
        })?;
    Ok(Some(entry.clone()))
}

/// The field's display name ("day" / "jour"); `None` for a locale the
/// package lacks.
pub fn date_field_name(field: &str, locale: &str) -> Result<Option<String>, FluentError> {
    let entry = date_field_entry(field, locale)?;
    let Some(entry) = entry else {
        return Ok(None);
    };
    entry
        .get("displayName")
        .and_then(|name| name.as_str())
        .map(str::to_string)
        .map(Some)
        .ok_or_else(|| {
            let key = resolve(locale, &date_field_locales().expect("locales")).unwrap_or_default();
            cldr_error(format!(
                "no display name for field {field:?} (locale {key:?})"
            ))
        })
}

/// The exact relative for an offset ("yesterday" for day/-1); `None`
/// for an offset the locale lacks an exact form for (a lookup miss,
/// like a missing skeleton).
pub fn relative_date(
    field: &str,
    offset: i32,
    locale: &str,
) -> Result<Option<String>, FluentError> {
    let entry = date_field_entry(field, locale)?;
    Ok(entry
        .as_ref()
        .and_then(|entry| entry.get("relative"))
        .and_then(|relatives| relatives.get(offset.to_string()))
        .and_then(|text| text.as_str())
        .map(str::to_string))
}

/// The relative-time pattern for a count ("{0} days ago"): the count is
/// a number (the category derives) or a category name; the {0} stays
/// the host's to fill. `None` for a locale the package lacks.
pub fn relative_time_pattern(
    field: &str,
    count: &str,
    locale: &str,
    direction: &str,
) -> Result<Option<String>, FluentError> {
    if !RELATIVE_DIRECTIONS.contains(&direction) {
        return Err(cldr_error(format!(
            "unknown relative direction {direction:?} (future, past)"
        )));
    }
    let entry = date_field_entry(field, locale)?;
    let Some(entry) = entry else {
        return Ok(None);
    };
    let category = count_category(count, locale)?;
    let key = resolve(locale, &date_field_locales()?)
        .ok_or_else(|| cldr_error("no date field locale"))?;
    let table = entry
        .get("relativeTime")
        .and_then(|time| time.get(direction));
    table
        .and_then(|table| table.get(&category).or_else(|| table.get("other")))
        .and_then(|pattern| pattern.as_str())
        .map(str::to_string)
        .map(Some)
        .ok_or_else(|| {
            cldr_error(format!(
                "no {category:?} {direction} pattern for field {field:?} (locale {key:?})"
            ))
        })
}

/// The time-zone name vocabulary enums (rhoella/rhoella#184): the CLDR
/// width and kind axes the baked time-zones records carry.
pub const TIME_ZONE_WIDTHS: [&str; 2] = ["long", "short"];
pub const TIME_ZONE_KINDS: [&str; 3] = ["generic", "standard", "daylight"];

fn time_zone_width_kind<'a>(
    width: &'a str,
    kind: &'a str,
) -> Result<(&'a str, &'a str), FluentError> {
    if !TIME_ZONE_WIDTHS.contains(&width) {
        return Err(cldr_error(format!(
            "unknown time zone width {width:?} (long, short)"
        )));
    }
    if !TIME_ZONE_KINDS.contains(&kind) {
        return Err(cldr_error(format!(
            "unknown time zone kind {kind:?} (generic, standard, daylight)"
        )));
    }
    Ok((width, kind))
}

fn time_zone_locales() -> Result<Vec<String>, FluentError> {
    artifact_locale_keys("time-zones")
}

/// The derived current zone → metazone map (rhoella/rhoella#184):
/// "America/New_York" → "America_Eastern". `None` for a zone the
/// package does not map.
pub fn time_zone_metazone(zone: &str) -> Result<Option<String>, FluentError> {
    let artifact = load_artifact("time-zone-metazones.json")?;
    Ok(artifact
        .get("metazones")
        .and_then(|map| map.get(zone))
        .and_then(|mzone| mzone.as_str())
        .map(str::to_string))
}

/// The localized name for a time zone (rhoella/rhoella#184): the zone's
/// own table name when the locale carries one (CLDR 49: Etc/UTC), else
/// the name of the zone's current metazone. `None` for a zone or locale
/// the package lacks; loud for an unknown width or kind.
pub fn time_zone_name(
    zone: &str,
    locale: &str,
    width: &str,
    kind: &str,
) -> Result<Option<String>, FluentError> {
    let (width, kind) = time_zone_width_kind(width, kind)?;
    let keys = time_zone_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let path = format!("time-zones/{key}.json");
    if let Some(Value::String(name)) = artifact_subtree(&path, &["zones", zone, width, kind])? {
        return Ok(Some(name));
    }
    let Some(metazone) = time_zone_metazone(zone)? else {
        return Ok(None);
    };
    Ok(artifact_subtree(&path, &["metazones", &metazone, width, kind])?
        .and_then(|name| name.as_str().map(str::to_string)))
}

/// The locale's exemplar city for a time zone (rhoella/rhoella#184):
/// the zone table's exemplar_city when the locale carries one. `None`
/// otherwise.
pub fn time_zone_exemplar_city(zone: &str, locale: &str) -> Result<Option<String>, FluentError> {
    let keys = time_zone_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    Ok(
        artifact_subtree(&format!("time-zones/{key}.json"), &["zones", zone, "exemplar_city"])?
            .and_then(|name| name.as_str().map(str::to_string)),
    )
}

/// The localized name of a CLDR metazone (rhoella/rhoella#184):
/// "America_Eastern" → "Eastern Time". `None` for a metazone or locale
/// the package lacks; loud for an unknown width or kind.
pub fn metazone_name(
    metazone: &str,
    locale: &str,
    width: &str,
    kind: &str,
) -> Result<Option<String>, FluentError> {
    let (width, kind) = time_zone_width_kind(width, kind)?;
    let keys = time_zone_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    Ok(
        artifact_subtree(&format!("time-zones/{key}.json"), &["metazones", metazone, width, kind])?
            .and_then(|name| name.as_str().map(str::to_string)),
    )
}

/// The locale's time zone format templates (rhoella/rhoella#184):
/// hour_format, gmt_format, gmt_unknown_format, dual_offset_format,
/// region_format, region_format_daylight, region_format_standard,
/// fallback_format. `None` for a locale the package lacks.
pub fn time_zone_formats(locale: &str) -> Result<Option<Value>, FluentError> {
    let keys = time_zone_locales()?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    artifact_subtree(&format!("time-zones/{key}.json"), &["formats"])
}

pub fn display_name(code: &str, locale: &str, kind: &str) -> Result<Option<String>, FluentError> {
    let table = match kind {
        "language" | "languages" => "languages",
        "script" | "scripts" => "scripts",
        "territory" | "territories" => "territories",
        // The setting vocabulary (rhoella/rhoella#171).
        "key" | "keys" => "keys",
        "type" | "types" => "types",
        other => {
            return Err(cldr_error(format!(
                "unknown display-name kind {other:?} (language, script, territory, key, type)"
            )))
        }
    };
    let keys = artifact_locale_keys("display-names")?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let path = format!("display-names/{key}.json");
    if table == "types" {
        // A setting VALUE is addressed by its compound "key@value"
        // code ("calendar@buddhist") — the types map is nested.
        let Some((type_key, type_value)) = code.split_once('@') else {
            return Ok(None);
        };
        return Ok(artifact_subtree(&path, &["types", type_key, type_value])?
            .and_then(|name| name.as_str().map(str::to_string)));
    }
    Ok(artifact_subtree(&path, &[table, code])?.and_then(|name| name.as_str().map(str::to_string)))
}

/// The code pattern for a display-name kind ("Language: {0}" /
/// "Script: {0}" / "Region: {0}" — the {0} stays the host's to fill;
/// rhoella/rhoella#171). `None` for a locale the package lacks; loud
/// for an unknown kind.
pub fn code_pattern(kind: &str, locale: &str) -> Result<Option<String>, FluentError> {
    if !["language", "script", "territory"].contains(&kind) {
        return Err(cldr_error(format!(
            "unknown code pattern kind {kind:?} (language, script, territory)"
        )));
    }
    let keys = artifact_locale_keys("display-names")?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("display-names/{key}.json"))?;
    Ok(artifact
        .get("code_patterns")
        .and_then(|patterns| patterns.get(kind))
        .and_then(|pattern| pattern.as_str())
        .map(str::to_string))
}

/// The locale display pattern for a locale (rhoella/rhoella#437): the
/// three CLDR patterns a host composes localized names with —
/// locale_pattern ("{0} ({1})"), locale_separator ("{0}, {1}") and
/// locale_key_type_pattern ("{0}: {1}"). None for locales the package
/// lacks.
pub fn locale_display_pattern(locale: &str) -> Result<Option<Value>, FluentError> {
    let keys = artifact_locale_keys("display-names")?;
    let Some(key) = resolve(locale, &keys) else {
        return Ok(None);
    };
    let artifact = load_artifact(&format!("display-names/{key}.json"))?;
    Ok(artifact.get("locale_display_pattern").cloned())
}

/// Verify every artifact in the seal (CI gate — no network, no
/// re-bake; also exercised on every load). Each artifact is read from
/// the source (the in-memory text, or the directory), seal-checked and
/// parsed into a temporary value that is dropped: verification never
/// fills the parsed cache, so a host that only verifies at start-up
/// keeps its resident set to the artifacts it actually reads
/// (rhoella-rs#112).
pub fn verify() -> Result<bool, FluentError> {
    let (artifacts, baked): (Vec<(String, Seal)>, Vec<(String, BakedSeal)>) = {
        let mut state = state();
        let manifest = manifest(&mut state)?;
        (
            manifest
                .artifacts
                .iter()
                .map(|(path, seal)| (path.clone(), seal.clone()))
                .collect(),
            manifest
                .baked
                .iter()
                .map(|(path, entry)| (path.clone(), entry.clone()))
                .collect(),
        )
    };
    // The baked seals first: a tampered baked file is reported as
    // itself, not behind a missing artifact of a partial tree.
    #[cfg(target_arch = "wasm32")]
    let _ = &baked;
    #[cfg(not(target_arch = "wasm32"))]
    for (path, entry) in &baked {
        let dir = {
            let state = state();
            resolve_dir(&state)?
        };
        if !cfg!(target_endian = "little") {
            // A big-endian host never maps the little-endian binary:
            // the raw bytes are seal-checked and the JSON root serves
            // (baked_collation returns None there).
            let bytes = std::fs::read(dir.join(path))
                .map_err(|error| cldr_error(format!("cannot verify baked artifact {path:?}: {error}")))?;
            verify_baked_seal(&bytes, path, entry)?;
            continue;
        }
        match entry.format.as_str() {
            crate::annotation_map::FORMAT => {
                let map = crate::annotation_map::AnnotationMap::from_file(&dir.join(path))
                    .map_err(|error| cldr_error(format!("cannot verify baked artifact {path:?}: {error}")))?;
                verify_baked_seal(map.bytes(), path, entry)?;
            }
            crate::json_tree::FORMAT => {
                let tree = crate::json_tree::JsonTree::from_file(&dir.join(path))
                    .map_err(|error| cldr_error(format!("cannot verify baked artifact {path:?}: {error}")))?;
                verify_baked_seal(tree.bytes(), path, entry)?;
            }
            _ => {
                // uca-root-v1 (and pre-format entries, all the UCA root):
                // the structural BakedRoot read.
                let baked_root = crate::baked::BakedRoot::from_file(&dir.join(path))
                    .map_err(|error| cldr_error(format!("cannot verify baked artifact {path:?}: {error}")))?;
                verify_baked_seal(baked_root.bytes(), path, entry)?;
            }
        }
    }
    // The JSON source of a baked artifact whose binary was structurally
    // validated above is still read and seal-checked; its parse is
    // skipped (the binary read is the check). The wasm leg and
    // big-endian hosts parse every artifact.
    let baked_sources: std::collections::HashSet<String> = {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if cfg!(target_endian = "little") {
                baked.iter().map(|(_, entry)| entry.source.clone()).collect()
            } else {
                std::collections::HashSet::new()
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            std::collections::HashSet::new()
        }
    };
    for (path, seal) in artifacts {
        let content = {
            let mut state = state();
            read_artifact_text(&mut state, &path, &seal)?
        };
        if baked_sources.contains(&path) {
            continue;
        }
        // The parse is the check (a malformed artifact must fail); the
        // parsed tree is dropped instead of entering the cache.
        serde_json::from_str::<Value>(&content)
            .map_err(|error| cldr_error(format!("malformed artifact {path:?}: {error}")))?;
    }
    Ok(true)
}

/// Spell a number with the locale's RBNF rules. `ruleset` accepts the
/// surface names ("spellout-cardinal" — the locale's citation cardinal
/// as resolved into the artifact's roles) or an explicit ruleset name
/// from the baked groups.
pub fn spellout(number: i128, locale: &str, ruleset: &str) -> Result<String, FluentError> {
    format_rbnf(number, locale, ruleset, "cardinal")
}

/// The decimal spellout surface (rhoella/rhoella#170, the fraction
/// subset): the number as canonical decimal text ("3.5", "-0.25").
pub fn spellout_decimal(number: &str, locale: &str, ruleset: &str) -> Result<String, FluentError> {
    format_rbnf_decimal(number, locale, ruleset, "cardinal")
}

/// The ordinal surface; the artifact's ordinal role is the locale's
/// citation ordinal (masculine where CLDR genders them).
pub fn ordinal(number: i128, locale: &str, ruleset: &str) -> Result<String, FluentError> {
    format_rbnf(number, locale, ruleset, "ordinal")
}

/// The decimal ordinal surface: the number as canonical decimal text.
pub fn ordinal_decimal(number: &str, locale: &str, ruleset: &str) -> Result<String, FluentError> {
    format_rbnf_decimal(number, locale, ruleset, "ordinal")
}

/// The RBNF discovery surface: the locale's public rulesets — the baked
/// groups' single-`%` entries with the prefix stripped, the names
/// spellout / ordinal accept — and the roles map as bare ruleset names
/// (the bake's citation cardinal/ordinal). Private `%%` rulesets stay
/// out: mid-word glue that renders nonsense on direct entry. A locale
/// the package lacks is a CldrError.
pub fn rbnf_rulesets(locale: &str) -> Result<Value, FluentError> {
    let artifact = rbnf(locale)?.ok_or_else(|| cldr_error(no_locale_message(locale, "rbnf")))?;

    let mut roles = serde_json::Map::new();
    if let Some(map) = artifact.get("roles").and_then(|value| value.as_object()) {
        for (role, path) in map {
            // A role the bake could not resolve is null (12 locales
            // carry no spellout-ordinal) — the table mirrors the null.
            let name = match path.as_str() {
                Some(path) => {
                    let name = path.rsplit('/').next().unwrap_or(path);
                    name.strip_prefix('%').unwrap_or(name)
                }
                None => {
                    roles.insert(role.clone(), Value::Null);
                    continue;
                }
            };
            roles.insert(role.clone(), Value::String(name.to_string()));
        }
    }

    let mut names: Vec<Value> = Vec::new();
    for group_name in ["OrdinalRules", "SpelloutRules"] {
        if let Some(group) = artifact.get(group_name).and_then(|value| value.as_object()) {
            for key in group.keys() {
                if key.starts_with("%%") {
                    continue;
                }
                let name = key.strip_prefix('%').unwrap_or(key);
                if !names.iter().any(|value| value.as_str() == Some(name)) {
                    names.push(Value::String(name.to_string()));
                }
            }
        }
    }

    let mut table = serde_json::Map::new();
    table.insert("roles".to_string(), Value::Object(roles));
    table.insert("rulesets".to_string(), Value::Array(names));
    Ok(Value::Object(table))
}

// --- CLDR transforms (rhoella/rhoella#445) ---------------------------------

/// The transform catalogue index (records, aliases, the Script value
/// aliases), built once per data source and cached in the Context layer.
fn transform_index(
    state: &mut State,
) -> Result<std::sync::Arc<crate::transforms::Index>, FluentError> {
    ensure_artifact(state, "transforms.json")?;
    ensure_artifact(state, "unicode-properties.json")?;
    if let Some(index) = &state.context.transforms_index {
        return Ok(index.clone());
    }
    let transforms = state
        .data
        .artifacts
        .get("transforms.json")
        .expect("loaded above")
        .clone();
    let properties = state
        .data
        .artifacts
        .get("unicode-properties.json")
        .expect("loaded above")
        .clone();
    let index = std::sync::Arc::new(crate::transforms::Index::new(&transforms, &properties)?);
    state.context.transforms_index = Some(index.clone());
    Ok(index)
}

/// The derived canonical composition table (NFC / NFKC), built once per
/// data source and cached in the Context layer.
fn compose_table(state: &mut State) -> std::sync::Arc<crate::norm::ComposeTable> {
    if let Some(table) = &state.context.compose {
        return table.clone();
    }
    let table = std::sync::Arc::new(crate::norm::ComposeTable::build());
    state.context.compose = Some(table.clone());
    table
}

struct CompileHostImpl<'a> {
    state: &'a mut State,
    index: std::sync::Arc<crate::transforms::Index>,
    properties: std::sync::Arc<Value>,
    stack: Vec<(String, String)>,
}

impl CompileHostImpl<'_> {
    fn compiled_for(
        &mut self,
        id: &str,
        direction: &str,
    ) -> Result<std::sync::Arc<crate::transforms::Compiled>, String> {
        let key = (id.to_string(), direction.to_string());
        if self.stack.iter().any(|k| k == &key) {
            return Err(format!("circular transform chain through {id}"));
        }
        if let Some(entry) = self.state.context.transforms_compiled.get(&key) {
            return entry.clone();
        }
        let result = self.compile_uncached(id, direction, &key);
        self.state
            .context
            .transforms_compiled
            .insert(key, result.clone());
        result
    }

    fn compile_uncached(
        &mut self,
        id: &str,
        direction: &str,
        key: &(String, String),
    ) -> Result<std::sync::Arc<crate::transforms::Compiled>, String> {
        let rule = self
            .index
            .rule_text(id)
            .ok_or_else(|| format!("no transform {}", crate::transforms::inspect(id)))?
            .to_string();
        let properties = self.properties.clone();
        self.stack.push(key.clone());
        let result = crate::transforms::compile_transform(&rule, &properties, direction, self);
        self.stack.pop();
        result.map(std::sync::Arc::new)
    }
}

impl crate::transforms::CompileHost for CompileHostImpl<'_> {
    fn step_for(
        &mut self,
        name: &str,
        inverse: bool,
    ) -> Result<crate::transforms::InvokeTarget, String> {
        if inverse {
            if let Some(op) = crate::transforms::predef_op(name) {
                return match op.special_inverse() {
                    Some(inv) => Ok(crate::transforms::InvokeTarget::Predef(inv)),
                    None => Err(format!("no inverse for {}", op.name())),
                };
            }
            let swapped = crate::transforms::swap_id(name)
                .ok_or_else(|| format!("no inverse for {name}"))?;
            let entry = self.index.alias_lookup(&swapped).ok_or_else(|| {
                format!("the inverse of {name} ({swapped}) is not in the package")
            })?;
            let compiled = self.compiled_for(&entry.transform, &entry.direction)?;
            return Ok(crate::transforms::InvokeTarget::Compiled(compiled));
        }
        if let Some(op) = crate::transforms::predef_op(name) {
            return Ok(crate::transforms::InvokeTarget::Predef(op));
        }
        let entry = self
            .index
            .alias_lookup(name)
            .ok_or_else(|| format!("references {name}, which is not in the package"))?;
        let compiled = self.compiled_for(&entry.transform, &entry.direction)?;
        Ok(crate::transforms::InvokeTarget::Compiled(compiled))
    }
}

struct RuntimeHost<'a> {
    state: &'a mut State,
    /// (index, transforms.json, unicode-properties.json) when a data
    /// transform may run (None for the predefined-only path, which needs
    /// no transform rules).
    data: Option<(
        std::sync::Arc<crate::transforms::Index>,
        std::sync::Arc<Value>,
        std::sync::Arc<Value>,
    )>,
    compose: std::sync::Arc<crate::norm::ComposeTable>,
    /// The Cased / Case_Ignorable property sets for Any-Title, built
    /// lazily from unicode-properties.json (rhoella#470).
    title_tables: Option<(
        crate::unicode_set::ClassSet,
        crate::unicode_set::ClassSet,
    )>,
}

impl crate::transforms::TransformHost for RuntimeHost<'_> {
    fn apply_function(&mut self, name: &str, cps: Vec<u32>) -> Result<Vec<u32>, FluentError> {
        if let Some(op) = crate::transforms::predef_op(name) {
            let mut out = cps;
            let len = out.len();
            crate::transforms::apply_predef(op, &mut out, 0, len, self)?;
            return Ok(out);
        }
        let Some((index, _transforms, properties)) = self.data.clone() else {
            return Err(crate::transforms::unsupported_transform(format!(
                "function transform {} is not in the package",
                crate::transforms::inspect(name)
            )));
        };
        let Some(entry) = index.alias_lookup(name) else {
            return Err(crate::transforms::unsupported_transform(format!(
                "function transform {} is not in the package",
                crate::transforms::inspect(name)
            )));
        };
        let compiled = {
            let mut host = CompileHostImpl {
                state: &mut *self.state,
                index,
                properties,
                stack: Vec::new(),
            };
            host.compiled_for(&entry.transform, &entry.direction)
                .map_err(crate::transforms::unsupported_transform)?
        };
        let mut out = cps;
        compiled.apply(&mut out, self)?;
        Ok(out)
    }

    fn compose_table(&self) -> &crate::norm::ComposeTable {
        &self.compose
    }

    /// Any-Title: the Cased / Case_Ignorable property sets come from
    /// the sealed unicode-properties.json (rhoella#470).
    fn titlecase(
        &mut self,
        cps: &[u32],
        start: usize,
        limit: usize,
    ) -> Result<Vec<u32>, FluentError> {
        if self.title_tables.is_none() {
            let properties = match &self.data {
                Some((_, _, properties)) => properties.clone(),
                None => {
                    return Err(crate::transforms::unsupported_transform(format!(
                        "the {} transform needs the sealed CLDR package",
                        crate::transforms::Predef::Title.name()
                    )))
                }
            };
            let mut props = crate::unicode_set::Properties::new(&properties)?;
            let cased = props.property("Cased", false)?;
            let ignorable = props.property("Case_Ignorable", false)?;
            self.title_tables = Some((cased, ignorable));
        }
        let (cased, ignorable) = self.title_tables.as_ref().expect("set above");
        Ok(crate::transforms::titlecase_cps(
            cps, start, limit, cased, ignorable,
        ))
    }
}

fn transform_data(
    state: &mut State,
) -> Result<
    (
        std::sync::Arc<Value>,
        std::sync::Arc<Value>,
    ),
    FluentError,
> {
    let transforms = state
        .data
        .artifacts
        .get("transforms.json")
        .expect("loaded by transform_index")
        .clone();
    let properties = state
        .data
        .artifacts
        .get("unicode-properties.json")
        .expect("loaded by transform_index")
        .clone();
    Ok((transforms, properties))
}

/// The CLDR transform catalogue (rhoella/rhoella#445): one object per
/// baked CLDR transform (380), sorted by id, carrying its metadata
/// (`id`, `aliases`, `backward_aliases`, `source`, `target`,
/// `direction`, `visibility`, `variant`, `draft`) and the `supported`
/// flag (its rule text compiles in every declared direction and every
/// transform it invokes is supported).
pub fn transforms() -> Result<Value, FluentError> {
    let mut guard = state();
    let index = transform_index(&mut guard)?;
    let (_, properties) = transform_data(&mut guard)?;
    let mut host = CompileHostImpl {
        state: &mut *guard,
        index: index.clone(),
        properties,
        stack: Vec::new(),
    };
    let mut records: Vec<(String, Value)> = Vec::new();
    for rec in index.records() {
        let id = rec.get("id").and_then(Value::as_str).unwrap_or("");
        let mut supported = host.compiled_for(id, "forward").is_ok();
        if supported && rec.get("direction").and_then(Value::as_str) == Some("both") {
            supported = host.compiled_for(id, "backward").is_ok();
        }
        let field = |key: &str| rec.get(key).cloned().unwrap_or(Value::Null);
        records.push((
            id.to_string(),
            serde_json::json!({
                "id": id,
                "aliases": field("aliases"),
                "backward_aliases": field("backward_aliases"),
                "source": field("source"),
                "target": field("target"),
                "direction": field("direction"),
                "visibility": field("visibility"),
                "variant": field("variant"),
                "draft": field("draft"),
                "supported": supported,
            }),
        ));
    }
    records.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Value::Array(records.into_iter().map(|(_, v)| v).collect()))
}

/// Resolve a transform id through the baked alias index (rhoella/rhoella#445):
/// the CLDR ids, the BCP 47-style aliases, the backward aliases, the
/// predefined operations (NFC, NFD, Lower, ... and Fullwidth-Halfwidth /
/// Halfwidth-Fullwidth) and the CLDR script-name aliases (Hira-Latin):
/// `{ "transform", "direction", "supported" }`, or None for an unknown id.
pub fn transform_lookup(id: &str) -> Result<Option<Value>, FluentError> {
    let key = id.trim();
    if key.is_empty() {
        return Ok(None);
    }
    if let Some(op) = crate::transforms::predef_op(key) {
        return Ok(Some(serde_json::json!({
            "transform": op.name(),
            "direction": "forward",
            "supported": true,
        })));
    }
    let mut guard = state();
    let index = transform_index(&mut guard)?;
    let Some(entry) = index.alias_lookup(key) else {
        return Ok(None);
    };
    let (_, properties) = transform_data(&mut guard)?;
    let supported = {
        let mut host = CompileHostImpl {
            state: &mut *guard,
            index: index.clone(),
            properties,
            stack: Vec::new(),
        };
        host.compiled_for(&entry.transform, &entry.direction).is_ok()
    };
    Ok(Some(serde_json::json!({
        "transform": entry.transform,
        "direction": entry.direction,
        "supported": supported,
    })))
}

/// Apply a CLDR transform (or a predefined operation) to text
/// (rhoella/rhoella#445): the rule text evaluated over the sealed
/// transforms.json rules and the unicode-properties.json tables.
/// Unknown ids are an UnknownTransformError; a known transform outside
/// the engine's scope an UnsupportedTransformError.
pub fn transliterate(text: &str, id: &str) -> Result<String, FluentError> {
    let key = id.trim();
    let mut guard = state();
    let compose = compose_table(&mut guard);
    if let Some(op) = crate::transforms::predef_op(key) {
        // Title reads the sealed properties (Cased / Case_Ignorable) —
        // the package is required, as in the reference; the other
        // predefined operations need no data.
        let data = if op == crate::transforms::Predef::Title {
            let index = transform_index(&mut guard)?;
            let (transforms, properties) = transform_data(&mut guard)?;
            Some((index, transforms, properties))
        } else {
            None
        };
        let mut host = RuntimeHost {
            state: &mut *guard,
            data,
            compose,
            title_tables: None,
        };
        let mut cps: Vec<u32> = text.chars().map(|c| c as u32).collect();
        let len = cps.len();
        crate::transforms::apply_predef(op, &mut cps, 0, len, &mut host)?;
        return Ok(crate::transforms::cps_to_string(&cps));
    }
    let index = transform_index(&mut guard)?;
    let Some(entry) = index.alias_lookup(key) else {
        return Err(crate::transforms::unknown_transform(format!(
            "unknown transform {}",
            crate::transforms::inspect(id)
        )));
    };
    let (transforms, properties) = transform_data(&mut guard)?;
    let compiled = {
        let mut host = CompileHostImpl {
            state: &mut *guard,
            index: index.clone(),
            properties: properties.clone(),
            stack: Vec::new(),
        };
        host.compiled_for(&entry.transform, &entry.direction)
            .map_err(crate::transforms::unsupported_transform)?
    };
    let mut runtime = RuntimeHost {
        state: &mut *guard,
        data: Some((index, transforms, properties)),
        compose,
        title_tables: None,
    };
    compiled.apply_text(text, &mut runtime)
}

// --- CLDR unit conversion (rhoella/rhoella#445) ----------------------------

fn unit_conversion_artifact(state: &mut State) -> Result<std::sync::Arc<Value>, FluentError> {
    ensure_artifact(state, "unit-conversion.json")?;
    Ok(state
        .data
        .artifacts
        .get("unit-conversion.json")
        .expect("loaded above")
        .clone())
}

/// Convert a value between two CLDR unit ids (rhoella/rhoella#445);
/// returns the decimal string.
pub fn convert_unit(value: &str, from: &str, to: &str) -> Result<String, FluentError> {
    let artifact = {
        let mut guard = state();
        unit_conversion_artifact(&mut guard)?
    };
    crate::unit_conversion::convert(&artifact, value, from, to)
}

/// Decompose a value into a chain of target units (rhoella/rhoella#445):
/// each element of `to` is a unit id (an element carrying `-and-`
/// splits into its chain). Returns `[{ "unit", "value" }]`: every part
/// but the last is the truncated integer count, the last carries the
/// remaining exact value.
pub fn convert_unit_to_parts(
    value: &str,
    from: &str,
    to: &[&str],
) -> Result<Value, FluentError> {
    let artifact = {
        let mut guard = state();
        unit_conversion_artifact(&mut guard)?
    };
    crate::unit_conversion::convert_to_parts(&artifact, value, from, to)
}

/// Convert a value to the locale's preferred unit for the input unit's
/// quantity and the usage (rhoella/rhoella#445, TR35 unit preferences):
/// returns `{ "unit": selected unit id, "parts": [{ "unit", "value" }] }`.
/// With no preference record for the locale or quantity the base unit
/// of the input measure is returned.
pub fn convert_unit_to_preferred(
    value: &str,
    from: &str,
    locale: &str,
    usage: Option<&str>,
) -> Result<Value, FluentError> {
    let artifact = {
        let mut guard = state();
        unit_conversion_artifact(&mut guard)?
    };
    let usage = usage.unwrap_or("default");
    let mut lookup = |category: &str, locale: &str, usage: &str| {
        unit_preference(category, locale, usage)
    };
    crate::unit_conversion::convert_to_preferred(
        &artifact, &mut lookup, value, from, locale, usage,
    )
}

/// The quantity (CLDR unit category) of a unit id (rhoella/rhoella#445)
/// — "length" for "kilometer", "speed" for "mile-per-hour" — or None
/// for an unknown unit or a unit with no quantity.
pub fn unit_quantity(unit: &str) -> Result<Option<String>, FluentError> {
    let artifact = {
        let mut guard = state();
        unit_conversion_artifact(&mut guard)?
    };
    crate::unit_conversion::quantity(&artifact, unit)
}

/// The compiled case-mapping tables in the Context (rhoella/rhoella#495,
/// #496): built once from the sealed casing.json and
/// unicode-properties.json artifacts; cleared with the data source.
pub(crate) fn case_tables() -> Result<std::sync::Arc<crate::case_map::Tables>, FluentError> {
    let mut state = state();
    if let Some(tables) = &state.context.case_tables {
        return Ok(tables.clone());
    }
    ensure_artifact(&mut state, "casing.json")?;
    ensure_artifact(&mut state, "unicode-properties.json")?;
    let casing = state
        .data
        .artifacts
        .get("casing.json")
        .expect("loaded above")
        .clone();
    let properties = state
        .data
        .artifacts
        .get("unicode-properties.json")
        .expect("loaded above")
        .clone();
    let tables = std::sync::Arc::new(crate::case_map::Tables::new(&casing, &properties)?);
    state.context.case_tables = Some(tables.clone());
    Ok(tables)
}

/// One record lookup in a sealed register artifact (rhoella/rhoella#495,
/// #498): the `section` object's entry for the exact code — None for an
/// unknown code (no ladder, no fallback).
fn register_lookup(section: &str, path: &str, code: &str) -> Result<Option<Value>, FluentError> {
    let mut state = state();
    let artifact = ensure_artifact(&mut state, path)?;
    Ok(artifact
        .get(section)
        .and_then(Value::as_object)
        .and_then(|table| table.get(code))
        .cloned())
}

/// The CLDR script metadata record for a script code (`Latn`)
/// (rhoella/rhoella#495, #498): rank, age, sample_char, id_usage, rtl,
/// lb_letters, has_case, shaping_req, ime, density, origin_country,
/// likely_language. None for an unknown code.
pub fn script_metadata(script: &str) -> Result<Option<Value>, FluentError> {
    register_lookup("scripts", "script-metadata.json", script)
}

/// The CLDR territory info record for a territory code (`DE`)
/// (rhoella/rhoella#495, #498): population, gdp, literacy_percent and
/// the per-language records. None for an unknown code.
pub fn territory_info(territory: &str) -> Result<Option<Value>, FluentError> {
    register_lookup("territories", "territory-info.json", territory)
}

/// The primary IANA time zone of a territory (`DE` → "Europe/Berlin")
/// (rhoella/rhoella#495, #498) — only the territories CLDR names carry
/// one; None otherwise.
pub fn primary_zone(territory: &str) -> Result<Option<Value>, FluentError> {
    register_lookup("zones", "primary-zones.json", territory)
}

/// The CLDR calendar data record for a calendar id (`gregorian`)
/// (rhoella/rhoella#495, #498): calendar_system, inherit_eras and the
/// eras array. None for an unknown calendar.
pub fn calendar_data(calendar: &str) -> Result<Option<Value>, FluentError> {
    register_lookup("calendars", "calendar-data.json", calendar)
}

/// The CLDR code mappings record for a territory or currency code
/// (`AD` → { alpha3, numeric, fips10 }, `ALL` → { numeric })
/// (rhoella/rhoella#495, #498). None for an unknown code.
pub fn code_mappings(code: &str) -> Result<Option<Value>, FluentError> {
    register_lookup("mappings", "code-mappings.json", code)
}

/// The member codes of a CLDR language group (`gem` → the member
/// languages and nested subgroup ids) (rhoella/rhoella#495, #498), or
/// None for an unknown group.
pub fn language_group(group: &str) -> Result<Option<Value>, FluentError> {
    register_lookup("groups", "language-groups.json", group)
}

/// The CLDR language groups a language code belongs to (`en` → ["gmw"])
/// (rhoella/rhoella#495, #498), or None for a code no group lists.
pub fn language_groups(language: &str) -> Result<Option<Value>, FluentError> {
    register_lookup("by_language", "language-groups.json", language)
}

#[cfg(test)]
mod global_state_tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    // The CLDR state is process-global: tests that touch it serialize here.
    static STATE_LOCK: Mutex<()> = Mutex::new(());

    fn lock() -> MutexGuard<'static, ()> {
        STATE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn fixture_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/cldr-data")
    }

    #[test]
    fn in_memory_package_supplies_the_manifest_and_artifacts() {
        let _serial = lock();
        // A tiny sealed package: one artifact, seal = its sha256, and a
        // manifest that names it.
        let artifact = r#"{"cardinal":{"en":{"one":"i = 1 and v = 0","other":""}}}"#;
        let sha = sha256_hex(artifact.as_bytes());
        let manifest = format!(
            r#"{{"cldr_release":"0.0-test","locales":["en"],"artifacts":{{"plural-rules.json":{{"sha256":"{sha}"}}}}}}"#
        );
        load_cldr_data_text(&manifest).expect("manifest parses");
        // A read before the artifact is supplied is a loud error.
        assert!(plural_rules("en", "cardinal").is_err());
        set_artifact_text("plural-rules.json", artifact);
        let rules = plural_rules("en", "cardinal").expect("rules").expect("locale");
        assert_eq!(rules[0].0, "one");
        assert_eq!(rules[0].1, "i = 1 and v = 0");
        assert_eq!(release().unwrap(), "0.0-test");
        assert_eq!(locales().unwrap(), vec!["en".to_string()]);
        // A tampered artifact is refused by the seal.
        set_artifact_text("plural-rules.json", "{}");
        assert!(plural_rules("en", "cardinal").is_err());
        // Back to the empty state for the rest of this test binary.
        set_data_dir(None);
    }

    // The Context architecture (owner ruling 2026-12-23): the Data layer
    // (read-only package content) and the Context layer (state compiled
    // from it) are explicit and always reset together.
    #[test]
    fn source_change_clears_data_and_context_together() {
        let _serial = lock();
        load_cldr_data(fixture_dir()).expect("fixture package loads");
        assert_eq!(spellout(3, "ja", "spellout-cardinal").expect("spellout"), "三");
        assert_eq!(crate::plural_rules::category("1", "en", "cardinal").expect("plural"), "one");
        assert_eq!(
            unit_name("length-kilometer", "en", "long").expect("unit name").as_deref(),
            Some("kilometers")
        );
        assert_eq!(
            collation_compare("a", "b", Some("en")).expect("collation"),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            list(&["a", "b"], "en", "and", "standard").expect("list"),
            "a and b"
        );
        {
            let guard = state();
            assert!(!guard.data.artifacts.is_empty(), "loaded artifacts are Data");
            #[cfg(not(target_arch = "wasm32"))]
            assert!(!guard.data.baked_trees.is_empty(), "baked JSON trees are Data");
            assert!(!guard.context.groups.is_empty(), "compiled groups are Context");
            assert!(!guard.context.plural_rules.is_empty(), "compiled plural rules are Context");
            assert!(!guard.context.tailored.is_empty(), "compiled comparators are Context");
            assert!(
                !guard.context.collation_by_locale.is_empty(),
                "the requested-locale comparator cache is Context"
            );
            assert!(
                !guard.context.list_patterns.is_empty(),
                "the compiled list patterns are Context"
            );
        }
        set_data_dir(None);
        let guard = state();
        assert!(guard.data.manifest.is_none(), "the manifest is dropped");
        assert!(guard.data.artifacts.is_empty(), "the artifacts are dropped");
        #[cfg(not(target_arch = "wasm32"))]
        assert!(guard.data.baked_trees.is_empty(), "the baked JSON trees are dropped");
        assert!(guard.context.groups.is_empty(), "the compiled groups are dropped");
        assert!(guard.context.collation.is_none());
        assert!(guard.context.tailored.is_empty());
        assert!(guard.context.collation_by_locale.is_empty());
        assert!(guard.context.list_patterns.is_empty());
        assert!(guard.context.plural_rules.is_empty(), "the compiled plural rules are dropped");
        drop(guard);
        // Re-attaching rebuilds both layers from scratch.
        load_cldr_data(fixture_dir()).expect("fixture package reloads");
        assert_eq!(spellout(3, "ja", "spellout-cardinal").expect("spellout"), "三");
        set_data_dir(None);
    }

    #[test]
    fn verify_never_fills_the_parsed_cache() {
        let _serial = lock();
        load_cldr_data(fixture_dir()).expect("fixture package loads");
        assert!(
            state().data.artifacts.is_empty(),
            "verify() parses-and-drops: nothing enters the artifact cache"
        );
        // The first read loads and caches only the artifact it needs.
        assert_eq!(
            crate::plural_rules::category("1", "en", "cardinal").expect("plural"),
            "one"
        );
        {
            let guard = state();
            assert_eq!(guard.data.artifacts.len(), 1, "only the plural table is cached");
            assert!(guard.data.artifacts.contains_key("plural-rules.json"));
        }
        set_data_dir(None);
    }

    #[test]
    fn replacing_an_artifact_drops_the_compiled_state() {
        let _serial = lock();
        let rbnf_ja = std::fs::read_to_string(fixture_dir().join("rbnf/ja.json"))
            .expect("fixture rbnf artifact");
        let sha = sha256_hex(rbnf_ja.as_bytes());
        let manifest = format!(
            r#"{{"cldr_release":"0.0-test","locales":["ja"],"artifacts":{{"rbnf/ja.json":{{"sha256":"{sha}"}}}}}}"#
        );
        load_cldr_data_text(&manifest).expect("manifest parses");
        set_artifact_text("rbnf/ja.json", &rbnf_ja);
        assert_eq!(spellout(3, "ja", "spellout-cardinal").expect("spellout"), "三");
        assert!(!state().context.groups.is_empty(), "the group compiled into Context");
        // Replacing the artifact's text is conservative: the compiled
        // state dies with the content it was compiled from.
        set_artifact_text("rbnf/ja.json", &rbnf_ja);
        assert!(state().context.groups.is_empty(), "replacing an artifact clears Context");
        assert_eq!(spellout(3, "ja", "spellout-cardinal").expect("spellout"), "三");
        set_data_dir(None);
    }

    // The baked UCA root (rhoella#398): the package's collation/root.bin
    // is sealed in the manifest's `baked` map; the collation serves it
    // through the mmap and falls back to JSON only where it is absent.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_collation_serves_the_baked_root_and_refuses_a_tampered_seal() {
        let _serial = lock();
        load_cldr_data(fixture_dir()).expect("fixture package loads");
        assert!(
            collation_for(None).expect("root collation").is_baked(),
            "the fixture carries collation/root.bin — the baked root serves"
        );
        assert!(
            collation_for(Some("ja")).expect("ja collation").is_baked(),
            "a tailored comparator sits on the baked root"
        );
        set_data_dir(None);

        // A minimal package (manifest + root.bin + root.json): the seal
        // of a tampered baked file is loud, from verify() and the lazy read.
        let tmp = std::env::temp_dir().join(format!("rhoella-baked-seal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("collation")).expect("tmp dir");
        // A minimal manifest: the fixture manifest with only the
        // collation artifact and the baked root sealed (the fixture's
        // annotation binaries are not copied into the temp package).
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(fixture_dir().join("manifest.json")).expect("manifest"),
        )
        .expect("manifest parses");
        let mut minimal = manifest.clone();
        minimal["artifacts"] = serde_json::json!({
            "collation/root.json": manifest["artifacts"]["collation/root.json"].clone()
        });
        minimal["baked"] = serde_json::json!({
            "collation/root.bin": manifest["baked"]["collation/root.bin"].clone()
        });
        std::fs::write(tmp.join("manifest.json"), minimal.to_string()).expect("manifest write");
        std::fs::copy(
            fixture_dir().join("collation/root.bin"),
            tmp.join("collation/root.bin"),
        )
        .expect("root.bin copy");
        std::fs::copy(
            fixture_dir().join("collation/root.json"),
            tmp.join("collation/root.json"),
        )
        .expect("root.json copy");
        set_data_dir(Some(tmp.clone()));
        assert!(
            collation_for(None).expect("clean bake").is_baked(),
            "the clean baked root serves"
        );
        assert_eq!(
            collation_compare("a", "b", None).expect("compare"),
            std::cmp::Ordering::Less
        );
        set_data_dir(None);

        let mut bytes = std::fs::read(tmp.join("collation/root.bin")).expect("read root.bin");
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        std::fs::write(tmp.join("collation/root.bin"), &bytes).expect("write root.bin");
        set_data_dir(Some(tmp.clone()));

        let error = verify().expect_err("verify refuses the tampered baked file");
        let message = format!("{error:?}");
        assert!(
            message.contains("baked artifact") && message.contains("checksum mismatch"),
            "verify error: {message}"
        );
        let error = collation_compare("a", "b", None).expect_err("the lazy read refuses it too");
        let message = format!("{error:?}");
        assert!(message.contains("checksum mismatch"), "read error: {message}");
        set_data_dir(None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // The baked JSON trees (rhoella/rhoella#440): the nested families
    // (units, display-names, currencies, time-zones, calendars, rbnf,
    // subdivision-names) read subtrees from the sealed binaries without
    // a text parse or a whole-artifact Value tree; a package without the
    // binaries serves the JSON source; a tampered binary is loud.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_json_trees_serve_the_nested_families_and_refuse_a_tampered_seal() {
        let _serial = lock();
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(fixture_dir().join("manifest.json")).expect("manifest"),
        )
        .expect("manifest parses");
        let tmp = std::env::temp_dir().join(format!("rhoella-json-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("units")).expect("tmp dir");
        let artifacts = serde_json::json!({
            "units/en.json": manifest["artifacts"]["units/en.json"].clone(),
            "subdivision-names.json": manifest["artifacts"]["subdivision-names.json"].clone(),
        });
        let baked = serde_json::json!({
            "units/en.bin": manifest["baked"]["units/en.bin"].clone(),
            "subdivision-names.bin": manifest["baked"]["subdivision-names.bin"].clone(),
        });
        let write_pkg = |baked: &serde_json::Value| {
            let minimal = serde_json::json!({
                "cldr_release": manifest["cldr_release"].clone(),
                "locales": ["en"],
                "artifacts": artifacts.clone(),
                "baked": baked.clone(),
            });
            std::fs::write(tmp.join("manifest.json"), minimal.to_string()).expect("manifest write");
        };
        write_pkg(&baked);
        std::fs::copy(fixture_dir().join("units/en.json"), tmp.join("units/en.json"))
            .expect("units copy");
        std::fs::copy(
            fixture_dir().join("subdivision-names.json"),
            tmp.join("subdivision-names.json"),
        )
        .expect("subdivision-names copy");
        std::fs::copy(fixture_dir().join("units/en.bin"), tmp.join("units/en.bin"))
            .expect("units/en.bin copy");
        std::fs::copy(
            fixture_dir().join("subdivision-names.bin"),
            tmp.join("subdivision-names.bin"),
        )
        .expect("subdivision-names.bin copy");

        // With the binaries: the trees serve — and the JSON artifacts
        // never enter the parsed cache.
        set_data_dir(Some(tmp.clone()));
        assert_eq!(
            unit_name("length-kilometer", "en", "long").expect("unit name").as_deref(),
            Some("kilometers")
        );
        assert_eq!(
            subdivision_name("gbeng", "en").expect("subdivision name").as_deref(),
            Some("England")
        );
        {
            let guard = state();
            assert!(guard.data.baked_trees.contains_key("units/en.json"));
            assert!(guard.data.baked_trees.contains_key("subdivision-names.json"));
            assert!(
                guard.data.artifacts.is_empty(),
                "the baked tree serves the subtree — no whole-artifact Value tree is cached"
            );
        }
        set_data_dir(None);

        // Without the binaries: the JSON source serves the same answers.
        write_pkg(&serde_json::json!({}));
        set_data_dir(Some(tmp.clone()));
        assert_eq!(
            unit_name("length-kilometer", "en", "long").expect("unit name").as_deref(),
            Some("kilometers")
        );
        assert_eq!(
            subdivision_name("gbeng", "en").expect("subdivision name").as_deref(),
            Some("England")
        );
        assert!(state().data.baked_trees.is_empty());
        set_data_dir(None);

        // A tampered binary: verify() refuses it, and so does the lazy read.
        write_pkg(&baked);
        std::fs::copy(fixture_dir().join("units/en.bin"), tmp.join("units/en.bin"))
            .expect("units/en.bin copy");
        std::fs::copy(
            fixture_dir().join("subdivision-names.bin"),
            tmp.join("subdivision-names.bin"),
        )
        .expect("subdivision-names.bin copy");
        set_data_dir(Some(tmp.clone()));
        assert_eq!(
            unit_name("length-kilometer", "en", "long").expect("unit name").as_deref(),
            Some("kilometers")
        );
        set_data_dir(None);
        let mut bytes = std::fs::read(tmp.join("units/en.bin")).expect("read units/en.bin");
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        std::fs::write(tmp.join("units/en.bin"), &bytes).expect("write units/en.bin");
        set_data_dir(Some(tmp.clone()));
        let error = verify().expect_err("verify refuses the tampered tree");
        let message = format!("{error:?}");
        assert!(
            message.contains("baked artifact") && message.contains("checksum mismatch"),
            "verify error: {message}"
        );
        let error =
            unit_name("length-kilometer", "en", "long").expect_err("the lazy read refuses it too");
        let message = format!("{error:?}");
        assert!(message.contains("checksum mismatch"), "read error: {message}");
        set_data_dir(None);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
mod list_compose_tests {
    use super::*;

    fn patterns(start: &str, middle: &str, end: &str, two: &str) -> ListPatterns {
        let middle_join = middle;
        let middle_pair = if middle.is_empty() { start } else { middle };
        let end = if end.is_empty() { middle_pair } else { end };
        let two = if two.is_empty() { start } else { two };
        ListPatterns::new(
            start.to_string(),
            middle_join.to_string(),
            middle_pair.to_string(),
            end.to_string(),
            two.to_string(),
        )
    }

    fn legacy(items: &[&str], patterns: &ListPatterns) -> String {
        match items.len() {
            0 => String::new(),
            1 => items[0].to_string(),
            _ => build_list_level(items, patterns, if items.len() == 2 { "2" } else { "end" }),
        }
    }

    #[test]
    fn the_single_buffer_composer_matches_the_sequential_replace_path() {
        let en = patterns("{0}, {1}", "{0}, {1}", "{0}, and {1}", "{0} and {1}");
        assert!(en.clean);
        let lists: &[&[&str]] = &[
            &[],
            &["a"],
            &["a", "b"],
            &["a", "b", "c"],
            &["a", "b", "c", "d"],
            &["a", "b", "c", "d", "e"],
            &["a", "b", "c", "d", "e", "f"],
            &["a{1}", "b"],
            &["a", "b{1}", "c"],
            &["{0}", "{1}", "x"],
            &["", "b", "c"],
            &["α", "β", "γ", "δ"],
        ];
        for items in lists {
            assert_eq!(
                compose_list(items, &en),
                legacy(items, &en),
                "compose differs for {items:?}"
            );
        }
        // Reordered and non-standard patterns: {1} before {0}, a
        // literal prefix, and a non-clean pattern (stray brace text —
        // takes the legacy path).
        let reordered = patterns(" {0} - {1} ", "{1}/{0}", "[{0}] {1}", "{1} & {0}");
        for items in lists {
            assert_eq!(compose_list(items, &reordered), legacy(items, &reordered), "{items:?}");
        }
        let not_clean = patterns("{0}, {1}", "{0}, {1}", "{0}, and {{1}}", "{0} & {1}");
        assert!(!not_clean.clean);
        for items in lists {
            assert_eq!(compose_list(items, &not_clean), legacy(items, &not_clean), "{items:?}");
        }
    }

    #[test]
    fn the_single_buffer_composer_writes_the_expected_shapes() {
        let en = patterns("{0}, {1}", "{0}, {1}", "{0}, and {1}", "{0} and {1}");
        assert_eq!(compose_list(&["a", "b"], &en), "a and b");
        assert_eq!(compose_list(&["a", "b", "c"], &en), "a, b, and c");
        assert_eq!(compose_list(&["a", "b", "c", "d"], &en), "a, b, c, and d");
    }
}
