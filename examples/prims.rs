//! A tiny local probe for the four CLDR primitives the four-way board
//! compares with ICU4X (`plural_category`, `number_function`, `list`,
//! `collation_compare`): min-of-rounds thread-CPU time per call.
//!
//!   cargo run --release --example prims

use std::collections::HashMap;
use std::hint::black_box;

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

extern "C" {
    fn clock_gettime(clk_id: i32, tp: *mut Timespec) -> i32;
}

#[cfg(target_os = "macos")]
const CLOCK_THREAD_CPUTIME_ID: i32 = 16;
#[cfg(not(target_os = "macos"))]
const CLOCK_THREAD_CPUTIME_ID: i32 = 3;

fn thread_cpu_ns() -> u64 {
    let mut ts = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let rc = unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    debug_assert_eq!(rc, 0);
    (ts.tv_sec as u64) * 1_000_000_000 + ts.tv_nsec as u64
}

fn measure(name: &str, iters: u64, rounds: u32, mut f: impl FnMut()) {
    for _ in 0..iters.min(1000) {
        f();
    }
    let mut best = f64::MAX;
    for _ in 0..rounds {
        let start = thread_cpu_ns();
        for _ in 0..iters {
            f();
        }
        let ns = (thread_cpu_ns() - start) as f64 / iters as f64;
        best = best.min(ns);
    }
    println!("{name:<28} {best:>8.1} ns");
}

fn main() {
    rhoella::load_cldr_data(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cldr-data"
    ))
    .expect("the CLDR fixture loads");

    measure("plural_category", 20_000, 7, || {
        black_box(
            rhoella::plural_category(black_box("1"), black_box("en"), "cardinal")
                .expect("category"),
        );
    });

    let named: HashMap<String, String> = HashMap::new();
    let positional = vec!["1234567.89".to_string()];
    measure("number_function", 10_000, 7, || {
        black_box(rhoella::number_function(black_box(&positional), &named).expect("number"));
    });

    let items = ["a", "b", "c"];
    measure("list", 10_000, 7, || {
        black_box(rhoella::cldr_data::list(black_box(&items), "en", "and", "standard").expect("list"));
    });

    measure("collation_compare", 3_000, 7, || {
        black_box(
            rhoella::cldr_data::collation_compare(black_box("résumé"), black_box("resume"), Some("en"))
                .expect("compare"),
        );
    });
}
