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

## Performance

Criterion benches cover the hot paths: `benches/fluent.rs` (parse — small
and large-400-messages, format with variables / isolation / select,
references, the budget-bomb clamp) and `benches/cldr.rs` (the seal
verification over the fixture tree and the per-surface lookups). The
`bench` workflow runs both on every PR, saves a criterion baseline on
main and fails a benchmark that regresses past +25% against it
(`critcmp`).

The cross-engine comparison (same 16.4 KB junk corpus, same catalog,
best of 3) lives in the rhoella gem's `bench/README.md`: rhoella-rs
parses in ~98 µs — about 1.5× fluent-rs 0.16's 64 µs. The residual is
the owned-text parse-tree shape (the materialized `Message` tree with
owned ids and elements) against fluent-rs's fully borrowed AST; closing
it needs an API-level change (borrowed messages), not a line-machine
tweak. Format is a tie at 0.10 µs/op; the TypeScript and Python legs
beat their reference runtimes (1.4× and 7.4× on parse).

The CLDR lookups borrow the cached, seal-verified artifact values (no
per-call artifact clone). Criterion, darwin arm64, release — after the
lookup optimization (0.3.55):

| bench | before | after |
|---|---:|---:|
| `cldr/surface/plural-category` | ~577 µs | ~19 µs |
| `cldr/surface/plural-rules` | ~357 µs | ~6 µs |
| `cldr/surface/unit-name` | ~1.85 ms | ~37 µs |
| `cldr/surface/unit-pattern` | ~2.27 ms | ~34 µs |
| `cldr/surface/display-name` | ~330 µs | ~17 µs |
| `cldr/surface/number-format` | ~232 µs | ~25 µs |
| `cldr/surface/date-pattern` | ~98 µs | ~16 µs |
| `cldr/surface/collation-sort-key` | ~37 µs | ~10 µs |

`cldr/verify/seal-all-artifacts` (the full 1,316-artifact seal pass) is
under a second — the one-time eager cost of `load_cldr_data`.

## WebAssembly

`crates/wasm` (`rhoella-wasm`) compiles the engines core to WebAssembly
with wasm-bindgen for browsers and edge runtimes — the same `Bundle`
contract as the native bindings:

```bash
wasm-pack build crates/wasm --target nodejs   # or --target web
node crates/wasm/test.cjs                     # the Node smoke
```

```js
const { WasmBundle } = require("./crates/wasm/pkg/rhoella_wasm.js");
const bundle = new WasmBundle("en-US");
bundle.add_resource("hello = Hello, { $name }!");
bundle.format("hello", null, { name: "rhoella" });  // "Hello, rhoella!"
```

`WasmBundle`: `new(locale)`, `add_resource(source)`, `format(id,
attribute, vars)` (vars is a plain string map; returns the rendered
string, null for a no-value message), `has_message(id)`, `errors()`
(`[{ type, desc }]` — the Parser / Overriding records). The engine core
needs no CLDR data; the locale surfaces (a numeric plural select, an MF2
`:number`) need the sealed package, which the host supplies from strings
— `set_cldr_manifest(manifestText)` then `add_cldr_artifact(path, text)`
for each artifact by its manifest path (`plural-rules.json`,
`number-symbols.json`, `units/en.json`, …). Reads stay checksum-verified
against the manifest seal (a mismatch is a JS error).

```js
const { set_cldr_manifest, add_cldr_artifact } = require("./crates/wasm/pkg/rhoella_wasm.js");
set_cldr_manifest(manifestText);
add_cldr_artifact("plural-rules.json", pluralRulesText);
```

**MessageFormat 2** (the v1 core subset, rhoella/rhoella#269) rides the
same module: `mf2_format(source, params, locale)` — the same contract as
`rhoella::mf2_format`, a string params map and a locale (default
`"en-US"`), the formatted string or the parse error thrown. Without CLDR
data a `:number` call falls back to the placeholder source.

```js
const { mf2_format } = require("./crates/wasm/pkg/rhoella_wasm.js");
mf2_format("hello {$place}", { place: "world" }, "en-US");  // "hello world"
```
