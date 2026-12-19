//! MessageFormat 2 — the v1 core subset (rhoella/rhoella#269): the
//! oracle cases from the Ruby reference (tests/mf2-oracle.json) —
//! patterns, escapes, placeholders, `.input`/`.local` declarations and
//! the mapped function registry — must be reproduced exactly.

use rhoella::mf2_format;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"));

fn attach_cldr_data() {
    rhoella::load_cldr_data(Path::new(&format!("{ROOT}/tests/cldr-data")))
        .expect("the sealed cldr fixtures verify");
}

#[test]
fn mf2_oracle_matches_the_ruby_reference() {
    attach_cldr_data();
    let oracle: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{ROOT}/tests/mf2-oracle.json")).expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        let source = case["source"].as_str().expect("source");
        let locale = case["locale"].as_str().expect("locale");
        let params: HashMap<String, String> = case["params"]
            .as_object()
            .expect("params")
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().expect("param value").to_string()))
            .collect();
        let result = mf2_format(source, &params, locale);
        if case["error"].as_str() == Some("syntax") {
            assert!(
                matches!(result, Err(rhoella::FluentError::Parse(_))),
                "{name}: expected a syntax error, got {result:?}"
            );
        } else {
            let want = case["want"].as_str().expect("want");
            assert_eq!(
                result.unwrap_or_else(|e| panic!("{name}: {e}")),
                want,
                "{name}"
            );
        }
        checked += 1;
    }
    assert_eq!(checked, oracle["cases"].as_array().expect("cases").len());
    println!("rust mf2 oracle: {checked} cases match the ruby reference");
}
