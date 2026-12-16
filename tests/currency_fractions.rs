//! The currency fraction metadata parity (rhoella/rhoella#193): the Rust
//! core's currency_fraction must match the Ruby reference exactly across
//! the oracle cases (82 rows): the 75 listed codes' resolved fraction
//! records and the DEFAULT fallback for unlisted codes.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn currency_fractions_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/currency-fractions-oracle.json")
            .expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let code = case["code"].as_str().expect("code");
        let got = cldr_data::currency_fraction(code).expect("currency_fraction");
        assert_eq!(got, case["want"], "{kind} {code}");
        checked += 1;
    }
    assert_eq!(checked, 82);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let jpy = cldr_data::currency_fraction("JPY").unwrap();
    assert_eq!(jpy["digits"], 0);
    assert_eq!(jpy["cash_digits"], 0);
    let bhd = cldr_data::currency_fraction("BHD").unwrap();
    assert_eq!(bhd["digits"], 3);
    let cad = cldr_data::currency_fraction("CAD").unwrap();
    assert_eq!(cad["digits"], 2);
    assert_eq!(cad["cash_rounding"], 5);
    let dkk = cldr_data::currency_fraction("DKK").unwrap();
    assert_eq!(dkk["cash_rounding"], 50);
    let mru = cldr_data::currency_fraction("MRU").unwrap();
    assert_eq!(mru["cash_rounding"], 20);
    let amd = cldr_data::currency_fraction("AMD").unwrap();
    assert_eq!(amd["digits"], 2);
    assert_eq!(amd["cash_digits"], 0);
    // The TR35 default rule: an unlisted code takes the default record.
    let usd = cldr_data::currency_fraction("USD").unwrap();
    assert_eq!(usd["digits"], 2);
    assert_eq!(usd["rounding"], 0);
    assert_eq!(usd["cash_digits"], 2);
    assert_eq!(usd["cash_rounding"], 0);
    let zzz = cldr_data::currency_fraction("ZZZ").unwrap();
    assert_eq!(zzz, usd);
}
