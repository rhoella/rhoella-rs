//! The locale-aliases parity (rhoella/rhoella#215): the Rust core's
//! canonical_locale must match the Ruby reference exactly across the
//! oracle cases (891 rows) — the Alias Rules loop, the BCP47 legacy rules,
//! the Territory Exception and the syntax canonicalization.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn locale_aliases_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/locale-aliases-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let want = case["want"].as_str().expect("want");
        let got = cldr_data::canonical_locale(locale).expect("canonical_locale");
        assert_eq!(got, want, "{locale}");
        checked += 1;
    }
    assert_eq!(checked, 891);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(cldr_data::canonical_locale("iw").unwrap(), "he");
    assert_eq!(cldr_data::canonical_locale("sh-RS").unwrap(), "sr-Latn-RS");
    assert_eq!(cldr_data::canonical_locale("en-UK").unwrap(), "en-GB");
    assert_eq!(cldr_data::canonical_locale("zh-guoyu").unwrap(), "zh");
    assert_eq!(cldr_data::canonical_locale("ru-SU").unwrap(), "ru-RU");
    assert_eq!(cldr_data::canonical_locale("uk-SU").unwrap(), "uk-UA");
    assert_eq!(cldr_data::canonical_locale("en-SU").unwrap(), "en-RU");
    assert_eq!(
        cldr_data::canonical_locale("und-hepburn-heploc").unwrap(),
        "und-alalc97"
    );
    assert_eq!(cldr_data::canonical_locale("zh-cmn-Hans").unwrap(), "zh-Hans");
    assert_eq!(
        cldr_data::canonical_locale("i-mingo").unwrap(),
        "see-x-i-mingo"
    );
    assert_eq!(cldr_data::canonical_locale("EN-us").unwrap(), "en-US");
    assert_eq!(
        cldr_data::canonical_locale("en-scouse-fonipa").unwrap(),
        "en-fonipa-scouse"
    );
    assert_eq!(cldr_data::canonical_locale("Latn-US").unwrap(), "und-Latn-US");
    assert_eq!(cldr_data::canonical_locale("root").unwrap(), "root");
    assert_eq!(cldr_data::canonical_locale("und").unwrap(), "und");
}
