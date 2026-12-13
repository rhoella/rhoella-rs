//! Currency-vocabulary parity: the Rust core's currency_name /
//! currency_symbol / currency_pattern must match the Ruby reference
//! exactly across the oracle cases — display names, the standard and
//! narrow symbols (CLDR's fallback laws: a missing narrow symbol takes
//! the standard one, a currency without a symbol takes its ISO code),
//! per-count amount patterns composed as "{0} <name>", and the
//! subtag-ladder fallback (None for a locale the package lacks).

use rhoella::cldr_data;
use std::path::Path;

fn oracle() -> serde_json::Value {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/currency-oracle.json").expect("oracle"),
    )
    .expect("oracle parses")
}

#[test]
fn currencies_match_the_ruby_reference() {
    let oracle = oracle();

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let locale = case["locale"].as_str().expect("locale");
        let code = case["code"].as_str().expect("code");
        let want = case["want"].as_str().map(str::to_string);
        let got = match case["kind"].as_str().expect("kind") {
            "name" => cldr_data::currency_name(code, locale).expect("currency_name"),
            "symbol" => {
                let form = case["form"].as_str().expect("form");
                cldr_data::currency_symbol(code, locale, form).expect("currency_symbol")
            }
            "pattern" => {
                let count = case["count"].as_str().expect("count");
                cldr_data::currency_pattern(code, count, locale).expect("currency_pattern")
            }
            other => panic!("unknown oracle kind {other:?}"),
        };
        assert_eq!(got, want, "{} {locale}/{code}: {case}", case["kind"]);
        checked += 1;
    }
    assert!(checked > 3_800, "oracle coverage collapsed: {checked}");
}

#[test]
fn the_currency_error_contract_is_loud() {
    let _ = oracle();

    // An unknown form or category, and a currency the package does not
    // carry, are loud CldrErrors — no English fallback.
    let error = cldr_data::currency_symbol("USD", "en-US", "wide").expect_err("form");
    assert!(
        format!("{error}").contains("unknown currency form"),
        "{error}"
    );

    let error = cldr_data::currency_name("ZZZ", "en-US").expect_err("code");
    assert!(
        format!("{error}").contains("no currency \"ZZZ\" in the package"),
        "{error}"
    );

    let error = cldr_data::currency_pattern("USD", "many-ish", "en-US").expect_err("category");
    assert!(
        format!("{error}").contains("unknown plural category"),
        "{error}"
    );
}
