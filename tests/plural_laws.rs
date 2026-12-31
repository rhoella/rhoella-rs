//! The three TR35 plural laws (rhoella/rhoella#462, the #455 findings),
//! pinned like `spec/cldr_spec.rb` in the Ruby reference:
//!
//! * `n` is the absolute value of the source number (a negative number
//!   selects the same category as its magnitude);
//! * a `a..b` range matches an integer-valued operand only;
//! * the table lookup is the full locale through the CLDR subtag
//!   ladder (the package's own pt-PT table wins over pt).

use rhoella::cldr_data;
use std::path::Path;

fn category(number: &str, locale: &str) -> String {
    rhoella::plural_category(number, locale, "cardinal").expect("plural category")
}

fn ordinal(number: &str, locale: &str) -> String {
    rhoella::plural_category(number, locale, "ordinal").expect("plural ordinal")
}

#[test]
fn the_three_tr35_plural_laws() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    // 1. n is the absolute value of the number (TR35).
    assert_eq!(ordinal("-1", "en"), "one");
    assert_eq!(ordinal("-2", "en"), "two");
    assert_eq!(ordinal("-3", "en"), "few");
    assert_eq!(ordinal("-21", "en"), "one");
    assert_eq!(category("-1", "en"), "one");
    assert_eq!(category("-0.5", "en"), "other");
    assert_eq!(category("-3", "ar"), "few");

    // 2. a..b ranges match integer-valued operands only.
    // be few: n % 10 = 2..4 — 3.5 is outside the integer range.
    assert_eq!(category("3", "be"), "few");
    assert_eq!(category("3.5", "be"), "other");
    // lt many: f != 0 for 3.5; few does not match the range.
    assert_eq!(category("3.5", "lt"), "many");
    // ak one: n = 0..1 — 0.5 is not an integer.
    assert_eq!(category("1", "ak"), "one");
    assert_eq!(category("0.5", "ak"), "other");
    // shi: i = 0,1 still matches 0.5 (an integer operand);
    // n = 2..10 does not match 2.5.
    assert_eq!(category("0.5", "shi"), "one");
    assert_eq!(category("2.5", "shi"), "other");

    // 3. the full locale resolves through the CLDR subtag ladder.
    let pt_pt = cldr_data::plural_rules("pt-PT", "cardinal")
        .expect("plural rules")
        .expect("pt-PT table");
    assert_eq!(
        pt_pt
            .iter()
            .find(|(category, _)| category == "one")
            .map(|(_, rule)| rule.as_str()),
        Some("i = 1 and v = 0")
    );
    assert_eq!(category("0", "pt-PT"), "other");
    assert_eq!(category("1", "pt-PT"), "one");
    assert_eq!(category("1.5", "pt-PT"), "other");
    assert_eq!(category("0", "pt"), "one");
    assert_eq!(category("0.5", "pt"), "one");
    // A region without its own table falls back to the language.
    assert_eq!(category("1", "en-US"), "one");
    assert_eq!(ordinal("1", "en-US"), "one");
}
