//! The localization workflow toolkit (rhoella/rhoella#495, #497):
//! catalog QA (comparing a translation catalog with its source), catalog
//! diffing (between two versions) and pseudo-localization. The analysis
//! runs over the engine's own Fluent parser — parse, structural
//! comparison, and the plural rules of the target locale for the
//! plural-arm check.
//!
//! Ported from the Ruby reference (`reference/ruby/rhoella/catalog.rb`);
//! the finding and change codes and their deterministic order are
//! documented in the reference's `docs/catalog-qa.md` and pinned by
//! `tests/catalog-workflow-oracle.json`.

use std::collections::{BTreeSet, HashMap};

use serde_json::{json, Value};

use crate::{Element, FluentError};

/// The pseudo-localization accent map: ASCII letters → their accented
/// Latin counterpart, one code point for one; every other code point is
/// left unchanged.
const PSEUDO_MAP: [(u32, u32); 52] = [
    (0x61, 0x00E1), // a → á
    (0x62, 0x0180), // b → ƀ
    (0x63, 0x00E7), // c → ç
    (0x64, 0x010F), // d → ď
    (0x65, 0x00E9), // e → é
    (0x66, 0x0192), // f → ƒ
    (0x67, 0x011D), // g → ĝ
    (0x68, 0x0125), // h → ĥ
    (0x69, 0x00ED), // i → í
    (0x6A, 0x0135), // j → ĵ
    (0x6B, 0x0137), // k → ķ
    (0x6C, 0x013C), // l → ļ
    (0x6D, 0x1E3F), // m → ḿ
    (0x6E, 0x00F1), // n → ñ
    (0x6F, 0x00F3), // o → ó
    (0x70, 0x1E55), // p → ṕ
    (0x71, 0x024B), // q → ɋ
    (0x72, 0x0155), // r → ŕ
    (0x73, 0x015B), // s → ś
    (0x74, 0x0165), // t → ť
    (0x75, 0x00FA), // u → ú
    (0x76, 0x1E7D), // v → ṽ
    (0x77, 0x0175), // w → ŵ
    (0x78, 0x1E8B), // x → ẋ
    (0x79, 0x00FD), // y → ý
    (0x7A, 0x017A), // z → ź
    (0x41, 0x00C1), // A → Á
    (0x42, 0x0243), // B → Ƀ
    (0x43, 0x00C7), // C → Ç
    (0x44, 0x010E), // D → Ď
    (0x45, 0x00C9), // E → É
    (0x46, 0x0191), // F → Ƒ
    (0x47, 0x011C), // G → Ĝ
    (0x48, 0x0124), // H → Ĥ
    (0x49, 0x00CD), // I → Í
    (0x4A, 0x0134), // J → Ĵ
    (0x4B, 0x0136), // K → Ķ
    (0x4C, 0x013B), // L → Ļ
    (0x4D, 0x1E3E), // M → Ḿ
    (0x4E, 0x00D1), // N → Ñ
    (0x4F, 0x00D3), // O → Ó
    (0x50, 0x1E54), // P → Ṕ
    (0x51, 0x024A), // Q → Ɋ
    (0x52, 0x0154), // R → Ŕ
    (0x53, 0x015A), // S → Ś
    (0x54, 0x0164), // T → Ť
    (0x55, 0x00DA), // U → Ú
    (0x56, 0x1E7C), // V → Ṽ
    (0x57, 0x0174), // W → Ŵ
    (0x58, 0x1E8A), // X → Ẋ
    (0x59, 0x00DD), // Y → Ý
    (0x5A, 0x0179), // Z → Ź
];

/// `Rhoella.pseudo_localize(text)` — map the ASCII letters of text to
/// their accented pseudo-localization counterparts; everything else
/// (digits, punctuation, placeables, non-ASCII text) is unchanged.
pub fn pseudo_localize(text: &str) -> String {
    text.chars()
        .map(|c| {
            let cp = c as u32;
            match PSEUDO_MAP.iter().find(|(from, _)| *from == cp) {
                Some((_, to)) => char::from_u32(*to).unwrap_or(c),
                None => c,
            }
        })
        .collect()
}

// --- parsing helpers ---------------------------------------------------------

/// One parsed catalog entry: the id, the value pattern (None for an
/// attributes-only message) and the attributes in source order.
struct Entry {
    id: String,
    pattern: Option<Vec<Element>>,
    attrs: Vec<(String, Vec<Element>)>,
}

/// One parsed FTL catalog: the entries in source order (first definition
/// of an id wins) and the parser diagnostics.
struct Catalog {
    entries: Vec<Entry>,
    diagnostics: Vec<String>,
}

/// Parse one FTL catalog: the entries in source order (first definition
/// of an id wins), the attributes in source order, and the parser
/// diagnostics.
fn parse_catalog(source: &str) -> Catalog {
    let resource = crate::parse_resource(source);
    let text = &resource.text;
    let mut entries: Vec<Entry> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for message in &resource.messages {
        let id = text[message.id.0 as usize..message.id.1 as usize].to_string();
        if seen.contains_key(&id) {
            continue;
        }
        seen.insert(id.clone(), entries.len());
        let pattern = message
            .value
            .as_ref()
            .map(|pattern| crate::materialize_pattern(text, pattern, &resource.arena));
        let attrs: Vec<(String, Vec<Element>)> = message
            .attrs
            .iter()
            .map(|(name, pattern)| {
                (
                    text[name.0 as usize..name.1 as usize].to_string(),
                    crate::materialize_pattern(text, pattern, &resource.arena),
                )
            })
            .collect();
        entries.push(Entry { id, pattern, attrs });
    }
    let diagnostics = crate::cst::diagnostics(source)
        .into_iter()
        .map(|diagnostic| diagnostic.message)
        .collect();
    Catalog {
        entries,
        diagnostics,
    }
}

// --- normalized element trees -------------------------------------------------

/// The normalized structural form of an element list — adjacency and
/// literal spans folded away — for equality comparisons.
fn normalized(elements: &[Element]) -> Value {
    Value::Array(elements.iter().map(normalize_element).collect())
}

fn normalize_element(element: &Element) -> Value {
    match element {
        Element::Text(text) => json!(["text", text]),
        Element::TextTagged { text, .. } => json!(["text", text]),
        Element::Str(text) => json!(["string", text]),
        Element::Var(name) => json!(["var", name]),
        Element::MessageRef(id) => json!(["message_ref", id]),
        Element::MessageAttr { id, attr } => json!(["message_attr", id, attr]),
        Element::TermRef { id, args } => json!(["term_ref", id, normalize_args(args.as_ref())]),
        Element::TermAttr { id, attr, args } => {
            json!(["term_attr", id, attr, normalize_args(args.as_ref())])
        }
        Element::FuncRef { name, args } => {
            json!(["func_ref", name, normalize_args(Some(args))])
        }
        Element::Select {
            selector,
            variants,
            default,
        } => {
            let arms: Vec<Value> = variants
                .iter()
                .map(|(key, arm)| json!([key, normalized(arm)]))
                .collect();
            let default_arm = variants
                .get(*default)
                .map(|(_, arm)| normalized(arm))
                .unwrap_or_else(|| Value::Array(Vec::new()));
            json!(["select", normalize_element(selector), arms, default_arm])
        }
    }
}

fn normalize_args(args: Option<&crate::CallArgs>) -> Value {
    let Some(args) = args else {
        return Value::Null;
    };
    let positional = normalized(&args.positional);
    let mut named: Vec<(&String, &Element)> = args
        .named
        .iter()
        .map(|(name, value)| (name, value))
        .collect();
    named.sort_by(|a, b| a.0.cmp(b.0));
    let named: Vec<Value> = named
        .into_iter()
        .map(|(name, value)| json!([name, normalized(std::slice::from_ref(value))]))
        .collect();
    json!([positional, named])
}

// --- element walks -------------------------------------------------------------

/// The child elements of one element in walk order (selectors and arms;
/// call arguments).
fn children<'a>(element: &'a Element) -> Vec<&'a Element> {
    fn args_children<'a>(args: &'a crate::CallArgs, out: &mut Vec<&'a Element>) {
        out.extend(args.positional.iter());
        out.extend(args.named.iter().map(|(_, value)| value));
    }
    match element {
        Element::Select {
            selector, variants, ..
        } => {
            let mut out: Vec<&Element> = vec![selector];
            for (_, arm) in variants {
                out.extend(arm.iter());
            }
            out
        }
        Element::TermRef {
            args: Some(args), ..
        }
        | Element::TermAttr {
            args: Some(args), ..
        } => {
            let mut out = Vec::new();
            args_children(args, &mut out);
            out
        }
        Element::FuncRef { args, .. } => {
            let mut out = Vec::new();
            args_children(args, &mut out);
            out
        }
        _ => Vec::new(),
    }
}

/// Walk `elements` depth-first in element order (each element once),
/// calling `visit` for every element; children are the select's selector
/// and arms, and call arguments.
fn walk_elements<'a>(elements: &'a [Element], visit: &mut impl FnMut(&'a Element)) {
    let mut stack: Vec<&'a Element> = elements.iter().rev().collect();
    while let Some(element) = stack.pop() {
        visit(element);
        let kids = children(element);
        for child in kids.into_iter().rev() {
            stack.push(child);
        }
    }
}

/// The sorted distinct variable names in elements.
fn variables(elements: &[Element]) -> Vec<String> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    walk_elements(elements, &mut |element| {
        if let Element::Var(name) = element {
            out.insert(name.clone());
        }
    });
    out.into_iter().collect()
}

/// The sorted distinct term references in elements.
fn terms(elements: &[Element]) -> Vec<String> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    walk_elements(elements, &mut |element| match element {
        Element::TermRef { id, .. } | Element::TermAttr { id, .. } => {
            out.insert(id.clone());
        }
        _ => {}
    });
    out.into_iter().collect()
}

/// The arm-key lists of the NUMBER selects inside elements, in
/// element-walk order.
fn plural_selects(elements: &[Element]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    walk_elements(elements, &mut |element| {
        if let Element::Select {
            selector, variants, ..
        } = element
        {
            if matches!(selector.as_ref(), Element::FuncRef { name, .. } if name == "NUMBER") {
                out.push(variants.iter().map(|(key, _)| key.clone()).collect());
            }
        }
    });
    out
}

/// The sorted distinct arm keys of the NUMBER selects in elements.
fn plural_arm_keys(elements: &[Element]) -> Vec<String> {
    let mut keys: BTreeSet<String> = BTreeSet::new();
    for arms in plural_selects(elements) {
        keys.extend(arms);
    }
    keys.into_iter().collect()
}

// --- records --------------------------------------------------------------------

fn finding(
    code: &str,
    entry: Option<&str>,
    attribute: Option<&str>,
    detail: &str,
    side: Option<&str>,
) -> Value {
    json!({
        "code": code,
        "entry": entry,
        "attribute": attribute,
        "detail": detail,
        "side": side,
    })
}

fn change(code: &str, entry: &str, attribute: Option<&str>, detail: &str) -> Value {
    json!({
        "code": code,
        "entry": entry,
        "attribute": attribute,
        "detail": detail,
    })
}

// --- qa ----------------------------------------------------------------------------

/// The required plural categories of a locale: the CLDR cardinal
/// categories of the sealed plural rules plus "other"; None when there
/// is no target locale or the package carries no rules for it (the
/// check is skipped). A missing package raises the named CldrError, as
/// the reference does.
fn required_plural_categories(locale: &str) -> Result<Option<Vec<String>>, FluentError> {
    if locale.is_empty() {
        return Ok(None);
    }
    let Some(rules) = crate::cldr_data::plural_rules(locale, "cardinal")? else {
        return Ok(None);
    };
    let mut categories: Vec<String> = rules.iter().map(|(key, _)| key.clone()).collect();
    if !categories.iter().any(|category| category == "other") {
        categories.push("other".to_string());
    }
    Ok(Some(categories))
}

/// `Rhoella.qa_catalog(source_text, target_text, source_locale,
/// target_locale)` — compare an FTL translation catalog with its source.
/// Returns the report `{source, target, findings: [{code, entry,
/// attribute, detail, side}], summary: {findings}}` in the
/// deterministic order documented in `docs/catalog-qa.md`.
pub fn qa_catalog(
    source: &str,
    target: &str,
    source_locale: &str,
    target_locale: &str,
) -> Result<Value, FluentError> {
    let _ = source_locale;
    let source_cat = parse_catalog(source);
    let target_cat = parse_catalog(target);
    let required = required_plural_categories(target_locale)?;
    let mut findings: Vec<Value> = Vec::new();

    // Phase 1 — the parser diagnostics of both sides, source then target.
    for (side, catalog) in [("source", &source_cat), ("target", &target_cat)] {
        for message in &catalog.diagnostics {
            findings.push(finding("parse-error", None, None, message, Some(side)));
        }
    }

    let source_by_id: HashMap<&str, &Entry> = source_cat
        .entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect();
    let target_by_id: HashMap<&str, &Entry> = target_cat
        .entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect();

    // Phase 2 — every source entry, in source order.
    for src in &source_cat.entries {
        let id = src.id.as_str();
        let Some(tgt) = target_by_id.get(id) else {
            findings.push(finding("missing-message", Some(id), None, "", None));
            continue;
        };
        for (name, _) in &src.attrs {
            if !tgt.attrs.iter().any(|(target_name, _)| target_name == name) {
                findings.push(finding("missing-attribute", Some(id), Some(name), "", None));
            }
        }
        for (name, _) in &tgt.attrs {
            if !src.attrs.iter().any(|(source_name, _)| source_name == name) {
                findings.push(finding("extra-attribute", Some(id), Some(name), "", None));
            }
        }
        let is_term = id.starts_with('-');
        if let (Some(source_elements), Some(target_elements)) = (&src.pattern, &tgt.pattern) {
            qa_part(
                &mut findings,
                id,
                None,
                source_elements,
                target_elements,
                is_term,
            );
        }
        for (name, source_elements) in &src.attrs {
            if let Some((_, target_elements)) = tgt
                .attrs
                .iter()
                .find(|(target_name, _)| target_name == name)
            {
                qa_part(
                    &mut findings,
                    id,
                    Some(name),
                    source_elements,
                    target_elements,
                    is_term,
                );
            }
        }
    }

    // Phase 3 — every target entry, in target order: entries the source
    // lacks, then the plural-arm coverage of its NUMBER selects.
    for tgt in &target_cat.entries {
        let id = tgt.id.as_str();
        if !source_by_id.contains_key(id) {
            findings.push(finding("extra-message", Some(id), None, "", None));
        }
        let Some(required) = &required else {
            continue;
        };
        let mut parts: Vec<(Option<&str>, &Vec<Element>)> = Vec::new();
        if let Some(pattern) = &tgt.pattern {
            parts.push((None, pattern));
        }
        for (name, elements) in &tgt.attrs {
            parts.push((Some(name.as_str()), elements));
        }
        for (attribute, elements) in parts {
            for arms in plural_selects(elements) {
                let mut missing: Vec<&String> = required
                    .iter()
                    .filter(|category| !arms.iter().any(|arm| *arm == **category))
                    .collect();
                missing.sort();
                for category in missing {
                    findings.push(finding(
                        "missing-plural-arm",
                        Some(id),
                        attribute,
                        category.as_str(),
                        None,
                    ));
                }
            }
        }
    }

    let count = findings.len();
    Ok(json!({
        "source": source,
        "target": target,
        "findings": findings,
        "summary": {"findings": count},
    }))
}

/// The QA part comparison: structural equality, then the variable and
/// term set differences.
fn qa_part(
    findings: &mut Vec<Value>,
    entry: &str,
    attribute: Option<&str>,
    source_elements: &[Element],
    target_elements: &[Element],
    is_term: bool,
) {
    if !is_term && normalized(source_elements) == normalized(target_elements) {
        findings.push(finding(
            "identical-to-source",
            Some(entry),
            attribute,
            "",
            None,
        ));
    }
    let source_vars = variables(source_elements);
    let target_vars = variables(target_elements);
    for name in &source_vars {
        if !target_vars.contains(name) {
            findings.push(finding(
                "missing-variable",
                Some(entry),
                attribute,
                name,
                None,
            ));
        }
    }
    for name in &target_vars {
        if !source_vars.contains(name) {
            findings.push(finding(
                "extra-variable",
                Some(entry),
                attribute,
                name,
                None,
            ));
        }
    }
    let source_terms = terms(source_elements);
    let target_terms = terms(target_elements);
    for name in &source_terms {
        if !target_terms.contains(name) {
            findings.push(finding("missing-term", Some(entry), attribute, name, None));
        }
    }
    for name in &target_terms {
        if !source_terms.contains(name) {
            findings.push(finding("extra-term", Some(entry), attribute, name, None));
        }
    }
}

// --- diff --------------------------------------------------------------------------

/// `Rhoella.diff_catalog(old_text, new_text)` — the deterministic change
/// list between two FTL catalog versions. Returns `{old, new, changes:
/// [{code, entry, attribute, detail}], summary: {changes}}`.
pub fn diff_catalog(old: &str, new: &str) -> Result<Value, FluentError> {
    let old_cat = parse_catalog(old);
    let new_cat = parse_catalog(new);
    let mut changes: Vec<Value> = Vec::new();
    let new_by_id: HashMap<&str, &Entry> = new_cat
        .entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect();
    let old_by_id: HashMap<&str, &Entry> = old_cat
        .entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect();

    // Every old entry, in old order.
    for o in &old_cat.entries {
        match new_by_id.get(o.id.as_str()) {
            None => changes.push(change("removed", &o.id, None, "")),
            Some(n) => diff_entry(&mut changes, o, n),
        }
    }
    // Every new entry the old catalog lacks, in new order.
    for n in &new_cat.entries {
        if !old_by_id.contains_key(n.id.as_str()) {
            changes.push(change("added", &n.id, None, ""));
        }
    }
    let count = changes.len();
    Ok(json!({
        "old": old,
        "new": new,
        "changes": changes,
        "summary": {"changes": count},
    }))
}

fn diff_entry(changes: &mut Vec<Value>, old: &Entry, new: &Entry) {
    let id = old.id.as_str();
    // The value part (attribute None): present ↔ absent or content differs.
    let old_value = old.pattern.as_deref();
    let new_value = new.pattern.as_deref();
    if old_value.is_some() || new_value.is_some() {
        let changed = match (old_value, new_value) {
            (Some(a), Some(b)) => normalized(a) != normalized(b),
            _ => true,
        };
        if changed {
            changes.push(change("changed-value", id, None, ""));
        }
        if let (Some(a), Some(b)) = (old_value, new_value) {
            diff_part(changes, id, None, a, b);
        }
    }
    // Attributes, sorted by name: the union of both sides.
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for (name, _) in &old.attrs {
        names.insert(name.as_str());
    }
    for (name, _) in &new.attrs {
        names.insert(name.as_str());
    }
    for name in names {
        let old_attr = old.attrs.iter().find(|(n, _)| n == name).map(|(_, e)| e);
        let new_attr = new.attrs.iter().find(|(n, _)| n == name).map(|(_, e)| e);
        match (old_attr, new_attr) {
            (Some(_), None) => changes.push(change("removed-attribute", id, Some(name), "")),
            (None, Some(_)) => changes.push(change("added-attribute", id, Some(name), "")),
            (Some(a), Some(b)) => {
                if normalized(a) != normalized(b) {
                    changes.push(change("changed-attribute", id, Some(name), ""));
                }
                diff_part(changes, id, Some(name), a, b);
            }
            (None, None) => {}
        }
    }
}

fn diff_part(
    changes: &mut Vec<Value>,
    entry: &str,
    attribute: Option<&str>,
    old_elements: &[Element],
    new_elements: &[Element],
) {
    let old_vars = variables(old_elements);
    let new_vars = variables(new_elements);
    for name in &old_vars {
        if !new_vars.contains(name) {
            changes.push(change("variable-removed", entry, attribute, name));
        }
    }
    for name in &new_vars {
        if !old_vars.contains(name) {
            changes.push(change("variable-added", entry, attribute, name));
        }
    }
    let old_terms = terms(old_elements);
    let new_terms = terms(new_elements);
    for name in &old_terms {
        if !new_terms.contains(name) {
            changes.push(change("term-removed", entry, attribute, name));
        }
    }
    for name in &new_terms {
        if !old_terms.contains(name) {
            changes.push(change("term-added", entry, attribute, name));
        }
    }
    let old_arms = plural_arm_keys(old_elements);
    let new_arms = plural_arm_keys(new_elements);
    for key in &old_arms {
        if !new_arms.contains(key) {
            changes.push(change("arm-removed", entry, attribute, key));
        }
    }
    for key in &new_arms {
        if !old_arms.contains(key) {
            changes.push(change("arm-added", entry, attribute, key));
        }
    }
}
