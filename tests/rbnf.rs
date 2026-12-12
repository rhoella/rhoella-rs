//! RBNF parity (the ruleset discovery surface and the evaluator's
//! reach): the Rust core's `rbnf_rulesets` table and its spellout /
//! ordinal rendering must match the Ruby reference exactly across the
//! oracle cases — the public rulesets per locale (private `%%` rulesets
//! stay out), the roles map (the citation cardinal/ordinal, null where
//! the bake has none), and a render per ruleset × integer sample. The
//! oracle records no unsupported row: the evaluator's subset covers
//! every public ruleset the package carries.

use rhoella::cldr_data;
use std::path::Path;

fn oracle() -> serde_json::Value {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/rbnf-oracle.json").expect("oracle"),
    )
    .expect("oracle parses")
}

#[test]
fn ruleset_discovery_matches_the_ruby_reference() {
    let oracle = oracle();
    let mut checked = 0;

    for case in oracle["cases"].as_array().expect("cases") {
        match case["kind"].as_str().expect("kind") {
            "rulesets" => {
                let locale = case["locale"].as_str().expect("locale");
                let got = cldr_data::rbnf_rulesets(locale).expect("rbnf_rulesets");
                assert_eq!(got["rulesets"], case["want"], "rulesets {locale}");
            }
            "roles" => {
                let locale = case["locale"].as_str().expect("locale");
                let got = cldr_data::rbnf_rulesets(locale).expect("rbnf_rulesets");
                assert_eq!(got["roles"], case["want"], "roles {locale}");
            }
            _ => continue,
        }
        checked += 1;
    }

    assert_eq!(checked, 180, "discovery coverage collapsed: {checked}");
}

#[test]
fn every_public_ruleset_renders_as_the_reference_does() {
    let oracle = oracle();
    let mut checked = 0;

    for case in oracle["cases"].as_array().expect("cases") {
        if case["kind"].as_str().expect("kind") != "render" {
            continue;
        }
        let locale = case["locale"].as_str().expect("locale");
        let ruleset = case["ruleset"].as_str().expect("ruleset");
        let number = case["n"].as_i64().expect("n") as i128;
        let surface_ordinal = ruleset.contains("ordinal");

        if case.get("error").is_some() {
            let got = if surface_ordinal {
                cldr_data::ordinal(number, locale, ruleset)
            } else {
                cldr_data::spellout(number, locale, ruleset)
            }
            .expect_err("the oracle pins an unsupported ruleset");
            assert!(
                format!("{got}").contains(case["error"].as_str().expect("error class")),
                "{got}"
            );
        } else {
            let got = if surface_ordinal {
                cldr_data::ordinal(number, locale, ruleset)
            } else {
                cldr_data::spellout(number, locale, ruleset)
            }
            .expect("the oracle pins a rendered value");
            assert_eq!(
                got,
                case["want"].as_str().expect("want"),
                "{locale}/{ruleset}/{number}"
            );
        }
        checked += 1;
    }

    assert!(checked > 14_000, "render coverage collapsed: {checked}");
}

#[test]
fn the_rbnf_discovery_error_contract_is_loud() {
    let _ = oracle();

    // A locale the package lacks is a loud CldrError — the rbnf
    // family's law (never nil, never an English fallback).
    let error = cldr_data::rbnf_rulesets("xx").expect_err("locale");
    assert!(
        format!("{error}").contains("no baked rbnf data for locale \"xx\""),
        "{error}"
    );
}
