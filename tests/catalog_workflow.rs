//! Catalog QA, diff and pseudo-localization (rhoella/rhoella#495, #497):
//! `qa_catalog`, `diff_catalog` and `pseudo_localize` replay
//! tests/catalog-workflow-oracle.json (14 qa + 6 diff + 5 pseudo cases)
//! byte-for-byte against the Ruby reference, plus the report-shape and
//! argument laws.

use std::path::Path;

use rhoella::cldr_data;
use serde_json::json;

#[test]
fn catalog_workflow_oracle_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/catalog-workflow-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");

    let mut qa_checked = 0;
    for case in oracle["qa"].as_array().expect("qa") {
        let name = case["name"].as_str().expect("name");
        let report = rhoella::qa_catalog(
            case["source"].as_str().expect("source"),
            case["target"].as_str().expect("target"),
            case["source_locale"].as_str().expect("source_locale"),
            case["target_locale"].as_str().expect("target_locale"),
        )
        .expect("qa_catalog");
        assert_eq!(report["findings"], case["findings"], "qa case {name}");
        let count = case["findings"].as_array().expect("findings").len();
        assert_eq!(
            report["summary"],
            json!({"findings": count}),
            "qa case {name}"
        );
        assert_eq!(report["source"], case["source"], "qa case {name}");
        assert_eq!(report["target"], case["target"], "qa case {name}");
        qa_checked += 1;
    }
    assert_eq!(qa_checked, 14);

    let mut diff_checked = 0;
    for case in oracle["diff"].as_array().expect("diff") {
        let name = case["name"].as_str().expect("name");
        let report = rhoella::diff_catalog(
            case["old"].as_str().expect("old"),
            case["new"].as_str().expect("new"),
        )
        .expect("diff_catalog");
        assert_eq!(report["changes"], case["changes"], "diff case {name}");
        let count = case["changes"].as_array().expect("changes").len();
        assert_eq!(
            report["summary"],
            json!({"changes": count}),
            "diff case {name}"
        );
        assert_eq!(report["old"], case["old"], "diff case {name}");
        assert_eq!(report["new"], case["new"], "diff case {name}");
        diff_checked += 1;
    }
    assert_eq!(diff_checked, 6);

    let mut pseudo_checked = 0;
    for case in oracle["pseudo"].as_array().expect("pseudo") {
        let got = rhoella::pseudo_localize(case["input"].as_str().expect("input"));
        assert_eq!(got, case["output"].as_str().expect("output"));
        pseudo_checked += 1;
    }
    assert_eq!(pseudo_checked, 5);
}

#[test]
fn the_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    // A clean translation: no findings, exit status clean.
    let report = rhoella::qa_catalog("hello = Hello\n", "hello = Bonjour\n", "en", "fr")
        .expect("qa_catalog");
    assert_eq!(report["findings"], json!([]));
    assert_eq!(report["summary"], json!({"findings": 0}));

    // A missing plural arm names the CLDR category of the target locale.
    let source =
        "items = { NUMBER($count) ->\n    [one] One item\n   *[other] { $count } items\n}\n";
    let target = "items = { NUMBER($count) ->\n    [one] Jeden element\n   *[other] { $count } elementów\n}\n";
    let report = rhoella::qa_catalog(source, target, "en", "pl").expect("qa_catalog");
    let findings = report["findings"].as_array().expect("findings");
    let details: Vec<&str> = findings
        .iter()
        .map(|finding| finding["detail"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(details, vec!["few", "many"]);
    assert!(findings
        .iter()
        .all(|finding| finding["code"] == "missing-plural-arm"));

    // No target locale (or an unknown one): the plural-arm check is skipped.
    for locale in ["", "xx"] {
        let report = rhoella::qa_catalog(source, target, "en", locale).expect("qa_catalog");
        assert_eq!(report["findings"], json!([]), "locale {locale:?}");
    }

    // The report records keep every key, nulls included.
    let report = rhoella::qa_catalog("greet = Hi\nbye = Bye\n", "greet = Salut\n", "en", "fr")
        .expect("qa_catalog");
    assert_eq!(
        report["findings"],
        json!([{"code": "missing-message", "entry": "bye", "attribute": null, "detail": "", "side": null}])
    );

    // Diff: added/removed/changed-value with the deterministic order.
    let diff = rhoella::diff_catalog(
        "greet = Hello { $name }\nbye = Bye\n",
        "greet = Hello { $name } { $title }\nwelcome = Welcome\n",
    )
    .expect("diff_catalog");
    let codes: Vec<&str> = diff["changes"]
        .as_array()
        .expect("changes")
        .iter()
        .map(|change| change["code"].as_str().expect("code"))
        .collect();
    assert_eq!(
        codes,
        vec!["changed-value", "variable-added", "removed", "added"]
    );
    assert_eq!(diff["summary"], json!({"changes": 4}));

    // Pseudo-localization: the fixed accent map, everything else unchanged.
    assert_eq!(rhoella::pseudo_localize("Hello, world!"), "Ĥéļļó, ŵóŕļď!");
    assert_eq!(rhoella::pseudo_localize("ABC xyz 123"), "ÁɃÇ ẋýź 123");
    assert_eq!(rhoella::pseudo_localize(""), "");
}
