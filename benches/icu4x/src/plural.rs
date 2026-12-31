//! Plural category differential: rhoella's `plural_category` against
//! ICU4X `PluralRules` (cardinal and ordinal) over the 304-number
//! corpus of tools/intl_differential_gate.rb × the baked locales.

use icu::decimal::input::Decimal;
use icu::locale::Locale;
use icu::plurals::{PluralCategory, PluralRules};

use crate::Tally;

/// The 304-number corpus of tools/intl_differential_gate.rb
/// (PLURAL_NUMBERS): 0..200, large magnitudes, decimals to v=3, the
/// negative samples.
pub const PLURAL_NUMBERS: &[&str] = &[
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11",
    "12", "13", "14", "15", "16", "17", "18", "19", "20", "21", "22", "23",
    "24", "25", "26", "27", "28", "29", "30", "31", "32", "33", "34", "35",
    "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46", "47",
    "48", "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59",
    "60", "61", "62", "63", "64", "65", "66", "67", "68", "69", "70", "71",
    "72", "73", "74", "75", "76", "77", "78", "79", "80", "81", "82", "83",
    "84", "85", "86", "87", "88", "89", "90", "91", "92", "93", "94", "95",
    "96", "97", "98", "99", "100", "101", "102", "103", "104", "105", "106", "107",
    "108", "109", "110", "111", "112", "113", "114", "115", "116", "117", "118", "119",
    "120", "121", "122", "123", "124", "125", "126", "127", "128", "129", "130", "131",
    "132", "133", "134", "135", "136", "137", "138", "139", "140", "141", "142", "143",
    "144", "145", "146", "147", "148", "149", "150", "151", "152", "153", "154", "155",
    "156", "157", "158", "159", "160", "161", "162", "163", "164", "165", "166", "167",
    "168", "169", "170", "171", "172", "173", "174", "175", "176", "177", "178", "179",
    "180", "181", "182", "183", "184", "185", "186", "187", "188", "189", "190", "191",
    "192", "193", "194", "195", "196", "197", "198", "199", "200", "1000", "1001", "1011",
    "1012", "1013", "1014", "1021", "1100", "2000", "2001", "5000", "10000", "10001", "11000", "100000",
    "100001", "1000000", "1000001", "2000000", "5000000", "10000000", "100000000", "123456789", "999999", "1000000000", "123456", "1234567",
    "12345678", "1234567890", "1000000000000", "999999999999", "0.1", "0.2", "0.3", "0.4", "0.5", "0.6", "0.7", "0.8",
    "0.9", "1.1", "1.2", "1.3", "1.4", "1.5", "1.6", "1.7", "1.8", "1.9", "2.1", "2.2",
    "2.5", "3.5", "4.5", "10.1", "10.5", "11.1", "11.5", "12.5", "20.1", "20.5", "21.1", "100.5",
    "101.5", "1001.5", "0.01", "0.02", "0.05", "0.11", "0.25", "0.75", "1.01", "1.02", "1.05", "1.11",
    "1.25", "1.75", "2.01", "2.25", "2.75", "5.5", "10.01", "10.25", "100.01", "100.25", "0.001", "0.125",
    "1.001", "1.125", "2.001", "10.001", "1000.001", "1234.567", "-1", "-2", "-5", "-11", "-21", "-100",
    "-0.5", "-1.5", "-2.25", "-10",
];

pub fn category_name(category: PluralCategory) -> &'static str {
    use PluralCategory::*;
    match category {
        Zero => "zero",
        One => "one",
        Two => "two",
        Few => "few",
        Many => "many",
        Other => "other",
    }
}

/// Classify a plural difference into a documented cause. The order
/// matters: a locale-level cause explains every difference of that
/// locale, before the operand-level causes are considered.
fn cause(locale: &str, number: &str, ours: &str, theirs: &str) -> Option<&'static str> {
    if ours == theirs {
        return None;
    }
    // rhoella's plural lookup collapses the locale to its language
    // subtag (rhoella/rhoella#455 finding 3): pt-PT resolves to pt,
    // while ICU4X resolves pt-PT's own table.
    if locale == "pt-PT" {
        return Some("plural-locale-collapse");
    }
    // ICU4X 2.4 resolves the script-qualified sr-Latn / sr-Latn-ME to
    // the root "other" table; rhoella resolves the Serbian table via
    // the subtag ladder (sr and sr-Cyrl-ME agree in ICU4X).
    if (locale == "sr-Latn" || locale == "sr-Latn-ME") && theirs == "other" {
        return Some("icu4x-sr-latn-lookup");
    }
    // rhoella keeps the sign in n; ICU4X uses |n|
    // (rhoella/rhoella#455 finding 1).
    if number.starts_with('-') {
        return Some("plural-signed-n");
    }
    // rhoella matches a..b ranges continuously over rationals
    // (rhoella/rhoella#455 finding 2): a decimal operand falls inside
    // an integer range (e.g. ar 3.5 in n % 100 = 3..10) where TR35 /
    // ICU4X require an integer in the range.
    if number.contains('.') {
        return Some("plural-rational-range");
    }
    None
}

pub fn run(locales: &[String]) -> Tally {
    let mut tally = Tally::new("plural");
    for locale in locales {
        let Ok(loc) = Locale::try_from_str(locale) else {
            tally.notes.push(format!("locale {locale:?} does not parse as BCP 47; skipped"));
            continue;
        };
        let cardinal = PluralRules::try_new_cardinal(loc.clone().into());
        let ordinal = PluralRules::try_new_ordinal(loc.clone().into());
        let rules = [
            ("cardinal", cardinal.ok()),
            ("ordinal", ordinal.ok()),
        ];
        for (plural_type, rules) in rules {
            let Some(rules) = rules else {
                tally
                    .notes
                    .push(format!("ICU4X has no {plural_type} plural rules for {locale}"));
                continue;
            };
            for number in PLURAL_NUMBERS {
                let Ok(decimal) = number.parse::<Decimal>() else {
                    tally
                        .notes
                        .push(format!("ICU4X Decimal rejected {number:?}"));
                    continue;
                };
                let theirs = category_name(rules.category_for(&decimal)).to_string();
                let ours = rhoella::plural_category(number, locale, plural_type)
                    .unwrap_or_else(|e| format!("error: {e}"));
                let c = cause(locale, number, &ours, &theirs);
                tally.record(
                    locale,
                    &format!("{plural_type} {number}"),
                    "category",
                    ours,
                    theirs,
                    c,
                );
            }
        }
    }
    tally
}
