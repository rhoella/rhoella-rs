//! The number profile vector corpus + property sweep (rhoella#32):
//! the audited goldens and SPEC §6 properties, byte-identical to the
//! ruby engine suite — the Rust core IS the engine the bindings call.
//! The surface is deprecated (rhoella#36) and these vectors retire with it.
#![allow(deprecated)]

use rhoella::{render_number, set_profiles_data_dir};
use std::path::Path;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/profiles-data");

fn render(value: &str, profile: &str, format: Option<&str>, lang: &str) -> String {
    render_number(value, profile, format, lang).expect("render")
}

#[test]
fn profiles_corpus() {
    set_profiles_data_dir(Path::new(FIXTURES));

    // -- the audited corpus vectors ------------------------------------
    // ISO/IEC flavor (comma in every language, hanging digit isolated)
    assert_eq!(render("60007.12345", "iso-80000-1", None, "en"), "60 007,123 45");
    assert_eq!(render("2345.6789", "iso-80000-1", None, "en"), "2 345,678 9");
    assert_eq!(render("-0.234", "iso-80000-1", None, "en"), "-0,234");
    // SI Brochure / BIPM (fold, language-keyed decimal)
    assert_eq!(render("1999.1999", "si-brochure", None, "en"), "1999.1999");
    assert_eq!(
        render("1234567.7654321", "si-brochure", None, "en"),
        "1234 567.765 4321"
    );
    assert_eq!(
        render("60007.12345", "si-brochure", None, "en"),
        "60 007.123 45"
    );
    assert_eq!(
        render("60007.12345", "si-brochure", None, "fr"),
        "60 007,123 45"
    );
    // ITU (apostrophe groups; decimal passes through the language)
    assert_eq!(render("1234567890", "itu", None, "en"), "1'234'567'890");
    // metanorma option trio (flavor-less)
    assert_eq!(render("32232.232", "plain", Some("lab/sig6"), "en"), "32232.2");
    assert_eq!(
        render("32232.232", "plain", Some("lab/frac6"), "en"),
        "32232.232000"
    );
    assert_eq!(render("32232.2", "plain", Some("lab/tot8"), "en"), "32232.200");
    // rounding ties (away default; even pinned)
    assert_eq!(render("1.005", "plain", Some("lab/frac2"), "en"), "1.01");
    assert_eq!(render("2.5", "plain", Some("lab/frac0-away"), "en"), "3");
    assert_eq!(render("2.5", "plain", Some("lab/frac0-even"), "en"), "2");
    // ISO 2533 e-notation family (extends)
    assert_eq!(
        render("32232.232", "iso-2533", Some("iso-5"), "en"),
        "3,2232 +4"
    );
    assert_eq!(
        render("32232.232", "iso-2533", Some("iso-6"), "en"),
        "3,22322 +4"
    );
    assert_eq!(
        render("32232.232", "iso-2533", Some("lab/iso-5-tight"), "en"),
        "3,2232E+4"
    );
    // flip on the ORIGINAL value, strictly
    assert_eq!(
        render("32232.232", "iso-80000-1", Some("lab/flipE"), "en"),
        "32 232,232"
    );
    assert_eq!(
        render("3223223.2", "iso-80000-1", Some("lab/flipE"), "en"),
        "3,2232232E6"
    );
    assert_eq!(
        render("1000000", "iso-80000-1", Some("lab/flipE"), "en"),
        "1 000 000"
    );
    // pinned plurimath shapes (SPEC §8)
    assert_eq!(
        render("32232.232", "plain", Some("lab/sci"), "en"),
        "3.2232232 × 10^4"
    );
    assert_eq!(
        render("32232.232", "plain", Some("lab/eng"), "en"),
        "32.232232 × 10^3"
    );
    assert_eq!(
        render("0.00032", "plain", Some("lab/eng"), "en"),
        "320 × 10^-6"
    );
    assert_eq!(render("5", "plain", Some("lab/sciPlus"), "en"), "5 × 10^0");
    assert_eq!(render("0", "plain", Some("lab/eDef"), "en"), "0E0");
    // mantissa carry: renormalizes under exponent notation only
    assert_eq!(render("999999", "plain", Some("lab/carryE"), "en"), "1.0000E6");
    assert_eq!(render("999999", "plain", Some("lab/tot5"), "en"), "1000000");
    // radix
    assert_eq!(render("255", "plain", Some("lab/hex"), "en"), "0xff");
    assert_eq!(render("255", "plain", Some("lab/hexU"), "en"), "0xFF");
    assert_eq!(render("255", "plain", Some("lab/hexN"), "en"), "ff");
    assert_eq!(render("1.5", "plain", Some("lab/hex"), "en"), "0x1.8");
    assert_eq!(
        render("65535", "iso-80000-1", Some("lab/hex"), "en"),
        "0xf fff"
    );
    assert_eq!(render("255", "plain", Some("lab/hexH"), "en"), "ffh");
}

#[test]
fn profiles_loud_failures() {
    set_profiles_data_dir(Path::new(FIXTURES));
    let err = render_number("1", "xx", None, "en").unwrap_err();
    assert_eq!(err.kind(), "ProfileError");
    let err = render_number("1", "base", Some("lab/xx"), "en").unwrap_err();
    assert_eq!(err.kind(), "ProfileError");
    let err = render_number("1", "base", None, "xx").unwrap_err();
    assert_eq!(err.kind(), "ProfileError");
}

#[test]
fn profiles_sweep() {
    set_profiles_data_dir(Path::new(FIXTURES));

    // flip strictness: at the bound the primary stays; one step above fires
    assert!(!render("1000000", "iso-80000-1", Some("lab/flipE"), "en").contains('E'));
    assert!(render("1000001", "iso-80000-1", Some("lab/flipE"), "en").contains('E'));

    // hanging shapes: isolate keeps the remainder; fold has no singleton
    for digits in ["123456", "1234567", "12345678"] {
        let iso = render(digits, "plain", Some("lab/grpIso"), "en");
        let fold = render(digits, "plain", Some("lab/grpFold"), "en");
        let iso_first = iso.split(',').next().unwrap().split(' ').next().unwrap();
        assert!(
            iso_first.len() == digits.len() % 3 || iso_first.len() == 3,
            "isolate shape wrong in {iso}"
        );
        for g in fold.split(',').next().unwrap().split(' ') {
            assert_ne!(g.len(), 1, "fold singleton in {fold}");
        }
        assert_eq!(fold.replace(' ', ""), digits, "fold changed the digits");
    }

    // determinism
    for v in ["0", "-0", "0.5", "-0.5", "+0.5", "1000", "-1000", "+1000"] {
        assert_eq!(
            render(v, "iso-80000-1", None, "en"),
            render(v, "iso-80000-1", None, "en")
        );
    }

    // radix boundaries
    for (v, want) in
        [("255", "0xff"), ("256", "0x100"), ("15", "0xf"), ("16", "0x10")]
    {
        assert_eq!(render(v, "plain", Some("lab/hex"), "en"), want);
    }
}

#[test]
fn inline_delta_renders_like_a_named_format() {
    // plurimath#652: runtime callers carry option hashes — an inline
    // delta must do exactly what the equivalent named format does
    set_profiles_data_dir(Path::new(FIXTURES));
    // grouping off (the plain profile's rule) via delta
    assert_eq!(
        rhoella::render_number_delta("60007.12345", "iso-80000-1", None, "en", "grouping: null")
            .unwrap(),
        "60007,12345"
    );
    // a different decimal glyph + threes
    assert_eq!(
        rhoella::render_number_delta(
            "60007.12345",
            "plain",
            None,
            "en",
            "decimal: \",\"\ngrouping:\n  integer: { separator: \" \", size: 3 }"
        )
        .unwrap(),
        "60 007,12345"
    );
    // precision via delta equals the named semantics
    assert_eq!(
        rhoella::render_number_delta("9.80616", "plain", None, "en", "precision: { policy: fractional, count: 2 }")
            .unwrap(),
        "9.81"
    );
    // a malformed delta fails loud, naming the cause
    assert!(rhoella::render_number_delta("1", "plain", None, "en", "not a mapping").is_err());
    assert!(rhoella::render_number_delta("1", "plain", None, "en", "- a\n- list").is_err());
}
