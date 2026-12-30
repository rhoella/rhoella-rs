//! MessageFormat 2 — the full specification (rhoella/rhoella#269, #405):
//! the oracle cases from the Ruby reference (tests/mf2-oracle.json,
//! version 2) — the formatted string, the emitted errors in order, the
//! structured parts, the data-model errors and the syntax errors — must
//! be reproduced exactly.

use rhoella::{
    load_cldr_data, mf2_format_parts, mf2_format_with, FluentError, Mf2BidiIsolation, Mf2Value,
};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"));

fn attach_cldr_data() {
    load_cldr_data(Path::new(&format!("{ROOT}/tests/cldr-data")))
        .expect("the sealed cldr fixtures verify");
}

fn param_value(value: &Value) -> Mf2Value {
    match value {
        Value::String(text) => Mf2Value::Text(text.clone()),
        Value::Number(number) => Mf2Value::Number(number.as_f64().unwrap_or(0.0)),
        Value::Bool(b) => Mf2Value::Bool(*b),
        other => panic!("unsupported param value {other:?}"),
    }
}

#[test]
fn mf2_oracle_matches_the_ruby_reference() {
    attach_cldr_data();
    let oracle: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{ROOT}/tests/mf2-oracle.json")).expect("oracle"),
    )
    .expect("oracle parses");
    assert_eq!(oracle["version"].as_u64(), Some(2), "the version-2 oracle");

    let mut checked = 0;
    for case in oracle["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        let source = case["source"].as_str().expect("source");
        let locale = case["locale"].as_str().expect("locale");
        let isolation = match case["bidi_isolation"].as_str().unwrap_or("none") {
            "default" => Mf2BidiIsolation::Default,
            _ => Mf2BidiIsolation::None,
        };
        let params: HashMap<String, Mf2Value> = case["params"]
            .as_object()
            .expect("params")
            .iter()
            .map(|(k, v)| (k.clone(), param_value(v)))
            .collect();
        let want_errors: Vec<String> = case["errors"]
            .as_array()
            .map(|errors| {
                errors
                    .iter()
                    .map(|e| e.as_str().expect("error type").to_string())
                    .collect()
            })
            .unwrap_or_default();

        match case["error"].as_str() {
            Some("syntax") => {
                let err = mf2_format_with(source, &params, locale, isolation).expect_err(name);
                assert!(
                    matches!(err, FluentError::Parse(_)),
                    "{name}: expected a syntax error, got {err:?}"
                );
            }
            Some("data-model") => {
                let err = mf2_format_with(source, &params, locale, isolation).expect_err(name);
                let want = case["error_type"].as_str().expect("error_type");
                match err {
                    FluentError::DataModel(ref message) => {
                        assert!(
                            message.starts_with(&format!("{want}:")),
                            "{name}: {message}"
                        )
                    }
                    other => panic!("{name}: expected the data-model error {want}, got {other:?}"),
                }
            }
            _ => {
                let result = mf2_format_with(source, &params, locale, isolation)
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(result.text, case["want"].as_str().expect("want"), "{name}");
                let got_errors: Vec<String> =
                    result.errors.iter().map(|e| e.kind.clone()).collect();
                assert_eq!(got_errors, want_errors, "{name} errors");
                if let Some(parts) = case["parts"].as_array() {
                    let parts_result = mf2_format_parts(source, &params, locale, isolation)
                        .unwrap_or_else(|e| panic!("{name}: {e}"));
                    assert_eq!(
                        Value::Array(parts_result.parts.clone()),
                        Value::Array(parts.clone()),
                        "{name} parts"
                    );
                    let part_errors: Vec<String> =
                        parts_result.errors.iter().map(|e| e.kind.clone()).collect();
                    assert_eq!(part_errors, want_errors, "{name} part errors");
                }
            }
        }
        checked += 1;
    }
    assert_eq!(checked, oracle["cases"].as_array().expect("cases").len());
    println!("rust mf2 oracle: {checked} cases match the ruby reference");
}

// The mf2 fuzz target's first find (rhoella/rhoella-rs#128): a multibyte
// character inside a date-shaped literal operand panicked the ISO date
// parser on a non-char-boundary slice. The string is never a valid date
// source, so every date/time function must report a bad operand and
// keep the source as the fallback — never panic.
#[test]
fn date_shaped_operands_with_multibyte_characters_are_bad_operands() {
    attach_cldr_data();
    let params: HashMap<String, Mf2Value> = HashMap::new();
    let sources = [
        "{|\u{353D4}006-01-02| :date}",
        "{|2006-01-{\u{353D4}}| :date}",
        "{|2006-01-{\u{353D4}}03T15:04206| :time precision=second}",
        "{|2006-01-02T1{\u{353D4}}}3:04| :time}",
        "{|2006-01-02T03:{\u{353D4}}}4:05| :time}",
        "{|2006-01-02T03:04:{\u{353D4}}}| :time}",
        "{|2006-01-02T03:04:05.{\u{353D4}}}| :time}",
        "{|2006-01-02T03:04:05+{\u{353D4}}}:00| :time}",
        "{|2006-01-02T03:04:05{\u{353D4}}| :time}",
    ];
    for source in sources {
        let result = mf2_format_with(source, &params, "en", Mf2BidiIsolation::None)
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert!(!result.errors.is_empty(), "{source}: {result:?}");
        let parts = mf2_format_parts(source, &params, "en", Mf2BidiIsolation::None)
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert!(!parts.errors.is_empty(), "{source}: {parts:?}");
    }
}

// The mf2 fuzz target's second find (rhoella/rhoella-rs#129): a number
// literal with a huge exponent (`22200846463E11031248`) expanded into an
// 11-million-digit plain decimal and hung the formatter. The number
// functions bound the plain expansion (1,000 integer digits, scale
// 1,000): out-of-range operands are a bad operand and fall back to the
// literal source instead of expanding.
#[test]
fn huge_number_literals_are_bad_operands_not_hangs() {
    attach_cldr_data();
    let params: HashMap<String, Mf2Value> = HashMap::new();
    let errors_of = |source: &str| {
        let result = mf2_format_with(source, &params, "en", Mf2BidiIsolation::None)
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        (
            result.text,
            result.errors.iter().map(|e| e.kind.clone()).collect::<Vec<_>>(),
        )
    };
    for (source, fallback) in [
        ("{|22200846463E11031248| :number}", "{|22200846463E11031248|}"),
        ("{22200846463E11031248 :number}", "{|22200846463E11031248|}"),
        ("{|1E-1001| :number}", "{|1E-1001|}"),
        ("{|1E1000| :number}", "{|1E1000|}"),
        ("{|22200846463E11031248| :integer}", "{|22200846463E11031248|}"),
    ] {
        let (text, errors) = errors_of(source);
        assert_eq!(text, fallback, "{source}");
        assert_eq!(errors, vec!["bad-operand".to_string()], "{source}");
    }
    // Inside the bound the exact decimal still formats (1,000 digits with
    // grouping, the scale floor at 1e-1000 rounds to 0), and the derived
    // functions stay bounded too.
    let (text, errors) = errors_of("{|1E999| :number}");
    assert_eq!(text.len(), 1333, "1000 digits + 333 group separators");
    assert!(text.starts_with("1,000,000,"), "{text}");
    assert!(errors.is_empty());
    let (text, errors) = errors_of("{|1E-1000| :number}");
    assert_eq!(text, "0");
    assert!(errors.is_empty());
    let (text, errors) = errors_of("{|1E998| :percent}");
    assert!(text.ends_with('%'), "{text}");
    assert!(errors.is_empty());
    let (text, errors) = errors_of("{|1E999| :integer}");
    assert_eq!(text.len(), 1333);
    assert!(errors.is_empty());
}
