//! RBNF fraction parity (rhoella/rhoella#170, the fraction subset): the
//! Rust core's spellout_decimal / ordinal_decimal must match the Ruby
//! reference exactly across the oracle cases — a render per public
//! ruleset × fractional sample, or the UnsupportedRuleError where the
//! ruleset has no applicable fraction rule.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn rbnf_fractions_match_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/rbnf-fractions-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let ruleset = case["ruleset"].as_str().expect("ruleset");
        let number = case["n"].as_str().expect("n");
        let surface_ordinal = ruleset.contains("ordinal");

        let got = if surface_ordinal {
            cldr_data::ordinal_decimal(number, locale, ruleset)
        } else {
            cldr_data::spellout_decimal(number, locale, ruleset)
        };

        if case.get("error").is_some() {
            let err = got.expect_err("the oracle pins an unsupported ruleset");
            assert!(
                format!("{err}").contains(case["error"].as_str().expect("error class")),
                "{err}"
            );
        } else {
            assert_eq!(
                got.expect("the oracle pins a rendered value"),
                case["want"].as_str().expect("want"),
                "{locale}/{ruleset}/{number}"
            );
        }
        checked += 1;
    }
    assert!(checked > 5000, "fraction oracle coverage collapsed: {checked}");
}
