# Changelog

Every notable change is documented here, newest first. The GitHub
Release objects are the canonical record — this file mirrors them
(rhoella/rhoella-rs).

## [v0.3.79](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.79) — 2027-01-01

The 2027 wave: the ICU4X primitive performance gap closed, the TR35 plural laws, the Unicode 18 segmentation corrections, an MCP server, the new benchmark rivals, trust signals, the complete LSP, 285/380 CLDR transforms, the break-DFA fast path and the XLIFF 2.2 binary.

**Primitive performance (rhoella/rhoella-rs#143).** Context caches for the CLDR primitives — plural rules evaluated under the Context lock (`with_compiled_plural_rules`, no Arc clone), per-locale list patterns (nine slots, single-pass `format_pair`), per-locale collation comparators; FxHashMaps and an allocation-free collation element comparison (`compare_str`), fast paths in the number formatter (static en-US data, in-place append). CI four-way results on the four ICU4X rows vs 0.3.78: plural category 109 → 54–66 ns (~2×; 8.5–9.6× of ICU4X), number format 480 → 109–177 ns, list format 3.08 µs → 51–89 ns (~35–60×), collation compare 9.4 µs → 354–562 ns (~17–27×). `benches/fourway --check-primitives` (bars: plural 13×, number 4×, list 4×, collation 5×) gates the job.

**PluralRules findings fixed (rhoella/rhoella#462, the TR35 laws).** `src/plural_rules.rs`: operands discard the sign (`n = |x|`), `a..b` ranges match integer-valued operands only, `category` resolves the full locale through the CLDR subtag ladder (pt-PT's own table wins over pt) and tries the override table under full locale then language. `plural-ranges-oracle.json` shas `d0b29bf5…` (2 of 4,932 rows: be, lt). The ICU4X harness drops the three fixed causes: plural 58,261/58,368 agree, 107 ruled (`icu4x-sr-latn-lookup` only); total **78,205 cases — 77,777 agree, 428 differ, all ruled across 6 causes, 0 undocumented**.

**Unicode 18 segmentation data (rhoella/rhoella-cldr#177, #179).** Fixture synced to rhoella-cldr 0.2.54 (grapheme rule 9.3 overridden to the Unicode 18.0.0 final GB9c text), then 0.2.55 (`break-dfa.json`) and 0.2.56 (line rule 12.1 overridden to the Unicode 18 final LB12a text): the UCD 18.0.0 break tests pass with no rulings. `tests/segmentation.rs` pins the GB9c sequences.

**The break-DFA fast path (rhoella/rhoella-cldr#179).** `src/break_dfa.rs`: the L2/26-135 §9.3.2 `Get_Breaks` state machine over the sealed `break-dfa.json` tables — symbol partitions parsed from the verbatim UnicodeSets (loose matching, string elements), dictionary symbols → fallback, locale overrides as DFA tailorings (line ja/zh/zh-Hant, sentence el, word en-US-POSIX), word ja on the rule engine. The rule interpreter stays the reference and the fallback; the DFA answers through the existing surfaces when the artifact is present. Unit tests replay the UCD 18.0.0 break tests (grapheme 853/853, word 1,944/1,944, sentence 512/512, line 19,346/19,346) and a rule-vs-DFA differential over the 281-case oracle + UCD + a generated corpus; the DFA is 3.7× (grapheme) to 9.6× (line) faster in release (7.6× aggregate).

**`rhoella-mcp` (rhoella/rhoella-rs#144).** A Model Context Protocol server (`src/mcp.rs`, `src/bin/rhoella-mcp.rs`; std + serde_json, newline-delimited JSON-RPC 2.0 over stdio): protocol revision 2026-07-28 (stateless: `server/discover`, cacheable `tools/list`, `-32022` version errors) plus the classic `initialize` handshake (2025-11-25 … 2024-11-05); ten tools — `rhoella_lint`, `rhoella_validate`, `rhoella_format`, `rhoella_extract`, `rhoella_segment`, `rhoella_collate`, `rhoella_transliterate`, `rhoella_convert_unit`, `rhoella_cldr_verify`, `rhoella_conformance`. `src/validate.rs` / `src/extract.rs` share the CLI logic; `cli-binaries.yml` archives carry `rhoella-mcp`; `docs/mcp.md`.

**Four-way board rivals (rhoella/rhoella-rs#146).** `benches/fourway/` adds the FormatJS Rust formatters (`formatjs_icu_messageformat` 0.4.0, `formatjs_intl` 2.3.0) and the JS `messageformat` 4.1.0 MF2 polyfill: 11 rows, identical-output precheck across 8 engines (rhoella, fluent-rs, ICU4X, fluent.js, intl-messageformat, FormatJS-ICU, FormatJS-Intl, messageformat).

**Trust signals (#466), VS Code marketplace readiness, LSP completeness (#145).** `release.yml` attests the `.crate` and the CycloneDX SBOM (`actions/attest-build-provenance` v4.2.2), `cli-binaries.yml` attests the archives/VSIX/SHA256SUMS; `scorecard.yml` (OpenSSF Scorecard v2.6.0), `SECURITY.md`, README trust section. `editors/vscode/` gains `repository`/`homepage`/`bugs`/`icon` + 128×128 `icon.png` + `LICENSE`, and `package-vsix.sh --platform <key> --lsp <path>` bundles the binary (`cli-binaries.yml` builds the universal VSIX plus six platform-bundled variants). The LSP gains completion (messages/terms/variables/functions/options/attributes), signature help, semantic tokens (FTL + MF2), workspace symbols, MF2 outline + `$variable` rename/completion. **Fuzz find fixed**: `render_arg`'s `MessageRef` arm lacked the `on_stack` guard → stack overflow on `n = {n -> [key] Value}` (`tests/cycles.rs`).

**CLDR transforms 285/380 (rhoella/rhoella#470).** `src/transforms.rs`: UnicodeSet string elements `{abc}` (longest-first), `Any-Title`/`Title` (ICU TitlecaseTransliterator via `TransformHost::titlecase`), `\xHH` escapes, quoted backslashes, the width inverse, `$var` resolution in bracket scans, and the key's end-of-text aether (`ether: true`, rhoella/rhoella#479) — 285 of 380 transforms supported; the oracle is the 137-case `ae3d728e…` (20 lookups, 285-id list).

**XLIFF 2.2 in the core and binary (rhoella/rhoella#464).** `src/xliff.rs` ports `Rhoella::Xliff`: XLIFF 2.2 Core + the `pgs:1.0` Plural/Gender/Select module, a strict minimal XML reader, the FTL/MF2 mappings both ways (loss categories, `pgs:switch`/`pgs:case` with tuple expansion), and `rhoella xliff export|import` on the standalone binary (26/26 corpus cases byte-for-byte against the Ruby reference; `tests/xliff.rs`). `src/mf2.rs` carries the MF2 expression source slice and literal quoting needed for the markup reconstruction (462/462 suite + 185 oracle unchanged).

**Fixtures and testsuite.** `tests/cldr-data` synced to rhoella-cldr **0.2.56** (break-dfa, LB12a and GB9c overrides; 1,324 artifacts); vendored testsuite **v0.1.30** (the 119-vector core set incl. selector cycles; the segmentation contract update).

## [v0.3.78](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.78) — 2026-12-31

Editor support, the closing performance wave, the Fluent `DATETIME` builtin, Unicode text segmentation, CLDR transforms and unit conversion, and the ICU4X differential harness — six waves in one release.

**Editor support (rhoella/rhoella#443).** `rhoella-lsp` — a language server over stdio JSON-RPC 2.0 (`Content-Length` framing, `std` + `serde_json` only): diagnostics on open/change (the CST diagnostics with ranges narrowed to the offending id or attribute, duplicate-id warnings, opt-in `checkReferences` cross-reference warnings, MF2 syntax and data-model errors), hover (the definition's signature and `#` documentation comment), definition and references across the workspace's `.ftl` files, prepareRename/rename (message and term ids; `$variables` within the resource), document symbols (the CST outline), quick-fix code actions (insert/remove the `-` term sigil, comment out a junk line), and whole-document formatting through `fmt::format_source`. The tree-sitter grammars for Fluent and MF2 (`editors/tree-sitter/`, generated `src/`, highlight queries, corpus tests, a no-drift CI check) and the VS Code extension `rhoella-lang` (TextMate grammars, language configurations, `vscode-languageclient` launching `rhoella-lsp`). The release archives now carry `rhoella` and `rhoella-lsp`; `cli-binaries.yml` attaches `rhoella-lang-<version>.vsix` and covers it in `SHA256SUMS`.

**Performance (rhoella/rhoella-rs#124).** The three trailing head-to-head rows against fluent-rs 0.17 are closed — parse→bundle 8 msgs, format variables, cold start — and every row is now faster than fluent-rs in the gate: an Fx-hashed message/term id index replacing SipHash, a single-borrow `indexed()` fast path, a lazily resolved default function registry, a stack-allocated slot cache for leaf messages on the cold path, parse capacity hints with a reused attribute scratch and a boxed `SpanCallArgs`, a plain-ASCII string-literal fast path, inline scope and term frames with borrowed term arguments, a single-`Text` term fast path, and `cldr::list` borrowing the list-patterns artifact instead of cloning the locales table. The cross-engine gate is now a paired, interleaved measurement (`examples/paired.rs`, thread CPU time, 15 batches, re-measured 3× beyond the 1.02× tie band) so runner drift cannot flip a row; the four-way board (`benches/fourway/`, Rust and Node runners, `tools/fourway.rb`, the `fourway` job) compares rhoella, fluent-rs, ICU4X primitives, fluent.js and intl-messageformat with an identical-output precheck; `tests/alloc_profile.rs` pins rhoella ≤ fluent-rs allocations (8 msgs 23 vs 28, 200 msgs 404 vs 813, cold start 28 vs 31).

**Fluent `DATETIME` + extended `NUMBER` (rhoella/rhoella#441).** `src/fluent_functions.rs` implements the Ruby reference's function pipelines in the core: `DATETIME` (ISO-8601 input with offset→UTC conversion, `dateStyle`/`timeStyle`, component skeletons through CLDR availableFormats, hour cycles, time-zone names, fractional seconds, day periods, the `DATETIME()` fallback and the loud `CldrError`) and the extended `NUMBER` (signDisplay, significant digits, style percent/currency/unit with currencyDisplay/unitDisplay, notation scientific/engineering/compact with compactDisplay, numberingSystem, useGrouping). `tests/fluent_functions.rs` replays the 299-case oracle byte-identically (166 NUMBER + 133 DATETIME).

**Unicode text segmentation (rhoella/rhoella#442).** `src/segmentation.rs` evaluates the sealed CLDR 49.1 rule chains (`segmentation-rules.json`) over the UCD 18.0.0 property tables (`unicode-properties.json`) — the TR35 pattern syntax, UnicodeSet algebra, numeric rule order, the ignore/remap rules, textual variable inheritance and the locale override sections — and exposes `grapheme_boundaries`, `word_boundaries`, `sentence_boundaries`, `line_break_opportunities` (code point offsets) and `segment`. `tests/segmentation.rs` replays the 281-case oracle.

**CLDR transforms and unit conversion (rhoella/rhoella#445).** `src/transforms.rs` (the CLDR transform-rule engine over `transforms.json` + `unicode-properties.json`; 265 of 380 transforms supported) exposes `transforms`, `transform_lookup` and `transliterate`; `src/unit_conversion.rs` (exact rational arithmetic over `unit-conversion.json`, mixed-unit chains, unit preferences) exposes `convert_unit`, `convert_unit_to_parts`, `convert_unit_to_preferred` and `unit_quantity`. The UnicodeSet/property machinery moved to `src/unicode_set.rs` and the normalization tables to `src/norm.rs` + `src/norm_table.rs` (generated by `tools/gen_norm_table.rb`). `tests/transforms.rs` (119 cases + 19 lookups + the 265-id supported list + 4 errors) and `tests/unit_conversion.rs` (600 cases + 11 errors) replay the oracles byte-identically. New `FluentError` variants `UnknownTransform`, `UnsupportedTransform`, `UnknownUnit`, `IncompatibleUnits`, `UnitConversion`, `Argument`.

**ICU4X differential harness (rhoella/rhoella-rs#126).** `benches/icu4x/` compares rhoella against ICU4X 2.4 (`icu` 2.4.0, compiled data CLDR 49.0.0) on plural category, collation order, date skeleton output shape and display names — 78,205 cases, 77,550 agree, 655 differ and all 655 are ruled by the documented expected-difference taxonomy (9 causes), 0 undocumented; the `icu4x` job of `bench.yml` runs it with `--check`. The test fixture moves to rhoella-cldr 0.2.52 (the `@missing` Line_Break / East_Asian_Width defaults) and the vendored testsuite to v0.1.24 (`surfaces.json` regenerated with all four legs wired — 179 surfaces, the 12 #442/#445 rows filled in every leg's column).

## [v0.3.77](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.77) — 2026-12-31

Assurance gates (rhoella/rhoella-rs#127). CI gains four gates beside the test suite: a Miri job over the pure core subset (`nfd::tests`, the plural-rule decimal parse and the in-memory sealed-package seam — the mmap readers stay outside, Miri does not execute mmap); ASan smoke of every fuzz target (20 s each) and TSan smoke of the thread-shared `fluent_bundle`/`mf2`/`cst` targets (15 s each); mutation testing of the pinned module set (`src/nfd.rs`, `.cargo/mutants.toml`) with `tools/mutation_gate.py` failing on any missed mutant or failed build (timeouts count as caught; the nfd unit tests gain Hangul-range and canonical-ordering cases so all 51 mutants are caught); and `cargo deny check` (`deny.toml`: advisories with the dev-only `unsafe-libyaml` advisory as the recorded exception, the license allowlist — MIT/Apache-2.0/BSD-2-Clause/Unicode-3.0/Zlib — wildcard bans and source policy). The release workflow runs the supply-chain gate and attaches a CycloneDX SBOM (`cargo cyclonedx`) to the version's GitHub Release before the crates.io publish. The cross-leg public surface parity matrix arrives with rhoella-testsuite v0.1.20: `testsuite/surfaces.json` (167 surfaces; 121 shared by all four legs) is generated from the four legs' sources and the wasm exports by `rhoella/tools/surface_manifest.rb`, and `tests/surface_parity.rs` diffs the crate's extracted surface against the matrix's `rust` column — a surface added to or removed from the crate without the matrix fails the test, and a matrix row claiming a surface the crate no longer exports fails too.

## [v0.3.76](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.76) — 2026-12-31

The standalone `rhoella` CLI and `rhoella fmt` (rhoella/rhoella-rs#125). `src/bin/rhoella.rs` ships a `rhoella` executable in the crate (`cargo install rhoella`) carrying the Ruby gem CLI's semantics — `lint`, `validate`, `cldr verify`, `cldr locales`, `doctor` produce the gem's output lines and exit codes (the corpus lint run reports 168 files / 448 records, the validate findings match the reference; `tests/cli.rs` mirrors the gem's `spec/cli_spec.rb` expectations) — plus `rhoella extract`, a JSON catalog stub of each message's id, attributes, variables and references. `src/fmt.rs` (`rhoella::fmt::format_source`, `is_canonical`) is the canonical formatter: LF endings and one trailing newline, `id = value` spacing, four-space attribute indent, one blank line between entries, `{ $var }` placeables, multiline selects with the `*` default arm; pattern text is never reflowed (continuation indentation is part of the value) and literals re-emit as `{"..."}` escaped. Every formatted message is re-parsed and compared with the original message tree — a value whose canonical layout would not re-parse keeps the next-line dedent form or its original block — and sources with parse errors are refused with the parser diagnostics. `tests/fmt.rs` pins idempotence and the CST round-trip over the vendored corpus (77 error-free files format, 91 with parse errors are refused). `.github/workflows/cli-binaries.yml` attaches per-platform binaries to every GitHub Release — linux x86_64/aarch64 gnu+musl, macOS x86_64/aarch64, Windows x86_64/aarch64 — as `rhoella-<version>-<target>.tar.gz` with a `.sha256` beside each and a combined `SHA256SUMS`.

## [v0.3.75](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.75) — 2026-12-30

Baked JSON trees (rhoella/rhoella#440, rhoella-cldr 0.2.49 — the second slice of the zero-copy binary artifacts wave): `src/json_tree.rs` maps the nested-family binaries (`json-tree-v1`, magic `RHJT`: deduplicated string table, int/float tables, entry table, node table with consecutive child slots) by reference through an mmap, structurally validated at load: `ensure_artifact` materializes the whole document from the binary instead of parsing JSON text, `verify()` dispatches the format (`annotation-map-v1`, `json-tree-v1`, the UCA root's `BakedRoot`) and skips the JSON parse of every baked artifact's source on little-endian hosts, and the accessors read one subtree by key path — `artifact_subtree` / `artifact_keys` — so `unit_name`/`unit_pattern`/`unit_compound_pattern`, `currency_*`, `display_name`, `calendar_symbols*`, `time_zone_*`/`metazone_name`, `subdivision_name(s)` materialize only the requested record, never a whole artifact (the `subdivision-names.json` 1.2 MB clone and the per-call whole-locale value clones are gone). The wasm leg, in-memory packages and big-endian hosts keep the JSON path. The test fixture moves to rhoella-cldr 0.2.49 (571 binaries; the crate payload excludes every `.bin`).

## [v0.3.74](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.74) — 2026-12-30

Behavior-suite skips closed (rhoella/rhoella#444, rhoella-testsuite v0.1.19). Message references isolate per the canonical upstream expectation: `bar = { foo } Bar` with `useIsolating` renders `\u2068Foo\u2069 Bar` (nested references compose), matching fluent.js; bare term references and string literals stay unisolated (the upstream Rust suites). The behavior runner overrides the three upstream `skip: true` flags the engine now meets (`isolating.yaml`'s message-reference, date-typed variable and complex interpolation cases) and the two suite-level cyclic-selector flags, and gates the counts against the pin (175 pass, 4 skipped: the ruled `bomb` suite plus three documented upstream skips — a new skip fails the run). The vendored testsuite moves to v0.1.19 (`upstream/behavior/manifest.json`: the fluent-rs commit `0f87afbbc3fe7d20c61a3fc75cb5d0e123aefdda` — still upstream HEAD — fixture hashes, counts and rulings; `RUNTIME-CONTRACT.md` rewritten). Found by the `mf2` fuzz target in the same CI run: a number literal with a huge exponent (`22200846463E11031248`) expanded into an 11-million-digit plain decimal and hung the formatter (libFuzzer timeout). The number functions now bound the plain expansion — at most 1,000 integer digits and a scale of 1,000 — and report out-of-range operands as a bad operand (the literal-source fallback), in the reference and every port; three oracle cases and `tests/mf2.rs::huge_number_literals_are_bad_operands_not_hangs` pin it.

## [v0.3.73](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.73) — 2026-12-30

Baked annotation maps (rhoella/rhoella#440, rhoella-cldr 0.2.48): `src/annotation_map.rs` maps `annotations/<locale>.bin` and `annotations-derived/<locale>.bin` (`annotation-map-v1`, magic `RHAN`) by reference through an mmap and serves `emoji_annotation` / `emoji_derived_annotation` from a binary search over the sorted emoji keys (no JSON parse on the first lookup), and `emoji_annotations` / `emoji_derived_annotations` by materializing the map from the binary. `verify()` dispatches the baked format (annotation maps are structurally validated; the UCA root keeps `BakedRoot`), and skips the JSON parse of an artifact's source when its baked binary was validated (the JSON text is still read and seal-checked) — the wasm leg and big-endian hosts parse every artifact and serve JSON, as before. The test fixture moves to rhoella-cldr 0.2.48 (155 binaries). Found by the `mf2` fuzz target in CI: `parse_iso_date` sliced date-shaped literal operands at fixed byte offsets before checking they were ASCII, so a multibyte character inside `:date` / `:time` input panicked ("end byte index 10 is not a char boundary"). The parser now reads every field from bytes and reports a bad operand, as the reference does; `tests/mf2.rs` pins the crash input and each field position.

## [v0.3.72](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.72) — 2026-12-30

The baked UCA root falls back to the sealed JSON source on big-endian hosts. The binary (`collation/root.bin`) is little-endian: `BakedRoot::from_mmap` rejects big-endian hosts, so `verify()` failed there with "the baked UCA root is little-endian only on this host" and the first `collation_compare` with "malformed baked artifact" (found by the rhoella-py 0.3.68 wheel smoke on manylinux-s390x). On a big-endian host `verify()` now seal-checks the raw baked bytes (sha256 + the declared byte size — the endian-neutral half, a tampered file is still loud) and `baked_collation()` returns `None` so `collation_table()` serves the sealed `collation/root.json` (the same fallback as the wasm leg). Little-endian hosts are unchanged: the mmap reads the binary and its structural validation still runs. The seal check is one helper (`verify_baked_seal`) shared by both paths.

## [v0.3.71](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.71) — 2026-12-30

The rhoella-cldr 0.2.47 surfaces (CLDR 49.1.0). `subdivision_names(locale)` / `subdivision_name(code, locale)` (rhoella/rhoella#435): the CLDR cldr-subdivisions-full display names through the subtag ladder — the record carries `names` (code → display name: `ad02` → "Canillo", `gbeng` → "England"; the full 5,425-name table on `en`, the localized entries the other locales define, 3 in most), `locale` and `inherited_from`; `None` for a locale the package carries no names for (bo, eo, nb, xh) or an unknown code. `number_patterns(locale)` (rhoella/rhoella#436): the remaining number config beside `number_symbols` — `scientific_pattern` (`#E0`, `[#E0]`, `#`), the rational patterns (`rational_pattern` `{0}⁄{1}`, `rational_integer_pattern`, `rational_integer_pattern_alt`, `rational_usage`) and `misc_patterns` (`approximately`, `atLeast`, `atMost`, `range`). `locale_display_pattern(locale)` (rhoella/rhoella#437): `locale_pattern` ("{0} ({1})"), `locale_separator` ("{0}, {1}") and `locale_key_type_pattern` ("{0}: {1}") from the display-names artifact. The test fixture moves to rhoella-cldr 0.2.47 (CLDR 49.1.0; four `date-formats` skeleton weekday patterns fixed in de, de-AT, de-CH, pt). Tests: `tests/subdivision_names.rs`, `tests/number_patterns.rs` and `tests/locale_display_pattern.rs` replay the Ruby-reference oracles; `tests/cldr_sweep.rs` sweeps 34 surfaces × 96 locales.

## [v0.3.70](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.70) — 2026-12-29

The catalog listing API (rhoella/rhoella-rs#117): `Bundle::message_ids(&self) -> Vec<String>` lists every accepted entry's id — messages and terms (terms keep their leading `-`) — in first-seen order, a duplicate id listed once (the first definition wins); `Bundle::message_attributes(&self, id: &str) -> Vec<String>` returns the sorted attribute names of the entry's first definition (empty for an unknown id or a term). This is the reference `Bundle#messages` listing in a read-only shape. The linear store walks its spans directly and the indexed store's `ordinals` are filtered by the id index (both in first-seen order), so listing never materializes anything; `tests/bundle_api.rs` pins the listing before and after the lazy `Linear → Indexed` fold. The API the wasm binding needs to drop its own inventory (rhoella-ts#104).

## [v0.3.69](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.69) — 2026-12-29

The performance round (rhoella/rhoella-rs#111, #112, #113, #114). Tailored collation comparators keep only the tailoring's own weight deltas — singles keyed by code point, contractions by hex spelling — and resolve every other key through the root at emit time: the seven-field copy of the root table (~24 MB) is gone. A baked tailored comparator shares the root comparator's mmap (`Arc<BakedRoot>`, `Collation::baked_root`) instead of mapping and hashing the file again, and the tailoring artifact deserializes straight from its sealed text (`load_artifact_text`) instead of the cached `Value` tree and a clone. Measured on the full rhoella-cldr 0.2.46 package: the tailored `ja` first call +25 MB → +4 MB RSS (the root's own first call is +3 MB) and 38.6 → 16.1 ms. `verify()` parses-and-drops: each artifact is read, seal-checked and parsed into a temporary value that is dropped — verification never fills the parsed cache — 966 → 86 MB RSS, 2.6 → 1.8 s; the baked-source special case folds into the same loop. The cold-start allocation diet: `flush_run_span` emits a single-part run straight from `pending` without the `parts` buffer, and `scan_number_body` scans before it builds its text (a `-term` reference allocates nothing). `tests/alloc_profile.rs` counts allocations with a thread-local counting global allocator and guards rhoella ≤ fluent-rs: the 8-message bundle 31 → 22 allocations (fluent-rs 26), 5,457 → 4,545 bytes; the 200-message bundle 804 → 404 (fluent-rs 813); cold start 28 vs 29. `tools/bench_refresh.rb` refreshes the site's head-to-head numbers from a quiet host — a 1-minute load gate (refuses above cores/2), `cargo bench --bench head2head --bench cold`, the criterion medians printed as the `BENCHMARKS` block; the `cldr/verify` bench measures the full sealing pass (`seal-all-artifacts-fresh`).

## [v0.3.68](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.68) — 2026-12-28

The baked UCA root (rhoella/rhoella#398): the collation comparator reads `collation/root.bin` — the UCA root table as sorted little-endian tables (38,443 single code points + 964 contractions, 45,509 elements, 934 combining classes, assigned ranges) — by reference through an mmap (`src/baked.rs` `BakedRoot`; `Collation::with_baked`; `Collation::is_baked`), sealed in the package manifest's new `baked` map (`rhoella-cldr` 0.2.46). Weight lookups binary-search the mapped key tables and read element slices in place (`Element` is `#[repr(C)]`, little-endian hosts). The JSON path stays the fallback: a package without the baked entry (or an in-memory text package, or the wasm leg) serves from `collation/root.json` as before. `verify()` checks every baked seal and keeps a baked artifact's JSON source out of the parsed cache (seal + parse only). Measured on the full package: the first `collation_compare` 138 ms / +109 MB RSS → 18 ms / +3 MB; a tailored comparator 27 ms / +24 MB (the tailoring's seven-field copy of the root — a later slice); `verify()` 3.6 s / 1,045 MB → 1.76 s / 959 MB. New dependency: `memmap2` 0.9, target-gated to non-wasm32 targets (the wasm build carries none).

## [v0.3.67](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.67) — 2026-12-28

The cold path and the wasm core (rhoella/rhoella-rs#103, rhoella/rhoella-ts#97). `Bundle::format_with_args(id, &[(&str, &str)], attribute)` and `format_into_with_args` take a borrowed `(name, value)` slice scanned linearly beside the owned map entry points — the all-string host case allocates nothing for its arguments (the head-to-head `format/variables` row: 403 vs 364 ns in 0.3.63, now 51 vs 50 ns). The bundle's lazy `Linear → Indexed` fold indexes message ids only; the **first format on an unindexed bundle scans the spans directly** (no index, no id strings) and materializes just the transitive reference closure of the message it formats (`MessagesView::Linear`), the second format folds to the id index. `has_message` reads spans directly; `parse_resource` no longer preallocates 64 message slots; `set_locale` allocates once; the materialized cache stores `MatMessage` inline. Head-to-head cold start (bundle + format one message): 1.628 µs vs fluent-rs 1.315 µs (was 1.44× at 0.3.66); plural select 160 vs 247 ns, term 55 vs 71 ns, term-with-arg 61 vs 101 ns. `benches/cold.rs` is the new cold-start breakdown bench in the bench gate.

The `unicode-normalization` dependency is replaced by the core's own tables: `src/nfd.rs` implements canonical decomposition and canonical ordering (UAX #15) from baked arrays — the Ruby reference's `Collation::NFD_DECOMPOSITIONS` / `CANONICAL_COMBINING_CLASSES` (`src/nfd_table.rs`, written by `tools/gen_nfd_table.rb`; 2,081 decompositions, 3,450 code points, 968 combining classes; 31 KB) — serving the MF2 canonical equivalence key (the NFD form, equality only, the Ruby reference's worker-Ractor key) and the collation comparator's decomposition. The two Unicode case-mapping sites become ASCII (`useGrouping` compares with `eq_ignore_ascii_case("false")` — the reference's `casecmp`; the MF2 `:currency` option `to_ascii_uppercase` under its existing ASCII guard). Measured with wasm-pack: the core's data segment 174,855 → 80,879 bytes and the `-Oz` module 523,884 → 421,584 bytes (wasm-bindgen output 892,117 → 781,126).

## [v0.3.66](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.66) — 2026-12-27

Host functions for MessageFormat 2 (rhoella/rhoella#411): the Rust core gains a host-function registry beside the builtins — `mf2_format_with_functions` / `mf2_format_parts_with_functions` take an `Mf2HostFunctions` map; `Mf2HostFunction::resolve(operand, options, ctx) -> Option<Arc<dyn Mf2HostValue>>`; `Mf2HostValue` carries the Ruby reference's `Value` hooks (`format` — `Err((type, message))` is a format error — `unwrap_value`, `part_type`, `parts`, `selectable`, `matches`, `better_than`, `is_ltr`, `as_any` for downcasting); `Mf2HostContext` emits recoverable errors; host names win over the builtins, and a host function sees the fallback operand itself (a builtin's operand-fallback rule stays). The official Unicode MessageFormat 2 conformance suite now runs in the crate: `tests/mf2_suite.rs` replays `testsuite/mf2/*.json` — the vendored rhoella-testsuite v0.1.18 copy of `unicode-org/message-format-wg` `test/tests` at `f7de92a0593b`, 462 cases — with the suite's own assertions (`exp`, `expParts`, `expErrors` in order) and **462/462 pass** (259 string, 20 parts, 462 error assertions); the suite's test-only functions (`:test:function`, `:test:select`, `:test:format`) are host functions in the test, never in the library. The vendored testsuite moves to v0.1.18 (and catches up from v0.1.16).

## [v0.3.65](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.65) — 2026-12-27

Plural-rule evaluation is compiled (rhoella/rhoella-rs#101, the head-to-head bench's one red row: plural select was ~20x fluent-rs). Each locale's CLDR plural rules are parsed once into a condition tree (operands joined by and/or; range lists, moduli, `!=`) and kept in the Context layer — keyed by (language, plural table), shared behind an `Arc`, and cleared with the rest of the Context on every change of the data source; a category lookup now parses the number's operands and walks the tree instead of re-parsing the rule strings and resolving the locale on every call. Host override rules (`plural_rules::rule_overrides`) still win and compile on the fly; the decimal operand path builds its numerator without string concatenation. An in-run A/B over every rule in the CLDR fixture (99 rules x 34 numbers, compiled tree vs the string evaluator) matches decision-for-decision, and the rule evaluation is ~30x faster. The parity, plural-range (4,932 cases), behavior and cldr suites are unchanged.

## [v0.3.64](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.64) — 2026-12-27

MessageFormat 2 is now the full Unicode specification (rhoella/rhoella#405; the Ruby reference's `docs/messageformat2.md` is the contract). `mf2_format` implements the specification's ABNF grammar (unquoted literals and the full Unicode name classes, markup, attributes, the `s`/`o` whitespace rules with bidi marks, NFC name/key comparison through `unicode-normalization`), the data-model validation (`FluentError::DataModel(type)` — duplicate-declaration, duplicate-option-name, duplicate-variant, missing-fallback-variant, missing-selector-annotation, variant-key-mismatch), `.match` pattern selection (exact numeric keys, CLDR plural/ordinal keywords, `select=plural|ordinal|exact`, catch-all precedence), the default function registry — `:string`, `:number` (intl-NumberFormat options and rounding over the sealed CLDR number symbols/patterns), `:integer`, `:percent`, `:offset`, `:currency` (locale currency pattern, display forms, currency fraction digits), `:date`/`:time`/`:datetime` (ISO literals, CLDR date skeletons and calendar symbols), plus `:spellout`/`:ordinal` — `u:dir`/`u:id`, the Default Bidi Strategy (now the default: LRI/RLI/FSI … PDI per the locale's CLDR layout direction), the specification's fallback shapes and the recoverable error list. New API: `mf2_format_with(source, params, locale, isolation)` (the text plus `Vec<Mf2Issue>`), `mf2_format_parts(...)` (the structured parts as JSON), `Mf2Value` params (`Text`, `Number`, `Bool`), `Mf2BidiIsolation`; `FluentError` gains `DataModel(String)`. `tests/mf2.rs` replays the version-2 oracle (`tests/mf2-oracle.json`, 182 cases: `want`, `errors` in order, `parts`, data-model and syntax errors) — the Ruby reference passes 462/462 of the official unicode-org conformance suite on the same semantics.

## [v0.3.63](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.63) — 2026-12-23

The Context architecture (owner ruling 2026-12-23): the CLDR state splits into two explicit layers behind the one lock — `Data` (the source location, the sealed manifest, the in-memory artifact texts and the parsed artifacts; global read-only content, shared by every caller) and `Context` (the state compiled FROM the data — the RBNF rule groups and the root + tailored collation comparators; immutable `Arc` objects, cleared whole whenever the source changes: `set_data_dir`, `load_cldr_data_text`, and conservatively `set_artifact_text`). The public API is unchanged; unit tests pin the layer contract (a source change drops both layers together; replacing an artifact drops the compiled groups).

## [v0.3.62](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.62) — 2026-12-23

The wasm crate's removal from this repository lands after v0.3.61's release (rhoella/rhoella#266): `crates/wasm` (`rhoella-wasm`) is gone from the tree — the WebAssembly build lives in the TypeScript runtime's repo (rhoella/rhoella-ts `crates/wasm`, shipped inside the `rhoella` npm package as the `rhoella/wasm` export) — with its CI job and README section, and the core crate's `exclude` list drops the dead `crates/**` path. Registry metadata: `Cargo.toml` carries the crate's `keywords`, `categories`, `documentation` and `homepage`, so crates.io lists the crate with its topics and docs link. No library API changed — `src/` is the v0.3.61 source.

## [v0.3.61](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.61) — 2026-12-20

The in-memory CLDR data source for hosts without a filesystem (rhoella/rhoella#266): `rhoella::cldr_data::load_cldr_data_text(manifest)` then `set_artifact_text(path, text)` per artifact supply the sealed package from host strings — the same manifest and sha256 seal verification as the directory source (a tampered artifact is refused while the manifest is attached). The wasm crate (`crates/wasm`, `rhoella-wasm`) moved to the TypeScript runtime's repo — rhoella/rhoella-ts.

## [v0.3.60](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.60) — 2026-12-20

The concrete syntax tree and the incremental parser (rhoella/rhoella#271): `rhoella::cst` — `parse(source)` (the lossless, span-carrying CST: contiguous entries with comment/blank trivia, message nodes with id/id_span/attributes and junk; code-point spans, 1-based line/column), `print` (round-trip), `diagnostics` (the parser's error records with line/column/span) and `CstStream` (`feed`/`finish` — the incremental parser: chunk boundaries never split a node, the emitted entries equal `parse` of the whole input). `tests/cst.rs` replays the oracle (`tests/cst-oracle.json`: 39 fixtures + 11 chunked stream runs + 4 diagnostics).

## [v0.3.59](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.59) — 2026-12-20

Runtime collation options and collation-based string search (rhoella/rhoella#270): `CollationOptions` — `strength` (primary .. identical), `case_level`, `case_first` (upper/lower override), `numeric` digit ordering and `ignore_punctuation` — over the 7-field element view of both comparator modes: `collation_compare_with` (the optioned level streams), `collation_sort_key_with` (the fixed-width v2 eight-byte-token key) and `collation_search` (the first match as code-point offsets). `tests/collation_options.rs` replays the ICU-gated oracle (`tests/cldr-data/collation-options-oracle.json`: 12 option sets x 1,540 pairs and 16 search vectors).

## [v0.3.58](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.58) — 2026-12-19

MessageFormat 2 — the v1 core subset (rhoella/rhoella#269): `rhoella::mf2_format(source, &params, locale)` (plus `rhoella::mf2::parse` for the AST) — patterns, escapes, placeholders, `.input`/`.local` declarations, the mapped `:number`/`:string`/`:spellout`/`:ordinal` registry and the fallbacks (a syntax error is `FluentError::Parse`). `tests/mf2.rs` replays the 67-case oracle (`tests/mf2-oracle.json`).

## [v0.3.57](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.57) — 2026-12-19

Differential fuzzing (rhoella/rhoella#264): the fuzzing-corpus replay (`tests/fuzz_corpus.rs` — the reference-generated corpus `tests/fuzz-corpus.json`: construction-error records, has_message answers, format results) and the CLDR all-locales sweep (`tests/cldr_sweep.rs` — 31 locale surfaces × 96 baked locales, `tests/cldr-data/cldr-sweep.json`). Fix found by the fuzzer: the junk-line construction error `desc` now carries the reference's wording — `junk line "<line>"` — where the core emitted the raw line text alone (every other leg follows the reference).

## [v0.3.56](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.56) — 2026-12-19

The WebAssembly build (rhoella/rhoella#266): `crates/wasm` (`rhoella-wasm`) compiles the core to wasm with wasm-bindgen — `WasmBundle` (`new(locale)`, `add_resource(source)`, `format(id, attribute, vars)`, `has_message(id)`, `errors()`) over the same Bundle contract as the native bindings; a Node smoke test (`crates/wasm/test.cjs`); a `wasm` CI job builds the crate (`wasm-pack build crates/wasm --target nodejs`) and runs the smoke. The core crate's `exclude` list gains `crates/**` (the wasm crate ships as its own package).

## [v0.3.55](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.55) — 2026-12-19

The performance gate (rhoella/rhoella#268): criterion benches now cover the sealed CLDR layer too (`benches/cldr.rs` — the seal verification over the fixture tree and the per-surface lookups; the `bench` workflow runs `cargo bench --bench fluent --bench cldr` in the same critcmp gate). The CLDR lookups borrow the cached, seal-verified artifact values instead of cloning the whole artifact per call: `plural_rules` ~94 → 5 µs, `unit_name` ~645 → 11 µs, `display_name` ~120 → 10 µs, `number_format` ~100 → 4 µs (darwin arm64, release). The parse residual (~1.5× fluent-rs) is the owned-text tree shape and is documented in the README (closing it is an API-level borrowed-message change).

## [v0.3.54](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.54) — 2026-12-19

The rgScope supplemental (rhoella/rhoella#261): `cldr_data::rg_scope()` returns the 16 ordered rgPath XPath declarations from the CLDR repository's supplemental rgScope.xml (an XML-only supplemental, not projected into cldr-json) — the region-grouped value arrays (currencyData/fractions, calendarPreferenceData, weekData, timeData, measurementData, unitPreferenceData). Fixture to rhoella-cldr v0.2.41; the 16-path rg-scope oracle pins the surface.

## [v0.3.53](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.53) — 2026-12-19

The numbers.json families (rhoella/rhoella#254, #260, #262): `cldr_data::compact_decimal_formats(locale)` returns the short/long compact decimal magnitude maps ({style → magnitude → count → pattern}); `cldr_data::compact_decimal_pattern(locale, magnitude, count, style)` one pattern (the count falls back to other; `en` 1000 short → "0K", `fr` 1000 long count "1" → "mille"; None for an unknown style, magnitude or locale); `cldr_data::currency_spacing(locale)` the before_currency / after_currency rules (currency_match, surrounding_match, insert_between); `cldr_data::number_symbols_for(locale, numbering_system)` the per-numbering-system symbol record (the five symbols + the decimal, percent and currency standard patterns; `ar`/`arab`, `hi`/`deva`, `zh`/`hanidec`, …). Fixture to rhoella-cldr v0.2.40; the 738-case numbers-families oracle pins the surface.

## [v0.3.52](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.52) — 2026-12-19

The cldr-misc families (rhoella/rhoella#255-#259): `cldr_data::locale_layout(locale)` returns the locale's text-direction facts (`character_order` left-to-right / right-to-left, `line_order` top-to-bottom) through the subtag ladder; `cldr_data::context_transforms(locale)` / `cldr_data::context_transform(locale, usage, context)` the usage → context → transform maps (`fr` languages/ui_list_or_menu → "titlecase-firstword"; the data-less locales take `{}`); `cldr_data::character_labels(locale)` / `character_label(locale, key)` / `character_label_pattern(locale, key)` the character-label maps (`digits` → "digit", `strokes_count_one` → "{0} stroke"); `cldr_data::typographic_names(locale)` / `typographic_name(locale, code)` the axis/style/feature names (`ital` → italic, `ital-subtype-1` → cursive, `de` → "Kursivstellung"); `cldr_data::exemplar_characters(locale)` the characters record. Fixture to rhoella-cldr v0.2.39; the 3,681-case cldr-misc oracle pins the surface.

## [v0.3.51](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.51) — 2026-12-18

The last extension surfaces (rhoella/rhoella#248-#251): `cldr_data::locale_keywords(locale)` parses the BCP 47 `-u-` extension (`de-u-co-phonebk` → {"co": "phonebk"}, `en-US-u-ca-gregory-nu-latn` → {"ca": "gregory", "nu": "latn"}, valueless keys → true, multi-subtag values joined with "-", None without a `-u-` extension); `cldr_data::segmentations(locale)` / `cldr_data::sentence_suppressions(locale)` read the segmentation metadata (SentenceBreak suppressions `en` 151, `de` 241, `es` 164, `fr` 82, `it` 45, `pt`, `ru`; variables; segment_rules); `cldr_data::unit_gender(unit, locale, form)` and `cldr_data::unit_grammatical_pattern(unit, count, locale, form, grammatical_case)` expose the units grammatical variants (`length-kilometer`/`de` → masculine; dative/other → `{0} Kilometern`); `cldr_data::emoji_derived_annotation(emoji, locale)` / `emoji_derived_annotations(locale)` the derived emoji annotation maps (77 locales, per-key ladder fallback). Fixture to rhoella-cldr v0.2.38; the 123-case extensions oracle pins the surface.

## [v0.3.50](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.50) — 2026-12-18

The person names (rhoella/rhoella#245): `cldr_data::person_names(locale)` returns the locale's personNames record through the subtag ladder — the `givenFirst` / `surnameFirst` lists, the default `formality` and `length`, the space replacements, the `initial` / `initialSequence` patterns, the `personName` pattern graph and `sampleName`; `cldr_data::person_name_order(locale)` the locale's default name order (`givenFirst` or `surnameFirst`); `cldr_data::person_name_pattern(locale, order, length, usage, formality)` one pattern from the graph (defaults: the locale's order / length / formality, the `referring` usage). Fixture to rhoella-cldr v0.2.37; the 287-case oracle pins the surface.

## [v0.3.49](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.49) — 2026-12-18

The BCP 47 keyword registry and the subdivision/zone aliases (rhoella/rhoella#242): `cldr_data::bcp47_keyword(key)` returns one extension keyword record (description, optional alias/value_type, the value table — `ca` → calendar: `buddhist` "Thai Buddhist calendar", `gregory` alias `gregorian`; `m0` the transform mechanism) across the `u` and `t` tables, `cldr_data::bcp47_keywords()` the whole baked registry (29 `u` keys, 8 `t` keys, 1,080 values). `cldr_data::subdivision_alias(code)` returns the subdivision alias record (`cn11` → `cnbj`, `lud` → `lucl ludi lurd luvd luwi`) and `cldr_data::zone_alias(zone_id)` the time zone alias record (`Africa/Timbuktu` → `Africa/Bamako`, `CST6CDT` → `America/Chicago`); `None` for unknown codes. Fixture to rhoella-cldr v0.2.36; the 232-case oracle pins the surface.

## [v0.3.48](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.48) — 2026-12-18

The emoji annotations (rhoella/rhoella#239): `cldr_data::emoji_annotations(locale)` returns the locale's annotation map through the subtag ladder (the 78 baked CLDR annotation locales; 65 complete 1,975-entry maps and 13 partial override maps — `en-AU` 310, `en-001` 492, `de-CH` 188, `es-419` 1,405; `en-US` → `en`, `de-AT` → `de`; `None` for `bo`, `eo`, `nb-NO`, `xx`). `cldr_data::emoji_annotation(emoji, locale)` returns one emoji's `{"default": [keywords…], "tts": [name]}` record with per-key ladder fallback (the locale's own map first, then its parent subtag maps: `😀` in `en-AU` → `en`; `😃` → the `en-AU` override) and `None` for an unknown emoji. Fixture to rhoella-cldr v0.2.35; the 385-case oracle pins the surface.

## [v0.3.47](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.47) — 2026-12-18

The grammatical features (rhoella/rhoella#236): `cldr_data::grammatical_features(locale)` returns the locale's nominal grammatical-feature record — `grammatical_case` (`de` → nominative genitive dative accusative; `ru` → 8 cases), `grammatical_gender` (`de` → masculine feminine neuter), `grammatical_definiteness` (`he` → definite indefinite construct), and the `units` scope restricted lists (`ru` units → nominative accusative dative genitive prepositional instrumental) — through the locale ladder; `None` for an unknown locale, `{}` for the twelve featureless locales (`en`, `ja`, `zh`, …). `cldr_data::grammatical_derivations(locale)` returns the `derive_compound`/`derive_component` rules (the `de`/`fr` own records, else the root `und` record), `cldr_data::person_list_gender(locale)` the gender-list policy (`neutral`/`mixedNeutral`/`maleTaints`), and `cldr_data::grammatical_data()` the whole baked record (61 locales, 3 derivations, 55 person-list entries). Fixture to rhoella-cldr v0.2.34; the 154-case oracle pins the surface.

## [v0.3.46](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.46) — 2026-12-18

The language matching (rhoella/rhoella#233): `cldr_data::language_match_distance(desired, supported)` returns TR35's matching distance (MD) over the written language-matching table — the maximized locales compared per subtag (language, script, region): the cluster rules (`en-AU` → `en-GB` 3; `en-US` → `en-GB` 5), the script and language distances (`zh-Hant` vs `zh-Hans` 54; `nb` → `no` 1), the oneway direction (`ja-Hrkt` → `ja-Jpan` 5, the reverse 50), the `*` wildcard defaults (80/50/4), `und` unmaximized (134), and the $variables over their expanded region sets. `cldr_data::language_matching()` returns the whole baked record (381 rules, 6 paradigm locales, 4 match variables). Fixture to rhoella-cldr v0.2.33; the 2,601-case oracle pins the surface.

## [v0.3.45](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.45) — 2026-12-18

The character fallbacks (rhoella/rhoella#230): `cldr_data::character_fallback(code)` returns the ordered substitute strings for a `U+XXXX` code point — `U+00AD` → `-`, `U+2015` → `—` then `-`, `U+00A9` → `(C)`, `U+20B5` → `¢`, `Ȼ`, `GHS`; `None` for an unknown code point. `cldr_data::character_fallbacks()` returns the whole 169-entry map (179 substitute strings). Fixture to rhoella-cldr v0.2.32; the 173-case oracle pins the surface.

## [v0.3.44](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.44) — 2026-12-18

The subdivision containment (rhoella/rhoella#227): `cldr_data::subdivision_contains(code)` returns a container's contained subdivision codes — `GB` → `gbeng gbnir gbsct gbwls`; `US` → 57 subdivisions; the nested `aznx` → `azbab azcul azkan aznv azord azsad azsah azsar`; `None` for an unknown code. `cldr_data::subdivision_container(code)` returns the unique container of a subdivision (`usak` → `US`; `azbab` → `aznx`; `aznx` → `AZ`; `None` for a code no container carries) and `cldr_data::subdivision_containment()` the whole 413-container map (5,046 subdivisions). Fixture to rhoella-cldr v0.2.31; the 5,464-case oracle pins the surface.

## [v0.3.43](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.43) — 2026-12-18

The Windows time zone mapping (rhoella/rhoella#224): `cldr_data::windows_zone(windows_id, territory)` returns the IANA time zone ids for the territory — the zone's territory entry when present (`Eastern Standard Time` / `CA` → `America/Toronto`, `America/Iqaluit`; `US` → `America/New_York`, `America/Detroit`, …), else the `001` default (`Eastern Standard Time` → `America/New_York`); `None` for an unknown Windows zone name. `cldr_data::windows_zones()` returns the whole 142-zone registry (505 territory entries), and `cldr_data::windows_zone_name(iana_id)` the reverse — the Windows zone name for an IANA id (`America/New_York` → `Eastern Standard Time`; `None` unknown). Fixture to rhoella-cldr v0.2.30; the 1,102-case oracle pins the surface.

## [v0.3.42](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.42) — 2026-12-18

The territory containment (rhoella/rhoella#221): `cldr_data::territory_containment(code)` returns the container record — `contains`, the `grouping` / `deprecated` status child lists and `is_grouping` on the six grouping containers (`003`, `202`, `419`, `EU`, `EZ`, `UN`) — from the 35-container hierarchy (`001` World → `019 002 150 142 009`; `021` Northern America → `BM CA GL PM US`); `cldr_data::territory_contains(code)` returns its `contains` list; `cldr_data::territory_containers(code)` the inverse — the containers whose `contains` lists include the code, sorted (`US` → `021`, `UN`; `005` → `019`, `419`). Fixture to rhoella-cldr v0.2.29; the 371-case oracle pins the surface.

## [v0.3.41](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.41) — 2026-12-17

The numbering systems (rhoella/rhoella#218): `cldr_data::numbering_system(code)` returns the registry record — `{"type": "numeric", "digits": "0123456789"}` (`latn`, `arab` → `٠١٢٣٤٥٦٧٨٩`, the astral-plane systems `adlm`/`ahom`/…) or `{"type": "algorithmic", "rules": "roman-upper"}` (`roman`, `hans` → `zh/SpelloutRules/spellout-cardinal`, …) — from the 97-system registry (`cldr_data::numbering_systems`: 78 numeric, 19 algorithmic); `cldr_data::default_numbering_system(locale)` returns the locale's default numbering-system id (`bn` → `beng`, `fa` → `arabext`, `mr` → `deva`, `my` → `mymr`; others `latn`) and `cldr_data::other_numbering_systems(locale)` the `native`/`traditional`/`finance` map (`zh` → native `hanidec`, traditional `hans`, finance `hansfin`) — through the subtag ladder, `None` for unknown. Fixture to rhoella-cldr v0.2.28; the 312-case oracle pins the surface.

## [v0.3.40](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.40) — 2026-12-17

The locale aliases (rhoella/rhoella#215): `cldr_data::canonical_locale(locale)` returns the canonicalized locale id per TR35 Annex C — the canonical syntax (case, variant order, the initial script subtag), the BCP47 legacy-rule replacement (`i-mingo` → `see-x-i-mingo`, `zh-cmn-Hans` → `zh-Hans`, `no-bok` → `nb`), the ordered Alias Rules loop (`iw` → `he`, `sh` → `sr-Latn`, `en-UK` → `en-GB`, `zh-guoyu` → `zh`, `heploc` → `alalc97`) and the Territory Exception (a multi-replacement territory resolves via the language's likely territory — `ru-SU` → `ru-RU`, `en-SU` → `en-RU`). Fixture to rhoella-cldr v0.2.27; the 891-case oracle pins the surface.

## [v0.3.39](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.39) — 2026-12-17

The measurement vocabulary (rhoella/rhoella#212): `cldr_data::measurement_data(locale)` reads the territory-resolved measurementData record — `region`, `measurement_system` (`metric`/`US`/`UK`), `temperature_system` (the temperature-category override where CLDR gives one) and `paper_size` (`A4`/`US-Letter`) — through the locale ladder; `None` for a locale the package lacks. Fixture to rhoella-cldr v0.2.26; the 105-case oracle pins the surfaces.

## [v0.3.38](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.38) — 2026-12-17

The likely subtags (rhoella/rhoella#209): `cldr_data::maximize_locale(locale)` returns TR35's Add Likely Subtags — the most likely full lang-Script-Region form (`zh-TW` → `zh-Hant-TW`, `und-Arab-AF` → `fa-Arab-AF`, `en-ZZ` → `en-Latn-US`; `None` when no lookup entry matches) — and `cldr_data::minimize_locale(locale, favor)` the reverse (Remove Likely Subtags; `"region"` default, `"script"` flips the trial order; an unknown favor is loud). Fixture to rhoella-cldr v0.2.25; the 1,156-case oracle pins the surfaces.

## [v0.3.37](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.37) — 2026-12-17

The parent locales (rhoella/rhoella#206): `cldr_data::parent_locale(locale)` returns the CLDR parent of a locale per the TR35 inheritance — the explicit parentLocale override when one is registered (`en-AU` → `en-001`, `zh-Hant-MO` → `zh-Hant-HK`, `hi-Latn` → `en-IN`), else the nonlikelyScript rule (`ru-Latn` → `und`), else the default truncation (`en-Latn-US` → `en-Latn`, `en` → `und`); always a string. `cldr_data::collation_parent(locale)` reads the collation-component overrides (`yue` → `zh-Hant`) or `None`. Fixture to rhoella-cldr v0.2.24; the 359-case oracle pins the surfaces.

## [v0.3.36](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.36) — 2026-12-17

The unit preferences (rhoella/rhoella#202): `cldr_data::unit_preferences(locale)` reads the territory-resolved record — category → usage → ranked unit list (`{"unit", "geq"}`) — for 15 categories and 41 category-usage pairs, and `cldr_data::unit_preference(category, locale, usage)` returns one ranked list. A usage name the record lacks truncates at the last dash toward `"default"` (TR35: `land-agriculture-grain` → `land`); an unknown category is loud; an unknown locale is `None`. Fixture to rhoella-cldr v0.2.23; the 3,972-case oracle pins the surfaces.

## [v0.3.35](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.35) — 2026-12-17

The day-period rules (rhoella/rhoella#199): `cldr_data::day_period_rules(locale)` reads the `{"format", "selection"}` rule table record, and `cldr_data::day_period(time, locale, rule_type)` maps a `"HH:MM"` 24-hour time to its day period — the fixed `at` points first (noon, midnight), then the covering `from`/`before` interval (midnight-spanning allowed); a locale without a rule table (or an unknown locale) takes the TR35 fallback: `am` before 12:00, `pm` from 12:00. `rule_type` selects `"format"` (the default) or `"selection"`; an unknown type or a malformed time is loud. Fixture to rhoella-cldr v0.2.22; the 1,523-case oracle pins the surfaces.

## [v0.3.34](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.34) — 2026-12-17

The supplemental calendar vocabulary (rhoella/rhoella#196): `cldr_data::calendar_preference(locale)` reads the territory's ordered list of commonly used CLDR calendars (the region resolved through explicit region subtag → likelySubtags region → `001`), and `cldr_data::time_data(locale)` reads the hour-cycle preference record — `preferred` (the `j` symbol's hour cycle) and `allowed` (the tokens in preference order, the `C` selection order), resolved through the locale-ID override then the region then `001`. None for a locale the package lacks. Fixture to rhoella-cldr v0.2.21; the 210-case oracle pins the surface.

## [v0.3.33](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.33) — 2026-12-16

The currency fraction metadata (rhoella/rhoella#193): `cldr_data::currency_fraction(code)` reads the resolved fraction record for a currency — `digits`, `rounding`, `cash_digits`, `cash_rounding` (TR35's defaults applied: cash fields fall to the regular values). A code the table does not list falls to the default record (digits 2, rounding 0); never `None`. Fixture to rhoella-cldr v0.2.20; the 82-case oracle pins the surface.

## [v0.3.32](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.32) — 2026-12-16

The week data vocabulary (rhoella/rhoella#190): `cldr_data::week_data(locale)` reads the resolved weekData record for a locale — `region` (the explicit region subtag, else the likelySubtags region, else `001`), `first_day`, `min_days`, `weekend_start`, `weekend_end` (the territory tables over the `001` defaults) and `week_of_preference` (the language-keyed designation order). None for a locale the package lacks. Fixture to rhoella-cldr v0.2.19; the 105-case oracle pins the surface.

## [v0.3.31](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.31) — 2026-12-16

The plural ranges vocabulary (rhoella/rhoella#187): `cldr_data::plural_range(start, end, locale)` reads the TR35 plural-ranges table — a <start, end> plural-category pair maps to the category of the range ("1–2 days": one+other → other in en; ru one+few → few). Each of start/end is a number (the category derives through the plural rules) or a category name; a pair the table omits — or a locale the table lacks — falls to the TR35 default: the end category. Never `None`; an unknown category name is loud. Fixture to rhoella-cldr v0.2.18; the 4,932-case oracle pins the surface.

## [v0.3.30](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.30) — 2026-12-16

The time zone names vocabulary (rhoella/rhoella#184): `cldr_data::time_zone_name(zone, locale, width, kind)` — the zone's own table name when the locale carries one (CLDR 49: Etc/UTC), else the name of the zone's current metazone; `time_zone_exemplar_city(zone, locale)`; `metazone_name(metazone, locale, width, kind)`; `time_zone_formats(locale)` (the locale's format templates); and `time_zone_metazone(zone)` (the derived current zone → metazone map, 415 zones). Widths `long`/`short`, kinds `generic`/`standard`/`daylight`; an unknown width or kind is loud, an unknown zone/locale/metazone is `None`. Fixture to rhoella-cldr v0.2.17; the 8,197-case oracle pins the surface.

## [v0.3.29](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.29) — 2026-12-16

The non-gregorian calendars (rhoella/rhoella#169): `cldr_data::calendar_symbols_in(locale, calendar)` reads any of the seventeen baked CLDR calendars — gregorian plus the sixteen non-gregorian calendars (`buddhist`, `chinese`, `coptic`, `dangi`, `ethiopic`, `ethiopic-amete-alem`, `hebrew`, `indian`, `islamic`, `islamic-civil`, `islamic-rgsa`, `islamic-tbla`, `islamic-umalqura`, `japanese`, `persian`, `roc`) — each a months/days/dayPeriods/quarters/eras table; `calendar_symbols(locale)` stays the gregorian default. Unknown calendar names are loud (`unknown calendar "…" (gregorian, …)`); a locale the package lacks is `None`. Fixture to rhoella-cldr v0.2.16; the 1,836-case oracle pins the surface.

## [v0.3.28](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.28) — 2026-12-15

The RBNF fraction subset (rhoella/rhoella#170): the evaluator accepts decimal numbers — canonical decimal text ("3.5") or a finite float — through `cldr_data::spellout_decimal` / `ordinal_decimal` (the integer `spellout` / `ordinal` surfaces are unchanged); the `x.x` improper and `0.x` proper fraction rules render the integral part (`<<`), the fraction digits (`>>`), decimal patterns (`=0.0=`), and referenced fraction rule sets (`>%%fractions>`); a decimal in a ruleset with no fraction rule is loud (`no fraction rule for … in … (x.x, 0.x or x.0)`). The 5,360-case `rbnf-fractions-oracle.json` pins the surface.

## [v0.3.27](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.27) — 2026-12-15

The composed-unit vocabulary (rhoella/rhoella#168): `cldr_data::unit_sequence(items, locale, form)` composes already-localized unit quantities over the locale's unit listPattern at the width the form names (long → `unit`, short → `unit-short`, narrow → `unit-narrow`, the `", "` join on a locale miss); `duration_pattern(kind, locale)` reads the durationUnit patterns (hm/hms/ms → “h:mm”/“h:mm:ss”/“m:ss”); `coordinate_unit_name(locale, form)` and `coordinate_unit_pattern(direction, locale, form)` read the coordinateUnit display names and the east/north/south/west templates. Quiet `None` lookups; loud for an unknown form, duration type, or direction. Fixture to rhoella-cldr v0.2.15; the 882-case oracle pins the surface.

## [v0.3.26](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.26) — 2026-12-15

The display-name setting vocabulary (rhoella/rhoella#171): `display_name` gains the `key` (BCP 47 extension-key names — “calendar” → “Calendar”) and `type` (compound “key@value” — “calendar@buddhist” → “Buddhist Calendar”) kinds beside language/script/territory, and `code_pattern(kind, locale)` reads the locale’s “Language: {0}” templates (the {0} stays the host’s to fill). Quiet nil lookups; loud for an unknown kind. Fixture to rhoella-cldr v0.2.14; the 306-case oracle pins the surface.

## [v0.3.25](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.25) — 2026-12-15

The list-pattern width variants (rhoella/rhoella#167): `cldr_data::list(items, locale, conj, style)` accepts `style: "short"` / `"narrow"` beside `"standard"` — CLDR's `standard-short`/`or-narrow`/`unit-short` tables and friends, with a locale lacking the variant falling to the conjunction's base type, then to the bare `", "` join. The error contract stays loud for an unknown style (`unknown list style "compact" (standard, short, narrow)`) and conjunction. The fixture syncs to rhoella-cldr v0.2.13; the 855-case oracle (`list-styles-oracle.json`) pins the surface.

## [v0.3.24](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.24) — 2026-12-15

The date interval formats (rhoella/rhoella#166): `cldr_data::date_interval_patterns(locale, skeleton)` (the skeleton greatest-difference map), `date_interval_pattern(locale, skeleton, greatest_difference)` (the composed pattern — a difference the skeleton lacks resolves to the locale's `intervalFormatFallback`), and `interval_format_fallback(locale)`. The `{0}`/`{1}` placeholders stay the host's to fill; `None` through the subtag ladder and for unknown skeletons (quiet lookups). The fixture syncs to rhoella-cldr v0.2.12 (935 artifacts); the 1,692-case oracle pins the surface.

## [v0.3.23](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.23) — 2026-12-14

Exposes punctuation `resolve`/`metadata` and fixes scriptful `structured_match` (`rhoella/rhoella-rs#51`, mirroring `rhoella/rhoella#162`): a single country-agnostic candidate resolves whether or not a script or non-splitting region was stated (`en-Latn`, `en-Latn-US`, `ja-Jpan`, `ja-Jpan-JP`), while ambiguous (`zh-Hant`, `zho`) and script-crossing (`zh-Hant-CN`) tags still refuse.

## [v0.3.22](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.22) — 2026-12-14

Re-embeds the punctuation family from `rhoella-testsuite v0.1.16` (`rhoella/rhoella#158`): every profile variant binds the full consumer role vocabulary explicitly (`pause.roles` core + optional with `null` where absent, `range.roles` referencing real `forms:` keys everywhere, `dash.roles.flow_break` with explicit `null` under `jpn-Jpan/jis`, `ellipsis.roles.omission`, and `boundary_spacing.roles.cjk_latin_separator` with explicit `between: [cjk, latin]` rules).

## [v0.3.21](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.21) — 2026-12-13

The pause role vocabulary completes (rhoella#134, rhoella-testsuite **v0.1.15**): every profile's every variant binds the full core set — `clause_boundary`, `parallel_clauses`, `word_boundary`, `enumerated_items`, `itemized_items` — with the running/itemized enumeration split (the Chinese 顿号 vs 分号; the English comma vs semicolon; the Japanese 中点 vs the reading comma — the tradition has no semicolon). The embedded family (`src/punctuation_data/`) re-embeds; the lookup vectors' digests move with it and the parity gate verifies them. CI pins the snapshot at v0.1.15.

## [v0.3.20](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.20) — 2026-12-13

The calendar and number families **complete** (rhoella-cldr 0.2.11). The `calendar_symbols` table gains **quarters** (format wide/abbreviated) and **eras** (wide/abbreviated/narrow) — the accessor is the raw table, so the keys flow through unchanged. The derived `number_format` record gains **`patterns.percent`** and **`patterns.currency`** (the standard patterns from the widened `number-symbols.json`; fr's narrow-space percent and suffix currency baked verbatim) — completing the plurimath migration's reader surface (rhoella-cldr#1); the `¤` placeholder stays the host's to fill.

The new oracle (`tests/number_format.rs`, 25 locale records generated by the reference's `tools/number_format_oracle.rb`) pins the whole derived record; the shared cldr-oracle's calendar section is regenerated to the widened tables (the reference's `tools/cldr_oracle_calendar_refresh.rb`).

## [v0.3.19](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.19) — 2026-12-13

The relative-date vocabulary: `cldr_data::date_field_name`, `relative_date` and `relative_time_pattern` read the sealed package's new `date-fields/<locale>.json` family (rhoella-cldr 0.2.10) — field display names ("day" / "jour"), the exact relatives ("today" / "yesterday" / "tomorrow"; fr reaches ±2 with "avant-hier" and "après-demain"), and the future/past relative-time patterns ("in {0} days" / "{0} days ago", per plural category). Rhoella owns the PATTERNS: a relative-time pattern's `{0}` stays the host's to fill (the number-boundary law's sibling). A locale the package lacks is `None` through the subtag ladder; an unknown field, category or direction is a loud CldrError; an offset the locale lacks an exact form for is a lookup miss; and a field that structurally carries no relative-time patterns (weekday is name-only in CLDR) is loud, never silently empty.

The new oracle (`tests/date_fields.rs`, 2,958 cases generated by the reference's `tools/date_fields_oracle.rb`) pins the surface across 25 plural-rule-family locales × 9 fields.

## [v0.3.18](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.18) — 2026-12-13

The date/time format patterns: `cldr_data::date_pattern(locale, kind, format)` and `date_skeleton(locale, skeleton)` read the sealed package's new `date-formats/<locale>.json` family (rhoella-cldr 0.2.9) — the twelve standard patterns (date / time / datetime × full / long / medium / short) and the `availableFormats` skeleton map ("yMd" → "M/d/y", ICU's skeleton API surface). Rhoella owns the PATTERNS: a datetime pattern composes date and time through `{1}`/`{0}`, which stay the host's to fill (the number-boundary law's sibling). A locale the package lacks is `None` through the subtag ladder; an unknown kind or width is a loud CldrError.

The new oracle (`tests/date_formats.rs`, 625 cases generated by the reference's `tools/date_formats_oracle.rb`) pins the surface across 25 plural-rule-family locales.

## [v0.3.17](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.17) — 2026-12-13

The currency vocabulary: `cldr_data::currency_name`, `currency_symbol` and `currency_pattern` read the sealed package's new `currencies/<locale>.json` family (rhoella-cldr 0.2.8 — 306 ISO-4217 codes per locale) — display names ("dollar des États-Unis"), the standard and narrow symbols ("$US" / "$"), and the per-plural-category amount patterns composed as `{0} <name>`. The units family's contract holds: the `{0}` stays the host's to fill, a locale the package lacks is `None` through the subtag ladder, and an unknown form or category and a currency the package does not carry are loud CldrErrors. CLDR's own symbol fallback laws apply: a missing narrow symbol takes the standard one, and a currency CLDR ships no symbol for (TRY and RUB lost theirs) resolves to its ISO-4217 code, as ICU does.

The new oracle (`tests/currency.rs`, 3,900 cases generated by the reference's `tools/currency_oracle.rb`) pins the surface across 25 plural-rule-family locales × 12 codes — and caught a port bug on its first run: the ISO-code fallback fired for a locale the package lacks, where the ladder must return `None`.

## [v0.3.16](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.16) — 2026-12-12

The RBNF ruleset surface: `cldr_data::rbnf_rulesets(locale)` discovers what a locale's baked rules carry — the public rulesets (the single-`%` entries of SpelloutRules/OrdinalRules with the prefix stripped, the names `spellout`/`ordinal` accept) and the roles map (the bake's citation cardinal/ordinal as bare names, null where CLDR has none — 12 locales carry no spellout-ordinal). Private `%%` rulesets stay out: they are mid-word glue that renders nonsense on direct entry, though the resolution still reaches them by bare name. A locale the package lacks is a loud CldrError — the rbnf family's law.

The new oracle (`tests/rbnf.rs`, 14,920 cases generated by the reference's `tools/rbnf_oracle.rb`) pins the discovery tables for all 90 baked rbnf locales and a render per public ruleset × integer sample (14,740 rows). Its headline finding: **no unsupported row** — the evaluator's documented subset covers every public ruleset the package carries, in every locale.

## [v0.3.15](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.15) — 2026-12-12

The units domain lands. The sealed package has carried the CLDR units since v0.2.7; `cldr_data::unit_name`, `unit_pattern` and `unit_compound_pattern` read the vocabulary — display names, per-count patterns (the count derives the plural category through the package's rules) and the compound patterns (per/times/power2/power3, counted powers). The number itself renders on the host (rhoella#36 — the plurimath boundary): the core owns the vocabulary and substitutes nothing, a pattern's `{0}` stays the host's to fill.

The contract: `None` through the subtag ladder for a locale the package lacks (the oracle pins `no` resolving to nothing — the package carries nb); loud CldrErrors for an unknown form/compound/category and a unit the package does not carry — no English fallback. The gate is `tests/units.rs` against `cldr-data/units-oracle.json`: **7,882 cases** generated by the reference's `tools/units_oracle.rb`, plus the loud-error contract assertions. The cldr-data fixture advances to the v0.2.7 bytes; the whole tree is `cargo fmt`-clean.

## [v0.3.14](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.14) — 2026-12-12

A surrogate pair straddling adjacent placeables now pairs: `{"\uD83D"}{"\uDE02"}` renders the astral emoji where the core produced two U+FFFD characters (rhoella-rs#38). Fluent literals decode as UTF-16 units and the reference merges adjacent text, so the high surrogate closing one literal pairs with the low surrogate opening the next; the carry machinery already did the pairing, but both parsers flushed the pending run before every placeable, settling the carry at each boundary. The flush now waits for an element — a merged literal extends the run, output order is unchanged, and the call-argument, selector and select-arm paths are untouched. The pure TypeScript and pure Python legs already rendered the emoji; the core and every native lane built on it now match. The Ruby gem's `native_format_data?` guard has kept these patterns off the native path since the binding landed.

The straddle cases join the message vectors at rhoella-testsuite v0.1.13, gating every leg.

## [v0.3.13](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.13) — 2026-12-12

The parse errors render with the reference's wording and window (#35): every positional message says `at` where the core said `near`, the expected-character message carries the reference's inspect form (`expected "}"`, not `expected '}'`), and the context is the reference's window — ten **characters** back from the position, twenty forward, on character boundaries — where the core opened a byte window ten back and twenty ahead. Day-one port drift, invisible because the error vectors pinned the class and never the message; the Ruby gem's native lane raised different text than its reference on the same malformed pattern.

No behavior change beyond the message text; the Ruby gem's native parity probe (42 malformed-pattern cases against the arbiter through the magnus extension) reports no divergence left, and the message vectors land in the rhoella-testsuite snapshot next.

## [v0.3.12](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.12) — 2026-12-11

The line machine parses in one pass (#33): every line is scanned once (its end, indent, blankness and the brace/quote delta in the same loop), blocks and sections live as byte ranges (no line lists), the common-indent minimum folds in as lines join, the interior-blank decision is deferred to the next non-blank line instead of rescanning forward, and each multi-line section's join appends straight into the resource text — one copy, truncated away again when the section fails to parse. The parse surface is byte-identical: the full suite stays green and an A/B dump over the 39-fixture corpus plus 25 edge cases matches the previous parser exactly.

Measured on the upstream junk-heavy corpus (16.4 KB): ~120 → **~98 µs**; criterion `parse/small` 4.29 → **2.87 µs** and `parse/large-400-messages` 181 → **137 µs** (both p = 0.00); against fluent-rs in one process the residual is **~1.5×** (was 1.6×). No API change.

## [v0.3.11](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.11) — 2026-12-11

The audit corrections wave: the re-embedded `deu-Latn`, `est-Latn` and `rus-Cyrl` profiles carry the 2026-12-11 source audit's four corrections — the deu separator's fabricated DIN section number removed, the deu number-grouping note recording DIN's spaces-for-quantities / points-for-money practice beside the CLDR point, the est profile dropping the false engine-overlay baseline (no i18n-et exists; prescribed from ÕS/EKI), and the rus quote note carrying the Rules § 193 handwritten-vs-printed nuance. Vendors the testsuite snapshot v0.1.11; no API change.

## [v0.3.10](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.10) — 2026-12-11

The eleven-profile punctuation wave: `deu-Latn` and the ITU official languages (`ara-Arab`, `fra-Latn`, `rus-Cyrl`, `spa-Latn`) and `est-Latn` join the embedded family — the full 20-construct inventory with per-construct authorities, and the lookup vectors at 47 lanes verified against the vendored snapshot v0.1.10. The family manifest's legacy projection is restored and guarded.

## [v0.3.9](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.9) — 2026-12-11

The Rust leg of the context wave (#25): `Bundle::has_message` (public messages only; junk and the degenerate no-value shapes never count; a message whose broken attribute was dropped still does), the Overriding ruling (a duplicate message id or function registration records an error and the first definition wins — recorded at the id-index fold, so `add_resource` stays hash-free for the parse profile), Parser error records with attribute-level recovery, and `set_isolating` for the isolation fixtures.

The argument grammar gains what the reference always accepted — nested function calls and member references (`{ IDENTITY(IDENTITY(1)) }`, `{ IDENTITY(foo.attr) }`) — in both the owned-tree and span parsers.

The behavior runner becomes a full mirror of the reference runner: no more wholesale suite skips, the same harness function registry, the same construction-error check and test-level skip handling — **172 asserts passing, 7 skipped**, exactly the reference (rhoella-testsuite v0.1.9).

The punctuation loader replaces the pre-identity alias ladder with the reference's structured component match (exact → the seal's legacy map whole with a warning → language alias / script EXACT / country refinement); the 24 lookup vectors reproduce unchanged.

## [v0.3.8](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.8) — 2026-12-10

The punctuation drift guard asserted `zho-Hant-TW`/`zho-Hant-HK` twice against the vendored suite — an editing accident from the identity wave (#23). Test-only; the family manifest, the vectors, and the loader are untouched.

## [v0.3.7](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.7) — 2026-12-09

The per-locale **CLDR delimiters** surface joins the Rust core (rhoella-cldr 0.2.7, rhoella#93's follow-up): `rhoella::delimiters(locale)` / `cldr_data::delimiters` — quotation_start/end and alternate_quotation_start/end, read through the seal from the package's delimiters family; None for locales the package lacks (the fallback law, like plurals and number symbols).

The tests' cldr fixture gains the delimiters family (97 artifacts sealed into the fixture manifest alongside the 353) and the test asserts the CLDR 49 en bytes through the seal.

## [v0.3.6](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.6) — 2026-12-09

The punctuation profiles re-key to **written-language codes** (ISO 24229): `jpn-Jpan`, `zho-Hans`, `zho-Hant-TW`, `zho-Hant-HK`, `eng-Latn` — each carrying `languageCode` + `scriptCode` (required, validated against the key) and an optional `countryCode`. The loader resolves by **components**, never by stripping subtags: the exact key → the seal's legacy map (whole conversion with a loud warning — a Hant tag can never inherit the Simplified mapping) → the structured match (the language exactly or through a language-level alias, the script EXACTLY, the country refining first; a bare language, a bare script, and an unresolvable region ambiguity are the named misses).

The document override tier joins: `profile(locale, variant, overrides)` — a String override selects a whole form from the construct's own forms map (`selected_form` records it — the 甲式/乙式 example selects), an object merges structurally, and anything else is the loud `PunctuationError`. The materialize step flattens each construct's default form at load.

The vectors ride the new identity: 24 lookup lanes. **133 pass / 46 skipped**, matching the other runners (rhoella-testsuite v0.1.8).

## [v0.3.5](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.5) — 2026-12-08

The bundle-level **transform** option joins the Rust core (rhoella#93's conformance wave): `Bundle::with_transform` — a callable applied to the pattern's TEXT elements at format time, never to string literals, number literals, variables, function results or variant keys. The span machine gains the `Literal` part kind: a string literal's decoded units ride the run as a LITERAL segment (the carry still crosses, so surrogate pairs straddle literals), the merged run materializes as `Element::TextTagged { text, spans }` (char-space spans; a pair straddling a text↔literal boundary belongs to the span it starts in).

Default: no transform, no behavior change — all 11 test binaries green, the resolution vectors byte-identical. The behavior suite's last skip class is closed: **133 pass / 46 skipped**, matching the Python and TypeScript runners (rhoella-testsuite v0.1.7).

## [v0.3.4](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.4) — 2026-12-08

The construct-typed punctuation profiles join the Rust core (rhoella#93): `rhoella::punctuation(locale, variant)` plus the `punctuation_data` module (`locales`, `variants`, `profile`, `verify`, `canonical_json`, `profile_digest`) — lazy, checksum-verified against the bundled family's own seal, deep-validated against the fixed construct inventory, resolved through the reference's alias ladder. A miss is the named `PunctuationError`, never a silent fallback to another locale's punctuation.

The vectors reproduce byte-for-byte: every (locale, variant) lookup resolves to the same canonical-JSON sha256 the Ruby reference computed (compact separators, keys sorted recursively — cross-checked across the Ruby, Rust and Python serializers). The bundled family is asserted equal to the vendored suite snapshot (rhoella-testsuite v0.1.6), which now carries ja, zh-CN, zho-Hant-TW and zho-Hant-HK.

## [v0.3.3](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.3) — 2026-12-07

### Added

- `Message.references`: the message and term ids a parsed value pattern references, in first-occurrence order — selectors and their arms included, attributes excluded (the Ruby reference's `Message#references`). Advances rhoella/rhoella#17 for the Rust surface.

Patch release: 0.3.1 (the locale-aware raw-format entry point) and 0.3.2 (the fluent isolation option) remain on crates.io.

**Full Changelog**: https://github.com/rhoella/rhoella-rs/compare/v0.3.0...v0.3.3

## [v0.3.0](https://github.com/rhoella/rhoella-rs/releases/tag/v0.3.0) — 2026-12-04

### Removed (rhoella/rhoella#36)

- `number_profiles` module and the `render_number` / `render_number_delta` / `resolve` / `set_profiles_data_dir` re-exports; `tests/profiles.rs` + `tests/profiles-data/**`.
- The profile-only `serde_yaml` and `bigdecimal` dependencies (the dev `serde_yaml` for the behavior fixtures stays).

Numbers render in plurimath; the crate keeps the CLDR config (`number_format`, `number_symbols`) and the sealed-package surfaces (collation tailorings, display names, spellout/ordinal/list/plurals).

## [v0.2.4](https://github.com/rhoella/rhoella-rs/releases/tag/v0.2.4) — 2026-12-04

### Added

- **Collation tailorings** (rhoella/rhoella#38): `Collation::with_tailoring` applies the sealed CLDR 49 per-locale tailorings (prefix rules, script reordering, backwards secondary, caseFirst, alternate shifted) over the root UCA table; `cldr_data::collation_sort_key` / `collation_compare` take an optional locale. Tailored keys are byte-identical to the Ruby reference across 13 locales.
- **Display names** (rhoella/rhoella#39): `cldr_data::display_name(code, locale, kind)` serves CLDR language/script/territory names; 688 Ruby-reference oracle cases match JSON-equal.

Data package: [rhoella-cldr 0.2.4](https://github.com/rhoella/rhoella-cldr/releases/tag/v0.2.4).

## [v0.2.2](https://github.com/rhoella/rhoella-rs/releases/tag/v0.2.2) — 2026-12-03

- `rhoella::number_format(locale)` (and `cldr_data::number_format`): the CLDR number config with the grouping sizes read off the decimal pattern and `minimum_grouping_digits` as an integer — equal JSON to the Ruby reference. (#35)
- `number_profiles::{resolve, resolve_with_delta, render_number, render_number_delta, set_profiles_data_dir}` are `#[deprecated(since = "0.2.2")]`: number rendering lives in plurimath; the re-export stays for the deprecation cycle. (#36)
- The collation sort-key escape loses a redundant pair of parentheses that warned.

Published to crates.io; the crate is the engine behind the napi and PyO3 bindings.

