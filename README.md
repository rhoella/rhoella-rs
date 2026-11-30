# rhoella-rs

The Rust port of [rhoella](https://github.com/rhoella/rhoella) — a
minimal Fluent (FTL) engine for Metanorma (from the Greek ῥοία: the
flow). Conformance contract: the vendored `testsuite/` snapshots
rhoella/rhoella-testsuite at a pinned tag; CI re-verifies the
snapshot against the testsuite repo and runs the parity + conformance
suites.

    cargo test

## The CLDR surface (optional data package)

rhoella carries the CLDR code — the sealed-package loader (lazy,
checksum-verified against the manifest sha256 seals), the RBNF
evaluator, the package-fed plural rules, the SPELLOUT/ORDINAL/LIST/
NUMBER default registry and the engine API:

    use rhoella::{spellout, ordinal, list, plural_category, calendar_symbols};

    spellout(42, "ja", "spellout-cardinal");   // 四十二
    ordinal(1, "en-US", "spellout-ordinal");   // first
    list(&["ISO", "IEC", "ITU"], "en-US", "and", "standard");  // ISO, IEC, and ITU
    plural_category("1", "en-US", "cardinal"); // one
    calendar_symbols("en")?;                   // months / days / dayPeriods

The same four functions are registered in every Bundle's default
registry, so `{ SPELLOUT($n) }` renders inside messages directly; a
Bundle's registry is the only source of function behavior.

The DATA is not bundled: it lives in the optional
[rhoella-cldr](https://github.com/rhoella/rhoella-cldr) package. Attach
it in one of two ways (checked in this order):

1. an explicit directory — `load_cldr_data("<dir>")` (the rhoella-cldr
   layout: manifest.json + artifacts);
2. the `RHOELLA_CLDR_DATA` environment variable pointing at such a
   directory.

Without data the locale functions raise the named `CldrError` — loud,
never silently wrong; the core Fluent functions are unaffected. Every
load verifies the artifact seals; a corrupted copy fails loudly with a
checksum mismatch instead of serving wrong locale data. Rule syntax
beyond the RBNF evaluator's documented spellout subset raises
`UnsupportedRuleError` rather than approximated output.
