//! CLDR transforms parity (rhoella/rhoella#445): the Rust core's
//! transforms / transform_lookup / transliterate must match the Ruby
//! reference exactly across the transforms oracle — the 137
//! transliterate cases (38 transforms, forward and inverse), the 20
//! lookups (CLDR ids, BCP 47 tokens, backward aliases, script short
//! names, case-insensitive ids, predefined names, unknown), the 285-id
//! supported list and the 4 error cases.

use rhoella::cldr_data;
use serde_json::Value;
use std::path::Path;

/// One stateful sequence (the loader state is process-global, so the
/// absent and present states run in this exact order in a single test).
#[test]
fn transforms_surface() {
    absent_state();
    present_state();
}

fn absent_state() {
    std::env::remove_var("RHOELLA_CLDR_DATA");
    cldr_data::set_data_dir(None);

    // The predefined operations need no sealed data (their tables live
    // in the crate); a data transform raises the named CldrError.
    assert_eq!(rhoella::transliterate("e\u{301}", "NFC").unwrap(), "\u{E9}");
    let error = rhoella::transliterate("Привет", "Cyrillic-Latin").unwrap_err();
    assert_eq!(error.kind(), "CldrError");
    let error = rhoella::transform_lookup("Cyrillic-Latin").unwrap_err();
    assert_eq!(error.kind(), "CldrError");
    let error = rhoella::transforms().unwrap_err();
    assert_eq!(error.kind(), "CldrError");
    // A predefined lookup resolves without the data.
    let lookup = rhoella::transform_lookup("NFD")
        .unwrap()
        .expect("NFD lookup");
    assert_eq!(lookup["transform"], "NFD");
    // Title reads the sealed properties (Cased / Case_Ignorable): with
    // no package it raises the named CldrError, like the reference.
    let error = rhoella::transliterate("hello", "Any-Title").unwrap_err();
    assert_eq!(error.kind(), "CldrError");
}

fn present_state() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/transforms-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");
    assert_eq!(oracle["cldr_release"], "49.1.0");
    assert_eq!(oracle["unicode_version"], "18.0.0");

    // ---- the lookup oracle -------------------------------------------------
    let lookups = oracle["lookups"].as_array().expect("lookups");
    assert_eq!(lookups.len(), 20);
    for l in lookups {
        let id = l["id"].as_str().expect("id");
        let want = &l["want"];
        let got = rhoella::transform_lookup(id).unwrap_or_else(|e| panic!("lookup {id}: {e}"));
        match (got, want.is_null()) {
            (None, true) => {}
            (Some(g), false) => assert_eq!(&g, want, "lookup {id}"),
            (g, _) => panic!("lookup {id}: got {g:?}, want {want:?}"),
        }
    }

    // ---- the transliterate oracle -------------------------------------------
    let cases = oracle["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), 137);
    for c in cases {
        let id = c["id"].as_str().expect("id");
        let text = c["text"].as_str().expect("text");
        let want = c["want"].as_str().expect("want");
        let got = rhoella::transliterate(text, id)
            .unwrap_or_else(|e| panic!("transliterate {id} {text:?}: {e}"));
        assert_eq!(got, want, "{id} {text:?}");
    }

    // ---- the catalogue and the supported scope --------------------------------
    let catalogue = rhoella::transforms().expect("catalogue");
    let records = catalogue.as_array().expect("catalogue array");
    assert_eq!(records.len(), 380, "one record per baked transform");
    let ids: Vec<&str> = records
        .iter()
        .map(|r| r["id"].as_str().expect("record id"))
        .collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted, "the catalogue is sorted by id");
    let supported: Vec<&str> = records
        .iter()
        .filter(|r| r["supported"].as_bool() == Some(true))
        .map(|r| r["id"].as_str().expect("record id"))
        .collect();
    let want_supported: Vec<&str> = oracle["supported"]
        .as_array()
        .expect("supported list")
        .iter()
        .map(|v| v.as_str().expect("supported id"))
        .collect();
    assert_eq!(
        supported, want_supported,
        "the supported flag matches the oracle"
    );

    // The record shape: metadata plus the supported flag.
    let cyr = records
        .iter()
        .find(|r| r["id"] == "Cyrillic-Latin")
        .expect("Cyrillic-Latin record");
    assert_eq!(cyr["direction"], "both");
    assert_eq!(cyr["source"], "Cyrl");
    assert_eq!(cyr["target"], "Latn");
    assert_eq!(cyr["visibility"], "external");
    assert_eq!(cyr["supported"], true);
    assert!(cyr["aliases"]
        .as_array()
        .expect("aliases")
        .iter()
        .any(|a| a == "und-Latn-t-und-cyrl"));
    assert!(cyr["backward_aliases"]
        .as_array()
        .expect("backward aliases")
        .iter()
        .any(|a| a == "Latin-Cyrillic"));
    for key in [
        "id",
        "aliases",
        "backward_aliases",
        "source",
        "target",
        "direction",
        "visibility",
        "variant",
        "draft",
        "supported",
    ] {
        assert!(cyr.get(key).is_some(), "record carries {key}");
    }

    // ---- the error cases -------------------------------------------------------
    let errors = oracle["errors"].as_array().expect("errors");
    assert_eq!(errors.len(), 4);
    for e in errors {
        let id = e["id"].as_str().expect("error id");
        let want = e["error"].as_str().expect("error kind");
        let error = rhoella::transliterate("x", id).expect_err("should raise");
        assert_eq!(error.kind(), want, "error {id}");
    }
    // Every unsupported transform raises UnsupportedTransformError —
    // except Han-Spacedhan, a bidirectional transform whose forward
    // direction compiles while the reverse does not (the catalogue's
    // supported flag spans both directions; lookup(id) names forward,
    // so the forward call succeeds — the reference's behaviour).
    for rec in records {
        if rec["supported"].as_bool() == Some(false) {
            let id = rec["id"].as_str().expect("record id");
            match rhoella::transliterate("x", id) {
                Err(error) => {
                    assert_eq!(
                        error.kind(),
                        "UnsupportedTransformError",
                        "unsupported {id}"
                    )
                }
                Ok(out) => {
                    assert_eq!(id, "Han-Spacedhan", "unexpected Ok for {id}");
                    let lookup = rhoella::transform_lookup(id).unwrap().expect("lookup");
                    assert_eq!(lookup["direction"], "forward");
                    assert_eq!(lookup["supported"], true);
                    assert_eq!(out, "x");
                }
            }
        }
    }

    // ---- contract laws --------------------------------------------------------
    let contract = rhoella::transliterate("Hello World", "Lower").unwrap();
    assert_eq!(contract, "hello world");
    assert_eq!(
        rhoella::transliterate("hello world", "Upper").unwrap(),
        "HELLO WORLD"
    );
    assert_eq!(
        rhoella::transliterate("straße", "Upper").unwrap(),
        "STRASSE"
    );
    assert_eq!(rhoella::transliterate("", "NFD").unwrap(), "");
    assert_eq!(rhoella::transliterate("e\u{301}", "NFC").unwrap(), "\u{E9}");
    assert_eq!(rhoella::transliterate("\u{E9}", "NFD").unwrap(), "e\u{301}");
    assert_eq!(
        rhoella::transliterate("ＡＢＣａｂｃ１２３", "Fullwidth-Halfwidth").unwrap(),
        "ABCabc123"
    );
    assert_eq!(
        rhoella::transliterate("ｶﾞｷﾞｸﾞｹﾞｺﾞ", "Halfwidth-Fullwidth").unwrap(),
        "ガギグゲゴ"
    );
    let error = rhoella::transliterate("x", "No-Such-Transform").unwrap_err();
    assert_eq!(error.kind(), "UnknownTransformError");
    // Any-Title / Title (rhoella#470): ICU TitlecaseTransliterator.
    assert_eq!(
        rhoella::transliterate("hello world. can't stop", "Any-Title").unwrap(),
        "Hello World. Can't Stop"
    );
    assert_eq!(rhoella::transliterate("ǆungla", "Title").unwrap(), "ǅungla");
    assert_eq!(
        rhoella::transliterate("ijsselmeer en ijsland", "nl-t-d0-title").unwrap(),
        "IJsselmeer En IJsland"
    );
    assert_eq!(
        rhoella::transliterate("het IJsselmeer", "nl-t-d0-title").unwrap(),
        "Het IJsselmeer"
    );
    // UnicodeSet string elements ({abc}), \xHH escapes, quoted
    // backslashes and the width inverse (rhoella#470).
    assert_eq!(
        rhoella::transliterate("ԵՎ", "Armenian-Latin/BGN").unwrap(),
        "YEV"
    );
    assert_eq!(
        rhoella::transliterate("Եվ", "Armenian-Latin/BGN").unwrap(),
        "Yev"
    );
    assert_eq!(
        rhoella::transliterate("Հայաստան", "Armenian-Latin/BGN").unwrap(),
        "Hayastan"
    );
    assert_eq!(
        rhoella::transliterate("ሁለቱም", "am-fonipa-t-am").unwrap(),
        "hu.lə.tu.mɨ"
    );
    assert_eq!(
        rhoella::transliterate("i", "cy-fonipa-t-cy").unwrap(),
        "ˈiː"
    );
    assert_eq!(
        rhoella::transliterate("zhōng guó", "und-pinyin-t-d0-npinyin").unwrap(),
        "zhong1 guo2"
    );
    assert_eq!(
        rhoella::transliterate("ኢትዮጵያ", "Ethiopic-Latin/ES3842").unwrap(),
        "ityopya"
    );
    assert_eq!(
        rhoella::transliterate("፨ ፠ ፧", "Ethiopic-Latin/ES3842").unwrap(),
        "# + ?"
    );
    assert_eq!(
        rhoella::transliterate("ＴＥＳＴ ﹨ ﹩", "und-t-und-latn-d0-ascii").unwrap(),
        "TEST \\ $"
    );
    assert_eq!(
        rhoella::transliterate("φ ꞎ", "IPA-XSampa").unwrap(),
        "p\\ K`"
    );
    assert_eq!(
        rhoella::transliterate("zhong guo.", "Spacedhan-Han").unwrap(),
        "ｚｈｏｎｇ　ｇｕｏ．"
    );
    let lookup = rhoella::transform_lookup("Latin-Cyrillic")
        .unwrap()
        .expect("backward alias");
    assert_eq!(lookup["transform"], "Cyrillic-Latin");
    assert_eq!(lookup["direction"], "backward");
    assert_eq!(lookup["supported"], true);
    assert!(rhoella::transform_lookup("Nope-Unknown").unwrap().is_none());
}
