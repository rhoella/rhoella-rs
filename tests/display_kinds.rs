//! The display-name setting vocabulary parity (rhoella/rhoella#171):
//! the Rust core's display_name (key/type kinds) and code_pattern must
//! match the Ruby reference exactly across the oracle cases — the
//! BCP 47 extension-key names, the compound "key@value" type names,
//! the "Language: {0}" code patterns (the {0} stays the host's), and
//! the quiet nil lookups.

use rhoella::cldr_data;
use std::path::Path;

fn oracle() -> serde_json::Value {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/display-kinds-oracle.json").expect("oracle"),
    )
    .expect("oracle parses")
}

#[test]
fn display_kinds_match_the_ruby_reference() {
    let oracle = oracle();

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let got: Option<String> = match case["kind"].as_str().expect("kind") {
            "name" => {
                let kind = case["display_kind"].as_str().expect("display_kind");
                let code = case["code"].as_str().expect("code");
                cldr_data::display_name(code, locale, kind).expect("display_name")
            }
            "code_pattern" => {
                let kind = case["pattern_kind"].as_str().expect("pattern_kind");
                cldr_data::code_pattern(kind, locale).expect("code_pattern")
            }
            other => panic!("unknown oracle kind {other:?}"),
        };
        let want = case["want"].as_str().map(str::to_string);
        assert_eq!(got, want, "{} {locale}", case["kind"]);
        checked += 1;
    }
    assert!(checked > 200, "oracle coverage collapsed: {checked}");
}

#[test]
fn the_setting_vocabulary_laws_hold() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    // The setting names: key → name, compound key@value → name.
    assert_eq!(
        cldr_data::display_name("calendar", "en-US", "key").expect("key"),
        Some("Calendar".to_string())
    );
    assert_eq!(
        cldr_data::display_name("calendar@buddhist", "en-US", "type").expect("type"),
        Some("Buddhist Calendar".to_string())
    );
    // The code patterns: the {0} stays the host's to fill.
    assert_eq!(
        cldr_data::code_pattern("language", "en-US").expect("pattern"),
        Some("Language: {0}".to_string())
    );
    // Quiet lookups on unknown codes and a locale the ladder misses.
    assert_eq!(cldr_data::display_name("nosuch", "en-US", "key").expect("key"), None);
    assert_eq!(
        cldr_data::display_name("calendar@nosuch", "en-US", "type").expect("type"),
        None
    );
    assert_eq!(cldr_data::code_pattern("language", "no").expect("pattern"), None);
    // Loud contract: an unknown kind and an unknown pattern kind.
    let error = cldr_data::display_name("x", "en-US", "font").unwrap_err();
    assert!(format!("{error}").contains("unknown display-name kind"), "{error}");
    let error = cldr_data::code_pattern("font", "en-US").unwrap_err();
    assert!(format!("{error}").contains("unknown code pattern kind"), "{error}");
}
