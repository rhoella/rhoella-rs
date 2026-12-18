//! The windows-zones parity (rhoella/rhoella#224): the Rust core's
//! windows_zone, windows_zones and windows_zone_name must match the Ruby
//! reference exactly across the oracle cases (1,102 rows) — the 142 zone
//! defaults, the 505 territory entries, the fallback probes, the unknown
//! zone names, the 445 IANA reverse lookups and the unknown IANA ids —
//! plus the whole registry.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn windows_zones_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/windows-zones-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    assert_eq!(
        cldr_data::windows_zones().expect("windows_zones"),
        oracle["zones"]
    );

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        match kind {
            "zone" | "unknown_zone" => {
                let windows_id = case["windows"].as_str().expect("windows");
                let got = cldr_data::windows_zone(windows_id, "001").expect("windows_zone");
                if case["want"].is_null() {
                    assert!(got.is_none(), "{kind} {windows_id} expected None, got {got:?}");
                } else {
                    assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {windows_id}");
                }
            }
            "zone_territory" | "fallback" => {
                let windows_id = case["windows"].as_str().expect("windows");
                let territory = case["territory"].as_str().expect("territory");
                let got = cldr_data::windows_zone(windows_id, territory).expect("windows_zone");
                assert_eq!(
                    got.as_ref(),
                    Some(&case["want"]),
                    "{kind} {windows_id}/{territory}"
                );
            }
            "zone_name" | "unknown_zone_name" => {
                let iana = case["iana"].as_str().expect("iana");
                let got = cldr_data::windows_zone_name(iana).expect("windows_zone_name");
                match (got, case["want"].as_str()) {
                    (None, None) => {}
                    (Some(value), Some(want)) => assert_eq!(value, want, "{kind} {iana}"),
                    (got, want) => panic!("{kind} {iana}: {got:?} != {want:?}"),
                }
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 1102);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::windows_zone("Eastern Standard Time", "001")
            .unwrap()
            .unwrap(),
        serde_json::json!(["America/New_York"])
    );
    assert_eq!(
        cldr_data::windows_zone("Eastern Standard Time", "CA")
            .unwrap()
            .unwrap(),
        serde_json::json!(["America/Toronto", "America/Iqaluit"])
    );
    assert_eq!(
        cldr_data::windows_zone("Eastern Standard Time", "FR")
            .unwrap()
            .unwrap(),
        serde_json::json!(["America/New_York"])
    );
    assert_eq!(
        cldr_data::windows_zone("UTC-11", "ZZ").unwrap().unwrap(),
        serde_json::json!(["Etc/GMT+11"])
    );
    assert!(cldr_data::windows_zone("Nope Standard Time", "US")
        .unwrap()
        .is_none());

    let zones = cldr_data::windows_zones().unwrap();
    let map = zones.as_object().unwrap();
    assert_eq!(map.len(), 142);
    let entries: usize = map
        .values()
        .map(|records| records.as_object().unwrap().len())
        .sum();
    assert_eq!(entries, 505);

    assert_eq!(
        cldr_data::windows_zone_name("America/New_York")
            .unwrap()
            .unwrap(),
        "Eastern Standard Time"
    );
    assert_eq!(
        cldr_data::windows_zone_name("Europe/London").unwrap().unwrap(),
        "GMT Standard Time"
    );
    assert_eq!(
        cldr_data::windows_zone_name("Asia/Shanghai").unwrap().unwrap(),
        "China Standard Time"
    );
    assert!(cldr_data::windows_zone_name("Nope/Zone").unwrap().is_none());
}
