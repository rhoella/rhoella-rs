//! Head-to-head: rhoella against fluent-rs, the reference Fluent
//! implementation, on the same sources (rhoella/rhoella#396).
//!
//! The corpus is the `benches/fluent.rs` one (without its `escaped` line:
//! text has no escape sequences, so that line is junk in both engines): a
//! small message file with variables, a plural select, an attribute and a
//! term (`-term = A term` — the term rows measure real term resolution in
//! both engines; before rhoella-rs#124 the line was missing, so they
//! measured the missing-term fallback), the same file at 200 messages,
//! and a "cold" bundle build plus one format — the work a process does
//! before its first string comes out. The corpus is kept identical in
//! benches/cold.rs, tests/alloc_profile.rs and benches/fourway/. Both engines go through their message-level bundle API
//! (`rhoella::Bundle` / `FluentBundle`), en-US, isolation marks off, with
//! the same arguments; `main` refuses to measure unless both produce the
//! same strings for every message. The method page publishes the numbers
//! with the run command (`cargo bench --bench head2head`).

use std::collections::HashMap;

use criterion::{black_box, criterion_group, Criterion, Throughput};
use fluent::{FluentArgs, FluentBundle, FluentResource, FluentValue};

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

const MESSAGES: [&str; 6] = [
    "greeting",
    "farewell",
    "signed-off",
    "uses-term",
    "uses-term-param",
    "pick",
];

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

fn rhoella_vars() -> HashMap<String, String> {
    let mut vars = HashMap::new();
    vars.insert("who".to_string(), "rhoella".to_string());
    vars.insert("version".to_string(), "1.5".to_string());
    vars.insert("count".to_string(), "7".to_string());
    vars
}

/// The same arguments through the borrowing entry point
/// (`Bundle::format_with_args`, rhoella-rs#103): no map, no owned
/// strings, a linear scan — rhoella's counterpart of `FluentArgs`.
const RHOELLA_ARGS: &[(&str, &str)] = &[("who", "rhoella"), ("version", "1.5"), ("count", "7")];

fn fluent_args() -> FluentArgs<'static> {
    let mut args = FluentArgs::new();
    args.set("who", FluentValue::from("rhoella"));
    args.set("version", FluentValue::from("1.5"));
    args.set("count", FluentValue::from(7));
    args
}

/// Both engines must agree on the corpus before any number means anything.
fn engines_agree_on_the_corpus() {
    let ours = rhoella_bundle(SMALL_SOURCE);
    let theirs = fluent_bundle(SMALL_SOURCE);
    let vars = rhoella_vars();
    let args = fluent_args();
    for id in MESSAGES {
        let left = ours.format(id, &vars, None).expect("formats").expect("value");
        let borrowed = ours
            .format_with_args(id, RHOELLA_ARGS, None)
            .expect("formats")
            .expect("value");
        assert_eq!(left, borrowed, "the map and borrowing entry points disagree on {id}");
        let pattern = theirs.get_message(id).expect("message").value().expect("value");
        let mut errors = Vec::new();
        let right = theirs.format_pattern(&pattern, Some(&args), &mut errors).into_owned();
        assert_eq!(left, right, "rhoella and fluent-rs disagree on {id}");
    }
}

fn bench_parse(c: &mut Criterion) {
    let large = large_source(200);
    let mut group = c.benchmark_group("head2head/parse");
    for (label, source) in [("small", SMALL_SOURCE), ("large-200-messages", large.as_str())] {
        group.throughput(Throughput::Bytes(source.len() as u64));
        group.bench_function(format!("rhoella/bundle/{label}"), |b| {
            b.iter(|| rhoella_bundle(black_box(source)))
        });
        group.bench_function(format!("fluent-rs/bundle/{label}"), |b| {
            b.iter(|| fluent_bundle(black_box(source)))
        });
    }
    group.throughput(Throughput::Bytes(SMALL_SOURCE.len() as u64));
    group.bench_function("rhoella/span-parse/small", |b| {
        b.iter(|| rhoella::parse(black_box(SMALL_SOURCE)).expect("parses"))
    });
    group.throughput(Throughput::Bytes(large.len() as u64));
    group.bench_function("rhoella/span-parse/large-200-messages", |b| {
        b.iter(|| rhoella::parse(black_box(&large)).expect("parses"))
    });
    group.finish();
}

fn bench_format(c: &mut Criterion) {
    let ours = rhoella_bundle(SMALL_SOURCE);
    let theirs = fluent_bundle(SMALL_SOURCE);
    let args = fluent_args();

    let mut group = c.benchmark_group("head2head/format");
    for (label, id) in [
        ("variables", "greeting"),
        ("select", "pick"),
        ("term", "uses-term"),
        ("term-param", "uses-term-param"),
    ] {
        group.bench_function(format!("rhoella/{label}"), |b| {
            b.iter(|| {
                ours.format_with_args(black_box(id), black_box(RHOELLA_ARGS), None)
                    .expect("formats")
                    .expect("value")
            })
        });
        let pattern = theirs.get_message(id).expect("message").value().expect("value").clone();
        group.bench_function(format!("fluent-rs/{label}"), |b| {
            b.iter(|| {
                let mut errors = Vec::new();
                theirs.format_pattern(black_box(&pattern), Some(&args), &mut errors).into_owned()
            })
        });
    }
    group.finish();
}

fn bench_cold(c: &mut Criterion) {
    // Cold start: build the bundle from the whole file and format one
    // message — the work before the first string comes out.
    let mut group = c.benchmark_group("head2head/cold");
    group.bench_function("rhoella", |b| {
        b.iter(|| {
            let bundle = rhoella_bundle(SMALL_SOURCE);
            bundle
                .format_with_args("greeting", &[("who", "rhoella")], None)
                .expect("formats")
                .expect("value")
        })
    });
    group.bench_function("fluent-rs", |b| {
        b.iter(|| {
            let bundle = fluent_bundle(SMALL_SOURCE);
            let pattern = bundle.get_message("greeting").expect("message").value().expect("value").clone();
            let mut errors = Vec::new();
            bundle.format_pattern(&pattern, Some(&fluent_args()), &mut errors).into_owned()
        })
    });
    group.finish();
}

criterion_group!(benches, bench_parse, bench_format, bench_cold);

fn main() {
    // The plural select needs the sealed plural rules: the repository's
    // CLDR fixture (tests/cldr-data), the same package tests/cldr.rs reads.
    rhoella::load_cldr_data(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/cldr-data"))
        .expect("the CLDR fixture loads");
    engines_agree_on_the_corpus();
    benches();
}
