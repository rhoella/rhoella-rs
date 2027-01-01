//! Unicode 18.0.0 locale-aware case mapping (rhoella/rhoella#495, #496):
//! the Rust core's `case_map` replays tests/case-oracle.json (8,737
//! cases) byte-for-byte against the Ruby reference, plus the contract
//! pins (expansions, the conditional rules, the language entries and the
//! titlecase algorithm).

use std::path::Path;

use rhoella::cldr_data;
use rhoella::FluentError;

fn text_of(cps: &[u32]) -> String {
    cps.iter()
        .map(|&cp| char::from_u32(cp).expect("scalar value"))
        .collect()
}

fn cps_of(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).collect()
}

#[test]
fn case_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string("tests/case-oracle.json").expect("oracle"))
            .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let kind = case["type"].as_str().expect("type");
        let input: Vec<u32> = case["input"]
            .as_array()
            .expect("input")
            .iter()
            .map(|value| value.as_u64().expect("code point") as u32)
            .collect();
        let want: Vec<u32> = case["output"]
            .as_array()
            .expect("output")
            .iter()
            .map(|value| value.as_u64().expect("code point") as u32)
            .collect();
        let got = rhoella::case_map(&text_of(&input), locale, kind).expect("case_map");
        assert_eq!(
            cps_of(&got),
            want,
            "type {kind} locale {locale} input {input:?}"
        );
        checked += 1;
    }
    assert_eq!(checked, 8737);
    assert_eq!(oracle["unicode_version"], "18.0.0");
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    // Full mapping expansions.
    assert_eq!(
        rhoella::case_map("straße", "de", "upper").unwrap(),
        "STRASSE"
    );
    assert_eq!(rhoella::case_map("ﬃ", "und", "upper").unwrap(), "FFI");
    assert_eq!(
        rhoella::case_map("Straße", "und", "fold").unwrap(),
        "strasse"
    );
    assert_eq!(
        rhoella::case_map("hello world", "und", "title").unwrap(),
        "Hello World"
    );
    assert_eq!(rhoella::case_map("HELLO", "und", "lower").unwrap(), "hello");

    // Greek final sigma reads the context.
    assert_eq!(rhoella::case_map("ΟΣ", "el", "lower").unwrap(), "ος");
    assert_eq!(rhoella::case_map("ΟΣΑ", "el", "lower").unwrap(), "οσα");

    // The Turkic entries (tr/az): i → İ, I → ı, İ → i.
    assert_eq!(rhoella::case_map("i", "tr", "upper").unwrap(), "İ");
    assert_eq!(rhoella::case_map("I", "tr", "lower").unwrap(), "ı");
    assert_eq!(rhoella::case_map("İ", "tr", "lower").unwrap(), "i");
    assert_eq!(rhoella::case_map("I", "az", "lower").unwrap(), "ı");
    assert_eq!(rhoella::case_map("I", "en", "lower").unwrap(), "i");
    // Root İ lowers to i + COMBINING DOT ABOVE.
    assert_eq!(
        cps_of(&rhoella::case_map("İ", "und", "lower").unwrap()),
        vec![0x69, 0x307]
    );
    // The Turkish fold overrides I and İ.
    assert_eq!(rhoella::case_map("I", "tr", "fold").unwrap(), "ı");
    assert_eq!(rhoella::case_map("I", "en", "fold").unwrap(), "i");

    // Lithuanian: the More_Above rule inserts the dot above.
    assert_eq!(
        cps_of(&rhoella::case_map("I\u{0301}", "lt", "lower").unwrap()),
        vec![0x69, 0x307, 0x301]
    );

    // Titlecase digraphs: the first cased letter takes the title mapping.
    assert_eq!(
        rhoella::case_map("ǆungla", "und", "title").unwrap(),
        "ǅungla"
    );

    // An unknown kind is an Argument error; the empty text is the empty string.
    assert!(matches!(
        rhoella::case_map("a", "en", "bogus"),
        Err(FluentError::Argument(_))
    ));
    assert_eq!(rhoella::case_map("", "und", "upper").unwrap(), "");
}
