//! Criterion benches for the sealed CLDR layer (rhoella/rhoella#268):
//! the seal verification over the committed fixture tree and the
//! per-surface lookups (plural category, plural rules, number config,
//! unit vocabulary, date patterns, display names, collation sort keys,
//! locale keywords, emoji annotations).

use std::path::Path;

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use rhoella::cldr_data;
use rhoella::plural_category;

fn setup() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
}

fn bench_verify(c: &mut Criterion) {
    setup();
    let mut group = c.benchmark_group("cldr/verify");
    group.sample_size(10);
    // verify() parses-and-drops (rhoella-rs#112): every call reads and
    // re-parses every artifact, so this is the full sealing pass — the
    // old id measured the cached fast path and has no comparable
    // baseline.
    group.bench_function("seal-all-artifacts-fresh", |b| {
        b.iter(|| cldr_data::verify().expect("verifies"))
    });
    group.finish();
}

fn bench_surfaces(c: &mut Criterion) {
    setup();
    let mut group = c.benchmark_group("cldr/surface");
    group.bench_function("plural-category", |b| {
        b.iter(|| plural_category(black_box("3"), black_box("en"), "cardinal").expect("plural"))
    });
    group.bench_function("plural-rules", |b| {
        b.iter(|| cldr_data::plural_rules(black_box("ru"), "cardinal").expect("rules"))
    });
    group.bench_function("number-format", |b| {
        b.iter(|| cldr_data::number_format(black_box("de")).expect("format"))
    });
    group.bench_function("unit-name", |b| {
        b.iter(|| {
            cldr_data::unit_name(black_box("length-kilometer"), "en", "long").expect("unit")
        })
    });
    group.bench_function("unit-pattern", |b| {
        b.iter(|| {
            cldr_data::unit_pattern(black_box("length-kilometer"), black_box("3"), "en", "long")
                .expect("pattern")
        })
    });
    group.bench_function("date-pattern", |b| {
        b.iter(|| cldr_data::date_pattern(black_box("en"), "date", "long").expect("date"))
    });
    group.bench_function("display-name", |b| {
        b.iter(|| cldr_data::display_name(black_box("de"), "fr", "language").expect("name"))
    });
    group.bench_function("collation-sort-key", |b| {
        b.iter(|| cldr_data::collation_sort_key(black_box("Straße"), Some("de")).expect("key"))
    });
    group.bench_function("locale-keywords", |b| {
        b.iter(|| cldr_data::locale_keywords(black_box("de-u-co-phonebk")).expect("keywords"))
    });
    group.bench_function("emoji-annotation", |b| {
        b.iter(|| cldr_data::emoji_annotation(black_box("😀"), "en").expect("annotation"))
    });
    group.finish();
}

criterion_group!(benches, bench_verify, bench_surfaces);
criterion_main!(benches);
