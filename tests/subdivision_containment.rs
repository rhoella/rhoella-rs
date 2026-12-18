//! The subdivision-containment parity (rhoella/rhoella#227): the Rust
//! core's subdivision_contains, subdivision_container and
//! subdivision_containment must match the Ruby reference exactly across
//! the oracle cases (5,464 rows) — the 413 container contains lists, the
//! 5,046 subdivision container lookups and the unknown probes — plus the
//! whole map.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn subdivision_containment_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/subdivision-containment-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    assert_eq!(
        cldr_data::subdivision_containment().expect("subdivision_containment"),
        oracle["containment"]
    );

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let code = case["code"].as_str().expect("code");
        match kind {
            "contains" | "unknown_contains" => {
                let got = cldr_data::subdivision_contains(code).expect("subdivision_contains");
                if case["want"].is_null() {
                    assert!(got.is_none(), "{kind} {code} expected None, got {got:?}");
                } else {
                    assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {code}");
                }
            }
            "container" | "unknown_container" => {
                let got = cldr_data::subdivision_container(code).expect("subdivision_container");
                match (got, case["want"].as_str()) {
                    (None, None) => {}
                    (Some(value), Some(want)) => assert_eq!(value, want, "{kind} {code}"),
                    (got, want) => panic!("{kind} {code}: {got:?} != {want:?}"),
                }
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 5464);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::subdivision_contains("AD").unwrap().unwrap(),
        serde_json::json!(["ad02", "ad03", "ad04", "ad05", "ad06", "ad07", "ad08"])
    );
    assert_eq!(
        cldr_data::subdivision_contains("GB").unwrap().unwrap(),
        serde_json::json!(["gbeng", "gbnir", "gbsct", "gbwls"])
    );
    let us = cldr_data::subdivision_contains("US").unwrap().unwrap();
    let us = us.as_array().unwrap();
    assert_eq!(us.len(), 57);
    assert!(us.iter().any(|item| item == "usak"));

    assert_eq!(
        cldr_data::subdivision_contains("aznx").unwrap().unwrap(),
        serde_json::json!(["azbab", "azcul", "azkan", "aznv", "azord", "azsad", "azsah", "azsar"])
    );
    assert!(cldr_data::subdivision_contains("AZ")
        .unwrap()
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item == "aznx"));

    assert_eq!(
        cldr_data::subdivision_container("usak").unwrap(),
        Some("US".to_string())
    );
    assert_eq!(
        cldr_data::subdivision_container("azbab").unwrap(),
        Some("aznx".to_string())
    );
    assert_eq!(
        cldr_data::subdivision_container("aznx").unwrap(),
        Some("AZ".to_string())
    );
    assert!(cldr_data::subdivision_container("US").unwrap().is_none());
    assert!(cldr_data::subdivision_container("Nope").unwrap().is_none());
    assert!(cldr_data::subdivision_contains("ZZ").unwrap().is_none());
    assert!(cldr_data::subdivision_contains("usak").unwrap().is_none());

    let map = cldr_data::subdivision_containment().unwrap();
    let map = map.as_object().unwrap();
    assert_eq!(map.len(), 413);
    let total: usize = map
        .values()
        .map(|list| list.as_array().unwrap().len())
        .sum();
    assert_eq!(total, 5046);
}
