//! CLDR unit conversion parity (rhoella/rhoella#445): the Rust core's
//! convert_unit / convert_unit_to_parts / convert_unit_to_preferred /
//! unit_quantity must match the Ruby reference exactly across the
//! unit-conversion oracle — the 600 cases (157 convertUnit factors,
//! curated conversions, temperatures, Beaufort, mixed-unit chains,
//! locale preferences, quantities) and the 11 error cases.

use rhoella::cldr_data;
use serde_json::Value;
use std::path::Path;

/// One stateful sequence (the loader state is process-global, so the
/// absent and present states run in this exact order in a single test).
#[test]
fn unit_conversion_surface() {
    absent_state();
    present_state();
}

fn absent_state() {
    std::env::remove_var("RHOELLA_CLDR_DATA");
    cldr_data::set_data_dir(None);
    let error = rhoella::convert_unit("1", "meter", "foot").unwrap_err();
    assert_eq!(error.kind(), "CldrError");
    let error = rhoella::unit_quantity("meter").unwrap_err();
    assert_eq!(error.kind(), "CldrError");
}

fn parts_call(value: &str, from: &str, to: &Value) -> Result<Value, rhoella::FluentError> {
    match to {
        Value::String(text) => rhoella::convert_unit_to_parts(value, from, &[text.as_str()]),
        Value::Array(items) => {
            let units: Vec<&str> = items.iter().map(|v| v.as_str().expect("unit id")).collect();
            rhoella::convert_unit_to_parts(value, from, &units)
        }
        other => panic!("unexpected `to` shape: {other:?}"),
    }
}

fn present_state() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let oracle: Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cldr-data/unit-conversion-oracle.json").expect("oracle"),
    )
    .expect("oracle parses");
    assert_eq!(oracle["cldr_release"], "49.1.0");

    // ---- the case oracle -----------------------------------------------------
    let cases = oracle["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), 600);
    let mut replayed = 0;
    for c in cases {
        let kind = c["kind"].as_str().expect("kind");
        let want = &c["want"];
        match kind {
            "convert" => {
                let value = c["value"].as_str().expect("value");
                let from = c["from"].as_str().expect("from");
                let to = c["to"].as_str().expect("to");
                let got = rhoella::convert_unit(value, from, to)
                    .unwrap_or_else(|e| panic!("convert {value} {from} -> {to}: {e}"));
                assert_eq!(Value::String(got), *want, "convert {value} {from} -> {to}");
            }
            "parts" => {
                let value = c["value"].as_str().expect("value");
                let from = c["from"].as_str().expect("from");
                let to = &c["to"];
                let got = parts_call(value, from, to)
                    .unwrap_or_else(|e| panic!("parts {value} {from} -> {to}: {e}"));
                assert_eq!(got, *want, "parts {value} {from} -> {to}");
            }
            "preferred" => {
                let value = c["value"].as_str().expect("value");
                let from = c["from"].as_str().expect("from");
                let locale = c["locale"].as_str().expect("locale");
                let usage = c["usage"].as_str().expect("usage");
                let got = rhoella::convert_unit_to_preferred(value, from, locale, Some(usage))
                    .unwrap_or_else(|e| panic!("preferred {value} {from} {locale}/{usage}: {e}"));
                assert_eq!(got, *want, "preferred {value} {from} {locale}/{usage}");
            }
            "quantity" => {
                let unit = c["unit"].as_str().expect("unit");
                let got =
                    rhoella::unit_quantity(unit).unwrap_or_else(|e| panic!("quantity {unit}: {e}"));
                assert_eq!(
                    serde_json::to_value(&got).expect("quantity json"),
                    *want,
                    "quantity {unit}"
                );
            }
            other => panic!("unknown oracle kind {other:?}"),
        }
        replayed += 1;
    }
    assert_eq!(replayed, 600);

    // ---- the error cases -----------------------------------------------------
    let errors = oracle["errors"].as_array().expect("errors");
    assert_eq!(errors.len(), 11);
    for e in errors {
        let call = e["call"].as_str().expect("call");
        let args = e["args"].as_array().expect("args");
        let want = e["error"].as_str().expect("error");
        // The reference's plain UnitConversion::Error maps to the
        // crate's UnitConversion variant; every other name is the
        // reference class name itself.
        let expected_kind = if want == "Error" {
            "UnitConversionError"
        } else {
            want
        };
        let error = match call {
            "convert" => {
                let from = args[1].as_str().expect("from");
                let to = args[2].as_str().expect("to");
                let value = args[0].as_str().expect("value");
                // The two Beaufort error cases exercise a negative
                // force/speed: the oracle records the magnitude in
                // `args` but the Ruby generator called convert_unit(-10, …).
                let beaufort_negative = want == "Error" && (from == "beaufort" || to == "beaufort");
                let value = if beaufort_negative { "-10" } else { value };
                rhoella::convert_unit(value, from, to).expect_err("convert error")
            }
            "parts" => {
                let value = args[0].as_str().expect("value");
                let from = args[1].as_str().expect("from");
                parts_call(value, from, &args[2]).expect_err("parts error")
            }
            "preferred" => {
                let value = args[0].as_str().expect("value");
                let from = args[1].as_str().expect("from");
                let locale = args[2].as_str().expect("locale");
                rhoella::convert_unit_to_preferred(value, from, locale, None)
                    .expect_err("preferred error")
            }
            other => panic!("unknown call {other:?}"),
        };
        assert_eq!(error.kind(), expected_kind, "{call} {args:?}");
    }

    // ---- contract laws -------------------------------------------------------
    assert_eq!(
        rhoella::convert_unit("1", "meter", "centimeter").unwrap(),
        "100"
    );
    assert_eq!(
        rhoella::convert_unit("100", "celsius", "fahrenheit").unwrap(),
        "212"
    );
    assert_eq!(
        rhoella::convert_unit("1", "mile", "kilometer").unwrap(),
        "1.609344"
    );
    assert_eq!(
        rhoella::unit_quantity("kilometer").unwrap().as_deref(),
        Some("length")
    );
    assert_eq!(
        rhoella::unit_quantity("mile-per-hour").unwrap().as_deref(),
        Some("speed")
    );
    assert_eq!(rhoella::unit_quantity("nope").unwrap(), None);
    let parts = rhoella::convert_unit_to_parts("1.88", "meter", &["foot-and-inch"]).unwrap();
    assert_eq!(
        parts,
        serde_json::json!([
            { "unit": "foot", "value": "6" },
            { "unit": "inch", "value": "2.01574803149606" },
        ])
    );
    let preferred = rhoella::convert_unit_to_preferred("5", "kilometer", "en-US", None).unwrap();
    assert_eq!(preferred["unit"], "mile");
    assert_eq!(preferred["parts"][0]["unit"], "mile");
    assert_eq!(preferred["parts"][0]["value"], "3.10685596118667");
    // The usage alias (music-track → media) resolves through the table.
    let preferred =
        rhoella::convert_unit_to_preferred("50", "second", "en-US", Some("music-track")).unwrap();
    assert_eq!(preferred["unit"], "second");
    let error = rhoella::convert_unit("1", "meter", "second").unwrap_err();
    assert_eq!(error.kind(), "IncompatibleUnitsError");
    let error = rhoella::convert_unit("abc", "meter", "foot").unwrap_err();
    assert_eq!(error.kind(), "ArgumentError");
    let error = rhoella::convert_unit("1", "foot-and-inch", "meter").unwrap_err();
    assert_eq!(error.kind(), "ArgumentError");
    let error = rhoella::convert_unit("1", "nope", "meter").unwrap_err();
    assert_eq!(error.kind(), "UnknownUnitError");
}
