//! Display-name parity (rhoella#39): the Rust core's display_name must
//! match the Ruby reference exactly (JSON-equal) across the oracle
//! cases — languages, scripts, territories, subtag locales, unknown
//! codes/locales (nil), and the loud unknown-kind error.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn display_names_match_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/display-names-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case[0].as_str().expect("locale");
        let kind = case[1].as_str().expect("kind");
        let code = case[2].as_str().expect("code");
        let want = case[3].as_str().map(str::to_string);
        let got = cldr_data::display_name(code, locale, kind).expect("display_name");
        assert_eq!(got, want, "display_name({code:?}, {locale:?}, {kind:?})");
        checked += 1;
    }
    assert!(checked > 600, "oracle coverage collapsed: {checked}");
}

#[test]
fn unknown_display_name_kind_is_loud() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let error = cldr_data::display_name("de", "en", "planet").expect_err("unknown kind");
    assert!(
        format!("{error}").contains("unknown display-name kind"),
        "unexpected error: {error}"
    );
}
