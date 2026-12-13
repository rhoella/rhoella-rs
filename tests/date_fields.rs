//! Relative-date parity: the Rust core's date_field_name / relative_date
//! / relative_time_pattern must match the Ruby reference exactly across
//! the oracle cases — field display names, the exact relatives (a
//! locale that lacks an exact form is a lookup miss → None), and the
//! future/past relative-time patterns (the count derives the plural
//! category; the {0} stays the host's to fill), with the subtag-ladder
//! fallback (None for a locale the package lacks).

use rhoella::cldr_data;
use std::path::Path;

fn oracle() -> serde_json::Value {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/date-fields-oracle.json").expect("oracle"),
    )
    .expect("oracle parses")
}

#[test]
fn relative_dates_match_the_ruby_reference() {
    let oracle = oracle();

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let field = case["field"].as_str().expect("field");
        let want = case["want"].as_str().map(str::to_string);
        let got = match case["kind"].as_str().expect("kind") {
            "name" => cldr_data::date_field_name(field, locale).expect("date_field_name"),
            "relative" => {
                let offset = case["offset"].as_i64().expect("offset") as i32;
                cldr_data::relative_date(field, offset, locale).expect("relative_date")
            }
            "time" => {
                let count = case["count"].as_str().expect("count");
                let direction = case["direction"].as_str().expect("direction");
                cldr_data::relative_time_pattern(field, count, locale, direction)
                    .expect("relative_time_pattern")
            }
            other => panic!("unknown oracle kind {other:?}"),
        };
        assert_eq!(got, want, "{} {locale}/{field}: {case}", case["kind"]);
        checked += 1;
    }
    assert!(checked > 2_900, "oracle coverage collapsed: {checked}");
}

#[test]
fn the_relative_date_error_contract_is_loud() {
    let _ = oracle();

    let error = cldr_data::date_field_name("decade", "en-US").expect_err("field");
    assert!(format!("{error}").contains("unknown date field"), "{error}");

    let error = cldr_data::relative_time_pattern("day", "many-ish", "en-US", "future")
        .expect_err("category");
    assert!(
        format!("{error}").contains("unknown plural category"),
        "{error}"
    );

    let error = cldr_data::relative_time_pattern("day", "1", "en-US", "now")
        .expect_err("direction");
    assert!(
        format!("{error}").contains("unknown relative direction"),
        "{error}"
    );

    // A field that structurally carries no relative-time patterns
    // (weekday is name-only in CLDR) is loud, never silently empty.
    let error = cldr_data::relative_time_pattern("weekday", "1", "en-US", "future")
        .expect_err("weekday time");
    assert!(
        format!("{error}").contains("no \"one\" future pattern"),
        "{error}"
    );
}
