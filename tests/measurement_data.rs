//! The measurement-data parity (rhoella/rhoella#212): the Rust core's
//! measurement_data must match the Ruby reference exactly across the
//! oracle cases — every baked locale's resolved measurementData record,
//! the subtag ladder rows and the unknown-locale nil.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn measurement_data_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/measurement-data-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        let got = cldr_data::measurement_data(locale).expect("measurement_data");
        if case["want"].is_null() {
            assert!(got.is_none(), "{kind} {locale} expected None, got {got:?}");
        } else {
            assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {locale}");
        }
        checked += 1;
    }
    assert_eq!(checked, 105);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let en = cldr_data::measurement_data("en").unwrap().expect("en");
    assert_eq!(en["region"], "US");
    assert_eq!(en["measurement_system"], "US");
    assert_eq!(en["temperature_system"], "US");
    assert_eq!(en["paper_size"], "US-Letter");
    let en_gb = cldr_data::measurement_data("en-GB").unwrap().expect("en-GB");
    assert_eq!(en_gb["measurement_system"], "UK");
    assert_eq!(en_gb["paper_size"], "A4");
    let en_001 = cldr_data::measurement_data("en-001").unwrap().expect("en-001");
    assert_eq!(en_001["measurement_system"], "metric");
    assert_eq!(en_001["paper_size"], "A4");
    let en_ca = cldr_data::measurement_data("en-CA").unwrap().expect("en-CA");
    assert_eq!(en_ca["measurement_system"], "metric");
    assert_eq!(en_ca["paper_size"], "US-Letter");
    // The temperature-category override (MM: UK overall, metric for temperature).
    let my = cldr_data::measurement_data("my").unwrap().expect("my");
    assert_eq!(my["region"], "MM");
    assert_eq!(my["measurement_system"], "UK");
    assert_eq!(my["temperature_system"], "metric");
    // The ladder and the unknown-locale nil.
    assert_eq!(
        cldr_data::measurement_data("fr-FR").unwrap(),
        cldr_data::measurement_data("fr").unwrap()
    );
    assert_eq!(
        cldr_data::measurement_data("zh-Hant-TW").unwrap(),
        cldr_data::measurement_data("zh-Hant").unwrap()
    );
    assert!(cldr_data::measurement_data("xx").unwrap().is_none());
}
