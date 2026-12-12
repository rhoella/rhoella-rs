// Scratch allocation profiler for parse() — not part of the API.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static SMALL: AtomicUsize = AtomicUsize::new(0);

struct Counting;
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(l.size(), Ordering::Relaxed);
        if l.size() <= 64 {
            SMALL.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(n, Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn main() {
    let mut paths: Vec<_> = std::fs::read_dir(std::env::args().nth(1).unwrap())
        .unwrap()
        .filter_map(|e| {
            let p = e.unwrap().path();
            (p.extension()?.to_str()? == "ftl").then_some(p)
        })
        .collect();
    paths.sort();
    let resource: String = paths
        .iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect::<Vec<_>>()
        .join("\n");

    for _ in 0..5 {
        let _ = rhoella::parse(&resource);
    }
    let iters: usize = 200;
    ALLOCS.store(0, Ordering::Relaxed);
    BYTES.store(0, Ordering::Relaxed);
    let t0 = std::time::Instant::now();
    let mut messages = 0;
    for _ in 0..iters {
        messages = rhoella::parse(&resource).unwrap().len();
    }
    let dt = t0.elapsed();
    // per-message probe
    ALLOCS.store(0, Ordering::Relaxed);
    let _ = rhoella::parse("greeting = Hello, { $name }.\n");
    let per_msg = ALLOCS.load(Ordering::Relaxed);
    ALLOCS.store(0, Ordering::Relaxed);
    let _ = rhoella::parse("plain = Just text here.\n");
    let per_plain = ALLOCS.load(Ordering::Relaxed);
    println!(
        "per message w/ placeable: {} allocs; plain text: {} allocs; <=64B share: {}/{}",
        per_msg,
        per_plain,
        SMALL.load(Ordering::Relaxed),
        ALLOCS.load(Ordering::Relaxed) + 200 * iters
    );
    println!(
        "parse: {:?}/iter  allocs/iter={}  bytes/iter={}  messages={}",
        dt / iters as u32,
        ALLOCS.load(Ordering::Relaxed) / iters,
        BYTES.load(Ordering::Relaxed) / iters,
        messages
    );
}
