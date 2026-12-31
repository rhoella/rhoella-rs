//! Unicode text segmentation parity (rhoella/rhoella#442): the Rust
//! core's grapheme_boundaries / word_boundaries / sentence_boundaries /
//! line_break_opportunities / segment must match the Ruby reference
//! exactly across the 281-case oracle — the UAX #29 / UAX #14 rule chains
//! over the sealed CLDR segmentation rules and UCD 18.0.0 property tables,
//! the five locale override sections (el, en-US-POSIX, ja, zh, zh-Hant)
//! and their subtag ladders.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn segmentation_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/segmentation-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");
    assert_eq!(oracle["offset_unit"], "code_point");
    assert_eq!(oracle["cldr_release"], "49.1.0");
    assert_eq!(oracle["unicode_version"], "18.0.0");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str();
        let text = case["text"].as_str().expect("text");
        let want = &case["want"];
        match kind {
            "grapheme" | "word" | "sentence" | "line" => {
                let got: Vec<usize> = match kind {
                    "grapheme" => rhoella::grapheme_boundaries(text, locale).expect("grapheme"),
                    "word" => rhoella::word_boundaries(text, locale).expect("word"),
                    "sentence" => rhoella::sentence_boundaries(text, locale).expect("sentence"),
                    _ => rhoella::line_break_opportunities(text, locale).expect("line"),
                };
                let want_vec: Vec<usize> = want
                    .as_array()
                    .expect("offset list")
                    .iter()
                    .map(|v| v.as_u64().expect("offset") as usize)
                    .collect();
                assert_eq!(got, want_vec, "{kind} locale={locale:?} text={text:?}");
            }
            other => {
                let base = other
                    .strip_suffix("_segments")
                    .unwrap_or_else(|| panic!("unknown oracle kind {other:?}"));
                let got = rhoella::segment(text, base, locale).expect("segment");
                let want_vec: Vec<String> = want
                    .as_array()
                    .expect("segment list")
                    .iter()
                    .map(|v| v.as_str().expect("segment").to_string())
                    .collect();
                assert_eq!(
                    got, want_vec,
                    "segment {base} locale={locale:?} text={text:?}"
                );
            }
        }
        checked += 1;
    }
    assert_eq!(checked, 281, "oracle coverage collapsed");
}

#[test]
fn the_segmentation_contract_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    // Empty text: the UAX #29 kinds carry the implicit start (and end)
    // boundary; the line opportunities are empty (LB2/LB3); segment is [].
    assert_eq!(rhoella::grapheme_boundaries("", None).unwrap(), vec![0]);
    assert_eq!(rhoella::word_boundaries("", None).unwrap(), vec![0]);
    assert_eq!(rhoella::sentence_boundaries("", None).unwrap(), vec![0]);
    assert_eq!(
        rhoella::line_break_opportunities("", None).unwrap(),
        Vec::<usize>::new()
    );
    assert_eq!(
        rhoella::segment("", "grapheme", None).unwrap(),
        Vec::<String>::new()
    );

    // Offsets are Unicode code point indices: an astral character counts
    // as one; the ZWJ family is one extended grapheme cluster.
    assert_eq!(
        rhoella::grapheme_boundaries("😀😀", None).unwrap(),
        vec![0, 1, 2]
    );
    assert_eq!(
        rhoella::grapheme_boundaries("e\u{301}", None).unwrap(),
        vec![0, 2]
    );
    assert_eq!(
        rhoella::grapheme_boundaries("👨‍👩‍👧‍👦a", None).unwrap(),
        vec![0, 7, 8]
    );

    // Unicode 18.0.0 GB9c revision (rhoella-cldr 0.2.54 overrides baked
    // grapheme rule 9.3 to Linker Extend* × Consonant — no leading
    // consonant required); ICU 78.3 (Unicode 17) still breaks these.
    assert_eq!(
        rhoella::grapheme_boundaries("\u{94D}\u{915}", None).unwrap(),
        vec![0, 2]
    );
    assert_eq!(
        rhoella::grapheme_boundaries("\u{94D}\u{301}\u{915}", None).unwrap(),
        vec![0, 3]
    );
    assert_eq!(
        rhoella::grapheme_boundaries("\u{94D}\u{200D}\u{915}", None).unwrap(),
        vec![0, 3]
    );
    // The original GB9c case (leading consonant) still holds.
    assert_eq!(
        rhoella::grapheme_boundaries("\u{915}\u{94D}\u{937}", None).unwrap(),
        vec![0, 3]
    );

    // The line-break opportunities exclude the start (LB2) and include
    // the end (LB3); segment prepends 0 to cut the first segment.
    assert_eq!(
        rhoella::line_break_opportunities("ab cd", None).unwrap(),
        vec![3, 5]
    );
    assert_eq!(
        rhoella::segment("ab cd", "line", None).unwrap(),
        vec!["ab ", "cd"]
    );

    // The baked locale overrides and the subtag ladder.
    assert_eq!(
        rhoella::word_boundaries("これはテストです", Some("ja")).unwrap(),
        vec![0, 3, 6, 8]
    );
    assert_eq!(
        rhoella::word_boundaries("これはテストです", None).unwrap(),
        vec![0, 1, 2, 3, 6, 7, 8]
    );
    assert_eq!(
        rhoella::word_boundaries("これはテストです", Some("ja-JP")).unwrap(),
        vec![0, 3, 6, 8]
    );
    assert_eq!(
        rhoella::line_break_opportunities("あーい", Some("ja")).unwrap(),
        vec![1, 2, 3]
    );
    assert_eq!(
        rhoella::line_break_opportunities("あーい", None).unwrap(),
        vec![2, 3]
    );
    assert_eq!(
        rhoella::word_boundaries("foo.bar", Some("en-US-POSIX")).unwrap(),
        vec![0, 3, 4, 7]
    );
    assert_eq!(
        rhoella::word_boundaries("foo.bar", None).unwrap(),
        vec![0, 7]
    );
    assert_eq!(
        rhoella::sentence_boundaries("Το κείμενο; Ναί.", Some("el")).unwrap(),
        vec![0, 12, 16]
    );
    assert_eq!(
        rhoella::sentence_boundaries("Το κείμενο; Ναί.", None).unwrap(),
        vec![0, 16]
    );
    assert_eq!(
        rhoella::line_break_opportunities("中文，标点。测试", Some("zh-Hant-TW")).unwrap(),
        vec![1, 3, 4, 6, 7, 8]
    );
    // A locale with no override section falls back to the root chain.
    assert_eq!(
        rhoella::word_boundaries("foo.bar", Some("xx")).unwrap(),
        vec![0, 7]
    );

    // The kind argument aliases, and the unknown-kind error.
    assert_eq!(
        rhoella::segment("abc", "graphemes", None).unwrap(),
        vec!["a", "b", "c"]
    );
    assert_eq!(
        rhoella::segment("a b", "words", None).unwrap(),
        vec!["a", " ", "b"]
    );
    assert_eq!(
        rhoella::segment("ab.", "sentences", None).unwrap(),
        vec!["ab."]
    );
    assert_eq!(
        rhoella::segment("ab cd", "lines", None).unwrap(),
        vec!["ab ", "cd"]
    );
    let error = rhoella::segment("abc", "nope", None).expect_err("unknown kind");
    assert_eq!(error.kind(), "CldrError");
    assert!(
        error
            .to_string()
            .contains("unknown segmentation kind \"nope\" (kinds: grapheme, word, sentence, line)"),
        "{error}"
    );
}
