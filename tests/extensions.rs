//! The extension-surfaces parity (rhoella/rhoella#248-#251): the Rust
//! core's locale_keywords, segmentations, sentence_suppressions,
//! unit_gender, unit_grammatical_pattern and the derived-annotation
//! surfaces must match the Ruby reference exactly across the oracle
//! cases (123 rows) plus the en segmentations record.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn extensions_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/extensions-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    assert_eq!(
        cldr_data::segmentations("en").expect("segmentations").expect("record"),
        oracle["segmentations"]
    );

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let want = &case["want"];
        match case["kind"].as_str().expect("kind") {
            "keywords" => {
                let locale = case["locale"].as_str().expect("locale");
                let got = cldr_data::locale_keywords(locale).expect("keywords");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "segmentations" => {
                let locale = case["locale"].as_str().expect("locale");
                let got = cldr_data::segmentations(locale).expect("segmentations");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "sentence_suppressions" => {
                let locale = case["locale"].as_str().expect("locale");
                let got = cldr_data::sentence_suppressions(locale).expect("suppressions");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "unit_gender" => {
                let got = cldr_data::unit_gender(
                    case["unit"].as_str().expect("unit"),
                    case["locale"].as_str().expect("locale"),
                    case["form"].as_str().expect("form"),
                )
                .expect("gender");
                assert_eq!(got.as_deref(), want.as_str(), "{}", case["locale"]);
            }
            "unit_grammatical" => {
                let got = cldr_data::unit_grammatical_pattern(
                    case["unit"].as_str().expect("unit"),
                    case["count"].as_str().expect("count"),
                    case["locale"].as_str().expect("locale"),
                    case["form"].as_str().expect("form"),
                    case["grammatical_case"].as_str().expect("case"),
                )
                .expect("grammatical");
                assert_eq!(got.as_deref(), want.as_str(), "{}", case["locale"]);
            }
            "derived_count" => {
                let locale = case["locale"].as_str().expect("locale");
                let got = cldr_data::emoji_derived_annotations(locale).expect("derived");
                match got {
                    Some(map) => {
                        let count = map.as_object().expect("map").len() as u64;
                        assert_eq!(count, want.as_u64().expect("count"), "{locale}");
                    }
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "derived_annotation" => {
                let emoji = case["emoji"].as_str().expect("emoji");
                let locale = case["locale"].as_str().expect("locale");
                let got = cldr_data::emoji_derived_annotation(emoji, locale).expect("derived");
                match got {
                    Some(record) => assert_eq!(&record, want, "{emoji} @ {locale}"),
                    None => assert!(want.is_null(), "{emoji} @ {locale}"),
                }
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 123);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::locale_keywords("de-u-co-phonebk").unwrap().unwrap(),
        serde_json::json!({"co": "phonebk"})
    );
    assert_eq!(
        cldr_data::locale_keywords("en-US-u-ca-gregory-nu-latn").unwrap().unwrap(),
        serde_json::json!({"ca": "gregory", "nu": "latn"})
    );
    assert!(cldr_data::locale_keywords("en").unwrap().is_none());
    assert!(cldr_data::locale_keywords("en-x-u-foo").unwrap().is_none());

    assert_eq!(
        cldr_data::sentence_suppressions("en").unwrap().unwrap().as_array().unwrap().len(),
        151
    );
    assert_eq!(
        cldr_data::sentence_suppressions("de-AT").unwrap().unwrap().as_array().unwrap().len(),
        241
    );
    assert!(cldr_data::sentence_suppressions("ja").unwrap().is_none());
    assert!(cldr_data::segmentations("xx").unwrap().is_none());

    assert_eq!(
        cldr_data::unit_gender("length-kilometer", "de", "long").unwrap().as_deref(),
        Some("masculine")
    );
    assert_eq!(
        cldr_data::unit_gender("duration-hour", "de", "long").unwrap().as_deref(),
        Some("feminine")
    );
    assert!(cldr_data::unit_gender("length-kilometer", "en", "long").unwrap().is_none());
    assert_eq!(
        cldr_data::unit_grammatical_pattern("length-kilometer", "other", "de", "long", "dative")
            .unwrap()
            .as_deref(),
        Some("{0} Kilometern")
    );
    assert_eq!(
        cldr_data::unit_grammatical_pattern("length-kilometer", "one", "de", "long", "genitive")
            .unwrap()
            .as_deref(),
        Some("{0} Kilometers")
    );
    assert!(cldr_data::unit_grammatical_pattern("length-kilometer", "other", "de", "long", "nope")
        .unwrap()
        .is_none());

    assert_eq!(
        cldr_data::emoji_derived_annotations("en").unwrap().unwrap().as_object().unwrap().len(),
        2386
    );
    assert_eq!(
        cldr_data::emoji_derived_annotations("en-AU").unwrap().unwrap().as_object().unwrap().len(),
        670
    );
    assert_eq!(
        cldr_data::emoji_derived_annotation("👋🏻", "en").unwrap().unwrap()["tts"][0],
        "waving hand: light skin tone"
    );
    assert!(cldr_data::emoji_derived_annotation("😀", "en").unwrap().is_none());
}
