//! The locale-display-pattern parity (rhoella/rhoella#437): the Rust
//! core's locale_display_pattern must match the Ruby reference exactly
//! across the oracle cases — every baked locale's three patterns, the
//! subtag ladder and the unknown-locale nil.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn locale_display_pattern_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/locale-display-pattern-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        let got = cldr_data::locale_display_pattern(locale).expect("locale_display_pattern");
        if case["want"].is_null() {
            assert!(got.is_none(), "{kind} {locale} expected None, got {got:?}");
        } else {
            assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {locale}");
        }
        checked += 1;
    }
    assert_eq!(checked, 106);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let en = cldr_data::locale_display_pattern("en").unwrap().expect("en");
    assert_eq!(en["locale_pattern"], "{0} ({1})");
    assert_eq!(en["locale_separator"], "{0}, {1}");
    assert_eq!(en["locale_key_type_pattern"], "{0}: {1}");

    // Full-width CJK composition and the French narrow-space key/type colon.
    let zh = cldr_data::locale_display_pattern("zh").unwrap().expect("zh");
    assert_eq!(zh["locale_pattern"], "{0}\u{ff08}{1}\u{ff09}");
    assert_eq!(zh["locale_separator"], "{0}\u{ff0c}{1}");
    assert_eq!(zh["locale_key_type_pattern"], "{0}\u{ff1a}{1}");
    let fr = cldr_data::locale_display_pattern("fr").unwrap().expect("fr");
    assert_eq!(fr["locale_key_type_pattern"], "{0}\u{202f}: {1}");

    // The ladder and the unknown-locale nil.
    assert_eq!(
        cldr_data::locale_display_pattern("fr-FR").unwrap(),
        cldr_data::locale_display_pattern("fr").unwrap()
    );
    assert!(cldr_data::locale_display_pattern("xx").unwrap().is_none());
}
