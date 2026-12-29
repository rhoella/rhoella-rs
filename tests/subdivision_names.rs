//! The subdivision-names parity (rhoella/rhoella#435): the Rust core's
//! subdivision_names / subdivision_name must match the Ruby reference
//! exactly across the oracle cases — every baked locale's record, the
//! subtag ladder, the localized gb* names, the unknown code/locale nils.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn subdivision_names_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/subdivision-names-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let kind = case["kind"].as_str().expect("kind");
        let locale = case["locale"].as_str().expect("locale");
        if kind == "subdivision_name" {
            let code = case["code"].as_str().expect("code");
            let got = cldr_data::subdivision_name(code, locale).expect("subdivision_name");
            let want = case["want"].as_str().map(str::to_string);
            assert_eq!(got, want, "subdivision_name({code:?}, {locale:?})");
        } else {
            let got = cldr_data::subdivision_names(locale).expect("subdivision_names");
            if case["want"].is_null() {
                assert!(got.is_none(), "{kind} {locale} expected None, got {got:?}");
            } else {
                assert_eq!(got.as_ref(), Some(&case["want"]), "{kind} {locale}");
            }
        }
        checked += 1;
    }
    assert_eq!(checked, 122);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    assert_eq!(
        cldr_data::subdivision_name("ad02", "en").unwrap().as_deref(),
        Some("Canillo")
    );
    assert_eq!(
        cldr_data::subdivision_name("gbeng", "en").unwrap().as_deref(),
        Some("England")
    );
    assert_eq!(
        cldr_data::subdivision_name("usca", "en-US").unwrap().as_deref(),
        Some("California")
    );
    assert_eq!(
        cldr_data::subdivision_name("gbeng", "fr").unwrap().as_deref(),
        Some("Angleterre")
    );
    assert_eq!(cldr_data::subdivision_name("ad02", "de").unwrap(), None);
    assert_eq!(cldr_data::subdivision_name("gbeng", "bo").unwrap(), None);
    assert_eq!(cldr_data::subdivision_name("gbeng", "xx").unwrap(), None);

    let en = cldr_data::subdivision_names("en").unwrap().expect("en");
    assert_eq!(en["locale"], "en");
    assert_eq!(en["inherited_from"], "en");
    assert_eq!(en["names"].as_object().expect("names").len(), 5425);
    let en_gb = cldr_data::subdivision_names("en-GB").unwrap().expect("en-GB");
    assert_eq!(en_gb["locale"], "en-GB");
    assert_eq!(en_gb["inherited_from"], "en");
    assert_eq!(en_gb["names"], en["names"]);
    assert_eq!(
        cldr_data::subdivision_names("fr-FR").unwrap(),
        cldr_data::subdivision_names("fr").unwrap()
    );
    assert!(cldr_data::subdivision_names("xx").unwrap().is_none());
    assert!(cldr_data::subdivision_names("bo").unwrap().is_none());
}
