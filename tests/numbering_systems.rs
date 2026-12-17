//! The numbering-systems parity (rhoella/rhoella#218): the Rust core's
//! numbering_system, numbering_systems, default_numbering_system and
//! other_numbering_systems must match the Ruby reference exactly across
//! the oracle cases — the 97 system records, the per-locale default and
//! other maps, the subtag ladder and the unknown-code / unknown-locale
//! nils — plus the whole registry.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn numbering_systems_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/numbering-systems-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    assert_eq!(
        cldr_data::numbering_systems().expect("numbering_systems"),
        oracle["registry"]
    );

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        match kind {
            "system" | "unknown_system" => {
                let code = case["code"].as_str().expect("code");
                let got = cldr_data::numbering_system(code).expect("numbering_system");
                if case["want"].is_null() {
                    assert!(got.is_none(), "{kind} {code} expected None, got {got:?}");
                } else {
                    assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {code}");
                }
            }
            "default" | "ladder_default" | "unknown_locale_default" => {
                let locale = case["locale"].as_str().expect("locale");
                let got =
                    cldr_data::default_numbering_system(locale).expect("default_numbering_system");
                match (got, case["want"].as_str()) {
                    (None, None) => {}
                    (Some(value), Some(want)) => assert_eq!(value, want, "{kind} {locale}"),
                    (got, want) => panic!("{kind} {locale}: {got:?} != {want:?}"),
                }
            }
            "other" | "ladder_other" | "unknown_locale_other" => {
                let locale = case["locale"].as_str().expect("locale");
                let got = cldr_data::other_numbering_systems(locale)
                    .expect("other_numbering_systems");
                if case["want"].is_null() {
                    assert!(got.is_none(), "{kind} {locale} expected None, got {got:?}");
                } else {
                    assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {locale}");
                }
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 312);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::numbering_system("latn").unwrap().unwrap(),
        serde_json::json!({"type": "numeric", "digits": "0123456789"})
    );
    assert_eq!(
        cldr_data::numbering_system("arab").unwrap().unwrap()["digits"],
        "٠١٢٣٤٥٦٧٨٩"
    );
    assert_eq!(
        cldr_data::numbering_system("roman").unwrap().unwrap(),
        serde_json::json!({"type": "algorithmic", "rules": "roman-upper"})
    );
    assert_eq!(
        cldr_data::numbering_system("hans").unwrap().unwrap()["rules"],
        "zh/SpelloutRules/spellout-cardinal"
    );
    assert!(cldr_data::numbering_system("nope").unwrap().is_none());

    let systems = cldr_data::numbering_systems().unwrap();
    let map = systems.as_object().unwrap();
    assert_eq!(map.len(), 97);
    assert_eq!(
        map.values()
            .filter(|record| record["type"] == "numeric")
            .count(),
        78
    );
    assert_eq!(
        map.values()
            .filter(|record| record["type"] == "algorithmic")
            .count(),
        19
    );

    assert_eq!(
        cldr_data::default_numbering_system("en").unwrap().unwrap(),
        "latn"
    );
    assert_eq!(
        cldr_data::default_numbering_system("bn").unwrap().unwrap(),
        "beng"
    );
    assert_eq!(
        cldr_data::default_numbering_system("my").unwrap().unwrap(),
        "mymr"
    );
    assert_eq!(
        cldr_data::default_numbering_system("fa").unwrap().unwrap(),
        "arabext"
    );
    assert_eq!(
        cldr_data::default_numbering_system("mr").unwrap().unwrap(),
        "deva"
    );

    assert_eq!(
        cldr_data::other_numbering_systems("zh").unwrap().unwrap(),
        serde_json::json!({"native": "hanidec", "traditional": "hans", "finance": "hansfin"})
    );
    assert_eq!(
        cldr_data::other_numbering_systems("ja").unwrap().unwrap(),
        serde_json::json!({"native": "latn", "traditional": "jpan", "finance": "jpanfin"})
    );
    assert_eq!(
        cldr_data::other_numbering_systems("en").unwrap().unwrap(),
        serde_json::json!({"native": "latn"})
    );

    // The subtag ladder and the unknown-locale nil.
    assert_eq!(
        cldr_data::default_numbering_system("zh-Hant-TW").unwrap(),
        cldr_data::default_numbering_system("zh-Hant").unwrap()
    );
    assert_eq!(
        cldr_data::other_numbering_systems("fr-FR").unwrap(),
        cldr_data::other_numbering_systems("fr").unwrap()
    );
    assert!(cldr_data::default_numbering_system("xx").unwrap().is_none());
    assert!(cldr_data::other_numbering_systems("xx").unwrap().is_none());
}
