//! The CLDR all-locales sweep (rhoella/rhoella#264): every locale
//! surface that takes a locale, over every one of the 96 baked locales
//! — the full record the Ruby reference returns must be reproduced
//! exactly (deep JSON equality). 2,976 cases (31 surfaces x 96 locales).

use rhoella::cldr_data;
use serde_json::Value;
use std::path::Path;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"));

fn opt(result: Result<Option<Value>, rhoella::FluentError>, surface: &str) -> Value {
    result
        .unwrap_or_else(|e| panic!("{surface}: {e}"))
        .unwrap_or(Value::Null)
}

fn opt_str(result: Result<Option<String>, rhoella::FluentError>, surface: &str) -> Value {
    result
        .unwrap_or_else(|e| panic!("{surface}: {e}"))
        .map(Value::String)
        .unwrap_or(Value::Null)
}

#[test]
fn cldr_sweep_matches_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new(&format!("{ROOT}/tests/cldr-data")))
        .expect("the sealed cldr fixtures verify");
    let sweep: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{ROOT}/tests/cldr-data/cldr-sweep.json"))
            .expect("sweep fixture"),
    )
    .expect("sweep parses");

    let mut checked = 0;
    for case in sweep["cases"].as_array().expect("cases") {
        let surface = case["surface"].as_str().expect("surface");
        let locale = case["locale"].as_str().expect("locale");
        let want = &case["want"];
        let got: Value = match surface {
            "week_data" => opt(cldr_data::week_data(locale), surface),
            "measurement_data" => opt(cldr_data::measurement_data(locale), surface),
            "locale_layout" => opt(cldr_data::locale_layout(locale), surface),
            "context_transforms" => opt(cldr_data::context_transforms(locale), surface),
            "character_labels" => opt(cldr_data::character_labels(locale), surface),
            "typographic_names" => opt(cldr_data::typographic_names(locale), surface),
            "exemplar_characters" => opt(cldr_data::exemplar_characters(locale), surface),
            "compact_decimal_formats" => opt(cldr_data::compact_decimal_formats(locale), surface),
            "currency_spacing" => opt(cldr_data::currency_spacing(locale), surface),
            "number_symbols" => opt(cldr_data::number_symbols(locale), surface),
            "number_format" => opt(cldr_data::number_format(locale), surface),
            "day_period_rules" => opt(cldr_data::day_period_rules(locale), surface),
            "time_data" => opt(cldr_data::time_data(locale), surface),
            "calendar_preference" => opt(cldr_data::calendar_preference(locale), surface),
            "unit_preferences" => opt(cldr_data::unit_preferences(locale), surface),
            "parent_locale" => Value::String(
                cldr_data::parent_locale(locale).unwrap_or_else(|e| panic!("{surface}: {e}")),
            ),
            "maximize_locale" => opt_str(cldr_data::maximize_locale(locale), surface),
            "minimize_locale" => {
                opt_str(cldr_data::minimize_locale(locale, "region"), surface)
            }
            "canonical_locale" => Value::String(
                cldr_data::canonical_locale(locale).unwrap_or_else(|e| panic!("{surface}: {e}")),
            ),
            "default_numbering_system" => {
                opt_str(cldr_data::default_numbering_system(locale), surface)
            }
            "other_numbering_systems" => {
                opt(cldr_data::other_numbering_systems(locale), surface)
            }
            "grammatical_features" => opt(cldr_data::grammatical_features(locale), surface),
            "person_names" => opt(cldr_data::person_names(locale), surface),
            "person_name_order" => opt_str(cldr_data::person_name_order(locale), surface),
            "segmentations" => opt(cldr_data::segmentations(locale), surface),
            "sentence_suppressions" => opt(cldr_data::sentence_suppressions(locale), surface),
            "calendar_symbols" => opt(cldr_data::calendar_symbols(locale), surface),
            "time_zone_formats" => opt(cldr_data::time_zone_formats(locale), surface),
            "collation_parent" => opt_str(cldr_data::collation_parent(locale), surface),
            "person_list_gender" => opt_str(cldr_data::person_list_gender(locale), surface),
            "grammatical_derivations" => cldr_data::grammatical_derivations(locale)
                .unwrap_or_else(|e| panic!("{surface} {locale}: {e}")),
            "number_patterns" => opt(cldr_data::number_patterns(locale), surface),
            "subdivision_names" => opt(cldr_data::subdivision_names(locale), surface),
            "locale_display_pattern" => opt(cldr_data::locale_display_pattern(locale), surface),
            other => panic!("unknown sweep surface {other}"),
        };
        assert_eq!(&got, want, "{surface}({locale})");
        checked += 1;
    }

    assert_eq!(checked, sweep["cases"].as_array().expect("cases").len());
    println!("rust cldr sweep: {checked} cases match the ruby reference");
}
