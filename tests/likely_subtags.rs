//! The likely-subtags parity (rhoella/rhoella#209): the Rust core's
//! maximize_locale and minimize_locale must match the Ruby reference
//! exactly across the oracle cases (1,156 rows) — TR35's Add Likely
//! Subtags lookup order, the Zzzz/ZZ stripping, the und filling and the
//! Remove Likely Subtags trials.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn likely_subtags_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/likely-subtags-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        let want = case["want"].as_str().map(str::to_string);
        let got = match kind {
            "maximize" => cldr_data::maximize_locale(locale).expect("maximize_locale"),
            "minimize" => {
                let favor = case["favor"].as_str().expect("favor");
                cldr_data::minimize_locale(locale, favor).expect("minimize_locale")
            }
            other => panic!("unknown oracle kind {other:?}"),
        };
        assert_eq!(got, want, "{kind} {locale}");
        checked += 1;
    }
    assert_eq!(checked, 1156);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::maximize_locale("en").unwrap().as_deref(),
        Some("en-Latn-US")
    );
    assert_eq!(
        cldr_data::maximize_locale("zh-TW").unwrap().as_deref(),
        Some("zh-Hant-TW")
    );
    assert_eq!(
        cldr_data::maximize_locale("und-TW").unwrap().as_deref(),
        Some("zh-Hant-TW")
    );
    assert_eq!(
        cldr_data::maximize_locale("und-Arab-AF").unwrap().as_deref(),
        Some("fa-Arab-AF")
    );
    assert_eq!(
        cldr_data::maximize_locale("en-ZZ").unwrap().as_deref(),
        Some("en-Latn-US")
    );
    assert_eq!(
        cldr_data::maximize_locale("en-Latn-US").unwrap().as_deref(),
        Some("en-Latn-US")
    );
    assert_eq!(
        cldr_data::maximize_locale("EN-us").unwrap().as_deref(),
        Some("en-Latn-US")
    );
    assert_eq!(
        cldr_data::maximize_locale("en_US").unwrap().as_deref(),
        Some("en-Latn-US")
    );
    assert_eq!(cldr_data::maximize_locale("xx").unwrap(), None);

    assert_eq!(
        cldr_data::minimize_locale("zh-Hant", "region").unwrap().as_deref(),
        Some("zh-TW")
    );
    assert_eq!(
        cldr_data::minimize_locale("zh-TW", "script").unwrap().as_deref(),
        Some("zh-Hant")
    );
    assert_eq!(
        cldr_data::minimize_locale("sr-ME", "region").unwrap().as_deref(),
        Some("sr-ME")
    );
    assert_eq!(
        cldr_data::minimize_locale("de-Latn-DE", "region").unwrap().as_deref(),
        Some("de")
    );
    assert_eq!(cldr_data::minimize_locale("xx", "region").unwrap(), None);

    let error = cldr_data::minimize_locale("en", "x").unwrap_err();
    assert_eq!(
        format!("{error}"),
        "CldrError: unknown minimize favor \"x\" (region, script)"
    );
}
