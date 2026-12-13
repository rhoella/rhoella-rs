//! The derived number-format record parity (the plurimath reader
//! surface, rhoella-cldr#1): the Rust core's number_format must match
//! the Ruby reference exactly across the oracle records — the latn
//! symbols, the minimum grouping digits, the grouping sizes, and the
//! patterns map (decimal / percent / currency — the ¤ placeholder
//! stays the host's to fill), with the subtag-ladder fallback (None
//! for a locale the package lacks).

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn number_format_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/number-format-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for (locale, want) in oracle["records"].as_object().expect("records") {
        let got = cldr_data::number_format(locale).expect("number_format");
        if want.is_null() {
            // The subtag-ladder fallback: `no` resolves to None.
            assert!(got.is_none(), "number_format {locale} must be None");
        } else {
            assert_eq!(got, Some(want.clone()), "number_format {locale}");
        }
        checked += 1;
    }
    assert!(checked >= 25, "oracle coverage collapsed: {checked}");
}
