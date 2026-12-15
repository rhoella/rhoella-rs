//! The non-gregorian calendar parity (rhoella/rhoella#169): the Rust
//! core's `calendar_symbols_in` must match the Ruby reference exactly
//! across the oracle cases — 204 full symbol tables (17 calendars ×
//! the 12 CORE_LOCALES) and 1,632 month-1 probes (96 locales × 17
//! calendars) — plus the subtag ladder, the unknown-calendar loudness
//! and the locale-miss nil.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn calendar_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/calendar-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    let mut tables = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        let calendar = case["calendar"].as_str().expect("calendar");
        let got = cldr_data::calendar_symbols_in(locale, calendar).expect("calendar_symbols_in");
        match kind {
            "table" => {
                assert_eq!(got.expect("table"), case["want"], "table {locale} {calendar}");
                tables += 1;
            }
            "month" => {
                let want = case["want"].as_str();
                let month = got
                    .as_ref()
                    .and_then(|table| table["months"]["format"]["wide"]["1"].as_str());
                assert_eq!(month, want, "month {locale} {calendar}");
            }
            other => panic!("unknown oracle kind {other:?}"),
        }
        checked += 1;
    }
    assert_eq!(tables, 204);
    assert_eq!(checked, 1836);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    // The default path stays gregorian; the new path selects any calendar.
    let gregorian = cldr_data::calendar_symbols("en").unwrap().unwrap();
    assert_eq!(gregorian["months"]["format"]["wide"]["1"], "January");
    assert_eq!(
        cldr_data::calendar_symbols_in("en", "gregorian").unwrap().unwrap(),
        gregorian
    );
    assert_eq!(
        cldr_data::calendar_symbols_in("en", "hebrew").unwrap().unwrap()["months"]["format"]["wide"]
            ["1"],
        "Tishri"
    );
    assert_eq!(
        cldr_data::calendar_symbols_in("en", "islamic").unwrap().unwrap()["months"]["format"]["wide"]
            ["1"],
        "Muharram"
    );
    assert_eq!(
        cldr_data::calendar_symbols_in("zh", "chinese").unwrap().unwrap()["months"]["format"]["wide"]
            ["1"],
        "正月"
    );
    // The subtag ladder resolves inherited locales for every calendar.
    assert_eq!(
        cldr_data::calendar_symbols_in("en-US", "buddhist").unwrap().unwrap()["months"]["format"]
            ["wide"]["1"],
        "January"
    );
    // Chinese/dangi carry empty era maps; Japanese eras are numeric keys;
    // Hebrew keeps the leap-month key verbatim.
    let chinese = cldr_data::calendar_symbols_in("en", "chinese").unwrap().unwrap();
    assert_eq!(chinese["eras"], serde_json::json!({"wide": {}, "abbreviated": {}, "narrow": {}}));
    let japanese = cldr_data::calendar_symbols_in("en", "japanese").unwrap().unwrap();
    assert_eq!(japanese["eras"]["abbreviated"]["236"], "Reiwa");
    let hebrew = cldr_data::calendar_symbols_in("en", "hebrew").unwrap().unwrap();
    assert_eq!(hebrew["months"]["format"]["wide"]["7-yeartype-leap"], "Adar II");
    // Quiet lookup: an unknown locale is nil.
    assert!(cldr_data::calendar_symbols_in("xx", "buddhist").unwrap().is_none());
    // Loud contract: an unknown calendar name.
    let error = cldr_data::calendar_symbols_in("en", "mayan").unwrap_err();
    assert_eq!(
        format!("{error}"),
        "CldrError: unknown calendar \"mayan\" (gregorian, buddhist, chinese, coptic, \
         dangi, ethiopic, ethiopic-amete-alem, hebrew, indian, islamic, islamic-civil, \
         islamic-rgsa, islamic-tbla, islamic-umalqura, japanese, persian, roc)"
    );
}
