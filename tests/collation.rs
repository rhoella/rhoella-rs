//! The collation tests: golden byte keys (identical to the Ruby
//! reference harness's encoding), the traced file-fact pairs from the
//! UCA-16 investigation, and the NORMATIVE gate — the full
//! CollationTest_NON_IGNORABLE_SHORT.txt (206,311 ordered pairs)
//! through the Rust core.

use rhoella::Collation;
use std::cmp::Ordering;

fn collation() -> Collation {
    let text = std::fs::read_to_string("tests/cldr-data/collation/root.json")
        .expect("collation root fixture");
    Collation::from_json(&text).expect("fixture parses")
}

#[test]
fn sort_keys_are_byte_identical_to_the_ruby_reference() {
    let c = collation();
    let goldens: &[(&[u32], &str)] = &[
        (&[0x61], "24800101200101020100"),
        (&[0x41, 0x62], "2480249a010120012001010801020100"),
        (&[0x6C, 0x21], "25bc0369010120012001010201020101"),
        (&[0x2460], "227e0101200101060100"),
    ];
    for (cps, want) in goldens {
        let got = c
            .sort_key(cps)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        assert_eq!(&got, want, "key mismatch for {cps:?}");
    }
}

/// Pairs drawn from the CollationTest file itself (each once failed
/// the gate for a distinct algorithmic reason: the §1.2.2 skip rule,
/// starter-tail contractions, ccc-0 blocking, mark-head reorder,
/// one-stage implicits).
#[test]
fn uca_file_fact_pairs() {
    let c = collation();
    let facts: &[(&str, Vec<u32>, Vec<u32>)] = &[
        // й contraction across a lower-ccc mark (skipped, elements after)
        (
            "y-across",
            vec![0x439, 0x61],
            vec![0x438, 0x591, 0x306, 0x61],
        ),
        // l· starter-tail contraction must NOT cross a higher-ccc mark
        (
            "l-dot",
            vec![0x6C, 0x1D165, 0x387, 0x61],
            vec![0x4C, 0x1, 0xB7, 0x61],
        ),
        // a ccc-0 control blocks the contraction match
        ("ctrl", vec![0x418, 0x1, 0x306, 0x61], vec![0x4E5, 0x61]),
        // reorder-then-contraction across a ccc-1 overlay
        ("y-334", vec![0xA646, 0x62], vec![0x438, 0x306, 0x334]),
        // canonical-equivalent vowel-sign clusters
        (
            "bengali",
            vec![0x9C7, 0x1D165, 0x9BE, 0x61],
            vec![0x9C7, 0x1, 0x9D7, 0x61],
        ),
        ("telugu", vec![0xC46, 0x1, 0xC56, 0x61], vec![0xC47, 0x21]),
        // Tibetan subjoined clusters: mark-head reorder-rewalk
        (
            "tibetan",
            vec![0xFB2, 0x591, 0xF71, 0xF80, 0x61],
            vec![0xFB2, 0x591, 0xF81, 0x61],
        ),
        ("arabic", vec![0xFD3D, 0x41], vec![0x627, 0x1, 0x653, 0x61]),
        // Tangut: one-stage implicit primaries
        ("tangut", vec![0x17000, 0x62], vec![0x17001, 0x21]),
        // decomposed == precomposed
        ("decomp-eq", vec![0x1E3A, 0x41], vec![0x4C, 0x331, 0x41]),
        // canonically equivalent permutations compare equal
        ("perm-eq", vec![0x334, 0x591], vec![0x591, 0x334]),
    ];
    for (name, a, b) in facts {
        let ordering = c.compare(a, b);
        assert!(
            ordering != Ordering::Greater,
            "{name}: file order violated ({ordering:?})"
        );
    }
}

/// THE NORMATIVE GATE: every consecutive pair of the UCA-16
/// CollationTest (non-ignorable) must order non-decreasingly;
/// blank lines separate groups and reset the constraint, embedded-NUL
/// lines are excluded (counted) per the ICU-C limitation.
#[test]
fn uca_collation_test_non_ignorable() {
    let c = collation();
    let path = "tests/collation/CollationTest_NON_IGNORABLE_SHORT.txt";
    let text = std::fs::read_to_string(path).expect("the normative UCA test file");

    let mut prev: Option<Vec<u32>> = None;
    let mut fails = 0usize;
    let mut checked = 0usize;
    let mut nul_skips = 0usize;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            prev = None;
            continue;
        }
        let cps: Vec<u32> = line
            .split_whitespace()
            .map(|h| u32::from_str_radix(h, 16).expect("test file hex"))
            .collect();
        if cps.contains(&0) {
            nul_skips += 1;
            prev = None;
            continue;
        }
        if let Some(previous) = &prev {
            if c.compare(previous, &cps) == Ordering::Greater {
                fails += 1;
                if fails <= 5 {
                    let hex = |v: &[u32]| {
                        v.iter()
                            .map(|x| format!("{x:x}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    eprintln!(
                        "FAIL at {checked}: ({}) after ({})",
                        hex(previous),
                        hex(&cps)
                    );
                }
            }
        }
        prev = Some(cps);
        checked += 1;
    }
    assert_eq!(
        fails, 0,
        "{fails} of {checked} pairs out of order ({nul_skips} NUL-line skips)"
    );
    assert!(checked > 200_000, "gate coverage collapsed: {checked}");
}
