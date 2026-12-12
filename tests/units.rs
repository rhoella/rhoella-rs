//! Unit-vocabulary parity (the units-domain model): the Rust core's
//! unit_name / unit_pattern / unit_compound_pattern must match the Ruby
//! reference exactly across the oracle cases — display names, per-count
//! patterns (the count derives the plural category through the
//! package's rules), the compound patterns, and the subtag-ladder
//! fallback (nil for a locale the package lacks).

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn units_match_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/units-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let form = case["form"].as_str().expect("form");
        let want = case["want"].as_str().map(str::to_string);
        let kind = case["kind"].as_str().expect("kind");
        let got = match kind {
            "name" => {
                let unit = case["unit"].as_str().expect("unit");
                cldr_data::unit_name(unit, locale, form).expect("unit_name")
            }
            "pattern" => {
                let unit = case["unit"].as_str().expect("unit");
                let count = case["count"].as_str().expect("count");
                cldr_data::unit_pattern(unit, count, locale, form).expect("unit_pattern")
            }
            "compound" => {
                let compound = case["compound"].as_str().expect("compound");
                let count = case["count"].as_str();
                cldr_data::unit_compound_pattern(compound, count, locale, form)
                    .expect("unit_compound_pattern")
            }
            other => panic!("unknown oracle kind {other:?}"),
        };
        assert_eq!(got, want, "{kind} {locale}/{form}: {case}");
        checked += 1;
    }
    assert!(checked > 6000, "oracle coverage collapsed: {checked}");
}

#[test]
fn the_unit_error_contract_is_loud() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    // An unknown form, compound or category, and a unit the package
    // does not carry, are loud CldrErrors — no English fallback.
    let error = cldr_data::unit_name("length-kilometer", "en-US", "wide").expect_err("form");
    assert!(format!("{error}").contains("unknown unit form"), "{error}");

    let error = cldr_data::unit_name("no-such-unit", "en-US", "long").expect_err("unit");
    assert!(
        format!("{error}").contains("no unit \"no-such-unit\""),
        "{error}"
    );

    let error =
        cldr_data::unit_compound_pattern("square", None, "en-US", "long").expect_err("compound");
    assert!(
        format!("{error}").contains("unknown unit compound"),
        "{error}"
    );

    let error = cldr_data::unit_compound_pattern("per", Some("1"), "en-US", "long")
        .expect_err("count on per");
    assert!(format!("{error}").contains("takes no count"), "{error}");
}

#[test]
fn unknown_count_categories_are_loud() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let error = cldr_data::unit_pattern("length-kilometer", "many-ish", "en-US", "long")
        .expect_err("category");
    assert!(
        format!("{error}").contains("unknown plural category"),
        "{error}"
    );
}
