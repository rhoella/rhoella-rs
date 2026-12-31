//! Fluent cross-reference validation (rhoella/rhoella-rs#125, #144).
//!
//! Shared by the CLI (`rhoella validate`) and the MCP server
//! (`rhoella_validate`): parser diagnostics, duplicate message ids,
//! undefined message / term / attribute references, and NUMBER-select
//! keys against the sealed CLDR plural categories when a locale and a
//! data package are given. The error lines and their order are the
//! gem CLI's contract.

use std::collections::HashMap;

use crate::{CallArgs, Element, Message};

/// What `validate` found across the given resources.
pub struct ValidationReport {
    /// Number of resources validated.
    pub files: usize,
    /// Number of messages parsed across the resources.
    pub messages: usize,
    /// The reference's error lines (`file: detail`), in the CLI's
    /// order: parser diagnostics per file, duplicate ids, then the
    /// reference walks (messages in entry order, attributes in source
    /// order).
    pub errors: Vec<String>,
}

struct Entry {
    file: String,
    message: Message,
    attribute_order: Vec<String>,
}

struct WalkContext<'a> {
    by_id: &'a HashMap<String, &'a Message>,
    locale: Option<&'a str>,
    categories: Option<&'a [String]>,
}

/// Validate `(label, source)` resources. The plural-category check reads
/// the CLDR `cardinal` table for `locale` from the loaded package
/// (`crate::cldr_data::plural_rules`); with no package or no locale
/// data the plural-key check is skipped (the CLI's behavior).
pub fn validate(sources: &[(String, String)], locale: Option<&str>) -> ValidationReport {
    let mut entries: Vec<Entry> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for (file, source) in sources {
        for record in crate::cst::diagnostics(source) {
            errors.push(format!("{file}: {}: {}", record.kind, record.message));
        }
        for cst_entry in crate::cst::parse(source) {
            if cst_entry.kind != "message" {
                continue;
            }
            let Ok(parsed) = crate::parse(&cst_entry.text) else {
                continue;
            };
            let attribute_order: Vec<String> = cst_entry
                .attributes
                .as_ref()
                .map(|attributes| attributes.iter().map(|a| a.name.clone()).collect())
                .unwrap_or_default();
            for message in parsed {
                entries.push(Entry {
                    file: file.clone(),
                    message,
                    attribute_order: attribute_order.clone(),
                });
            }
        }
    }

    let mut by_id: HashMap<String, &Message> = HashMap::new();
    let mut seen_in: HashMap<String, String> = HashMap::new();
    for entry in &entries {
        if let Some(first) = seen_in.get(&entry.message.id) {
            errors.push(format!(
                "{}: duplicate id {:?} (also in {})",
                entry.file, entry.message.id, first
            ));
        } else {
            seen_in.insert(entry.message.id.clone(), entry.file.clone());
            by_id.insert(entry.message.id.clone(), &entry.message);
        }
    }

    let plural: Option<(String, Vec<String>)> = locale.and_then(|loc| {
        match crate::cldr_data::plural_rules(loc, "cardinal") {
            Ok(Some(rules)) => {
                let mut categories: Vec<String> = rules.iter().map(|(key, _)| key.clone()).collect();
                if !categories.iter().any(|category| category == "other") {
                    categories.push("other".to_string());
                }
                Some((loc.to_string(), categories))
            }
            _ => None,
        }
    });
    let context = WalkContext {
        by_id: &by_id,
        locale: plural.as_ref().map(|p| p.0.as_str()),
        categories: plural.as_ref().map(|p| p.1.as_slice()),
    };

    for entry in &entries {
        let where_ = format!("{}:{}", entry.file, entry.message.id);
        if let Some(pattern) = &entry.message.pattern {
            walk_elements(pattern, &context, &mut errors, &where_);
        }
        let ordered = ordered_attributes(&entry.message.attributes, &entry.attribute_order);
        for name in ordered {
            let elements = &entry.message.attributes[name];
            walk_elements(elements, &context, &mut errors, &format!("{where_}.{name}"));
        }
    }

    ValidationReport {
        files: sources.len(),
        messages: entries.len(),
        errors,
    }
}

/// The attribute names in source (CST) order, then any remaining names
/// sorted.
pub(crate) fn ordered_attributes<'a>(
    attributes: &'a HashMap<String, Vec<Element>>,
    attribute_order: &'a [String],
) -> Vec<&'a String> {
    let mut ordered: Vec<&'a String> = attribute_order
        .iter()
        .filter(|name| attributes.contains_key(*name))
        .collect();
    let mut rest: Vec<&'a String> = attributes
        .keys()
        .filter(|name| !attribute_order.contains(name))
        .collect();
    rest.sort();
    ordered.extend(rest);
    ordered
}

fn walk_elements(
    elements: &[Element],
    context: &WalkContext,
    errors: &mut Vec<String>,
    where_: &str,
) {
    for element in elements {
        match element {
            Element::MessageRef(id) => {
                check_target(id, None, context, errors, where_, "message")
            }
            Element::MessageAttr { id, attr } => {
                check_target(id, Some(attr), context, errors, where_, "message")
            }
            Element::TermRef { id, args } => {
                check_target(id, None, context, errors, where_, "term");
                if let Some(args) = args {
                    walk_args(args, context, errors, where_);
                }
            }
            Element::TermAttr { id, attr, args } => {
                check_target(id, Some(attr), context, errors, where_, "term");
                if let Some(args) = args {
                    walk_args(args, context, errors, where_);
                }
            }
            Element::FuncRef { args, .. } => walk_args(args, context, errors, where_),
            Element::Select {
                selector, variants, ..
            } => {
                walk_elements(std::slice::from_ref(selector), context, errors, where_);
                if let Element::FuncRef { name, .. } = selector.as_ref() {
                    if name == "NUMBER" {
                        if let (Some(locale), Some(categories)) =
                            (context.locale, context.categories)
                        {
                            check_plural_select(variants, locale, categories, errors, where_);
                        }
                    }
                }
                for (_key, arm) in variants {
                    walk_elements(arm, context, errors, where_);
                }
            }
            _ => {}
        }
    }
}

fn walk_args(args: &CallArgs, context: &WalkContext, errors: &mut Vec<String>, where_: &str) {
    for value in &args.positional {
        walk_value(value, context, errors, where_);
    }
    for (_name, value) in &args.named {
        walk_value(value, context, errors, where_);
    }
}

fn walk_value(value: &Element, context: &WalkContext, errors: &mut Vec<String>, where_: &str) {
    walk_elements(std::slice::from_ref(value), context, errors, where_);
}

fn check_target(
    id: &str,
    attribute: Option<&str>,
    context: &WalkContext,
    errors: &mut Vec<String>,
    where_: &str,
    kind: &str,
) {
    match context.by_id.get(id) {
        None => errors.push(format!("{where_}: undefined {kind} {id:?}")),
        Some(target) => {
            if let Some(attribute) = attribute {
                if !target.attributes.contains_key(attribute) {
                    errors.push(format!(
                        "{where_}: {kind} {id:?} has no attribute .{attribute}"
                    ));
                }
            }
        }
    }
}

fn check_plural_select(
    variants: &[(String, Vec<Element>)],
    locale: &str,
    categories: &[String],
    errors: &mut Vec<String>,
    where_: &str,
) {
    for (key, _arm) in variants {
        if is_numeric_key(key) {
            continue;
        }
        if categories.iter().any(|category| category == key) {
            continue;
        }
        errors.push(format!(
            "{where_}: plural key [{key}] is not a CLDR plural category for {locale} (valid: {})",
            categories.join(", ")
        ));
    }
}

/// `\A-?\d+(?:\.\d+)?\z` — a numeric select key (no CLDR category
/// check).
fn is_numeric_key(key: &str) -> bool {
    let unsigned = key.strip_prefix('-').unwrap_or(key);
    let mut parts = unsigned.split('.');
    let integral = parts.next().unwrap_or("");
    let fractional = parts.next();
    if parts.next().is_some() {
        return false;
    }
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    digits(integral) && fractional.map_or(true, digits)
}
