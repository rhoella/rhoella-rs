//! The territory-containment parity (rhoella/rhoella#221): the Rust
//! core's territory_containment, territory_contains and
//! territory_containers must match the Ruby reference exactly across the
//! oracle cases (371 rows) — the 35 container records, the contains
//! lists, the inverse containers and the unknown-code nil/empty rows.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn territory_containment_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/territory-containment-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let code = case["code"].as_str().expect("code");
        match kind {
            "containment" | "unknown_containment" => {
                let got =
                    cldr_data::territory_containment(code).expect("territory_containment");
                if case["want"].is_null() {
                    assert!(got.is_none(), "{kind} {code} expected None, got {got:?}");
                } else {
                    assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {code}");
                }
            }
            "contains" | "unknown_contains" => {
                let got = cldr_data::territory_contains(code).expect("territory_contains");
                if case["want"].is_null() {
                    assert!(got.is_none(), "{kind} {code} expected None, got {got:?}");
                } else {
                    assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {code}");
                }
            }
            "containers" | "unknown_containers" => {
                let got = cldr_data::territory_containers(code).expect("territory_containers");
                let want: Vec<String> = case["want"]
                    .as_array()
                    .expect("want array")
                    .iter()
                    .map(|item| item.as_str().expect("string").to_string())
                    .collect();
                assert_eq!(got, want, "{kind} {code}");
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 371);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let world = cldr_data::territory_containment("001").unwrap().unwrap();
    assert_eq!(
        world["contains"],
        serde_json::json!(["019", "002", "150", "142", "009"])
    );
    assert_eq!(world["grouping"], serde_json::json!(["EU", "EZ", "UN"]));
    assert_eq!(world["deprecated"], serde_json::json!(["QU"]));

    let north_america = cldr_data::territory_containment("003").unwrap().unwrap();
    assert_eq!(north_america["is_grouping"], true);
    assert_eq!(
        north_america["contains"],
        serde_json::json!(["021", "013", "029"])
    );
    assert!(cldr_data::territory_containment("001")
        .unwrap()
        .unwrap()
        .get("is_grouping")
        .is_none());

    assert_eq!(
        cldr_data::territory_contains("021").unwrap().unwrap(),
        serde_json::json!(["BM", "CA", "GL", "PM", "US"])
    );
    assert!(cldr_data::territory_containment("US").unwrap().is_none());
    assert!(cldr_data::territory_contains("US").unwrap().is_none());

    assert_eq!(
        cldr_data::territory_containers("US").unwrap(),
        vec!["021".to_string(), "UN".to_string()]
    );
    assert_eq!(
        cldr_data::territory_containers("005").unwrap(),
        vec!["019".to_string(), "419".to_string()]
    );
    assert_eq!(
        cldr_data::territory_containers("019").unwrap(),
        vec!["001".to_string()]
    );
    assert_eq!(
        cldr_data::territory_containers("DE").unwrap(),
        vec![
            "155".to_string(),
            "EU".to_string(),
            "EZ".to_string(),
            "UN".to_string()
        ]
    );
    assert!(cldr_data::territory_containers("001").unwrap().is_empty());
    assert!(cldr_data::territory_containers("ZZ").unwrap().is_empty());
}
