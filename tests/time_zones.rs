//! The time zone names parity (rhoella/rhoella#184): the Rust core's
//! time zone surface — time_zone_name, time_zone_exemplar_city,
//! metazone_name, time_zone_formats and time_zone_metazone — must match
//! the Ruby reference exactly across the oracle cases (8,197 rows): the
//! derived zone → metazone map, the per-locale format templates, the
//! zone names (zone-specific override then metazone), the exemplar
//! cities and the metazone names.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn time_zones_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/time-zones-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        match kind {
            "zone_metazone" => {
                let zone = case["zone"].as_str().expect("zone");
                let got = cldr_data::time_zone_metazone(zone).expect("time_zone_metazone");
                let want = case["want"].as_str().map(str::to_string);
                assert_eq!(got, want, "zone_metazone {zone}");
            }
            "formats" => {
                let locale = case["locale"].as_str().expect("locale");
                let got = cldr_data::time_zone_formats(locale).expect("time_zone_formats");
                assert_eq!(got.as_ref(), Some(&case["want"]), "formats {locale}");
            }
            "zone_name" => {
                let locale = case["locale"].as_str().expect("locale");
                let zone = case["zone"].as_str().expect("zone");
                let width = case["width"].as_str().expect("width");
                let tz_kind = case["tz_kind"].as_str().expect("tz_kind");
                let got = cldr_data::time_zone_name(zone, locale, width, tz_kind)
                    .expect("time_zone_name");
                let want = case["want"].as_str().map(str::to_string);
                assert_eq!(got, want, "zone_name {locale} {zone} {width} {tz_kind}");
            }
            "exemplar_city" => {
                let locale = case["locale"].as_str().expect("locale");
                let zone = case["zone"].as_str().expect("zone");
                let got = cldr_data::time_zone_exemplar_city(zone, locale)
                    .expect("time_zone_exemplar_city");
                let want = case["want"].as_str().map(str::to_string);
                assert_eq!(got, want, "exemplar_city {locale} {zone}");
            }
            "metazone_name" => {
                let locale = case["locale"].as_str().expect("locale");
                let metazone = case["metazone"].as_str().expect("metazone");
                let width = case["width"].as_str().expect("width");
                let tz_kind = case["tz_kind"].as_str().expect("tz_kind");
                let got = cldr_data::metazone_name(metazone, locale, width, tz_kind)
                    .expect("metazone_name");
                let want = case["want"].as_str().map(str::to_string);
                assert_eq!(got, want, "metazone_name {locale} {metazone} {width} {tz_kind}");
            }
            other => panic!("unknown oracle kind {other:?}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 8197);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::time_zone_metazone("America/New_York").unwrap().as_deref(),
        Some("America_Eastern")
    );
    assert_eq!(cldr_data::time_zone_metazone("Antarctica/Palmer").unwrap(), None);
    assert_eq!(
        cldr_data::time_zone_name("America/New_York", "en", "long", "generic")
            .unwrap()
            .as_deref(),
        Some("Eastern Time")
    );
    assert_eq!(
        cldr_data::time_zone_name("America/New_York", "en", "short", "standard")
            .unwrap()
            .as_deref(),
        Some("EST")
    );
    assert_eq!(
        cldr_data::time_zone_name("America/New_York", "ja", "long", "generic")
            .unwrap()
            .as_deref(),
        Some("米国東部時間")
    );
    // The zone-specific table first (CLDR 49: Etc/UTC).
    assert_eq!(
        cldr_data::time_zone_name("Etc/UTC", "en", "long", "standard")
            .unwrap()
            .as_deref(),
        Some("Coordinated Universal Time")
    );
    assert_eq!(cldr_data::time_zone_name("Etc/UTC", "en", "long", "generic").unwrap(), None);
    assert_eq!(
        cldr_data::time_zone_exemplar_city("America/New_York", "ja").unwrap().as_deref(),
        Some("ニューヨーク")
    );
    assert_eq!(cldr_data::time_zone_exemplar_city("America/New_York", "en").unwrap(), None);
    assert_eq!(
        cldr_data::metazone_name("America_Eastern", "en", "long", "generic")
            .unwrap()
            .as_deref(),
        Some("Eastern Time")
    );
    assert_eq!(cldr_data::time_zone_name("America/New_York", "xx", "long", "generic").unwrap(), None);
    let formats = cldr_data::time_zone_formats("en").unwrap().expect("formats");
    assert_eq!(formats["gmt_format"], "GMT{0}");
    assert_eq!(formats["fallback_format"], "{1} ({0})");
    assert!(cldr_data::time_zone_formats("xx").unwrap().is_none());
    // Loud contract: an unknown width and an unknown kind.
    let error = cldr_data::time_zone_name("America/New_York", "en", "wide", "generic").unwrap_err();
    assert_eq!(
        format!("{error}"),
        "CldrError: unknown time zone width \"wide\" (long, short)"
    );
    let error = cldr_data::time_zone_name("America/New_York", "en", "long", "summer").unwrap_err();
    assert_eq!(
        format!("{error}"),
        "CldrError: unknown time zone kind \"summer\" (generic, standard, daylight)"
    );
    assert_eq!(cldr_data::TIME_ZONE_WIDTHS, ["long", "short"]);
    assert_eq!(cldr_data::TIME_ZONE_KINDS, ["generic", "standard", "daylight"]);
}
