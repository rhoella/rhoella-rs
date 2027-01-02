//! The four-way benchmark board (rhoella-rs#124): the same sources and
//! the same questions through rhoella, fluent-rs, ICU4X's CLDR
//! formatters, fluent.js (`@fluent/bundle`) and intl-messageformat
//! (FormatJS), plus the newer rivals (rhoella-rs#146): FormatJS's Rust
//! formatters (`formatjs_icu_messageformat`, `formatjs_intl`) and the JS
//! `messageformat` 4.x MF2 polyfill. This binary measures the Rust-side
//! engines and prints one JSON document; the JS legs are measured by
//! `js/fourway.mjs` and the two documents are merged, cross-checked for
//! identical outputs and rendered by `tools/fourway.rb`.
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
//!   formatting, collation order, case mapping and the UAX #29
//!   segmentation boundaries — on the same inputs.
//! - intl-messageformat implements ICU MessageFormat 1, not Fluent:
//!   its rows use the ICU MF1 equivalents of the Fluent messages
//!   (`Hello, {who}!`, `{count, plural, one {...} other {...}}`) and
//!   only the rows Expressable in both syntaxes.
//!
//!   cargo run --release --manifest-path benches/fourway/Cargo.toml

use std::collections::HashMap;
use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use fluent::{FluentArgs, FluentBundle, FluentResource, FluentValue};
use formatjs_icu_messageformat::{IcuMessageFormat, Value as FormatJsValue, Values as FormatJsValues};
use formatjs_intl::{Intl, IntlCache, MessageCatalog, MessageDescriptorRef};
use icu::casemap::CaseMapper;
use icu::collator::options::CollatorOptions;
use icu::collator::Collator;
use icu::decimal::input::Decimal;
use icu::decimal::options::DecimalFormatterOptions;
use icu::decimal::DecimalFormatter;
use icu::list::options::{ListFormatterOptions, ListLength};
use icu::list::ListFormatter;
use icu::locale::locale;
use icu::plurals::PluralRules;
use icu::segmenter::options::{SentenceBreakInvariantOptions, WordBreakInvariantOptions};
use icu::segmenter::{GraphemeClusterSegmenter, SentenceSegmenter, WordSegmenter};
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

/// rhoella reports boundary offsets in code points; ICU4X reports byte
/// offsets. The comparable row output is the byte offset of every
/// boundary (the text-relative position is the same contract).
fn boundary_bytes(text: &str, code_point_offsets: &[usize]) -> Vec<usize> {
    let mut byte_at: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
    byte_at.push(text.len());
    code_point_offsets
        .iter()
        .map(|&offset| byte_at.get(offset).copied().unwrap_or(text.len()))
        .collect()
}

fn join_offsets(offsets: &[usize]) -> String {
    offsets
        .iter()
        .map(|offset| offset.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// A fixed ~200-char corpus built by repeating a sentence: the process
/// lives for one board run, so the leaked `&'static str` is the corpus.
fn repeated(text: &str, times: usize) -> &'static str {
    Box::leak(text.repeat(times).into_boxed_str())
}

/// One ICU4X case-mapping row (rhoella-rs#174).
fn case_row(
    row: &'static str,
    label: &str,
    text: &'static str,
    locale_tag: &'static str,
    kind: &'static str,
) -> Value {
    let mapper = CaseMapper::new();
    let langid: icu::locale::LanguageIdentifier =
        locale_tag.parse().expect("language tag");
    let icu_call = || -> String {
        match kind {
            "upper" => mapper.uppercase_to_string(text, &langid).into_owned(),
            "lower" => mapper.lowercase_to_string(text, &langid).into_owned(),
            _ => mapper.fold_string(text).into_owned(),
        }
    };
    let rhoella_output = rhoella::case_map(text, locale_tag, kind).expect("case_map");
    let icu_output = icu_call();
    assert_eq!(
        rhoella_output, icu_output,
        "case mapping differs for row {row} ({text:?}, {locale_tag}, {kind})"
    );
    let fold_text = text;
    measure_row(
        row,
        label,
        10_000,
        15,
        vec![
            (
                "rhoella",
                rhoella_output,
                Box::new(move || {
                    black_box(
                        rhoella::case_map(black_box(fold_text), black_box(locale_tag), kind)
                            .expect("case_map"),
                    );
                }),
            ),
            (
                "icu4x",
                icu_output,
                Box::new(move || match kind {
                    "upper" => {
                        black_box(mapper.uppercase_to_string(black_box(fold_text), &langid));
                    }
                    "lower" => {
                        black_box(mapper.lowercase_to_string(black_box(fold_text), &langid));
                    }
                    _ => {
                        black_box(mapper.fold_string(black_box(fold_text)));
                    }
                }),
            ),
        ],
    )
}

/// One ICU4X segmentation row (rhoella-rs#174): the boundary list as
/// byte offsets, the same text through both engines.
fn segmentation_row(
    row: &'static str,
    label: &str,
    text: &'static str,
    kind: &'static str,
) -> Value {
    let rhoella_offsets: Vec<usize> = match kind {
        "grapheme" => rhoella::grapheme_boundaries(text, None).expect("grapheme boundaries"),
        "word" => rhoella::word_boundaries(text, None).expect("word boundaries"),
        _ => rhoella::sentence_boundaries(text, None).expect("sentence boundaries"),
    };
    let rhoella_output = join_offsets(&boundary_bytes(text, &rhoella_offsets));
    let segmenter_output = || -> String {
        match kind {
            "grapheme" => {
                let segmenter = GraphemeClusterSegmenter::new();
                join_offsets(&segmenter.segment_str(text).collect::<Vec<usize>>())
            }
            "word" => {
                let segmenter = WordSegmenter::new_auto(WordBreakInvariantOptions::default());
                join_offsets(&segmenter.segment_str(text).collect::<Vec<usize>>())
            }
            _ => {
                let segmenter = SentenceSegmenter::new(SentenceBreakInvariantOptions::default());
                join_offsets(&segmenter.segment_str(text).collect::<Vec<usize>>())
            }
        }
    };
    let icu_output = segmenter_output();
    assert_eq!(
        rhoella_output, icu_output,
        "boundaries differ for row {row} ({kind})"
    );
    measure_row(
        row,
        label,
        10_000,
        15,
        vec![
            (
                "rhoella",
                rhoella_output,
                Box::new(move || match kind {
                    "grapheme" => {
                        black_box(rhoella::grapheme_boundaries(black_box(text), None));
                    }
                    "word" => {
                        black_box(rhoella::word_boundaries(black_box(text), None));
                    }
                    _ => {
                        black_box(rhoella::sentence_boundaries(black_box(text), None));
                    }
                }),
            ),
            (
                "icu4x",
                icu_output,
                Box::new(move || match kind {
                    "grapheme" => {
                        let segmenter = GraphemeClusterSegmenter::new();
                        black_box(
                            segmenter
                                .segment_str(black_box(text))
                                .collect::<Vec<usize>>(),
                        );
                    }
                    "word" => {
                        let segmenter =
                            WordSegmenter::new_auto(WordBreakInvariantOptions::default());
                        black_box(
                            segmenter
                                .segment_str(black_box(text))
                                .collect::<Vec<usize>>(),
                        );
                    }
                    _ => {
                        let segmenter =
                            SentenceSegmenter::new(SentenceBreakInvariantOptions::default());
                        black_box(
                            segmenter
                                .segment_str(black_box(text))
                                .collect::<Vec<usize>>(),
                        );
                    }
                }),
            ),
        ],
    )
}

fn formatjs_rows() -> Vec<Value> {
    // FormatJS's Rust formatters (rhoella-rs#146): `formatjs_icu_messageformat`
    // (the message-level Rust port of intl-messageformat; ICU MessageFormat 1)
    // and `formatjs_intl` (the catalog/bundle-level runtime on top of it:
    // MessageCatalog + Intl + IntlCache). ICU MF1 has no terms and no message
    // references, so both engines run the MF1 equivalents of the shared corpus
    // (the same convention intl-messageformat follows on the JS side) and only
    // join the rows whose messages exist in both syntaxes.
    const GREETING: &str = "Hello, {who}!";
    const PICK: &str = "{count, plural, one {One item} other {{count} items}}";
    const ANNEX: &str = "The annex of 0.";

    fn corpus(messages: usize) -> Vec<(String, String)> {
        if messages == 8 {
            vec![
                ("greeting".to_string(), GREETING.to_string()),
                ("farewell".to_string(), "Goodbye, {who}.".to_string()),
                (
                    "signed-off".to_string(),
                    "Version {version} signed off.".to_string(),
                ),
                ("term".to_string(), "A term".to_string()),
                ("uses-term".to_string(), "A term in text".to_string()),
                ("uses-term-param".to_string(), "x in text".to_string()),
                ("pick".to_string(), PICK.to_string()),
                (
                    "items".to_string(),
                    "You have {count, plural, one {# item} other {# items}}.".to_string(),
                ),
            ]
        } else {
            (0..messages)
                .map(|i| {
                    if i == 1 {
                        ("msg0a".to_string(), ANNEX.to_string())
                    } else {
                        (
                            format!("msg{i}"),
                            format!("Message {i} with plain text and {i}."),
                        )
                    }
                })
                .collect()
        }
    }

    fn values() -> FormatJsValues<String> {
        FormatJsValues::from([
            ("who".to_owned(), FormatJsValue::from("rhoella")),
            ("version".to_owned(), FormatJsValue::from("1.5")),
            ("count".to_owned(), FormatJsValue::from(7_i64)),
        ])
    }

    fn intl(corpus: &[(String, String)]) -> Intl {
        let mut catalog = MessageCatalog::new();
        let messages: HashMap<String, String> = corpus.iter().cloned().collect();
        catalog.insert("en", messages).expect("catalog inserts");
        Intl::try_new(["en-US"], "en", Arc::new(catalog), Arc::new(IntlCache::new()))
            .expect("intl context")
    }

    fn intl_format(intl: &Intl, id: &str, source: &str, values: &FormatJsValues<String>) -> String {
        intl.format_message_to_string_ref(MessageDescriptorRef::new(id, source), values)
            .expect("formatjs_intl formats")
    }

    let small = corpus(8);
    let large = corpus(LARGE_MESSAGES);
    let vals = values();
    let greeting_ico = IcuMessageFormat::try_new(GREETING).expect("formatjs parses");
    let pick_ico = IcuMessageFormat::try_new(PICK).expect("formatjs parses");
    let annex_ico = IcuMessageFormat::try_new(ANNEX).expect("formatjs parses");
    let small_intl = intl(&small);
    let large_intl = intl(&large);
    let cold_corpus = vec![("greeting".to_string(), GREETING.to_string())];
    let cold_intl = intl(&cold_corpus);

    let greeting_out = greeting_ico
        .format_to_string("en-US", &vals)
        .expect("formatjs formats");
    let pick_out = pick_ico
        .format_to_string("en-US", &vals)
        .expect("formatjs formats");
    let annex_out = annex_ico
        .format_to_string("en-US", &vals)
        .expect("formatjs formats");
    let greeting_intl_out = intl_format(&small_intl, "greeting", GREETING, &vals);
    let pick_intl_out = intl_format(&small_intl, "pick", PICK, &vals);
    let annex_intl_out = intl_format(&large_intl, "msg0a", ANNEX, &vals);
    let cold_intl_out = intl_format(&cold_intl, "greeting", GREETING, &vals);

    let mut rows = Vec::new();

    // parse → bundle: formatjs_icu_messageformat parses one message per
    // IcuMessageFormat::try_new (as intl-messageformat parses per formatter
    // construction); formatjs_intl's bundle build is MessageCatalog::insert +
    // Intl::try_new, and because the IntlCache compiles each message on its
    // first format the closure formats every message once.
    rows.push(measure_row(
        "parse_bundle_small",
        "parse → bundle — 8 messages (282 B)",
        300,
        15,
        vec![
            (
                "formatjs-icu",
                greeting_out.clone(),
                Box::new(|| {
                    for (_, source) in &small {
                        black_box(
                            IcuMessageFormat::try_new(black_box(source.as_str()))
                                .expect("formatjs parses"),
                        );
                    }
                }),
            ),
            (
                "formatjs-intl",
                greeting_intl_out.clone(),
                Box::new(|| {
                    let ctx = intl(&small);
                    let v = values();
                    for (id, source) in &small {
                        black_box(intl_format(&ctx, id, source, &v));
                    }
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
                "formatjs-icu",
                annex_out.clone(),
                Box::new(|| {
                    for (_, source) in &large {
                        black_box(
                            IcuMessageFormat::try_new(black_box(source.as_str()))
                                .expect("formatjs parses"),
                        );
                    }
                }),
            ),
            (
                "formatjs-intl",
                annex_intl_out.clone(),
                Box::new(|| {
                    let ctx = intl(&large);
                    let v = values();
                    for (id, source) in &large {
                        black_box(intl_format(&ctx, id, source, &v));
                    }
                }),
            ),
        ],
    ));

    rows.push(measure_row(
        "format_variables",
        "format — variables: Hello, { $who }!",
        10_000,
        15,
        vec![
            (
                "formatjs-icu",
                greeting_out.clone(),
                Box::new(|| {
                    black_box(
                        greeting_ico
                            .format_to_string(black_box("en-US"), black_box(&vals))
                            .expect("formatjs formats"),
                    );
                }),
            ),
            (
                "formatjs-intl",
                greeting_intl_out.clone(),
                Box::new(|| {
                    black_box(intl_format(
                        black_box(&small_intl),
                        black_box("greeting"),
                        black_box(GREETING),
                        black_box(&vals),
                    ));
                }),
            ),
        ],
    ));

    rows.push(measure_row(
        "format_select",
        "format — plural select",
        10_000,
        15,
        vec![
            (
                "formatjs-icu",
                pick_out.clone(),
                Box::new(|| {
                    black_box(
                        pick_ico
                            .format_to_string(black_box("en-US"), black_box(&vals))
                            .expect("formatjs formats"),
                    );
                }),
            ),
            (
                "formatjs-intl",
                pick_intl_out.clone(),
                Box::new(|| {
                    black_box(intl_format(
                        black_box(&small_intl),
                        black_box("pick"),
                        black_box(PICK),
                        black_box(&vals),
                    ));
                }),
            ),
        ],
    ));

    rows.push(measure_row(
        "cold_start",
        "cold start — parse the file + format one message",
        300,
        15,
        vec![
            (
                "formatjs-icu",
                greeting_out.clone(),
                Box::new(|| {
                    let message =
                        IcuMessageFormat::try_new(black_box(GREETING)).expect("formatjs parses");
                    black_box(
                        message
                            .format_to_string("en-US", &values())
                            .expect("formatjs formats"),
                    );
                }),
            ),
            (
                "formatjs-intl",
                cold_intl_out.clone(),
                Box::new(|| {
                    let ctx = intl(&cold_corpus);
                    black_box(intl_format(&ctx, "greeting", GREETING, &values()));
                }),
            ),
        ],
    ));

    rows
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

    // Case mapping (rhoella-rs#174): ASCII upper and lower over a
    // full sentence, the Turkic dotted-I upper ("istanbul" in tr),
    // and full case folding over a text with expansions (ß → ss,
    // İ → i + U+0307).
    rows.push(case_row(
        "icu4x_case_upper",
        "ICU4X — case upper (85-char ASCII sentence, en)",
        "The Quick Brown Fox Jumps Over the Lazy Dog; pack my box with five dozen liquor jugs.",
        "en",
        "upper",
    ));
    rows.push(case_row(
        "icu4x_case_lower",
        "ICU4X — case lower (85-char ASCII sentence, en)",
        "THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG; PACK MY BOX WITH FIVE DOZEN LIQUOR JUGS.",
        "en",
        "lower",
    ));
    rows.push(case_row(
        "icu4x_case_upper_turkic",
        "ICU4X — case upper (\"istanbul\", tr — dotted İ)",
        "istanbul",
        "tr",
        "upper",
    ));
    rows.push(case_row(
        "icu4x_case_fold",
        "ICU4X — case fold (Straße, Fußgänger, İstanbul)",
        "Straße, Fußgänger, İstanbul",
        "en",
        "fold",
    ));

    // Segmentation (rhoella-rs#174): the UAX #29 boundary offsets
    // through both engines over fixed ~200-char corpora — grapheme
    // clusters with combining marks, emoji ZWJ sequences, flags and
    // Hangul; words over Latin contractions and digits (dictionary-free
    // for both engines); sentences over the default UAX #29 rules.
    rows.push(segmentation_row(
        "icu4x_grapheme_boundaries",
        "ICU4X — grapheme boundaries (208-char corpus: emoji ZWJ, flags, marks, Hangul)",
        repeated("a👍🏽b🇺🇸c 👨‍👩‍👧‍👦 é e\u{301} 한글 \r\n", 8),
        "grapheme",
    ));
    rows.push(segmentation_row(
        "icu4x_word_boundaries",
        "ICU4X — word boundaries (232-char corpus: contractions, digits, punctuation)",
        repeated("Hello, world! It's 3,456 items — really? Yes; don't stop. ", 4),
        "word",
    ));
    rows.push(segmentation_row(
        "icu4x_sentence_boundaries",
        "ICU4X — sentence boundaries (195-char corpus: periods, questions, exclamations)",
        repeated("Hello world. This is a test! Is it? Yes it is. Mr. Smith agrees. ", 3),
        "sentence",
    ));

    rows
}

/// The primitive gate (rhoella-rs#143): rhoella's CLDR primitives
/// against ICU4X's formatters on the primitive rows of the board — the
/// original four (plural, number, list, collation) plus the case-mapping
/// and segmentation rows added in rhoella-rs#174.
///
/// The bars are generous multiples of the measured ratios so
/// shared-runner noise cannot fail the job while a regression toward the
/// old numbers trips them. History (docs/benchmarks.md):
/// - rhoella-rs#163 (round two) tightened number (7.4x → 2x), list
///   (80x → 3x) and collation (44x → 2.5x) after the default-decimal
///   fast path, the single-buffer list composer and the stack-scratch
///   collation comparer.
/// - rhoella-rs#174/#175 (round three) added the seven case-mapping and
///   segmentation rows with bars from their first measurements (case
///   upper/lower 0.05x → 1x; Turkic upper 1.0x → 4x; fold 0.44x → 2x;
///   grapheme 0.72x → 3x; word 0.38x → 2.5x; sentence 0.57x → 3x), and
///   tightened list (3x → 2.5x) and collation (2.5x → 1.6x) after the
///   uninitialized stack scratch, the precomposed-Latin table and the
///   single-scan list entry with load-compiled pattern plans (measured
///   locally: list 1.50x on a loaded host, CI ~1.9x against a fast
///   ICU4X list row; collation 0.45x). The list bar keeps headroom
///   because the Context mutex and the owned String return are the
///   floor and ICU4X's list time swings with the runner generation.
/// The plural bar stays 13x: its floor is architectural — two locks (the
/// override table read and the Context mutex) plus the owned String
/// return — and ICU4X's plural lookup itself ranges 3.5–11 ns across
/// runner generations while rhoella's String-returning call stays
/// ~25–60 ns.
/// `--check-primitives` fails the run when rhoella / ICU4X exceeds a
/// bar.
const PRIMITIVE_BARS: [(&str, &str, f64); 11] = [
    ("icu4x_plural_category", "plural category", 13.0),
    ("icu4x_number_format", "number format", 2.0),
    ("icu4x_list_format", "list format", 2.5),
    ("icu4x_collation_compare", "collation compare", 1.6),
    ("icu4x_case_upper", "case upper", 1.0),
    ("icu4x_case_lower", "case lower", 1.0),
    ("icu4x_case_upper_turkic", "case upper (tr)", 4.0),
    ("icu4x_case_fold", "case fold", 2.0),
    ("icu4x_grapheme_boundaries", "grapheme boundaries", 3.0),
    ("icu4x_word_boundaries", "word boundaries", 2.5),
    ("icu4x_sentence_boundaries", "sentence boundaries", 3.0),
];

fn primitive_gate(rows: &[Value]) -> bool {
    eprintln!(
        "primitive gate — rhoella / ICU4X ratio on the {} primitive rows (fail above the bar):",
        PRIMITIVE_BARS.len()
    );
    let mut ok = true;
    for (row_id, label, bar) in PRIMITIVE_BARS {
        let Some(row) = rows.iter().find(|r| r["row"] == row_id) else {
            eprintln!("  FAIL {label:<20} row {row_id} missing");
            ok = false;
            continue;
        };
        let rhoella = row["results"]["rhoella"]["ns"].as_f64().unwrap_or(f64::NAN);
        let icu4x = row["results"]["icu4x"]["ns"].as_f64().unwrap_or(f64::NAN);
        let ratio = rhoella / icu4x;
        let state = if ratio <= bar { "ok  " } else { "FAIL" };
        eprintln!(
            "  {state} {label:<20} rhoella {rhoella:>9.1} ns  icu4x {icu4x:>8.1} ns  ratio {ratio:>6.2}x  bar {bar:.1}x"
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
    rows.extend(formatjs_rows());
    rows.extend(icu4x_rows());
    let document = json!({
        "runner": "rust",
        "engines": ["rhoella", "fluent-rs", "icu4x", "formatjs-icu", "formatjs-intl"],
        "rows": rows,
    });
    println!("{}", serde_json::to_string_pretty(&document).expect("json"));
    if check_primitives && !primitive_gate(&rows) {
        eprintln!("primitive gate FAILED — rhoella exceeded a bar on a primitive row");
        std::process::exit(1);
    }
}
