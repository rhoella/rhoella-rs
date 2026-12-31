//! The Fluent default functions of rhoella/rhoella#441 — the extended
//! `NUMBER` option matrix and the `DATETIME` builtin: the Rust core
//! replays the testsuite oracle (rhoella-testsuite v0.1.23,
//! `semantics/expected/fluent-functions.json`: 166 NUMBER + 133
//! DATETIME cases) to the pinned value or the pinned error, plus
//! contract checks for the fallback and error shapes.

use std::collections::HashMap;
use std::path::Path;

use rhoella::cldr_data;
use rhoella::FluentError;
use serde_json::Value;

const ORACLE: &str = "testsuite/semantics/expected/fluent-functions.json";

fn message_of(error: &FluentError) -> Option<&str> {
    match error {
        FluentError::Function(m) | FluentError::Cldr(m) => Some(m.as_str()),
        _ => None,
    }
}

fn vars_from(entry: &Value) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    if let Some(object) = entry["vars"].as_object() {
        for (name, value) in object {
            let text = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            vars.insert(name.clone(), text);
        }
    }
    vars
}

#[test]
fn fluent_functions_match_the_ruby_reference_over_the_oracle() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let oracle: Value =
        serde_json::from_str(&std::fs::read_to_string(ORACLE).expect("oracle")).expect("parses");
    let mut counts: Vec<(&str, usize)> = Vec::new();
    let empty = HashMap::new();
    for family in ["number", "datetime"] {
        let cases = oracle[family].as_object().expect("family map");
        let mut checked = 0usize;
        for (id, entry) in cases {
            let pattern = entry["pattern"].as_str().expect("pattern");
            let vars = vars_from(entry);
            let result = rhoella::format(pattern, &vars, &empty);
            match result {
                Ok(value) => {
                    assert!(
                        entry.get("error").is_none(),
                        "{family}/{id}: expected the error {:?}, rendered {value:?}",
                        entry["error"]
                    );
                    assert_eq!(
                        value,
                        entry["expected"].as_str().expect("expected"),
                        "{family}/{id}: {pattern} with {vars:?}"
                    );
                }
                Err(error) => {
                    let kind = entry["error"].as_str().unwrap_or_else(|| {
                        panic!("{family}/{id}: unexpected error {error:?} (expected {:?})", entry["expected"])
                    });
                    assert_eq!(error.kind(), kind, "{family}/{id}: {error:?}");
                    assert_eq!(
                        message_of(&error),
                        entry["error_message"].as_str(),
                        "{family}/{id}: error message"
                    );
                }
            }
            checked += 1;
        }
        counts.push((family, checked));
    }
    assert_eq!(
        counts,
        vec![("number", 166), ("datetime", 133)],
        "oracle coverage changed"
    );
}

#[test]
fn number_contract_fallbacks_and_errors() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let empty = HashMap::new();
    let fmt = |pattern: &str, vars: &[(&str, &str)]| {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        rhoella::format(pattern, &map, &empty)
    };

    // Invalid option values and non-numeric input render the NUMBER()
    // fallback (a FunctionError).
    assert_eq!(
        fmt(r#"{ NUMBER($n, style: "money") }"#, &[("n", "5")]).expect("fallback"),
        "NUMBER()"
    );
    assert_eq!(
        fmt(r#"{ NUMBER($n, signDisplay: "bogus") }"#, &[("n", "5")]).expect("fallback"),
        "NUMBER()"
    );
    assert_eq!(
        fmt("{ NUMBER($n) }", &[("n", "soon")]).expect("fallback"),
        "NUMBER()"
    );
    assert_eq!(
        fmt(r#"{ NUMBER($n, numberingSystem: "roman") }"#, &[("n", "5")]).expect("fallback"),
        "NUMBER()"
    );
    assert_eq!(
        fmt(r#"{ NUMBER($n, style: "currency") }"#, &[("n", "5")]).expect("fallback"),
        "NUMBER()"
    );

    // Unknown locale and unknown unit are loud CldrErrors.
    let error = fmt(r#"{ NUMBER($n, locale: "xx") }"#, &[("n", "1")]).expect_err("locale");
    assert_eq!(error.kind(), "CldrError");
    assert!(format!("{error}").contains("no baked number symbols for locale \"xx\""));

    let error = fmt(r#"{ NUMBER($n, style: "unit", unit: "widget") }"#, &[("n", "5")])
        .expect_err("unit");
    assert_eq!(error.kind(), "CldrError");
    assert_eq!(
        message_of(&error),
        Some("no unit \"widget\" in the package (form \"short\", locale \"en-US\")")
    );
}

#[test]
fn datetime_contract_fallbacks_and_errors() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let empty = HashMap::new();
    let fmt = |pattern: &str, vars: &[(&str, &str)]| {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        rhoella::format(pattern, &map, &empty)
    };

    // Malformed input and invalid option values render DATETIME().
    for (pattern, value) in [
        ("{ DATETIME($d) }", "soon"),
        ("{ DATETIME($d) }", "2026-02-30"),
        ("{ DATETIME($d, dateStyle: \"huge\") }", "2026-12-30"),
        (
            "{ DATETIME($d, dateStyle: \"medium\", year: \"numeric\") }",
            "2026-12-30",
        ),
        (
            "{ DATETIME($d, hour: \"numeric\", timeZone: \"Europe/Berlin\") }",
            "2026-12-30T15:04:05",
        ),
        (
            "{ DATETIME($d, second: \"numeric\", fractionalSecondDigits: 4) }",
            "2026-12-30T15:04:05.123",
        ),
    ] {
        assert_eq!(
            fmt(pattern, &[("d", value)]).expect("fallback"),
            "DATETIME()",
            "{pattern} {value}"
        );
    }

    // An unknown locale is a loud CldrError.
    let error =
        fmt(r#"{ DATETIME($d, dateStyle: "medium", locale: "xx") }"#, &[("d", "2026-12-30")])
            .expect_err("locale");
    assert_eq!(error.kind(), "CldrError");
    assert!(format!("{error}").contains("no baked calendar symbols for locale \"xx\""));

    // The default shape, the style compositions and the zone names.
    assert_eq!(
        fmt("{ DATETIME($d) }", &[("d", "2026-12-30")]).expect("default"),
        "12/30/2026"
    );
    assert_eq!(
        fmt(
            r#"{ DATETIME($d, dateStyle: "medium", timeStyle: "short") }"#,
            &[("d", "2026-12-30T15:04:05")]
        )
        .expect("styles"),
        "Dec 30, 2026, 3:04\u{202f}PM"
    );
    assert_eq!(
        fmt(
            r#"{ DATETIME($d, hour: "numeric", minute: "numeric", timeZoneName: "long") }"#,
            &[("d", "2026-12-30T15:04:05")]
        )
        .expect("zone"),
        "3:04\u{202f}PM Coordinated Universal Time"
    );
}
