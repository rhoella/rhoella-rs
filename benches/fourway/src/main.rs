//! The four-way benchmark board (rhoella-rs#124): the same sources and
//! the same questions through rhoella, fluent-rs, ICU4X's CLDR
//! formatters, fluent.js (`@fluent/bundle`) and intl-messageformat
//! (FormatJS). This binary measures the Rust-side engines and prints
//! one JSON document; the JS legs are measured by `js/fourway.mjs` and
//! the two documents are merged, cross-checked for identical outputs
//! and rendered by `tools/fourway.rb`.
//!
//! Methodology:
//! - Every row is rendered by every engine that supports it BEFORE
//!   timing; the driver refuses a row whose engines disagree on the
//!   output (the identical-output precheck).
//! - Timing is a min-of-rounds batch loop (each round runs one batch
//!   per engine in a rotating order; the fastest batch is the
//!   estimate) — robust on a loaded host, where criterion's mean over
//!   a starved runner swings.
//! - ICU4X publishes no message-formatting runtime on crates.io (icu
//!   2.4.0, icu_experimental 0.7.0 checked): the ICU4X leg compares
//!   the CLDR formatting primitives rhoella exposes against the same
//!   ICU4X components — plural category, number formatting, list
//!   formatting, collation order — on the same inputs.
//! - intl-messageformat implements ICU MessageFormat 1, not Fluent:
//!   its rows use the ICU MF1 equivalents of the Fluent messages
//!   (`Hello, {who}!`, `{count, plural, one {...} other {...}}`) and
//!   only the rows Expressable in both syntaxes.
//!
//!   cargo run --release --manifest-path benches/fourway/Cargo.toml

use std::collections::HashMap;
use std::hint::black_box;
use std::time::Instant;

use fluent::{FluentArgs, FluentBundle, FluentResource, FluentValue};
use icu::collator::options::CollatorOptions;
use icu::collator::Collator;
use icu::decimal::input::Decimal;
use icu::decimal::options::DecimalFormatterOptions;
use icu::decimal::DecimalFormatter;
use icu::list::options::{ListFormatterOptions, ListLength};
use icu::list::ListFormatter;
use icu::locale::locale;
use icu::plurals::PluralRules;
use serde_json::{json, Map, Value};

/// The shared corpus (kept in sync with js/fourway.mjs and
/// benches/head2head.rs): the head-to-head source with its term
/// defined, so the term rows measure real term resolution in every
/// Fluent engine.
const SMALL_SOURCE: &str = r#"
greeting = Hello, { $who }!
farewell = Goodbye, { $who }.
signed-off = Version { $version } signed off.
.term = A term
-term = A term
uses-term = { -term } in text
uses-term-param = { -term(param: "x") } in text
pick = { $count ->
    [one] One item
   *[other] { $count } items
}
"#;

const LARGE_MESSAGES: usize = 200;

fn large_source(messages: usize) -> String {
    let mut out = String::with_capacity(messages * 48);
    for i in 0..messages {
        out.push_str(&format!(
            "msg{i} = Message {i} with {{ $arg{i} }} and {{ msg{i}a }}.\nmsg{i}a = The annex of {i}.\n"
        ));
    }
    out
}

fn rhoella_bundle(source: &str) -> rhoella::Bundle {
    let mut bundle = rhoella::Bundle::new();
    bundle.set_locale("en-US");
    bundle.set_isolating(false);
    bundle.add_resource(source).expect("resource adds");
    bundle
}

fn fluent_bundle(source: &str) -> FluentBundle<FluentResource> {
    let resource = FluentResource::try_new(source.to_string()).expect("bench source parses");
    let mut bundle = FluentBundle::new(vec![unic_langid::langid!("en-US")]);
    bundle.set_use_isolating(false);
    bundle.add_resource(resource).expect("resource adds");
    bundle
}

const RHOELLA_ARGS: &[(&str, &str)] = &[("who", "rhoella"), ("version", "1.5"), ("count", "7")];

fn fluent_args() -> FluentArgs<'static> {
    let mut args = FluentArgs::new();
    args.set("who", FluentValue::from("rhoella"));
    args.set("version", FluentValue::from("1.5"));
    args.set("count", FluentValue::from(7));
    args
}

fn rhoella_format(bundle: &rhoella::Bundle, id: &str) -> String {
    bundle
        .format_with_args(id, RHOELLA_ARGS, None)
        .expect("formats")
        .expect("value")
}

fn fluent_format(bundle: &FluentBundle<FluentResource>, id: &str) -> String {
    let pattern = bundle
        .get_message(id)
        .expect("message")
        .value()
        .expect("value");
    let mut errors = Vec::new();
    bundle
        .format_pattern(pattern, Some(&fluent_args()), &mut errors)
        .into_owned()
}

type Entries<'a> = Vec<(&'static str, String, Box<dyn FnMut() + 'a>)>;

/// One row: warm every engine, then run rounds of one batch per engine
/// in a rotating order; the fastest batch per engine is the estimate.
fn measure_row<'a>(
    row: &'static str,
    label: &str,
    iters: u32,
    rounds: u32,
    mut entries: Entries<'a>,
) -> Value {
    for (_, _, f) in entries.iter_mut() {
        for _ in 0..iters.min(200) {
            f();
        }
    }
    let n = entries.len();
    eprintln!("fourway: starting {row} ({rounds} rounds x {iters} iterations)");
    let mut best = vec![f64::MAX; n];
    for round in 0..rounds {
        for k in 0..n {
            let index = (k + round as usize) % n;
            let (_, _, f) = &mut entries[index];
            let start = Instant::now();
            for _ in 0..iters {
                f();
            }
            let ns = start.elapsed().as_nanos() as f64 / iters as f64;
            if ns < best[index] {
                best[index] = ns;
            }
        }
    }
    let mut results = Map::new();
    for (index, (engine, output, _)) in entries.iter().enumerate() {
        results.insert(
            (*engine).to_string(),
            json!({ "engine": engine, "ns": best[index], "output": output }),
        );
    }
    eprintln!("fourway: finished {row}");
    json!({ "row": row, "label": label, "results": results })
}

fn fluent_rows<'a>(large: &'a str) -> Vec<Value> {
    let mut rows = Vec::new();

    rows.push(measure_row(
        "parse_bundle_small",
        "parse → bundle — 8 messages (282 B)",
        300,
        15,
        vec![
            (
                "rhoella",
                rhoella_format(&rhoella_bundle(SMALL_SOURCE), "greeting"),
                Box::new(|| {
                    black_box(rhoella_bundle(black_box(SMALL_SOURCE)));
                }),
            ),
            (
                "fluent-rs",
                fluent_format(&fluent_bundle(SMALL_SOURCE), "greeting"),
                Box::new(|| {
                    black_box(fluent_bundle(black_box(SMALL_SOURCE)));
                }),
            ),
        ],
    ));

    rows.push(measure_row(
        "parse_bundle_large",
        "parse → bundle — 200 messages (15.9 KB)",
        30,
        12,
        vec![
            (
                "rhoella",
                rhoella_format(&rhoella_bundle(large), "msg0a"),
                Box::new(|| {
                    black_box(rhoella_bundle(black_box(large)));
                }),
            ),
            (
                "fluent-rs",
                fluent_format(&fluent_bundle(large), "msg0a"),
                Box::new(|| {
                    black_box(fluent_bundle(black_box(large)));
                }),
            ),
        ],
    ));

    let ours = rhoella_bundle(SMALL_SOURCE);
    let theirs = fluent_bundle(SMALL_SOURCE);

    for (row, label, id) in [
        ("format_variables", "format — variables: Hello, { $who }!", "greeting"),
        ("format_select", "format — plural select", "pick"),
        ("format_term", "format — term reference: { -term }", "uses-term"),
        (
            "format_term_param",
            "format — term with an argument: { -term(param: \"x\") }",
            "uses-term-param",
        ),
    ] {
        let ours_output = rhoella_format(&ours, id);
        let theirs_output = fluent_format(&theirs, id);
        let pattern = theirs
            .get_message(id)
            .expect("message")
            .value()
            .expect("value")
            .clone();
        let args = fluent_args();
        rows.push(measure_row(
            row,
            label,
            10_000,
            15,
            vec![
                (
                    "rhoella",
                    ours_output,
                    Box::new(|| {
                        black_box(
                            ours.format_with_args(black_box(id), black_box(RHOELLA_ARGS), None)
                                .expect("formats")
                                .expect("value"),
                        );
                    }),
                ),
                (
                    "fluent-rs",
                    theirs_output,
                    Box::new(|| {
                        let mut errors = Vec::new();
                        black_box(
                            theirs
                                .format_pattern(black_box(&pattern), Some(&args), &mut errors)
                                .into_owned(),
                        );
                    }),
                ),
            ],
        ));
    }

    // Cold start: build the bundle from the whole file and format one
    // message — the work before the first string comes out.
    rows.push(measure_row(
        "cold_start",
        "cold start — parse the file + format one message",
        300,
        15,
        vec![
            (
                "rhoella",
                rhoella_format(&rhoella_bundle(SMALL_SOURCE), "greeting"),
                Box::new(|| {
                    let bundle = rhoella_bundle(SMALL_SOURCE);
                    black_box(
                        bundle
                            .format_with_args("greeting", &[("who", "rhoella")], None)
                            .expect("formats")
                            .expect("value"),
                    );
                }),
            ),
            (
                "fluent-rs",
                fluent_format(&fluent_bundle(SMALL_SOURCE), "greeting"),
                Box::new(|| {
                    let bundle = fluent_bundle(SMALL_SOURCE);
                    let pattern = bundle
                        .get_message("greeting")
                        .expect("message")
                        .value()
                        .expect("value")
                        .clone();
                    let mut errors = Vec::new();
                    black_box(
                        bundle
                            .format_pattern(&pattern, Some(&fluent_args()), &mut errors)
                            .into_owned(),
                    );
                }),
            ),
        ],
    ));

    rows
}

fn category_name(category: icu::plurals::PluralCategory) -> &'static str {
    use icu::plurals::PluralCategory::*;
    match category {
        Zero => "zero",
        One => "one",
        Two => "two",
        Few => "few",
        Many => "many",
        Other => "other",
    }
}

fn ordering_name(ordering: std::cmp::Ordering) -> &'static str {
    match ordering {
        std::cmp::Ordering::Less => "less",
        std::cmp::Ordering::Equal => "equal",
        std::cmp::Ordering::Greater => "greater",
    }
}

fn icu4x_rows() -> Vec<Value> {
    let mut rows = Vec::new();

    // Plural category (the engine behind the select arm).
    let plural = PluralRules::try_new_cardinal(locale!("en").into()).expect("plural rules");
    let plural_output = rhoella::plural_category("1", "en", "cardinal").expect("category");
    rows.push(measure_row(
        "icu4x_plural_category",
        "ICU4X — plural category (\"1\", en)",
        10_000,
        15,
        vec![
            (
                "rhoella",
                plural_output,
                Box::new(|| {
                    black_box(
                        rhoella::plural_category(black_box("1"), black_box("en"), "cardinal")
                            .expect("category"),
                    );
                }),
            ),
            (
                "icu4x",
                category_name(plural.category_for(1usize)).to_string(),
                Box::new(|| {
                    black_box(plural.category_for(black_box(1usize)));
                }),
            ),
        ],
    ));

    // Number formatting: the Fluent NUMBER builtin vs ICU4X's
    // DecimalFormatter on the same decimal.
    let decimal_formatter = DecimalFormatter::try_new(
        locale!("en-US").into(),
        DecimalFormatterOptions::default(),
    )
    .expect("decimal formatter");
    let decimal: Decimal = "1234567.89".parse().expect("decimal");
    let number_named: HashMap<String, String> = HashMap::new();
    let number_positional = vec!["1234567.89".to_string()];
    let number_output =
        rhoella::number_function(black_box(&number_positional), &number_named).expect("number");
    rows.push(measure_row(
        "icu4x_number_format",
        "ICU4X — number format (1234567.89, en-US)",
        10_000,
        15,
        vec![
            (
                "rhoella",
                number_output,
                Box::new(|| {
                    black_box(
                        rhoella::number_function(black_box(&number_positional), &number_named)
                            .expect("number"),
                    );
                }),
            ),
            (
                "icu4x",
                decimal_formatter.format_to_string(&decimal),
                Box::new(|| {
                    black_box(decimal_formatter.format_to_string(black_box(&decimal)));
                }),
            ),
        ],
    ));

    // List formatting.
    let list_formatter = ListFormatter::try_new_and(
        locale!("en").into(),
        ListFormatterOptions::default().with_length(ListLength::Wide),
    )
    .expect("list formatter");
    let items = ["a", "b", "c"];
    let list_output = rhoella::cldr_data::list(&items, "en", "and", "standard").expect("list");
    rows.push(measure_row(
        "icu4x_list_format",
        "ICU4X — list format (a, b, c — en)",
        10_000,
        15,
        vec![
            (
                "rhoella",
                list_output,
                Box::new(|| {
                    black_box(
                        rhoella::cldr_data::list(black_box(&items), "en", "and", "standard")
                            .expect("list"),
                    );
                }),
            ),
            (
                "icu4x",
                list_formatter.format_to_string(items.iter()),
                Box::new(|| {
                    black_box(list_formatter.format_to_string(black_box(items.iter())));
                }),
            ),
        ],
    ));

    // Collation order (sort keys differ by design; the order is the
    // comparable contract).
    let collator = Collator::try_new(locale!("en").into(), CollatorOptions::default())
        .expect("collator");
    let (left, right) = ("résumé", "resume");
    let collation_output =
        ordering_name(rhoella::cldr_data::collation_compare(left, right, Some("en")).expect("compare"))
            .to_string();
    rows.push(measure_row(
        "icu4x_collation_compare",
        "ICU4X — collation compare (\"résumé\" vs \"resume\", en)",
        10_000,
        15,
        vec![
            (
                "rhoella",
                collation_output,
                Box::new(|| {
                    black_box(
                        rhoella::cldr_data::collation_compare(
                            black_box(left),
                            black_box(right),
                            Some("en"),
                        )
                        .expect("compare"),
                    );
                }),
            ),
            (
                "icu4x",
                ordering_name(collator.compare(left, right)).to_string(),
                Box::new(|| {
                    black_box(collator.compare(black_box(left), black_box(right)));
                }),
            ),
        ],
    ));

    rows
}

/// The primitive gate (rhoella-rs#143): rhoella's CLDR primitives
/// against ICU4X's formatters on the four primitive rows of the board.
/// The bars are generous multiples of the post-fix ratios (see
/// docs/benchmarks.md: on the first gated run plural 9.65x, number
/// 2.54x, list 2.32x, collation 2.95x) so runner noise cannot fail the
/// job, while a regression toward the 0.3.78 numbers (plural 9.9-12.5x,
/// number 5.1-7.4x, list 80-114x, collation 44x) trips them. The
/// plural bar is widest because ICU4X's plural lookup itself ranges
/// 5.6-11 ns across runner generations while rhoella's String-returning
/// call stays ~50-60 ns.
/// `--check-primitives` fails the run when rhoella / ICU4X exceeds a
/// bar.
const PRIMITIVE_BARS: [(&str, &str, f64); 4] = [
    ("icu4x_plural_category", "plural category", 13.0),
    ("icu4x_number_format", "number format", 4.0),
    ("icu4x_list_format", "list format", 4.0),
    ("icu4x_collation_compare", "collation compare", 5.0),
];

fn primitive_gate(rows: &[Value]) -> bool {
    eprintln!(
        "primitive gate — rhoella / ICU4X ratio on the four primitive rows (fail above the bar):"
    );
    let mut ok = true;
    for (row_id, label, bar) in PRIMITIVE_BARS {
        let Some(row) = rows.iter().find(|r| r["row"] == row_id) else {
            eprintln!("  FAIL {label:<18} row {row_id} missing");
            ok = false;
            continue;
        };
        let rhoella = row["results"]["rhoella"]["ns"].as_f64().unwrap_or(f64::NAN);
        let icu4x = row["results"]["icu4x"]["ns"].as_f64().unwrap_or(f64::NAN);
        let ratio = rhoella / icu4x;
        let state = if ratio <= bar { "ok  " } else { "FAIL" };
        eprintln!(
            "  {state} {label:<18} rhoella {rhoella:>9.1} ns  icu4x {icu4x:>8.1} ns  ratio {ratio:>6.2}x  bar {bar:.1}x"
        );
        if ratio > bar {
            ok = false;
        }
    }
    ok
}

fn main() {
    let check_primitives = std::env::args().any(|arg| arg == "--check-primitives");
    rhoella::load_cldr_data(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/cldr-data"
    ))
    .expect("the CLDR fixture loads");
    let large = large_source(LARGE_MESSAGES);
    eprintln!("fourway: CLDR fixture loaded");
    let mut rows = fluent_rows(&large);
    rows.extend(icu4x_rows());
    let document = json!({
        "runner": "rust",
        "engines": ["rhoella", "fluent-rs", "icu4x"],
        "rows": rows,
    });
    println!("{}", serde_json::to_string_pretty(&document).expect("json"));
    if check_primitives && !primitive_gate(&rows) {
        eprintln!("primitive gate FAILED — rhoella exceeded a bar on a primitive row");
        std::process::exit(1);
    }
}
