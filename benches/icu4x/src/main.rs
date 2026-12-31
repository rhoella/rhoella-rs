//! The ICU4X differential harness (rhoella-rs#126): rhoella against
//! ICU4X 2.4 (`icu` crate, compiled data) over fixed corpora on the
//! four CLDR surfaces where the two engines overlap:
//!
//! - **plural** — `rhoella::plural_category` against
//!   `icu::plurals::PluralRules::category_for` over the 304-number
//!   corpus of `tools/intl_differential_gate.rb` × the 96 baked locales
//!   × cardinal/ordinal;
//! - **collation** — the ORDER of sorted string lists under rhoella's
//!   sealed UCA 16 + CLDR 49.1 tailorings against
//!   `icu::collator::Collator` (root + every baked tailoring locale);
//!   sort-key bytes differ by design between engines, the order is the
//!   comparable contract;
//! - **date skeleton output shape** — for the CLDR raw skeletons of
//!   `tools/intl_differential_gate.rb`, the field sequence and field
//!   styles of rhoella's baked `date_skeleton` pattern against
//!   ICU4X's semantic-skeleton formatter (`icu::datetime::fieldsets`),
//!   detected by differential probing (vary one field at a time and
//!   see which output tokens change — no locale-name parsing);
//! - **display names** — `rhoella::display_name` against
//!   `icu::experimental::displaynames` (language, script, territory
//!   over the baked locales; ICU4X 2.4 carries no currency display
//!   names, recorded as a not-applicable row).
//!
//! Every difference is classified by a documented cause
//! ([`TAXONOMY`]); a difference no cause matches is UNDOCUMENTED and
//! `--check` fails on it (the CI job). The observed differences come
//! from two known sources, recorded in `docs/icu4x-differential.md`:
//! ICU4X 2.4's compiled data is CLDR 49.0.0 (our bake is CLDR 49.1.0),
//! and ICU4X's semantic skeletons compose their own patterns instead of
//! looking a raw CLDR availableFormats skeleton up.
//!
//!   cargo run --release --manifest-path benches/icu4x/Cargo.toml -- --check
//!
//! The report is printed and, with `--json PATH`, written as JSON (the
//! CI job uploads it as an artifact).

mod collation;
mod date_shape;
mod names;
mod plural;

use serde_json::{json, Value};

/// The ICU4X side of the comparison (crate versions and the CLDR /
/// Unicode releases its compiled data was baked from — the data
/// crates' `[package.metadata.sources]`).
pub const ICU4X_VERSION: &str = "icu 2.4.0 (icu_collator 2.4.1, icu_datetime 2.4.0, icu_plurals 2.4.0, icu_experimental 0.7.0)";
pub const ICU4X_DATA_CLDR: &str = "49.0.0";
pub const ICU4X_DATA_UNICODE: &str = "18.0.0";

/// The documented expected-difference taxonomy: each cause the
/// classifiers can assign, with what it means. A difference whose
/// classifier returns None is undocumented and fails `--check`.
pub const TAXONOMY: &[(&str, &str)] = &[
    (
        "plural-rational-range",
        "rhoella matches a..b rule ranges continuously over rationals (rhoella/rhoella#455 finding 2): a decimal operand falls inside an integer range (e.g. ar 3.5 in n % 100 = 3..10) where TR35 / ICU4X require an integer in the range",
    ),
    (
        "plural-signed-n",
        "rhoella keeps the sign in the plural operand n; ICU4X uses |n| (rhoella/rhoella#455 finding 1) — a negative number whose rule tests n|i selects differently",
    ),
    (
        "plural-locale-collapse",
        "rhoella's plural lookup collapses the locale to its language subtag (rhoella/rhoella#455 finding 3): pt-PT resolves to pt while ICU4X resolves pt-PT's own table",
    ),
    (
        "icu4x-sr-latn-lookup",
        "ICU4X 2.4 resolves the script-qualified sr-Latn / sr-Latn-ME to the root \"other\" table; rhoella resolves the Serbian table via the subtag ladder (sr and sr-Cyrl-ME resolve to the Serbian table in ICU4X)",
    ),
    (
        "fr-ca-backwards-secondary",
        "fr-CA's backwards-secondary comparison of the đ/ð pair: ICU4X's fr-CA collator orders ð before đ while rhoella (and both engines' root collation) order đ before ð",
    ),
    (
        "semantic-skeleton-order",
        "ICU4X semantic skeleton field order differs from the CLDR raw availableFormats skeleton pattern rhoella bakes",
    ),
    (
        "semantic-skeleton-length",
        "ICU4X semantic skeletons (fieldsets Length::Short/Medium/Long) resolve their own field styles and widths — year width, month/weekday style and day/hour padding differ from the raw CLDR availableFormats skeleton rhoella bakes",
    ),
    (
        "icu4x-surface-gap",
        "ICU4X 2.4 does not carry the surface for this row (documented not-applicable: Eh/EH ask for hour-only time — ICU4X time precision starts at minute — and GyMMM for an era field, which ICU4X semantic fieldsets do not carry)",
    ),
    (
        "icu4x-data-gap",
        "ICU4X 2.4's compiled data lacks an entry the CLDR source carries (observed: the English script display name for Thai returns none in ICU4X while CLDR 49.1 / rhoella give \"Thai\")",
    ),
];

pub struct Diff {
    pub suite: &'static str,
    pub locale: String,
    pub input: String,
    pub aspect: String,
    pub ours: String,
    pub theirs: String,
    pub cause: Option<&'static str>,
}

pub struct Tally {
    pub name: &'static str,
    pub cases: usize,
    pub agreed: usize,
    pub diffs: Vec<Diff>,
    pub ruled: std::collections::BTreeMap<&'static str, usize>,
    pub notes: Vec<String>,
}

impl Tally {
    pub fn new(name: &'static str) -> Self {
        Tally {
            name,
            cases: 0,
            agreed: 0,
            diffs: Vec::new(),
            ruled: std::collections::BTreeMap::new(),
            notes: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        locale: &str,
        input: &str,
        aspect: &str,
        ours: String,
        theirs: String,
        cause: Option<&'static str>,
    ) {
        self.cases += 1;
        if ours == theirs {
            self.agreed += 1;
            return;
        }
        if let Some(c) = cause {
            *self.ruled.entry(c).or_default() += 1;
        }
        self.diffs.push(Diff {
            suite: self.name,
            locale: locale.to_string(),
            input: input.to_string(),
            aspect: aspect.to_string(),
            ours,
            theirs,
            cause,
        });
    }

    pub fn undocumented(&self) -> usize {
        self.diffs.iter().filter(|d| d.cause.is_none()).count()
    }

    fn to_json(&self) -> Value {
        let diffs: Vec<Value> = self
            .diffs
            .iter()
            .map(|d| {
                json!({
                    "locale": d.locale,
                    "input": d.input,
                    "aspect": d.aspect,
                    "rhoella": d.ours,
                    "icu4x": d.theirs,
                    "cause": d.cause,
                })
            })
            .collect();
        json!({
            "name": self.name,
            "cases": self.cases,
            "agreed": self.agreed,
            "diffs": diffs.len(),
            "ruled": self.ruled,
            "undocumented": self.undocumented(),
            "notes": self.notes,
            "diff_details": diffs,
        })
    }
}

fn main() {
    let mut check = false;
    let mut json_path: Option<String> = None;
    let mut want: Vec<String> = Vec::new();
    let mut only_locales: Option<Vec<String>> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--json" => {
                json_path = Some(args.next().expect("--json needs a path"));
            }
            "--suite" => {
                want.push(args.next().expect("--suite needs a name"));
            }
            "--locales" => {
                let list = args.next().expect("--locales needs a comma list");
                only_locales = Some(list.split(',').map(str::to_string).collect());
            }
            other => {
                eprintln!(
                    "usage: icu4x-diff [--check] [--json PATH] [--suite plural|collation|date|names] [--locales a,b] (unexpected {other:?})"
                );
                std::process::exit(2);
            }
        }
    }

    rhoella::cldr_data::load_cldr_data(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/cldr-data"
    ))
    .expect("the CLDR fixture loads");
    let cldr_release = rhoella::cldr_data::release().expect("release");
    let all_locales = rhoella::cldr_data::locales().expect("locales");
    let locales: Vec<String> = match &only_locales {
        Some(list) => list.clone(),
        None => all_locales.clone(),
    };
    let run = |name: &str| want.is_empty() || want.iter().any(|w| w == name);

    let mut suites: Vec<Tally> = Vec::new();
    if run("plural") {
        suites.push(plural::run(&locales));
    }
    if run("collation") {
        suites.push(collation::run(&locales));
    }
    if run("date") {
        suites.push(date_shape::run(&locales));
    }
    if run("names") {
        suites.push(names::run(&locales));
    }

    println!("ICU4X differential harness (rhoella-rs#126)");
    println!("  rhoella CLDR release: {cldr_release}");
    println!("  ICU4X: {ICU4X_VERSION}");
    println!("  ICU4X compiled data: CLDR {ICU4X_DATA_CLDR}, Unicode {ICU4X_DATA_UNICODE}");
    println!("  locales: {}", locales.len());
    for t in &suites {
        println!(
            "\n== {} — {} cases, {} agree, {} differ ({} ruled, {} UNDOCUMENTED)",
            t.name,
            t.cases,
            t.agreed,
            t.diffs.len(),
            t.diffs.len() - t.undocumented(),
            t.undocumented()
        );
        for (cause, n) in &t.ruled {
            println!("   ruled  {n:>5}  {cause}");
        }
        for note in &t.notes {
            println!("   note   {note}");
        }
        let mut shown = 0;
        for d in &t.diffs {
            if d.cause.is_none() && shown < 40 {
                println!(
                    "   UNDOCUMENTED {} [{}] {} rhoella={:?} icu4x={:?}",
                    d.locale, d.aspect, d.input, d.ours, d.theirs
                );
                shown += 1;
            }
        }
        if t.undocumented() > shown {
            println!("   ... {} more undocumented", t.undocumented() - shown);
        }
    }

    let total_undocumented: usize = suites.iter().map(|t| t.undocumented()).sum();
    let total_cases: usize = suites.iter().map(|t| t.cases).sum();
    let total_agreed: usize = suites.iter().map(|t| t.agreed).sum();
    println!(
        "\nTOTAL: {total_cases} cases, {total_agreed} agree, {} differ, {total_undocumented} undocumented",
        total_cases - total_agreed
    );

    if let Some(path) = json_path {
        let document = json!({
            "tool": "icu4x-diff",
            "cldr_release": cldr_release,
            "icu4x": {
                "version": ICU4X_VERSION,
                "data_cldr": ICU4X_DATA_CLDR,
                "data_unicode": ICU4X_DATA_UNICODE,
            },
            "locales": locales,
            "taxonomy": TAXONOMY.iter().map(|(c, d)| json!({"cause": c, "meaning": d})).collect::<Vec<_>>(),
            "suites": suites.iter().map(|t| t.to_json()).collect::<Vec<_>>(),
        });
        std::fs::write(&path, serde_json::to_string_pretty(&document).expect("json"))
            .expect("write the JSON report");
    }

    if check && total_undocumented > 0 {
        eprintln!(
            "ICU4X differential harness FAILED — {total_undocumented} undocumented difference(s)"
        );
        std::process::exit(1);
    }
}
