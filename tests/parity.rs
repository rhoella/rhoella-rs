use rhoella::Bundle;
use std::collections::HashMap;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"));

// Mirrors tools/gen_vectors.rb: the resource each core vector runs
// against (default: core.ftl).
const CORE_RESOURCES: &[(&str, &str)] = &[
    ("term-param", "testsuite/semantics/resources/features.ftl"),
    ("msg-attr-ref", "testsuite/semantics/resources/features.ftl"),
    ("term-attr-ref", "testsuite/semantics/resources/features.ftl"),
    ("attr-selector", "testsuite/semantics/resources/features.ftl"),
    ("missing-attr-ref", "testsuite/semantics/resources/features.ftl"),
    ("func-unknown", "testsuite/semantics/resources/features.ftl"),
    ("func-missing-var", "testsuite/semantics/resources/features.ftl"),
    ("unicode-U-escape", "testsuite/semantics/resources/features.ftl"),
    ("unicode-u-escape", "testsuite/semantics/resources/features.ftl"),
    ("deep-chain", "testsuite/semantics/resources/depth.ftl"),
    ("term-shadow", "testsuite/semantics/resources/features.ftl"),
    ("attr-args-placeable", "testsuite/semantics/resources/features.ftl"),
    ("nested-placeable", "testsuite/semantics/resources/features.ftl"),
    ("literal-string-selector", "testsuite/semantics/resources/features.ftl"),
    ("literal-number-selector", "testsuite/semantics/resources/features.ftl"),
    ("null-value-ref", "testsuite/semantics/resources/features.ftl"),
    ("attr-self-ref", "testsuite/semantics/resources/features.ftl"),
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
];

fn vars_of(value: &serde_json::Value) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(obj) = value.as_object() {
        for (k, v) in obj {
            let s = v
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| v.to_string());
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

    let mut got = serde_json::Map::new();
    got.insert("message".into(), serde_json::Value::String(message.into()));
    got.insert("vars".into(), expected["vars"].clone());
    match bundle.add_resource(&text).and_then(|b| b.format(message, &vars, None)) {
        Ok(rendered) => {
            got.insert("expected".into(), serde_json::Value::String(rendered));
        }
        Err(e) => {
            got.insert("error".into(), serde_json::Value::String(e.kind().into()));
        }
    }
    assert_eq!(serde_json::Value::Object(got), *expected, "{resource}");
}

#[test]
fn parity() {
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
        let text = std::fs::read_to_string(format!(
            "{ROOT}/testsuite/upstream/fixtures/{name}"
        ))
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
    println!("rhoella rust upstream conformance: {} fixtures match", manifest.len());
}
