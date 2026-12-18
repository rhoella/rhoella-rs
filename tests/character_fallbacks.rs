//! The character-fallbacks parity (rhoella/rhoella#230): the Rust core's
//! character_fallback and character_fallbacks must match the Ruby
//! reference exactly across the oracle cases (173 rows) — the 169 code
//! point lookups and the 4 unknown-code probes — plus the whole map.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn character_fallbacks_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/character-fallbacks-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    assert_eq!(
        cldr_data::character_fallbacks().expect("character_fallbacks"),
        oracle["fallbacks"]
    );

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let code = case["code"].as_str().expect("code");
        let got = cldr_data::character_fallback(code).expect("character_fallback");
        if case["want"].is_null() {
            assert!(got.is_none(), "{kind} {code} expected None, got {got:?}");
        } else {
            assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {code}");
        }
        checked += 1;
    }
    assert_eq!(checked, 173);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::character_fallback("U+00AD").unwrap().unwrap(),
        serde_json::json!(["-"])
    );
    assert_eq!(
        cldr_data::character_fallback("U+2015").unwrap().unwrap(),
        serde_json::json!(["—", "-"])
    );
    assert_eq!(
        cldr_data::character_fallback("U+00A9").unwrap().unwrap(),
        serde_json::json!(["(C)"])
    );
    assert_eq!(
        cldr_data::character_fallback("U+058F").unwrap().unwrap(),
        serde_json::json!(["AMD"])
    );
    assert_eq!(
        cldr_data::character_fallback("U+FF9E").unwrap().unwrap(),
        serde_json::json!(["\u{309b}"])
    );
    assert_eq!(
        cldr_data::character_fallback("U+3000").unwrap().unwrap(),
        serde_json::json!(["  "])
    );
    assert_eq!(
        cldr_data::character_fallback("U+20B5").unwrap().unwrap(),
        serde_json::json!(["¢", "Ȼ", "GHS"])
    );
    assert!(cldr_data::character_fallback("U+0000").unwrap().is_none());
    assert!(cldr_data::character_fallback("nope").unwrap().is_none());

    let map = cldr_data::character_fallbacks().unwrap();
    let map = map.as_object().unwrap();
    assert_eq!(map.len(), 169);
    let total: usize = map
        .values()
        .map(|list| list.as_array().unwrap().len())
        .sum();
    assert_eq!(total, 179);
}
