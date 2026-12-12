//! Criterion benches for the core's hot paths (rhoella/rhoella-rs#15):
//! parsing, formatting with variables and isolation, message references,
//! and the bounded resolution that stops a budget bomb. The CLDR surfaces
//! need the sealed data package and are not benched here yet.

use std::collections::HashMap;

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use rhoella::{format_with_options, parse};

const SMALL_SOURCE: &str = r#"
greeting = Hello, { $who }!
farewell = Goodbye, { $who }.
signed-off = Version { $version } signed off.
.term = A term
uses-term = { -term } in text
uses-term-param = { -term(param: "x") } in text
pick = { $count ->
    [one] One item
   *[other] { $count } items
}
escaped = A \{ literal \} brace.
"#;

fn large_source(messages: usize) -> String {
    let mut out = String::with_capacity(messages * 48);
    for i in 0..messages {
        out.push_str(&format!(
            "msg{i} = Message {i} with {{ $arg{i} }} and {{ msg{i}a }}.\nmsg{i}a = The annex of {i}.\n"
        ));
    }
    out
}

fn messages_of(source: &str) -> HashMap<String, rhoella::Message> {
    parse(source)
        .expect("bench source parses")
        .into_iter()
        .map(|m| (m.id.clone(), m))
        .collect()
}

fn bench_parse(c: &mut Criterion) {
    let large = large_source(200);
    let mut group = c.benchmark_group("parse");
    group.throughput(criterion::Throughput::Bytes(SMALL_SOURCE.len() as u64));
    group.bench_function("small", |b| {
        b.iter(|| parse(black_box(SMALL_SOURCE)).expect("parses"))
    });
    group.throughput(criterion::Throughput::Bytes(large.len() as u64));
    group.bench_function("large-400-messages", |b| {
        b.iter(|| parse(black_box(&large)).expect("parses"))
    });
    group.finish();
}

fn bench_format(c: &mut Criterion) {
    let messages = messages_of(SMALL_SOURCE);
    let mut vars = HashMap::new();
    vars.insert("who".to_string(), "rhoella".to_string());
    vars.insert("version".to_string(), "1.5".to_string());
    vars.insert("count".to_string(), "7".to_string());
    let mut group = c.benchmark_group("format");
    group.bench_function("variables", |b| {
        b.iter(|| {
            format_with_options(
                black_box("greeting"),
                black_box(&vars),
                black_box(&messages),
                "en-US",
                false,
            )
            .expect("formats")
        })
    });
    group.bench_function("isolating", |b| {
        b.iter(|| {
            format_with_options(
                black_box("greeting"),
                black_box(&vars),
                black_box(&messages),
                "en-US",
                true,
            )
            .expect("formats")
        })
    });
    group.bench_function("select", |b| {
        b.iter(|| {
            format_with_options(
                black_box("pick"),
                black_box(&vars),
                black_box(&messages),
                "en-US",
                false,
            )
            .expect("formats")
        })
    });
    group.finish();
}

fn bench_references(c: &mut Criterion) {
    let messages = messages_of(SMALL_SOURCE);
    c.bench_function("references", |b| {
        b.iter(|| {
            let mut out = Vec::new();
            for m in messages.values() {
                out.extend_from_slice(&m.references);
            }
            black_box(&out).len()
        })
    });
}

fn bench_budget_bomb(c: &mut Criterion) {
    // The billion-laughs shape (upstream behavior/bomb.yaml): a term chain
    // that doubles per level. The 1000-placeable budget clamps the
    // resolution with a ResolutionError; the bench measures that the clamp
    // itself stays cheap.
    let mut source = String::from("t0 = A\n");
    for i in 1..=10 {
        let prev = format!("t{}", i - 1);
        source.push_str(&format!("t{i} = {{ -{prev} }}{{ -{prev} }}\n"));
    }
    source.push_str("boom = { -t10 }\n");
    let messages = messages_of(&source);
    let vars = HashMap::new();
    c.bench_function("budget-bomb-clamped", |b| {
        b.iter(|| {
            let out = format_with_options(
                black_box("boom"),
                black_box(&vars),
                black_box(&messages),
                "en-US",
                false,
            );
            debug_assert!(out.is_err(), "the budget clamps the bomb");
            out
        })
    });
}

criterion_group!(
    benches,
    bench_parse,
    bench_format,
    bench_references,
    bench_budget_bomb
);
criterion_main!(benches);
