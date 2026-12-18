//! The language-matching parity (rhoella/rhoella#233): the Rust core's
//! language_match_distance and language_matching must match the Ruby
//! reference exactly across the oracle cases (2,601 rows) — the ordered
//! pairs of the 51-locale probe set — plus the whole record.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn language_matching_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/language-matching-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    assert_eq!(
        cldr_data::language_matching().expect("language_matching"),
        oracle["language_matching"]
    );

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let desired = case["desired"].as_str().expect("desired");
        let supported = case["supported"].as_str().expect("supported");
        let want = case["want"].as_i64().expect("want");
        let got = cldr_data::language_match_distance(desired, supported).expect("distance");
        assert_eq!(got, want, "{desired} -> {supported}");
        checked += 1;
    }
    assert_eq!(checked, 2601);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::language_match_distance("en-AU", "en-GB").unwrap(),
        3
    );
    assert_eq!(
        cldr_data::language_match_distance("en-US", "en-GB").unwrap(),
        5
    );
    assert_eq!(
        cldr_data::language_match_distance("es-419", "es-AR").unwrap(),
        4
    );
    assert_eq!(
        cldr_data::language_match_distance("es-419", "es-ES").unwrap(),
        5
    );
    assert_eq!(
        cldr_data::language_match_distance("zh-Hant", "zh-Hans").unwrap(),
        54
    );
    assert_eq!(
        cldr_data::language_match_distance("nb", "no").unwrap(),
        1
    );
    assert_eq!(
        cldr_data::language_match_distance("ja-Hrkt", "ja-Jpan").unwrap(),
        5
    );
    assert_eq!(
        cldr_data::language_match_distance("ja-Jpan", "ja-Hrkt").unwrap(),
        50
    );
    assert_eq!(
        cldr_data::language_match_distance("en", "fr").unwrap(),
        84
    );
    assert_eq!(
        cldr_data::language_match_distance("und", "en").unwrap(),
        134
    );
    assert_eq!(
        cldr_data::language_match_distance("en-AU", "en-AU").unwrap(),
        0
    );

    let data = cldr_data::language_matching().unwrap();
    assert_eq!(
        data["language_match"].as_array().unwrap().len(),
        381
    );
    assert_eq!(data["paradigm_locales"].as_array().unwrap().len(), 6);
    let americas = data["match_variable_regions"]["$americas"]
        .as_array()
        .unwrap();
    assert_eq!(americas.len(), 64);
    assert!(americas.iter().any(|item| item == "419"));
    assert!(americas.iter().any(|item| item == "US"));
}
