#![no_main]

//! The CST target (rhoella/rhoella-rs#120): arbitrary bytes through
//! `cst::parse`, `cst::print`, the reparse and the chunked
//! `CstStream` — the streaming reader must never diverge or panic on
//! any split.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(source) = std::str::from_utf8(data) else {
        return;
    };
    let entries = rhoella::cst::parse(source);
    let printed = rhoella::cst::print(&entries);
    let _ = rhoella::cst::parse(&printed);

    // Feed the source in varying chunk sizes through the streaming
    // reader; the emitted entry count must equal the whole-source parse.
    let mut stream = rhoella::cst::CstStream::new();
    let chars: Vec<char> = source.chars().collect();
    let mut emitted = 0usize;
    let mut at = 0usize;
    let mut step = 1usize;
    while at < chars.len() {
        let take = step.min(chars.len() - at);
        let chunk: String = chars[at..at + take].iter().collect();
        emitted += stream.feed(&chunk).len();
        at += take;
        step = if step == 5 { 1 } else { step + 1 };
    }
    emitted += stream.finish().len();
    assert_eq!(
        emitted,
        entries.len(),
        "the streamed entries equal the whole-source parse"
    );
});
