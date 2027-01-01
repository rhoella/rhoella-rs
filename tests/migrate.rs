//! The ICU MessageFormat 1 → MessageFormat 2 / Fluent migration
//! (rhoella/rhoella#465) in the Rust core: the `rhoella::migrate`
//! converter, the committed 59-case corpus replayed byte-for-byte
//! against the Ruby reference outputs (`tests/icu-mf1-golden.json`), the
//! corpus expectations (the converted messages format to the ICU
//! outputs), and the CLI `rhoella migrate icu-mf1` contract (the gem
//! CLI's lines and exit codes).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use rhoella::cldr_data;
use rhoella::migrate::{self, MigrateError};
use rhoella::Mf2BidiIsolation;
use serde_json::Value as Json;

const CORPUS: &str = "icu-mf1-corpus.json";
const GOLDEN: &str = "icu-mf1-golden.json";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join(name),
    )
    .unwrap_or_else(|e| panic!("read fixture {name}: {e}"))
}

fn golden_losses(value: &Json) -> Vec<(String, String, String)> {
    value
        .as_array()
        .expect("losses array")
        .iter()
        .map(|l| {
            (
                l["severity"].as_str().unwrap_or("").to_string(),
                l["category"].as_str().unwrap_or("").to_string(),
                l["message"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn got_losses(result: &migrate::MigrateResult) -> Vec<(String, String, String)> {
    result
        .losses
        .iter()
        .map(|l| {
            (
                l.severity.as_str().to_string(),
                l.category.clone(),
                l.message.clone(),
            )
        })
        .collect()
}

fn golden_arguments(value: &Json) -> Vec<(String, String)> {
    value
        .as_object()
        .expect("arguments object")
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().expect("variable").to_string()))
        .collect()
}

fn ftl_param(value: &Json) -> String {
    match value {
        Json::String(s) => s.clone(),
        Json::Number(n) => match n.as_i64() {
            Some(i) => i.to_string(),
            None => n.as_f64().expect("number").to_string(),
        },
        other => other.to_string(),
    }
}

fn format_mf2(
    source: &str,
    result: &migrate::MigrateResult,
    params: &Json,
    locale: &str,
) -> String {
    let mapping: HashMap<&str, &str> = result
        .arguments
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let mut args: HashMap<String, rhoella::Mf2Value> = HashMap::new();
    for (k, v) in params.as_object().expect("params object") {
        let mapped = mapping.get(k.as_str()).copied().unwrap_or(k.as_str());
        let value = match v {
            Json::String(s) => rhoella::Mf2Value::Text(s.clone()),
            Json::Number(n) => rhoella::Mf2Value::Number(n.as_f64().expect("number")),
            Json::Bool(b) => rhoella::Mf2Value::Bool(*b),
            other => panic!("unexpected param {other:?}"),
        };
        args.insert(mapped.to_string(), value);
    }
    let formatted = rhoella::mf2_format_with(source, &args, locale, Mf2BidiIsolation::None)
        .expect("mf2 formats");
    assert!(
        formatted.errors.is_empty(),
        "mf2 errors: {:?}",
        formatted.errors
    );
    formatted.text
}

fn format_ftl(
    source: &str,
    result: &migrate::MigrateResult,
    params: &Json,
    locale: &str,
) -> String {
    let mapping: HashMap<&str, &str> = result
        .arguments
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let mut args: Vec<(String, String)> = Vec::new();
    for (k, v) in params.as_object().expect("params object") {
        let mapped = mapping.get(k.as_str()).copied().unwrap_or(k.as_str());
        args.push((mapped.to_string(), ftl_param(v)));
    }
    let refs: Vec<(&str, &str)> = args.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut bundle = rhoella::Bundle::new();
    bundle.set_locale(locale);
    bundle.add_resource(source).expect("resource adds");
    bundle
        .format_with_args("m", &refs, None)
        .expect("formats")
        .expect("a value")
}

// ---------------------------------------------------------------------------
// The committed corpus: byte-for-byte against the Ruby reference, and the
// converted messages format to the corpus expectations.
// ---------------------------------------------------------------------------

#[test]
fn the_committed_corpus_converts_and_formats_like_the_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let corpus: Json = serde_json::from_str(&fixture(CORPUS)).expect("corpus JSON");
    let golden: Json = serde_json::from_str(&fixture(GOLDEN)).expect("golden JSON");
    let cases = corpus["cases"].as_array().expect("cases");
    let goldens = golden["cases"].as_array().expect("golden cases");
    assert_eq!(cases.len(), 59);
    assert_eq!(goldens.len(), cases.len());

    for (case, gold) in cases.iter().zip(goldens) {
        let name = case["name"].as_str().expect("name");
        assert_eq!(gold["name"].as_str().expect("golden name"), name);
        let icu = case["icu"].as_str().expect("icu");
        let locale = case["locale"].as_str().unwrap_or("en-US");
        let params = &case["params"];

        // --- MF2: byte-for-byte against the Ruby golden ---
        let mf2 = migrate::icu_mf1(icu, "mf2")
            .unwrap_or_else(|e| panic!("{name}: mf2 conversion failed: {}", e.message()));
        assert_eq!(mf2.format, "mf2", "{name}");
        assert_eq!(mf2.id, None, "{name}: mf2 id");
        assert_eq!(
            mf2.text,
            gold["mf2"]["text"].as_str().expect("golden mf2 text"),
            "{name}: converted MF2 differs from the Ruby reference"
        );
        assert_eq!(
            mf2.arguments,
            golden_arguments(&gold["mf2"]["arguments"]),
            "{name}: mf2 arguments"
        );
        assert_eq!(
            got_losses(&mf2),
            golden_losses(&gold["mf2"]["losses"]),
            "{name}: mf2 losses"
        );
        let expect_mf2_losses: Vec<String> = case["losses"]["mf2"]
            .as_array()
            .expect("corpus mf2 losses")
            .iter()
            .map(|v| v.as_str().expect("category").to_string())
            .collect();
        let got_mf2_cats: Vec<String> = mf2.losses.iter().map(|l| l.category.clone()).collect();
        assert_eq!(
            got_mf2_cats, expect_mf2_losses,
            "{name}: corpus mf2 loss categories"
        );
        let out_mf2 = format_mf2(&mf2.text, &mf2, params, locale);
        assert_eq!(
            out_mf2,
            case["expect"]["mf2"].as_str().expect("expect mf2"),
            "{name}: MF2 formatted output"
        );

        // --- FTL: byte-for-byte against the Ruby golden ---
        let ftl_locale = if locale == "en-US" {
            None
        } else {
            Some(locale)
        };
        let ftl = migrate::icu_mf1_with(icu, "ftl", "m", ftl_locale)
            .unwrap_or_else(|e| panic!("{name}: ftl conversion failed: {}", e.message()));
        assert_eq!(ftl.format, "ftl", "{name}");
        assert_eq!(ftl.id.as_deref(), Some("m"), "{name}: ftl id");
        assert_eq!(
            ftl.text,
            gold["ftl"]["text"].as_str().expect("golden ftl text"),
            "{name}: converted FTL differs from the Ruby reference"
        );
        assert_eq!(
            ftl.arguments,
            golden_arguments(&gold["ftl"]["arguments"]),
            "{name}: ftl arguments"
        );
        assert_eq!(
            got_losses(&ftl),
            golden_losses(&gold["ftl"]["losses"]),
            "{name}: ftl losses"
        );
        let expect_ftl_losses: Vec<String> = case["losses"]["ftl"]
            .as_array()
            .expect("corpus ftl losses")
            .iter()
            .map(|v| v.as_str().expect("category").to_string())
            .collect();
        let got_ftl_cats: Vec<String> = ftl.losses.iter().map(|l| l.category.clone()).collect();
        assert_eq!(
            got_ftl_cats, expect_ftl_losses,
            "{name}: corpus ftl loss categories"
        );
        let out_ftl = format_ftl(&ftl.text, &ftl, params, locale);
        assert_eq!(
            out_ftl,
            case["expect"]["ftl"].as_str().expect("expect ftl"),
            "{name}: FTL formatted output"
        );
    }
}

// ---------------------------------------------------------------------------
// The API surface and the conversion contract.
// ---------------------------------------------------------------------------

fn mf2(source: &str) -> migrate::MigrateResult {
    migrate::icu_mf1(source, "mf2").expect("mf2 conversion")
}

fn ftl(source: &str) -> migrate::MigrateResult {
    migrate::icu_mf1(source, "ftl").expect("ftl conversion")
}

fn categories(result: &migrate::MigrateResult) -> Vec<String> {
    result.losses.iter().map(|l| l.category.clone()).collect()
}

#[test]
fn the_api_validates_the_format_and_the_ftl_id() {
    let error = migrate::icu_mf1("x", "xml").expect_err("bad format");
    assert!(matches!(error, MigrateError::Argument(_)));
    assert!(error.message().contains("format"), "{}", error.message());

    let error = migrate::icu_mf1_with("x", "ftl", "bad id", None).expect_err("bad id");
    assert!(matches!(error, MigrateError::Argument(_)));
    assert!(
        error.message().contains("FTL message id"),
        "{}",
        error.message()
    );

    let error = migrate::icu_mf1_with("x", "ftl", "-term", None).expect_err("bad id");
    assert!(error.message().contains("FTL message id"));
    let error = migrate::icu_mf1_with("Hello", "ftl", "", None).expect_err("empty id");
    assert!(error.message().contains("FTL message id"));

    // The format is case-insensitive (the reference downcases it).
    let upper = migrate::icu_mf1("Hello", "MF2").expect("MF2 accepted");
    assert_eq!(upper.text, "Hello");
    let greeting = migrate::icu_mf1_with("Hello", "ftl", "greeting", None).expect("ftl");
    assert_eq!(greeting.text, "greeting = Hello\n");
    assert_eq!(greeting.id.as_deref(), Some("greeting"));
}

#[test]
fn returns_a_result_with_text_format_arguments_and_losses() {
    let result = mf2("Hello, {name}! You have {count, plural, one {# item} other {# items}}.");
    assert_eq!(result.format, "mf2");
    assert_eq!(result.id, None);
    assert_eq!(
        result.arguments,
        vec![
            ("name".to_string(), "name".to_string()),
            ("count".to_string(), "count".to_string())
        ]
    );
    assert!(result.losses.is_empty());
}

#[test]
fn maps_numeric_and_non_identifier_argument_names_to_valid_variables() {
    let result = mf2("{0} {1} {first.name} {arg0}");
    assert_eq!(
        result.arguments,
        vec![
            ("0".to_string(), "arg0".to_string()),
            ("1".to_string(), "arg1".to_string()),
            ("first.name".to_string(), "first_name".to_string()),
            ("arg0".to_string(), "arg0_2".to_string()),
        ]
    );
    assert_eq!(result.text, "{$arg0} {$arg1} {$first_name} {$arg0_2}");
}

#[test]
fn applies_the_icu_apostrophe_rules() {
    assert_eq!(mf2("It''s {x}").text, "It's {$x}");
    assert_eq!(mf2("'{x}' {x}").text, "\\{x\\} {$x}");
    assert_eq!(mf2("don't {x}").text, "don't {$x}");
    assert_eq!(mf2("a '{' b").text, "a \\{ b");
    let result = mf2("unterminated '{ {x}");
    assert_eq!(result.text, "unterminated \\{ \\{x\\}");
    assert_eq!(categories(&result), vec!["unterminated-quote"]);
}

#[test]
fn keeps_a_stray_brace_as_literal_text_with_a_note() {
    let result = mf2("a } b");
    assert_eq!(result.text, "a \\} b");
    assert_eq!(categories(&result), vec!["stray-brace"]);
    let trailing = mf2("a }x");
    assert_eq!(trailing.text, "a \\}x");
    assert_eq!(categories(&trailing), vec!["stray-brace"]);
}

#[test]
fn reports_malformed_messages_as_syntax_errors() {
    let cases: &[(&str, &str)] = &[
        ("hello {name", "unterminated argument"),
        ("hello {}", "empty argument name"),
        ("{n, }", "empty argument type"),
        ("{n, plural, one {x}", "unterminated plural"),
        ("{n, plural, one x}", "expected '{' after the selector"),
        ("{n, plural, }", "has no arms"),
        ("{n, plural, one {x", "unterminated message arm"),
        ("{n, number, {x}}", "unexpected '{' in the style"),
        ("{n, number", "unterminated argument"),
        (
            "{n, select, a b {spaced} other {o}}",
            "expected '{' after the selector",
        ),
        ("{n{x}", "expected ',' or '}' after {n"),
        ("{n, {x}", "empty argument type in {n}"),
        ("{n, plural, offset:1}", "has no arms"),
        ("{n, plural, ", "unterminated plural"),
        ("{n, number, decimal", "unterminated argument"),
    ];
    for (source, needle) in cases {
        let error = migrate::icu_mf1(source, "mf2")
            .err()
            .unwrap_or_else(|| panic!("{source:?}: expected a syntax error"));
        assert!(
            matches!(error, MigrateError::Syntax(_)),
            "{source:?}: not a Syntax error: {error:?}"
        );
        assert!(
            error.message().contains(needle),
            "{source:?}: {:?} lacks {needle:?}",
            error.message()
        );
    }
}

#[test]
fn converts_plain_messages_and_escapes_mf2_pattern_syntax() {
    assert_eq!(mf2("Hello, {name}!").text, "Hello, {$name}!");
    assert_eq!(mf2("a '{' b '}' c").text, "a \\{ b \\} c");
    assert_eq!(mf2("back\\slash").text, "back\\\\slash");
    assert_eq!(mf2(".input {x}").text, "{{.input {$x}}}");
    assert_eq!(mf2("ok .input").text, "ok .input");
    assert_eq!(mf2(".local {x}").text, "{{.local {$x}}}");
    assert_eq!(mf2(".match {x}").text, "{{.match {$x}}}");
}

#[test]
fn converts_number_styles_and_skeletons() {
    assert_eq!(mf2("{n, number}").text, "{$n :number}");
    assert_eq!(mf2("{n, number, decimal}").text, "{$n :number}");
    assert_eq!(mf2("{n, number, integer}").text, "{$n :integer}");
    assert_eq!(mf2("{n, number, percent}").text, "{$n :percent}");
    assert_eq!(
        mf2("{n, number, ::currency/USD}").text,
        "{$n :currency currency=USD}"
    );
    assert_eq!(
        mf2("{n, number, ::.00}").text,
        "{$n :number minimumFractionDigits=2 maximumFractionDigits=2}"
    );
    assert_eq!(
        mf2("{n, number, ::.## sign-always group-off}").text,
        "{$n :number maximumFractionDigits=2 signDisplay=always useGrouping=false}"
    );
    assert_eq!(
        mf2("{n, number, ::0000}").text,
        "{$n :number minimumIntegerDigits=4}"
    );
    assert_eq!(
        mf2("{n, number, ::sign-never}").text,
        "{$n :number signDisplay=never}"
    );
    assert_eq!(
        mf2("{n, number, ::sign-except-zero}").text,
        "{$n :number signDisplay=exceptZero}"
    );
    let compact = mf2("{n, number, ::compact-short}");
    assert_eq!(compact.text, "{$n :number}");
    assert_eq!(categories(&compact), vec!["notation-unsupported"]);
    let sci = mf2("{n, number, ::scientific}");
    assert_eq!(sci.text, "{$n :number}");
    assert_eq!(categories(&sci), vec!["notation-unsupported"]);
    let unknown = mf2("{n, number, ::percent foo}");
    assert_eq!(unknown.text, "{$n :percent}");
    assert_eq!(categories(&unknown), vec!["skeleton-token-unsupported"]);
    assert_eq!(unknown.losses[0].severity.as_str(), "fuzzy");
}

#[test]
fn converts_date_and_time_styles_with_the_documented_limits() {
    assert_eq!(mf2("{d, date, medium}").text, "{$d :date length=medium}");
    assert_eq!(mf2("{d, date, long}").text, "{$d :date length=long}");
    assert_eq!(
        mf2("{d, date, full}").text,
        "{$d :date fields=year-month-day-weekday length=long}"
    );
    assert_eq!(
        categories(&mf2("{d, date, full}")),
        vec!["date-full-weekday"]
    );
    assert_eq!(
        categories(&mf2("{d, date, short}")),
        vec!["date-short-year"]
    );
    let default = mf2("{d, date}");
    assert_eq!(default.text, "{$d :date length=short}");
    assert_eq!(categories(&default), vec!["date-default"]);
    assert_eq!(default.losses[0].severity.as_str(), "note");
    assert_eq!(mf2("{t, time, short}").text, "{$t :time precision=minute}");
    assert_eq!(mf2("{t, time, medium}").text, "{$t :time precision=second}");
    assert_eq!(mf2("{t, time}").text, "{$t :time precision=second}");
    assert_eq!(categories(&mf2("{t, time, long}")), vec!["time-zone-name"]);
    assert_eq!(categories(&mf2("{t, time, full}")), vec!["time-zone-name"]);
    assert_eq!(
        mf2("{d, date, ::yMMMEd}").text,
        "{$d :date fields=year-month-day-weekday length=medium}"
    );
    assert_eq!(
        mf2("{t, time, ::Hm}").text,
        "{$t :time precision=minute hour12=false}"
    );
    assert_eq!(
        mf2("{t, time, ::hm}").text,
        "{$t :time precision=minute hour12=true}"
    );
    assert_eq!(
        mf2("{d, date, ::MMMd}").text,
        "{$d :date fields=month-day length=medium}"
    );
    assert_eq!(
        mf2("{d, date, ::EEEE}").text,
        "{$d :date fields=weekday length=long}"
    );
    let unsupported_shape = mf2("{d, date, ::yyyyEEEE}");
    assert_eq!(unsupported_shape.text, "{$d :date}");
    assert_eq!(
        categories(&unsupported_shape),
        vec!["skeleton-token-unsupported"]
    );
    let long_weekday = mf2("{d, date, ::yMMMdEEEE}");
    assert_eq!(
        long_weekday.text,
        "{$d :date fields=year-month-day-weekday length=long}"
    );
    assert_eq!(
        categories(&long_weekday),
        vec!["date-skeleton-weekday-long"]
    );
    let unknown_time = mf2("{t, time, ::Hms}");
    assert_eq!(
        unknown_time.text,
        "{$t :time precision=second hour12=false}"
    );
    let bad_style = mf2("{t, time, noon}");
    assert_eq!(bad_style.text, "{$t :time}");
    assert_eq!(categories(&bad_style), vec!["unknown-time-style"]);
}

#[test]
fn converts_plural_to_input_and_match() {
    let result = mf2("{count, plural, one {# item} other {# items}}");
    assert_eq!(
        result.text,
        ".input {$count :number}\n.match $count\none {{{$count} item}}\n* {{{$count} items}}"
    );
}

#[test]
fn converts_offset_plurals_with_the_original_value_exact_selector() {
    let result = mf2("{count, plural, offset:1 =0 {No one} one {# item} other {# items}}");
    assert_eq!(
        result.text,
        ".input {$count :number}\n\
         .local $count_off = {$count :offset subtract=1}\n\
         .match $count $count_off\n\
         0 * {{No one}}\n\
         * one {{{$count_off} item}}\n\
         * * {{{$count_off} items}}"
    );
    assert!(result.losses.is_empty());

    let large = mf2("{n, plural, offset:100 one {# x} other {# y}}");
    assert_eq!(
        large.text,
        ".input {$n :number}\n.match $n\none {{{$n} x}}\n* {{{$n} y}}"
    );
    assert_eq!(categories(&large), vec!["offset-too-large"]);
}

#[test]
fn converts_selectordinal_with_ordinal_selection() {
    let result = mf2("{n, selectordinal, one {#st} two {#nd} few {#rd} other {#th}}");
    assert!(result
        .text
        .starts_with(".input {$n :number select=ordinal}\n.match $n\n"));
    assert_eq!(
        result.text,
        ".input {$n :number select=ordinal}\n.match $n\none {{{$n}st}}\ntwo {{{$n}nd}}\nfew {{{$n}rd}}\n* {{{$n}th}}"
    );
    assert!(result.losses.is_empty());

    let offset = mf2("{n, selectordinal, offset:1 one {#st} other {#th}}");
    assert_eq!(categories(&offset), vec!["selectordinal-offset"]);
    assert!(offset
        .text
        .contains(".local $n_off = {$n :offset subtract=1}"));
    assert!(offset.text.contains(".match $n\n"));
    assert!(offset.text.contains("one {{{$n_off}st}}"));
}

#[test]
fn converts_select_with_string_selector_and_quoted_keys() {
    assert_eq!(
        mf2("{g, select, male {He} other {They}}").text,
        ".input {$g :string}\n.match $g\nmale {{He}}\n* {{They}}"
    );
    let dash = mf2("{g, select, a-b {ab} other {o}}");
    assert_eq!(
        dash.text,
        ".input {$g :string}\n.match $g\na-b {{ab}}\n* {{o}}"
    );
    // A key with characters outside the safe set is quoted as a literal
    // (ICU select keys are single tokens: no whitespace or braces).
    let quoted = mf2("{g, select, a|b {z} other {o}}");
    assert_eq!(
        quoted.text,
        ".input {$g :string}\n.match $g\n|a\\|b| {{z}}\n* {{o}}"
    );
    let safe_punct = mf2("{g, select, x.y {p} other {o}}");
    assert_eq!(
        safe_punct.text,
        ".input {$g :string}\n.match $g\nx.y {{p}}\n* {{o}}"
    );
}

#[test]
fn expands_nested_selects_to_multi_selector_variants() {
    let source = "{g, select, male {{n, plural, one {He has # item} other {He has # items}}} \
                  other {{n, plural, one {They have # item} other {They have # items}}}}";
    let result = mf2(source);
    assert_eq!(
        result.text,
        ".input {$g :string}\n.input {$n :number}\n.match $g $n $n\n\
         male one * {{He has {$n} item}}\n\
         male * * {{He has {$n} items}}\n\
         * * one {{They have {$n} item}}\n\
         * * * {{They have {$n} items}}"
    );
}

#[test]
fn synthesises_an_empty_catch_all_arm_and_drops_bad_arms_with_losses() {
    let missing = mf2("{g, select, male {He}}");
    assert_eq!(categories(&missing), vec!["missing-other-arm"]);
    assert_eq!(
        missing.text,
        ".input {$g :string}\n.match $g\nmale {{He}}\n* {{}}"
    );

    let dropped = mf2("{n, plural, one {a} bogus {b} =x {c} one {d} other {e}}");
    assert_eq!(
        categories(&dropped),
        vec![
            "unknown-plural-category",
            "bad-exact-key",
            "duplicate-arm-key"
        ]
    );
    assert_eq!(
        dropped.text,
        ".input {$n :number}\n.match $n\none {{a}}\n* {{e}}"
    );
}

#[test]
fn refuses_a_select_expansion_beyond_the_variant_limit() {
    let source = "{a, select, 1 {x} 2 {x} 3 {x} 4 {x} other {y}} \
                  {b, select, 1 {x} 2 {x} 3 {x} 4 {x} other {y}} \
                  {c, select, 1 {x} 2 {x} 3 {x} 4 {x} other {y}} \
                  {d, select, 1 {x} 2 {x} 3 {x} 4 {x} other {y}}";
    let error = migrate::icu_mf1(source, "mf2").expect_err("variant limit");
    assert!(matches!(error, MigrateError::Conversion(_)));
    assert!(
        error.message().contains("variants (limit 256)"),
        "{}",
        error.message()
    );
}

#[test]
fn reports_unsupported_types_and_number_losses() {
    let duration = mf2("{n, duration}");
    assert_eq!(categories(&duration), vec!["unsupported-type"]);
    assert_eq!(duration.text, "{$n}");
    assert_eq!(
        categories(&mf2("{n, number, currency}")),
        vec!["currency-without-code"]
    );
    assert_eq!(mf2("{n, number, ::compact-short}").text, "{$n :number}");
    assert_eq!(
        categories(&mf2("{n, number, #,##0.00}")),
        vec!["custom-number-pattern"]
    );
    assert_eq!(mf2("{n, spellout}").text, "{$n :spellout}");
    assert_eq!(mf2("{n, ordinal}").text, "{$n :ordinal}");
}

#[test]
fn reports_conflicting_selector_annotations() {
    let result = mf2("{x, select, a {{x, plural, one {one} other {many}}} other {b}}");
    assert!(
        categories(&result).contains(&"conflicting-selector-annotation".to_string()),
        "{:?}",
        categories(&result)
    );
}

#[test]
fn converts_to_fluent_with_the_documented_mapping() {
    let plain = migrate::icu_mf1_with("Hello, {name}!", "ftl", "greeting", None).expect("ftl");
    assert_eq!(plain.text, "greeting = Hello, {$name}!\n");

    let escapes = ftl("a '{' b '}' c\nd {x}");
    assert_eq!(
        escapes.text,
        "m = a {\"{\"} b {\"}\"} c{\"\\u000A\"}d {$x}\n"
    );

    let leading = ftl("  {name}");
    assert_eq!(leading.text, "m = {\" \"}{\" \"}{$name}\n");

    let tabs = ftl("\t{x}");
    assert_eq!(tabs.text, "m = {\"\\u0009\"}{$x}\n");

    let plural = ftl("{count, plural, one {# item} other {# items}}");
    assert_eq!(
        plural.text,
        "m = { $count ->\n    [one] { NUMBER($count) } item\n   *[other] { NUMBER($count) } items\n}\n"
    );

    let nested = ftl(
        "{n, plural, one {{g, select, male {He} other {They}} has one item} \
         other {{g, select, male {He} other {They}} has # items}}",
    );
    assert!(nested.losses.is_empty());
    assert!(nested.text.contains("} has one item"));
    assert_eq!(categories(&nested), Vec::<String>::new());

    let number = ftl("{n, number}");
    assert_eq!(number.text, "m = { NUMBER($n) }\n");
    let number_de = migrate::icu_mf1_with("{n, number}", "ftl", "m", Some("de")).expect("ftl");
    assert_eq!(number_de.text, "m = { NUMBER($n, locale: \"de\") }\n");
    let date_de = migrate::icu_mf1_with("{d, date, full}", "ftl", "m", Some("de")).expect("ftl");
    assert_eq!(
        date_de.text,
        "m = { DATETIME($d, dateStyle: \"full\", locale: \"de\") }\n"
    );
    assert!(date_de.losses.is_empty());
}

#[test]
fn reports_the_fluent_losses() {
    let offset = ftl("{count, plural, offset:1 =0 {No one} one {# item} other {# items}}");
    assert_eq!(categories(&offset), vec!["plural-offset"]);
    assert!(offset.text.contains("    [0] No one\n"));

    let ord = ftl("{n, selectordinal, one {#st} two {#nd} other {#th}}");
    assert_eq!(categories(&ord), vec!["selectordinal-ftl"]);

    let keyed = ftl("{g, select, male {He} other {They}}");
    assert!(keyed.losses.is_empty());

    let missing = ftl("{g, select, male {He}}");
    assert_eq!(categories(&missing), vec!["missing-other-arm"]);

    let compact = ftl("{n, number, ::compact-short}");
    assert_eq!(
        compact.text,
        "m = { NUMBER($n, notation: \"compact\", compactDisplay: \"short\") }\n"
    );

    let quoted_key = ftl("{g, select, a|b {x} other {o}}");
    assert_eq!(categories(&quoted_key), vec!["variant-key-quoting"]);
    assert!(
        quoted_key.text.contains("    [\"a|b\"] x\n"),
        "{}",
        quoted_key.text
    );
}

#[test]
fn fluent_skeletons_and_skeleton_dates_are_mapped() {
    assert_eq!(
        ftl("{n, number, ::currency/EUR .00}").text,
        "m = { NUMBER($n, style: \"currency\", currency: \"EUR\", minimumFractionDigits: 2, maximumFractionDigits: 2) }\n"
    );
    assert_eq!(
        ftl("{d, date, ::yMMMEd}").text,
        "m = { DATETIME($d, year: \"numeric\", month: \"short\", day: \"numeric\", weekday: \"short\") }\n"
    );
    assert_eq!(
        ftl("{t, time, ::Hm}").text,
        "m = { DATETIME($t, hour: \"numeric\", hour12: \"false\", minute: \"numeric\") }\n"
    );
    let bad = ftl("{t, time, ::}");
    assert_eq!(categories(&bad), vec!["skeleton-token-unsupported"]);
    assert_eq!(bad.text, "m = { DATETIME($t, timeStyle: \"short\") }\n");
}

// ---------------------------------------------------------------------------
// The CLI: `rhoella migrate icu-mf1`.
// ---------------------------------------------------------------------------

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rhoella"))
        .args(args)
        .env_remove("RHOELLA_CLDR_DATA")
        .output()
        .expect("run rhoella")
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rhoella-migrate-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        TempDir { path }
    }

    fn write(&self, name: &str, content: &str) -> String {
        let path = self.path.join(name);
        std::fs::write(&path, content).expect("write test file");
        path.to_str().expect("utf-8 path").to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn cli_converts_an_icu_message_to_mf2_by_default() {
    let tmp = TempDir::new("mf2");
    let path = tmp.write("count.txt", "{count, plural, one {# item} other {# items}}");
    let output = run(&["migrate", "icu-mf1", &path]);
    assert_eq!(code(&output), 0);
    assert_eq!(
        out(&output),
        ".input {$count :number}\n.match $count\none {{{$count} item}}\n* {{{$count} items}}\n"
    );
    assert!(err(&output).contains("migrate: 1 file(s), 0 loss(es), 0 error(s)"));
}

#[test]
fn cli_converts_to_fluent_with_id_from_file_name_id_flag_and_locale() {
    let tmp = TempDir::new("ftl");
    let path = tmp.write("welcome.txt", "Hello, {name}!");
    let output = run(&["migrate", "icu-mf1", &path, "--format", "ftl"]);
    assert_eq!(code(&output), 0);
    assert_eq!(out(&output), "welcome = Hello, {$name}!\n");

    let named = run(&[
        "migrate", "icu-mf1", &path, "--format", "ftl", "--id", "greeting",
    ]);
    assert_eq!(code(&named), 0);
    assert_eq!(out(&named), "greeting = Hello, {$name}!\n");

    let count = tmp.write("n.txt", "{n, number}");
    let localized = run(&[
        "migrate", "icu-mf1", &count, "--format", "ftl", "--locale", "de",
    ]);
    assert_eq!(code(&localized), 0);
    assert_eq!(out(&localized), "n = { NUMBER($n, locale: \"de\") }\n");

    // The file-name id is sanitized: a leading digit is dropped, other
    // runs fold to '_'; an empty result becomes `message`.
    let digits = tmp.write("1 welcome!.txt", "Hi");
    let derived = run(&["migrate", "icu-mf1", &digits, "--format", "ftl"]);
    assert_eq!(code(&derived), 0);
    assert_eq!(out(&derived), "welcome_ = Hi\n");
    let zero = tmp.write("0.txt", "Hi");
    let fallback = run(&["migrate", "icu-mf1", &zero, "--format", "ftl"]);
    assert_eq!(code(&fallback), 0);
    assert_eq!(out(&fallback), "message = Hi\n");
}

#[test]
fn cli_reports_losses_on_stderr_while_converting() {
    let tmp = TempDir::new("losses");
    let path = tmp.write("full.txt", "{d, date, full}");
    let output = run(&["migrate", "icu-mf1", &path]);
    assert_eq!(code(&output), 0);
    assert_eq!(
        out(&output),
        "{$d :date fields=year-month-day-weekday length=long}\n"
    );
    let stderr = err(&output);
    assert!(stderr.contains(&format!("{path}: fuzzy [date-full-weekday]:")));
    assert!(stderr.contains("migrate: 1 file(s), 1 loss(es), 0 error(s)"));
}

#[test]
fn cli_prints_a_json_document_in_key_order() {
    let tmp = TempDir::new("json");
    let path = tmp.write("hello.txt", "Hello, {name}!");
    let output = run(&["migrate", "icu-mf1", &path, "--json"]);
    assert_eq!(code(&output), 0);
    let text = out(&output);
    let doc: Json = serde_json::from_str(&text).expect("JSON output");
    assert_eq!(doc["files"].as_array().expect("files").len(), 1);
    let file = &doc["files"][0];
    assert_eq!(file["path"].as_str(), Some(path.as_str()));
    assert_eq!(file["format"].as_str(), Some("mf2"));
    assert_eq!(file["id"], Json::Null);
    assert_eq!(file["text"].as_str(), Some("Hello, {$name}!"));
    assert_eq!(file["arguments"]["name"].as_str(), Some("name"));
    assert_eq!(file["losses"], Json::Array(vec![]));
    assert_eq!(doc["summary"]["files"].as_i64(), Some(1));
    assert_eq!(doc["summary"]["errors"].as_i64(), Some(0));
    assert_eq!(doc["summary"]["losses"].as_i64(), Some(0));

    // Key insertion order (the reference's JSON.pretty_generate order).
    let pos = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("missing {needle}"))
    };
    assert!(pos("\"files\"") < pos("\"path\""));
    assert!(pos("\"path\"") < pos("\"format\""));
    assert!(pos("\"format\"") < pos("\"id\""));
    assert!(pos("\"id\"") < pos("\"text\""));
    assert!(pos("\"text\"") < pos("\"arguments\""));
    assert!(pos("\"arguments\"") < pos("\"losses\""));
    assert!(pos("\"losses\"") < pos("\"summary\""));

    // An FTL id is a string; a failure is recorded with errors counted.
    let ftl = run(&["migrate", "icu-mf1", &path, "--format", "ftl", "--json"]);
    assert_eq!(code(&ftl), 0);
    let doc: Json = serde_json::from_str(&out(&ftl)).expect("JSON output");
    assert_eq!(doc["files"][0]["format"].as_str(), Some("ftl"));
    assert_eq!(doc["files"][0]["id"].as_str(), Some("hello"));
    assert_eq!(
        doc["files"][0]["text"].as_str(),
        Some("hello = Hello, {$name}!\n")
    );
}

#[test]
fn cli_separates_multiple_files_with_headers_and_writes_out_files() {
    let tmp = TempDir::new("multi");
    let a = tmp.write("a.txt", "Hello, {name}!");
    let b = tmp.write("b.txt", "{n, number}");
    let output = run(&["migrate", "icu-mf1", &a, &b]);
    assert_eq!(code(&output), 0);
    assert_eq!(
        out(&output),
        format!("# {a}\nHello, {{$name}}!\n# {b}\n{{$n :number}}\n")
    );

    let dest = tmp.path.join("out.mf2").to_str().unwrap().to_string();
    let written = run(&["migrate", "icu-mf1", &a, "--out", &dest]);
    assert_eq!(code(&written), 0);
    assert_eq!(out(&written), "");
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "Hello, {$name}!\n");
    assert!(err(&written).contains(&format!("migrate: wrote {dest}")));
    assert!(err(&written).contains("migrate: 1 file(s), 0 loss(es), 0 error(s)"));
}

#[test]
fn cli_reports_a_malformed_message_and_continues_with_the_rest() {
    let tmp = TempDir::new("bad");
    let bad = tmp.write("bad.txt", "{n, plural, one {broken");
    let good = tmp.write("good.txt", "Hi {name}");
    let output = run(&["migrate", "icu-mf1", &bad, &good]);
    assert_eq!(code(&output), 1);
    let stdout = out(&output);
    assert!(stdout.contains(&format!("# {good}\nHi {{$name}}\n")));
    assert!(!stdout.contains(&format!("# {bad}")));
    let stderr = err(&output);
    assert!(stderr.contains(&format!("{bad}: ")));
    assert!(stderr.contains("migrate: 2 file(s), 0 loss(es), 1 error(s)"));
}

#[test]
fn cli_fails_loudly_on_usage_errors_and_missing_files() {
    let tmp = TempDir::new("usage");
    let none = run(&["migrate"]);
    assert_eq!(code(&none), 2);
    assert!(err(&none).contains("migrate needs a subcommand: icu-mf1"));

    let sub = run(&["migrate", "icu-mf1x"]);
    assert_eq!(code(&sub), 2);
    assert!(err(&sub).contains("migrate needs a subcommand: icu-mf1"));

    let no_files = run(&["migrate", "icu-mf1"]);
    assert_eq!(code(&no_files), 2);
    assert!(err(&no_files).contains("migrate icu-mf1 needs at least one FILE"));

    let bad_format = run(&["migrate", "icu-mf1", "x.txt", "--format", "xml"]);
    assert_eq!(code(&bad_format), 2);
    assert!(err(&bad_format).contains("--format must be mf2 or ftl"));

    let missing_format = run(&["migrate", "icu-mf1", "x.txt", "--format"]);
    assert_eq!(code(&missing_format), 2);
    assert!(err(&missing_format).contains("--format must be mf2 or ftl"));

    let bogus = run(&["migrate", "icu-mf1", "x.txt", "--bogus"]);
    assert_eq!(code(&bogus), 2);
    assert!(err(&bogus).contains("unknown option --bogus"));

    let missing = run(&[
        "migrate",
        "icu-mf1",
        &format!("{}/missing.txt", tmp.path.display()),
    ]);
    assert_eq!(code(&missing), 2);
    assert!(err(&missing).contains("no such file"));

    // A bad --id is an error (exit 1), not a usage error.
    let src = tmp.write("x.txt", "Hi");
    let bad_id = run(&[
        "migrate", "icu-mf1", &src, "--format", "ftl", "--id", "bad id",
    ]);
    assert_eq!(code(&bad_id), 1);
    assert!(err(&bad_id).contains("invalid FTL message id"));
    assert!(err(&bad_id).contains("migrate: 1 file(s), 0 loss(es), 1 error(s)"));
}

#[test]
fn the_help_lists_the_migrate_command() {
    let help = run(&["help"]);
    assert_eq!(code(&help), 0);
    let text = out(&help);
    assert!(text.contains(
        "migrate icu-mf1 FILE... [--format mf2|ftl] [--id ID] [--locale LOCALE] [--out FILE] [--json]"
    ));
}
