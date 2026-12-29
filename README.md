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

For hosts without a filesystem (WebAssembly, edge runtimes), supply the
package from strings instead: `load_cldr_data_text(manifestText)` then
`set_artifact_text(path, text)` for each artifact — the same manifest and
checksum verification as the directory source.

Without data the locale functions raise the named `CldrError` — loud,
never silently wrong; the core Fluent functions are unaffected. Every
load verifies the artifact seals; a corrupted copy fails loudly with a
checksum mismatch instead of serving wrong locale data. Rule syntax
beyond the RBNF evaluator's documented spellout subset raises
`UnsupportedRuleError` rather than approximated output.

### Context architecture

State follows the Context architecture (owner ruling 2026-12-23):
global read-only content is shared, context information is not shared
unless explicitly useful and safe. `cldr.rs` keeps two explicit layers
behind the one lock — `Data` (the source location, the sealed manifest
and the parsed artifacts: read-only, shared by every caller) and
`Context` (the state compiled FROM the data — the RBNF rule groups and
the collation comparators; immutable `Arc` objects, cleared whole
whenever the source changes: `set_data_dir`, `load_cldr_data_text`, and
conservatively `set_artifact_text`). `plural_rules::rule_overrides` is
explicit host configuration, not one of the layers.

## Performance

Criterion benches cover the hot paths: `benches/fluent.rs` (parse — small
and large-400-messages, format with variables / isolation / select,
references, the budget-bomb clamp) and `benches/cldr.rs` (the seal
verification over the fixture tree and the per-surface lookups). The
`bench` workflow runs both on every PR, saves a criterion baseline on
main and fails a benchmark that regresses past +25% against it
(`critcmp`).

The head-to-head comparison against fluent-rs 0.17 (`benches/head2head.rs`,
`benches/cold.rs`) is the source of the numbers published on the site's
benchmarks page (rhoella.github.io): the bench gate records them on its
runner (absolute times swing ±30–50%, the ratios hold), and a local host
refreshes them through `tools/bench_refresh.rb` — it refuses unless the
1-minute load average is under half the core count, runs
`cargo bench --bench head2head --bench cold`, and prints the finished
`BENCHMARKS` block for `rhoella.github.io/src/lib/benchmarks.ts`
(rhoella-rs#114).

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

The WebAssembly build (`rhoella-wasm`, wasm-bindgen) lives in the
TypeScript runtime's repo, [rhoella-ts](https://github.com/rhoella/rhoella-ts)
(`crates/wasm`).

## Fuzzing

The core's coverage-guided fuzz targets live in `fuzz/` (cargo-fuzz /
libFuzzer): `fluent_bundle` (`Bundle::add_resource`, `format`,
`format_with_args`, `parse`), `mf2` (`mf2_format*` / `mf2_format_parts*`
under both bidi strategies), `cst` (`cst::parse` / `print` / the chunked
`CstStream`) and the data-backed `collation` and `rbnf` targets. The
seed corpora in `fuzz/corpus/<target>/` are committed and regenerated
from the vendored fixtures with `ruby fuzz/tools/gen_seeds.rb`.

```bash
cargo +nightly fuzz run fluent_bundle          # the full local run
cargo +nightly fuzz run mf2 -- -max_total_time=60
```

CI runs every target for a short budget over its seed corpus on each
PR (the `fuzz` job in `ci.yml`). The `fuzz/` crate is `publish = false`
and excluded from the published package.
