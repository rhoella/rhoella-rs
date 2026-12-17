//! The parent-locales parity (rhoella/rhoella#206): the Rust core's
//! parent_locale and collation_parent must match the Ruby reference
//! exactly across the oracle cases (359 rows) — the explicit overrides,
//! the nonlikelyScript rule, the default truncation and the collation
//! overrides.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn parent_locales_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/parent-locales-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        match kind {
            "parent_locale" => {
                let got = cldr_data::parent_locale(locale).expect("parent_locale");
                assert_eq!(
                    got,
                    case["want"].as_str().expect("want"),
                    "parent_locale {locale}"
                );
            }
            "collation_parent" => {
                let got = cldr_data::collation_parent(locale).expect("collation_parent");
                let want = case["want"].as_str().map(str::to_string);
                assert_eq!(got, want, "collation_parent {locale}");
            }
            other => panic!("unknown oracle kind {other:?}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 359);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(cldr_data::parent_locale("en-AU").unwrap(), "en-001");
    assert_eq!(cldr_data::parent_locale("es-419").unwrap(), "es");
    assert_eq!(cldr_data::parent_locale("es-AR").unwrap(), "es-419");
    assert_eq!(cldr_data::parent_locale("zh-Hant").unwrap(), "und");
    assert_eq!(cldr_data::parent_locale("zh-Hant-MO").unwrap(), "zh-Hant-HK");
    assert_eq!(cldr_data::parent_locale("hi-Latn").unwrap(), "en-IN");
    assert_eq!(cldr_data::parent_locale("en-US").unwrap(), "en");
    assert_eq!(cldr_data::parent_locale("en_GB").unwrap(), "en-001");
    assert_eq!(cldr_data::parent_locale("en-Latn-US").unwrap(), "en-Latn");
    assert_eq!(cldr_data::parent_locale("en-Latn").unwrap(), "en");
    assert_eq!(cldr_data::parent_locale("ru-Latn").unwrap(), "und");
    assert_eq!(cldr_data::parent_locale("en").unwrap(), "und");
    assert_eq!(cldr_data::parent_locale("und").unwrap(), "und");
    assert_eq!(cldr_data::parent_locale("xx-YY").unwrap(), "xx");
    assert_eq!(cldr_data::parent_locale("xx").unwrap(), "und");
    assert_eq!(cldr_data::parent_locale("zh-Hant-TW").unwrap(), "zh-Hant");

    assert_eq!(
        cldr_data::collation_parent("yue").unwrap().as_deref(),
        Some("zh-Hant")
    );
    assert_eq!(
        cldr_data::collation_parent("yue-CN").unwrap().as_deref(),
        Some("zh-Hans")
    );
    assert_eq!(cldr_data::collation_parent("yue-Hant-CN").unwrap(), None);
    assert_eq!(cldr_data::collation_parent("en").unwrap(), None);
}
