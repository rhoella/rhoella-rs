//! The cldr-misc-families parity (rhoella/rhoella#255-#259): the Rust
//! core's exemplar_characters, context_transforms / context_transform,
//! character_labels / character_label / character_label_pattern,
//! typographic_names / typographic_name and locale_layout must match
//! the Ruby reference exactly across the oracle cases (3,681 rows).

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn cldr_misc_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/cldr-misc-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        let want = &case["want"];
        match kind {
            "layout" => {
                let got = cldr_data::locale_layout(locale).expect("layout");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "context_transforms" => {
                let got = cldr_data::context_transforms(locale).expect("context_transforms");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "context_transform" => {
                let usage = case["usage"].as_str().expect("usage");
                let context = case["context"].as_str().expect("context");
                let got = cldr_data::context_transform(locale, usage, context)
                    .expect("context_transform");
                assert_eq!(got.as_deref(), want.as_str(), "{locale} {usage} {context}");
            }
            "character_labels" => {
                let got = cldr_data::character_labels(locale).expect("character_labels");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "character_label" => {
                let key = case["key"].as_str().expect("key");
                let got = cldr_data::character_label(locale, key).expect("character_label");
                assert_eq!(got.as_deref(), want.as_str(), "{locale} {key}");
            }
            "character_label_pattern" => {
                let key = case["key"].as_str().expect("key");
                let got = cldr_data::character_label_pattern(locale, key)
                    .expect("character_label_pattern");
                assert_eq!(got.as_deref(), want.as_str(), "{locale} {key}");
            }
            "typographic_names" => {
                let got = cldr_data::typographic_names(locale).expect("typographic_names");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            "typographic_name" => {
                let code = case["code"].as_str().expect("code");
                let got = cldr_data::typographic_name(locale, code).expect("typographic_name");
                assert_eq!(got.as_deref(), want.as_str(), "{locale} {code}");
            }
            "exemplar_characters" => {
                let got = cldr_data::exemplar_characters(locale).expect("exemplar_characters");
                match got {
                    Some(value) => assert_eq!(&value, want, "{locale}"),
                    None => assert!(want.is_null(), "{locale}"),
                }
            }
            other => panic!("unknown oracle kind {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 3681);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::locale_layout("en").unwrap().unwrap()["character_order"],
        "left-to-right"
    );
    assert_eq!(
        cldr_data::locale_layout("ar").unwrap().unwrap()["character_order"],
        "right-to-left"
    );
    assert_eq!(
        cldr_data::locale_layout("en-US").unwrap(),
        cldr_data::locale_layout("en").unwrap()
    );
    assert!(cldr_data::locale_layout("xx").unwrap().is_none());

    assert_eq!(
        cldr_data::context_transform("fr", "languages", "ui_list_or_menu")
            .unwrap()
            .as_deref(),
        Some("titlecase-firstword")
    );
    assert_eq!(
        cldr_data::context_transforms("ja").unwrap().unwrap(),
        serde_json::json!({})
    );
    assert!(cldr_data::context_transform("ja", "languages", "stand_alone")
        .unwrap()
        .is_none());
    assert!(cldr_data::context_transform("en", "languages", "bogus")
        .unwrap()
        .is_none());

    assert_eq!(
        cldr_data::character_label("en", "digits").unwrap().as_deref(),
        Some("digit")
    );
    assert_eq!(
        cldr_data::character_label_pattern("en", "strokes_count_one")
            .unwrap()
            .as_deref(),
        Some("{0} stroke")
    );
    assert!(cldr_data::character_label("en", "bogus").unwrap().is_none());
    assert!(cldr_data::character_labels("xx").unwrap().is_none());

    assert_eq!(
        cldr_data::typographic_name("en", "ital").unwrap().as_deref(),
        Some("italic")
    );
    assert_eq!(
        cldr_data::typographic_name("en", "ital-subtype-1").unwrap().as_deref(),
        Some("cursive")
    );
    assert_eq!(
        cldr_data::typographic_name("de", "ital").unwrap().as_deref(),
        Some("Kursivstellung")
    );
    assert!(cldr_data::typographic_name("en", "bogus").unwrap().is_none());

    let en = cldr_data::exemplar_characters("en").unwrap().unwrap();
    assert_eq!(
        en["exemplar_characters"],
        "[a b c d e f g h i j k l m n o p q r s t u v w x y z]"
    );
    assert!(cldr_data::exemplar_characters("xx").unwrap().is_none());
}
