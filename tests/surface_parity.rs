//! Cross-leg public surface parity matrix (rhoella/rhoella-rs#127):
//! `testsuite/surfaces.json` records every public surface and the name
//! each leg exports it under. This test extracts the Rust crate's surface
//! from `src/lib.rs` + `src/cst.rs` and diffs it against the matrix's
//! `rust` column — a surface removed from the crate without regenerating
//! the matrix (or a surface the matrix claims that the crate no longer
//! exports) fails here, loudly naming the names. The crate may ADD
//! surfaces the snapshot predates (the reference's Ruby-only sections the
//! snapshot's rust column still leaves null, e.g. rhoella/rhoella#442 and
//! #445): each new export must name a surface id the matrix already
//! carries, so the next regenerated matrix fills its rust column.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

const LIB: &str = include_str!("../src/lib.rs");
const CST: &str = include_str!("../src/cst.rs");
const MATRIX: &str = include_str!("../testsuite/surfaces.json");

fn identifiers(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            current.push(c);
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn is_lowercase_snake(name: &str) -> bool {
    match name.chars().next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    name.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The body of a `pub <header> {` block, up to the line that closes it
/// (`}` at column 0), with line comments stripped.
fn block(text: &str, marker: &str) -> String {
    let start = text
        .find(marker)
        .unwrap_or_else(|| panic!("{marker} not found"))
        + marker.len();
    let rest = &text[start..];
    let end = rest
        .find("\n}")
        .unwrap_or_else(|| panic!("unterminated {marker}"));
    rest[..end]
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

fn pub_fn_names(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.strip_prefix("pub fn "))
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<String>()
        })
        .filter(|name| is_lowercase_snake(name))
        .collect()
}

/// The extractor of `rhoella/tools/surface_manifest.rb`, mirrored: id
/// (snake_case) -> exported Rust name.
fn rust_surface() -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for name in pub_fn_names(LIB) {
        out.insert(name.clone(), name);
    }
    for name in identifiers(&block(LIB, "\npub use mf2::{")) {
        if is_lowercase_snake(&name) {
            out.entry(name.clone()).or_insert(name);
        }
    }
    for name in identifiers(&block(LIB, "\npub mod cldr_data {")) {
        if !is_lowercase_snake(&name) || matches!(name.as_str(), "pub" | "use" | "crate" | "cldr") {
            continue;
        }
        out.entry(name.clone())
            .or_insert_with(|| format!("cldr_data::{name}"));
    }
    for name in identifiers(&block(LIB, "\npub mod punctuation_data {")) {
        if !is_lowercase_snake(&name)
            || matches!(name.as_str(), "pub" | "use" | "crate" | "punctuation")
        {
            continue;
        }
        out.entry(format!("punctuation_{name}"))
            .or_insert_with(|| format!("punctuation_data::{name}"));
    }
    for name in pub_fn_names(CST) {
        out.insert(format!("cst_{name}"), format!("cst::{name}"));
    }
    out
}

#[test]
fn the_rust_surface_matches_the_parity_matrix() {
    let manifest: serde_json::Value = serde_json::from_str(MATRIX).expect("matrix parses");
    let rows = manifest["surfaces"].as_array().expect("surfaces array");
    let ids: BTreeSet<String> = rows
        .iter()
        .filter_map(|row| row["id"].as_str().map(str::to_string))
        .collect();
    let expected: BTreeSet<String> = rows
        .iter()
        .filter_map(|row| row["rust"].as_str().map(str::to_string))
        .collect();
    let actual: BTreeSet<String> = rust_surface().into_values().collect();
    let missing: Vec<&String> = expected.difference(&actual).collect();
    let extra: Vec<&String> = actual.difference(&expected).collect();
    let unknown: Vec<&String> = extra
        .iter()
        .copied()
        .filter(|name| !ids.contains(*name))
        .collect();
    assert!(
        missing.is_empty() && unknown.is_empty(),
        "the Rust surface differs from testsuite/surfaces.json\n  \
         claimed by the matrix but not exported: {missing:?}\n  \
         exported but not in the matrix: {unknown:?}\n  \
         (surfaces the snapshot predates, naming a known row id: {extra:?})"
    );
    // The matrix is the shared cross-leg vocabulary: the four main legs
    // agree on a substantial common core.
    let shared = rows
        .iter()
        .filter(|row| {
            ["ruby", "rust", "ts", "python"]
                .iter()
                .all(|leg| row[*leg].is_string())
        })
        .count();
    assert!(shared >= 100, "shared four-leg surfaces: {shared}");
}
