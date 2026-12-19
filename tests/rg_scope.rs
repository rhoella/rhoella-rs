//! The rg-scope parity (rhoella/rhoella#261): the Rust core's rg_scope
//! must match the Ruby reference exactly — the 16 rgPath declarations
//! of the CLDR supplemental rgScope.xml, in order.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn rg_scope_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/rg-scope-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let got = cldr_data::rg_scope().expect("rg_scope");
    assert_eq!(got, oracle["rg_scope"]);
    let paths = got.as_array().expect("paths");
    assert_eq!(paths.len(), 16);
    assert_eq!(
        paths[0],
        "//supplementalData/currencyData/fractions/info[@iso4217='#'][@digits='*'][@rounding='*'][@cashDigits='*'][@cashRounding='*']"
    );
    assert!(paths.contains(&serde_json::json!(
        "//supplementalData/weekData/firstDay[@day='*'][@territories='#']"
    )));
}
