//! The official Unicode MessageFormat 2 conformance suite in the Rust core
//! (rhoella/rhoella#411): `testsuite/mf2/*.json` — the vendored
//! rhoella-testsuite v0.1.18 copy of `unicode-org/message-format-wg`
//! `test/tests` at `f7de92a0593b`, 16 files, 462 cases. Every case runs
//! with the suite's own assertions — the formatted string (`exp`), the
//! structured parts (`expParts`, a subset match), and the emitted errors in
//! order (`expErrors`, and none when the suite expects none) — through the
//! public API with the host-function registry; the suite's test-only
//! functions (`:test:function`, `:test:select`, `:test:format`) are host
//! functions here, never in the library (the Ruby runner's
//! `tools/mf2_conformance.rb` is the reference this port follows).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use rhoella::{
    cldr_data::load_cldr_data, mf2_format_parts_with_functions, mf2_format_with_functions,
    FluentError, Mf2BidiIsolation, Mf2HostContext, Mf2HostFunction, Mf2HostFunctions,
    Mf2HostOperand, Mf2HostOperandRef, Mf2HostOption, Mf2HostValue, Mf2Value,
};
use serde_json::Value as Json;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

// ---- the suite's test-only functions (test/README.md) ----------------------

/// The resolved value of `:test:function` / `:test:select` / `:test:format`:
/// the numeric Input plus DecimalPlaces / FailsFormat / FailsSelect.
#[derive(Debug)]
struct TestValue {
    input: f64,
    decimal_places: u8,
    fails_format: bool,
    fails_select: bool,
    formattable: bool,
    selectable: bool,
}

impl Mf2HostValue for TestValue {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// Used as an option value, the resolved value is the Input value.
    fn unwrap_value(&self) -> Mf2HostOperand {
        Mf2HostOperand::Number(self.input)
    }

    fn format(&self) -> Result<String, (String, String)> {
        if self.fails_format {
            return Err((
                "bad-option".into(),
                "the test function fails to format".into(),
            ));
        }
        if !self.formattable {
            return Err((
                "not-formattable".into(),
                ":test:select cannot be formatted".into(),
            ));
        }
        let sign = if self.input < 0.0 { "-" } else { "" };
        let abs = self.input.abs();
        let int = abs.floor();
        let mut text = format!("{sign}{}", int as i64);
        if self.decimal_places == 1 {
            text.push_str(&format!(".{}", ((abs - int) * 10.0).floor() as i64));
        }
        Ok(text)
    }

    fn part_type(&self) -> &str {
        "test"
    }

    fn selectable(&self) -> bool {
        self.selectable && !self.fails_select
    }

    fn matches(&self, key: &str) -> bool {
        self.input == 1.0 && (key == "1" || (self.decimal_places == 1 && key == "1.0"))
    }

    fn better_than(&self, k1: &str, _k2: &str) -> bool {
        k1 == "1.0"
    }

    fn is_ltr(&self) -> Option<bool> {
        Some(true)
    }
}

/// The `:test:*` handler: resolves its operand and options into a TestValue.
struct TestFunction {
    name: &'static str,
}

impl Mf2HostFunction for TestFunction {
    fn resolve(
        &self,
        operand: Option<Mf2HostOperandRef<'_>>,
        options: &HashMap<String, Mf2HostOption>,
        ctx: &mut Mf2HostContext<'_>,
    ) -> Option<Arc<dyn Mf2HostValue>> {
        let mut input: Option<f64> = None;
        let mut decimal_places = 0u8;
        let mut fails_format = false;
        let mut fails_select = false;
        match operand {
            Some(Mf2HostOperandRef::Host(host)) => {
                if let Some(value) = host.as_any().downcast_ref::<TestValue>() {
                    input = Some(value.input);
                    decimal_places = value.decimal_places;
                    fails_format = value.fails_format;
                    fails_select = value.fails_select;
                }
            }
            Some(Mf2HostOperandRef::Number(number)) => input = Some(number),
            Some(Mf2HostOperandRef::Text(text)) => input = text.parse::<f64>().ok(),
            Some(Mf2HostOperandRef::Unknown(raw)) => input = raw.parse::<f64>().ok(),
            Some(Mf2HostOperandRef::Fallback(_)) | None => {}
        }
        let Some(input) = input else {
            ctx.emit(
                "bad-operand",
                "the test function requires a numeric operand",
            );
            return None;
        };

        if let Some(option) = options.get("decimalPlaces") {
            let places = match &option.value {
                Mf2HostOperand::Text(text) if text == "0" || text == "1" => text.parse::<u8>().ok(),
                Mf2HostOperand::Number(number) if *number == 0.0 || *number == 1.0 => {
                    Some(*number as u8)
                }
                _ => None,
            };
            match places {
                Some(places) => decimal_places = places,
                None => {
                    ctx.emit("bad-option", "invalid decimalPlaces");
                    return None;
                }
            }
        }

        if let Some(option) = options.get("fails") {
            let text = match &option.value {
                Mf2HostOperand::Text(text) => text.clone(),
                Mf2HostOperand::Number(number) => format!("{number}"),
                Mf2HostOperand::Bool(flag) => flag.to_string(),
            };
            match text.as_str() {
                "always" => {
                    fails_format = true;
                    fails_select = true;
                }
                "format" => fails_format = true,
                "select" => fails_select = true,
                "never" => {}
                _ => ctx.emit("bad-option", "invalid fails"),
            }
        }

        Some(Arc::new(TestValue {
            input,
            decimal_places,
            fails_format,
            fails_select,
            formattable: self.name != "test:select",
            selectable: self.name != "test:format",
        }))
    }
}

fn test_functions() -> Mf2HostFunctions {
    let mut functions: Mf2HostFunctions = HashMap::new();
    for name in ["test:function", "test:select", "test:format"] {
        functions.insert(name.to_string(), Arc::new(TestFunction { name }));
    }
    functions
}

// ---- the assertions ---------------------------------------------------------

/// The suite's part comparison: a subset match on objects (an extra key or
/// option in the actual part is allowed) and an exact-length, element-wise
/// match on arrays.
fn subset_match(expected: &Json, actual: &Json) -> bool {
    match (expected, actual) {
        (Json::Object(e), Json::Object(a)) => e
            .iter()
            .all(|(key, value)| a.get(key).is_some_and(|actual| subset_match(value, actual))),
        (Json::Array(e), Json::Array(a)) => {
            e.len() == a.len() && e.iter().zip(a).all(|(e, a)| subset_match(e, a))
        }
        _ => expected == actual,
    }
}

fn suite_dir() -> PathBuf {
    root().join("testsuite/mf2")
}

fn parse_error_kind(error: &FluentError) -> String {
    match error {
        FluentError::DataModel(message) => message.split(':').next().unwrap_or(message).to_string(),
        FluentError::Parse(_) => "syntax-error".to_string(),
        other => panic!("unexpected error from mf2_format: {other}"),
    }
}

fn param_value(value: &Json) -> Mf2Value {
    match value {
        Json::String(text) => Mf2Value::Text(text.clone()),
        Json::Number(number) => Mf2Value::Number(number.as_f64().unwrap_or(f64::NAN)),
        Json::Bool(flag) => Mf2Value::Bool(*flag),
        other => panic!("a suite param must be a string, number or boolean: {other}"),
    }
}

fn isolation_of(value: Option<&Json>, default: Option<&Json>) -> Mf2BidiIsolation {
    let text = value
        .or(default)
        .and_then(Json::as_str)
        .unwrap_or("default");
    if text == "none" {
        Mf2BidiIsolation::None
    } else {
        Mf2BidiIsolation::Default
    }
}

#[test]
fn official_suite_matches_the_ruby_reference() {
    load_cldr_data(root().join("tests/cldr-data")).expect("the CLDR fixture package loads");
    let functions = test_functions();
    let manifest: Json = serde_json::from_str(
        &std::fs::read_to_string(suite_dir().join("manifest.json")).expect("mf2/manifest.json"),
    )
    .expect("manifest json");
    assert_eq!(
        manifest["commit"], "f7de92a0593b2700e57bddc28233f17ea0876549",
        "the pinned suite commit"
    );

    let mut files: Vec<&String> = manifest["files"]
        .as_object()
        .expect("files")
        .keys()
        .collect();
    files.sort();

    let mut total = 0usize;
    let mut passed = 0usize;
    let mut string_cases = 0usize;
    let mut string_pass = 0usize;
    let mut parts_cases = 0usize;
    let mut parts_pass = 0usize;
    let mut error_cases = 0usize;
    let mut error_pass = 0usize;
    let mut failures: Vec<String> = Vec::new();

    for file in files {
        let data: Json = serde_json::from_str(
            &std::fs::read_to_string(suite_dir().join(file)).expect("suite file"),
        )
        .expect("suite json");
        let defaults = data
            .get("defaultTestProperties")
            .cloned()
            .unwrap_or(Json::Null);
        for test in data["tests"].as_array().expect("tests") {
            total += 1;
            let src = test["src"].as_str().expect("src");
            let params: HashMap<String, Mf2Value> = test["params"]
                .as_array()
                .map(|params| {
                    params
                        .iter()
                        .map(|param| {
                            (
                                param["name"].as_str().expect("param name").to_string(),
                                param_value(&param["value"]),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let locale = test["locale"]
                .as_str()
                .or_else(|| defaults["locale"].as_str())
                .unwrap_or("en-US");
            let isolation = isolation_of(test.get("bidiIsolation"), defaults.get("bidiIsolation"));
            let expected_errors: Vec<String> =
                match test.get("expErrors").or_else(|| defaults.get("expErrors")) {
                    Some(Json::Array(errors)) => errors
                        .iter()
                        .map(|error| error["type"].as_str().expect("error type").to_string())
                        .collect(),
                    _ => Vec::new(),
                };

            let formatted = mf2_format_with_functions(src, &params, locale, isolation, &functions);
            let mut case_pass = true;
            let emitted: Vec<String>;
            let mut out: Option<String> = None;
            match formatted {
                Ok(result) => {
                    out = Some(result.text);
                    emitted = result.errors.iter().map(|e| e.kind.clone()).collect();
                }
                Err(error) => {
                    emitted = vec![parse_error_kind(&error)];
                }
            }
            // The error assertion: the emitted errors in order, and none when
            // the suite expects none.
            error_cases += 1;
            let errors_ok = emitted == expected_errors;
            if errors_ok {
                error_pass += 1;
            } else {
                case_pass = false;
                failures.push(format!(
                    "{file} {}: errors expected {expected_errors:?}, got {emitted:?}",
                    test["name"].as_str().unwrap_or("?")
                ));
            }

            if let Some(expected) = test.get("exp").and_then(Json::as_str) {
                string_cases += 1;
                let ok = out.as_deref() == Some(expected);
                if ok {
                    string_pass += 1;
                } else {
                    case_pass = false;
                    failures.push(format!(
                        "{file} {}: exp {expected:?}, got {:?}",
                        test["name"].as_str().unwrap_or("?"),
                        out.clone()
                            .unwrap_or_else(|| format!("raise {}", emitted[0]))
                    ));
                }
            }

            if let Some(expected_parts) = test.get("expParts") {
                parts_cases += 1;
                let parts =
                    mf2_format_parts_with_functions(src, &params, locale, isolation, &functions);
                let ok = match parts {
                    Ok(result) => {
                        let actual = Json::Array(result.parts);
                        subset_match(expected_parts, &actual)
                    }
                    Err(_) => false,
                };
                if ok {
                    parts_pass += 1;
                } else {
                    case_pass = false;
                    failures.push(format!(
                        "{file} {}: expParts differs",
                        test["name"].as_str().unwrap_or("?")
                    ));
                }
            }

            if case_pass {
                passed += 1;
            }
        }
    }

    for failure in failures.iter().take(40) {
        eprintln!("FAIL {failure}");
    }
    println!(
        "rust mf2 suite: {passed}/{total} (string {string_pass}/{string_cases}, parts {parts_pass}/{parts_cases}, errors {error_pass}/{error_cases})"
    );
    assert_eq!(total, 462, "the suite carries 462 cases");
    assert!(failures.is_empty(), "{} suite cases failed", failures.len());
}
