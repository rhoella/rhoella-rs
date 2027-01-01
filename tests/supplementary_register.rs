//! The CLDR supplementary register (rhoella/rhoella#495, #498): the seven
//! code lookups replay tests/supplementary-register-oracle.json (1,496
//! cases) and return None for unknown codes.

use std::path::Path;

use rhoella::cldr_data;
use serde_json::json;

#[test]
fn supplementary_register_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/supplementary-register-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let surface = case["surface"].as_str().expect("surface");
        let arg = case["arg"].as_str().expect("arg");
        let want = &case["want"];
        let got = match surface {
            "script_metadata" => rhoella::script_metadata(arg),
            "territory_info" => rhoella::territory_info(arg),
            "primary_zone" => rhoella::primary_zone(arg),
            "calendar_data" => rhoella::calendar_data(arg),
            "code_mappings" => rhoella::code_mappings(arg),
            "language_group" => rhoella::language_group(arg),
            "language_groups" => rhoella::language_groups(arg),
            other => panic!("unknown oracle surface {other}"),
        }
        .expect("register lookup");
        match got {
            Some(value) => assert_eq!(&value, want, "{surface}({arg:?})"),
            None => assert!(want.is_null(), "{surface}({arg:?}): want {want}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 1496);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    // Plain code lookups: exact code, no ladder, no fallback.
    let latn = rhoella::script_metadata("Latn").unwrap().expect("Latn");
    assert_eq!(latn["rtl"], "NO");
    assert_eq!(latn["has_case"], "YES");
    let arab = rhoella::script_metadata("Arab").unwrap().expect("Arab");
    assert_eq!(arab["rtl"], "YES");
    assert_eq!(arab["has_case"], "NO");
    assert_eq!(rhoella::script_metadata("latn").unwrap(), None);
    assert_eq!(rhoella::script_metadata("Xxxx").unwrap(), None);

    let de = rhoella::territory_info("DE").unwrap().expect("DE");
    assert!(de["population"].as_i64().expect("population") > 0);
    assert_eq!(de["languages"]["de"]["official_status"], "official");
    assert_eq!(rhoella::territory_info("ZZZ").unwrap(), None);

    assert_eq!(
        rhoella::primary_zone("DE").unwrap(),
        Some(json!("Europe/Berlin"))
    );
    assert_eq!(rhoella::primary_zone("US").unwrap(), None);

    let gregorian = rhoella::calendar_data("gregorian")
        .unwrap()
        .expect("gregorian");
    assert_eq!(gregorian["calendar_system"], "solar");
    assert!(!gregorian["eras"].as_array().expect("eras").is_empty());
    assert_eq!(rhoella::calendar_data("nope").unwrap(), None);

    let ad = rhoella::code_mappings("AD").unwrap().expect("AD");
    assert_eq!(ad["alpha3"], "AND");
    assert_eq!(ad["numeric"], "020");
    assert_eq!(rhoella::code_mappings("Xxxx").unwrap(), None);

    let gem = rhoella::language_group("gem").unwrap().expect("gem");
    assert!(gem.as_array().expect("members").iter().any(|m| m == "gmw"));
    let gmw = rhoella::language_group("gmw").unwrap().expect("gmw");
    assert!(gmw.as_array().expect("members").iter().any(|m| m == "en"));
    assert_eq!(rhoella::language_group("Xxxx").unwrap(), None);

    let groups = rhoella::language_groups("en").unwrap().expect("en");
    assert!(groups
        .as_array()
        .expect("groups")
        .iter()
        .any(|g| g == "gmw"));
    assert_eq!(rhoella::language_groups("Xxxx").unwrap(), None);

    // The same lookups are reachable through the cldr_data module.
    assert_eq!(
        rhoella::cldr_data::primary_zone("DE").unwrap(),
        rhoella::primary_zone("DE").unwrap()
    );
}
