//! The numbers-families parity (rhoella/rhoella#254, #260, #262): the
//! Rust core's compact_decimal_formats / compact_decimal_pattern,
//! currency_spacing and number_symbols_for must match the Ruby
//! reference exactly across the oracle cases (738 rows).

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn numbers_families_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/numbers-families-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        let want = &case["want"];
        match kind {
            "compact_decimal_formats" => {
                let got = cldr_data::compact_decimal_formats(locale).expect("compact_decimal_formats");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "compact_decimal_pattern" => {
                let magnitude = case["magnitude"].as_str().expect("magnitude");
                let count = case["count"].as_str().expect("count");
                let style = case["style"].as_str().expect("style");
                let got = cldr_data::compact_decimal_pattern(locale, magnitude, count, style)
                    .expect("compact_decimal_pattern");
                assert_eq!(got.as_deref(), want.as_str(), "{locale} {magnitude} {count} {style}");
            }
            "currency_spacing" => {
                let got = cldr_data::currency_spacing(locale).expect("currency_spacing");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "number_symbols_for" => {
                let system = case["numbering_system"].as_str().expect("numbering_system");
                let got = cldr_data::number_symbols_for(locale, system).expect("number_symbols_for");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale} {system}"),
                    None => assert!(want.is_null(), "{locale} {system}"),
                }
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 738);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::compact_decimal_pattern("en", "1000", "other", "short")
            .unwrap()
            .as_deref(),
        Some("0K")
    );
    assert_eq!(
        cldr_data::compact_decimal_pattern("en", "1000000", "other", "long")
            .unwrap()
            .as_deref(),
        Some("0 million")
    );
    assert_eq!(
        cldr_data::compact_decimal_pattern("en", "1000", "few", "short")
            .unwrap()
            .as_deref(),
        Some("0K")
    );
    assert_eq!(
        cldr_data::compact_decimal_pattern("fr", "1000", "1", "long")
            .unwrap()
            .as_deref(),
        Some("mille")
    );
    assert!(cldr_data::compact_decimal_pattern("en", "1000", "other", "medium")
        .unwrap()
        .is_none());
    assert!(cldr_data::compact_decimal_pattern("en", "100", "other", "short")
        .unwrap()
        .is_none());
    assert!(cldr_data::compact_decimal_formats("xx").unwrap().is_none());

    let spacing = cldr_data::currency_spacing("en").unwrap().unwrap();
    assert_eq!(spacing["before_currency"]["insert_between"], "\u{a0}");
    assert_eq!(spacing["before_currency"]["surrounding_match"], "[:digit:]");
    assert!(cldr_data::currency_spacing("xx").unwrap().is_none());

    let latn = cldr_data::number_symbols_for("en", "latn").unwrap().unwrap();
    assert_eq!(latn["symbols"]["decimal"], ".");
    assert_eq!(latn["decimal_pattern"], "#,##0.###");
    assert_eq!(latn["percent_pattern"], "#,##0%");
    assert_eq!(latn["currency_pattern"], "¤#,##0.00");
    assert_eq!(
        cldr_data::number_symbols_for("ar", "arab").unwrap().unwrap()["symbols"]["decimal"],
        "٫"
    );
    assert_eq!(
        cldr_data::number_symbols_for("hi", "deva").unwrap().unwrap()["decimal_pattern"],
        "#,##,##0.###"
    );
    assert!(cldr_data::number_symbols_for("en", "arab").unwrap().is_none());
    assert!(cldr_data::number_symbols_for("xx", "latn").unwrap().is_none());
    assert_eq!(
        cldr_data::number_symbols_for("fr-FR", "latn").unwrap(),
        cldr_data::number_symbols_for("fr", "latn").unwrap()
    );
}
