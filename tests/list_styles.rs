//! List-pattern width parity (rhoella/rhoella#167): the Rust core's
//! list(items, locale, conj, style) must match the Ruby reference
//! exactly across the oracle cases — every conjunction × style × item
//! count across the script set, with the subtag-ladder fallback (the
//! ", " join for a locale the package lacks) and the graceful variant
//! fallback (a locale lacking the variant falls to the base type).

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn list_styles_match_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/list-styles-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let conj = case["conj"].as_str().expect("conj");
        let style = case["style"].as_str().expect("style");
        let items: Vec<&str> = case["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| item.as_str().expect("item"))
            .collect();
        let got = cldr_data::list(&items, locale, conj, style).expect("list");
        assert_eq!(got, case["want"].as_str().expect("want"), "{locale}/{conj}/{style}");
        checked += 1;
    }
    assert!(checked > 500, "oracle coverage collapsed: {checked}");
}

#[test]
fn the_error_contract_is_loud_and_the_variant_fallback_graceful() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    // en standard-short: the ampersand join.
    let got = cldr_data::list(&["A", "B", "C"], "en-US", "and", "short").expect("list");
    assert_eq!(got, "A, B, & C");
    // A locale the ladder misses joins with ", ".
    let got = cldr_data::list(&["A", "B"], "no", "and", "short").expect("list");
    assert_eq!(got, "A, B");
    // Unknown style and conjunction are the loud rows.
    let error = cldr_data::list(&["A"], "en-US", "and", "compact").unwrap_err();
    assert!(format!("{error}").contains("unknown list style"), "{error}");
    let error = cldr_data::list(&["A"], "en-US", "nor", "standard").unwrap_err();
    assert!(format!("{error}").contains("unknown list conjunction"), "{error}");
}
