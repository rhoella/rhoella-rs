//! The unit preferences parity (rhoella/rhoella#202): the Rust core's
//! unit_preferences and unit_preference must match the Ruby reference
//! exactly across the oracle cases (3,972 rows) — the resolved territory
//! records, the 96-locale × 41-pair grid, the TR35 usage truncation, the
//! ladder and the unknown-locale nil.

use rhoella::cldr_data;
use serde_json::json;
use std::path::Path;

#[test]
fn unit_preferences_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/unit-preferences-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        match kind {
            "preferences" => {
                let got = cldr_data::unit_preferences(locale).expect("unit_preferences");
                if case["want"].is_null() {
                    assert!(
                        got.is_none(),
                        "preferences {locale} expected None, got {got:?}"
                    );
                } else {
                    assert_eq!(got.as_ref(), Some(&case["want"]), "preferences {locale}");
                }
            }
            "preference" => {
                let category = case["category"].as_str().expect("category");
                let usage = case["usage"].as_str().expect("usage");
                let got = cldr_data::unit_preference(category, locale, usage)
                    .expect("unit_preference");
                if case["want"].is_null() {
                    assert!(
                        got.is_none(),
                        "preference {locale} {category}/{usage} expected None, got {got:?}"
                    );
                } else {
                    assert_eq!(
                        got.as_ref(),
                        Some(&case["want"]),
                        "preference {locale} {category}/{usage}"
                    );
                }
            }
            other => panic!("unknown oracle kind {other:?}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 3972);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let en = cldr_data::unit_preferences("en").unwrap().unwrap();
    assert_eq!(
        en["length"]["default"],
        json!([{"unit": "mile"}, {"unit": "foot"}, {"unit": "inch"}])
    );
    assert_eq!(
        en["length"]["road"],
        json!([
            {"unit": "mile", "geq": 0.5},
            {"unit": "foot", "geq": 100.0},
            {"unit": "foot", "geq": 10.0},
            {"unit": "foot"}
        ])
    );
    assert_eq!(
        en["temperature"]["default"],
        json!([{"unit": "fahrenheit"}])
    );
    assert_eq!(en.as_object().unwrap().len(), 15);

    assert_eq!(
        cldr_data::unit_preference("area", "en", "land").unwrap().unwrap(),
        json!([{"unit": "acre"}])
    );
    // TR35 usage truncation toward default.
    assert_eq!(
        cldr_data::unit_preference("area", "en", "land-agriculture-grain").unwrap(),
        cldr_data::unit_preference("area", "en", "land").unwrap()
    );
    assert_eq!(
        cldr_data::unit_preference("length", "en", "person-height-imperial").unwrap(),
        cldr_data::unit_preference("length", "en", "person-height").unwrap()
    );
    assert_eq!(
        cldr_data::unit_preference("length", "en", "unknown-usage-name").unwrap(),
        cldr_data::unit_preference("length", "en", "default").unwrap()
    );

    // Territory resolution through the locale's region.
    assert_eq!(
        cldr_data::unit_preferences("en-001").unwrap().unwrap()["length"]["default"],
        json!([{"unit": "kilometer"}, {"unit": "meter"}, {"unit": "centimeter"}])
    );
    assert_eq!(
        cldr_data::unit_preferences("fr-CA").unwrap().unwrap()["length"]["person-height"],
        json!([{"unit": "foot-and-inch", "geq": 3.0}, {"unit": "inch"}])
    );
    assert_eq!(
        cldr_data::unit_preferences("ja").unwrap().unwrap()["temperature"]["default"],
        json!([{"unit": "celsius"}])
    );

    // The ladder and the unknown-locale nil.
    assert_eq!(
        cldr_data::unit_preferences("fr-FR").unwrap(),
        cldr_data::unit_preferences("fr").unwrap()
    );
    assert_eq!(
        cldr_data::unit_preferences("zh-Hant-TW").unwrap(),
        cldr_data::unit_preferences("zh-Hant").unwrap()
    );
    assert!(cldr_data::unit_preferences("xx").unwrap().is_none());
    assert!(cldr_data::unit_preference("length", "xx", "default")
        .unwrap()
        .is_none());

    // Loud contract: an unknown category before locale resolution.
    let error = cldr_data::unit_preference("bogus", "en", "default").unwrap_err();
    assert_eq!(
        format!("{error}"),
        "CldrError: unknown unit category \"bogus\" (area, concentration, consumption, duration, energy, force, length, mass, mass-density, power, pressure, speed, temperature, volume, year-duration)"
    );
}
