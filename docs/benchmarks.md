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
| `benches/scaling.rs` (criterion) | rhoella, fluent-rs 0.17 | the scaling series (rhoella-rs#176): parse → bundle at 8 / 200 / 2,000 / 20,000 messages (`Throughput::Bytes`) and formatting every message of the 200-message corpus (`Throughput::Elements`, 400 definitions) | `cargo bench --bench scaling` in the `bench` job (PR and main); refreshed through `ruby tools/bench_refresh.rb --scaling` |
| `benches/fourway/` + `benches/fourway/js/` + `tools/fourway.rb` | rhoella, fluent-rs, ICU4X (`icu` 2.4), fluent.js (`@fluent/bundle` 0.19.1), intl-messageformat 13.1.0, FormatJS Rust (`formatjs_icu_messageformat` 0.4.0, `formatjs_intl` 2.3.0), `messageformat` 4.1.0 (MF2) | the four-way board: the same rows across the Rust and JS ecosystems, the newer rivals (rhoella-rs#146), plus the ICU4X CLDR-primitive comparison (plural category, number format, list format, collation compare, case mapping, grapheme/word/sentence boundaries) — the eleven ICU4X rows are gated (`--check-primitives`, see "The primitive gate") | `ruby tools/fourway.rb --check-primitives` in the `fourway` job of `.github/workflows/bench.yml` |
| `examples/paired.rs` | rhoella, fluent-rs 0.17 | the cross-engine gate: the same seven head-to-head rows, measured **interleaved in one process**; a borderline row is re-measured with more batches before it can fail (see below) | `cargo run --profile bench --example paired -- --check --json paired.json` in the `bench` job (and `bench-arm64`); the JSON report is uploaded as the `paired-<event>.json` artifact |
| `tests/alloc_profile.rs` | rhoella, fluent-rs | allocation count / bytes per bundle build and per cold start (a counting global allocator) | `cargo test --test alloc_profile` in the `test` job (asserts rhoella ≤ fluent-rs on every row) |
| `examples/alloc_report.rs` | rhoella, fluent-rs | the allocation / memory board as JSON (`alloc-report.json`, rhoella-rs#176): allocations, reallocations and bytes per bundle build (8 and 200 messages), per cold start and per warm format of one message, plus the rhoella-only phase breakdown | `cargo run --release --example alloc_report -- --out alloc-report.json` in the `bench` job; uploaded as the `alloc-report-<event>.json` artifact |
| `examples/prims.rs` | rhoella only | a local probe of the primitive-gate calls — plural, number, list, collation, case mapping and the segmentation boundaries (min-of-rounds thread CPU time per call) | `cargo run --release --example prims` |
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
  - `icu4x_case_upper` / `icu4x_case_lower` — `rhoella::case_map` against
    `icu::casemap::CaseMapper::uppercase_to_string` / `lowercase_to_string`
    on an 85-character ASCII sentence (en).
  - `icu4x_case_upper_turkic` — `"istanbul"` upper in `tr` (both output
    `İSTANBUL`, the dotted İ through the Turkic SpecialCasing entries).
  - `icu4x_case_fold` — `"Straße, Fußgänger, İstanbul"` folded in en
    (`ß` → `ss`, `İ` → `i` + U+0307) through `CaseMapper::fold_string`.
  - `icu4x_grapheme_boundaries` — `rhoella::grapheme_boundaries` against
    `icu::segmenter::GraphemeClusterSegmenter` over a 208-character
    corpus (combining marks, emoji ZWJ sequences, flags, Hangul, CRLF,
    repeated eight times).
  - `icu4x_word_boundaries` — `rhoella::word_boundaries` against
    `icu::segmenter::WordSegmenter::new_auto` over a 232-character
    Latin corpus (contractions, digits, punctuation — dictionary-free
    for both engines).
  - `icu4x_sentence_boundaries` — `rhoella::sentence_boundaries`
    against `icu::segmenter::SentenceSegmenter` over a 195-character
    corpus (periods, questions, exclamations, an abbreviation).
    rhoella reports boundary offsets in Unicode code points and ICU4X
    in bytes; the row's recorded output is the byte offset of every
    boundary for both engines (identical, checked by the precheck).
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
  cold start. `examples/alloc_report.rs` runs the same profile and
  writes it as JSON (see "The allocation report").
- **Scaling rows** (`benches/scaling.rs`): criterion defaults (100
  samples, 3 s warm-up, 5 s measurement) for every row; see "The
  scaling series" for the corpus sizes and the throughput record.

## The quiet-host protocol (local refreshes)

`tools/bench_refresh.rb` refreshes the site's `BENCHMARKS` block from a
quiet host:

```sh
ruby tools/bench_refresh.rb            # load gate + full criterion run (defaults)
ruby tools/bench_refresh.rb --quick    # shortened flags (--warm-up-time 1 --measurement-time 3 --sample-size 20)
ruby tools/bench_refresh.rb --parse-only --host "label" --out bench-refresh.ts
ruby tools/bench_refresh.rb --parse-only --scaling --host "label" --out scaling-refresh.ts
```

- The **load gate** reads the 1-minute load average and refuses when it
  is above half the core count (`--max-load` or `--force` overrides).
- `--baseline NAME` reads a named criterion baseline
  (`--save-baseline NAME` in `bench.yml`); the default is `new`.
- `--out FILE` writes the finished block (the same shape as the site
  file's `export const BENCHMARKS = { … }` / `export const SCALING = { … }`).
- `--scaling` emits the `SCALING` block (rhoella-rs#176) instead of
  `BENCHMARKS`; the run command includes `--bench scaling`, so a full
  local refresh writes the data for both blocks.

The **cross-engine gate** is the paired measurement, runnable locally
too: `cargo run --profile bench --example paired -- --check` (exits 1
when a row is slower than fluent-rs beyond the tolerance; `--tolerance`
and `--rounds` override the defaults; `--json PATH` writes the report
described below).

## The primitive gate (rhoella-rs#143)

The four-way board's ICU4X rows compare rhoella's CLDR primitives —
`plural_category`, the Fluent `NUMBER` builtin, `cldr_data::list`,
`collation_compare`, `case_map` and the UAX #29 segmentation boundaries —
with ICU4X's formatters on the same inputs. On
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
plural operand parse in one pass.

Round three (rhoella-rs#174/#175) added the seven case-mapping and
segmentation rows and took another pass at the four original primitives
(measurements: this host, the fourway harness, main at 478fd4d against
the branch, back to back — the host was loaded, so absolute times swing,
the before/after pairs were taken within minutes of each other):

- **case mapping** — the ASCII fast path maps `upper` / `lower` / `fold`
  over the bytes when the text is pure ASCII and the locale is not
  Turkic (the tables' only ASCII SpecialCasing entries are the Turkic
  i/I pairs and the Lithuanian `More_Above` conditionals, which need a
  following combining mark); `title` keeps the UAX #29 word-boundary
  algorithm with an ASCII byte pass; the general path pushes `char`s
  straight into the output String (no `Vec<u32>` round trip), folds
  without a code point vector, and skips the context machinery when no
  code point of the text carries a SpecialCasing entry. ASCII upper
  512 → 28 ns, lower 527 → 27 ns, fold 235 → 83 ns, Turkic upper
  112 → 73 ns (ICU4X 72 ns — the Turkic i/I entries stay on the table
  path).
- **segmentation** — the break-DFA symbol lookup over the BMP reads a
  two-level page table (deduplicated 256-code-point blocks) instead of
  binary-searching the symbol ranges per character, the DFA matcher
  cache is keyed by kind then locale key so the root-chain lookup
  borrows its key (no per-call `String` allocation, no artifact read),
  and the symbol/boundary buffers are pre-sized. Grapheme
  2189 → 876 ns (ICU4X 1221), word 2568 → 521 ns (ICU4X 1370),
  sentence 1952 → 391 ns (ICU4X 682).
- **collation compare** — the inline stack scratches (`CpsScratch`,
  `ElsScratch`) are uninitialized (`MaybeUninit`): a compare no longer
  zeroes ~3.5 KB per call. The root comparator additionally builds a
  precomposed-Latin table (U+0080–U+024F) at assemble: the elements of
  every context-free code point (the code point does not decompose and
  is no contraction head or tail, or its decomposition is a starter
  plus marks none of which is a contraction head or tail) are served by
  direct offsets, so a string whose code points are all ASCII or
  precomposed Latin emits straight from the tables — no decomposition,
  no reorder walk, no contraction scan; the contraction participants
  (`l`/`L` and `·`) stay on the general path. 182 → 45 ns locally,
  ICU4X 108 ns (0.42×; was 1.71×).
- **list format** — one scan per table and the cache slot falls out of
  the two indices; `compose_list` computes the size estimate and scans
  the items for braces in one pass; the clean patterns are compiled at
  load into literal/placeholder step lists (plan per slot, cached with
  the patterns), so the hot composer walks steps instead of scanning
  each pattern for `{` per call. 41 → 30 ns locally, ICU4X 20 ns
  (1.50×; was 1.99×; the first CI run of the round, before the plan
  compilation, read 2.17× on a newer runner generation — ICU4X 21.7 ns,
  rhoella 47.1 ns). The Context mutex plus the owned String
  return are the floor: ICU4X's formatter borrows compiled data without
  a lock, while rhoella deliberately keeps every compiled object behind
  the Context lock (the Context architecture ruling); the list row sits
  at ~1.5–2.2× across runner generations, which is why its bar is 2.5×
  rather than 2×.
- **plural category** stays at its floor — documented honestly, not
  changed: the two locks (the override table read and the Context
  mutex) plus the owned `String` return cost ~26–60 ns, while ICU4X's
  plural lookup ranges 3.5–11 ns across runner generations. The bar
  stays 13×.

| row | before | ratio after | bar | what changed |
|---|---:|---:|---:|---|
| plural category | 9.9× (0.3.78) | 6.6–8.2× | 13× | unchanged architecture; the floor is the two locks + the owned String return |
| number format | 7.4× (0.3.78) | 0.42–0.46× | 2× | unchanged since round two (default-decimal fast path) |
| list format | 80× (0.3.78) | 1.50× | 2.5× | single scan per table, one-pass compose, load-compiled pattern plans (rhoella-rs#175) |
| collation compare | 44× (0.3.78) | 0.45× | 1.6× | uninitialized stack scratches + precomposed-Latin table (rhoella-rs#175) |
| case upper / lower | — | 0.05× | 1× | ASCII byte fast path + direct char output (rhoella-rs#174) |
| case upper (tr) | — | 1.01× | 4× | the Turkic table path stays (i/I entries; no ASCII shortcut) |
| case fold | — | 0.44× | 2× | direct char output, no code point vector (rhoella-rs#174) |
| grapheme boundaries | — | 0.72× | 3× | BMP page table, borrowed cache key, pre-sized buffers (rhoella-rs#174) |
| word boundaries | — | 0.38× | 2.5× | same |
| sentence boundaries | — | 0.57× | 3× | same |

(old bars: number 2× and plural 13× unchanged from round two; list
3× → 2.5×, collation 2.5× → 1.6×; the seven new rows start with bars of
4–20× headroom over their first measurements. The first CI run of this
round read list 2.17× — a newer ubuntu runner generation where ICU4X's
list row dropped from 40 to 21.7 ns while rhoella's lock-bound call
went 56 → 47 ns — so the list bar stayed generous at 2.5×.)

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
   tighter gates false-positive). The `scaling` bench target is part of
   the same `cargo bench` invocation (`--bench fluent --bench cldr
   --bench head2head --bench cold --bench scaling`), so its rows ride in
   the same critcmp comparison automatically.
2. **Cross-engine gate** (`cargo run --profile bench --example paired --
   --check --json paired.json`): rhoella must be ≤ fluent-rs on every
   head-to-head row —
   parse → bundle (8 and 200 messages), format variables / plural
   select / term / term with an argument, cold start — measured paired
   and interleaved in one process (thread CPU time, fastest of fifteen
   batches per engine; a row beyond the tie band is re-measured with 45
   batches before it can fail). A row slower than fluent-rs beyond its
   tie band (1.02× on the nanosecond rows; 1.05× on the two microsecond
   rows — parse → bundle 8 messages, cold start) fails the run with the
   row, both times, the ratio and the band printed; the
   identical-output precheck runs before any number. The JSON report is
   written before the gate exits (a failing run still leaves its
   evidence) and uploaded as the `paired-<event>.json` artifact.
3. **BENCHMARKS and SCALING refresh**: the job writes `bench-refresh.ts`
   (host "GitHub Actions ubuntu-latest runner (x86_64)") and uploads it
   as the `bench-refresh-<event>` artifact, `scaling-refresh.ts` via
   `bench_refresh.rb --scaling` as the `scaling-refresh-<event>.ts`
   artifact, the paired-gate report as `paired-<event>.json`, and the
   allocation report (`examples/alloc_report.rs`, run in the bench
   profile) as `alloc-report-<event>.json`. The main-push run's
   artifacts are the source for updating
   `rhoella.github.io/src/lib/benchmarks.ts`.
4. **Four-way board** (`fourway` job): runs `ruby tools/fourway.rb
   --check-primitives` (Rust runner via `cargo`, Node runner via `node`;
   `npm ci --prefix benches/fourway/js` installs `@fluent/bundle`,
   `intl-messageformat` and `messageformat`), fails on an
   identical-output mismatch, gates the eleven ICU4X primitive rows
   against their ratio bars (above), and uploads `fourway-board.json` /
   `fourway-board.md` and writes the board to the job summary. The
   Fluent and MF1/MF2 rows' timings are recorded, never gated on noise.
5. **arm64 lane** (`bench-arm64` and `fourway-arm64` jobs, push to
   `main` and `workflow_dispatch` only — the x86_64 lane stays the PR
   gate): see "The arm64 benchmark lane (rhoella-rs#177)" below.

The test job additionally runs `tests/alloc_profile.rs`, whose
assertions keep rhoella ≤ fluent-rs on allocation counts.

## The scaling series and the allocation report (rhoella-rs#176)

### `benches/scaling.rs` — the scaling series

The gate measures an 8-message and a 200-message bundle; the scaling
bench shows how parse → bundle and format-all grow across two and a half
orders of magnitude, rhoella against fluent-rs on the head2head corpus
(identical-output precheck on every message before the format-all group
is measured):

- `scaling/parse` — parse → bundle at four corpus sizes: the 8-entry
  small corpus (282 B) and the large corpus generator at 200 / 2,000 /
  20,000 units — 15.9 KB / 171 KB / 1.83 MB. The generator is the
  head2head one (`large_source(n)`: `n` repetitions of a two-message
  unit `msg{i}` + `msg{i}a`, 2n message definitions; the row labels keep
  the head2head naming: "200 messages" is the 15.9 KB corpus). Each row
  declares `Throughput::Bytes` (criterion reports MB/s), so the
  linearity of the per-byte cost is visible: on the landing main-push
  run (ubuntu-latest x86_64) rhoella parsed at 380.9 / 567.9 / 597.0 /
  315.3 MB/s across the four sizes against fluent-rs 265.3 / 209.2 /
  222.9 / 134.5 MB/s — the 8-message row is fixed-cost dominated, and
  the 20,000 row's per-byte drop on the 4-core runner is the
  cache/allocation cost of a 1.83 MB source (the local aarch64
  validation run stayed flat at ~860–910 MB/s up to 20,000 units).
- `scaling/format-all` — format every message of the 200-message corpus
  per iteration: the 400 message definitions of 15.9 KB (`msg{i}` with
  `{ $arg{i} }` and the `{ msg{i}a }` reference, and the plain-text
  `msg{i}a`), each with the one argument its pair uses. The row declares
  `Throughput::Elements(400)` (messages formatted per iteration) — the
  indexed/materialized path's per-message cost.

Criterion 0.5 carries one throughput quantity per benchmark row, so the
parse rows declare bytes and the format-all row declares elements; the
`SCALING` block derives MB/s for every parse row from `bytes / median`
and the per-message time from `median / messages` for format-all. Run
time: criterion defaults are kept for every row — at the largest size a
single iteration is a few milliseconds, so criterion takes at most one
iteration per sample and the row costs about its warm-up plus
measurement time (criterion takes fewer than 100 samples for the 20,000
row on the CI runner and says so); the bench adds about 100 s on the CI
runner (1 min 43 s on the PR run). On the landing main-push run the
format-all row measured 57 ns (rhoella) vs 60 ns (fluent-rs) per
message (0.97×).

`tools/bench_refresh.rb --scaling` reads the criterion medians and the
harness's own throughput record (`target/criterion/<row>/<baseline>/
benchmark.json`) and emits the `SCALING` block
(`export const SCALING = { … }`, written to `scaling-refresh.ts` in the
`bench` job and uploaded as the `scaling-refresh-<event>.ts` artifact):

```ts
rows: [{ group, bench, messages, bytes, rhoella, fluent, ratio, rhoellaMBps, fluentMBps }, …]
formatAll: { group, bench, messages, rhoella, fluent, ratio, rhoellaPerMessage, fluentPerMessage }
```

`messages` is the row's label count on the parse rows (8 / 200 / 2,000 /
20,000) and the formatted-message count on `formatAll` (400); `bytes`
is the exact `.ftl` source size; `ratio` is `rhoella / fluent-rs`;
`rhoellaMBps` / `fluentMBps` are 10^6 bytes per second.

### `examples/alloc_report.rs` — the allocation report

The same counting-allocator profile as `tests/alloc_profile.rs`, written
to `alloc-report.json` for the `alloc-report-<event>.json` artifact:

```json
{ "iterations": 200,
  "rows": [ { "label": "bundle (8 messages)",
              "rhoella": { "allocs": 8.0, "reallocs": 0.0, "bytes": 2578.0 },
              "fluent":  { "allocs": 28.0, "reallocs": 1.0, "bytes": 7664.0 } }, … ],
  "breakdown": [ { "label": "new + locale",
                   "rhoella": { "allocs": 0.0, "reallocs": 0.0, "bytes": 0.0 } }, … ] }
```

Counts are per call, averaged over 200 iterations. `rows` are the
comparable head-to-head rows — `bundle (8 messages)`, `bundle (200
messages)`, `cold start (8 messages)` and `format one message` (a warm
format of `greeting`); `breakdown` is the rhoella-only phase breakdown
(`new + locale`, `+ add_resource` at both sizes) the allocation-diet
work reads. An example run (local aarch64): bundle 8 messages rhoella
8.0 allocs / 2,578 B vs fluent-rs 28.0 / 7,664; bundle 200 messages 3.0
/ 90,772 vs 813.0 / 548,156; cold start 9.0 / 2,610 vs 31.0 / 8,576;
format one message 1.1 allocs / 39 B vs 1.0 / 24 B — the two formats are
within one allocation of each other, with a small rhoella overhead in
the format buffer, reported honestly. The `tests/alloc_profile.rs` gate
stays the assertion (bundle builds and cold start); the report is
evidence for the site.

## The arm64 benchmark lane (rhoella-rs#177)

The release ships linux aarch64 builds, so the bench workflow has an
arm64 lane beside the x86_64 one — on GitHub's hosted `ubuntu-24.04-arm`
runner (the label also used by the fleet's aarch64 CI lanes), push to
`main` and `workflow_dispatch` only (PR runs skip it, so the x86_64 lane
remains the PR gate and CI cost is bounded):

- `bench-arm64`: the paired cross-engine gate (`paired -- --check --json
  paired-arm64.json`), the head-to-head and cold criterion rows
  (`cargo bench --bench head2head --bench cold -- --save-baseline
  main`), and `tools/bench_refresh.rb --parse-only --baseline main
  --host "GitHub Actions ubuntu-24.04-arm runner (aarch64)"`; artifacts
  `bench-refresh-<event>-arm64` (the `BENCHMARKS` block measured on
  arm64) and `paired-<event>-arm64.json`.
- `fourway-arm64`: the four-way board (ICU4X primitive rows + the JS
  engines) with `--check-primitives` on arm64; artifact
  `fourway-board-arm64` (`fourway-board-arm64.json` / `.md`). The
  harness was validated building and passing `--check-primitives` on
  aarch64 (Apple silicon) before landing.

Ratios are comparable across architectures; absolute times are not.
The arm64 criterion run is not compared with critcmp (criterion
baselines are per-architecture; there is no arm64 main baseline in the
gate) — the arm64 `BENCHMARKS` block is published beside the x86_64
one, and the paired gate enforces rhoella ≤ fluent-rs on arm64 on its
own. On the landing aarch64 validation run (macOS arm64, Apple
silicon, loaded host — ratios only): paired gate 7/7 within band;
the eight-engine board and all eleven ICU4X primitive rows passed the
identical-output precheck and the ratio bars.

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
