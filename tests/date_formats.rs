//! Date/time format-pattern parity: the Rust core's date_pattern /
//! date_skeleton must match the Ruby reference exactly across the
//! oracle cases — the twelve standard patterns (date / time / datetime
//! × full/long/medium/short; a datetime pattern composes date and time
//! through {1}/{0}, which stay the host's to fill) and the
//! availableFormats skeleton lookups, with the subtag-ladder fallback
//! (None for a locale the package lacks).

use rhoella::cldr_data;
use std::path::Path;

fn oracle() -> serde_json::Value {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/date-formats-oracle.json").expect("oracle"),
    )
    .expect("oracle parses")
}

#[test]
fn date_patterns_match_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle = oracle();

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let want = case["want"].as_str().map(str::to_string);
        let got = match case["kind"].as_str().expect("kind") {
            "pattern" => {
                let kind = case["date_kind"].as_str().expect("date_kind");
                let width = case["width"].as_str().expect("width");
                cldr_data::date_pattern(locale, kind, width).expect("date_pattern")
            }
            "skeleton" => {
                let skeleton = case["skeleton"].as_str().expect("skeleton");
                cldr_data::date_skeleton(locale, skeleton).expect("date_skeleton")
            }
            other => panic!("unknown oracle kind {other:?}"),
        };
        assert_eq!(got, want, "{} {locale}: {case}", case["kind"]);
        checked += 1;
    }
    assert!(checked > 600, "oracle coverage collapsed: {checked}");
}

#[test]
fn the_date_error_contract_is_loud() {
    let _ = oracle();

    let error = cldr_data::date_pattern("en-US", "week", "long").expect_err("kind");
    assert!(format!("{error}").contains("unknown date kind"), "{error}");

    let error = cldr_data::date_pattern("en-US", "date", "tiny").expect_err("width");
    assert!(
        format!("{error}").contains("unknown date format"),
        "{error}"
    );
}
