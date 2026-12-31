//! The cold-start allocation profile (rhoella-rs#113): a counting
//! global allocator around the head-to-head bench's two bundle builds
//! (benches/head2head.rs) — how many allocations (and bytes) the
//! 8-message and 200-message bundles cost against fluent-rs.
//!
//!   cargo test --test alloc_profile -- --nocapture

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use fluent::{FluentBundle, FluentResource};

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
    let mut args = fluent::FluentArgs::new();
    args.set("who", fluent::FluentValue::from("rhoella"));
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

#[test]
fn the_bundle_build_allocation_profile() {
    let large = large_source(200);
    let row = |label: &str, source: &str| {
        let (a, r, b) = measure(|| rhoella_bundle(source));
        println!("{label:<26} rhoella    allocs {a:6.1}  reallocs {r:5.1}  bytes {b:9.0}");
        let (a, r, b) = measure(|| fluent_bundle(source));
        println!("{label:<26} fluent-rs  allocs {a:6.1}  reallocs {r:5.1}  bytes {b:9.0}");
        (a, b)
    };
    let (small, small_fluent) = row("bundle (8 messages)", SMALL_SOURCE);
    let (large_allocs, large_fluent) = row("bundle (200 messages)", &large);

    let (cold_a, r, b) = measure(|| rhoella_cold(SMALL_SOURCE));
    println!("{:<26} rhoella    allocs {cold_a:6.1}  reallocs {r:5.1}  bytes {b:9.0}", "cold start (8 messages)");
    let (cold_fluent, r, b) = measure(|| fluent_cold(SMALL_SOURCE));
    println!("{:<26} fluent-rs  allocs {cold_fluent:6.1}  reallocs {r:5.1}  bytes {b:9.0}", "cold start (8 messages)");

    // The breakdown of the small bundle build (the phases a host runs):
    let (a, r, b) = measure(|| {
        let mut bundle = rhoella::Bundle::new();
        bundle.set_locale("en-US");
        bundle.set_isolating(false);
        bundle
    });
    println!("{:<26} rhoella    allocs {a:6.1}  reallocs {r:5.1}  bytes {b:9.0}", "new + locale");
    let (a, r, b) = measure(|| {
        let mut bundle = rhoella::Bundle::new();
        bundle.set_locale("en-US");
        bundle.set_isolating(false);
        bundle.add_resource(SMALL_SOURCE).expect("adds");
        bundle
    });
    println!("{:<26} rhoella    allocs {a:6.1}  reallocs {r:5.1}  bytes {b:9.0}", "+ add_resource (8 msg)");
    let (a, r, b) = measure(|| {
        let mut bundle = rhoella::Bundle::new();
        bundle.set_locale("en-US");
        bundle.set_isolating(false);
        bundle.add_resource(&large).expect("adds");
        bundle
    });
    println!("{:<26} rhoella    allocs {a:6.1}  reallocs {r:5.1}  bytes {b:9.0}", "+ add_resource (200 msg)");

    // The diet's guard: the bundle build and the cold start allocate no
    // more than fluent-rs on the bench corpus (rhoella-rs#113).
    assert!(small <= small_fluent, "8-message bundle: {small} > {small_fluent}");
    assert!(large_allocs <= large_fluent, "200-message bundle: {large_allocs} > {large_fluent}");
    assert!(cold_a <= cold_fluent, "cold start: {cold_a} > {cold_fluent}");
    assert!(small_fluent > 0.0 && large_fluent > 0.0 && cold_fluent > 0.0);
}
