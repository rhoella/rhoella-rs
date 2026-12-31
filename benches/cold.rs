//! Cold-start breakdown (rhoella-rs#103): where the bundle-build and the
//! first-format time go, side by side with fluent-rs.
//!
//! `bundle` is the parse (`Bundle::new` + `set_locale` + `add_resource`
//! for rhoella; `FluentResource::try_new` + `FluentBundle::new` +
//! `add_resource` for fluent-rs). `bundle+format` adds the first format
//! of one message — for rhoella that is the lazy Linear→Indexed fold
//! (span messages materialize into the owned `Message` tree) plus the
//! format; for fluent-rs the message lookup plus `format_pattern`.
//! `warm-format` is a format on the already-built bundle. `parse` is
//! rhoella's public span parse with full materialization.
//!
//!   cargo bench --bench cold

use criterion::{black_box, criterion_group, Criterion};
use fluent::{FluentBundle, FluentResource};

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

fn bench_cold_breakdown(c: &mut Criterion) {
    let mut group = c.benchmark_group("cold");
    group.bench_function("rhoella/parse", |b| {
        b.iter(|| rhoella::parse(black_box(SMALL_SOURCE)).expect("parses"))
    });
    group.bench_function("rhoella/bundle", |b| b.iter(|| rhoella_bundle(black_box(SMALL_SOURCE))));
    group.bench_function("fluent-rs/bundle", |b| {
        b.iter(|| fluent_bundle(black_box(SMALL_SOURCE)))
    });
    let ours = rhoella_bundle(SMALL_SOURCE);
    let args: &[(&str, &str)] = &[("who", "rhoella")];
    group.bench_function("rhoella/warm-format", |b| {
        b.iter(|| {
            ours.format_with_args(black_box("greeting"), black_box(args), None)
                .expect("formats")
                .expect("value")
        })
    });
    let theirs = fluent_bundle(SMALL_SOURCE);
    let pattern = theirs.get_message("greeting").unwrap().value().unwrap().clone();
    let fluent_args = {
        let mut a = fluent::FluentArgs::new();
        a.set("who", fluent::FluentValue::from("rhoella"));
        a
    };
    group.bench_function("fluent-rs/warm-format", |b| {
        b.iter(|| {
            let mut errors = Vec::new();
            theirs
                .format_pattern(black_box(&pattern), Some(&fluent_args), &mut errors)
                .into_owned()
        })
    });
    group.bench_function("rhoella/bundle+format", |b| {
        b.iter(|| {
            let bundle = rhoella_bundle(SMALL_SOURCE);
            bundle
                .format_with_args("greeting", args, None)
                .expect("formats")
                .expect("value")
        })
    });
    group.bench_function("fluent-rs/bundle+format", |b| {
        b.iter(|| {
            let bundle = fluent_bundle(SMALL_SOURCE);
            let message = bundle.get_message("greeting").unwrap().value().unwrap().clone();
            let mut errors = Vec::new();
            bundle.format_pattern(&message, Some(&fluent_args), &mut errors).into_owned()
        })
    });
    group.finish();
}

criterion_group!(benches, bench_cold_breakdown);
criterion::criterion_main!(benches);
