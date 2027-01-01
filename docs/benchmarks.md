# Benchmarks — methodology and gates

This page documents how rhoella-rs's benchmark numbers are produced, what
the bench gate enforces, and how the four-way board is measured
(rhoella-rs#124). The numbers published on the site's benchmarks page
(`rhoella.github.io/src/lib/benchmarks.ts`) come from the CI gate run —
they are never hand-typed.

## The harnesses

| harness | engines | what it answers | how it runs |
|---|---|---|---|
| `benches/head2head.rs` (criterion) | rhoella, fluent-rs 0.17 | the seven rows the site publishes: parse → bundle (8 messages, 200 messages), format (variables, plural select, term, term with an argument), cold start | `cargo bench --bench head2head --bench cold` in the `bench` job of `.github/workflows/bench.yml` |
| `benches/fourway/` + `benches/fourway/js/` + `tools/fourway.rb` | rhoella, fluent-rs, ICU4X (`icu` 2.4), fluent.js (`@fluent/bundle` 0.19.1), intl-messageformat 13.1.0, FormatJS Rust (`formatjs_icu_messageformat` 0.4.0, `formatjs_intl` 2.3.0), `messageformat` 4.1.0 (MF2) | the four-way board: the same rows across the Rust and JS ecosystems, the newer rivals (rhoella-rs#146), plus the ICU4X CLDR-primitive comparison (plural category, number format, list format, collation compare) — the four ICU4X rows are gated (`--check-primitives`, see "The primitive gate") | `ruby tools/fourway.rb --check-primitives` in the `fourway` job of `.github/workflows/bench.yml` |
| `examples/paired.rs` | rhoella, fluent-rs 0.17 | the cross-engine gate: the same seven head-to-head rows, measured **interleaved in one process**; a borderline row is re-measured with more batches before it can fail (see below) | `cargo run --profile bench --example paired -- --check` in the `bench` job |
| `tests/alloc_profile.rs` | rhoella, fluent-rs | allocation count / bytes per bundle build and per cold start (a counting global allocator) | `cargo test --test alloc_profile` in the `test` job (asserts rhoella ≤ fluent-rs on every row) |
| `examples/prims.rs` | rhoella only | a local probe of the four primitive-gate calls (min-of-rounds thread CPU time per call) | `cargo run --release --example prims` |
| `benches/fluent.rs`, `benches/cldr.rs` (criterion) | rhoella only | the internal hot paths (parse, format, seal verification, per-surface lookups) | the `bench` job |

All engines go through their message-level bundle API on the same
sources (en-US, isolation marks off, the same arguments) and format the
same message ids. The small corpus — shared verbatim by
`benches/head2head.rs`, `benches/cold.rs`, `tests/alloc_profile.rs` and
`benches/fourway/` — is 8 entries (six messages, the term `-term` and
the attribute `.term`, 282 B): `greeting` (`Hello, { $who }!`),
`farewell`, `signed-off` (with the `.term` attribute), `-term = A term`,
`uses-term` (`{ -term } in text`), `uses-term-param`
(`{ -term(param: "x") } in text`) and `pick` (a plural select over
`$count`); the large corpus repeats the two-message shape 200 times
(15.9 KB). Before rhoella-rs#124 the corpus lacked the `-term`
definition, so the term rows measured the missing-term fallback; the
definition was added so they measure real term resolution in every
engine.

## The identical-output precheck

No timing is reported unless the engines agree on the rendered strings:

- `benches/head2head.rs` (`engines_agree_on_the_corpus`) formats every
  message of the corpus through rhoella (both the owned-map and the
  borrowing `format_with_args` entry points) and fluent-rs and asserts
  equality, and the borrowing and owning entry points agree with each
  other, before any measurement runs.
- `tools/fourway.rb` merges the Rust runner's and the Node runner's JSON
  documents, compares every engine's recorded output per row, and exits
  non-zero (failing the `fourway` job) when two engines that render the
  same row disagree, or when a row has fewer than two engines.

## Expected differences between the four engines

The four engines do not implement the same thing; the board records the
comparison honestly:

- **fluent-rs / fluent.js** implement Fluent 1.0 message formatting and
  cover every Fluent row (parse → bundle, variables, plural select,
  terms, term with an argument, cold start) on the identical `.ftl`
  source.
- **ICU4X** publishes no message-formatting runtime on crates.io: `icu`
  2.4.0 has no message formatter module and `icu_experimental` 0.7.0
  carries display names, units, duration, measure, person names,
  relative time, dimension and transliteration — no MF2 or Fluent
  formatter. The ICU4X leg therefore compares the CLDR formatting
  primitives rhoella exposes against the same ICU4X components on the
  same inputs:
  - `icu4x_plural_category` — `rhoella::plural_category("1", "en",
    "cardinal")` against `icu::plurals::PluralRules::category_for(1)`.
    rhoella takes the decimal string a Fluent selector carries (it parses
    the operand itself); ICU4X takes `PluralOperands` (an integer here).
  - `icu4x_number_format` — the Fluent `NUMBER` builtin
    (`rhoella::number_function`) against
    `icu::decimal::DecimalFormatter::format_to_string` on the same
    decimal (`1234567.89`, en-US).
  - `icu4x_list_format` — `rhoella::cldr_data::list` against
    `icu::list::ListFormatter` (Wide, And) on `a, b, c` (en).
  - `icu4x_collation_compare` — `rhoella::cldr_data::collation_compare`
    against `icu::collator::Collator::compare` on `résumé` vs `resume`
    (en). Sort-key bytes differ by design between engines; the order
    (`less` / `equal` / `greater`) is the comparable contract.
  The ICU4X data is ICU4X 2.4's compiled CLDR data; rhoella reads the
  sealed CLDR 49.1.0 package (`tests/cldr-data`). Where the two CLDR
  releases disagree on an output, the precheck fails the row rather than
  reporting a number — the current rows agree.
- **intl-messageformat** implements ICU MessageFormat 1, not Fluent:
  only the rows expressible in both syntaxes are compared
  (`Hello, {who}!` for variables, `{count, plural, one {One item}
  other {{count} items}}` for the plural select, and the cold start =
  construct the formatter + format one message). Terms have no MF1
  equivalent, so those rows show `—`.
- **FormatJS's Rust formatters** (rhoella-rs#146, the Rust ports of
  intl-messageformat) run the same ICU MF1 equivalents:
  `formatjs_icu_messageformat` 0.4.0 (message-level:
  `IcuMessageFormat::try_new` + `format_to_string`) joins the variables,
  plural select, cold start and parse → bundle rows;
  `formatjs_intl` 2.3.0 (catalog/bundle-level: `MessageCatalog::insert` +
  `Intl::try_new` + `format_message_to_string_ref`, compiled messages
  cached in the `IntlCache`) joins the same rows plus the 8- and
  200-message parse → bundle rows (its bundle build formats every
  message once to compile them). Terms and message references have no
  MF1 equivalent, so those rows show `—` for both.
- **`messageformat` 4.1.0** (the Unicode MessageFormat 2 polyfill,
  LDML 48.2 / TC39 `Intl.MessageFormat`-shaped) implements MF2, not
  Fluent or MF1: it runs the rows in MF2 syntax (`Hello, {$who}!`, the
  `.input`/`.match` plural with `:number`, the 8- and 200-message MF2
  equivalents) with `bidiIsolation: 'none'` (the convention the other
  engines measure under) and the draft function registry for `:number`.
  Term rows show `—`.

## Measurement method

- **Criterion rows** (`head2head`, `cold`, `fluent`, `cldr`): criterion
  defaults on the CI runner (100 samples, 3 s warm-up, 5 s measurement,
  median estimate). GitHub-hosted runner absolute times swing ±30–50%;
  the ratios hold. Criterion measures each engine in its own benchmark
  run, so runner drift between runs can flip ties on the 30–70 ns rows
  — the cross-engine gate therefore uses the paired measurement below,
  while the criterion numbers stay the published ones.
- **Four-way rows**: a min-of-rounds batch loop — every round runs one
  batch of iterations per engine in a rotating order, the fastest batch
  per engine is the estimate. This is robust on a loaded host, where a
  mean over a starved runner swings; the batch sizes are fixed in the
  harness (`benches/fourway/src/main.rs`, `benches/fourway/js/fourway.mjs`).
- **Paired cross-engine gate** (`examples/paired.rs`): the same seven
  rows, every round running one batch per engine back to back
  (alternating which engine goes first; the fastest batch per engine
  is its estimate). The clock is **thread CPU time**
  (`clock_gettime(CLOCK_THREAD_CPUTIME_ID)`), so a preempted runner
  adds no wait time to a batch and drift hits both engines alike. Every
  row runs 15 interleaved batches per engine (`--rounds`, default 15;
  the two microsecond rows run longer batches — 150k / 80k iterations —
  so a batch's start-up transient is amortized); a row whose ratio
  lands beyond its tie band is measured again with three times the
  batches (45) **before it can fail** — one noisy batch sequence cannot
  fail the gate, a real regression survives the retry. The printed
  numbers for a re-measured row are the re-measured ones and the row is
  marked `(re-measured: N batches)`. The gate fails when
  `rhoella / fluent-rs` exceeds the tie band: `--tolerance` (default
  **1.02** = 2%, the noise band on the 30–70 ns rows) for the
  nanosecond rows and **1.05** for the two microsecond rows
  (parse → bundle 8 messages, cold start — across runs of the same code
  on shared runners the paired ratio read 0.86× on one run and
  1.04–1.05× on another: a single page fault or cache miss moves a 2 µs
  batch by more than 2%); the exact ratio and band of every row are
  printed. The same identical-output precheck runs first.
- **Allocation profile** (`tests/alloc_profile.rs`): a counting global
  allocator around the bundle build and the cold start, averaged over
  200 iterations; the test asserts rhoella's allocation count is ≤
  fluent-rs's on the 8-message bundle, the 200-message bundle and the
  cold start.

## The quiet-host protocol (local refreshes)

`tools/bench_refresh.rb` refreshes the site's `BENCHMARKS` block from a
quiet host:

```sh
ruby tools/bench_refresh.rb            # load gate + full criterion run (defaults)
ruby tools/bench_refresh.rb --quick    # shortened flags (--warm-up-time 1 --measurement-time 3 --sample-size 20)
ruby tools/bench_refresh.rb --parse-only --host "label" --out bench-refresh.ts
```

- The **load gate** reads the 1-minute load average and refuses when it
  is above half the core count (`--max-load` or `--force` overrides).
- `--baseline NAME` reads a named criterion baseline
  (`--save-baseline NAME` in `bench.yml`); the default is `new`.
- `--out FILE` writes the finished `BENCHMARKS` block (the same shape as
  the site file's `export const BENCHMARKS = { … }`).

The **cross-engine gate** is the paired measurement, runnable locally
too: `cargo run --profile bench --example paired -- --check` (exits 1
when a row is slower than fluent-rs beyond the tolerance; `--tolerance`
and `--rounds` override the defaults).

## The primitive gate (rhoella-rs#143)

The four-way board's ICU4X rows compare rhoella's CLDR primitives —
`plural_category`, the Fluent `NUMBER` builtin, `cldr_data::list` and
`collation_compare` — with ICU4X's formatters on the same inputs. On
the 0.3.78 main run (artifact 52954844704) the rhoella / ICU4X ratios
were plural category 9.9× (109 ns vs 11 ns), number format 7.4×
(480 ns vs 65 ns), list format 80× (3.08 µs vs 38 ns) and collation
compare 44× (9.4 µs vs 215 ns). `ruby tools/fourway.rb
--check-primitives` runs the Rust runner with the gate: it prints each
row's ratio and fails the job when rhoella / ICU4X exceeds the row's
bar. The bars are deliberate multiples of the measured ratios so
shared-runner noise cannot fail the job while a regression toward the
0.3.78 numbers trips them; the plural bar is the widest because ICU4X's
own plural lookup ranges 5.6–11 ns across runner generations while
rhoella's String-returning call stays ~50–60 ns.

Round two (rhoella-rs#163) tightened the number, list and collation
bars: the optionless `NUMBER` default-decimal fast path formats
`1234567.89` in one pass (177 → 35.7 ns locally; ICU4X 56–86 ns on CI),
the list composer writes nested patterns into one buffer without the
per-level `format_pair` Strings (153 → 116 ns locally), and the root
collation comparison runs on stack scratch buffers with a direct ASCII
weight table and an ASCII contraction-starter bitmap (832 → 298 ns
locally for "résumé" vs "resume", ICU4X 215–251 ns), plus the integer
plural operand parse in one pass. The number row now runs at or ahead of ICU4X; list and
collation sit within ~1.2–2.1× (local fourway gate run: number 0.47×,
list 2.03×, collation 1.67×, plural 7.83× — all within their bars).

| row | 0.3.78 ratio | bar | what changed |
|---|---:|---:|---|
| plural category | 9.9× | 13× | the compiled rule tree is cached per language in the Context layer (one Fx-hashed lookup; no per-call `(String, String)` key allocation); the override table is probed without hashing while empty; the plain-integer operand parses in one pass (rhoella-rs#163) |
| number format | 7.4× | 2× | optionless fast path (no per-option map hashing — one pass over the options otherwise); the static en-US `NumberData` built once (OnceLock) instead of eleven Strings per call; digits/exponent rounding without the scaled-`Dec` clone or digit-string round trip; grouping and digit mapping in place; pre-sized output buffer; no `value.clone()`; the plain non-negative decimal with ≤3 fraction digits formats in one pass into one String (rhoella-rs#163) |
| list format | 80× | 3× | the five resolved pattern slots cached per requested locale in the Context layer (one Fx-hashed lookup, no manifest scan or locale-key resolution per call); `format_pair` substitutes in one pass into a pre-sized String (the sequential-replace quirk for a `{1}` inside the first item stays on the slow path); the cached patterns are composed under the guard without an Arc clone and the nested groups write into one buffer without per-level Strings (rhoella-rs#163) |
| collation compare | 44× | 2.5× | the comparator cached per requested locale (no manifest key scan / subtag ladder per call); one-buffer canonical decomposition (no per-codepoint Vec); combining-class fast path below U+0300; Fx-hashed collation maps; contractions carry their parsed sequence (no hex re-parse per attempt); allocation-free element comparison on both the root and tailored paths; a `compare_str` entry point for the string surfaces; the root comparison decomposes and builds elements on stack scratch buffers, ASCII weights come from a direct table, and an ASCII contraction-starter bitmap skips the `sequences` hash lookup (rhoella-rs#163) |

The per-requested-locale Context caches are bounded (at most 512
locale spellings, keys up to 64 bytes; longer or further spellings
take the uncached path), and every cache clears with the data source
like the rest of the Context layer.

## What the CI gate enforces

`.github/workflows/bench.yml` runs on every push to `main` and every
pull request touching `src/`, `benches/`, `Cargo.toml`, `Cargo.lock` or
the workflow:

1. **Regression gate** (`critcmp main pull-request`): a benchmark slower
   than the main baseline by more than +25% fails the run; 10–25% is
   reported in the PR comment without failing (runner noise makes
   tighter gates false-positive).
2. **Cross-engine gate** (`cargo run --profile bench --example paired --
   --check`): rhoella must be ≤ fluent-rs on every head-to-head row —
   parse → bundle (8 and 200 messages), format variables / plural
   select / term / term with an argument, cold start — measured paired
   and interleaved in one process (thread CPU time, fastest of fifteen
   batches per engine; a row beyond the tie band is re-measured with 45
   batches before it can fail). A row slower than fluent-rs beyond its
   tie band (1.02× on the nanosecond rows; 1.05× on the two microsecond
   rows — parse → bundle 8 messages, cold start) fails the run with the
   row, both times, the ratio and the band printed; the
   identical-output precheck runs before any number.
3. **BENCHMARKS refresh**: the job writes `bench-refresh.ts` (the block
   the site publishes, host "GitHub Actions ubuntu-latest runner
   (x86_64)") and uploads it as the `bench-refresh-<event>` artifact;
   the main-push run's artifact is the source for updating
   `rhoella.github.io/src/lib/benchmarks.ts`.
4. **Four-way board** (`fourway` job): runs `ruby tools/fourway.rb
   --check-primitives` (Rust runner via `cargo`, Node runner via `node`;
   `npm ci --prefix benches/fourway/js` installs `@fluent/bundle`,
   `intl-messageformat` and `messageformat`), fails on an
   identical-output mismatch, gates the four ICU4X primitive rows
   against their ratio bars (above), and uploads `fourway-board.json` /
   `fourway-board.md` and writes the board to the job summary. The
   Fluent and MF1/MF2 rows' timings are recorded, never gated on noise.

The test job additionally runs `tests/alloc_profile.rs`, whose
assertions keep rhoella ≤ fluent-rs on allocation counts.

## The cold-start allocation diet (rhoella-rs#163)

The four-way board's cold-start row (parse a Fluent file into a bundle
and format one message) showed rhoella behind FormatJS's Rust ICU
formatter (1.33 µs vs 972 ns on the 0.3.80 CI run). A counting-allocation
profile of the 8-message corpus attributed most of the cost to
per-resource heap traffic, and the parser now carries the following
shape (allocations per call, `tests/alloc_profile.rs`):

- **Element arena** — every parsed pattern's `SpanElement`s live in one
  contiguous arena per resource (`Resource::arena`); a pattern is a
  `(base, start, len)` run over it, selectors are arena indices and
  select-arm keys are spans of the section bytes (no key `String`, no
  `from_utf8_lossy`). A pattern's own elements stage on an inline stack
  (`Staged`, first 8 slots inline) and move to the arena as one run when
  the pattern closes, so nested arms never split the parent's run.
- **Plain-span fast path** — the first (cold) format no longer
  materializes the leaf message into owned `Element`s: a requested
  pattern made only of text runs and variables formats straight from
  the spans.
- **Inline storage** — the staging stack, the bundle locale (tags up to
  23 bytes) and the linear store's first resource sit inline; a
  single-resource bundle allocates no resource-list vector.
- **Lazy parser errors** — parser errors are recorded as source ranges
  and rendered into `BundleError` only when `Bundle::errors()` is read.
- **Word-at-a-time scanning** — `scan_line` (line end, indent,
  blankness, brace/quote balance) and the text-run scan use an inline
  8-byte SWAR step instead of a per-byte loop or a library call.
- **Plural integer fast path** — plain integer inputs evaluate the
  compiled plural rule tree on `i128` values directly.

The 8-message bundle build drops from 23 allocations (1 realloc) to 8,
and the cold start from 28 (1 realloc) to 9 — fewer allocations than
fluent-rs on every `tests/alloc_profile.rs` row. The paired cross-engine
gate and the primitive gate are unchanged.
