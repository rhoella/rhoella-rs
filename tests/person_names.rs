//! The person-names parity (rhoella/rhoella#245): the Rust core's
//! person_names, person_name_order and person_name_pattern must match
//! the Ruby reference exactly across the oracle cases (287 rows) plus
//! the whole en record.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn person_names_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/person-names-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    assert_eq!(
        cldr_data::person_names("en").expect("person_names").expect("map"),
        oracle["person_names_en"]
    );

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let want = &case["want"];
        match case["kind"].as_str().expect("kind") {
            "names" => {
                let got = cldr_data::person_names(locale).expect("names");
                match got {
                    Some(record) => assert_eq!(&record, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "order" => {
                let got = cldr_data::person_name_order(locale).expect("order");
                assert_eq!(got.as_deref(), want.as_str(), "{locale}");
            }
            "pattern" => {
                let opts = &case["options"];
                let got = cldr_data::person_name_pattern(
                    locale,
                    opts["order"].as_str(),
                    opts["length"].as_str(),
                    opts["usage"].as_str(),
                    opts["formality"].as_str(),
                )
                .expect("pattern");
                assert_eq!(got.as_deref(), want.as_str(), "{locale} {opts:?}");
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 287);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let en = cldr_data::person_names("en").unwrap().unwrap();
    assert_eq!(en["formality"], "informal");
    assert_eq!(en["length"], "medium");
    assert_eq!(en["initial"], "{0}.");
    assert_eq!(
        en["personName"]["givenFirst"]["medium"]["referring"]["informal"],
        "{given-informal} {surname}"
    );

    assert_eq!(
        cldr_data::person_names("en-US").unwrap(),
        cldr_data::person_names("en").unwrap()
    );
    assert_eq!(
        cldr_data::person_names("de-AT").unwrap(),
        cldr_data::person_names("de").unwrap()
    );
    assert!(cldr_data::person_names("xx").unwrap().is_none());

    assert_eq!(
        cldr_data::person_name_order("en").unwrap().as_deref(),
        Some("givenFirst")
    );
    assert_eq!(
        cldr_data::person_name_order("ja").unwrap().as_deref(),
        Some("surnameFirst")
    );
    assert_eq!(cldr_data::person_name_order("xx").unwrap(), None);

    assert_eq!(
        cldr_data::person_name_pattern("en", None, None, None, None)
            .unwrap()
            .as_deref(),
        Some("{given-informal} {surname}")
    );
    assert_eq!(
        cldr_data::person_name_pattern(
            "en",
            Some("givenFirst"),
            Some("short"),
            Some("addressing"),
            Some("formal")
        )
        .unwrap()
        .as_deref(),
        Some("{title} {surname}")
    );
    assert_eq!(
        cldr_data::person_name_pattern("en", None, None, Some("nope"), None).unwrap(),
        None
    );
    assert_eq!(
        cldr_data::person_name_pattern("xx", None, None, None, None).unwrap(),
        None
    );
}
