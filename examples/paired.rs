//! The paired cross-engine gate (rhoella-rs#124): rhoella against
//! fluent-rs 0.17 on the head-to-head rows, measured **interleaved in
//! one process** instead of as two separate criterion runs.
//!
//! Why paired: criterion measures each engine in its own benchmark
//! run, so a runner whose frequency or contention drifts between the
//! two runs flips ties (a row that reads 0.94x on one gate run read
//! 1.00x on the next, same code). Here every round runs one batch per
//! engine back to back (alternating who goes first) and the estimate
//! is the fastest batch per engine — drift and contention hit both
//! engines alike. The time is THREAD CPU TIME (clock_gettime
//! CLOCK_THREAD_CPUTIME_ID), so a preempted runner does not add wait
//! time to a batch.
//!
//! The gate: fail when rhoella is slower than fluent-rs beyond the
//! tie band. The nanosecond rows use `--tolerance` (default 1.02 = 2%,
//! the runner-noise band on the 30-70 ns rows); the two microsecond
//! rows (parse→bundle 8 msgs, cold start) carry a 5% band — on shared
//! GitHub runners the paired ratio of the same code read 0.86x on one
//! run and 1.04-1.05x on another (a single page fault or cache miss
//! moves a 2 µs batch by more than 2%). The exact ratios are always
//! printed. Before any number is reported the engines must produce
//! identical strings for every corpus message (the same precheck as
//! benches/head2head.rs).
//!
//! Steadiness: every row runs `--rounds` (default 15) interleaved
//! batches per engine (the µs rows run longer batches so a batch's
//! start-up transient is amortized). A row that lands beyond its tie
//! band is measured AGAIN with three times the batches before it can
//! fail — one noisy batch sequence cannot fail the gate, a real
//! regression still does. The printed numbers for a re-measured row
//! are the re-measured ones.
//!
//!   cargo run --profile bench --example paired -- --check
//!   cargo run --profile bench --example paired -- --check --json paired.json
//!
//! `--json PATH` writes the run as a JSON document (rhoella-rs#176): the
//! tolerance, the rounds, whether the gate passed, and per row the two
//! estimates (ns, thread CPU time), the ratio, the tie band, how many
//! batches were run and whether the row was re-measured. The document is
//! written before the gate exits, so a failing run still leaves its
//! evidence; the `bench` job uploads it as the `paired-<event>.json`
//! artifact.
//!
//! The site's published numbers still come from the criterion benches
//! (benches/head2head.rs, benches/cold.rs, refreshed through
//! tools/bench_refresh.rb); this gate only enforces the cross-engine
//! bar.

use std::hint::black_box;

use fluent::{FluentArgs, FluentBundle, FluentResource, FluentValue};

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

extern "C" {
    fn clock_gettime(clk_id: i32, tp: *mut Timespec) -> i32;
}

/// `CLOCK_THREAD_CPUTIME_ID`: Linux 3, macOS 16.
#[cfg(target_os = "macos")]
const CLOCK_THREAD_CPUTIME_ID: i32 = 16;
#[cfg(not(target_os = "macos"))]
const CLOCK_THREAD_CPUTIME_ID: i32 = 3;

/// CPU time spent by this thread, in nanoseconds.
fn thread_cpu_ns() -> u64 {
    let mut ts = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let rc = unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    debug_assert_eq!(rc, 0, "clock_gettime failed");
    (ts.tv_sec as u64) * 1_000_000_000 + ts.tv_nsec as u64
}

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

const MESSAGES: [&str; 6] = [
    "greeting",
    "farewell",
    "signed-off",
    "uses-term",
    "uses-term-param",
    "pick",
];

const RHOELLA_ARGS: &[(&str, &str)] = &[("who", "rhoella"), ("version", "1.5"), ("count", "7")];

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

fn fluent_args() -> FluentArgs<'static> {
    let mut args = FluentArgs::new();
    args.set("who", FluentValue::from("rhoella"));
    args.set("version", FluentValue::from("1.5"));
    args.set("count", FluentValue::from(7));
    args
}

fn fluent_format(bundle: &FluentBundle<FluentResource>, id: &str, args: &FluentArgs) -> String {
    let pattern = bundle
        .get_message(id)
        .expect("message")
        .value()
        .expect("value");
    let mut errors = Vec::new();
    bundle
        .format_pattern(pattern, Some(args), &mut errors)
        .into_owned()
}

/// One batch: `iters` iterations of `f`, reported as ns per iteration
/// of thread CPU time.
fn batch(iters: u64, f: &mut impl FnMut()) -> f64 {
    let start = thread_cpu_ns();
    for _ in 0..iters {
        f();
    }
    (thread_cpu_ns() - start) as f64 / iters as f64
}

/// Interleaved measurement: every round runs one batch of `a` then one
/// of `b` (alternating which goes first); the fastest batch per engine
/// is its estimate.
fn duel(
    iters: u64,
    rounds: u32,
    mut a: impl FnMut(),
    mut b: impl FnMut(),
) -> (f64, f64) {
    for _ in 0..iters.min(500) {
        a();
        b();
    }
    let mut best_a = f64::MAX;
    let mut best_b = f64::MAX;
    for round in 0..rounds {
        if round % 2 == 0 {
            best_a = best_a.min(batch(iters, &mut a));
            best_b = best_b.min(batch(iters, &mut b));
        } else {
            best_b = best_b.min(batch(iters, &mut b));
            best_a = best_a.min(batch(iters, &mut a));
        }
    }
    (best_a, best_b)
}

/// Both engines must agree on the corpus before any number means
/// anything (the head2head bench's precheck).
fn engines_agree_on_the_corpus(ours: &rhoella::Bundle, theirs: &FluentBundle<FluentResource>) {
    let args = fluent_args();
    for id in MESSAGES {
        let left = ours
            .format_with_args(id, RHOELLA_ARGS, None)
            .expect("formats")
            .expect("value");
        let right = fluent_format(theirs, id, &args);
        assert_eq!(left, right, "rhoella and fluent-rs disagree on {id}");
    }
}

struct Row {
    label: &'static str,
    rhoella: f64,
    fluent: f64,
    batches: u32,
}

/// The tie band carried by the microsecond rows (parse→bundle 8 msgs,
/// cold start): on shared CI runners the paired ratio of the same code
/// read 0.86x on one run and 1.05x on another — a 2 µs batch moves by
/// more than 2% on a single page fault or cache miss. The nanosecond
/// rows keep the tighter `--tolerance` band.
const MICRO_ROW_TOLERANCE: f64 = 1.05;

/// A row's tie band: the microsecond rows take the wider of
/// `--tolerance` and [`MICRO_ROW_TOLERANCE`].
fn row_tolerance(fluent_ns: f64, tolerance: f64) -> f64 {
    if fluent_ns >= 1_000.0 {
        tolerance.max(MICRO_ROW_TOLERANCE)
    } else {
        tolerance
    }
}

/// One row's measurement closures, kept so a borderline row can be
/// re-measured with more batches before it fails the gate.
struct RowSpec<'a> {
    label: &'static str,
    iters: u64,
    a: Box<dyn FnMut() + 'a>,
    b: Box<dyn FnMut() + 'a>,
}

fn fmt_ns(ns: f64) -> String {
    if ns >= 1_000_000.0 {
        format!("{:.2} ms", ns / 1_000_000.0)
    } else if ns >= 1_000.0 {
        let us = ns / 1_000.0;
        if us >= 100.0 {
            format!("{us:.0} µs")
        } else {
            format!("{us:.2} µs")
        }
    } else {
        format!("{ns:.1} ns")
    }
}

/// Round a float to three decimals for the JSON report (the printed
/// numbers carry the same precision).
fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// The paired-gate report (`--json PATH`, rhoella-rs#176).
fn json_report(
    rows: &[Row],
    tolerance: f64,
    rounds: u32,
    retry_rounds: u32,
    check: bool,
    failed: &[String],
) -> serde_json::Value {
    let rows_json: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| {
            let ratio = row.rhoella / row.fluent;
            let band = row_tolerance(row.fluent, tolerance);
            serde_json::json!({
                "label": row.label,
                "rhoella_ns": round3(row.rhoella),
                "fluent_ns": round3(row.fluent),
                "ratio": round3(ratio),
                "band": round3(band),
                "batches": row.batches,
                "re_measured": row.batches != rounds,
                "passed": ratio <= band,
            })
        })
        .collect();
    serde_json::json!({
        "tolerance": tolerance,
        "micro_row_tolerance": round3(tolerance.max(MICRO_ROW_TOLERANCE)),
        "rounds": rounds,
        "retry_rounds": retry_rounds,
        "check": check,
        "passed": failed.is_empty(),
        "rows": rows_json,
    })
}

fn main() {
    let mut check = false;
    let mut tolerance = 1.02_f64;
    let mut rounds = 15_u32;
    let mut json_out: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--tolerance" => {
                tolerance = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("--tolerance needs a number (e.g. 1.02)");
            }
            "--rounds" => {
                rounds = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("--rounds needs an integer");
            }
            "--json" => {
                json_out = Some(args.next().expect("--json needs a path"));
            }
            other => {
                eprintln!(
                    "usage: paired [--check] [--tolerance RATIO] [--rounds N] [--json PATH] (unexpected {other:?})"
                );
                std::process::exit(2);
            }
        }
    }

    rhoella::load_cldr_data(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cldr-data"
    ))
    .expect("the CLDR fixture loads");
    let large = large_source(LARGE_MESSAGES);
    let ours = rhoella_bundle(SMALL_SOURCE);
    let theirs = fluent_bundle(SMALL_SOURCE);
    engines_agree_on_the_corpus(&ours, &theirs);

    let mut specs: Vec<RowSpec> = Vec::new();

    // parse → bundle
    specs.push(RowSpec {
        label: "parse → bundle — 8 messages (282 B)",
        iters: 150_000,
        a: Box::new(|| {
            black_box(rhoella_bundle(black_box(SMALL_SOURCE)));
        }),
        b: Box::new(|| {
            black_box(fluent_bundle(black_box(SMALL_SOURCE)));
        }),
    });
    specs.push(RowSpec {
        label: "parse → bundle — 200 messages (15.9 KB)",
        iters: 300,
        a: Box::new(|| {
            black_box(rhoella_bundle(black_box(&large)));
        }),
        b: Box::new(|| {
            black_box(fluent_bundle(black_box(&large)));
        }),
    });

    // format rows
    for (label, id, iters) in [
        ("format — variables: Hello, { $who }!", "greeting", 200_000_u64),
        ("format — plural select", "pick", 50_000),
        ("format — term reference: { -term }", "uses-term", 200_000),
        (
            "format — term with an argument: { -term(param: \"x\") }",
            "uses-term-param",
            100_000,
        ),
    ] {
        let pattern = theirs
            .get_message(id)
            .expect("message")
            .value()
            .expect("value")
            .clone();
        let args = fluent_args();
        let theirs_ref = &theirs;
        specs.push(RowSpec {
            label,
            iters,
            a: Box::new(|| {
                black_box(
                    ours.format_with_args(black_box(id), black_box(RHOELLA_ARGS), None)
                        .expect("formats")
                        .expect("value"),
                );
            }),
            b: Box::new(move || {
                let mut errors = Vec::new();
                black_box(
                    theirs_ref
                        .format_pattern(black_box(&pattern), Some(&args), &mut errors)
                        .into_owned(),
                );
            }),
        });
    }

    // cold start: build the bundle and format one message
    specs.push(RowSpec {
        label: "cold start — parse the file + format one message",
        iters: 80_000,
        a: Box::new(|| {
            let bundle = rhoella_bundle(SMALL_SOURCE);
            black_box(
                bundle
                    .format_with_args("greeting", &[("who", "rhoella")], None)
                    .expect("formats")
                    .expect("value"),
            );
        }),
        b: Box::new(|| {
            let bundle = fluent_bundle(SMALL_SOURCE);
            let pattern = bundle
                .get_message("greeting")
                .expect("message")
                .value()
                .expect("value")
                .clone();
            let mut args = FluentArgs::new();
            args.set("who", FluentValue::from("rhoella"));
            let mut errors = Vec::new();
            black_box(
                bundle
                    .format_pattern(&pattern, Some(&args), &mut errors)
                    .into_owned(),
            );
        }),
    });

    let mut rows: Vec<Row> = Vec::new();
    for spec in specs.iter_mut() {
        let (a, b) = duel(spec.iters, rounds, &mut *spec.a, &mut *spec.b);
        rows.push(Row {
            label: spec.label,
            rhoella: a,
            fluent: b,
            batches: rounds,
        });
    }

    // A row beyond its tie band is measured again with three times the
    // batches before it can fail: runner noise on one batch sequence
    // does not fail the gate, a real regression survives the retry.
    let retry_rounds = rounds.saturating_mul(3).max(rounds + 1);
    for (spec, row) in specs.iter_mut().zip(rows.iter_mut()) {
        if row.rhoella / row.fluent > row_tolerance(row.fluent, tolerance) {
            let (a, b) = duel(spec.iters, retry_rounds, &mut *spec.a, &mut *spec.b);
            row.rhoella = a;
            row.fluent = b;
            row.batches = retry_rounds;
        }
    }

    println!(
        "paired cross-engine gate — min thread-CPU time of {} interleaved batches per engine (a borderline row is re-measured with {}); ratio = rhoella / fluent-rs; tie band {:.2}x (µs rows {:.2}x)",
        rounds, retry_rounds, tolerance, tolerance.max(MICRO_ROW_TOLERANCE)
    );
    let mut failed = Vec::new();
    for row in &rows {
        let ratio = row.rhoella / row.fluent;
        let band = row_tolerance(row.fluent, tolerance);
        let state = if ratio <= band { "ok  " } else { "FAIL" };
        let retried = if row.batches == rounds {
            String::new()
        } else {
            format!("  (re-measured: {} batches)", row.batches)
        };
        println!(
            "{state} {:<52} rhoella {:>10}  fluent-rs {:>10}  ratio {:.2}x  band {:.2}x{retried}",
            row.label,
            fmt_ns(row.rhoella),
            fmt_ns(row.fluent),
            ratio,
            band
        );
        if ratio > band {
            failed.push(format!("{} (ratio {:.2}x)", row.label, ratio));
        }
    }
    if let Some(path) = &json_out {
        let report = json_report(&rows, tolerance, rounds, retry_rounds, check, &failed);
        let text = serde_json::to_string_pretty(&report).expect("the paired report serializes");
        std::fs::write(path, text + "\n").expect("the paired report writes");
        println!("paired report written to {path}");
    }
    if check && !failed.is_empty() {
        eprintln!(
            "cross-engine gate FAILED — rhoella is slower than fluent-rs beyond the tie band on: {}",
            failed.join("; ")
        );
        std::process::exit(1);
    }
    println!(
        "cross-engine gate: rhoella <= fluent-rs (tie band {:.2}x; µs rows {:.2}x) on all {} rows",
        tolerance,
        tolerance.max(MICRO_ROW_TOLERANCE),
        rows.len()
    );
}
