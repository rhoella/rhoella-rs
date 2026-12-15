//! Date interval-format parity (rhoella/rhoella#166): the Rust core's
//! date_interval_patterns / date_interval_pattern / interval_format_fallback
//! must match the Ruby reference exactly across the oracle cases — the
//! skeleton greatest-difference maps, the composed patterns (a difference
//! the skeleton lacks resolves to the locale's intervalFormatFallback),
//! the fallback templates across the script set, and the subtag-ladder
//! fallback (None for a locale the package lacks). The {0}/{1}
//! placeholders stay the host's to fill.

use rhoella::cldr_data;
use std::path::Path;

fn oracle() -> serde_json::Value {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/date-intervals-oracle.json").expect("oracle"),
    )
    .expect("oracle parses")
}

#[test]
fn date_intervals_match_the_ruby_reference() {
    let oracle = oracle();

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let want = if case["want"].is_null() {
            None
        } else {
            Some(case["want"].clone())
        };
        let got = match case["kind"].as_str().expect("kind") {
            "patterns" => {
                let skeleton = case["skeleton"].as_str().expect("skeleton");
                cldr_data::date_interval_patterns(locale, skeleton).expect("patterns")
            }
            "pattern" => {
                let skeleton = case["skeleton"].as_str().expect("skeleton");
                let diff = case["diff"].as_str().expect("diff");
                cldr_data::date_interval_pattern(locale, skeleton, diff)
                    .expect("date_interval_pattern")
                    .map(|pattern| serde_json::Value::String(pattern))
            }
            "fallback" => cldr_data::interval_format_fallback(locale)
                .expect("fallback")
                .map(|fallback| serde_json::Value::String(fallback)),
            other => panic!("unknown oracle kind {other:?}"),
        };
        assert_eq!(got, want, "{} {locale}", case["kind"]);
        checked += 1;
    }
    assert!(checked > 1_000, "oracle coverage collapsed: {checked}");
}

#[test]
fn the_composition_falls_back_and_the_lookup_misses_stay_quiet() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    // en-US yMMMd differs by day → the day-composed pattern (CLDR 49
    // carries U+2009 THIN SPACE around the en dash — byte-exact).
    let got = cldr_data::date_interval_pattern("en-US", "yMMMd", "d").expect("pattern");
    assert_eq!(got.as_deref(), Some("MMM d\u{2009}–\u{2009}d, y"));

    // A difference the skeleton lacks → the locale's fallback template.
    let got = cldr_data::date_interval_pattern("en-US", "yMMMd", "q").expect("pattern");
    assert_eq!(got.as_deref(), Some("{0}\u{2009}–\u{2009}{1}"));
    let got = cldr_data::date_interval_pattern("ja", "yMMMd", "q").expect("pattern");
    assert_eq!(got.as_deref(), Some("{0}～{1}"));

    // An unknown skeleton is a quiet lookup miss on every accessor.
    assert!(cldr_data::date_interval_patterns("en-US", "nosuch")
        .expect("patterns")
        .is_none());
    assert!(cldr_data::date_interval_pattern("en-US", "nosuch", "d")
        .expect("pattern")
        .is_none());

    // A locale the ladder misses stays quiet across the surface.
    assert!(cldr_data::interval_format_fallback("no").expect("fallback").is_none());
    assert!(cldr_data::date_interval_patterns("no", "yM")
        .expect("patterns")
        .is_none());
}
