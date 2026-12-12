use rhoella::Bundle;
use std::collections::HashMap;
use std::path::Path;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"));

// The cldr-* vectors render SPELLOUT/ORDINAL/LIST through the default
// registry: the sealed data package must be attached first (the test
// fixture copy — rhoella-cldr v0.1.0 bytes — until the package is cut).
fn attach_cldr_data() {
    rhoella::load_cldr_data(Path::new(&format!("{ROOT}/tests/cldr-data")))
        .expect("the sealed cldr fixtures verify");
}

// Mirrors tools/gen_vectors.rb: the resource each core vector runs
// against (default: core.ftl).
const CORE_RESOURCES: &[(&str, &str)] = &[
    ("term-param", "testsuite/semantics/resources/features.ftl"),
    ("msg-attr-ref", "testsuite/semantics/resources/features.ftl"),
    (
        "term-attr-ref",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "attr-selector",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "missing-attr-ref",
        "testsuite/semantics/resources/features.ftl",
    ),
    ("func-unknown", "testsuite/semantics/resources/features.ftl"),
    (
        "func-missing-var",
        "testsuite/semantics/resources/features.ftl",
    ),
    ("func-number", "testsuite/semantics/resources/features.ftl"),
    (
        "func-number-fraction",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "func-number-grouping",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "select-plural-one",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "select-plural-other",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "select-plural-decimal",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "select-plural-exact",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "null-value-direct",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "unicode-U-escape",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "unicode-u-escape",
        "testsuite/semantics/resources/features.ftl",
    ),
    ("deep-chain", "testsuite/semantics/resources/depth.ftl"),
    ("term-shadow", "testsuite/semantics/resources/features.ftl"),
    (
        "attr-args-placeable",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "nested-placeable",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "literal-string-selector",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "literal-number-selector",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "null-value-ref",
        "testsuite/semantics/resources/features.ftl",
    ),
    (
        "attr-self-ref",
        "testsuite/semantics/resources/features.ftl",
    ),
    ("cldr-clause", "testsuite/semantics/resources/cldr.ftl"),
    ("cldr-clause-ja", "testsuite/semantics/resources/cldr.ftl"),
    ("cldr-clause-zh", "testsuite/semantics/resources/cldr.ftl"),
    ("cldr-clause-big", "testsuite/semantics/resources/cldr.ftl"),
    (
        "cldr-clause-negative",
        "testsuite/semantics/resources/cldr.ftl",
    ),
    ("cldr-annex", "testsuite/semantics/resources/cldr.ftl"),
    ("cldr-annex-de", "testsuite/semantics/resources/cldr.ftl"),
    ("cldr-annex-ja", "testsuite/semantics/resources/cldr.ftl"),
    (
        "cldr-annex-hundred",
        "testsuite/semantics/resources/cldr.ftl",
    ),
    ("cldr-refs", "testsuite/semantics/resources/cldr.ftl"),
    ("cldr-refs-or", "testsuite/semantics/resources/cldr.ftl"),
    ("cldr-refs-ja", "testsuite/semantics/resources/cldr.ftl"),
    ("cldr-refs-zh", "testsuite/semantics/resources/cldr.ftl"),
    ("cldr-refs-single", "testsuite/semantics/resources/cldr.ftl"),
    (
        "cldr-refs-unknown-locale",
        "testsuite/semantics/resources/cldr.ftl",
    ),
    (
        "cldr-spellout-fallback",
        "testsuite/semantics/resources/cldr.ftl",
    ),
    (
        "cldr-ordinal-fallback",
        "testsuite/semantics/resources/cldr.ftl",
    ),
];

// Mirrors tools/gen_vectors.rb ERROR_CASES.
const ERROR_RESOURCES: &[(&str, &str)] = &[
    ("unknown-message", "testsuite/semantics/resources/core.ftl"),
    ("cycle-a", "testsuite/semantics/resources/cycle.ftl"),
    ("cycle-b", "testsuite/semantics/resources/cycle.ftl"),
    ("self-cycle", "testsuite/semantics/resources/features.ftl"),
    (
        "select-without-default",
        "testsuite/semantics/resources/select-no-default.ftl",
    ),
    (
        "unknown-attribute",
        "testsuite/semantics/resources/core.ftl",
    ),
    (
        "missing-attr-reference",
        "testsuite/semantics/resources/features.ftl",
    ),
    ("budget-bomb", "testsuite/semantics/resources/bomb.ftl"),
];

fn vars_of(value: &serde_json::Value) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(obj) = value.as_object() {
        for (k, v) in obj {
            // A Fluent list variable (an array external argument)
            // renders as its elements joined with ", " (fluent.js
            // semantics) — the join convention the LIST builtin
            // consumes; the crate's external arguments are
            // pre-rendered strings.
            let s = match v {
                serde_json::Value::Array(items) => items
                    .iter()
                    .map(|item| match item {
                        serde_json::Value::String(text) => text.clone(),
                        other => other.to_string(),
                    })
                    .collect::<Vec<String>>()
                    .join(", "),
                serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            map.insert(k.clone(), s);
        }
    }
    map
}

fn run(resource: &str, expected: &serde_json::Value) {
    let text = std::fs::read_to_string(format!("{ROOT}/{resource}")).expect("resource");
    let mut bundle = Bundle::new();
    let vars = vars_of(&expected["vars"]);
    let message = expected["message"].as_str().expect("message id");

    // The optional attribute exercises the reachable ResolutionError;
    // an error records its CLASS and its MESSAGE — the text is contract
    // (the parse-error vectors pinned the wording first).
    let attribute = expected.get("attribute").and_then(|v| v.as_str());
    let mut got = serde_json::Map::new();
    got.insert("message".into(), serde_json::Value::String(message.into()));
    got.insert("vars".into(), expected["vars"].clone());
    if let Some(attribute) = attribute {
        got.insert(
            "attribute".into(),
            serde_json::Value::String(attribute.into()),
        );
    }
    match bundle
        .add_resource(&text)
        .and_then(|b| b.format(message, &vars, attribute))
    {
        Ok(Some(rendered)) => {
            got.insert("expected".into(), serde_json::Value::String(rendered));
        }
        Ok(None) => {
            // The null value ruling: a direct format of a no-value
            // message (the conformed ruling).
            got.insert("expected".into(), serde_json::Value::Null);
        }
        Err(e) => {
            got.insert("error".into(), serde_json::Value::String(e.kind().into()));
            // Display is "Kind: message" — the vectors carry the bare text.
            let rendered = e.to_string();
            let bare = rendered
                .strip_prefix(&format!("{}: ", e.kind()))
                .unwrap_or(&rendered);
            got.insert(
                "error_message".into(),
                serde_json::Value::String(bare.to_string()),
            );
        }
    }
    assert_eq!(serde_json::Value::Object(got), *expected, "{resource}");
}

#[test]
fn parity() {
    attach_cldr_data();
    let mut total = 0;
    let core: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
        &std::fs::read_to_string(format!("{ROOT}/testsuite/semantics/expected/core.json"))
            .expect("vectors"),
    )
    .expect("parse");
    for (case_id, expected) in &core {
        let resource = CORE_RESOURCES
            .iter()
            .find(|(c, _)| c == case_id)
            .map(|(_, r)| *r)
            .unwrap_or("testsuite/semantics/resources/core.ftl");
        run(resource, expected);
        total += 1;
    }
    let errors: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
        &std::fs::read_to_string(format!("{ROOT}/testsuite/semantics/expected/errors.json"))
            .expect("vectors"),
    )
    .expect("parse");
    for (case_id, expected) in &errors {
        let resource = ERROR_RESOURCES
            .iter()
            .find(|(c, _)| c == case_id)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("no resource mapped for error case {case_id}"));
        run(resource, expected);
        total += 1;
    }
    println!("rhoella rust parity: {total} cases green");
}

#[test]
fn upstream_conformance() {
    let manifest: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
        &std::fs::read_to_string(format!("{ROOT}/testsuite/manifest.json")).expect("manifest"),
    )
    .expect("parse");
    for (name, entry) in &manifest {
        let text = std::fs::read_to_string(format!("{ROOT}/testsuite/upstream/fixtures/{name}"))
            .expect("fixture");
        let mut bundle = Bundle::new();
        let ours = match bundle.add_resource(&text) {
            Ok(_) => "accept",
            Err(_) => "reject",
        };
        assert_eq!(
            ours,
            entry["rhoella"].as_str().expect("classification"),
            "{name}: classification drift"
        );
    }
    println!(
        "rhoella rust upstream conformance: {} fixtures match",
        manifest.len()
    );
}

/// The parse-error message vectors (rhoella-testsuite
/// semantics/expected/parse-errors.json): the reference's exact error
/// text — the wording, the inspect form of an expected character, the
/// ten-back/twenty-forward character window — plus the argument-grammar
/// value cases. The class-only error vectors above let this core drift
/// to "near" where the reference says "at" (rhoella-rs#35).
#[test]
fn parse_error_messages() {
    attach_cldr_data();
    let cases: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{ROOT}/testsuite/semantics/expected/parse-errors.json"
        ))
        .expect("vectors"),
    )
    .expect("parse");
    assert!(!cases.is_empty(), "no parse-error vectors found");
    let strings = |key: &str, case: &serde_json::Map<String, serde_json::Value>| {
        case[key]
            .as_object()
            .expect("a string map")
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().expect("a string").to_string()))
            .collect::<HashMap<String, String>>()
    };
    for (case_id, case) in &cases {
        let case = case.as_object().expect("a case");
        let pattern = case["pattern"].as_str().expect("pattern");
        // The vectors carry the ad-hoc catalog as raw pattern strings
        // (the reference's Rhoella.format signature); the core's entry
        // point takes typed messages, so each value parses as a
        // one-message resource.
        let messages: HashMap<String, rhoella::Message> = strings("messages", case)
            .into_iter()
            .map(|(id, value)| {
                let parsed = rhoella::parse(&format!("{id} = {value}"))
                    .expect("the vector's catalog values parse")
                    .into_iter()
                    .next()
                    .expect("one message");
                (id, parsed)
            })
            .collect();
        let got = match rhoella::format_with_options(
            pattern,
            &strings("vars", case),
            &messages,
            "en-US",
            false,
        ) {
            Ok(rendered) => rendered,
            Err(rhoella::FluentError::Parse(message)) => format!("error: {message}"),
            Err(other) => format!("error: {other}"),
        };
        let want = match case.get("error") {
            Some(error) => format!("error: {}", error.as_str().expect("error text")),
            None => case["expected"]
                .as_str()
                .expect("rendered value")
                .to_string(),
        };
        assert_eq!(got, want, "{case_id}");
    }
    println!(
        "rhoella rust parse-error messages: {} cases match the reference",
        cases.len()
    );
}
