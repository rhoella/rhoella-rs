//! The supplemental calendar vocabulary parity (rhoella/rhoella#196): the
//! Rust core's calendar_preference and time_data must match the Ruby
//! reference exactly across the oracle cases (210 rows) — the per-locale
//! calendar preference lists and hour-cycle records, the subtag ladder
//! rows and the unknown-locale nil.

use rhoella::cldr_data;
use serde_json::json;
use std::path::Path;

#[test]
fn calendar_supplemental_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/calendar-supplemental-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        let got = match kind {
            "calendar_preference" => {
                cldr_data::calendar_preference(locale).expect("calendar_preference")
            }
            "time_data" => cldr_data::time_data(locale).expect("time_data"),
            other => panic!("unknown oracle kind {other:?}"),
        };
        if case["want"].is_null() {
            assert!(got.is_none(), "{kind} {locale} expected None, got {got:?}");
        } else {
            assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {locale}");
        }
        checked += 1;
    }
    assert_eq!(checked, 210);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::calendar_preference("en").unwrap().unwrap(),
        json!(["gregorian"])
    );
    assert_eq!(
        cldr_data::calendar_preference("ja").unwrap().unwrap(),
        json!(["gregorian", "japanese"])
    );
    assert_eq!(
        cldr_data::calendar_preference("th").unwrap().unwrap(),
        json!(["buddhist", "gregorian"])
    );
    assert_eq!(
        cldr_data::calendar_preference("zh-Hant").unwrap().unwrap(),
        json!(["gregorian", "roc", "chinese"])
    );
    assert_eq!(
        cldr_data::calendar_preference("fa").unwrap().unwrap(),
        json!(["persian", "gregorian", "islamic", "islamic-civil", "islamic-tbla"])
    );
    assert_eq!(
        cldr_data::calendar_preference("hi").unwrap().unwrap(),
        json!(["gregorian", "indian"])
    );
    let en = cldr_data::time_data("en").unwrap().unwrap();
    assert_eq!(en["preferred"], "h");
    assert_eq!(en["allowed"], json!(["h", "hb", "H", "hB"]));
    let en_gb = cldr_data::time_data("en-GB").unwrap().unwrap();
    assert_eq!(en_gb["preferred"], "H");
    assert_eq!(en_gb["allowed"], json!(["H", "h", "hb", "hB"]));
    let ja = cldr_data::time_data("ja").unwrap().unwrap();
    assert_eq!(ja["allowed"], json!(["H", "K", "h"]));
    let fr_ca = cldr_data::time_data("fr-CA").unwrap().unwrap();
    assert_eq!(fr_ca["preferred"], "H");
    assert_eq!(fr_ca["allowed"], json!(["H", "h", "hB"]));
    let es = cldr_data::time_data("es").unwrap().unwrap();
    assert_eq!(es["allowed"], json!(["H", "h", "hB", "hb"]));
    let es_419 = cldr_data::time_data("es-419").unwrap().unwrap();
    assert_eq!(es_419["preferred"], "h");
    let en_150 = cldr_data::time_data("en-150").unwrap().unwrap();
    assert_eq!(en_150["preferred"], "H");
    assert_eq!(en_150["allowed"], json!(["H", "h"]));
    // The subtag ladder.
    assert_eq!(
        cldr_data::calendar_preference("ja-JP").unwrap(),
        cldr_data::calendar_preference("ja").unwrap()
    );
    assert_eq!(
        cldr_data::time_data("fr-FR").unwrap(),
        cldr_data::time_data("fr").unwrap()
    );
    assert!(cldr_data::calendar_preference("xx").unwrap().is_none());
    assert!(cldr_data::time_data("xx").unwrap().is_none());
}
