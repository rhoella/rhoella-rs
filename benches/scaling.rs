//! Scaling and throughput (rhoella-rs#176): how parse → bundle and
//! format-all grow with the corpus size, rhoella against fluent-rs 0.17
//! on the same sources (the head2head corpus, kept identical in
//! benches/head2head.rs, benches/cold.rs and tests/alloc_profile.rs).
//!
//! Two groups:
//!
//! - `scaling/parse` — parse → bundle at four corpus sizes: the
//!   8-entry small corpus (282 B) and the 200-message corpus generator
//!   at 200 / 2,000 / 20,000 units (15.9 KB / 171 KB / 1.83 MB). Each
//!   row declares `Throughput::Bytes` (bytes of `.ftl` source per
//!   iteration), so criterion reports MB/s and the site's SCALING block
//!   carries the per-row throughput; the linearity (time per byte)
//!   stays flat across two and a half orders of magnitude.
//! - `scaling/format-all` — format every message of the 200-message
//!   corpus (the 400 message definitions of 15.9 KB: `msg{i}` with
//!   `{ $arg{i} }` and a `{ msg{i}a }` reference, and the plain-text
//!   `msg{i}a`). The row declares `Throughput::Elements(400)`
//!   (messages formatted per iteration) — the indexed/materialized
//!   path's per-message cost. The identical-output precheck runs for
//!   every message before the group is measured.
//!
//! Criterion 0.5 carries one throughput quantity per benchmark row, so
//! parse rows declare bytes and the format-all row declares elements;
//! the SCALING block in `tools/bench_refresh.rb` derives both MB/s and
//! messages/s from the medians and the corpus sizes.
//!
//! Run time: criterion defaults for every row (100 samples, 3 s
//! warm-up, 5 s measurement). At the largest size a single iteration is
//! a few milliseconds, so criterion takes at most one iteration per
//! sample and the row costs about the warm-up plus measurement time
//! (~8 s per engine) — no sample-size tuning is needed; on the CI
//! runner criterion takes fewer than 100 samples for the 20,000 row and
//! says so ("unable to complete 100 samples in 5.0s … reduce sample
//! count to 70"). The whole bench adds about 100 s on the CI runner
//! (1 min 43 s on the PR run).
//!
//!   cargo bench --bench scaling

use criterion::{black_box, criterion_group, criterion_main, Criterion, Throughput};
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

/// The large corpus: `units` repetitions of the two-message shape
/// (`msg{i}` referencing `$arg{i}` and `msg{i}a`, `msg{i}a` plain
/// text) — the same generator as benches/head2head.rs.
fn large_source(units: usize) -> String {
    let mut out = String::with_capacity(units * 102);
    for i in 0..units {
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

fn bench_parse_scaling(c: &mut Criterion) {
    let corpora: [(&str, String); 4] = [
        ("small-8-messages", SMALL_SOURCE.to_string()),
        ("large-200-messages", large_source(200)),
        ("large-2000-messages", large_source(2_000)),
        ("large-20000-messages", large_source(20_000)),
    ];
    let mut group = c.benchmark_group("scaling/parse");
    for (label, source) in &corpora {
        group.throughput(Throughput::Bytes(source.len() as u64));
        group.bench_function(format!("rhoella/bundle/{label}"), |b| {
            b.iter(|| rhoella_bundle(black_box(source)))
        });
        group.bench_function(format!("fluent-rs/bundle/{label}"), |b| {
            b.iter(|| fluent_bundle(black_box(source)))
        });
    }
    group.finish();
}

fn bench_format_all(c: &mut Criterion) {
    let large = large_source(200);
    let ours = rhoella_bundle(&large);
    let theirs = fluent_bundle(&large);

    // The 400 message definitions of the 200-message corpus: msg{i} and
    // msg{i}a for i in 0..200. msg{i} formats the variable $arg{i} and
    // the message reference { msg{i}a }; msg{i}a is plain text with a
    // number. Every message is formatted with the one argument its pair
    // uses (arg{i} = "x"); the argument slices and patterns are built
    // before measurement, as in benches/head2head.rs.
    let ids: Vec<String> = (0..200)
        .flat_map(|i| [format!("msg{i}"), format!("msg{i}a")])
        .collect();
    let arg_names: Vec<String> = (0..200).map(|i| format!("arg{i}")).collect();
    let rhoella_args: Vec<(&str, &str)> = arg_names.iter().map(|n| (n.as_str(), "x")).collect();
    let patterns: Vec<_> = ids
        .iter()
        .map(|id| {
            theirs
                .get_message(id)
                .expect("message")
                .value()
                .expect("value")
                .clone()
        })
        .collect();
    let fluent_args: Vec<FluentArgs> = arg_names
        .iter()
        .map(|name| {
            let mut a = FluentArgs::new();
            a.set(name.as_str(), FluentValue::from("x"));
            a
        })
        .collect();

    // The identical-output precheck: both engines must agree on every
    // message of the corpus before any number is reported.
    for (idx, id) in ids.iter().enumerate() {
        let unit = idx / 2;
        let left = ours
            .format_with_args(id, &rhoella_args[unit..unit + 1], None)
            .expect("formats")
            .expect("value");
        let mut errors = Vec::new();
        let right = theirs
            .format_pattern(&patterns[idx], Some(&fluent_args[unit]), &mut errors)
            .into_owned();
        assert_eq!(left, right, "rhoella and fluent-rs disagree on {id}");
    }

    let mut group = c.benchmark_group("scaling/format-all");
    group.throughput(Throughput::Elements(ids.len() as u64));
    group.bench_function("rhoella/all-200-messages", |b| {
        b.iter(|| {
            for (idx, id) in ids.iter().enumerate() {
                let unit = idx / 2;
                black_box(
                    ours.format_with_args(black_box(id), &rhoella_args[unit..unit + 1], None)
                        .expect("formats")
                        .expect("value"),
                );
            }
        })
    });
    group.bench_function("fluent-rs/all-200-messages", |b| {
        b.iter(|| {
            for idx in 0..ids.len() {
                let unit = idx / 2;
                let mut errors = Vec::new();
                black_box(
                    theirs
                        .format_pattern(
                            black_box(&patterns[idx]),
                            Some(&fluent_args[unit]),
                            &mut errors,
                        )
                        .into_owned(),
                );
            }
        })
    });
    group.finish();
}

criterion_group!(benches, bench_parse_scaling, bench_format_all);
criterion_main!(benches);
