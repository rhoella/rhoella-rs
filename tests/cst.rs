//! The CST / streaming oracle (rhoella/rhoella#271): the concrete
//! syntax tree of the 39 upstream parser fixtures (spans, ids,
//! attribute spans), the chunked streaming runs and the span-carrying
//! diagnostics — replayed against `tests/cst-oracle.json`, generated
//! by the Ruby reference (tools/cst_oracle.rb).

use rhoella::cst;
use serde_json::Value;

#[test]
fn cst_oracle_matches_the_ruby_reference() {
    let oracle: Value = serde_json::from_str(
        &std::fs::read_to_string("tests/cst-oracle.json").expect("oracle fixture"),
    )
    .expect("oracle parses");

    let mut checked = 0usize;
    for case in oracle["fixtures"].as_array().expect("fixtures") {
        let name = case["name"].as_str().expect("name");
        let source = case["source"].as_str().expect("source");
        let entries = cst::parse(source);
        let got = serde_json::to_value(&entries).expect("entries serialize");
        assert_eq!(got, case["entries"], "{name}: entries");
        // contiguous coverage
        let mut pos = 0u32;
        for entry in &entries {
            assert_eq!(entry.span[0], pos, "{name}: gap before {}", entry.kind);
            pos = entry.span[1];
        }
        assert_eq!(pos as usize, source.chars().count(), "{name}: tail");
        let printed = cst::print(&entries);
        assert_eq!(printed, source, "{name}: print round-trip");
        assert_eq!(cst::parse(&printed), entries, "{name}: reparse");
        checked += 1;
    }

    let mut checked_stream = 0usize;
    for case in oracle["stream"].as_array().expect("stream") {
        let name = case["name"].as_str().expect("name");
        let source = case["source"].as_str().expect("source");
        let chunks = case["chunks"].as_array().expect("chunks");
        let counts = case["counts"].as_array().expect("counts");
        let mut stream = cst::CstStream::new();
        let mut emitted: Vec<cst::CstEntry> = Vec::new();
        for (chunk, count) in chunks.iter().zip(counts.iter()) {
            let newly = stream.feed(chunk.as_str().expect("chunk"));
            assert_eq!(newly.len() as u64, count.as_u64().expect("count"), "{name}: chunk count");
            emitted.extend(newly);
        }
        let tail = stream.finish();
        assert_eq!(
            tail.len() as u64,
            case["finish"].as_u64().expect("finish"),
            "{name}: finish count"
        );
        emitted.extend(tail);
        assert_eq!(
            serde_json::to_value(&emitted).expect("serialize"),
            serde_json::to_value(cst::parse(source)).expect("serialize"),
            "{name}: streamed entries equal the whole-source parse"
        );
        checked_stream += 1;
    }

    let mut checked_diag = 0usize;
    for case in oracle["diagnostics"].as_array().expect("diagnostics") {
        let name = case["name"].as_str().expect("name");
        let source = case["source"].as_str().expect("source");
        let got = serde_json::to_value(cst::diagnostics(source)).expect("serialize");
        assert_eq!(got, case["want"], "{name}: diagnostics");
        checked_diag += 1;
    }

    assert!(checked >= 39);
    assert!(checked_stream > 0);
    assert!(checked_diag > 0);
    println!(
        "rust cst: {checked} fixtures, {checked_stream} stream cases, {checked_diag} diagnostics match"
    );
}
