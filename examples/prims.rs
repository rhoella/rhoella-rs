//! A tiny local probe for the CLDR primitives the four-way board
//! compares with ICU4X (`plural_category`, `number_function`, `list`,
//! `collation_compare`, and the case-mapping and segmentation surfaces
//! of rhoella-rs#174): min-of-rounds thread-CPU time per call.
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

    let case_upper =
        "The Quick Brown Fox Jumps Over the Lazy Dog; pack my box with five dozen liquor jugs.";
    measure("case_map upper (85 ASCII)", 20_000, 7, || {
        black_box(rhoella::case_map(black_box(case_upper), "en", "upper").expect("case"));
    });
    measure("case_map upper (istanbul, tr)", 20_000, 7, || {
        black_box(rhoella::case_map(black_box("istanbul"), "tr", "upper").expect("case"));
    });
    measure("case_map fold", 20_000, 7, || {
        black_box(
            rhoella::case_map(black_box("Straße, Fußgänger, İstanbul"), "en", "fold")
                .expect("case"),
        );
    });

    let grapheme_text = "a👍🏽b🇺🇸c 👨‍👩‍👧‍👦 é e\u{301} 한글 \r\n".repeat(8);
    measure("grapheme_boundaries", 5_000, 7, || {
        black_box(rhoella::grapheme_boundaries(black_box(grapheme_text.as_str()), None).expect("boundaries"));
    });
    let word_text = "Hello, world! It's 3,456 items — really? Yes; don't stop. ".repeat(4);
    measure("word_boundaries", 5_000, 7, || {
        black_box(rhoella::word_boundaries(black_box(word_text.as_str()), None).expect("boundaries"));
    });
    let sentence_text = "Hello world. This is a test! Is it? Yes it is. Mr. Smith agrees. ".repeat(3);
    measure("sentence_boundaries", 5_000, 7, || {
        black_box(rhoella::sentence_boundaries(black_box(sentence_text.as_str()), None).expect("boundaries"));
    });
}
