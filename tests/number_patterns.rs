//! The number-patterns parity (rhoella/rhoella#436): the Rust core's
//! number_patterns must match the Ruby reference exactly across the
//! oracle cases — every baked locale's record (scientific pattern,
//! rational patterns, misc patterns), the subtag ladder and the
//! unknown-locale nil.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn number_patterns_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/number-patterns-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        let got = cldr_data::number_patterns(locale).expect("number_patterns");
        if case["want"].is_null() {
            assert!(got.is_none(), "{kind} {locale} expected None, got {got:?}");
        } else {
            assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {locale}");
        }
        checked += 1;
    }
    assert_eq!(checked, 107);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let en = cldr_data::number_patterns("en").unwrap().expect("en");
    assert_eq!(en["locale"], "en");
    assert_eq!(en["scientific_pattern"], "#E0");
    assert_eq!(en["rational_pattern"], "{0}\u{2044}{1}");
    assert_eq!(en["rational_integer_pattern"], "{0}\u{202f}{1}");
    assert_eq!(en["rational_integer_pattern_alt"], "{0}\u{2060}{1}");
    assert_eq!(en["rational_usage"], "sometimes");
    assert_eq!(en["misc_patterns"]["approximately"], "~{0}");
    assert_eq!(en["misc_patterns"]["atLeast"], "{0}+");
    assert_eq!(en["misc_patterns"]["atMost"], "\u{2264}{0}");
    assert_eq!(en["misc_patterns"]["range"], "{0}\u{2013}{1}");

    // The right-to-left rational composition (ar flips the operands).
    let ar = cldr_data::number_patterns("ar").unwrap().expect("ar");
    assert_eq!(ar["rational_integer_pattern_alt"], "{1}\u{202f}{0}\u{2060}");
    assert_eq!(ar["misc_patterns"]["atLeast"], "+{0}");

    // The bracket scientific variant and the CJK misc wording.
    let hi = cldr_data::number_patterns("hi").unwrap().expect("hi");
    assert_eq!(hi["scientific_pattern"], "[#E0]");
    let ja = cldr_data::number_patterns("ja").unwrap().expect("ja");
    assert_eq!(ja["misc_patterns"]["approximately"], "\u{7d04} {0}");

    // The ladder and the unknown-locale nil.
    assert_eq!(
        cldr_data::number_patterns("fr-FR").unwrap(),
        cldr_data::number_patterns("fr").unwrap()
    );
    assert!(cldr_data::number_patterns("xx").unwrap().is_none());
}
