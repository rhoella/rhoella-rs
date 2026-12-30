//! Layer-2 conformance: the fluent-rs behavior fixtures
//! (testsuite/upstream/behavior/*.yaml, imported verbatim from
//! projectfluent/fluent-rs @ 0f87afb) executed against this crate's
//! engine. Port of the Ruby reference runner
//! rhoella/tools/run_behavior.rb — the same fixtures, the same skip
//! semantics (the ruled `bomb` divergence plus the upstream fixture
//! skip flags), the same harness function registry and the same
//! construction-error check, so the pass/skip counts track the
//! reference exactly (175 pass, 4 skipped at the v0.1.19 snapshot: the
//! ruled `bomb` divergence plus three documented upstream skips —
//! RUNTIME-CONTRACT.md, "Behavior-suite skips").

use rhoella::{Bundle, FluentError};
use serde::Deserialize;
use serde_yaml::Value;
use std::collections::HashMap;
use std::path::Path;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"));
const BEHAVIOR_DIR: &str = "testsuite/upstream/behavior";

// The one suite deliberately outside the subset: bomb — partial
// render + TooManyPlaceables error shape (rhoella bounds placeables
// by raising; the ruling is recorded in RUNTIME-CONTRACT.md).
const SKIPPED_SUITES: &[&str] = &["bomb"];

// Upstream `skip: true` flags rhoella overrides (rhoella/rhoella#444):
// the fixture marks a case where fluent-rs diverges from the canonical
// expectation; the rhoella engine implements the canonical expectation,
// so the case runs and must pass. The two suite-level skip flags in
// patterns.yaml are overridden the same way — the walker reads tests.
const SKIP_OVERRIDES: &[&str] = &[
    "isolating/Isolating interpolations/isolates interpolated message references",
    "isolating/Isolating interpolations/isolates interpolated date-typed variables",
    "isolating/Isolating interpolations/isolates complex interpolations",
];

// The skip gate (rhoella/rhoella#444): the pinned counts from
// testsuite/upstream/behavior/manifest.json.
const EXPECTED_SKIPPED: usize = 4;
const EXPECTED_PASSED: usize = 175;

// fluent-rs's test harness maps a bundle config's named transform to a
// probe: the suite's "example" transform replaces every lowercase 'a'
// with 'A'. The transform applies to text elements only — never to
// string literals, number literals, variables, function results or
// variant keys (the tagged runs' literal spans gate it).
const TRANSFORM_PROBES: &[(&str, fn(&str) -> String)] =
    &[("example", |text: &str| text.replace('a', "A"))];

// The runtime-specific functions the fixtures declare in their bundle
// config (`bundles: [functions: [...]]`), mirroring the Ruby runner's
// HARNESS_FUNCTIONS and fluent-rs's test harness. NUMBER ships in the
// engine's default registry, so a fixture declaring it needs no
// harness entry (and re-registering would record an Overriding error
// the fixture does not expect).
fn harness_function(name: &str) -> Option<std::sync::Arc<rhoella::RhoellaFunction>> {
    match name {
        "CONCAT" => Some(std::sync::Arc::new(
            |args: &[String], _: &HashMap<String, String>| Ok(args.concat()),
        )),
        "SUM" => Some(std::sync::Arc::new(
            |args: &[String], _: &HashMap<String, String>| {
                let mut total = 0.0f64;
                for arg in args {
                    match arg.trim().parse::<f64>() {
                        Ok(number) => total += number,
                        Err(_) => {
                            return Err(FluentError::Function("SUM expects numbers".to_string()))
                        }
                    }
                }
                Ok(if total.fract() == 0.0 {
                    format!("{}", total as i64)
                } else {
                    format!("{total}")
                })
            },
        )),
        "IDENTITY" => Some(std::sync::Arc::new(
            |args: &[String], _: &HashMap<String, String>| {
                if args.len() != 1 {
                    return Err(FluentError::Function(
                        "IDENTITY takes exactly one argument".to_string(),
                    ));
                }
                Ok(args[0].clone())
            },
        )),
        _ => None,
    }
}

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
    #[serde(default, rename = "useIsolating")]
    use_isolating: Option<bool>,
    #[serde(default)]
    functions: Vec<String>,
    // The construction errors the fixture expects (compared as a
    // multiset of types against `Bundle::errors`).
    #[serde(default)]
    errors: Vec<ErrorExpect>,
}

#[derive(Deserialize, Default, Clone)]
struct ErrorExpect {
    #[serde(default, rename = "type")]
    error_type: Option<String>,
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
    #[serde(default)]
    errors: Vec<ErrorExpect>,
}

#[derive(Deserialize)]
struct Test {
    name: String,
    // Some fixtures (literals, select_expression) carry resources per
    // test and none at the suite level; a test may also carry its own
    // bundle config (functions, expected construction errors).
    #[serde(default)]
    resources: Vec<Resource>,
    #[serde(default)]
    bundles: Vec<BundleConfig>,
    #[serde(default)]
    asserts: Vec<Assert>,
    // A test-level `skip:` is honored, exactly like the Ruby runner
    // (the whole test — its construction check included — is skipped).
    #[serde(default)]
    skip: Option<Value>,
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
    // A `missing:` assert checks message presence through
    // `has_message` (terms and junk are never present).
    #[serde(default)]
    missing: Option<bool>,
    // The assert-level skip flag (upstream authoring).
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

fn skip_assert(path: &str, test_skip: &Option<Value>, assert: &Assert) -> bool {
    if SKIPPED_SUITES.iter().any(|suite| path.contains(suite)) {
        return true;
    }
    if SKIP_OVERRIDES.contains(&path) {
        return false;
    }
    is_truthy(test_skip) || is_truthy(&assert.skip)
}

// Suites nest (suite → suites → ... → resources/tests); collect leaves,
// merging each scope's bundle config (a suite's `bundles` first entry
// overrides its parent's present fields).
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
        if first.use_isolating.is_some() {
            merged.use_isolating = first.use_isolating;
        }
        if !first.functions.is_empty() {
            merged.functions = first.functions.clone();
        }
        if !first.errors.is_empty() {
            merged.errors = first.errors.clone();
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
                    // the plural-category locale, the isolation marks,
                    // the harness functions and the expected
                    // construction errors. A test-level skip skips the
                    // whole test (the Ruby runner's upstream class).
                    for test in &leaf.tests {
                        let test_path = format!("{path}/{}", test.name);
                        if is_truthy(&test.skip) && !SKIP_OVERRIDES.contains(&test_path.as_str()) {
                            skipped += test.asserts.len();
                            continue;
                        }
                        let mut test_config = config.clone();
                        if let Some(first) = test.bundles.first() {
                            if first.locales.is_some() {
                                test_config.locales = first.locales.clone();
                            }
                            if first.transform.is_some() {
                                test_config.transform = first.transform.clone();
                            }
                            if first.use_isolating.is_some() {
                                test_config.use_isolating = first.use_isolating;
                            }
                            if !first.functions.is_empty() {
                                test_config.functions = first.functions.clone();
                            }
                            if !first.errors.is_empty() {
                                test_config.errors = first.errors.clone();
                            }
                        }

                        let mut bundle = Bundle::new();
                        if let Some(locale) = test_config.locales.as_ref().and_then(|l| l.first()) {
                            bundle.set_locale(locale);
                        }
                        if let Some(flag) = test_config.use_isolating {
                            bundle.set_isolating(flag);
                        }
                        for name in &test_config.functions {
                            // A function the engine already carries is
                            // declared, not registered — re-registering
                            // would record an Overriding error.
                            if bundle.functions().contains_key(name) {
                                continue;
                            }
                            let implementation = harness_function(name).unwrap_or_else(|| {
                                panic!("no implementation for fixture function {name}")
                            });
                            bundle.register(name.clone(), implementation);
                        }
                        if let Some((_, probe)) = test_config
                            .transform
                            .as_deref()
                            .and_then(|name| TRANSFORM_PROBES.iter().find(|(n, _)| *n == name))
                        {
                            bundle = bundle.with_transform(std::sync::Arc::new(probe));
                        }
                        let resources: Vec<&Resource> =
                            leaf.resources.iter().chain(test.resources.iter()).collect();
                        for resource in &resources {
                            bundle
                                .add_resource(&resource.source)
                                .expect("resource parses (the reference runner would raise too)");
                        }

                        // The construction-error list (fluent-rs's bundle
                        // errors): the resource- and bundle-level
                        // expectations, compared as a multiset of types.
                        // A checked construction is not an assert.
                        let mut expected_errors: Vec<String> = resources
                            .iter()
                            .flat_map(|r| {
                                r.errors
                                    .iter()
                                    .map(|e| e.error_type.clone().unwrap_or_default())
                            })
                            .chain(
                                test_config
                                    .errors
                                    .iter()
                                    .map(|e| e.error_type.clone().unwrap_or_default()),
                            )
                            .collect();
                        expected_errors.sort();
                        let mut actual_errors: Vec<String> = bundle
                            .errors()
                            .iter()
                            .map(|e| e.error_type.clone())
                            .collect();
                        actual_errors.sort();
                        if actual_errors != expected_errors {
                            failures.push(format!(
                                "{test_path}: expected construction errors {expected_errors:?}, got {actual_errors:?}"
                            ));
                        }

                        for assert in &test.asserts {
                            let assert_path = test_path.clone();
                            if skip_assert(&assert_path, &test.skip, assert) {
                                skipped += 1;
                                continue;
                            }

                            // A `missing:` assert checks message presence
                            // through `has_message`.
                            if let Some(missing) = assert.missing {
                                let actual_missing = !bundle.has_message(&assert.id);
                                if actual_missing == missing {
                                    passed += 1;
                                } else {
                                    failures.push(format!(
                                        "{assert_path}: expected missing={missing}, got {actual_missing}"
                                    ));
                                }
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
    assert_eq!(
        skipped, EXPECTED_SKIPPED,
        "behavior skip gate: {skipped} skipped, expected {EXPECTED_SKIPPED} — a new skip \
         needs a ruling in RUNTIME-CONTRACT.md (pin in testsuite/upstream/behavior/manifest.json)"
    );
    assert_eq!(
        passed, EXPECTED_PASSED,
        "behavior gate: {passed} asserts pass, expected {EXPECTED_PASSED} (update the pin \
         with the testsuite manifest when the fixtures change)"
    );
    println!("rust upstream behavior: {passed} asserts pass, {skipped} skipped (out of subset)");
}
