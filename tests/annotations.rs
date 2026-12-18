//! The emoji-annotations parity (rhoella/rhoella#239): the Rust core's
//! emoji_annotation and emoji_annotations must match the Ruby reference
//! exactly across the oracle cases (385 rows — 97 count rows and 288
//! annotation rows) plus the whole en and en-AU maps.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn annotations_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/annotations-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    assert_eq!(
        cldr_data::emoji_annotations("en").expect("en").expect("map"),
        oracle["en"]
    );
    assert_eq!(
        cldr_data::emoji_annotations("en-AU").expect("en-AU").expect("map"),
        oracle["en_au"]
    );

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let want = &case["want"];
        match case["kind"].as_str().expect("kind") {
            "count" => {
                let got = cldr_data::emoji_annotations(locale).expect("annotations");
                match got {
                    Some(map) => {
                        let size = map.as_object().expect("map").len() as u64;
                        assert_eq!(size, want.as_u64().expect("count"), "{locale}");
                    }
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "annotation" => {
                let emoji = case["emoji"].as_str().expect("emoji");
                let got = cldr_data::emoji_annotation(emoji, locale).expect("annotation");
                match got {
                    Some(record) => assert_eq!(&record, want, "{emoji} @ {locale}"),
                    None => assert!(want.is_null(), "{emoji} @ {locale}"),
                }
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 385);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let en = cldr_data::emoji_annotations("en").unwrap().unwrap();
    assert_eq!(en.as_object().unwrap().len(), 1975);
    assert_eq!(en["😀"]["tts"][0], "grinning face");

    // ladder resolution: en-US -> en, de-AT -> de
    assert_eq!(
        cldr_data::emoji_annotations("en-US").unwrap(),
        cldr_data::emoji_annotations("en").unwrap()
    );
    assert_eq!(
        cldr_data::emoji_annotations("de-AT").unwrap(),
        cldr_data::emoji_annotations("de").unwrap()
    );

    // the partial override map (en-AU 310 entries)
    let en_au = cldr_data::emoji_annotations("en-AU").unwrap().unwrap();
    assert_eq!(en_au.as_object().unwrap().len(), 310);

    // per-key ladder fallback: 😀 is not in en-AU -> en; 😃 is the en-AU override
    assert_eq!(
        cldr_data::emoji_annotation("😀", "en-AU").unwrap(),
        cldr_data::emoji_annotation("😀", "en").unwrap()
    );
    assert_ne!(
        cldr_data::emoji_annotation("😃", "en-AU").unwrap(),
        cldr_data::emoji_annotation("😃", "en").unwrap()
    );
    assert_eq!(
        cldr_data::emoji_annotation("👍", "en-US").unwrap().unwrap()["tts"][0],
        "thumbs up"
    );

    // nil for an unknown emoji or locales without annotation data
    assert!(cldr_data::emoji_annotation("x", "en").unwrap().is_none());
    assert!(cldr_data::emoji_annotations("xx").unwrap().is_none());
    assert!(cldr_data::emoji_annotations("bo").unwrap().is_none());
    assert!(cldr_data::emoji_annotations("nb-NO").unwrap().is_none());
    assert!(cldr_data::emoji_annotation("😀", "nb-NO").unwrap().is_none());
}
