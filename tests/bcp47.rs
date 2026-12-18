//! The BCP 47 keywords and subdivision/zone aliases parity
//! (rhoella/rhoella#242): the Rust core's bcp47_keyword, bcp47_keywords,
//! subdivision_alias and zone_alias must match the Ruby reference exactly
//! across the oracle cases (232 rows) plus the whole keyword registry.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn bcp47_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/bcp47-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    assert_eq!(
        cldr_data::bcp47_keywords().expect("bcp47_keywords"),
        oracle["bcp47_keywords"]
    );

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let want = &case["want"];
        match case["kind"].as_str().expect("kind") {
            "keyword" => {
                let key = case["key"].as_str().expect("key");
                let got = cldr_data::bcp47_keyword(key).expect("keyword");
                match got {
                    Some(record) => assert_eq!(&record, want, "{key}"),
                    None => assert!(want.is_null(), "{key}"),
                }
            }
            "subdivision_alias" => {
                let code = case["code"].as_str().expect("code");
                let got = cldr_data::subdivision_alias(code).expect("subdivision_alias");
                match got {
                    Some(record) => assert_eq!(&record, want, "{code}"),
                    None => assert!(want.is_null(), "{code}"),
                }
            }
            "zone_alias" => {
                let zone = case["zone"].as_str().expect("zone");
                let got = cldr_data::zone_alias(zone).expect("zone_alias");
                match got {
                    Some(record) => assert_eq!(&record, want, "{zone}"),
                    None => assert!(want.is_null(), "{zone}"),
                }
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 232);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let ca = cldr_data::bcp47_keyword("ca").unwrap().unwrap();
    assert_eq!(ca["description"], "Calendar algorithm key");
    assert_eq!(ca["alias"], "calendar");
    assert_eq!(ca["values"]["gregory"]["alias"], "gregorian");
    assert_eq!(ca["values"]["buddhist"]["description"], "Thai Buddhist calendar");
    assert_eq!(ca["values"]["islamicc"]["deprecated"], true);
    assert_eq!(ca["values"]["islamicc"]["preferred"], "islamic-civil");

    // the t table is found too; unknown keys are None
    assert!(cldr_data::bcp47_keyword("m0")
        .unwrap()
        .unwrap()["description"]
        .as_str()
        .unwrap()
        .starts_with("Transform extension mechanism"));
    assert!(cldr_data::bcp47_keyword("zz").unwrap().is_none());

    let keywords = cldr_data::bcp47_keywords().unwrap();
    assert_eq!(keywords["u"].as_object().unwrap().len(), 29);
    assert_eq!(keywords["t"].as_object().unwrap().len(), 8);

    assert_eq!(
        cldr_data::subdivision_alias("cn11").unwrap().unwrap(),
        serde_json::json!({"replacement": "cnbj", "reason": "deprecated"})
    );
    assert_eq!(
        cldr_data::subdivision_alias("lud").unwrap().unwrap()["replacement"],
        "lucl ludi lurd luvd luwi"
    );
    assert!(cldr_data::subdivision_alias("cn99").unwrap().is_none());

    assert_eq!(
        cldr_data::zone_alias("Africa/Timbuktu").unwrap().unwrap(),
        serde_json::json!({"replacement": "Africa/Bamako", "reason": "deprecated"})
    );
    assert_eq!(
        cldr_data::zone_alias("CST6CDT").unwrap().unwrap()["replacement"],
        "America/Chicago"
    );
    assert!(cldr_data::zone_alias("America/Nope").unwrap().is_none());
}
