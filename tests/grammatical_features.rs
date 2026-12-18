//! The grammatical-features parity (rhoella/rhoella#236): the Rust core's
//! grammatical_data / grammatical_features / grammatical_derivations /
//! person_list_gender must match the Ruby reference exactly across the
//! oracle cases (154 rows) — the 61 nominal-target locales plus the
//! ladder and unknown probes — plus the whole record.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn grammatical_features_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/grammatical-features-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    assert_eq!(
        cldr_data::grammatical_data().expect("grammatical_data"),
        oracle["grammatical_data"]
    );

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let want = &case["want"];
        match case["kind"].as_str().expect("kind") {
            "features" => {
                let got = cldr_data::grammatical_features(locale).expect("features");
                let expected = if want.is_null() { None } else { Some(want) };
                assert_eq!(got.as_ref(), expected, "{locale}");
            }
            "derivations" => {
                let got = cldr_data::grammatical_derivations(locale).expect("derivations");
                assert_eq!(&got, want, "{locale}");
            }
            "person_list_gender" => {
                let got = cldr_data::person_list_gender(locale).expect("person_list_gender");
                assert_eq!(got.as_deref(), want.as_str(), "{locale}");
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 154);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let de = cldr_data::grammatical_features("de").unwrap().unwrap();
    assert_eq!(
        de["grammatical_case"],
        serde_json::json!(["nominative", "genitive", "dative", "accusative"])
    );
    assert_eq!(
        de["grammatical_gender"],
        serde_json::json!(["masculine", "feminine", "neuter"])
    );
    assert!(de.get("units").is_none());

    let ru = cldr_data::grammatical_features("ru").unwrap().unwrap();
    assert_eq!(
        ru["units"]["grammatical_case"],
        serde_json::json!(["nominative", "accusative", "dative", "genitive", "prepositional", "instrumental"])
    );

    let pl = cldr_data::grammatical_features("pl").unwrap().unwrap();
    assert_eq!(
        pl["units"]["grammatical_gender"],
        serde_json::json!(["inanimate", "feminine", "neuter"])
    );

    // The featureless locale is the empty record, not None; the ladder
    // resolves de-AT -> de and the unknown locale is None.
    assert_eq!(
        cldr_data::grammatical_features("en").unwrap().unwrap(),
        serde_json::json!({})
    );
    assert_eq!(
        cldr_data::grammatical_features("de-AT").unwrap().unwrap(),
        de
    );
    assert_eq!(
        cldr_data::grammatical_features("zh-Hant-TW").unwrap().unwrap(),
        serde_json::json!({})
    );
    assert!(cldr_data::grammatical_features("xx").unwrap().is_none());

    // Derivations: the locale's own record (de, fr) else the root und.
    let de_deriv = cldr_data::grammatical_derivations("de").unwrap();
    assert_eq!(de_deriv["derive_compound"]["gender"]["times"], "1");
    assert_eq!(
        de_deriv["derive_component"]["case"]["per"]["value1"],
        "accusative"
    );
    let fr_deriv = cldr_data::grammatical_derivations("fr").unwrap();
    assert_eq!(fr_deriv["derive_compound"]["gender"]["times"], "0");
    assert_eq!(
        cldr_data::grammatical_derivations("es").unwrap(),
        cldr_data::grammatical_derivations("und").unwrap()
    );
    assert_eq!(cldr_data::grammatical_derivations("de-AT").unwrap(), de_deriv);

    // Person-list gender policy: the three types plus the ladder.
    assert_eq!(cldr_data::person_list_gender("en").unwrap().as_deref(), Some("neutral"));
    assert_eq!(cldr_data::person_list_gender("es").unwrap().as_deref(), Some("maleTaints"));
    assert_eq!(cldr_data::person_list_gender("is").unwrap().as_deref(), Some("mixedNeutral"));
    assert_eq!(
        cldr_data::person_list_gender("zh-Hant-TW").unwrap().as_deref(),
        Some("maleTaints")
    );
    assert!(cldr_data::person_list_gender("nb-NO").unwrap().is_none());
    assert!(cldr_data::person_list_gender("xx").unwrap().is_none());

    let all = cldr_data::grammatical_data().unwrap();
    assert_eq!(all["locales"].as_object().unwrap().len(), 61);
    assert_eq!(all["derivations"].as_object().unwrap().len(), 3);
    assert_eq!(all["person_list_gender"].as_object().unwrap().len(), 55);
}
