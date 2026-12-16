//! The plural-ranges parity (rhoella/rhoella#187): the Rust core's
//! plural_range must match the Ruby reference exactly across the oracle
//! cases (4,932 rows): the per-locale category-pair tables, the numeric
//! derivation, the subtag ladder and the TR35 end-category default.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn plural_ranges_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/plural-ranges-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        let start = case["start"].as_str().expect("start");
        let end = case["end"].as_str().expect("end");
        let want = case["want"].as_str().expect("want");
        let got = cldr_data::plural_range(start, end, locale).expect("plural_range");
        assert_eq!(got, want, "{kind} {locale} {start}+{end}");
        checked += 1;
    }
    assert_eq!(checked, 4932);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(cldr_data::plural_range("1", "2", "en").unwrap(), "other");
    assert_eq!(cldr_data::plural_range("1", "2", "ru").unwrap(), "few");
    assert_eq!(cldr_data::plural_range("1", "5", "ru").unwrap(), "many");
    assert_eq!(cldr_data::plural_range("21", "22", "ru").unwrap(), "few");
    assert_eq!(cldr_data::plural_range("0", "1", "ar").unwrap(), "zero");
    assert_eq!(cldr_data::plural_range("one", "other", "en").unwrap(), "other");
    assert_eq!(cldr_data::plural_range("one", "one", "en").unwrap(), "one");
    // The TR35 default: the end category.
    assert_eq!(cldr_data::plural_range("zero", "two", "en").unwrap(), "two");
    assert_eq!(cldr_data::plural_range("1", "2", "bo").unwrap(), "other");
    assert_eq!(cldr_data::plural_range("1", "2", "xx").unwrap(), "other");
    assert_eq!(cldr_data::plural_range("one", "few", "xx").unwrap(), "few");
    // The subtag ladder.
    assert_eq!(cldr_data::plural_range("1", "2", "en-US").unwrap(), "other");
    assert_eq!(cldr_data::plural_range("1", "2", "ru-RU").unwrap(), "few");
    // Loud contract: an unknown plural category.
    let error = cldr_data::plural_range("bogus", "2", "en").unwrap_err();
    assert_eq!(
        format!("{error}"),
        "CldrError: unknown plural category \"bogus\""
    );
}
