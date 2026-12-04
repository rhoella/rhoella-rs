//! Unit parity (rhoella#40): the Rust core's unit surfaces must match
//! the Ruby reference exactly (JSON-equal) across the oracle cases —
//! display names in three forms, pluralized patterns per count, and the
//! compound patterns, over every baked locale. Missing units are loud,
//! never an English fallback.

use rhoella::cldr_data;
use std::path::Path;

fn load_fixtures() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
}

fn count_string(value: &serde_json::Value) -> String {
    match value.as_i64() {
        Some(int) => int.to_string(),
        None => value.as_f64().expect("count").to_string(),
    }
}

#[test]
fn unit_names_match_the_ruby_reference() {
    load_fixtures();
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/units-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"]["names"].as_array().expect("names") {
        let unit = case[0].as_str().expect("unit");
        let locale = case[1].as_str().expect("locale");
        let form = case[2].as_str().expect("form");
        let want = case[3].as_str().map(str::to_string);
        let got = cldr_data::unit_name(unit, locale, form).expect("unit_name");
        assert_eq!(got, want, "unit_name({unit:?}, {locale:?}, {form:?})");
        checked += 1;
    }
    assert!(checked >= 8000, "oracle coverage collapsed: {checked}");
}

#[test]
fn unit_patterns_match_the_ruby_reference() {
    load_fixtures();
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/units-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"]["patterns"].as_array().expect("patterns") {
        let unit = case[0].as_str().expect("unit");
        let count = count_string(&case[1]);
        let locale = case[2].as_str().expect("locale");
        let form = case[3].as_str().expect("form");
        let want = case[4].as_str().map(str::to_string);
        let got = cldr_data::unit_pattern(unit, &count, locale, form).expect("unit_pattern");
        assert_eq!(
            got, want,
            "unit_pattern({unit:?}, {count:?}, {locale:?}, {form:?})"
        );
        checked += 1;
    }
    assert!(checked >= 6000, "oracle coverage collapsed: {checked}");
}

#[test]
fn unit_compounds_match_the_ruby_reference() {
    load_fixtures();
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/units-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"]["compounds"].as_array().expect("compounds") {
        let kind = case[0].as_str().expect("kind");
        let locale = case[1].as_str().expect("locale");
        let form = case[2].as_str().expect("form");
        let want = case[3].as_str().map(str::to_string);
        let got = cldr_data::unit_compound_pattern(kind, locale, form).expect("compound");
        assert_eq!(
            got, want,
            "unit_compound_pattern({kind:?}, {locale:?}, {form:?})"
        );
        checked += 1;
    }
    assert!(checked >= 1000, "oracle coverage collapsed: {checked}");
}

#[test]
fn missing_units_are_loud() {
    load_fixtures();
    let error = cldr_data::unit_name("length-nonesuch", "en", "long").expect_err("missing unit");
    assert!(
        format!("{error}").contains("carries no unit \"length-nonesuch\""),
        "unexpected error: {error}"
    );
    let error =
        cldr_data::unit_pattern("length-nonesuch", "2", "en", "long").expect_err("missing unit");
    assert!(
        format!("{error}").contains("carries no unit \"length-nonesuch\""),
        "unexpected error: {error}"
    );
}

#[test]
fn unknown_locales_fall_back_to_none() {
    load_fixtures();
    assert_eq!(
        cldr_data::unit_name("length-kilometer", "xx-YY", "long").expect("unknown locale"),
        None
    );
    assert_eq!(
        cldr_data::unit_pattern("length-kilometer", "2", "xx-YY", "long").expect("unknown locale"),
        None
    );
    assert_eq!(
        cldr_data::unit_compound_pattern("per", "xx-YY", "long").expect("unknown locale"),
        None
    );
}

#[test]
fn partial_data_is_loud_where_it_is_missing() {
    load_fixtures();
    // CLDR 49's de draft carries patterns but no display name for
    // duration-day-person.
    let error = cldr_data::unit_name("duration-day-person", "de", "long").expect_err("no name");
    assert!(
        format!("{error}").contains("no display name"),
        "unexpected error: {error}"
    );
    assert_eq!(
        cldr_data::unit_pattern("duration-day-person", "2", "de", "long").expect("pattern"),
        Some("{0} Tage".to_string())
    );
}

#[test]
fn unknown_form_and_compound_kind_are_loud() {
    load_fixtures();
    let error = cldr_data::unit_name("length-kilometer", "en", "wide").expect_err("unknown form");
    assert!(
        format!("{error}").contains("unknown unit form"),
        "unexpected error: {error}"
    );
    let error =
        cldr_data::unit_compound_pattern("perUnit", "en", "long").expect_err("unknown kind");
    assert!(
        format!("{error}").contains("no compound unit pattern"),
        "unexpected error: {error}"
    );
}
