//! The allocation / memory board as JSON (rhoella-rs#176): the same
//! counting-allocator profile as `tests/alloc_profile.rs`, written to
//! `alloc-report.json` for the bench job's artifact and the site.
//!
//!   cargo run --release --example alloc_report -- --out alloc-report.json
//!
//! Shape:
//!
//! ```json
//! { "iterations": 200,
//!   "rows": [ { "label": "bundle (8 messages)",
//!               "rhoella": { "allocs": 8.0, "reallocs": 1.0, "bytes": 1234.0 },
//!               "fluent":  { "allocs": 24.0, "reallocs": 2.0, "bytes": 5678.0 } }, … ],
//!   "breakdown": [ { "label": "new + locale",
//!                    "rhoella": { "allocs": …, "reallocs": …, "bytes": … } }, … ] }
//! ```
//!
//! Counts are per call, averaged over `iterations`. `rows` are the
//! comparable head-to-head rows (the 8-message bundle build, the
//! 200-message bundle build, the cold start and formatting one message
//! from a warm bundle) — the same corpus and phases as the test gate,
//! which keeps its assertions; `breakdown` is the rhoella-only phase
//! breakdown the test also prints.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use fluent::{FluentArgs, FluentBundle, FluentResource, FluentValue};
use serde_json::{json, Value};

static MEASURING: AtomicBool = AtomicBool::new(false);

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
    static BYTES: Cell<u64> = const { Cell::new(0) };
    static REALLOCS: Cell<u64> = const { Cell::new(0) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if MEASURING.load(Ordering::Relaxed) {
            let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
            let _ = BYTES.try_with(|c| c.set(c.get() + layout.size() as u64));
        }
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if MEASURING.load(Ordering::Relaxed) {
            let _ = REALLOCS.try_with(|c| c.set(c.get() + 1));
            let _ = BYTES.try_with(|c| c.set(c.get() + new_size as u64));
        }
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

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

/// The cold-start unit of benches/cold.rs: build the bundle and format
/// one message.
fn rhoella_cold(source: &str) -> String {
    let bundle = rhoella_bundle(source);
    bundle
        .format_with_args("greeting", &[("who", "rhoella")], None)
        .expect("formats")
        .expect("value")
}

fn fluent_cold(source: &str) -> String {
    let bundle = fluent_bundle(source);
    let pattern = bundle
        .get_message("greeting")
        .expect("message")
        .value()
        .expect("value")
        .clone();
    let mut args = FluentArgs::new();
    args.set("who", FluentValue::from("rhoella"));
    let mut errors = Vec::new();
    bundle
        .format_pattern(&pattern, Some(&args), &mut errors)
        .into_owned()
}

const ITERATIONS: u64 = 200;

fn reset() {
    let _ = ALLOCS.try_with(|c| c.set(0));
    let _ = BYTES.try_with(|c| c.set(0));
    let _ = REALLOCS.try_with(|c| c.set(0));
}

/// (allocs, reallocs, bytes) per call, averaged over ITERATIONS.
fn measure<T>(mut f: impl FnMut() -> T) -> (f64, f64, f64) {
    let _ = f();
    reset();
    MEASURING.store(true, Ordering::SeqCst);
    for _ in 0..ITERATIONS {
        std::hint::black_box(f());
    }
    MEASURING.store(false, Ordering::SeqCst);
    let allocs = ALLOCS.try_with(|c| c.get()).unwrap_or(0) as f64 / ITERATIONS as f64;
    let reallocs = REALLOCS.try_with(|c| c.get()).unwrap_or(0) as f64 / ITERATIONS as f64;
    let bytes = BYTES.try_with(|c| c.get()).unwrap_or(0) as f64 / ITERATIONS as f64;
    (allocs, reallocs, bytes)
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn profile_json((allocs, reallocs, bytes): (f64, f64, f64)) -> Value {
    json!({
        "allocs": round1(allocs),
        "reallocs": round1(reallocs),
        "bytes": round1(bytes),
    })
}

fn main() {
    let mut out = String::from("alloc-report.json");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = args.next().expect("--out needs a path"),
            other => {
                eprintln!("usage: alloc_report [--out PATH] (unexpected {other:?})");
                std::process::exit(2);
            }
        }
    }

    let large = large_source(200);
    let mut rows: Vec<Value> = Vec::new();
    let mut row = |label: &str, ours: (f64, f64, f64), theirs: (f64, f64, f64)| {
        println!(
            "{label:<30} rhoella    allocs {:6.1}  reallocs {:5.1}  bytes {:9.0}",
            ours.0, ours.1, ours.2
        );
        println!(
            "{label:<30} fluent-rs  allocs {:6.1}  reallocs {:5.1}  bytes {:9.0}",
            theirs.0, theirs.1, theirs.2
        );
        rows.push(json!({
            "label": label,
            "rhoella": profile_json(ours),
            "fluent": profile_json(theirs),
        }));
    };

    row(
        "bundle (8 messages)",
        measure(|| rhoella_bundle(SMALL_SOURCE)),
        measure(|| fluent_bundle(SMALL_SOURCE)),
    );
    row(
        "bundle (200 messages)",
        measure(|| rhoella_bundle(&large)),
        measure(|| fluent_bundle(&large)),
    );
    row(
        "cold start (8 messages)",
        measure(|| rhoella_cold(SMALL_SOURCE)),
        measure(|| fluent_cold(SMALL_SOURCE)),
    );

    // Formatting one message from an already-built bundle: the warm
    // format row (rhoella's indexed path once the first format has
    // folded the linear store).
    let ours = rhoella_bundle(SMALL_SOURCE);
    let theirs = fluent_bundle(SMALL_SOURCE);
    let pattern = theirs
        .get_message("greeting")
        .expect("message")
        .value()
        .expect("value")
        .clone();
    let mut fargs = FluentArgs::new();
    fargs.set("who", FluentValue::from("rhoella"));
    row(
        "format one message",
        measure(|| {
            ours.format_with_args("greeting", &[("who", "rhoella")], None)
                .expect("formats")
                .expect("value")
        }),
        measure(|| {
            let mut errors = Vec::new();
            theirs
                .format_pattern(&pattern, Some(&fargs), &mut errors)
                .into_owned()
        }),
    );

    // The phases of the 8-message bundle build and the resource add: the
    // breakdown the allocation-diet work (rhoella-rs#163) reads.
    let mut breakdown: Vec<Value> = Vec::new();
    let mut phase = |label: &str, profile: (f64, f64, f64)| {
        println!(
            "{label:<30} rhoella    allocs {:6.1}  reallocs {:5.1}  bytes {:9.0}",
            profile.0, profile.1, profile.2
        );
        breakdown.push(json!({ "label": label, "rhoella": profile_json(profile) }));
    };
    phase(
        "new + locale",
        measure(|| {
            let mut bundle = rhoella::Bundle::new();
            bundle.set_locale("en-US");
            bundle.set_isolating(false);
            bundle
        }),
    );
    phase(
        "+ add_resource (8 messages)",
        measure(|| {
            let mut bundle = rhoella::Bundle::new();
            bundle.set_locale("en-US");
            bundle.set_isolating(false);
            bundle.add_resource(SMALL_SOURCE).expect("adds");
            bundle
        }),
    );
    phase(
        "+ add_resource (200 messages)",
        measure(|| {
            let mut bundle = rhoella::Bundle::new();
            bundle.set_locale("en-US");
            bundle.set_isolating(false);
            bundle.add_resource(&large).expect("adds");
            bundle
        }),
    );

    let report = json!({
        "iterations": ITERATIONS,
        "rows": rows,
        "breakdown": breakdown,
    });
    let text = serde_json::to_string_pretty(&report).expect("the report serializes");
    std::fs::write(&out, text + "\n").expect("the report writes");
    println!("# written to {out}");
}
