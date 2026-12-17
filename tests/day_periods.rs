//! The day-period rules parity (rhoella/rhoella#199): the Rust core's
//! day_period_rules and day_period must match the Ruby reference exactly
//! across the oracle cases (1,523 rows) — the rule tables per locale, the
//! time-to-period evaluation (fixed at points first, then the covering
//! interval), the selection variant, the ladder and the TR35 am/pm
//! fallback.

use rhoella::cldr_data;
use serde_json::json;
use std::path::Path;

#[test]
fn day_periods_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/day-periods-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        match kind {
            "rules" => {
                let got = cldr_data::day_period_rules(locale).expect("day_period_rules");
                if case["want"].is_null() {
                    assert!(got.is_none(), "rules {locale} expected None, got {got:?}");
                } else {
                    assert_eq!(got.as_ref(), Some(&case["want"]), "rules {locale}");
                }
            }
            "day_period" => {
                let time = case["time"].as_str().expect("time");
                let rule_type = case["type"].as_str().expect("type");
                let got = cldr_data::day_period(time, locale, rule_type).expect("day_period");
                assert_eq!(got, case["want"], "day_period {locale} {time} {rule_type}");
            }
            other => panic!("unknown oracle kind {other:?}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 1523);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let en = cldr_data::day_period_rules("en").unwrap().unwrap();
    assert_eq!(en["format"]["noon"], json!({"at": "12:00"}));
    assert_eq!(en["format"]["night1"], json!({"from": "21:00", "before": "24:00"}));
    assert!(en["selection"].get("noon").is_none());
    assert_eq!(
        cldr_data::day_period("00:00", "en", "format").unwrap(),
        "midnight"
    );
    assert_eq!(
        cldr_data::day_period("00:01", "en", "format").unwrap(),
        "morning1"
    );
    assert_eq!(cldr_data::day_period("12:00", "en", "format").unwrap(), "noon");
    assert_eq!(
        cldr_data::day_period("12:01", "en", "format").unwrap(),
        "afternoon1"
    );
    assert_eq!(cldr_data::day_period("21:00", "en", "format").unwrap(), "night1");
    // Midnight-spanning intervals.
    assert_eq!(cldr_data::day_period("23:00", "bg", "format").unwrap(), "night1");
    assert_eq!(cldr_data::day_period("03:59", "bg", "format").unwrap(), "night1");
    assert_eq!(cldr_data::day_period("04:00", "bg", "format").unwrap(), "morning1");
    assert_eq!(cldr_data::day_period("23:00", "ja", "format").unwrap(), "night2");
    // The selection variant.
    assert_eq!(
        cldr_data::day_period("12:00", "en", "selection").unwrap(),
        "afternoon1"
    );
    assert_eq!(
        cldr_data::day_period("00:00", "en", "selection").unwrap(),
        "morning1"
    );
    // The TR35 am/pm fallback.
    assert_eq!(cldr_data::day_period("10:00", "be", "format").unwrap(), "am");
    assert_eq!(cldr_data::day_period("13:00", "be", "format").unwrap(), "pm");
    assert_eq!(cldr_data::day_period("12:00", "xx", "format").unwrap(), "pm");
    assert!(cldr_data::day_period_rules("be").unwrap().is_none());
    assert!(cldr_data::day_period_rules("xx").unwrap().is_none());
    // The ladder.
    assert_eq!(
        cldr_data::day_period("12:00", "zh-Hant-TW", "format").unwrap(),
        cldr_data::day_period("12:00", "zh", "format").unwrap()
    );
    // Loud contract.
    let error = cldr_data::day_period("12:00", "en", "other").unwrap_err();
    assert_eq!(
        format!("{error}"),
        "CldrError: unknown day period rule type \"other\" (format, selection)"
    );
    let error = cldr_data::day_period("25:00", "en", "format").unwrap_err();
    assert_eq!(
        format!("{error}"),
        "CldrError: invalid time \"25:00\" (HH:MM, 00:00-23:59)"
    );
}
