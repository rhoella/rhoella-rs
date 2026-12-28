//! The composed-unit vocabulary parity (rhoella/rhoella#168):
//! unit_sequence, duration_pattern, coordinate_unit_name and
//! coordinate_unit_pattern must match the Ruby reference exactly
//! across the oracle cases — the mixed-unit listPattern composition,
//! the durationUnit patterns, the coordinateUnit display names and
//! direction templates, the subtag ladder and the misses.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn mixed_units_match_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/mixed-units-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let kind = case["kind"].as_str().expect("kind");
        let want = case["want"].as_str().map(str::to_string);
        let got = match kind {
            "sequence" => {
                let form = case["form"].as_str().expect("form");
                let items: Vec<&str> = case["items"]
                    .as_array()
                    .expect("items")
                    .iter()
                    .map(|item| item.as_str().expect("item"))
                    .collect();
                Some(cldr_data::unit_sequence(&items, locale, form).expect("unit_sequence"))
            }
            "duration" => {
                let kind = case["type"].as_str().expect("type");
                cldr_data::duration_pattern(kind, locale).expect("duration_pattern")
            }
            "coordinate_name" => {
                let form = case["form"].as_str().expect("form");
                cldr_data::coordinate_unit_name(locale, form).expect("coordinate_unit_name")
            }
            "coordinate_pattern" => {
                let form = case["form"].as_str().expect("form");
                let direction = case["direction"].as_str().expect("direction");
                cldr_data::coordinate_unit_pattern(direction, locale, form)
                    .expect("coordinate_unit_pattern")
            }
            other => panic!("unknown oracle kind {other:?}"),
        };
        assert_eq!(got, want, "{kind} {locale}: {case}");
        checked += 1;
    }
    assert!(checked > 800, "oracle coverage collapsed: {checked}");
}

#[test]
fn the_laws() {
    // The binary's tests run in parallel: this one loads the fixture
    // itself instead of depending on the oracle test's ordering.
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    assert_eq!(
        cldr_data::unit_sequence(&["1 h", "2 min", "3 s"], "de", "long").unwrap(),
        "1 h, 2 min und 3 s"
    );
    assert_eq!(
        cldr_data::unit_sequence(&["1 m", "30 cm"], "xx", "long").unwrap(),
        "1 m, 30 cm"
    );
    assert_eq!(
        cldr_data::duration_pattern("hms", "en-US").unwrap().as_deref(),
        Some("h:mm:ss")
    );
    assert_eq!(
        cldr_data::coordinate_unit_name("en-US", "long").unwrap().as_deref(),
        Some("cardinal direction")
    );
    assert_eq!(
        cldr_data::coordinate_unit_pattern("east", "en-US", "short").unwrap().as_deref(),
        Some("{0} E")
    );
    assert!(cldr_data::duration_pattern("hm", "no").unwrap().is_none());
    assert!(cldr_data::coordinate_unit_name("no", "long").unwrap().is_none());
    assert!(cldr_data::unit_sequence(&["1 m"], "en-US", "wide").is_err());
    assert!(cldr_data::duration_pattern("msx", "en-US").is_err());
    assert!(cldr_data::coordinate_unit_pattern("up", "en-US", "long").is_err());
}
