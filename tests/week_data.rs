//! The week-data parity (rhoella/rhoella#190): the Rust core's
//! week_data must match the Ruby reference exactly across the oracle
//! cases — every baked locale's resolved weekData record, the subtag
//! ladder rows and the unknown-locale nil.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn week_data_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/week-data-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        let got = cldr_data::week_data(locale).expect("week_data");
        if case["want"].is_null() {
            assert!(got.is_none(), "{kind} {locale} expected None, got {got:?}");
        } else {
            assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {locale}");
        }
        checked += 1;
    }
    assert_eq!(checked, 105);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let en = cldr_data::week_data("en").unwrap().expect("en");
    assert_eq!(en["region"], "US");
    assert_eq!(en["first_day"], "sun");
    assert_eq!(en["min_days"], 1);
    assert_eq!(en["weekend_start"], "sat");
    assert_eq!(en["weekend_end"], "sun");
    assert_eq!(en["week_of_preference"][0], "weekOfDate");
    let en_gb = cldr_data::week_data("en-GB").unwrap().expect("en-GB");
    assert_eq!(en_gb["first_day"], "mon");
    assert_eq!(en_gb["min_days"], 4);
    let en_in = cldr_data::week_data("en-IN").unwrap().expect("en-IN");
    assert_eq!(en_in["weekend_start"], "sun");
    assert_eq!(en_in["weekend_end"], "sun");
    let ar = cldr_data::week_data("ar").unwrap().expect("ar");
    assert_eq!(ar["region"], "EG");
    assert_eq!(ar["first_day"], "sat");
    assert_eq!(ar["weekend_start"], "fri");
    assert_eq!(ar["weekend_end"], "sat");
    // The likely region for regionless locales, and the 001 fallback.
    let zh_hant = cldr_data::week_data("zh-Hant").unwrap().expect("zh-Hant");
    assert_eq!(zh_hant["region"], "TW");
    assert_eq!(zh_hant["first_day"], "sun");
    let es_419 = cldr_data::week_data("es-419").unwrap().expect("es-419");
    assert_eq!(es_419["region"], "419");
    assert_eq!(es_419["first_day"], "mon");
    // The subtag ladder.
    assert_eq!(
        cldr_data::week_data("fr-FR").unwrap(),
        cldr_data::week_data("fr").unwrap()
    );
    assert_eq!(
        cldr_data::week_data("zh-Hant-TW").unwrap(),
        cldr_data::week_data("zh-Hant").unwrap()
    );
    assert!(cldr_data::week_data("xx").unwrap().is_none());
}
