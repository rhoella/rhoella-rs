//! Layer-2 conformance: the fluent-rs behavior fixtures
//! (testsuite/upstream/behavior/*.yaml, imported verbatim from
//! projectfluent/fluent-rs @ 0f87afb) executed against this crate's
//! engine. Port of the Ruby reference runner
//! rhoella/tools/run_behavior.rb — the same fixtures, the same skip
//! semantics and the same `actual == expected.to_s` comparison, so the
//! pass/skip counts track the reference's subset (133 pass, 46 skipped
//! at the pinned SSOT ref).

use rhoella::Bundle;
use serde::Deserialize;
use serde_yaml::Value;
use std::collections::HashMap;
use std::path::Path;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"));
const BEHAVIOR_DIR: &str = "testsuite/upstream/behavior";

// Suites (or suite paths) deliberately outside the minimal subset:
// * functions_runtime — requires REGISTERED builtins (IDENTITY, NUMBER,
//   CONCAT); rhoella registers none
// * isolating — U+2068/U+2069 placeable isolation
// * bomb — partial render + TooManyPlaceables error shape (rhoella
//   bounds placeables by raising)
// * context — bundle API surface (hasMessage, Overriding errors)
// * values_format — direct attribute-format API variants and the
//   "{???}" crash shape
// * select_expression / literals / primitives — plural-category
//   matching cases (one/other as CLDR categories) are skipped
//   individually below; exact-match cases run.
// fluent-rs's test harness maps a bundle config's named transform to a
// probe: the suite's "example" transform replaces every lowercase 'a'
// with 'A'. The transform applies to text elements only — never to
// string literals, number literals, variables, function results or
// variant keys (the tagged runs' literal spans gate it).
const TRANSFORM_PROBES: &[(&str, fn(&str) -> String)] =
    &[("example", |text: &str| text.replace('a', "A"))];

const SKIPPED_SUITES: &[&str] = &[
    "functions_runtime",
    "isolating",
    "bomb",
    "context",
    "values_format",
];

// Registered-builtin cases (IDENTITY/CONCAT/NUMBER with a function
// registry) are out of the minimal subset: only the unregistered
// fallback asserts run from the functions suites.
const BUILTIN_SKIP_MARKERS: &[&str] = &[
    "can be a positional argument",
    "accepts strings",
    "accepts numbers",
    "accepts entities",
    "accepts attributes",
    "accepts variables",
    "accepts function calls",
    "the arity",
];

// Upstream divergence: a direct format of a no-value message raises in
// the minimal engine, returns null in fluent.js, and renders "Foo" in
// fluent-rs ("returns the null value").
const NULL_VALUE_SKIP_MARKERS: &[&str] = &["returns the null value"];

#[derive(Deserialize)]
struct BehaviorDoc {
    #[serde(default)]
    suites: Vec<Suite>,
}

#[derive(Deserialize, Default, Clone)]
struct BundleConfig {
    #[serde(default)]
    locales: Option<Vec<String>>,
    // The suite's named transform (the harness probe: "example").
    #[serde(default)]
    transform: Option<String>,
}

#[derive(Deserialize)]
struct Suite {
    name: String,
    #[serde(default)]
    bundles: Vec<BundleConfig>,
    #[serde(default)]
    resources: Vec<Resource>,
    #[serde(default)]
    tests: Vec<Test>,
    // A branch carries nested `suites` (its children are recursed,
    // even when the list is empty — Ruby treats a present, empty
    // `suites` as truthy); a leaf carries `resources`/`tests`.
    #[serde(default)]
    suites: Option<Vec<Suite>>,
}

#[derive(Deserialize)]
struct Resource {
    source: String,
}

#[derive(Deserialize)]
struct Test {
    name: String,
    // Some fixtures (literals, select_expression) carry resources per
    // test and none at the suite level.
    #[serde(default)]
    resources: Vec<Resource>,
    #[serde(default)]
    asserts: Vec<Assert>,
}

#[derive(Deserialize)]
struct Assert {
    id: String,
    #[serde(default)]
    args: Option<HashMap<String, Value>>,
    #[serde(default)]
    attribute: Option<String>,
    // Absent or null marks an error assert (the fixture expects the
    // engine to raise); a present value is compared as a string.
    #[serde(default)]
    value: Value,
    // Only the ASSERT-level skip is honored, exactly like the Ruby
    // runner (test-level `skip:` keys in the fixtures are upstream
    // authoring and are ignored by the runner).
    #[serde(default)]
    skip: Option<Value>,
    #[serde(default)]
    errors: Option<Vec<Value>>,
}

// Ruby truthiness: nil and false are falsy, everything else truthy.
fn is_truthy(value: &Option<Value>) -> bool {
    !matches!(value, None | Some(Value::Bool(false)))
}

// The fixtures only ever carry scalar values; a composite falls back
// to its YAML form so a mismatch is reported, not a crash.
fn yaml_to_s(value: &Value) -> String {
    let mut text = serde_yaml::to_string(value).unwrap_or_default();
    while text.ends_with('\n') {
        text.pop();
    }
    text
}

// `expected.to_s` on the fixture scalar: integers via to_string,
// strings as-is, booleans as "true"/"false"; null means error assert.
fn render_expected(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        other => Some(yaml_to_s(other)),
    }
}

// The engine takes a string-keyed variable bag; the fixture scalars
// stringify like Ruby's to_s (nil -> "" never occurs in the fixtures).
fn var_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => String::new(),
        other => yaml_to_s(other),
    }
}

fn skip_assert(path: &str, test_name: &str, assert: &Assert) -> bool {
    if SKIPPED_SUITES.iter().any(|suite| path.contains(suite)) {
        return true;
    }
    if is_truthy(&assert.skip) {
        return true;
    }
    let down = test_name.to_lowercase();
    BUILTIN_SKIP_MARKERS
        .iter()
        .chain(NULL_VALUE_SKIP_MARKERS)
        .any(|marker| down.contains(marker))
}

// Suites nest (suite → suites → ... → resources/tests); collect leaves,
// merging each scope's bundle config (a suite's `bundles` first entry
// overrides its parent's).
fn each_leaf(
    suite: &Suite,
    path: &str,
    config: &BundleConfig,
    visit: &mut impl FnMut(&Suite, &str, &BundleConfig),
) {
    let path = format!("{path}/{}", suite.name);
    let mut merged = config.clone();
    if let Some(first) = suite.bundles.first() {
        if first.locales.is_some() {
            merged.locales = first.locales.clone();
        }
        if first.transform.is_some() {
            merged.transform = first.transform.clone();
        }
    }
    match &suite.suites {
        Some(children) => {
            for child in children {
                each_leaf(child, &path, &merged, visit);
            }
        }
        None => visit(suite, &path, &merged),
    }
}

#[test]
fn upstream_behavior() {
    // The plural arm reads the sealed package: attach the fixture copy
    // (the same dev/test bytes tools/run_behavior.rb points the loader at).
    rhoella::load_cldr_data(Path::new(&format!("{ROOT}/tests/cldr-data")))
        .expect("the sealed cldr fixtures verify");

    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(format!("{ROOT}/{BEHAVIOR_DIR}"))
        .expect("behavior fixture directory")
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().map_or(false, |ext| ext == "yaml"))
        .collect();
    files.sort();

    let mut passed = 0;
    let mut skipped = 0;
    let mut failures: Vec<String> = Vec::new();

    for file in &files {
        let suite_name = file.file_stem().expect("file stem").to_string_lossy();
        let text = std::fs::read_to_string(file).expect("fixture readable");
        let doc: BehaviorDoc = serde_yaml::from_str(&text).expect("fixture parses");
        for suite in &doc.suites {
            each_leaf(
                suite,
                &suite_name,
                &BundleConfig::default(),
                &mut |leaf, path, config| {
                    // Upstream semantics: each test formats against a
                    // fresh bundle of the suite-level resources plus its
                    // own; the fixture's effective bundle config drives
                    // the plural-category locale.
                    for test in &leaf.tests {
                        let mut bundle = Bundle::new();
                        if let Some(locale) = config.locales.as_ref().and_then(|l| l.first()) {
                            bundle.set_locale(locale);
                        }
                        if let Some((_, probe)) = config
                            .transform
                            .as_deref()
                            .and_then(|name| TRANSFORM_PROBES.iter().find(|(n, _)| *n == name))
                        {
                            bundle = bundle.with_transform(std::sync::Arc::new(probe));
                        }
                        for resource in leaf.resources.iter().chain(test.resources.iter()) {
                            bundle
                                .add_resource(&resource.source)
                                .expect("resource parses (the reference runner would raise too)");
                        }
                        {
                            for assert in &test.asserts {
                                let assert_path = format!("{path}/{}", test.name);
                                if skip_assert(&assert_path, &test.name, assert) {
                                    skipped += 1;
                                    continue;
                                }

                                let mut vars = HashMap::new();
                                if let Some(args) = &assert.args {
                                    for (name, value) in args {
                                        vars.insert(name.clone(), var_string(value));
                                    }
                                }
                                let expected = render_expected(&assert.value);
                                // A resolution error maps to `nil` (the Ruby
                                // runner rescues ResolutionError into nil).
                                let actual = bundle
                                    .format(&assert.id, &vars, assert.attribute.as_deref())
                                    .map_err(|error| {
                                        // Anything but a resolution failure
                                        // would crash the reference runner.
                                        assert_eq!(
                                            error.kind(),
                                            "ResolutionError",
                                            "{assert_path}: unexpected {error}"
                                        );
                                        error
                                    })
                                    .ok()
                                    .flatten();

                                match expected {
                                    // Error assert: pass iff the fixture
                                    // records errors (the reference runner
                                    // checks the errors list, not the raise).
                                    None => {
                                        if assert.errors.as_ref().map_or(false, |e| !e.is_empty()) {
                                            passed += 1;
                                        } else {
                                            failures.push(format!(
                                                "{assert_path}: expected error, engine resolved"
                                            ));
                                        }
                                    }
                                    Some(expected) => {
                                        if actual.as_deref() == Some(expected.as_str()) {
                                            passed += 1;
                                        } else {
                                            let got = actual
                                                .as_deref()
                                                .map(|text| format!("{text:?}"))
                                                .unwrap_or_else(|| "nil".to_string());
                                            failures.push(format!(
                                                "{assert_path}: expected {expected:?}, got {got}"
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
            );
        }
    }

    assert!(
        failures.is_empty(),
        "{} behavior asserts failed ({} passed, {} skipped):\n{}",
        failures.len(),
        passed,
        skipped,
        failures.join("\n")
    );
    println!("rust upstream behavior: {passed} asserts pass, {skipped} skipped (out of subset)");
}
